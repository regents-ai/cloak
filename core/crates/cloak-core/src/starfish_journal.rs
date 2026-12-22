//! Durable owner-only (`0600`) STARFISH V2 note recovery vault, live yield/exodus advisory,
//! and pre-broadcast `ApprovalBindingV3` operation journal with live `PolicyEpochStore`
//! posture revalidation and interruption recovery.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_home::{PolicyEpochStore, PolicySnapshot};
use crate::approval_contract::{
    ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use crate::integration_kit::{
    ApprovalBindingDraft, JsonParams, TypedStore, is_tx_hash_hex, mint_pending_approval_binding,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::spend_guard::OperationLifecycleStage;
use crate::starfish::{StarfishArchiveReport, has_forbidden_control_or_bidi, verify_archive};
use crate::starfish_live::{StarfishLiveSnapshot, eip55_checksum, parse_address_strict};

pub const STARFISH_JOURNAL_SCHEMA_VERSION: u32 = 1;
pub const STARFISH_MAX_NOTES: usize = 200;
pub const STARFISH_MAX_OPERATIONS: usize = 120;
const APPROVAL_TTL_MINUTES: i64 = 15;
const ALLOWED_ASSETS: &[&str] = &["ETH", "TAC", "DAI", "wstETH"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarfishJournalError {
    pub code: &'static str,
    pub message: String,
}

impl StarfishJournalError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self { Self { code, message: message.into() } }
}
impl std::fmt::Display for StarfishJournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.message) }
}
impl std::error::Error for StarfishJournalError {}

fn err(code: &'static str, msg: impl Into<String>) -> StarfishJournalError { StarfishJournalError::new(code, msg) }
fn io_err(e: impl std::fmt::Display) -> StarfishJournalError { err("starfish_journal_io", e.to_string()) }
fn ensure(cond: bool, code: &'static str, msg: impl Into<String>) -> Result<(), StarfishJournalError> {
    if cond { Ok(()) } else { Err(err(code, msg)) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StarfishOpKind {
    StarfishDeposit,
    StarfishPrivateSend,
    StarfishExit,
    StarfishSuccessorMigration,
    Erc8810BackupRegister,
    ProverLocalLaunch,
    ProverPoolMiningLaunch,
}

impl StarfishOpKind {
    pub const fn op_key(self) -> &'static str {
        match self {
            Self::StarfishDeposit => "tacit.starfish.deposit",
            Self::StarfishPrivateSend => "tacit.starfish.private_send",
            Self::StarfishExit => "tacit.starfish.exit",
            Self::StarfishSuccessorMigration => "tacit.starfish.successor_migration",
            Self::Erc8810BackupRegister => "tacit.erc8810.backup_register",
            Self::ProverLocalLaunch => "tacit.prover.local_launch",
            Self::ProverPoolMiningLaunch => "tacit.prover.pool_mining_launch",
        }
    }
    pub const fn stage(self) -> ApprovalStage {
        match self {
            Self::StarfishDeposit | Self::StarfishPrivateSend | Self::StarfishExit | Self::StarfishSuccessorMigration => {
                ApprovalStage::ClaimOrFund
            }
            Self::Erc8810BackupRegister => ApprovalStage::FinalPublish,
            Self::ProverLocalLaunch | Self::ProverPoolMiningLaunch => ApprovalStage::Execute,
        }
    }
    pub const fn requires_clearnet(self) -> bool { matches!(self, Self::ProverPoolMiningLaunch) }
    pub const fn requires_binary_sha256(self) -> bool { matches!(self, Self::ProverLocalLaunch | Self::ProverPoolMiningLaunch) }
    pub const fn requires_positive_amount(self) -> bool {
        matches!(self, Self::StarfishDeposit | Self::StarfishPrivateSend | Self::StarfishExit | Self::StarfishSuccessorMigration)
    }
    pub const fn requires_evm_destination(self) -> bool {
        matches!(
            self,
            Self::StarfishExit
                | Self::StarfishSuccessorMigration
                | Self::Erc8810BackupRegister
                | Self::ProverPoolMiningLaunch
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StarfishOpPhase {
    Staged,
    AwaitingExecution,
    Submitted,
    Executed,
    Confirmed,
    Cancelled,
    Failed,
    StalePosture,
}

impl StarfishOpPhase {
    pub const fn lifecycle_stage(self) -> OperationLifecycleStage {
        match self {
            Self::Staged => OperationLifecycleStage::Approved,
            Self::AwaitingExecution => OperationLifecycleStage::Reserved,
            Self::Submitted | Self::Executed => OperationLifecycleStage::PossiblySent,
            Self::Confirmed => OperationLifecycleStage::Verified,
            Self::Cancelled | Self::Failed | Self::StalePosture => {
                OperationLifecycleStage::Cancelled
            }
        }
    }

    pub const fn is_in_flight(self) -> bool { matches!(self, Self::Staged | Self::AwaitingExecution | Self::Submitted) }
    pub const fn can_resolve_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::Staged, Self::Cancelled)
                | (Self::AwaitingExecution, Self::Submitted | Self::Confirmed | Self::Failed | Self::Cancelled)
                | (Self::Submitted, Self::Confirmed | Self::Failed)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarfishRecoveredNote {
    pub bookmark: String,
    pub item: String,
    pub block: usize,
    pub position: usize,
    pub destination: String,
    pub example: bool,
    pub chain_id: u64,
    pub totals: BTreeMap<String, String>,
    pub discovered_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarfishNoteValuation {
    pub asset: String,
    pub shares_units: String,
    pub live_share_price_formatted: String,
    pub live_yield_formatted: String,
    pub estimated_asset_formatted: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarfishRecoveryAdvisory {
    pub severity: String,
    pub headline: String,
    pub next_step: String,
    pub ready_for_exodus: bool,
    pub successor_migration_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor_address: Option<String>,
    pub pool_frozen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropping_verifier: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarfishOpRecord {
    pub op_id: String,
    pub kind: StarfishOpKind,
    pub phase: StarfishOpPhase,
    pub asset: String,
    pub amount_human: String,
    pub destination: String,
    pub memo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    pub approval_binding: ApprovalBindingV3,
    pub approval_binding_digest: String,
    #[serde(default)]
    pub needs_reconcile_on_reopen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl StarfishOpRecord {
    pub const fn lifecycle_stage(&self) -> OperationLifecycleStage {
        let stage = self.phase.lifecycle_stage();
        if self.needs_reconcile_on_reopen && !stage.is_terminal() {
            OperationLifecycleStage::NeedsReconciliation
        } else {
            stage
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarfishJournal {
    pub schema_version: u32,
    #[serde(default)]
    pub notes: Vec<StarfishRecoveredNote>,
    #[serde(default)]
    pub operations: Vec<StarfishOpRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_live_snapshot: Option<StarfishLiveSnapshot>,
}

impl Default for StarfishJournal {
    fn default() -> Self {
        Self { schema_version: STARFISH_JOURNAL_SCHEMA_VERSION, notes: Vec::new(), operations: Vec::new(), last_live_snapshot: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarfishJournalView {
    pub journal: StarfishJournal,
    pub valuations_by_bookmark: BTreeMap<String, Vec<StarfishNoteValuation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_advisory: Option<StarfishRecoveryAdvisory>,
    pub needs_reconcile_count: usize,
    pub active_op_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_policy_epoch: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageStarfishOpRequest {
    pub kind: StarfishOpKind,
    #[serde(default = "default_eth_asset")]
    pub asset: String,
    #[serde(default)]
    pub amount_human: String,
    #[serde(default)]
    pub destination: String,
    #[serde(default)]
    pub memo: String,
    pub security_profile: SecurityProfile,
    #[serde(default)]
    pub offline_session_enforced: bool,
    #[serde(default)]
    pub approving_principal_id: Option<Uuid>,
    #[serde(default)]
    pub approving_device_id: Option<String>,
    #[serde(default)]
    pub max_cost_micro_usd: u64,
    #[serde(default)]
    pub binary_sha256: Option<String>,
}

fn default_eth_asset() -> String { "ETH".into() }
pub fn default_starfish_journal_path(data_dir: &Path) -> PathBuf { data_dir.join("tacit").join("starfish-journal.json") }
fn journal_store(data_dir: &Path) -> TypedStore<StarfishJournal> { TypedStore::new(default_starfish_journal_path(data_dir)) }

fn mutate_store<R>(
    data_dir: &Path,
    f: impl FnOnce(&mut StarfishJournal) -> Result<(bool, R), StarfishJournalError>,
) -> Result<(StarfishJournal, R), StarfishJournalError> {
    journal_store(data_dir).mutate_typed(f, |e| err("starfish_journal_symlink", e.to_string()), io_err)
}

fn live_epoch(data_dir: &Path, now: DateTime<Utc>) -> Option<u64> {
    PolicyEpochStore::open(data_dir).current(now).ok().flatten().map(|s| s.policy_epoch)
}

/// Strictly side-effect free read of the STARFISH journal (never creates dirs or writes disk).
pub fn load_starfish_journal_read_only(data_dir: &Path) -> Result<StarfishJournal, StarfishJournalError> {
    journal_store(data_dir).load_read_only().map_err(io_err)
}

fn format_units_8(units: u128) -> String {
    let (whole, frac) = (units / 100_000_000, units % 100_000_000);
    if frac == 0 { whole.to_string() } else { format!("{whole}.{}", format!("{frac:08}").trim_end_matches('0')) }
}

fn compute_valuations(
    notes: &[StarfishRecoveredNote],
    live: Option<&StarfishLiveSnapshot>,
) -> BTreeMap<String, Vec<StarfishNoteValuation>> {
    let mut out = BTreeMap::new();
    let Some(snap) = live else { return out };
    for note in notes {
        let rows: Vec<_> = note.totals.iter().filter_map(|(asset, raw_units)| {
            let shares = raw_units.trim().parse::<u128>().ok()?;
            let pool = snap.pools.iter().find(|p| p.symbol.eq_ignore_ascii_case(asset))?;
            let est = shares.saturating_mul(u128::from(pool.share_price_e6)) / 1_000_000;
            Some(StarfishNoteValuation {
                asset: pool.symbol.clone(), shares_units: raw_units.clone(),
                live_share_price_formatted: pool.share_price_formatted.clone(),
                live_yield_formatted: pool.yield_formatted.clone(),
                estimated_asset_formatted: format!("{} {}", format_units_8(est), pool.symbol),
            })
        }).collect();
        if !rows.is_empty() { out.insert(note.bookmark.clone(), rows); }
    }
    out
}

pub fn build_recovery_advisory(live: Option<&StarfishLiveSnapshot>, note_count: usize) -> Option<StarfishRecoveryAdvisory> {
    let snap = live?;
    let (severity, headline, next_step, migration_avail) = if snap.stuck {
        ("critical", "STARFISH escape hatch is open (blocks stalled)",
         "Export your verified bookmarks now and prepare an on-chain exodus exit.".into(), false)
    } else if snap.retired {
        let step = snap.successor.as_deref().map_or_else(
            || "Review the retired pool status and prepare an exit from your bookmarks.".into(),
            |succ| format!("Stage a successor pool migration to {succ} when ready."),
        );
        ("warn", "STARFISH pool retired — permissionless migration available", step, snap.successor.is_some())
    } else if snap.frozen {
        ("warn", "STARFISH pool is paused on-chain",
         "Wait for unfreeze or prepare a verified bookmark exit if required.".into(), false)
    } else if snap.dropping_verifier.is_some() {
        ("warn", "7-day verifier drop countdown is active",
         "Review active proof legs (Ziren WHIR + SP1) before staging new deposits.".into(), false)
    } else {
        let step = if note_count > 0 {
            "Bookmarks are synced with live Tor share prices; re-fetch live state anytime."
        } else {
            "Import a public STARFISH archive to track your bookmarks and live pool yield."
        };
        ("ok", "STARFISH V2 dual-verifier pool operating normally", step.into(), false)
    };
    Some(StarfishRecoveryAdvisory {
        severity: severity.into(), headline: headline.into(), next_step,
        ready_for_exodus: snap.stuck, successor_migration_available: migration_avail,
        successor_address: snap.successor.clone(), pool_frozen: snap.frozen, dropping_verifier: snap.dropping_verifier,
    })
}

fn assemble_view(journal: StarfishJournal, live_policy_epoch: Option<u64>) -> StarfishJournalView {
    let valuations_by_bookmark = compute_valuations(&journal.notes, journal.last_live_snapshot.as_ref());
    let recovery_advisory = build_recovery_advisory(journal.last_live_snapshot.as_ref(), journal.notes.len());
    let needs_reconcile_count = journal.operations.iter().filter(|op| op.needs_reconcile_on_reopen).count();
    let active_op_count = journal.operations.iter().filter(|op| op.phase.is_in_flight()).count();
    StarfishJournalView {
        journal, valuations_by_bookmark, recovery_advisory,
        needs_reconcile_count, active_op_count, live_policy_epoch,
    }
}

/// Strictly side-effect free view combining stored notes, live valuations, and live PolicyEpoch.
pub fn build_journal_view(data_dir: &Path, now: DateTime<Utc>) -> Result<StarfishJournalView, StarfishJournalError> {
    Ok(assemble_view(load_starfish_journal_read_only(data_dir)?, live_epoch(data_dir, now)))
}

fn require_live_policy(data_dir: &Path, now: DateTime<Utc>) -> Result<PolicySnapshot, StarfishJournalError> {
    PolicyEpochStore::open(data_dir).current(now)
        .map_err(|e| err("policy_epoch_store_error", e.to_string()))?
        .ok_or_else(|| {
            err("policy_epoch_uninitialized", "Security posture epoch is not initialized yet. Sync security settings first.")
        })
}

fn normalize_sha256_hex(raw: &str) -> Result<String, StarfishJournalError> {
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix("sha256:").unwrap_or(trimmed);
    ensure(body.len() == 64 && body.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid_binary_sha256", "Expected binary SHA-256 must be 64 hexadecimal characters.")?;
    Ok(body.to_ascii_lowercase())
}

fn validate_amount_human(kind: StarfishOpKind, raw: &str) -> Result<String, StarfishJournalError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        ensure(!kind.requires_positive_amount(), "invalid_amount", "Enter a positive decimal amount.")?;
        return Ok("0".into());
    }
    let mut parts = trimmed.split('.');
    let (int_part, frac_part) = (parts.next().unwrap_or(""), parts.next());
    ensure(
        parts.next().is_none() && !int_part.is_empty() && int_part.len() <= 20 && int_part.bytes().all(|b| b.is_ascii_digit()),
        "invalid_amount", "Amount must be a plain unsigned decimal number (up to 20 integer digits).",
    )?;
    let frac_str = match frac_part {
        None => "",
        Some(f) if !f.is_empty() && f.len() <= 18 && f.bytes().all(|b| b.is_ascii_digit()) => f,
        Some(_) => return Err(err("invalid_amount", "Amount fractional part must contain 1 to 18 ASCII digits.")),
    };
    ensure(
        !(kind.requires_positive_amount() && int_part.bytes().all(|b| b == b'0') && frac_str.bytes().all(|b| b == b'0')),
        "invalid_amount", "Amount must be strictly greater than zero.",
    )?;
    Ok(trimmed.to_string())
}

fn canonical_op_digest(
    kind: StarfishOpKind,
    asset: &str,
    amount_human: &str,
    destination: &str,
    memo: &str,
    binary_sha256: Option<&str>,
    max_cost_micro_usd: u64,
) -> Result<String, StarfishJournalError> {
    sha256_prefixed_jcs(&json!({
        "amountHuman": amount_human, "asset": asset, "binarySha256": binary_sha256,
        "destination": destination, "kind": kind.op_key(), "maxCostMicroUsd": max_cost_micro_usd,
        "memo": memo, "schema": "cloak.tacit.op-intent.v2",
    })).map_err(|e| err("jcs_error", e.to_string()))
}

fn validate_tx_hash(raw: &str) -> Result<String, StarfishJournalError> {
    let trimmed = raw.trim();
    ensure(is_tx_hash_hex(trimmed), "invalid_tx_hash", "Transaction hash must be 0x followed by 64 hex characters.")?;
    ensure(!trimmed[2..].bytes().all(|b| b == b'0'), "invalid_tx_hash", "Transaction hash cannot be all zeros.")?;
    Ok(trimmed.to_ascii_lowercase())
}

/// Explicit startup/reopen crash reconciliation: marks interrupted operations and flags expired
/// or posture-drifted staged approvals without silently executing or deleting anything.
pub fn reconcile_interrupted_operations(
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<(StarfishJournalView, usize), StarfishJournalError> {
    let live_policy = PolicyEpochStore::open(data_dir).current(now).ok().flatten();
    let (now_str, mut touched) = (now.to_rfc3339(), 0usize);
    let (journal, _) = journal_store(data_dir).read_or_reconcile(|j| {
        touched = 0;
        let mut dirty = false;
        for op in &mut j.operations {
            let mut op_dirty = false;
            let mut became_stale = false;
            if matches!(op.phase, StarfishOpPhase::Staged | StarfishOpPhase::AwaitingExecution) {
                let expired = DateTime::parse_from_rfc3339(&op.approval_binding.expires_at_rfc3339)
                    .map(|exp| exp.with_timezone(&Utc) <= now).unwrap_or(true);
                let drifted = live_policy.as_ref().is_some_and(|lp| {
                    op.approval_binding.policy_epoch != lp.policy_epoch || op.approval_binding.posture_hash != lp.posture_hash
                });
                if expired || drifted {
                    op.phase = StarfishOpPhase::StalePosture;
                    op.needs_reconcile_on_reopen = false;
                    op.error_message = Some(if drifted {
                        "Security posture changed after staging — re-stage under live policy."
                    } else {
                        "Approval window expired — re-stage before executing."
                    }.into());
                    op.updated_at = now_str.clone();
                    op_dirty = true;
                    became_stale = true;
                }
            }
            if !became_stale
                && matches!(op.phase, StarfishOpPhase::AwaitingExecution | StarfishOpPhase::Submitted)
                && !op.needs_reconcile_on_reopen
            {
                op.needs_reconcile_on_reopen = true;
                op.updated_at = now_str.clone();
                op_dirty = true;
            }
            if op_dirty { touched += 1; dirty = true; }
        }
        dirty
    }).map_err(io_err)?;
    Ok((assemble_view(journal, live_policy.map(|p| p.policy_epoch)), touched))
}

/// Saves a Tor-verified live snapshot into the journal.
pub fn record_live_snapshot(
    data_dir: &Path,
    snap: StarfishLiveSnapshot,
    now: DateTime<Utc>,
) -> Result<StarfishJournalView, StarfishJournalError> {
    let updated = journal_store(data_dir).mutate(|j| { j.last_live_snapshot = Some(snap); Ok(j.clone()) }).map_err(io_err)?;
    Ok(assemble_view(updated, live_epoch(data_dir, now)))
}

/// Verifies a public STARFISH archive offline and durably saves discovered migration bookmarks.
pub fn ingest_verified_archive(
    data_dir: &Path,
    raw_json: &str,
    now: DateTime<Utc>,
) -> Result<(StarfishArchiveReport, usize, StarfishJournalView), StarfishJournalError> {
    let report = verify_archive(raw_json).map_err(|m| err("invalid_archive", m))?;
    let now_str = now.to_rfc3339();
    let (updated, added) = mutate_store(data_dir, |j| {
        let new_moves: Vec<_> = report.moves.iter().filter(|mv| !j.notes.iter().any(|n| n.bookmark == mv.bookmark)).collect();
        ensure(
            j.notes.len().saturating_add(new_moves.len()) <= STARFISH_MAX_NOTES,
            "bookmark_vault_full",
            format!("Recovery vault holds {}/{STARFISH_MAX_NOTES} bookmarks; remove old entries before importing {} more.",
                j.notes.len(), new_moves.len()),
        )?;
        for mv in &new_moves {
            j.notes.insert(0, StarfishRecoveredNote {
                bookmark: mv.bookmark.clone(), item: mv.item.clone(), block: mv.block, position: mv.position,
                destination: mv.destination.clone(), example: report.example, chain_id: report.chain_id,
                totals: mv.totals.clone(), discovered_at: now_str.clone(),
            });
        }
        Ok((!new_moves.is_empty(), new_moves.len()))
    })?;
    Ok((report, added, assemble_view(updated, live_epoch(data_dir, now))))
}

pub fn remove_recovered_note(
    data_dir: &Path, bookmark: &str, now: DateTime<Utc>,
) -> Result<StarfishJournalView, StarfishJournalError> {
    let target = bookmark.trim();
    let updated = journal_store(data_dir).mutate(|j| { j.notes.retain(|n| n.bookmark != target); Ok(j.clone()) }).map_err(io_err)?;
    Ok(assemble_view(updated, live_epoch(data_dir, now)))
}

fn check_posture_allows_op(kind: StarfishOpKind, profile: SecurityProfile, offline: bool) -> Result<(), StarfishJournalError> {
    ensure(!offline && !matches!(profile, SecurityProfile::LocalOnly),
        "network_gate_blocked", "Switch out of Local only / Offline mode before staging or running Tacit actions.")?;
    ensure(!kind.requires_clearnet() || matches!(profile, SecurityProfile::PrivateCloud),
        "clearnet_blocked", "Remote proof-pool mining requires All modes. Uncheck pool mining for loopback-only.")
}

/// Durably stages a pre-broadcast Tacit/STARFISH operation bound via `ApprovalBindingV3` to the
/// live `PolicyEpochStore` snapshot. Never broadcasts or signs on-chain transactions itself.
pub fn stage_operation(
    data_dir: &Path,
    req: &StageStarfishOpRequest,
    now: DateTime<Utc>,
) -> Result<StarfishOpRecord, StarfishJournalError> {
    check_posture_allows_op(req.kind, req.security_profile, req.offline_session_enforced)?;
    let live_policy = require_live_policy(data_dir, now)?;
    ensure(
        live_policy.dimensions.security_profile == req.security_profile
            && live_policy.dimensions.offline_session_enforced == req.offline_session_enforced,
        "policy_epoch_drift", "Live Security Profile does not match persisted PolicyEpochStore — refresh posture.",
    )?;
    let principal = req.approving_principal_id.filter(|id| !id.is_nil())
        .ok_or_else(|| err("missing_approving_principal", "ApprovalBindingV3 requires a verified non-nil approving principal ID."))?;
    let asset = req.asset.trim().to_string();
    ensure(ALLOWED_ASSETS.iter().any(|a| a.eq_ignore_ascii_case(&asset)), "invalid_asset", "Choose ETH, TAC, DAI, or wstETH.")?;
    ensure(
        !(has_forbidden_control_or_bidi(&req.amount_human)
            || has_forbidden_control_or_bidi(&req.memo)
            || has_forbidden_control_or_bidi(&req.destination)),
        "invalid_characters", "Remove hidden control or bidirectional override characters.",
    )?;
    let amount = validate_amount_human(req.kind, &req.amount_human)?;
    let memo = req.memo.trim().to_string();
    ensure(memo.chars().count() <= 120, "memo_too_long", "Memo must be 120 characters or fewer.")?;
    let binary_sha256 = match req.binary_sha256.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(normalize_sha256_hex(raw)?),
        None if req.kind.requires_binary_sha256() => {
            return Err(err("binary_sha256_required", "Prover launch approvals must bind an exact 64-hex binary SHA-256."));
        }
        None => None,
    };
    let dest_trimmed = req.destination.trim();
    let destination = if req.kind == StarfishOpKind::ProverLocalLaunch {
        ensure(dest_trimmed.is_empty() || dest_trimmed == "tacit-local-prover",
            "invalid_destination", "Local prover launch destination must be empty or 'tacit-local-prover'.")?;
        "tacit-local-prover".into()
    } else if req.kind.requires_evm_destination() || !dest_trimmed.is_empty() {
        eip55_checksum(&parse_address_strict(dest_trimmed, false).map_err(|m| err("invalid_destination", m))?)
    } else {
        "starfish-v2-shielded-pool".into()
    };
    let device = req.approving_device_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        .unwrap_or("cloak-local-owner").to_string();
    let digest = canonical_op_digest(
        req.kind, &asset, &amount, &destination, &memo, binary_sha256.as_deref(), req.max_cost_micro_usd,
    )?;
    let mut binding = mint_pending_approval_binding(ApprovalBindingDraft {
        approval_id: Uuid::new_v4(), operation_kind: req.kind.op_key(), stage: req.kind.stage(),
        destination: &destination, artifact_or_args_sha256: &digest, max_cost_micro_usd: req.max_cost_micro_usd,
        currency: &asset, expires_at: now + Duration::minutes(APPROVAL_TTL_MINUTES),
        policy_epoch: live_policy.policy_epoch, posture_hash: &live_policy.posture_hash,
    });
    binding.challenge_nonce = Uuid::new_v4().to_string();
    binding.approving_principal_id = principal;
    binding.approving_device_id = device;
    let binding_digest = binding.canonical_sha256().map_err(|e| err("jcs_error", e.to_string()))?;
    let now_str = now.to_rfc3339();
    let record = StarfishOpRecord {
        op_id: format!("tacit-op-{}", Uuid::new_v4().simple()), kind: req.kind, phase: StarfishOpPhase::Staged,
        asset, amount_human: amount, destination, memo, binary_sha256,
        approval_binding: binding, approval_binding_digest: binding_digest, needs_reconcile_on_reopen: false,
        tx_hash: None, note: Some("Pre-broadcast plan bound to live PolicyEpoch.".into()), error_message: None,
        created_at: now_str.clone(), updated_at: now_str,
    };
    let (_, stored) = mutate_store(data_dir, |j| {
        while j.operations.len() >= STARFISH_MAX_OPERATIONS {
            let Some(idx) = j.operations.iter().rposition(|op| !op.phase.is_in_flight() && !op.needs_reconcile_on_reopen) else {
                return Err(err("journal_active_ops_full", format!(
                    "Operation journal holds {STARFISH_MAX_OPERATIONS} active or unreconciled \
                     operations; resolve or cancel old entries first."
                )));
            };
            j.operations.remove(idx);
        }
        j.operations.insert(0, record.clone());
        Ok((true, record.clone()))
    })?;
    Ok(stored)
}

/// Caller-asserted exact operation attributes checked before consuming an approval binding.
#[derive(Debug, Clone, Copy)]
pub struct StarfishOpExpectation<'a> {
    pub kind: StarfishOpKind,
    pub destination: Option<&'a str>,
    pub binary_sha256: Option<&'a str>,
}

fn verify_and_transition_op_locked(
    data_dir: &Path,
    op_id: &str,
    expected: Option<StarfishOpExpectation<'_>>,
    consume: bool,
    live_profile: SecurityProfile,
    offline_enforced: bool,
    now: DateTime<Utc>,
) -> Result<StarfishOpRecord, StarfishJournalError> {
    let expected_sha = expected.and_then(|e| e.binary_sha256).map(normalize_sha256_hex).transpose()?;
    let now_str = now.to_rfc3339();
    let (_, outcome) = mutate_store(data_dir, |j| {
        let live_policy = require_live_policy(data_dir, now)?;
        ensure(
            live_policy.dimensions.security_profile == live_profile
                && live_policy.dimensions.offline_session_enforced == offline_enforced,
            "policy_epoch_drift", "Security posture changed before execution — re-stage under the current profile.",
        )?;
        let target = j.operations.iter_mut().find(|o| o.op_id == op_id)
            .ok_or_else(|| err("op_not_found", format!("Unknown Tacit op '{op_id}'.")))?;
        ensure(
            matches!(target.phase, StarfishOpPhase::Staged | StarfishOpPhase::AwaitingExecution),
            "op_not_executable", format!("Operation '{op_id}' is in phase {:?} and cannot execute.", target.phase),
        )?;
        check_posture_allows_op(target.kind, live_profile, offline_enforced)?;
        if let Some(exp) = expected {
            ensure(target.kind == exp.kind, "op_kind_mismatch", "Approval operation kind does not match requested action.")?;
            if let Some(dest) = exp.destination {
                ensure(target.destination.eq_ignore_ascii_case(dest.trim()),
                    "op_destination_mismatch", "Approval destination does not match requested action.")?;
            }
            if let Some(ref sha) = expected_sha {
                ensure(target.binary_sha256.as_deref() == Some(sha.as_str()),
                    "op_binary_sha256_mismatch", "Approval binary SHA-256 does not match verified executable.")?;
            }
        }
        ensure(!target.approval_binding.approving_principal_id.is_nil(),
            "missing_approving_principal", "ApprovalBindingV3 requires a non-nil approving principal.")?;
        let live_digest = canonical_op_digest(
            target.kind, &target.asset, &target.amount_human, &target.destination,
            &target.memo, target.binary_sha256.as_deref(), target.approval_binding.max_cost_micro_usd,
        )?;
        let mark_stale = |t: &mut StarfishOpRecord, code: &'static str, msg: String| {
            t.phase = StarfishOpPhase::StalePosture;
            t.needs_reconcile_on_reopen = false;
            t.error_message = Some(msg.clone());
            t.updated_at = now_str.clone();
            Ok((true, Err(err(code, msg))))
        };
        if !target.approval_binding.canonical_sha256().is_ok_and(|d| d == target.approval_binding_digest) {
            return mark_stale(target, "binding_tampered", "Stored ApprovalBindingV3 digest mismatch — re-stage operation.".into());
        }
        let input = ExecutionRevalidationInput {
            live_policy: &live_policy, expected_operation_kind: target.kind.op_key(), expected_stage: target.kind.stage(),
            expected_destination: &target.destination, live_artifact_or_args_sha256: &live_digest,
            actual_cost_micro_usd: target.approval_binding.max_cost_micro_usd, expected_currency: &target.asset, now,
        };
        if let Err(e) = verify_approval_binding_for_execution(&target.approval_binding, &input) {
            return mark_stale(target, e.code(), e.to_string());
        }
        ensure(!target.needs_reconcile_on_reopen,
            "op_needs_reconcile", "Operation was interrupted; confirm or cancel it before retrying.")?;
        if consume {
            target.phase = StarfishOpPhase::Executed;
            target.note = Some("Consumed for execution.".into());
        } else {
            target.phase = StarfishOpPhase::AwaitingExecution;
        }
        target.needs_reconcile_on_reopen = false;
        target.error_message = None;
        target.updated_at = now_str;
        Ok((true, Ok(target.clone())))
    })?;
    outcome
}

/// Revalidates a staged operation's `ApprovalBindingV3` against live `PolicyEpochStore` posture.
pub fn revalidate_operation_for_execution(
    data_dir: &Path,
    op_id: &str,
    live_profile: SecurityProfile,
    offline_enforced: bool,
    now: DateTime<Utc>,
) -> Result<StarfishOpRecord, StarfishJournalError> {
    verify_and_transition_op_locked(data_dir, op_id, None, false, live_profile, offline_enforced, now)
}

/// Atomically verifies exact binding attributes and transitions a staged/awaiting op to terminal `Executed`.
pub fn consume_operation_for_execution(
    data_dir: &Path,
    op_id: &str,
    expected: StarfishOpExpectation<'_>,
    live_profile: SecurityProfile,
    offline_enforced: bool,
    now: DateTime<Utc>,
) -> Result<StarfishOpRecord, StarfishJournalError> {
    verify_and_transition_op_locked(data_dir, op_id, Some(expected), true, live_profile, offline_enforced, now)
}

/// Resolves or reconciles a journaled operation (`Submitted`/`Confirmed` require a real tx hash).
pub fn resolve_operation(
    data_dir: &Path,
    op_id: &str,
    target_phase: StarfishOpPhase,
    tx_hash: Option<&str>,
    note: Option<&str>,
    now: DateTime<Utc>,
) -> Result<StarfishOpRecord, StarfishJournalError> {
    let validated_hash = match target_phase {
        StarfishOpPhase::Submitted | StarfishOpPhase::Confirmed => {
            let raw = tx_hash.ok_or_else(|| err(
                "tx_hash_required", "A real 32-byte 0x transaction hash is required to mark an op submitted.",
            ))?;
            Some(validate_tx_hash(raw)?)
        }
        _ => tx_hash.map(validate_tx_hash).transpose()?,
    };
    let clean_note = note.map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned);
    ensure(!clean_note.as_deref().is_some_and(has_forbidden_control_or_bidi),
        "invalid_characters", "Remove hidden control or bidirectional override characters.")?;
    let now_str = now.to_rfc3339();
    let (_, stored) = mutate_store(data_dir, |j| {
        let target = j.operations.iter_mut().find(|o| o.op_id == op_id)
            .ok_or_else(|| err("op_not_found", format!("Unknown op '{op_id}'")))?;
        ensure(target.phase.can_resolve_to(target_phase), "invalid_phase_transition",
            format!("Cannot transition operation '{op_id}' from {:?} to {:?}.", target.phase, target_phase))?;
        target.phase = target_phase;
        target.needs_reconcile_on_reopen = false;
        if let Some(h) = validated_hash { target.tx_hash = Some(h); }
        if let Some(n) = clean_note { target.note = Some(n); }
        if matches!(target_phase, StarfishOpPhase::Confirmed | StarfishOpPhase::Cancelled) { target.error_message = None; }
        target.updated_at = now_str;
        Ok((true, target.clone()))
    })?;
    Ok(stored)
}

/// Shared JSON action dispatcher for `journal_*` operations across macOS FFI and Win/Linux Tauri.
pub fn dispatch_journal_action(
    data_dir: &Path,
    action: &str,
    params: &Value,
    profile: SecurityProfile,
    offline: bool,
    now: DateTime<Utc>,
) -> Result<Value, StarfishJournalError> {
    let p = JsonParams(params);
    let to_val = |v: &StarfishJournalView| serde_json::to_value(v).map_err(|e| err("json_encode", e.to_string()));
    let op_with_view = |op: StarfishOpRecord| -> Result<Value, StarfishJournalError> {
        Ok(json!({ "operation": op, "view": build_journal_view(data_dir, now)? }))
    };
    let req_raw = |k: &str| p.opt_str_raw(k).ok_or_else(|| err("invalid_params", format!("{k} is required")));
    fn parse_field<T: serde::de::DeserializeOwned>(params: &Value, k: &str, code: &'static str) -> Result<T, StarfishJournalError> {
        serde_json::from_value(params.get(k).cloned().unwrap_or(Value::Null)).map_err(|e| err(code, e.to_string()))
    }
    match action {
        "journal_snapshot" => to_val(&build_journal_view(data_dir, now)?),
        "journal_reconcile" => {
            let (view, touched) = reconcile_interrupted_operations(data_dir, now)?;
            Ok(json!({ "view": view, "reconciledCount": touched }))
        }
        "journal_ingest_archive" => {
            let (report, added, view) = ingest_verified_archive(data_dir, p.opt_str_raw("rawJson").unwrap_or(""), now)?;
            Ok(json!({ "report": report, "newlyAdded": added, "view": view }))
        }
        "journal_remove_note" => to_val(&remove_recovered_note(data_dir, req_raw("bookmark")?, now)?),
        "journal_stage_op" => {
            let principal = p.opt_str_raw("approvingPrincipalId").map(Uuid::parse_str).transpose()
                .map_err(|e| err("invalid_principal", e.to_string()))?;
            let device = p.opt_str_raw("approvingDeviceId").map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("cloak-{}", std::env::consts::OS));
            let req = StageStarfishOpRequest {
                kind: parse_field(params, "kind", "invalid_kind")?,
                asset: p.opt_str_raw("asset").unwrap_or("ETH").into(),
                amount_human: p.opt_str_raw("amountHuman").unwrap_or("").into(),
                destination: p.opt_str_raw("destination").unwrap_or("").into(),
                memo: p.opt_str_raw("memo").unwrap_or("").into(),
                security_profile: profile, offline_session_enforced: offline,
                approving_principal_id: principal, approving_device_id: Some(device),
                max_cost_micro_usd: p.opt_u64("maxCostMicroUsd").unwrap_or(0),
                binary_sha256: p.opt_str("binarySha256").map(ToOwned::to_owned),
            };
            op_with_view(stage_operation(data_dir, &req, now)?)
        }
        "journal_revalidate_op" => {
            op_with_view(revalidate_operation_for_execution(data_dir, req_raw("opId")?, profile, offline, now)?)
        }
        "journal_consume_op" => {
            let expected = StarfishOpExpectation {
                kind: parse_field(params, "expectedKind", "invalid_kind")?,
                destination: p.opt_str_raw("expectedDestination"),
                binary_sha256: p.opt_str_raw("expectedBinarySha256"),
            };
            op_with_view(consume_operation_for_execution(data_dir, req_raw("opId")?, expected, profile, offline, now)?)
        }
        "journal_resolve_op" => op_with_view(resolve_operation(
            data_dir, req_raw("opId")?, parse_field(params, "targetPhase", "invalid_phase")?,
            p.opt_str_raw("txHash"), p.opt_str_raw("note"), now,
        )?),
        _ => Err(err("unknown_op", format!("Unsupported journal action: {action}"))),
    }
}
