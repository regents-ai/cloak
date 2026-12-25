//! `cloak-agent-client`: host-owned Cloak Agent worker runtime, file grants, diff staging,
//! atomic Apply, cancellation, and passage selection.

pub mod confinement;
pub mod error;
pub mod files;
pub mod patch;
pub mod session;
pub mod transport;

pub use agent_protocol::{NumberedPassage, ProgressStage, WorkerProfile, profile_tools};
pub use confinement::{
    ConfinedWorkerProcess, locate_agent_worker_binary, macos_seatbelt_profile,
    spawn_confined_worker,
};
pub use error::AgentClientError;
pub use files::{FileReadLimits, LineEnding, ProjectGrant, ReadFileRecord, read_project_file};
pub use patch::{
    AGENT_PATCH_APPLY_OP, ApplyOutcome, OperationLedger, ReviewChangeRow, StagedProposal,
    agent_patch_artifact_digest, apply_staged_proposal, reconcile_target_bytes,
    stage_patch_proposal,
};
pub use session::{
    AgentCapabilities, AgentMessage, AgentService, AgentServiceConfig, AgentSessionSnapshot,
    PassageSelectionRequest, PeerToolHandler, PeerToolOutcome, SAMPLE_PROJECT_NAME, SAMPLE_PROMPT,
    SessionPhase, SourceExcerpt, TaskToolOutcome, TaskTools, TurnTimings, select_passages_lazy_with_worker,
    select_passages_with_worker,
};
pub use transport::{
    DoorHttpTransport, HostModelTransport, HostResponsesReply, HostResponsesRequest,
    ObservedToolCall, parse_observed_tool_calls, prepare_host_responses_payload,
};
