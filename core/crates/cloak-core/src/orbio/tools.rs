//! Client for Orbio's 23 Hosted Tools (`GET /api/v1/tools`, `POST /api/v1/tools/<name>`).

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use super::{
    ORBIO_SCOPE_SOCIAL, ORBIO_SCOPE_TOOLS, OrbioError, OrbioSpendSink, OrbioToolCallRequest,
    OrbioToolCallResult, OrbioToolSpec, authorize_orbio_spend, broker::OrbioNetworkBroker,
    execute_orbio_tool_post, format_micro_usd_credit, oauth::OrbioOAuthManager,
    parse_credit_to_micro_usd, parse_json_items, parse_object_args_and_max_cost,
    require_private_cloud, resolve_orbio_max_cost, validate_tool_name, worker_get_bytes,
};
use crate::{security_profile::SecurityProfile, spend_guard::{SpendLedger, SpendPolicy}};

fn is_publish_tool(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    matches!(l.as_str(), "social.post" | "social.post.delete")
        || l.starts_with("social.reply") || l.starts_with("social.dm")
        || l.contains("publish") || l.contains(".delete")
}

fn requires_social_oauth_scope(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    matches!(l.as_str(), "social.post" | "social.post.status" | "social.post.delete" | "social.accounts")
        || is_publish_tool(name)
}

pub fn parse_tools_list(body: &[u8]) -> Result<Vec<OrbioToolSpec>, OrbioError> {
    let items = parse_json_items(body, "tools_parse", "data", "tools")?;
    Ok(items.into_iter().filter_map(|item| {
        let name = item.get("name").or_else(|| item.get("id")).and_then(Value::as_str)?;
        let estimated_cost_micro_usd = item.get("price").and_then(|p| {
            let unit = p.get("credit_per_unit").and_then(parse_credit_to_micro_usd);
            let start = p.get("credit_to_start").and_then(parse_credit_to_micro_usd);
            match (start, unit) {
                (Some(s), Some(u)) => Some(s.saturating_add(u)),
                (Some(s), None) | (None, Some(s)) => Some(s),
                (None, None) => parse_credit_to_micro_usd(p),
            }
        }).or_else(|| item.get("price_usd").and_then(parse_credit_to_micro_usd))
          .or_else(|| item.get("cost_usd").and_then(parse_credit_to_micro_usd));
        Some(OrbioToolSpec {
            name: name.to_string(),
            description: item.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
            category: item.get("category").and_then(Value::as_str)
                .unwrap_or_else(|| name.split('.').next().unwrap_or("general")).to_string(),
            requires_social_scope: requires_social_oauth_scope(name),
            requires_publish_consent: is_publish_tool(name),
            estimated_cost_micro_usd,
            input_schema: item.get("input_schema").or_else(|| item.get("parameters")).cloned(),
        })
    }).collect())
}

pub async fn list_tools(
    profile: SecurityProfile, oauth: &OrbioOAuthManager, broker: &OrbioNetworkBroker,
    api_v1_base: Option<&str>, via_tor: bool,
) -> Result<Vec<OrbioToolSpec>, OrbioError> {
    let bytes = worker_get_bytes(
        profile, "Orbio Tools", oauth, broker, api_v1_base, "/tools", false, "tools_list_failed", via_tor,
    ).await?;
    parse_tools_list(&bytes)
}

#[allow(clippy::too_many_arguments)]
pub async fn call_tool(
    profile: SecurityProfile, oauth: &OrbioOAuthManager, broker: &OrbioNetworkBroker, api_v1_base: Option<&str>,
    req: &OrbioToolCallRequest, spend_policy: &SpendPolicy, spend_ledger: &mut SpendLedger,
) -> Result<OrbioToolCallResult, OrbioError> {
    let guard = super::TempLedgerSink::new(spend_ledger);
    call_tool_with_sink(profile, oauth, broker, api_v1_base, req, spend_policy, &guard.sink).await
}

#[allow(clippy::too_many_arguments)]
pub async fn call_tool_with_sink(
    profile: SecurityProfile, oauth: &OrbioOAuthManager, broker: &OrbioNetworkBroker, api_v1_base: Option<&str>,
    req: &OrbioToolCallRequest, spend_policy: &SpendPolicy, spend_sink: &dyn OrbioSpendSink,
) -> Result<OrbioToolCallResult, OrbioError> {
    require_private_cloud(profile, "Orbio Tools")?;
    let tool_name = validate_tool_name(&req.tool_name, "Orbio tool")?;
    let required_scope = if requires_social_oauth_scope(tool_name) { ORBIO_SCOPE_SOCIAL } else { ORBIO_SCOPE_TOOLS };
    if !oauth.has_scope(required_scope) { return Err(OrbioError::ScopeRequired(required_scope.into())); }
    if is_publish_tool(tool_name) && !req.publish_confirmed {
        return Err(OrbioError::ConsentRequired(format!(
            "Tool '{tool_name}' publishes or mutates public social content. Explicit user approval is required."
        )));
    }
    let (mut body_val, body_max) = parse_object_args_and_max_cost(&req.arguments, req.max_cost_micro_usd, "Orbio tool")?;
    let (now, operation_id) = (Utc::now(), Uuid::new_v4());
    let idem = req.idempotency_key.clone().filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("orbio-tool-{operation_id}"));
    let max_micro_usd = resolve_orbio_max_cost(req.max_cost_micro_usd, body_max, 50_000);
    let reservation_id = authorize_orbio_spend(
        spend_sink, spend_policy, &idem, None, "orbio_gateway", format!("orbio.tool.{tool_name}"), max_micro_usd,
        format!("Plaintext tool arguments sent to Orbio tool '{tool_name}' (outside enclave)."),
        "Duplicate tool idempotency key already settled.", now,
    )?;
    if let Some(obj) = body_val.as_object_mut() {
        obj.insert("max_cost".into(), Value::String(format_micro_usd_credit(max_micro_usd)));
    }
    let payload = serde_json::to_vec(&body_val).map_err(|e| OrbioError::BrokerBlocked(e.to_string()))?;
    let (parsed, cost_status) = execute_orbio_tool_post(
        profile, oauth, broker, api_v1_base, &format!("/tools/{tool_name}"), &payload, &idem,
        req.via_tor, now, None, spend_sink, Some(reservation_id), req.max_cost_micro_usd,
        "tool_error", "Orbio tool call failed", None,
    ).await?;
    Ok(OrbioToolCallResult {
        operation_id, tool_name: tool_name.to_string(),
        result: parsed.get("result").cloned().unwrap_or(parsed), cost_status, recorded_at: Utc::now(),
    })
}
