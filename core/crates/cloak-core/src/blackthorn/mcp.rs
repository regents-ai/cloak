//! Shared 5-tool `cloak_blackthorn_*` MCP definitions and dispatcher for both
//! Rust `cloak-door/src/context_api.rs` and macOS `LocalContextAPI.swift` (via FFI).

use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::app_platform::validate_remote_domain_mcp_call;
use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile;

use super::{
    BLACKTHORN_CVM_MAX_CONTEXT_TOKENS, BLACKTHORN_DIRECT_CVM_BASE_URL, BLACKTHORN_DOCS_URL,
    BLACKTHORN_HOST, BLACKTHORN_MAX_CONTEXT_TOKENS, BLACKTHORN_PORTAL_URL,
    BLACKTHORN_TRANSPARENCY_REPO_URL, BlackthornConnectionMode, BlackthornError,
    BlackthornPersistedState, blackthorn_active_spend_summary, blackthorn_bridge_base_url,
    detect_blackthorn_cli_in, enforce_blackthorn_network_allowed, is_blackthorn_cvm_model,
    known_blackthorn_models, load_blackthorn_state, verify_policy_against_transparency,
};

pub const BLACKTHORN_MCP_READ_TOOLS: &[&str] = &[
    "cloak_blackthorn_status",
    "cloak_blackthorn_list_models",
    "cloak_blackthorn_quote",
    "cloak_blackthorn_verify",
    "cloak_blackthorn_audit_receipts",
];

pub const BLACKTHORN_MCP_TOOLS: &[&str] = BLACKTHORN_MCP_READ_TOOLS;

pub struct BlackthornMcpDispatchContext<'a> {
    pub data_dir: &'a Path,
    pub security_profile: SecurityProfile,
    pub has_api_key: bool,
    pub is_remote_lease: bool,
    pub offline_session_enforced: bool,
    pub tor_running: bool,
}

pub fn evaluate_blackthorn_readiness(
    ctx: &BlackthornMcpDispatchContext<'_>,
    state: &BlackthornPersistedState,
    now: DateTime<Utc>,
) -> Value {
    let eff = if ctx.offline_session_enforced {
        SecurityProfile::LocalOnly
    } else {
        ctx.security_profile
    };
    let spend = blackthorn_active_spend_summary(state, now);
    let cli = detect_blackthorn_cli_in(Some(ctx.data_dir));
    let mut blockers: Vec<Value> = Vec::new();
    let mut push_blk = |code: &str, summary: String, next: String, route: &str| {
        blockers.push(json!({
            "code": code,
            "summary": summary,
            "whoCanUnblock": "human",
            "nextStep": next,
            "uiRoute": route,
        }));
    };

    if ctx.offline_session_enforced {
        push_blk(
            "offline_blocked",
            "Offline Session is active — Arcium Blackthorn cloud requests are paused.".into(),
            "End Offline Session in Cloak -> Settings -> General.".into(),
            "settings.general",
        );
    } else if let Err(err) = enforce_blackthorn_network_allowed(eff, false) {
        push_blk(
            "profile_blocked",
            err.to_string(),
            "Switch Allowed connections to Cloud allowed in Cloak -> Settings -> General.".into(),
            "settings.general",
        );
    }
    let direct_cvm = state.config.connection_mode == BlackthornConnectionMode::DirectCvm;
    if !ctx.has_api_key && (direct_cvm || state.last_bridge_models.is_empty()) {
        push_blk(
            "api_key_missing",
            "No Arcium Blackthorn API key is saved in Cloak.".into(),
            if direct_cvm {
                "Save an API key in Cloud AI -> Blackthorn to call Direct CVM models.".into()
            } else {
                "Save an API key in Cloud AI -> Blackthorn or sign in with `blackthorn login`."
                    .into()
            },
            "cloud.blackthorn",
        );
    }
    if state.config.via_tor_attestation && !ctx.tor_running {
        push_blk(
            "tor_stopped",
            "Tor is enabled for Blackthorn, and Tor is stopped.".into(),
            "Start Tor in Cloak or disable Tor for Blackthorn in Cloud AI -> Blackthorn.".into(),
            "cloud.blackthorn",
        );
    }
    if !direct_cvm
        && state.config.require_verified_attestation
        && !state.last_attestation.as_ref().is_some_and(|a| a.verified)
    {
        push_blk(
            "attestation_unverified",
            "Blackthorn GPU-CC + 3-party MPC policy has not been verified yet.".into(),
            "Select Check Policy in Cloud AI -> Blackthorn to verify the policy and its Sigstore proof.".into(),
            "cloud.blackthorn",
        );
    }
    if state.config.daily_spend_cap_micro_usd > 0
        && spend.settled_today_micro_usd >= state.config.daily_spend_cap_micro_usd
    {
        push_blk(
            "spend_cap_reached",
            "Local daily Blackthorn spend cap has been reached for today (UTC).".into(),
            "Raise the local Daily Cap in Cloud AI -> Blackthorn or wait for UTC midnight reset."
                .into(),
            "cloud.blackthorn",
        );
    }

    let primary = blockers.first();
    json!({
        "state": primary.and_then(|b| b.get("code")).and_then(Value::as_str).unwrap_or("ready"),
        "readyForInference": blockers.is_empty(),
        "connectionMode": state.config.connection_mode.as_str(),
        "cliInstalled": cli.installed,
        "cliVersion": cli.version,
        "cliPlatformNote": cli.platform_note,
        "directCvmBaseUrl": BLACKTHORN_DIRECT_CVM_BASE_URL,
        "bridgeBaseUrl": blackthorn_bridge_base_url(state.config.bridge_port),
        "portalUrl": BLACKTHORN_PORTAL_URL,
        "docsUrl": BLACKTHORN_DOCS_URL,
        "transparencyRepoUrl": BLACKTHORN_TRANSPARENCY_REPO_URL,
        "blockers": blockers,
        "callableNow": BLACKTHORN_MCP_READ_TOOLS,
    })
}

fn tool_def(name: &str, desc: &str, required: &[&str], props: Value) -> Value {
    crate::app_platform::mcp_tool_def(name, desc, props, required, true)
}

pub fn blackthorn_mcp_tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "cloak_blackthorn_status",
            "Inspect Arcium Blackthorn posture, GPU-only MPC/CC attestation state, local blackthorn serve bridge, and daily spend caps.",
            &[],
            json!({}),
        ),
        tool_def(
            "cloak_blackthorn_list_models",
            concat!(
                "List verified Arcium Blackthorn confidential GPU models, ",
                "weights SHA-256 tree digests, context limits, and live bridge models.",
            ),
            &[],
            json!({}),
        ),
        tool_def(
            "cloak_blackthorn_quote",
            concat!(
                "Run a zero-spend pre-flight quote and Privacy Shield check for a ",
                "Blackthorn prompt (context fit, text-only check, and local cap).",
            ),
            &["prompt"],
            json!({
                "prompt": {"type": "string", "description": "Prompt text to inspect without sending."},
                "model": {"type": "string", "description": "Optional Blackthorn model ID."},
                "max_output_tokens": {"type": "integer", "description": "Requested max output tokens."}
            }),
        ),
        tool_def(
            "cloak_blackthorn_verify",
            concat!(
                "Inspect the cached GPU-only MPC/CC attestation bundle or ",
                "verify a policy text against a transparency statement.",
            ),
            &[],
            json!({
                "policy_txt": {"type": "string", "description": "Optional raw /v1/attestation/policy text to verify locally."},
                "statement_json": {"type": "string", "description": "Optional blackthorn-transparency statement.json content."},
                "sigstore_json": {"type": "string", "description": "Optional statement.sigstore.json content."}
            }),
        ),
        tool_def(
            "cloak_blackthorn_audit_receipts",
            "Return recent redacted Blackthorn GPU-CC/MPC inference receipts and durable daily spend totals.",
            &[],
            json!({
                "limit": {"type": "integer", "description": "Max receipts to return (1..100, default 20)."}
            }),
        ),
    ]
}

pub fn dispatch_blackthorn_mcp_tool(
    ctx: &BlackthornMcpDispatchContext<'_>,
    name: &str,
    args: &Value,
) -> Result<Value, BlackthornError> {
    if ctx.is_remote_lease
        && let Err((_, _, msg)) = validate_remote_domain_mcp_call(
            name,
            true,
            Some(ctx.security_profile),
            ctx.offline_session_enforced,
        )
    {
        return Err(if ctx.offline_session_enforced {
            BlackthornError::OfflineBlocked(msg)
        } else {
            BlackthornError::ProfileBlocked(msg)
        });
    }
    let state = load_blackthorn_state(ctx.data_dir);
    let now = Utc::now();
    let spend = blackthorn_active_spend_summary(&state, now);
    let readiness = evaluate_blackthorn_readiness(ctx, &state, now);

    match name {
        "cloak_blackthorn_status" => Ok(json!({
            "provider": "blackthorn",
            "displayName": "Arcium Blackthorn",
            "connectionMode": state.config.connection_mode.as_str(),
            "cpuTeeInTrustChain": state.config.connection_mode == BlackthornConnectionMode::DirectCvm,
            "host": state.config.attestation_host,
            "directCvmBaseUrl": BLACKTHORN_DIRECT_CVM_BASE_URL,
            "bridgeBaseUrl": blackthorn_bridge_base_url(state.config.bridge_port),
            "bridgePort": state.config.bridge_port,
            "selectedModelId": state.config.selected_model_id,
            "hasApiKey": ctx.has_api_key,
            "offlineSessionEnforced": ctx.offline_session_enforced,
            "securityProfile": ctx.security_profile.as_str(),
            "viaTorAttestation": state.config.via_tor_attestation,
            "requireVerifiedAttestation": state.config.require_verified_attestation,
            "lastAttestation": state.last_attestation,
            "lastCvmAttestation": state.last_cvm_attestation,
            "lastCvmModels": state.last_cvm_models,
            "lastBridgeModels": state.last_bridge_models,
            "lastBridgeCheckedAt": state.last_bridge_checked_at,
            "spend": spend,
            "readiness": readiness,
        })),
        "cloak_blackthorn_list_models" => Ok(json!({
            "provider": "blackthorn",
            "connectionMode": state.config.connection_mode.as_str(),
            "selectedModelId": state.config.selected_model_id,
            "liveCvmModels": state.last_cvm_models,
            "liveBridgeModels": state.last_bridge_models,
            "knownModels": known_blackthorn_models(),
            "apiConstraints": {
                "sealedMaxContextTokens": BLACKTHORN_MAX_CONTEXT_TOKENS,
                "cvmMaxContextTokens": BLACKTHORN_CVM_MAX_CONTEXT_TOKENS,
                "cvmSupportsVision": true,
                "cvmSupportsLogprobs": true,
                "sealedTextOnly": true,
                "supportsStreaming": true,
                "supportsTools": true,
                "supportsGpuPrefixCache": true
            }
        })),
        "cloak_blackthorn_quote" => {
            const MAX_QUOTE_PROMPT_BYTES: usize = 512 * 1024;
            let prompt = args.get("prompt").and_then(Value::as_str).ok_or_else(|| {
                BlackthornError::InvalidRequest("Missing required `prompt`.".into())
            })?;
            if prompt.len() > MAX_QUOTE_PROMPT_BYTES {
                return Err(BlackthornError::InvalidRequest(
                    "Prompt exceeds 512 KiB quote inspection limit.".into(),
                ));
            }
            let model = args
                .get("model")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&state.config.selected_model_id);
            let max_out = args
                .get("max_output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(4_096);
            let est_input_tokens = ((prompt.chars().count() as u64) / 4).max(1);
            let total_tokens = est_input_tokens.saturating_add(max_out);
            let context_limit = if is_blackthorn_cvm_model(model) {
                BLACKTHORN_CVM_MAX_CONTEXT_TOKENS
            } else {
                BLACKTHORN_MAX_CONTEXT_TOKENS
            };
            let fits_context = total_tokens <= context_limit;
            let secrets = PrivacyShield::detect_secrets(prompt);
            let secret_kinds: Vec<String> = secrets.iter().map(|s| s.kind.clone()).collect();
            let cap_ok = state.config.daily_spend_cap_micro_usd == 0
                || spend.settled_today_micro_usd < state.config.daily_spend_cap_micro_usd;
            Ok(json!({
                "provider": "blackthorn",
                "connectionMode": state.config.connection_mode.as_str(),
                "model": model,
                "estimatedInputTokens": est_input_tokens,
                "maxOutputTokens": max_out,
                "estimatedTotalTokens": total_tokens,
                "contextLimitTokens": context_limit,
                "fitsContext": fits_context,
                "secretsDetected": secrets.len(),
                "secretKinds": secret_kinds,
                "dailyCapAllows": cap_ok,
                "attestationVerified": state.last_attestation.as_ref().is_some_and(|a| a.verified),
                "zeroSpendQuote": true,
                "readinessState": readiness["state"],
            }))
        }
        "cloak_blackthorn_verify" => {
            if let (Some(policy_txt), Some(stmt_json)) = (
                args.get("policy_txt").and_then(Value::as_str),
                args.get("statement_json").and_then(Value::as_str),
            ) {
                let sigstore = args.get("sigstore_json").and_then(Value::as_str);
                let bundle = verify_policy_against_transparency(
                    policy_txt,
                    stmt_json,
                    sigstore,
                    BLACKTHORN_HOST,
                    None,
                    false,
                    now.to_rfc3339(),
                )?;
                return Ok(json!({ "source": "inline_verified", "attestation": bundle }));
            }
            Ok(json!({
                "source": "cached",
                "attestation": state.last_attestation,
                "transparencyRepoUrl": BLACKTHORN_TRANSPARENCY_REPO_URL,
                "docsUrl": BLACKTHORN_DOCS_URL,
                "note": concat!(
                    "Use Cloud AI -> Blackthorn -> Check Policy to verify the signed release statement ",
                    "and Rekor proof. Run `blackthorn verify` for hardware checks."
                )
            }))
        }
        "cloak_blackthorn_audit_receipts" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 100) as usize;
            let slice: Vec<_> = state.receipts.iter().take(limit).cloned().collect();
            Ok(json!({
                "provider": "blackthorn",
                "count": slice.len(),
                "totalStoredReceipts": state.receipts.len(),
                "spend": spend,
                "receipts": slice,
            }))
        }
        other => Err(BlackthornError::InvalidRequest(format!(
            "Unknown Blackthorn MCP tool '{other}'."
        ))),
    }
}
