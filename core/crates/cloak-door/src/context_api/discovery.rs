//! One projection of the tools already advertised by this gateway.
use super::{
    ContextBackend, ContextPermissionScope as Scope, DoorFailure, Value, check_context_request,
    context_mcp_tools, domain_required_scopes, json, mcp_tool_def,
};
use cloak_core::{domain_needs_private_corpus, find_domain_for_tool};
use std::sync::Arc;
use uuid::Uuid;

pub(super) fn tool_definition() -> Value {
    mcp_tool_def(
        "cloak_find_integrations",
        "Find actions by name or purpose. An exact name returns the schema and access needed. This never consumes a grant.",
        json!({
            "query":{"type":"string","maxLength":160},
            "offset":{"type":"integer","minimum":0},
            "arguments":{"type":"object","description":"Preview permission needs for these inputs without running anything."}
        }),
        &[],
        true,
    )
}

pub(super) fn dispatch(
    backend: &Arc<dyn ContextBackend>,
    app: Uuid,
    args: &Value,
) -> Result<Value, DoorFailure> {
    check_context_request(app)?;
    let query = args["query"].as_str().unwrap_or("");
    if query.len() > 640 {
        return Err(DoorFailure::invalid("Use a shorter search."));
    }
    let scopes = backend.granted_scopes(app);
    let (profile, offline) = crate::delegate_mcp::live_posture(backend);
    let result = search(
        context_mcp_tools(true),
        query,
        args["offset"].as_u64().unwrap_or(0) as usize,
        |tool| {
            let name = tool["name"].as_str().unwrap_or("");
            let required = domain_required_scopes(name, &args["arguments"], false);
            let budget = required
                .contains(&Scope::DelegateCloud)
                .then(|| backend.active_inference_budget_remaining_micro_usd(app))
                .flatten();
            let availability = if name == "cloak_assign" && required.is_empty() {
                "ownTaskOnly"
            } else if name == "cloak_assign" && !backend.supports_assignments() {
                "workerUnavailable"
            } else if (offline || profile == cloak_core::SecurityProfile::LocalOnly)
                && required.contains(&Scope::DelegateCloud)
            {
                "offline"
            } else if budget == Some(0) {
                "budgetExhausted"
            } else if required.is_empty() {
                "noGrantNeeded"
            } else if let Some(grants) = &scopes {
                if required.iter().all(|s| grants.contains(s)) {
                    "granted"
                } else {
                    "needsPermission"
                }
            } else {
                "checkAtUse"
            };
            let mut action = describe_action(tool, &args["arguments"], availability);
            if let Some(remaining) = budget {
                action["permissionBudgetRemainingMicroUsd"] = json!(remaining);
            }
            action
        },
    );
    check_context_request(app)?;
    Ok(result)
}

/// Exact tool names win over text in other descriptions. Never include private data or credentials.
pub fn search(
    mut definitions: Vec<Value>,
    query: &str,
    offset: usize,
    describe: impl Fn(&Value) -> Value,
) -> Value {
    let query = query.trim().to_lowercase();
    let matches = |s: &str| query.split_whitespace().all(|word| s.contains(word));
    definitions.retain(|tool| {
        let name = tool["name"].as_str().unwrap_or_default();
        let domain = find_domain_for_tool(name).map_or("", |d| d.display_name);
        let desc = tool["description"].as_str().unwrap_or_default();
        matches(&format!("{name} {domain} {desc}").to_lowercase())
    });
    definitions.sort_by_key(|t| {
        let n = t["name"].as_str().unwrap_or_default();
        (n != query, !matches(&n.to_lowercase()))
    });
    let exact = definitions.first().is_some_and(|d| d["name"] == query);
    let total = if exact { 1 } else { definitions.len() };
    let limit = if exact { 1 } else { 6 };
    let mut results = vec![];
    for tool in definitions.iter().take(total).skip(offset).take(limit) {
        let mut item = describe(tool);
        if exact || total == 1 {
            item["inputSchema"] = tool["inputSchema"].clone();
        } else {
            item["required"] = tool
                .pointer("/inputSchema/required")
                .cloned()
                .unwrap_or_else(|| json!([]));
        }
        results.push(item);
    }
    let end = offset.saturating_add(results.len());
    json!({"total":total, "nextOffset":(end < total).then_some(end), "actions":results})
}

pub fn describe_action(tool: &Value, arguments: &Value, availability: &str) -> Value {
    let name = tool["name"].as_str().unwrap_or_default();
    let required = domain_required_scopes(name, arguments, false);
    let mut action = describe(tool, required, availability);
    action["assignableRead"] = json!(crate::delegate_mcp::assignment::can_assign(name, arguments));
    if matches!(
        name,
        super::shared_wallet::LIST | super::shared_wallet::PROPOSE
    ) {
        let proposal = name == super::shared_wallet::PROPOSE;
        action["access"] = json!("checkWalletGrantAtUse");
        action["walletPermission"] = json!(if proposal { "propose" } else { "receive" });
        action["output"] = json!(if proposal {
            "Unsigned draft ID"
        } else {
            "Shared Base addresses"
        });
        action["cost"] = json!("On device. No spending.");
        action["reviewIn"] = json!(["Wallets"]);
        action["verify"] =
            json!("Unlock Private and check this app's account permission in Wallets.");
    }
    if name == super::starfish::TOOL {
        action["output"] = json!("Private Inbox draft ID only. No wallet access.");
        action["cost"] = json!("On device. No spending.");
        action["disclosure"]["saved"] =
            json!("Action, asset, amount and full address when supplied.");
        action["verify"] = json!("Review the draft in Private Inbox before approving separately.");
        action["reviewIn"] = json!(["Private Inbox", "Starfish"]);
    }
    if matches!(name, "cloak_assign" | "cloak_delegate") {
        let assignment = name == "cloak_assign";
        let cloud = matches!(
            arguments["target"].as_str().map(str::trim),
            Some("cloud" | "waterfall")
        );
        let control = assignment && required.is_empty();
        action["output"] = json!(if control {
            "Task state, pacing while active and recorded activity IDs"
        } else if assignment {
            "Task ID, state, activity IDs and answer if successful"
        } else {
            "Reply, selected route, model and activity ID if recorded"
        });
        action["cost"] = json!(if control {
            "No new task. A step, redirect or resume can allow another billed request."
        } else if cloud {
            "Provider price per model call, subject to this app’s limits"
        } else {
            "Local model. No Cloak cloud charge."
        });
        action["disclosure"] = json!(if control {
            "Use the originating app. A redirect goes to the task’s model."
        } else if cloud {
            "The selected provider receives the prompt and follow-ups."
        } else {
            "On-device or an approved local server. No fallback to cloud."
        });
        action["verify"] = json!(if assignment {
            "Check status with the same taskId. Review activityIds before trying again."
        } else {
            "Match activityId in Live Activity. Never repeat an uncertain payment."
        });
        if assignment && !control {
            action["maxToolCalls"] = json!(crate::delegate_mcp::assignment::MAX_TOOL_CALLS);
        }
        if !control
            && let Some(inputs) = arguments.as_object()
            && let Err(err) = if assignment {
                crate::delegate_mcp::assignment::cloud_choices(inputs).map(|_| ())
            } else if cloud {
                crate::delegate_mcp::parse_provider(
                    inputs,
                    crate::delegate_mcp::DelegateTarget::Cloud,
                )
                .map(|_| ())
            } else {
                Ok(())
            }
        {
            action["access"] = json!("unavailable");
            action["reason"] = json!(err.code);
            action["verify"] = json!(err.message);
        }
    }
    action
}

/// Answer the same seven questions for host tools and client tools. Permissions come from real dispatch.
pub fn describe(tool: &Value, scopes: &[Scope], availability: &str) -> Value {
    let name = tool["name"].as_str().unwrap_or_default();
    let domain = find_domain_for_tool(name);
    let proposal = domain.is_some_and(|d| d.propose_tools.contains(&name))
        || scopes.contains(&Scope::WriteDrafts)
        || scopes.contains(&Scope::DraftStarfishTx)
        || scopes.contains(&Scope::DraftTacitPay);
    let output = tool.get("outputSchema").cloned().unwrap_or_else(|| {
        if proposal {
            json!("Check the returned draft or operation status")
        } else {
            json!("Tool result or explicit error")
        }
    });
    json!({
        "name":name,
        "description":tool["description"],
        "output":output,
        "access":availability,
        "permissions":scopes,
        "cost":if scopes.contains(&Scope::DelegateLocal) { "On device" } else { "Check at use. No spending authority granted." },
        "disclosure":{
            "posture":domain.map(|d| d.posture_support),
            "usesPrivateCorpus":domain_needs_private_corpus(name),
        },
        "verify":if proposal { "Check status before retrying. A draft is not a receipt." } else { "Inspect the returned data or error." },
        "reviewIn":domain.map(|d| [d.sphere, d.tab_id])
    })
}
