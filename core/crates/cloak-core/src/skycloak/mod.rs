//! Cross-platform NOCA-grade Skycloak supervision spine (Phase 1) and Rust computer controller
//! over MIT-only `cua-driver` (Phase 2).

pub mod controller;
pub mod guide;
pub mod lite;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use controller::{
    ActionableTarget, BasicSuccessorService, BoundedLocalDriverBackend, BoundedStateStore,
    ControllerActionReceipt, ControllerActionRequest, CuaDriverProbe, EmergencyStopReport,
    HeldInputEntry, HeldInputLedger, IdempotencyOutcome, IdempotencyRecordState,
    IdempotencyService, InputClass, InputPressState, InputReleaseStep, LiveTargetProbe,
    PhysicalActionKind, PrincipalIdAuthority, ReadableObservation, ReconcileRejection,
    SemanticActionKind, SemanticElement, SemanticSubprocessSupervisor, SkycloakComputerController,
    SkycloakDriverBackend, StrictReconciler, TargetLease, WindowBounds, probe_mit_cua_driver,
};
pub use guide::{
    ArchiveHandoffSummary, CompletionAssessment, CompletionVerdict, EvidenceLedger, EvidenceStep,
    ObservationSourceKind, PacingDecision, PacingSnapshot, PacingState, PredictionPacingGate,
    RequirementCheck, RequirementVerdict, ResumePolicyGuard, ResumePolicyLimits,
    SkillVerificationCheck, ToolMutationClass, UncertainCallRecord, UncertainCallResolution,
    assess_completion, classify_tool_mutation,
};
pub use lite::{
    LiteControllerRunner, LiteRunReport, LiteStepKind, LiteStepPlan, LiteStepStatus, LiteWalRecord,
    LiteWalStore, default_lite_wal_path, run_deterministic_verification_suite,
};

/// Operating mode of Skycloak on this device (defaults to `Guide`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkycloakMode {
    /// Observes live turns, highlights targets, and provides Pause/Step/Redirect/Stop with zero
    /// synthetic desktop clicks or keystrokes.
    #[default]
    Guide,
    /// Owner-leased bounded actions gated by `StrictReconciler`, `HeldInputLedger`,
    /// `IdempotencyService`, and `ApprovalBindingV3`.
    Act,
}

impl SkycloakMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Guide => "Guide",
            Self::Act => "Act",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SkycloakError {
    #[error("Skycloak input admission is closed: {0}")]
    AdmissionClosed(String),
    #[error("Act mode requires an active owner target lease and approval.")]
    TargetLeaseRequired,
    #[error("Cannot acquire input ownership while held-input releases are unresolved.")]
    UnresolvedHeldInputs,
    #[error("Observation failed strict reconciliation: {0}")]
    ReconcileRejected(ReconcileRejection),
    #[error(
        "Semantic action failed ({0}); silent fallback to blind coordinate clicks is forbidden."
    )]
    SemanticFallbackForbidden(String),
    #[error("Idempotency key conflict for '{0}': payload digest differs from recorded request.")]
    IdempotencyConflict(String),
    #[error("Action '{0}' is in an uncertain state and requires reconciliation: {1}")]
    ActionUncertain(String, String),
    #[error("Resume rejected: {0}")]
    ResumeRejected(String),
    #[error("Driver error: {0}")]
    Driver(String),
    #[error("Storage error: {0}")]
    Storage(String),
}
