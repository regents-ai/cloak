//! Phase 1 — Skycloak Guide Spine:
//! - Cooperative `before_prediction` pacing gate (`Pause`, `StepOnce`, `Redirect`, `Stop`)
//! - Per-call `uncertain_call_id` tracking and stricter-only resume policy guard
//! - Role-scoped `EvidenceLedger`, archive-before-compact 5-section handoffs, and
//!   evidence-gated `CompletionAssessor` (non-citable recall/history).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use uuid::Uuid;

use super::SkycloakError;

/// Current cooperative pacing state for one `(thread_id, run_gen)` turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum PacingState {
    Running,
    Paused { reason: String },
    StepOnce,
    Stopped { reason: String },
}

/// Decision returned by `PredictionPacingGate::before_prediction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PacingDecision {
    Proceed,
    ProceedWithRedirect(String),
    Stopped(String),
}

/// Read-only snapshot of one pacing gate for GPUI supervision controls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacingSnapshot {
    pub thread_id: String,
    pub run_gen: u64,
    pub state: PacingState,
    pub predictions_admitted: u32,
    pub pending_redirect: Option<String>,
    pub waiting_before_prediction: bool,
}

#[derive(Debug)]
struct PacingInner {
    state: PacingState,
    predictions_admitted: u32,
    pending_redirect: Option<String>,
    waiting_before_prediction: bool,
}

/// Host-owned cooperative `before_prediction` gate scoped strictly to `(thread_id, run_gen)`.
#[derive(Clone, Debug)]
pub struct PredictionPacingGate {
    thread_id: String,
    run_gen: u64,
    inner: Arc<Mutex<PacingInner>>,
    notify: Arc<Notify>,
}

impl PredictionPacingGate {
    pub fn new(thread_id: impl Into<String>, run_gen: u64) -> Self {
        Self {
            thread_id: thread_id.into(),
            run_gen,
            inner: Arc::new(Mutex::new(PacingInner {
                state: PacingState::Running,
                predictions_admitted: 0,
                pending_redirect: None,
                waiting_before_prediction: false,
            })),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn thread_id(&self) -> &str {
        &self.thread_id
    }

    pub const fn run_gen(&self) -> u64 {
        self.run_gen
    }

    pub fn pause(&self, reason: impl Into<String>) {
        if let Ok(mut g) = self.inner.lock()
            && !matches!(g.state, PacingState::Stopped { .. })
        {
            g.state = PacingState::Paused {
                reason: reason.into(),
            };
        }
        self.notify.notify_waiters();
    }

    pub fn resume(&self) {
        if let Ok(mut g) = self.inner.lock()
            && !matches!(g.state, PacingState::Stopped { .. })
        {
            g.state = PacingState::Running;
        }
        self.notify.notify_waiters();
    }

    pub fn step_once(&self) {
        if let Ok(mut g) = self.inner.lock()
            && !matches!(g.state, PacingState::Stopped { .. })
        {
            g.state = PacingState::StepOnce;
        }
        self.notify.notify_waiters();
    }

    pub fn redirect(&self, instruction: impl Into<String>) {
        let trimmed = instruction.into().trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut g) = self.inner.lock()
            && !matches!(g.state, PacingState::Stopped { .. })
        {
            g.pending_redirect = Some(trimmed);
            if matches!(g.state, PacingState::Paused { .. }) {
                g.state = PacingState::Running;
            }
        }
        self.notify.notify_waiters();
    }

    pub fn stop(&self, reason: impl Into<String>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state = PacingState::Stopped {
                reason: reason.into(),
            };
        }
        self.notify.notify_waiters();
    }

    pub fn snapshot(&self) -> PacingSnapshot {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        PacingSnapshot {
            thread_id: self.thread_id.clone(),
            run_gen: self.run_gen,
            state: g.state.clone(),
            predictions_admitted: g.predictions_admitted,
            pending_redirect: g.pending_redirect.clone(),
            waiting_before_prediction: g.waiting_before_prediction,
        }
    }

    /// Awaits host pacing clearance immediately before dispatching a model prediction.
    pub async fn before_prediction(&self) -> PacingDecision {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let decision = {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                match g.state.clone() {
                    PacingState::Stopped { reason } => {
                        g.waiting_before_prediction = false;
                        Some(PacingDecision::Stopped(reason))
                    }
                    PacingState::Running => {
                        g.waiting_before_prediction = false;
                        g.predictions_admitted = g.predictions_admitted.saturating_add(1);
                        let redir = g.pending_redirect.take();
                        Some(match redir {
                            Some(note) => PacingDecision::ProceedWithRedirect(note),
                            None => PacingDecision::Proceed,
                        })
                    }
                    PacingState::StepOnce => {
                        g.waiting_before_prediction = false;
                        g.predictions_admitted = g.predictions_admitted.saturating_add(1);
                        g.state = PacingState::Paused {
                            reason: "Paused after single step.".into(),
                        };
                        let redir = g.pending_redirect.take();
                        Some(match redir {
                            Some(note) => PacingDecision::ProceedWithRedirect(note),
                            None => PacingDecision::Proceed,
                        })
                    }
                    PacingState::Paused { .. } => {
                        g.waiting_before_prediction = true;
                        None
                    }
                }
            };

            if let Some(d) = decision {
                return d;
            }
            notified.await;
        }
    }
}

/// Side-effect classification for every tool call (unknown defaults to `PossiblyMutating`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolMutationClass {
    ReadOnly,
    PossiblyMutating,
}

/// Classifies a tool invocation conservatively: unknown tools default to `PossiblyMutating`.
pub fn classify_tool_mutation(
    tool_name: &str,
    likely_mutating_hint: Option<bool>,
) -> ToolMutationClass {
    if likely_mutating_hint == Some(true) {
        return ToolMutationClass::PossiblyMutating;
    }
    let normalized = tool_name.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "read_file"
        | "list_files"
        | "search_files"
        | "vcs_status_readonly"
        | "read_passages"
        | "observe_screen"
        | "read_observation"
        | "highlight_guide"
        | "recall_context"
        | "step_details" => ToolMutationClass::ReadOnly,
        _ if likely_mutating_hint == Some(false) => ToolMutationClass::ReadOnly,
        _ => ToolMutationClass::PossiblyMutating,
    }
}

/// Explicit resolution chosen after inspecting an interrupted mutating call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UncertainCallResolution {
    ConfirmedApplied,
    ConfirmedNotApplied,
    RevertedByOwner,
    DismissedAfterManualCheck,
}

impl UncertainCallResolution {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ConfirmedApplied => "Confirmed applied",
            Self::ConfirmedNotApplied => "Confirmed not applied",
            Self::RevertedByOwner => "Reverted by owner",
            Self::DismissedAfterManualCheck => "Checked manually",
        }
    }
}

/// Persisted record of a `PossiblyMutating` tool call interrupted before confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UncertainCallRecord {
    pub uncertain_call_id: String,
    pub thread_id: String,
    pub run_gen: u64,
    pub call_id: String,
    pub tool_name: String,
    pub target_fingerprint: String,
    pub interrupted_reason: String,
    pub recorded_at: DateTime<Utc>,
    pub resolution: Option<UncertainCallResolution>,
    pub reconciled_at: Option<DateTime<Utc>>,
}

impl UncertainCallRecord {
    pub fn new(
        thread_id: impl Into<String>,
        run_gen: u64,
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        target_fingerprint: impl Into<String>,
        interrupted_reason: impl Into<String>,
    ) -> Self {
        Self {
            uncertain_call_id: format!("ucall_{}", &Uuid::new_v4().simple().to_string()[..12]),
            thread_id: thread_id.into(),
            run_gen,
            call_id: call_id.into(),
            tool_name: tool_name.into(),
            target_fingerprint: target_fingerprint.into(),
            interrupted_reason: interrupted_reason.into(),
            recorded_at: Utc::now(),
            resolution: None,
            reconciled_at: None,
        }
    }

    pub const fn is_unresolved(&self) -> bool {
        self.resolution.is_none()
    }

    pub fn resolve(&mut self, resolution: UncertainCallResolution) {
        self.resolution = Some(resolution);
        self.reconciled_at = Some(Utc::now());
    }
}

/// Bound limits compared on task resume: only strictly equal-or-tighter overrides are allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumePolicyLimits {
    pub route_id: String,
    pub model_id: String,
    pub target_fingerprint: String,
    pub max_tool_calls: u32,
    pub max_steps: u32,
    pub budget_micro_usd: Option<u64>,
}

/// Enforces config-bound task resume: rejects drifted route/target or widened limits.
pub struct ResumePolicyGuard;

impl ResumePolicyGuard {
    pub fn validate_resume(
        original: &ResumePolicyLimits,
        requested: &ResumePolicyLimits,
        unresolved_uncertain_calls: &[UncertainCallRecord],
    ) -> Result<(), SkycloakError> {
        if let Some(uc) = unresolved_uncertain_calls
            .iter()
            .find(|c| c.is_unresolved())
        {
            return Err(SkycloakError::ActionUncertain(
                uc.uncertain_call_id.clone(),
                format!(
                    "Reconcile interrupted '{}' call before resuming.",
                    uc.tool_name
                ),
            ));
        }
        if original.route_id != requested.route_id || original.model_id != requested.model_id {
            return Err(SkycloakError::ResumeRejected(
                "Route or pinned model drifted since the task paused; start a fresh turn.".into(),
            ));
        }
        if original.target_fingerprint != requested.target_fingerprint {
            return Err(SkycloakError::ResumeRejected(
                "Target workspace or window identity changed; revalidate before continuing.".into(),
            ));
        }
        if requested.max_tool_calls > original.max_tool_calls {
            return Err(SkycloakError::ResumeRejected(
                "Resume cannot widen max_tool_calls beyond the original task limit.".into(),
            ));
        }
        if requested.max_steps > original.max_steps {
            return Err(SkycloakError::ResumeRejected(
                "Resume cannot widen max_steps beyond the original task limit.".into(),
            ));
        }
        match (original.budget_micro_usd, requested.budget_micro_usd) {
            (Some(orig_cap), Some(req_cap)) if req_cap > orig_cap => {
                return Err(SkycloakError::ResumeRejected(
                    "Resume cannot raise the spending limit above the original task cap.".into(),
                ));
            }
            (Some(_), None) => {
                return Err(SkycloakError::ResumeRejected(
                    "Resume cannot remove an existing spending cap.".into(),
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

/// Provenance tag distinguishing fresh live observations from non-citable archived history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObservationSourceKind {
    /// Fresh tool/controller result observed during the active run (citable as completion proof).
    LiveToolObservation,
    /// Recalled from compacted archive via `recall_context` (never citable as fresh proof).
    ArchivedRecall,
    /// Read from prior step history via `step_details` (never citable as fresh proof).
    StepHistory,
}

impl ObservationSourceKind {
    pub const fn is_citable_evidence(self) -> bool {
        matches!(self, Self::LiveToolObservation)
    }
}

/// Compact role-scoped step observation recorded in `EvidenceLedger`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceStep {
    pub observation_id: String,
    pub step_index: u32,
    pub source_kind: ObservationSourceKind,
    pub mutation_class: ToolMutationClass,
    pub tool_name: String,
    pub summary: String,
    pub target_sha256: Option<String>,
    pub elapsed_ms: u64,
    pub ok: bool,
}

/// 5-section structured handoff created strictly after archiving raw ledger history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveHandoffSummary {
    pub archived_step_count: usize,
    pub objective: String,
    pub verified_facts: Vec<String>,
    pub active_targets: Vec<String>,
    pub uncertain_calls: Vec<String>,
    pub remaining_work: Vec<String>,
}

/// Role-scoped evidence ledger with archive-before-compact safety.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceLedger {
    steps: Vec<EvidenceStep>,
    archived_steps: Vec<EvidenceStep>,
    in_flight_call_ids: BTreeSet<String>,
}

impl EvidenceLedger {
    pub fn begin_in_flight_call(&mut self, call_id: impl Into<String>) {
        self.in_flight_call_ids.insert(call_id.into());
    }

    pub fn finish_in_flight_call(&mut self, call_id: &str) {
        self.in_flight_call_ids.remove(call_id);
    }

    pub fn has_in_flight_calls(&self) -> bool {
        !self.in_flight_call_ids.is_empty()
    }

    pub fn record_observation(
        &mut self,
        provenance: (ObservationSourceKind, ToolMutationClass),
        tool_name: impl Into<String>,
        summary: impl Into<String>,
        target_sha256: Option<String>,
        elapsed_ms: u64,
        ok: bool,
    ) -> String {
        let (source_kind, mutation_class) = provenance;
        let step_index = (self.archived_steps.len() + self.steps.len() + 1) as u32;
        let obs_id = format!("obs-{step_index:03}");
        self.steps.push(EvidenceStep {
            observation_id: obs_id.clone(),
            step_index,
            source_kind,
            mutation_class,
            tool_name: tool_name.into(),
            summary: summary.into(),
            target_sha256,
            elapsed_ms,
            ok,
        });
        obs_id
    }

    pub fn steps(&self) -> &[EvidenceStep] {
        &self.steps
    }

    pub fn archived_steps(&self) -> &[EvidenceStep] {
        &self.archived_steps
    }

    pub fn eligible_observation_ids(&self) -> Vec<String> {
        self.steps
            .iter()
            .filter(|s| s.ok && s.source_kind.is_citable_evidence())
            .map(|s| s.observation_id.clone())
            .collect()
    }

    /// Reads an archived step as non-citable `ArchivedRecall` history (never fresh proof).
    pub fn recall_archived_step(&mut self, observation_id: &str) -> Option<EvidenceStep> {
        let found = self
            .archived_steps
            .iter()
            .find(|s| s.observation_id == observation_id)?
            .clone();
        self.record_observation(
            (
                ObservationSourceKind::ArchivedRecall,
                ToolMutationClass::ReadOnly,
            ),
            "recall_context",
            format!("Recalled {}: {}", found.observation_id, found.summary),
            found.target_sha256.clone(),
            0,
            true,
        );
        Some(found)
    }

    /// Archives active steps BEFORE compacting into a 5-section handoff. Refuses to compact while
    /// any tool call/result pair is still in flight.
    pub fn archive_and_compact(
        &mut self,
        objective: impl Into<String>,
        uncertain_calls: &[UncertainCallRecord],
        remaining_work: Vec<String>,
    ) -> Result<ArchiveHandoffSummary, SkycloakError> {
        if self.has_in_flight_calls() {
            return Err(SkycloakError::ResumeRejected(
                "Cannot compact context while a tool call/result pair is still in flight.".into(),
            ));
        }
        let mut verified_facts = Vec::new();
        let mut targets = BTreeSet::new();
        for step in &self.steps {
            if step.ok && step.source_kind.is_citable_evidence() {
                verified_facts.push(format!(
                    "[{}] {}: {}",
                    step.observation_id, step.tool_name, step.summary
                ));
                if let Some(h) = &step.target_sha256 {
                    targets.insert(h.clone());
                }
            }
        }
        self.archived_steps.append(&mut self.steps);
        let uncertain_notes = uncertain_calls
            .iter()
            .filter(|u| u.is_unresolved())
            .map(|u| format!("{} ({})", u.tool_name, u.uncertain_call_id))
            .collect();
        Ok(ArchiveHandoffSummary {
            archived_step_count: self.archived_steps.len(),
            objective: objective.into(),
            verified_facts,
            active_targets: targets.into_iter().collect(),
            uncertain_calls: uncertain_notes,
            remaining_work,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequirementVerdict {
    Satisfied,
    Unmet,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequirementCheck {
    pub requirement_id: String,
    pub description: String,
    pub verdict: RequirementVerdict,
    pub cited_observation_ids: Vec<String>,
    pub rejected_citations: Vec<String>,
}

/// Optional skill `Verification` section check evaluated by the Assessor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillVerificationCheck {
    pub check_id: String,
    pub description: String,
    pub required_tool_prefix: Option<String>,
    pub cited_observation_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompletionVerdict {
    VerifiedComplete,
    IncompleteNeedsEvidence,
    BlockedByUncertainCall,
}

impl CompletionVerdict {
    pub const fn label(self) -> &'static str {
        match self {
            Self::VerifiedComplete => "Verified with fresh evidence",
            Self::IncompleteNeedsEvidence => "Needs fresh verification",
            Self::BlockedByUncertainCall => "Uncertain call pending review",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionAssessment {
    pub verdict: CompletionVerdict,
    pub eligible_observation_count: usize,
    pub rejected_history_citations: usize,
    pub unresolved_uncertain_calls: usize,
    pub requirements: Vec<RequirementCheck>,
    pub summary: String,
}

/// Evaluates whether a turn's claimed completion is backed by fresh `LiveToolObservation`
/// evidence (rejecting archived recall/history citations and unresolved mutating calls).
pub fn assess_completion(
    ledger: &EvidenceLedger,
    requirements: &[SkillVerificationCheck],
    uncertain_calls: &[UncertainCallRecord],
) -> CompletionAssessment {
    let by_id: BTreeMap<&str, &EvidenceStep> = ledger
        .steps()
        .iter()
        .chain(ledger.archived_steps().iter())
        .map(|s| (s.observation_id.as_str(), s))
        .collect();
    let eligible_observation_count = ledger
        .steps()
        .iter()
        .filter(|s| s.ok && s.source_kind.is_citable_evidence())
        .count();
    let unresolved_uncertain_calls = uncertain_calls.iter().filter(|u| u.is_unresolved()).count();

    let mut checks = Vec::with_capacity(requirements.len());
    let mut rejected_history_citations = 0usize;
    let mut all_satisfied = !requirements.is_empty();

    for req in requirements {
        let mut valid_cites = Vec::new();
        let mut bad_cites = Vec::new();
        for cid in &req.cited_observation_ids {
            match by_id.get(cid.as_str()) {
                Some(step) if step.ok && step.source_kind.is_citable_evidence() => {
                    let prefix_ok = req
                        .required_tool_prefix
                        .as_deref()
                        .is_none_or(|pfx| step.tool_name.starts_with(pfx));
                    if prefix_ok {
                        valid_cites.push(cid.clone());
                    } else {
                        bad_cites.push(format!("{cid} (wrong tool)"));
                    }
                }
                Some(step) if !step.source_kind.is_citable_evidence() => {
                    rejected_history_citations += 1;
                    bad_cites.push(format!("{cid} (history cannot prove completion)"));
                }
                Some(_) => bad_cites.push(format!("{cid} (failed tool call)")),
                None => bad_cites.push(format!("{cid} (missing observation)")),
            }
        }
        let verdict = if !valid_cites.is_empty() && bad_cites.is_empty() {
            RequirementVerdict::Satisfied
        } else if !bad_cites.is_empty() {
            all_satisfied = false;
            RequirementVerdict::Unmet
        } else {
            all_satisfied = false;
            RequirementVerdict::Unknown
        };
        checks.push(RequirementCheck {
            requirement_id: req.check_id.clone(),
            description: req.description.clone(),
            verdict,
            cited_observation_ids: valid_cites,
            rejected_citations: bad_cites,
        });
    }

    let verdict = if unresolved_uncertain_calls > 0 {
        CompletionVerdict::BlockedByUncertainCall
    } else if (all_satisfied || requirements.is_empty()) && eligible_observation_count > 0 {
        CompletionVerdict::VerifiedComplete
    } else {
        CompletionVerdict::IncompleteNeedsEvidence
    };

    let summary = match verdict {
        CompletionVerdict::VerifiedComplete => {
            format!("Verified with {eligible_observation_count} fresh tool observation(s).")
        }
        CompletionVerdict::BlockedByUncertainCall => format!(
            "{unresolved_uncertain_calls} interrupted mutating call(s) need reconciliation before completion."
        ),
        CompletionVerdict::IncompleteNeedsEvidence => {
            if rejected_history_citations > 0 {
                format!(
                    "Rejected {rejected_history_citations} archived/history citation(s); fresh observation required."
                )
            } else {
                "Model ended turn without fresh tool observation evidence.".into()
            }
        }
    };

    CompletionAssessment {
        verdict,
        eligible_observation_count,
        rejected_history_citations,
        unresolved_uncertain_calls,
        requirements: checks,
        summary,
    }
}
