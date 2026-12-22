//! Cross-platform `DesktopService` boundary for `Private → Gnosis VPN` (HOPR mixnet).
//!
//! Enforces read-only journal inspection, fresh OS owner presence + `PolicyEpochStore`
//! revalidation on binary pinning and `ApprovalBindingV3` tunnel transitions, and unconditional
//! async teardown on Lock, `Local only`, `Anon only`, or `Offline Session`.

use std::path::Path;

use chrono::Utc;
use cloak_core::gnosis_vpn::{
    GnosisVpnActionKind as Action, GnosisVpnActionRequest as Request, GnosisVpnBinaryRole as Role,
    GnosisVpnPostureInput as Posture, GnosisVpnWorkspaceSnapshot as Snapshot,
    VerifiedProcessCtlRunner as Runner, execute_gnosis_vpn_action_with_runner as execute,
    teardown_gnosis_vpn_for_posture_with_runner as teardown,
    verify_ctl_for_execution as verify_ctl, *,
};
use cloak_core::security_profile::SecurityProfile;

use super::agent_home::{live_posture_from_meta, resolve_live_policy_for_mutation};
use super::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::{DesktopService, ServiceError, ledger::ServiceMeta, service::wire_to_profile};

use GnosisVpnScope as Scope;
use ServiceError::{ExecutionBlocked, Locked};

type VpnResult<T> = Result<T, ServiceError>;

#[derive(Clone, Copy)]
pub struct GnosisVpnScope {
    pub expected_generation: u64,
    pub expected_policy_epoch: u64,
}

impl From<GnosisVpnError> for ServiceError {
    fn from(error: GnosisVpnError) -> Self {
        Self::ExecutionBlocked(error.to_string())
    }
}

#[derive(Clone)]
pub enum Job {
    Refresh,
    ChangePin(Role, Option<String>),
    Prepare(Action, Option<String>, Option<String>),
    Execute(Box<Request>),
    Dismiss(String),
}

pub type Review = (Action, GnosisVpnApprovalReview);
pub type JobUpdate = (Option<(Snapshot, bool)>, Option<(Review, Option<String>)>);

pub(crate) fn probe_gnosis_vpn_runtime_summary(data_dir: &Path) -> (bool, bool, String) {
    let Ok(journal) = load_gnosis_vpn_journal_read_only(data_dir) else {
        return (false, false, "Cannot read the Gnosis VPN journal.".into());
    };
    let dirs = standard_install_dirs();
    let verified = verify_ctl(&journal.pinned_binaries, &dirs).is_ok();
    #[cfg(unix)]
    let running = validate_socket_path(Path::new(DEFAULT_SOCKET_PATH)).is_ok()
        && std::os::unix::net::UnixStream::connect(DEFAULT_SOCKET_PATH).is_ok();
    #[cfg(not(unix))]
    let running = false;
    let detail = if verified && running {
        "gnosis_vpn-ctl verified · daemon reachable.".into()
    } else if verified {
        "gnosis_vpn-ctl verified · daemon offline.".into()
    } else if verify::discover_binary_in_dirs(Role::Ctl, &dirs).is_some() {
        "gnosis_vpn-ctl found on disk — confirm SHA-256 pin to enable.".into()
    } else {
        "Gnosis VPN not installed yet. Follow First-Time Setup below.".into()
    };
    (verified, running, detail)
}

fn posture(meta: &ServiceMeta, scope: Option<Scope>, online: bool) -> VpnResult<Posture> {
    if meta.locked {
        return Err(Locked("Gnosis VPN".into()));
    }
    let current = (meta.service_generation, meta.policy_epoch);
    if scope.is_some_and(|s| (s.expected_generation, s.expected_policy_epoch) != current) {
        return Err(ExecutionBlocked("Session changed. Refresh.".into()));
    }
    let profile = wire_to_profile(&meta.security_profile);
    let offline = meta.offline_session_enforced;
    if online && (offline || profile != SecurityProfile::PrivateCloud) {
        return Err(ExecutionBlocked("Go online in All modes.".into()));
    }
    Ok(Posture {
        profile,
        offline_session_enforced: offline,
        cloak_tor_running: meta.tor_available,
    })
}

impl DesktopService {
    fn vpn_presence(&self, scope: Scope, online: bool, action: String) -> VpnResult<()> {
        self.with_inner(|g| posture(&g.meta, Some(scope), online))?;
        let prompt = format!("{action} (epoch {})?", scope.expected_policy_epoch);
        let presence = self.request_owner_presence(&prompt, scope.expected_generation)?;
        self.verify_and_consume_presence(&presence, "gnosis_vpn_presence", &prompt)?;
        Ok(())
    }

    fn vpn_policy(&self, dir: &Path, scope: Scope, online: bool) -> VpnResult<Posture> {
        let meta = self.with_inner(|g| g.meta.clone());
        let input = posture(&meta, Some(scope), online)?;
        resolve_live_policy_for_mutation(dir, live_posture_from_meta(&meta), Utc::now())
            .map_err(ExecutionBlocked)?;
        Ok(input)
    }

    pub fn gnosis_vpn_pin_binary(&self, role: Role, hash: &str, scope: Scope) -> VpnResult<()> {
        let digest = normalize_sha256_hex(hash)
            .ok_or_else(|| ExecutionBlocked("Enter a 64-hex SHA-256 digest.".into()))?;
        let dirs = standard_install_dirs();
        let path = verify::discover_binary_in_dirs(role, &dirs)
            .ok_or_else(|| ExecutionBlocked("Install the binary first.".into()))?;
        let prompt = format!("Pin {} to {}…", role.binary_name(), &digest[..12]);
        self.vpn_presence(scope, false, prompt)?;
        self.with_agent_home_gate(|dir| {
            self.vpn_policy(dir, scope, false)?;
            pin_verified_binary(dir, role, &path, &digest, None, Utc::now())?;
            Ok(())
        })
    }

    pub fn gnosis_vpn_unpin_binary(&self, role: Role, scope: Scope) -> VpnResult<()> {
        self.vpn_presence(scope, false, format!("Unpin {}", role.binary_name()))?;
        self.with_agent_home_gate(|dir| {
            self.vpn_policy(dir, scope, false)?;
            unpin_binary(dir, role, Utc::now())?;
            Ok(())
        })
    }

    pub fn gnosis_vpn_job(&self, job: Job, generation: u64, epoch: u64) -> VpnResult<JobUpdate> {
        use Job::*;
        let scope = Scope {
            expected_generation: generation,
            expected_policy_epoch: epoch,
        };
        let dir = self.data_dir();
        let mut snapshot = None;
        match job {
            Prepare(action, destination_id, id) => {
                let req = GnosisVpnApprovalPrepareRequest {
                    action,
                    destination_id,
                    keep_alive: None,
                    approving_principal_id: self.owner_principal_id,
                    approving_device_id: self.device_id.clone(),
                    ttl_seconds: None,
                };
                return self.with_agent_home_gate(|dir| {
                    let input = self.vpn_policy(dir, scope, true)?;
                    let dirs = standard_install_dirs();
                    let review = prepare_gnosis_vpn_approval(dir, input, &req, &dirs, Utc::now())?;
                    Ok((None, Some(((action, review), id))))
                });
            }
            Execute(r) => snapshot = Some(self.gnosis_vpn_execute_action(*r, scope)?),
            ChangePin(r, Some(h)) => self.gnosis_vpn_pin_binary(r, &h, scope)?,
            ChangePin(r, None) => self.gnosis_vpn_unpin_binary(r, scope)?,
            Dismiss(id) => self.with_agent_home_gate(|dir| {
                self.with_inner(|g| posture(&g.meta, Some(scope), false))?;
                let status = GnosisVpnProposalStatus::Dismissed;
                update_gnosis_vpn_proposal_status(dir, &id, status, Utc::now())?;
                Ok::<_, ServiceError>(())
            })?,
            Refresh => {}
        }
        let inspect = || {
            let input = self.with_inner(|g| posture(&g.meta, None, false))?;
            inspect_gnosis_vpn_status(&dir, input, None, Utc::now()).map_err(ServiceError::from)
        };
        let snap = snapshot.map_or_else(inspect, Ok)?;
        let managed = load_gnosis_vpn_journal_read_only(&dir)?.cloak_managed_session;
        Ok((Some((snap, managed)), None))
    }

    pub fn gnosis_vpn_execute_action(&self, req: Request, scope: Scope) -> VpnResult<Snapshot> {
        let input = if req.action.requires_approval_binding() {
            self.vpn_presence(scope, true, format!("Approve {}", req.action.op_id()))?;
            self.with_agent_home_gate(|dir| self.vpn_policy(dir, scope, true))?
        } else {
            self.with_inner(|g| posture(&g.meta, None, false))?
        };
        let dirs = standard_install_dirs();
        let env = GnosisVpnRuntimeEnv {
            search_dirs: &dirs,
            socket_path: Path::new(DEFAULT_SOCKET_PATH),
            platform: current_platform_label(),
            runner: &Runner,
        };
        Ok(execute(&self.data_dir(), input, req, env, Utc::now())?.snapshot)
    }

    pub fn gnosis_vpn_enforce_policy_teardown_async(&self, reason: &'static str) {
        let handle = OffRuntimeServiceHandle::new(self.clone());
        drop(self.runtime_bridge().handle().spawn_blocking(move || {
            let svc = handle.get();
            let dir = svc.data_dir();
            let dirs = standard_install_dirs();
            let socket = Path::new(DEFAULT_SOCKET_PATH);
            let (kind, note) = match teardown(&dir, reason, &dirs, socket, &Runner, Utc::now()) {
                Ok(out) if out.disconnected => ("gnosis_vpn_disconnected", out.note),
                Ok(_) => return,
                Err(e) => ("gnosis_vpn_teardown_error", e.to_string()),
            };
            let _ = svc.with_inner(|g| g.ledger.record_audit("private_funds", 0, kind, &note));
        }));
    }
}
