//! Only Visa's screened list can supply a submission. A native preview is never a listing.
//! Every free submission is revalidated against live `PolicyEpochStore` and `ApprovalBindingV3`.
use super::campaigns::valid_public_task_url;
use super::mcp;
use super::runtime::{Account, Client, Response, checklist_lines, owner_link, protocol_error};
use super::{Brief, Command, Request, change_in, invalid, key, live_policy_snapshot, text_scan_clean};
use crate::agent_home::PolicySnapshot;
use crate::app_platform::guard_untrusted_text;
use crate::approval_contract::{
    ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput, verify_approval_binding_for_execution,
};
use crate::integration_kit::{ApprovalBindingDraft, mint_pending_approval_binding};
use crate::taskmarket::{OpKind, OpPhase, TaskmarketConfig, TaskmarketError, TaskmarketOperation};
use crate::taskmarket_tempo::with_taskmarket_lock;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    pub task: Brief,
    pub deposit: Option<u64>,
    pub fee_cap: Option<u64>,
    pub visibility: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub places_left: Option<u64>,
    #[serde(default)]
    pub task_url: Option<String>,
    pub verified_worker: bool,
    pub terms: String,
    pub eligible: bool,
}

pub(crate) struct Search {
    pub listings: Vec<Listing>,
    pub alternative: bool,
    pub partial: bool,
}

pub(crate) fn amount(value: &Value) -> Option<u64> {
    let text = value.as_str()?.trim_start_matches('$').trim_end_matches(" OUSD");
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if frac.len() > 6 || !frac.bytes().all(|c| c.is_ascii_digit()) { return None; }
    whole.parse::<u64>().ok()?.checked_mul(1_000_000)?.checked_add(format!("{frac:0<6}").parse().ok()?)
}

fn listing(item: &Value, tap: bool) -> io::Result<Listing> {
    let id = item["task_id"].as_str().or(item["id"].as_str()).ok_or_else(protocol_error)?;
    let description = item["description"].as_str().unwrap_or_default();
    let title = item["title"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(id);
    if id.is_empty() || id.len() > 256 || description.len() > super::MAX_DRAFT || title.len() > 4096 {
        return Err(protocol_error());
    }
    let reward = amount(&item["net_reward"]).or_else(|| amount(&item["reward"]));
    let due = item["expires_at"].as_str().and_then(|d| d.parse::<DateTime<Utc>>().ok()).map(|d| d.timestamp());
    let (stake, micros) = (amount(&item["stake"]), item["stake_micros"].as_str().and_then(|s| s.parse::<u64>().ok()));
    let free = item["stake_required"] == false
        && (item["stake"].is_null() || stake == Some(0))
        && (item["stake_micros"].is_null() || micros == Some(0))
        && (item["stake_bps"].is_null() || item["stake_bps"] == 0);
    let deposit = if free { Some(0) } else { micros.or(stake).filter(|&v| v > 0) };
    let mode = item["mode"].as_str().map(str::to_owned);
    let places_left = item["places_left"].as_u64();
    let task_url = valid_public_task_url(item["task_url"].as_str());
    let flagged = !guard_untrusted_text(&format!("{title}\n{description}"), super::MAX_DRAFT, &[], &[]).allowed;
    let mode_ok = matches!(mode.as_deref(), Some("bounty" | "campaign"));
    let spots_ok = mode.as_deref() != Some("campaign") || places_left != Some(0);
    let eligible = tap && free && mode_ok && spots_ok && item["status"] == "open"
        && item.get("next_step").is_none_or(|s| s == "submit")
        && item["submission_window_open"] != false && item["legal_acceptance_required"] != true
        && item["screened"] != false && !flagged && !description.trim().is_empty()
        && reward.is_some_and(|r| r > 0) && due.is_some_and(|t| t > Utc::now().timestamp());
    let mut stable = item.clone();
    if let Some(row) = stable.as_object_mut() {
        row.remove("expires_in_seconds");
        row.remove("time_remaining");
    }
    let terms = crate::jcs::sha256_prefixed_jcs(&stable).map_err(|_| protocol_error())?;
    Ok(Listing {
        task: Brief {
            id: id.into(), title: title.into(), description: description.into(), flagged, reward, due,
            review_seconds: item["review_window_secs"].as_u64(), source: Some(terms.clone()),
        },
        deposit,
        fee_cap: eligible.then_some(0),
        visibility: item["visibility"].as_str().map(str::to_owned),
        mode,
        places_left,
        task_url,
        verified_worker: tap || item["require_verified"] == "tap:identity:verified"
            || item["verified_by"].as_array().is_some_and(|a| !a.is_empty()),
        terms,
        eligible,
    })
}

fn incomplete(page: &Value, field: &str) -> bool { page.get(field).is_some_and(|v| v != "complete") }

fn append_tasks(listings: &mut Vec<Listing>, rows: &[Value], tap: bool) -> io::Result<()> {
    for row in rows {
        let next = listing(row, tap)?;
        if !listings.iter().any(|l| l.task.id == next.task.id) { listings.push(next); }
    }
    Ok(())
}

pub(crate) async fn find(client: &mut Client<'_>, agent: &str, query: &str, all: bool) -> io::Result<Search> {
    let verification = if all { "all" } else { "tap" };
    let (mut args, mut listings, mut partial) = (json!({"verification": verification}), Vec::new(), false);
    if !query.is_empty() {
        args["query"] = query.into();
        let search = client.tool("discover", json!({"agent": agent, "query": query, "verification": verification})).await?;
        partial = incomplete(&search, "task_screening");
        if let Some(rows) = search["tasks"].as_array() { append_tasks(&mut listings, rows, !all && !partial)?; }
        if let Some(next) = search.get("tasks_next").filter(|s| !s.is_null()) {
            let (call, adv) = (&next["arguments"], &next["arguments"]["args"]);
            if next["tool"] != "read" || call["service"] != "taskmarket" || call["action"] != "list"
                || adv["verification"] != verification || adv["query"] != query
                || call.get("agent").is_some_and(|a| a != agent)
            {
                return Err(invalid("Visa returned a different task search. Review your filters."));
            }
            if let Some(limit) = adv["limit"].as_u64() { args["limit"] = limit.into(); }
            args["cursor"] = adv["cursor"].as_str().ok_or_else(protocol_error)?.into();
        }
    }
    for page_index in 0..5 {
        let page = client.tool("read", json!({"agent": agent, "service": "taskmarket", "action": "list", "args": args})).await?;
        let body = page.get("result").or(page.get("data")).unwrap_or(&page);
        let rows = body["tasks"].as_array().or_else(|| body.as_array()).ok_or_else(protocol_error)?;
        let screened = !incomplete(body, "screening");
        partial |= !screened || body["partial"] == true;
        append_tasks(&mut listings, rows, !all && screened)?;
        let Some(cursor) = body["next_cursor"].as_str().filter(|s| !s.is_empty()) else {
            partial |= body["has_more"] == true;
            break;
        };
        if page_index == 4 || listings.len() >= 100 || args["cursor"] == cursor {
            partial = true;
            break;
        }
        args["cursor"] = cursor.into();
    }
    Ok(Search { alternative: !partial && !all && listings.is_empty(), listings, partial })
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Submission {
    pub project: String,
    pub task: String,
    pub id: Uuid,
    pub title: String,
    pub updated: i64,
    pub outcome: Outcome,
    #[serde(default)]
    pub settle_op: Option<Uuid>,
    #[serde(default)]
    pub settled: bool,
    agent: String,
    wallet: String,
    revision: u64,
    terms: String,
    digest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome { Unknown, Waiting, Submitted, Declined }

#[derive(Serialize)]
pub(crate) struct SubmissionSummary {
    #[serde(flatten)]
    record: Submission,
    #[serde(rename = "matchesAccount")]
    matches_account: bool,
}

impl Submission {
    pub fn redact(mut self, account: Option<&Account>) -> SubmissionSummary {
        let matches_account = account.is_some_and(|a| self.agent == a.agent && self.wallet == a.wallet);
        self.digest.clear();
        self.wallet.clear();
        self.agent.clear();
        SubmissionSummary { record: self, matches_account }
    }
}

/// Cross-route collision guard shared with `taskmarket.rs`: blocks native Taskmarket
/// Tempo (chain 4217) claims/submissions when Visa already owns an active submission.
pub(crate) fn native_route(dir: &Path, kind: OpKind, chain: u64, id: Option<&str>) -> Result<(), TaskmarketError> {
    if chain != 4217 || !matches!(kind, OpKind::ClaimTask | OpKind::SubmitWork) { return Ok(()); }
    let Some(data_dir) = dir.parent() else { return Ok(()); };
    if !data_dir.join("visa/work.seal").try_exists().map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))? {
        return Ok(());
    }
    let blocked = change_in(data_dir, false, |j| {
        Ok(j.submissions.iter().any(|s| Some(s.task.as_str()) == id && s.outcome != Outcome::Declined))
    }).map_err(|_| TaskmarketError::JournalPersistenceFailed("Could not check the original Visa submission.".into()))?;
    if blocked {
        return Err(TaskmarketError::InvalidState("Check this task in Work → Visa before continuing.".into()));
    }
    Ok(())
}

pub(crate) fn extract_action_props<'a>(
    guide: &'a Value,
    action: &str,
) -> Option<&'a serde_json::Map<String, Value>> {
    guide.pointer("/catalogue/actions").or_else(|| guide.pointer("/guide/actions"))
        .or(guide.get("actions")).and_then(Value::as_array)
        .and_then(|list| list.iter().find(|a| a["action"] == action))
        .and_then(|a| a.get("input").or(a.get("inputSchema")).or(a.get("input_schema")))
        .and_then(|s| s["properties"].as_object())
}

pub(crate) struct VisaBindingSpec<'a> {
    pub(crate) op_kind: &'a str,
    pub(crate) stage: ApprovalStage,
    pub(crate) destination: &'a str,
    pub(crate) payload_digest: &'a str,
    pub(crate) max_cost_micro_usd: u64,
    pub(crate) currency: &'a str,
}

/// Revalidates an exact `ApprovalBindingV3` for any Visa write operation against live `PolicyEpochStore`.
pub(crate) fn revalidate_visa_binding(
    data_dir: &Path, request: &Request, spec: &VisaBindingSpec<'_>,
) -> io::Result<()> {
    let live_policy = live_policy_snapshot(data_dir, request.profile, request.offline);
    if request.expected_policy_epoch.is_some_and(|exp| live_policy.policy_epoch > 0 && exp != live_policy.policy_epoch) {
        return Err(invalid("Security posture changed after review. Reload local records and confirm again."));
    }
    let now = Utc::now();
    let mut exec_binding = mint_pending_approval_binding(ApprovalBindingDraft {
        approval_id: Uuid::new_v4(), operation_kind: spec.op_kind, stage: spec.stage, destination: spec.destination,
        artifact_or_args_sha256: spec.payload_digest, max_cost_micro_usd: spec.max_cost_micro_usd, currency: spec.currency,
        expires_at: now + Duration::minutes(5), policy_epoch: live_policy.policy_epoch,
        posture_hash: &live_policy.posture_hash,
    });
    exec_binding.approving_device_id = "local-owner-session".into();
    verify_approval_binding_for_execution(&exec_binding, &ExecutionRevalidationInput {
        live_policy: &live_policy, expected_operation_kind: spec.op_kind, expected_stage: spec.stage,
        expected_destination: spec.destination, live_artifact_or_args_sha256: spec.payload_digest,
        actual_cost_micro_usd: spec.max_cost_micro_usd, expected_currency: spec.currency, now,
    }).map_err(|_| invalid("Could not verify live approval binding for this Visa action."))
}

fn verify_free_binding(
    binding: &ApprovalBindingV3, live_policy: &PolicySnapshot, op_kind: &str,
    destination: &str, digest: &str, now: DateTime<Utc>, err_msg: &'static str,
) -> io::Result<()> {
    verify_approval_binding_for_execution(binding, &ExecutionRevalidationInput {
        live_policy, expected_operation_kind: op_kind, expected_stage: ApprovalStage::FinalPublish,
        expected_destination: destination, live_artifact_or_args_sha256: digest,
        actual_cost_micro_usd: 0, expected_currency: "OUSD", now,
    }).map_err(|_| invalid(err_msg))
}

/// Revalidates an exact `ApprovalBindingV3` for a free (`0 OUSD`) Visa submission before `act`.
pub(crate) fn revalidate_free_submission_v3(
    data_dir: &Path, request: &Request, task_id: &str, draft_revision: u64,
    draft_sha256: &str, terms_sha256: &str, payload_digest: &str,
) -> io::Result<()> {
    let live_policy = live_policy_snapshot(data_dir, request.profile, request.offline);
    if request.expected_policy_epoch.is_some_and(|exp| live_policy.policy_epoch > 0 && exp != live_policy.policy_epoch) {
        return Err(invalid("Security posture changed after review. Reload local records and confirm again."));
    }
    let (now, destination) = (Utc::now(), format!("visa:taskmarket:submit:{task_id}"));
    if let Some(pid) = request.proposal_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let proposal = mcp::find_pending_proposal(data_dir, pid)
            .ok_or_else(|| invalid("That Visa agent proposal is no longer pending."))?;
        let expected_digest = mcp::proposal_artifact_sha256(task_id, draft_revision, draft_sha256, terms_sha256)?;
        verify_free_binding(
            &proposal.approval_binding_v3, &live_policy, "cloak_visa_propose_submission", &destination,
            &expected_digest, now, "The proposal expired or changed after security posture updated. Re-review.",
        )?;
    }
    let mut exec_binding = mint_pending_approval_binding(ApprovalBindingDraft {
        approval_id: Uuid::new_v4(), operation_kind: "visa.submit_free", stage: ApprovalStage::FinalPublish,
        destination: &destination, artifact_or_args_sha256: payload_digest, max_cost_micro_usd: 0, currency: "OUSD",
        expires_at: now + Duration::minutes(5), policy_epoch: live_policy.policy_epoch, posture_hash: &live_policy.posture_hash,
    });
    exec_binding.approving_device_id = "local-owner-session".into();
    verify_free_binding(
        &exec_binding, &live_policy, "visa.submit_free", &destination, payload_digest, now,
        "Could not verify live submission approval binding.",
    )
}

fn reserve(
    data_dir: &Path, request: &Request, account: &Account, listing: &Listing,
    props: &serde_json::Map<String, Value>, allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<(Submission, Value)> {
    let (dir, task, project) = (data_dir.join("taskmarket"), &listing.task, key(request.project));
    with_taskmarket_lock(&dir, || {
        let config: TaskmarketConfig = crate::taskmarket::load_json_or_default(&dir.join("config.json"))?;
        let native: Vec<TaskmarketOperation> = crate::taskmarket::load_json_or_default(&dir.join("journal.json"))?;
        config.project_authority.allows_new_work(Utc::now())?;
        if config.project_authority.project_id.as_ref().is_some_and(|id| !id.eq_ignore_ascii_case(&project))
            || config.paused || config.worker_paused || config.project_authority.active_task_ids.contains(&task.id)
            || native.iter().any(|o| o.chain_id == 4217 && o.task_id.as_ref() == Some(&task.id)
                && matches!(o.kind, OpKind::ClaimTask | OpKind::SubmitWork) && o.phase != OpPhase::Cancelled)
        {
            return Err(TaskmarketError::InvalidState("Work paused or already committed.".into()));
        }
        Ok(change_in(data_dir, true, |j| {
            if !allowed() || !j.enabled
                || j.binding.as_ref().is_none_or(|a| a.agent != account.agent || a.wallet != account.wallet)
                || j.disclosure != Some(super::DISCLOSURE)
                || request.agent.as_deref() != Some(account.agent.as_str())
                || request.wallet.as_deref() != Some(account.wallet.as_str())
                || !listing.eligible || request.task.as_ref() != Some(task)
                || !j.projects.get(&project).is_some_and(|p| p.results.iter().any(|s| s.task == *task && s.eligible))
            {
                return Err(invalid("The task or connection changed. Refresh the listing before submitting."));
            }
            let draft = j.projects.get(&project).and_then(|p| p.drafts.get(&task.id))
                .filter(|d| Some(d.revision) == request.revision && d.task == *task
                    && Some(&d.text) == request.text.as_ref() && (d.files.is_empty() != d.text.is_empty()))
                .ok_or_else(|| invalid("Save and review the current draft before submitting."))?;
            let mut payload = json!({"task_id": task.id, "max": "0"});
            if draft.files.is_empty() {
                if !props.contains_key("text") || draft.text.trim().is_empty() {
                    return Err(invalid("Visa did not confirm a text submission."));
                }
                if !text_scan_clean(&draft.text, super::MAX_DRAFT, &config.private_terms, &[]) {
                    return Err(invalid("Remove sensitive data before sharing."));
                }
                payload["text"] = draft.text.clone().into();
            } else {
                let fields = props.get("files").and_then(|v| v.pointer("/items/properties")).and_then(Value::as_object);
                if !fields.is_some_and(|f| ["name", "mime_type", "content_base64"].iter().all(|k| f.contains_key(*k))) {
                    return Err(invalid("Visa did not confirm the file format. No files were sent."));
                }
                payload["files"] = Value::Array(
                    draft.files.iter().map(|f| f.for_submission(&config.private_terms)).collect::<io::Result<_>>()?,
                );
            }
            let digest = crate::jcs::sha256_prefixed_jcs(&(&payload, props)).map_err(|_| protocol_error())?;
            let draft_sha256 = mcp::draft_content_sha256(draft)?;
            revalidate_free_submission_v3(data_dir, request, &task.id, draft.revision, &draft_sha256, &listing.terms, &digest)?;
            let now = Utc::now().timestamp();
            let op = if let Some(old) = j.submissions.iter_mut().find(|s| s.task == task.id && s.outcome != Outcome::Declined) {
                if old.outcome != Outcome::Waiting || old.agent != account.agent || old.wallet != account.wallet
                    || old.project != project || old.terms != listing.terms || old.digest != digest
                    || old.revision != draft.revision || request.operation != Some(old.id)
                {
                    return Err(invalid("Check the original submission in Activity. No new request was sent."));
                }
                (old.outcome, old.updated) = (Outcome::Unknown, now);
                old.clone()
            } else {
                if request.operation.is_some() { return Err(invalid("The original submission is unavailable.")); }
                let op = Submission {
                    project: project.clone(), task: task.id.clone(), title: task.title.clone(), id: Uuid::new_v4(),
                    agent: account.agent.clone(), wallet: account.wallet.clone(), revision: draft.revision,
                    terms: listing.terms.clone(), digest, updated: now, outcome: Outcome::Unknown,
                    settle_op: None, settled: false,
                };
                j.submissions.push(op.clone());
                op
            };
            Ok((op, payload))
        }))
    }).map_err(|_| invalid("Check Taskmarket for a pause, existing commitment or project restriction."))?
}

pub(crate) async fn worker(
    data_dir: &Path, client: &mut Client<'_>, request: &Request, account: &Account,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<Response> {
    let (project, agent) = (key(request.project), &account.agent);
    let (op, answer) = if request.command == Command::Check {
        let op = change_in(data_dir, false, |j| {
            j.submissions.iter()
                .find(|o| Some(o.id) == request.operation && o.project == project && o.agent == *agent && o.wallet == account.wallet)
                .cloned().ok_or_else(|| invalid("Reconnect the original agent."))
        })?;
        let status = client.tool("status", json!({"agent": agent, "operation": op.id, "full": true})).await?;
        (op, status)
    } else {
        let task = request.task.as_ref().ok_or_else(protocol_error)?;
        if !crate::vault::is_valid_evm_address(&account.wallet)
            || !matches!(account.directory.as_str(), "production" | "https://agenticdirectory.visa.com")
        {
            return Err(invalid("Visa has not confirmed the production directory and wallet for this agent."));
        }
        let guide = client.tool("discover", json!({"guide": "taskmarket", "agent": agent})).await?;
        let props = extract_action_props(&guide, "submit")
            .ok_or_else(|| invalid("Visa did not confirm the submission format."))?;
        if !props.contains_key("max") || !props.contains_key("task_id") || props["max"]["type"].as_str() != Some("string") {
            return Err(invalid("Visa did not confirm a zero fee limit."));
        }
        let detail = client.tool("read", json!({
            "agent": agent, "service": "taskmarket", "action": "list", "args": {"verification": "tap", "task_id": task.id}
        })).await?;
        let body = detail.get("result").or(detail.get("data")).unwrap_or(&detail);
        let item = body.get("task")
            .or_else(|| body["tasks"].as_array()?.iter().find(|r| r["task_id"] == task.id || r["id"] == task.id))
            .ok_or_else(protocol_error)?;
        let latest = listing(item, !incomplete(body, "screening"))?;
        client.require_tool("act")?;
        let (op, args) = reserve(data_dir, request, account, &latest, props, allowed)?;
        let answer = client.tool("act", json!({
            "agent": agent, "service": "taskmarket", "action": "submit", "idempotency_key": op.id, "args": args
        })).await?;
        (op, answer)
    };
    let envelope = &answer;
    let answer = envelope.get("operation").filter(|o| o.is_object()).unwrap_or(envelope);
    let field = |k: &str| answer.get(k).unwrap_or(&envelope[k]);
    if [envelope, answer].iter().any(|r| r.get("idempotency_key").is_some_and(|id| id != &op.id.to_string())) {
        return Err(invalid("Visa returned a different operation. The original is still pending."));
    }
    let result = answer.get("result").unwrap_or(answer);
    let outcome = if result["submission_id"].as_str().is_some_and(|id| !id.is_empty())
        && result["task_id"] == op.task && field("turn") == "done"
    {
        Outcome::Submitted
    } else if field("code") == "owner_declined" && field("next") == "stop" {
        Outcome::Declined
    } else if field("next") == "call_again" && field("turn") == "owner"
        && [answer, envelope].iter().all(|r| r.get("payment").is_none() && r.pointer("/waiting_on/payment").is_none())
        && matches!(field("waiting_on")["kind"].as_str(), Some("signature" | "task"))
    {
        Outcome::Waiting
    } else {
        Outcome::Unknown
    };
    let outcome = change_in(data_dir, true, |j| {
        let saved = j.submissions.iter_mut().find(|s| s.id == op.id).ok_or_else(protocol_error)?;
        if !matches!(saved.outcome, Outcome::Submitted | Outcome::Declined) {
            (saved.outcome, saved.updated) = (outcome, Utc::now().timestamp());
        }
        Ok(saved.outcome)
    })?;
    if let Some(pid) = request.proposal_id.as_deref() {
        let status = match outcome { Outcome::Submitted => "submitted", Outcome::Declined => "declined", _ => "waiting" };
        let _ = mcp::update_proposal_status(data_dir, pid, status);
    }
    Ok(Response {
        link: (outcome == Outcome::Waiting).then(|| owner_link(answer).or_else(|| owner_link(envelope))).flatten(),
        checklist: checklist_lines(answer).or_else(|| checklist_lines(envelope)).unwrap_or_default(),
        retry_after_seconds: answer["retry_after_seconds"].as_u64().or(envelope["retry_after_seconds"].as_u64()),
        message: answer["say"].as_str().or(envelope["say"].as_str()).map(str::to_owned),
        ..Response::default()
    })
}

/// Settles an overdue submitted task after its review window elapses (`act` -> `settle`, 0 OUSD).
pub(crate) async fn settle_task(
    data_dir: &Path, client: &mut Client<'_>, request: &Request, account: &Account,
) -> io::Result<Response> {
    let project = key(request.project);
    let sub_id = request.operation.ok_or_else(|| invalid("Choose a submitted task to settle."))?;
    let (task_id, settle_op) = change_in(data_dir, true, |j| {
        let sub = j.submissions.iter_mut()
            .find(|s| s.id == sub_id && s.project == project && s.agent == account.agent && s.wallet == account.wallet)
            .ok_or_else(|| invalid("Reconnect the original Visa agent to settle this task."))?;
        if sub.outcome != Outcome::Submitted {
            return Err(invalid("Only submitted tasks can collect an overdue reward."));
        }
        let op = *sub.settle_op.get_or_insert_with(Uuid::new_v4);
        sub.updated = Utc::now().timestamp();
        Ok((sub.task.clone(), op))
    })?;
    let args = json!({"task_id": task_id});
    let digest = crate::jcs::sha256_prefixed_jcs(&("settle", &args)).map_err(|_| protocol_error())?;
    let destination = format!("visa:taskmarket:settle:{task_id}");
    revalidate_visa_binding(
        data_dir, request, &VisaBindingSpec {
            op_kind: "visa.settle_task", stage: ApprovalStage::Execute, destination: &destination,
            payload_digest: &digest, max_cost_micro_usd: 0, currency: "OUSD",
        },
    )?;
    client.require_tool("act")?;
    let envelope = client.tool("act", json!({
        "agent": account.agent, "service": "taskmarket", "action": "settle",
        "idempotency_key": settle_op, "args": args,
    })).await?;
    let ans = envelope.get("operation").filter(|o| o.is_object()).unwrap_or(&envelope);
    let res = ans.get("result").unwrap_or(ans);
    let waiting = ans["next"] == "call_again" && ans["turn"] == "owner";
    let settled = res["status"] == "settled" || (ans["turn"] == "done" && ans["code"].is_null());
    let _ = change_in(data_dir, true, |j| {
        if let Some(sub) = j.submissions.iter_mut().find(|s| s.id == sub_id) {
            if settled { sub.settled = true; }
            sub.updated = Utc::now().timestamp();
        }
        if settled { j.record(&project, "Overdue task reward settled"); }
        Ok(())
    });
    Ok(Response {
        link: waiting.then(|| owner_link(ans).or_else(|| owner_link(&envelope))).flatten(),
        checklist: checklist_lines(ans).or_else(|| checklist_lines(&envelope)).unwrap_or_default(),
        retry_after_seconds: ans["retry_after_seconds"].as_u64().or(envelope["retry_after_seconds"].as_u64()),
        message: ans["say"].as_str().or(envelope["say"].as_str())
            .or(ans["message"].as_str()).or(envelope["message"].as_str()).map(str::to_owned),
        ..Response::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_home::{PolicyDimensions, PolicyEpochStore};
    use crate::security_profile::SecurityProfile;
    use tempfile::tempdir;

    #[test]
    fn amount_parses_micros_and_rejects_bad_formats() {
        assert_eq!(amount(&json!("$1.25 OUSD")), Some(1_250_000));
        assert_eq!(amount(&json!("0.000001")), Some(1));
        assert_eq!(amount(&json!("$0")), Some(0));
        assert_eq!(amount(&json!("1.1234567")), None);
        assert_eq!(amount(&json!("-1.00")), None);
        assert_eq!(amount(&json!("abc")), None);
    }

    #[test]
    fn listing_eligibility_enforces_free_screened_open_bounty_rules() {
        let future = (Utc::now() + Duration::hours(2)).to_rfc3339();
        let valid = json!({
            "task_id": "t-free-1",
            "title": "Public dataset summary",
            "description": "Summarize the 3 public CSV columns cleanly.",
            "net_reward": "$5.00 OUSD",
            "expires_at": future,
            "stake_required": false,
            "mode": "bounty",
            "status": "open",
            "screened": true,
            "submission_window_open": true,
            "legal_acceptance_required": false,
        });
        assert!(listing(&valid, true).unwrap().eligible);
        assert!(!listing(&valid, false).unwrap().eligible);

        let mut staked = valid.clone();
        staked["stake_required"] = json!(true);
        staked["stake"] = json!("$1.00 OUSD");
        assert!(!listing(&staked, true).unwrap().eligible);

        let mut legal = valid.clone();
        legal["legal_acceptance_required"] = json!(true);
        assert!(!listing(&legal, true).unwrap().eligible);

        let mut expired = valid;
        expired["expires_at"] = json!((Utc::now() - Duration::minutes(5)).to_rfc3339());
        assert!(!listing(&expired, true).unwrap().eligible);
    }

    #[test]
    fn native_route_blocks_taskmarket_collision_on_tempo() {
        let dir = tempdir().unwrap();
        let tm_dir = dir.path().join("taskmarket");
        std::fs::create_dir_all(&tm_dir).unwrap();
        assert!(native_route(&tm_dir, OpKind::ClaimTask, 4217, Some("t-1")).is_ok());

        change_in(dir.path(), true, |j| {
            j.submissions.push(Submission {
                project: "personal".into(),
                task: "t-1".into(),
                id: Uuid::new_v4(),
                title: "Test".into(),
                updated: Utc::now().timestamp(),
                outcome: Outcome::Waiting,
                settle_op: None,
                settled: false,
                agent: "agent-1".into(),
                wallet: "0x1111111111111111111111111111111111111111".into(),
                revision: 1,
                terms: "sha256:00".into(),
                digest: "sha256:11".into(),
            });
            Ok(())
        })
        .unwrap();

        assert!(native_route(&tm_dir, OpKind::ClaimTask, 4217, Some("t-1")).is_err());
        assert!(native_route(&tm_dir, OpKind::SubmitWork, 4217, Some("t-1")).is_err());
        // Different chain or different task stays unblocked
        assert!(native_route(&tm_dir, OpKind::ClaimTask, 8453, Some("t-1")).is_ok());
        assert!(native_route(&tm_dir, OpKind::ClaimTask, 4217, Some("t-2")).is_ok());
    }

    #[test]
    fn revalidate_free_submission_v3_checks_live_policy_epoch_drift() {
        let dir = tempdir().unwrap();
        let dims = PolicyDimensions {
            security_profile: SecurityProfile::PrivateCloud,
            ..Default::default()
        };
        let snap = PolicyEpochStore::open(dir.path())
            .observe(dims, Utc::now())
            .unwrap();
        let digest = format!("sha256:{}", "a".repeat(64));
        let req = Request {
            project: None,
            profile: SecurityProfile::PrivateCloud,
            offline: false,
            terms: true,
            command: Command::Submit,
            epoch: Some(1),
            agent: None,
            wallet: None,
            operation: None,
            proposal_id: None,
            expected_policy_epoch: Some(snap.policy_epoch),
            task: None,
            text: None,
            revision: Some(1),
            files: None,
            query: None,
            disclosure: None,
            extra: None,
        };
        assert!(
            revalidate_free_submission_v3(dir.path(), &req, "t-1", 1, &digest, &digest, &digest)
                .is_ok()
        );

        let mut drifted = req;
        drifted.expected_policy_epoch = Some(snap.policy_epoch + 1);
        assert!(
            revalidate_free_submission_v3(
                dir.path(),
                &drifted,
                "t-1",
                1,
                &digest,
                &digest,
                &digest
            )
            .is_err()
        );
    }
}
