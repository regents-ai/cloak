//! Shared 6-tool `cloak_pearl_*` MCP tool definitions and dispatcher used by both
//! Rust `cloak-door/src/context_api.rs` and macOS `LocalContextAPI.swift` (via FFI).

use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::app_platform::mcp_tool_def;
use crate::integration_kit::{McpArgs, McpProp, McpToolSpec, build_mcp_tools};
use crate::privacy_shield::{PrivacyShield, PrivacyShieldPolicy};
use crate::security_profile::SecurityProfile;

use super::{
    PEARL_CODING_AGENTS, PEARL_DASHBOARD_URL, PearlError, PearlPersistedState,
    PearlSpendCapDecision, canonicalize_and_gate_tool_call, check_pearl_spend_cap,
    enforce_pearl_profile, load_pearl_state, pearl_active_spend_summary, preview_pearl_egress,
    resolve_model_strict, summarize_pearl_telemetry, validate_json_against_schema,
};

pub const PEARL_MCP_READ_TOOLS: &[&str] = &[
    "cloak_pearl_status", "cloak_pearl_list_models", "cloak_pearl_validate_json",
    "cloak_pearl_check_tool_call", "cloak_pearl_audit_receipts",
];

pub const PEARL_MCP_TOOLS: &[&str] = &[
    "cloak_pearl_status", "cloak_pearl_list_models", "cloak_pearl_validate_json",
    "cloak_pearl_check_tool_call", "cloak_pearl_propose_run", "cloak_pearl_audit_receipts",
];

pub struct PearlMcpDispatchContext<'a> {
    pub data_dir: &'a Path,
    pub security_profile: SecurityProfile,
    pub has_api_key: bool,
    pub is_remote_lease: bool,
    pub offline_session_enforced: bool,
    pub tor_running: bool,
}

struct Blocker {
    code: &'static str,
    summary: String,
    next: String,
    route: &'static str,
}

impl Blocker {
    fn as_action(&self, action: &'static str) -> Value {
        json!({
            "action": action, "blockerCode": self.code, "whoCanUnblock": "human",
            "nextStep": self.next, "uiRoute": self.route,
        })
    }
    fn as_json(&self) -> Value {
        json!({
            "code": self.code, "summary": self.summary, "whoCanUnblock": "human",
            "nextStep": self.next, "uiRoute": self.route,
        })
    }
}

pub fn evaluate_pearl_readiness(
    ctx: &PearlMcpDispatchContext<'_>,
    state: &PearlPersistedState,
    now: DateTime<Utc>,
) -> Value {
    let profile = &state.profile;
    let eff = if ctx.offline_session_enforced { SecurityProfile::LocalOnly } else { ctx.security_profile };
    let spend = pearl_active_spend_summary(ctx.data_dir, now);
    let mut blockers: Vec<Blocker> = Vec::new();
    let mut add = |code, summary: String, next: String, route| {
        blockers.push(Blocker { code, summary, next, route });
    };
    if ctx.offline_session_enforced {
        add("offline_blocked", "Strict Offline Session is active — Pearl cloud requests are paused.".into(),
            "End Offline Session in Cloak → Settings → General. Offline JSON and tool checks still work.".into(), "settings.general");
    } else if let Err(err) = enforce_pearl_profile(eff) {
        add("profile_blocked", err.to_string(),
            "Switch Security Profile to All modes (Cloud allowed) in Cloak → Settings → General.".into(), "settings.general");
    }
    if !ctx.has_api_key {
        add("api_key_missing", "No Pearl API key is saved in Cloak.".into(),
            format!("Create a prepaid USD key at {PEARL_DASHBOARD_URL} (no crypto) and save it in Cloak → Cloud → Pearl."), "cloud.pearl");
    }
    if let Err(err) = profile.resolved_base_url() {
        add("residency_invalid", err.to_string(),
            "Set a valid public HTTPS Enterprise URL or switch to Global / EU in Cloak → Cloud → Pearl.".into(), "cloud.pearl");
    }
    if profile.via_tor && !ctx.tor_running {
        add("tor_stopped", "Pearl is set to route through Tor, and Tor is stopped.".into(),
            "Start Tor in Cloak or switch Pearl to Direct HTTPS in Cloak → Cloud → Pearl.".into(), "cloud.pearl");
    }
    let models = state.cached_catalog.as_ref().map_or(&[][..], |c| c.models.as_slice());
    if models.is_empty() {
        add("catalog_empty", "No live Pearl models are cached yet.".into(),
            "Open Cloak → Cloud → Pearl and click Refresh Models (GET /models) to load live models.".into(), "cloud.pearl");
    } else {
        let sel = profile.selected_model_id.as_deref().map(str::trim).unwrap_or("");
        if sel.is_empty() {
            add("model_unselected", "No Pearl model is selected yet (explicit selection required; zero fallback).".into(),
                "Pick a model in Cloak → Cloud → Pearl or pass an explicit model ID from cloak_pearl_list_models.".into(), "cloud.pearl");
        } else if !models.iter().any(|m| m.id == sel) {
            add("model_not_in_catalog", format!("Selected model '{sel}' is no longer in Pearl's live catalog."),
                "Choose a currently available model in Cloak → Cloud → Pearl (zero silent fallback).".into(), "cloud.pearl");
        }
    }
    if profile.daily_spend_cap_micro_usd > 0
        && spend.effective_today_micro_usd >= profile.daily_spend_cap_micro_usd
    {
        add("spend_cap_reached", "Local daily Pearl spend cap has been reached for today (UTC).".into(),
            "Raise the local Daily Cap in Cloak → Cloud → Pearl or wait for the UTC midnight reset.".into(), "cloud.pearl");
    }

    let refresh_blk = blockers.iter().find(|b| {
        matches!(b.code, "offline_blocked" | "profile_blocked" | "api_key_missing" | "residency_invalid" | "tor_stopped")
    });
    let primary = blockers.first();
    let propose_blk = blockers.iter().find(|b| !matches!(b.code, "model_unselected" | "model_not_in_catalog"));
    let mut callable = vec![
        "cloak_pearl_status", "cloak_pearl_validate_json",
        "cloak_pearl_check_tool_call", "cloak_pearl_audit_receipts",
    ];
    if !models.is_empty() { callable.push("cloak_pearl_list_models"); }
    if propose_blk.is_none() && !ctx.is_remote_lease { callable.push("cloak_pearl_propose_run"); }

    let mut blocked_actions: Vec<Value> = Vec::new();
    if let Some(b) = refresh_blk { blocked_actions.push(b.as_action("refresh_models")); }
    if models.is_empty()
        && let Some(b) = refresh_blk.or_else(|| blockers.iter().find(|b| b.code == "catalog_empty"))
    {
        blocked_actions.push(b.as_action("cloak_pearl_list_models"));
    }
    if ctx.is_remote_lease {
        blocked_actions.push(Blocker {
            code: "remote_lease_read_only", summary: String::new(), route: "cloud.pearl",
            next: "Pearl run proposals are local-only; use offline read/validation tools over remote leases.".into(),
        }.as_action("cloak_pearl_propose_run"));
    } else if let Some(b) = propose_blk {
        blocked_actions.push(b.as_action("cloak_pearl_propose_run"));
    }
    if let Some(b) = primary { blocked_actions.push(b.as_action("chat_inference")); }

    json!({
        "state": primary.map_or("ready", |b| b.code),
        "readyForInference": blockers.is_empty(),
        "readyForCatalogRefresh": refresh_blk.is_none(),
        "summary": primary.map_or_else(|| "Pearl is ready for live inference.".into(), |b| b.summary.clone()),
        "whoCanUnblock": if primary.is_some() { "human" } else { "none" },
        "nextStep": primary.map_or_else(|| "Select or pass a live Pearl model ID to run inference.".into(), |b| b.next.clone()),
        "uiRoute": primary.map_or("cloud.pearl", |b| b.route),
        "dashboardUrl": PEARL_DASHBOARD_URL,
        "blockers": blockers.iter().map(Blocker::as_json).collect::<Vec<_>>(),
        "actionGraph": { "callableNow": callable, "blockedActions": blocked_actions },
    })
}

pub fn pearl_mcp_tool_definitions() -> Vec<Value> {
    let mut defs = build_mcp_tools(&[
        McpToolSpec::strict(
            "cloak_pearl_status",
            "Inspect Pearl connection posture, residency, Store prompts declaration, spend caps, and action graph.",
            &[], &[],
        ),
        McpToolSpec::strict(
            "cloak_pearl_list_models",
            "List dynamic Pearl models from the cached live GET /models catalog with search and capability filter.",
            &[
                McpProp::str("query", "Optional case-insensitive substring filter on model ID."),
                McpProp::str("capability", "Filter: chat, completions, vision, tools, reasoning, structuredJson."),
            ], &[],
        ),
    ]);
    defs.push(mcp_tool_def(
        "cloak_pearl_validate_json",
        "Locally validate a JSON payload against a bounded JSON Schema (returns 'validated by Cloak').",
        json!({
            "candidate": {"description": "JSON value (or JSON-encoded string) to validate."},
            "schema": {"type": "object", "description": "JSON Schema object (max depth 32, bounded regex patterns)."}
        }),
        &["candidate", "schema"], true,
    ));
    defs.extend(build_mcp_tools(&[
        McpToolSpec::strict(
            "cloak_pearl_check_tool_call",
            "Canonicalize, schema-check, secret-scan, and risk-gate a proposed Pearl tool call before execution.",
            &[
                McpProp::str_plain("name"),
                McpProp::str("arguments", "JSON-encoded tool call arguments."),
                McpProp::obj("schema", "Optional JSON Schema for tool arguments."),
            ], &["name", "arguments"],
        ),
        McpToolSpec::strict(
            "cloak_pearl_propose_run",
            "Validate a proposed Pearl run against catalog, residency, profile, Tor, Privacy Shield, and spend caps.",
            &[McpProp::str_plain("model"), McpProp::str_plain("prompt"), McpProp::int_min("estimated_micro_usd", 0, None)],
            &["model", "prompt"],
        ),
        McpToolSpec::strict(
            "cloak_pearl_audit_receipts",
            "Return recent redacted Pearl usage receipts and today's estimated spend.",
            &[McpProp::int("limit", "Max receipts to return (1..100, default 20).")], &[],
        ),
    ]));
    defs
}

pub fn dispatch_pearl_mcp_tool(
    ctx: &PearlMcpDispatchContext<'_>,
    name: &str,
    args: &Value,
) -> Result<Value, PearlError> {
    if ctx.offline_session_enforced && (ctx.is_remote_lease || name == "cloak_pearl_propose_run") {
        return Err(PearlError::NetworkGateBlocked(
            "Strict Offline Session blocks Pearl cloud runs and remote MCP access.".into(),
        ));
    }
    let state = load_pearl_state(ctx.data_dir);
    let profile = &state.profile;
    let eff = if ctx.offline_session_enforced { SecurityProfile::LocalOnly } else { ctx.security_profile };
    let now = Utc::now();
    let readiness = evaluate_pearl_readiness(ctx, &state, now);
    let a = McpArgs(args);

    match name {
        "cloak_pearl_status" => {
            let spend = pearl_active_spend_summary(ctx.data_dir, now);
            let daily_rem = (profile.daily_spend_cap_micro_usd > 0)
                .then(|| profile.daily_spend_cap_micro_usd.saturating_sub(spend.effective_today_micro_usd));
            let sel_ok = profile.selected_model_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                .is_some_and(|sel| state.cached_catalog.as_ref().is_some_and(|c| c.models.iter().any(|m| m.id == sel)));
            let agents: Vec<Value> = PEARL_CODING_AGENTS.iter().map(|(id, n, _)| json!({ "id": id, "name": n })).collect();
            Ok(json!({
                "provider": "pearl", "offlineSessionEnforced": ctx.offline_session_enforced,
                "allowedBySecurityProfile": !ctx.offline_session_enforced && enforce_pearl_profile(eff).is_ok(),
                "securityProfile": eff.as_str(), "hasApiKey": ctx.has_api_key,
                "residency": profile.residency, "residencyLabel": profile.residency.label(),
                "residencyValid": profile.resolved_base_url().is_ok(), "resolvedBaseUrl": profile.resolved_base_url().ok(),
                "storePrompts": profile.store_prompts, "storePromptsNotice": profile.store_prompts.honesty_label(),
                "dashboardUrl": PEARL_DASHBOARD_URL, "viaTor": profile.via_tor, "torRunning": ctx.tor_running,
                "selectedModelId": profile.selected_model_id, "selectedModelAvailable": sel_ok,
                "cachedModelCount": state.cached_catalog.as_ref().map_or(0, |c| c.models.len()),
                "spentTodayMicroUsd": spend.settled_today_micro_usd, "inFlightReservedMicroUsd": spend.in_flight_reserved_micro_usd,
                "sessionSpentMicroUsd": spend.session_settled_micro_usd, "sessionEffectiveMicroUsd": spend.session_effective_micro_usd,
                "dailySpendCapMicroUsd": profile.daily_spend_cap_micro_usd, "dailyRemainingMicroUsd": daily_rem,
                "perRequestCapMicroUsd": profile.per_request_cap_micro_usd, "sessionSpendCapMicroUsd": profile.session_spend_cap_micro_usd,
                "maxConcurrency": profile.effective_concurrency(), "telemetry": summarize_pearl_telemetry(&state),
                "codingAgents": agents, "quarantinedCorruptPath": state.quarantined_corrupt_path,
                "readiness": readiness, "actionGraph": readiness["actionGraph"],
            }))
        }
        "cloak_pearl_list_models" => {
            let q = a.opt_str("query").map(str::to_ascii_lowercase).unwrap_or_default();
            let cap = a.opt_str("capability").map(str::to_ascii_lowercase);
            let Some(snap) = state.cached_catalog else {
                let fallback = "No cached Pearl catalog yet. Connect and refresh GET /models first.";
                return Ok(json!({
                    "models": [], "cached": false, "message": readiness["nextStep"].as_str().unwrap_or(fallback),
                    "readinessState": readiness["state"], "whoCanUnblock": readiness["whoCanUnblock"],
                    "nextStep": readiness["nextStep"], "uiRoute": readiness["uiRoute"],
                    "dashboardUrl": PEARL_DASHBOARD_URL, "actionGraph": readiness["actionGraph"],
                }));
            };
            let filtered: Vec<_> = snap.models.iter().filter(|m| {
                (q.is_empty() || m.id.to_ascii_lowercase().contains(&q))
                    && cap.as_deref().is_none_or(|c| m.capabilities.iter().any(|mc| format!("{mc:?}").to_ascii_lowercase() == c))
            }).cloned().collect();
            Ok(json!({
                "cached": true, "residency": snap.residency, "endpointOrigin": snap.endpoint_origin,
                "fetchedAt": snap.fetched_at, "totalCachedCount": snap.models.len(),
                "count": filtered.len(), "models": filtered,
            }))
        }
        "cloak_pearl_validate_json" => {
            let schema = args.get("schema").ok_or_else(|| PearlError::BadRequest("Missing 'schema' object.".into()))?;
            let cand_val = match args.get("candidate").ok_or_else(|| PearlError::BadRequest("Missing 'candidate'.".into()))? {
                Value::String(s) => serde_json::from_str::<Value>(s)
                    .map_err(|e| PearlError::SchemaInvalid(format!("Invalid JSON string: {e}")))?,
                other => other.clone(),
            };
            serde_json::to_value(validate_json_against_schema(&cand_val, schema)).map_err(|e| PearlError::Storage(e.to_string()))
        }
        "cloak_pearl_check_tool_call" => {
            let tool_name = a.opt_str_raw("name").ok_or_else(|| PearlError::BadRequest("Missing 'name' string.".into()))?;
            let tool_args = a.opt_str_raw("arguments").unwrap_or("{}");
            serde_json::to_value(canonicalize_and_gate_tool_call(tool_name, tool_args, args.get("schema")))
                .map_err(|e| PearlError::Storage(e.to_string()))
        }
        "cloak_pearl_propose_run" => {
            enforce_pearl_profile(eff)?;
            if !ctx.has_api_key { return Err(PearlError::NotConfigured); }
            let base = profile.resolved_base_url()?;
            if profile.via_tor && !ctx.tor_running { return Err(PearlError::TorRequired); }
            let model = a.opt_str("model").ok_or_else(|| {
                PearlError::BadRequest("Specify an explicit Pearl model ID from cloak_pearl_list_models.".into())
            })?;
            let prompt = a.opt_str_raw("prompt").unwrap_or("");
            let secrets = PrivacyShield::detect_secrets(prompt);
            if !secrets.is_empty() {
                let kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect();
                return Err(PearlError::BadRequest(format!("Privacy Shield blocked detected secret(s): {}.", kinds.join(", "))));
            }
            let snap = state.cached_catalog.as_ref().ok_or_else(|| {
                PearlError::ModelNotFound(format!("{model} (no live Pearl catalog cached yet — refresh GET /models first)"))
            })?;
            let rec = resolve_model_strict(snap, model)?;
            let est = a.opt_u64("estimated_micro_usd").unwrap_or(50_000);
            let spend = pearl_active_spend_summary(ctx.data_dir, now);
            let cap_decision = check_pearl_spend_cap(profile, spend.effective_today_micro_usd, est);
            if let PearlSpendCapDecision::Blocked { reason } = cap_decision {
                return Err(PearlError::SpendCapExceeded(reason));
            }
            let preview = preview_pearl_egress(&state, Some(&rec.id), "", prompt, &PrivacyShieldPolicy::default());
            Ok(json!({
                "status": "pendingHumanApproval", "requiresOwnerAuth": ctx.is_remote_lease || est >= 500_000,
                "model": rec.id, "residency": profile.residency, "residencyHost": preview.residency_host,
                "viaTor": profile.via_tor, "transportLabel": preview.transport_label,
                "privacyMaskedCount": preview.masked_pii_count,
                "estimatedCachedSavingsPct": preview.estimated_cached_savings_pct,
                "localAiCostMicroUsd": 0, "endpoint": format!("{base}/chat/completions"),
                "storePromptsNotice": profile.store_prompts.honesty_label(),
                "estimatedMicroUsd": est, "capDecision": cap_decision,
            }))
        }
        "cloak_pearl_audit_receipts" => {
            let limit = a.clamped_usize("limit", 20, 1, 100);
            let spend = pearl_active_spend_summary(ctx.data_dir, now);
            let custom = profile.custom_base_url.as_deref();
            let items: Vec<Value> = state.recent_receipts.iter().take(limit).filter_map(|r| {
                let mut v = serde_json::to_value(r).ok()?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("residencyVerified".into(), json!(r.residency_verified(custom)));
                    obj.insert("transportLabel".into(), json!(r.transport_label()));
                }
                Some(v)
            }).collect();
            Ok(json!({
                "spentTodayMicroUsd": spend.settled_today_micro_usd, "inFlightReservedMicroUsd": spend.in_flight_reserved_micro_usd,
                "effectiveTodayMicroUsd": spend.effective_today_micro_usd, "sessionSpentMicroUsd": spend.session_settled_micro_usd,
                "sessionEffectiveMicroUsd": spend.session_effective_micro_usd, "dailySpendCapMicroUsd": profile.daily_spend_cap_micro_usd,
                "sessionSpendCapMicroUsd": profile.session_spend_cap_micro_usd, "telemetry": summarize_pearl_telemetry(&state),
                "count": items.len(), "receipts": items,
            }))
        }
        _ => Err(PearlError::BadRequest(format!("Unknown Pearl MCP tool '{name}'."))),
    }
}
