//! One projection of the tools already advertised by this gateway.
pub mod guide;
mod matching;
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

// These first-party context reads keep their ordinary per-app approval prompts.
// They are never added to the set of reads available to delegated workers.
fn context_read(name: &str) -> bool {
    matches!(
        name,
        "cloak_get_profile" | "cloak_get_projects" | "cloak_get_memory" | "cloak_search_library"
    )
}

pub(super) fn compact_read(name: &str, args: &Value) -> bool {
    context_read(name) || crate::delegate_mcp::assignment::can_assign(name, args)
}

// This describes a snapshot. Only dispatch can spend a grant or ask the owner.
pub(crate) fn permission_state(
    required: &[Scope],
    granted: Option<&[Scope]>,
    pending: &[Scope],
) -> &'static str {
    if required.is_empty() {
        "noGrantNeeded"
    } else if pending.iter().any(|scope| required.contains(scope)) {
        "awaitingApproval"
    } else if let Some(scopes) = granted {
        if required.iter().all(|s| scopes.contains(s)) {
            "granted"
        } else {
            "needsPermission"
        }
    } else {
        "checkAtUse"
    }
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
    let waiting = backend.pending_scopes(app);
    let (profile, offline) = crate::delegate_mcp::live_posture(backend);
    // A provider search previews a cloud request. Only explicit inputs ever reach dispatch.
    let cloud = args["arguments"].is_null() && matching::cloud_topic(query);
    let result = search(
        context_mcp_tools(true),
        query,
        args["offset"].as_u64().unwrap_or(0) as usize,
        |tool| {
            let name = tool["name"].as_str().unwrap_or("");
            let required = if cloud && matches!(name, "cloak_assign" | "cloak_delegate") {
                domain_required_scopes(name, &json!({"target":"cloud"}), false)
            } else {
                domain_required_scopes(name, &args["arguments"], false)
            };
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
            } else {
                permission_state(required, scopes.as_deref(), &waiting)
            };
            let mut action = describe_scoped(tool, &args["arguments"], availability, required);
            if availability == "awaitingApproval" {
                action["pendingScope"] = json!(waiting.iter().find(|s| required.contains(s)));
                action["verify"] = json!(
                    "A request for this permission is open in Cloak. Wait for the owner, then check again."
                );
            }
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
    definitions: Vec<Value>,
    query: &str,
    offset: usize,
    describe: impl Fn(&Value) -> Value,
) -> Value {
    search_for_task(definitions, query, offset, &[], describe)
}

/// Prioritize matches this task can request, before the page limit. Exact names still resolve on their own.
pub fn search_for_task(
    mut definitions: Vec<Value>,
    query: &str,
    offset: usize,
    available: &[String],
    describe: impl Fn(&Value) -> Value,
) -> Value {
    let trimmed = query.trim();
    let exact = if trimmed.is_empty() {
        false
    } else if let Some(pos) = matching::exact_position(&definitions, trimmed) {
        definitions.swap(0, pos);
        true
    } else {
        let topic = guide::topic(trimmed);
        let filter = topic.as_ref().map_or(trimmed, |(text, _)| text.as_str());
        if !filter.is_empty() {
            matching::filter_and_rank(&mut definitions, filter);
        }
        false
    };
    if !exact && !available.is_empty() {
        definitions.sort_by_key(|t| !available.iter().any(|name| t["name"] == *name));
    }
    let total = if exact { 1 } else { definitions.len() };
    let limit = if exact { 1 } else { 6 };
    let mut results = vec![];
    for tool in definitions.iter().take(total).skip(offset).take(limit) {
        let mut item = describe(tool);
        if matches!(
            item["access"].as_str(),
            Some("outsideTask" | "unavailable" | "awaitingApproval")
        ) {
            results.push(item);
            continue;
        }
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
    describe_scoped(
        tool,
        arguments,
        availability,
        domain_required_scopes(name, arguments, false),
    )
}

fn describe_scoped(
    tool: &Value,
    arguments: &Value,
    availability: &str,
    required: &[Scope],
) -> Value {
    let name = tool["name"].as_str().unwrap_or_default();
    let mut action = describe(tool, required, availability);
    let can_assign = crate::delegate_mcp::assignment::can_assign(name, arguments);
    action["assignableRead"] = json!(can_assign);
    action["effect"] = json!(if matches!(name, "cloak_assign" | "cloak_delegate") {
        "task"
    } else if matches!(
        name,
        "cloak_write_draft"
            | "cloak_tacit_review"
            | "cloak_seal_draft_review"
            | super::tacit_pay::DRAFT
    ) {
        "draft"
    } else if matches!(
        name,
        super::shared_wallet::PROPOSE | super::starfish::TOOL | "cloak_wallet_propose_tx"
    ) || find_domain_for_tool(name).is_some_and(|d| d.propose_tools.contains(&name))
    {
        "proposal"
    } else if context_read(name)
        || matches!(
            name,
            "cloak_find_integrations" | super::shared_wallet::LIST | super::tacit_pay::CHECK
        )
        || (name != "cloak_tm_notify_match"
            && !required.contains(&Scope::WriteDrafts)
            && find_domain_for_tool(name).is_some_and(|d| d.read_tools.contains(&name)))
    {
        "read"
    } else {
        "checkAtUse"
    });
    if matches!(
        name,
        super::shared_wallet::LIST | super::shared_wallet::PROPOSE
    ) {
        let proposal = name == super::shared_wallet::PROPOSE;
        if matches!(
            availability,
            "available" | "noGrantNeeded" | "granted" | "callable"
        ) {
            action["access"] = json!("checkWalletGrantAtUse");
        }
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
        let cloud = required.contains(&Scope::DelegateCloud);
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
            && !matches!(availability, "outsideTask" | "unavailable")
            && let Some(inputs) = arguments.as_object()
            && let Err(err) = if assignment {
                crate::delegate_mcp::assignment::cloud_choices(inputs).map(|_| ())
            } else {
                crate::delegate_mcp::parse_target(inputs)
                    .and_then(|target| crate::delegate_mcp::parse_provider(inputs, target))
                    .map(|_| ())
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
