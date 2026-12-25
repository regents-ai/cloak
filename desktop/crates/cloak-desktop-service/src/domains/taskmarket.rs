//! Service-owned Taskmarket authority: posture, Tor discovery, lock gate, owner-presence
//! verification, spend policy, and cross-window event broadcast.
//!
//! Reusable Taskmarket controller, wallet setup, TAP, staging, and reconciliation helpers
//! live in the optional `cloak-pack-work-markets` pack.

#[cfg(feature = "pack-work-markets")]
pub use cloak_pack_work_markets::taskmarket::{
    TaskmarketRuntimePosture, TaskmarketTapAction, TaskmarketWalletSetup,
};

#[cfg(not(feature = "pack-work-markets"))]
pub enum TaskmarketWalletSetup {
    CreateDedicated(cloak_core::credentials::NewWalletBackup),
    ReuseCloak(cloak_core::vault::WalletKind),
    ImportHex(String),
}

#[cfg(not(feature = "pack-work-markets"))]
#[derive(Debug, Clone)]
pub enum TaskmarketTapAction {
    Status { refresh_remote: bool },
    Enrol,
    Poll { session_id: Option<String> },
    RemoveKey,
}

#[cfg(feature = "pack-work-markets")]
mod enabled {
    use super::*;
    use std::fmt::Display;
    use std::path::{Path, PathBuf};

    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::taskmarket::{
        CombinedLegalDocument, DraftTaskRequestInput, LegalStatusSummary, MarketEvent,
        PrepareOpRequest, QuarantinedSubmissionReport, StagedArtifact, TapStatusSummary,
        TaskRequestDraft, TaskmarketConfigPatch, TaskmarketController, TaskmarketOperation,
        TaskmarketSnapshot, WalletBalanceSummary, WorkspaceDeliverableCandidate,
    };
    use cloak_core::vault::WalletKind;
    use cloak_pack_work_markets::taskmarket as pack_tm;
    use serde_json::Value;
    use tokio::sync::OwnedMutexGuard;
    use uuid::Uuid;

    use crate::domains::types::{PresenceEvidence, ServiceEvent, ServiceEventKind};
    use crate::service::{DesktopService, broadcast_event, wire_to_profile};

    fn s_err<T, E: Display>(r: Result<T, E>) -> Result<T, String> {
        r.map_err(|e| e.to_string())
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
                    "Taskmarket network actions require Cloud allowed with Offline Session off."
                        .into(),
                );
            }
            let (tor_port, tor_unix) = self
                .discover_managed_tor_endpoint(tor_ok)
                .map(|raw| pack_tm::parse_tor_endpoint(&raw))
                .unwrap_or((None, None));
            if online && via_tor && (!tor_ok || (tor_port.is_none() && tor_unix.is_none())) {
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
            let ctrl = pack_tm::open_controller(&rt, via_tor, ro)?;
            Ok((guard, rt, ctrl))
        }

        fn open_tm_ro(
            &self,
            online: bool,
            via_tor: Option<bool>,
        ) -> Result<(TaskmarketRuntimePosture, TaskmarketController), String> {
            let rt = self.taskmarket_posture(online, via_tor.unwrap_or(false))?;
            let ctrl = pack_tm::open_controller(&rt, via_tor, true)?;
            Ok((rt, ctrl))
        }

        pub fn taskmarket_snapshot_readonly(&self) -> Result<TaskmarketSnapshot, String> {
            Ok(self.open_tm_ro(false, None)?.1.snapshot())
        }

        pub fn taskmarket_tap_local_summary_readonly(&self) -> Result<TapStatusSummary, String> {
            Ok(self.open_tm_ro(false, None)?.1.tap_local_summary())
        }

        pub fn taskmarket_available_cloak_wallets(&self) -> Vec<(WalletKind, String)> {
            let Ok(rt) = self.taskmarket_posture(false, false) else {
                return Vec::new();
            };
            pack_tm::available_cloak_wallets_in(&rt.data_dir)
        }

        pub async fn taskmarket_setup_wallet(
            &self,
            setup: TaskmarketWalletSetup,
            enable_taskmarket: bool,
        ) -> Result<TaskmarketSnapshot, String> {
            let (_g, rt, mut ctrl) = self.open_tm_locked(false, None, false).await?;
            let snap = pack_tm::setup_wallet_in(&mut ctrl, &rt.data_dir, setup, enable_taskmarket)?;
            self.emit_tm_updated("Taskmarket wallet configured.");
            Ok(snap)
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
            pack_tm::fetch_wallet_balance_for(&ctrl, &rt, via_tor).await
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
                ctrl.accept_legal_bundle(
                    s_err(ctrl.build_adapter(0))?.as_ref(),
                    confirmed_by_human,
                )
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
            let res = pack_tm::run_tap_action_on(&mut ctrl, action).await?;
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
            let art = pack_tm::stage_file_on(
                &mut ctrl,
                &rt.data_dir,
                task_id,
                &source_path,
                role,
                scrub_metadata,
                extra,
            )?;
            self.emit_tm_updated(format!("Staged Taskmarket deliverable {}.", art.file_name));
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
                if g.meta.service_generation != expected_gen
                    || g.meta.policy_epoch != expected_epoch
                {
                    return Err(
                        "Session or security posture changed during confirmation; action was not executed."
                            .into(),
                    );
                }
                if !g.is_presence_authorized(
                    self.owner_principal_id,
                    &self.device_id,
                    presence,
                    true,
                ) {
                    return Err(
                        "Fresh verified OS owner presence is required before signing Taskmarket actions."
                            .into(),
                    );
                }
            }
            let spend_policy = self.door_gateway_spend_policy();
            let (_g, _, mut ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
            let exec = pack_tm::approve_and_execute_op_on(
                &mut ctrl,
                op_id,
                artifact_id.as_deref(),
                &spend_policy,
            )
            .await?;
            self.emit_tm_updated(format!(
                "Taskmarket action {:?}: {:?}",
                exec.kind, exec.phase
            ));
            Ok(exec)
        }

        pub async fn taskmarket_cancel_op(
            &self,
            op_id: Uuid,
        ) -> Result<TaskmarketOperation, String> {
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
            let op = pack_tm::resume_op(&mut ctrl, op_id).await?;
            self.emit_tm_updated(format!("Taskmarket status · {:?}", op.phase));
            Ok(op)
        }

        pub async fn taskmarket_reconcile_all(
            &self,
            via_tor: bool,
        ) -> Result<Vec<TaskmarketOperation>, String> {
            let (_g, _, mut ctrl) = self.open_tm_locked(true, Some(via_tor), false).await?;
            let result = pack_tm::reconcile_all_ops_on(&mut ctrl).await;
            match &result {
                Ok(ops) if ops.is_empty() => {}
                Ok(_) => self.emit_tm_updated("Checked pending Taskmarket operations."),
                Err(_) => self.emit_tm_updated("Some Taskmarket operations still need review."),
            }
            result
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
            let (draft, op) = pack_tm::draft_and_prepare_task_on(
                &mut ctrl,
                &rt.data_dir,
                input,
                fee_ceiling_micro_usd,
                terms,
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
}
