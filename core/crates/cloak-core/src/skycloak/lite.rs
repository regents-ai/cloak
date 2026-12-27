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

fn storage_err<E: std::fmt::Display>(ctx: &'static str) -> impl FnOnce(E) -> SkycloakError {
    move |e| SkycloakError::Storage(format!("{ctx}: {e}"))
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
            make_owner_only_dir(parent).map_err(storage_err("lite wal dir"))?;
        }
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let sidecars = [
            path.to_path_buf(),
            path.with_file_name(format!("{fname}-wal")),
            path.with_file_name(format!("{fname}-shm")),
        ];
        for p in &sidecars {
            reject_symlink_path(p).map_err(storage_err("unsafe lite wal path"))?;
        }
        let conn = Connection::open(path).map_err(storage_err("open lite.sqlite3"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA secure_delete = ON; PRAGMA busy_timeout = 3000;
             CREATE TABLE IF NOT EXISTS lite_steps (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, step_id TEXT NOT NULL,
                 kind TEXT NOT NULL, description TEXT NOT NULL, status TEXT NOT NULL,
                 detail TEXT NOT NULL, updated_at TEXT NOT NULL
             );",
        ).map_err(storage_err("init lite.sqlite3"))?;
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
        self.conn.execute(
            "INSERT INTO lite_steps (run_id, step_id, kind, description, status, detail, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '', ?6)",
            params![run_id, plan.step_id, kind, plan.description, LiteStepStatus::Pending.as_str(), now],
        ).map_err(storage_err("insert lite step"))?;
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
            .map_err(storage_err("update lite step"))?;
        Ok(())
    }

    /// Explicit startup-only reconciliation: marks any interrupted `pending` pre-call rows `uncertain`.
    pub fn reconcile_interrupted_steps(&self) -> Result<usize, SkycloakError> {
        let now = Utc::now().to_rfc3339();
        self.conn
            .execute(
                "UPDATE lite_steps SET status = 'uncertain',
             detail = 'Interrupted before confirmation; reconcile instead of replaying.',
             updated_at = ?1 WHERE status = 'pending'",
                params![now],
            )
            .map_err(storage_err("reconcile lite wal"))
    }

    /// Strictly side-effect-free read of the newest WAL rows.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<LiteWalRecord>, SkycloakError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT seq, run_id, step_id, kind, description, status, detail, updated_at
             FROM lite_steps ORDER BY seq DESC LIMIT ?1",
            )
            .map_err(storage_err("prepare lite list"))?;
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
            .map_err(storage_err("query lite list"))?;
        rows.map(|r| r.map_err(|e| SkycloakError::Storage(e.to_string())))
            .collect()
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
    let mk_plan = |id: &str, kind, desc: &str| LiteStepPlan {
        step_id: id.into(),
        kind,
        description: desc.into(),
    };
    let mk_lease = |id: &str, app: &str, key: &str, digest: &str| TargetLease {
        lease_id: id.into(),
        app_id: app.into(),
        resource_key: key.into(),
        policy_epoch: 1,
        approval_digest: digest.into(),
        granted_at: Utc::now(),
        expires_at: Utc::now() + chrono::Duration::minutes(2),
    };
    let drv = |m: &str| SkycloakError::Driver(m.into());
    let (mut checks, mut runner) = (Vec::new(), LiteControllerRunner::new(&wal, &mut ctrl));
    let (mut state_id, mut sem_ok, mut sem_bad) = (String::new(), String::new(), String::new());

    let (ok, d) = runner.run_step(
        &run_id,
        mk_plan(
            "observe_target",
            LiteStepKind::Observe,
            "Capture bounded observation with HMAC principal IDs",
        ),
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
            sem_ok = obs.semantic_elements[0].handle_id.clone();
            sem_bad = obs.semantic_elements[1].handle_id.clone();
            let req = ControllerActionRequest::Physical(PhysicalActionKind::GuideHighlight {
                x: 200,
                y: 140,
                label: "Save".into(),
            });
            Ok(
                c.execute_action(principal, "guide-hl-1", &state_id, &live, &req)?
                    .summary,
            )
        },
    )?;
    checks.push(("Observe + Guide Highlight (HMAC)".into(), ok, d));

    let (ok, d) = runner.run_step(
        &run_id,
        mk_plan(
            "strict_reconcile_occlusion",
            LiteStepKind::AssertReadable,
            "Reject occluded window and protected wallet surface",
        ),
        |c| {
            let mut occluded = live.clone();
            occluded.occlusion_clear = false;
            c.set_mode(
                SkycloakMode::Act,
                Some(mk_lease(
                    "lease-lite-1",
                    &live.app_id,
                    &live.resource_key,
                    "sha256:lite-demo",
                )),
            )?;
            let click = ControllerActionRequest::Physical(PhysicalActionKind::Click {
                button: "left".into(),
                x: 200,
                y: 140,
            });
            if c.execute_action(principal, "click-occluded", &state_id, &occluded, &click)
                .is_ok()
            {
                return Err(drv("StrictReconciler unexpectedly allowed occluded click"));
            }
            if c.set_mode(
                SkycloakMode::Act,
                Some(mk_lease(
                    "lease-wallet",
                    "cloak:wallet-review",
                    "wallet-modal",
                    "sha256:denied",
                )),
            )
            .is_ok()
            {
                return Err(drv(
                    "Protected wallet surface unexpectedly accepted Act lease",
                ));
            }
            Ok("Rejected occluded target & blocked protected wallet surface.".into())
        },
    )?;
    checks.push((
        "StrictReconciler Occlusion & Protected Surface".into(),
        ok,
        d,
    ));

    let (ok, d) = runner.run_step(
        &run_id,
        mk_plan(
            "idempotency_and_semantic_rule",
            LiteStepKind::SemanticAction,
            "Verify Own/Replay/Conflict and forbid semantic-to-click fallback",
        ),
        |c| {
            let req_a = ControllerActionRequest::Semantic(SemanticActionKind::Press {
                handle_id: sem_ok.clone(),
            });
            let first = c.execute_action(principal, "idem-key-1", &state_id, &live, &req_a)?;
            let second = c.execute_action(principal, "idem-key-1", &state_id, &live, &req_a)?;
            if first.replayed || !second.replayed {
                return Err(drv("Idempotency replay flag mismatch"));
            }
            let req_diff = ControllerActionRequest::Semantic(SemanticActionKind::Focus {
                handle_id: sem_ok.clone(),
            });
            if !matches!(
                c.execute_action(principal, "idem-key-1", &state_id, &live, &req_diff),
                Err(SkycloakError::IdempotencyConflict(_))
            ) {
                return Err(drv("Idempotency conflict not detected"));
            }
            let unsup = ControllerActionRequest::Semantic(SemanticActionKind::Press {
                handle_id: sem_bad.clone(),
            });
            let no_fb = c.execute_action(principal, "sem-no-fallback", &state_id, &live, &unsup);
            if !matches!(no_fb, Err(SkycloakError::SemanticFallbackForbidden(_))) {
                return Err(drv(
                    "Semantic failure did not forbid silent coordinate fallback",
                ));
            }
            Ok("Own -> Replay -> Conflict verified; silent semantic fallback rejected.".into())
        },
    )?;
    checks.push(("Idempotency & No-Fallback Semantic Rule".into(), ok, d));

    let (ok, d) = runner.run_step(
        &run_id,
        mk_plan(
            "held_input_unwind",
            LiteStepKind::UnwindHeldInputs,
            "Reserve Modifier -> Key -> Button and unwind Buttons -> Keys -> Modifiers",
        ),
        |c| {
            for (cls, code) in [
                (InputClass::Modifier, "Shift"),
                (InputClass::Key, "KeyA"),
                (InputClass::Button, "LeftMouse"),
            ] {
                let tok = c.held_inputs_mut().reserve(cls, code)?;
                c.held_inputs_mut().mark_confirmed(&tok);
            }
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
    checks.push(("HeldInputLedger Reverse Unwind + Stop".into(), ok, d));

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
