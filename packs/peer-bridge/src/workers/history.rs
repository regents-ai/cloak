//! Retain only control metadata. The project's opt-in channel already owns any saved result.
use super::*;
use cloak_core::agent_home::{DurableJob, JobJournal, JobState};

pub const OPERATION: &str = "peer.worker";

pub(super) fn save(dir: &Path, snapshot: &CliWorkerSnapshot) -> Result<(), String> {
    let mut row = snapshot.clone();
    row.title = "Gemini task".into();
    row.caller_label = "Agent".into();
    row.active_step = None;
    row.conversation_id = None;
    row.error_summary = None;
    row.response_preview = None;
    row.worktree_diff_stat = None;
    row.worktree_patch_preview = None;
    let state = if row.reviewable() {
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
    let job = DurableJob {
        job_id: row.worker_id,
        op_id: OPERATION.into(),
        state,
        created_at: row.started_at,
        updated_at: Utc::now(),
        checkpoint_json: Some(serde_json::to_value(row).map_err(|e| e.to_string())?),
        ..Default::default()
    };
    JobJournal::open(dir)
        .and_then(|mut journal| {
            if state == JobState::Running {
                journal.start_once(job)
            } else {
                journal.upsert(job)
            }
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
