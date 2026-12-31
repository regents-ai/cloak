//! Human-readable activity for the Agent Home journal.
use super::{AGENT_TURN_OP_ID, ASSIGNMENT_OP_ID, CONSULT_OP_ID, JobRow, PEER_MESSAGE_OP_ID};
use cloak_core::agent_home::DurableJob;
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
            CONSULT_OP_ID => "Nanocode review",
            PEER_MESSAGE_OP_ID => "Peer message",
            other => other,
        },
        short_id(job)
    )
}

pub(super) fn summary(job: &DurableJob, caller: Option<&'static str>, reviews: usize) -> String {
    if job.op_id == PEER_MESSAGE_OP_ID {
        #[cfg(feature = "pack-peer-bridge")]
        return cloak_desktop_service::domains::agent_home::peer_message_summary(job);
        #[cfg(not(feature = "pack-peer-bridge"))]
        return "Peer Bridge unavailable".into();
    }
    let outcome = cloak_desktop_service::domains::agent_home::task_outcome(job);
    if job.op_id == CONSULT_OP_ID {
        let detail = outcome.unwrap_or("Independent · No tools or folder access");
        return job.parent_job_id.map_or_else(
            || detail.to_owned(),
            |id| format!("For task {} · {detail}", &id.to_string()[..8]),
        );
    }
    let mut parts = Vec::new();
    let connected = job.op_id == ASSIGNMENT_OP_ID;
    if connected {
        parts.push(format!(
            "From {} → Nanocode",
            caller.unwrap_or("connected app")
        ));
        if let Some(meta) = &job.checkpoint_json
            && let Some(slug) = meta["selectedRoute"]
                .as_str()
                .or_else(|| meta["requestedRoute"].as_str())
            && let Some(route) = DoorRoute::from_cli_slug(slug)
        {
            parts.push(route.display_name().into());
        }
    } else if let Some(detail) = outcome.or_else(|| {
        job.stop_unconfirmed_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }) {
        return detail.into();
    } else {
        if let Some(pid) = job.proposal_id {
            parts.push(format!("Proposal {}", &pid.to_string()[..8]));
        }
        if job.checkpoint_json.is_some() {
            parts.push("checkpoint saved".into());
        }
        let holds = job.spend_reservation_ids.len();
        if holds != 0 {
            parts.push(Format::plural(
                holds,
                "spend reservation",
                "spend reservations",
            ));
        }
    }
    let count = job.output_resource_ids.len();
    if count > 0 {
        let (one, many) = if connected {
            ("model reply", "model replies")
        } else {
            ("output artifact", "output artifacts")
        };
        parts.push(Format::plural(count, one, many));
    }
    if reviews > 0 {
        parts.push(Format::plural(reviews, "review", "reviews"));
    }
    if let Some(reason) = outcome {
        parts.push(reason.to_owned());
    }
    if parts.is_empty() {
        "Saved in Activity".into()
    } else {
        parts.join(" · ")
    }
}
