//! Six policy-gated `cloak_arkhai_*` MCP tools for local and remote coding agents.

use std::path::Path;

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage,
};
use crate::arkhai::{
    ARKHAI_SIMULATION_HONESTY_NOTICE, ArbiterKind, ArkhaiError, ArkhaiGpu, ArkhaiJournal,
    ComputeIntentRequest, CreateDealRequest, arkhai_live_policy_snapshot, build_deal_receipt,
    evaluate_arkhai_network_posture, evaluate_hardware_probe, extract_and_scrub_quotes,
    evaluate_arkhai_network_posture_with_tor, route_with_posture,
};
use crate::security_profile::SecurityProfile;
use crate::taskmarket::{scan_brief_for_prompt_injection, scan_for_disclosure};

#[derive(Debug, Clone, Default)]
pub struct ArkhaiMcpContext {
    pub caller_label: Option<String>,
    pub is_remote: bool,
    pub security_profile: Option<SecurityProfile>,
    pub offline_session_enforced: Option<bool>,
    pub has_tor_socket: bool,
    pub private_terms: Vec<String>,
    pub private_corpus: Vec<(String, String)>,
}

fn map_err(err: ArkhaiError) -> (u16, &'static str, String) {
    let code = err.code();
    let st = match code {
        "disclosure_blocked" | "prompt_injection_blocked" | "network_gate_blocked" | "unpinned_contract" | "approval_required" => 403,
        "not_found" => 404,
        _ => 400,
    };
    (st, code, err.to_string())
}

fn tool_def(name: &str, desc: &str, fields: &[(&str, &str)], required: &[&str]) -> Value {
    crate::app_platform::mcp_typed_tool_def(name, desc, fields, required, false)
}

pub fn arkhai_mcp_tool_definitions() -> Vec<Value> {
    vec![
        tool_def("cloak_arkhai_compare_quotes", "Extract, disclosure-scrub, and rank up to 3 Arkhai SCM GPU quotes locally.", &[("rawQuotes", "string"), ("gpu", "string"), ("count", "integer"), ("hours", "integer")], &["rawQuotes"]),
        tool_def("cloak_arkhai_route_intent", "Score Local Apple Silicon ($0) vs Private Cloud vs Antseed vs Arkhai SCM.", &[("workloadLabel", "string"), ("requiredVramGb", "integer"), ("hours", "integer"), ("maxBudgetCents", "integer"), ("preferPrivateWeights", "boolean"), ("needsDedicatedVm", "boolean")], &["requiredVramGb", "hours"]),
        tool_def("cloak_arkhai_propose_deal", "Queue an Alkahest escrow proposal with JCS digests for Touch ID review (zero spend).", &[("reference", "string"), ("gpu", "string"), ("gpuCount", "integer"), ("hours", "integer"), ("hourlyVmCents", "integer"), ("feesCents", "integer"), ("rationale", "string")], &["reference", "gpu", "gpuCount", "hours", "hourlyVmCents"]),
        tool_def("cloak_arkhai_verify_hardware", "Verify an nvidia-smi or JSON hardware probe against a staged deal (read-only).", &[("dealId", "string"), ("rawText", "string"), ("gpuModel", "string"), ("gpuCount", "integer"), ("vramGbPerGpu", "integer"), ("eccEnabled", "boolean")], &["dealId"]),
        tool_def(
            "cloak_arkhai_deal_status",
            "Read active Arkhai deals, proposals, posture, and actionGraph (next human step; zero wallet balance access).",
            &[],
            &[],
        ),
        tool_def(
            "cloak_arkhai_fetch_live_listings",
            "Find compute and API credit offers on owner-configured registries over HTTPS or Tor.",
            &[("defaultHours", "integer"), ("forceRefresh", "boolean"), ("registryUrl", "string"),
              ("domain", "string"), ("gpuModel", "string"), ("offeringMode", "string"), ("mechanism", "string"),
              ("region", "string"), ("maxAskingRate", "string")], &[],
        ),
    ]
}

fn to_json<T: serde::Serialize>(v: T) -> Result<Value, (u16, &'static str, String)> {
    serde_json::to_value(v).map_err(|e| (500, "serialize", e.to_string()))
}

pub fn dispatch_arkhai_mcp_tool_with_context(
    data_dir: &Path, name: &str, args: &Value, ctx: &ArkhaiMcpContext,
) -> Result<Value, (u16, &'static str, String)> {
    dispatch_arkhai_mcp_tool_with_tor(data_dir, name, args, ctx, None)
}

pub fn dispatch_arkhai_mcp_tool_with_tor(
    data_dir: &Path, name: &str, args: &Value, ctx: &ArkhaiMcpContext, tor_socks_proxy: Option<&str>,
) -> Result<Value, (u16, &'static str, String)> {
    let profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let offline = ctx.offline_session_enforced.unwrap_or(false);
    if ctx.is_remote && (offline || profile != SecurityProfile::PrivateCloud) {
        return Err((
            403,
            "network_gate_blocked",
            "Remote Arkhai MCP requires Private Cloud (blocked in Local-only, Anon Cloud, or Offline Session).".into(),
        ));
    }
    let posture = if tor_socks_proxy.is_some() {
        evaluate_arkhai_network_posture_with_tor(profile, offline, tor_socks_proxy)
    } else {
        evaluate_arkhai_network_posture(profile, offline, ctx.has_tor_socket)
    };
    let now = Utc::now();
    let s_req = |k: &str| args.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or_else(|| (400u16, "invalid_input", format!("{k} is required")));
    let u_req = |k: &str| args.get(k).and_then(Value::as_u64).ok_or_else(|| (400u16, "invalid_input", format!("{k} is required")));
    match name {
        "cloak_arkhai_compare_quotes" => {
            let gpu = args.get("gpu").and_then(Value::as_str).and_then(ArkhaiGpu::parse_case_insensitive).unwrap_or(ArkhaiGpu::H200);
            let res = extract_and_scrub_quotes(
                s_req("rawQuotes")?, gpu,
                args.get("count").and_then(Value::as_u64).unwrap_or(1).clamp(1, 999) as u32,
                args.get("hours").and_then(Value::as_u64).unwrap_or(4).clamp(1, 9_999) as u32,
                now, &ctx.private_terms, &ctx.private_corpus,
            ).map_err(map_err)?;
            if res.injection_flagged { return Err(map_err(ArkhaiError::coded("prompt_injection_blocked", res.injection_reasons.join("; ")))); }
            if res.disclosure_blocked { return Err(map_err(ArkhaiError::coded("disclosure_blocked", res.disclosure_findings.join("; ")))); }
            to_json(res)
        }
        "cloak_arkhai_route_intent" => to_json(route_with_posture(&ComputeIntentRequest {
            workload_label: args.get("workloadLabel").and_then(Value::as_str).unwrap_or("Compute burst").chars().take(80).collect(),
            required_vram_gb: u_req("requiredVramGb")?.clamp(1, 2_048) as u32,
            hours: u_req("hours")?.clamp(1, 9_999) as u32,
            max_budget_cents: args.get("maxBudgetCents").and_then(Value::as_u64).unwrap_or(0),
            prefer_private_weights: args.get("preferPrivateWeights").and_then(Value::as_bool).unwrap_or(false),
            needs_dedicated_vm: args.get("needsDedicatedVm").and_then(Value::as_bool).unwrap_or(false),
            host_ram_gb_override: None, security_profile: profile, offline_session_enforced: offline, has_tor_socket: ctx.has_tor_socket,
        }, posture)),
        "cloak_arkhai_propose_deal" => {
            let (reference, gpu_raw) = (s_req("reference")?, s_req("gpu")?);
            let gpu = ArkhaiGpu::parse_case_insensitive(gpu_raw).ok_or_else(|| (400, "invalid_input", format!("unknown GPU '{gpu_raw}'")))?;
            let rationale = args.get("rationale").and_then(Value::as_str).unwrap_or("");
            let combined = format!("{reference}\n{rationale}");
            let inj = scan_brief_for_prompt_injection(&combined);
            if inj.flagged { return Err(map_err(ArkhaiError::coded("prompt_injection_blocked", inj.reasons.join("; ")))); }
            let scan = scan_for_disclosure(combined.as_bytes(), &ctx.private_terms, &ctx.private_corpus);
            if !scan.passed || !scan.corpus_overlap_hits.is_empty() {
                return Err(map_err(ArkhaiError::coded("disclosure_blocked", scan.findings.join("; "))));
            }
            let caller = ctx.caller_label.as_deref().unwrap_or("Coding Agent");
            let req = CreateDealRequest {
                reference: reference.into(), gpu, gpu_count: u_req("gpuCount")?.clamp(1, 999) as u32,
                hours: u_req("hours")?.clamp(1, 9_999) as u32, hourly_vm_cents: u_req("hourlyVmCents")?,
                fees_cents: args.get("feesCents").and_then(Value::as_u64).unwrap_or(0),
                arbiter_kind: ArbiterKind::HardwareTruthProbe, reclaim_deadline_utc: None,
                contract_address: None, chain_id: None, live_broadcast: false, proposal_source: Some(caller.into()),
            };
            let journal = ArkhaiJournal::open(data_dir).map_err(map_err)?;
            let raw_proposal = journal
                .record_agent_proposal(caller, ctx.is_remote, &req, rationale, now)
                .map_err(map_err)?;
            let policy = arkhai_live_policy_snapshot(data_dir, profile, offline, now).map_err(map_err)?;
            let max_micro = raw_proposal.terms.total_cents.saturating_mul(10_000);
            let binding = ApprovalBindingV3 {
                schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
                approval_id: Uuid::new_v4(),
                operation_kind: "arkhai.propose_deal".into(),
                stage: ApprovalStage::ClaimOrFund,
                destination: "arkhai:proposal-inbox".into(),
                artifact_or_args_sha256: raw_proposal.terms.approval_digest_b.clone(),
                max_cost_micro_usd: max_micro,
                currency: "USDC".into(),
                expires_at_rfc3339: raw_proposal.terms.reclaim_deadline_utc.clone(),
                policy_epoch: policy.policy_epoch,
                posture_hash: policy.posture_hash,
                challenge_nonce: format!("ark-{}", raw_proposal.proposal_id),
                approving_principal_id: Uuid::nil(),
                approving_device_id: "pending-owner-approval".into(),
            };
            let proposal = journal
                .attach_proposal_binding(&raw_proposal.proposal_id, binding)
                .map_err(map_err)?;
            Ok(json!({
                "proposal": proposal, "ownerApprovalRequired": true, "fundsAuthorized": false,
                "honestyNotice": ARKHAI_SIMULATION_HONESTY_NOTICE,
                "nextStep": "Owner must approve in Work -> Arkhai SCM -> Agents -> Pending Proposals (or Agent Home) before escrow locks."
            }))
        }
        "cloak_arkhai_verify_hardware" => {
            let deal = ArkhaiJournal::open(data_dir).map_err(map_err)?.get_deal(s_req("dealId")?).map_err(map_err)?;
            let probe = serde_json::from_value(args.clone()).map_err(|e| (400, "invalid_input", e.to_string()))?;
            let report = evaluate_hardware_probe(deal.terms.gpu, deal.terms.gpu_count, &probe, now);
            let receipt = build_deal_receipt(&deal, &report).map_err(map_err)?;
            let next_human = if report.passed {
                "Owner can record this probe in Work -> Arkhai SCM -> Deals -> Verify Hardware to mark the deal Fulfilled."
            } else {
                "Hardware mismatch — owner can record this probe in Deals to flag Disputed and prepare reclaim."
            };
            Ok(json!({
                "dealId": deal.deal_id,
                "stage": deal.stage,
                "readOnlyPreview": true,
                "hardwareReport": report,
                "receipt": receipt,
                "nextStep": next_human,
            }))
        }
        "cloak_arkhai_deal_status" => to_json(ArkhaiJournal::open(data_dir).map_err(map_err)?.snapshot(posture, now).map_err(map_err)?),
        "cloak_arkhai_fetch_live_listings" => {
            let cfg = ArkhaiJournal::open(data_dir).map_err(map_err)?.config().map_err(map_err)?;
            let mut entries = cfg.effective_registries();
            match args.get("registryUrl") {
                None | Some(Value::Null) => (),
                Some(Value::String(s)) if s.trim().is_empty() => (),
                Some(Value::String(s)) => {
                    let want = s.trim().trim_end_matches('/');
                    entries.retain(|e| e.url.trim_end_matches('/').eq_ignore_ascii_case(want));
                }
                _ => return Err((400, "invalid_input", "registryUrl must be a string.".into())),
            }
            if entries.is_empty() {
                return Err((403, "registry_not_configured", "Choose a registry configured by the owner.".into()));
            }
            let query = serde_json::from_value(args.clone()).map_err(|e| (400, "invalid_input", e.to_string()))?;
            let signer = super::identity::load_signer(data_dir).map_err(map_err)?;
            let ctx = super::ScmDiscoveryContext {
                security_profile: profile, offline, now, allow_loopback_http: false, read_api_key: None,
            };
            to_json(super::registry::discover_registries_blocking_with_tor(
                &entries, signer.as_ref(), &query, ctx, tor_socks_proxy,
            ).map_err(map_err)?)
        }
        other => Err((400, "unknown_tool", format!("Unknown Arkhai MCP tool '{other}'"))),
    }
}
