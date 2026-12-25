//! Strictly file-disjoint Cloak desktop sphere renderers (`WP-0C` / Wave 2 ready).

pub mod apps;
pub mod chat;
pub mod cloud;
pub mod help;
pub mod local;
pub mod private_funds;
mod quill;
pub mod regents;
pub mod settings;
pub(crate) mod shared_integration;
pub mod work;

fn task_pacing_label<'a>(gate: &cloak_core::skycloak::PacingSnapshot, running: &'a str) -> &'a str {
    use cloak_core::skycloak::PacingState;
    match gate.state {
        PacingState::Running if gate.pending_redirect.is_some() => "Redirect queued",
        PacingState::Running => running,
        PacingState::Paused { .. } if gate.waiting_before_prediction => "Paused",
        PacingState::Paused { .. } => "Pausing after this step…",
        PacingState::StepOnce => "One step queued",
        PacingState::Stopped { .. } => "Stopping…",
    }
}
