//! Host Skycloak supervision & computer-controller domain (`0.12.0` Pure Rust + GPUI).
//!
//! Coordinates:
//! - Phase 1 Skycloak Guide spine: per-`(thread_id, run_gen)` `PredictionPacingGate`, per-call
//!   `UncertainCallRecord` reconciliation, and evidence-gated `CompletionAssessment`.
//! - Phase 2 Rust-native NOCA-style `SkycloakComputerController` over optional MIT `cua-driver`:
//!   `PrincipalIdAuthority`, `StrictReconciler`, `HeldInputLedger`, `IdempotencyService`,
//!   `SemanticSubprocessSupervisor`, and deterministic zero-LLM `Lite` WAL (`lite.sqlite3`).

use std::collections::BTreeMap;

use cloak_core::skycloak::{
    CompletionAssessment, CuaDriverProbe, EmergencyStopReport, HeldInputEntry, LiteRunReport,
    LiteWalRecord, LiteWalStore, PacingSnapshot, PredictionPacingGate, SkycloakComputerController,
    SkycloakMode, TargetLease, UncertainCallRecord, UncertainCallResolution, default_lite_wal_path,
    probe_mit_cua_driver, run_deterministic_verification_suite,
};
use serde::{Deserialize, Serialize};

use crate::domains::types::ServiceError;
use crate::service::{DesktopService, broadcast_workspace_update};

const MAX_RETAINED_UNCERTAIN_CALLS: usize = 64;
const MAX_RECENT_LITE_ROWS: usize = 16;

/// Host-owned Skycloak runtime state held inside `ServiceInner`.
pub(crate) struct SkycloakDomainState {
    pub(crate) controller: SkycloakComputerController,
    pub(crate) pacing_gates: BTreeMap<String, PredictionPacingGate>,
    pub(crate) uncertain_calls: Vec<UncertainCallRecord>,
    pub(crate) last_completion_assessment: Option<CompletionAssessment>,
    pub(crate) last_emergency_stop: Option<EmergencyStopReport>,
    pub(crate) last_lite_report: Option<LiteRunReport>,
    pub(crate) startup_reconciled_lite_steps: usize,
    pub(crate) driver_probe: CuaDriverProbe,
}

impl Default for SkycloakDomainState {
    fn default() -> Self {
        Self {
            controller: SkycloakComputerController::default(),
            pacing_gates: BTreeMap::new(),
            uncertain_calls: Vec::new(),
            last_completion_assessment: None,
            last_emergency_stop: None,
            last_lite_report: None,
            startup_reconciled_lite_steps: 0,
            driver_probe: probe_mit_cua_driver(),
        }
    }
}

impl SkycloakDomainState {
    pub(crate) fn emergency_stop_locked(&mut self, reason: &str) -> EmergencyStopReport {
        for gate in self.pacing_gates.values() {
            gate.stop(reason);
        }
        self.pacing_gates.clear();
        let report = self.controller.emergency_stop(reason);
        self.last_emergency_stop = Some(report.clone());
        report
    }

    pub(crate) fn snapshot(&self, recent_lite_wal: Vec<LiteWalRecord>) -> SkycloakSnapshot {
        SkycloakSnapshot {
            mode: self.controller.mode(),
            admission_open: self.controller.admission_open(),
            authority_epoch: self.controller.authority_epoch(),
            semantic_generation: self.controller.semantic_generation(),
            driver_name: self.controller.driver_name().to_owned(),
            driver_probe: self.driver_probe.clone(),
            active_lease: self.controller.active_lease().cloned(),
            stored_observations: self.controller.stored_observation_count(),
            held_inputs: self.controller.held_inputs().active_entries().to_vec(),
            has_unresolved_held_inputs: self.controller.held_inputs().has_unresolved_releases(),
            idempotency_records: self.controller.idempotency_record_count(),
            uncertain_controller_actions: self.controller.uncertain_action_count(),
            active_pacing_gates: self
                .pacing_gates
                .values()
                .map(PredictionPacingGate::snapshot)
                .collect(),
            uncertain_calls: self.uncertain_calls.clone(),
            last_completion_assessment: self.last_completion_assessment.clone(),
            last_emergency_stop: self.last_emergency_stop.clone(),
            last_lite_report: self.last_lite_report.clone(),
            recent_lite_wal,
            startup_reconciled_lite_steps: self.startup_reconciled_lite_steps,
        }
    }
}

/// Side-effect-free UI projection of Skycloak Guide + Computer Controller state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkycloakSnapshot {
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

impl DesktopService {
    /// Explicit startup-only crash recovery for `lite.sqlite3` pre-call WAL rows.
    /// Read/list operations never mutate WAL rows.
    pub(crate) fn reconcile_skycloak_on_startup(&self) {
        let wal_path = default_lite_wal_path(&self.data_dir());
        if !wal_path.exists() {
            return;
        }
        if let Ok(wal) = LiteWalStore::open(&wal_path)
            && let Ok(count) = wal.reconcile_interrupted_steps()
            && count > 0
        {
            let mut g = self.inner.lock().expect("service lock");
            g.skycloak.startup_reconciled_lite_steps = count;
            let _ = g.ledger.record_audit(
                "skycloak",
                0,
                "lite_wal_reconciled",
                &format!(
                    "Marked {count} interrupted Skycloak Lite WAL step(s) uncertain at startup."
                ),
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

    /// Side-effect-free snapshot of Skycloak Guide + Computer Controller state.
    pub fn skycloak_snapshot(&self) -> SkycloakSnapshot {
        let recent_wal = self.read_recent_lite_wal();
        let g = self.inner.lock().expect("service lock");
        g.skycloak.snapshot(recent_wal)
    }

    /// Registers a fresh `before_prediction` pacing gate scoped to `(thread_id, run_gen)`.
    pub(crate) fn skycloak_register_pacing_gate(
        &self,
        thread_id: &str,
        run_gen: u64,
    ) -> PredictionPacingGate {
        let gate = PredictionPacingGate::new(thread_id, run_gen);
        let mut g = self.inner.lock().expect("service lock");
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
        let remove = g
            .skycloak
            .pacing_gates
            .get(thread_id)
            .is_some_and(|gate| gate.run_gen() == run_gen);
        if remove {
            g.skycloak.pacing_gates.remove(thread_id);
        }
    }

    pub(crate) fn skycloak_record_turn_outcome(
        &self,
        uncertain_calls: Vec<UncertainCallRecord>,
        assessment: Option<CompletionAssessment>,
    ) {
        let mut g = self.inner.lock().expect("service lock");
        for call in uncertain_calls {
            g.skycloak.uncertain_calls.push(call);
        }
        if g.skycloak.uncertain_calls.len() > MAX_RETAINED_UNCERTAIN_CALLS {
            let overflow = g.skycloak.uncertain_calls.len() - MAX_RETAINED_UNCERTAIN_CALLS;
            let mut removed = 0usize;
            g.skycloak.uncertain_calls.retain(|c| {
                if removed < overflow && !c.is_unresolved() {
                    removed += 1;
                    false
                } else {
                    true
                }
            });
        }
        if let Some(a) = assessment {
            g.skycloak.last_completion_assessment = Some(a);
        }
    }

    fn with_matching_pacing_gate(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
        action: impl FnOnce(&PredictionPacingGate),
    ) -> Result<SkycloakSnapshot, ServiceError> {
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before controlling active Skycloak tasks.".into(),
            ));
        }
        let Some(gate) = g.skycloak.pacing_gates.get(thread_id) else {
            return Err(ServiceError::ExecutionBlocked(
                "No active Skycloak-supervised run for that conversation.".into(),
            ));
        };
        if let Some(exp) = expected_run_gen
            && gate.run_gen() != exp
        {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Stale run generation: expected {exp}, active is {}.",
                gate.run_gen()
            )));
        }
        action(gate);
        broadcast_workspace_update(&mut g, Some(thread_id.to_owned()));
        Ok(g.skycloak.snapshot(recent_wal))
    }

    pub fn skycloak_pause_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
        reason: &str,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_matching_pacing_gate(thread_id, expected_run_gen, |gate| {
            gate.pause(reason);
        })
    }

    pub fn skycloak_resume_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_matching_pacing_gate(thread_id, expected_run_gen, |gate| {
            gate.resume();
        })
    }

    pub fn skycloak_step_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        self.with_matching_pacing_gate(thread_id, expected_run_gen, |gate| {
            gate.step_once();
        })
    }

    pub fn skycloak_redirect_thread(
        &self,
        thread_id: &str,
        expected_run_gen: Option<u64>,
        instruction: &str,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        if instruction.trim().is_empty() {
            return Err(ServiceError::ExecutionBlocked(
                "Enter a redirect instruction before resuming.".into(),
            ));
        }
        self.with_matching_pacing_gate(thread_id, expected_run_gen, |gate| {
            gate.redirect(instruction);
        })
    }

    /// Reconciles one interrupted mutating tool call after owner inspection.
    pub fn skycloak_reconcile_uncertain_call(
        &self,
        uncertain_call_id: &str,
        resolution: UncertainCallResolution,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before reconciling uncertain tool calls.".into(),
            ));
        }
        let Some(entry) = g
            .skycloak
            .uncertain_calls
            .iter_mut()
            .find(|c| c.uncertain_call_id == uncertain_call_id)
        else {
            return Err(ServiceError::ExecutionBlocked(format!(
                "Uncertain call '{uncertain_call_id}' was not found."
            )));
        };
        entry.resolve(resolution);
        let msg = format!(
            "Reconciled uncertain call {} ({}) as {}.",
            entry.uncertain_call_id,
            entry.tool_name,
            resolution.label()
        );
        let _ = g
            .ledger
            .record_audit("skycloak", 0, "uncertain_call_reconciled", &msg);
        Ok(g.skycloak.snapshot(recent_wal))
    }

    pub fn skycloak_set_mode(
        &self,
        mode: SkycloakMode,
        lease: Option<TargetLease>,
    ) -> Result<SkycloakSnapshot, ServiceError> {
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked && mode == SkycloakMode::Act {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before enabling Skycloak Act mode.".into(),
            ));
        }
        if mode == SkycloakMode::Act
            && let Some(ref l) = lease
            && l.policy_epoch != g.meta.policy_epoch
        {
            return Err(ServiceError::ExecutionBlocked(
                "Security posture changed; grant a fresh Target Lease for Act mode.".into(),
            ));
        }
        g.skycloak
            .controller
            .set_mode(mode, lease)
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        let _ = g.ledger.record_audit(
            "skycloak",
            0,
            "mode_changed",
            &format!("Skycloak mode set to {}.", mode.label()),
        );
        Ok(g.skycloak.snapshot(recent_wal))
    }

    pub fn skycloak_reopen_admission(&self) -> Result<SkycloakSnapshot, ServiceError> {
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(ServiceError::ExecutionBlocked(
                "Unlock Cloak before reopening Skycloak admission.".into(),
            ));
        }
        g.skycloak.controller.reopen_admission();
        Ok(g.skycloak.snapshot(recent_wal))
    }

    pub fn skycloak_probe_driver(&self) -> SkycloakSnapshot {
        let probe = probe_mit_cua_driver();
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        g.skycloak.driver_probe = probe;
        g.skycloak.snapshot(recent_wal)
    }

    /// Executes a zero-LLM deterministic verification pass through `LiteControllerRunner` and
    /// `lite.sqlite3` WAL without holding the service mutex during SQLite I/O.
    pub fn skycloak_run_lite_verification(&self) -> Result<SkycloakSnapshot, ServiceError> {
        let data_dir = self.data_dir();
        let report = run_deterministic_verification_suite(&data_dir)
            .map_err(|e| ServiceError::ExecutionBlocked(e.to_string()))?;
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        let summary = format!(
            "Lite check {} ({} step(s), passed={}).",
            report.run_id, report.steps_executed, report.passed
        );
        g.skycloak.last_lite_report = Some(report);
        let _ = g
            .ledger
            .record_audit("skycloak", 0, "lite_verification_run", &summary);
        Ok(g.skycloak.snapshot(recent_wal))
    }

    /// Contract 6 & 7 Always-Reachable Stop: closes input admission, revokes target leases,
    /// rotates HMAC epoch, unwinds `HeldInputLedger`, kills semantic child, stops pacing gates,
    /// and halts active workspace runs.
    pub fn skycloak_emergency_stop(&self, reason: &str) -> SkycloakSnapshot {
        let recent_wal = self.read_recent_lite_wal();
        let mut g = self.inner.lock().expect("service lock");
        let report = g.skycloak.emergency_stop_locked(reason);
        let active_threads: Vec<String> =
            g.workspace_agent.active_cancels.keys().cloned().collect();
        for tid in active_threads {
            let _ = g.workspace_agent.halt_thread_run(&tid, reason);
        }
        let msg = format!(
            "Skycloak emergency stop ({reason}): epoch={}, released={} held input(s), uncertain={}.",
            report.new_authority_epoch,
            report.released_inputs.len(),
            report.uncertain_actions_marked
        );
        let _ = g.ledger.record_audit("skycloak", 0, "emergency_stop", &msg);
        broadcast_workspace_update(&mut g, None);
        g.skycloak.snapshot(recent_wal)
    }
}
