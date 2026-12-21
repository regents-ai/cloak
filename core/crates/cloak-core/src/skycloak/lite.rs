//! Model-free deterministic `Lite` controller driver with owner-only pre-call SQLite WAL
//! (`lite.sqlite3`) and startup-only crash reconciliation.

use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::storage::{make_owner_only_dir, reject_symlink_path, set_owner_only_file_permissions};

use super::controller::{
    ControllerActionRequest, InputClass, LiveTargetProbe, PhysicalActionKind, SemanticActionKind,
    SkycloakComputerController, TargetLease, WindowBounds,
};
use super::{SkycloakError, SkycloakMode};

pub fn default_lite_wal_path(data_dir: &Path) -> PathBuf {
    data_dir.join("skycloak").join("lite.sqlite3")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LiteStepKind {
    Observe,
    HighlightGuide,
    SemanticAction,
    PhysicalAction,
    AssertReadable,
    UnwindHeldInputs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LiteStepStatus {
    Pending,
    Committed,
    Rejected,
    Uncertain,
}

impl LiteStepStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Committed => "committed",
            Self::Rejected => "rejected",
            Self::Uncertain => "uncertain",
        }
    }

    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "pending" => Self::Pending,
            "committed" => Self::Committed,
            "rejected" => Self::Rejected,
            _ => Self::Uncertain,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteStepPlan {
    pub step_id: String,
    pub kind: LiteStepKind,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteWalRecord {
    pub seq: i64,
    pub run_id: String,
    pub step_id: String,
    pub kind: String,
    pub description: String,
    pub status: LiteStepStatus,
    pub detail: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteRunReport {
    pub run_id: String,
    pub passed: bool,
    pub steps_executed: usize,
    pub checks: Vec<(String, bool, String)>,
    pub wal_path: String,
    pub completed_at: String,
}

/// Owner-only pre-call SQLite WAL ledger (`lite.sqlite3`).
/// Reads (`list_recent`) are strictly side-effect free; crash recovery happens exclusively via
/// explicit `reconcile_interrupted_steps()` at startup.
pub struct LiteWalStore {
    conn: Connection,
    path: PathBuf,
}

impl LiteWalStore {
    pub fn open(path: &Path) -> Result<Self, SkycloakError> {
        if let Some(parent) = path.parent() {
            make_owner_only_dir(parent)
                .map_err(|e| SkycloakError::Storage(format!("lite wal dir: {e}")))?;
        }
        let sidecars = [
            path.to_path_buf(),
            path.with_file_name(format!(
                "{}-wal",
                path.file_name().and_then(|n| n.to_str()).unwrap_or("")
            )),
            path.with_file_name(format!(
                "{}-shm",
                path.file_name().and_then(|n| n.to_str()).unwrap_or("")
            )),
        ];
        for p in &sidecars {
            reject_symlink_path(p)
                .map_err(|e| SkycloakError::Storage(format!("unsafe lite wal path: {e}")))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| SkycloakError::Storage(format!("open lite.sqlite3: {e}")))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 3000;
             CREATE TABLE IF NOT EXISTS lite_steps (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 run_id TEXT NOT NULL,
                 step_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 description TEXT NOT NULL,
                 status TEXT NOT NULL,
                 detail TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );",
        )
        .map_err(|e| SkycloakError::Storage(format!("init lite.sqlite3: {e}")))?;
        for p in &sidecars {
            if std::fs::symlink_metadata(p).is_ok() {
                let _ = set_owner_only_file_permissions(p);
            }
        }
        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes a `pending` pre-call WAL entry BEFORE invoking any controller action.
    pub fn write_pending(&self, run_id: &str, plan: &LiteStepPlan) -> Result<i64, SkycloakError> {
        let now = Utc::now().to_rfc3339();
        let kind = serde_json::to_string(&plan.kind)
            .unwrap_or_else(|_| "\"observe\"".into())
            .trim_matches('"')
            .to_owned();
        self.conn
            .execute(
                "INSERT INTO lite_steps (run_id, step_id, kind, description, status, detail, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, '', ?6)",
                params![
                    run_id,
                    plan.step_id,
                    kind,
                    plan.description,
                    LiteStepStatus::Pending.as_str(),
                    now
                ],
            )
            .map_err(|e| SkycloakError::Storage(format!("insert lite step: {e}")))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finalize_step(
        &self,
        seq: i64,
        status: LiteStepStatus,
        detail: &str,
    ) -> Result<(), SkycloakError> {
        let now = Utc::now().to_rfc3339();
        self.conn
            .execute(
                "UPDATE lite_steps SET status = ?1, detail = ?2, updated_at = ?3 WHERE seq = ?4",
                params![status.as_str(), detail, now, seq],
            )
            .map_err(|e| SkycloakError::Storage(format!("update lite step: {e}")))?;
        Ok(())
    }

    /// Explicit startup-only reconciliation: marks any interrupted `pending` pre-call rows
    /// `uncertain` instead of replaying them.
    pub fn reconcile_interrupted_steps(&self) -> Result<usize, SkycloakError> {
        let now = Utc::now().to_rfc3339();
        let changed = self
            .conn
            .execute(
                "UPDATE lite_steps
                 SET status = 'uncertain',
                     detail = 'Interrupted before confirmation; reconcile instead of replaying.',
                     updated_at = ?1
                 WHERE status = 'pending'",
                params![now],
            )
            .map_err(|e| SkycloakError::Storage(format!("reconcile lite wal: {e}")))?;
        Ok(changed)
    }

    /// Strictly side-effect-free read of the newest WAL rows.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<LiteWalRecord>, SkycloakError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT seq, run_id, step_id, kind, description, status, detail, updated_at
                 FROM lite_steps
                 ORDER BY seq DESC
                 LIMIT ?1",
            )
            .map_err(|e| SkycloakError::Storage(format!("prepare lite list: {e}")))?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                let status_raw: String = r.get(5)?;
                Ok(LiteWalRecord {
                    seq: r.get(0)?,
                    run_id: r.get(1)?,
                    step_id: r.get(2)?,
                    kind: r.get(3)?,
                    description: r.get(4)?,
                    status: LiteStepStatus::from_wire(&status_raw),
                    detail: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            })
            .map_err(|e| SkycloakError::Storage(format!("query lite list: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| SkycloakError::Storage(e.to_string()))?);
        }
        Ok(out)
    }
}

/// Model-free deterministic controller driver backed by `LiteWalStore`.
pub struct LiteControllerRunner<'a> {
    wal: &'a LiteWalStore,
    controller: &'a mut SkycloakComputerController,
}

impl<'a> LiteControllerRunner<'a> {
    pub fn new(wal: &'a LiteWalStore, controller: &'a mut SkycloakComputerController) -> Self {
        Self { wal, controller }
    }

    pub fn run_step<F>(
        &mut self,
        run_id: &str,
        plan: LiteStepPlan,
        exec: F,
    ) -> Result<(bool, String), SkycloakError>
    where
        F: FnOnce(&mut SkycloakComputerController) -> Result<String, SkycloakError>,
    {
        let seq = self.wal.write_pending(run_id, &plan)?;
        match exec(self.controller) {
            Ok(detail) => {
                self.wal
                    .finalize_step(seq, LiteStepStatus::Committed, &detail)?;
                Ok((true, detail))
            }
            Err(err) => {
                let msg = err.to_string();
                let status = match err {
                    SkycloakError::ActionUncertain(_, _) => LiteStepStatus::Uncertain,
                    _ => LiteStepStatus::Rejected,
                };
                self.wal.finalize_step(seq, status, &msg)?;
                Ok((false, msg))
            }
        }
    }
}

/// Runs a zero-LLM deterministic verification pass through a dedicated controller + `lite.sqlite3`
/// WAL proving all Phase 2 controller invariants live (no network, no OS clicks emitted).
pub fn run_deterministic_verification_suite(
    data_dir: &Path,
) -> Result<LiteRunReport, SkycloakError> {
    let wal_path = default_lite_wal_path(data_dir);
    let wal = LiteWalStore::open(&wal_path)?;
    let mut ctrl = SkycloakComputerController::default();
    let run_id = format!("lite_{}", &Uuid::new_v4().simple().to_string()[..10]);
    let principal = "skycloak-lite-verifier";
    let bounds = WindowBounds {
        x: 120,
        y: 80,
        width: 960,
        height: 640,
    };
    let live = LiveTargetProbe {
        resource_key: "window:demo-editor".into(),
        app_id: "org.example.editor".into(),
        target_pid: 4242,
        resource_epoch: 1,
        bounds,
        occlusion_clear: true,
        now_mono_ms: 1_000,
        semantic_generation: ctrl.semantic_generation(),
    };

    let mut checks = Vec::new();
    let mut runner = LiteControllerRunner::new(&wal, &mut ctrl);

    // 1. Observe + verify Readable vs Actionable + Guide highlight without Act lease.
    let mut state_id = String::new();
    let mut sem_ok_handle = String::new();
    let mut sem_bad_handle = String::new();
    let (ok, detail) = runner.run_step(
        &run_id,
        LiteStepPlan {
            step_id: "observe_target".into(),
            kind: LiteStepKind::Observe,
            description: "Capture bounded observation with HMAC principal IDs".into(),
        },
        |c| {
            let obs = c.record_observation(
                principal,
                &live,
                5_000,
                vec![
                    (
                        "btn_save".into(),
                        "button".into(),
                        "Save".into(),
                        bounds,
                        true,
                        false,
                    ),
                    (
                        "unsupported_widget".into(),
                        "custom".into(),
                        "Canvas".into(),
                        bounds,
                        false,
                        false,
                    ),
                ],
            );
            state_id = obs.state_id.clone();
            sem_ok_handle = obs.semantic_elements[0].handle_id.clone();
            sem_bad_handle = obs.semantic_elements[1].handle_id.clone();
            let receipt = c.execute_action(
                principal,
                "guide-hl-1",
                &state_id,
                &live,
                &ControllerActionRequest::Physical(PhysicalActionKind::GuideHighlight {
                    x: 200,
                    y: 140,
                    label: "Save".into(),
                }),
            )?;
            Ok(receipt.summary)
        },
    )?;
    checks.push(("Observe + Guide Highlight (HMAC)".into(), ok, detail));

    // 2. StrictReconciler rejects occluded target and Cloak protected surface.
    let (ok, detail) = runner.run_step(
        &run_id,
        LiteStepPlan {
            step_id: "strict_reconcile_occlusion".into(),
            kind: LiteStepKind::AssertReadable,
            description: "Reject occluded window and protected wallet surface".into(),
        },
        |c| {
            let mut occluded = live.clone();
            occluded.occlusion_clear = false;
            let lease = TargetLease {
                lease_id: "lease-lite-1".into(),
                app_id: live.app_id.clone(),
                resource_key: live.resource_key.clone(),
                policy_epoch: 1,
                approval_digest: "sha256:lite-demo".into(),
                granted_at: Utc::now(),
                expires_at: Utc::now() + chrono::Duration::minutes(2),
            };
            c.set_mode(SkycloakMode::Act, Some(lease))?;
            let blocked_occl = c.execute_action(
                principal,
                "click-occluded",
                &state_id,
                &occluded,
                &ControllerActionRequest::Physical(PhysicalActionKind::Click {
                    button: "left".into(),
                    x: 200,
                    y: 140,
                }),
            );
            if blocked_occl.is_ok() {
                return Err(SkycloakError::Driver(
                    "StrictReconciler unexpectedly allowed occluded click".into(),
                ));
            }
            let protected_lease = TargetLease {
                lease_id: "lease-wallet".into(),
                app_id: "cloak:wallet-review".into(),
                resource_key: "wallet-modal".into(),
                policy_epoch: 1,
                approval_digest: "sha256:denied".into(),
                granted_at: Utc::now(),
                expires_at: Utc::now() + chrono::Duration::minutes(2),
            };
            if c.set_mode(SkycloakMode::Act, Some(protected_lease)).is_ok() {
                return Err(SkycloakError::Driver(
                    "Protected wallet surface unexpectedly accepted Act lease".into(),
                ));
            }
            Ok("Rejected occluded target & blocked protected wallet surface.".into())
        },
    )?;
    checks.push((
        "StrictReconciler Occlusion & Protected Surface".into(),
        ok,
        detail,
    ));

    // 3. Keyed Idempotency (Own -> Replay -> Conflict) + No Silent Semantic Fallback.
    let (ok, detail) = runner.run_step(
        &run_id,
        LiteStepPlan {
            step_id: "idempotency_and_semantic_rule".into(),
            kind: LiteStepKind::SemanticAction,
            description: "Verify Own/Replay/Conflict and forbid semantic-to-click fallback".into(),
        },
        |c| {
            let req_a = ControllerActionRequest::Semantic(SemanticActionKind::Press {
                handle_id: sem_ok_handle.clone(),
            });
            let first = c.execute_action(principal, "idem-key-1", &state_id, &live, &req_a)?;
            let second = c.execute_action(principal, "idem-key-1", &state_id, &live, &req_a)?;
            if first.replayed || !second.replayed {
                return Err(SkycloakError::Driver(
                    "Idempotency replay flag mismatch".into(),
                ));
            }
            let req_diff = ControllerActionRequest::Semantic(SemanticActionKind::Focus {
                handle_id: sem_ok_handle.clone(),
            });
            let conflict = c.execute_action(principal, "idem-key-1", &state_id, &live, &req_diff);
            if !matches!(conflict, Err(SkycloakError::IdempotencyConflict(_))) {
                return Err(SkycloakError::Driver(
                    "Idempotency conflict not detected".into(),
                ));
            }
            let unsupported = ControllerActionRequest::Semantic(SemanticActionKind::Press {
                handle_id: sem_bad_handle.clone(),
            });
            let no_fallback =
                c.execute_action(principal, "sem-no-fallback", &state_id, &live, &unsupported);
            if !matches!(
                no_fallback,
                Err(SkycloakError::SemanticFallbackForbidden(_))
            ) {
                return Err(SkycloakError::Driver(
                    "Semantic failure did not forbid silent coordinate fallback".into(),
                ));
            }
            Ok("Own -> Replay -> Conflict verified; silent semantic fallback rejected.".into())
        },
    )?;
    checks.push(("Idempotency & No-Fallback Semantic Rule".into(), ok, detail));

    // 4. HeldInputLedger reverse unwind (`Buttons -> Keys -> Modifiers`) on Emergency Stop.
    let (ok, detail) = runner.run_step(
        &run_id,
        LiteStepPlan {
            step_id: "held_input_unwind".into(),
            kind: LiteStepKind::UnwindHeldInputs,
            description:
                "Reserve Modifier -> Key -> Button and unwind Buttons -> Keys -> Modifiers".into(),
        },
        |c| {
            let t_mod = c.held_inputs_mut().reserve(InputClass::Modifier, "Shift")?;
            c.held_inputs_mut().mark_confirmed(&t_mod);
            let t_key = c.held_inputs_mut().reserve(InputClass::Key, "KeyA")?;
            c.held_inputs_mut().mark_confirmed(&t_key);
            let t_btn = c
                .held_inputs_mut()
                .reserve(InputClass::Button, "LeftMouse")?;
            c.held_inputs_mut().mark_confirmed(&t_btn);

            let report = c.emergency_stop("lite_verification_stop");
            let order: Vec<&str> = report
                .released_inputs
                .iter()
                .map(|s| s.code.as_str())
                .collect();
            if order != ["LeftMouse", "KeyA", "Shift"] || report.unresolved_inputs_remaining != 0 {
                return Err(SkycloakError::Driver(format!(
                    "Unexpected unwind order: {order:?}"
                )));
            }
            Ok(format!(
                "Unwound {} in reverse class order; epoch rotated to {}.",
                order.join(" -> "),
                report.new_authority_epoch
            ))
        },
    )?;
    checks.push(("HeldInputLedger Reverse Unwind + Stop".into(), ok, detail));

    let passed = checks.iter().all(|(_, ok, _)| *ok);
    Ok(LiteRunReport {
        run_id,
        passed,
        steps_executed: checks.len(),
        checks,
        wal_path: wal_path.display().to_string(),
        completed_at: Utc::now().to_rfc3339(),
    })
}
