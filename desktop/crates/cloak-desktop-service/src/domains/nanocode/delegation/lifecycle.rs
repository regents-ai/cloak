//! Both the chat controls and Agent Home operate on the same child receipt.
use super::*;
use jobs::{Binding, binding, list, project, update};

fn owning_grant(g: &ServiceInner, b: &Binding) -> Option<ProjectGrant> {
    let ws = &g.workspace_agent;
    let t = ws.thread_by_id(&b.thread)?;
    let grant = ws.grants.get(&b.grant)?;
    (online(g)
        && g.meta.policy_epoch == b.epoch
        && !ws.gate_store.is_tombstoned(&b.thread)
        && t.active_run_generation == b.generation
        && t.mode == ChatMode::Agent
        && !t.exclude_personal_context
        && t.return_destination.is_none()
        && t.project_grant_id.as_ref() == Some(&b.grant)
        && t.effective_route_id() == b.route
        && t.messages
            .iter()
            .any(|m| m.id == b.message && m.role == "assistant")
        && !grant.revoked
        && grant.generation == b.grant_generation)
        .then(|| grant.clone())
}

pub(super) fn validate(
    service: &DesktopService,
    dir: &Path,
    row: &DurableJob,
) -> Result<ProjectGrant, Error> {
    let b = binding(row).ok_or(UNAVAILABLE)?;
    if row.principal_id != service.owner_principal_id {
        return Err(UNAVAILABLE);
    }
    let grant = service
        .with_inner(|g| owning_grant(g, &b))
        .ok_or(Error::GrantRevoked)?;
    if row.project_id != Some(stable_id(&grant.dir_identity)) {
        return Err(Error::GrantRevoked);
    }
    enabled(&PeerBridge::open(dir), &grant)?;
    if b.destination == Destination::Peer
        && let Some(app) = b.app
        && !local::app_available(service, app, b.revision)
    {
        return Err(Error::GrantRevoked);
    }
    Ok(grant)
}

pub(crate) fn authorize(
    service: &DesktopService,
    dir: &Path,
    id: Uuid,
    delegated: bool,
) -> Result<(), String> {
    if !delegated {
        return Ok(());
    }
    let stale = "This request changed. Ask again in Chat.";
    let row = list(dir)
        .map_err(|_| stale)?
        .into_iter()
        .find(|j| j.job_id == id)
        .ok_or(stale)?;
    if Utc::now() >= row.created_at + chrono::Duration::minutes(10)
        || validate(service, dir, &row).is_err()
    {
        resolved(service, dir, id, JobState::Cancelled, None);
        return Err(stale.into());
    }
    let current = update(dir, id, |j, _| {
        if j.state != JobState::AwaitingApproval || j.proposal_id != Some(id) {
            return false;
        }
        j.state = JobState::Running;
        j.owner_session_id = Some(current_runtime_session_id().into());
        j.proposal_id = None;
        true
    })
    .map_err(|_| stale)?;
    service.with_inner(|g| project(g, &current));
    Ok(())
}

pub(crate) fn resolved(
    service: &DesktopService,
    dir: &Path,
    id: Uuid,
    state: JobState,
    seq: Option<u64>,
) {
    if let Ok(row) = update(dir, id, |j, b| {
        if !matches!(j.state, JobState::Running | JobState::AwaitingApproval) {
            return false;
        }
        if j.state == JobState::AwaitingApproval && j.proposal_id != Some(id) {
            return false;
        }
        if state == JobState::Cancelled && j.proposal_id != Some(id) {
            return false;
        }
        j.state = state;
        j.proposal_id = None;
        b.seq = seq;
        true
    }) {
        service.with_inner(|g| project(g, &row));
    }
}

pub(super) fn cancel(
    service: &DesktopService,
    dir: &Path,
    job: DurableJob,
) -> Result<DurableJob, Error> {
    let id = job.job_id;
    let b = binding(&job).ok_or(UNAVAILABLE)?;
    if job.principal_id != service.owner_principal_id {
        return Err(UNAVAILABLE);
    }
    if job.state.is_terminal_prunable()
        || matches!(
            job.state,
            JobState::StopRequested | JobState::StopUnconfirmed
        )
    {
        return Ok(job);
    }
    if job.state == JobState::AwaitingApproval && job.proposal_id == Some(id) {
        let bridge = PeerBridge::open(dir);
        let note = Some("Cancelled in Chat.".into());
        let declined = match b.destination {
            Destination::Gemini => bridge.reject_spawn_proposal(id, note).is_ok(),
            Destination::Peer => bridge.reject_proposal(id, note).is_ok(),
        };
        if declined {
            resolved(service, dir, id, JobState::Cancelled, None);
            return list(dir)?
                .into_iter()
                .find(|x| x.job_id == id)
                .ok_or(UNAVAILABLE);
        }
    }
    // Stopping never applies or discards a pending patch.
    let workers = service.with_inner(|g| g.peer_workers.clone());
    if job.state == JobState::AwaitingApproval && job.proposal_id.is_none() {
        return Ok(job);
    }
    let stopping = update(dir, id, |j, _| {
        if j.state.is_terminal_prunable() {
            return false;
        }
        j.state = JobState::StopRequested;
        true
    })?;
    service.with_inner(|g| project(g, &stopping));
    if b.destination == Destination::Gemini
        && workers
            .stop_worker(id, "Stopped by the parent task.")
            .is_ok()
    {
        return Ok(stopping);
    }
    // A delivered peer message cannot be recalled. Never claim it was cancelled.
    let unknown = update(dir, id, |j, _| {
        if j.state == JobState::StopRequested {
            j.state = JobState::StopUnconfirmed;
        }
        true
    })?;
    service.with_inner(|g| project(g, &unknown));
    Ok(unknown)
}

// Invoked by the existing turn, lock and project teardown paths, outside the service lock.
pub(crate) fn stop_matching(service: &DesktopService, parent: Option<Uuid>, grant: Option<&str>) {
    let dir = service.data_dir();
    let Ok(jobs) = list(&dir) else {
        return;
    };
    for row in jobs {
        let Some(b) = binding(&row) else {
            continue;
        };
        if parent.is_some_and(|p| Some(p) != row.parent_job_id)
            || grant.is_some_and(|id| b.grant != id)
            || !matches!(
                row.state,
                JobState::Running | JobState::AwaitingApproval | JobState::Queued
            )
        {
            continue;
        }
        let _ = cancel(service, &dir, row);
    }
}

// Only the authenticated Door reply path can wake a waiting conversation. A project peek cannot.
pub(crate) fn reply_received(
    weak: &std::sync::Weak<std::sync::Mutex<ServiceInner>>,
    dir: &Path,
    app: Uuid,
    receipt: &Value,
) {
    let (Some(slug), Some(seq), Some(inner)) = (
        receipt["channel"].as_str(),
        receipt["replyTo"].as_u64(),
        weak.upgrade(),
    ) else {
        return;
    };
    let bridge = PeerBridge::open(dir);
    let Ok(Some(out)) = bridge.store().message_for_sequence(slug, seq) else {
        return;
    };
    let Some(id) = out.proposal_id else {
        return;
    };
    if !bridge
        .store()
        .matched_reply(slug, seq, app)
        .is_ok_and(|r| r.is_some())
    {
        return;
    }
    let Ok(row) = update(dir, id, |j, b| {
        if j.state != JobState::Running
            || b.destination != Destination::Peer
            || b.app != Some(app)
            || b.seq.is_some_and(|s| s != seq)
        {
            return false;
        }
        b.seq = Some(seq);
        j.state = JobState::Completed;
        true
    }) else {
        return;
    };
    if let Ok(mut g) = inner.lock() {
        project(&mut g, &row);
    }
}

impl DesktopService {
    pub fn workspace_child_visible(&self, thread: &str, message: u64, id: Uuid) -> bool {
        self.with_inner(|g| !g.meta.locked && !g.workspace_agent.gate_store.is_tombstoned(thread)
            && g.workspace_agent.thread_by_id(thread).is_some_and(|t|
                t.project_grant_id.as_ref().and_then(|grant|g.workspace_agent.grants.get(grant)).is_some_and(|grant| !grant.revoked)
                && t.work_traces.get(&message).is_some_and(|trace| trace.steps.iter().any(|s|
                    matches!(s.kind, workspace_agent::WorkTraceStepKind::Child {id: child,..} if child==id)))))
    }

    /// Scope shared Chat controls to the same receipt that the originating assistant can see.
    fn child_for_message(
        &self,
        thread: &str,
        message: u64,
        id: Uuid,
    ) -> Result<(DurableJob, Binding, ProjectGrant), String> {
        let unavailable = "This task is no longer available here.";
        let job = list(&self.data_dir())
            .map_err(|_| unavailable)?
            .into_iter()
            .find(|j| j.job_id == id && j.principal_id == self.owner_principal_id)
            .ok_or(unavailable)?;
        let b = binding(&job).ok_or(unavailable)?;
        if b.thread != thread || b.message != message {
            return Err(unavailable.into());
        }
        let grant = self
            .with_inner(|g| {
                let ws = &g.workspace_agent;
                let t = ws.thread_by_id(thread)?;
                let grant = ws.grants.get(&b.grant)?;
                (!g.meta.locked
                    && !ws.gate_store.is_tombstoned(thread)
                    && t.project_grant_id.as_ref() == Some(&b.grant)
                    && !grant.revoked
                    && grant.generation == b.grant_generation
                    && t.messages
                        .iter()
                        .any(|m| m.id == message && m.role == "assistant"))
                .then(|| grant.clone())
            })
            .ok_or(unavailable)?;
        Ok((job, b, grant))
    }

    pub fn workspace_stop_child(&self, thread: &str, message: u64, id: Uuid) -> Result<(), String> {
        let (job, _, _) = self.child_for_message(thread, message, id)?;
        cancel(self, &self.data_dir(), job)
            .map(|_| ())
            .map_err(|_| "Check the task in Agent Home.".into())
    }

    /// Human preview is read-only. The parent's delivery marker is never consumed here.
    pub fn workspace_child_preview(
        &self,
        thread: &str,
        message: u64,
        id: Uuid,
    ) -> Result<String, String> {
        let (job, b, grant) = self.child_for_message(thread, message, id)?;
        let dir = self.data_dir();
        if job.state != JobState::Completed {
            return Err(jobs::outcome(&job).into());
        }
        let result = local::result(self, &PeerBridge::open(&dir), &grant.root_path, &job, &b)
            .ok()
            .flatten()
            .ok_or("Only the receipt is available. Check Agent Home.")?;
        let text =
            jobs::masked_result(&dir, &result).map_err(|_| "Review this result in Agent Home.")?;
        self.child_for_message(thread, message, id)?;
        Ok(text)
    }
}
