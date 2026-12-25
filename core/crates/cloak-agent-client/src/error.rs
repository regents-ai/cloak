//! Typed errors for the Cloak Agent host client.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AgentClientError {
    #[error("A run is already active. Stop it before starting another turn.")]
    Busy,
    #[error("No project folder has been selected for this session.")]
    NoProjectSelected,
    #[error("Choose an installed built-in local model before starting.")]
    NoModelSelected,
    #[error("The project folder is invalid or unavailable: {0}")]
    InvalidProject(String),
    #[error(
        "A proposed edit is waiting for review. Apply or Discard it before starting a new turn."
    )]
    ReviewPending,
    #[error("No proposed edit is available for operation '{0}'.")]
    ProposalNotFound(String),
    #[error("The previous run could not be confirmed stopped. Clear the session to reset.")]
    StopUnconfirmed,
    #[error("Access to '{path}' was denied: {reason}")]
    FileAccessDenied { path: String, reason: String },
    #[error("Someone edited {path}. Check it again before saving.")]
    StaleFile { path: String },
    #[error("The proposed diff could not be staged: {0}")]
    InvalidPatch(String),
    #[error("Approval validation rejected applying this change ({code}): {message}")]
    ApprovalRejected { code: String, message: String },
    #[error("The project grant was revoked or changed; this run was cancelled.")]
    GrantRevoked,
    #[error("The model emitted an invalid tool call: {0}")]
    InvalidToolCall(String),
    #[error("A requested action could not run ({0}).")]
    ActionFailed(&'static str),
    #[error("Limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("The local model request failed ({code}): {message}")]
    ModelTransport { code: String, message: String },
    #[error("The agent worker could not start under required isolation: {0}")]
    ConfinementFailed(String),
    #[error("The agent worker exited unexpectedly: {0}")]
    WorkerFailed(String),
    #[error("Protocol error: {0}")]
    Protocol(String),
    #[error("Operation cancelled.")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(String),
}

impl AgentClientError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::NoProjectSelected => "no_project_selected",
            Self::NoModelSelected => "no_model_selected",
            Self::InvalidProject(_) => "invalid_project",
            Self::ReviewPending => "review_pending",
            Self::ProposalNotFound(_) => "proposal_not_found",
            Self::StopUnconfirmed => "stop_unconfirmed",
            Self::FileAccessDenied { .. } => "file_access_denied",
            Self::StaleFile { .. } => "stale_file",
            Self::InvalidPatch(_) => "invalid_patch",
            Self::ApprovalRejected { .. } => "approval_rejected",
            Self::GrantRevoked => "grant_revoked",
            Self::InvalidToolCall(_) => "invalid_tool_call",
            Self::ActionFailed(code) => code,
            Self::LimitExceeded(_) => "limit_exceeded",
            Self::ModelTransport { .. } => "model_transport_failed",
            Self::ConfinementFailed(_) => "confinement_failed",
            Self::WorkerFailed(_) => "worker_failed",
            Self::Protocol(_) => "protocol_error",
            Self::Cancelled => "cancelled",
            Self::Io(_) => "io_error",
        }
    }
}
