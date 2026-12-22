//! Client for Orbio Managed Agent Infrastructure (`GET /api/v1/infra/tools`,
//! `POST /api/v1/infra/tools/<name>` — E2B sandboxes, Vercel, Fly.io, Supabase, AgentMail).

use std::sync::Mutex;

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use super::{
    ORBIO_SCOPE_INFRA, OrbioError, OrbioInfraCallRequest, OrbioInfraCallResult, OrbioInfraToolSpec,
    OrbioSpendSink, authorize_orbio_spend, begin_orbio_journal, broker::OrbioNetworkBroker,
    execute_orbio_tool_post, format_micro_usd_credit, oauth::OrbioOAuthManager, parse_json_items,
    parse_object_args_and_max_cost, require_private_cloud, resolve_orbio_max_cost,
    validate_tool_name, worker_get_bytes,
};
use crate::{
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{SpendLedger, SpendPolicy},
    state::sha256,
    task_grant::OperationJournal,
};

const READONLY_EXACT: &[&str] = &[
    "infra.status", "infra.pricing", "mail.pricing", "resource.list", "resource.get",
    "resource.spending", "resources.list", "workspace.quote", "workspace.file.read",
    "workspace.file.stat", "workspace.command.output", "workspace.preview", "operation.list",
    "operation.get", "funding.list", "funding.get", "mail.message.get", "mail.inbox.list",
];
const READONLY_SUFFIXES: &[&str] = &[".list", ".get", ".status", ".quote", ".pricing", ".read", ".stat", ".spending"];

fn is_readonly_infra_tool(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    READONLY_EXACT.contains(&lower.as_str()) || READONLY_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

fn item_input_schema(item: &Value) -> Option<&Value> {
    item.get("inputSchema").or_else(|| item.get("input_schema")).or_else(|| item.get("parameters"))
}

fn item_requires_funded_mutation(name: &str, item: &Value) -> bool {
    if let Some(req) = item_input_schema(item).and_then(|s| s.get("required")).and_then(Value::as_array)
        && req.iter().filter_map(Value::as_str).any(|k| k == "idempotency_key" || k == "max_cost")
    {
        return true;
    }
    if item.get("permission").and_then(Value::as_str).is_some_and(|p| p.ends_with(".read")) {
        return false;
    }
    !is_readonly_infra_tool(name)
}

pub fn parse_infra_tools(body: &[u8]) -> Result<Vec<OrbioInfraToolSpec>, OrbioError> {
    let items = parse_json_items(body, "infra_tools_parse", "tools", "data")?;
    Ok(items.into_iter().filter_map(|item| {
        let name = item.get("name").or_else(|| item.get("id")).and_then(Value::as_str)?;
        let mutates = item_requires_funded_mutation(name, &item);
        Some(OrbioInfraToolSpec {
            name: name.to_string(),
            description: item.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
            mutates_remote_state: mutates, requires_expiry_consent: mutates,
            input_schema: item_input_schema(&item).cloned(),
        })
    }).collect())
}

pub async fn list_infra_tools(
    profile: SecurityProfile, oauth: &OrbioOAuthManager, broker: &OrbioNetworkBroker,
    api_v1_base: Option<&str>, via_tor: bool,
) -> Result<Vec<OrbioInfraToolSpec>, OrbioError> {
    let bytes = worker_get_bytes(
        profile, "Orbio Infrastructure", oauth, broker, api_v1_base, "/infra/tools", true, "infra_list_failed", via_tor,
    ).await?;
    parse_infra_tools(&bytes)
}

#[allow(clippy::too_many_arguments)]
pub async fn call_infra_tool(
    profile: SecurityProfile, oauth: &OrbioOAuthManager, broker: &OrbioNetworkBroker, api_v1_base: Option<&str>,
    req: &OrbioInfraCallRequest, journal: &Mutex<OperationJournal>, spend_policy: &SpendPolicy, spend_ledger: &mut SpendLedger,
) -> Result<OrbioInfraCallResult, OrbioError> {
    let guard = super::TempLedgerSink::new(spend_ledger);
    call_infra_tool_with_sink(profile, oauth, broker, api_v1_base, req, journal, spend_policy, &guard.sink, None).await
}

#[allow(clippy::too_many_arguments)]
pub async fn call_infra_tool_with_sink(
    profile: SecurityProfile, oauth: &OrbioOAuthManager, broker: &OrbioNetworkBroker, api_v1_base: Option<&str>,
    req: &OrbioInfraCallRequest, journal: &Mutex<OperationJournal>, spend_policy: &SpendPolicy,
    spend_sink: &dyn OrbioSpendSink, cached_mutates_override: Option<bool>,
) -> Result<OrbioInfraCallResult, OrbioError> {
    require_private_cloud(profile, "Orbio Infrastructure")?;
    let tool_name = validate_tool_name(&req.tool_name, "Orbio infra tool")?;
    if !oauth.has_scope(ORBIO_SCOPE_INFRA) { return Err(OrbioError::ScopeRequired(ORBIO_SCOPE_INFRA.into())); }
    let mutates = cached_mutates_override.unwrap_or_else(|| !is_readonly_infra_tool(tool_name));
    if mutates && (!req.expiry_deletion_accepted || !req.non_abortable_accepted) {
        return Err(OrbioError::ConsentRequired(format!(
            "Orbio infra mutation '{tool_name}' requires explicit acknowledgment that local cancellation does not stop \
             remote resources and that funded workspaces may be deleted upon expiry."
        )));
    }
    let (mut body_val, body_max) = parse_object_args_and_max_cost(&req.arguments, req.max_cost_micro_usd, "Orbio infra")?;
    let req_idem = req.idempotency_key.clone().filter(|s| !s.trim().is_empty());
    let body_idem = if let Some(v) = body_val.get("idempotency_key") {
        let s = v.as_str().map(str::trim).filter(|s| !s.is_empty())
            .ok_or_else(|| OrbioError::BrokerBlocked("arguments.idempotency_key must be a non-empty string.".into()))?;
        if let Some(ref rk) = req_idem && rk != s {
            return Err(OrbioError::BrokerBlocked("Conflicting idempotency_key between request and arguments.".into()));
        }
        Some(s.to_string())
    } else { None };
    let now = Utc::now();
    let idempotency_key = req_idem.or(body_idem).unwrap_or_else(|| format!("orbio-infra-{}", Uuid::new_v4()));
    let max_micro_usd = resolve_orbio_max_cost(req.max_cost_micro_usd, body_max, 250_000);
    if mutates && let Some(obj) = body_val.as_object_mut() {
        obj.insert("idempotency_key".into(), Value::String(idempotency_key.clone()));
        obj.insert("max_cost".into(), Value::String(format_micro_usd_credit(max_micro_usd)));
    }
    let payload = serde_json::to_vec(&body_val).map_err(|e| OrbioError::BrokerBlocked(e.to_string()))?;
    let args_sha = hex::encode(sha256(&payload));
    let reservation_id = mutates.then(|| authorize_orbio_spend(
        spend_sink, spend_policy, &idempotency_key, None, "orbio_gateway", format!("orbio.infra.{tool_name}"),
        max_micro_usd, format!("Funded Orbio managed infrastructure operation '{tool_name}'."),
        "Orbio infra operation with this idempotency key already settled.", now,
    )).transpose()?;
    let op_id = begin_orbio_journal(
        journal, None, ProviderId::OrbioGateway, reservation_id, args_sha, now, spend_sink,
        |e| OrbioError::BrokerBlocked(format!("operation journal persist failed: {e}")),
    )?;
    let (parsed, cost_status) = execute_orbio_tool_post(
        profile, oauth, broker, api_v1_base, &format!("/infra/tools/{tool_name}"), &payload,
        &idempotency_key, req.via_tor, now, Some((journal, op_id)), spend_sink, reservation_id,
        req.max_cost_micro_usd, "infra_error", "Orbio infra request failed", Some(tool_name),
    ).await?;
    Ok(OrbioInfraCallResult {
        operation_id: op_id, tool_name: tool_name.to_string(), idempotency_key,
        result: parsed.get("result").cloned().unwrap_or(parsed), cost_status,
        charge_notice: mutates.then(|| {
            "Funded remote resource active; inspect `resource.list` / `funding.list` to monitor or clean up.".into()
        }),
        recorded_at: Utc::now(),
    })
}
