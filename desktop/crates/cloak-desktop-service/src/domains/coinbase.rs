//! Cross-platform `DesktopService` boundary for `Private -> Coinbase CLI` (Device Login).
//!
//! Enforces strictly side-effect-free local status inspection, Normal Web (`PrivateCloud`) + online
//! gating for live balance/agent-controls/execution calls, and fresh OS owner presence + live
//! `PolicyEpoch` revalidation before executing any staged Spot order / x402 payment or signing out.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use chrono::Utc;
use cloak_core::coinbase_cli::{
    CoinbaseAuthState, CoinbasePosture, CoinbaseProposalStatus, CoinbaseWorkspaceSnapshot,
    dismiss_coinbase_proposal, execute_coinbase_proposal, inspect_coinbase_workspace,
    locate_coinbase_binary, logout_coinbase_env, set_coinbase_active_env,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::file_stamp;

use super::agent_home::{live_posture_from_meta, resolve_live_policy_for_mutation};
use crate::{
    DesktopService, ServiceError,
    ledger::ServiceMeta,
    service::{BoundedPathCache, wire_to_profile},
};

use ServiceError::{ExecutionBlocked, Locked};

type CbResult<T> = Result<T, ServiceError>;

#[derive(Clone, Copy)]
pub struct CoinbaseScope {
    pub expected_generation: u64,
    pub expected_policy_epoch: u64,
}

#[derive(Clone)]
pub enum CoinbaseJob {
    Refresh {
        fetch_live: bool,
    },
    SetEnv(String),
    ExecuteProposal {
        proposal_id: String,
        expected_sha256: String,
    },
    DismissProposal(String),
    Logout {
        forget_local: bool,
    },
}

#[derive(Clone)]
pub struct CoinbaseJobOutcome {
    pub snapshot: CoinbaseWorkspaceSnapshot,
    pub notice: Option<String>,
}

type CoinbaseProbeStamp = (
    Option<(PathBuf, (SystemTime, u64))>,
    Option<(SystemTime, u64)>,
);
type CoinbaseSummaryEntry = (CoinbaseProbeStamp, Instant, (bool, bool, String));

const SUMMARY_CACHE_TTL: Duration = Duration::from_secs(5);
static COINBASE_SUMMARY_CACHE: BoundedPathCache<CoinbaseSummaryEntry> = BoundedPathCache::new();

fn coinbase_probe_stamp(data_dir: &Path) -> CoinbaseProbeStamp {
    (
        locate_coinbase_binary().and_then(|p| file_stamp(&p).map(|st| (p, st))),
        file_stamp(&data_dir.join("coinbase").join("journal.json")),
    )
}

fn summarize_coinbase_snapshot(snap: &CoinbaseWorkspaceSnapshot) -> (bool, bool, String) {
    let env = &snap.env_name;
    let detail = match &snap.auth_state {
        CoinbaseAuthState::NotInstalled => {
            "Coinbase CLI not installed yet. Run npm install -g @coinbase/coinbase-cli.".into()
        }
        CoinbaseAuthState::NotSignedIn => format!(
            "Coinbase CLI installed · run `{}` in Terminal to sign in.",
            snap.login_command
        ),
        CoinbaseAuthState::DeviceLoginActive { account, .. } => match account.as_deref() {
            Some(a) => format!("Device Login active on `{env}` ({a})."),
            None => format!("Device Login active on `{env}`."),
        },
        CoinbaseAuthState::DeviceLoginInterrupted { state, .. } => {
            format!("Device Login needs attention ({state}) on `{env}`.")
        }
        CoinbaseAuthState::CdpKeyActive { key_id_masked } => {
            format!("CDP API key active on `{env}` ({key_id_masked}).")
        }
        CoinbaseAuthState::Error { message } => format!("Coinbase CLI status error: {message}"),
    };
    (
        snap.cli_installed,
        snap.auth_state.is_authenticated(),
        detail,
    )
}

/// Fast local-only status summary for the Private Funds Overview rail card (zero network).
pub(crate) fn probe_coinbase_runtime_summary(data_dir: &Path) -> (bool, bool, String) {
    let stamp = coinbase_probe_stamp(data_dir);
    if let Some((cached, checked_at, summary)) = COINBASE_SUMMARY_CACHE.get(data_dir)
        && cached == stamp
        && checked_at.elapsed() < SUMMARY_CACHE_TTL
    {
        return summary;
    }
    let posture = CoinbasePosture {
        profile: SecurityProfile::LocalOnly,
        offline_session_enforced: false,
    };
    let Ok(snap) = inspect_coinbase_workspace(data_dir, None, posture, false, Utc::now()) else {
        return (
            false,
            false,
            "Could not inspect Coinbase CLI status.".into(),
        );
    };
    let summary = summarize_coinbase_snapshot(&snap);
    COINBASE_SUMMARY_CACHE.insert(
        data_dir.to_path_buf(),
        (stamp, Instant::now(), summary.clone()),
    );
    summary
}

pub(super) fn check_posture(
    meta: &ServiceMeta,
    scope: Option<CoinbaseScope>,
    require_online: bool,
) -> CbResult<CoinbasePosture> {
    if meta.locked {
        return Err(Locked("Coinbase CLI".into()));
    }
    let current = (meta.service_generation, meta.policy_epoch);
    if scope.is_some_and(|s| (s.expected_generation, s.expected_policy_epoch) != current) {
        return Err(ExecutionBlocked(
            "Session changed. Refresh Coinbase status.".into(),
        ));
    }
    let profile = wire_to_profile(&meta.security_profile);
    let posture = CoinbasePosture {
        profile,
        offline_session_enforced: meta.offline_session_enforced,
    };
    if require_online && let Some(reason) = posture.block_reason() {
        return Err(ExecutionBlocked(reason.into()));
    }
    Ok(posture)
}

impl DesktopService {
    fn coinbase_presence(
        &self,
        scope: CoinbaseScope,
        require_online: bool,
        action: String,
    ) -> CbResult<()> {
        self.with_inner(|g| check_posture(&g.meta, Some(scope), require_online))?;
        let prompt = format!("{action} (epoch {})?", scope.expected_policy_epoch);
        let presence = self.request_owner_presence(&prompt, scope.expected_generation)?;
        self.verify_and_consume_presence(&presence, "coinbase_presence", &prompt)?;
        Ok(())
    }

    fn coinbase_live_policy(
        &self,
        dir: &Path,
        scope: CoinbaseScope,
        require_online: bool,
    ) -> CbResult<(CoinbasePosture, u64)> {
        let meta = self.with_inner(|g| g.meta.clone());
        let posture = check_posture(&meta, Some(scope), require_online)?;
        let live = resolve_live_policy_for_mutation(dir, live_posture_from_meta(&meta), Utc::now())
            .map_err(ExecutionBlocked)?;
        Ok((posture, live.policy_epoch))
    }

    pub fn coinbase_job(
        &self,
        job: CoinbaseJob,
        generation: u64,
        epoch: u64,
    ) -> CbResult<CoinbaseJobOutcome> {
        let scope = CoinbaseScope {
            expected_generation: generation,
            expected_policy_epoch: epoch,
        };
        let dir = self.data_dir();
        let check = |online| self.with_inner(|g| check_posture(&g.meta, Some(scope), online));
        let audit = |kind, msg: &str| {
            let _ = self.with_inner(|g| g.ledger.record_audit("private_funds", 0, kind, msg));
        };
        let (notice, fetch_live) = match job {
            CoinbaseJob::Refresh { fetch_live } => (None, fetch_live),
            CoinbaseJob::SetEnv(raw_env) => {
                check(false)?;
                let saved = set_coinbase_active_env(&dir, &raw_env).map_err(ExecutionBlocked)?;
                self.forget_prediction_connection();
                let summary = format!("Switched Coinbase profile to {saved}.");
                self.emit_agent_home_updated(generation, summary);
                (None, false)
            }
            CoinbaseJob::DismissProposal(id) => {
                self.with_agent_home_gate(|d| {
                    check(false)?;
                    dismiss_coinbase_proposal(d, &id, None).map_err(ExecutionBlocked)
                })?;
                let summary = String::from("Declined Coinbase proposal.");
                self.emit_agent_home_updated(generation, summary.clone());
                (Some(summary), false)
            }
            CoinbaseJob::ExecuteProposal {
                proposal_id,
                expected_sha256,
            } => {
                self.coinbase_presence(
                    scope,
                    true,
                    "Approve and execute Coinbase CLI action".into(),
                )?;
                let executed = self.with_agent_home_gate(|d| {
                    let (posture, live_epoch) = self.coinbase_live_policy(d, scope, true)?;
                    execute_coinbase_proposal(
                        d,
                        posture,
                        &proposal_id,
                        &expected_sha256,
                        live_epoch,
                        Utc::now(),
                    )
                    .map_err(ExecutionBlocked)
                })?;
                let summary = format!("Executed {}", executed.review_title());
                audit("coinbase_executed", &summary);
                self.emit_agent_home_updated(generation, summary.clone());
                (Some(summary), true)
            }
            CoinbaseJob::Logout { forget_local } => {
                let label = if forget_local {
                    "Forget local Coinbase CLI credentials"
                } else {
                    "Sign out of Coinbase CLI Device Login"
                };
                self.coinbase_presence(scope, !forget_local, label.into())?;
                check(!forget_local)?;
                let env_name = cloak_core::coinbase_cli::load_coinbase_journal_read_only(&dir)
                    .map(|j| j.active_env)
                    .unwrap_or_else(|_| cloak_core::coinbase_cli::COINBASE_DEFAULT_ENV.into());
                self.forget_prediction_connection();
                let msg = logout_coinbase_env(&env_name, forget_local).map_err(ExecutionBlocked)?;
                audit("coinbase_logout", &msg);
                (Some(msg), false)
            }
        };

        let posture = self.with_inner(|g| check_posture(&g.meta, None, false))?;
        let mut snapshot = inspect_coinbase_workspace(
            &dir,
            None,
            posture,
            fetch_live && posture.network_allowed(),
            Utc::now(),
        )
        .map_err(ExecutionBlocked)?;
        // Show open requests first, newest first within each group.
        snapshot.proposals.reverse();
        snapshot
            .proposals
            .sort_by_key(|p| p.status != CoinbaseProposalStatus::PendingOwnerApproval);
        let summary = summarize_coinbase_snapshot(&snapshot);
        COINBASE_SUMMARY_CACHE.insert(
            dir.clone(),
            (coinbase_probe_stamp(&dir), Instant::now(), summary),
        );
        Ok(CoinbaseJobOutcome { snapshot, notice })
    }
}
