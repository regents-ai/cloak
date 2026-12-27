//! Transactional SQLite WAL host ledger for durable operation state and redacted audit logs.
//!
//! Each durable host step commits related host rows in a single local SQLite transaction.
//! Custody worker storage lives in a separate database and is coordinated via durable attempt IDs.

use chrono::Utc;
pub use cloak_core::spend_guard::OperationLifecycleStage;
use cloak_preferences::PreferencesDocument;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use thiserror::Error;
use wallet_clear_sign_core::{
    AssetAmount, Position, RedactedEventSummary, ReviewPlanV1, TxObservation, project_for_audit,
};

/// Opaque non-secret marker persisted in `DesktopService` metadata so plaintext secrets are
/// never written to SQLite when copying seeds or viewing keys to the OS clipboard.
pub const OWNED_CLIPBOARD_MARKER: &str = "cloak-owned-clipboard-v1";

#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("corrupt ledger data: {0}")]
    Corrupt(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceMeta {
    pub service_generation: u64,
    pub policy_epoch: u64,
    pub accounting_revision: u64,
    #[serde(default)]
    pub mac_archive_restored: bool,
    #[serde(default)]
    pub mac_settings_checked: bool,
    pub security_profile: String,
    pub apps_paused: bool,
    pub offline_session_enforced: bool,
    pub tor_available: bool,
    pub chain_instance_gen: String,
    pub locked: bool,
    pub lock_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_unlocked_until_unix: Option<i64>,
    pub owned_clipboard_token: Option<String>,
}

impl Default for ServiceMeta {
    fn default() -> Self {
        Self {
            service_generation: 3,
            policy_epoch: 1,
            accounting_revision: 0,
            mac_archive_restored: false,
            mac_settings_checked: false,
            security_profile: "localOnly".into(),
            apps_paused: false,
            offline_session_enforced: false,
            tor_available: true,
            chain_instance_gen: "fixture-local-anvil-gen-1".into(),
            locked: false,
            lock_reason: None,
            private_unlocked_until_unix: None,
            owned_clipboard_token: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalRecord {
    pub proposal_id: String,
    pub request_id: String,
    pub caller_id: String,
    pub revision: u64,
    pub service_generation: u64,
    pub review_state: String,
    pub plan: ReviewPlanV1,
    pub plan_digest: String,
    pub prev_plan: Option<ReviewPlanV1>,
    pub challenge_nonce: String,
    pub decision_winner: Option<String>,
    pub decision_choice: Option<String>,
    pub decision_acks: BTreeSet<String>,
    pub decision_binding_json: Option<String>,
    pub decision_signing_sha256: Option<String>,
    pub grant_revoked: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HoldEffectRole {
    Principal,
    Fee,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldPositionBinding {
    pub hold_id: String,
    pub account_id: String,
    pub chain_ref: String,
    pub asset_id: String,
    pub role: HoldEffectRole,
    pub reserved_amount: AssetAmount,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_amount: Option<AssetAmount>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityOutcome {
    PreviewDryRun,
    AwaitingSignature,
    Submitted,
    Confirmed,
    RevertedWithFees,
    Expired,
    OutcomeUnknown,
}

impl ActivityOutcome {
    pub fn from_stage(stage: &str, receipt_verified: bool) -> Self {
        match stage {
            "preview" | "dry_run" => Self::PreviewDryRun,
            "awaiting_hardware_signature" | "awaiting_signature" => Self::AwaitingSignature,
            "confirmed" if receipt_verified => Self::Confirmed,
            "confirmed" => Self::Submitted,
            "reverted_with_fees" | "reverted" | "failed" => Self::RevertedWithFees,
            "expired" => Self::Expired,
            "submitted" | "broadcast" | "awaiting_confirmation" => Self::Submitted,
            _ => Self::OutcomeUnknown,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::PreviewDryRun => "Dry-run only",
            Self::AwaitingSignature => "Awaiting signature",
            Self::Submitted => "Broadcast · Receipt pending",
            Self::Confirmed => "Confirmed",
            Self::RevertedWithFees => "Reverted (fees charged)",
            Self::Expired => "Expired",
            Self::OutcomeUnknown => "Outcome unknown",
        }
    }

    pub const fn lifecycle_stage(self) -> OperationLifecycleStage {
        match self {
            Self::PreviewDryRun => OperationLifecycleStage::Prepared,
            Self::AwaitingSignature => OperationLifecycleStage::Reserved,
            Self::Submitted => OperationLifecycleStage::PossiblySent,
            Self::Confirmed => OperationLifecycleStage::Verified,
            Self::RevertedWithFees | Self::Expired => OperationLifecycleStage::Cancelled,
            Self::OutcomeUnknown => OperationLifecycleStage::NeedsReconciliation,
        }
    }
}

/// Durable paid operation row stored atomically in SQLite WAL alongside `SpendLedger`.
/// Cleanly separates inference completion (`inference_succeeded`), finalized payment
/// verification (`payment_verified`), and finalized refund verification (`refund_verified`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DurableOperationRecord {
    pub operation_id: String,
    pub rail: String,
    pub caller_id: String,
    pub task_id: Option<String>,
    pub service_generation: u64,
    pub stage: OperationLifecycleStage,
    pub request_digest: String,
    pub approval_binding_json: Option<String>,
    pub approval_digest: Option<String>,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub spend_reservation_id: Option<String>,
    pub reserved_micro_usd: u64,
    pub settled_micro_usd: Option<u64>,
    pub refunded_micro_usd: Option<u64>,
    pub inference_succeeded: bool,
    pub payment_tx_hash: Option<String>,
    pub payment_verified: bool,
    pub refund_tx_hash: Option<String>,
    pub refund_verified: bool,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DurableOperationPatch {
    pub settled_micro_usd: Option<u64>,
    pub refunded_micro_usd: Option<u64>,
    pub inference_succeeded: Option<bool>,
    pub payment_tx_hash: Option<String>,
    pub payment_verified: Option<bool>,
    pub refund_tx_hash: Option<String>,
    pub refund_verified: Option<bool>,
    pub last_error: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearSignActivityRecord {
    pub attempt_id: String,
    pub proposal_id: String,
    pub rail_key: String,
    pub headline: String,
    pub detail: String,
    pub amount_display: String,
    pub outcome: ActivityOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizeCommitOutcome {
    Committed,
    DecisionAlreadyRecorded,
    AccountingConflict,
}

pub fn clear_sign_proposal_id(revision: u64, plan_jcs_sha256: &str) -> String {
    let hex = plan_jcs_sha256
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(plan_jcs_sha256.trim());
    let short: String = hex.chars().take(12).collect();
    if short.is_empty() {
        format!("pf-plan-r{revision}")
    } else {
        format!("pf-plan-r{revision}-{short}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptRecord {
    pub attempt_id: String,
    pub proposal_id: String,
    pub revision: u64,
    pub attempt_index: u64,
    pub stage: String,
    pub worker_session_gen: u64,
    pub worker_opaque_ref: Option<String>,
    pub expected_tx_refs: Vec<String>,
    pub tx_observations: Vec<TxObservation>,
    pub reserved_principal: Option<AssetAmount>,
    pub reserved_fee: Option<AssetAmount>,
    pub actual_fee: Option<AssetAmount>,
    pub held_positions: Vec<HeldPositionBinding>,
    pub chain_instance_gen: String,
    pub nonce_allocated: Option<u64>,
    pub rpc_caller_disconnected: bool,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl AttemptRecord {
    /// Strictly read-only projection onto the unified durable operation lifecycle.
    pub fn lifecycle_stage(&self) -> OperationLifecycleStage {
        let verified = self.tx_observations.iter().any(|o| o.receipt_verified);
        match self.stage.as_str() {
            "preview" | "dry_run" => OperationLifecycleStage::Prepared,
            "authorized" | "reserved" | "awaiting_signature" | "awaiting_hardware_signature" => {
                OperationLifecycleStage::Reserved
            }
            "dispatch_claimed" | "submitted" | "broadcast" | "awaiting_confirmation" => {
                OperationLifecycleStage::PossiblySent
            }
            "confirmed" if verified => OperationLifecycleStage::Verified,
            "confirmed" => OperationLifecycleStage::PossiblySent,
            "cancelled" | "canceled" | "declined" | "expired" | "reverted_with_fees"
            | "reverted" | "failed" => OperationLifecycleStage::Cancelled,
            _ => OperationLifecycleStage::NeedsReconciliation,
        }
    }
}

impl ProposalRecord {
    /// Strictly read-only projection onto the unified durable operation lifecycle.
    pub fn lifecycle_stage(
        &self,
        latest_attempt: Option<&AttemptRecord>,
    ) -> OperationLifecycleStage {
        if let Some(att) = latest_attempt {
            return att.lifecycle_stage();
        }
        match self.review_state.as_str() {
            "awaiting_review" => OperationLifecycleStage::Prepared,
            "authorized" => OperationLifecycleStage::Approved,
            "declined" | "grant_revoked" | "cancelled" | "expired" => {
                OperationLifecycleStage::Cancelled
            }
            other => OperationLifecycleStage::from_stage_str(other)
                .unwrap_or(OperationLifecycleStage::NeedsReconciliation),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyLookup {
    Fresh,
    ExactMatch {
        proposal_id: String,
        request_id: String,
    },
    Conflict {
        existing_proposal_id: String,
    },
}

pub struct AuthorizeAttemptCommit<'a> {
    pub proposal_id: &'a str,
    pub expected_revision: u64,
    pub expected_accounting_revision: u64,
    pub winner_id: &'a str,
    pub acks: &'a BTreeSet<String>,
    pub binding_json: &'a str,
    pub decision_signing_sha256: &'a str,
    pub attempt: &'a AttemptRecord,
    pub updated_positions: &'a [Position],
    pub updated_meta: &'a ServiceMeta,
}

pub struct HostLedger {
    conn: Connection,
}

const PROPOSAL_COLS: &str = "proposal_id, request_id, caller_id, revision, service_generation, \
    review_state, plan_json, plan_digest, prev_plan_json, challenge_nonce, decision_winner, \
    decision_choice, decision_ack_json, decision_binding_json, decision_signing_sha256, \
    grant_revoked, updated_at";
const ATTEMPT_COLS: &str = "attempt_id, proposal_id, revision, attempt_index, stage, \
    worker_session_gen, worker_opaque_ref, expected_tx_refs_json, tx_observations_json, \
    reserved_principal_json, reserved_fee_json, actual_fee_json, held_positions_json, \
    chain_instance_gen, nonce_allocated, rpc_caller_disconnected, last_error, created_at, \
    updated_at";
const PAID_OP_COLS: &str = "operation_id, rail, caller_id, task_id, service_generation, stage, \
    request_digest, approval_binding_json, approval_digest, policy_epoch, posture_hash, \
    spend_reservation_id, reserved_micro_usd, settled_micro_usd, refunded_micro_usd, \
    inference_succeeded, payment_tx_hash, payment_verified, refund_tx_hash, refund_verified, \
    last_error, created_at, updated_at";
const STARTUP_RECONCILED_GEN_KEY: &str = "startup_reconciled_gen_v1";
const UPSERT_META_SQL: &str = "INSERT INTO service_meta (key, value) VALUES (?1, ?2) \
    ON CONFLICT(key) DO UPDATE SET value = excluded.value";

fn get_meta_kv(conn: &Connection, key: &str) -> Result<Option<String>, LedgerError> {
    Ok(conn
        .query_row(
            "SELECT value FROM service_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?)
}

fn upsert_meta_kv(conn: &Connection, key: &str, value: &str) -> Result<(), LedgerError> {
    conn.execute(UPSERT_META_SQL, params![key, value])?;
    Ok(())
}

fn to_opt_json<T: Serialize>(v: &Option<T>) -> Result<Option<String>, LedgerError> {
    v.as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(Into::into)
}

fn from_opt_json<T: serde::de::DeserializeOwned>(
    raw: Option<String>,
) -> Result<Option<T>, LedgerError> {
    raw.as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(Into::into)
}

fn upsert_positions_and_bump_tx(
    tx: &rusqlite::Transaction<'_>,
    positions: &[Position],
) -> Result<(), LedgerError> {
    for pos in positions {
        upsert_position_tx(tx, pos)?;
    }
    if !positions.is_empty()
        && let Some(raw_meta) = get_meta_kv(tx, "meta_v1")?
    {
        let mut meta: ServiceMeta = serde_json::from_str(&raw_meta)?;
        meta.accounting_revision = meta.accounting_revision.saturating_add(1);
        upsert_meta_kv(tx, "meta_v1", &HostLedger::encode_meta_json(&meta)?)?;
    }
    Ok(())
}

impl HostLedger {
    fn immediate_tx(&mut self) -> Result<rusqlite::Transaction<'_>, LedgerError> {
        Ok(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    pub fn open(path: &Path) -> Result<Self, LedgerError> {
        if let Some(parent) = path.parent() {
            cloak_core::storage::make_owner_only_dir(parent)
                .map_err(|e| LedgerError::Corrupt(format!("ledger dir: {e}")))?;
        }
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let sidecars = [
            path.to_path_buf(),
            path.with_file_name(format!("{fname}-wal")),
            path.with_file_name(format!("{fname}-shm")),
        ];
        for p in &sidecars {
            cloak_core::storage::reject_symlink_path(p)
                .map_err(|e| LedgerError::Corrupt(format!("unsafe ledger path: {e}")))?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        for p in &sidecars {
            if std::fs::symlink_metadata(p).is_ok() {
                cloak_core::storage::set_owner_only_file_permissions(p).map_err(|e| {
                    LedgerError::Corrupt(format!("ledger permissions {}: {e}", p.display()))
                })?;
            }
        }
        let ledger = Self { conn };
        ledger.init_schema()?;
        Ok(ledger)
    }

    fn init_schema(&self) -> Result<(), LedgerError> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS service_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS idempotency_keys (
                caller_id TEXT NOT NULL, idempotency_key TEXT NOT NULL,
                canonical_input_sha256 TEXT NOT NULL, proposal_id TEXT NOT NULL,
                request_id TEXT NOT NULL, PRIMARY KEY (caller_id, idempotency_key)
            );
            CREATE TABLE IF NOT EXISTS proposals (
                proposal_id TEXT PRIMARY KEY, request_id TEXT NOT NULL, caller_id TEXT NOT NULL,
                revision INTEGER NOT NULL, service_generation INTEGER NOT NULL,
                review_state TEXT NOT NULL, plan_json TEXT NOT NULL, plan_digest TEXT NOT NULL,
                prev_plan_json TEXT, challenge_nonce TEXT NOT NULL, decision_winner TEXT,
                decision_choice TEXT, decision_ack_json TEXT NOT NULL, decision_binding_json TEXT,
                decision_signing_sha256 TEXT, grant_revoked INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS attempts (
                attempt_id TEXT PRIMARY KEY, proposal_id TEXT NOT NULL, revision INTEGER NOT NULL,
                attempt_index INTEGER NOT NULL, stage TEXT NOT NULL,
                worker_session_gen INTEGER NOT NULL, worker_opaque_ref TEXT,
                expected_tx_refs_json TEXT NOT NULL, tx_observations_json TEXT NOT NULL,
                reserved_principal_json TEXT, reserved_fee_json TEXT, actual_fee_json TEXT,
                held_positions_json TEXT, chain_instance_gen TEXT NOT NULL, nonce_allocated INTEGER,
                rpc_caller_disconnected INTEGER NOT NULL DEFAULT 0, last_error TEXT,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                FOREIGN KEY (proposal_id) REFERENCES proposals(proposal_id)
            );
            CREATE TABLE IF NOT EXISTS positions (
                account_id TEXT NOT NULL, asset_key TEXT NOT NULL, position_json TEXT NOT NULL,
                PRIMARY KEY (account_id, asset_key)
            );
            CREATE TABLE IF NOT EXISTS audit_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT, proposal_id TEXT NOT NULL,
                revision INTEGER NOT NULL, event_kind TEXT NOT NULL,
                opaque_message TEXT NOT NULL, created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS clear_sign_outcomes (
                attempt_id TEXT PRIMARY KEY, proposal_id TEXT NOT NULL,
                record_json TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS paid_operations (
                operation_id TEXT PRIMARY KEY, rail TEXT NOT NULL, caller_id TEXT NOT NULL,
                task_id TEXT, service_generation INTEGER NOT NULL, stage TEXT NOT NULL,
                request_digest TEXT NOT NULL, approval_binding_json TEXT, approval_digest TEXT,
                policy_epoch INTEGER NOT NULL, posture_hash TEXT NOT NULL,
                spend_reservation_id TEXT, reserved_micro_usd INTEGER NOT NULL,
                settled_micro_usd INTEGER, refunded_micro_usd INTEGER,
                inference_succeeded INTEGER NOT NULL DEFAULT 0, payment_tx_hash TEXT,
                payment_verified INTEGER NOT NULL DEFAULT 0, refund_tx_hash TEXT,
                refund_verified INTEGER NOT NULL DEFAULT 0, last_error TEXT,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );",
        )?;
        let has_held_col = {
            let mut stmt = self.conn.prepare("PRAGMA table_info(attempts)")?;
            let cols = stmt
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            cols.iter().any(|c| c == "held_positions_json")
        };
        if !has_held_col {
            self.conn.execute(
                "ALTER TABLE attempts ADD COLUMN held_positions_json TEXT",
                [],
            )?;
        }
        Ok(())
    }

    pub(crate) fn load_saved_meta(&self) -> Result<Option<ServiceMeta>, LedgerError> {
        let Some(s) = get_meta_kv(&self.conn, "meta_v1")? else {
            return Ok(None);
        };
        let mut meta: ServiceMeta = serde_json::from_str(&s)?;
        if meta.owned_clipboard_token.is_some() {
            meta.owned_clipboard_token = Some(OWNED_CLIPBOARD_MARKER.to_owned());
        }
        Ok(Some(meta))
    }

    pub fn load_meta(&self) -> Result<ServiceMeta, LedgerError> {
        Ok(self.load_saved_meta()?.unwrap_or_default())
    }

    fn encode_meta_json(meta: &ServiceMeta) -> Result<String, LedgerError> {
        let mut sanitized = meta.clone();
        sanitized.owned_clipboard_token = sanitized
            .owned_clipboard_token
            .is_some()
            .then(|| OWNED_CLIPBOARD_MARKER.to_owned());
        Ok(serde_json::to_string(&sanitized)?)
    }

    pub fn save_meta(&self, meta: &ServiceMeta) -> Result<(), LedgerError> {
        upsert_meta_kv(&self.conn, "meta_v1", &Self::encode_meta_json(meta)?)
    }

    pub fn load_preferences(&self) -> Result<Option<PreferencesDocument>, LedgerError> {
        from_opt_json(get_meta_kv(&self.conn, "preferences_v1")?)
    }

    pub fn upsert_clear_sign_outcome(
        &self,
        rec: &ClearSignActivityRecord,
    ) -> Result<(), LedgerError> {
        self.conn.execute(
            "INSERT INTO clear_sign_outcomes (attempt_id, proposal_id, record_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(attempt_id) DO UPDATE SET
               proposal_id = excluded.proposal_id,
               record_json = excluded.record_json,
               updated_at = excluded.updated_at",
            params![
                rec.attempt_id,
                rec.proposal_id,
                serde_json::to_string(rec)?,
                rec.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn list_clear_sign_outcomes(
        &self,
        limit: usize,
    ) -> Result<Vec<ClearSignActivityRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(
            "SELECT record_json FROM clear_sign_outcomes ORDER BY updated_at DESC LIMIT ?1",
        )?;
        stmt.query_map(params![limit.max(1) as i64], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect()
    }

    pub fn save_preferences(&self, doc: &PreferencesDocument) -> Result<(), LedgerError> {
        upsert_meta_kv(&self.conn, "preferences_v1", &serde_json::to_string(doc)?)
    }

    pub fn lookup_idempotency(
        &self,
        caller_id: &str,
        idempotency_key: &str,
        canonical_input_sha256: &str,
    ) -> Result<IdempotencyLookup, LedgerError> {
        let row: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT canonical_input_sha256, proposal_id, request_id
                 FROM idempotency_keys WHERE caller_id = ?1 AND idempotency_key = ?2",
                params![caller_id, idempotency_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(match row {
            None => IdempotencyLookup::Fresh,
            Some((sha, proposal_id, request_id)) if sha == canonical_input_sha256 => {
                IdempotencyLookup::ExactMatch {
                    proposal_id,
                    request_id,
                }
            }
            Some((_, existing_proposal_id, _)) => IdempotencyLookup::Conflict {
                existing_proposal_id,
            },
        })
    }

    /// Step 1 atomic host commit: claims idempotency key, stores frozen proposal, and logs redacted audit.
    pub fn commit_admit_proposal(
        &mut self,
        caller_id: &str,
        idempotency_key: &str,
        canonical_input_sha256: &str,
        rec: &ProposalRecord,
        audit_msg: &str,
    ) -> Result<RedactedEventSummary, LedgerError> {
        let tx = self.immediate_tx()?;
        tx.execute(
            "INSERT OR IGNORE INTO idempotency_keys
             (caller_id, idempotency_key, canonical_input_sha256, proposal_id, request_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                caller_id,
                idempotency_key,
                canonical_input_sha256,
                rec.proposal_id,
                rec.request_id
            ],
        )?;
        let (plan_json, prev_json, ack_json) = (
            serde_json::to_string(&rec.plan)?,
            to_opt_json(&rec.prev_plan)?,
            serde_json::to_string(&rec.decision_acks)?,
        );
        tx.execute(
            &format!(
                "INSERT OR REPLACE INTO proposals ({PROPOSAL_COLS}) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)"
            ),
            params![
                rec.proposal_id,
                rec.request_id,
                rec.caller_id,
                rec.revision as i64,
                rec.service_generation as i64,
                rec.review_state,
                plan_json,
                rec.plan_digest,
                prev_json,
                rec.challenge_nonce,
                rec.decision_winner,
                rec.decision_choice,
                ack_json,
                rec.decision_binding_json,
                rec.decision_signing_sha256,
                i64::from(rec.grant_revoked),
                rec.updated_at,
            ],
        )?;
        let ev = insert_audit(
            &tx,
            &rec.proposal_id,
            rec.revision,
            "proposal_admitted",
            audit_msg,
        )?;
        tx.commit()?;
        Ok(ev)
    }

    /// Replaces a proposal with a mutated revision, invalidating prior winner/acks atomically.
    pub fn commit_mutate_proposal(
        &mut self,
        proposal_id: &str,
        new_plan: &ReviewPlanV1,
        new_digest: &str,
        new_challenge: &str,
    ) -> Result<(ProposalRecord, RedactedEventSummary), LedgerError> {
        let prev = self
            .get_proposal(proposal_id)?
            .ok_or_else(|| LedgerError::Corrupt(format!("missing proposal {proposal_id}")))?;
        let updated = ProposalRecord {
            proposal_id: prev.proposal_id.clone(),
            request_id: prev.request_id.clone(),
            caller_id: prev.caller_id.clone(),
            revision: new_plan.revision,
            service_generation: new_plan.service_generation,
            review_state: "awaiting_review".into(),
            plan: new_plan.clone(),
            plan_digest: new_digest.to_owned(),
            prev_plan: Some(prev.plan),
            challenge_nonce: new_challenge.to_owned(),
            decision_winner: None,
            decision_choice: None,
            decision_acks: BTreeSet::new(),
            decision_binding_json: None,
            decision_signing_sha256: None,
            grant_revoked: prev.grant_revoked,
            updated_at: Utc::now().to_rfc3339(),
        };
        let tx = self.immediate_tx()?;
        let (plan_json, prev_json, ack_json) = (
            serde_json::to_string(&updated.plan)?,
            to_opt_json(&updated.prev_plan)?,
            serde_json::to_string(&updated.decision_acks)?,
        );
        tx.execute(
            "UPDATE proposals SET revision = ?2, service_generation = ?3, review_state = ?4,
                plan_json = ?5, plan_digest = ?6, prev_plan_json = ?7, challenge_nonce = ?8,
                decision_winner = NULL, decision_choice = NULL, decision_ack_json = ?9,
                decision_binding_json = NULL, decision_signing_sha256 = NULL, updated_at = ?10
             WHERE proposal_id = ?1",
            params![
                updated.proposal_id,
                updated.revision as i64,
                updated.service_generation as i64,
                updated.review_state,
                plan_json,
                updated.plan_digest,
                prev_json,
                updated.challenge_nonce,
                ack_json,
                updated.updated_at,
            ],
        )?;
        let msg = format!(
            "Proposal {} updated to rev {}; prior review invalidated.",
            updated.proposal_id, updated.revision
        );
        let ev = insert_audit(
            &tx,
            &updated.proposal_id,
            updated.revision,
            "proposal_mutated",
            &msg,
        )?;
        tx.commit()?;
        Ok((updated, ev))
    }

    /// Step 2 single-winner compare-and-set for owner Decline.
    pub fn commit_decline_cas(
        &mut self,
        proposal_id: &str,
        expected_revision: u64,
        winner_id: &str,
    ) -> Result<Option<RedactedEventSummary>, LedgerError> {
        let tx = self.immediate_tx()?;
        let changed = tx.execute(
            "UPDATE proposals SET review_state = 'declined', decision_winner = ?3,
                decision_choice = 'decline', updated_at = ?4
             WHERE proposal_id = ?1 AND revision = ?2 AND review_state = 'awaiting_review'
               AND decision_winner IS NULL AND grant_revoked = 0",
            params![
                proposal_id,
                expected_revision as i64,
                winner_id,
                Utc::now().to_rfc3339()
            ],
        )?;
        if changed == 0 {
            tx.rollback()?;
            return Ok(None);
        }
        let ev = insert_audit(
            &tx,
            proposal_id,
            expected_revision,
            "owner_declined",
            &format!("Owner declined {proposal_id} rev {expected_revision}."),
        )?;
        tx.commit()?;
        Ok(Some(ev))
    }

    /// Steps 2 + 3 single atomic host commit: CAS-wins owner Confirm, consumes decision,
    /// reserves principal + max-fee holds on live positions, bumps `accounting_revision`,
    /// allocates nonce, and records the unique `attempt` row + redacted audit event.
    pub fn commit_authorize_attempt_cas(
        &mut self,
        commit: &AuthorizeAttemptCommit<'_>,
    ) -> Result<(AuthorizeCommitOutcome, Option<RedactedEventSummary>), LedgerError> {
        let tx = self.immediate_tx()?;
        let live_rev = match get_meta_kv(&tx, "meta_v1")? {
            Some(raw) => serde_json::from_str::<ServiceMeta>(&raw)?.accounting_revision,
            None => 0,
        };
        if live_rev != commit.expected_accounting_revision {
            tx.rollback()?;
            return Ok((AuthorizeCommitOutcome::AccountingConflict, None));
        }
        let changed = tx.execute(
            "UPDATE proposals SET review_state = 'authorized', decision_winner = ?3,
                decision_choice = 'confirm', decision_ack_json = ?4, decision_binding_json = ?5,
                decision_signing_sha256 = ?6, updated_at = ?7
             WHERE proposal_id = ?1 AND revision = ?2 AND review_state = 'awaiting_review'
               AND decision_winner IS NULL AND grant_revoked = 0",
            params![
                commit.proposal_id,
                commit.expected_revision as i64,
                commit.winner_id,
                serde_json::to_string(commit.acks)?,
                commit.binding_json,
                commit.decision_signing_sha256,
                Utc::now().to_rfc3339(),
            ],
        )?;
        if changed == 0 {
            tx.rollback()?;
            return Ok((AuthorizeCommitOutcome::DecisionAlreadyRecorded, None));
        }
        insert_attempt_tx(&tx, commit.attempt)?;
        for pos in commit.updated_positions {
            upsert_position_tx(&tx, pos)?;
        }
        upsert_meta_kv(
            &tx,
            "meta_v1",
            &Self::encode_meta_json(commit.updated_meta)?,
        )?;
        let ev = insert_audit(
            &tx,
            commit.proposal_id,
            commit.expected_revision,
            "attempt_authorized",
            &format!(
                "Attempt {} authorized for {} rev {}.",
                commit.attempt.attempt_id, commit.proposal_id, commit.expected_revision
            ),
        )?;
        tx.commit()?;
        Ok((AuthorizeCommitOutcome::Committed, Some(ev)))
    }

    pub fn upsert_attempt_and_positions(
        &mut self,
        attempt: &AttemptRecord,
        positions: &[Position],
        proposal_review_state: Option<&str>,
        event_kind: &str,
        audit_msg: &str,
    ) -> Result<RedactedEventSummary, LedgerError> {
        let tx = self.immediate_tx()?;
        insert_attempt_tx(&tx, attempt)?;
        upsert_positions_and_bump_tx(&tx, positions)?;
        if let Some(state) = proposal_review_state {
            tx.execute(
                "UPDATE proposals SET review_state = ?2, updated_at = ?3 WHERE proposal_id = ?1",
                params![attempt.proposal_id, state, Utc::now().to_rfc3339()],
            )?;
        }
        let ev = insert_audit(
            &tx,
            &attempt.proposal_id,
            attempt.revision,
            event_kind,
            audit_msg,
        )?;
        tx.commit()?;
        Ok(ev)
    }

    pub fn mark_grant_revoked(&mut self, grant_id: &str) -> Result<Vec<String>, LedgerError> {
        let proposals = self.list_proposals()?;
        let mut affected = Vec::new();
        let tx = self.immediate_tx()?;
        for p in proposals
            .into_iter()
            .filter(|p| p.plan.caller.grant_id == grant_id)
        {
            let new_state = if p.review_state == "awaiting_review" {
                "grant_revoked"
            } else {
                p.review_state.as_str()
            };
            tx.execute(
                "UPDATE proposals SET grant_revoked = 1, review_state = ?2, updated_at = ?3
                 WHERE proposal_id = ?1",
                params![p.proposal_id, new_state, Utc::now().to_rfc3339()],
            )?;
            insert_audit(
                &tx,
                &p.proposal_id,
                p.revision,
                "grant_revoked",
                &format!("Grant {grant_id} revoked for {}.", p.proposal_id),
            )?;
            affected.push(p.proposal_id);
        }
        tx.commit()?;
        Ok(affected)
    }

    pub fn record_audit(
        &mut self,
        proposal_id: &str,
        revision: u64,
        event_kind: &str,
        opaque_message: &str,
    ) -> Result<RedactedEventSummary, LedgerError> {
        let tx = self.immediate_tx()?;
        let ev = insert_audit(&tx, proposal_id, revision, event_kind, opaque_message)?;
        tx.commit()?;
        Ok(ev)
    }

    pub fn get_proposal(&self, proposal_id: &str) -> Result<Option<ProposalRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PROPOSAL_COLS} FROM proposals WHERE proposal_id = ?1"
        ))?;
        stmt.query_row(params![proposal_id], decode_proposal_row)
            .optional()?
            .transpose()
    }

    pub fn list_proposals(&self) -> Result<Vec<ProposalRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PROPOSAL_COLS} FROM proposals ORDER BY proposal_id ASC"
        ))?;
        stmt.query_map([], decode_proposal_row)?
            .map(|r| r?)
            .collect()
    }

    pub fn get_attempt(&self, attempt_id: &str) -> Result<Option<AttemptRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ATTEMPT_COLS} FROM attempts WHERE attempt_id = ?1"
        ))?;
        stmt.query_row(params![attempt_id], decode_attempt_row)
            .optional()?
            .transpose()
    }

    pub fn list_attempts(&self) -> Result<Vec<AttemptRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ATTEMPT_COLS} FROM attempts ORDER BY attempt_index ASC, created_at ASC"
        ))?;
        stmt.query_map([], decode_attempt_row)?
            .map(|r| r?)
            .collect()
    }

    pub fn latest_attempt_for_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<Option<AttemptRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ATTEMPT_COLS} FROM attempts WHERE proposal_id = ?1 ORDER BY attempt_index DESC LIMIT 1"
        ))?;
        stmt.query_row(params![proposal_id], decode_attempt_row)
            .optional()?
            .transpose()
    }

    pub fn next_nonce_for_account(
        &self,
        account_id: &str,
        caip2: &str,
        initial_seed: u64,
    ) -> Result<u64, LedgerError> {
        let max_nonce: Option<i64> = self.conn.query_row(
            "SELECT MAX(a.nonce_allocated)
             FROM attempts a
             JOIN proposals p ON p.proposal_id = a.proposal_id
             WHERE COALESCE(NULLIF(TRIM(json_extract(p.plan_json, '$.semantics.feePayerAccount')), ''),
                            NULLIF(TRIM(json_extract(p.plan_json, '$.submittingAccount')), ''),
                            json_extract(p.plan_json, '$.accountId')) = ?1
               AND json_extract(p.plan_json, '$.chainContext.caip2') = ?2",
            params![account_id, caip2],
            |r| r.get(0),
        )?;
        Ok(max_nonce.map_or(initial_seed, |n| (n as u64).saturating_add(1)))
    }

    pub fn list_positions(&self) -> Result<Vec<Position>, LedgerError> {
        let mut stmt = self
            .conn
            .prepare("SELECT position_json FROM positions ORDER BY account_id, asset_key")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect()
    }

    pub fn save_positions(&mut self, positions: &[Position]) -> Result<(), LedgerError> {
        let tx = self.immediate_tx()?;
        upsert_positions_and_bump_tx(&tx, positions)?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_audit_events(&self) -> Result<Vec<RedactedEventSummary>, LedgerError> {
        self.map_audit_events(|event, _| event)
    }

    pub(crate) fn map_audit_events<T>(
        &self,
        map: impl Fn(RedactedEventSummary, &str) -> T,
    ) -> Result<Vec<T>, LedgerError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, proposal_id, revision, event_kind, opaque_message, created_at FROM audit_events ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let event = project_for_audit(
                r.get::<_, i64>(0)? as u64,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? as u64,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            );
            Ok(map(event, r.get_ref(5)?.as_str()?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn last_audit_seq(&self) -> Result<u64, LedgerError> {
        let max_seq: Option<i64> =
            self.conn
                .query_row("SELECT MAX(seq) FROM audit_events", [], |r| r.get(0))?;
        Ok(max_seq.unwrap_or(0) as u64)
    }

    /// Atomically persists a paid operation in `Reserved` stage (exact request digest,
    /// `ApprovalBindingV3`, policy epoch, posture hash, and spending reservation ID)
    /// BEFORE any signing or external dispatch.
    pub fn commit_operation_reserved(
        &mut self,
        rec: &DurableOperationRecord,
    ) -> Result<RedactedEventSummary, LedgerError> {
        if rec.stage != OperationLifecycleStage::Reserved {
            return Err(LedgerError::Corrupt(format!(
                "commit_operation_reserved requires Reserved stage, got {:?}",
                rec.stage
            )));
        }
        if rec.operation_id.trim().is_empty() || rec.request_digest.trim().is_empty() {
            return Err(LedgerError::Corrupt(
                "paid operation requires non-empty operation_id and request_digest".into(),
            ));
        }
        let tx = self.immediate_tx()?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT stage FROM paid_operations WHERE operation_id = ?1",
                params![rec.operation_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing_stage) = exists {
            tx.rollback()?;
            return Err(LedgerError::Corrupt(format!(
                "paid operation {} already exists in stage {existing_stage}",
                rec.operation_id
            )));
        }
        insert_paid_operation_tx(&tx, rec)?;
        let ev = insert_audit(
            &tx,
            &rec.operation_id,
            rec.policy_epoch,
            "paid_operation_reserved",
            &format!(
                "Reserved {} operation {} (max {} micro-USD).",
                rec.rail, rec.operation_id, rec.reserved_micro_usd
            ),
        )?;
        tx.commit()?;
        Ok(ev)
    }

    /// Atomically compare-and-sets a paid operation's lifecycle stage and metadata.
    /// Rejects illegal state transitions and never silently discards persistence errors.
    pub fn transition_operation_stage(
        &mut self,
        operation_id: &str,
        expected_stages: &[OperationLifecycleStage],
        next_stage: OperationLifecycleStage,
        patch: DurableOperationPatch,
        event_kind: &str,
        audit_msg: &str,
    ) -> Result<DurableOperationRecord, LedgerError> {
        let tx = self.immediate_tx()?;
        let current = tx
            .query_row(
                &format!("SELECT {PAID_OP_COLS} FROM paid_operations WHERE operation_id = ?1"),
                params![operation_id],
                decode_paid_operation_row,
            )
            .optional()?
            .transpose()?
            .ok_or_else(|| {
                LedgerError::Corrupt(format!("missing paid operation {operation_id}"))
            })?;
        if !expected_stages.contains(&current.stage) {
            tx.rollback()?;
            return Err(LedgerError::Corrupt(format!(
                "invalid lifecycle transition for {operation_id}: {:?} -> {:?}",
                current.stage, next_stage
            )));
        }
        if next_stage == OperationLifecycleStage::Verified
            && !patch.payment_verified.unwrap_or(current.payment_verified)
        {
            tx.rollback()?;
            return Err(LedgerError::Corrupt(format!(
                "cannot mark paid operation {operation_id} Verified without verified debit proof"
            )));
        }
        let mut updated = current;
        updated.stage = next_stage;
        if let Some(v) = patch.settled_micro_usd {
            updated.settled_micro_usd = Some(v);
        }
        if let Some(v) = patch.refunded_micro_usd {
            updated.refunded_micro_usd = Some(v);
        }
        if let Some(v) = patch.inference_succeeded {
            updated.inference_succeeded = v;
        }
        if let Some(v) = patch.payment_tx_hash {
            updated.payment_tx_hash = Some(v);
        }
        if let Some(v) = patch.payment_verified {
            updated.payment_verified = v;
        }
        if let Some(v) = patch.refund_tx_hash {
            updated.refund_tx_hash = Some(v);
        }
        if let Some(v) = patch.refund_verified {
            updated.refund_verified = v;
        }
        if let Some(err_opt) = patch.last_error {
            updated.last_error = err_opt;
        }
        updated.updated_at = Utc::now().to_rfc3339();
        insert_paid_operation_tx(&tx, &updated)?;
        insert_audit(
            &tx,
            &updated.operation_id,
            updated.policy_epoch,
            event_kind,
            audit_msg,
        )?;
        tx.commit()?;
        Ok(updated)
    }

    /// Strictly side-effect-free lookup of a durable paid operation.
    pub fn get_operation(
        &self,
        operation_id: &str,
    ) -> Result<Option<DurableOperationRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PAID_OP_COLS} FROM paid_operations WHERE operation_id = ?1"
        ))?;
        stmt.query_row(params![operation_id], decode_paid_operation_row)
            .optional()?
            .transpose()
    }

    /// Strictly side-effect-free listing of all durable paid operations.
    pub fn list_operations(&self) -> Result<Vec<DurableOperationRecord>, LedgerError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PAID_OP_COLS} FROM paid_operations ORDER BY created_at DESC"
        ))?;
        stmt.query_map([], decode_paid_operation_row)?
            .map(|r| r?)
            .collect()
    }

    /// Strictly side-effect-free check for any unresolved operation blocking automatic retry.
    pub fn has_blocking_operation(&self, rail: &str, caller_id: &str) -> Result<bool, LedgerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(1) FROM paid_operations
             WHERE rail = ?1 AND caller_id = ?2
               AND stage IN ('reserved', 'possiblySent', 'needsReconciliation')",
            params![rail, caller_id],
            |r| r.get(0),
        )?;
        Ok(count > 0)
    }

    /// Strictly side-effect-free check indicating whether explicit startup reconciliation has
    /// run for the current `service_generation`.
    pub fn needs_startup_reconciliation(&self) -> Result<bool, LedgerError> {
        let live_gen = self.load_meta()?.service_generation;
        let recorded = get_meta_kv(&self.conn, STARTUP_RECONCILED_GEN_KEY)?
            .and_then(|s| s.parse::<u64>().ok());
        Ok(recorded != Some(live_gen))
    }

    /// Explicit startup-only crash reconciliation (NEVER invoked by `open`, `get_*`, or
    /// `list_*`). Moves interrupted operations from earlier `service_generation`s out of
    /// `Reserved` / `PossiblySent` into `NeedsReconciliation`, preserving holds and blocking
    /// duplicate retries.
    pub fn reconcile_startup_operations(&mut self) -> Result<Vec<String>, LedgerError> {
        let live_gen = self.load_meta()?.service_generation;
        let tx = self.immediate_tx()?;
        let recorded =
            get_meta_kv(&tx, STARTUP_RECONCILED_GEN_KEY)?.and_then(|s| s.parse::<u64>().ok());
        if recorded == Some(live_gen) {
            tx.rollback()?;
            return Ok(Vec::new());
        }
        let stale: Vec<(String, u64)> = {
            let mut stmt = tx.prepare(
                "SELECT operation_id, policy_epoch FROM paid_operations
                 WHERE service_generation < ?1
                   AND stage IN ('reserved', 'possiblySent')",
            )?;
            stmt.query_map(params![live_gen as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let now = Utc::now().to_rfc3339();
        let mut reconciled = Vec::with_capacity(stale.len());
        for (op_id, policy_epoch) in stale {
            tx.execute(
                "UPDATE paid_operations
                 SET stage = 'needsReconciliation',
                     last_error = COALESCE(last_error, 'Interrupted across restart; verify before retrying.'),
                     updated_at = ?2
                 WHERE operation_id = ?1",
                params![op_id, now],
            )?;
            insert_audit(
                &tx,
                &op_id,
                policy_epoch,
                "paid_operation_needs_reconciliation",
                &format!(
                    "Startup reconciliation marked interrupted operation {op_id} as NeedsReconciliation."
                ),
            )?;
            reconciled.push(op_id);
        }
        upsert_meta_kv(&tx, STARTUP_RECONCILED_GEN_KEY, &live_gen.to_string())?;
        tx.commit()?;
        Ok(reconciled)
    }
}

fn insert_audit(
    tx: &rusqlite::Transaction<'_>,
    proposal_id: &str,
    revision: u64,
    event_kind: &str,
    opaque_message: &str,
) -> Result<RedactedEventSummary, LedgerError> {
    tx.execute(
        "INSERT INTO audit_events (proposal_id, revision, event_kind, opaque_message, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            proposal_id,
            revision as i64,
            event_kind,
            opaque_message,
            Utc::now().to_rfc3339()
        ],
    )?;
    let seq = tx.last_insert_rowid() as u64;
    Ok(project_for_audit(
        seq,
        proposal_id,
        revision,
        event_kind,
        opaque_message,
    ))
}

fn insert_attempt_tx(tx: &rusqlite::Transaction<'_>, a: &AttemptRecord) -> Result<(), LedgerError> {
    tx.execute(
        &format!(
            "INSERT OR REPLACE INTO attempts ({ATTEMPT_COLS}) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)"
        ),
        params![
            a.attempt_id,
            a.proposal_id,
            a.revision as i64,
            a.attempt_index as i64,
            a.stage,
            a.worker_session_gen as i64,
            a.worker_opaque_ref,
            serde_json::to_string(&a.expected_tx_refs)?,
            serde_json::to_string(&a.tx_observations)?,
            to_opt_json(&a.reserved_principal)?,
            to_opt_json(&a.reserved_fee)?,
            to_opt_json(&a.actual_fee)?,
            serde_json::to_string(&a.held_positions)?,
            a.chain_instance_gen,
            a.nonce_allocated.map(|n| n as i64),
            i64::from(a.rpc_caller_disconnected),
            a.last_error,
            a.created_at,
            a.updated_at,
        ],
    )?;
    Ok(())
}

fn upsert_position_tx(tx: &rusqlite::Transaction<'_>, pos: &Position) -> Result<(), LedgerError> {
    let asset_key = format!("{}:{}", pos.observed.chain_ref, pos.observed.asset_id);
    tx.execute(
        "INSERT INTO positions (account_id, asset_key, position_json) VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id, asset_key) DO UPDATE SET position_json = excluded.position_json",
        params![pos.account_id, asset_key, serde_json::to_string(pos)?],
    )?;
    Ok(())
}

fn decode_proposal_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<ProposalRecord, LedgerError>> {
    let (proposal_id, request_id, caller_id) = (row.get(0)?, row.get(1)?, row.get(2)?);
    let (revision, service_generation): (i64, i64) = (row.get(3)?, row.get(4)?);
    let (review_state, plan_json, plan_digest): (String, String, String) =
        (row.get(5)?, row.get(6)?, row.get(7)?);
    let (prev_plan_json, challenge_nonce) = (row.get(8)?, row.get(9)?);
    let (decision_winner, decision_choice, ack_json): (_, _, String) =
        (row.get(10)?, row.get(11)?, row.get(12)?);
    let (decision_binding_json, decision_signing_sha256) = (row.get(13)?, row.get(14)?);
    let (grant_revoked, updated_at): (i64, String) = (row.get(15)?, row.get(16)?);
    Ok((|| -> Result<ProposalRecord, LedgerError> {
        Ok(ProposalRecord {
            proposal_id,
            request_id,
            caller_id,
            revision: revision as u64,
            service_generation: service_generation as u64,
            review_state,
            plan: serde_json::from_str(&plan_json)?,
            plan_digest,
            prev_plan: from_opt_json(prev_plan_json)?,
            challenge_nonce,
            decision_winner,
            decision_choice,
            decision_acks: serde_json::from_str(&ack_json)?,
            decision_binding_json,
            decision_signing_sha256,
            grant_revoked: grant_revoked != 0,
            updated_at,
        })
    })())
}

fn decode_attempt_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<AttemptRecord, LedgerError>> {
    let (attempt_id, proposal_id) = (row.get(0)?, row.get(1)?);
    let (revision, attempt_index): (i64, i64) = (row.get(2)?, row.get(3)?);
    let (stage, worker_session_gen, worker_opaque_ref): (_, i64, _) =
        (row.get(4)?, row.get(5)?, row.get(6)?);
    let (expected_json, obs_json): (String, String) = (row.get(7)?, row.get(8)?);
    let (rp_json, rf_json, af_json, held_json): (_, _, _, Option<String>) =
        (row.get(9)?, row.get(10)?, row.get(11)?, row.get(12)?);
    let (chain_instance_gen, nonce_allocated, rpc_disc): (_, Option<i64>, i64) =
        (row.get(13)?, row.get(14)?, row.get(15)?);
    let (last_error, created_at, updated_at) = (row.get(16)?, row.get(17)?, row.get(18)?);
    Ok((|| -> Result<AttemptRecord, LedgerError> {
        let held_positions = match held_json.as_deref() {
            Some(raw) if !raw.is_empty() => serde_json::from_str(raw)?,
            _ => Vec::new(),
        };
        Ok(AttemptRecord {
            attempt_id,
            proposal_id,
            revision: revision as u64,
            attempt_index: attempt_index as u64,
            stage,
            worker_session_gen: worker_session_gen as u64,
            worker_opaque_ref,
            expected_tx_refs: serde_json::from_str(&expected_json)?,
            tx_observations: serde_json::from_str(&obs_json)?,
            reserved_principal: from_opt_json(rp_json)?,
            reserved_fee: from_opt_json(rf_json)?,
            actual_fee: from_opt_json(af_json)?,
            held_positions,
            chain_instance_gen,
            nonce_allocated: nonce_allocated.map(|n| n as u64),
            rpc_caller_disconnected: rpc_disc != 0,
            last_error,
            created_at,
            updated_at,
        })
    })())
}

fn insert_paid_operation_tx(
    tx: &rusqlite::Transaction<'_>,
    r: &DurableOperationRecord,
) -> Result<(), LedgerError> {
    tx.execute(
        &format!(
            "INSERT OR REPLACE INTO paid_operations ({PAID_OP_COLS}) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)"
        ),
        params![
            r.operation_id,
            r.rail,
            r.caller_id,
            r.task_id,
            r.service_generation as i64,
            r.stage.as_str(),
            r.request_digest,
            r.approval_binding_json,
            r.approval_digest,
            r.policy_epoch as i64,
            r.posture_hash,
            r.spend_reservation_id,
            r.reserved_micro_usd as i64,
            r.settled_micro_usd.map(|v| v as i64),
            r.refunded_micro_usd.map(|v| v as i64),
            i64::from(r.inference_succeeded),
            r.payment_tx_hash,
            i64::from(r.payment_verified),
            r.refund_tx_hash,
            i64::from(r.refund_verified),
            r.last_error,
            r.created_at,
            r.updated_at,
        ],
    )?;
    Ok(())
}

fn decode_paid_operation_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<DurableOperationRecord, LedgerError>> {
    let (operation_id, rail, caller_id, task_id) =
        (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
    let (service_generation, stage_str): (i64, String) = (row.get(4)?, row.get(5)?);
    let (request_digest, approval_binding_json, approval_digest) =
        (row.get(6)?, row.get(7)?, row.get(8)?);
    let (policy_epoch, posture_hash, spend_reservation_id): (i64, String, Option<String>) =
        (row.get(9)?, row.get(10)?, row.get(11)?);
    let (reserved_micro_usd, settled_micro_usd, refunded_micro_usd): (
        i64,
        Option<i64>,
        Option<i64>,
    ) = (row.get(12)?, row.get(13)?, row.get(14)?);
    let (inf_ok, payment_tx_hash, pay_ver, refund_tx_hash, ref_ver): (
        i64,
        Option<String>,
        i64,
        Option<String>,
        i64,
    ) = (
        row.get(15)?,
        row.get(16)?,
        row.get(17)?,
        row.get(18)?,
        row.get(19)?,
    );
    let (last_error, created_at, updated_at) = (row.get(20)?, row.get(21)?, row.get(22)?);
    Ok((|| -> Result<DurableOperationRecord, LedgerError> {
        let stage = OperationLifecycleStage::from_stage_str(&stage_str)
            .ok_or_else(|| LedgerError::Corrupt(format!("invalid operation stage {stage_str}")))?;
        Ok(DurableOperationRecord {
            operation_id,
            rail,
            caller_id,
            task_id,
            service_generation: service_generation as u64,
            stage,
            request_digest,
            approval_binding_json,
            approval_digest,
            policy_epoch: policy_epoch as u64,
            posture_hash,
            spend_reservation_id,
            reserved_micro_usd: reserved_micro_usd as u64,
            settled_micro_usd: settled_micro_usd.map(|v| v as u64),
            refunded_micro_usd: refunded_micro_usd.map(|v| v as u64),
            inference_succeeded: inf_ok != 0,
            payment_tx_hash,
            payment_verified: pay_ver != 0,
            refund_tx_hash,
            refund_verified: ref_ver != 0,
            last_error,
            created_at,
            updated_at,
        })
    })())
}
