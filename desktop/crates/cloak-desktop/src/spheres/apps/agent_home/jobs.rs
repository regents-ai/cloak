//! Human-readable activity for the Agent Home journal.
use super::{AGENT_TURN_OP_ID, ASSIGNMENT_OP_ID, CONSULT_OP_ID, JobRow};
use cloak_core::agent_home::{DurableJob, JobState};
use cloak_core::security_profile::DoorRoute;
use cloak_ui_kit::Format;

pub(super) fn short_id(job: &JobRow) -> &str {
    let id = job.job_id.trim_start_matches("job-");
    id.get(..8).unwrap_or(id)
}

pub(super) fn title(job: &JobRow) -> String {
    format!(
        "{} · {}",
        match job.op_id.as_str() {
            AGENT_TURN_OP_ID => "Agent",
            ASSIGNMENT_OP_ID => "Connected task",
            CONSULT_OP_ID => "Subagent",
            other => other,
        },
        short_id(job)
    )
}

pub(super) fn summary(job: &DurableJob) -> String {
    if let Some(outcome) = cloak_desktop_service::domains::agent_home::task_outcome(job) {
        return outcome.into();
    }
    if let Some(r) = job
        .stop_unconfirmed_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return r.to_owned();
    }
    if job.op_id == CONSULT_OP_ID {
        return job.parent_job_id.map_or_else(
            || "Independent review".to_owned(),
            |id| {
                format!(
                    "For task {} · No tools or folder access",
                    &id.to_string()[..8]
                )
            },
        );
    }
    if job.op_id == ASSIGNMENT_OP_ID {
        let route = job
            .checkpoint_json
            .as_ref()
            .and_then(|v| {
                v["selectedRoute"]
                    .as_str()
                    .or_else(|| v["requestedRoute"].as_str())
            })
            .and_then(DoorRoute::from_cli_slug)
            .map_or("Connected app", DoorRoute::display_name);
        let count = job.output_resource_ids.len();
        return if count > 0 {
            format!(
                "{route} · {}",
                Format::plural(count, "model reply", "model replies")
            )
        } else {
            route.to_owned()
        };
    }
    let mut parts = Vec::new();
    if let Some(pid) = job.proposal_id {
        let s: String = pid.to_string().chars().take(8).collect();
        parts.push(format!("Proposal {s}"));
    }
    if job.checkpoint_json.is_some() {
        parts.push("checkpoint saved".into());
    }
    if !job.output_resource_ids.is_empty() {
        parts.push(Format::plural(
            job.output_resource_ids.len(),
            "output artifact",
            "output artifacts",
        ));
    }
    if !job.spend_reservation_ids.is_empty() {
        parts.push(Format::plural(
            job.spend_reservation_ids.len(),
            "spend reservation",
            "spend reservations",
        ));
    }
    if parts.is_empty() {
        "Saved in Activity".into()
    } else {
        parts.join(" · ")
    }
}

pub(super) fn label(state: JobState) -> &'static str {
    match state {
        JobState::Drafted => "Drafted",
        JobState::Rehearsing => "Rehearsing",
        JobState::AwaitingApproval => "Awaiting approval",
        JobState::Queued => "Queued",
        JobState::Running => "Running",
        JobState::StopRequested => "Stopping",
        JobState::Stopped => "Stopped",
        JobState::StopUnconfirmed => "Needs review",
        JobState::SuspendedOnSleep => "Suspended on sleep",
        JobState::Reconciling => "Needs recovery",
        JobState::Completed => "Completed",
        JobState::PartialCompleted => "Partial (recoverable)",
        JobState::Failed => "Failed",
        JobState::Cancelled => "Cancelled",
    }
}
