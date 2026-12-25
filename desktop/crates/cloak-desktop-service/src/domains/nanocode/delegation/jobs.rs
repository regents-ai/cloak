use super::*;
use crate::domains::workspace_agent::{
    ConversationThread, WorkTraceStep, WorkTraceStepKind, WorkTraceVerdict,
};
use crate::service::broadcast_workspace_update;
use cloak_core::agent_home::AgentHomeError;
use cloak_pack_peer_bridge::shield::{sanitize_inbound_preview, sanitize_outbound_message};

// The journal contains control data. Prompt, answer, filesystem paths and provider secrets stay out of it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Binding {
    pub thread: String,
    pub message: u64,
    pub generation: u64,
    pub grant: String,
    pub grant_generation: u64,
    pub epoch: u64,
    pub route: String,
    pub destination: Destination,
    pub target: Uuid,
    pub app: Option<Uuid>,
    pub revision: Option<Uuid>,
    pub payload: String,
    pub previous: Option<Uuid>,
    pub seq: Option<u64>,
    pub delivered: bool,
}

pub(super) fn binding(row: &DurableJob) -> Option<Binding> {
    row.parent_job_id?;
    serde_json::from_value(row.checkpoint_json.as_ref()?.get("delegation")?.clone()).ok()
}

pub(super) fn journal(dir: &Path) -> Result<JobJournal, Error> {
    JobJournal::open(dir).map_err(|_| Error::ActionFailed("job_store_unavailable"))
}

pub(super) fn list(dir: &Path) -> Result<Vec<DurableJob>, Error> {
    journal(dir)?
        .list()
        .map_err(|_| Error::ActionFailed("job_store_unavailable"))
}

pub(super) fn update(
    dir: &Path,
    id: Uuid,
    change: impl FnOnce(&mut DurableJob, &mut Binding) -> bool,
) -> Result<DurableJob, Error> {
    journal(dir)?
        .mutate_job(id, |j| {
            let mut b =
                binding(j).ok_or_else(|| AgentHomeError::Invalid("Unknown child.".into()))?;
            if !change(j, &mut b) {
                return Err(AgentHomeError::Invalid("Task changed.".into()));
            }
            j.checkpoint_json.as_mut().expect("bound task")["delegation"] = json!(b);
            j.updated_at = Utc::now();
            Ok(())
        })
        .map_err(|_| Error::ActionFailed("task_changed"))
}

pub(super) fn busy(state: JobState) -> bool {
    matches!(
        state,
        JobState::Running | JobState::Queued | JobState::StopRequested
    )
}

pub(super) fn outcome(job: &DurableJob) -> &'static str {
    if job.state == JobState::AwaitingApproval && job.proposal_id.is_none() {
        return "Review changes";
    }
    if job.state == JobState::Failed
        && let Some(outcome) = job.checkpoint_json.as_ref().and_then(|v| v.get("state"))
        && let Ok(worker) = serde_json::from_value::<cloak_pack_peer_bridge::workers::CliWorkerState>(
            outcome.clone(),
        )
    {
        return worker.label();
    }
    if job.state == JobState::StopUnconfirmed
        && binding(job).is_some_and(|b| b.destination == Destination::Peer)
    {
        return "Can’t recall message";
    }
    state_label(job.state)
}

pub(super) fn state_label(state: JobState) -> &'static str {
    match state {
        JobState::AwaitingApproval => "Pending approval",
        JobState::Queued => "Queued",
        JobState::Running => "Working",
        JobState::Completed => "Ready",
        JobState::Failed => "Failed",
        JobState::Cancelled => "Cancelled",
        JobState::Stopped => "Stopped",
        JobState::StopRequested => "Stopping",
        JobState::StopUnconfirmed => "Stop unconfirmed",
        _ => "Check status",
    }
}

pub(super) fn project(g: &mut ServiceInner, job: &DurableJob) {
    project_named(g, job, None);
}

fn project_named(g: &mut ServiceInner, job: &DurableJob, title: Option<String>) {
    let Some(b) = binding(job) else { return };
    if g.meta.locked || g.workspace_agent.gate_store.is_tombstoned(&b.thread) {
        return;
    }
    let Some(t) = g.workspace_agent.thread_mut_by_id(&b.thread) else {
        return;
    };
    if project_row(t, job, &b, title) {
        broadcast_workspace_update(g, Some(b.thread));
    }
}

// Saved chats keep the title. State may have advanced after the last chat checkpoint.
pub(crate) fn restore_children(dir: &Path, threads: &mut [std::sync::Arc<ConversationThread>]) {
    if threads.is_empty() {
        return;
    }
    let Ok(rows) = list(dir) else { return };
    for job in rows.iter().rev() {
        let Some(b) = binding(job) else { continue };
        if let Some(t) = threads.iter_mut().find(|t| t.id == b.thread) {
            project_row(std::sync::Arc::make_mut(t), job, &b, None);
        }
    }
}

fn project_row(
    t: &mut ConversationThread,
    job: &DurableJob,
    b: &Binding,
    title: Option<String>,
) -> bool {
    if !t
        .messages
        .iter()
        .any(|m| m.id == b.message && m.role == "assistant")
    {
        return false;
    }
    let steps = &mut t.work_traces.entry(b.message).or_default().steps;
    let approval = job.state == JobState::AwaitingApproval;
    let mut step = WorkTraceStep {
        kind: WorkTraceStepKind::Child {
            id: job.job_id,
            state: job.state,
            delivered: b.delivered,
        },
        tool_name: title.unwrap_or_else(|| b.destination.name().to_string()),
        summary: outcome(job).into(),
        elapsed_ms: (job.updated_at - job.created_at).num_milliseconds().max(0) as u64,
        verdict: if approval {
            WorkTraceVerdict::Staged
        } else {
            WorkTraceVerdict::Allowed
        },
        redaction_count: 0,
    };
    if let Some(old) = steps
        .iter_mut()
        .find(|s| matches!(s.kind, WorkTraceStepKind::Child{id,..} if id == job.job_id))
    {
        step.tool_name.clone_from(&old.tool_name);
        if old == &step || old.elapsed_ms > step.elapsed_ms {
            return false;
        }
        if matches!(
            old.kind,
            WorkTraceStepKind::Child {
                delivered: true,
                ..
            }
        ) && !b.delivered
        {
            return false;
        }
        if matches!(old.kind, WorkTraceStepKind::Child{state,..} if state.is_terminal_prunable() && !job.state.is_terminal_prunable())
        {
            return false;
        }
        *old = step;
    } else {
        steps.push(step);
    }
    true
}

pub(super) fn masked_result(dir: &Path, answer: &str) -> Result<String, Error> {
    sanitize_outbound_message(
        &sanitize_inbound_preview(answer),
        &crate::domains::peer_bridge::private_terms(dir),
    )
    .map(|v| v.masked_text)
    .map_err(|_| Error::ActionFailed("review_result_locally"))
}

impl Context<'_> {
    pub(super) fn continuation(&self) -> Option<String> {
        if !matches!(self.turn.route_id.as_str(), "local" | "external_local") {
            return None;
        }
        let ids = list(&self.dir)
            .ok()?
            .into_iter()
            .filter(|row| {
                row.state == JobState::Completed
                    && binding(row).is_some_and(|b| {
                        b.thread == self.turn.thread_id
                            && !b.delivered
                            && self.owned(row.job_id).is_ok()
                    })
            })
            .take(MAX_CHILDREN)
            .map(|r| r.job_id.to_string())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return None;
        }
        Some(format!(
            "Ready results in this chat: {}. Use agent_wait to read relevant answers once. Do not start them again.",
            ids.join(", ")
        ))
    }

    pub(super) fn owned(&self, id: Uuid) -> Result<DurableJob, Error> {
        let row = list(&self.dir)?
            .into_iter()
            .find(|j| j.job_id == id)
            .ok_or(UNAVAILABLE)?;
        let b = binding(&row).ok_or(UNAVAILABLE)?;
        let t = self.turn;
        if row.principal_id != self.service.owner_principal_id
            || b.thread != t.thread_id
            || row.project_id != Some(stable_id(&t.grant.dir_identity))
            || b.grant != t.grant.id
            || b.grant_generation != t.grant.generation
            || b.epoch != t.policy_epoch
            || b.route != t.route_id
            || !self.service.with_inner(|g| {
                g.workspace_agent
                    .thread_by_id(&b.thread)
                    .is_some_and(|thread| {
                        thread
                            .messages
                            .iter()
                            .any(|m| m.id == b.message && m.role == "assistant")
                    })
            })
        {
            return Err(UNAVAILABLE);
        }
        Ok(row)
    }

    pub(super) fn reserve(
        &self,
        call: &str,
        target: &local::Target,
        input: &Value,
        previous: Option<Uuid>,
        title: &str,
    ) -> Result<(DurableJob, bool), Error> {
        if call.trim().is_empty() {
            return Err(UNAVAILABLE);
        }
        let t = self.turn;
        let id = stable_id(&format!("{}:{call}", t.job_id));
        let payload = digest(&input.to_string());
        let rows = list(&self.dir)?;
        let mut count = 0;
        for job in rows {
            let Some(b) = binding(&job) else { continue };
            if job.parent_job_id != Some(t.job_id) {
                // A replay in a new turn must reconcile an uncertain original, even if the call ID changed.
                if !job.state.is_terminal_prunable()
                    && b.thread == t.thread_id
                    && b.grant == t.grant.id
                    && b.payload == payload
                    && b.target == target.id
                    && b.previous == previous
                {
                    return Ok((self.owned(job.job_id)?, false));
                }
                continue;
            }
            count += 1;
            if job.job_id == id || b.payload == payload {
                if b.payload != payload || b.target != target.id || b.previous != previous {
                    return Err(Error::ActionFailed("request_changed"));
                }
                return Ok((self.owned(job.job_id)?, false));
            }
        }
        if count >= MAX_CHILDREN {
            return Err(Error::LimitExceeded("Five child requests per turn.".into()));
        }
        let scope = Binding {
            thread: t.thread_id.clone(),
            message: t.asst_msg_id,
            generation: t.run_gen,
            grant: t.grant.id.clone(),
            grant_generation: t.grant.generation,
            route: t.route_id.clone(),
            epoch: t.policy_epoch,
            destination: target.kind,
            target: target.id,
            app: target.address.parse().ok(),
            revision: target.revision,
            payload,
            previous,
            seq: None,
            delivered: false,
        };
        let now = Utc::now();
        let row = DurableJob {
            job_id: id,
            parent_job_id: Some(t.job_id),
            principal_id: self.service.owner_principal_id,
            project_id: Some(stable_id(&t.grant.dir_identity)),
            grant_id: Some(stable_id(&t.grant.id)),
            op_id: match target.kind {
                Destination::Gemini => "peer.worker",
                Destination::Peer => "peer.message",
            }
            .into(),
            owner_session_id: Some(current_runtime_session_id().into()),
            state: JobState::Running,
            checkpoint_json: Some(json!({"delegation":scope})),
            created_at: now,
            updated_at: now,
            ..Default::default()
        };
        let row = journal(&self.dir)?
            .start_once(row)
            .map_err(|_| Error::ActionFailed("reservation_failed"))?;
        // Only the saved chat may retain a masked title. The journal never gets the user's text.
        let label = if target.kind == Destination::Gemini {
            "Gemini · Cloud"
        } else {
            &target.label
        };
        self.service
            .with_inner(|g| project_named(g, &row, Some(format!("{label} · {title}"))));
        Ok((row, true))
    }

    pub(super) fn present(&self, job: &DurableJob, consume: bool) -> Result<Value, Error> {
        let b = binding(job).ok_or(UNAVAILABLE)?;
        self.service.with_inner(|g| project(g, job));
        let mut status = json!({"taskId":job.job_id,"state":job.state,"targetId":b.target,"status":outcome(job)});
        if job.state == JobState::AwaitingApproval {
            status["next"] = json!("Review in Cloak");
        } else if job.state == JobState::StopUnconfirmed && b.destination == Destination::Peer {
            status["next"] = json!("Already delivered messages cannot be recalled.");
        } else if job.state == JobState::Completed && b.delivered {
            status["delivered"] = json!(true);
        } else if job.state == JobState::Completed && consume {
            if !matches!(self.turn.route_id.as_str(), "local" | "external_local") {
                status["next"] =
                    json!("Review the reply locally before sharing it with a cloud model.");
            } else if let Some(answer) = self.result(job, &b)? {
                let mut result = masked_result(&self.dir, &answer)?;
                // Leave room for the other four responses and JSON framing in the 24 KB pipe.
                if result.len() > 3_500 {
                    result.truncate(result.floor_char_boundary(3_500));
                    status["truncated"] = json!(true);
                }
                while serde_json::to_string(&result).map_or(usize::MAX, |s| s.len()) > 3_500
                    && !result.is_empty()
                {
                    result.truncate(result.floor_char_boundary(result.len() * 3 / 4));
                    status["truncated"] = json!(true);
                }
                self.current()?;
                let latest = update(&self.dir, job.job_id, |j, b| {
                    if j.state != JobState::Completed || b.delivered {
                        return false;
                    }
                    b.delivered = true;
                    true
                })?;
                self.service.with_inner(|g| project(g, &latest));
                status["result"] = json!(result);
            } else {
                status["next"] = json!("Result unavailable in this session. Check Agent Home.");
            }
        }
        Ok(status)
    }
}
