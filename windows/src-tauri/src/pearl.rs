//! Tauri v2 IPC bridge for Pearl Inference Platform (`Work → Pearl` & `Cloud → Pearl`)
//! on Windows and Linux. Delegates all policy, residency SSRF, catalog, schema, tool-gate,
//! spend-cap, and redacted-receipt logic to `cloak_core::pearl` and `cloak_door`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use chrono::Utc;
use cloak_core::{
    AgentAutoWirer, DoorRoute, LocalToolDetector, NormalizedTokenUsage, PEARL_CODING_AGENTS,
    PEARL_DASHBOARD_URL, PearlConnectionProfile, PearlMcpDispatchContext, PearlPersistedState,
    PearlReceiptInput, PearlReservationGuard, PearlResidency, PearlUsageReceipt, PrivacyShield,
    RedactionMap, build_cache_stable_chat_request, canonicalize_and_gate_tool_call,
    clear_pearl_receipts_preserving_spend, commit_pearl_catalog_if_matching, enforce_pearl_profile,
    estimate_pearl_turn_micro_usd, evaluate_pearl_readiness, key_fingerprint_prefix, load_pearl_state, mutate_pearl_state,
    parse_models_response, pearl_active_spend_summary, pearl_reset_session_spend,
    preview_pearl_egress, summarize_pearl_telemetry, validate_custom_base_url,
    validate_json_against_schema,
};
use cloak_door::{CloudRouteSettings, StreamEvent, StreamToolCall};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tokio::sync::watch;

use crate::{AppError, CloakRuntime, lock_state};

struct ActiveCancelGuard {
    data_dir: PathBuf,
    tx: Arc<watch::Sender<bool>>,
}

impl ActiveCancelGuard {
    fn register(data_dir: PathBuf) -> (Self, watch::Receiver<bool>) {
        let (tx, rx) = watch::channel(false);
        let tx = Arc::new(tx);
        if let Ok(mut map) = active_playground_cancels().lock()
            && let Some(prev) = map.insert(data_dir.clone(), Arc::clone(&tx))
        {
            let _ = prev.send(true);
        }
        (Self { data_dir, tx }, rx)
    }
}

impl Drop for ActiveCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = active_playground_cancels().lock()
            && map.get(&self.data_dir).is_some_and(|cur| Arc::ptr_eq(cur, &self.tx))
        {
            map.remove(&self.data_dir);
        }
    }
}

fn active_playground_cancels() -> &'static Mutex<HashMap<PathBuf, Arc<watch::Sender<bool>>>> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, Arc<watch::Sender<bool>>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn cancel_active_playground(data_dir: &std::path::Path) {
    if let Ok(map) = active_playground_cancels().lock() && let Some(tx) = map.get(data_dir) {
        let _ = tx.send(true);
    }
}

fn door_urls(rt: &CloakRuntime) -> (String, String) {
    let base = format!("http://127.0.0.1:{}", rt.door_port());
    let openai = format!("{base}/v1");
    (base, openai)
}

fn str_param<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn wired_pearl_agents(rt: &CloakRuntime) -> Vec<String> {
    let (base, openai) = door_urls(rt);
    PEARL_CODING_AGENTS.iter()
        .filter(|(id, _, _)| AgentAutoWirer::is_wired(id, &base, &openai, &rt.home_dir))
        .map(|(id, _, _)| (*id).to_string()).collect()
}

fn detected_pearl_agents(rt: &CloakRuntime) -> Vec<String> {
    let (base, openai) = door_urls(rt);
    let found = LocalToolDetector::detect_installed(&rt.home_dir, &base, &openai, None, true);
    PEARL_CODING_AGENTS.iter()
        .filter(|(id, _, _)| found.iter().any(|t| t.id == *id))
        .map(|(id, _, _)| (*id).to_string()).collect()
}

fn https_host_of(raw: &str) -> String {
    let rest = raw.strip_prefix("https://").or_else(|| raw.strip_prefix("http://")).unwrap_or(raw);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority.split(':').next().filter(|s| !s.is_empty()).unwrap_or(raw).to_string()
}

fn is_tor_running(rt: &CloakRuntime) -> bool {
    rt.tor_manager.socks_addr().is_some() || rt.tor_manager.status().unix_socks_path.is_some()
}

pub(crate) fn is_pearl_pre_charge_code(code: &str) -> bool {
    matches!(
        code,
        "pearl_not_configured" | "pearl_unauthorized" | "pearl_credit_exhausted"
            | "pearl_residency_mismatch" | "pearl_profile_blocked" | "pearl_model_not_found"
            | "pearl_bad_request" | "pearl_rate_limited" | "pearl_spend_cap_exceeded"
            | "pearl_concurrency_limit" | "pearl_tor_required" | "pearl_redirect_refused"
            | "pearl_schema_invalid" | "pearl_unsupported_control" | "network_gate_blocked"
    )
}

pub(crate) fn reserve_pearl_chat_turn(
    data_dir: &std::path::Path,
    model_id: &str,
    body_bytes: usize,
) -> Result<PearlReservationGuard, String> {
    let state = load_pearl_state(data_dir);
    let est_prompt = ((body_bytes / 4).max(1)) as u64;
    let estimated = estimate_pearl_turn_micro_usd(&state, model_id, est_prompt, 1_024).unwrap_or(50_000);
    PearlReservationGuard::reserve(data_dir, estimated).map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn settle_pearl_turn_with_profile(
    guard: &mut Option<PearlReservationGuard>, profile: &PearlConnectionProfile,
    catalog_state: &PearlPersistedState, model_id: &str, served_host: Option<&str>,
    upstream_request_id: Option<&str>, usage: Option<&NormalizedTokenUsage>,
    status: &str, partial_stream: bool, client_stopped: bool, raw_summary: &str,
) {
    let Some(mut active) = guard.take() else { return; };
    let fallback = profile.resolved_base_url().map(|u| https_host_of(&u))
        .unwrap_or_else(|_| "inference.pearlresearch.ai".into());
    let endpoint_host = served_host.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback.as_str());
    let estimated_micro_usd = usage.and_then(|u| {
        estimate_pearl_turn_micro_usd(catalog_state, model_id, u.prompt_tokens.unwrap_or(0), u.completion_tokens.unwrap_or(0))
    });
    let receipt = PearlUsageReceipt::new_redacted(profile, PearlReceiptInput {
        endpoint_host, model_id, upstream_request_id, usage, estimated_micro_usd,
        status, partial_stream, client_stopped, raw_summary, ..Default::default()
    });
    let _ = active.settle_with_receipt(receipt);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn settle_pearl_chat_turn(
    guard: &mut Option<PearlReservationGuard>, data_dir: &std::path::Path, model_id: &str,
    served_host: Option<&str>, upstream_request_id: Option<&str>, usage: Option<&NormalizedTokenUsage>,
    status: &str, partial_stream: bool, client_stopped: bool, raw_summary: &str,
) {
    let state = load_pearl_state(data_dir);
    settle_pearl_turn_with_profile(
        guard, &state.profile, &state, model_id, served_host,
        upstream_request_id, usage, status, partial_stream, client_stopped, raw_summary,
    );
}

pub(crate) fn release_pearl_chat_turn_pre_charge(guard: &mut Option<PearlReservationGuard>) {
    if let Some(mut active) = guard.take() {
        let _ = active.release_pre_charge();
    }
}

pub(crate) fn sync_pearl_tor_setting(data_dir: &std::path::Path, via_tor: bool) -> Result<(), AppError> {
    mutate_pearl_state(data_dir, |state| {
        state.profile.via_tor = via_tor;
        Ok(())
    }).map_err(|e| AppError::Storage(e.to_string()))
}

pub(crate) fn emit_pearl_state_updated(rt: &CloakRuntime) {
    if let Some(app) = rt.app_handle.get() {
        let _ = app.emit("cloak://pearl-state-updated", ());
    }
}

pub(crate) fn commit_listed_pearl_models(
    rt: &CloakRuntime,
    residency: PearlResidency,
    custom_base_url: Option<&str>,
    api_key: Option<&str>,
    bytes: &[u8],
) {
    let Some(req_fp) = api_key.map(key_fingerprint_prefix).filter(|s| !s.is_empty()) else {
        return;
    };
    let host = match residency {
        PearlResidency::Global => "inference.pearlresearch.ai".to_string(),
        PearlResidency::EnterpriseEu => "inference-eu.pearlresearch.ai".to_string(),
        PearlResidency::EnterpriseCustom => custom_base_url.map(https_host_of).unwrap_or_default(),
    };
    if host.is_empty() {
        return;
    }
    let Ok(snap) = parse_models_response(bytes, residency, host, req_fp.clone(), Utc::now()) else {
        return;
    };
    let cur_fp = lock_state(&rt.credentials)
        .ok()
        .and_then(|c| c.provider_api_key("pearl").map(key_fingerprint_prefix));
    if let Ok(committed) = commit_pearl_catalog_if_matching(
        &rt.data_dir,
        residency,
        custom_base_url,
        &req_fp,
        cur_fp.as_deref(),
        snap,
    ) && committed.committed
    {
        emit_pearl_state_updated(rt);
    }
}

fn pearl_snapshot_json(rt: &CloakRuntime) -> Result<Value, AppError> {
    let cfg = rt.door_state.config();
    let mut state = load_pearl_state(&rt.data_dir);
    state.profile.via_tor = cfg.pearl_tor;
    let has_api_key = lock_state(&rt.credentials)?.provider_api_key("pearl").is_some();
    let allowed = !cfg.offline_session_enforced && enforce_pearl_profile(cfg.security_profile()).is_ok();
    let tor_running = is_tor_running(rt);
    let now = Utc::now();
    let spend = pearl_active_spend_summary(&rt.data_dir, now);
    let r_ctx = PearlMcpDispatchContext {
        data_dir: &rt.data_dir, security_profile: cfg.security_profile(), has_api_key,
        is_remote_lease: false, offline_session_enforced: cfg.offline_session_enforced, tor_running,
    };
    let custom_url = state.profile.custom_base_url.as_deref();
    let receipt_verifications: serde_json::Map<String, Value> = state.recent_receipts.iter().map(|r| {
        (r.id.clone(), json!({ "residencyVerified": r.residency_verified(custom_url), "transportLabel": r.transport_label() }))
    }).collect();
    let coding_agents: Vec<Value> = PEARL_CODING_AGENTS.iter()
        .map(|(id, label, detail)| json!({ "id": id, "label": label, "detail": detail })).collect();
    Ok(json!({
        "state": state, "hasApiKey": has_api_key, "allowedBySecurityProfile": allowed,
        "securityProfile": cfg.security_profile().as_str(), "offlineSessionEnforced": cfg.offline_session_enforced,
        "torRunning": tor_running, "doorAddress": format!("http://127.0.0.1:{}/v1", rt.door_port()),
        "dashboardUrl": PEARL_DASHBOARD_URL, "spentTodayMicroUsd": spend.effective_today_micro_usd,
        "settledTodayMicroUsd": spend.settled_today_micro_usd, "inFlightReservedMicroUsd": spend.in_flight_reserved_micro_usd,
        "sessionSpentMicroUsd": spend.session_settled_micro_usd, "sessionEffectiveMicroUsd": spend.session_effective_micro_usd,
        "telemetry": summarize_pearl_telemetry(&state), "receiptVerifications": receipt_verifications,
        "codingAgents": coding_agents, "detectedAgents": detected_pearl_agents(rt),
        "wiredAgents": wired_pearl_agents(rt), "readiness": evaluate_pearl_readiness(&r_ctx, &state, now),
    }))
}

#[tauri::command]
pub async fn pearl_action(
    action: String,
    params: Option<Value>,
    window: WebviewWindow,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::SecurityProfileBlocked(
            "Open Pearl in the main Cloak window.".into(),
        ));
    }
    let rt = Arc::clone(&runtime);
    let p = params.unwrap_or_else(|| json!({}));
    match action.as_str() {
        "load_state" => pearl_snapshot_json(&rt),
        "save_profile" => {
            let patch_opt = p.get("patch").and_then(Value::as_object).cloned();
            let full_opt = p.get("profile").cloned();
            let (saved_profile, endpoint_changed): (PearlConnectionProfile, bool) = mutate_pearl_state(&rt.data_dir, |state| {
                let mut next: PearlConnectionProfile = if let Some(patch) = patch_opt {
                    let mut merged = serde_json::to_value(&state.profile)
                        .map_err(|e| cloak_core::PearlError::Storage(e.to_string()))?;
                    if let Some(target) = merged.as_object_mut() {
                        target.extend(patch);
                    }
                    serde_json::from_value(merged)
                        .map_err(|e| cloak_core::PearlError::BadRequest(format!("Invalid Pearl patch: {e}")))?
                } else {
                    serde_json::from_value(full_opt.unwrap_or_else(|| json!({})))
                        .map_err(|e| cloak_core::PearlError::BadRequest(format!("Invalid Pearl profile: {e}")))?
                };
                if next.residency == PearlResidency::EnterpriseCustom {
                    next.custom_base_url = Some(validate_custom_base_url(next.custom_base_url.as_deref().unwrap_or(""))?);
                }
                next.max_concurrency = next.effective_concurrency();
                let changed = state.profile.residency != next.residency || state.profile.custom_base_url != next.custom_base_url;
                if changed {
                    state.cached_catalog = None;
                }
                state.profile = next.clone();
                Ok((next, changed))
            })
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            if endpoint_changed { cancel_active_playground(&rt.data_dir); }

            let _ = crate::update_cfg_and_emit(&app, &rt, |cfg| {
                cfg.pearl_residency = saved_profile.residency;
                cfg.pearl_custom_base_url = saved_profile.custom_base_url.clone();
                cfg.pearl_tor = saved_profile.via_tor;
                if let Some(ref mid) = saved_profile.selected_model_id
                    && !mid.trim().is_empty()
                {
                    cfg.chat_models
                        .insert(DoorRoute::Pearl, mid.trim().to_string());
                }
            })?;
            rt.door_state
                .invalidate_models_cache(Some(DoorRoute::Pearl));
            pearl_snapshot_json(&rt)
        }
        "refresh_models" => {
            let pf = preflight_pearl_egress(&rt, &p)?;
            let started = Instant::now();
            let tr = crate::compat_transport(&rt, pf.via_tor, cloak_door::fresh_64_hex_identity()).await?;
            let raw = cloak_door::compat_list_models(DoorRoute::Pearl, &pf.route_settings, Some(&pf.api_key), tr)
                .await
                .map_err(|e| match e.code {
                    "pearl_unauthorized" | "pearl_credit_exhausted"
                    | "pearl_residency_mismatch" | "pearl_tor_required" => AppError::Runtime(format!("[{}] {}", e.code, e.message)),
                    _ => AppError::Runtime(e.message),
                })?;
            let req_key_fp = key_fingerprint_prefix(&pf.api_key);
            let snap = parse_models_response(
                &raw, pf.state.profile.residency, https_host_of(&pf.resolved_url), req_key_fp.clone(), Utc::now(),
            ).map_err(|e| AppError::Runtime(e.to_string()))?;
            let latency_ms = started.elapsed().as_millis().max(1) as u64;
            let cur_fp = lock_state(&rt.credentials)?.provider_api_key("pearl").map(key_fingerprint_prefix);
            let commit = commit_pearl_catalog_if_matching(
                &rt.data_dir, pf.state.profile.residency, pf.state.profile.custom_base_url.as_deref(),
                &req_key_fp, cur_fp.as_deref(), snap,
            ).map_err(|e| AppError::Runtime(e.to_string()))?;
            let mut out = pearl_snapshot_json(&rt)?;
            if let Some(obj) = out.as_object_mut() {
                obj.insert("latencyMs".into(), json!(latency_ms));
                obj.insert("stale".into(), json!(commit.stale));
                if let Some(reason) = commit.reason { obj.insert("staleReason".into(), json!(reason)); }
            }
            Ok(out)
        }
        "validate_json" => {
            let schema = p.get("schema").ok_or_else(|| AppError::InvalidInput("Schema JSON object is required.".into()))?;
            let candidate = match p.get("candidate") {
                Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                    .map_err(|e| AppError::InvalidInput(format!("Candidate is not valid JSON: {e}")))?,
                Some(v) => v.clone(),
                None => return Err(AppError::InvalidInput("Candidate JSON is required.".into())),
            };
            serde_json::to_value(validate_json_against_schema(&candidate, schema))
                .map_err(|e| AppError::Runtime(e.to_string()))
        }
        "gate_tool_call" => {
            let gate = canonicalize_and_gate_tool_call(
                p.get("name").and_then(Value::as_str).unwrap_or(""),
                p.get("arguments").and_then(Value::as_str).unwrap_or("{}"),
                p.get("schema"),
            );
            serde_json::to_value(gate).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "approve_tool_call" => {
            let tool_name = str_param(&p, "toolName").ok_or_else(|| AppError::InvalidInput("Missing toolName.".into()))?;
            let risk_label = str_param(&p, "riskLabel").unwrap_or("mutating");
            match crate::funds::confirm_owner_for(&app, &format!("Approve Pearl tool call '{tool_name}' ({risk_label})")).await {
                Ok(true) => Ok(json!({ "approved": true })),
                Ok(false) => Err(AppError::Vault("Owner authentication was cancelled — tool call was not approved.".into())),
                Err(err) => Err(err),
            }
        }
        "clear_receipts" => {
            let (removed, _) = clear_pearl_receipts_preserving_spend(&rt.data_dir, Utc::now())
                .map_err(|e| AppError::Runtime(e.to_string()))?;
            let mut out = pearl_snapshot_json(&rt)?;
            if let Some(obj) = out.as_object_mut() { obj.insert("removedCount".into(), json!(removed)); }
            Ok(out)
        }
        "reset_session_spend" => {
            let _ = pearl_reset_session_spend(&rt.data_dir, Utc::now());
            pearl_snapshot_json(&rt)
        }
        "preview_egress" => {
            let cfg = rt.door_state.config();
            let mut st = load_pearl_state(&rt.data_dir);
            st.profile.via_tor = cfg.pearl_tor;
            let preview = preview_pearl_egress(
                &st, p.get("modelId").and_then(Value::as_str),
                p.get("systemPrompt").and_then(Value::as_str).unwrap_or(""),
                p.get("userPrompt").and_then(Value::as_str).unwrap_or(""),
                &cfg.privacy_shield_policy(),
            );
            serde_json::to_value(preview).map_err(|e| AppError::Runtime(e.to_string()))
        }
        "cancel_prompt" => {
            cancel_active_playground(&rt.data_dir);
            Ok(json!({ "cancelled": true }))
        }
        "send_prompt" => run_pearl_playground_turn(&app, &rt, &p).await,
        "wire_agent" | "unwire_agent" => {
            let wire = action == "wire_agent";
            let tool_id = p.get("toolId").and_then(Value::as_str)
                .ok_or_else(|| AppError::InvalidInput("Missing toolId.".into()))?.to_string();
            if !PEARL_CODING_AGENTS.iter().any(|(id, _, _)| *id == tool_id) {
                return Err(AppError::InvalidInput(format!("Unsupported Pearl coding agent '{tool_id}'.")));
            }
            let r = Arc::clone(&rt);
            let tid = tool_id.clone();
            if wire {
                let outcome = tokio::task::spawn_blocking(move || r.wire_coding_tool_internal(&tid)).await??;
                if let Some(app_id) = rt.tool_app_links.lock().ok().and_then(|m| m.get(&tool_id).copied()) {
                    let _ = rt.update_app_policy(app_id, |pol| {
                        pol.route = Some(DoorRoute::Pearl);
                        pol.local_only = false;
                    });
                }
                let mut out = pearl_snapshot_json(&rt)?;
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("wireOutcome".into(), serde_json::to_value(outcome).unwrap_or(Value::Null));
                }
                Ok(out)
            } else {
                let _ = tokio::task::spawn_blocking(move || r.unwire_coding_tool_internal(&tid)).await??;
                pearl_snapshot_json(&rt)
            }
        }
        other => Err(AppError::InvalidInput(format!("Unknown Pearl action '{other}'."))),
    }
}

struct PearlEgressPreflight {
    cfg: cloak_core::CloakConfig,
    state: PearlPersistedState,
    resolved_url: String,
    api_key: String,
    via_tor: bool,
    route_settings: CloudRouteSettings,
}

fn preflight_pearl_egress(rt: &CloakRuntime, p: &Value) -> Result<PearlEgressPreflight, AppError> {
    let cfg = rt.door_state.config();
    if cfg.offline_session_enforced {
        return Err(AppError::SecurityProfileBlocked("Strict Offline Session is active — Pearl paused.".into()));
    }
    enforce_pearl_profile(cfg.security_profile()).map_err(|e| AppError::SecurityProfileBlocked(e.to_string()))?;
    let state = load_pearl_state(&rt.data_dir);
    let resolved_url = state.profile.resolved_base_url().map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let api_key = lock_state(&rt.credentials)?.provider_api_key("pearl").map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("Save a Pearl API key first.".into()))?;
    let via_tor = crate::platform_io::resolve_via_tor(
        cfg.pearl_tor, p, "Pearl Tor routing is enabled; refusing to downgrade to Direct HTTPS.",
    )?;
    if via_tor && !is_tor_running(rt) {
        return Err(AppError::Runtime("Pearl Tor routing is enabled and Tor is stopped. Start Tor or disable Tor.".into()));
    }
    let mut route_settings = CloudRouteSettings::from_config(&cfg);
    route_settings.pearl_residency = state.profile.residency;
    route_settings.pearl_custom_base_url = state.profile.custom_base_url.clone();
    route_settings.pearl_tor = via_tor;
    Ok(PearlEgressPreflight { cfg, state, resolved_url, api_key, via_tor, route_settings })
}

async fn run_pearl_playground_turn(app: &AppHandle, rt: &Arc<CloakRuntime>, p: &Value) -> Result<Value, AppError> {
    let pf = preflight_pearl_egress(rt, p)?;
    let prompt = p.get("userPrompt").and_then(Value::as_str).unwrap_or("").trim();
    if prompt.is_empty() {
        return Err(AppError::InvalidInput("Enter a prompt before sending.".into()));
    }
    let model_id = p.get("modelId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        .or(pf.state.profile.selected_model_id.as_deref())
        .ok_or_else(|| AppError::InvalidInput("Refresh and select a Pearl model first.".into()))?.to_string();
    let output_mode = p.get("outputMode").and_then(Value::as_str).unwrap_or("text");
    let schema_val = if output_mode == "validatedJson" {
        let parsed: Value = serde_json::from_str(p.get("schemaText").and_then(Value::as_str).unwrap_or(""))
            .map_err(|e| AppError::InvalidInput(format!("Schema JSON is invalid: {e}")))?;
        if !parsed.is_object() {
            return Err(AppError::InvalidInput("Schema root must be a JSON object.".into()));
        }
        Some(parsed)
    } else {
        None
    };

    let mut body = build_cache_stable_chat_request(
        &model_id, Some(p.get("systemPrompt").and_then(Value::as_str).unwrap_or("")),
        &[json!({ "role": "user", "content": prompt })], &[], true,
    );
    if matches!(output_mode, "json" | "validatedJson") {
        body["response_format"] = json!({ "type": "json_object" });
    }
    if let Some(mt) = p.get("maxTokens").and_then(Value::as_u64).filter(|&n| n > 0) {
        body["max_tokens"] = json!(mt.min(32_768));
    }
    let raw_bytes = serde_json::to_vec(&body).map_err(|e| AppError::Runtime(e.to_string()))?;
    let mut redaction_map = RedactionMap::default();
    let protected = PrivacyShield::protect_request_json(&raw_bytes, &mut redaction_map, &pf.cfg.privacy_shield_policy())
        .map_err(|e| AppError::SecurityProfileBlocked(e.to_string()))?;

    let mut guard = Some(reserve_pearl_chat_turn(&rt.data_dir, &model_id, protected.data.len()).map_err(AppError::InvalidInput)?);
    if let Some(ref mut g) = guard {
        g.set_privacy_masked_count(protected.masked_count.min(u32::MAX as usize) as u32);
    }
    let tr = match crate::compat_transport(rt, pf.via_tor, cloak_door::fresh_64_hex_identity()).await {
        Ok(t) => t,
        Err(err) => {
            release_pearl_chat_turn_pre_charge(&mut guard);
            return Err(err);
        }
    };
    if let Some(ref mut g) = guard { g.mark_sent(); }
    let run_id = p.get("runId").and_then(Value::as_str).filter(|s| !s.is_empty())
        .map(str::to_string).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let mut captured_profile = pf.state.profile.clone();
    captured_profile.via_tor = pf.via_tor;
    let (_cancel_guard, mut cancel_rx) = ActiveCancelGuard::register(rt.data_dir.clone());
    let mut rx = match cloak_door::compat_stream(
        DoorRoute::Pearl, &pf.route_settings, &pf.api_key, protected.data, Some(redaction_map), tr,
    ).await {
        Ok(r) => r,
        Err(err) => {
            if is_pearl_pre_charge_code(err.code) {
                release_pearl_chat_turn_pre_charge(&mut guard);
            } else {
                settle_pearl_turn_with_profile(
                    &mut guard, &captured_profile, &pf.state, &model_id, None, None, None, "failed", false, false,
                    &format!("Pearl stream error ({}): {}", err.code, err.message),
                );
            }
            let _ = app.emit("cloak://pearl-state-updated", ());
            return Err(AppError::Runtime(format!("[{}] {}", err.code, err.message)));
        }
    };

    let (mut text, mut reasoning, mut served_host, mut request_id) = (String::new(), String::new(), None, None);
    let (mut norm_usage, mut tool_calls, mut stopped, mut saw_completed) = (None, Vec::<StreamToolCall>::new(), false, false);
    let (mut stream_err, mut stream_err_code): (Option<String>, Option<String>) = (None, None);
    loop {
        tokio::select! {
            biased;
            _ = cancel_rx.wait_for(|&c| c) => { stopped = true; break; }
            ev_opt = rx.recv() => {
                let Some(ev) = ev_opt else { break; };
                match ev {
                    StreamEvent::Started { upstream_request_id, served_host: h, .. } => {
                        if !h.is_empty() { served_host = Some(h); }
                        if upstream_request_id.is_some() { request_id = upstream_request_id; }
                    }
                    StreamEvent::TextDelta { text: d } => {
                        text.push_str(&d);
                        let _ = app.emit("cloak://pearl-stream", json!({ "runId": run_id, "kind": "delta", "delta": d }));
                    }
                    StreamEvent::ReasoningDelta { text: d } => {
                        reasoning.push_str(&d);
                        let _ = app.emit("cloak://pearl-stream", json!({ "runId": run_id, "kind": "reasoning", "delta": d }));
                    }
                    StreamEvent::UsageUpdate { usage, .. } => norm_usage = Some(usage),
                    StreamEvent::Completed { usage, tool_calls: calls, .. } => {
                        saw_completed = true;
                        if let Some(u) = usage { norm_usage = Some(u); }
                        if !calls.is_empty() { tool_calls = calls; }
                    }
                    StreamEvent::Failed { code, message } => {
                        stream_err_code = Some(code.clone());
                        stream_err = Some(format!("[{code}] {message}"));
                        break;
                    }
                    StreamEvent::Cancelled { .. } => { stopped = true; break; }
                    StreamEvent::ToolCallDelta { .. } => {}
                }
            }
        }
    }
    drop(_cancel_guard);
    let (status, partial, client_stopped, summary) = if stopped {
        ("client_stopped", !text.is_empty(), true, "Playground stream stopped".into())
    } else if let Some(ref msg) = stream_err {
        let had = !text.is_empty() || !reasoning.is_empty();
        (if had { "partial_stream" } else { "failed" }, had, false, format!("Playground failed: {msg}"))
    } else if !saw_completed {
        let had = !text.is_empty() || !reasoning.is_empty();
        stream_err = Some("Pearl closed the stream before completion.".into());
        (if had { "partial_stream" } else { "failed" }, had, false, "Playground stream ended before completion".into())
    } else {
        ("completed", false, false, format!("Playground via Pearl {}", captured_profile.residency.label()))
    };
    let pre_charge_fail = !stopped
        && text.is_empty()
        && reasoning.is_empty()
        && stream_err_code.as_deref().is_some_and(is_pearl_pre_charge_code);
    if pre_charge_fail {
        release_pearl_chat_turn_pre_charge(&mut guard);
    } else {
        settle_pearl_turn_with_profile(
            &mut guard, &captured_profile, &pf.state, &model_id, served_host.as_deref(),
            request_id.as_deref(), norm_usage.as_ref(), status, partial, client_stopped, &summary,
        );
    }
    let _ = app.emit("cloak://pearl-state-updated", ());
    let validation = match (&schema_val, status) {
        (Some(schema), "completed") if !text.trim().is_empty() => match serde_json::from_str::<Value>(&text) {
            Ok(val) => Some(serde_json::to_value(validate_json_against_schema(&val, schema)).unwrap_or(Value::Null)),
            Err(e) => Some(json!({ "valid": false, "validatedBy": "Cloak", "errors": [format!("Invalid JSON: {e}")] })),
        },
        _ => None,
    };
    let snapshot = pearl_snapshot_json(rt)?;
    let _ = app.emit("cloak://pearl-stream", json!({ "runId": run_id, "kind": "done", "status": status }));
    Ok(json!({
        "runId": run_id, "status": status, "text": text, "reasoning": reasoning, "toolCalls": tool_calls,
        "servedHost": served_host, "requestId": request_id, "privacyMaskedCount": protected.masked_count,
        "validation": validation, "error": stream_err, "snapshot": snapshot,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{SecurityProfile, save_pearl_state};

    #[test]
    fn pearl_snapshot_reports_honest_posture_and_validates_custom_urls() {
        let dir = tempfile::tempdir().unwrap();
        let rt = CloakRuntime::open_in_dir(dir.path().join("data"), dir.path().join("home"));
        let snap = pearl_snapshot_json(&rt).unwrap();
        assert_eq!(snap["hasApiKey"], false);
        assert_eq!(snap["dashboardUrl"], PEARL_DASHBOARD_URL);
        assert_eq!(snap["state"]["profile"]["residency"], "global");
        assert!(validate_custom_base_url("http://127.0.0.1:8080/v1").is_err());
        assert!(validate_custom_base_url("https://eu-proxy.pearl.example.com/v1").is_ok());

        let mut st = PearlPersistedState::default();
        st.profile.residency = PearlResidency::EnterpriseEu;
        save_pearl_state(&rt.data_dir, &st).unwrap();
        let snap2 = pearl_snapshot_json(&rt).unwrap();
        assert_eq!(snap2["state"]["profile"]["residency"], "enterpriseEu");
        assert!(enforce_pearl_profile(SecurityProfile::LocalOnly).is_err());
        assert_eq!(
            https_host_of("https://inference-eu.pearlresearch.ai:8443/v1"),
            "inference-eu.pearlresearch.ai"
        );
        assert!(matches!(
            crate::platform_io::resolve_via_tor(true, &json!({ "viaTor": false }), "refused"),
            Err(AppError::SecurityProfileBlocked(_))
        ));
        sync_pearl_tor_setting(&rt.data_dir, true).unwrap();
        assert!(load_pearl_state(&rt.data_dir).profile.via_tor);
        sync_pearl_tor_setting(&rt.data_dir, false).unwrap();
        assert!(!load_pearl_state(&rt.data_dir).profile.via_tor);
        assert!(!is_tor_running(&rt));
        assert!(is_pearl_pre_charge_code("pearl_credit_exhausted"));
        assert!(is_pearl_pre_charge_code("pearl_spend_cap_exceeded"));
        assert!(!is_pearl_pre_charge_code("pearl_upstream_error"));

        let mut capped = load_pearl_state(&rt.data_dir);
        capped.profile.per_request_cap_micro_usd = 10_000;
        save_pearl_state(&rt.data_dir, &capped).unwrap();
        assert!(reserve_pearl_chat_turn(&rt.data_dir, "demo-model", 256).is_err());

        capped.profile.per_request_cap_micro_usd = 2_000_000;
        capped.profile.daily_spend_cap_micro_usd = 120_000;
        capped.profile.max_concurrency = 2;
        save_pearl_state(&rt.data_dir, &capped).unwrap();

        // B9 + §3: Concurrent in-flight reservations count against daily cap and reconcile exactly once.
        let mut g1 = Some(reserve_pearl_chat_turn(&rt.data_dir, "demo-model", 256).unwrap());
        let mut g2 = Some(reserve_pearl_chat_turn(&rt.data_dir, "demo-model", 256).unwrap());
        assert!(reserve_pearl_chat_turn(&rt.data_dir, "demo-model", 256).is_err());

        // Turn 2 fails pre-charge -> releases reservation with $0 charged.
        release_pearl_chat_turn_pre_charge(&mut g2);
        assert_eq!(
            pearl_active_spend_summary(&rt.data_dir, Utc::now()).in_flight_reserved_micro_usd,
            50_000
        );

        // Turn 1 settles without pricing/usage -> conservative fallback bills 50_000 once and redacts key.
        settle_pearl_chat_turn(
            &mut g1,
            &rt.data_dir,
            "demo-model",
            Some("inference-eu.pearlresearch.ai"),
            Some("req_123"),
            Some(&NormalizedTokenUsage {
                prompt_tokens: Some(120),
                completion_tokens: Some(80),
                ..Default::default()
            }),
            "completed",
            false,
            false,
            "Completed with leaked sk-prl-infapi-secret1234567890",
        );
        // Duplicate call is a no-op (exactly once).
        settle_pearl_chat_turn(
            &mut g1,
            &rt.data_dir,
            "demo-model",
            Some("inference-eu.pearlresearch.ai"),
            Some("req_123"),
            None,
            "completed",
            false,
            false,
            "Duplicate",
        );
        let after = load_pearl_state(&rt.data_dir);
        assert_eq!(after.recent_receipts.len(), 1);
        assert_eq!(after.settled_today_micro_usd(Utc::now()), 50_000);
        assert!(
            !after.recent_receipts[0]
                .redacted_summary
                .contains("sk-prl-infapi-")
        );

        // B9: Clearing receipts preserves durable daily spend!
        let (removed, cleared) =
            clear_pearl_receipts_preserving_spend(&rt.data_dir, Utc::now()).unwrap();
        assert_eq!(removed, 1);
        assert!(cleared.recent_receipts.is_empty());
        assert_eq!(cleared.settled_today_micro_usd(Utc::now()), 50_000);

        // B11: Delayed catalog commit preserves newer profile/spend and rejects obsolete residency/key.
        let snap_ok = parse_models_response(
            br#"{"data":[{"id":"pearl/eu-live"}]}"#,
            PearlResidency::EnterpriseEu,
            "inference-eu.pearlresearch.ai".into(),
            "fp1111222233".into(),
            Utc::now(),
        )
        .unwrap();
        let committed = commit_pearl_catalog_if_matching(
            &rt.data_dir,
            PearlResidency::EnterpriseEu,
            None,
            "fp1111222233",
            Some("fp1111222233"),
            snap_ok.clone(),
        )
        .unwrap();
        assert!(committed.committed && !committed.stale);
        assert_eq!(
            load_pearl_state(&rt.data_dir).settled_today_micro_usd(Utc::now()),
            50_000
        );
        let stale = commit_pearl_catalog_if_matching(
            &rt.data_dir,
            PearlResidency::Global,
            None,
            "fp1111222233",
            Some("fp1111222233"),
            snap_ok,
        )
        .unwrap();
        assert!(!stale.committed && stale.stale);

        // 10x parity: snapshot exposes 8 flagship coding agents, session spend, and telemetry.
        let snap3 = pearl_snapshot_json(&rt).unwrap();
        assert_eq!(snap3["codingAgents"].as_array().unwrap().len(), 8);
        assert_eq!(snap3["telemetry"]["totalReceiptCount"], 0);
        assert_eq!(snap3["sessionSpentMicroUsd"], 50_000);
        let reset = pearl_reset_session_spend(&rt.data_dir, Utc::now());
        assert_eq!(reset.session_settled_micro_usd, 0);
        assert_eq!(reset.settled_today_micro_usd, 50_000);

        // Watchdog #2 P1-1 & P1-2: pearl_rate_limited is pre-charge, watch cancel cannot lose wakeups, and guard cleans up on drop.
        assert!(is_pearl_pre_charge_code("pearl_rate_limited"));
        let (cg, rx) = ActiveCancelGuard::register(rt.data_dir.clone());
        assert!(!*rx.borrow());
        cancel_active_playground(&rt.data_dir);
        assert!(*rx.borrow());
        let (cg2, rx2) = ActiveCancelGuard::register(rt.data_dir.clone());
        assert!(!*rx2.borrow());
        drop(cg);
        assert!(active_playground_cancels().lock().unwrap().contains_key(&rt.data_dir));
        drop(cg2);
        assert!(!active_playground_cancels().lock().unwrap().contains_key(&rt.data_dir));
    }
}
