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
    /// Owner-facing context for the current run only. Never send it with a model request.
    #[serde(skip)]
    pub task_label: Option<String>,
    pub run_gen: u64,
    pub state: PacingState,
    pub predictions_admitted: u32,
    pub pending_redirect: Option<String>,
    pub waiting_before_prediction: bool,
}

impl PacingSnapshot {
    /// A requested pause takes effect at the next prediction boundary. Keep free-form reasons private.
    pub fn activity_label<'a>(&self, running: &'a str) -> &'a str {
        match &self.state {
            PacingState::Running if self.pending_redirect.is_some() => "Redirect queued",
            PacingState::Running => running,
            PacingState::Paused { .. } if !self.waiting_before_prediction => "Pausing after this step…",
            PacingState::Paused { reason } => match reason.as_str() {
                "You took control." => "Paused · You took control",
                "Voice guidance ended." => "Paused · Voice guidance ended",
                "Paused after single step." => "Paused after one step",
                "Paused by connected app" => "Paused by connected app",
                _ => "Paused",
            },
            PacingState::StepOnce => "One step queued",
            PacingState::Stopped { .. } => "Stopping…",
        }
    }
}

// A paused task can have both a correction ready and a new utterance in progress
// (for example, "Resume"). Neither belongs in the shared pacing snapshot.
#[derive(Debug, Default)]
struct VoiceDirection {
    hearing: bool,
    queued: Option<String>,
}

#[derive(Debug)]
struct PacingInner {
    voice: VoiceDirection,
    input_revision: u64,
    parent_revision: u64,
    state: PacingState,
    predictions_admitted: u32,
    pending_redirect: Option<String>,
    waiting_before_prediction: bool,
}

impl PacingInner {
    fn interrupt_voice(&mut self, reason: &str) {
        self.voice = VoiceDirection::default();
        self.input_revision += 1;
        self.state = PacingState::Paused { reason: reason.into() };
    }
}

/// Host-owned cooperative `before_prediction` gate scoped strictly to `(thread_id, run_gen)`.
#[derive(Clone, Debug)]
pub struct PredictionPacingGate {
    thread_id: String,
    task_label: Option<String>,
    run_gen: u64,
    local_voice_source: Option<(u64, u64)>,
    inner: Arc<Mutex<PacingInner>>,
    notify: Arc<Notify>,
}

impl PredictionPacingGate {
    pub fn new(thread_id: impl Into<String>, run_gen: u64) -> Self {
        Self {
            thread_id: thread_id.into(), run_gen, task_label: None,
            local_voice_source: None,
            inner: Arc::new(Mutex::new(PacingInner {
                voice: VoiceDirection::default(),
                input_revision: 0,
                parent_revision: 0,
                state: PacingState::Running, predictions_admitted: 0,
                pending_redirect: None, waiting_before_prediction: false,
            })),
            notify: Arc::new(Notify::new()),
        }
    }

    /// The desktop host supplies this only for a built-in local workspace run.
    pub fn with_local_voice_source(mut self, policy_epoch: u64, message_id: u64) -> Self {
        self.local_voice_source = Some((policy_epoch, message_id));
        self
    }

    pub const fn local_voice_source(&self) -> Option<(u64, u64)> {
        self.local_voice_source
    }

    pub fn with_task_label(mut self, label: String) -> Self {
        self.task_label = Some(label);
        self
    }

    pub fn thread_id(&self) -> &str { &self.thread_id }
    pub const fn run_gen(&self) -> u64 { self.run_gen }

    fn update_if_active(&self, f: impl FnOnce(&mut PacingInner)) {
        if let Ok(mut g) = self.inner.lock() && !matches!(g.state, PacingState::Stopped { .. }) {
            f(&mut g);
        }
        self.notify.notify_waiters();
    }

    pub fn pause(&self, reason: impl Into<String>) {
        self.update_if_active(|g| g.state = PacingState::Paused { reason: reason.into() });
    }
    pub fn resume(&self) { self.update_if_active(|g| g.state = PacingState::Running); }
    pub fn step_once(&self) { self.update_if_active(|g| g.state = PacingState::StepOnce); }

    pub fn redirect(&self, instruction: impl Into<String>) {
        let trimmed = instruction.into().trim().to_owned();
        if trimmed.is_empty() { return; }
        self.update_if_active(|g| {
            g.voice = VoiceDirection::default();
            g.pending_redirect = Some(trimmed);
            if matches!(g.state, PacingState::Paused { .. }) { g.state = PacingState::Running; }
        });
    }

    /// Only local tasks explicitly selected for voice use this path. Interim words
    /// interrupt the old prediction once. They are never passed to the model.
    pub fn steer_by_voice(&self, words: Option<&str>) -> bool {
        if self.local_voice_source.is_none() { return false; }
        let mut accepted = false;
        self.update_if_active(|g| {
            if g.pending_redirect.is_some() {
                return; // Do not overwrite a typed direction.
            }
            if !g.voice.hearing {
                g.input_revision += 1;
            }
            g.voice.hearing = words.is_none();
            if let Some(words) = words {
                g.voice.queued = Some(words.to_owned());
            }
            accepted = true;
        });
        accepted
    }

    /// Moving to Resume must not discard a correction made while already paused.
    pub fn take_over(&self) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(g.state, PacingState::Paused { .. } | PacingState::Stopped { .. }) {
            return false;
        }
        g.interrupt_voice("You took control.");
        drop(g);
        self.notify.notify_waiters();
        true
    }

    /// Status and resume questions aren't directions for the model.
    pub fn finish_voice_question(&self) {
        self.update_if_active(|g| g.voice.hearing = false);
    }

    pub fn withdraw_voice(&self) {
        self.update_if_active(|g| {
            if g.voice.hearing || g.voice.queued.is_some() {
                g.interrupt_voice("Voice guidance ended.");
            }
        });
    }

    pub fn input_changed(&self, revision: u64) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).input_revision != revision
    }

    pub async fn wait_for_new_input(&self, revision: u64) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.input_changed(revision) { return; }
            notified.await;
        }
    }

    pub fn stop(&self, reason: impl Into<String>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state = PacingState::Stopped { reason: reason.into() };
            g.pending_redirect = None;
            g.voice = VoiceDirection::default();
        }
        self.notify.notify_waiters();
    }

    pub fn snapshot(&self) -> PacingSnapshot {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        PacingSnapshot {
            thread_id: self.thread_id.clone(), run_gen: self.run_gen, state: g.state.clone(),
            task_label: self.task_label.clone(),
            predictions_admitted: g.predictions_admitted, pending_redirect: g.pending_redirect.clone(),
            waiting_before_prediction: g.waiting_before_prediction,
        }
    }

    /// Stop can interrupt a host call as well as the wait for a prediction.
    pub async fn stopped(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if matches!(self.snapshot().state, PacingState::Stopped { .. }) { return; }
            notified.await;
        }
    }

    /// Awaits host pacing clearance immediately before dispatching a model prediction.
    pub async fn before_prediction(&self) -> PacingDecision {
        self.admit_prediction(true).await
    }

    /// A separate reviewer shares the pace, but cannot consume instructions meant for its parent.
    pub async fn admit_prediction(&self, accept_direction: bool) -> PacingDecision {
        self.admit_with_revision(accept_direction).await.0
    }

    /// Capture the input revision atomically with the direction this prediction uses.
    pub async fn admit_with_revision(&self, accept_direction: bool) -> (PacingDecision, u64) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let decision = {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let decision = match g.state.clone() {
                    PacingState::Stopped { reason } => {
                        g.waiting_before_prediction = false;
                        Some(PacingDecision::Stopped(reason))
                    }
                    // A reviewer belongs to the parent's prediction. Never spend the next
                    // single step or consume a new instruction on an outdated review.
                    _ if !accept_direction && self.local_voice_source.is_some()
                        && (g.parent_revision != g.input_revision || g.pending_redirect.is_some()) => {
                        Some(PacingDecision::Stopped("review_superseded".into()))
                    }
                    _ if g.voice.hearing => {
                        g.waiting_before_prediction = true;
                        None
                    }
                    PacingState::Running | PacingState::StepOnce => {
                        g.waiting_before_prediction = false;
                        g.predictions_admitted = g.predictions_admitted.saturating_add(1);
                        if matches!(g.state, PacingState::StepOnce) {
                            g.state = PacingState::Paused { reason: "Paused after single step.".into() };
                        }
                        let direction = if accept_direction {
                            g.parent_revision = g.input_revision;
                            g.voice.queued.take().or_else(|| g.pending_redirect.take())
                        } else {
                            None
                        };
                        Some(direction.map_or(PacingDecision::Proceed, PacingDecision::ProceedWithRedirect))
                    }
                    PacingState::Paused { .. } => { g.waiting_before_prediction = true; None }
                };
                decision.map(|d| (d, g.input_revision))
            };
            if let Some(d) = decision { return d; }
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

const READONLY_TOOLS: &[&str] = &[
    "read_file", "list_files", "search_files", "vcs_status_readonly", "read_passages",
    "observe_screen", "read_observation", "highlight_guide", "recall_context", "step_details", "find_integrations",
];

/// Classifies a tool invocation conservatively: unknown tools default to `PossiblyMutating`.
pub fn classify_tool_mutation(tool_name: &str, likely_mutating_hint: Option<bool>) -> ToolMutationClass {
    if likely_mutating_hint == Some(true) { return ToolMutationClass::PossiblyMutating; }
    let normalized = tool_name.trim().to_ascii_lowercase();
    if READONLY_TOOLS.contains(&normalized.as_str()) || likely_mutating_hint == Some(false) {
        ToolMutationClass::ReadOnly
    } else {
        ToolMutationClass::PossiblyMutating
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
        thread_id: impl Into<String>, run_gen: u64, call_id: impl Into<String>,
        tool_name: impl Into<String>, target_fingerprint: impl Into<String>, interrupted_reason: impl Into<String>,
    ) -> Self {
        Self {
            uncertain_call_id: format!("ucall_{}", &Uuid::new_v4().simple().to_string()[..12]),
            thread_id: thread_id.into(), run_gen, call_id: call_id.into(), tool_name: tool_name.into(),
            target_fingerprint: target_fingerprint.into(), interrupted_reason: interrupted_reason.into(),
            recorded_at: Utc::now(), resolution: None, reconciled_at: None,
        }
    }

    pub const fn is_unresolved(&self) -> bool { self.resolution.is_none() }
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
        original: &ResumePolicyLimits, requested: &ResumePolicyLimits,
        unresolved_uncertain_calls: &[UncertainCallRecord],
    ) -> Result<(), SkycloakError> {
        if let Some(uc) = unresolved_uncertain_calls.iter().find(|c| c.is_unresolved()) {
            return Err(SkycloakError::ActionUncertain(
                uc.uncertain_call_id.clone(),
                format!("Reconcile interrupted '{}' call before resuming.", uc.tool_name),
            ));
        }
        let budget_widened = matches!((original.budget_micro_usd, requested.budget_micro_usd), (Some(o), Some(r)) if r > o);
        let budget_removed = matches!((original.budget_micro_usd, requested.budget_micro_usd), (Some(_), None));
        let checks = [
            (original.route_id != requested.route_id || original.model_id != requested.model_id,
             "Route or pinned model drifted since the task paused; start a fresh turn."),
            (original.target_fingerprint != requested.target_fingerprint,
             "Target workspace or window identity changed; revalidate before continuing."),
            (requested.max_tool_calls > original.max_tool_calls,
             "Resume cannot widen max_tool_calls beyond the original task limit."),
            (requested.max_steps > original.max_steps,
             "Resume cannot widen max_steps beyond the original task limit."),
            (budget_widened, "Resume cannot raise the spending limit above the original task cap."),
            (budget_removed, "Resume cannot remove an existing spending cap."),
        ];
        for (failed, msg) in checks {
            if failed { return Err(SkycloakError::ResumeRejected(msg.into())); }
        }
        Ok(())
    }
}

/// Provenance tag distinguishing fresh live observations from non-citable archived history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObservationSourceKind {
    LiveToolObservation,
    ArchivedRecall,
    StepHistory,
}

impl ObservationSourceKind {
    pub const fn is_citable_evidence(self) -> bool { matches!(self, Self::LiveToolObservation) }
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
    pub fn begin_in_flight_call(&mut self, call_id: impl Into<String>) { self.in_flight_call_ids.insert(call_id.into()); }
    pub fn finish_in_flight_call(&mut self, call_id: &str) { self.in_flight_call_ids.remove(call_id); }
    pub fn has_in_flight_calls(&self) -> bool { !self.in_flight_call_ids.is_empty() }
    pub fn steps(&self) -> &[EvidenceStep] { &self.steps }
    pub fn archived_steps(&self) -> &[EvidenceStep] { &self.archived_steps }

    pub fn record_observation(
        &mut self, provenance: (ObservationSourceKind, ToolMutationClass), tool_name: impl Into<String>,
        summary: impl Into<String>, target_sha256: Option<String>, elapsed_ms: u64, ok: bool,
    ) -> String {
        let (source_kind, mutation_class) = provenance;
        let step_index = (self.archived_steps.len() + self.steps.len() + 1) as u32;
        let obs_id = format!("obs-{step_index:03}");
        self.steps.push(EvidenceStep {
            observation_id: obs_id.clone(), step_index, source_kind, mutation_class,
            tool_name: tool_name.into(), summary: summary.into(), target_sha256, elapsed_ms, ok,
        });
        obs_id
    }

    pub fn eligible_observation_ids(&self) -> Vec<String> {
        self.steps.iter().filter(|s| s.ok && s.source_kind.is_citable_evidence())
            .map(|s| s.observation_id.clone()).collect()
    }

    /// Reads an archived step as non-citable `ArchivedRecall` history (never fresh proof).
    pub fn recall_archived_step(&mut self, observation_id: &str) -> Option<EvidenceStep> {
        let found = self.archived_steps.iter().find(|s| s.observation_id == observation_id)?.clone();
        self.record_observation(
            (ObservationSourceKind::ArchivedRecall, ToolMutationClass::ReadOnly),
            "recall_context", format!("Recalled {}: {}", found.observation_id, found.summary),
            found.target_sha256.clone(), 0, true,
        );
        Some(found)
    }

    /// Archives active steps BEFORE compacting into a 5-section handoff. Refuses while calls are in flight.
    pub fn archive_and_compact(
        &mut self, objective: impl Into<String>, uncertain_calls: &[UncertainCallRecord], remaining_work: Vec<String>,
    ) -> Result<ArchiveHandoffSummary, SkycloakError> {
        if self.has_in_flight_calls() {
            return Err(SkycloakError::ResumeRejected(
                "Cannot compact context while a tool call/result pair is still in flight.".into(),
            ));
        }
        let (mut verified_facts, mut targets) = (Vec::new(), BTreeSet::new());
        for s in self.steps.iter().filter(|s| s.ok && s.source_kind.is_citable_evidence()) {
            verified_facts.push(format!("[{}] {}: {}", s.observation_id, s.tool_name, s.summary));
            if let Some(h) = &s.target_sha256 { targets.insert(h.clone()); }
        }
        self.archived_steps.append(&mut self.steps);
        let uncertain_notes = uncertain_calls.iter().filter(|u| u.is_unresolved())
            .map(|u| format!("{} ({})", u.tool_name, u.uncertain_call_id)).collect();
        Ok(ArchiveHandoffSummary {
            archived_step_count: self.archived_steps.len(), objective: objective.into(),
            verified_facts, active_targets: targets.into_iter().collect(),
            uncertain_calls: uncertain_notes, remaining_work,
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
            Self::VerifiedComplete => "Tool results received",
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
    ledger: &EvidenceLedger, requirements: &[SkillVerificationCheck], uncertain_calls: &[UncertainCallRecord],
) -> CompletionAssessment {
    let by_id: BTreeMap<&str, &EvidenceStep> = ledger.steps().iter().chain(ledger.archived_steps().iter())
        .map(|s| (s.observation_id.as_str(), s)).collect();
    let eligible_observation_count = ledger.steps().iter().filter(|s| s.ok && s.source_kind.is_citable_evidence()).count();
    let unresolved_uncertain_calls = uncertain_calls.iter().filter(|u| u.is_unresolved()).count();
    let (mut checks, mut rejected_history_citations) = (Vec::with_capacity(requirements.len()), 0usize);
    let mut all_satisfied = !requirements.is_empty();

    for req in requirements {
        let (mut valid_cites, mut bad_cites) = (Vec::new(), Vec::new());
        for cid in &req.cited_observation_ids {
            match by_id.get(cid.as_str()) {
                Some(step) if step.ok && step.source_kind.is_citable_evidence() => {
                    if req.required_tool_prefix.as_deref().is_none_or(|pfx| step.tool_name.starts_with(pfx)) {
                        valid_cites.push(cid.clone());
                    } else { bad_cites.push(format!("{cid} (wrong tool)")); }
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
        } else {
            all_satisfied = false;
            if !bad_cites.is_empty() { RequirementVerdict::Unmet } else { RequirementVerdict::Unknown }
        };
        checks.push(RequirementCheck {
            requirement_id: req.check_id.clone(), description: req.description.clone(),
            verdict, cited_observation_ids: valid_cites, rejected_citations: bad_cites,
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
            let noun = if eligible_observation_count == 1 {
                "result"
            } else {
                "results"
            };
            format!("{eligible_observation_count} fresh tool {noun}. Review proposed edits in Chat.")
        }
        CompletionVerdict::BlockedByUncertainCall => format!(
            "{unresolved_uncertain_calls} interrupted mutating call(s) need reconciliation before completion."
        ),
        CompletionVerdict::IncompleteNeedsEvidence if rejected_history_citations > 0 => format!(
            "Rejected {rejected_history_citations} archived/history citation(s); fresh observation required."
        ),
        CompletionVerdict::IncompleteNeedsEvidence => "Model ended turn without fresh tool observation evidence.".into(),
    };
    CompletionAssessment {
        verdict, eligible_observation_count, rejected_history_citations,
        unresolved_uncertain_calls, requirements: checks, summary,
    }
}
