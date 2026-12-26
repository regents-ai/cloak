//! One-artifact `ModelDistributionCoordinator`: crash-safe authority journal, owner-identified
//! leases, per-volume disk reservations, prepare/promote/commit storage transaction, exact
//! runtime views, separate sharing grants, and startup reconciliation (`LIFE-01`..`03`, `STORE-01`..`04`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use cloak_core::{
    ComputeArbiterDecision, DEFAULT_MODEL_SEEDING_UPLOAD_BPS, ModelTransferSource, SecurityProfile,
    VerifiedFileRecord, check_model_transfer_allowed,
    storage::{make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::bencode::{parse_v1_torrent_bytes, validate_safe_relative_path};
use crate::contracts::{
    ArtifactContentV1, RedistributionRightsDecision, TransportBindingV1, TrustBadge,
    validate_binding_against_torrent,
};
use cloak_core::jcs::parse_uint64_decimal;
use crate::tuf_trust::RevocationPolicyV1;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoordinatorError {
    #[error("PolicyRevoked: {0}")]
    PolicyRevoked(String),
    #[error("SandboxUnavailable: {0}")]
    SandboxUnavailable(String),
    #[error("InsufficientSpace: need {needed} bytes, available {available} bytes")]
    InsufficientSpace { needed: u64, available: u64 },
    #[error("RightsDenied: {0}")]
    RightsDenied(String),
    #[error("HashMismatch: {0}")]
    HashMismatch(String),
    #[error("UnsafePath: {0}")]
    UnsafePath(String),
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("NotFound: {0}")]
    NotFound(String),
    #[error("CorruptJournal: {0}")]
    CorruptJournal(String),
    #[error("StorageIo: {0}")]
    StorageIo(String),
    #[error("OwnedElsewhere: {0}")]
    OwnedElsewhere(String),
    #[error("QoSPaused: {0}")]
    QoSPaused(String),
}

impl CoordinatorError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::QoSPaused(_) => "QoSPaused",
            Self::PolicyRevoked(_) => "PolicyRevoked",
            Self::SandboxUnavailable(_) => "SandboxUnavailable",
            Self::InsufficientSpace { .. } => "InsufficientSpace",
            Self::RightsDenied(_) => "RightsDenied",
            Self::HashMismatch(_) => "HashMismatch",
            Self::UnsafePath(_) => "UnsafePath",
            Self::Conflict(_) => "Conflict",
            Self::NotFound(_) => "NotFound",
            Self::CorruptJournal(_) => "CorruptJournal",
            Self::StorageIo(_) => "StorageIo",
            Self::OwnedElsewhere(_) => "OwnedElsewhere",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactState { Absent, Staging, VerifiedCommitted, Quarantined }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferJobPhase { Prepared, AwaitingGrant, Downloading, Paused, Verifying, Completed, Cancelled, Failed }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeState { Stopped, Loading, Ready, Failed }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SharingState { Off, Starting, Active, PausedByPolicy, Stopping, Stopped, Failed }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeaseKind { ActiveJob, LoadedRuntime, ActiveSeed, InstallPin }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactLease {
    pub lease_id: String,
    pub owner_boot_session_id: String,
    pub owner_pid: u32,
    pub kind: LeaseKind,
    pub artifact_id: String,
    pub group_id: String,
    pub install_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferJobRecord {
    pub job_id: String,
    pub idempotency_key: String,
    pub artifact_id: String,
    pub group_id: String,
    pub binding_id: String,
    pub source: ModelTransferSource,
    pub phase: TransferJobPhase,
    pub policy_epoch: u64,
    pub grant_expires_at: Option<DateTime<Utc>>,
    pub reserved_bytes: u64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub staging_dir: PathBuf,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommittedInstallRecord {
    pub install_id: String,
    pub tx_id: String,
    pub artifact_id: String,
    pub group_id: String,
    pub binding_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_spdx: Option<String>,
    pub payload_dir: PathBuf,
    pub runtime_view_dir: PathBuf,
    pub metainfo_path: PathBuf,
    pub files: Vec<VerifiedFileRecord>,
    pub total_bytes: u64,
    pub runtime_state: RuntimeState,
    pub verified_at: DateTime<Utc>,
    pub verifier_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveShareRecord {
    pub share_id: String,
    pub install_id: String,
    pub artifact_id: String,
    pub group_id: String,
    pub binding_id: String,
    pub state: SharingState,
    pub policy_epoch: u64,
    pub upload_cap_bps: u64,
    pub byte_budget: u64,
    pub bytes_uploaded: u64,
    pub expires_at: DateTime<Utc>,
    pub pause_reasons: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

impl ActiveShareRecord {
    /// The plain reason this share must end now: its upload budget is spent or its time is up.
    pub fn limit_reached(&self, bytes_uploaded: u64, now: DateTime<Utc>) -> Option<&'static str> {
        if bytes_uploaded >= self.byte_budget {
            Some("Upload limit reached.")
        } else if now >= self.expires_at {
            Some("Time limit reached.")
        } else {
            None
        }
    }
}

/// Reason recorded on a share that a SecurityProfile or Offline Session change revoked.
pub const REVOKED_BY_POLICY: &str = "Revoked by SecurityProfile or Offline Session.";

/// The exact artifact and redistribution rights decision a verified package was committed with.
/// Sharing an install is authorised from this record, stored under `rights/` by artifact id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharePermissionRecord {
    pub artifact: ArtifactContentV1,
    pub rights: RedistributionRightsDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TxStage { Preparing, VerifiedStaged, PayloadPromoted, RuntimeMaterialized }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallTransactionIntent {
    pub tx_id: String,
    pub job_id: String,
    pub install_id: String,
    pub artifact_id: String,
    pub group_id: String,
    pub stage: TxStage,
    pub staging_dir: PathBuf,
    pub payload_dir: PathBuf,
    pub runtime_view_dir: PathBuf,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorEvent {
    pub seq: u64,
    pub job_id: Option<String>,
    pub kind: String,
    pub message: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    pub artifact_id: String,
    pub group_id: String,
    pub binding_id: String,
    pub trust_badge: TrustBadge,
    pub total_payload_bytes: u64,
    pub required_reservation_bytes: u64,
    pub https_allowed: bool,
    pub p2p_allowed: bool,
    pub sharing_eligible: bool,
    pub policy_epoch: u64,
    pub disclosures: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    AfterPrepareIntent,
    AfterVerifyStaged,
    AfterPayloadPromote,
    AfterRuntimeView,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorJournal {
    pub schema_version: u32,
    pub policy_epoch: u64,
    pub next_event_seq: u64,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub jobs: BTreeMap<String, TransferJobRecord>,
    pub installs: BTreeMap<String, CommittedInstallRecord>,
    pub leases: BTreeMap<String, ArtifactLease>,
    pub pending_txs: BTreeMap<String, InstallTransactionIntent>,
    pub shares: BTreeMap<String, ActiveShareRecord>,
    pub events: Vec<CoordinatorEvent>,
}

impl CoordinatorJournal {
    /// A failed stop keeps the same reservation as a live share until the next owner recovers it.
    pub(crate) fn seed_reservations(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.leases.values().filter(|l| l.kind == LeaseKind::ActiveSeed).filter_map(|lease| {
            let share = lease.lease_id.strip_prefix("lease-seed-").and_then(|id| self.shares.get(id));
            let reason = match share.map(|s| s.state) {
                Some(SharingState::Failed) => "Stop was not confirmed. Restart Cloak before sharing this model again.",
                Some(SharingState::Stopping) => "Waiting for sharing to stop.",
                _ => "Already sharing this model.",
            };
            Some((lease.install_id.as_deref()?, reason))
        })
    }
}

impl Default for CoordinatorJournal {
    fn default() -> Self {
        Self {
            schema_version: 1,
            policy_epoch: 1,
            next_event_seq: 1,
            security_profile: SecurityProfile::LocalOnly,
            offline_session_enforced: false,
            jobs: BTreeMap::new(),
            installs: BTreeMap::new(),
            leases: BTreeMap::new(),
            pending_txs: BTreeMap::new(),
            shares: BTreeMap::new(),
            events: Vec::new(),
        }
    }
}

/// Detected filesystem capabilities of the coordinator data directory (non-sparse / external-drive guard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDirFsProbe {
    pub probed: bool,
    pub supports_sparse_files: bool,
    pub supports_hard_links: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Probes `dir` once for sparse-file and hard-link support (e.g. macOS HFS+/exFAT, FAT32, SMB/FUSE).
/// Fails open on transient probe I/O errors so startup is never blocked.
pub fn probe_data_dir_fs(dir: &Path) -> DataDirFsProbe {
    let fallback = DataDirFsProbe { probed: false, supports_sparse_files: true, supports_hard_links: true, warning: None };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileExt as _, MetadataExt as _};
        const PROBE_OFFSET: u64 = 1 << 20;
        let nonce = Uuid::new_v4().simple();
        let p1 = dir.join(format!(".cloak-fsprobe-{nonce}"));
        let p2 = dir.join(format!(".cloak-fsprobe-{nonce}.lnk"));
        let Ok(f) = fs::OpenOptions::new().create_new(true).write(true).open(&p1) else { return fallback; };
        let write_ok = f.write_all_at(&[1u8], PROBE_OFFSET).is_ok();
        let _ = f.sync_data();
        let supports_sparse_files = if write_ok {
            f.metadata().map(|m| m.blocks() == 0 || m.blocks().saturating_mul(512) < PROBE_OFFSET).unwrap_or(true)
        } else {
            true
        };
        drop(f);
        let supports_hard_links = fs::hard_link(&p1, &p2).is_ok();
        let _ = fs::remove_file(&p2);
        let _ = fs::remove_file(&p1);
        let warning = (!supports_sparse_files).then(|| if cfg!(target_os = "macos") {
            "Storage volume does not support sparse files (e.g. HFS+ or exFAT); large downloads allocate zeroed blocks upfront. Use APFS or an APFS .sparsebundle on external macOS drives.".into()
        } else {
            "Storage volume does not support sparse files (e.g. exFAT/FAT32/SMB); large downloads allocate zeroed blocks upfront. Use ext4, XFS, Btrfs, or ZFS when available.".into()
        });
        DataDirFsProbe { probed: true, supports_sparse_files, supports_hard_links, warning }
    }
    #[cfg(not(unix))]
    { let _ = dir; fallback }
}

pub struct ModelDistributionCoordinator {
    root: PathBuf,
    boot_session_id: String,
    fs_probe: DataDirFsProbe,
    pub journal: CoordinatorJournal,
    /// Exclusive lock on `state/owner.lock`, held for the coordinator's lifetime: one owner per data directory.
    _owner_lock: fs::File,
}

/// Takes the cross-process owner lock without waiting.
// `File::try_lock` is Rust 1.89; the workspace already needs a newer toolchain than its declared 1.85.
#[allow(clippy::incompatible_msrv)]
fn lock_owner_file(path: &Path) -> Result<fs::File, CoordinatorError> {
    let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)
        .map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
    file.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => CoordinatorError::OwnedElsewhere("model sharing is in use by another Cloak process".into()),
        fs::TryLockError::Error(e) => CoordinatorError::StorageIo(e.to_string()),
    })?;
    set_owner_only_file_permissions(path).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
    Ok(file)
}

fn load_journal(path: &Path) -> Result<CoordinatorJournal, CoordinatorError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CoordinatorJournal::default()),
        Err(e) => return Err(CoordinatorError::CorruptJournal(e.to_string())),
    };
    let parsed: CoordinatorJournal = serde_json::from_slice(&bytes)
        .map_err(|e| CoordinatorError::CorruptJournal(format!("failed parsing authority journal: {e}")))?;
    if parsed.schema_version != 1 {
        return Err(CoordinatorError::CorruptJournal(format!("unsupported journal schema_version {}", parsed.schema_version)));
    }
    Ok(parsed)
}

fn short_slug(id: &str) -> String {
    let clean: String = id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let trimmed = clean.trim_matches('-');
    let mut h = Sha256::new();
    h.update(id.as_bytes());
    let suffix = &hex::encode(h.finalize())[..12];
    format!("{}-{}", trimmed.chars().take(24).collect::<String>(), suffix)
}

fn sha256_file_confined(root: &Path, rel: &str) -> Result<(u64, String), CoordinatorError> {
    validate_safe_relative_path(rel).map_err(|e| CoordinatorError::UnsafePath(e.to_string()))?;
    // Verify no ancestor component inside `root` is a symlink before opening (`STORE-01`).
    let mut cur = root.to_path_buf();
    for seg in rel.split('/') {
        cur.push(seg);
        let meta = fs::symlink_metadata(&cur)
            .map_err(|e| CoordinatorError::HashMismatch(format!("missing '{rel}': {e}")))?;
        if meta.file_type().is_symlink() {
            return Err(CoordinatorError::UnsafePath(format!("symlink rejected at '{rel}'")));
        }
    }
    let meta = fs::symlink_metadata(&cur).map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
    if !meta.file_type().is_file() {
        return Err(CoordinatorError::UnsafePath(format!("'{rel}' is not a regular file")));
    }
    let mut f = fs::File::open(&cur).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut read_total: u64 = 0;
    loop {
        let n = f.read(&mut buf).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
        read_total = read_total.saturating_add(n as u64);
    }
    Ok((read_total, hex::encode(hasher.finalize())))
}

fn link_or_copy_owned(src: &Path, dst: &Path) -> Result<(), CoordinatorError> {
    if let Some(p) = dst.parent() {
        make_owner_only_dir(p).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
    }
    if dst.exists() { let _ = fs::remove_file(dst); }
    // Hard-link is safe ONLY between two coordinator-owned committed directories; fallback to copy across volumes.
    if fs::hard_link(src, dst).is_err() {
        fs::copy(src, dst).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        set_owner_only_file_permissions(dst).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
    }
    Ok(())
}

impl ModelDistributionCoordinator {
    /// Becomes the single owner of `data_dir` (fails with `OwnedElsewhere` while another owner holds
    /// it) and recovers whatever the previous owner left in flight.
    pub fn open(data_dir: &Path) -> Result<Self, CoordinatorError> {
        let root = data_dir.join("model-share");
        for sub in ["staging", "payloads", "metainfo", "runtime-views", "state"] {
            make_owner_only_dir(&root.join(sub)).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        }
        let owner_lock = lock_owner_file(&root.join("state/owner.lock"))?;
        let journal = load_journal(&root.join("state/journal.json"))?;
        let fs_probe = probe_data_dir_fs(&root);
        let mut coord = Self { root, boot_session_id: format!("boot-{}", Uuid::new_v4()), fs_probe, journal, _owner_lock: owner_lock };
        coord.recover_after_restart()?;
        Ok(coord)
    }

    pub fn fs_probe(&self) -> &DataDirFsProbe { &self.fs_probe }

    /// Reads the journal without taking ownership: no lock, no directory creation, no writes.
    pub fn read_journal(data_dir: &Path) -> Result<CoordinatorJournal, CoordinatorError> {
        load_journal(&data_dir.join("model-share/state/journal.json"))
    }

    pub fn root_dir(&self) -> &Path { &self.root }
    fn journal_path(&self) -> PathBuf { self.root.join("state/journal.json") }

    fn persist(&self) -> Result<(), CoordinatorError> {
        let bytes = serde_json::to_vec_pretty(&self.journal).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        write_owner_only_atomically(&self.journal_path(), &bytes).map_err(|e| CoordinatorError::StorageIo(e.to_string()))
    }

    fn emit_event(&mut self, job_id: Option<String>, kind: &str, message: impl Into<String>) {
        let seq = self.journal.next_event_seq;
        self.journal.next_event_seq = seq.saturating_add(1);
        self.journal.events.push(CoordinatorEvent { seq, job_id, kind: kind.into(), message: message.into(), at: Utc::now() });
        if self.journal.events.len() > 256 {
            let drop_n = self.journal.events.len() - 256;
            self.journal.events.drain(..drop_n);
        }
    }

    /// Reconciles transient leases, interrupted transactions, and in-flight jobs after restart (`STORE-02`, `STORE-03`, `STORE-04`).
    /// Runs only from `open`, under the owner lock, so everything in flight belongs to a previous owner that is gone.
    fn recover_after_restart(&mut self) -> Result<(), CoordinatorError> {
        let current_boot = self.boot_session_id.clone();
        let mut changed = false;
        // Release stale transient leases from dead boots while ALWAYS preserving persistent InstallPin leases.
        let before_leases = self.journal.leases.len();
        self.journal.leases.retain(|_, l| l.kind == LeaseKind::InstallPin || l.owner_boot_session_id == current_boot);
        if self.journal.leases.len() != before_leases { changed = true; }

        // Pause any jobs left Downloading/Verifying by a prior crash (never synthesize Completed).
        for job in self.journal.jobs.values_mut() {
            if matches!(job.phase, TransferJobPhase::Downloading | TransferJobPhase::Verifying) {
                job.phase = TransferJobPhase::Paused;
                job.updated_at = Utc::now();
                changed = true;
            }
        }

        // Stop any active sharing sessions across restart (`AUTH-04`, `D18`: no unapproved background daemon).
        for share in self.journal.shares.values_mut() {
            if matches!(share.state, SharingState::Starting | SharingState::Active | SharingState::PausedByPolicy | SharingState::Stopping) {
                share.state = SharingState::Stopped;
                share.pause_reasons = vec!["Stopped on app restart; re-enable sharing explicitly.".into()];
                share.updated_at = Utc::now();
                changed = true;
            }
        }

        // Reconcile interrupted installation transactions without touching previously committed installs.
        let pending_ids: Vec<String> = self.journal.pending_txs.keys().cloned().collect();
        for tx_id in pending_ids {
            if let Some(tx) = self.journal.pending_txs.remove(&tx_id) {
                changed = true;
                if !self.journal.installs.contains_key(&tx.install_id) {
                    // Clean up any partial runtime view AND unreferenced promoted payload dir from the aborted tx.
                    if tx.runtime_view_dir.exists() { let _ = fs::remove_dir_all(&tx.runtime_view_dir); }
                    let payload_referenced = self.journal.installs.values().any(|i| i.payload_dir == tx.payload_dir);
                    if !payload_referenced && tx.payload_dir.exists() {
                        let _ = fs::remove_dir_all(&tx.payload_dir);
                    }
                    if let Some(job) = self.journal.jobs.get_mut(&tx.job_id) {
                        job.phase = TransferJobPhase::Failed;
                        job.failure_code = Some("InterruptedCommit".into());
                        job.failure_message = Some("Previous installation commit was interrupted before completion; staging preserved for retry or discard.".into());
                        job.updated_at = Utc::now();
                    }
                    self.emit_event(Some(tx.job_id), "reconciled_interrupted_tx", format!("Quarantined interrupted transaction {tx_id}"));
                }
            }
        }
        if changed || !self.journal_path().is_file() { self.persist()?; }
        Ok(())
    }

    fn insert_lease(&mut self, lease_id: String, kind: LeaseKind, artifact_id: String, group_id: String, install_id: Option<String>, created_at: DateTime<Utc>) {
        self.journal.leases.insert(lease_id.clone(), ArtifactLease {
            lease_id, owner_boot_session_id: self.boot_session_id.clone(), owner_pid: std::process::id(),
            kind, artifact_id, group_id, install_id, created_at,
        });
    }

    pub fn total_reserved_bytes(&self) -> u64 {
        self.journal.jobs.values()
            .filter(|j| matches!(j.phase, TransferJobPhase::Prepared | TransferJobPhase::AwaitingGrant | TransferJobPhase::Downloading | TransferJobPhase::Verifying))
            .fold(0u64, |acc, j| acc.saturating_add(j.reserved_bytes))
    }

    /// Updates effective SecurityProfile/Offline policy, bumps monotonic `policy_epoch`,
    /// and revokes any incompatible active jobs or sharing sessions (`AUTH-04`, `NET-02`).
    /// An unchanged policy keeps the current epoch, so in-flight jobs stay valid.
    pub fn sync_policy(&mut self, profile: SecurityProfile, offline_session_enforced: bool) -> Result<(u64, Vec<String>, Vec<String>), CoordinatorError> {
        if profile == self.journal.security_profile && offline_session_enforced == self.journal.offline_session_enforced {
            return Ok((self.journal.policy_epoch, Vec::new(), Vec::new()));
        }
        self.journal.security_profile = profile;
        self.journal.offline_session_enforced = offline_session_enforced;
        self.journal.policy_epoch = self.journal.policy_epoch.saturating_add(1);
        let epoch = self.journal.policy_epoch;

        let mut revoked_jobs = Vec::new();
        for (jid, job) in &mut self.journal.jobs {
            if matches!(job.phase, TransferJobPhase::Downloading | TransferJobPhase::Verifying)
                && check_model_transfer_allowed(profile, offline_session_enforced, job.source, "Model transfer").is_err()
            {
                job.phase = TransferJobPhase::Paused;
                job.failure_code = Some("PolicyRevoked".into());
                job.failure_message = Some("Transfer paused by SecurityProfile or Offline Session change.".into());
                job.updated_at = Utc::now();
                revoked_jobs.push(jid.clone());
            }
        }
        // Release active-job leases for jobs paused here so retry / discard_staging are not wedged
        // until restart (unconfirmed-stop jobs are already in `Failed` and keep their lease).
        for jid in &revoked_jobs {
            self.journal.leases.remove(&format!("lease-job-{jid}"));
        }

        let mut revoked_shares = Vec::new();
        for (sid, share) in &mut self.journal.shares {
            if matches!(share.state, SharingState::Starting | SharingState::Active | SharingState::PausedByPolicy)
                && check_model_transfer_allowed(profile, offline_session_enforced, ModelTransferSource::P2pSeeding, "Model sharing").is_err()
            {
                // A concurrent Stop or a worker still starting owns the exit confirmation.
                // Changing policy alone cannot release a model the worker may still be reading.
                share.state = SharingState::Stopping;
                share.pause_reasons = vec![REVOKED_BY_POLICY.into()];
                share.updated_at = Utc::now();
                revoked_shares.push(sid.clone());
            }
        }
        self.emit_event(None, "policy_synced", format!("epoch={epoch} profile={profile:?} offline={offline_session_enforced}"));
        self.persist()?;
        Ok((epoch, revoked_jobs, revoked_shares))
    }

    pub fn plan_install(
        &self,
        artifact: &ArtifactContentV1,
        binding: &TransportBindingV1,
        rights: Option<&RedistributionRightsDecision>,
        trust_badge: TrustBadge,
        revocations: Option<&RevocationPolicyV1>,
        sandbox_enforced: bool,
    ) -> Result<InstallPlan, CoordinatorError> {
        binding.validate(artifact).map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
        let art_id = artifact.artifact_id().map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
        let bind_id = binding.binding_id().map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
        if let Some(rev) = revocations {
            if rev.is_execution_blocked(&art_id) || rev.is_binding_disabled(&bind_id) {
                return Err(CoordinatorError::PolicyRevoked("artifact or transport binding is revoked by policy".into()));
            }
        }
        let mut total_payload: u64 = 0;
        for m in &binding.torrent_to_artifact_path_mapping {
            let sz = parse_uint64_decimal(&m.length_decimal).map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
            total_payload = total_payload.checked_add(sz).ok_or_else(|| CoordinatorError::HashMismatch("size overflow".into()))?;
        }
        // Reserve payload + headroom; double payload when the volume lacks hard-links (e.g. exFAT/SMB)
        // because runtime-view materialization must copy instead of hard-linking (`STORE-03`).
        let overhead = (total_payload / 10).clamp(1024 * 1024, 256 * 1024 * 1024);
        let base_space = if self.fs_probe.supports_hard_links { total_payload } else { total_payload.saturating_mul(2) };
        let required_reservation = base_space.saturating_add(overhead);
        let https_allowed = check_model_transfer_allowed(self.journal.security_profile, self.journal.offline_session_enforced, ModelTransferSource::HttpsProvisioning, "HTTPS").is_ok();
        let p2p_allowed = sandbox_enforced
            && trust_badge != TrustBadge::UnknownExternalInspectOnly
            && check_model_transfer_allowed(self.journal.security_profile, self.journal.offline_session_enforced, ModelTransferSource::P2pDownload, "P2P").is_ok();
        let sharing_eligible = rights.is_some_and(|r| r.allows_curated_sharing(artifact).unwrap_or(false))
            && !revocations.is_some_and(|rev| rev.is_redistribution_prohibited(&art_id));

        let mut disclosures = vec![
            "Public P2P download exposes your IP address to peers and configured trackers.".into(),
            "Verified-first download prohibits model-payload upload during the download session.".into(),
            "Sharing after installation is disabled by default and requires a separate user grant.".into(),
        ];
        if let Some(w) = &self.fs_probe.warning { disclosures.push(w.clone()); }

        Ok(InstallPlan {
            artifact_id: art_id,
            group_id: binding.group_id.clone(),
            binding_id: bind_id,
            trust_badge,
            total_payload_bytes: total_payload,
            required_reservation_bytes: required_reservation,
            https_allowed,
            p2p_allowed,
            sharing_eligible,
            policy_epoch: self.journal.policy_epoch,
            disclosures,
        })
    }

    /// Starts an idempotent download job with per-volume disk reservation and single-writer exclusion (`LIFE-02`, `LIFE-03`, `STORE-03`).
    #[allow(clippy::too_many_arguments)]
    pub fn start_install_job(
        &mut self,
        idempotency_key: &str,
        plan: &InstallPlan,
        source: ModelTransferSource,
        available_disk_bytes: u64,
        sandbox_enforced: bool,
        grant_ttl_secs: u64,
    ) -> Result<TransferJobRecord, CoordinatorError> {
        self.start_install_job_with_id(Uuid::new_v4(), idempotency_key, plan, source, available_disk_bytes, sandbox_enforced, grant_ttl_secs)
    }

    // OpenFace allocates the same live transfer ID before the catalog lookup so
    // Stop can target it throughout. Only the coordinator creates a durable job.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_install_job_with_id(
        &mut self,
        id: Uuid,
        idempotency_key: &str,
        plan: &InstallPlan,
        source: ModelTransferSource,
        available_disk_bytes: u64,
        sandbox_enforced: bool,
        grant_ttl_secs: u64,
    ) -> Result<TransferJobRecord, CoordinatorError> {
        if let Some(existing) = self.journal.jobs.values().find(|j| {
            j.idempotency_key == idempotency_key
                && !matches!(j.phase, TransferJobPhase::Cancelled | TransferJobPhase::Failed)
        }) {
            return Ok(existing.clone());
        }
        check_model_transfer_allowed(self.journal.security_profile, self.journal.offline_session_enforced, source, "Model install")
            .map_err(CoordinatorError::PolicyRevoked)?;
        if source == ModelTransferSource::P2pDownload {
            if !sandbox_enforced {
                return Err(CoordinatorError::SandboxUnavailable("OS worker confinement unavailable — P2P disabled".into()));
            }
            if plan.trust_badge == TrustBadge::UnknownExternalInspectOnly {
                return Err(CoordinatorError::PolicyRevoked("Unknown external torrents are inspect-only in this release".into()));
            }
        }
        if plan.policy_epoch != self.journal.policy_epoch {
            return Err(CoordinatorError::PolicyRevoked("stale install plan: policy epoch changed".into()));
        }
        // Single-writer check per (artifact_id, group_id) staging target, including unconfirmed-stop job leases.
        let writer_conflict = self.journal.jobs.values().any(|j| {
            j.artifact_id == plan.artifact_id && j.group_id == plan.group_id
                && matches!(j.phase, TransferJobPhase::Downloading | TransferJobPhase::Verifying)
        }) || self.journal.leases.values().any(|l| {
            l.kind == LeaseKind::ActiveJob && l.artifact_id == plan.artifact_id && l.group_id == plan.group_id
        });
        if writer_conflict {
            return Err(CoordinatorError::Conflict("another active writer is already downloading this artifact group".into()));
        }
        let projected = self.total_reserved_bytes().saturating_add(plan.required_reservation_bytes);
        if projected > available_disk_bytes {
            return Err(CoordinatorError::InsufficientSpace { needed: projected, available: available_disk_bytes });
        }

        let job_id = format!("job-{id}");
        let staging_dir = self.root.join("staging").join(&job_id);
        make_owner_only_dir(&staging_dir).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        let now = Utc::now();
        let rec = TransferJobRecord {
            job_id: job_id.clone(),
            idempotency_key: idempotency_key.into(),
            artifact_id: plan.artifact_id.clone(),
            group_id: plan.group_id.clone(),
            binding_id: plan.binding_id.clone(),
            source,
            phase: TransferJobPhase::Downloading,
            policy_epoch: self.journal.policy_epoch,
            grant_expires_at: Some(now + ChronoDuration::seconds(grant_ttl_secs.clamp(60, 86_400) as i64)),
            reserved_bytes: plan.required_reservation_bytes,
            downloaded_bytes: 0,
            total_bytes: plan.total_payload_bytes,
            staging_dir,
            failure_code: None,
            failure_message: None,
            updated_at: now,
        };
        self.insert_lease(format!("lease-job-{job_id}"), LeaseKind::ActiveJob, plan.artifact_id.clone(), plan.group_id.clone(), None, now);
        self.journal.jobs.insert(job_id.clone(), rec.clone());
        self.emit_event(Some(job_id), "job_started", format!("Started {source:?} for {}", plan.artifact_id));
        self.persist()?;
        Ok(rec)
    }

    fn stop_job(&mut self, job_id: &str, phase: TransferJobPhase, only_active: bool, event: &str, msg: &str) -> Result<TransferJobRecord, CoordinatorError> {
        let job = self.journal.jobs.get_mut(job_id).ok_or_else(|| CoordinatorError::NotFound(job_id.into()))?;
        if job.phase == TransferJobPhase::Completed {
            return Ok(job.clone());
        }
        if !only_active || matches!(job.phase, TransferJobPhase::Downloading | TransferJobPhase::Verifying) {
            job.phase = phase;
            job.updated_at = Utc::now();
        }
        let snap = job.clone();
        self.journal.leases.remove(&format!("lease-job-{job_id}"));
        self.emit_event(Some(job_id.into()), event, msg);
        self.persist()?;
        Ok(snap)
    }

    /// Records a download job stop once: confirmed exits cancel and release `lease-job-<id>`, while
    /// unconfirmed exits mark the job `Failed` and KEEP `lease-job-<id>` until restart recovery.
    pub fn record_job_stop(&mut self, job_id: &str, confirmed: bool, reason: &str) -> Result<bool, CoordinatorError> {
        let job = self.journal.jobs.get_mut(job_id).ok_or_else(|| CoordinatorError::NotFound(job_id.into()))?;
        if matches!(job.phase, TransferJobPhase::Completed | TransferJobPhase::Cancelled | TransferJobPhase::Failed) {
            return Ok(false);
        }
        if confirmed {
            job.phase = TransferJobPhase::Cancelled;
            self.journal.leases.remove(&format!("lease-job-{job_id}"));
        } else {
            job.phase = TransferJobPhase::Failed;
            job.failure_code = Some("UnconfirmedStop".into());
            job.failure_message = Some(reason.into());
        }
        job.updated_at = Utc::now();
        let kind = if confirmed { "job_cancelled" } else { "job_stop_unconfirmed" };
        self.emit_event(Some(job_id.into()), kind, reason);
        self.persist()?;
        Ok(true)
    }
    /// Cancels an install job while retaining staging by default and NEVER touching prior committed installs (`LIFE-02`).
    pub fn cancel_job(&mut self, job_id: &str) -> Result<TransferJobRecord, CoordinatorError> {
        self.stop_job(job_id, TransferJobPhase::Cancelled, false, "job_cancelled", "Cancelled transfer; staging retained until explicit discard")
    }

    /// Deletes ONLY an unleased, stopped job's private staging directory (`LIFE-02`).
    pub fn discard_staging(&mut self, job_id: &str) -> Result<bool, CoordinatorError> {
        let job = self.journal.jobs.get(job_id).ok_or_else(|| CoordinatorError::NotFound(job_id.into()))?;
        if matches!(job.phase, TransferJobPhase::Downloading | TransferJobPhase::Verifying)
            || self.journal.leases.contains_key(&format!("lease-job-{job_id}"))
        {
            return Err(CoordinatorError::Conflict("cannot discard staging while job writer or lease is active".into()));
        }
        let dir = job.staging_dir.clone();
        let removed = if dir.exists() { fs::remove_dir_all(&dir).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?; true } else { false };
        self.emit_event(Some(job_id.into()), "staging_discarded", format!("Discarded staging (existed={removed})"));
        self.persist()?;
        Ok(removed)
    }

    /// Trusted prepare/verify/promote/commit storage transaction (`STORE-01`, `STORE-02`).
    /// Must only be invoked AFTER all transfer writers for `job_id` are quiesced and stopped!
    pub fn commit_staged_job(
        &mut self,
        job_id: &str,
        artifact: &ArtifactContentV1,
        binding: &TransportBindingV1,
        torrent_bytes: &[u8],
        revocations: Option<&RevocationPolicyV1>,
    ) -> Result<CommittedInstallRecord, CoordinatorError> {
        self.commit_staged_job_with_crash_hook(job_id, artifact, binding, torrent_bytes, revocations, None)
    }

    pub fn commit_staged_job_with_crash_hook(
        &mut self,
        job_id: &str,
        artifact: &ArtifactContentV1,
        binding: &TransportBindingV1,
        torrent_bytes: &[u8],
        revocations: Option<&RevocationPolicyV1>,
        inject_crash: Option<CrashPoint>,
    ) -> Result<CommittedInstallRecord, CoordinatorError> {
        let job = self.journal.jobs.get(job_id).ok_or_else(|| CoordinatorError::NotFound(job_id.into()))?.clone();
        if job.phase != TransferJobPhase::Downloading && job.phase != TransferJobPhase::Verifying {
            return Err(CoordinatorError::Conflict(format!("cannot commit job in phase {:?}", job.phase)));
        }
        if job.policy_epoch != self.journal.policy_epoch {
            return Err(CoordinatorError::PolicyRevoked("policy epoch changed before verification/commit".into()));
        }
        if let Some(exp) = job.grant_expires_at && Utc::now() > exp {
            return Err(CoordinatorError::PolicyRevoked("transfer grant expired before commit".into()));
        }
        let parsed = parse_v1_torrent_bytes(torrent_bytes).map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
        validate_binding_against_torrent(binding, artifact, &parsed).map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
        if let Some(rev) = revocations
            && (rev.is_execution_blocked(&job.artifact_id) || rev.is_binding_disabled(&job.binding_id))
        {
            return Err(CoordinatorError::PolicyRevoked("revocation received before promotion".into()));
        }

        let tx_id = format!("tx-{}", Uuid::new_v4());
        let install_id = format!("inst-{}", short_slug(&format!("{}:{}", job.artifact_id, job.group_id)));
        let payload_dir = self.root.join("payloads").join(short_slug(&job.artifact_id)).join(&job.group_id);
        let runtime_view_dir = self.root.join("runtime-views").join(&install_id);
        let metainfo_path = self.root.join("metainfo").join(format!("{}.torrent", short_slug(&job.binding_id)));

        // Step 1: Persist Preparing intent atomically before touching committed directories.
        if let Some(j) = self.journal.jobs.get_mut(job_id) { j.phase = TransferJobPhase::Verifying; j.updated_at = Utc::now(); }
        self.journal.pending_txs.insert(tx_id.clone(), InstallTransactionIntent {
            tx_id: tx_id.clone(), job_id: job_id.into(), install_id: install_id.clone(),
            artifact_id: job.artifact_id.clone(), group_id: job.group_id.clone(), stage: TxStage::Preparing,
            staging_dir: job.staging_dir.clone(), payload_dir: payload_dir.clone(), runtime_view_dir: runtime_view_dir.clone(),
            started_at: Utc::now(),
        });
        self.persist()?;
        if inject_crash == Some(CrashPoint::AfterPrepareIntent) {
            return Err(CoordinatorError::StorageIo("injected crash AfterPrepareIntent".into()));
        }

        // Step 2: Confined complete SHA-256 verification of EVERY mapped payload file in staging!
        let verify_res: Result<(Vec<VerifiedFileRecord>, u64), CoordinatorError> = (|| {
            let art_pins: BTreeMap<&str, &crate::contracts::ArtifactFilePin> = artifact.files.iter().map(|f| (f.path.as_str(), f)).collect();
            let mut verified_files = Vec::with_capacity(binding.torrent_to_artifact_path_mapping.len());
            let mut total_bytes: u64 = 0;
            for m in &binding.torrent_to_artifact_path_mapping {
                let pin = art_pins.get(m.artifact_path.as_str()).ok_or_else(|| CoordinatorError::HashMismatch(m.artifact_path.clone()))?;
                let expected_size = parse_uint64_decimal(&pin.size_decimal).map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
                let (actual_size, actual_sha) = sha256_file_confined(&job.staging_dir, &m.torrent_path)?;
                if actual_size != expected_size || actual_sha != pin.sha256 {
                    return Err(CoordinatorError::HashMismatch(format!(
                        "file '{}' failed verification (size {actual_size}/{expected_size}, sha {actual_sha}/{})", m.torrent_path, pin.sha256
                    )));
                }
                total_bytes = total_bytes.checked_add(actual_size).ok_or_else(|| CoordinatorError::HashMismatch("byte overflow".into()))?;
                verified_files.push(VerifiedFileRecord { path: m.artifact_path.clone(), size_bytes: actual_size, sha256: actual_sha });
            }
            Ok((verified_files, total_bytes))
        })();
        let (verified_files, total_bytes) = match verify_res {
            Ok(v) => v,
            Err(e) => {
                self.journal.pending_txs.remove(&tx_id);
                if let Some(j) = self.journal.jobs.get_mut(job_id) { j.phase = TransferJobPhase::Downloading; j.updated_at = Utc::now(); }
                let _ = self.persist();
                return Err(e);
            }
        };
        if let Some(tx) = self.journal.pending_txs.get_mut(&tx_id) { tx.stage = TxStage::VerifiedStaged; }
        self.persist()?;
        if inject_crash == Some(CrashPoint::AfterVerifyStaged) {
            return Err(CoordinatorError::StorageIo("injected crash AfterVerifyStaged".into()));
        }

        // Step 3: Store exact metainfo outside runtime view and promote verified payload files into coordinator-owned dir.
        write_owner_only_atomically(&metainfo_path, torrent_bytes).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        make_owner_only_dir(&payload_dir).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        for m in &binding.torrent_to_artifact_path_mapping {
            let src = job.staging_dir.join(&m.torrent_path);
            let dst = payload_dir.join(&m.torrent_path);
            if let Some(p) = dst.parent() { make_owner_only_dir(p).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?; }
            set_owner_only_file_permissions(&src).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
            if dst.exists() { let _ = fs::remove_file(&dst); }
            // Same-volume atomic rename avoids duplicating multi-GB weights; fall back to copy on EXDEV.
            if fs::rename(&src, &dst).is_err() {
                let tmp_dst = dst.with_extension("cloak.tmp");
                fs::copy(&src, &tmp_dst).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
                set_owner_only_file_permissions(&tmp_dst).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
                fs::rename(&tmp_dst, &dst).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
            }
        }
        if let Some(tx) = self.journal.pending_txs.get_mut(&tx_id) { tx.stage = TxStage::PayloadPromoted; }
        self.persist()?;
        if inject_crash == Some(CrashPoint::AfterPayloadPromote) {
            return Err(CoordinatorError::StorageIo("injected crash AfterPayloadPromote".into()));
        }

        // Step 4: Materialize exact runtime view containing ONLY `group.required_paths` (zero extra files -> ModelPin compatible!).
        let group = artifact.runtime_groups.iter().find(|g| g.id == job.group_id)
            .ok_or_else(|| CoordinatorError::NotFound(job.group_id.clone()))?;
        let req_set: BTreeSet<&str> = group.required_paths.iter().map(String::as_str).collect();
        if runtime_view_dir.exists() { fs::remove_dir_all(&runtime_view_dir).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?; }
        make_owner_only_dir(&runtime_view_dir).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        for m in &binding.torrent_to_artifact_path_mapping {
            if req_set.contains(m.artifact_path.as_str()) {
                let src = payload_dir.join(&m.torrent_path);
                let dst = runtime_view_dir.join(&m.artifact_path);
                link_or_copy_owned(&src, &dst)?;
            }
        }
        if let Some(tx) = self.journal.pending_txs.get_mut(&tx_id) { tx.stage = TxStage::RuntimeMaterialized; }
        self.persist()?;
        if inject_crash == Some(CrashPoint::AfterRuntimeView) {
            return Err(CoordinatorError::StorageIo("injected crash AfterRuntimeView".into()));
        }

        // Step 5: Atomic final receipt & InstallPin lease commit!
        let now = Utc::now();
        let repo_id = artifact.immutable_sources.first().map(|s| s.repo_id.clone());
        let receipt = CommittedInstallRecord {
            install_id: install_id.clone(), tx_id: tx_id.clone(), artifact_id: job.artifact_id.clone(),
            group_id: job.group_id.clone(), binding_id: job.binding_id.clone(),
            repo_id, license_spdx: None, payload_dir, runtime_view_dir,
            metainfo_path, files: verified_files, total_bytes, runtime_state: RuntimeState::Stopped,
            verified_at: now, verifier_version: "cloak-model-share-v1".into(),
        };
        self.journal.installs.insert(install_id.clone(), receipt.clone());
        self.insert_lease(format!("pin-{install_id}"), LeaseKind::InstallPin, job.artifact_id.clone(), job.group_id.clone(), Some(install_id.clone()), now);
        self.journal.leases.remove(&format!("lease-job-{job_id}"));
        self.journal.pending_txs.remove(&tx_id);
        if let Some(j) = self.journal.jobs.get_mut(job_id) {
            j.phase = TransferJobPhase::Completed;
            j.downloaded_bytes = total_bytes;
            j.updated_at = now;
        }
        let _ = fs::remove_dir_all(&job.staging_dir);
        self.emit_event(Some(job_id.into()), "install_committed", format!("Committed verified install {install_id}"));
        self.persist()?;
        Ok(receipt)
    }

    /// Acquires a runtime lease (separating `Installed` from `Ready`, `LIFE-01`).
    pub fn mark_runtime_ready(&mut self, install_id: &str) -> Result<String, CoordinatorError> {
        let inst = self.journal.installs.get_mut(install_id).ok_or_else(|| CoordinatorError::NotFound(install_id.into()))?;
        inst.runtime_state = RuntimeState::Ready;
        let (art_id, group_id) = (inst.artifact_id.clone(), inst.group_id.clone());
        let lease_id = format!("lease-rt-{install_id}");
        self.insert_lease(lease_id.clone(), LeaseKind::LoadedRuntime, art_id, group_id, Some(install_id.into()), Utc::now());
        self.persist()?;
        Ok(lease_id)
    }

    pub fn release_runtime_lease(&mut self, install_id: &str) -> Result<(), CoordinatorError> {
        if let Some(inst) = self.journal.installs.get_mut(install_id) { inst.runtime_state = RuntimeState::Stopped; }
        self.journal.leases.remove(&format!("lease-rt-{install_id}"));
        self.persist()
    }

    /// Updates human-readable metadata (`repo_id`, `license_spdx`) on a committed install (`B6`).
    pub fn set_install_metadata(&mut self, install_id: &str, repo_id: Option<String>, license_spdx: Option<String>) -> Result<(), CoordinatorError> {
        let inst = self.journal.installs.get_mut(install_id).ok_or_else(|| CoordinatorError::NotFound(install_id.into()))?;
        if repo_id.is_some() { inst.repo_id = repo_id; }
        if license_spdx.is_some() { inst.license_spdx = license_spdx; }
        self.persist()
    }

    fn share_permission_path(root: &Path, artifact_id: &str) -> Result<PathBuf, CoordinatorError> {
        let hex = artifact_id.strip_prefix("sha256:")
            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| CoordinatorError::HashMismatch(format!("invalid artifact id '{artifact_id}'")))?;
        Ok(root.join("rights").join(format!("{hex}.json")))
    }

    /// Stores the exact artifact and rights decision a verified package is committed with. Callers run it
    /// before `commit_staged_job`, so a failed write fails the commit instead of leaving an unshareable install.
    pub fn store_share_permission(&self, artifact: &ArtifactContentV1, rights: &RedistributionRightsDecision) -> Result<(), CoordinatorError> {
        let artifact_id = artifact.artifact_id().map_err(|e| CoordinatorError::HashMismatch(e.to_string()))?;
        let record = SharePermissionRecord { artifact: artifact.clone(), rights: rights.clone() };
        let bytes = serde_json::to_vec_pretty(&record).map_err(|e| CoordinatorError::StorageIo(e.to_string()))?;
        write_owner_only_atomically(&Self::share_permission_path(&self.root, &artifact_id)?, &bytes)
            .map_err(|e| CoordinatorError::StorageIo(e.to_string()))
    }

    /// Loads the stored permission for a committed install. Without one, sharing is refused: the
    /// install must be installed again to be shared.
    pub fn load_share_permission(&self, inst: &CommittedInstallRecord) -> Result<SharePermissionRecord, CoordinatorError> {
        Self::read_share_permission(&self.root, inst)
    }

    pub(crate) fn read_share_permission(root: &Path, inst: &CommittedInstallRecord) -> Result<SharePermissionRecord, CoordinatorError> {
        let raw = fs::read(Self::share_permission_path(root, &inst.artifact_id)?)
            .map_err(|e| CoordinatorError::RightsDenied(format!("no stored sharing permission for this install ({e}); install it again to share it")))?;
        let record: SharePermissionRecord = serde_json::from_slice(&raw)
            .map_err(|e| CoordinatorError::RightsDenied(format!("invalid stored sharing permission: {e}")))?;
        let stored_id = record.artifact.artifact_id().map_err(|e| CoordinatorError::RightsDenied(e.to_string()))?;
        if stored_id != inst.artifact_id {
            return Err(CoordinatorError::RightsDenied("stored sharing permission does not match this install".into()));
        }
        Ok(record)
    }

    /// Authorizes a separate read-only sharing session on an already-committed install (`ART-05`, `QOS-01`, `AUTH-01`).
    /// Refuses while the arbiter pauses seeding or offers no upload rate, so no record is written then.
    #[allow(clippy::too_many_arguments)]
    pub fn start_share(
        &mut self,
        install_id: &str,
        artifact: &ArtifactContentV1,
        rights: &RedistributionRightsDecision,
        revocations: Option<&RevocationPolicyV1>,
        arbiter: &ComputeArbiterDecision,
        sandbox_enforced: bool,
        upload_cap_bps: Option<u64>,
        byte_budget: u64,
        ttl_hours: u64,
    ) -> Result<ActiveShareRecord, CoordinatorError> {
        let inst = self.journal.installs.get(install_id).ok_or_else(|| CoordinatorError::NotFound(install_id.into()))?.clone();
        check_model_transfer_allowed(self.journal.security_profile, self.journal.offline_session_enforced, ModelTransferSource::P2pSeeding, "Model sharing")
            .map_err(CoordinatorError::PolicyRevoked)?;
        if !sandbox_enforced {
            return Err(CoordinatorError::SandboxUnavailable("OS worker confinement unavailable — sharing disabled".into()));
        }
        if let Some((_, reason)) = self.journal.seed_reservations().find(|(id, _)| *id == install_id) {
            return Err(CoordinatorError::Conflict(reason.into()));
        }
        if !rights.allows_curated_sharing(artifact).map_err(|e| CoordinatorError::RightsDenied(e.to_string()))? {
            return Err(CoordinatorError::RightsDenied("artifact does not hold an approved CuratedPublicSwarm redistribution rights decision".into()));
        }
        if revocations.is_some_and(|r| r.is_redistribution_prohibited(&inst.artifact_id) || r.is_binding_disabled(&inst.binding_id)) {
            return Err(CoordinatorError::PolicyRevoked("redistribution revoked by policy".into()));
        }
        if !arbiter.allow_model_seeding {
            return Err(CoordinatorError::QoSPaused(arbiter.seeding_pause_reasons.join(", ")));
        }
        let cap = upload_cap_bps.unwrap_or(DEFAULT_MODEL_SEEDING_UPLOAD_BPS).max(65_536).min(arbiter.recommended_upload_bps);
        if cap == 0 {
            return Err(CoordinatorError::QoSPaused("no upload rate is available".into()));
        }
        let now = Utc::now();
        let share_id = format!("share-{}", Uuid::new_v4());
        let rec = ActiveShareRecord {
            share_id: share_id.clone(), install_id: install_id.into(), artifact_id: inst.artifact_id.clone(),
            group_id: inst.group_id.clone(), binding_id: inst.binding_id.clone(), state: SharingState::Active,
            policy_epoch: self.journal.policy_epoch, upload_cap_bps: cap, byte_budget, bytes_uploaded: 0,
            expires_at: now + ChronoDuration::hours(ttl_hours.clamp(1, 24 * 30) as i64),
            pause_reasons: Vec::new(), updated_at: now,
        };
        self.insert_lease(format!("lease-seed-{share_id}"), LeaseKind::ActiveSeed, inst.artifact_id, inst.group_id, Some(install_id.into()), now);
        self.journal.shares.insert(share_id.clone(), rec.clone());
        self.emit_event(None, "share_started", format!("Sharing {install_id}"));
        self.persist()?;
        Ok(rec)
    }

    /// Ends a sharing session once, in one write: records its final upload count and the plain reason,
    /// and releases its seed lease while preserving committed model files (`LIFE-02`). Returns `false`,
    /// changing nothing, when the share had already ended.
    pub fn end_share(&mut self, share_id: &str, bytes_uploaded: u64, reason: &str) -> Result<bool, CoordinatorError> {
        self.record_share_stop(share_id, bytes_uploaded, Ok(reason))
    }

    /// An unconfirmed worker may still be reading the model. Keep its lease until restart recovery.
    pub(crate) fn record_share_stop(&mut self, share_id: &str, bytes_uploaded: u64, outcome: Result<&str, &str>) -> Result<bool, CoordinatorError> {
        let share = self.journal.shares.get_mut(share_id).ok_or_else(|| CoordinatorError::NotFound(share_id.into()))?;
        if matches!(share.state, SharingState::Stopped | SharingState::Failed) {
            return Ok(false);
        }
        let (state, reason, event) = match outcome {
            Ok(reason) => {
                self.journal.leases.remove(&format!("lease-seed-{share_id}"));
                (SharingState::Stopped, reason, "share_stopped")
            }
            Err(reason) => (SharingState::Failed, reason, "share_stop_unconfirmed"),
        };
        share.state = state;
        share.bytes_uploaded = bytes_uploaded;
        share.pause_reasons = vec![reason.to_string()];
        share.updated_at = Utc::now();
        self.emit_event(None, event, format!("Share {share_id}: {reason}"));
        self.persist()?;
        Ok(true)
    }

    /// Releases the user's install pin and deletes underlying payload/runtime files ONLY when zero
    /// active runtime, seed, or job leases remain (`LIFE-02`, `STORE-03`).
    pub fn remove_install(&mut self, install_id: &str) -> Result<bool, CoordinatorError> {
        let inst = self.journal.installs.get(install_id).ok_or_else(|| CoordinatorError::NotFound(install_id.into()))?.clone();
        self.journal.leases.remove(&format!("pin-{install_id}"));
        let still_leased = self.journal.leases.values().any(|l| {
            l.artifact_id == inst.artifact_id && l.group_id == inst.group_id
        });
        if still_leased {
            // Keep underlying files intact while an active runtime/seed/job lease still holds them!
            self.emit_event(None, "install_unpinned_deferred_gc", format!("Unpinned {install_id}; underlying files held by active lease"));
            self.persist()?;
            return Ok(false);
        }
        let _ = fs::remove_dir_all(&inst.runtime_view_dir);
        let _ = fs::remove_dir_all(&inst.payload_dir);
        self.journal.installs.remove(install_id);
        self.emit_event(None, "install_removed", format!("Removed {install_id} and reclaimed storage"));
        self.persist()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bencode::{build_v1_torrent_bytes, parse_v1_torrent_bytes};
    use crate::contracts::{ArtifactFilePin, ArtifactSourcePin, DiscoveryPolicy, OriginPolicy, RedistributionScope, RuntimeGroupSpec, TorrentPathMappingEntry};
    use crate::transport::{RqbitTransport, TransferMode, TransferSessionSpec};
    use cloak_core::{ComputeArbiterInput, MemoryPressureLevel, evaluate_compute_arbitration};
    use std::net::Ipv4Addr;

    fn fixture() -> (Vec<u8>, Vec<u8>, Vec<u8>, ArtifactContentV1, TransportBindingV1, RedistributionRightsDecision) {
        let weights: Vec<u8> = (0..32_768u32).map(|i| (i.wrapping_mul(13) & 0xff) as u8).collect();
        let notice = b"Apache License 2.0\n".to_vec();
        let torrent = build_v1_torrent_bytes("pilot-gguf", &[("weights.gguf", &weights), ("LICENSE", &notice)], 16_384, None).unwrap();
        let parsed = parse_v1_torrent_bytes(&torrent).unwrap();
        let art = ArtifactContentV1 {
            schema_version: 1,
            immutable_sources: vec![ArtifactSourcePin { kind: "huggingface".into(), repo_id: "HuggingFaceTB/SmolLM2-360M-Instruct-GGUF".into(), revision_sha: "593b5a2e04c8f3e4ee880263f93e0bd2901ad47f".into() }],
            files: vec![
                ArtifactFilePin { path: "LICENSE".into(), size_decimal: notice.len().to_string(), sha256: hex::encode(Sha256::digest(&notice)), role: "notice".into() },
                ArtifactFilePin { path: "weights.gguf".into(), size_decimal: weights.len().to_string(), sha256: hex::encode(Sha256::digest(&weights)), role: "weights".into() },
            ],
            runtime_groups: vec![RuntimeGroupSpec { id: "gguf-q8".into(), required_paths: vec!["weights.gguf".into()] }],
            declared_license_and_notice_paths: vec!["LICENSE".into()],
        };
        let art_id = art.artifact_id().unwrap();
        let binding = TransportBindingV1 {
            schema_version: 1, artifact_id: art_id.clone(), group_id: "gguf-q8".into(),
            metainfo_sha256: parsed.metainfo_sha256, metainfo_length_decimal: parsed.metainfo_length.to_string(),
            raw_info_sha256: parsed.raw_info_sha256, raw_info_length_decimal: parsed.raw_info_length.to_string(),
            infohash_v1: parsed.infohash_v1,
            torrent_to_artifact_path_mapping: vec![
                TorrentPathMappingEntry { torrent_path: "weights.gguf".into(), artifact_path: "weights.gguf".into(), length_decimal: weights.len().to_string() },
                TorrentPathMappingEntry { torrent_path: "LICENSE".into(), artifact_path: "LICENSE".into(), length_decimal: notice.len().to_string() },
            ],
            approved_metadata_urls: vec!["https://regents.sh/cloak/catalog/pilot.torrent".into()],
            approved_origin_policy: OriginPolicy { allowed_https_origins: vec!["https://huggingface.co".into()], allow_approved_cdn_redirects: true },
            allowed_discovery_policy: DiscoveryPolicy { approved_trackers: vec![], allow_dht: false, allow_pex: false, allow_lsd: false, allow_port_mapping: false },
        };
        let rights = RedistributionRightsDecision {
            schema_version: 1, artifact_id: art_id, spdx_expression: "Apache-2.0".into(), source_gated: false,
            evidence_urls_and_revisions: vec!["https://huggingface.co/HuggingFaceTB/SmolLM2-360M-Instruct-GGUF/commit/593b5a2e04c8f3e4ee880263f93e0bd2901ad47f".into()],
            required_notice_paths: vec!["LICENSE".into()], allowed_scope: RedistributionScope::CuratedPublicSwarm,
            reviewer: "regents-release".into(), decision_revision: 1,
        };
        (weights, notice, torrent, art, binding, rights)
    }

    /// Re-opens after dropping a prior coordinator in the same process. Absorbs the brief
    /// Unix fork/exec `FD_CLOEXEC` window when parallel tests spawn subprocesses while `flock` is held.
    fn reopen_after_drop(dir: &Path) -> ModelDistributionCoordinator {
        for attempt in 0..20 {
            match ModelDistributionCoordinator::open(dir) {
                Ok(c) => return c,
                Err(CoordinatorError::OwnedElsewhere(_)) if attempt + 1 < 20 => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("reopen_after_drop failed on attempt {attempt}: {e}"),
            }
        }
        unreachable!()
    }

    #[test]
    fn crash_point_matrix_leases_gc_corrupt_journal_and_symlink_defenses() {
        let (weights, notice, torrent, art, binding, rights) = fixture();

        // 1. Every crash boundary (`STORE-04`) reconciles deterministically with ZERO false Installed state!
        for cp in [CrashPoint::AfterPrepareIntent, CrashPoint::AfterVerifyStaged, CrashPoint::AfterPayloadPromote, CrashPoint::AfterRuntimeView] {
            let tmp = tempfile::tempdir().unwrap();
            let mut c = ModelDistributionCoordinator::open(tmp.path()).unwrap();
            c.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
            let plan = c.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
            let job = c.start_install_job("idem-crash", &plan, ModelTransferSource::P2pDownload, 100 << 20, true, 3600).unwrap();
            fs::write(job.staging_dir.join("weights.gguf"), &weights).unwrap();
            fs::write(job.staging_dir.join("LICENSE"), &notice).unwrap();
            assert!(c.commit_staged_job_with_crash_hook(&job.job_id, &art, &binding, &torrent, None, Some(cp)).is_err());
            // The crashed owner is gone; reopen must reconcile cleanly, zero committed installs, zero false Ready!
            drop(c);
            let reopened = reopen_after_drop(tmp.path());
            assert!(reopened.journal.installs.is_empty(), "crash at {cp:?} must NOT leave a committed install");
            assert!(reopened.journal.pending_txs.is_empty());
            assert_eq!(reopened.journal.jobs[&job.job_id].phase, TransferJobPhase::Failed);
        }

        // 2. Corrupt journal fails closed (never resets to empty store).
        let tmp_corrupt = tempfile::tempdir().unwrap();
        let _ = ModelDistributionCoordinator::open(tmp_corrupt.path()).unwrap();
        fs::write(tmp_corrupt.path().join("model-share/state/journal.json"), b"{corrupt").unwrap();
        assert!(matches!(ModelDistributionCoordinator::open(tmp_corrupt.path()), Err(CoordinatorError::CorruptJournal(_))));

        // 3. ENOSPC reservation, single-writer exclusion, symlink substitution rejection, lease-protected GC, and restart share revocation.
        let tmp = tempfile::tempdir().unwrap();
        let mut c = ModelDistributionCoordinator::open(tmp.path()).unwrap();
        c.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
        let plan = c.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
        // ENOSPC check
        assert!(matches!(c.start_install_job("idem-enospc", &plan, ModelTransferSource::P2pDownload, 1024, true, 3600), Err(CoordinatorError::InsufficientSpace { .. })));
        let job = c.start_install_job("idem-1", &plan, ModelTransferSource::P2pDownload, 100 << 20, true, 3600).unwrap();
        // Idempotent retry returns same job; different key on same artifact/group fails single-writer conflict!
        assert_eq!(c.start_install_job("idem-1", &plan, ModelTransferSource::P2pDownload, 100 << 20, true, 3600).unwrap().job_id, job.job_id);
        assert!(matches!(c.start_install_job("idem-2", &plan, ModelTransferSource::P2pDownload, 100 << 20, true, 3600), Err(CoordinatorError::Conflict(_))));
        // Symlink substitution attack in staging fails closed!
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside.gguf"); fs::write(&outside, &weights).unwrap();
            std::os::unix::fs::symlink(&outside, job.staging_dir.join("weights.gguf")).unwrap();
            fs::write(job.staging_dir.join("LICENSE"), &notice).unwrap();
            assert!(matches!(c.commit_staged_job(&job.job_id, &art, &binding, &torrent, None), Err(CoordinatorError::UnsafePath(_))));
            fs::remove_file(job.staging_dir.join("weights.gguf")).unwrap();
        }
        // Real staging commit -> exact runtime view contains ONLY `weights.gguf` (NO LICENSE or .torrent -> ModelPin compatible!).
        fs::write(job.staging_dir.join("weights.gguf"), &weights).unwrap();
        fs::write(job.staging_dir.join("LICENSE"), &notice).unwrap();
        let inst = c.commit_staged_job(&job.job_id, &art, &binding, &torrent, None).unwrap();
        assert!(inst.runtime_view_dir.join("weights.gguf").is_file());
        assert!(!inst.runtime_view_dir.join("LICENSE").exists(), "runtime view must contain ONLY required runtime files");
        assert!(inst.payload_dir.join("LICENSE").is_file() && inst.metainfo_path.is_file());
        // Mark runtime Ready + start sharing -> remove_install MUST NOT delete leased files!
        c.mark_runtime_ready(&inst.install_id).unwrap();
        let idle_arb = arbiter(true, false);
        let share = c.start_share(&inst.install_id, &art, &rights, None, &idle_arb, true, None, 10 << 30, 24).unwrap();
        assert_eq!(share.state, SharingState::Active);
        assert!(!c.remove_install(&inst.install_id).unwrap(), "GC MUST NOT delete files held by active runtime/seed leases");
        assert!(inst.payload_dir.join("weights.gguf").is_file());
        // Ending the share preserves committed files and happens once; releasing leases lets GC reclaim.
        assert!(c.end_share(&share.share_id, 42, "Stopped.").unwrap());
        assert!(!c.end_share(&share.share_id, 99, "Stopped.").unwrap());
        assert_eq!(c.journal.shares[&share.share_id].bytes_uploaded, 42);
        assert!(!c.journal.leases.contains_key(&format!("lease-seed-{}", share.share_id)));
        assert!(inst.payload_dir.join("weights.gguf").is_file());
        c.release_runtime_lease(&inst.install_id).unwrap();
        assert!(c.remove_install(&inst.install_id).unwrap());
        assert!(!inst.payload_dir.exists() && !inst.runtime_view_dir.exists());
    }

    fn owner_with_https_job(dir: &Path) -> (ModelDistributionCoordinator, TransferJobRecord) {
        let (_, _, _, art, binding, rights) = fixture();
        let mut owner = ModelDistributionCoordinator::open(dir).unwrap();
        owner.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
        let plan = owner.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
        let job = owner.start_install_job("https-job", &plan, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600).unwrap();
        (owner, job)
    }

    #[test]
    fn status_reads_never_disturb_a_running_download_and_completion_commits() {
        let (weights, notice, torrent, art, binding, _) = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let (mut owner, job) = owner_with_https_job(tmp.path());
        fs::write(job.staging_dir.join("weights.gguf"), &weights).unwrap();
        fs::write(job.staging_dir.join("LICENSE"), &notice).unwrap();
        let journal_path = tmp.path().join("model-share/state/journal.json");
        let before = fs::read(&journal_path).unwrap();

        for _ in 0..3 {
            let seen = ModelDistributionCoordinator::read_journal(tmp.path()).unwrap();
            assert_eq!(seen.jobs[&job.job_id].phase, TransferJobPhase::Downloading);
            assert!(seen.leases.contains_key(&format!("lease-job-{}", job.job_id)));
        }
        assert_eq!(fs::read(&journal_path).unwrap(), before, "reading status must not write the journal");
        assert!(matches!(ModelDistributionCoordinator::open(tmp.path()), Err(CoordinatorError::OwnedElsewhere(_))));

        let inst = owner.commit_staged_job(&job.job_id, &art, &binding, &torrent, None).unwrap();
        let after = ModelDistributionCoordinator::read_journal(tmp.path()).unwrap();
        assert_eq!(after.jobs[&job.job_id].phase, TransferJobPhase::Completed);
        assert!(after.installs.contains_key(&inst.install_id));
    }

    #[test]
    fn recovery_runs_only_after_the_previous_owner_is_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let (owner, job) = owner_with_https_job(tmp.path());
        drop(owner);
        let next = reopen_after_drop(tmp.path());
        assert_eq!(next.journal.jobs[&job.job_id].phase, TransferJobPhase::Paused);
        assert!(!next.journal.leases.contains_key(&format!("lease-job-{}", job.job_id)));
    }

    #[test]
    fn unchanged_policy_keeps_the_epoch() {
        let (_, _, _, art, binding, rights) = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let mut c = ModelDistributionCoordinator::open(tmp.path()).unwrap();
        let (epoch, _, _) = c.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
        let plan = c.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
        assert_eq!(c.sync_policy(SecurityProfile::PrivateCloud, false).unwrap(), (epoch, vec![], vec![]));
        assert_eq!(c.journal.policy_epoch, epoch);
        let job = c.start_install_job("before-resync", &plan, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600).unwrap();

        let (bumped, _, _) = c.sync_policy(SecurityProfile::LocalOnly, false).unwrap();
        assert_eq!(bumped, epoch + 1);
        c.cancel_job(&job.job_id).unwrap();
        assert!(matches!(
            c.start_install_job("stale", &plan, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600),
            Err(CoordinatorError::PolicyRevoked(_))
        ));
        let fresh = c.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
        // Strict LocalOnly (05fdec51) rejects external HTTPS provisioning while allowing offline LocalImport.
        assert!(matches!(
            c.start_install_job("fresh-https", &fresh, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600),
            Err(CoordinatorError::PolicyRevoked(_))
        ));
        assert!(c.start_install_job("fresh-local", &fresh, ModelTransferSource::LocalImport, 100 << 20, true, 3600).is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn end_to_end_one_artifact_p2p_download_verify_commit_and_separate_seed_session() {
        let (weights, notice, torrent, art, binding, rights) = fixture();
        let origin_seed_dir = tempfile::tempdir().unwrap();
        fs::write(origin_seed_dir.path().join("weights.gguf"), &weights).unwrap();
        fs::write(origin_seed_dir.path().join("LICENSE"), &notice).unwrap();

        let origin_seeder = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::ReadOnlySeed, torrent_bytes: torrent.clone(), target_dir: origin_seed_dir.path().to_path_buf(),
            initial_peers: vec![], approved_trackers: vec![], allow_dht: false, upload_limit_bps: None, download_limit_bps: None,
            seed_listen_addr: Some((Ipv4Addr::LOCALHOST, 0).into()), allow_loopback_peers_for_test: true, only_files: None,
        }).await.unwrap();
        for _ in 0..80 { if origin_seeder.stats().finished { break; } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
        let origin_addr = origin_seeder.listen_addr().unwrap();

        let client_tmp = tempfile::tempdir().unwrap();
        let mut coord = ModelDistributionCoordinator::open(client_tmp.path()).unwrap();
        coord.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
        let plan = coord.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
        let job = coord.start_install_job("e2e-idem-1", &plan, ModelTransferSource::P2pDownload, 100 << 20, true, 3600).unwrap();

        // Step 1: Verified-first download into coordinator-allocated private staging (`disable_upload: true`).
        let dl = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::DownloadNoUpload, torrent_bytes: torrent.clone(), target_dir: job.staging_dir.clone(),
            initial_peers: vec![origin_addr], approved_trackers: vec![], allow_dht: false, upload_limit_bps: None, download_limit_bps: None,
            seed_listen_addr: None, allow_loopback_peers_for_test: true, only_files: None,
        }).await.unwrap();
        let dl_stats = dl.wait_until_completed(std::time::Duration::from_secs(20)).await.unwrap();
        assert_eq!(dl_stats.uploaded_bytes, 0);
        dl.stop().await; // Quiesce writer BEFORE verification/promotion!
        origin_seeder.stop().await;

        // Step 2: Trusted SHA-256 verification + atomic commit + exact runtime view.
        let inst = coord.commit_staged_job(&job.job_id, &art, &binding, &torrent, None).unwrap();
        assert_eq!(fs::read(inst.runtime_view_dir.join("weights.gguf")).unwrap(), weights);
        assert!(!inst.runtime_view_dir.join("LICENSE").exists());

        // Step 3: Separate explicitly consented read-only seed session serving a second downloader!
        let idle_arb = arbiter(true, false);
        let share = coord.start_share(&inst.install_id, &art, &rights, None, &idle_arb, true, Some(DEFAULT_MODEL_SEEDING_UPLOAD_BPS), 10 << 30, 24).unwrap();
        assert_eq!(share.state, SharingState::Active);
        let peer_seeder = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::ReadOnlySeed, torrent_bytes: fs::read(&inst.metainfo_path).unwrap(), target_dir: inst.payload_dir.clone(),
            initial_peers: vec![], approved_trackers: vec![], allow_dht: false, upload_limit_bps: Some(share.upload_cap_bps as u32), download_limit_bps: None,
            seed_listen_addr: Some((Ipv4Addr::LOCALHOST, 0).into()), allow_loopback_peers_for_test: true, only_files: None,
        }).await.unwrap();
        for _ in 0..80 { if peer_seeder.stats().finished { break; } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
        let peer2_dir = tempfile::tempdir().unwrap();
        let peer2 = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::DownloadNoUpload, torrent_bytes: torrent, target_dir: peer2_dir.path().to_path_buf(),
            initial_peers: vec![peer_seeder.listen_addr().unwrap()], approved_trackers: vec![], allow_dht: false, upload_limit_bps: None, download_limit_bps: None,
            seed_listen_addr: None, allow_loopback_peers_for_test: true, only_files: None,
        }).await.unwrap();
        let p2_stats = peer2.wait_until_completed(std::time::Duration::from_secs(20)).await.unwrap();
        assert!(p2_stats.finished && p2_stats.uploaded_bytes == 0);
        assert_eq!(fs::read(peer2_dir.path().join("weights.gguf")).unwrap(), weights);
        peer2.stop().await;
        peer_seeder.stop().await;
        coord.end_share(&share.share_id, 0, "Stopped.").unwrap();
    }

    fn arbiter(on_ac_power: bool, active_model_install: bool) -> ComputeArbiterDecision {
        evaluate_compute_arbitration(&ComputeArbiterInput {
            host_ram_bytes: 32 << 30, free_ram_bytes: 20 << 30, memory_pressure: MemoryPressureLevel::Normal,
            foreground_human_active: false, active_coding_turns: 0, active_paid_commitments: 0, nearest_commitment_deadline_secs: None,
            darkbloom_serving_active: false, yukon_sprint_active: false, on_ac_power, thermal_nominal: true,
            user_idle_secs: 600, min_idle_secs_for_yield: 180, metered_or_unknown_network: false, disk_pressure_high: false,
            requested_upload_cap_bps: None, active_model_install,
        })
    }

    #[test]
    fn a_share_never_uploads_faster_than_the_arbiter_allows_and_a_refusal_writes_nothing() {
        let (weights, notice, torrent, art, binding, rights) = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let mut c = ModelDistributionCoordinator::open(tmp.path()).unwrap();
        c.sync_policy(SecurityProfile::PrivateCloud, false).unwrap();
        let plan = c.plan_install(&art, &binding, Some(&rights), TrustBadge::RegentsCurated, None, true).unwrap();
        let job = c.start_install_job("cap", &plan, ModelTransferSource::HttpsProvisioning, 100 << 20, true, 3600).unwrap();
        fs::write(job.staging_dir.join("weights.gguf"), &weights).unwrap();
        fs::write(job.staging_dir.join("LICENSE"), &notice).unwrap();
        let inst = c.commit_staged_job(&job.job_id, &art, &binding, &torrent, None).unwrap();

        // A busy machine halves the arbiter's rate; the share's cap follows it down.
        let busy = arbiter(true, true);
        let share = c.start_share(&inst.install_id, &art, &rights, None, &busy, true, Some(DEFAULT_MODEL_SEEDING_UPLOAD_BPS), 10 << 30, 24).unwrap();
        assert!(busy.recommended_upload_bps < DEFAULT_MODEL_SEEDING_UPLOAD_BPS);
        assert_eq!(share.upload_cap_bps, busy.recommended_upload_bps);
        c.end_share(&share.share_id, 0, "Stopped.").unwrap();

        // A paused arbiter, or one offering no rate, is refused before any share or lease is written.
        let mut no_rate = arbiter(true, false);
        no_rate.recommended_upload_bps = 0;
        for refused in [arbiter(false, false), no_rate] {
            let before = (c.journal.shares.len(), c.journal.leases.len());
            assert!(matches!(
                c.start_share(&inst.install_id, &art, &rights, None, &refused, true, None, 10 << 30, 24),
                Err(CoordinatorError::QoSPaused(_))
            ));
            assert_eq!((c.journal.shares.len(), c.journal.leases.len()), before);
        }
    }
}
