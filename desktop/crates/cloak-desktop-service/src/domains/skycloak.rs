//! Host Skycloak supervision & computer-controller domain (`0.12.0` Pure Rust + GPUI).
//!
//! Coordinates per-`(thread_id, run_gen)` `PredictionPacingGate`, `UncertainCallRecord`
//! reconciliation, `SkycloakComputerController` over optional MIT `cua-driver`, and
//! deterministic zero-LLM `Lite` WAL (`lite.sqlite3`).

mod live_screen;
use live_screen::LiveScreen;
pub use live_screen::{LiveScreenStatus, ScreenVoice};
use std::collections::BTreeMap;

use cloak_core::skycloak::{
    CompletionAssessment, CuaDriverProbe, EmergencyStopReport, HeldInputEntry, LiteRunReport,
    LiteWalRecord, LiteWalStore, PacingSnapshot, PredictionPacingGate, SkycloakComputerController,
    SkycloakMode, TargetLease, UncertainCallRecord, UncertainCallResolution, default_lite_wal_path,
    probe_mit_cua_driver, run_deterministic_verification_suite,
};
use serde::{Deserialize, Serialize};

use crate::domains::types::ServiceError;
use crate::domains::workspace_agent::stop_thread_run_locked;
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update};

const MAX_RETAINED_UNCERTAIN_CALLS: usize = 64;
const MAX_RECENT_LITE_ROWS: usize = 16;

/// Host-owned Skycloak runtime state held inside `ServiceInner`.
pub(crate) struct SkycloakDomainState {
    screen: LiveScreen,
    pub(crate) quill: super::quill::Quill,
    pub(crate) controller: SkycloakComputerController,
    pub(crate) pacing_gates: BTreeMap<String, PredictionPacingGate>,
    pub(crate) uncertain_calls: Vec<UncertainCallRecord>,
    pub(crate) last_completion_assessment: Option<CompletionAssessment>,
    pub(crate) last_emergency_stop: Option<EmergencyStopReport>,
    pub(crate) last_lite_report: Option<LiteRunReport>,
    recent_lite_wal: Vec<LiteWalRecord>,
    pub(crate) startup_reconciled_lite_steps: usize,
    pub(crate) driver_probe: CuaDriverProbe,
}

impl Default for SkycloakDomainState {
    fn default() -> Self {
        Self {
            screen: LiveScreen::default(),
            quill: Default::default(),
            controller: SkycloakComputerController::default(),
            pacing_gates: BTreeMap::new(),
            uncertain_calls: Vec::new(),
            last_completion_assessment: None,
            last_emergency_stop: None,
            last_lite_report: None,
            recent_lite_wal: Vec::new(),
            startup_reconciled_lite_steps: 0,
            driver_probe: probe_mit_cua_driver(),
        }
    }
}

impl SkycloakDomainState {
    pub(crate) fn emergency_stop_locked(&mut self, reason: &str) -> EmergencyStopReport {
        self.quill = Default::default();
        self.screen.stop("Live Screen stopped.");
        for gate in self.pacing_gates.values() {
            gate.stop(reason);
        }
        self.pacing_gates.clear();
        let report = self.controller.emergency_stop(reason);
        self.last_emergency_stop = Some(report.clone());
        report
    }

    pub(crate) fn snapshot(&self) -> SkycloakSnapshot {
        let c = &self.controller;
        SkycloakSnapshot {
            live_screen: self.screen.status(),
            mode: c.mode(),
            admission_open: c.admission_open(),
            authority_epoch: c.authority_epoch(),
            semantic_generation: c.semantic_generation(),
            driver_name: c.driver_name().to_owned(),
            driver_probe: self.driver_probe.clone(),
            active_lease: c.active_lease().cloned(),
            stored_observations: c.stored_observation_count(),
            held_inputs: c.held_inputs().active_entries().to_vec(),
            has_unresolved_held_inputs: c.held_inputs().has_unresolved_releases(),
            idempotency_records: c.idempotency_record_count(),
            uncertain_controller_actions: c.uncertain_action_count(),
            active_pacing_gates: self
                .pacing_gates
                .values()
                .map(PredictionPacingGate::snapshot)
                .collect(),
            uncertain_calls: self.uncertain_calls.clone(),
            last_completion_assessment: self.last_completion_assessment.clone(),
            last_emergency_stop: self.last_emergency_stop.clone(),
            last_lite_report: self.last_lite_report.clone(),
            recent_lite_wal: self.recent_lite_wal.clone(),
            startup_reconciled_lite_steps: self.startup_reconciled_lite_steps,
        }
    }
}

/// Side-effect-free UI projection of Skycloak Guide + Computer Controller state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkycloakSnapshot {
    #[serde(skip)]
    pub live_screen: Option<LiveScreenStatus>,
    pub mode: SkycloakMode,
    pub admission_open: bool,
    pub authority_epoch: u64,
    pub semantic_generation: u64,
    pub driver_name: String,
    pub driver_probe: CuaDriverProbe,
    pub active_lease: Option<TargetLease>,
    pub stored_observations: usize,
    pub held_inputs: Vec<HeldInputEntry>,
    pub has_unresolved_held_inputs: bool,
    pub idempotency_records: usize,
    pub uncertain_controller_actions: usize,
    pub active_pacing_gates: Vec<PacingSnapshot>,
    pub uncertain_calls: Vec<UncertainCallRecord>,
    pub last_completion_assessment: Option<CompletionAssessment>,
    pub last_emergency_stop: Option<EmergencyStopReport>,
    pub last_lite_report: Option<LiteRunReport>,
    pub recent_lite_wal: Vec<LiteWalRecord>,
    pub startup_reconciled_lite_steps: usize,
}

fn blocked(msg: impl Into<String>) -> ServiceError {
    ServiceError::ExecutionBlocked(msg.into())
}

fn audit_skycloak(g: &mut ServiceInner, event: &str, msg: &str) {
    let _ = g.ledger.record_audit("skycloak", 0, event, msg);
}

/// A listening session may steer only its original, on-device workspace task.
/// Closing it withdraws any words that the worker has not consumed.
pub struct VoiceTask(PredictionPacingGate);

fn local_only(g: &ServiceInner) -> bool {
    g.meta.offline_session_enforced
        || crate::service::wire_to_profile(&g.meta.security_profile)
            == cloak_core::security_profile::SecurityProfile::LocalOnly
}

fn local_task<'a>(
    g: &'a ServiceInner,
    thread: &str,
    generation: u64,
) -> Option<&'a PredictionPacingGate> {
    use super::{external_mcp::LocalAskMcp, workspace_agent::ChatMode};
    let gate = g.skycloak.pacing_gates.get(thread)?;
    let (epoch, message) = gate.local_voice_source()?;
    let scope = LocalAskMcp {
        voice: true,
        thread_id: thread,
        mode: ChatMode::Agent,
        run: Some((generation, epoch, message)),
    };
    let local = local_only(g);
    let session = g.workspace_agent.agent_sessions.get(thread)?;
    let grant = g.workspace_agent.grants.get(&session.grant_id)?;
    let bound = g.workspace_agent.thread_by_id(thread)?;
    (!g.meta.locked
        && local
        && gate.run_gen() == generation
        && scope.is_current(g)
        && bound.effective_route_id() == "local"
        && bound.project_grant_id.as_ref() == Some(&grant.id)
        && !grant.revoked
        && grant.generation == session.grant_generation
        && session.preference_revision == g.preferences.revision_counter
        && !session.service.has_peer_tool_handler())
    .then_some(gate)
}

impl VoiceTask {
    pub fn is_current(&self, service: &DesktopService) -> bool {
        service.can_guide_by_voice(self.0.thread_id(), self.0.run_gen())
    }

    pub fn update(&self, service: &DesktopService, words: Option<&str>) -> bool {
        let mut g = service.inner.lock().expect("service lock");
        let accepted = local_task(&g, self.0.thread_id(), self.0.run_gen())
            .is_some_and(|gate| gate.steer_by_voice(words));
        if words.is_some() && accepted {
            broadcast_workspace_update(&mut g, Some(self.0.thread_id().to_owned()));
        }
        accepted
    }

    pub fn take_over(&self) -> bool {
        self.0.take_over()
    }

    pub fn finish_question(&self) {
        self.0.finish_voice_question();
    }

    pub fn pause(&self) {
        if !self.take_over() {
            self.0.withdraw_voice();
        }
    }
}

impl Drop for VoiceTask {
    fn drop(&mut self) {
        self.0.withdraw_voice();
    }
}

impl DesktopService {
    /// Explicit startup-only crash recovery for `lite.sqlite3` pre-call WAL rows.
    /// Read/list operations never mutate WAL rows.
    pub(crate) fn reconcile_skycloak_on_startup(&self) {
        let wal_path = default_lite_wal_path(&self.data_dir());
        if wal_path.exists()
            && let Ok(wal) = LiteWalStore::open(&wal_path)
            && let Ok(count) = wal.reconcile_interrupted_steps()
        {
            let recent = wal.list_recent(MAX_RECENT_LITE_ROWS).unwrap_or_default();
            let mut g = self.inner.lock().expect("service lock");
            g.skycloak.recent_lite_wal = recent;
            if count == 0 {
                return;
            }
            g.skycloak.startup_reconciled_lite_steps = count;
            audit_skycloak(
                &mut g,
                "lite_wal_reconciled",
                &format!("Marked {count} interrupted Quill Lite WAL step(s) uncertain at startup."),
            );
        }
    }

    fn read_recent_lite_wal(&self) -> Vec<LiteWalRecord> {
        let wal_path = default_lite_wal_path(&self.data_dir());
        if !wal_path.exists() {
            return Vec::new();
        }
        LiteWalStore::open(&wal_path)
            .and_then(|wal| wal.list_recent(MAX_RECENT_LITE_ROWS))
            .unwrap_or_default()
    }

    fn with_skycloak_mut(
        &self,
        unlock_action: Option<&str>,
        action: impl FnOnce(&mut ServiceInner) -> Result<(), ServiceError>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        let mut g = self.inner.lock().expect("service lock");
        if let Some(label) = unlock_action
            && g.meta.locked
        {
            return Err(blocked(format!("Unlock Cloak before {label}.")));
        }
        action(&mut g)?;
        Ok(g.skycloak.snapshot())
    }

    /// Side-effect-free snapshot of Skycloak Guide + Computer Controller state.
    pub fn skycloak_snapshot(&self) -> SkycloakSnapshot {
        self.inner.lock().expect("service lock").skycloak.snapshot()
    }

    /// Only return supervision state for the run currently displayed in Chat.
    pub fn skycloak_thread_pacing(&self, thread_id: &str, run_gen: u64) -> Option<PacingSnapshot> {
        self.inner
            .lock()
            .expect("service lock")
            .skycloak
            .pacing_gates
            .get(thread_id)
            .filter(|gate| gate.run_gen() == run_gen)
            .map(PredictionPacingGate::snapshot)
    }

    pub fn can_guide_by_voice(&self, thread: &str, generation: u64) -> bool {
        local_task(
            &self.inner.lock().expect("service lock"),
            thread,
            generation,
        )
        .is_some()
    }

    pub fn guide_by_voice(&self, thread: &str, generation: u64) -> Option<VoiceTask> {
        let g = self.inner.lock().expect("service lock");
        Some(VoiceTask(local_task(&g, thread, generation)?.clone()))
    }

    /// Registers a fresh `before_prediction` pacing gate scoped to `(thread_id, run_gen)`.
    pub(crate) fn skycloak_register_pacing_gate(
        &self,
        thread_id: &str,
        run_gen: u64,
        voice_source: Option<(u64, u64)>,
    ) -> PredictionPacingGate {
        let mut gate = PredictionPacingGate::new(thread_id, run_gen);
        if let Some((epoch, message)) = voice_source {
            gate = gate.with_local_voice_source(epoch, message);
        }
        let mut g = self.inner.lock().expect("service lock");
        g.skycloak.last_completion_assessment = None;
        if let Some(prev) = g
            .skycloak
            .pacing_gates
            .insert(thread_id.to_owned(), gate.clone())
        {
            prev.stop("superseded_by_newer_run");
        }
        gate
    }

    pub(crate) fn skycloak_unregister_pacing_gate(&self, thread_id: &str, run_gen: u64) {
        let mut g = self.inner.lock().expect("service lock");
        if g.skycloak
            .pacing_gates
            .get(thread_id)
            .is_some_and(|gate| gate.run_gen() == run_gen)
        {
            g.skycloak.pacing_gates.remove(thread_id);
        }
    }

    pub(crate) fn skycloak_record_uncertain_calls(
        &self,
        uncertain_calls: Vec<UncertainCallRecord>,
    ) {
        let mut g = self.inner.lock().expect("service lock");
        let calls = &mut g.skycloak.uncertain_calls;
        calls.extend(uncertain_calls);
        if let Some(overflow) = calls.len().checked_sub(MAX_RETAINED_UNCERTAIN_CALLS)
            && overflow > 0
        {
            let mut removed = 0usize;
            calls.retain(|c| {
                let drop_row = removed < overflow && !c.is_unresolved();
                removed += usize::from(drop_row);
                !drop_row
            });
        }
    }

    fn with_matching_pacing_gate(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
        action: impl FnOnce(&PredictionPacingGate),
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_skycloak_mut(Some("controlling active Quill tasks"), |g| {
            let gate =
                g.skycloak.pacing_gates.get(thread_id).ok_or_else(|| {
                    blocked("No active Quill-supervised run for that conversation.")
                })?;
            if let Some(exp) = expected_run_gen
                && gate.run_gen() != exp
            {
                return Err(blocked(format!(
                    "Stale run generation: expected {exp}, active is {}.",
                    gate.run_gen()
                )));
            }
            action(gate);
            broadcast_workspace_update(g, Some(thread_id.to_owned()));
            Ok(())
        })
    }

    pub fn skycloak_pause_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
        reason: &str,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_matching_pacing_gate(thread_id, expected_run_gen, |gate| gate.pause(reason))
    }

    pub fn skycloak_resume_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_matching_pacing_gate(thread_id, expected_run_gen, PredictionPacingGate::resume)
    }

    pub fn skycloak_step_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_matching_pacing_gate(thread_id, expected_run_gen, PredictionPacingGate::step_once)
    }

    pub fn skycloak_redirect_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
        instruction: &str,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        if instruction.trim().is_empty() {
            return Err(blocked("Enter a redirect instruction before resuming."));
        }
        self.with_matching_pacing_gate(thread_id, expected_run_gen, |g| g.redirect(instruction))
    }

    /// Reconciles one interrupted mutating tool call after owner inspection.
    pub fn skycloak_reconcile_uncertain_call(
        &self,
        uncertain_call_id: &str,
        resolution: UncertainCallResolution,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_skycloak_mut(Some("reconciling uncertain tool calls"), |g| {
            let entry = g
                .skycloak
                .uncertain_calls
                .iter_mut()
                .find(|c| c.uncertain_call_id == uncertain_call_id)
                .ok_or_else(|| {
                    blocked(format!(
                        "Uncertain call '{uncertain_call_id}' was not found."
                    ))
                })?;
            entry.resolve(resolution);
            let msg = format!(
                "Reconciled uncertain call {} ({}) as {}.",
                entry.uncertain_call_id,
                entry.tool_name,
                resolution.label()
            );
            audit_skycloak(g, "uncertain_call_reconciled", &msg);
            Ok(())
        })
    }

    pub fn skycloak_set_mode(
        &self,
        mode: SkycloakMode,
        lease: Option<TargetLease>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        let unlock = (mode == SkycloakMode::Act).then_some("enabling Quill Act mode");
        self.with_skycloak_mut(unlock, |g| {
            if mode == SkycloakMode::Act
                && (g.skycloak.screen.running() || g.skycloak.screen.finishing().is_some())
            {
                return Err(blocked(
                    "Finish Live Screen before choosing another window.",
                ));
            }
            g.skycloak.screen.stop("Live Screen stopped.");
            if mode == SkycloakMode::Act
                && lease
                    .as_ref()
                    .is_some_and(|l| l.policy_epoch != g.meta.policy_epoch)
            {
                return Err(blocked(
                    "Security posture changed; grant a fresh Target Lease for Act mode.",
                ));
            }
            g.skycloak
                .controller
                .set_mode(mode, lease)
                .map_err(|e| blocked(e.to_string()))?;
            audit_skycloak(
                g,
                "mode_changed",
                &format!("Quill mode set to {}.", mode.label()),
            );
            Ok(())
        })
    }

    pub fn skycloak_reopen_admission(&self) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_skycloak_mut(Some("reopening Quill admission"), |g| {
            g.skycloak.controller.reopen_admission();
            Ok(())
        })
    }

    pub fn skycloak_probe_driver(&self) -> SkycloakSnapshot {
        let probe = probe_mit_cua_driver();
        self.with_skycloak_mut(None, |g| {
            g.skycloak.driver_probe = probe;
            Ok(())
        })
        .expect("infallible probe update")
    }

    /// Executes a zero-LLM deterministic verification pass through `LiteControllerRunner` and
    /// `lite.sqlite3` WAL without holding the service mutex during SQLite I/O.
    pub fn skycloak_run_lite_verification(&self) -> Result<SkycloakSnapshot, ServiceError> {
        let report = run_deterministic_verification_suite(&self.data_dir());
        let recent = self.read_recent_lite_wal();
        self.with_skycloak_mut(None, |g| {
            g.skycloak.recent_lite_wal = recent;
            let report = report.map_err(|e| blocked(e.to_string()))?;
            let msg = format!(
                "Lite check {} ({} step(s), passed={}).",
                report.run_id, report.steps_executed, report.passed
            );
            g.skycloak.last_lite_report = Some(report);
            audit_skycloak(g, "lite_verification_run", &msg);
            Ok(())
        })
    }

    /// Contract 6 & 7 Always-Reachable Stop: closes admission, revokes leases, rotates HMAC epoch,
    /// unwinds held inputs, kills semantic child, stops pacing gates, and halts active runs.
    pub fn skycloak_emergency_stop(&self, reason: &str) -> SkycloakSnapshot {
        self.with_skycloak_mut(None, |g| {
            let report = g.skycloak.emergency_stop_locked(reason);
            let active: Vec<_> = g
                .workspace_agent
                .threads
                .iter()
                .filter(|thread| thread.can_stop())
                .map(|thread| thread.id.clone())
                .collect();
            for tid in active {
                let _ = stop_thread_run_locked(g, &tid, None);
            }
            let msg = format!(
                "Quill emergency stop ({reason}): epoch={}, released={} held input(s), uncertain={}.",
                report.new_authority_epoch,
                report.released_inputs.len(),
                report.uncertain_actions_marked
            );
            audit_skycloak(g, "emergency_stop", &msg);
            broadcast_workspace_update(g, None);
            Ok(())
        })
        .expect("infallible emergency stop")
    }
}
