//! Service-owned Taskmarket lifecycle, wallet setup/reuse, legal acceptance, Visa TAP,
//! large deliverable staging (up to 500 MB), owner-presence approval & execution, and
//! at-most-once reconciliation across all open GPUI windows.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use cloak_core::credentials::EncryptedCredentialStore;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::SecretStore;
use cloak_core::taskmarket::{
    CombinedLegalDocument, DraftTaskRequestInput, LegalStatusSummary, MarketEvent, OpPhase,
    PrepareOpRequest, QuarantinedSubmissionReport, StagedArtifact, TapStatusSummary, TaskCheckSpec,
    TaskRequestDraft, TaskmarketConfigPatch, TaskmarketController, TaskmarketOperation,
    TaskmarketSnapshot, WalletBalanceSummary, WorkspaceDeliverableCandidate,
    fetch_wallet_balance_with_unix, read_safe_mcp_staging_bytes,
};
use cloak_core::vault::WalletKind;
use serde_json::Value;
use uuid::Uuid;

use crate::domains::types::{PresenceEvidence, ServiceEvent, ServiceEventKind};
use crate::service::{DesktopService, broadcast_event, wire_to_profile};

/// Taskmarket's `request-upload-url` supports up to 500 MiB deliverables (e.g., 1080p `.mp4`).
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

fn guess_deliverable_mime(file_name: &str) -> &'static str {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        Some("md") => "text/markdown",
        Some("txt" | "log") => "text/plain",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("zip") => "application/zip",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn parse_tor_endpoint(raw: &str) -> (Option<u16>, Option<String>) {
    if let Some(port) = raw
        .strip_prefix("socks5h://127.0.0.1:")
        .or_else(|| raw.strip_prefix("socks5://127.0.0.1:"))
        .and_then(|s| s.parse::<u16>().ok())
    {
        (Some(port), None)
    } else {
        (None, Some(raw.to_owned()))
    }
}

fn apply_runtime(
    ctrl: &mut TaskmarketController,
    rt: &TaskmarketRuntimePosture,
    via_tor: Option<bool>,
) {
    ctrl.config.security_profile = if rt.offline {
        SecurityProfile::LocalOnly
    } else {
        rt.profile
    };
    if let Some(flag) = via_tor {
        ctrl.config.require_tor = flag;
    }
    ctrl.config.tor_socks_port = rt.tor_port;
    ctrl.config.tor_socks_unix_path = rt.tor_unix.clone();
}

fn open_tm(
    rt: &TaskmarketRuntimePosture,
    via_tor: Option<bool>,
) -> Result<TaskmarketController, String> {
    let mut ctrl = TaskmarketController::open(rt.data_dir.clone()).map_err(|e| e.to_string())?;
    apply_runtime(&mut ctrl, rt, via_tor);
    Ok(ctrl)
}

fn open_tm_ro(
    rt: &TaskmarketRuntimePosture,
    via_tor: Option<bool>,
) -> Result<TaskmarketController, String> {
    let mut ctrl =
        TaskmarketController::open_readonly(rt.data_dir.clone()).map_err(|e| e.to_string())?;
    apply_runtime(&mut ctrl, rt, via_tor);
    Ok(ctrl)
}

impl DesktopService {
    fn taskmarket_posture(
        &self,
        require_online: bool,
        via_tor: bool,
    ) -> Result<TaskmarketRuntimePosture, String> {
        let (locked, profile, offline, tor_ok, sgen, epoch, data_dir) = {
            let g = self.lock_inner();
            let dir = g
                .db_path
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| "Profile data directory is unavailable.".to_owned())?;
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
        if require_online && (offline || profile != SecurityProfile::PrivateCloud) {
            return Err(
                "Taskmarket network actions require Cloud allowed with Offline Session off.".into(),
            );
        }
        let (tor_port, tor_unix) = self
            .discover_managed_tor_endpoint(tor_ok)
            .map(|uri| parse_tor_endpoint(&uri))
            .unwrap_or((None, None));
        if require_online && via_tor && (!tor_ok || (tor_port.is_none() && tor_unix.is_none())) {
            return Err(
                "Managed Tor is not running yet. Start Tor or switch Tor to Direct before retrying."
                    .into(),
            );
        }
        Ok(TaskmarketRuntimePosture {
            data_dir,
            profile,
            offline,
            tor_port,
            tor_unix,
            service_generation: sgen,
            policy_epoch: epoch,
        })
    }

    fn taskmarket_private_terms(&self) -> Vec<String> {
        self.door_context_backend()
            .map(|b| b.live_private_terms())
            .unwrap_or_default()
    }

    fn emit_taskmarket_updated(&self, announcement: impl Into<String>) {
        let mut g = self.lock_inner();
        let ev = ServiceEvent {
            seq: 0,
            service_generation: g.meta.service_generation,
            kind: ServiceEventKind::AgentHomeUpdated {
                announcement: announcement.into(),
            },
        };
        broadcast_event(&mut g, ev);
    }

    fn read_cloak_wallet_hex(&self, data_dir: &Path, kind: WalletKind) -> Result<String, String> {
        let cred_path = data_dir.join("credentials.enc");
        let store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(data_dir))
            .map_err(|e| e.to_string())?;
        store
            .wallet_private_key_for_kind(kind)
            .map(str::to_owned)
            .ok_or_else(|| {
                format!(
                    "No {} wallet is stored in this Cloak profile yet.",
                    kind.title()
                )
            })
    }

    /// Strictly side-effect-free snapshot of local Taskmarket config, wallet, ops, and artifacts.
    pub fn taskmarket_snapshot_readonly(&self) -> Result<TaskmarketSnapshot, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let ctrl = open_tm_ro(&rt, None)?;
        Ok(ctrl.snapshot())
    }

    /// Lists existing Cloak EVM wallets (address only) that can be reused for Taskmarket.
    pub fn taskmarket_available_cloak_wallets(&self) -> Vec<(WalletKind, String)> {
        let Ok(rt) = self.taskmarket_posture(false, false) else {
            return Vec::new();
        };
        let cred_path = rt.data_dir.join("credentials.enc");
        let Ok(Some(bytes)) = EncryptedCredentialStore::read_sealed_if_present(&cred_path) else {
            return Vec::new();
        };
        let Ok(store) = EncryptedCredentialStore::open_from_bytes(
            &cred_path,
            SecretStore::new(&rt.data_dir),
            &bytes,
        ) else {
            return Vec::new();
        };
        REUSABLE_CLOAK_WALLETS
            .iter()
            .filter_map(|&kind| {
                let addr = store.wallet_address_for_kind(kind)?.trim();
                (!addr.is_empty()).then(|| (kind, addr.to_owned()))
            })
            .collect()
    }

    pub async fn taskmarket_setup_wallet(
        &self,
        setup: TaskmarketWalletSetup,
        enable_taskmarket: bool,
    ) -> Result<TaskmarketSnapshot, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let gate: Arc<tokio::sync::Mutex<()>> = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, None)?;
        match setup {
            TaskmarketWalletSetup::CreateDedicated => {
                ctrl.create_dedicated_wallet().map_err(|e| e.to_string())?;
            }
            TaskmarketWalletSetup::ReuseCloak(kind) => {
                let key_hex = self.read_cloak_wallet_hex(&rt.data_dir, kind)?;
                ctrl.reuse_cloak_wallet(key_hex)
                    .map_err(|e| e.to_string())?;
            }
            TaskmarketWalletSetup::ImportHex(raw) => {
                ctrl.import_dedicated_wallet(raw)
                    .map_err(|e| e.to_string())?;
            }
        }
        if enable_taskmarket && !ctrl.config.enabled {
            let patch = TaskmarketConfigPatch {
                enabled: Some(true),
                ..TaskmarketConfigPatch::default()
            };
            ctrl.update_config(patch).map_err(|e| e.to_string())?;
        }
        let snap = ctrl.snapshot();
        self.emit_taskmarket_updated("Taskmarket wallet configured.");
        Ok(snap)
    }

    pub async fn taskmarket_update_config(
        &self,
        patch: TaskmarketConfigPatch,
    ) -> Result<TaskmarketSnapshot, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, None)?;
        ctrl.update_config(patch).map_err(|e| e.to_string())?;
        let snap = ctrl.snapshot();
        self.emit_taskmarket_updated("Updated Taskmarket settings.");
        Ok(snap)
    }

    pub async fn taskmarket_pin_withdrawal(
        &self,
        chain_id: u64,
        address: String,
    ) -> Result<TaskmarketSnapshot, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, None)?;
        ctrl.pin_withdrawal(chain_id, address)
            .map_err(|e| e.to_string())?;
        let snap = ctrl.snapshot();
        self.emit_taskmarket_updated("Pinned Taskmarket withdrawal address.");
        Ok(snap)
    }

    pub async fn taskmarket_wallet_balance(
        &self,
        via_tor: bool,
    ) -> Result<WalletBalanceSummary, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let ctrl = open_tm_ro(&rt, Some(via_tor))?;
        let addr = ctrl
            .config
            .wallet
            .wallet_address
            .clone()
            .filter(|a| !a.trim().is_empty())
            .ok_or_else(|| "Set up a Taskmarket wallet first to check balances.".to_owned())?;
        fetch_wallet_balance_with_unix(
            ctrl.config.chain_id,
            &addr,
            rt.profile,
            rt.tor_port,
            rt.tor_unix.as_deref(),
            via_tor,
            None,
        )
        .await
        .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_legal_status(
        &self,
        via_tor: bool,
    ) -> Result<LegalStatusSummary, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let ctrl = open_tm_ro(&rt, Some(via_tor))?;
        let adp = ctrl.build_adapter(0).map_err(|e| e.to_string())?;
        ctrl.get_legal_status(adp.as_ref())
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_legal_documents(
        &self,
        via_tor: bool,
    ) -> Result<CombinedLegalDocument, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let ctrl = open_tm(&rt, Some(via_tor))?;
        ctrl.get_combined_legal_document_or_cache()
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_legal_accept(
        &self,
        via_tor: bool,
        confirmed_by_human: bool,
    ) -> Result<LegalStatusSummary, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let ctrl = open_tm(&rt, Some(via_tor))?;
        let adp = ctrl.build_adapter(0).map_err(|e| e.to_string())?;
        let res = ctrl
            .accept_legal_bundle(adp.as_ref(), confirmed_by_human)
            .await
            .map_err(|e| e.to_string())?;
        self.emit_taskmarket_updated("Accepted Taskmarket legal terms.");
        Ok(res)
    }

    pub async fn taskmarket_tap_action(
        &self,
        action: TaskmarketTapAction,
        via_tor: bool,
    ) -> Result<TapStatusSummary, String> {
        let require_online = match &action {
            TaskmarketTapAction::Status { refresh_remote } => *refresh_remote,
            TaskmarketTapAction::RemoveKey => false,
            TaskmarketTapAction::Enrol | TaskmarketTapAction::Poll { .. } => true,
        };
        let rt = self.taskmarket_posture(require_online, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = if matches!(
            action,
            TaskmarketTapAction::Status {
                refresh_remote: false
            }
        ) {
            open_tm_ro(&rt, Some(via_tor))?
        } else {
            open_tm(&rt, Some(via_tor))?
        };
        let res = match action {
            TaskmarketTapAction::Status { refresh_remote } => ctrl
                .tap_status(refresh_remote, None)
                .await
                .map_err(|e| e.to_string())?,
            TaskmarketTapAction::Enrol => {
                let signer = ctrl
                    .load_vault_signer()
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| {
                        "Create or reuse a Taskmarket wallet before starting Visa TAP enrolment."
                            .to_owned()
                    })?;
                ctrl.tap_enrol(&signer, None)
                    .await
                    .map_err(|e| e.to_string())?
            }
            TaskmarketTapAction::Poll { session_id } => ctrl
                .tap_poll_enrolment(session_id.as_deref(), None)
                .await
                .map_err(|e| e.to_string())?,
            TaskmarketTapAction::RemoveKey => ctrl.tap_remove_key().map_err(|e| e.to_string())?,
        };
        self.emit_taskmarket_updated("Updated Taskmarket Visa TAP status.");
        Ok(res)
    }

    pub fn taskmarket_scan_workspace(
        &self,
        task_id: &str,
    ) -> Result<Vec<WorkspaceDeliverableCandidate>, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let ctrl = open_tm_ro(&rt, None)?;
        ctrl.scan_workspace_deliverables(task_id)
            .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_stage_file(
        &self,
        task_id: &str,
        source_path: PathBuf,
        role: &str,
        scrub_metadata: bool,
    ) -> Result<StagedArtifact, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let (safe_path, bytes) = read_safe_mcp_staging_bytes(
            &rt.data_dir,
            &source_path,
            MAX_GPUI_DELIVERABLE_BYTES,
            false,
        )
        .map_err(|e| e.to_string())?;
        let file_name = safe_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| "Selected file has no valid filename.".to_owned())?
            .to_owned();
        let mime = guess_deliverable_mime(&file_name);
        let mut checks = vec![TaskCheckSpec::FileSizeBounds {
            min_bytes: 1,
            max_bytes: MAX_GPUI_DELIVERABLE_BYTES as u64,
        }];
        if mime == "application/json" {
            checks.push(TaskCheckSpec::JsonValid);
        }
        let mut ctrl = open_tm(&rt, None)?;
        ctrl.config
            .private_terms
            .extend(self.taskmarket_private_terms());
        let art = ctrl
            .stage_artifact_bytes_with_options(
                task_id,
                &bytes,
                &file_name,
                mime,
                role,
                &checks,
                &[],
                scrub_metadata,
            )
            .map_err(|e| e.to_string())?;
        self.emit_taskmarket_updated(format!("Staged Taskmarket deliverable {file_name}."));
        Ok(art)
    }

    pub async fn taskmarket_prepare_op(
        &self,
        req: PrepareOpRequest,
    ) -> Result<TaskmarketOperation, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, None)?;
        let op = ctrl.prepare_op(req).map_err(|e| e.to_string())?;
        self.emit_taskmarket_updated(format!(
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
                return Err(
                    "Session or security posture changed during confirmation; action was not executed."
                        .into(),
                );
            }
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
                return Err(
                    "Fresh verified OS owner presence is required before signing Taskmarket actions."
                        .into(),
                );
            }
        }
        let rt = self.taskmarket_posture(true, via_tor)?;
        let spend_policy = self.door_gateway_spend_policy();
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, Some(via_tor))?;
        let approved = match ctrl.journal.get(op_id).cloned() {
            Some(mut op) if op.phase == OpPhase::Approved => {
                let expired = op.approval_expires_at.is_some_and(|exp| Utc::now() >= exp);
                if expired || !op.biometric_verified {
                    op.phase = OpPhase::Prepared;
                    op.approved_by_human = false;
                    op.biometric_verified = false;
                    op.approved_at = None;
                    op.approval_expires_at = None;
                    ctrl.journal
                        .upsert_and_persist(op)
                        .map_err(|e| e.to_string())?;
                    ctrl.approve_op_with_biometric(op_id, artifact_id.as_deref(), true)
                        .map_err(|e| e.to_string())?
                } else {
                    op
                }
            }
            _ => ctrl
                .approve_op_with_biometric(op_id, artifact_id.as_deref(), true)
                .map_err(|e| e.to_string())?,
        };
        let signer = ctrl
            .load_vault_signer()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                "No Taskmarket wallet configured in vault; create or reuse one first.".to_owned()
            })?;
        let adp = ctrl
            .build_adapter(approved.approved_max_micro_usd)
            .map_err(|e| e.to_string())?;
        let executed = ctrl
            .execute_op(op_id, adp.as_ref(), &signer, None, &spend_policy)
            .await
            .map_err(|e| e.to_string())?;
        self.emit_taskmarket_updated(format!(
            "Taskmarket action {:?}: {:?}",
            executed.kind, executed.phase
        ));
        Ok(executed)
    }

    pub async fn taskmarket_cancel_op(&self, op_id: Uuid) -> Result<TaskmarketOperation, String> {
        let rt = self.taskmarket_posture(false, false)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, None)?;
        let op = ctrl.cancel_op(op_id).map_err(|e| e.to_string())?;
        self.emit_taskmarket_updated("Cancelled Taskmarket operation.");
        Ok(op)
    }

    pub async fn taskmarket_reconcile_op(
        &self,
        op_id: Uuid,
        via_tor: bool,
    ) -> Result<TaskmarketOperation, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, Some(via_tor))?;
        let cap = ctrl
            .journal
            .get(op_id)
            .map_or(0, |o| o.approved_max_micro_usd);
        let adp = ctrl.build_adapter(cap).map_err(|e| e.to_string())?;
        let op = ctrl
            .resume_operation(op_id, adp.as_ref(), None)
            .await
            .map_err(|e| e.to_string())?;
        self.emit_taskmarket_updated(format!("Reconciled Taskmarket op: {:?}", op.phase));
        Ok(op)
    }

    pub async fn taskmarket_reconcile_all(
        &self,
        via_tor: bool,
    ) -> Result<Vec<TaskmarketOperation>, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, Some(via_tor))?;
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
        for op_id in ids {
            let cap = ctrl
                .journal
                .get(op_id)
                .map_or(0, |o| o.approved_max_micro_usd);
            let adp = ctrl.build_adapter(cap).map_err(|e| e.to_string())?;
            if let Ok(op) = ctrl.resume_operation(op_id, adp.as_ref(), None).await {
                out.push(op);
            }
        }
        if !out.is_empty() {
            self.emit_taskmarket_updated("Reconciled pending Taskmarket operations.");
        }
        Ok(out)
    }

    pub async fn taskmarket_draft_and_prepare_task(
        &self,
        input: DraftTaskRequestInput,
        fee_ceiling_micro_usd: u64,
        extra_private_terms: Vec<String>,
    ) -> Result<(TaskRequestDraft, Option<TaskmarketOperation>), String> {
        let rt = self.taskmarket_posture(false, false)?;
        let mut private_terms = self.taskmarket_private_terms();
        private_terms.extend(extra_private_terms);
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, None)?;
        ctrl.config.private_terms.extend(private_terms);
        let draft = ctrl
            .draft_task_request(input, None, false, &rt.data_dir, &[])
            .map_err(|e| e.to_string())?;
        let op = if draft.ready_to_propose {
            let prepared = ctrl
                .prepare_create_task_from_draft(&draft.draft_id, fee_ceiling_micro_usd, None)
                .map_err(|e| e.to_string())?;
            self.emit_taskmarket_updated(format!("Prepared task request: {}", draft.title));
            Some(prepared)
        } else {
            None
        };
        Ok((draft, op))
    }

    pub async fn taskmarket_list_submissions(
        &self,
        task_id: &str,
        via_tor: bool,
    ) -> Result<Value, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let ctrl = open_tm_ro(&rt, Some(via_tor))?;
        ctrl.list_submissions_and_verify(task_id, None)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_inspect_submission(
        &self,
        task_id: &str,
        submission_id: &str,
        via_tor: bool,
    ) -> Result<QuarantinedSubmissionReport, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let ctrl = open_tm(&rt, Some(via_tor))?;
        ctrl.inspect_submission_quarantined(task_id, submission_id, &[], None, None)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_action_queue(&self, via_tor: bool) -> Result<Value, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let ctrl = open_tm_ro(&rt, Some(via_tor))?;
        let adp = ctrl.build_adapter(0).map_err(|e| e.to_string())?;
        ctrl.get_action_queue(adp.as_ref(), 20, None, None)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn taskmarket_poll_events(
        &self,
        tracked_task_ids: Vec<String>,
        via_tor: bool,
    ) -> Result<Vec<MarketEvent>, String> {
        let rt = self.taskmarket_posture(true, via_tor)?;
        let gate = self.taskmarket_gate();
        let _guard = gate.lock().await;
        let mut ctrl = open_tm(&rt, Some(via_tor))?;
        let adp = ctrl.build_adapter(0).map_err(|e| e.to_string())?;
        ctrl.poll_events(adp.as_ref(), &tracked_task_ids, None)
            .await
            .map_err(|e| e.to_string())
    }
}
