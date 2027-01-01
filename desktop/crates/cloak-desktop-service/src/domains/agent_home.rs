//! Shared service-owned Agent Home durable mutations, presence/posture revalidation,
//! symlink-checked read-only SIWA/handoff inspection, and cross-window serialization.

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
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::domains::types::{PresenceEvidence, ServiceEvent, ServiceEventKind};
use crate::domains::workspace_agent::{AgentRunState, stop_thread_run_locked};
use crate::service::{DesktopService, ServiceInner, broadcast_event, wire_to_profile};

pub const ASSIGNMENT_OP_ID: &str = super::nanocode::ASSIGNMENT;
pub const CONSULT_OP_ID: &str = super::nanocode::CONSULT;
pub const AGENT_TURN_OP_ID: &str = "cloak_agent_turn";
pub const PEER_MESSAGE_OP_ID: &str = "peer.message";
#[cfg(feature = "pack-peer-bridge")]
pub use super::nanocode::delegation::peer_message_summary;

/// Owner-facing outcomes use known codes only, never model output or raw tool errors.
pub fn task_outcome(job: &DurableJob) -> Option<&'static str> {
    if !matches!(
        job.op_id.as_str(),
        ASSIGNMENT_OP_ID | CONSULT_OP_ID | AGENT_TURN_OP_ID
    ) {
        return None;
    }
    match job.state {
        JobState::Reconciling => {
            return Some("I couldn’t confirm the result. Check Live Activity before retrying.");
        }
        JobState::StopUnconfirmed => return Some("I couldn’t confirm the stop."),
        JobState::Failed | JobState::PartialCompleted => {}
        _ => return None,
    }
    let code = job
        .checkpoint_json
        .as_ref()
        .and_then(|v| v["outcome"].as_str())
        .unwrap_or_default();
    Some(match code {
        "model_refused" => "Model declined",
        "incomplete_result" => "Answer cut short",
        "empty_result" => "No answer returned",
        "invalid_tool_call" | "integration_failed" => "Action didn’t complete",
        "integration_unavailable" => "Check MCP Hub",
        "tool_scope" => "Action outside task permissions",
        "limit_exceeded" => "Task limit reached",
        "budget_limit_exceeded"
        | "permission_budget_exhausted"
        | "task_margin_budget_exhausted" => "Spending limit reached",
        "app_dispatch_revoked" | "permission_denied" | "permission_forbidden" => "Access denied",
        "connected_apps_paused" | "app_paused" => "Connection paused",
        "boundless_payment_pending" => "Payment pending · Check activity",
        _ if job.state == JobState::PartialCompleted => "Only part of the task finished.",
        _ => "The task didn’t finish.",
    })
}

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

pub struct AgentHomeSnapshot {
    pub peers: super::peer_bridge::PeerBridgeSummary,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentHomePosture {
    pub policy_epoch: u64,
    pub service_generation: u64,
    pub effective_profile: SecurityProfile,
    pub offline: bool,
    pub apps_paused: bool,
}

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
    ApprovePeerHandoff {
        proposal_id: Uuid,
        expected_payload_sha256: String,
        expected_policy_epoch: u64,
        route: String,
    },
    ApprovePeerSpawn {
        proposal_id: Uuid,
        expected_payload_sha256: String,
        expected_policy_epoch: u64,
        title: String,
    },
    GrantPeerCliLink {
        project_root: PathBuf,
        expected_policy_epoch: u64,
        project_name: String,
    },
    ApplyPeerWorkerPatch {
        worker_id: Uuid,
        title: String,
        expected_sha256: String,
    },
}

impl VerifiedAgentHomeOp {
    fn expected_epoch(&self) -> Option<u64> {
        match *self {
            Self::ApproveHandoff {
                expected_policy_epoch: e,
                ..
            }
            | Self::ApproveSiwaGrant {
                expected_policy_epoch: e,
                ..
            }
            | Self::ApproveShieldedProposal {
                expected_policy_epoch: e,
                ..
            }
            | Self::ApprovePeerHandoff {
                expected_policy_epoch: e,
                ..
            }
            | Self::ApprovePeerSpawn {
                expected_policy_epoch: e,
                ..
            }
            | Self::GrantPeerCliLink {
                expected_policy_epoch: e,
                ..
            } => Some(e),
            Self::RecoverHandoff { .. } | Self::ApplyPeerWorkerPatch { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum AgentHomeOp {
    StopAgentTurn {
        job_id: Uuid,
        run_generation: u64,
    },
    RequestJobStop {
        job_id: Uuid,
    },
    ConfirmJobStop {
        job_id: Uuid,
    },
    UpgradeLegacyHandoff {
        proposal_id: Uuid,
    },
    DenyHandoff {
        proposal_id: Uuid,
    },
    DenySiwaGrant {
        proposal_id: Uuid,
    },
    ReleaseShieldedProposal {
        reservation_id: Uuid,
    },
    SetPeerProjectEnabled {
        project_root: PathBuf,
        enabled: bool,
    },
    RejectPeerHandoff {
        proposal_id: Uuid,
    },
    RefreshPeerCliUsage,
    RejectPeerSpawn {
        proposal_id: Uuid,
    },
    RevokePeerCliLink {
        project_root: PathBuf,
        link_id: Uuid,
    },
    StopPeerWorker {
        worker_id: Uuid,
    },
    StopAllPeerWorkers,
    DiscardPeerWorkerWorktree {
        worker_id: Uuid,
    },
}

fn s_err<T, E: Display>(r: Result<T, E>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

fn open_siwa(dir: &Path) -> SiwaIdentityManager {
    SiwaIdentityManager::open(dir, SiwaEndpointConfig::default())
}

fn open_packs(dir: &Path) -> Result<ProjectContextPackStore, String> {
    s_err(ProjectContextPackStore::open(dir))
}

fn checked_shielded_path(dir: &Path) -> Result<PathBuf, String> {
    let p = dir.join("wallet/shielded-grants.json");
    reject_store_and_lock_symlink(&p, "shielded-grants store")?;
    Ok(p)
}

fn with_journal<T, E: Display>(
    dir: &Path,
    f: impl FnOnce(&mut JobJournal) -> Result<T, E>,
) -> Result<T, String> {
    let mut j = s_err(JobJournal::open(dir))?;
    s_err(f(&mut j))
}

pub fn reject_store_and_lock_symlink(path: &Path, label: &str) -> Result<(), String> {
    storage::reject_symlink_path(path).map_err(|e| format!("Refused symlink {label}: {e}"))?;
    if let (Some(p), Some(n)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        && fs::symlink_metadata(p.join(format!(".{n}.lock")))
            .ok()
            .is_some_and(|m| m.file_type().is_symlink())
    {
        return Err(format!("Refused symlink lockfile for {label}."));
    }
    Ok(())
}

pub fn list_readonly_siwa_identities_in(dir: &Path, max_bytes: u64) -> Vec<SiwaAgentRecord> {
    if !storage::read_bounded_regular_file_if_present(
        &dir.join("siwa/state.json"),
        max_bytes,
        "siwa-state",
    )
    .is_ok_and(|v| v.is_some())
    {
        return Vec::new();
    }
    open_siwa(dir).list_identities().unwrap_or_default()
}

fn read_checked_store<T: DeserializeOwned + Default>(
    path: &Path,
    lock_lbl: &str,
    file_lbl: &str,
) -> Result<T, String> {
    reject_store_and_lock_symlink(path, lock_lbl)?;
    read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES)
        .map(Option::unwrap_or_default)
        .map_err(|e| format!("{file_lbl} is unreadable or corrupt (left intact): {e}"))
}

fn check_packs_safe(dir: &Path) -> Result<(), String> {
    read_checked_store::<PacksFileSnapshot>(
        &dir.join("agent-home/packs.json"),
        "packs store",
        "packs.json",
    )
    .map(|_| ())
}

fn read_jobs(dir: &Path) -> Result<Vec<DurableJob>, String> {
    read_checked_store(
        &dir.join("jobs/journal.json"),
        "job journal",
        "jobs/journal.json",
    )
}

fn check_siwa_safe(dir: &Path) -> Result<(), String> {
    storage::reject_symlink_path(&dir.join("siwa/audit.jsonl"))
        .map_err(|e| format!("Refused symlink SIWA audit log: {e}"))?;
    read_checked_store::<serde_json::Value>(
        &dir.join("siwa/state.json"),
        "SIWA store",
        "siwa/state.json",
    )
    .map(|_| ())
}

const ASSIGNMENT_PREFIX: &str = "assignment/";

pub fn connected_task_thread(id: Uuid) -> String {
    format!("{ASSIGNMENT_PREFIX}{id}")
}

pub fn connected_task_id(thread_id: &str) -> Option<Uuid> {
    thread_id.strip_prefix(ASSIGNMENT_PREFIX)?.parse().ok()
}

pub fn agent_run(job: &DurableJob) -> Option<(&str, u64)> {
    if !matches!(job.op_id.as_str(), AGENT_TURN_OP_ID | ASSIGNMENT_OP_ID)
        || job.owner_session_id.as_deref() != Some(current_runtime_session_id())
    {
        return None;
    }
    let cp = job.checkpoint_json.as_ref()?;
    let thread = cp["threadId"].as_str()?;
    if job.op_id == ASSIGNMENT_OP_ID && connected_task_id(thread) != Some(job.job_id) {
        return None;
    }
    Some((thread, cp["runGeneration"].as_u64()?))
}

/// Both Agent Home and the requesting app see the same live state. Only the
/// journal owns the final outcome, even if Stop has already been requested.
pub(super) fn connected_task_state(
    job: &DurableJob,
    g: &ServiceInner,
    snap: &cloak_core::skycloak::PacingSnapshot,
) -> (JobState, Option<cloak_core::ContextPermissionScope>) {
    if matches!(
        snap.state,
        cloak_core::skycloak::PacingState::Stopped { .. }
    ) {
        return (JobState::StopRequested, None);
    }
    let approval = g.door_gateway.get().and_then(|rt| {
        rt.context_backend.task_prompt_scope(
            job.job_id,
            job.principal_id,
            g.meta.service_generation,
        )
    });
    match approval {
        Some(_) => (JobState::AwaitingApproval, approval),
        None => (job.state, None),
    }
}

pub(super) fn save_agent_job(dir: &Path, mut job: DurableJob) -> Result<DurableJob, String> {
    if let Some(prev) = read_jobs(dir)?.iter().find(|j| j.job_id == job.job_id) {
        job.created_at = prev.created_at;
    }
    with_journal(dir, |j| j.upsert(job))
}

pub(super) fn reconcile_agent_jobs_on_startup(dir: &Path) -> Result<(), String> {
    let sess = current_runtime_session_id();
    let stale = read_jobs(dir)?.iter().any(|j| {
        matches!(j.state, JobState::Running | JobState::StopRequested)
            && j.owner_session_id.as_deref() != Some(sess)
    });
    if stale {
        with_journal(dir, |j| j.reconcile_abandoned_jobs(sess, Utc::now()))?;
    }
    Ok(())
}

fn read_snap<T: DeserializeOwned + Default>(path: &Path, label: &str) -> Result<T, String> {
    read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES)
        .map(Option::unwrap_or_default)
        .map_err(|e| format!("Could not read {label} safely: {e}"))
}

fn verify_policy_epoch_file(e: PolicyEpochFileView) -> Result<PolicyEpochFileView, String> {
    let bad = e.policy_epoch > 0
        && !e
            .last_dimensions
            .as_ref()
            .is_some_and(|d| d.canonical_hash().ok().as_deref() == Some(&e.last_posture_hash));
    if bad {
        return Err("The saved policy does not match its recorded hash.".into());
    }
    Ok(e)
}

fn split_res<T: Default>(res: Result<T, String>) -> (T, Option<String>) {
    match res {
        Ok(d) => (d, None),
        Err(e) => (T::default(), Some(e)),
    }
}

pub(crate) fn resolve_live_policy_for_mutation(
    dir: &Path,
    live: AgentHomePosture,
    now: DateTime<Utc>,
) -> Result<PolicySnapshot, String> {
    let _: PolicyEpochFileView = read_checked_store(
        &dir.join("agent-home/policy-epoch.json"),
        "policy-epoch store",
        "policy-epoch.json",
    )?;
    let mut store = PolicyEpochStore::open(dir);
    let mut dims = match s_err(store.current(now))? {
        Some(ex)
            if ex.verify_hash()
                && ex.dimensions.security_profile == live.effective_profile
                && ex.dimensions.offline_session_enforced == live.offline
                && ex.dimensions.apps_paused == live.apps_paused =>
        {
            return Ok(ex);
        }
        Some(ex) => ex.dimensions,
        None => PolicyDimensions::default(),
    };
    (
        dims.security_profile,
        dims.offline_session_enforced,
        dims.apps_paused,
    ) = (live.effective_profile, live.offline, live.apps_paused);
    if live.offline || live.effective_profile == SecurityProfile::LocalOnly {
        dims.cover_traffic_enabled = false;
    }
    let ok = |src| {
        check_model_transfer_allowed(live.effective_profile, live.offline, src, "policy").is_ok()
    };
    dims.allow_https_provisioning = ok(ModelTransferSource::HttpsProvisioning);
    dims.allow_p2p_download = ok(ModelTransferSource::P2pDownload);
    dims.allow_p2p_seeding = ok(ModelTransferSource::P2pSeeding);
    s_err(store.observe(dims, now))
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
    locked_msg: &str,
) -> Result<(PathBuf, AgentHomePosture), String> {
    if g.meta.locked {
        return Err(locked_msg.into());
    }
    if g.os_auth_in_progress {
        return Err("Owner authentication is already in progress.".into());
    }
    let dir = g
        .db_path
        .parent()
        .unwrap_or(&g.workspace_agent.workspace_root)
        .to_path_buf();
    Ok((dir, live_posture_from_meta(&g.meta)))
}

fn short_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

#[derive(Clone, Debug)]
pub struct PeerPatch {
    pub worker_id: Uuid,
    pub title: String,
    pub diff: String,
    pub sha256: String,
}

impl DesktopService {
    pub fn review_peer_patch(&self, worker_id: Uuid) -> Result<PeerPatch, String> {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let (dir, live) =
                self.with_inner(|g| mutation_context(g, "Unlock Cloak to review changes."))?;
            let roots = self.approved_peer_roots(&dir, live)?;
            let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
            let (diff, sha256, title) = workers.review_worker_worktree(worker_id, &roots)?;
            if self.approved_peer_roots(&dir, live)? != roots {
                return Err("Project access changed.".into());
            }
            Ok(PeerPatch {
                worker_id,
                title,
                diff,
                sha256,
            })
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = worker_id;
            Err("Peer Bridge is unavailable.".into())
        }
    }

    pub fn with_agent_home_gate<T>(&self, f: impl FnOnce(&Path) -> T) -> T {
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        f(&self.data_dir())
    }

    pub fn load_agent_home_disk_snapshot(&self) -> Option<AgentHomeSnapshot> {
        self.with_agent_home_gate(|dir| {
            let (live, known_projects) = self.with_inner(|g| {
                (!g.meta.locked).then(|| {
                    (
                        live_posture_from_meta(&g.meta),
                        super::peer_bridge::project_roots(g),
                    )
                })
            })?;
            let (epoch, policy_epoch_error) = split_res(
                read_snap::<PolicyEpochFileView>(
                    &dir.join("agent-home/policy-epoch.json"),
                    "policy-epoch.json",
                )
                .and_then(verify_policy_epoch_file),
            );
            let proposals = if policy_epoch_error.is_none() {
                let ep = if epoch.policy_epoch == 0 {
                    live.policy_epoch
                } else {
                    epoch.policy_epoch
                };
                collect_pending_proposals(dir, live.effective_profile, live.offline, ep).items
            } else {
                Vec::new()
            };
            let (context, packs_error) = split_res(read_snap(
                &dir.join("agent-home/packs.json"),
                "Project Context Packs",
            ));
            let (siwa, siwa_error) = split_res(read_snap::<SiwaStateSnapshot>(
                &dir.join("siwa/state.json"),
                "SIWA grants",
            ));
            let shielded_proposals = checked_shielded_path(dir)
                .map(|p| ShieldedGrantLedger::read_only_pending_proposals(&p))
                .unwrap_or_default();
            let peers = {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                    super::peer_bridge::handoff_summary(
                        dir,
                        live.policy_epoch,
                        &known_projects,
                        policy_epoch_error.as_deref(),
                        &workers,
                    )
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    super::peer_bridge::handoff_summary(
                        dir,
                        live.policy_epoch,
                        &known_projects,
                        policy_epoch_error.as_deref(),
                    )
                }
            };
            let (mut jobs, jobs_error) = split_res(read_jobs(dir));
            // The peer panel owns review and stop for CLI workers, including recovered copies.
            #[cfg(feature = "pack-peer-bridge")]
            jobs.retain(|job| job.op_id != cloak_pack_peer_bridge::workers::PEER_WORKER_OP_ID);
            let (receipts, receipts_error) = split_res(
                storage::reject_symlink_path(&dir.join("job-records"))
                    .map_err(|e| format!("Refused symlink execution receipts directory: {e}"))
                    .and_then(|()| {
                        ExecutionReceiptRecord::list_verified(dir, 12)
                            .map_err(|e| format!("Could not verify execution receipts: {e}"))
                    }),
            );
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != live.service_generation {
                return None;
            }
            for job in &mut jobs {
                if job.state != JobState::Running {
                    continue;
                }
                let Some((id, generation)) = agent_run(job) else {
                    continue;
                };
                if job.op_id == ASSIGNMENT_OP_ID {
                    if let Some(gate) = g.skycloak.pacing_gates.get(id)
                        && gate.run_gen() == generation
                    {
                        job.state = connected_task_state(job, &g, &gate.snapshot()).0;
                    }
                } else if g.workspace_agent.thread_by_id(id).is_some_and(|t| {
                    t.active_run_generation == generation && t.run_state == AgentRunState::Stopping
                }) {
                    job.state = JobState::StopRequested;
                }
            }
            Some(AgentHomeSnapshot {
                peers,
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

    /// Zero-disk-I/O read of live governed CLI subagents for top-bar Crown badge and popover.
    pub fn live_peer_cli_workers(&self) -> (usize, Vec<super::peer_bridge::PeerCliWorkerSummary>) {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let maybe_mgr = self
                .with_inner(|g| (!g.meta.locked).then(|| std::sync::Arc::clone(&g.peer_workers)));
            let Some(mgr) = maybe_mgr else {
                return (0, Vec::new());
            };
            super::peer_bridge::summarize_live_workers(&mgr)
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            (0, Vec::new())
        }
    }

    /// Non-blocking stop for one CLI subagent from the top-bar Crown popover.
    pub fn stop_peer_cli_worker_async(&self, worker_id: Uuid) {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let (locked, svc_gen, mgr) = self.with_inner(|g| {
                (
                    g.meta.locked,
                    g.meta.service_generation,
                    std::sync::Arc::clone(&g.peer_workers),
                )
            });
            if locked {
                return;
            }
            let svc = self.clone();
            std::thread::spawn(move || {
                if let Ok(snap) = mgr.stop_worker(worker_id, "Stopped from Agents menu.") {
                    svc.emit_agent_home_updated(
                        svc_gen,
                        format!("Stopped Gemini subagent ({}).", snap.model),
                    );
                }
            });
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = worker_id;
        }
    }

    /// Non-blocking stop for all active CLI subagents from the top-bar Crown popover.
    pub fn stop_all_peer_cli_workers_async(&self) {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let (locked, svc_gen, mgr) = self.with_inner(|g| {
                (
                    g.meta.locked,
                    g.meta.service_generation,
                    std::sync::Arc::clone(&g.peer_workers),
                )
            });
            if locked {
                return;
            }
            let svc = self.clone();
            std::thread::spawn(move || {
                let count = mgr.stop_all("Stopped all CLI subagents from Agents menu.");
                if count > 0 {
                    svc.emit_agent_home_updated(
                        svc_gen,
                        format!("Stopped {count} active Gemini CLI subagent(s)."),
                    );
                }
            });
        }
    }

    pub fn list_readonly_siwa_identities(&self, max_bytes: u64) -> Vec<SiwaAgentRecord> {
        if self.lock_inner().meta.locked {
            return Vec::new();
        }
        self.with_agent_home_gate(|dir| list_readonly_siwa_identities_in(dir, max_bytes))
    }

    pub fn inspect_staged_handoff_readonly(
        &self,
        proposal_id: Uuid,
    ) -> Result<StagedHandoffPreview, String> {
        if self.lock_inner().meta.locked {
            return Err("Unlock Cloak to inspect staged handoff proposals.".into());
        }
        self.with_agent_home_gate(|d| {
            check_packs_safe(d)?;
            s_err(open_packs(d)?.inspect_staged_handoff(proposal_id))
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
                .ok_or("The Agent job is missing from the journal.")?;
            if agent_run(&job).map(|(_, g)| g) != Some(run_gen) {
                return Ok(());
            }
            (job.state, job.updated_at) = (state, Utc::now());
            if state == JobState::Stopped {
                job.stop_confirmed_at = Some(job.updated_at);
            } else if state == JobState::StopUnconfirmed {
                job.stop_unconfirmed_reason = Some("Worker exit has not been confirmed.".into());
            }
            with_journal(dir, |j| j.upsert(job))?;
            let svc_gen = self.with_inner(|g| g.meta.service_generation);
            self.emit_agent_home_updated(svc_gen, "Agent job updated.".into());
            Ok(())
        })
    }

    pub(super) fn emit_agent_home_updated(&self, expected_gen: u64, announcement: String) {
        let mut g = self.lock_inner();
        if g.meta.locked || g.meta.service_generation != expected_gen {
            return;
        }
        broadcast_event(
            &mut g,
            ServiceEvent {
                seq: 0,
                service_generation: expected_gen,
                kind: ServiceEventKind::AgentHomeUpdated { announcement },
            },
        );
    }

    #[cfg(feature = "pack-peer-bridge")]
    fn approved_peer_roots(
        &self,
        dir: &Path,
        live: AgentHomePosture,
    ) -> Result<Vec<PathBuf>, String> {
        read_checked_store::<PolicyEpochFileView>(
            &dir.join("agent-home/policy-epoch.json"),
            "policy-epoch store",
            "policy-epoch.json",
        )
        .and_then(verify_policy_epoch_file)?;
        let folders = self.with_inner(|g| {
            if live.policy_epoch == 0 || live != live_posture_from_meta(&g.meta) || g.meta.locked {
                return Err("Security settings changed. Refresh Agent Home.".to_owned());
            }
            Ok(super::peer_bridge::project_roots(g))
        })?;
        Ok(folders
            .into_iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect())
    }

    pub fn execute_verified_agent_home_op(
        &self,
        op: VerifiedAgentHomeOp,
        expected: AgentHomePosture,
        presence: &PresenceEvidence,
    ) -> Result<String, String> {
        use VerifiedAgentHomeOp as V;
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        if op.expected_epoch() == Some(0) {
            return Err(
                "Approval requires a non-zero live PolicyEpoch. Re-stage and review again.".into(),
            );
        }
        let (dir, live, owner_id) = {
            let mut g = self.lock_inner();
            let (dir, live) = mutation_context(&g, "Cloak is locked; action was not executed.")?;
            if live != expected {
                return Err(
                    "Session or security posture changed before commit; action was not executed."
                        .into(),
                );
            }
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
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
        let (now, owner) = (Utc::now(), owner_principal(owner_id));
        match &op {
            V::ApproveSiwaGrant { .. } => check_siwa_safe(&dir)?,
            V::ApproveHandoff { .. } | V::RecoverHandoff { .. } => {
                check_packs_safe(&dir)?;
                read_jobs(&dir)?;
            }
            V::ApproveShieldedProposal { .. } => {
                checked_shielded_path(&dir)?;
            }
            V::ApprovePeerHandoff { .. }
            | V::ApprovePeerSpawn { .. }
            | V::GrantPeerCliLink { .. }
            | V::ApplyPeerWorkerPatch { .. } => {}
        }
        let msg = if let V::ApprovePeerHandoff {
            proposal_id,
            expected_payload_sha256,
            expected_policy_epoch,
            route,
        } = op
        {
            if live.policy_epoch != expected_policy_epoch {
                return Err(format!(
                    "Security posture changed before commit (expected Epoch \
                     #{expected_policy_epoch}, live Epoch #{}). Re-stage and review again.",
                    live.policy_epoch
                ));
            }
            #[cfg(feature = "pack-peer-bridge")]
            {
                use super::nanocode::delegation;
                let updated = cloak_pack_peer_bridge::PeerBridge::open(&dir).approve_proposal(
                    proposal_id,
                    &expected_payload_sha256,
                    live.policy_epoch,
                    &self.approved_peer_roots(&dir, live)?,
                    |delegated| {
                        delegation::authorize(self, &dir, proposal_id, delegated)?;
                        drop(_gate);
                        Ok(())
                    },
                )?;
                if updated.delegated {
                    delegation::resolved(
                        self,
                        &dir,
                        proposal_id,
                        JobState::Running,
                        updated.channel_seq,
                    );
                }
                format!(
                    "Approved peer handoff ({route}) · {}.",
                    updated
                        .resolution_note
                        .unwrap_or_else(|| "Recorded in local Peer Bus".into())
                )
            }
            #[cfg(not(feature = "pack-peer-bridge"))]
            {
                let _ = (proposal_id, expected_payload_sha256, route);
                return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
            }
        } else if let V::ApprovePeerSpawn {
            proposal_id,
            expected_payload_sha256,
            expected_policy_epoch,
            title,
        } = op
        {
            if live.policy_epoch != expected_policy_epoch {
                return Err(format!(
                    "Security posture changed before commit (expected Epoch \
                     #{expected_policy_epoch}, live Epoch #{}). Request a fresh CLI subagent.",
                    live.policy_epoch
                ));
            }
            #[cfg(feature = "pack-peer-bridge")]
            {
                let online =
                    !live.offline && live.effective_profile == SecurityProfile::PrivateCloud;
                let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                use super::nanocode::delegation;
                let cb = delegation::worker_update(self, &dir, proposal_id);
                let (_, snap) = cloak_pack_peer_bridge::PeerBridge::open(&dir)
                    .approve_spawn_proposal(
                        proposal_id,
                        &expected_payload_sha256,
                        live.policy_epoch,
                        &self.approved_peer_roots(&dir, live)?,
                        online,
                        &workers,
                        |delegated| {
                            delegation::authorize(self, &dir, proposal_id, delegated)?;
                            drop(_gate);
                            Ok(())
                        },
                        cb,
                    )?;
                format!("Started Gemini subagent '{}' ({}).", title, snap.model)
            }
            #[cfg(not(feature = "pack-peer-bridge"))]
            {
                let _ = (proposal_id, expected_payload_sha256, title);
                return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
            }
        } else if let V::GrantPeerCliLink {
            project_root,
            expected_policy_epoch,
            project_name,
        } = op
        {
            if live.policy_epoch != expected_policy_epoch {
                return Err(format!(
                    "Security posture changed before commit (expected Epoch \
                     #{expected_policy_epoch}, live Epoch #{}). Refresh Agent Home.",
                    live.policy_epoch
                ));
            }
            if live.offline || live.effective_profile != SecurityProfile::PrivateCloud {
                return Err(
                    "Allowing Gemini CLI subagents requires Normal Web (cloud) with Offline Session off."
                        .into(),
                );
            }
            #[cfg(feature = "pack-peer-bridge")]
            {
                let approved = self.approved_peer_roots(&dir, live)?;
                let canon = std::fs::canonicalize(&project_root).unwrap_or(project_root.clone());
                if !approved.contains(&canon) {
                    return Err("Refresh Agent Home and choose an approved project folder.".into());
                }
                let bridge = cloak_pack_peer_bridge::PeerBridge::open(&dir);
                if !bridge.is_project_enabled(&canon)? {
                    return Err("Enable Peer Bridge for this project first.".into());
                }
                let _ = bridge.store().grant_peer_link(
                    &canon,
                    cloak_pack_peer_bridge::cli_usage::CLI_AGY_LINK_TARGET,
                    240,
                    live.policy_epoch,
                    now,
                )?;
                format!(
                    "Allowed sandboxed Gemini CLI subagents for '{project_name}' for 4 hours (pinned to Epoch #{}).",
                    live.policy_epoch
                )
            }
            #[cfg(not(feature = "pack-peer-bridge"))]
            {
                let _ = (project_root, project_name);
                return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
            }
        } else if let V::ApplyPeerWorkerPatch {
            worker_id,
            title,
            expected_sha256,
        } = op
        {
            #[cfg(feature = "pack-peer-bridge")]
            {
                let approved = self.approved_peer_roots(&dir, live)?;
                let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                drop(_gate);
                let changed =
                    workers.apply_worker_worktree(worker_id, &approved, &expected_sha256)?;
                format!("Applied isolated patch from '{title}' ({changed} file(s) updated).")
            }
            #[cfg(not(feature = "pack-peer-bridge"))]
            {
                let _ = (worker_id, title, expected_sha256);
                return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
            }
        } else {
            let snap = resolve_live_policy_for_mutation(&dir, live, now)?;
            if let Some(exp) = op.expected_epoch()
                && snap.policy_epoch != exp
            {
                return Err(format!(
                    "Security posture changed before commit (expected Epoch #{exp}, live Epoch #{}). Re-stage and review again.",
                    snap.policy_epoch
                ));
            }
            match op {
                V::ApproveHandoff {
                    proposal_id,
                    expected_proposal_hash,
                    ..
                } => {
                    let out = open_packs(&dir)?
                        .approve_staged_handoff_proposal(
                            proposal_id,
                            &expected_proposal_hash,
                            &owner,
                            &snap,
                            now,
                        )
                        .map_err(|e| {
                            if e.code() == "approval_binding_v3_required" {
                                concat!(
                                    "This legacy draft lacks ApprovalBindingV3. Your draft is preserved — ",
                                    "click Re-rehearse (V3) under the current posture before approving."
                                )
                                .into()
                            } else {
                                e.to_string()
                            }
                        })?;
                    format!(
                        "Approved and saved handoff '{}' (receipt {} sealed).",
                        out.artifact.file_name,
                        short_id(out.receipt.payload.receipt_id)
                    )
                }
                V::ApproveSiwaGrant {
                    proposal_id,
                    expected_proposal_hash,
                    agent_name,
                    ..
                } => {
                    let (_, g) = s_err(open_siwa(&dir).approve_grant_proposal(
                        proposal_id,
                        &expected_proposal_hash,
                        snap.policy_epoch,
                    ))?;
                    format!(
                        "Approved SIWA access grant {} for {agent_name}.",
                        short_id(g.grant_id)
                    )
                }
                V::RecoverHandoff { proposal_id, .. } => {
                    let out = s_err(open_packs(&dir)?.recover_handoff_commit_authorized(
                        proposal_id,
                        &owner,
                        &snap,
                        now,
                    ))?;
                    format!(
                        "Recovered handoff '{}' and verified Ed25519 receipt {}.",
                        out.artifact.file_name,
                        short_id(out.receipt.payload.receipt_id)
                    )
                }
                V::ApproveShieldedProposal {
                    reservation_id,
                    expected_plan_sha256,
                    summary,
                    ..
                } => {
                    if live.offline || live.effective_profile == SecurityProfile::LocalOnly {
                        return Err(concat!(
                            "Approving private payment proposals requires Anon only (Tor) or ",
                            "Normal Web with Offline Session off."
                        )
                        .into());
                    }
                    let p = dir.join("wallet/shielded-grants.json");
                    match ShieldedGrantLedger::with_locked(p, |l| {
                        l.approve_pending(reservation_id, &expected_plan_sha256, now)
                    })? {
                        Ok(r) => format!(
                            "Approved private payment reservation {} ({summary}). Open Private Funds to stage Clear-Sign execution.",
                            short_id(r.reservation_id)
                        ),
                        Err(GrantDecision::Denied { code, reason }) => {
                            return Err(format!("Reservation denied ({code}): {reason}"));
                        }
                        Err(GrantDecision::Allowed) => {
                            return Err("Unexpected shielded grant ledger response.".into());
                        }
                    }
                }
                V::ApprovePeerHandoff { .. }
                | V::ApprovePeerSpawn { .. }
                | V::GrantPeerCliLink { .. }
                | V::ApplyPeerWorkerPatch { .. } => unreachable!(),
            }
        };
        self.emit_agent_home_updated(live.service_generation, msg.clone());
        Ok(msg)
    }

    pub fn execute_agent_home_op(&self, op: AgentHomeOp) -> Result<String, String> {
        use AgentHomeOp as O;
        let _gate = self.agent_home_gate.lock().expect("agent_home_gate");
        let (dir, live) = self.with_inner(|g| {
            mutation_context(g, "Unlock Cloak before modifying Agent Home items.")
        })?;
        let now = Utc::now();
        let msg = match op {
            O::StopAgentTurn {
                job_id,
                run_generation,
            } => {
                let jobs = read_jobs(&dir)?;
                let (thread, run_gen) = jobs
                    .iter()
                    .find(|j| j.job_id == job_id && j.state == JobState::Running)
                    .and_then(agent_run)
                    .filter(|(_, g)| *g == run_generation)
                    .ok_or("This run has changed. Refresh Agent Home.")?;
                let mut g = self.lock_inner();
                if g.meta.locked || g.meta.service_generation != live.service_generation {
                    return Err("Reopen Agent Home before stopping this run.".into());
                }
                stop_thread_run_locked(&mut g, thread, Some(run_gen))?;
                if connected_task_id(thread).is_some() {
                    return Ok("Stopping…".into());
                }
                return g
                    .workspace_agent
                    .thread_by_id(thread)
                    .map(|t| t.run_state.label().to_owned())
                    .ok_or_else(|| "Refresh Agent Home.".into());
            }
            O::RequestJobStop { job_id } | O::ConfirmJobStop { job_id } => {
                if read_jobs(&dir)?.iter().any(|j| {
                    if j.job_id != job_id {
                        return false;
                    }
                    #[cfg(feature = "pack-peer-bridge")]
                    if j.op_id == cloak_pack_peer_bridge::workers::PEER_WORKER_OP_ID {
                        return true;
                    }
                    matches!(
                        j.op_id.as_str(),
                        AGENT_TURN_OP_ID | ASSIGNMENT_OP_ID | CONSULT_OP_ID
                    )
                }) {
                    return Err("Use Stop on the current Agent run.".into());
                }
                let is_req = matches!(op, O::RequestJobStop { .. });
                with_journal(&dir, |j| {
                    if is_req {
                        j.request_stop(job_id, now)
                    } else {
                        j.confirm_stop(job_id, now)
                    }
                })?;
                if is_req {
                    "Requested stop for durable job."
                } else {
                    "Confirmed job stopped."
                }
                .into()
            }
            O::UpgradeLegacyHandoff { proposal_id } => {
                check_packs_safe(&dir)?;
                let snap = resolve_live_policy_for_mutation(&dir, live, now)?;
                let fresh = s_err(open_packs(&dir)?.upgrade_legacy_handoff_proposal(
                    proposal_id,
                    &snap,
                    now,
                ))?;
                format!(
                    "Re-rehearsed legacy draft with ApprovalBindingV3 (proposal {}). Review and approve it.",
                    short_id(fresh.proposal_id)
                )
            }
            O::DenyHandoff { proposal_id } => {
                check_packs_safe(&dir)?;
                let owner = owner_principal(self.owner_principal_id);
                s_err(open_packs(&dir)?.deny_proposal(
                    proposal_id,
                    &owner,
                    Some("Declined in Agent Home"),
                ))?;
                "Declined handoff proposal safely with zero effect.".into()
            }
            O::DenySiwaGrant { proposal_id } => {
                check_siwa_safe(&dir)?;
                s_err(
                    open_siwa(&dir)
                        .deny_grant_proposal(proposal_id, Some("Declined in Agent Home".into())),
                )?;
                "Declined SIWA grant proposal.".into()
            }
            O::ReleaseShieldedProposal { reservation_id } => {
                let r = ShieldedGrantLedger::with_locked(checked_shielded_path(&dir)?, |l| {
                    l.release_reservation(reservation_id, now)
                })??;
                format!(
                    "Declined and released private payment proposal {} with zero spend.",
                    short_id(r.reservation_id)
                )
            }
            O::SetPeerProjectEnabled {
                project_root,
                enabled,
            } => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    if enabled
                        && !self
                            .approved_peer_roots(&dir, live)?
                            .contains(&project_root)
                    {
                        return Err("Refresh Agent Home and choose an approved folder.".into());
                    }
                    cloak_pack_peer_bridge::PeerBridge::open(&dir)
                        .set_project_enabled(&project_root, enabled)?;
                    if !enabled {
                        let (_, slug) =
                            cloak_pack_peer_bridge::channel::canonical_project_key(&project_root);
                        let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                        drop(_gate);
                        let _ = workers
                            .stop_project_workers(&slug, "Peer Bridge disabled for this project.");
                    }
                    let name = project_root
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("project");
                    if enabled {
                        format!("Enabled Peer Bridge handoffs for '{name}'.")
                    } else {
                        format!("Disabled Peer Bridge handoffs for '{name}'.")
                    }
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    let _ = (project_root, enabled);
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::RejectPeerHandoff { proposal_id } => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    cloak_pack_peer_bridge::PeerBridge::open(&dir)
                        .reject_proposal(proposal_id, Some("Declined in Agent Home.".into()))?;
                    super::nanocode::delegation::resolved(
                        self,
                        &dir,
                        proposal_id,
                        JobState::Cancelled,
                        None,
                    );
                    "Declined peer handoff proposal with zero delivery.".into()
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    let _ = proposal_id;
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::RefreshPeerCliUsage => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    let online =
                        !live.offline && live.effective_profile == SecurityProfile::PrivateCloud;
                    let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                    drop(_gate);
                    super::peer_bridge::refresh_agy_usage(&workers, online)?
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::RejectPeerSpawn { proposal_id } => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    cloak_pack_peer_bridge::PeerBridge::open(&dir).reject_spawn_proposal(
                        proposal_id,
                        Some("Declined in Agent Home.".into()),
                    )?;
                    super::nanocode::delegation::resolved(
                        self,
                        &dir,
                        proposal_id,
                        JobState::Cancelled,
                        None,
                    );
                    "Declined CLI subagent request with zero execution.".into()
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    let _ = proposal_id;
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::RevokePeerCliLink {
                project_root,
                link_id,
            } => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    let _ = cloak_pack_peer_bridge::PeerBridge::open(&dir)
                        .store()
                        .revoke_peer_link(link_id)?;
                    let (_, slug) =
                        cloak_pack_peer_bridge::channel::canonical_project_key(&project_root);
                    let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                    drop(_gate);
                    let stopped = workers
                        .stop_project_workers(&slug, "Gemini CLI link revoked in Agent Home.");
                    if stopped > 0 {
                        format!("Revoked Gemini CLI link and stopped {stopped} active worker(s).")
                    } else {
                        "Revoked Gemini CLI subagent link.".into()
                    }
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    let _ = (project_root, link_id);
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::StopPeerWorker { worker_id } => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                    drop(_gate);
                    let snap = workers.stop_worker(worker_id, "Stopped in Agent Home.")?;
                    format!("Stopped Gemini subagent '{}' ({}).", snap.title, snap.model)
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    let _ = worker_id;
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::StopAllPeerWorkers => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                    drop(_gate);
                    let count = workers.stop_all("Stopped all CLI subagents in Agent Home.");
                    if count > 0 {
                        format!("Stopped {count} active Gemini CLI subagent(s).")
                    } else {
                        "No active CLI subagents were running.".into()
                    }
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
            }
            O::DiscardPeerWorkerWorktree { worker_id } => {
                #[cfg(feature = "pack-peer-bridge")]
                {
                    let workers = self.with_inner(|g| std::sync::Arc::clone(&g.peer_workers));
                    drop(_gate);
                    let approved = self.approved_peer_roots(&dir, live)?;
                    let snap = workers.discard_worker_worktree(worker_id, &approved)?;
                    format!("Discarded isolated worktree diff from '{}'.", snap.title)
                }
                #[cfg(not(feature = "pack-peer-bridge"))]
                {
                    let _ = worker_id;
                    return Err("Cloak Peer Bridge pack is not enabled in this build.".into());
                }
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
