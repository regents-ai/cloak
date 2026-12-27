//! Retain only control metadata. The project's opt-in channel already owns any saved result.
use super::*;
use cloak_core::agent_home::{
    AgentHomeError, DurableJob, JobJournal, JobState, current_runtime_session_id,
};

pub const OPERATION: &str = "peer.worker";

fn redacted(snapshot: &CliWorkerSnapshot) -> Result<DurableJob, String> {
    let mut row = snapshot.clone();
    row.title = "Gemini task".into();
    row.caller_label = "Agent".into();
    row.active_step = None;
    row.conversation_id = None;
    row.error_summary = None;
    row.response_preview = None;
    row.worktree_diff_stat = None;
    row.worktree_patch_preview = None;
    let state = if row.state == CliWorkerState::Interrupted {
        JobState::StopUnconfirmed
    } else if row.reviewable() {
        JobState::AwaitingApproval
    } else {
        match row.state {
            CliWorkerState::Running | CliWorkerState::Stopping => JobState::Running,
            CliWorkerState::Completed => JobState::Completed,
            CliWorkerState::Stopped => JobState::Stopped,
            CliWorkerState::Discarded => JobState::Cancelled,
            _ => JobState::Failed,
        }
    };
    Ok(DurableJob {
        job_id: row.worker_id,
        op_id: OPERATION.into(),
        state,
        created_at: row.started_at,
        updated_at: Utc::now(),
        checkpoint_json: Some(serde_json::to_value(row).map_err(|e| e.to_string())?),
        ..Default::default()
    })
}

pub(super) fn start(
    dir: &Path,
    snapshot: &CliWorkerSnapshot,
    reserved: bool,
) -> Result<(), String> {
    if !reserved {
        let row = redacted(snapshot)?;
        return JobJournal::open(dir)
            .and_then(|mut journal| journal.start_once(row))
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    save(dir, snapshot)
}

// Keep the parent, its disclosure scope and the one-time delivery marker when recording progress.
pub(super) fn save(dir: &Path, snapshot: &CliWorkerSnapshot) -> Result<(), String> {
    let row = redacted(snapshot)?;
    JobJournal::open(dir)
        .and_then(|mut journal| {
            journal.mutate_job(row.job_id, |existing| {
                let old = existing.checkpoint_json.as_ref();
                let mut checkpoint = row.checkpoint_json.unwrap_or_default();
                if existing.op_id != OPERATION {
                    return Err(AgentHomeError::Invalid(
                        "Task belongs to another operation.".into(),
                    ));
                }
                if row.state == JobState::Running
                    && (existing.state != JobState::Running
                        || existing.owner_session_id.as_deref()
                            != Some(current_runtime_session_id())
                        || existing.parent_job_id.is_none()
                        || old.is_none_or(|v| {
                            v.get("delegation").is_none() || v.get("workerId").is_some()
                        }))
                {
                    return Err(AgentHomeError::Invalid(
                        "This worker is no longer queued.".into(),
                    ));
                }
                if let Some(binding) = old.and_then(|v| v.get("delegation")) {
                    checkpoint["delegation"] = binding.clone();
                }
                existing.checkpoint_json = Some(checkpoint);
                existing.updated_at = row.updated_at;
                existing.state = row.state;
                Ok(())
            })
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(super) fn load(dir: &Path) -> VecDeque<LiveWorkerEntry> {
    let mut jobs = JobJournal::open(dir)
        .and_then(|journal| journal.list())
        .unwrap_or_default();
    // Keep every pending review, then fill the remaining slots with recent outcomes.
    // Applying an older patch is itself a recent outcome.
    jobs.retain(|j| j.op_id == OPERATION);
    jobs.sort_by_key(|job| {
        (
            job.state.is_terminal_prunable(),
            std::cmp::Reverse(job.updated_at),
        )
    });
    let mut entries = VecDeque::new();
    for job in jobs {
        let Some(mut snap) = job
            .checkpoint_json
            .and_then(|v| serde_json::from_value::<CliWorkerSnapshot>(v).ok())
        else {
            continue;
        };
        if job.job_id != snap.worker_id {
            continue;
        }
        if snap.state.is_active() {
            snap.state = CliWorkerState::Interrupted;
            snap.error_summary = Some(
                "Cloak closed before the result arrived. Check the project before retrying.".into(),
            );
            if snap.isolated_worktree {
                snap.worktree_status = Some(WorktreeReviewState::ReadyForReview);
            }
        }
        if entries.len() >= MAX_RETAINED_WORKERS && !snap.reviewable() {
            continue;
        }
        entries.push_front(LiveWorkerEntry {
            snap,
            started_monotonic: Instant::now(),
            process: None,
            stop_requested: false,
            worktree_busy: false,
        });
    }
    entries
}
