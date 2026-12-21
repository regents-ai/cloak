//! Adaptive inference FFI bridge (Phases 1–4A) shared by macOS `RegentsCloak` via `CloakFFI`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use cloak_core::encrypted_kv_cache::{EncryptedKvCache, KvSpillInput, KvSpillPolicy};
use cloak_core::harness_adapt::{
    GatewayPermissionMode, HarnessSessionStore, SessionCompletionRecord, TurnKind,
    classify_turn_kind, degrade_historical_tool_images, identify_harness,
    normalize_inline_system_messages, resolve_effort_for_route, route_effort_map,
    strip_foreign_thinking_blocks, validate_anthropic_provider_features,
};
use cloak_core::local_ai_power::{
    extract_declared_tool_names, prune_request_for_lean_local_for_harness,
};
use cloak_core::local_ai_wave2::{
    SpecLaunchCacheEntry, SpecLaunchCacheKey, SpeculativeLaunchCache,
};
use cloak_core::memory_governor::MemoryPressureLevel;
use cloak_core::route_eligibility::{
    AttestationScope, DEFAULT_NIMBUS_MAX_OFFLOAD_INPUT_TOKENS, DEFAULT_NIMBUS_TTFT_SLA_MS,
    NimbusCutoffInput, PlaintextBoundary, RetentionBasis, RetryPhase, RouteCandidate,
    RouteRequirements, evaluate_local_nimbus_cutoff, select_hybrid_route,
};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::storage::default_data_dir;
use cloak_door::build_hybrid_candidate;
use cloak_door::local_server::detect_external_native_capabilities;
use cloak_door::serving_router::{PrefixBlockMemory, PrefixCacheScope};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{FfiError, FfiResult, b64_decode, b64_encode, val};

fn shared_harness_sessions() -> &'static Mutex<HarnessSessionStore> {
    static S: OnceLock<Mutex<HarnessSessionStore>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HarnessSessionStore::default()))
}

fn shared_prefix_memory() -> &'static Mutex<PrefixBlockMemory> {
    static M: OnceLock<Mutex<PrefixBlockMemory>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(PrefixBlockMemory::new()))
}

fn parse_uuid_or_nil(raw: Option<&str>) -> Uuid {
    raw.and_then(|s| Uuid::parse_str(s.trim()).ok())
        .unwrap_or_else(Uuid::nil)
}

fn parse_turn_kind(raw: &str) -> TurnKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "tool_continuation" => TurnKind::ToolContinuation,
        "side_call" => TurnKind::SideCall,
        _ => TurnKind::NewTurn,
    }
}

fn parse_memory_pressure(level: u8) -> MemoryPressureLevel {
    match level {
        2.. => MemoryPressureLevel::Critical,
        1 => MemoryPressureLevel::Warning,
        _ => MemoryPressureLevel::Normal,
    }
}

#[inline(never)]
pub(super) fn dispatch(op: &str, params: Value) -> FfiResult {
    match op {
        "adaptive.validate_anthropic_features" => {
            let p = ffi_params!(
                params;
                body_json: String,
                beta_header: Option<String>,
                gateway_policy: Option<String>
            );
            let mode = p
                .gateway_policy
                .as_deref()
                .and_then(GatewayPermissionMode::parse)
                .unwrap_or(GatewayPermissionMode::Auto);
            let root: Value = serde_json::from_str(&p.body_json)
                .map_err(|e| FfiError::invalid(format!("invalid anthropic JSON: {e}")))?;
            let Some(map) = root.as_object() else {
                return Ok(json!({ "allowed": true, "elevatedFeatures": [] }));
            };
            match validate_anthropic_provider_features(map, p.beta_header.as_deref(), mode) {
                Ok(elevated) => Ok(json!({
                    "allowed": true,
                    "elevatedFeatures": elevated,
                })),
                Err(block) => Ok(json!({
                    "allowed": false,
                    "statusCode": block.status_code,
                    "code": block.code,
                    "feature": block.feature,
                    "message": block.message,
                })),
            }
        }
        "adaptive.adapt_request" => {
            let p = ffi_params!(
                params;
                request_json: String,
                route: DoorRoute,
                model: String,
                app_id: Option<String>,
                session_id: Option<String>,
                user_agent: Option<String>,
                #[serde(default)] side_call_header: bool,
                #[serde(default)] target_supports_vision: bool,
                #[serde(default)] lean_local_mode: bool,
                #[serde(default)] skip_mutation: bool
            );
            let mut root: Value = serde_json::from_str(&p.request_json)
                .map_err(|e| FfiError::invalid(format!("invalid OpenAI request JSON: {e}")))?;
            let sys_txt = root
                .get("messages")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .find(|m| m.get("role").and_then(Value::as_str) == Some("system"))
                })
                .and_then(|m| m.get("content").and_then(Value::as_str));
            let harness = identify_harness(p.user_agent.as_deref(), sys_txt);
            let turn_kind = classify_turn_kind(&root, p.side_call_header);
            let app_uuid = parse_uuid_or_nil(p.app_id.as_deref());
            let now = Instant::now();
            let prior = {
                let mut store = shared_harness_sessions()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let key = store.make_key(app_uuid, p.session_id.clone(), &root);
                store.get(&key, now)
            };
            let (prior_switches, same_target, pinned_tools, sticky_route, sticky_model) =
                match prior.as_ref() {
                    Some(prev) => (
                        prev.switches,
                        prev.active_route == p.route && prev.active_model == p.model,
                        prev.lean_tool_snapshot.clone(),
                        Some(prev.active_route),
                        Some(prev.active_model.clone()),
                    ),
                    None => (0, true, None, None, None),
                };
            let effective_switches = prior_switches.saturating_add(u32::from(!same_target));
            let mut resolved_effort: Option<String> = None;
            let mut adapted = false;
            if !p.skip_mutation {
                adapted |= normalize_inline_system_messages(&mut root) > 0;
                let keep_last = turn_kind == TurnKind::ToolContinuation && same_target;
                adapted |=
                    strip_foreign_thinking_blocks(&mut root, effective_switches, keep_last) > 0;
                adapted |= degrade_historical_tool_images(&mut root, p.target_supports_vision) > 0;
                if let Some(req_eff) = root
                    .get("reasoning_effort")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                {
                    let mapped =
                        resolve_effort_for_route(Some(&req_eff), route_effort_map(p.route))
                            .map_err(FfiError::invalid)?;
                    if let Some(m) = mapped {
                        if m != req_eff
                            && let Some(obj) = root.as_object_mut()
                        {
                            obj.insert("reasoning_effort".into(), Value::String(m.clone()));
                            adapted = true;
                        }
                        resolved_effort = Some(m);
                    }
                }
            }
            let mut out_bytes = if adapted {
                serde_json::to_vec(&root).map_err(|e| FfiError::invalid(e.to_string()))?
            } else {
                p.request_json.into_bytes()
            };
            let mut lean_tokens_saved = 0usize;
            let mut kept_lean_tools: Option<Vec<String>> = None;
            if !p.skip_mutation && p.route == DoorRoute::Local && p.lean_local_mode {
                let pruned = prune_request_for_lean_local_for_harness(
                    &out_bytes,
                    harness,
                    pinned_tools.as_deref(),
                    &[],
                );
                if pruned.estimated_tokens_saved > 0 {
                    out_bytes = pruned.data_utf8.into_bytes();
                    lean_tokens_saved = pruned.estimated_tokens_saved;
                    kept_lean_tools = Some(extract_declared_tool_names(&out_bytes));
                }
            }
            Ok(json!({
                "adaptedJson": String::from_utf8_lossy(&out_bytes),
                "harnessKind": harness.as_str(),
                "turnKind": turn_kind.as_str(),
                "effectiveEffort": resolved_effort,
                "leanTokensSaved": lean_tokens_saved,
                "keptLeanTools": kept_lean_tools,
                "stickyRoute": sticky_route,
                "stickyModel": sticky_model,
            }))
        }
        "adaptive.record_turn" => {
            let p = ffi_params!(
                params;
                request_json: String,
                route: DoorRoute,
                model: String,
                turn_kind: String,
                app_id: Option<String>,
                session_id: Option<String>,
                effective_effort: Option<String>,
                kept_lean_tools: Option<Vec<String>>
            );
            let app_uuid = parse_uuid_or_nil(p.app_id.as_deref());
            let now = Instant::now();
            let root: Value = serde_json::from_str(&p.request_json).unwrap_or(Value::Null);
            let action = {
                let mut store = shared_harness_sessions()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let key = store.make_key(app_uuid, p.session_id.clone(), &root);
                store.record_completion(SessionCompletionRecord {
                    key,
                    turn: parse_turn_kind(&p.turn_kind),
                    route: p.route,
                    model: p.model.clone(),
                    effort: p.effective_effort,
                    lean_tools: p.kept_lean_tools,
                    now,
                })
            };
            let scope =
                PrefixCacheScope::from_labels(app_uuid, p.route.provider_name(), &p.model, 0);
            let cached_tokens = {
                let mut mem = shared_prefix_memory()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let (lease_id, hit) = mem.register_pending(&scope, &p.request_json, now);
                mem.commit_success(lease_id, now);
                hit
            };
            Ok(json!({
                "sessionAction": action.as_str(),
                "cachedPrefixTokens": cached_tokens,
            }))
        }
        "adaptive.select_hybrid_route" => {
            let p = ffi_params!(
                params;
                candidates: Vec<DoorRoute>,
                prompt_json: String,
                app_id: Option<String>,
                active_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] app_local_only: bool,
                #[serde(default)] streaming: bool,
                #[serde(default)] gateway_policy: Option<String>,
                #[serde(default)] budget_alpha_pct: u8,
                #[serde(default)] daily_used_fraction: Option<f64>,
                #[serde(default)] local_queue_tokens: usize,
                #[serde(default)] active_local_elephants: usize,
                #[serde(default)] nimbus_enabled: bool,
                #[serde(default)] model: Option<String>,
                #[serde(default)] candidate_models: Option<std::collections::HashMap<String, String>>
            );
            let app_uuid = parse_uuid_or_nil(p.app_id.as_deref());
            let est_prompt_tokens = (p.prompt_json.len() / 4).max(1) as u64;
            let now = Instant::now();
            let perm_mode = p
                .gateway_policy
                .as_deref()
                .and_then(GatewayPermissionMode::parse)
                .unwrap_or(GatewayPermissionMode::Auto);
            let mut offload_reason: Option<&'static str> = None;
            let mut candidates = p.candidates;
            if p.nimbus_enabled
                && candidates.first() == Some(&DoorRoute::Local)
                && let Some(cloud_route) = candidates.iter().copied().find(|r| r.is_cloud())
            {
                let total_uncached = p
                    .local_queue_tokens
                    .saturating_add(est_prompt_tokens as usize);
                let est_local_ttft_ms = ((total_uncached as f64 / 800.0) * 1000.0).round() as u64;
                let cloud_allowed = p.active_profile.route_refusal(cloud_route).is_none();
                let cloud_cand = cloud_allowed.then(|| RouteCandidate {
                    id: cloud_route.provider_name().into(),
                    required_profile: if cloud_route == DoorRoute::Zkapi {
                        SecurityProfile::AnonCloud
                    } else {
                        SecurityProfile::PrivateCloud
                    },
                    plaintext_access: Some(PlaintextBoundary::ServingHostOnly),
                    attestation_scope: AttestationScope::None,
                    attestation_verified_fresh: false,
                    evidence_age_secs: None,
                    retention_basis: RetentionBasis::ZeroRetentionContract,
                    tor_supported: true,
                    allows_account_key_custody_caveat: false,
                    supports_tools: true,
                    supports_streaming: true,
                    healthy: true,
                    estimated_latency_ms: 900,
                    estimated_cost_micro_usd: 0,
                });
                let reqs = RouteRequirements {
                    active_profile: p.active_profile,
                    offline_session_enforced: p.offline_session_enforced,
                    max_plaintext_boundary: PlaintextBoundary::ServingHostOnly,
                    min_attestation_scope: AttestationScope::None,
                    max_evidence_age_secs: 300,
                    require_zero_retention_or_local: false,
                    require_tor: p.active_profile.enforces_tor_and_cover(),
                    reject_account_custody_caveats: false,
                    require_tools: false,
                    require_streaming: p.streaming,
                    local_redaction_succeeded: false,
                };
                let nimbus_in = NimbusCutoffInput {
                    permission_mode: perm_mode,
                    app_local_only: p.app_local_only,
                    prompt_tokens: est_prompt_tokens,
                    estimated_local_queue_ttft_ms: est_local_ttft_ms,
                    estimated_cloud_ttft_ms: 900,
                    active_local_elephants: p.active_local_elephants,
                    ttft_sla_ms: DEFAULT_NIMBUS_TTFT_SLA_MS,
                    max_offload_input_tokens: DEFAULT_NIMBUS_MAX_OFFLOAD_INPUT_TOKENS,
                };
                let dec = evaluate_local_nimbus_cutoff(&nimbus_in, cloud_cand.as_ref(), &reqs);
                if dec.should_offload {
                    offload_reason = Some(dec.reason);
                    candidates.retain(|r| *r != cloud_route);
                    candidates.insert(0, cloud_route);
                }
            }
            let (cached_by_route, hybrid_cands): (Vec<(DoorRoute, usize)>, Vec<_>) = {
                let mem = shared_prefix_memory()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut hits = Vec::with_capacity(candidates.len());
                let mut built = Vec::with_capacity(candidates.len());
                for &r in &candidates {
                    let wire_key = serde_json::to_value(r)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string));
                    let cand_model = p
                        .candidate_models
                        .as_ref()
                        .and_then(|m| {
                            wire_key
                                .as_deref()
                                .and_then(|k| m.get(k))
                                .or_else(|| m.get(r.provider_name()))
                        })
                        .map(String::as_str)
                        .or(p.model.as_deref())
                        .unwrap_or("");
                    let scope =
                        PrefixCacheScope::from_labels(app_uuid, r.provider_name(), cand_model, 0);
                    let cached = mem.estimate_cached_tokens(&scope, &p.prompt_json, now);
                    let healthy = p.active_profile.route_refusal(r).is_none();
                    let cand = build_hybrid_candidate(
                        r,
                        healthy,
                        cached as u64,
                        p.daily_used_fraction,
                        p.local_queue_tokens,
                    );
                    hits.push((r, cached));
                    built.push((r, cand));
                }
                (hits, built)
            };
            let winner_info =
                if offload_reason.is_some() || candidates.first() == Some(&DoorRoute::Local) {
                    candidates.first().copied().map(|r| (r, 0u64))
                } else {
                    let reqs = RouteRequirements {
                        active_profile: p.active_profile,
                        offline_session_enforced: p.offline_session_enforced,
                        max_plaintext_boundary: PlaintextBoundary::GatewayAndServingHost,
                        min_attestation_scope: AttestationScope::None,
                        max_evidence_age_secs: 300,
                        require_zero_retention_or_local: false,
                        require_tor: p.active_profile.enforces_tor_and_cover(),
                        reject_account_custody_caveats: false,
                        require_tools: false,
                        require_streaming: p.streaming,
                        local_redaction_succeeded: false,
                    };
                    let raw: Vec<_> = hybrid_cands.iter().map(|(_, c)| c.clone()).collect();
                    select_hybrid_route(
                        &raw,
                        &reqs,
                        RetryPhase::PreAcceptTransportFailure,
                        &[],
                        est_prompt_tokens,
                        512,
                        p.budget_alpha_pct.min(100),
                    )
                    .ok()
                    .flatten()
                    .and_then(|(w, eff_cost)| {
                        hybrid_cands
                            .iter()
                            .find(|(_, c)| c.eligibility.id == w.eligibility.id)
                            .map(|(r, _)| (*r, eff_cost))
                    })
                };
            let (winner, eff_cost) = match winner_info {
                Some((r, cost)) => (Some(r), Some(cost)),
                None => (candidates.first().copied(), None),
            };
            let hit_tokens = winner
                .and_then(|w| {
                    cached_by_route
                        .iter()
                        .find(|(r, _)| *r == w)
                        .map(|(_, h)| *h)
                })
                .unwrap_or(0);
            Ok(json!({
                "winnerRoute": winner,
                "estimatedCachedTokens": hit_tokens,
                "offloadReason": offload_reason,
                "effectiveCostMicroUsd": eff_cost,
            }))
        }
        "adaptive.clear_sessions" => {
            shared_harness_sessions()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_all();
            shared_prefix_memory()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_all();
            Ok(json!({ "cleared": true }))
        }
        "adaptive.spec_launch_cache_list" => {
            let p = ffi_params!(default params; data_dir: Option<PathBuf>);
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            val(SpeculativeLaunchCache::load_readonly(&dir).unwrap_or_default())
        }
        "adaptive.spec_launch_cache_record" => {
            let p = ffi_params!(
                params;
                data_dir: Option<PathBuf>,
                model_id: String,
                engine_build: String,
                hardware_id: String,
                #[serde(default)] vocab_fingerprint: u64,
                measured_tps: Option<f64>,
                #[serde(default)] is_baseline: bool,
                #[serde(default)] force_rollback: bool,
                rollback_reason: Option<String>
            );
            let dir = p.data_dir.unwrap_or_else(default_data_dir);
            let cache_key = SpecLaunchCacheKey {
                model_sha256: p.model_id,
                engine_build: p.engine_build,
                hardware_id: p.hardware_id,
                vocab_fingerprint: p.vocab_fingerprint,
            };
            let entries = SpeculativeLaunchCache::load_readonly(&dir).unwrap_or_default();
            let mut entry = entries
                .into_iter()
                .find(|e| e.key == cache_key)
                .unwrap_or_else(|| SpecLaunchCacheEntry {
                    key: cache_key.clone(),
                    enabled: !p.force_rollback,
                    max_k: if p.force_rollback { 0 } else { 4 },
                    baseline_tps: None,
                    active_tps: None,
                    rolled_back: p.force_rollback,
                    rollback_reason: p.rollback_reason.clone(),
                    updated_at: chrono::Utc::now().to_rfc3339(),
                });
            let mut rolled_back_now = false;
            if p.force_rollback {
                entry.enabled = false;
                entry.max_k = 0;
                entry.rolled_back = true;
                entry.rollback_reason = p.rollback_reason.or(entry.rollback_reason);
                entry.updated_at = chrono::Utc::now().to_rfc3339();
                rolled_back_now = true;
            } else if p.is_baseline {
                if let Some(tps) = p.measured_tps.filter(|v| v.is_finite() && *v > 0.0) {
                    entry.baseline_tps = Some(tps);
                    entry.updated_at = chrono::Utc::now().to_rfc3339();
                }
            } else {
                rolled_back_now =
                    SpeculativeLaunchCache::apply_rollback_guard(&mut entry, false, p.measured_tps);
            }
            let updated = SpeculativeLaunchCache::record_outcome(&dir, entry.clone())
                .map_err(|e| FfiError::failed("spec_cache_error", e))?;
            Ok(json!({
                "entry": entry,
                "rolledBackNow": rolled_back_now,
                "totalEntries": updated.len(),
            }))
        }
        "adaptive.detect_native_caps" => {
            let p = ffi_params!(params; probe_json: Value);
            val(detect_external_native_capabilities(&p.probe_json))
        }
        "adaptive.kv_spill_policy" => {
            let p = ffi_params!(
                params;
                on_battery: Option<bool>,
                ssd_read_mb_s: Option<u32>,
                #[serde(default)] memory_pressure_level: u8,
                #[serde(default)] thermal_throttled: bool,
                #[serde(default)] unsaved_ram_only: bool
            );
            let dec = KvSpillPolicy::evaluate(KvSpillInput {
                on_battery: p.on_battery,
                ssd_read_mb_s: p.ssd_read_mb_s,
                memory_pressure: parse_memory_pressure(p.memory_pressure_level),
                thermal_throttled: p.thermal_throttled,
                unsaved_ram_only: p.unsaved_ram_only,
            });
            Ok(json!({
                "mode": dec.mode.as_str(),
                "label": dec.mode.label(),
                "reason": dec.reason,
            }))
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported adaptive op: {op}"),
        )),
    }
}

pub(super) fn dispatch_kv_slot(op: &str, params: Value) -> FfiResult {
    match op {
        "kv_cache.put_slot" => {
            let p = ffi_params!(
                params;
                dir: Option<PathBuf>,
                model_id: String,
                thread_id: String,
                payload_base64: String
            );
            let dir = p
                .dir
                .unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir()));
            let plain = b64_decode(&p.payload_base64)?;
            let hash = super::get_or_open_kv_cache(dir, None)?
                .put(&p.model_id, p.thread_id.as_bytes(), &plain)
                .map_err(|e| FfiError::failed("kv_cache_error", e))?;
            Ok(json!({ "hash": hash, "bytes": plain.len() }))
        }
        "kv_cache.get_slot" => {
            let p = ffi_params!(
                params;
                dir: Option<PathBuf>,
                model_id: String,
                thread_id: String
            );
            let dir = p
                .dir
                .unwrap_or_else(|| EncryptedKvCache::default_dir(&default_data_dir()));
            let hit = super::get_or_open_kv_cache(dir, None)?
                .get(&p.model_id, p.thread_id.as_bytes())
                .map_err(|e| FfiError::failed("kv_cache_error", e))?;
            Ok(json!({ "payloadBase64": hit.as_deref().map(b64_encode) }))
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported kv_cache slot op: {op}"),
        )),
    }
}

pub(super) fn wipe_kv_staging(dir: &Path) {
    let staging = dir.join(".staging");
    if let Ok(rd) = std::fs::read_dir(&staging) {
        for ent in rd.flatten().take(256) {
            let sp = ent.path();
            if let Ok(m) = std::fs::symlink_metadata(&sp)
                && !m.file_type().is_symlink()
                && m.is_file()
            {
                let n = (m.len() as usize).min(64 * 1024);
                if n > 0 {
                    let _ = std::fs::write(&sp, vec![0u8; n]);
                }
                let _ = std::fs::remove_file(&sp);
            }
        }
    }
}
