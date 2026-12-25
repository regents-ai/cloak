//! `Work -> Taskmarket` thin GPUI shell backed by `cloak-pack-work-markets`.

#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::render_view_blocks_with_slots;
#[cfg(feature = "pack-work-markets")]
use super::state::TaskDetailIntent::{Inspect, IsolatedChat};
#[cfg(feature = "pack-work-markets")]
use super::state::{Cx, WorkWorkbenchView};
#[cfg(feature = "pack-work-markets")]
use super::taskmarket_ops::prep_req;
#[cfg(feature = "pack-work-markets")]
use crate::spheres::settings::{SettingsAnchor, cloud_settings_anchor};
#[cfg(feature = "pack-work-markets")]
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
#[cfg(feature = "pack-work-markets")]
use crate::state::AppSession;
#[cfg(all(test, feature = "pack-work-markets"))]
use cloak_core::taskmarket::task_link_target;
#[cfg(feature = "pack-work-markets")]
use cloak_core::taskmarket::{
    OpKind, TASKMARKET_TEMPO_CHAIN_ID, TaskmarketConfigPatch, is_tap_supported_chain,
};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    ExecutionBackendDescriptor, HostIsolatedCheckAvailability, host_isolated_check_availability,
};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::{TaskmarketTapAction, TaskmarketWalletSetup};
#[cfg(feature = "pack-work-markets")]
pub(crate) use cloak_pack_work_markets::taskmarket::{brief_expects_video, extract_task_lookup};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::taskmarket_view::{
    SLOT_IMPORT_KEY, SLOT_POST_FORM, SLOT_WITHDRAW_BAR, SLOT_WORKER_BAR, TaskmarketViewInput,
    TmCmd, TmHandoffRef, TmHighlightedRef, TmSelectedRef, build_taskmarket_blocks,
};
#[cfg(all(test, feature = "pack-work-markets"))]
use cloak_pack_work_markets::{catalog::format_expiry_short, taskmarket::TaskLookup};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{
    BreakUiMode,
    Btn::{self, Ghost},
    UiSurface,
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::input::{Input, Textarea};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::prelude::FluentBuilder as _;
#[cfg(feature = "pack-work-markets")]
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use serde_json::json;
#[cfg(feature = "pack-work-markets")]
use std::path::PathBuf;

#[cfg(feature = "pack-work-markets")]
pub(crate) struct TaskmarketAgentHandoff {
    pub task_id: String,
    pub reference_code: Option<String>,
    pub tool_id: Option<String>,
    pub tool_name: String,
    pub workspace_path: PathBuf,
    pub shell_command: Option<String>,
    pub prompt_seed: String,
    pub is_gui: bool,
    pub wired: bool,
    pub requires_tap: bool,
    pub tap_ready: bool,
    pub free_submission: bool,
    pub expects_video: bool,
}

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    fn open_tm_external_url(&self, id: &'static str, url: String, w: &mut Window, cx: &mut App) {
        open_external_url_confirm_dialog(&self.service, self.window_id.clone(), id, url, w, cx);
    }

    fn dispatch_tm_cmd(&mut self, cmd: TmCmd, w: &mut Window, cx: &mut Cx) {
        use TmCmd::*;
        match cmd {
            RetryLookup => self.retry_taskmarket_lookup(cx),
            OpenSettings => {
                let off = self.session.read(cx).offline_session_enforced;
                self.open_global_settings(cloud_settings_anchor(off), w, cx);
            }
            UseDirectLookup => self.use_direct_and_retry_lookup(cx),
            DismissLookup => self.dismiss_taskmarket_lookup(cx),
            RetryDetail => self.retry_pending_taskmarket_detail(w, cx),
            RefreshSnap => self.refresh_taskmarket_workbench(true, cx),
            ToggleSetup => {
                self.tm.wb.show_setup = !self.tm.wb.show_setup;
                self.tm.wb.import_key_input = None;
                cx.notify();
            }
            CreateWallet => crate::spheres::shared_integration::choose_new_wallet_backup(
                &self.service,
                &self.window_id,
                "Taskmarket wallet",
                w,
                cx,
                |view, backup, cx| {
                    view.tm_setup_wallet(TaskmarketWalletSetup::CreateDedicated(backup), cx)
                },
            ),
            ReuseWallet(k) => self.tm_setup_wallet(TaskmarketWalletSetup::ReuseCloak(k), cx),
            ToggleImportKey => self.tm_toggle_import_key(w, cx),
            SelectChain(cid) => self.tm_update_config(
                TaskmarketConfigPatch {
                    chain_id: Some(cid),
                    ..TaskmarketConfigPatch::default()
                },
                "Switched Taskmarket network.",
                cx,
            ),
            ToggleEnable(next) => self.tm_update_config(
                TaskmarketConfigPatch {
                    enabled: Some(next),
                    ..TaskmarketConfigPatch::default()
                },
                if next {
                    "Taskmarket enabled."
                } else {
                    "Taskmarket disabled."
                },
                cx,
            ),
            TogglePause(next) => self.tm_update_config(
                TaskmarketConfigPatch {
                    paused: Some(next),
                    ..TaskmarketConfigPatch::default()
                },
                if next {
                    "Taskmarket paused."
                } else {
                    "Taskmarket resumed."
                },
                cx,
            ),
            LoadLegal => self.tm_load_legal(cx),
            AcceptLegal => self.tm_accept_legal(cx),
            ToggleLegalConfirm => {
                self.tm.wb.legal_confirmed = !self.tm.wb.legal_confirmed;
                cx.notify();
            }
            TapStatus => self.tm_run_tap(
                TaskmarketTapAction::Status {
                    refresh_remote: true,
                },
                cx,
            ),
            TapEnrol => self.tm_run_tap(TaskmarketTapAction::Enrol, cx),
            TapPoll(session_id) => self.tm_run_tap(TaskmarketTapAction::Poll { session_id }, cx),
            TapRemoveKey => self.tm_run_tap(TaskmarketTapAction::RemoveKey, cx),
            TestMicroVm => self.tm_test_microvm(cx),
            OpenRuntimePacks => self.open_global_settings(SettingsAnchor::RuntimePacks, w, cx),
            OpenVisaTab => self.tm_open_visa_cli(w, cx),
            OpenExternal(id, url) => self.open_tm_external_url(id, url, w, cx),
            RefreshBalance => self.tm_refresh_balance(cx),
            OpenPrivateFunds => self.tm_open_private_funds_deposit(w, cx),
            LaunchIsolatedDraft => self.launch_selected_taskmarket_draft(w, cx),
            RefreshTools => self.refresh_taskmarket_tools(true, cx),
            AssignAgent(tool) => {
                if let Some(row) = self.selected_row(cx) {
                    self.assign_taskmarket_to_agent(row, tool, w, cx);
                }
            }
            CopyText(text) => self.copy_taskmarket_text(&text, cx),
            ConnectAgent => self.connect_taskmarket_agent(w, cx),
            ScanWorkspace(tid) => self.tm_scan_workspace(tid, cx),
            PickFile(tid) => self.tm_pick_and_stage_file(tid, cx),
            PrepareSubmit(tid) => self.tm_prepare_submit_work(tid, cx),
            UnselectArtifact(id) => {
                self.tm.wb.unselect_artifact(&id);
                cx.notify();
            }
            StageFile(tid, path) => self.tm_stage_file(tid, PathBuf::from(path), cx),
            PrepareSettle(tid) => self.tm_prepare_op(
                prep_req(OpKind::SettleTask, Some(tid), json!({}), 25_000),
                cx,
            ),
            PrepareRefund(tid) => self.tm_prepare_op(
                prep_req(OpKind::RefundExpired, Some(tid), json!({}), 25_000),
                cx,
            ),
            InspectSub(tid, sid) => self.tm_inspect_submission(tid, sid, cx),
            AcceptSub(tid, sid, worker) => {
                let mut req = prep_req(
                    OpKind::AcceptSubmission,
                    Some(tid),
                    json!({ "submissionId": sid }),
                    25_000,
                );
                req.worker_address = worker;
                req.submission_id = Some(sid);
                self.tm_prepare_op(req, cx);
            }
            RejectSub(tid, sid) => {
                let mut req = prep_req(
                    OpKind::RejectSubmission,
                    Some(tid),
                    json!({ "submissionId": sid }),
                    25_000,
                );
                req.submission_id = Some(sid);
                self.tm_prepare_op(req, cx);
            }
            ApproveOp(oid, aid, sum) => self.tm_approve_and_execute_op(oid, aid, sum, cx),
            CancelOp(oid) => self.tm_cancel_op(oid, cx),
            ReconcileOp(oid) => self.tm_reconcile_op(oid, cx),
            TogglePostTask => {
                self.tm.wb.show_post_task = !self.tm.wb.show_post_task;
                cx.notify();
            }
            LoadActionQueue => self.tm_load_action_queue(cx),
            PollEvents => self.tm_poll_events(cx),
            LookupTask(tid) => self.run_taskmarket_lookup_or_queue(tid, cx),
            LoadHighlighted => self.load_highlighted_tasks(cx),
            OpenHighlighted(ix, chat) => {
                if let Some(row) = self.tm.highlighted_rows.get(ix).cloned() {
                    let intent = if chat { IsolatedChat } else { Inspect };
                    self.open_taskmarket_row(row, intent, w, cx);
                }
            }
            ReconcileAll => self.batch_reconcile_active_tab(cx),
        }
    }

    pub(crate) fn render_taskmarket_panel_body(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let (tm, wb) = (&self.tm, &self.tm.wb);
        let preview = self.break_ui_mode(cx) != BreakUiMode::Normal;
        let blocked = preview || s.locked || !self.is_network_allowed(s);
        let op_busy = preview || wb.op_slot.busy || wb.presence_busy;
        let sel = self.selected_row(cx);
        let staged_ids = sel
            .as_ref()
            .map(|r| wb.selected_artifact_ids(&r.id))
            .unwrap_or_default();
        let ws_files = sel
            .as_ref()
            .filter(|r| wb.workspace_task_id.as_deref() == Some(r.id.as_str()))
            .map_or(&[][..], |_| wb.workspace_files.as_slice());
        let show_subs = wb.show_submissions
            && sel
                .as_ref()
                .is_some_and(|r| wb.submissions_task_id.as_deref() == Some(r.id.as_str()));
        let handoff = sel
            .as_ref()
            .and_then(|row| tm.handoff_for(row, s.locked))
            .map(|h| TmHandoffRef {
                tool_id: h.tool_id.as_deref(),
                tool_name: &h.tool_name,
                workspace_path: &h.workspace_path,
                shell_command: h.shell_command.as_deref(),
                prompt_seed: &h.prompt_seed,
                preview: h.preview(),
                wired: h.wired,
                requires_tap: h.requires_tap,
                tap_ready: h.tap_ready,
            });
        let active_chain_id = wb.active_chain_id();
        let hl_summary = tm.highlighted_summary(active_chain_id);
        let highlighted: Vec<_> = tm
            .highlighted_rows
            .iter()
            .map(|hl| TmHighlightedRef {
                title: &hl.title,
                subtitle: &hl.subtitle,
                value: hl.formatted_value(),
                flagged_untrusted: hl.flagged_untrusted,
            })
            .collect();
        let guest_avail = self
            .data_dir()
            .map(|d| host_isolated_check_availability(&d))
            .unwrap_or_else(|| {
                HostIsolatedCheckAvailability::UnsupportedHost(
                    "Profile data directory unavailable.".into(),
                )
            });
        let microvm_ready = guest_avail.is_ready();
        let microvm_needs_pack = matches!(
            guest_avail,
            HostIsolatedCheckAvailability::SupportedNeedsPack
        );
        let microvm_verified = wb.microvm_last_verified_ms.is_some();
        let microvm_detail = if let Some(err) = wb.microvm_last_error.as_deref() {
            format!("Last check failed: {err}")
        } else if let Some(ms) = wb.microvm_last_verified_ms {
            format!(
                "Verified ({ms} ms) · {} · NIC-less 512 MiB disposable Linux sandbox.",
                ExecutionBackendDescriptor::current().display_name
            )
        } else if microvm_ready {
            format!(
                "Ready · {} · NIC-less disposable Linux sandbox (starts on demand).",
                ExecutionBackendDescriptor::current().display_name
            )
        } else {
            guest_avail
                .unavailable_message()
                .unwrap_or_else(|| "Isolated Linux MicroVM is unavailable on this host.".into())
        };
        let inp = TaskmarketViewInput {
            locked: s.locked,
            preview,
            net_allowed: self.is_network_allowed(s),
            blocked,
            op_busy,
            refresh_busy: self.refresh_busy,
            aux_busy: tm.aux.busy,
            tools_loaded: tm.tools_loaded,
            tap_ready: tm.tap_ready,
            tap_pending: tm.tap_pending,
            pending_lookup_query: tm.pending_lookup_query.as_deref(),
            lookup_hint: self.taskmarket_lookup_hint(s),
            highlighted_partial_error: tm.highlighted_partial_error.as_deref(),
            detail_retry: tm
                .pending_detail_retry
                .as_ref()
                .map(|r| (r.row.id.as_str(), r.error.as_str())),
            snapshot: wb.snapshot.as_ref(),
            cloak_wallets: &wb.cloak_wallets,
            active_chain_id,
            wallet_configured: wb.wallet_configured(),
            is_enabled: wb.is_enabled(),
            has_legal_receipt: wb.has_legal_receipt(),
            needs_onboarding: wb.needs_onboarding(),
            show_setup: wb.show_setup,
            has_import_key_input: wb.import_key_input.is_some(),
            has_withdraw_inputs: wb.withdraw_addr_input.is_some()
                && wb.withdraw_usd_input.is_some(),
            legal_doc: wb.legal_doc.as_ref(),
            show_legal_text: wb.show_legal_text,
            legal_confirmed: wb.legal_confirmed,
            tap_status: wb.tap_status.as_ref(),
            balance: wb.balance.as_ref(),
            selected: sel.as_ref().map(|r| TmSelectedRef {
                id: &r.id,
                flagged_untrusted: r.flagged_untrusted,
                public_brief: r.public_brief.as_ref(),
            }),
            assignment_hint: tm.assignment_hint(sel.as_ref(), s.locked),
            detected_tools: &tm.detected_tools,
            handoff,
            selected_artifact_ids: &staged_ids,
            workspace_files: ws_files,
            show_submissions: show_subs,
            submissions: &wb.submissions,
            quarantined_report: wb.quarantined_report.as_ref(),
            focused_op_id: wb.focused_op_id,
            show_post_task: wb.show_post_task,
            has_post_inputs: wb.post_title_input.is_some()
                && wb.post_desc_input.is_some()
                && wb.post_tags_input.is_some()
                && wb.post_reward_input.is_some()
                && wb.post_private_terms_input.is_some(),
            show_queue_events: wb.show_queue_events,
            action_queue: &wb.action_queue,
            recent_events: &wb.recent_events,
            highlighted_summary: &hl_summary,
            highlighted: &highlighted,
            microvm_ready,
            microvm_needs_pack,
            microvm_verified,
            microvm_busy: wb.microvm_busy,
            microvm_detail: &microvm_detail,
        };
        let blocks = build_taskmarket_blocks(&inp);
        let dis = s.locked || op_busy;
        let wallet_cfg = wb.wallet_configured();
        let imp_in = wb.import_key_input.clone();
        let wd_in = wb
            .withdraw_addr_input
            .clone()
            .zip(wb.withdraw_usd_input.clone());
        let bid_in = wb.bid_usd_input.clone();
        let pitch_in = wb.pitch_note_input.clone();
        let sel_write_blocked = sel.as_ref().is_some_and(|r| {
            r.flagged_untrusted
                || r.public_brief.as_ref().is_some_and(|b| {
                    b.is_expired() || b.is_closed_or_inactive() || b.is_wrong_chain(active_chain_id)
                })
        });
        let sel_id = sel.as_ref().map(|r| (r.id.clone(), sel_write_blocked));
        let post_mode = wb.effective_post_mode();
        let post_require_tap = wb.post_require_tap;
        let post_tap_chain_ok = is_tap_supported_chain(active_chain_id);
        let post_tap_ready =
            wb.tap_status.as_ref().is_some_and(|t| t.ready_to_sign) || tm.tap_ready;
        let post_ins = (
            wb.post_title_input.clone(),
            wb.post_desc_input.clone(),
            wb.post_tags_input.clone(),
            wb.post_reward_input.clone(),
            wb.post_private_terms_input.clone(),
        );
        render_view_blocks_with_slots(
            blocks,
            Self::dispatch_tm_cmd,
            move |slot, cx| match slot {
                SLOT_IMPORT_KEY => imp_in.as_ref().map(|inp| {
                    UiSurface::bar()
                        .px_3()
                        .py_1()
                        .child(UiSurface::flex_input("tm-import-key-input", 180., inp, dis))
                        .child(Btn::v_primary(
                            "tm-import-key-submit",
                            "Seal Key",
                            dis,
                            Self::tm_import_wallet_from_input,
                            cx,
                        ))
                        .into_any_element()
                }),
                SLOT_WITHDRAW_BAR => wd_in.as_ref().map(|(addr_inp, usd_inp)| {
                    UiSurface::bar()
                        .px_3()
                        .py_1()
                        .child(UiSurface::flex_input(
                            "tm-withdraw-addr",
                            160.,
                            addr_inp,
                            dis,
                        ))
                        .child(UiSurface::flex_input("tm-withdraw-usd", 100., usd_inp, dis))
                        .child(Btn::view(
                            "tm-pin-withdrawal",
                            "Pin Address",
                            Ghost,
                            dis,
                            Self::tm_pin_withdrawal,
                            cx,
                        ))
                        .child(Btn::view(
                            "tm-prepare-withdraw",
                            "Prepare Withdraw",
                            Ghost,
                            dis || !wallet_cfg,
                            Self::tm_prepare_withdraw,
                            cx,
                        ))
                        .into_any_element()
                }),
                SLOT_WORKER_BAR => sel_id.as_ref().map(|(tid, flagged)| {
                    let flagged_dis = dis || *flagged;
                    let (t1, t2, t3, t4) = (tid.clone(), tid.clone(), tid.clone(), tid.clone());
                    UiSurface::bar()
                        .px_3()
                        .py_1()
                        .when_some(bid_in.clone(), |el, inp| {
                            el.child(UiSurface::flex_input("tm-bid-usd-input", 110., &inp, dis))
                        })
                        .when_some(pitch_in.clone(), |el, inp| {
                            el.child(UiSurface::flex_input(
                                "tm-pitch-note-input",
                                150.,
                                &inp,
                                dis,
                            ))
                        })
                        .child(Btn::view(
                            "tm-prepare-claim",
                            "Prepare Claim",
                            Ghost,
                            flagged_dis,
                            move |v: &mut Self, cx| {
                                v.tm_prepare_op(
                                    prep_req(
                                        OpKind::ClaimTask,
                                        Some(t1.clone()),
                                        json!({}),
                                        25_000,
                                    ),
                                    cx,
                                )
                            },
                            cx,
                        ))
                        .child(Btn::view(
                            "tm-prepare-bid",
                            "Prepare Bid",
                            Ghost,
                            flagged_dis,
                            move |v: &mut Self, cx| v.tm_prepare_bid(t2.clone(), cx),
                            cx,
                        ))
                        .child(Btn::view(
                            "tm-prepare-pitch",
                            "Prepare Pitch",
                            Ghost,
                            flagged_dis,
                            move |v: &mut Self, cx| v.tm_prepare_pitch(t3.clone(), cx),
                            cx,
                        ))
                        .child(Btn::view(
                            "tm-load-subs",
                            "Submissions",
                            Ghost,
                            blocked || op_busy,
                            move |v: &mut Self, cx| v.tm_load_submissions(t4.clone(), cx),
                            cx,
                        ))
                        .into_any_element()
                }),
                SLOT_POST_FORM => {
                    let (Some(ti), Some(di), Some(tgi), Some(ri), Some(pi)) = &post_ins else {
                        return None;
                    };
                    let modes = UiSurface::bar().px_3().py_1().children(
                        ["bounty", "claim", "auction", "pitch"].iter().map(|&m| {
                            Btn::v_choice(
                                format!("tm-post-mode-{m}"),
                                m,
                                post_mode == m,
                                move |v, cx| {
                                    v.tm.wb.post_mode = m;
                                    cx.notify();
                                },
                                cx,
                            )
                        }),
                    );
                    let tap_row = if post_tap_chain_ok {
                        let tap_note = if post_tap_ready {
                            concat!(
                                "Visa TAP verified · RFC 9421 signing attaches on Create Request. ",
                                "Escrow funds from OUSD wallet ($0 card check is identity only)."
                            )
                        } else {
                            concat!(
                                "Optional: require TAP-verified workers. Verify Visa TAP in ",
                                "Setup & Wallet to attach RFC 9421 signing."
                            )
                        };
                        UiSurface::col()
                            .gap_1()
                            .child(UiSurface::bar().child(Btn::v_toggle(
                                "tm-post-require-tap",
                                if post_require_tap {
                                    "Require Visa TAP workers: On"
                                } else {
                                    "Require Visa TAP workers: Off"
                                },
                                post_require_tap,
                                |v, cx| {
                                    v.tm.wb.post_require_tap = !v.tm.wb.post_require_tap;
                                    cx.notify();
                                },
                                cx,
                            )))
                            .child(UiSurface::quiet(tap_note, cx))
                    } else {
                        UiSurface::bar()
                            .child(UiSurface::quiet(
                                "Visa TAP worker gating runs on Tempo networks (4217 / 42431).",
                                cx,
                            ))
                            .child(Btn::view(
                                "tm-post-switch-tempo",
                                "Switch to Tempo",
                                Ghost,
                                dis,
                                |v, cx| {
                                    v.tm_update_config(
                                        TaskmarketConfigPatch {
                                            chain_id: Some(TASKMARKET_TEMPO_CHAIN_ID),
                                            ..TaskmarketConfigPatch::default()
                                        },
                                        "Switched Taskmarket network to Tempo Mainnet.",
                                        cx,
                                    );
                                },
                                cx,
                            ))
                    };
                    Some(
                        UiSurface::col()
                            .px_3()
                            .py_2()
                            .child(Input::new(ti).id("tm-post-title"))
                            .child(div().id("tm-post-desc").child(Textarea::new(di)))
                            .child(
                                UiSurface::bar()
                                    .child(UiSurface::flex_input("tm-post-tags", 140., tgi, false))
                                    .child(UiSurface::flex_input(
                                        "tm-post-reward",
                                        120.,
                                        ri,
                                        false,
                                    )),
                            )
                            .child(Input::new(pi).id("tm-post-private-terms"))
                            .child(modes)
                            .child(tap_row)
                            .child(UiSurface::bar().child(Btn::v_primary(
                                "tm-draft-prepare-task",
                                "Validate & Prepare Create Task",
                                dis || !wallet_cfg,
                                Self::tm_draft_and_prepare_task,
                                cx,
                            )))
                            .into_any_element(),
                    )
                }
                _ => None,
            },
            cx,
        )
    }
}

#[cfg(not(feature = "pack-work-markets"))]
impl super::state::WorkWorkbenchView {
    pub(crate) fn render_taskmarket_panel_body(
        &self,
        _s: &crate::state::AppSession,
        cx: &mut super::state::Cx,
    ) -> gpui_kit::Div {
        use cloak_ui_kit::{EmptyState, UiSurface};
        use gpui_kit::*;
        UiSurface::col().child(
            UiSurface::card("taskmarket-pack-disabled", cx).child(
                EmptyState::new(
                    "taskmarket-pack-disabled-empty",
                    "Work Markets Pack Not Installed",
                    "Taskmarket requires the Work Markets pack.",
                )
                .render(cx),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        TaskLookup, brief_expects_video, extract_task_lookup, format_expiry_short, task_link_target,
    };
    use cloak_core::taskmarket::{TASKMARKET_PROD_BASE_URL, TASKMARKET_TESTNET_BASE_URL};

    const ID: &str = "0x3355c6c7e4e48397645376045440d3777f35eb6c15516067c53e5083e37049b6";
    const URL: &str = "https://taskmarket.dev/tasks/0x3355c6c7e4e48397645376045440d3777f35eb6c15516067c53e5083e37049b6";
    const CODE: &str = "TSK-TGQWSNYY";

    #[test]
    fn pasted_links_take_priority_and_round_trip_through_the_strict_validator() {
        for input in [
            URL.to_owned(),
            format!("https://taskmarket.dev/tasks/{}", ID.to_uppercase()),
            format!("https://www.taskmarket.dev/tasks/{ID}/submissions?sort=latest#entry"),
            format!("taskmarket.dev/tasks/{ID}."),
            format!("($200 OUSD · {URL})"),
            format!(
                "Calling all animators! {CODE}\nMake a video for $200 OUSD. Apply here: {URL}."
            ),
            format!("[{CODE}]({URL}/brief/)"),
        ] {
            let lookup = extract_task_lookup(&input).unwrap();
            assert_eq!(lookup.canonical_input(), URL, "{input}");
            assert_eq!(lookup.display_label(), ID);
            assert!(lookup.matches_row(&ID.to_uppercase(), None));
            assert_eq!(
                task_link_target(&lookup.canonical_input()),
                Some((TASKMARKET_PROD_BASE_URL, ID.into()))
            );
        }
    }

    #[test]
    fn bare_hex_does_not_pin_an_origin() {
        for input in [ID.to_owned(), ID.to_uppercase(), format!("Look up <{ID}>.")] {
            assert!(matches!(extract_task_lookup(&input),
                Some(TaskLookup::DirectId { id, link_base: None, canonical_url: None }) if id == ID));
        }
    }

    #[test]
    fn short_codes_match_exactly_and_preserve_a_link_origin() {
        for input in [
            "tsk-tgqwsnyy",
            "New $200 OUSD bounty!\nEnter now (TSK-TGQWSNYY).",
        ] {
            let lookup = extract_task_lookup(input).unwrap();
            assert_eq!(lookup.canonical_input(), CODE);
            assert!(lookup.matches_row(ID, Some("tsk-tgqwsnyy")));
            assert!(!lookup.matches_row(ID, Some("TSK-TGQWSNYYX")));
            assert!(!lookup.matches_row(ID, None));
        }
        for (host, base) in [
            ("taskmarket.dev", TASKMARKET_PROD_BASE_URL),
            (
                "testnet-market.daydreams.systems",
                TASKMARKET_TESTNET_BASE_URL,
            ),
        ] {
            let url = format!("https://{host}/tasks/{CODE}");
            let lookup = extract_task_lookup(&url).unwrap();
            assert_eq!(lookup.canonical_input(), url);
            assert!(
                matches!(lookup, TaskLookup::ReferenceCode { code, link_base: Some(b) } if b == base && code == CODE)
            );
        }
    }

    #[test]
    fn unrelated_text_and_unsafe_links_are_not_lookups() {
        for input in [
            format!("http://taskmarket.dev/tasks/{ID}"),
            format!("https://evil.com/tasks/{ID}"),
            format!("https://foo@taskmarket.dev/tasks/{ID}"),
            format!("https://taskmarket.dev:443/tasks/{ID}"),
            format!("{URL}/garbage"),
            format!("{URL}/entries/extra"),
            "animate podcast".into(),
            "TSK-123".into(),
            "TSK-123456789012345678901".into(),
            "TSK-🦀".into(),
            ID[..65].to_owned(),
        ] {
            assert!(extract_task_lookup(&input).is_none(), "{input}");
        }
    }

    #[test]
    fn video_and_expiry_hints() {
        assert!(brief_expects_video("Submit a 1920×1080 .MP4 with audio"));
        assert!(brief_expects_video("Provide a horizontal video"));
        assert!(!brief_expects_video("Write a podcast transcript"));
        for (seconds, expected) in [
            (-1, "Expired"),
            (0, "Expired"),
            (59, "<1m left"),
            (720, "12m left"),
            (18_001, "5h left"),
            (345_600, "4d left"),
        ] {
            assert_eq!(format_expiry_short(seconds), expected);
        }
    }
}
