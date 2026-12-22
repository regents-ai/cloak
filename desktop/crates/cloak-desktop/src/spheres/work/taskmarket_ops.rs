//! End-to-end GPUI Taskmarket workbench state and async action handlers.
//!
//! All durable writes, wallet key reuse, legal acceptance, Visa TAP, 500 MB deliverable staging,
//! owner-presence approval/execution, and `GET /api/intents` reconciliation run through
//! `DesktopService` under monotonic generation tokens (`WorkAsyncSlot`) and `spawn_guarded` /
//! `spawn_owner_presence_op`.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;

use cloak_core::spend_guard::parse_usd_to_micro;
use cloak_core::taskmarket::{
    CombinedLegalDocument, DraftTaskRequestInput, LegalStatusSummary, MarketEvent, OpKind, OpPhase,
    PrepareOpRequest, QuarantinedSubmissionReport, TASKMARKET_NETWORKS, TapStatusSummary,
    TaskmarketConfigPatch, TaskmarketSnapshot, WalletBalanceSummary, WorkspaceDeliverableCandidate,
};
use cloak_core::vault::WalletKind;
use cloak_desktop_service::{
    DesktopService, PresenceEvidence, ServiceError, TaskmarketTapAction, TaskmarketWalletSetup,
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute, WorkSubRoute};
use cloak_ui_kit::{BreakUiMode, Format, InputCap};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use serde_json::{Value, json};
use uuid::Uuid;

use super::schema::WorkTabId;
use super::shell::app_shell::{
    WorkAsyncSlot, capped_field, read_textarea_opt, read_trimmed_opt, spawn_path_picker, vs,
};
use super::state::{Cx, WorkWorkbenchView};
use crate::spheres::shared_integration::spawn_owner_presence_op;
use crate::state::spawn_guarded;

#[derive(Debug, Clone)]
pub(crate) struct TaskmarketSubmissionRow {
    pub submission_id: String,
    pub worker_address: Option<String>,
    pub status: String,
    pub reference_code: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskmarketQueueItem {
    pub title: String,
    pub detail: String,
    pub task_id: Option<String>,
}

#[derive(Default)]
pub(crate) struct TaskmarketWorkbenchState {
    pub snapshot: Option<TaskmarketSnapshot>,
    pub snapshot_loaded: bool,
    pub cloak_wallets: Vec<(WalletKind, String)>,
    pub balance: Option<WalletBalanceSummary>,
    pub legal_status: Option<LegalStatusSummary>,
    pub legal_doc: Option<CombinedLegalDocument>,
    pub legal_confirmed: bool,
    pub tap_status: Option<TapStatusSummary>,
    pub workspace_task_id: Option<String>,
    pub workspace_files: Vec<WorkspaceDeliverableCandidate>,
    // One selected revision per task and source path. Prepared operations own their frozen IDs.
    selected_artifacts: BTreeMap<(String, PathBuf), String>,
    pub submissions_task_id: Option<String>,
    pub submissions: Vec<TaskmarketSubmissionRow>,
    pub quarantined_report: Option<QuarantinedSubmissionReport>,
    pub action_queue: Vec<TaskmarketQueueItem>,
    pub recent_events: Vec<MarketEvent>,
    pub op_slot: WorkAsyncSlot,
    pub presence_busy: bool,
    pub show_setup: bool,
    pub show_legal_text: bool,
    pub show_post_task: bool,
    pub show_submissions: bool,
    pub show_queue_events: bool,
    pub focused_op_id: Option<Uuid>,
    pub import_key_input: Option<Entity<InputState>>,
    pub withdraw_addr_input: Option<Entity<InputState>>,
    pub withdraw_usd_input: Option<Entity<InputState>>,
    pub bid_usd_input: Option<Entity<InputState>>,
    pub pitch_note_input: Option<Entity<InputState>>,
    pub post_title_input: Option<Entity<InputState>>,
    pub post_desc_input: Option<Entity<TextareaState>>,
    pub post_tags_input: Option<Entity<InputState>>,
    pub post_reward_input: Option<Entity<InputState>>,
    pub post_private_terms_input: Option<Entity<InputState>>,
    pub post_mode: &'static str,
    pub post_terms: &'static str,
}

impl TaskmarketWorkbenchState {
    pub(crate) fn cancel(&mut self) {
        self.op_slot.cancel();
        self.presence_busy = false;
        self.import_key_input = None;
    }

    pub(crate) fn clear_on_lock(&mut self) {
        let next_gen = self.op_slot.cancel();
        *self = Self {
            op_slot: WorkAsyncSlot::new(next_gen),
            show_setup: self.show_setup,
            show_post_task: self.show_post_task,
            show_submissions: self.show_submissions,
            show_queue_events: self.show_queue_events,
            post_mode: self.post_mode,
            post_terms: self.post_terms,
            ..Self::default()
        };
    }

    pub(crate) fn active_chain_id(&self) -> u64 {
        self.snapshot.as_ref().map_or(8453, |s| s.config.chain_id)
    }

    pub(super) fn selected_artifact_ids(&self, task_id: &str) -> Vec<String> {
        self.selected_artifacts
            .iter()
            .filter(|((id, _), _)| id.as_str() == task_id)
            .map(|(_, id)| id.clone())
            .collect()
    }

    pub(super) fn unselect_artifact(&mut self, artifact_id: &str) {
        self.selected_artifacts
            .retain(|_, id| id.as_str() != artifact_id);
    }

    pub(crate) fn wallet_configured(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.wallet_status.configured)
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.config.enabled)
    }

    pub(crate) fn has_legal_receipt(&self) -> bool {
        self.legal_status
            .as_ref()
            .is_some_and(|l| l.accepted || l.has_local_receipt)
            || self.snapshot.as_ref().is_some_and(|s| s.has_legal_receipt)
    }

    pub(crate) fn needs_onboarding(&self) -> bool {
        !self.wallet_configured() || !self.is_enabled()
    }

    pub(crate) fn effective_post_mode(&self) -> &'static str {
        if self.post_mode.is_empty() {
            "bounty"
        } else {
            self.post_mode
        }
    }

    pub(crate) fn effective_post_terms(&self) -> &'static str {
        if self.post_terms.is_empty() {
            "standard"
        } else {
            self.post_terms
        }
    }
}

fn json_items<'a>(val: &'a Value, keys: &[&str]) -> &'a [Value] {
    keys.iter()
        .find_map(|k| val.get(*k)?.as_array())
        .or_else(|| val.as_array())
        .map_or(&[], Vec::as_slice)
}

fn parse_submission_rows(val: &Value) -> Vec<TaskmarketSubmissionRow> {
    json_items(val, &["submissions"])
        .iter()
        .filter_map(|item| {
            Some(TaskmarketSubmissionRow {
                submission_id: vs(item, &["submissionId", "id"])?,
                worker_address: vs(item, &["workerAddress", "worker"]),
                status: vs(item, &["status"]).unwrap_or_else(|| "submitted".into()),
                reference_code: vs(item, &["referenceCode"]),
            })
        })
        .collect()
}

fn parse_action_queue_items(val: &Value) -> Vec<TaskmarketQueueItem> {
    json_items(val, &["items", "actions", "pendingActions"])
        .iter()
        .take(25)
        .map(|item| {
            let kind =
                vs(item, &["action", "kind", "type"]).unwrap_or_else(|| "Pending action".into());
            let task_id = vs(item, &["taskId", "task_id"]);
            let detail = vs(item, &["reason", "summary", "status"])
                .unwrap_or_else(|| "Awaiting action on Taskmarket".into());
            let title = match &task_id {
                Some(tid) => format!("{kind} · {tid}"),
                None => kind,
            };
            TaskmarketQueueItem {
                title,
                detail,
                task_id,
            }
        })
        .collect()
}

pub(crate) fn op_phase_label(phase: OpPhase) -> &'static str {
    match phase {
        OpPhase::Prepared => "Awaiting approval",
        OpPhase::Approved => "Approved",
        OpPhase::ChallengeRequested => "Challenge requested",
        OpPhase::PaymentSigned => "Payment signed",
        OpPhase::Dispatched => "Dispatched",
        OpPhase::Reconciling => "Reconciling",
        OpPhase::Completed => "Completed",
        OpPhase::Failed => "Failed",
        OpPhase::Cancelled => "Cancelled",
    }
}

pub(crate) fn chain_display_name(chain_id: u64) -> &'static str {
    TASKMARKET_NETWORKS
        .iter()
        .find(|n| n.chain_id == chain_id)
        .map_or("Unknown chain", |n| n.display_name)
}

pub(super) fn prep_req(
    kind: OpKind,
    task_id: Option<String>,
    body: Value,
    fee_ceiling_micro_usd: u64,
) -> PrepareOpRequest {
    PrepareOpRequest {
        kind,
        task_id,
        worker_address: None,
        submission_id: None,
        artifact_id: None,
        artifact_ids: Vec::new(),
        body,
        escrow_micro_usd: 0,
        fee_ceiling_micro_usd,
    }
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

impl WorkWorkbenchView {
    pub(crate) fn ensure_taskmarket_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.active_tab != WorkTabId::Taskmarket || self.session.read(cx).locked {
            return;
        }
        if self.tm.wb.withdraw_addr_input.is_none() && self.tm.wb.show_setup {
            self.tm.wb.withdraw_addr_input = Some(capped_field(
                w,
                cx,
                "0x… withdrawal destination address",
                96,
            ));
            self.tm.wb.withdraw_usd_input = Some(capped_field(w, cx, "Amount USD (e.g. 5.00)", 24));
        }
        if self.tm.wb.bid_usd_input.is_none() {
            self.tm.wb.bid_usd_input = Some(capped_field(w, cx, "Bid USD (e.g. 10.00)", 24));
            self.tm.wb.pitch_note_input =
                Some(capped_field(w, cx, "Short pitch or submission note", 480));
        }
        if self.tm.wb.post_title_input.is_none() && self.tm.wb.show_post_task {
            self.tm.wb.post_title_input = Some(capped_field(w, cx, "Task title", 140));
            self.tm.wb.post_desc_input = Some(cx.new(|cx| {
                TextareaState::new(w, cx)
                    .soft_wrap(true)
                    .rows(4)
                    .placeholder("Describe deliverables, format, and acceptance checks…")
            }));
            self.tm.wb.post_tags_input = Some(capped_field(
                w,
                cx,
                "Tags (e.g. video, research, json)",
                180,
            ));
            self.tm.wb.post_reward_input = Some(capped_field(w, cx, "Reward USD (e.g. 25.00)", 24));
            self.tm.wb.post_private_terms_input = Some(capped_field(
                w,
                cx,
                "Optional private terms to block (comma-separated)",
                240,
            ));
        }
    }

    fn spawn_tm_service_op<T: Send + 'static>(
        &mut self,
        via_tor: bool,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.session.read(cx).locked
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || self.tm.wb.presence_busy
        {
            return;
        }
        let op_gen = self.tm.wb.op_slot.cancel();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.tm.wb.op_slot.abort, None),
            move |view, cx| view.work_guard(op_gen, via_tor, cx),
            work,
            move |view, result, cx| {
                if view.tm.wb.op_slot.gen_id != op_gen {
                    return;
                }
                view.tm.wb.op_slot.finish();
                match result {
                    Ok(value) => apply(view, value, cx),
                    Err(e) => view.fail(e, cx),
                }
                cx.notify();
            },
        );
        self.tm.wb.op_slot.busy = started;
        cx.notify();
    }

    fn spawn_tm_snap_op<T: Send + 'static, Fut>(
        &mut self,
        use_tor: bool,
        work: impl FnOnce(DesktopService, bool) -> Fut + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) where
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let svc = self.service.clone();
        let via_tor = use_tor && self.taskmarket_via_tor;
        self.spawn_tm_service_op(
            via_tor,
            async move {
                let res = work(svc.clone(), via_tor).await?;
                let snap = svc.taskmarket_snapshot_readonly()?;
                Ok((res, snap))
            },
            move |view, (res, snap), cx| {
                view.tm.wb.snapshot = Some(snap);
                apply(view, res, cx);
            },
            cx,
        );
    }

    pub(crate) fn refresh_taskmarket_workbench(&mut self, force: bool, cx: &mut Cx) {
        if self.session.read(cx).locked
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || (self.tm.wb.snapshot_loaded && !force)
            || self.tm.wb.op_slot.busy
            || self.tm.wb.presence_busy
        {
            return;
        }
        let svc = self.service.clone();
        let handle = svc.runtime_bridge().handle();
        let sel_id = self.selected_row(cx).map(|r| r.id);
        self.spawn_tm_service_op(
            false,
            async move {
                handle
                    .spawn_blocking(move || {
                        let snap = svc.taskmarket_snapshot_readonly()?;
                        let wallets = svc.taskmarket_available_cloak_wallets();
                        let ws_files = sel_id
                            .as_deref()
                            .and_then(|id| svc.taskmarket_scan_workspace(id).ok())
                            .unwrap_or_default();
                        Ok((snap, wallets, sel_id, ws_files))
                    })
                    .await
                    .map_err(|e| e.to_string())?
            },
            |view, (snap, wallets, scanned_id, ws_files), _| {
                let first_load = !view.tm.wb.snapshot_loaded;
                view.tm.wb.snapshot = Some(snap);
                view.tm.wb.snapshot_loaded = true;
                view.tm.wb.cloak_wallets = wallets;
                if let Some(tid) = scanned_id {
                    view.tm.wb.workspace_task_id = Some(tid);
                    view.tm.wb.workspace_files = ws_files;
                }
                if first_load && view.tm.wb.needs_onboarding() {
                    view.tm.wb.show_setup = true;
                }
            },
            cx,
        );
    }

    pub(super) fn tm_toggle_import_key(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.tm.wb.import_key_input.take().is_none() {
            self.tm.wb.import_key_input = Some(cx.new(|cx| {
                InputCap::capped_input(w, cx, "0x… 64-hex private key (sealed locally)", 140)
                    .masked(true)
            }));
        }
        cx.notify();
    }

    pub(crate) fn tm_setup_wallet(&mut self, setup: TaskmarketWalletSetup, cx: &mut Cx) {
        let svc = self.service.clone();
        self.spawn_tm_service_op(
            false,
            async move { svc.taskmarket_setup_wallet(setup, true).await },
            |view, snap, cx| {
                view.tm.wb.import_key_input = None;
                let addr = snap
                    .wallet_status
                    .wallet_address
                    .clone()
                    .unwrap_or_else(|| "configured".into());
                view.tm.wb.snapshot = Some(snap);
                view.tm.wb.snapshot_loaded = true;
                view.succeed(format!("Taskmarket wallet ready ({addr}) and enabled."), cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_import_wallet_from_input(&mut self, cx: &mut Cx) {
        if self.tm.wb.import_key_input.is_none() {
            return;
        }
        let key = read_trimmed_opt(&self.tm.wb.import_key_input, cx);
        if key.is_empty() {
            return self.fail("Paste a 64-hex private key to import.", cx);
        }
        self.tm_setup_wallet(TaskmarketWalletSetup::ImportHex(key), cx);
    }

    pub(crate) fn tm_update_config(
        &mut self,
        patch: TaskmarketConfigPatch,
        msg: &'static str,
        cx: &mut Cx,
    ) {
        let svc = self.service.clone();
        self.spawn_tm_service_op(
            false,
            async move { svc.taskmarket_update_config(patch).await },
            move |view, snap, cx| {
                view.tm.wb.snapshot = Some(snap);
                view.tm.wb.snapshot_loaded = true;
                view.tm.wb.balance = None;
                view.tm.wb.tap_status = None;
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_refresh_balance(&mut self, cx: &mut Cx) {
        let (svc, via_tor) = (self.service.clone(), self.taskmarket_via_tor);
        self.spawn_tm_service_op(
            via_tor,
            async move { svc.taskmarket_wallet_balance(via_tor).await },
            |view, bal, cx| {
                let msg = format!(
                    "Taskmarket balance: {} {} ({})",
                    Format::usd_micros(bal.stable_micro_usd),
                    bal.stable_symbol,
                    chain_display_name(bal.chain_id)
                );
                view.tm.wb.balance = Some(bal);
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_pin_withdrawal(&mut self, cx: &mut Cx) {
        let addr = read_trimmed_opt(&self.tm.wb.withdraw_addr_input, cx);
        if addr.is_empty() {
            return self.fail("Enter a 0x withdrawal address to pin.", cx);
        }
        let (chain_id, svc) = (self.tm.wb.active_chain_id(), self.service.clone());
        self.spawn_tm_service_op(
            false,
            async move { svc.taskmarket_pin_withdrawal(chain_id, addr).await },
            |view, snap, cx| {
                view.tm.wb.snapshot = Some(snap);
                view.succeed("Pinned Taskmarket withdrawal address locally.", cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_prepare_withdraw(&mut self, cx: &mut Cx) {
        let addr = read_trimmed_opt(&self.tm.wb.withdraw_addr_input, cx);
        let usd = read_trimmed_opt(&self.tm.wb.withdraw_usd_input, cx);
        let Some(micros) = parse_usd_to_micro(&usd).filter(|&v| v > 0) else {
            return self.fail("Enter a valid positive USD withdrawal amount.", cx);
        };
        let to = if !addr.is_empty() {
            addr
        } else {
            let cid = self.tm.wb.active_chain_id();
            self.tm
                .wb
                .snapshot
                .as_ref()
                .and_then(|s| s.config.withdrawal_pins.get(&cid))
                .map(|p| p.pinned_address.clone())
                .unwrap_or_default()
        };
        if to.is_empty() {
            return self.fail("Pin or enter a destination 0x address first.", cx);
        }
        let body = json!({ "to": to, "amountMicroUsd": micros });
        self.tm_prepare_op(prep_req(OpKind::Withdraw, None, body, 25_000), cx);
    }

    pub(crate) fn tm_load_legal(&mut self, cx: &mut Cx) {
        let (svc, via_tor) = (self.service.clone(), self.taskmarket_via_tor);
        self.spawn_tm_service_op(
            via_tor,
            async move {
                let doc = svc.taskmarket_legal_documents(via_tor).await?;
                let status = svc.taskmarket_legal_status(via_tor).await.ok();
                Ok((doc, status))
            },
            |view, (doc, status), cx| {
                view.tm.wb.show_legal_text = true;
                view.tm.wb.legal_doc = Some(doc);
                if let Some(st) = status {
                    view.tm.wb.legal_status = Some(st);
                }
                view.succeed("Loaded Taskmarket legal bundle for review.", cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_accept_legal(&mut self, cx: &mut Cx) {
        if !self.tm.wb.legal_confirmed {
            return self.fail(
                "Check the confirmation box after reviewing the Taskmarket legal terms.",
                cx,
            );
        }
        self.spawn_tm_snap_op(
            true,
            |svc, via_tor| async move { svc.taskmarket_legal_accept(via_tor, true).await },
            |view, st, cx| {
                view.tm.wb.legal_status = Some(st);
                view.tm.wb.show_legal_text = false;
                view.succeed("Accepted Taskmarket legal terms with your wallet.", cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_run_tap(&mut self, action: TaskmarketTapAction, cx: &mut Cx) {
        let (svc, via_tor) = (self.service.clone(), self.taskmarket_via_tor);
        self.spawn_tm_service_op(
            via_tor,
            async move { svc.taskmarket_tap_action(action, via_tor).await },
            |view, tap, cx| {
                view.tm.tap_ready = tap.ready_to_sign;
                view.tm.tap_pending = tap.pending_session.is_some() && !tap.ready_to_sign;
                if let Some(h) = &mut view.tm.active_handoff {
                    h.tap_ready = tap.ready_to_sign;
                }
                let msg = if tap.ready_to_sign {
                    "Visa TAP is verified and ready to sign on Tempo.".to_owned()
                } else if let Some(s) = &tap.pending_session {
                    format!("Visa TAP enrolment status: {}", s.status)
                } else if let Some(err) = &tap.error {
                    format!("Visa TAP check: {err}")
                } else {
                    "Visa TAP status refreshed.".to_owned()
                };
                view.tm.wb.tap_status = Some(tap);
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_open_visa_cli(&mut self, w: &mut Window, cx: &mut Cx) {
        self.select_tab(WorkTabId::Visa, w, cx);
    }

    pub(crate) fn tm_open_private_funds_deposit(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.navigate_with_return(
                    "Work → Taskmarket",
                    CloakDestination::Work {
                        sub: WorkSubRoute::Taskmarket,
                        item_id: None,
                    },
                    CloakDestination::PrivateFunds {
                        sub: PrivateFundsSubRoute::Overview,
                    },
                    w,
                    cx,
                );
            });
        }
    }

    pub(crate) fn tm_scan_workspace(&mut self, task_id: String, cx: &mut Cx) {
        let svc = self.service.clone();
        let handle = svc.runtime_bridge().handle();
        let tid = task_id.clone();
        self.spawn_tm_service_op(
            false,
            async move {
                handle
                    .spawn_blocking(move || svc.taskmarket_scan_workspace(&tid))
                    .await
                    .map_err(|e| e.to_string())?
            },
            move |view, files, cx| {
                let msg = format!(
                    "Found {} in the isolated workspace.",
                    Format::plural(files.len(), "deliverable file", "deliverable files")
                );
                view.tm.wb.workspace_task_id = Some(task_id);
                view.tm.wb.workspace_files = files;
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_pick_and_stage_file(&mut self, task_id: String, cx: &mut Cx) {
        if self.session.read(cx).locked
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || self.tm.wb.presence_busy
        {
            return;
        }
        let op_gen = self.tm.wb.op_slot.cancel();
        let opts = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select deliverable file to check & stage (up to 500 MB)".into()),
        };
        let started = spawn_path_picker(
            self,
            cx,
            &self.service,
            &self.tm.wb.op_slot.abort,
            opts,
            move |view, cx| view.work_guard(op_gen, false, cx),
            move |view, picked, cx| {
                if view.tm.wb.op_slot.gen_id != op_gen {
                    return;
                }
                view.tm.wb.op_slot.finish();
                match picked {
                    Ok(Some(path)) => view.tm_stage_file(task_id, path, cx),
                    Ok(None) => {}
                    Err(()) => view.fail("Could not open the file picker.", cx),
                }
            },
        );
        self.tm.wb.op_slot.busy = started;
        cx.notify();
    }

    pub(crate) fn tm_stage_file(&mut self, task_id: String, source_path: PathBuf, cx: &mut Cx) {
        let tid = task_id.clone();
        let source = (task_id.clone(), source_path.clone());
        // A failed or cancelled replacement must never leave the old bytes selected.
        self.tm.wb.selected_artifacts.remove(&source);
        self.spawn_tm_snap_op(
            false,
            move |svc, _| async move {
                let art = svc
                    .taskmarket_stage_file(&tid, source_path, "final", true)
                    .await?;
                let files = svc.taskmarket_scan_workspace(&tid).unwrap_or_default();
                Ok((art, files))
            },
            move |view, (art, files), cx| {
                view.tm.wb.workspace_task_id = Some(task_id);
                view.tm.wb.workspace_files = files;
                if art.leak_scan.secret_count > 0 || !art.leak_scan.private_term_hits.is_empty() {
                    view.fail(
                        format!(
                            "Privacy Shield blocked {}. Remove sensitive content and stage again.",
                            art.file_name
                        ),
                        cx,
                    );
                } else if !art.check_report.passed {
                    view.fail(
                        format!("Deliverable checks failed for {}.", art.file_name),
                        cx,
                    );
                } else {
                    view.tm
                        .wb
                        .selected_artifacts
                        .insert(source, art.artifact_id);
                    view.succeed(format!("Checked and selected {}.", art.file_name), cx);
                }
            },
            cx,
        );
    }

    pub(crate) fn tm_prepare_op(&mut self, req: PrepareOpRequest, cx: &mut Cx) {
        self.spawn_tm_snap_op(
            false,
            move |svc, _| async move { svc.taskmarket_prepare_op(req).await },
            |view, op, cx| {
                view.tm.wb.focused_op_id = Some(op.op_id);
                view.succeed(
                    format!(
                        "Prepared {} — review below and approve with Owner Presence.",
                        op.approval_summary
                    ),
                    cx,
                );
            },
            cx,
        );
    }

    pub(crate) fn tm_prepare_submit_work(&mut self, task_id: String, cx: &mut Cx) {
        let artifact_ids = self.tm.wb.selected_artifact_ids(&task_id);
        if artifact_ids.is_empty() {
            return self.fail("Stage at least one clean deliverable file first.", cx);
        }
        let note = read_trimmed_opt(&self.tm.wb.pitch_note_input, cx);
        let body = if note.is_empty() {
            json!({})
        } else {
            json!({ "summary": note })
        };
        let mut req = prep_req(OpKind::SubmitWork, Some(task_id), body, 50_000);
        req.artifact_id = artifact_ids.first().cloned();
        req.artifact_ids = artifact_ids;
        self.tm_prepare_op(req, cx);
    }

    pub(crate) fn tm_prepare_bid(&mut self, task_id: String, cx: &mut Cx) {
        let usd = read_trimmed_opt(&self.tm.wb.bid_usd_input, cx);
        let Some(price) = parse_usd_to_micro(&usd).filter(|&v| v > 0) else {
            return self.fail("Enter a positive USD bid amount first.", cx);
        };
        let note = read_trimmed_opt(&self.tm.wb.pitch_note_input, cx);
        let body = json!({ "priceMicroUsd": price, "proposal": note });
        self.tm_prepare_op(prep_req(OpKind::SubmitBid, Some(task_id), body, 25_000), cx);
    }

    pub(crate) fn tm_prepare_pitch(&mut self, task_id: String, cx: &mut Cx) {
        let pitch = read_trimmed_opt(&self.tm.wb.pitch_note_input, cx);
        if pitch.is_empty() {
            return self.fail(
                "Enter a short pitch before preparing a pitch submission.",
                cx,
            );
        }
        let body = json!({ "pitch": pitch });
        self.tm_prepare_op(
            prep_req(OpKind::SubmitPitch, Some(task_id), body, 25_000),
            cx,
        );
    }

    pub(crate) fn tm_approve_and_execute_op(
        &mut self,
        op_id: Uuid,
        artifact_id: Option<String>,
        summary: String,
        cx: &mut Cx,
    ) {
        if self.tm.wb.presence_busy
            || self.tm.wb.op_slot.busy
            || self.break_ui_mode(cx) != BreakUiMode::Normal
        {
            return;
        }
        let sess = self.session.read(cx).clone();
        if sess.locked {
            return self.fail("Unlock Cloak before approving Taskmarket actions.", cx);
        }
        if !self.is_network_allowed(&sess) {
            return self.fail(
                "Switch to Cloud allowed with Offline Session off before executing.",
                cx,
            );
        }
        let (sgen, epoch, via_tor) = (
            sess.service_generation,
            sess.policy_epoch,
            self.taskmarket_via_tor,
        );
        let op_gen = self.tm.wb.op_slot.cancel();
        self.tm.wb.presence_busy = true;
        let prompt = format!("Confirm it is you to execute Taskmarket action: {summary}");
        spawn_owner_presence_op(
            cx,
            &self.service,
            prompt,
            (sgen, epoch, via_tor),
            move |view, err, _, cx| {
                if view.tm.wb.op_slot.gen_id == op_gen {
                    view.tm.wb.presence_busy = false;
                    view.fail(err, cx);
                }
            },
            move |view, valid, cx| {
                if view.tm.wb.op_slot.gen_id != op_gen {
                    return false;
                }
                if valid.is_none() {
                    view.tm.wb.presence_busy = false;
                    view.fail(
                        "Session or privacy posture changed during confirmation; action was not executed.",
                        cx,
                    );
                    return false;
                }
                view.tm.wb.op_slot.busy = true;
                view.succeed("Owner verified — executing Taskmarket action…", cx);
                true
            },
            move |svc: DesktopService, presence: PresenceEvidence| {
                svc.runtime_bridge().handle().block_on(async move {
                    let op = svc
                        .taskmarket_approve_and_execute_op(
                            op_id,
                            artifact_id,
                            via_tor,
                            &presence,
                            sgen,
                            epoch,
                        )
                        .await
                        .map_err(ServiceError::ExecutionBlocked)?;
                    let snap = svc
                        .taskmarket_snapshot_readonly()
                        .map_err(ServiceError::ExecutionBlocked)?;
                    Ok((op, snap))
                })
            },
            move |view, res, _, cx| {
                if view.tm.wb.op_slot.gen_id != op_gen {
                    return;
                }
                view.tm.wb.presence_busy = false;
                view.tm.wb.op_slot.finish();
                match res {
                    Ok((op, snap)) => {
                        view.tm.wb.snapshot = Some(snap);
                        let msg = op.user_message.clone().unwrap_or_else(|| {
                            format!("{:?} — {}", op.kind, op_phase_label(op.phase))
                        });
                        if op.phase == OpPhase::Failed {
                            view.fail(op.last_error.unwrap_or(msg), cx);
                        } else {
                            view.succeed(msg, cx);
                        }
                    }
                    Err(e) => view.fail(e.to_string(), cx),
                }
            },
        );
    }

    pub(crate) fn tm_cancel_op(&mut self, op_id: Uuid, cx: &mut Cx) {
        self.spawn_tm_snap_op(
            false,
            move |svc, _| async move { svc.taskmarket_cancel_op(op_id).await },
            |view, op, cx| view.succeed(format!("Cancelled {:?}.", op.kind), cx),
            cx,
        );
    }

    pub(crate) fn tm_reconcile_op(&mut self, op_id: Uuid, cx: &mut Cx) {
        self.spawn_tm_snap_op(
            true,
            move |svc, via_tor| async move { svc.taskmarket_reconcile_op(op_id, via_tor).await },
            |view, op, cx| {
                view.succeed(
                    format!("Reconciled {:?}: {}.", op.kind, op_phase_label(op.phase)),
                    cx,
                );
            },
            cx,
        );
    }

    pub(crate) fn tm_reconcile_all_ops(&mut self, cx: &mut Cx) {
        self.spawn_tm_snap_op(
            true,
            |svc, via_tor| async move { svc.taskmarket_reconcile_all(via_tor).await },
            |view, ops, cx| {
                let msg = if ops.is_empty() {
                    "No Taskmarket operations awaiting reconciliation.".into()
                } else {
                    format!(
                        "Reconciled {} via GET /api/intents.",
                        Format::plural(ops.len(), "Taskmarket operation", "Taskmarket operations")
                    )
                };
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_load_submissions(&mut self, task_id: String, cx: &mut Cx) {
        let (svc, via_tor, tid) = (
            self.service.clone(),
            self.taskmarket_via_tor,
            task_id.clone(),
        );
        self.spawn_tm_service_op(
            via_tor,
            async move { svc.taskmarket_list_submissions(&tid, via_tor).await },
            move |view, raw, cx| {
                let rows = parse_submission_rows(&raw);
                let msg = format!(
                    "Loaded {} for this task.",
                    Format::plural(rows.len(), "submission", "submissions")
                );
                view.tm.wb.show_submissions = true;
                view.tm.wb.submissions_task_id = Some(task_id);
                view.tm.wb.submissions = rows;
                view.tm.wb.quarantined_report = None;
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_inspect_submission(
        &mut self,
        task_id: String,
        submission_id: String,
        cx: &mut Cx,
    ) {
        let (svc, via_tor) = (self.service.clone(), self.taskmarket_via_tor);
        self.spawn_tm_service_op(
            via_tor,
            async move {
                svc.taskmarket_inspect_submission(&task_id, &submission_id, via_tor)
                    .await
            },
            |view, rep, cx| {
                let msg = format!(
                    "Quarantined review: {} file(s), hashes {}, checks {}, risk {}.",
                    rep.files.len(),
                    Format::pick(rep.all_hashes_matched, "matched", "mismatch"),
                    Format::pick(rep.all_checks_passed, "passed", "failed"),
                    rep.safety_risk_level
                );
                view.tm.wb.quarantined_report = Some(rep);
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_load_action_queue(&mut self, cx: &mut Cx) {
        let (svc, via_tor) = (self.service.clone(), self.taskmarket_via_tor);
        self.spawn_tm_service_op(
            via_tor,
            async move { svc.taskmarket_action_queue(via_tor).await },
            |view, raw, cx| {
                let items = parse_action_queue_items(&raw);
                let msg = format!(
                    "Action queue: {}.",
                    Format::plural(items.len(), "item", "items")
                );
                view.tm.wb.show_queue_events = true;
                view.tm.wb.action_queue = items;
                view.succeed(msg, cx);
            },
            cx,
        );
    }

    pub(crate) fn tm_poll_events(&mut self, cx: &mut Cx) {
        let tracked: Vec<String> = self.selected_row(cx).map(|r| r.id).into_iter().collect();
        self.spawn_tm_snap_op(
            true,
            move |svc, via_tor| async move { svc.taskmarket_poll_events(tracked, via_tor).await },
            |view, added, cx| {
                view.tm.wb.show_queue_events = true;
                if let Some(snap) = &view.tm.wb.snapshot {
                    view.tm.wb.recent_events = snap.events.iter().rev().take(20).cloned().collect();
                }
                view.succeed(
                    format!(
                        "Polled Taskmarket events ({} new).",
                        Format::plural(added.len(), "event", "events")
                    ),
                    cx,
                );
            },
            cx,
        );
    }

    pub(crate) fn tm_draft_and_prepare_task(&mut self, cx: &mut Cx) {
        let title = read_trimmed_opt(&self.tm.wb.post_title_input, cx);
        let description = read_textarea_opt(&self.tm.wb.post_desc_input, cx);
        let reward_raw = read_trimmed_opt(&self.tm.wb.post_reward_input, cx);
        if title.is_empty() || description.is_empty() {
            return self.fail("Enter a task title and description first.", cx);
        }
        let Some(reward_micro_usd) = parse_usd_to_micro(&reward_raw).filter(|&v| v > 0) else {
            return self.fail("Enter a positive USD reward amount (e.g. 25.00).", cx);
        };
        let tags = split_csv(&read_trimmed_opt(&self.tm.wb.post_tags_input, cx));
        let extra_terms = split_csv(&read_trimmed_opt(&self.tm.wb.post_private_terms_input, cx));
        let input = DraftTaskRequestInput {
            title,
            description,
            tags,
            reward_micro_usd,
            duration_secs: 86_400 * 3,
            chain_id: Some(self.tm.wb.active_chain_id()),
            mode: Some(self.tm.wb.effective_post_mode().to_owned()),
            terms_preset: Some(self.tm.wb.effective_post_terms().to_owned()),
            checks: Vec::new(),
            attachments: Vec::new(),
            clean_room_id: None,
            private_holdout_checks: Vec::new(),
            holdout_pass_threshold_pct: None,
            mode_extra: None,
        };
        self.spawn_tm_snap_op(
            false,
            move |svc, _| async move {
                svc.taskmarket_draft_and_prepare_task(input, 50_000, extra_terms)
                    .await
            },
            |view, (draft, op), cx| {
                if let Some(op) = op {
                    view.tm.wb.focused_op_id = Some(op.op_id);
                    view.tm.wb.show_post_task = false;
                    view.succeed(
                        format!(
                            "Disclosure scan clean — prepared task request \"{}\" for Owner Presence approval.",
                            draft.title
                        ),
                        cx,
                    );
                } else {
                    view.fail(
                        format!(
                            "Draft blocked by Disclosure Firewall ({} secret(s), {} private-term match(es)).",
                            draft.disclosure_scan.secret_count,
                            draft.disclosure_scan.private_term_hits.len()
                        ),
                        cx,
                    );
                }
            },
            cx,
        );
    }
}
