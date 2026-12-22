//! Service-owned Taskmarket lifecycle, wallet setup/reuse, legal acceptance, Visa TAP,
//! large deliverable staging (up to 500 MB), owner-presence approval & execution, and
//! at-most-once reconciliation across all open GPUI windows.

use std::fmt::Display;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::credentials::EncryptedCredentialStore;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::SecretStore;
use cloak_core::taskmarket::{
    self as tm, CombinedLegalDocument, DraftTaskRequestInput, LegalStatusSummary, MarketEvent,
    OpPhase, PrepareOpRequest, QuarantinedSubmissionReport, StagedArtifact, TapStatusSummary,
    TaskCheckSpec, TaskRequestDraft, TaskmarketConfigPatch, TaskmarketController,
    TaskmarketOperation, TaskmarketSnapshot, WalletBalanceSummary, WorkspaceDeliverableCandidate,
};
use cloak_core::vault::WalletKind;
use serde_json::Value;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::domains::types::{PresenceEvidence, ServiceEvent, ServiceEventKind};
use crate::service::{DesktopService, broadcast_event, wire_to_profile};

const MAX_GPUI_DELIVERABLE_BYTES: usize = 524_288_000;
const REUSABLE_CLOAK_WALLETS: &[WalletKind] = &[
    WalletKind::Venice,
    WalletKind::Surplus,
    WalletKind::Tempo,
    WalletKind::OpenGradient,
];

#[derive(Debug, Clone)]
pub enum TaskmarketWalletSetup {
    CreateDedicated,
    ReuseCloak(WalletKind),
    ImportHex(String),
}

#[derive(Debug, Clone)]
pub enum TaskmarketTapAction {
    Status { refresh_remote: bool },
    Enrol,
    Poll { session_id: Option<String> },
    RemoveKey,
}

#[derive(Debug, Clone)]
pub struct TaskmarketRuntimePosture {
    pub data_dir: PathBuf,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_port: Option<u16>,
    pub tor_unix: Option<String>,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

fn s_err<T, E: Display>(r: Result<T, E>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

fn guess_deliverable_mime(file_name: &str) -> &'static str {
    const MAP: &[(&str, &str)] = &[
        ("json", "application/json"),
        ("csv", "text/csv"),
        ("md", "text/markdown"),
        ("txt", "text/plain"),
        ("log", "text/plain"),
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
        ("mp4", "video/mp4"),
        ("m4v", "video/mp4"),
        ("mov", "video/quicktime"),
        ("webm", "video/webm"),
        ("mp3", "audio/mpeg"),
        ("wav", "audio/wav"),
        ("m4a", "audio/mp4"),
        ("zip", "application/zip"),
        ("pdf", "application/pdf"),
    ];
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    ext.as_deref()
        .and_then(|e| MAP.iter().find(|(k, _)| *k == e).map(|(_, v)| *v))
        .unwrap_or("application/octet-stream")
}

fn open_tm(
    rt: &TaskmarketRuntimePosture,
    via_tor: Option<bool>,
    ro: bool,
) -> Result<TaskmarketController, String> {
    let mut ctrl = s_err(if ro {
        TaskmarketController::open_readonly(rt.data_dir.clone())
    } else {
        TaskmarketController::open(rt.data_dir.clone())
    })?;
    ctrl.config.security_profile = if rt.offline {
        SecurityProfile::LocalOnly
    } else {
        rt.profile
    };
    if let Some(flag) = via_tor {
        ctrl.config.require_tor = flag;
    }
    (ctrl.config.tor_socks_port, ctrl.config.tor_socks_unix_path) =
        (rt.tor_port, rt.tor_unix.clone());
    Ok(ctrl)
}

async fn resume_tm_op(
    ctrl: &mut TaskmarketController,
    op_id: Uuid,
) -> Result<TaskmarketOperation, String> {
    let cap = ctrl
        .journal
        .get(op_id)
        .map_or(0, |o| o.approved_max_micro_usd);
    let adp = s_err(ctrl.build_adapter(cap))?;
    s_err(ctrl.resume_operation(op_id, adp.as_ref(), None).await)
}

macro_rules! tm_locked_snap_ops {
    ($(pub async fn $name:ident(&self $(, $arg:ident: $ty:ty)*) [$msg:literal] |$c:ident| $body:expr;)+) => {
        $(
            pub async fn $name(&self $(, $arg: $ty)*) -> Result<TaskmarketSnapshot, String> {
                let (_g, _, mut $c) = self.open_tm_locked(false, None, false).await?;
                s_err($body)?;
                self.emit_tm_updated($msg);
                Ok($c.snapshot())
            }
        )+
    };
}

impl DesktopService {
    fn taskmarket_posture(
        &self,
        online: bool,
        via_tor: bool,
    ) -> Result<TaskmarketRuntimePosture, String> {
        let (locked, profile, offline, tor_ok, service_generation, policy_epoch, data_dir) = {
            let g = self.lock_inner();
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .ok_or("Profile data directory is unavailable.")?;
            (
                g.meta.locked,
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
                g.meta.tor_available,
                g.meta.service_generation,
                g.meta.policy_epoch,
                dir,
            )
        };
        if locked {
            return Err("Unlock Cloak before using Taskmarket.".into());
        }
        if online && (offline || profile != SecurityProfile::PrivateCloud) {
            return Err(
                "Taskmarket network actions require Cloud allowed with Offline Session off.".into(),
            );
        }
        let (tor_port, tor_unix) = self
            .discover_managed_tor_endpoint(tor_ok)
            .map(|raw| {
                raw.strip_prefix("socks5h://127.0.0.1:")
                    .or_else(|| raw.strip_prefix("socks5://127.0.0.1:"))
                    .and_then(|s| s.parse::<u16>().ok())
                    .map_or_else(|| (None, Some(raw)), |p| (Some(p), None))
            })
            .unwrap_or((None, None));
        if online && via_tor && (!tor_ok || (tor_port.is_none() && tor_unix.is_none())) {
            return Err("Managed Tor is not running yet. Start Tor or switch Tor to Direct before retrying.".into());
        }
        Ok(TaskmarketRuntimePosture {
            data_dir,
            profile,
            offline,
            tor_port,
            tor_unix,
            service_generation,
            policy_epoch,
        })
    }

    fn emit_tm_updated(&self, msg: impl Into<String>) {
        let mut g = self.lock_inner();
        let ev = ServiceEvent {
            seq: 0,
            service_generation: g.meta.service_generation,
            kind: ServiceEventKind::AgentHomeUpdated {
                announcement: msg.into(),
            },
        };
        broadcast_event(&mut g, ev);
    }

    async fn open_tm_locked(
        &self,
        online: bool,
        via_tor: Option<bool>,
        ro: bool,
    ) -> Result<
        (
            OwnedMutexGuard<()>,
            TaskmarketRuntimePosture,
            TaskmarketController,
        ),
        String,
    > {
        let rt = self.taskmarket_posture(online, via_tor.unwrap_or(false))?;
        let guard = self.taskmarket_gate().lock_owned().await;
        Ok((guard, rt.clone(), open_tm(&rt, via_tor, ro)?))
    }

    fn open_tm_ro(
        &self,
        online: bool,
        via_tor: Option<bool>,
    ) -> Result<(TaskmarketRuntimePosture, TaskmarketController), String> {
        let rt = self.taskmarket_posture(online, via_tor.unwrap_or(false))?;
        Ok((rt.clone(), open_tm(&rt, via_tor, true)?))
    }

    pub fn taskmarket_snapshot_readonly(&self) -> Result<TaskmarketSnapshot, String> {
        Ok(self.open_tm_ro(false, None)?.1.snapshot())
    }

    pub fn taskmarket_available_cloak_wallets(&self) -> Vec<(WalletKind, String)> {
        let Ok(rt) = self.taskmarket_posture(false, false) else {
            return Vec::new();
        };
        let path = rt.data_dir.join("credentials.enc");
        let Ok(Some(bytes)) = EncryptedCredentialStore::read_sealed_if_present(&path) else {
            return Vec::new();
        };
        let Ok(store) = EncryptedCredentialStore::open_from_bytes(
            &path,
            SecretStore::new(&rt.data_dir),
            &bytes,
        ) else {
            return Vec::new();
        };
        REUSABLE_CLOAK_WALLETS
            .iter()
            .filter_map(|&k| {
                let a = store.wallet_address_for_kind(k)?.trim();
                (!a.is_empty()).then(|| (k, a.to_owned()))
            })
            .collect()
    }

    pub async fn taskmarket_setup_wallet(
        &self,
        setup: TaskmarketWalletSetup,
        enable_taskmarket: bool,
    ) -> Result<TaskmarketSnapshot, String> {
        let (_g, rt, mut ctrl) = self.open_tm_locked(false, None, false).await?;
        match setup {
            TaskmarketWalletSetup::CreateDedicated => s_err(ctrl.create_dedicated_wallet())?,
            TaskmarketWalletSetup::ReuseCloak(kind) => {
                let p = rt.data_dir.join("credentials.enc");
                let store = s_err(EncryptedCredentialStore::open(
                    &p,
                    SecretStore::new(&rt.data_dir),
                ))?;
                let key = store
                    .wallet_private_key_for_kind(kind)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        format!(
                            "No {} wallet is stored in this Cloak profile yet.",
                            kind.title()
                        )
                    })?;
                s_err(ctrl.reuse_cloak_wallet(key))?
            }
            TaskmarketWalletSetup::ImportHex(raw) => s_err(ctrl.import_dedicated_wallet(raw))?,
        };
        if enable_taskmarket && !ctrl.config.enabled {
            s_err(ctrl.update_config(TaskmarketConfigPatch {
                enabled: Some(true),
                ..Default::default()
            }))?;
        }
        self.emit_tm_updated("Taskmarket wallet configured.");
        Ok(ctrl.snapshot())
    }

    tm_locked_snap_ops! {
        pub async fn taskmarket_update_config(&self, patch: TaskmarketConfigPatch)
            ["Updated Taskmarket settings."] |c| c.update_config(patch);
        pub async fn taskmarket_pin_withdrawal(&self, chain_id: u64, address: String)
            ["Pinned Taskmarket withdrawal address."] |c| c.pin_withdrawal(chain_id, address);
    }

    pub async fn taskmarket_wallet_balance(
        &self,
        via_tor: bool,
    ) -> Result<WalletBalanceSummary, String> {
        let (rt, ctrl) = self.open_tm_ro(true, Some(via_tor))?;
        let addr = ctrl
            .config
            .wallet
            .wallet_address
            .as_deref()
            .filter(|a| !a.trim().is_empty())
            .ok_or("Set up a Taskmarket wallet first to check balances.")?;
        s_err(
            tm::fetch_wallet_balance_with_unix(
                ctrl.config.chain_id,
                addr,
                rt.profile,
                rt.tor_port,
                rt.tor_unix.as_deref(),
                via_tor,
                None,
            )
            .await,
        )
    }

    pub async fn taskmarket_legal_status(
        &self,
        via_tor: bool,
    ) -> Result<LegalStatusSummary, String> {
        let (_, ctrl) = self.open_tm_ro(true, Some(via_tor))?;
        s_err(
            ctrl.get_legal_status(s_err(ctrl.build_adapter(0))?.as_ref())
                .await,
        )
    }

    pub async fn taskmarket_legal_documents(
        &self,
        via_tor: bool,
    ) -> Result<CombinedLegalDocument, String> {
        let (_g, _, ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        s_err(ctrl.get_combined_legal_document_or_cache().await)
    }

    pub async fn taskmarket_legal_accept(
        &self,
        via_tor: bool,
        confirmed_by_human: bool,
    ) -> Result<LegalStatusSummary, String> {
        let (_g, _, ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        let res = s_err(
            ctrl.accept_legal_bundle(s_err(ctrl.build_adapter(0))?.as_ref(), confirmed_by_human)
                .await,
        )?;
        self.emit_tm_updated("Accepted Taskmarket legal terms.");
        Ok(res)
    }

    pub async fn taskmarket_tap_action(
        &self,
        action: TaskmarketTapAction,
        via_tor: bool,
    ) -> Result<TapStatusSummary, String> {
        use TaskmarketTapAction as A;
        let online = !matches!(
            action,
            A::RemoveKey
                | A::Status {
                    refresh_remote: false
                }
        );
        let ro = matches!(
            action,
            A::Status {
                refresh_remote: false
            }
        );
        let (_g, _, mut ctrl) = self.open_tm_locked(online, Some(via_tor), ro).await?;
        let res = s_err(match action {
            A::Status { refresh_remote } => ctrl.tap_status(refresh_remote, None).await,
            A::Enrol => {
                let signer = s_err(ctrl.load_vault_signer())?.ok_or(
                    "Create or reuse a Taskmarket wallet before starting Visa TAP enrolment.",
                )?;
                ctrl.tap_enrol(&signer, None).await
            }
            A::Poll { session_id } => ctrl.tap_poll_enrolment(session_id.as_deref(), None).await,
            A::RemoveKey => ctrl.tap_remove_key(),
        })?;
        self.emit_tm_updated("Updated Taskmarket Visa TAP status.");
        Ok(res)
    }

    pub fn taskmarket_scan_workspace(
        &self,
        task_id: &str,
    ) -> Result<Vec<WorkspaceDeliverableCandidate>, String> {
        s_err(
            self.open_tm_ro(false, None)?
                .1
                .scan_workspace_deliverables(task_id),
        )
    }

    pub async fn taskmarket_stage_file(
        &self,
        task_id: &str,
        source_path: PathBuf,
        role: &str,
        scrub_metadata: bool,
    ) -> Result<StagedArtifact, String> {
        let extra = self
            .door_context_backend()
            .map(|b| b.live_private_terms())
            .unwrap_or_default();
        let (_g, rt, mut ctrl) = self.open_tm_locked(false, None, false).await?;
        let (safe, bytes) = s_err(tm::read_safe_mcp_staging_bytes(
            &rt.data_dir,
            &source_path,
            MAX_GPUI_DELIVERABLE_BYTES,
            false,
        ))?;
        let name = safe
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .ok_or("Selected file has no valid filename.")?
            .to_owned();
        let mime = guess_deliverable_mime(&name);
        let mut checks = vec![TaskCheckSpec::FileSizeBounds {
            min_bytes: 1,
            max_bytes: MAX_GPUI_DELIVERABLE_BYTES as u64,
        }];
        if mime == "application/json" {
            checks.push(TaskCheckSpec::JsonValid);
        }
        ctrl.config.private_terms.extend(extra);
        let art = s_err(ctrl.stage_artifact_bytes_with_options(
            task_id,
            &bytes,
            &name,
            mime,
            role,
            &checks,
            &[],
            scrub_metadata,
        ))?;
        self.emit_tm_updated(format!("Staged Taskmarket deliverable {name}."));
        Ok(art)
    }

    pub async fn taskmarket_prepare_op(
        &self,
        req: PrepareOpRequest,
    ) -> Result<TaskmarketOperation, String> {
        let (_g, _, mut ctrl) = self.open_tm_locked(false, None, false).await?;
        let op = s_err(ctrl.prepare_op(req))?;
        self.emit_tm_updated(format!(
            "Prepared Taskmarket action: {}",
            op.approval_summary
        ));
        Ok(op)
    }

    pub async fn taskmarket_approve_and_execute_op(
        &self,
        op_id: Uuid,
        artifact_id: Option<String>,
        via_tor: bool,
        presence: &PresenceEvidence,
        expected_gen: u64,
        expected_epoch: u64,
    ) -> Result<TaskmarketOperation, String> {
        {
            let mut g = self.lock_inner();
            if g.meta.locked {
                return Err("Cloak is locked; action was not executed.".into());
            }
            if g.meta.service_generation != expected_gen || g.meta.policy_epoch != expected_epoch {
                return Err("Session or security posture changed during confirmation; action was not executed.".into());
            }
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
                return Err("Fresh verified OS owner presence is required before signing Taskmarket actions.".into());
            }
        }
        let spend_policy = self.door_gateway_spend_policy();
        let (_g, _, mut ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        let approved = match ctrl.journal.get(op_id).cloned() {
            Some(mut op) if op.phase == OpPhase::Approved => {
                if op.approval_expires_at.is_some_and(|e| Utc::now() >= e) || !op.biometric_verified
                {
                    op.phase = OpPhase::Prepared;
                    (
                        op.approved_by_human,
                        op.biometric_verified,
                        op.approved_at,
                        op.approval_expires_at,
                    ) = (false, false, None, None);
                    s_err(ctrl.journal.upsert_and_persist(op))?;
                    s_err(ctrl.approve_op_with_biometric(op_id, artifact_id.as_deref(), true))?
                } else {
                    op
                }
            }
            _ => s_err(ctrl.approve_op_with_biometric(op_id, artifact_id.as_deref(), true))?,
        };
        let signer = s_err(ctrl.load_vault_signer())?
            .ok_or("No Taskmarket wallet configured in vault; create or reuse one first.")?;
        let adp = s_err(ctrl.build_adapter(approved.approved_max_micro_usd))?;
        let exec = s_err(
            ctrl.execute_op(op_id, adp.as_ref(), &signer, None, &spend_policy)
                .await,
        )?;
        self.emit_tm_updated(format!(
            "Taskmarket action {:?}: {:?}",
            exec.kind, exec.phase
        ));
        Ok(exec)
    }

    pub async fn taskmarket_cancel_op(&self, op_id: Uuid) -> Result<TaskmarketOperation, String> {
        let (_g, _, mut ctrl) = self.open_tm_locked(false, None, false).await?;
        let op = s_err(ctrl.cancel_op(op_id))?;
        self.emit_tm_updated("Cancelled Taskmarket operation.");
        Ok(op)
    }

    pub async fn taskmarket_reconcile_op(
        &self,
        op_id: Uuid,
        via_tor: bool,
    ) -> Result<TaskmarketOperation, String> {
        let (_g, _, mut ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        let op = resume_tm_op(&mut ctrl, op_id).await?;
        self.emit_tm_updated(format!("Reconciled Taskmarket op: {:?}", op.phase));
        Ok(op)
    }

    pub async fn taskmarket_reconcile_all(
        &self,
        via_tor: bool,
    ) -> Result<Vec<TaskmarketOperation>, String> {
        let (_g, _, mut ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        let ids: Vec<Uuid> = ctrl
            .snapshot()
            .operations
            .into_iter()
            .filter(|o| {
                matches!(
                    o.phase,
                    OpPhase::Reconciling
                        | OpPhase::Dispatched
                        | OpPhase::PaymentSigned
                        | OpPhase::ChallengeRequested
                )
            })
            .map(|o| o.op_id)
            .collect();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(op) = resume_tm_op(&mut ctrl, id).await {
                out.push(op);
            }
        }
        if !out.is_empty() {
            self.emit_tm_updated("Reconciled pending Taskmarket operations.");
        }
        Ok(out)
    }

    pub async fn taskmarket_draft_and_prepare_task(
        &self,
        input: DraftTaskRequestInput,
        fee_ceiling_micro_usd: u64,
        extra_private_terms: Vec<String>,
    ) -> Result<(TaskRequestDraft, Option<TaskmarketOperation>), String> {
        let mut terms = self
            .door_context_backend()
            .map(|b| b.live_private_terms())
            .unwrap_or_default();
        terms.extend(extra_private_terms);
        let (_g, rt, mut ctrl) = self.open_tm_locked(false, None, false).await?;
        ctrl.config.private_terms.extend(terms);
        let draft = s_err(ctrl.draft_task_request(input, None, false, &rt.data_dir, &[]))?;
        let op = s_err(
            draft
                .ready_to_propose
                .then(|| {
                    ctrl.prepare_create_task_from_draft(
                        &draft.draft_id,
                        fee_ceiling_micro_usd,
                        None,
                    )
                })
                .transpose(),
        )?;
        if op.is_some() {
            self.emit_tm_updated(format!("Prepared task request: {}", draft.title));
        }
        Ok((draft, op))
    }

    pub async fn taskmarket_list_submissions(
        &self,
        task_id: &str,
        via_tor: bool,
    ) -> Result<Value, String> {
        let (_, ctrl) = self.open_tm_ro(true, Some(via_tor))?;
        s_err(ctrl.list_submissions_and_verify(task_id, None).await)
    }

    pub async fn taskmarket_inspect_submission(
        &self,
        task_id: &str,
        submission_id: &str,
        via_tor: bool,
    ) -> Result<QuarantinedSubmissionReport, String> {
        let (_g, _, ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        s_err(
            ctrl.inspect_submission_quarantined(task_id, submission_id, &[], None, None)
                .await,
        )
    }

    pub async fn taskmarket_action_queue(&self, via_tor: bool) -> Result<Value, String> {
        let (_, ctrl) = self.open_tm_ro(true, Some(via_tor))?;
        s_err(
            ctrl.get_action_queue(s_err(ctrl.build_adapter(0))?.as_ref(), 20, None, None)
                .await,
        )
    }

    pub async fn taskmarket_poll_events(
        &self,
        tracked_task_ids: Vec<String>,
        via_tor: bool,
    ) -> Result<Vec<MarketEvent>, String> {
        let (_g, _, mut ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
        let adp = s_err(ctrl.build_adapter(0))?;
        s_err(
            ctrl.poll_events(adp.as_ref(), &tracked_task_ids, None)
                .await,
        )
    }
}
