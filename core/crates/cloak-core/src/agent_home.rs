//! Personal Agent Home (Stages 1–2):
//! - 6-dimension `PolicySnapshot` + monotonic persisted `policy_epoch` & canonical `posture_hash`
//! - 8-object canonical vocabulary (`Principal`, `PolicySnapshot`, `Resource`, `Grant`,
//!   `OperationDescriptor`, `Proposal`, `DurableJob` + `JobJournal`, `ExecutionReceiptRecord`)
//! - Lattice Intersection Authority (`OwnerPolicy ∩ Grant ∩ ProjectPack ∩ RemoteLease ∩ TaskLimits`)
//!   with hard-blocked scopes (`readFinancialInfo`, `externalPublication`, `modifySecurityPosture`),
//!   non-self-escalation, child narrowing (`child <= parent`), and zero clearnet exceptions
//! - Stage 2 `ProjectContextPackStore` with rehearsed `Proposal`s, exact-epoch approval binding,
//!   non-overwriting `0600` handoff commits, Ed25519 signed receipts, and read-time `O_NOFOLLOW`
//!   SHA-256 + `PrivacyShield` re-verification.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::jcs::sha256_prefixed_jcs;
use crate::job_record::{sign_digest, verify_digest_signature};
use crate::privacy_shield::PrivacyShield;
use crate::private_inbox::{is_refused_secret_file, safe_library_slug};
use crate::science::reject_any_symlink_in_path;
use crate::security_profile::SecurityProfile;
use crate::storage::{SyncedJsonStore, make_owner_only_dir, write_owner_only_atomically};
use crate::task_grant::ReceiptVisibilityPolicy;

const MAX_HANDOFF_BYTES: usize = 64 * 1024;
const MAX_PROPOSAL_TTL_SECS: i64 = 900;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AgentHomeError {
    #[error("Agent Home blocked ({code}): {message}")]
    Coded { status: u16, code: &'static str, message: String },
    #[error("Invalid request: {0}")]
    Invalid(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Storage blocked due to an error: {0}")]
    Storage(String),
}

impl AgentHomeError {
    pub fn denied(code: &'static str, msg: impl Into<String>) -> Self {
        Self::Coded { status: 403, code, message: msg.into() }
    }
    pub fn integrity(code: &'static str, msg: impl Into<String>) -> Self {
        Self::Coded { status: 409, code, message: msg.into() }
    }

    pub const fn code(&self) -> &'static str {
        match self {
            Self::Coded { code, .. } => code,
            Self::Invalid(_) => "invalid_request",
            Self::NotFound(_) => "not_found",
            Self::Storage(_) => "storage_failed_closed",
        }
    }

    pub const fn http_status(&self) -> u16 {
        match self {
            Self::Coded { status, .. } => *status,
            Self::Invalid(_) => 400,
            Self::NotFound(_) => 404,
            Self::Storage(_) => 503,
        }
    }
}

impl From<std::io::Error> for AgentHomeError {
    fn from(e: std::io::Error) -> Self {
        Self::Storage(e.to_string())
    }
}

fn ensure(cond: bool, err: impl FnOnce() -> AgentHomeError) -> Result<(), AgentHomeError> {
    if cond { Ok(()) } else { Err(err()) }
}

// ---- 1. Canonical 8-Object Vocabulary ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilityScope {
    ReadLibraryFiles,
    ReadAiProfile,
    ReadMemory,
    ReadProjects,
    WriteDrafts,
    ReadPackHandoffs,
    WritePackHandoffs,
    OperateLocalAi,
    OperateWorkService,
    ReserveDevice,
    ReadFinancialInfo,
    ExternalPublication,
    ModifySecurityPosture,
}

impl CapabilityScope {
    pub const HARD_BLOCKED: [Self; 3] = [
        Self::ReadFinancialInfo,
        Self::ExternalPublication,
        Self::ModifySecurityPosture,
    ];

    pub const fn is_hard_blocked(self) -> bool {
        matches!(self, Self::ReadFinancialInfo | Self::ExternalPublication | Self::ModifySecurityPosture)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrincipalKind {
    Owner,
    LocalApp,
    ConfinedHelper,
    SealedVmRunner,
    RemoteMcpLease,
    LocalRoutine,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    pub principal_id: Uuid,
    pub kind: PrincipalKind,
    pub label: String,
    pub parent_principal_id: Option<Uuid>,
    pub harness_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceKind {
    ContextPack,
    LibraryFolder,
    InboxItem,
    HandoffArtifact,
    ModelArtifact,
    Notebook,
    DeviceSlot,
    ExternalService,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub resource_id: String,
    pub kind: ResourceKind,
    pub project_id: Option<Uuid>,
    pub display_label: String,
    pub content_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NetworkRequirement {
    None,
    LoopbackOnly,
    TorRequired,
    ExternalAllowed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReversibilityClass {
    ReadOnly,
    LocallyReversible,
    Compensatable,
    Irreversible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RiskTier {
    Tier0Read,
    Tier1LocalWrite,
    Tier2ExternalOrSpend,
    Tier3CustodyOrIrreversible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationDescriptor {
    pub op_id: String,
    pub domain: String,
    pub title: String,
    #[serde(default)]
    pub required_scopes: Vec<CapabilityScope>,
    pub network_requirement: NetworkRequirement,
    pub reversibility: ReversibilityClass,
    pub risk_tier: RiskTier,
    pub disclosure_scan_required: bool,
    pub remote_safe: bool,
    pub owner_auth_required: bool,
}

fn default_hard_blocked_scopes() -> Vec<CapabilityScope> {
    CapabilityScope::HARD_BLOCKED.to_vec()
}
fn default_max_steps() -> u32 {
    16
}
fn default_max_concurrency() -> u32 {
    2
}
fn default_pack_version() -> u64 {
    1
}

/// Six orthogonal policy dimensions (D1–D6) flattened inside `PolicySnapshot`.
/// Container-level `#[serde(default)]` ensures missing JSON fields inherit fail-closed defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PolicyDimensions {
    pub security_profile: SecurityProfile,
    pub apps_paused: bool,
    pub offline_session_enforced: bool,
    pub tor_running: bool,
    pub require_tor_for_cloud: bool,
    pub require_tor_for_work: bool,
    pub cover_traffic_enabled: bool,
    pub local_rewriter_required: bool,
    pub allow_https_provisioning: bool,
    pub allow_p2p_download: bool,
    pub allow_p2p_seeding: bool,
    pub serving_enabled: bool,
    pub active_device_reservations: Vec<String>,
    pub firewall_level: String,
    pub neural_pii_fail_closed: bool,
    pub global_private_terms_digest: String,
    pub spend_daily_remaining_micro_usd: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paranoid_mode_enabled: bool,
}

impl Default for PolicyDimensions {
    fn default() -> Self {
        Self {
            security_profile: SecurityProfile::LocalOnly,
            apps_paused: false,
            offline_session_enforced: false,
            tor_running: false,
            require_tor_for_cloud: true,
            require_tor_for_work: true,
            cover_traffic_enabled: false,
            local_rewriter_required: false,
            allow_https_provisioning: false,
            allow_p2p_download: false,
            allow_p2p_seeding: false,
            serving_enabled: false,
            active_device_reservations: Vec::new(),
            firewall_level: "standard".into(),
            neural_pii_fail_closed: true,
            global_private_terms_digest: String::new(),
            spend_daily_remaining_micro_usd: None,
            paranoid_mode_enabled: false,
        }
    }
}

impl PolicyDimensions {
    pub fn canonical_hash(&self) -> Result<String, AgentHomeError> {
        sha256_prefixed_jcs(self).map_err(|e| AgentHomeError::Storage(format!("posture hash: {e}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicySnapshot {
    pub policy_epoch: u64,
    pub posture_hash: String,
    #[serde(flatten)]
    pub dimensions: PolicyDimensions,
    #[serde(default = "default_hard_blocked_scopes")]
    pub hard_blocked_scopes: Vec<CapabilityScope>,
    pub captured_at: DateTime<Utc>,
}

impl PolicySnapshot {
    pub fn build(policy_epoch: u64, dimensions: PolicyDimensions, now: DateTime<Utc>) -> Result<Self, AgentHomeError> {
        let posture_hash = dimensions.canonical_hash()?;
        Ok(Self {
            policy_epoch,
            posture_hash,
            dimensions,
            hard_blocked_scopes: default_hard_blocked_scopes(),
            captured_at: now,
        })
    }

    pub fn verify_hash(&self) -> bool {
        self.dimensions.canonical_hash().is_ok_and(|h| h == self.posture_hash)
    }

    /// App-wide fail-closed enforcement across LocalOnly, Offline Session, and AnonCloud
    /// (zero per-service clearnet exceptions). Teardown (`NetworkRequirement::None`) is always allowed.
    pub fn allows_network(&self, req: NetworkRequirement) -> Result<(), AgentHomeError> {
        match req {
            NetworkRequirement::None | NetworkRequirement::LoopbackOnly => Ok(()),
            NetworkRequirement::TorRequired => {
                ensure(!self.dimensions.offline_session_enforced, || AgentHomeError::denied("offline_session_blocked", "Offline Session blocks external network requests."))?;
                ensure(self.dimensions.security_profile != SecurityProfile::LocalOnly, || AgentHomeError::denied("security_profile_blocked", "Local-only posture blocks external network requests."))?;
                ensure(self.dimensions.tor_running, || AgentHomeError::denied("tor_required", "Tor is required and is not running."))
            }
            NetworkRequirement::ExternalAllowed => {
                ensure(!self.dimensions.offline_session_enforced, || AgentHomeError::denied("offline_session_blocked", "Offline Session blocks external network requests."))?;
                match self.dimensions.security_profile {
                    SecurityProfile::LocalOnly => Err(AgentHomeError::denied("security_profile_blocked", "Local-only posture blocks external access (zero per-service exceptions).")),
                    SecurityProfile::AnonCloud => Err(AgentHomeError::denied("tor_only_clearnet_blocked", "Tor-only (Anon Cloud) blocks clearnet access (zero per-service exceptions).")),
                    SecurityProfile::PrivateCloud => Ok(()),
                }
            }
        }
    }

    pub fn allows_remote_bridge(&self) -> Result<(), AgentHomeError> {
        self.allows_network(NetworkRequirement::ExternalAllowed)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPolicyEpoch {
    policy_epoch: u64,
    last_posture_hash: String,
    last_dimensions: Option<PolicyDimensions>,
    updated_at: Option<DateTime<Utc>>,
}

/// Persisted monotonic `policy_epoch` store: increments whenever any of D1–D6 changes.
pub struct PolicyEpochStore {
    store: SyncedJsonStore<PersistedPolicyEpoch>,
}

impl PolicyEpochStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("agent-home").join("policy-epoch.json");
        Self { store: SyncedJsonStore::open(path, "PolicyEpochStore", "policy-epoch") }
    }

    pub fn current(&self, now: DateTime<Utc>) -> Result<Option<PolicySnapshot>, AgentHomeError> {
        let (state, corrupt) = self.store.snapshot();
        if let Some(reason) = corrupt {
            return Err(AgentHomeError::Storage(reason));
        }
        if state.policy_epoch == 0 {
            return Ok(None);
        }
        let dimensions = state
            .last_dimensions
            .ok_or_else(|| AgentHomeError::integrity("corrupt_policy_epoch", "Persisted PolicyEpochStore is missing PolicyDimensions."))?;
        let snapshot = PolicySnapshot {
            policy_epoch: state.policy_epoch,
            posture_hash: state.last_posture_hash,
            dimensions,
            hard_blocked_scopes: default_hard_blocked_scopes(),
            captured_at: state.updated_at.unwrap_or(now),
        };
        ensure(snapshot.verify_hash(), || AgentHomeError::integrity("corrupt_policy_epoch", "Persisted PolicyEpochStore failed postureHash verification."))?;
        Ok(Some(snapshot))
    }

    pub fn observe(&mut self, dimensions: PolicyDimensions, now: DateTime<Utc>) -> Result<PolicySnapshot, AgentHomeError> {
        let posture_hash = dimensions.canonical_hash()?;
        let epoch = self.store.mutate_locked(AgentHomeError::Storage, |state| {
            if state.policy_epoch == 0 || state.last_posture_hash != posture_hash {
                state.policy_epoch = state.policy_epoch.saturating_add(1);
                state.last_posture_hash = posture_hash.clone();
                state.last_dimensions = Some(dimensions.clone());
                state.updated_at = Some(now);
            } else if state.last_dimensions.is_none() {
                state.last_dimensions = Some(dimensions.clone());
            }
            Ok(state.policy_epoch)
        })?;
        Ok(PolicySnapshot {
            policy_epoch: epoch,
            posture_hash,
            dimensions,
            hard_blocked_scopes: default_hard_blocked_scopes(),
            captured_at: now,
        })
    }
}

/// Bounded capability grant obeying intersection authority and strict child narrowing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub grant_id: Uuid,
    pub parent_grant_id: Option<Uuid>,
    pub principal_id: Uuid,
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub scopes: BTreeSet<CapabilityScope>,
    #[serde(default)]
    pub allowed_operations: Vec<String>,
    #[serde(default)]
    pub allowed_folders: Vec<String>,
    pub allowed_output_folder: Option<String>,
    #[serde(default)]
    pub allowed_recipients: Vec<String>,
    #[serde(default)]
    pub require_tor: bool,
    pub budget_micro_usd: Option<u64>,
    #[serde(default)]
    pub spent_micro_usd: u64,
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
    #[serde(default)]
    pub used_steps: u32,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: u32,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub remaining_uses: Option<u32>,
}

impl Grant {
    pub fn sanitized(mut self) -> Self {
        self.scopes.retain(|s| !s.is_hard_blocked());
        self
    }

    pub fn remaining_budget_micro_usd(&self) -> Option<u64> {
        self.budget_micro_usd.map(|cap| cap.saturating_sub(self.spent_micro_usd))
    }

    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none()
            && self.expires_at.is_none_or(|e| now < e)
            && self.remaining_uses.is_none_or(|u| u > 0)
            && !self.scopes.is_empty()
            && self.scopes.iter().all(|s| !s.is_hard_blocked())
    }

    /// Derives a child grant strictly narrower than `self` (`child <= parent` on every axis).
    pub fn derive_child(&self, child: Grant, now: DateTime<Utc>) -> Result<Grant, AgentHomeError> {
        let parent = self.clone().sanitized();
        let subset_of = |parent_list: &[String], child_list: &[String], ci: bool| -> bool {
            parent_list.is_empty()
                || (!child_list.is_empty()
                    && child_list.iter().all(|c| parent_list.iter().any(|p| if ci { p.eq_ignore_ascii_case(c) } else { p == c })))
        };
        ensure(parent.is_active(now), || AgentHomeError::denied("parent_grant_inactive", "Cannot delegate from an inactive parent grant."))?;
        ensure(!child.scopes.iter().any(|s| s.is_hard_blocked()), || AgentHomeError::denied("hard_blocked_scope", "Hard-blocked scopes can never be delegated."))?;
        ensure(!child.scopes.is_empty() && child.scopes.is_subset(&parent.scopes), || AgentHomeError::denied("child_widens_scopes", "Child scopes must be a non-empty subset of parent scopes."))?;
        ensure(parent.project_id.is_none_or(|p| child.project_id == Some(p)), || AgentHomeError::denied("child_widens_project", "Child grant must remain bound to parent project."))?;
        ensure(subset_of(&parent.allowed_operations, &child.allowed_operations, false), || AgentHomeError::denied("child_widens_operations", "Child operations must be a subset of parent operations."))?;
        ensure(subset_of(&parent.allowed_folders, &child.allowed_folders, false), || AgentHomeError::denied("child_widens_folders", "Child folders must be a subset of parent folders."))?;
        ensure(
            match (&parent.allowed_output_folder, &child.allowed_output_folder) {
                (Some(p_out), Some(c_out)) => c_out == p_out,
                (None, Some(_)) => false,
                _ => true,
            },
            || AgentHomeError::denied("child_widens_output", "Child output folder cannot widen parent grant."),
        )?;
        ensure(subset_of(&parent.allowed_recipients, &child.allowed_recipients, true), || AgentHomeError::denied("child_widens_recipients", "Child recipients must be a subset of parent recipients."))?;
        ensure(!parent.require_tor || child.require_tor, || AgentHomeError::denied("child_weakens_tor", "Child grant cannot drop parent Tor requirement."))?;
        ensure(parent.remaining_budget_micro_usd().is_none_or(|p_rem| child.budget_micro_usd.is_some_and(|c| c <= p_rem)), || AgentHomeError::denied("child_widens_budget", "Child budget exceeds remaining parent budget."))?;
        ensure(child.max_steps > 0 && child.max_steps <= parent.max_steps.saturating_sub(parent.used_steps), || AgentHomeError::denied("child_widens_steps", "Child step limit exceeds parent remaining steps."))?;
        ensure(child.max_concurrency > 0 && child.max_concurrency <= parent.max_concurrency, || AgentHomeError::denied("child_widens_concurrency", "Child concurrency exceeds parent concurrency."))?;
        ensure(parent.expires_at.is_none_or(|p_exp| child.expires_at.is_some_and(|c| c <= p_exp)), || AgentHomeError::denied("child_widens_expiry", "Child expiry cannot outlive parent grant."))?;
        let mut derived = child.sanitized();
        derived.parent_grant_id = Some(parent.grant_id);
        Ok(derived)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
    Expired,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub proposal_id: Uuid,
    pub principal_id: Uuid,
    pub project_id: Option<Uuid>,
    pub op_id: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub state_snapshot_hash: String,
    pub proposal_hash: String,
    pub plain_english_summary: String,
    pub exact_effect: String,
    pub reversibility: ReversibilityClass,
    #[serde(default)]
    pub touched_resources: Vec<Resource>,
    pub secret_count: usize,
    pub redacted_term_count: usize,
    pub destination_label: String,
    pub cost_ceiling_micro_usd: u64,
    pub expires_at: DateTime<Utc>,
    pub status: ProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_binding_v3: Option<crate::approval_contract::ApprovalBindingV3>,
}

impl Proposal {
    /// Execution-time `ApprovalBindingV3` revalidation gate.
    /// Operations in `V3_REQUIRED_OPERATION_IDS` fail closed with `approval_binding_v3_required`
    /// when a stored pre-V3 proposal lacks a binding; draft contents stay preserved for re-rehearsal.
    pub fn verify_approval_binding_v3(
        &self,
        live_policy: &PolicySnapshot,
        expected_stage: crate::approval_contract::ApprovalStage,
        live_artifact_or_args_sha256: &str,
        actual_cost_micro_usd: u64,
        now: DateTime<Utc>,
    ) -> Result<(), AgentHomeError> {
        let Some(binding) = &self.approval_binding_v3 else {
            if crate::approval_contract::requires_approval_binding_v3(&self.op_id) {
                return Err(AgentHomeError::integrity(
                    "approval_binding_v3_required",
                    "This draft was rehearsed before ApprovalBindingV3 was required. Your draft is preserved — rehearse it again under the current security posture before approving.",
                ));
            }
            return Ok(());
        };
        let input = crate::approval_contract::ExecutionRevalidationInput {
            live_policy,
            expected_operation_kind: &self.op_id,
            expected_stage,
            expected_destination: &self.destination_label,
            live_artifact_or_args_sha256,
            actual_cost_micro_usd,
            expected_currency: &binding.currency,
            now,
        };
        crate::approval_contract::verify_approval_binding_for_execution(binding, &input)
            .map_err(|err| AgentHomeError::integrity(err.code(), err.to_string()))
    }

    /// Strict exact-epoch, exact-state-hash, owner-only approval verification.
    pub fn verify_approval(
        &self,
        live_policy: &PolicySnapshot,
        live_state_snapshot_hash: &str,
        expected_proposal_hash: &str,
        approver: &Principal,
        now: DateTime<Utc>,
    ) -> Result<(), AgentHomeError> {
        ensure(approver.kind == PrincipalKind::Owner, || AgentHomeError::denied("self_escalation_forbidden", "Only the human owner may approve a Work Proposal."))?;
        ensure(self.status == ProposalStatus::Pending, || AgentHomeError::integrity("proposal_not_pending", format!("Proposal is {:?}, not pending.", self.status)))?;
        ensure(now < self.expires_at, || AgentHomeError::integrity("proposal_expired", "Proposal expired before approval; rehearse again."))?;
        ensure(
            live_policy.verify_hash() && live_policy.policy_epoch == self.policy_epoch && live_policy.posture_hash == self.posture_hash,
            || AgentHomeError::integrity("policy_epoch_drift", "Security posture changed since rehearsal; proposal is stale."),
        )?;
        ensure(live_state_snapshot_hash == self.state_snapshot_hash, || AgentHomeError::integrity("state_snapshot_drift", "Project state changed since rehearsal; proposal is stale."))?;
        ensure(expected_proposal_hash == self.proposal_hash, || AgentHomeError::integrity("proposal_hash_mismatch", "Approved digest does not match rehearsed proposalHash."))?;
        if self.approval_binding_v3.is_some()
            || crate::approval_contract::requires_approval_binding_v3(&self.op_id)
        {
            let live_digest = self
                .touched_resources
                .first()
                .and_then(|r| r.content_sha256.as_deref())
                .map(|raw| {
                    if raw.starts_with("sha256:") {
                        raw.to_string()
                    } else {
                        format!("sha256:{raw}")
                    }
                })
                .unwrap_or_else(|| self.proposal_hash.clone());
            self.verify_approval_binding_v3(
                live_policy,
                crate::approval_contract::ApprovalStage::from_op_id(&self.op_id),
                &live_digest,
                self.cost_ceiling_micro_usd,
                now,
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobState {
    #[default]
    Drafted,
    Rehearsing,
    AwaitingApproval,
    Queued,
    Running,
    StopRequested,
    Stopped,
    StopUnconfirmed,
    SuspendedOnSleep,
    Reconciling,
    Completed,
    PartialCompleted,
    Failed,
    Cancelled,
}

impl JobState {
    /// Returns `true` only for completed/finalized history safe to prune when the journal reaches capacity.
    /// Active, stopping, unconfirmed, suspended, reconciling, and partially completed jobs are NEVER pruned.
    pub const fn is_terminal_prunable(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled | Self::Stopped)
    }
}

/// Process-stable owner session identifier used to distinguish live jobs from crashed prior sessions.
pub fn current_runtime_session_id() -> &'static str {
    static SESSION_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SESSION_ID.get_or_init(|| format!("pid:{}:{}", std::process::id(), Uuid::new_v4()))
}

const MAX_JOB_JOURNAL_ENTRIES: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DurableJob {
    pub job_id: Uuid,
    pub parent_job_id: Option<Uuid>,
    pub proposal_id: Option<Uuid>,
    pub grant_id: Option<Uuid>,
    pub principal_id: Uuid,
    pub project_id: Option<Uuid>,
    pub op_id: String,
    pub state: JobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_session_id: Option<String>,
    #[serde(default)]
    pub spend_reservation_ids: Vec<Uuid>,
    pub device_reservation_id: Option<Uuid>,
    #[serde(default)]
    pub output_resource_ids: Vec<String>,
    pub stop_requested_at: Option<DateTime<Utc>>,
    pub stop_confirmed_at: Option<DateTime<Utc>>,
    pub stop_unconfirmed_reason: Option<String>,
    pub checkpoint_json: Option<Value>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Shared Rust-owned durable job journal (`<data_dir>/jobs/journal.json`, `0600` atomic).
pub struct JobJournal {
    store: SyncedJsonStore<Vec<DurableJob>>,
}

impl JobJournal {
    /// Opens the durable job journal strictly read-only / side-effect free.
    /// Crash reconciliation MUST be invoked explicitly at startup via [`Self::reconcile_abandoned_jobs`].
    pub fn open(data_dir: &Path) -> Result<Self, AgentHomeError> {
        let path = data_dir.join("jobs").join("journal.json");
        let store = SyncedJsonStore::<Vec<DurableJob>>::open(path, "JobJournal", "jobs-journal");
        if let Some(reason) = store.corrupt_reason() {
            return Err(AgentHomeError::Storage(reason.to_string()));
        }
        Ok(Self { store })
    }

    /// Explicit startup crash recovery: transitions only `Running` / `StopRequested` jobs owned by
    /// a different (abandoned) session to `Reconciling`, leaving live work in `active_session_id` intact.
    pub fn reconcile_abandoned_jobs(
        &mut self,
        active_session_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<DurableJob>, AgentHomeError> {
        self.store.mutate_locked(AgentHomeError::Storage, |jobs| {
            let mut transitioned = Vec::new();
            for job in jobs.iter_mut() {
                let abandoned = job.owner_session_id.as_deref() != Some(active_session_id);
                if abandoned && matches!(job.state, JobState::Running | JobState::StopRequested) {
                    job.state = JobState::Reconciling;
                    job.updated_at = now;
                    transitioned.push(job.clone());
                }
            }
            Ok(transitioned)
        })
    }

    pub fn list(&self) -> Result<Vec<DurableJob>, AgentHomeError> {
        let (jobs, corrupt) = self.store.snapshot();
        corrupt.map_or(Ok(jobs), |r| Err(AgentHomeError::Storage(r)))
    }

    pub fn upsert(&mut self, mut job: DurableJob) -> Result<DurableJob, AgentHomeError> {
        if matches!(job.state, JobState::Queued | JobState::Running | JobState::StopRequested)
            && job.owner_session_id.is_none()
        {
            job.owner_session_id = Some(current_runtime_session_id().to_string());
        }
        self.store.mutate_locked(AgentHomeError::Storage, |jobs| {
            if let Some(existing) = jobs.iter_mut().find(|j| j.job_id == job.job_id) {
                *existing = job.clone();
                return Ok(job);
            }
            while jobs.len() >= MAX_JOB_JOURNAL_ENTRIES {
                let Some(prune_idx) = jobs.iter().rposition(|j| j.state.is_terminal_prunable()) else {
                    return Err(AgentHomeError::Storage(format!(
                        "job_journal_capacity_full: all {MAX_JOB_JOURNAL_ENTRIES} durable job slots hold active or recoverable work."
                    )));
                };
                jobs.remove(prune_idx);
            }
            jobs.insert(0, job.clone());
            Ok(job)
        })
    }

    fn mutate_job(&mut self, job_id: Uuid, f: impl FnOnce(&mut DurableJob) -> Result<(), AgentHomeError>) -> Result<DurableJob, AgentHomeError> {
        self.store.mutate_locked(AgentHomeError::Storage, |jobs| {
            let job = jobs.iter_mut().find(|j| j.job_id == job_id).ok_or_else(|| AgentHomeError::NotFound(format!("job {job_id}")))?;
            f(job)?;
            Ok(job.clone())
        })
    }

    pub fn request_stop(&mut self, job_id: Uuid, now: DateTime<Utc>) -> Result<DurableJob, AgentHomeError> {
        self.mutate_job(job_id, |job| {
            ensure(
                matches!(
                    job.state,
                    JobState::Queued
                        | JobState::Running
                        | JobState::Reconciling
                        | JobState::SuspendedOnSleep
                        | JobState::StopUnconfirmed
                ),
                || {
                    AgentHomeError::integrity(
                        "invalid_stop_transition",
                        format!("Cannot request stop from state {:?}.", job.state),
                    )
                },
            )?;
            job.state = JobState::StopRequested;
            job.stop_requested_at = Some(now);
            job.stop_confirmed_at = None;
            job.stop_unconfirmed_reason = None;
            job.updated_at = now;
            Ok(())
        })
    }

    pub fn confirm_stop(&mut self, job_id: Uuid, now: DateTime<Utc>) -> Result<DurableJob, AgentHomeError> {
        self.mutate_job(job_id, |job| {
            ensure(
                matches!(job.state, JobState::StopRequested | JobState::StopUnconfirmed),
                || AgentHomeError::integrity("invalid_stop_transition", format!("Cannot confirm stop from state {:?}.", job.state)),
            )?;
            job.state = JobState::Stopped;
            job.stop_confirmed_at = Some(now);
            job.stop_unconfirmed_reason = None;
            job.updated_at = now;
            Ok(())
        })
    }

    pub fn mark_stop_unconfirmed(&mut self, job_id: Uuid, reason: impl Into<String>, now: DateTime<Utc>) -> Result<DurableJob, AgentHomeError> {
        let reason = reason.into();
        self.mutate_job(job_id, |job| {
            job.state = JobState::StopUnconfirmed;
            job.stop_unconfirmed_reason = Some(reason);
            job.updated_at = now;
            Ok(())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionReceiptPayload {
    pub receipt_id: Uuid,
    pub job_id: Uuid,
    pub proposal_id: Option<Uuid>,
    pub principal_id: Uuid,
    pub project_id: Option<Uuid>,
    pub op_id: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub secret_count: usize,
    pub redacted_term_count: usize,
    pub cost_micro_usd: u64,
    #[serde(default)]
    pub output_digests: Vec<String>,
    pub visibility: ReceiptVisibilityPolicy,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionReceiptRecord {
    pub payload: ExecutionReceiptPayload,
    pub payload_digest: String,
    pub signer_key_id: String,
    pub public_key_b64: String,
    pub signature_b64: String,
}

impl ExecutionReceiptRecord {
    pub fn seal(data_dir: &Path, payload: ExecutionReceiptPayload) -> Result<Self, AgentHomeError> {
        let payload_digest = sha256_prefixed_jcs(&payload).map_err(|e| AgentHomeError::Storage(format!("receipt digest: {e}")))?;
        let (signer_key_id, public_key_b64, signature_b64) = sign_digest(data_dir, &payload_digest).map_err(|e| AgentHomeError::Storage(format!("receipt sign: {e}")))?;
        let record = Self { payload, payload_digest, signer_key_id, public_key_b64, signature_b64 };
        let path = data_dir.join("job-records").join(format!("receipt-{}.json", record.payload.receipt_id));
        if let Some(parent) = path.parent() {
            make_owner_only_dir(parent)?;
        }
        write_owner_only_atomically(&path, &serde_json::to_vec_pretty(&record).map_err(|e| AgentHomeError::Storage(format!("receipt encode: {e}")))?)?;
        Ok(record)
    }

    pub fn load_verified(data_dir: &Path, receipt_id: Uuid) -> Result<Option<Self>, AgentHomeError> {
        let path = data_dir.join("job-records").join(format!("receipt-{receipt_id}.json"));
        if !path.exists() {
            return Ok(None);
        }
        check_no_symlinks(&path)?;
        let bytes = read_file_no_follow(&path, MAX_HANDOFF_BYTES)?;
        let receipt: Self = serde_json::from_slice(&bytes)
            .map_err(|e| AgentHomeError::integrity("receipt_corrupt", format!("Saved receipt {receipt_id} is unreadable: {e}")))?;
        ensure(receipt.verify() && receipt.payload.receipt_id == receipt_id, || {
            AgentHomeError::integrity("receipt_invalid", format!("Saved receipt {receipt_id} failed signature verification."))
        })?;
        Ok(Some(receipt))
    }

    pub fn verify(&self) -> bool {
        sha256_prefixed_jcs(&self.payload).is_ok_and(|computed| {
            computed == self.payload_digest
                && verify_digest_signature(&self.payload_digest, &self.signer_key_id, &self.public_key_b64, &self.signature_b64)
        })
    }

    /// Lists and cryptographically verifies Ed25519 execution receipts from `<data_dir>/job-records/receipt-*.json`.
    /// Scans all matching receipt filenames regardless of directory order or unrelated files, returning the
    /// deterministic newest `limit` receipts sorted by `(recorded_at DESC, receipt_id DESC)`.
    pub fn list_verified(data_dir: &Path, limit: usize) -> Result<Vec<VerifiedReceiptEntry>, AgentHomeError> {
        let dir = data_dir.join("job-records");
        if !dir.exists() {
            return Ok(Vec::new());
        }
        check_no_symlinks(&dir)?;
        let cap = limit.clamp(1, 200);
        let sort_entries = |v: &mut Vec<VerifiedReceiptEntry>| {
            v.sort_by_key(|a| std::cmp::Reverse((a.receipt.payload.recorded_at, a.receipt.payload.receipt_id)));
        };
        let mut entries = Vec::new();
        for item in fs::read_dir(&dir)? {
            let Ok(item) = item else { continue };
            let name = item.file_name();
            let Some(name_str) = name.to_str() else { continue };
            if !name_str.starts_with("receipt-") || !name_str.ends_with(".json") {
                continue;
            }
            let path = item.path();
            let Ok(bytes) = read_file_no_follow(&path, MAX_HANDOFF_BYTES) else { continue };
            let Ok(receipt) = serde_json::from_slice::<ExecutionReceiptRecord>(&bytes) else { continue };
            let verified = receipt.verify();
            entries.push(VerifiedReceiptEntry { receipt, verified });
            if entries.len() > cap.saturating_mul(4) {
                sort_entries(&mut entries);
                entries.truncate(cap);
            }
        }
        sort_entries(&mut entries);
        entries.truncate(cap);
        Ok(entries)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedReceiptEntry {
    pub receipt: ExecutionReceiptRecord,
    pub verified: bool,
}

// ---- 2. Lattice Intersection Authority ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorityCheckRequest {
    pub principal: Principal,
    pub policy: PolicySnapshot,
    pub descriptor: OperationDescriptor,
    pub grant: Option<Grant>,
    pub project_pack: Option<ProjectContextPack>,
    #[serde(default)]
    pub remote_lease_tools: Vec<String>,
    #[serde(default)]
    pub requested_folders: Vec<String>,
    pub requested_output_folder: Option<String>,
    pub requested_recipient: Option<String>,
    #[serde(default)]
    pub estimated_cost_micro_usd: u64,
    #[serde(default)]
    pub active_concurrency: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AuthorityDecision {
    Allowed {
        effective_folders: Vec<String>,
        effective_output_folder: Option<String>,
        effective_budget_cap_micro_usd: Option<u64>,
        requires_human_proposal: bool,
    },
    Denied {
        code: String,
        reason: String,
    },
}

pub fn evaluate_authority(req: &AuthorityCheckRequest, now: DateTime<Utc>) -> AuthorityDecision {
    match evaluate_authority_inner(req, now) {
        Ok(allowed) => allowed,
        Err(err) => AuthorityDecision::Denied { code: err.code().into(), reason: err.to_string() },
    }
}

fn evaluate_authority_inner(req: &AuthorityCheckRequest, now: DateTime<Utc>) -> Result<AuthorityDecision, AgentHomeError> {
    ensure(req.policy.verify_hash(), || AgentHomeError::integrity("invalid_policy_snapshot", "PolicySnapshot postureHash failed integrity verification."))?;
    ensure(!req.descriptor.required_scopes.iter().any(|s| s.is_hard_blocked()), || AgentHomeError::denied("permission_forbidden", "Operation requires a permanently hard-blocked scope."))?;
    let is_teardown = req.descriptor.network_requirement == NetworkRequirement::None && req.descriptor.op_id.ends_with(".stop");
    ensure(!req.policy.dimensions.apps_paused || is_teardown || req.principal.kind == PrincipalKind::Owner, || AgentHomeError::denied("apps_paused", "Connected apps are paused by the owner."))?;
    req.policy.allows_network(req.descriptor.network_requirement)?;
    if req.principal.kind == PrincipalKind::RemoteMcpLease {
        req.policy.allows_remote_bridge()?;
        ensure(req.descriptor.remote_safe, || AgentHomeError::denied("remote_mcp_tool_forbidden", "Operation is not permitted over Remote MCP Bridge."))?;
        ensure(req.remote_lease_tools.iter().any(|t| t == &req.descriptor.op_id), || AgentHomeError::denied("remote_lease_scope_violation", "Operation is outside this Remote MCP Bridge lease."))?;
    }
    if req.principal.kind == PrincipalKind::Owner {
        return Ok(AuthorityDecision::Allowed {
            effective_folders: req.project_pack.as_ref().map(|p| p.approved_folders.clone()).unwrap_or_else(|| req.requested_folders.clone()),
            effective_output_folder: req.requested_output_folder.clone().or_else(|| req.project_pack.as_ref().and_then(|p| p.output_folder.clone())),
            effective_budget_cap_micro_usd: req.policy.dimensions.spend_daily_remaining_micro_usd,
            requires_human_proposal: false,
        });
    }

    let grant = req.grant.as_ref().ok_or_else(|| AgentHomeError::denied("grant_required", "No active capability grant for this principal."))?.clone().sanitized();
    ensure(grant.is_active(now), || AgentHomeError::denied("grant_inactive", "Capability grant is expired, revoked, or exhausted."))?;
    ensure(grant.principal_id == req.principal.principal_id, || AgentHomeError::denied("principal_mismatch", "Grant belongs to a different principal."))?;
    ensure(req.descriptor.required_scopes.iter().all(|s| grant.scopes.contains(s)), || AgentHomeError::denied("scope_not_granted", "Grant does not cover all required capability scopes."))?;
    ensure(grant.allowed_operations.is_empty() || grant.allowed_operations.contains(&req.descriptor.op_id), || AgentHomeError::denied("operation_not_allowed", "Operation is outside grant allowlist."))?;
    if grant.require_tor {
        match req.descriptor.network_requirement {
            NetworkRequirement::None | NetworkRequirement::LoopbackOnly => {}
            NetworkRequirement::TorRequired => {
                ensure(req.policy.dimensions.tor_running, || AgentHomeError::denied("tor_required", "Grant requires active Tor transport."))?;
            }
            NetworkRequirement::ExternalAllowed => {
                return Err(AgentHomeError::denied("tor_required", "Grant requires Tor transport and prohibits clearnet operations."));
            }
        }
    }
    ensure(grant.used_steps < grant.max_steps, || AgentHomeError::denied("max_steps_exceeded", "Grant step ceiling reached."))?;
    ensure(req.active_concurrency < grant.max_concurrency, || AgentHomeError::denied("max_concurrency_exceeded", "Grant concurrency ceiling reached."))?;
    if let Some(ref pack) = req.project_pack {
        ensure(grant.project_id.is_none_or(|g| g == pack.project_id), || AgentHomeError::denied("project_mismatch", "Grant is bound to a different Project Context Pack."))?;
    }

    let base_folders: Vec<String> = match (&req.project_pack, grant.allowed_folders.is_empty()) {
        (Some(pack), true) => pack.approved_folders.clone(),
        (Some(pack), false) => pack.approved_folders.iter().filter(|f| grant.allowed_folders.contains(f)).cloned().collect(),
        (None, _) => grant.allowed_folders.clone(),
    };
    ensure(req.requested_folders.is_empty() || req.requested_folders.iter().all(|rf| base_folders.contains(rf)), || AgentHomeError::denied("folder_not_approved", "Requested folder falls outside Project ∩ Grant approved folders."))?;
    let effective_output_folder = match (&req.requested_output_folder, &grant.allowed_output_folder) {
        (Some(req_out), Some(grant_out)) if req_out == grant_out => Some(grant_out.clone()),
        (Some(_), _) => return Err(AgentHomeError::denied("output_folder_not_approved", "Requested output folder is not permitted by grant.")),
        (None, Some(grant_out)) => Some(grant_out.clone()),
        (None, None) => req.project_pack.as_ref().and_then(|p| p.output_folder.clone()),
    };
    if let (Some(out), Some(pack)) = (&effective_output_folder, &req.project_pack) {
        let pack_allows = match &pack.output_folder {
            Some(pack_out) => out == pack_out,
            None => pack.approved_folders.contains(out),
        };
        ensure(pack_allows, || AgentHomeError::denied("output_folder_not_approved", "Output folder falls outside Project Context Pack ∩ Grant boundary."))?;
    }
    if let Some(ref recipient) = req.requested_recipient {
        let in_grant = grant.allowed_recipients.is_empty() || grant.allowed_recipients.iter().any(|r| r.eq_ignore_ascii_case(recipient));
        let in_pack = req.project_pack.as_ref().is_none_or(|p| p.allowed_providers.is_empty() || p.allowed_providers.iter().any(|x| x.eq_ignore_ascii_case(recipient)));
        ensure(in_grant && in_pack, || AgentHomeError::denied("recipient_not_allowed", "Recipient falls outside Grant ∩ Project Context Pack allowlist."))?;
    }
    let effective_cap = [
        req.policy.dimensions.spend_daily_remaining_micro_usd,
        req.project_pack.as_ref().and_then(|p| p.max_task_cost_micro_usd),
        grant.remaining_budget_micro_usd(),
    ]
    .into_iter()
    .flatten()
    .min();
    ensure(effective_cap.is_none_or(|cap| req.estimated_cost_micro_usd <= cap), || AgentHomeError::denied("budget_exceeded", "Estimated cost exceeds effective Policy ∩ Project ∩ Grant cap."))?;
    let requires_human_proposal = req.descriptor.owner_auth_required
        || matches!(req.descriptor.reversibility, ReversibilityClass::Compensatable | ReversibilityClass::Irreversible)
        || req.descriptor.risk_tier >= RiskTier::Tier2ExternalOrSpend;
    Ok(AuthorityDecision::Allowed {
        effective_folders: base_folders,
        effective_output_folder,
        effective_budget_cap_micro_usd: effective_cap,
        requires_human_proposal,
    })
}

// ---- 3. Stage 2 Project Context Packs & Verified Two-Agent Handoffs ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffArtifactRecord {
    pub artifact_id: Uuid,
    pub file_name: String,
    pub relative_path: String,
    pub sha256: String,
    pub title: String,
    pub created_by_principal: String,
    pub created_by_harness: Option<String>,
    pub created_at: DateTime<Utc>,
    pub bytes: usize,
    pub receipt_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContextPack {
    pub project_id: Uuid,
    pub name: String,
    #[serde(default = "default_pack_version")]
    pub pack_version: u64,
    #[serde(default)]
    pub pack_sha256: String,
    #[serde(default)]
    pub approved_folders: Vec<String>,
    pub output_folder: Option<String>,
    #[serde(default)]
    pub private_terms: Vec<String>,
    #[serde(default)]
    pub local_notes: String,
    #[serde(default)]
    pub allowed_providers: Vec<String>,
    pub max_task_cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub handoff_artifacts: Vec<HandoffArtifactRecord>,
    pub updated_at: DateTime<Utc>,
}

impl ProjectContextPack {
    pub fn compute_digest(&self) -> Result<String, AgentHomeError> {
        let mut norm = self.clone();
        norm.pack_sha256.clear();
        sha256_prefixed_jcs(&norm).map_err(|e| AgentHomeError::Storage(format!("pack digest: {e}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffCommitCheckpoint {
    pub proposal_id: Uuid,
    pub project_id: Uuid,
    pub artifact_id: Uuid,
    pub receipt_id: Uuid,
    pub job_id: Uuid,
    pub title: String,
    pub slug: String,
    pub content_sha256: String,
    pub bytes: usize,
    pub proposer_id: Uuid,
    pub proposer_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer_harness: Option<String>,
    pub op_id: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
    pub redacted_term_count: usize,
    pub recorded_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_file_name: Option<String>,
    #[serde(default)]
    pub artifact_written: bool,
    #[serde(default)]
    pub receipt_sealed: bool,
    #[serde(default)]
    pub pack_updated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffCommitOutcome {
    pub pack: ProjectContextPack,
    pub artifact: HandoffArtifactRecord,
    pub job: DurableJob,
    pub receipt: ExecutionReceiptRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedHandoffReadResult {
    pub artifact: HandoffArtifactRecord,
    pub content: String,
    pub verified_sha256: String,
    pub secret_count: usize,
    pub private_term_hits: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedHandoffPreview {
    pub proposal: Proposal,
    pub title: String,
    pub content: String,
    pub content_sha256: String,
    pub proposer: Principal,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedHandoffDraft {
    proposal_id: Uuid,
    project_id: Uuid,
    title: String,
    content: String,
    content_sha256: String,
    proposal_hash: String,
    proposer: Principal,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPacksState {
    packs: Vec<ProjectContextPack>,
    proposals: Vec<Proposal>,
}

pub struct ProjectContextPackStore {
    data_dir: PathBuf,
    store: SyncedJsonStore<PersistedPacksState>,
}

impl ProjectContextPackStore {
    pub fn open(data_dir: &Path) -> Result<Self, AgentHomeError> {
        let path = data_dir.join("agent-home").join("packs.json");
        let store = SyncedJsonStore::open(path, "ProjectContextPackStore", "agent-home-packs");
        if let Some(reason) = store.corrupt_reason() {
            return Err(AgentHomeError::Storage(reason.to_string()));
        }
        Ok(Self { data_dir: data_dir.to_path_buf(), store })
    }

    fn snapshot(&self) -> Result<PersistedPacksState, AgentHomeError> {
        let (state, corrupt) = self.store.snapshot();
        corrupt.map_or(Ok(state), |r| Err(AgentHomeError::Storage(r)))
    }

    pub fn list_packs(&self) -> Result<Vec<ProjectContextPack>, AgentHomeError> {
        Ok(self.snapshot()?.packs)
    }

    pub fn get_pack(&self, project_id: Uuid) -> Result<ProjectContextPack, AgentHomeError> {
        self.list_packs()?
            .into_iter()
            .find(|p| p.project_id == project_id)
            .ok_or_else(|| AgentHomeError::NotFound(format!("ProjectContextPack {project_id}")))
    }

    pub fn delete_pack(&mut self, project_id: Uuid) -> Result<bool, AgentHomeError> {
        self.store.mutate_locked(AgentHomeError::Storage, |state| {
            let before = state.packs.len();
            state.packs.retain(|p| p.project_id != project_id);
            Ok(state.packs.len() < before)
        })
    }

    pub fn list_proposals(&self) -> Result<Vec<Proposal>, AgentHomeError> {
        Ok(self.snapshot()?.proposals)
    }

    fn staged_dir(&self) -> PathBuf {
        self.data_dir.join("agent-home").join("staged-proposals")
    }

    fn staged_draft_path(&self, proposal_id: Uuid) -> PathBuf {
        self.staged_dir().join(format!("{proposal_id}.json"))
    }

    pub fn upsert_pack(&mut self, mut pack: ProjectContextPack, now: DateTime<Utc>) -> Result<ProjectContextPack, AgentHomeError> {
        let clean_name = pack.name.trim();
        ensure(!clean_name.is_empty() && clean_name.chars().count() <= 80, || AgentHomeError::Invalid("Project pack name must be 1..=80 characters.".into()))?;
        pack.name = clean_name.to_string();
        let mut deduped = Vec::new();
        for folder in &pack.approved_folders {
            let trimmed = folder.trim();
            if trimmed.is_empty() {
                continue;
            }
            let path = Path::new(trimmed);
            let canonical = canonical_string(path);
            ensure(
                !is_refused_secret_file(path) && !is_refused_secret_file(Path::new(&canonical)),
                || AgentHomeError::denied("secret_file_refused", format!("Refused sensitive path '{trimmed}' in Project Context Pack.")),
            )?;
            if !deduped.contains(&canonical) {
                deduped.push(canonical);
            }
        }
        pack.approved_folders = deduped;
        if let Some(out) = pack.output_folder.take().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            let canon = canonical_string(Path::new(&out));
            ensure(pack.approved_folders.contains(&canon), || AgentHomeError::denied("output_folder_not_approved", "Pack output_folder must be inside approved_folders."))?;
            pack.output_folder = Some(canon);
        }
        pack.updated_at = now;
        self.store.mutate_locked(AgentHomeError::Storage, |state| {
            if let Some(existing) = state.packs.iter_mut().find(|p| p.project_id == pack.project_id) {
                pack.pack_version = existing.pack_version.saturating_add(1);
                // Never accept caller-supplied handoff_artifacts; preserve store-owned verified records only.
                pack.handoff_artifacts = existing.handoff_artifacts.clone();
                pack.pack_sha256 = pack.compute_digest()?;
                *existing = pack.clone();
            } else {
                pack.pack_version = pack.pack_version.max(1);
                pack.handoff_artifacts.clear();
                pack.pack_sha256 = pack.compute_digest()?;
                state.packs.insert(0, pack.clone());
            }
            Ok(pack)
        })
    }

    fn handoff_dir_for(&self, pack: &ProjectContextPack) -> PathBuf {
        match &pack.output_folder {
            Some(out) => PathBuf::from(out),
            None => self.data_dir.join("agent-home").join("packs").join(pack.project_id.to_string()).join("handoffs"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rehearse_handoff(
        &mut self,
        principal: &Principal,
        policy: &PolicySnapshot,
        project_id: Uuid,
        title: &str,
        content: &str,
        now: DateTime<Utc>,
    ) -> Result<Proposal, AgentHomeError> {
        ensure(policy.verify_hash(), || AgentHomeError::integrity("invalid_policy_snapshot", "PolicySnapshot postureHash failed integrity verification."))?;
        let (clean_title, clean_content) = (title.trim(), content.trim());
        ensure(!clean_title.is_empty() && clean_title.chars().count() <= 120, || AgentHomeError::Invalid("Handoff title must be 1..=120 characters.".into()))?;
        ensure(!clean_content.is_empty() && clean_content.len() <= MAX_HANDOFF_BYTES, || AgentHomeError::Invalid("Handoff content must be 1..=65536 bytes.".into()))?;
        let secrets = PrivacyShield::detect_secrets(clean_content);
        ensure(secrets.is_empty(), || AgentHomeError::denied("secret_detected", format!("Refused handoff containing {} detected credential(s).", secrets.len())))?;
        let pack = self.get_pack(project_id)?;
        let redacted_term_count = count_private_term_hits(clean_content, &pack.private_terms);
        let file_name = safe_library_slug(clean_title);
        let dest_label = pack
            .output_folder
            .as_deref()
            .and_then(|p| Path::new(p).file_name().and_then(|s| s.to_str()))
            .map(|n| format!("{n}/{file_name}"))
            .unwrap_or_else(|| format!("Pack Private Handoffs/{file_name}"));
        let content_sha256 = sha256_hex(clean_content.as_bytes());
        let proposal_hash = handoff_proposal_hash(pack.project_id, &pack.pack_sha256, &file_name, clean_title, &content_sha256, policy)?;
        let proposal_id = Uuid::new_v4();
        let expires_at = now + Duration::seconds(MAX_PROPOSAL_TTL_SECS);
        let approval_binding_v3 = crate::approval_contract::ApprovalBindingV3 {
            schema_version: crate::approval_contract::APPROVAL_BINDING_SCHEMA_VERSION,
            approval_id: proposal_id,
            operation_kind: "cloak_pack_save_handoff".into(),
            stage: crate::approval_contract::ApprovalStage::FinalPublish,
            destination: dest_label.clone(),
            artifact_or_args_sha256: format!("sha256:{content_sha256}"),
            max_cost_micro_usd: 0,
            currency: "NONE".into(),
            expires_at_rfc3339: expires_at.to_rfc3339(),
            policy_epoch: policy.policy_epoch,
            posture_hash: policy.posture_hash.clone(),
            challenge_nonce: Uuid::new_v4().to_string(),
            approving_principal_id: principal.principal_id,
            approving_device_id: "local-desktop".into(),
        };
        let proposal = Proposal {
            proposal_id,
            principal_id: principal.principal_id,
            project_id: Some(pack.project_id),
            op_id: "cloak_pack_save_handoff".into(),
            policy_epoch: policy.policy_epoch,
            posture_hash: policy.posture_hash.clone(),
            state_snapshot_hash: pack.pack_sha256.clone(),
            proposal_hash,
            plain_english_summary: format!("{} wants to save project handoff \"{clean_title}\" ({} bytes) for {}.", principal.label, clean_content.len(), pack.name),
            exact_effect: format!("Save new file {dest_label} (non-overwriting, 0600)"),
            reversibility: ReversibilityClass::LocallyReversible,
            touched_resources: vec![Resource {
                resource_id: format!("pack:{}:handoff:{file_name}", pack.project_id),
                kind: ResourceKind::HandoffArtifact,
                project_id: Some(pack.project_id),
                display_label: dest_label.clone(),
                content_sha256: Some(content_sha256),
            }],
            secret_count: 0,
            redacted_term_count,
            destination_label: dest_label,
            cost_ceiling_micro_usd: 0,
            expires_at,
            status: ProposalStatus::Pending,
            approval_binding_v3: Some(approval_binding_v3),
        };
        // Persist owner-only 0600 staged draft BEFORE inserting proposal into packs.json so no Pending proposal
        // exists without its cryptographically bound staged draft; clean up draft on store failure and prune evicted drafts.
        let staged_dir = self.staged_dir();
        make_owner_only_dir(&staged_dir)?;
        check_no_symlinks(&staged_dir)?;
        let draft = StagedHandoffDraft {
            proposal_id: proposal.proposal_id,
            project_id: pack.project_id,
            title: clean_title.to_string(),
            content: clean_content.to_string(),
            content_sha256: proposal.touched_resources.first().and_then(|r| r.content_sha256.clone()).unwrap_or_default(),
            proposal_hash: proposal.proposal_hash.clone(),
            proposer: principal.clone(),
            created_at: now,
        };
        let draft_path = self.staged_draft_path(proposal.proposal_id);
        ensure(
            fs::symlink_metadata(&draft_path).is_err(),
            || AgentHomeError::integrity("unsafe_path", "Refused pre-existing or symlinked staged draft path."),
        )?;
        let raw_draft = serde_json::to_vec_pretty(&draft).map_err(|e| AgentHomeError::Storage(format!("staged draft encode: {e}")))?;
        write_owner_only_atomically(&draft_path, &raw_draft)?;
        check_no_symlinks(&draft_path)?;
        let saved_res = self.store.mutate_locked(AgentHomeError::Storage, |state| {
            state.proposals.insert(0, proposal.clone());
            let evicted: Vec<Uuid> = if state.proposals.len() > 200 {
                state.proposals.drain(200..).map(|p| p.proposal_id).collect()
            } else {
                Vec::new()
            };
            Ok((proposal, evicted))
        });
        match saved_res {
            Ok((saved, evicted)) => {
                for old_id in evicted {
                    let _ = fs::remove_file(self.staged_draft_path(old_id));
                }
                Ok(saved)
            }
            Err(err) => {
                let _ = fs::remove_file(&draft_path);
                Err(err)
            }
        }
    }

    fn find_proposal(&self, proposal_id: Uuid) -> Result<Proposal, AgentHomeError> {
        self.list_proposals()?
            .into_iter()
            .find(|p| p.proposal_id == proposal_id)
            .ok_or_else(|| AgentHomeError::NotFound(format!("proposal {proposal_id}")))
    }

    /// Read-only verified inspection of a staged handoff draft bound to `proposal_id`.
    /// Fails closed on symlink, missing draft, hash tamper, or secret injection.
    pub fn inspect_staged_handoff(&self, proposal_id: Uuid) -> Result<StagedHandoffPreview, AgentHomeError> {
        let proposal = self.find_proposal(proposal_id)?;
        let draft_path = self.staged_draft_path(proposal_id);
        check_no_symlinks(&draft_path)?;
        let bytes = read_file_no_follow(&draft_path, MAX_HANDOFF_BYTES.saturating_mul(2))?;
        let draft: StagedHandoffDraft = serde_json::from_slice(&bytes)
            .map_err(|e| AgentHomeError::integrity("staged_draft_corrupt", format!("Corrupt staged handoff draft: {e}")))?;
        ensure(
            draft.proposal_id == proposal.proposal_id
                && draft.proposal_hash == proposal.proposal_hash
                && proposal.project_id == Some(draft.project_id)
                && draft.proposer.principal_id == proposal.principal_id,
            || AgentHomeError::integrity("staged_draft_mismatch", "Staged handoff draft does not match proposal identity, proposer, project, or hash."),
        )?;
        let expected_sha = proposal.touched_resources.first().and_then(|r| r.content_sha256.as_deref()).unwrap_or("");
        let live_sha = sha256_hex(draft.content.trim().as_bytes());
        ensure(!expected_sha.is_empty() && live_sha == expected_sha && draft.content_sha256 == expected_sha, || {
            AgentHomeError::integrity("staged_draft_tampered", "Staged handoff draft bytes failed live SHA-256 verification.")
        })?;
        let secrets = PrivacyShield::detect_secrets(draft.content.trim());
        ensure(secrets.is_empty(), || {
            AgentHomeError::denied("secret_detected", format!("Refused staged handoff draft containing {} detected credential(s).", secrets.len()))
        })?;
        Ok(StagedHandoffPreview {
            proposal,
            title: draft.title,
            content: draft.content,
            content_sha256: live_sha,
            proposer: draft.proposer,
            verified: true,
        })
    }

    /// Approves and commits a staged handoff proposal directly from its SHA-256-verified owner-only draft,
    /// enforcing every PolicyEpoch, proposalHash, and non-self-escalation invariant via `commit_handoff_from_approved_proposal`.
    pub fn approve_staged_handoff_proposal(
        &mut self,
        proposal_id: Uuid,
        expected_proposal_hash: &str,
        approver: &Principal,
        live_policy: &PolicySnapshot,
        now: DateTime<Utc>,
    ) -> Result<HandoffCommitOutcome, AgentHomeError> {
        let pre_proposal = self.find_proposal(proposal_id)?;
        ensure(pre_proposal.status == ProposalStatus::Pending, || {
            AgentHomeError::integrity(
                "proposal_not_pending",
                format!("Proposal is {:?}, not pending.", pre_proposal.status),
            )
        })?;
        let preview = self.inspect_staged_handoff(proposal_id)?;
        let outcome = self.commit_handoff_from_approved_proposal(
            proposal_id,
            expected_proposal_hash,
            approver,
            &preview.proposer,
            live_policy,
            &preview.title,
            &preview.content,
            now,
        )?;
        let _ = fs::remove_file(self.staged_draft_path(proposal_id));
        Ok(outcome)
    }

    /// Owner-only denial / dismissal of a Pending or Stale proposal; removes any staged draft file.
    pub fn deny_proposal(
        &mut self,
        proposal_id: Uuid,
        approver: &Principal,
        reason: Option<&str>,
    ) -> Result<Proposal, AgentHomeError> {
        ensure(approver.kind == PrincipalKind::Owner, || {
            AgentHomeError::denied("self_escalation_forbidden", "Only the Owner principal may deny or dismiss a Proposal.")
        })?;
        let updated = self.store.mutate_locked(AgentHomeError::Storage, |s| {
            let prop = s
                .proposals
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id)
                .ok_or_else(|| AgentHomeError::NotFound(format!("proposal {proposal_id}")))?;
            ensure(matches!(prop.status, ProposalStatus::Pending | ProposalStatus::Stale), || {
                AgentHomeError::integrity("proposal_not_pending", format!("Proposal is {:?} and cannot be denied.", prop.status))
            })?;
            prop.status = ProposalStatus::Rejected;
            if let Some(note) = reason.map(str::trim).filter(|r| !r.is_empty()) {
                prop.exact_effect = format!("Denied by Owner: {}", note.chars().take(120).collect::<String>());
            }
            Ok(prop.clone())
        })?;
        let _ = fs::remove_file(self.staged_draft_path(proposal_id));
        Ok(updated)
    }

    /// Upgrades a preserved pre-V3 staged handoff proposal by marking the legacy proposal `Stale`
    /// and creating a fresh `Pending` V3-bound proposal over the exact preserved draft content so
    /// the owner reviews and approves under the current security contract (never reusing old approval).
    pub fn upgrade_legacy_handoff_proposal(
        &mut self,
        proposal_id: Uuid,
        live_policy: &PolicySnapshot,
        now: DateTime<Utc>,
    ) -> Result<Proposal, AgentHomeError> {
        let existing = self.find_proposal(proposal_id)?;
        ensure(existing.status == ProposalStatus::Pending, || {
            AgentHomeError::denied("proposal_not_pending", format!("Legacy proposal is {:?}, not pending.", existing.status))
        })?;
        ensure(existing.approval_binding_v3.is_none(), || {
            AgentHomeError::Invalid("Proposal already carries ApprovalBindingV3.".into())
        })?;
        let pid = existing.project_id.ok_or_else(|| AgentHomeError::Invalid("Proposal is missing project_id.".into()))?;
        let preview = self.inspect_staged_handoff(proposal_id)?;
        // Claim the legacy proposal atomically under lock so concurrent callers cannot mint duplicates.
        self.store.mutate_locked(AgentHomeError::Storage, |s| {
            let old = s
                .proposals
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id)
                .ok_or_else(|| AgentHomeError::NotFound(format!("proposal {proposal_id}")))?;
            ensure(old.status == ProposalStatus::Pending && old.approval_binding_v3.is_none(), || {
                AgentHomeError::denied("proposal_not_pending", format!("Legacy proposal is {:?}, not pending.", old.status))
            })?;
            old.status = ProposalStatus::Stale;
            Ok(())
        })?;
        let fresh = match self.rehearse_handoff(
            &preview.proposer,
            live_policy,
            pid,
            &preview.title,
            &preview.content,
            now,
        ) {
            Ok(fresh) => fresh,
            Err(err) => {
                let _ = self.store.mutate_locked(AgentHomeError::Storage, |s| {
                    if let Some(old) = s.proposals.iter_mut().find(|p| p.proposal_id == proposal_id)
                        && old.status == ProposalStatus::Stale
                    {
                        old.status = ProposalStatus::Pending;
                    }
                    Ok(())
                });
                return Err(err);
            }
        };
        let _ = fs::remove_file(self.staged_draft_path(proposal_id));
        Ok(fresh)
    }

    /// Owner-authorized recovery entry point exposed over FFI and Tauri.
    pub fn recover_handoff_commit_authorized(
        &mut self,
        proposal_id: Uuid,
        approver: &Principal,
        live_policy: &PolicySnapshot,
        now: DateTime<Utc>,
    ) -> Result<HandoffCommitOutcome, AgentHomeError> {
        ensure(approver.kind == PrincipalKind::Owner, || {
            AgentHomeError::denied("owner_required", "Only the Mac/PC owner may trigger handoff commit recovery.")
        })?;
        self.recover_handoff_commit(proposal_id, live_policy, now)
    }

    /// Recovers or reconciles an approved handoff commit across filesystem errors or restarts.
    /// Uses stable `(proposal_id, artifact_id, job_id, receipt_id)` stored in `JobJournal`
    /// so repeated recovery attempts converge idempotently to one artifact, one receipt, and one pack entry.
    /// If the artifact has not yet been written, live policy and ApprovalBindingV3 are revalidated first.
    pub fn recover_handoff_commit(
        &mut self,
        proposal_id: Uuid,
        live_policy: &PolicySnapshot,
        now: DateTime<Utc>,
    ) -> Result<HandoffCommitOutcome, AgentHomeError> {
        let mut journal = JobJournal::open(&self.data_dir)?;
        let job = journal
            .list()?
            .into_iter()
            .find(|j| j.proposal_id == Some(proposal_id) && j.op_id == "cloak_pack_save_handoff")
            .ok_or_else(|| {
                AgentHomeError::NotFound(format!("durable handoff job for proposal {proposal_id}"))
            })?;
        let checkpoint_val = job.checkpoint_json.clone().ok_or_else(|| {
            AgentHomeError::integrity(
                "missing_commit_checkpoint",
                "Durable handoff job is missing recovery checkpoint metadata.",
            )
        })?;
        let checkpoint: HandoffCommitCheckpoint = serde_json::from_value(checkpoint_val)
            .map_err(|e| AgentHomeError::integrity("corrupt_commit_checkpoint", format!("Invalid checkpoint: {e}")))?;

        let pack = self.get_pack(checkpoint.project_id)?;
        if job.state == JobState::Completed {
            if let Some(existing_artifact) = pack
                .handoff_artifacts
                .iter()
                .find(|a| a.artifact_id == checkpoint.artifact_id)
                .cloned()
                && let Some(receipt) =
                    ExecutionReceiptRecord::load_verified(&self.data_dir, checkpoint.receipt_id)?
            {
                let target_path = self.handoff_dir_for(&pack).join(&existing_artifact.file_name);
                if target_path.exists() {
                    let bytes = read_file_no_follow(&target_path, MAX_HANDOFF_BYTES)?;
                    ensure(sha256_hex(&bytes) == checkpoint.content_sha256, || {
                        AgentHomeError::integrity(
                            "handoff_tampered_or_stale",
                            "Completed handoff file failed SHA-256 verification.",
                        )
                    })?;
                    return Ok(HandoffCommitOutcome {
                        pack,
                        artifact: existing_artifact,
                        job,
                        receipt,
                    });
                }
            }
        }

        ensure(
            matches!(
                job.state,
                JobState::Queued | JobState::Reconciling | JobState::Running | JobState::PartialCompleted | JobState::Completed
            ),
            || {
                AgentHomeError::integrity(
                    "job_not_recoverable",
                    format!("Handoff job is {:?} and cannot be reconciled.", job.state),
                )
            },
        )?;
        let proposal = self.find_proposal(proposal_id)?;
        ensure(proposal.status == ProposalStatus::Approved, || {
            AgentHomeError::integrity(
                "proposal_not_approved",
                format!("Proposal {proposal_id} is {:?}; recovery requires an Approved proposal.", proposal.status),
            )
        })?;

        let target_dir = self.handoff_dir_for(&pack);
        let existing_on_disk = checkpoint
            .planned_file_name
            .as_deref()
            .and_then(|name| {
                let p = target_dir.join(name);
                if !p.exists() {
                    return None;
                }
                let bytes = read_file_no_follow(&p, MAX_HANDOFF_BYTES).ok()?;
                (sha256_hex(&bytes) == checkpoint.content_sha256).then(|| (name.to_string(), bytes))
            });

        let clean_content = if let Some((_, bytes)) = existing_on_disk {
            String::from_utf8(bytes)
                .map_err(|_| AgentHomeError::integrity("handoff_non_utf8", "Recovered handoff bytes are not valid UTF-8."))?
        } else {
            // Side effect has NOT occurred yet: revalidate live policy & ApprovalBindingV3 fail-closed.
            let persisted_policy = PolicyEpochStore::open(&self.data_dir).current(now)?;
            ensure(
                live_policy.verify_hash()
                    && persisted_policy.as_ref().is_none_or(|p| {
                        p.policy_epoch == live_policy.policy_epoch
                            && p.posture_hash == live_policy.posture_hash
                    }),
                || AgentHomeError::integrity("policy_epoch_drift", "Security posture changed before handoff output was written; recovery aborted."),
            )?;
            proposal.verify_approval_binding_v3(
                live_policy,
                crate::approval_contract::ApprovalStage::FinalPublish,
                &format!("sha256:{}", checkpoint.content_sha256),
                0,
                now,
            )?;
            let preview = self.inspect_staged_handoff(proposal_id)?;
            ensure(preview.content_sha256 == checkpoint.content_sha256, || {
                AgentHomeError::integrity(
                    "content_digest_mismatch",
                    "Staged draft digest no longer matches recovery checkpoint.",
                )
            })?;
            preview.content
        };

        self.execute_handoff_checkpoint(&mut journal, job, checkpoint, &clean_content, now)
    }

    fn execute_handoff_checkpoint(
        &mut self,
        journal: &mut JobJournal,
        mut job: DurableJob,
        mut checkpoint: HandoffCommitCheckpoint,
        clean_content: &str,
        now: DateTime<Utc>,
    ) -> Result<HandoffCommitOutcome, AgentHomeError> {
        let pack = self.get_pack(checkpoint.project_id)?;
        let target_dir = self.handoff_dir_for(&pack);
        make_owner_only_dir(&target_dir)?;
        check_no_symlinks(&target_dir)?;

        let save_cp = |journal: &mut JobJournal,
                       job: DurableJob,
                       cp: &HandoffCommitCheckpoint|
         -> Result<DurableJob, AgentHomeError> {
            let mut next = job;
            next.checkpoint_json =
                Some(serde_json::to_value(cp).map_err(|e| AgentHomeError::Storage(e.to_string()))?);
            next.updated_at = now;
            journal.upsert(next)
        };

        // Step 1: Allocate or verify planned filename durably BEFORE creating the artifact file.
        let planned = if let Some(planned) = checkpoint.planned_file_name.clone() {
            ensure_single_normal_filename(&planned)?;
            planned
        } else {
            let planned = allocate_unique_handoff_filename(&target_dir, &checkpoint.slug)?;
            checkpoint.planned_file_name = Some(planned.clone());
            job.state = JobState::Running;
            job = save_cp(journal, job, &checkpoint)?;
            planned
        };
        let candidate = target_dir.join(&planned);
        let file_name = if candidate.exists() {
            check_no_symlinks(&candidate)?;
            let existing_bytes = read_file_no_follow(&candidate, MAX_HANDOFF_BYTES)?;
            if sha256_hex(&existing_bytes) == checkpoint.content_sha256 {
                planned
            } else {
                let fresh = write_unique_owner_only_handoff(
                    &target_dir,
                    &checkpoint.slug,
                    clean_content.as_bytes(),
                )?;
                checkpoint.planned_file_name = Some(fresh.clone());
                fresh
            }
        } else {
            write_exact_owner_only_handoff(&candidate, clean_content.as_bytes())?;
            planned
        };
        if !checkpoint.artifact_written {
            checkpoint.artifact_written = true;
            job.state = JobState::PartialCompleted;
            job.output_resource_ids = vec![format!("handoff:{}", checkpoint.artifact_id)];
            job = save_cp(journal, job, &checkpoint)?;
        }

        let artifact = HandoffArtifactRecord {
            artifact_id: checkpoint.artifact_id,
            file_name: file_name.clone(),
            relative_path: file_name,
            sha256: checkpoint.content_sha256.clone(),
            title: checkpoint.title.clone(),
            created_by_principal: checkpoint.proposer_label.clone(),
            created_by_harness: checkpoint.proposer_harness.clone(),
            created_at: checkpoint.recorded_at,
            bytes: checkpoint.bytes,
            receipt_id: checkpoint.receipt_id,
        };

        // Step 2: Seal or idempotently reuse the stable-ID Ed25519 receipt.
        let receipt = if let Some(existing) =
            ExecutionReceiptRecord::load_verified(&self.data_dir, checkpoint.receipt_id)?
        {
            existing
        } else {
            ExecutionReceiptRecord::seal(
                &self.data_dir,
                ExecutionReceiptPayload {
                    receipt_id: checkpoint.receipt_id,
                    job_id: checkpoint.job_id,
                    proposal_id: Some(checkpoint.proposal_id),
                    principal_id: checkpoint.proposer_id,
                    project_id: Some(checkpoint.project_id),
                    op_id: checkpoint.op_id.clone(),
                    policy_epoch: checkpoint.policy_epoch,
                    posture_hash: checkpoint.posture_hash.clone(),
                    secret_count: 0,
                    redacted_term_count: checkpoint.redacted_term_count,
                    cost_micro_usd: 0,
                    output_digests: vec![format!("sha256:{}", checkpoint.content_sha256)],
                    visibility: ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly,
                    recorded_at: checkpoint.recorded_at,
                },
            )?
        };
        if !checkpoint.receipt_sealed {
            checkpoint.receipt_sealed = true;
            job = save_cp(journal, job, &checkpoint)?;
        }

        // Step 3: Idempotently update ProjectContextPack metadata (zero duplicate artifacts).
        let updated_pack = self.store.mutate_locked(AgentHomeError::Storage, |s| {
            let p = s
                .packs
                .iter_mut()
                .find(|x| x.project_id == checkpoint.project_id)
                .ok_or_else(|| AgentHomeError::NotFound(format!("ProjectContextPack {}", checkpoint.project_id)))?;
            if !p.handoff_artifacts.iter().any(|a| a.artifact_id == artifact.artifact_id) {
                p.handoff_artifacts.insert(0, artifact.clone());
                p.pack_version = p.pack_version.saturating_add(1);
                p.updated_at = now;
                p.pack_sha256 = p.compute_digest()?;
            }
            Ok(p.clone())
        })?;

        // Step 4: Mark Completed ONLY once artifact, receipt, and pack metadata all agree.
        checkpoint.pack_updated = true;
        job.state = JobState::Completed;
        job.output_resource_ids = vec![format!("handoff:{}", checkpoint.artifact_id)];
        job = save_cp(journal, job, &checkpoint)?;

        let _ = fs::remove_file(self.staged_draft_path(checkpoint.proposal_id));
        Ok(HandoffCommitOutcome { pack: updated_pack, artifact, job, receipt })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn commit_handoff_from_approved_proposal(
        &mut self,
        proposal_id: Uuid,
        expected_proposal_hash: &str,
        approver: &Principal,
        proposer: &Principal,
        live_policy: &PolicySnapshot,
        title: &str,
        content: &str,
        now: DateTime<Utc>,
    ) -> Result<HandoffCommitOutcome, AgentHomeError> {
        let (clean_title, clean_content) = (title.trim(), content.trim());
        ensure(!clean_title.is_empty() && clean_title.chars().count() <= 120, || AgentHomeError::Invalid("Handoff title must be 1..=120 characters.".into()))?;
        ensure(!clean_content.is_empty() && clean_content.len() <= MAX_HANDOFF_BYTES, || AgentHomeError::Invalid("Handoff content must be 1..=65536 bytes.".into()))?;
        ensure(PrivacyShield::detect_secrets(clean_content).is_empty(), || AgentHomeError::denied("secret_detected", "Refused handoff commit containing credentials."))?;
        let content_sha256 = sha256_hex(clean_content.as_bytes());
        let slug = safe_library_slug(clean_title);

        // Verify caller-supplied live_policy matches persisted live PolicyEpochStore (prevents stale-caller bypass).
        let persisted_policy = PolicyEpochStore::open(&self.data_dir).current(now)?;
        let persisted_drifted = persisted_policy
            .as_ref()
            .is_some_and(|p| p.policy_epoch != live_policy.policy_epoch || p.posture_hash != live_policy.posture_hash);

        // Check Pending status BEFORE writing any durable intent to JobJournal so non-pending calls
        // never create duplicate or orphaned jobs.
        let pre_proposal = self.find_proposal(proposal_id)?;
        ensure(pre_proposal.status == ProposalStatus::Pending, || {
            AgentHomeError::integrity("proposal_not_pending", format!("Proposal is {:?}, not pending.", pre_proposal.status))
        })?;
        let pre_pid = pre_proposal
            .project_id
            .ok_or_else(|| AgentHomeError::Invalid("Proposal is missing project_id.".into()))?;

        // Reuse ONE durable intent (job_id, artifact_id, receipt_id) per proposal if an earlier
        // attempt already recorded one, preventing duplicate intents across retries.
        let mut journal = JobJournal::open(&self.data_dir)?;
        let existing_intent = journal
            .list()?
            .into_iter()
            .find(|j| j.proposal_id == Some(proposal_id) && j.op_id == pre_proposal.op_id);
        let (artifact_id, job_id, receipt_id) = existing_intent
            .as_ref()
            .and_then(|j| j.checkpoint_json.as_ref().and_then(|v| serde_json::from_value::<HandoffCommitCheckpoint>(v.clone()).ok()))
            .map(|cp| (cp.artifact_id, cp.job_id, cp.receipt_id))
            .unwrap_or_else(|| (Uuid::new_v4(), existing_intent.as_ref().map_or_else(Uuid::new_v4, |j| j.job_id), Uuid::new_v4()));

        let checkpoint = HandoffCommitCheckpoint {
            proposal_id,
            project_id: pre_pid,
            artifact_id,
            receipt_id,
            job_id,
            title: clean_title.to_string(),
            slug: slug.clone(),
            content_sha256: content_sha256.clone(),
            bytes: clean_content.len(),
            proposer_id: proposer.principal_id,
            proposer_label: proposer.label.clone(),
            proposer_harness: proposer.harness_id.clone(),
            op_id: pre_proposal.op_id.clone(),
            policy_epoch: live_policy.policy_epoch,
            posture_hash: live_policy.posture_hash.clone(),
            redacted_term_count: pre_proposal.redacted_term_count,
            recorded_at: now,
            planned_file_name: None,
            artifact_written: false,
            receipt_sealed: false,
            pack_updated: false,
        };
        let mut intent_job = journal.upsert(DurableJob {
            job_id,
            proposal_id: Some(proposal_id),
            principal_id: proposer.principal_id,
            project_id: Some(pre_pid),
            op_id: pre_proposal.op_id.clone(),
            state: JobState::Queued,
            owner_session_id: Some(current_runtime_session_id().to_string()),
            checkpoint_json: Some(serde_json::to_value(&checkpoint).map_err(|e| AgentHomeError::Storage(e.to_string()))?),
            created_at: existing_intent.as_ref().map_or(now, |j| j.created_at),
            updated_at: now,
            ..Default::default()
        })?;

        // Atomically verify approval, exact title+content proposal_hash, and claim Pending -> Approved under lock.
        // Every rejected claim path (whether marking Stale or returning Err) transitions intent_job -> Failed.
        let claim_result: Result<Result<(Proposal, ProjectContextPack), AgentHomeError>, AgentHomeError> =
            self.store.mutate_locked(AgentHomeError::Storage, |s| {
                let prop_idx = s.proposals.iter().position(|p| p.proposal_id == proposal_id).ok_or_else(|| AgentHomeError::NotFound(format!("proposal {proposal_id}")))?;
                if s.proposals[prop_idx].status != ProposalStatus::Pending {
                    return Err(AgentHomeError::integrity("proposal_not_pending", format!("Proposal is {:?}, not pending.", s.proposals[prop_idx].status)));
                }
                if persisted_drifted {
                    s.proposals[prop_idx].status = ProposalStatus::Stale;
                    return Ok(Err(AgentHomeError::integrity("policy_epoch_drift", "Caller PolicySnapshot is stale against persisted PolicyEpochStore.")));
                }
                let pid = s.proposals[prop_idx].project_id.ok_or_else(|| AgentHomeError::Invalid("Proposal is missing project_id.".into()))?;
                let pack = s.packs.iter().find(|p| p.project_id == pid).cloned().ok_or_else(|| AgentHomeError::NotFound(format!("ProjectContextPack {pid}")))?;
                if let Err(err) = s.proposals[prop_idx].verify_approval(live_policy, &pack.pack_sha256, expected_proposal_hash, approver, now) {
                    if matches!(err.code(), "policy_epoch_drift" | "state_snapshot_drift") {
                        s.proposals[prop_idx].status = ProposalStatus::Stale;
                        return Ok(Err(err));
                    }
                    return Err(err);
                }
                let expected_sha = s.proposals[prop_idx].touched_resources.first().and_then(|r| r.content_sha256.as_deref()).unwrap_or("");
                ensure(content_sha256 == expected_sha, || AgentHomeError::integrity("content_digest_mismatch", "Committed handoff bytes differ from rehearsed proposal."))?;
                let live_prefixed_sha = format!("sha256:{content_sha256}");
                s.proposals[prop_idx].verify_approval_binding_v3(
                    live_policy,
                    crate::approval_contract::ApprovalStage::FinalPublish,
                    &live_prefixed_sha,
                    0,
                    now,
                )?;
                let recomputed = handoff_proposal_hash(pack.project_id, &pack.pack_sha256, &slug, clean_title, &content_sha256, live_policy)?;
                ensure(recomputed == s.proposals[prop_idx].proposal_hash, || AgentHomeError::integrity("proposal_hash_mismatch", "Committed title or payload differs from rehearsed proposalHash."))?;
                if let Some(binding) = s.proposals[prop_idx].approval_binding_v3.as_mut() {
                    binding.approving_principal_id = approver.principal_id;
                }
                s.proposals[prop_idx].status = ProposalStatus::Approved;
                Ok(Ok((s.proposals[prop_idx].clone(), pack)))
            });
        let (_proposal, _pack) = match claim_result {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) | Err(err) => {
                intent_job.state = JobState::Failed;
                intent_job.updated_at = now;
                let _ = journal.upsert(intent_job);
                return Err(err);
            }
        };

        intent_job.state = JobState::Running;
        intent_job.updated_at = now;
        intent_job = journal.upsert(intent_job)?;

        self.execute_handoff_checkpoint(&mut journal, intent_job, checkpoint, clean_content, now)
    }

    pub fn read_verified_handoff(&self, project_id: Uuid, artifact_id: Uuid) -> Result<VerifiedHandoffReadResult, AgentHomeError> {
        let pack = self.get_pack(project_id)?;
        let artifact = pack.handoff_artifacts.iter().find(|a| a.artifact_id == artifact_id).cloned().ok_or_else(|| AgentHomeError::NotFound(format!("handoff artifact {artifact_id}")))?;
        ensure_single_normal_filename(&artifact.file_name)?;
        let path = self.handoff_dir_for(&pack).join(&artifact.file_name);
        check_no_symlinks(&path)?;
        let bytes = read_file_no_follow(&path, MAX_HANDOFF_BYTES)?;
        let live_sha = sha256_hex(&bytes);
        ensure(live_sha == artifact.sha256, || AgentHomeError::integrity("handoff_tampered_or_stale", format!("Handoff '{}' failed live SHA-256 check (expected {}, got {}).", artifact.file_name, artifact.sha256, live_sha)))?;
        let content = String::from_utf8(bytes).map_err(|_| AgentHomeError::integrity("handoff_non_utf8", "Handoff artifact is not valid UTF-8."))?;
        let secrets = PrivacyShield::detect_secrets(&content);
        ensure(secrets.is_empty(), || AgentHomeError::denied("handoff_secret_detected", format!("Refused handoff '{}': detected {} credential(s) on read.", artifact.file_name, secrets.len())))?;
        let private_term_hits = count_private_term_hits(&content, &pack.private_terms);
        Ok(VerifiedHandoffReadResult { artifact, content, verified_sha256: live_sha, secret_count: 0, private_term_hits })
    }
}

// ---- 4. Unified Operation Descriptors & Stage 2 MCP Dispatcher ----

pub fn local_ai_operation_descriptors() -> Vec<OperationDescriptor> {
    [
        ("cloak_models_matrix", "Inspect machine model matrix", CapabilityScope::ReadProjects, ReversibilityClass::ReadOnly, RiskTier::Tier0Read),
        ("cloak_models_adopt_scan", "Scan or adopt local model weights", CapabilityScope::OperateLocalAi, ReversibilityClass::LocallyReversible, RiskTier::Tier1LocalWrite),
        ("cloak_sessions_import_scrub", "Import and scrub local coding sessions", CapabilityScope::ReadLibraryFiles, ReversibilityClass::ReadOnly, RiskTier::Tier1LocalWrite),
        ("cloak_kv_cache_inspect", "Inspect encrypted KV cache", CapabilityScope::ReadProjects, ReversibilityClass::ReadOnly, RiskTier::Tier0Read),
        ("cloak_lora_plan_or_propose", "Plan or propose local MLX LoRA job", CapabilityScope::WriteDrafts, ReversibilityClass::LocallyReversible, RiskTier::Tier1LocalWrite),
        ("cloak_speculative_check", "Check speculative draft compatibility", CapabilityScope::ReadProjects, ReversibilityClass::ReadOnly, RiskTier::Tier0Read),
        ("cloak_routines_manage", "Manage scheduled private local routines", CapabilityScope::WriteDrafts, ReversibilityClass::Compensatable, RiskTier::Tier1LocalWrite),
        ("cloak_regents_describe", "Describe Regents local work capability", CapabilityScope::ReadProjects, ReversibilityClass::ReadOnly, RiskTier::Tier0Read),
        ("cloak_regents_prepare", "Prepare Regents local work preview", CapabilityScope::WriteDrafts, ReversibilityClass::LocallyReversible, RiskTier::Tier1LocalWrite),
        (
            "cloak_regents_skill_check",
            "Check a Skill edit before shipping",
            CapabilityScope::ReadProjects,
            ReversibilityClass::ReadOnly,
            RiskTier::Tier0Read,
        ),
    ]
    .into_iter()
    .map(|(op_id, title, scope, reversibility, risk_tier)| OperationDescriptor {
        op_id: op_id.into(),
        domain: "local_ai".into(),
        title: title.into(),
        required_scopes: vec![scope],
        network_requirement: NetworkRequirement::None,
        reversibility,
        risk_tier,
        disclosure_scan_required: false,
        remote_safe: false,
        owner_auth_required: false,
    })
    .collect()
}

pub fn agent_home_mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({"name": "cloak_pack_get", "description": "Read an approved Project Context Pack and latest verified handoff (live O_NOFOLLOW SHA-256 + Privacy Shield).", "inputSchema": {"type": "object", "properties": {"projectId": {"type": "string"}, "includeLatestHandoff": {"type": "boolean"}, "purpose": {"type": "string"}}}}),
        json!({"name": "cloak_pack_list_handoffs", "description": "List saved handoff artifacts for a Project Context Pack and optionally read one verified by artifactId.", "inputSchema": {"type": "object", "properties": {"projectId": {"type": "string"}, "artifactId": {"type": "string"}, "purpose": {"type": "string"}}}}),
        json!({"name": "cloak_pack_rehearse_handoff", "description": "Rehearse saving a project handoff Markdown draft for human approval (scans secrets & private terms, non-overwriting, exact policyEpoch).", "inputSchema": {"type": "object", "required": ["projectId", "title", "content"], "properties": {"projectId": {"type": "string"}, "title": {"type": "string"}, "content": {"type": "string"}, "purpose": {"type": "string"}}}}),
    ]
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentHomeMcpContext {
    pub principal_id: Option<Uuid>,
    pub caller_label: String,
    pub harness_id: Option<String>,
    pub is_remote: bool,
    pub security_profile: Option<SecurityProfile>,
    pub offline_session_enforced: bool,
}

pub fn dispatch_agent_home_mcp_tool(data_dir: &Path, name: &str, args: &Value, ctx: &AgentHomeMcpContext) -> Result<Value, AgentHomeError> {
    let now = Utc::now();
    let mut epoch_store = PolicyEpochStore::open(data_dir);
    // Read-only lookup of live PolicySnapshot; only initialize if policy_epoch == 0 so MCP calls never clobber live posture.
    let policy = match epoch_store.current(now)? {
        Some(existing) => existing,
        None => epoch_store.observe(
            PolicyDimensions {
                security_profile: ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly),
                offline_session_enforced: ctx.offline_session_enforced,
                ..Default::default()
            },
            now,
        )?,
    };
    if ctx.is_remote {
        policy.allows_remote_bridge()?;
        ensure(!ctx.offline_session_enforced, || AgentHomeError::denied("offline_session_blocked", "Offline Session blocks Remote MCP Bridge."))?;
        ensure(ctx.security_profile == Some(SecurityProfile::PrivateCloud), || AgentHomeError::denied("security_profile_blocked", "Remote MCP Bridge requires PrivateCloud posture."))?;
    }
    let mut store = ProjectContextPackStore::open(data_dir)?;
    let pid = if let Some(raw) = args.get("projectId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Uuid::parse_str(raw).map_err(|_| AgentHomeError::Invalid("projectId must be a valid UUID.".into()))?
    } else {
        store.list_packs()?.first().map(|p| p.project_id).ok_or_else(|| AgentHomeError::NotFound("No Project Context Pack configured.".into()))?
    };

    match name {
        "cloak_pack_get" => {
            let pack = store.get_pack(pid)?;
            let folder_names: Vec<String> = pack.approved_folders.iter().filter_map(|p| Path::new(p).file_name().and_then(|n| n.to_str()).map(str::to_string)).collect();
            let include_latest = args.get("includeLatestHandoff").and_then(Value::as_bool).unwrap_or(true);
            let latest_handoff = if include_latest && let Some(first) = pack.handoff_artifacts.first() {
                Some(store.read_verified_handoff(pid, first.artifact_id)?)
            } else {
                None
            };
            Ok(json!({
                "projectId": pack.project_id, "name": pack.name, "packVersion": pack.pack_version, "packSha256": pack.pack_sha256,
                "approvedFolderNames": folder_names, "localNotes": pack.local_notes, "handoffCount": pack.handoff_artifacts.len(),
                "handoffArtifacts": pack.handoff_artifacts, "latestHandoff": latest_handoff, "policyEpoch": policy.policy_epoch,
            }))
        }
        "cloak_pack_list_handoffs" => {
            let pack = store.get_pack(pid)?;
            if let Some(aid_str) = args.get("artifactId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                let aid = Uuid::parse_str(aid_str).map_err(|_| AgentHomeError::Invalid("artifactId must be a valid UUID.".into()))?;
                return Ok(json!({ "projectId": pid, "handoff": store.read_verified_handoff(pid, aid)? }));
            }
            Ok(json!({ "projectId": pid, "name": pack.name, "packSha256": pack.pack_sha256, "handoffArtifacts": pack.handoff_artifacts }))
        }
        "cloak_pack_rehearse_handoff" => {
            ensure(!ctx.is_remote, || AgentHomeError::denied("remote_mcp_tool_forbidden", "cloak_pack_rehearse_handoff is not enabled for Remote MCP Bridge leases in Stage 2."))?;
            let title = args.get("title").and_then(Value::as_str).ok_or_else(|| AgentHomeError::Invalid("title is required.".into()))?;
            let content = args.get("content").and_then(Value::as_str).ok_or_else(|| AgentHomeError::Invalid("content is required.".into()))?;
            let principal = Principal {
                principal_id: ctx.principal_id.unwrap_or_else(Uuid::new_v4),
                kind: PrincipalKind::LocalApp,
                label: if ctx.caller_label.trim().is_empty() { "Local Agent".into() } else { ctx.caller_label.clone() },
                parent_principal_id: None,
                harness_id: ctx.harness_id.clone(),
            };
            let proposal = store.rehearse_handoff(&principal, &policy, pid, title, content, now)?;
            Ok(json!({ "proposal": proposal, "awaitingHumanApproval": true }))
        }
        _ => Err(AgentHomeError::Invalid(format!("Unknown agent_home MCP tool '{name}'."))),
    }
}

// ---- Helpers ----

fn canonical_string(path: &Path) -> String {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().into_owned()
}

fn check_no_symlinks(path: &Path) -> Result<(), AgentHomeError> {
    reject_any_symlink_in_path(path).map_err(|e| AgentHomeError::integrity("unsafe_path", e.to_string()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn count_private_term_hits(text: &str, private_terms: &[String]) -> usize {
    let lower = text.to_ascii_lowercase();
    private_terms.iter().map(|t| t.trim()).filter(|t| t.len() >= 2 && lower.contains(&t.to_ascii_lowercase())).count()
}

fn handoff_proposal_hash(
    project_id: Uuid,
    pack_sha256: &str,
    file_name: &str,
    clean_title: &str,
    content_sha256: &str,
    policy: &PolicySnapshot,
) -> Result<String, AgentHomeError> {
    sha256_prefixed_jcs(&json!({
        "opId": "cloak_pack_save_handoff", "projectId": project_id, "packSha256": pack_sha256,
        "fileName": file_name, "title": clean_title, "contentSha256": content_sha256,
        "policyEpoch": policy.policy_epoch, "postureHash": policy.posture_hash,
    }))
    .map_err(|e| AgentHomeError::Storage(format!("proposal hash: {e}")))
}

fn ensure_single_normal_filename(name: &str) -> Result<(), AgentHomeError> {
    let mut comps = Path::new(name).components();
    let ok = !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && matches!(comps.next(), Some(std::path::Component::Normal(_)))
        && comps.next().is_none();
    ensure(ok, || AgentHomeError::integrity("unsafe_path", format!("Refused invalid handoff filename '{name}'.")))
}

fn allocate_unique_handoff_filename(dir: &Path, base_slug: &str) -> Result<String, AgentHomeError> {
    let stem = base_slug.strip_suffix(".md").unwrap_or(base_slug);
    for idx in 0..1000u32 {
        let name = if idx == 0 { format!("{stem}.md") } else { format!("{stem}-{idx}.md") };
        ensure_single_normal_filename(&name)?;
        if fs::symlink_metadata(dir.join(&name)).is_err() {
            return Ok(name);
        }
    }
    Err(AgentHomeError::Storage("Could not allocate unique non-overwriting handoff filename.".into()))
}

fn write_exact_owner_only_handoff(candidate: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = crate::storage::create_new_owner_only_file(candidate)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn write_unique_owner_only_handoff(dir: &Path, base_slug: &str, bytes: &[u8]) -> Result<String, AgentHomeError> {
    let stem = base_slug.strip_suffix(".md").unwrap_or(base_slug);
    for idx in 0..1000u32 {
        let name = if idx == 0 { format!("{stem}.md") } else { format!("{stem}-{idx}.md") };
        ensure_single_normal_filename(&name)?;
        let candidate = dir.join(&name);
        if fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }
        match write_exact_owner_only_handoff(&candidate, bytes) {
            Ok(()) => return Ok(name),
            Err(ref e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(AgentHomeError::Storage("Could not allocate unique non-overwriting handoff filename.".into()))
}

fn read_file_no_follow(path: &Path, max_bytes: usize) -> Result<Vec<u8>, AgentHomeError> {
    crate::storage::read_bounded_regular_file_if_present(path, max_bytes as u64, "handoff")
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::InvalidData => {
                AgentHomeError::integrity("handoff_too_large", "Handoff artifact exceeds maximum size limit.")
            }
            std::io::ErrorKind::InvalidInput => AgentHomeError::integrity(
                "handoff_not_regular_file",
                format!("Refused non-regular handoff file '{}'.", path.display()),
            ),
            _ => AgentHomeError::integrity(
                "handoff_unreadable_or_symlink",
                format!("Could not safely open handoff '{}': {e}", path.display()),
            ),
        })?
        .ok_or_else(|| {
            AgentHomeError::integrity(
                "handoff_unreadable_or_symlink",
                format!("Could not safely open handoff '{}': file not found", path.display()),
            )
        })
}

#[cfg(test)]
mod approval_binding_v3_enforcement_tests {
    use super::*;
    use crate::approval_contract::ApprovalStage;

    #[test]
    fn staged_handoff_proposal_attaches_and_enforces_approval_binding_v3() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let policy = PolicyEpochStore::open(dir.path()).observe(PolicyDimensions::default(), now).unwrap();
        let mut store = ProjectContextPackStore::open(dir.path()).unwrap();
        let project_id = Uuid::new_v4();
        let pack = store
            .upsert_pack(
                ProjectContextPack {
                    project_id,
                    name: "Enforced Handoff".into(),
                    pack_version: 1,
                    pack_sha256: String::new(),
                    approved_folders: vec![],
                    output_folder: None,
                    private_terms: vec![],
                    local_notes: "ApprovalBindingV3 live execution revalidation test.".into(),
                    allowed_providers: vec![],
                    max_task_cost_micro_usd: None,
                    handoff_artifacts: vec![],
                    updated_at: now,
                },
                now,
            )
            .unwrap();
        let proposer = Principal {
            principal_id: Uuid::new_v4(),
            kind: PrincipalKind::LocalApp,
            label: "Claude Code".into(),
            parent_principal_id: None,
            harness_id: Some("claude-code".into()),
        };
        let owner = Principal {
            principal_id: Uuid::new_v4(),
            kind: PrincipalKind::Owner,
            label: "Sean".into(),
            parent_principal_id: None,
            harness_id: None,
        };

        let prop = store
            .rehearse_handoff(
                &proposer,
                &policy,
                pack.project_id,
                "Phase 2 Notes",
                "Verified exact-effect handoff payload.",
                now,
            )
            .unwrap();
        let binding = prop.approval_binding_v3.as_ref().expect("v3 binding attached");
        assert_eq!(binding.schema_version, 3);
        assert_eq!(binding.stage, ApprovalStage::FinalPublish);
        assert_eq!(binding.policy_epoch, policy.policy_epoch);
        assert_eq!(binding.posture_hash, policy.posture_hash);

        // ClaimOrFund binding MUST NEVER authorize FinalPublish handoff execution.
        let mut wrong_stage = prop.clone();
        wrong_stage.approval_binding_v3.as_mut().unwrap().stage = ApprovalStage::ClaimOrFund;
        let err = wrong_stage
            .verify_approval(&policy, &pack.pack_sha256, &prop.proposal_hash, &owner, now)
            .unwrap_err();
        assert_eq!(err.code(), "approval_stage_mismatch");

        // Non-authoritative preview posture hash MUST fail closed at both Proposal::verify_approval
        // (live_policy.verify_hash -> policy_epoch_drift) and Proposal::verify_approval_binding_v3
        // (is_valid_sha256_prefixed -> approval_invalid_field).
        let mut preview_policy = policy.clone();
        preview_policy.posture_hash = format!("preview-{}", policy.posture_hash);
        let preview_err = prop
            .verify_approval(&preview_policy, &pack.pack_sha256, &prop.proposal_hash, &owner, now)
            .unwrap_err();
        assert_eq!(preview_err.code(), "policy_epoch_drift");
        let mut preview_prop = prop.clone();
        preview_prop.posture_hash = preview_policy.posture_hash.clone();
        preview_prop.approval_binding_v3.as_mut().unwrap().posture_hash =
            preview_policy.posture_hash.clone();
        let forged_verify_err = preview_prop
            .verify_approval(&preview_policy, &pack.pack_sha256, &prop.proposal_hash, &owner, now)
            .unwrap_err();
        assert_eq!(forged_verify_err.code(), "policy_epoch_drift");
        let live_digest = preview_prop
            .approval_binding_v3
            .as_ref()
            .unwrap()
            .artifact_or_args_sha256
            .clone();
        let direct_v3_err = preview_prop
            .verify_approval_binding_v3(&preview_policy, ApprovalStage::FinalPublish, &live_digest, 0, now)
            .unwrap_err();
        assert_eq!(direct_v3_err.code(), "approval_invalid_field");

        // Valid owner approval with authoritative policy passes execution-time revalidation.
        let outcome = store
            .approve_staged_handoff_proposal(prop.proposal_id, &prop.proposal_hash, &owner, &policy, now)
            .unwrap();
        assert!(outcome.receipt.verify());
        let saved = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.proposal_id == prop.proposal_id)
            .unwrap();
        assert_eq!(saved.status, ProposalStatus::Approved);
        assert_eq!(
            saved.approval_binding_v3.as_ref().map(|b| b.approving_principal_id),
            Some(owner.principal_id)
        );

        // Request #4: Legacy pre-V3 proposal for V3-required op MUST fail closed, while preserving
        // its draft for explicit re-rehearsal via upgrade_legacy_handoff_proposal.
        let legacy_prop = store
            .rehearse_handoff(
                &proposer,
                &policy,
                pack.project_id,
                "Legacy Draft",
                "Preserved pre-V3 handoff body.",
                now,
            )
            .unwrap();
        store
            .store
            .mutate_locked(AgentHomeError::Storage, |s| {
                s.proposals
                    .iter_mut()
                    .find(|p| p.proposal_id == legacy_prop.proposal_id)
                    .unwrap()
                    .approval_binding_v3 = None;
                Ok(())
            })
            .unwrap();
        let legacy_err = store
            .approve_staged_handoff_proposal(
                legacy_prop.proposal_id,
                &legacy_prop.proposal_hash,
                &owner,
                &policy,
                now,
            )
            .unwrap_err();
        assert_eq!(legacy_err.code(), "approval_binding_v3_required");
        let upgraded = store
            .upgrade_legacy_handoff_proposal(legacy_prop.proposal_id, &policy, now)
            .unwrap();
        assert!(upgraded.approval_binding_v3.is_some());
        assert_ne!(upgraded.proposal_id, legacy_prop.proposal_id);
        let old_status = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .find(|p| p.proposal_id == legacy_prop.proposal_id)
            .unwrap()
            .status;
        assert_eq!(old_status, ProposalStatus::Stale);

        // Request #3: Simulate interrupted commit (proposal Approved + durable intent job recorded,
        // before artifact/receipt/pack update), then verify idempotent recovery across repeated calls.
        let rec_prop = store
            .rehearse_handoff(
                &proposer,
                &policy,
                pack.project_id,
                "Recoverable Note",
                "Crash-safe idempotent handoff payload.",
                now,
            )
            .unwrap();
        let rec_sha = sha256_hex("Crash-safe idempotent handoff payload.".as_bytes());
        let (art_id, job_id, rcpt_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        store
            .store
            .mutate_locked(AgentHomeError::Storage, |s| {
                s.proposals
                    .iter_mut()
                    .find(|p| p.proposal_id == rec_prop.proposal_id)
                    .unwrap()
                    .status = ProposalStatus::Approved;
                Ok(())
            })
            .unwrap();
        let cp = HandoffCommitCheckpoint {
            proposal_id: rec_prop.proposal_id,
            project_id: pack.project_id,
            artifact_id: art_id,
            receipt_id: rcpt_id,
            job_id,
            title: "Recoverable Note".into(),
            slug: safe_library_slug("Recoverable Note"),
            content_sha256: rec_sha,
            bytes: "Crash-safe idempotent handoff payload.".len(),
            proposer_id: proposer.principal_id,
            proposer_label: proposer.label.clone(),
            proposer_harness: proposer.harness_id.clone(),
            op_id: "cloak_pack_save_handoff".into(),
            policy_epoch: policy.policy_epoch,
            posture_hash: policy.posture_hash.clone(),
            redacted_term_count: 0,
            recorded_at: now,
            planned_file_name: None,
            artifact_written: false,
            receipt_sealed: false,
            pack_updated: false,
        };
        JobJournal::open(dir.path())
            .unwrap()
            .upsert(DurableJob {
                job_id,
                proposal_id: Some(rec_prop.proposal_id),
                principal_id: proposer.principal_id,
                project_id: Some(pack.project_id),
                op_id: "cloak_pack_save_handoff".into(),
                state: JobState::Running,
                checkpoint_json: Some(serde_json::to_value(&cp).unwrap()),
                created_at: now,
                updated_at: now,
                ..Default::default()
            })
            .unwrap();
        // Explicit startup crash reconciliation transitions interrupted Running -> Reconciling.
        let reconciled = JobJournal::open(dir.path())
            .unwrap()
            .reconcile_abandoned_jobs("restarted-session", now)
            .unwrap();
        assert_eq!(reconciled.len(), 1);
        assert_eq!(reconciled[0].state, JobState::Reconciling);
        let r1 = store.recover_handoff_commit(rec_prop.proposal_id, &policy, now).unwrap();
        assert_eq!(r1.artifact.artifact_id, art_id);
        assert_eq!(r1.receipt.payload.receipt_id, rcpt_id);
        assert_eq!(r1.job.state, JobState::Completed);
        // Repeated recovery MUST NOT duplicate artifact, receipt, or pack entry.
        let r2 = store.recover_handoff_commit_authorized(rec_prop.proposal_id, &owner, &policy, now).unwrap();
        assert_eq!(r2.artifact.file_name, r1.artifact.file_name);
        // Non-owner cannot trigger recovery.
        assert_eq!(
            store.recover_handoff_commit_authorized(rec_prop.proposal_id, &proposer, &policy, now).unwrap_err().code(),
            "owner_required"
        );
        let matching_entries = store
            .get_pack(pack.project_id)
            .unwrap()
            .handoff_artifacts
            .iter()
            .filter(|a| a.artifact_id == art_id)
            .count();
        assert_eq!(matching_entries, 1);

        // B4: Rejected claim (wrong hash) transitions single durable intent -> Failed (no orphan Queued),
        // and retrying on same Pending proposal reuses the exact same job_id without creating duplicates.
        let retry_prop = store
            .rehearse_handoff(&proposer, &policy, pack.project_id, "Retry Note", "Retry body.", now)
            .unwrap();
        assert!(store.commit_handoff_from_approved_proposal(
            retry_prop.proposal_id, "sha256:wrong", &owner, &proposer, &policy, "Retry Note", "Retry body.", now
        ).is_err());
        let jobs_after_fail: Vec<_> = JobJournal::open(dir.path()).unwrap().list().unwrap()
            .into_iter().filter(|j| j.proposal_id == Some(retry_prop.proposal_id)).collect();
        assert_eq!(jobs_after_fail.len(), 1);
        assert_eq!(jobs_after_fail[0].state, JobState::Failed);
        let first_job_id = jobs_after_fail[0].job_id;
        let ok_retry = store.approve_staged_handoff_proposal(
            retry_prop.proposal_id, &retry_prop.proposal_hash, &owner, &policy, now
        ).unwrap();
        assert_eq!(ok_retry.job.job_id, first_job_id);
        let jobs_after_ok: Vec<_> = JobJournal::open(dir.path()).unwrap().list().unwrap()
            .into_iter().filter(|j| j.proposal_id == Some(retry_prop.proposal_id)).collect();
        assert_eq!(jobs_after_ok.len(), 1);
        // Re-committing an already Approved proposal fails closed without inserting a duplicate job.
        assert_eq!(
            store.approve_staged_handoff_proposal(retry_prop.proposal_id, &retry_prop.proposal_hash, &owner, &policy, now).unwrap_err().code(),
            "proposal_not_pending"
        );
        assert_eq!(
            JobJournal::open(dir.path()).unwrap().list().unwrap().into_iter().filter(|j| j.proposal_id == Some(retry_prop.proposal_id)).count(),
            1
        );
    }

    #[test]
    fn b5_b6_b8_journal_open_retention_and_receipt_selection_invariants() {
        let dir = tempfile::tempdir().unwrap();
        let base = Utc::now();
        let pid = Uuid::new_v4();

        // B5: open() and list() MUST NOT mutate Running / StopRequested; request_stop -> reopen -> confirm_stop works!
        let mut j = JobJournal::open(dir.path()).unwrap();
        let active_id = Uuid::new_v4();
        let old_session_id = Uuid::new_v4();
        j.upsert(DurableJob {
            job_id: active_id, principal_id: pid, op_id: "test.op".into(), state: JobState::Running,
            owner_session_id: Some("session-live".into()), created_at: base, updated_at: base, ..Default::default()
        }).unwrap();
        j.upsert(DurableJob {
            job_id: old_session_id, principal_id: pid, op_id: "test.op".into(), state: JobState::Running,
            owner_session_id: Some("session-dead".into()), created_at: base, updated_at: base, ..Default::default()
        }).unwrap();
        // Plain open() leaves both Running!
        let listed = JobJournal::open(dir.path()).unwrap().list().unwrap();
        assert_eq!(listed.iter().find(|x| x.job_id == active_id).unwrap().state, JobState::Running);
        assert_eq!(listed.iter().find(|x| x.job_id == old_session_id).unwrap().state, JobState::Running);
        // request_stop -> fresh open() -> confirm_stop succeeds!
        JobJournal::open(dir.path()).unwrap().request_stop(active_id, base).unwrap();
        let confirmed = JobJournal::open(dir.path()).unwrap().confirm_stop(active_id, base).unwrap();
        assert_eq!(confirmed.state, JobState::Stopped);
        // Startup reconcile transitions ONLY abandoned session-dead job, never session-live!
        let reconciled = JobJournal::open(dir.path()).unwrap().reconcile_abandoned_jobs("session-live", base).unwrap();
        assert_eq!(reconciled.len(), 1);
        assert_eq!(reconciled[0].job_id, old_session_id);
        assert_eq!(reconciled[0].state, JobState::Reconciling);

        // B6: Nonterminal / recoverable jobs survive >500 terminal inserts; >500 nonterminal fails closed.
        let mut j6 = JobJournal::open(dir.path()).unwrap();
        let protected_id = Uuid::new_v4();
        j6.upsert(DurableJob {
            job_id: protected_id, principal_id: pid, op_id: "protected.op".into(), state: JobState::PartialCompleted,
            created_at: base, updated_at: base, ..Default::default()
        }).unwrap();
        for idx in 0..520 {
            j6.upsert(DurableJob {
                job_id: Uuid::new_v4(), principal_id: pid, op_id: format!("done.{idx}"), state: JobState::Completed,
                created_at: base, updated_at: base, ..Default::default()
            }).unwrap();
        }
        let all_jobs = j6.list().unwrap();
        assert_eq!(all_jobs.len(), MAX_JOB_JOURNAL_ENTRIES);
        assert!(all_jobs.iter().any(|x| x.job_id == protected_id), "PartialCompleted job must never be pruned");
        assert!(all_jobs.iter().any(|x| x.job_id == old_session_id), "Reconciling job must never be pruned");

        let full_dir = tempfile::tempdir().unwrap();
        let mut jf = JobJournal::open(full_dir.path()).unwrap();
        for idx in 0..MAX_JOB_JOURNAL_ENTRIES {
            jf.upsert(DurableJob {
                job_id: Uuid::new_v4(), principal_id: pid, op_id: format!("live.{idx}"), state: JobState::Running,
                created_at: base, updated_at: base, ..Default::default()
            }).unwrap();
        }
        assert!(jf.upsert(DurableJob {
            job_id: Uuid::new_v4(), principal_id: pid, op_id: "overflow".into(), state: JobState::Running,
            created_at: base, updated_at: base, ..Default::default()
        }).is_err());

        // B8: >500 receipts + unrelated files deterministically returns newest valid receipts.
        let rdir = tempfile::tempdir().unwrap();
        let jr = rdir.path().join("job-records");
        fs::create_dir_all(&jr).unwrap();
        for i in 0..100 {
            fs::write(jr.join(format!("unrelated-{i:03}.txt")), b"noise").unwrap();
        }
        let mut newest_ids = Vec::new();
        for i in 0..515i64 {
            let rid = Uuid::new_v4();
            let ts = base + chrono::Duration::seconds(i);
            if i >= 510 { newest_ids.push(rid); }
            ExecutionReceiptRecord::seal(
                rdir.path(),
                ExecutionReceiptPayload {
                    receipt_id: rid, job_id: Uuid::new_v4(), proposal_id: None, principal_id: pid,
                    project_id: None, op_id: "test.receipt".into(), policy_epoch: 1,
                    posture_hash: "sha256:test".into(), secret_count: 0, redacted_term_count: 0,
                    cost_micro_usd: 0, output_digests: vec![], visibility: ReceiptVisibilityPolicy::PrivateLocalEncryptedOnly,
                    recorded_at: ts,
                },
            ).unwrap();
        }
        let got = ExecutionReceiptRecord::list_verified(rdir.path(), 5).unwrap();
        assert_eq!(got.len(), 5);
        newest_ids.reverse();
        let got_ids: Vec<Uuid> = got.iter().map(|e| e.receipt.payload.receipt_id).collect();
        assert_eq!(got_ids, newest_ids);
        assert!(got.iter().all(|e| e.verified));
    }

    #[test]
    fn request_stop_rejects_terminal_states_and_allows_recoverable_states() {
        let dir = tempfile::tempdir().unwrap();
        let base = Utc::now();
        let pid = Uuid::new_v4();
        let mut journal = JobJournal::open(dir.path()).unwrap();

        for terminal in [JobState::Completed, JobState::Failed, JobState::Cancelled, JobState::Stopped] {
            let id = Uuid::new_v4();
            journal
                .upsert(DurableJob {
                    job_id: id,
                    principal_id: pid,
                    op_id: "test.terminal".into(),
                    state: terminal,
                    created_at: base,
                    updated_at: base,
                    ..Default::default()
                })
                .unwrap();
            let err = journal.request_stop(id, base).unwrap_err();
            assert_eq!(err.code(), "invalid_stop_transition", "terminal state {terminal:?} must refuse request_stop");
            let persisted = journal.list().unwrap().into_iter().find(|j| j.job_id == id).unwrap();
            assert_eq!(persisted.state, terminal, "terminal state {terminal:?} must remain unchanged");
        }

        for active in [
            JobState::Queued,
            JobState::Running,
            JobState::Reconciling,
            JobState::SuspendedOnSleep,
            JobState::StopUnconfirmed,
        ] {
            let id = Uuid::new_v4();
            journal
                .upsert(DurableJob {
                    job_id: id,
                    principal_id: pid,
                    op_id: "test.active".into(),
                    state: active,
                    created_at: base,
                    updated_at: base,
                    ..Default::default()
                })
                .unwrap();
            let stopped = journal.request_stop(id, base).unwrap();
            assert_eq!(stopped.state, JobState::StopRequested, "active state {active:?} should transition to StopRequested");
        }
    }

    #[test]
    fn upgrade_legacy_handoff_proposal_rejects_replay_and_removes_legacy_draft() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mut policy_store = PolicyEpochStore::open(dir.path());
        let policy = policy_store.observe(PolicyDimensions::default(), now).unwrap();
        let mut store = ProjectContextPackStore::open(dir.path()).unwrap();
        let pack = store
            .upsert_pack(
                ProjectContextPack {
                    project_id: Uuid::new_v4(),
                    name: "Legacy Replay Pack".into(),
                    pack_version: 1,
                    pack_sha256: String::new(),
                    approved_folders: vec![],
                    output_folder: None,
                    private_terms: vec![],
                    local_notes: String::new(),
                    allowed_providers: vec![],
                    max_task_cost_micro_usd: None,
                    handoff_artifacts: vec![],
                    updated_at: now,
                },
                now,
            )
            .unwrap();
        let proposer = Principal {
            principal_id: Uuid::new_v4(),
            kind: PrincipalKind::LocalApp,
            label: "Claude Code".into(),
            parent_principal_id: None,
            harness_id: Some("claude-code".into()),
        };
        let owner = Principal {
            principal_id: Uuid::nil(),
            kind: PrincipalKind::Owner,
            label: "Owner".into(),
            parent_principal_id: None,
            harness_id: None,
        };

        let staged = store
            .rehearse_handoff(&proposer, &policy, pack.project_id, "Legacy Draft", "Body content.", now)
            .unwrap();
        let rejected = store
            .rehearse_handoff(&proposer, &policy, pack.project_id, "Denied Legacy", "Denied body.", now)
            .unwrap();
        store.deny_proposal(rejected.proposal_id, &owner, Some("no")).unwrap();

        // Simulate preserved pre-V3 proposals by removing approvalBindingV3 on disk.
        let packs_path = dir.path().join("agent-home").join("packs.json");
        let mut doc: Value = serde_json::from_str(&fs::read_to_string(&packs_path).unwrap()).unwrap();
        for p in doc["proposals"].as_array_mut().unwrap().iter_mut() {
            p.as_object_mut().unwrap().remove("approvalBindingV3");
        }
        fs::write(&packs_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

        let mut store = ProjectContextPackStore::open(dir.path()).unwrap();
        // Upgrading a rejected legacy proposal must fail closed without minting a pending proposal.
        let err_denied = store
            .upgrade_legacy_handoff_proposal(rejected.proposal_id, &policy, now)
            .unwrap_err();
        assert_eq!(err_denied.code(), "proposal_not_pending");

        // First upgrade of pending legacy proposal succeeds, marks old Stale, and deletes legacy staged draft.
        let upgraded = store
            .upgrade_legacy_handoff_proposal(staged.proposal_id, &policy, now)
            .unwrap();
        assert_eq!(upgraded.status, ProposalStatus::Pending);
        assert!(upgraded.approval_binding_v3.is_some());
        assert_ne!(upgraded.proposal_id, staged.proposal_id);
        assert!(
            !store.staged_draft_path(staged.proposal_id).exists(),
            "legacy staged draft must be deleted after upgrade"
        );

        // Replaying upgrade on the same legacy proposal_id must fail with proposal_not_pending and never duplicate.
        let err_replay = store
            .upgrade_legacy_handoff_proposal(staged.proposal_id, &policy, now)
            .unwrap_err();
        assert_eq!(err_replay.code(), "proposal_not_pending");
        let pending_count = store
            .list_proposals()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == ProposalStatus::Pending)
            .count();
        assert_eq!(pending_count, 1, "replay must never mint duplicate pending proposals");
    }
}
