//! Dev-only isolated fake custody worker (`#[cfg(any(test, feature = "fixture-pilot"))]`).
//!
//! Unreachable in production builds. Uses a separate SQLite database to model the host-vs-worker
//! persistence boundary, durable preparation by `attempt_id`, session fencing, and fault injection.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::Path;
use thiserror::Error;
use wallet_clear_sign_core::{
    AssetAmount, PrecisionProvenance, TxObservation, TxStatus, types::UNCERTAIN_DISPATCH_MESSAGE,
};

#[derive(Debug, Error)]
pub enum WorkerError {
    #[error("worker storage error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("worker json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("worker session generation {provided} is fenced (< {min_valid})")]
    SessionFenced { provided: u64, min_valid: u64 },
    #[error("worker preparation failed before persistence: {0}")]
    PrepFailed(String),
    #[error("worker persisted preparation for {attempt_id}, but reply was lost")]
    PrepReplyLost { attempt_id: String },
    #[error("worker dispatch failed before broadcast: {0}")]
    DispatchFailedBeforeSend(String),
    #[error("worker broadcast attempt {attempt_id}, but reply was lost")]
    DispatchReplyLost { attempt_id: String },
    #[error("attempt {0} not prepared in custody worker")]
    AttemptNotPrepared(String),
    #[error("Tor route unavailable; dispatch paused without silent fallback")]
    TorUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WorkerPrepBehavior {
    #[default]
    Normal,
    FailBeforePersist,
    PersistThenDropReply,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WorkerDispatchBehavior {
    #[default]
    NormalConfirmed,
    FailBeforeSend,
    SendThenDropReply,
    PartialTwoTxOneUnknown,
    RevertedWithFees {
        actual_fee_wei: String,
    },
    ReorgAfterConfirm,
    ForkResetSameChainId {
        new_instance_gen: String,
    },
    TorRouteUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerPreparedAck {
    pub attempt_id: String,
    pub opaque_ref: String,
    pub expected_tx_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerAttemptState {
    pub attempt_id: String,
    pub session_gen: u64,
    pub opaque_ref: String,
    pub expected_tx_refs: Vec<String>,
    pub dispatched: bool,
    pub observations: Vec<TxObservation>,
    pub chain_instance_gen: String,
}

pub struct FakeCustodyWorker {
    conn: Connection,
    min_valid_session_gen: u64,
    broadcast_count: u64,
}

fn demo_eth_fee(wei: &str) -> Result<AssetAmount, wallet_clear_sign_core::DecimalParseError> {
    AssetAmount::new(
        "eip155:31337",
        "native:demo-eth",
        Some("Demo ETH".into()),
        wei,
        18,
        PrecisionProvenance::VerifiedFixture,
    )
}

fn bare_obs(tx_ref: &str, status: TxStatus, msg: impl Into<String>) -> TxObservation {
    TxObservation {
        tx_ref: tx_ref.to_owned(),
        status,
        status_message: msg.into(),
        block_ref: None,
        fee_charged: None,
        principal_settled: false,
        receipt_verified: false,
    }
}

fn block_obs(
    refs: &[String],
    status: TxStatus,
    msg: &str,
    fee: &AssetAmount,
    settled: bool,
) -> Vec<TxObservation> {
    refs.iter()
        .map(|r| TxObservation {
            block_ref: Some("fixture-block:101".into()),
            fee_charged: Some(fee.clone()),
            principal_settled: settled,
            receipt_verified: true,
            ..bare_obs(r, status, msg)
        })
        .collect()
}

fn get_meta(conn: &Connection, key: &str, default: i64) -> Result<u64, WorkerError> {
    let v = conn
        .query_row("SELECT value FROM worker_meta WHERE key = ?1", [key], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?;
    Ok(v.unwrap_or(default) as u64)
}

fn set_meta(conn: &Connection, key: &str, val: u64) -> Result<(), WorkerError> {
    conn.execute(
        "INSERT INTO worker_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, val as i64],
    )?;
    Ok(())
}

impl FakeCustodyWorker {
    pub fn open(path: &Path) -> Result<Self, WorkerError> {
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS worker_meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS prepared_attempts (
                attempt_id TEXT PRIMARY KEY, session_gen INTEGER NOT NULL, scope_digest TEXT NOT NULL,
                opaque_ref TEXT NOT NULL, expected_tx_refs_json TEXT NOT NULL, dispatched INTEGER NOT NULL DEFAULT 0,
                observations_json TEXT NOT NULL, chain_instance_gen TEXT NOT NULL, reorg_pending INTEGER NOT NULL DEFAULT 0
             );",
        )?;
        Ok(Self {
            min_valid_session_gen: get_meta(&conn, "min_session_gen", 1)?,
            broadcast_count: get_meta(&conn, "broadcast_count", 0)?,
            conn,
        })
    }

    pub fn broadcast_count(&self) -> u64 {
        self.broadcast_count
    }

    fn check_gen(&self, provided: u64) -> Result<(), WorkerError> {
        if provided < self.min_valid_session_gen {
            return Err(WorkerError::SessionFenced {
                provided,
                min_valid: self.min_valid_session_gen,
            });
        }
        Ok(())
    }

    pub fn fence_session(&mut self, new_min: u64) -> Result<(), WorkerError> {
        if new_min > self.min_valid_session_gen {
            self.min_valid_session_gen = new_min;
            set_meta(&self.conn, "min_session_gen", new_min)?;
        }
        Ok(())
    }

    pub fn prepare_in_custody(
        &mut self,
        attempt_id: &str,
        session_gen: u64,
        scope_digest: &str,
        chain_instance_gen: &str,
        tx_count: usize,
        behavior: &WorkerPrepBehavior,
    ) -> Result<WorkerPreparedAck, WorkerError> {
        self.check_gen(session_gen)?;
        if let Some(ex) = self.query_by_attempt_id(attempt_id)? {
            return Ok(WorkerPreparedAck {
                attempt_id: ex.attempt_id,
                opaque_ref: ex.opaque_ref,
                expected_tx_refs: ex.expected_tx_refs,
            });
        }
        if matches!(behavior, WorkerPrepBehavior::FailBeforePersist) {
            return Err(WorkerError::PrepFailed(
                "injected fault before custody persistence".into(),
            ));
        }
        let tag = hex::encode(&Sha256::digest(format!("{attempt_id}:{scope_digest}"))[..8]);
        let opaque_ref = format!("fake-custody-ref-{tag}");
        let refs: Vec<String> = (0..tx_count.max(1))
            .map(|i| format!("0xfake{tag}{i:02x}"))
            .collect();
        let obs: Vec<_> = refs
            .iter()
            .map(|r| {
                bare_obs(
                    r,
                    TxStatus::PreparedNotSent,
                    "Signed in fake custody worker; not yet broadcast.",
                )
            })
            .collect();
        self.conn.execute(
            "INSERT INTO prepared_attempts (attempt_id, session_gen, scope_digest, opaque_ref,
                expected_tx_refs_json, dispatched, observations_json, chain_instance_gen, reorg_pending)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, 0)",
            params![
                attempt_id, session_gen as i64, scope_digest, opaque_ref,
                serde_json::to_string(&refs)?, serde_json::to_string(&obs)?, chain_instance_gen,
            ],
        )?;
        if matches!(behavior, WorkerPrepBehavior::PersistThenDropReply) {
            return Err(WorkerError::PrepReplyLost {
                attempt_id: attempt_id.to_owned(),
            });
        }
        Ok(WorkerPreparedAck {
            attempt_id: attempt_id.to_owned(),
            opaque_ref,
            expected_tx_refs: refs,
        })
    }

    pub fn query_by_attempt_id(
        &self,
        attempt_id: &str,
    ) -> Result<Option<WorkerAttemptState>, WorkerError> {
        let sql = "SELECT attempt_id, session_gen, opaque_ref, expected_tx_refs_json,
                          dispatched, observations_json, chain_instance_gen
                   FROM prepared_attempts WHERE attempt_id = ?1";
        let row: Option<(String, i64, String, String, i64, String, String)> = self
            .conn
            .query_row(sql, [attempt_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .optional()?;
        row.map(
            |(attempt_id, sgen, opaque_ref, refs, disp, obs, chain_instance_gen)| {
                Ok(WorkerAttemptState {
                    attempt_id,
                    session_gen: sgen as u64,
                    opaque_ref,
                    expected_tx_refs: serde_json::from_str(&refs)?,
                    dispatched: disp != 0,
                    observations: serde_json::from_str(&obs)?,
                    chain_instance_gen,
                })
            },
        )
        .transpose()
    }

    pub fn dispatch_prepared(
        &mut self,
        attempt_id: &str,
        session_gen: u64,
        behavior: &WorkerDispatchBehavior,
    ) -> Result<Vec<TxObservation>, WorkerError> {
        use WorkerDispatchBehavior as D;
        self.check_gen(session_gen)?;
        let ex = self
            .query_by_attempt_id(attempt_id)?
            .ok_or_else(|| WorkerError::AttemptNotPrepared(attempt_id.to_owned()))?;
        if ex.dispatched {
            return Ok(ex.observations);
        }
        match behavior {
            D::FailBeforeSend => {
                return Err(WorkerError::DispatchFailedBeforeSend(
                    "injected fault before fake network send".into(),
                ));
            }
            D::TorRouteUnavailable => return Err(WorkerError::TorUnavailable),
            _ => {}
        }
        let fee = demo_eth_fee("18000000000000").expect("valid fake fee");
        let (mut reorg, mut inst) = (0i64, ex.chain_instance_gen);
        let obs = match behavior {
            D::NormalConfirmed | D::SendThenDropReply => block_obs(
                &ex.expected_tx_refs,
                TxStatus::Confirmed,
                "Simulated confirmation recorded at fixture block #101.",
                &fee,
                true,
            ),
            D::PartialTwoTxOneUnknown => {
                let tx2 = ex
                    .expected_tx_refs
                    .get(1)
                    .cloned()
                    .unwrap_or_else(|| format!("{}-tx2", ex.expected_tx_refs[0]));
                let mut tx1 = bare_obs(
                    &ex.expected_tx_refs[0],
                    TxStatus::Submitted,
                    "First transaction submitted; awaiting confirmation.",
                );
                tx1.fee_charged = Some(fee);
                vec![
                    tx1,
                    bare_obs(&tx2, TxStatus::OutcomeUnknown, UNCERTAIN_DISPATCH_MESSAGE),
                ]
            }
            D::RevertedWithFees { actual_fee_wei } => {
                let rf = demo_eth_fee(actual_fee_wei).unwrap_or(fee);
                block_obs(
                    &ex.expected_tx_refs,
                    TxStatus::RevertedWithFees,
                    "Transaction reverted on chain; network fee was charged.",
                    &rf,
                    false,
                )
            }
            D::ReorgAfterConfirm => {
                reorg = 1;
                block_obs(
                    &ex.expected_tx_refs,
                    TxStatus::Confirmed,
                    "Included at fixture block #101 (awaiting finality).",
                    &fee,
                    true,
                )
            }
            D::ForkResetSameChainId { new_instance_gen } => {
                inst = new_instance_gen.clone();
                let msg = format!(
                    "Local chain instance reset ({new_instance_gen}). {UNCERTAIN_DISPATCH_MESSAGE}"
                );
                ex.expected_tx_refs
                    .iter()
                    .map(|r| bare_obs(r, TxStatus::OutcomeUnknown, msg.as_str()))
                    .collect()
            }
            D::FailBeforeSend | D::TorRouteUnavailable => unreachable!(),
        };
        self.broadcast_count = self.broadcast_count.saturating_add(1);
        set_meta(&self.conn, "broadcast_count", self.broadcast_count)?;
        self.conn.execute(
            "UPDATE prepared_attempts
             SET dispatched = 1, observations_json = ?2, chain_instance_gen = ?3, reorg_pending = ?4
             WHERE attempt_id = ?1",
            params![attempt_id, serde_json::to_string(&obs)?, inst, reorg],
        )?;
        if matches!(behavior, D::SendThenDropReply) {
            return Err(WorkerError::DispatchReplyLost {
                attempt_id: attempt_id.to_owned(),
            });
        }
        Ok(obs)
    }

    pub fn observe_attempt(
        &mut self,
        attempt_id: &str,
        current_inst: &str,
    ) -> Result<Option<(Vec<TxObservation>, String)>, WorkerError> {
        let sql = "SELECT observations_json, chain_instance_gen, dispatched, reorg_pending
                   FROM prepared_attempts WHERE attempt_id = ?1";
        let row: Option<(String, String, i64, i64)> = self
            .conn
            .query_row(sql, [attempt_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let Some((obs_json, stored_inst, dispatched, reorg)) = row else {
            return Ok(None);
        };
        let mut obs: Vec<TxObservation> = serde_json::from_str(&obs_json)?;
        let reset = |obs: &mut [TxObservation], status, msg: &str, clear_block: bool| {
            for t in obs {
                (
                    t.status,
                    t.status_message,
                    t.principal_settled,
                    t.receipt_verified,
                ) = (status, msg.to_owned(), false, false);
                if clear_block {
                    t.block_ref = None;
                }
            }
        };
        if dispatched != 0 && reorg != 0 {
            reset(
                &mut obs,
                TxStatus::ReorgedMissing,
                "Previously observed receipt disappeared after a chain reorg. Check status before trying again.",
                true,
            );
            self.conn.execute(
                "UPDATE prepared_attempts SET observations_json = ?2, reorg_pending = 0 WHERE attempt_id = ?1",
                params![attempt_id, serde_json::to_string(&obs)?],
            )?;
            return Ok(Some((obs, stored_inst)));
        }
        if dispatched != 0 && stored_inst != current_inst {
            let msg = format!(
                "Chain fork/instance changed ({stored_inst} -> {current_inst}). {UNCERTAIN_DISPATCH_MESSAGE}"
            );
            reset(&mut obs, TxStatus::OutcomeUnknown, &msg, false);
            return Ok(Some((obs, current_inst.to_owned())));
        }
        Ok(Some((obs, stored_inst)))
    }
}
