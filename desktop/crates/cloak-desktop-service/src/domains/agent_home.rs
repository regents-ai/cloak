//! Shared service-owned Agent Home durable mutations, presence/posture revalidation,
//! symlink-checked read-only SIWA/handoff inspection, and cross-window serialization.
//!
//! Moving these operations out of `cloak-desktop` guarantees that two open windows
//! cannot race on `policy-epoch.json`, `packs.json`, `jobs/journal.json`, or
//! `siwa/state.json`, that closing the initiating window never cancels a durable write,
//! that `PresenceEvidence` nonces are verified and consumed once inside the service,
//! and that sibling windows receive `ServiceEventKind::AgentHomeUpdated` on commit.

use chrono::{DateTime, Utc};
use cloak_core::agent_home::{
    DurableJob, ExecutionReceiptRecord, JobJournal, JobState, PolicyDimensions, PolicyEpochStore,
    PolicySnapshot, Principal, PrincipalKind, ProjectContextPack, ProjectContextPackStore,
    Proposal, StagedHandoffPreview, VerifiedReceiptEntry, current_runtime_session_id,
};
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, PendingProposalItem, collect_pending_proposals, read_bounded_json,
};
use cloak_core::security_profile::{
    ModelTransferSource, SecurityProfile, check_model_transfer_allowed,
};
use cloak_core::siwa_identity::{
    SiwaAgentRecord, SiwaEndpointConfig, SiwaGrantProposal, SiwaIdentityManager,
};
use cloak_core::storage;
use cloak_core::task_grant::{GrantDecision, ShieldedGrantLedger, ShieldedReservation};
use serde::{Deserialize, de::DeserializeOwned};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::domains::types::{PresenceEvidence, ServiceEvent, ServiceEventKind};
use crate::domains::workspace_agent::{AgentRunState, stop_thread_run_locked};
use crate::service::{
    DesktopService, ServiceInner, broadcast_event, wire_to_profile,
};

pub const AGENT_TURN_OP_ID: &str = "cloak_agent_turn";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacksFileSnapshot {
    pub packs: Vec<ProjectContextPack>,
    pub proposals: Vec<Proposal>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyEpochFileView {
    pub policy_epoch: u64,
    pub last_posture_hash: String,
    pub last_dimensions: Option<PolicyDimensions>,
    #[serde(rename = "updatedAt")]
    pub _updated_at: Option<DateTime<Utc>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SiwaStateSnapshot {
    #[serde(default)]
    grant_proposals: Vec<SiwaGrantProposal>,
}

/// One read of the local Agent Home stores. Each section can report a separate read error.
pub struct AgentHomeSnapshot {
    pub live: AgentHomePosture,
    pub epoch: PolicyEpochFileView,
    pub policy_epoch_error: Option<String>,
    pub context: PacksFileSnapshot,
    pub packs_error: Option<String>,
    pub grant_proposals: Vec<SiwaGrantProposal>,
    pub siwa_error: Option<String>,
    pub shielded_proposals: Vec<ShieldedReservation>,
    pub proposals: Vec<PendingProposalItem>,
    pub jobs: Vec<DurableJob>,
    pub jobs_error: Option<String>,
    pub receipts: Vec<VerifiedReceiptEntry>,
    pub receipts_error: Option<String>,
}

/// Expected session/posture snapshot captured when a verified Agent Home action was approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentHomePosture {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub effective_profile: SecurityProfile,
    pub offline: bool,
    pub apps_paused: bool,
}

/// High-impact Agent Home mutations requiring fresh, verified OS owner presence.
#[derive(Debug, Clone)]
pub enum VerifiedAgentHomeOp {
    ApproveHandoff {
        proposal_id: Uuid,
        expected_proposal_hash: String,
        expected_policy_epoch: u64,
        title: String,
    },
    ApproveSiwaGrant {
        proposal_id: Uuid,
        expected_proposal_hash: String,
        expected_policy_epoch: u64,
        agent_name: String,
    },
    RecoverHandoff {
        proposal_id: Uuid,
        job_short: String,
    },
    ApproveShieldedProposal {
        reservation_id: Uuid,
        expected_plan_sha256: String,
        expected_policy_epoch: u64,
        summary: String,
    },
}

/// Non-approval Agent Home mutations serialized by `DesktopService` while unlocked.
#[derive(Debug, Clone)]
pub enum AgentHomeOp {
    StopAgentTurn { job_id: Uuid, run_generation: u64 },
    RequestJobStop { job_id: Uuid },
    ConfirmJobStop { job_id: Uuid },
    UpgradeLegacyHandoff { proposal_id: Uuid },
    DenyHandoff { proposal_id: Uuid },
    DenySiwaGrant { proposal_id: Uuid },
    ReleaseShieldedProposal { reservation_id: Uuid },
}

/// Rejects symlinks on both `path` and the companion `.<file>.lock` file used by `with_file_lock`.
pub fn reject_store_and_lock_symlink(path: &Path, label: &str) -> Result<(), String> {
    storage::reject_symlink_path(path).map_err(|e| format!("Refused symlink {label}: {e}"))?;
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) {
        let lock_path = parent.join(format!(".{name}.lock"));
        if fs::symlink_metadata(&lock_path)
            .ok()
            .is_some_and(|m| m.file_type().is_symlink())
        {
            return Err(format!("Refused symlink lockfile for {label}."));
        }
    }
    Ok(())
}

/// Strictly side-effect-free read of local SIWA identities (empty when `siwa/state.json` is absent).
pub fn list_readonly_siwa_identities_in(data_dir: &Path, max_bytes: u64) -> Vec<SiwaAgentRecord> {
    let state_path = data_dir.join("siwa").join("state.json");
    if !storage::read_bounded_regular_file_if_present(&state_path, max_bytes, "siwa-state")
        .is_ok_and(|v| v.is_some())
    {
        return Vec::new();
    }
    SiwaIdentityManager::open(data_dir, SiwaEndpointConfig::default())
        .list_identities()
        .unwrap_or_default()
}

fn check_packs_store_safe(data_dir: &Path) -> Result<(), String> {
    let path = data_dir.join("agent-home").join("packs.json");
    reject_store_and_lock_symlink(&path, "packs store")?;
    let _ = read_bounded_json::<PacksFileSnapshot>(&path, DEFAULT_JOURNAL_MAX_BYTES)
        .map_err(|e| format!("packs.json is unreadable or corrupt (left intact): {e}"))?;
    Ok(())
}

fn read_jobs(data_dir: &Path) -> Result<Vec<DurableJob>, String> {
    let path = data_dir.join("jobs").join("journal.json");
    reject_store_and_lock_symlink(&path, "job journal")?;
    read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES)
        .map(Option::unwrap_or_default)
        .map_err(|e| format!("jobs/journal.json is unreadable or corrupt (left intact): {e}"))
}

/// Identifies an Agent job owned by this process. A retry can reuse the same job ID.
pub fn agent_run(job: &DurableJob) -> Option<(&str, u64)> {
    if job.op_id != AGENT_TURN_OP_ID
        || job.owner_session_id.as_deref() != Some(current_runtime_session_id())
    {
        return None;
    }
    let checkpoint = job.checkpoint_json.as_ref()?;
    Some((
        checkpoint["threadId"].as_str()?,
        checkpoint["runGeneration"].as_u64()?,
    ))
}

/// The caller holds agent_home_gate through the dispatch decision.
pub(super) fn save_agent_job(data_dir: &Path, mut job: DurableJob) -> Result<DurableJob, String> {
    if let Some(previous) = read_jobs(data_dir)?.iter().find(|j| j.job_id == job.job_id) {
        job.created_at = previous.created_at;
    }
    JobJournal::open(data_dir)
        .and_then(|mut journal| journal.upsert(job))
        .map_err(|e| e.to_string())
}

// Called during construction, before the service and its shared gate are published.
pub(super) fn reconcile_agent_jobs_on_startup(data_dir: &Path) -> Result<(), String> {
    let session = current_runtime_session_id();
    if read_jobs(data_dir)?.iter().any(|job| {
        matches!(job.state, JobState::Running | JobState::StopRequested)
            && job.owner_session_id.as_deref() != Some(session)
    }) {
        JobJournal::open(data_dir)
            .and_then(|mut journal| journal.reconcile_abandoned_jobs(session, Utc::now()))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_snapshot_file<T: DeserializeOwned + Default>(
    path: &Path,
    label: &str,
) -> Result<T, String> {
    read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES)
        .map(Option::unwrap_or_default)
        .map_err(|e| format!("Could not read {label} safely: {e}"))
}

fn snapshot_section<T: Default>(result: Result<T, String>) -> (T, Option<String>) {
    match result {
        Ok(data) => (data, None),
        Err(error) => (T::default(), Some(error)),
    }
}

fn check_siwa_store_safe(data_dir: &Path) -> Result<(), String> {
    let path = data_dir.join("siwa").join("state.json");
    reject_store_and_lock_symlink(&path, "SIWA store")?;
    storage::reject_symlink_path(&data_dir.join("siwa").join("audit.jsonl"))
        .map_err(|e| format!("Refused symlink SIWA audit log: {e}"))?;
    let _ = read_bounded_json::<serde_json::Value>(&path, DEFAULT_JOURNAL_MAX_BYTES)
        .map_err(|e| format!("siwa/state.json is unreadable or corrupt (left intact): {e}"))?;
    Ok(())
}

pub(crate) fn resolve_live_policy_for_mutation(
    data_dir: &Path,
    live: AgentHomePosture,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, String> {
    let epoch_path = data_dir.join("agent-home").join("policy-epoch.json");
    reject_store_and_lock_symlink(&epoch_path, "policy-epoch store")?;
    let _ = read_bounded_json::<PolicyEpochFileView>(&epoch_path, DEFAULT_JOURNAL_MAX_BYTES)
        .map_err(|e| format!("policy-epoch.json is unreadable or corrupt (left intact): {e}"))?;
    let mut store = PolicyEpochStore::open(data_dir);
    let mut dims = match store.current(now).map_err(|e| e.to_string())? {
        Some(existing)
            if existing.verify_hash()
                && existing.dimensions.security_profile == live.effective_profile
                && existing.dimensions.offline_session_enforced == live.offline
                && existing.dimensions.apps_paused == live.apps_paused =>
        {
            return Ok(existing);
        }
        Some(existing) => existing.dimensions,
        None => PolicyDimensions::default(),
    };
    dims.security_profile = live.effective_profile;
    dims.offline_session_enforced = live.offline;
    dims.apps_paused = live.apps_paused;
    if live.offline || live.effective_profile == SecurityProfile::LocalOnly {
        dims.cover_traffic_enabled = false;
    }
    let allowed = |source| {
        check_model_transfer_allowed(live.effective_profile, live.offline, source, "policy").is_ok()
    };
    dims.allow_https_provisioning = allowed(ModelTransferSource::HttpsProvisioning);
    dims.allow_p2p_download = allowed(ModelTransferSource::P2pDownload);
    dims.allow_p2p_seeding = allowed(ModelTransferSource::P2pSeeding);
    store.observe(dims, now).map_err(|e| e.to_string())
}

fn owner_principal(principal_id: Uuid) -> Principal {
    Principal {
        principal_id,
        kind: PrincipalKind::Owner,
        label: "Owner".into(),
        parent_principal_id: None,
        harness_id: None,
    }
}

pub(crate) fn live_posture_from_meta(meta: &crate::ledger::ServiceMeta) -> AgentHomePosture {
    let offline = meta.offline_session_enforced;
    let effective_profile = if offline {
        SecurityProfile::LocalOnly
    } else {
        wire_to_profile(&meta.security_profile)
    };
    AgentHomePosture {
        policy_epoch: meta.policy_epoch,
        service_generation: meta.service_generation,
        effective_profile,
        offline,
        apps_paused: meta.apps_paused,
    }
}

fn mutation_context(
    g: &ServiceInner,
    locked_message: &str,
) -> Result<(PathBuf, AgentHomePosture), String> {
    if g.meta.locked {
        return Err(locked_message.into());
    }
    if g.os_auth_in_progress {
        return Err("Owner authentication is already in progress.".into());
    }
    let dir = g
        .db_path
        .parent()
        .unwrap_or(&g.workspace_agent.workspace_root);
    Ok((dir.to_path_buf(), live_posture_from_meta(&g.meta)))
}

fn short_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

impl DesktopService {
    /// Runs `f` while holding the shared Agent Home serialization gate so concurrent readers
    /// never observe half-applied multi-file mutations. Never hold this across OS prompts.
    pub fn with_agent_home_gate<T>(&self, f: impl FnOnce(&Path) -> T) -> T {
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        let dir = self.data_dir();
        f(&dir)
    }

    /// Never open a synced journal for inspection. Even a read can quarantine malformed JSON.
    pub fn load_agent_home_disk_snapshot(&self) -> Option<AgentHomeSnapshot> {
        self.with_agent_home_gate(|dir| {
            let live =
                self.with_inner(|g| (!g.meta.locked).then(|| live_posture_from_meta(&g.meta)))?;
            let (epoch, policy_epoch_error) = snapshot_section(
                read_snapshot_file::<PolicyEpochFileView>(
                    &dir.join("agent-home/policy-epoch.json"),
                    "policy-epoch.json",
                )
                .and_then(|epoch| {
                    if epoch.policy_epoch > 0
                        && !epoch.last_dimensions.as_ref().is_some_and(|d| {
                            d.canonical_hash().ok().as_deref()
                                == Some(epoch.last_posture_hash.as_str())
                        })
                    {
                        return Err("The saved policy does not match its recorded hash.".into());
                    }
                    Ok(epoch)
                }),
            );
            // The core collector reopens the policy store. Skip it on invalid input to avoid quarantine.
            let proposals = if policy_epoch_error.is_none() {
                let live_epoch = if epoch.policy_epoch == 0 {
                    live.policy_epoch
                } else {
                    epoch.policy_epoch
                };
                collect_pending_proposals(dir, live.effective_profile, live.offline, live_epoch)
                    .items
            } else {
                Vec::new()
            };
            let (context, packs_error) = snapshot_section(read_snapshot_file(
                &dir.join("agent-home/packs.json"),
                "Project Context Packs",
            ));
            let (siwa, siwa_error) = snapshot_section(read_snapshot_file::<SiwaStateSnapshot>(
                &dir.join("siwa/state.json"),
                "SIWA grants",
            ));
            let shielded_path = dir.join("wallet/shielded-grants.json");
            let shielded_proposals =
                if reject_store_and_lock_symlink(&shielded_path, "shielded-grants").is_ok() {
                    ShieldedGrantLedger::read_only_pending_proposals(&shielded_path)
                } else {
                    Vec::new()
                };
            let (mut jobs, jobs_error) = snapshot_section(read_jobs(dir));
            let (receipts, receipts_error) = snapshot_section(
                storage::reject_symlink_path(&dir.join("job-records"))
                    .map_err(|e| format!("Refused symlink execution receipts directory: {e}"))
                    .and_then(|()| {
                        ExecutionReceiptRecord::list_verified(dir, 12)
                            .map_err(|e| format!("Could not verify execution receipts: {e}"))
                    }),
            );
            // While the worker exits, show the live run's status without editing its journal.
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != live.service_generation {
                return None;
            }
            for job in &mut jobs {
                if job.state == JobState::Running
                    && let Some((id, generation)) = agent_run(job)
                    && let Some(thread) = g.workspace_agent.thread_by_id(id)
                    && thread.active_run_generation == generation
                    && thread.run_state == AgentRunState::Stopping
                {
                    job.state = JobState::StopRequested;
                }
            }
            Some(AgentHomeSnapshot {
                live,
                epoch,
                policy_epoch_error,
                context,
                packs_error,
                grant_proposals: siwa.grant_proposals,
                siwa_error,
                shielded_proposals,
                proposals,
                jobs,
                jobs_error,
                receipts,
                receipts_error,
            })
        })
    }

    /// Reads local SIWA identities strictly read-only while serialized against Agent Home writes.
    pub fn list_readonly_siwa_identities(&self, max_bytes: u64) -> Vec<SiwaAgentRecord> {
        if self.inner.lock().expect("service lock").meta.locked {
            return Vec::new();
        }
        self.with_agent_home_gate(|dir| list_readonly_siwa_identities_in(dir, max_bytes))
    }

    /// Inspects a staged handoff draft strictly read-only under the Agent Home serialization gate.
    pub fn inspect_staged_handoff_readonly(
        &self,
        proposal_id: Uuid,
    ) -> Result<StagedHandoffPreview, String> {
        if self.inner.lock().expect("service lock").meta.locked {
            return Err("Unlock Cloak to inspect staged handoff proposals.".into());
        }
        self.with_agent_home_gate(|data_dir| {
            check_packs_store_safe(data_dir)?;
            let store = ProjectContextPackStore::open(data_dir).map_err(|e| e.to_string())?;
            store
                .inspect_staged_handoff(proposal_id)
                .map_err(|e| e.to_string())
        })
    }

    pub(super) fn finish_agent_job(
        &self,
        job_id: Uuid,
        run_gen: u64,
        state: JobState,
    ) -> Result<(), String> {
        self.with_agent_home_gate(|dir| {
            let mut job = read_jobs(dir)?
                .into_iter()
                .find(|j| j.job_id == job_id)
                .ok_or_else(|| "The Agent job is missing from the journal.".to_owned())?;
            // An immediate retry may already have reused this ID for a later run.
            if agent_run(&job).map(|(_, generation)| generation) != Some(run_gen) {
                return Ok(());
            }
            job.state = state;
            job.updated_at = Utc::now();
            if state == JobState::Stopped {
                job.stop_confirmed_at = Some(job.updated_at);
            } else if state == JobState::StopUnconfirmed {
                job.stop_unconfirmed_reason = Some("Worker exit has not been confirmed.".into());
            }
            JobJournal::open(dir)
                .and_then(|mut journal| journal.upsert(job))
                .map_err(|e| e.to_string())?;
            let generation = self.with_inner(|g| g.meta.service_generation);
            self.emit_agent_home_updated(generation, "Agent job updated.".into());
            Ok(())
        })
    }

    pub(super) fn emit_agent_home_updated(&self, expected_gen: u64, announcement: String) {
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked || g.meta.service_generation != expected_gen {
            return;
        }
        broadcast_event(
            &mut g,
            ServiceEvent {
                // File updates do not advance the ledger cursor.
                seq: 0,
                service_generation: expected_gen,
                kind: ServiceEventKind::AgentHomeUpdated { announcement },
            },
        );
    }

    /// Executes a presence-verified Agent Home mutation, re-checking lock state, posture, and
    /// consuming the one-time `PresenceEvidence` nonce inside the service before touching disk.
    pub fn execute_verified_agent_home_op(
        &self,
        op: VerifiedAgentHomeOp,
        expected: AgentHomePosture,
        presence: &PresenceEvidence,
    ) -> Result<String, String> {
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        if matches!(
            &op,
            VerifiedAgentHomeOp::ApproveHandoff {
                expected_policy_epoch: 0,
                ..
            } | VerifiedAgentHomeOp::ApproveSiwaGrant {
                expected_policy_epoch: 0,
                ..
            } | VerifiedAgentHomeOp::ApproveShieldedProposal {
                expected_policy_epoch: 0,
                ..
            }
        ) {
            return Err(
                "Approval requires a non-zero live PolicyEpoch. Re-stage and review again.".into(),
            );
        }
        let (data_dir, live, owner_id) = {
            let mut g = self.inner.lock().expect("service lock");
            let (dir, live) = mutation_context(&g, "Cloak is locked; action was not executed.")?;
            if live != expected {
                return Err("Session or security posture changed before commit; \
                            action was not executed."
                    .into());
            }
            let ok = presence.is_authorized_for(
                self.owner_principal_id,
                &self.device_id,
                g.meta.service_generation,
                g.presence_lock_epoch,
                g.fixture_mode,
            ) && (presence.simulated || g.pending_presence_nonces.remove(&presence.nonce));
            if !ok {
                let _ = g.ledger.record_audit(
                    "agent_home",
                    0,
                    "agent_home_presence_denied",
                    "Rejected Agent Home action with stale, replayed, or unverified presence.",
                );
                return Err(presence
                    .reason()
                    .unwrap_or("Fresh OS owner presence is required.")
                    .to_owned());
            }
            (dir, live, presence.owner_principal_id())
        };

        let now = Utc::now();
        let owner = owner_principal(owner_id);
        match &op {
            VerifiedAgentHomeOp::ApproveSiwaGrant { .. } => check_siwa_store_safe(&data_dir)?,
            VerifiedAgentHomeOp::ApproveHandoff { .. }
            | VerifiedAgentHomeOp::RecoverHandoff { .. } => {
                check_packs_store_safe(&data_dir)?;
                read_jobs(&data_dir)?;
            }
            VerifiedAgentHomeOp::ApproveShieldedProposal { .. } => {
                let p = data_dir.join("wallet/shielded-grants.json");
                reject_store_and_lock_symlink(&p, "shielded-grants store")?;
            }
        }
        let snap = resolve_live_policy_for_mutation(&data_dir, live, now)?;
        let msg = match op {
            VerifiedAgentHomeOp::ApproveHandoff {
                proposal_id,
                expected_proposal_hash,
                expected_policy_epoch,
                ..
            } => {
                if expected_policy_epoch == 0 || snap.policy_epoch != expected_policy_epoch {
                    return Err(format!(
                        "Security posture changed before commit (expected Epoch \
                         #{expected_policy_epoch}, live Epoch #{}). Re-stage and review again.",
                        snap.policy_epoch
                    ));
                }
                let mut store =
                    ProjectContextPackStore::open(&data_dir).map_err(|e| e.to_string())?;
                let out = store
                    .approve_staged_handoff_proposal(
                        proposal_id,
                        &expected_proposal_hash,
                        &owner,
                        &snap,
                        now,
                    )
                    .map_err(|e| {
                        if e.code() == "approval_binding_v3_required" {
                            "This legacy draft lacks ApprovalBindingV3. Your draft is preserved — \
                             click Re-rehearse (V3) under the current posture before approving."
                                .into()
                        } else {
                            e.to_string()
                        }
                    })?;
                let short_rcpt = short_id(out.receipt.payload.receipt_id);
                format!(
                    "Approved and saved handoff '{}' (receipt {short_rcpt} sealed).",
                    out.artifact.file_name
                )
            }
            VerifiedAgentHomeOp::ApproveSiwaGrant {
                proposal_id,
                expected_proposal_hash,
                expected_policy_epoch,
                agent_name,
            } => {
                if expected_policy_epoch == 0 || snap.policy_epoch != expected_policy_epoch {
                    return Err(format!(
                        "SIWA grant requires matching live PolicyEpoch (expected \
                         #{expected_policy_epoch}, live #{}). Re-propose it to review.",
                        snap.policy_epoch
                    ));
                }
                let mgr = SiwaIdentityManager::open(&data_dir, SiwaEndpointConfig::default());
                let (_, grant) = mgr
                    .approve_grant_proposal(proposal_id, &expected_proposal_hash, snap.policy_epoch)
                    .map_err(|e| e.to_string())?;
                let short_gid = short_id(grant.grant_id);
                format!("Approved SIWA access grant {short_gid} for {agent_name}.")
            }
            VerifiedAgentHomeOp::RecoverHandoff { proposal_id, .. } => {
                let mut store =
                    ProjectContextPackStore::open(&data_dir).map_err(|e| e.to_string())?;
                let out = store
                    .recover_handoff_commit_authorized(proposal_id, &owner, &snap, now)
                    .map_err(|e| e.to_string())?;
                let short_rcpt = short_id(out.receipt.payload.receipt_id);
                format!(
                    "Recovered handoff '{}' and verified Ed25519 receipt {short_rcpt}.",
                    out.artifact.file_name
                )
            }
            VerifiedAgentHomeOp::ApproveShieldedProposal {
                reservation_id,
                expected_plan_sha256,
                expected_policy_epoch,
                summary,
            } => {
                if expected_policy_epoch == 0 || snap.policy_epoch != expected_policy_epoch {
                    return Err(format!(
                        "Security posture changed before approval (expected Epoch \
                         #{expected_policy_epoch}, live Epoch #{}). Refresh and review again.",
                        snap.policy_epoch
                    ));
                }
                if live.offline || live.effective_profile == SecurityProfile::LocalOnly {
                    return Err(
                        "Approving private payment proposals requires Anon only (Tor) or All modes \
                         with Offline Session off."
                            .into(),
                    );
                }
                let ledger_path = data_dir.join("wallet/shielded-grants.json");
                let res = ShieldedGrantLedger::with_locked(ledger_path, |l| {
                    l.approve_pending(reservation_id, &expected_plan_sha256, now)
                })?;
                match res {
                    Ok(receipt) => format!(
                        "Approved private payment reservation {} ({summary}). Open Private Funds to \
                         stage Clear-Sign execution.",
                        short_id(receipt.reservation_id)
                    ),
                    Err(GrantDecision::Denied { code, reason }) => {
                        return Err(format!("Reservation denied ({code}): {reason}"));
                    }
                    Err(GrantDecision::Allowed) => {
                        return Err("Unexpected shielded grant ledger response.".into());
                    }
                }
            }
        };
        self.emit_agent_home_updated(live.service_generation, msg.clone());
        Ok(msg)
    }

    /// Executes a non-approval Agent Home mutation serialized under `agent_home_gate`.
    pub fn execute_agent_home_op(&self, op: AgentHomeOp) -> Result<String, String> {
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        let (data_dir, live) = self.with_inner(|g| {
            mutation_context(g, "Unlock Cloak before modifying Agent Home items.")
        })?;
        let now = Utc::now();
        let msg = match op {
            AgentHomeOp::StopAgentTurn {
                job_id,
                run_generation,
            } => {
                let jobs = read_jobs(&data_dir)?;
                let (thread, generation) = jobs
                    .iter()
                    .find(|job| job.job_id == job_id && job.state == JobState::Running)
                    .and_then(agent_run)
                    .filter(|(_, generation)| *generation == run_generation)
                    .ok_or("This run has changed. Refresh Agent Home.")?;
                let mut g = self.lock_inner();
                if g.meta.locked || g.meta.service_generation != live.service_generation {
                    return Err("Reopen Agent Home before stopping this run.".into());
                }
                stop_thread_run_locked(&mut g, thread, Some(generation))?;
                return g
                    .workspace_agent
                    .thread_by_id(thread)
                    .map(|t| t.run_state.label().to_owned())
                    .ok_or_else(|| "Refresh Agent Home.".into());
            }
            AgentHomeOp::RequestJobStop { job_id } | AgentHomeOp::ConfirmJobStop { job_id } => {
                if read_jobs(&data_dir)?
                    .iter()
                    .any(|j| j.job_id == job_id && j.op_id == AGENT_TURN_OP_ID)
                {
                    return Err("Use Stop on the current Agent run.".into());
                }
                let mut journal = JobJournal::open(&data_dir).map_err(|e| e.to_string())?;
                if matches!(op, AgentHomeOp::RequestJobStop { .. }) {
                    journal
                        .request_stop(job_id, now)
                        .map_err(|e| e.to_string())?;
                    "Requested stop for durable job.".into()
                } else {
                    journal
                        .confirm_stop(job_id, now)
                        .map_err(|e| e.to_string())?;
                    "Confirmed job stopped.".into()
                }
            }
            AgentHomeOp::UpgradeLegacyHandoff { proposal_id } => {
                check_packs_store_safe(&data_dir)?;
                let snap = resolve_live_policy_for_mutation(&data_dir, live, now)?;
                let mut store =
                    ProjectContextPackStore::open(&data_dir).map_err(|e| e.to_string())?;
                let fresh = store
                    .upgrade_legacy_handoff_proposal(proposal_id, &snap, now)
                    .map_err(|e| e.to_string())?;
                let fid = short_id(fresh.proposal_id);
                format!(
                    "Re-rehearsed legacy draft with ApprovalBindingV3 (proposal {fid}). \
                     Review and approve it."
                )
            }
            AgentHomeOp::DenyHandoff { proposal_id } => {
                check_packs_store_safe(&data_dir)?;
                let mut store =
                    ProjectContextPackStore::open(&data_dir).map_err(|e| e.to_string())?;
                let owner = owner_principal(self.owner_principal_id);
                store
                    .deny_proposal(proposal_id, &owner, Some("Declined in Agent Home"))
                    .map_err(|e| e.to_string())?;
                "Declined handoff proposal safely with zero effect.".into()
            }
            AgentHomeOp::DenySiwaGrant { proposal_id } => {
                check_siwa_store_safe(&data_dir)?;
                let mgr = SiwaIdentityManager::open(&data_dir, SiwaEndpointConfig::default());
                mgr.deny_grant_proposal(proposal_id, Some("Declined in Agent Home".into()))
                    .map_err(|e| e.to_string())?;
                "Declined SIWA grant proposal.".into()
            }
            AgentHomeOp::ReleaseShieldedProposal { reservation_id } => {
                let ledger_path = data_dir.join("wallet/shielded-grants.json");
                reject_store_and_lock_symlink(&ledger_path, "shielded-grants store")?;
                let res = ShieldedGrantLedger::with_locked(ledger_path, |l| {
                    l.release_reservation(reservation_id, now)
                })?;
                let receipt = res?;
                format!(
                    "Declined and released private payment proposal {} with zero spend.",
                    short_id(receipt.reservation_id)
                )
            }
        };
        self.emit_agent_home_updated(live.service_generation, msg.clone());
        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::types::{DrainOutcome, LifecycleEvent};

    fn current_posture(svc: &DesktopService) -> AgentHomePosture {
        let s = svc.snapshot().expect("snapshot");
        let effective_profile = if s.offline_session_enforced {
            SecurityProfile::LocalOnly
        } else {
            s.security_profile
        };
        AgentHomePosture {
            policy_epoch: s.policy_epoch,
            service_generation: s.service_generation,
            effective_profile,
            offline: s.offline_session_enforced,
            apps_paused: s.apps_paused,
        }
    }

    #[test]
    fn agent_home_rejects_locked_and_emits_event_on_commit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut journal = JobJournal::open(dir.path()).unwrap();
        let job_id = Uuid::new_v4();
        for (id, owner) in [(job_id, None), (Uuid::new_v4(), Some("previous".into()))] {
            journal
                .upsert(DurableJob {
                    job_id: id,
                    state: JobState::Running,
                    owner_session_id: owner,
                    ..Default::default()
                })
                .unwrap();
        }
        let svc = DesktopService::open_production(dir.path(), None).expect("open");
        let sub = svc.subscribe(16);
        let path = dir.path().join("jobs/journal.json");
        let before = fs::read(&path).unwrap();
        let jobs = svc.load_agent_home_disk_snapshot().unwrap().jobs;
        assert_eq!(jobs[0].state, JobState::Reconciling);
        assert_eq!(jobs[1].state, JobState::Running);
        assert_eq!(fs::read(&path).unwrap(), before);
        svc.execute_agent_home_op(AgentHomeOp::RequestJobStop { job_id })
            .expect("request stop while unlocked");
        let events = match sub.lock().expect("sub").drain_events() {
            DrainOutcome::Events(ev) => ev,
            DrainOutcome::ResyncNeeded { .. } => panic!("unexpected resync"),
        };
        assert!(
            events
                .iter()
                .any(|e| matches!(e.kind, ServiceEventKind::AgentHomeUpdated { .. }))
        );

        svc.handle_lifecycle_event(LifecycleEvent::SessionLock)
            .expect("lock");
        let err = svc
            .execute_agent_home_op(AgentHomeOp::ConfirmJobStop { job_id })
            .expect_err("must reject while locked");
        assert!(err.contains("Unlock"));
        let err_v = svc
            .execute_verified_agent_home_op(
                VerifiedAgentHomeOp::ApproveSiwaGrant {
                    proposal_id: Uuid::new_v4(),
                    expected_proposal_hash: "sha256:00".into(),
                    expected_policy_epoch: 1,
                    agent_name: "Test".into(),
                },
                current_posture(&svc),
                &PresenceEvidence::simulated_verified(0),
            )
            .expect_err("must reject verified op while locked");
        assert!(err_v.contains("locked"));
    }

    #[test]
    fn agent_home_verified_op_rejects_replayed_or_unregistered_presence_and_posture_drift() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = DesktopService::open_production(dir.path(), None).expect("open");
        let mut posture = current_posture(&svc);

        // Production service must reject simulated presence.
        let op = VerifiedAgentHomeOp::ApproveSiwaGrant {
            proposal_id: Uuid::new_v4(),
            expected_proposal_hash: "sha256:00".into(),
            expected_policy_epoch: 1,
            agent_name: "Test".into(),
        };
        let err = svc
            .execute_verified_agent_home_op(
                op.clone(),
                posture,
                &PresenceEvidence::simulated_verified(posture.service_generation),
            )
            .expect_err("production must reject simulated presence");
        assert!(err.to_ascii_lowercase().contains("presence"));

        // Register a real single-use nonce and confirm it is rejected on stale posture, then
        // consumed on the first authorized call so replay fails with presence error.
        let nonce = "nonce-once-1".to_owned();
        let lock_epoch = {
            let mut g = svc.inner.lock().expect("lock");
            g.pending_presence_nonces.insert(nonce.clone());
            g.presence_lock_epoch
        };
        let ev = PresenceEvidence {
            verified: true,
            simulated: false,
            owner_principal_id: svc.owner_principal_id,
            device_id: svc.device_id.clone(),
            auth_generation: posture.service_generation,
            lock_epoch,
            nonce,
            reason: None,
        };
        posture.apps_paused = !posture.apps_paused;
        let drift_err = svc
            .execute_verified_agent_home_op(op.clone(), posture, &ev)
            .expect_err("must reject posture drift");
        assert!(drift_err.contains("posture changed"));

        let live = current_posture(&svc);
        // First attempt consumes nonce and reaches SIWA lookup (proposal missing).
        let first_err = svc
            .execute_verified_agent_home_op(op.clone(), live, &ev)
            .expect_err("missing proposal");
        assert!(!first_err.to_ascii_lowercase().contains("presence"));
        // Replay with identical evidence must be blocked before touching SIWA.
        let replay_err = svc
            .execute_verified_agent_home_op(op, live, &ev)
            .expect_err("replayed nonce must fail");
        assert!(replay_err.to_ascii_lowercase().contains("presence"));
    }

    #[test]
    fn agent_home_gate_serializes_concurrent_windows() {
        use std::sync::{
            Arc, Barrier,
            atomic::{AtomicUsize, Ordering},
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = DesktopService::open_production(dir.path(), None).expect("open");
        let jobs = dir.path().join("jobs");
        assert!(svc.load_agent_home_disk_snapshot().unwrap().jobs.is_empty());
        assert!(!jobs.exists());
        fs::create_dir(&jobs).unwrap();
        fs::write(jobs.join("journal.json"), b"invalid").unwrap();
        assert!(
            svc.load_agent_home_disk_snapshot()
                .unwrap()
                .jobs_error
                .is_some()
        );
        assert_eq!(fs::read_dir(&jobs).unwrap().count(), 1);
        let barrier = Arc::new(Barrier::new(2));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let s = svc.clone();
            let b = Arc::clone(&barrier);
            let cur = Arc::clone(&in_flight);
            let peak = Arc::clone(&max_seen);
            handles.push(std::thread::spawn(move || {
                b.wait();
                for _ in 0..25 {
                    s.with_agent_home_gate(|_| {
                        let now = cur.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        std::thread::yield_now();
                        cur.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            }));
        }
        for h in handles {
            h.join().expect("join");
        }
        assert_eq!(max_seen.load(Ordering::SeqCst), 1);
    }
}
