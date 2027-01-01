//! Window-local Visa setup, screened work, local drafting, and owner-confirmed submissions.

#[cfg(feature = "pack-work-markets")]
use super::pick;
#[cfg(feature = "pack-work-markets")]
use super::schema::{VisaDraft, VisaLocalResult, WorkTabId, visa_local_action};
#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkPosture, render_view_blocks_with_slots,
    work_subview_visible,
};
#[cfg(feature = "pack-work-markets")]
use super::state::WorkWorkbenchView;
#[cfg(feature = "pack-work-markets")]
use super::visa_512::{
    ExtendedInputs, ExtendedVisaState, listing_note, mount_extended_inputs, op_waiting,
    valid_external_url,
};
#[cfg(feature = "pack-work-markets")]
use crate::spheres::settings::SettingsAnchor;
#[cfg(feature = "pack-work-markets")]
use crate::state::{AppSession, GuardToken, spawn_guarded};
#[cfg(feature = "pack-work-markets")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-work-markets")]
use cloak_core::visa::{self, ActionSpec, Brief, Command, Command::*, Request};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::DesktopService;
#[cfg(all(test, feature = "pack-work-markets"))]
use cloak_pack_work_markets::visa::next_step;
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::visa::{
    VisaAccount, VisaAction, VisaAction::*, VisaConfirm, VisaNavTarget, VisaOutcome, VisaPage,
    VisaRuntimeState, VisaSnapshot, format_ousd, format_plain_ousd, is_static_visa_url, online_cmd,
    parse_ousd_micros, timestamp,
};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::visa_view::{
    SLOT_BRIEF_SCROLL, SLOT_CAMPAIGN_FORM, SLOT_CARD_PAY_FORM, SLOT_DRAFT_TEXTAREA,
    SLOT_EVENT_FILTER, SLOT_EVENTS_VLIST, SLOT_FILTER_BAR, SLOT_LISTINGS_VLIST, SLOT_PAYOUT_EDITOR,
    SLOT_SAVED_DRAFTS_VLIST, SLOT_SEARCH_BAR, VisaCmd, VisaPendingLink, VisaViewInput,
    build_visa_blocks,
};
#[cfg(feature = "pack-work-markets")]
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, CloudSubRoute, WorkSubRoute};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, Btn, EmptyState, Format, InputCap, NoticeTone as NT,
    PostureBanner, Row, UiSurface as Ui, VirtualList,
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, WeakEntity, Window, WindowId, px,
};
#[cfg(feature = "pack-work-markets")]
use std::path::PathBuf;
#[cfg(feature = "pack-work-markets")]
use std::rc::Rc;
#[cfg(feature = "pack-work-markets")]
use std::sync::Arc;
#[cfg(feature = "pack-work-markets")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "pack-work-markets")]
use std::time::Instant;
#[cfg(feature = "pack-work-markets")]
use uuid::Uuid;

#[cfg(feature = "pack-work-markets")]
fn live_online(service: &DesktopService, tok: GuardToken) -> bool {
    service.snapshot().is_ok_and(|s| {
        WorkPosture::from_snapshot(&s).is_online()
            && s.service_generation == tok.service_gen
            && s.policy_epoch == tok.policy_epoch
    })
}

#[cfg(feature = "pack-work-markets")]
pub(super) struct VisaInputs {
    fields: [Entity<InputState>; 4], // 0: search, 1: filter, 2: event_filter, 3: payout
    draft: Entity<TextareaState>,
    pub(super) ext: ExtendedInputs,
}

#[cfg(feature = "pack-work-markets")]
#[derive(Default)]
pub(super) struct VisaUi {
    pub(super) page: VisaPage,
    pub(super) inputs: Option<VisaInputs>,
    pub(super) snapshot: Option<VisaSnapshot>,
    pub(super) selected: Option<VisaDraft>,
    active_proposal_id: Option<String>,
    payout_target: Option<Uuid>,
    pub(super) ext: ExtendedVisaState,
    free_only: bool,
    terms_ok: bool,
    disclosure_ok: bool,
    pub(super) confirm: Option<VisaConfirm>,
    pub(super) pending_url: Option<(String, LinkSource)>,
    review_clean: Option<bool>,
    pub(super) error: Option<String>,
    notice: Option<String>,
    show_choices: bool,
    show_fp: bool,
    details: bool,
}

#[cfg(feature = "pack-work-markets")]
pub(super) enum LinkSource {
    Static,
    External,
    Handoff {
        agent: Option<String>,
        operation: Option<Uuid>,
        epoch: u64,
        issued: Instant,
    },
}

#[cfg(feature = "pack-work-markets")]
enum Reply {
    Snapshot(Box<VisaSnapshot>),
    Local(VisaLocalResult),
    Composed { task_id: String, prompt: String },
}

#[cfg(feature = "pack-work-markets")]
#[derive(Default)]
pub(super) struct RunArgs {
    pub(super) operation: Option<Uuid>,
    pub(super) proposal: Option<String>,
    pub(super) replacement: Option<VisaDraft>,
    pub(super) stage_paths: Option<Vec<PathBuf>>,
    pub(super) payout_text: Option<String>,
    pub(super) extra: Option<ActionSpec>,
    pub(super) os_prompt: Option<String>,
}

#[cfg(feature = "pack-work-markets")]
pub(super) type Cx<'a> = Context<'a, VisaPanelView>;

#[cfg(feature = "pack-work-markets")]
pub(super) struct VisaPanelView {
    work_view: WeakEntity<WorkWorkbenchView>,
    session: Entity<AppSession>,
    service: DesktopService,
    window_id: String,
    project_id: Option<Uuid>,
    bound_win: Option<WindowId>,
    _close: Option<gpui_kit::Subscription>,
    last_posture: (Option<GuardToken>, BreakUiMode),
    is_visible: bool,
    slot: WorkAsyncSlot,
    pub(super) busy: Option<Command>,
    pub(super) ui: VisaUi,
}

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    pub(super) fn render_visa_panel(
        &self,
        s: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = &self.window_id;
        if s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            if let Some(panel) = WindowPanelRegistry::<VisaPanelView>::get(key, cx) {
                panel.update(cx, |v, _| v.suspend(s.locked));
            }
            let reason = pick(s.locked, "Unlock to see drafts.", "Exit preview to edit.");
            let hdr = Ui::section_header("Visa", Some("Drafts stay on this device.".into()), cx);
            return Ui::col()
                .child(hdr)
                .child(PostureBanner::new(NT::Neutral, reason).render(cx))
                .into_any_element();
        }
        let work = cx.entity();
        WindowPanelRegistry::get_or_insert(key, cx, |cx| VisaPanelView::new(self, work, cx))
            .into_any_element()
    }
}

#[cfg(feature = "pack-work-markets")]
impl Drop for VisaPanelView {
    fn drop(&mut self) {
        self.cancel_in_flight();
    }
}

#[cfg(feature = "pack-work-markets")]
impl VisaPanelView {
    fn new(work: &WorkWorkbenchView, owner: Entity<WorkWorkbenchView>, cx: &mut Cx) -> Self {
        cx.observe(&work.session, |v, _, cx| v.sync(cx)).detach();
        cx.observe(&owner, |v, _, cx| v.sync(cx)).detach();
        Self {
            work_view: owner.downgrade(),
            session: work.session.clone(),
            service: work.service.clone(),
            window_id: work.window_id.clone(),
            project_id: work.service.active_project_id_readonly(),
            last_posture: (None, BreakUiMode::Normal),
            is_visible: false,
            bound_win: None,
            _close: None,
            slot: WorkAsyncSlot::default(),
            busy: None,
            ui: VisaUi {
                terms_ok: work.service.visa_terms_accepted_readonly(),
                ..VisaUi::default()
            },
        }
    }

    fn dispatch_cmd(&mut self, cmd: VisaCmd, w: &mut Window, cx: &mut Cx) {
        match cmd {
            VisaCmd::Act(a) => self.handle(a, w, cx),
            VisaCmd::SetTerms(c) => {
                match self.service.set_visa_terms_accepted(c) {
                    Ok(saved) => (self.ui.terms_ok, self.ui.error) = (saved, None),
                    Err(e) => self.ui.error = Some(e),
                }
                self.clear_review();
                cx.notify();
            }
            VisaCmd::SetDisclosure(c) => {
                self.ui.disclosure_ok = c;
                self.clear_review();
                cx.notify();
            }
            VisaCmd::SelectDraft {
                task_id,
                proposal_id,
            } => {
                let Some(s) = &self.ui.snapshot else { return };
                let work = &s.workspace;
                let draft = work.drafts.get(&task_id).cloned().or_else(|| {
                    let l = work.results.iter().find(|l| l.task.id == task_id)?;
                    Some(VisaDraft {
                        task: l.task.clone(),
                        revision: 0,
                        text: String::new(),
                        files: Vec::new(),
                    })
                });
                if let Some(d) = draft {
                    self.select(Some(d), proposal_id, w, cx);
                }
            }
            VisaCmd::DismissProposal(id) => self.run_args(
                DismissProposal,
                RunArgs {
                    proposal: Some(id),
                    ..Default::default()
                },
                cx,
            ),
            VisaCmd::CheckOp(id) => self.run_args(
                Check,
                RunArgs {
                    operation: Some(id),
                    ..Default::default()
                },
                cx,
            ),
            VisaCmd::OpenPayout(id, rec) => {
                self.ui.payout_target = Some(id);
                let init = rec.map(format_plain_ousd).unwrap_or_default();
                if let Some(inp) = &self.ui.inputs {
                    inp.fields[3].update(cx, |p, cx| p.set_value(init, w, cx));
                }
                cx.notify();
            }
            other => {
                let _ = self.dispatch_extended_cmd(other, cx);
            }
        }
    }

    fn cancel_in_flight(&mut self) {
        // Abort this window’s worker without cancelling requests in other windows.
        self.slot.cancel();
        self.busy = None;
    }

    fn clear_review(&mut self) {
        self.ui.confirm = None;
        self.ui.pending_url = None;
        self.ui.review_clean = None;
        self.ui.notice = None;
    }

    fn suspend(&mut self, reset: bool) {
        self.cancel_in_flight();
        self.clear_review();
        self.ui.ext.clear_sensitive();
        self.ui.payout_target = None;
        self.is_visible = false;
        if reset {
            self.ui = VisaUi::default();
        }
    }

    fn visible(&self, cx: &App) -> bool {
        self.work_view.upgrade().is_some_and(|w| {
            let shell = &w.read(cx).shell;
            shell.is_alive() && work_subview_visible(shell, &self.work_view, WorkTabId::Visa, cx)
        })
    }

    fn guard(&self, cx: &App) -> Option<GuardToken> {
        let (s, mode) = (
            self.session.read(cx),
            BreakUiHarness::mode_for(&self.window_id, cx),
        );
        let posture = GuardToken::from_session(s, 0, None, false);
        if !self.is_visible || !self.visible(cx) || self.last_posture != (posture, mode) {
            return None;
        }
        GuardToken::from_session(s, self.slot.gen_id, Some("visa"), false)
    }

    fn sync(&mut self, cx: &mut Cx) {
        let (s, mode) = (
            self.session.read(cx),
            BreakUiHarness::mode_for(&self.window_id, cx),
        );
        let posture = (GuardToken::from_session(s, 0, None, false), mode);
        let vis = self.visible(cx) && !s.locked && mode == BreakUiMode::Normal;
        let next_p = if vis {
            self.service.active_project_id_readonly()
        } else {
            self.project_id
        };
        let p_chg = vis && next_p != self.project_id;
        if self.last_posture == posture && self.is_visible == vis && !p_chg {
            return;
        }
        let gen_chg = self
            .last_posture
            .0
            .is_some_and(|p| p.service_gen != s.service_generation);
        let (reset, init) = (s.locked || gen_chg || p_chg, self.last_posture.0.is_none());
        self.suspend(reset);
        (self.project_id, self.last_posture, self.is_visible) = (next_p, posture, vis);
        if vis && (reset || init) {
            self.ui.terms_ok = self.service.visa_terms_accepted_readonly();
        }
        if !self.online() {
            self.ui.disclosure_ok = false;
        }
        if vis && self.bound_win.is_some() {
            self.run(Inspect, cx);
        }
        cx.notify();
    }

    fn online(&self) -> bool {
        let cloud = self
            .last_posture
            .0
            .is_some_and(|p| !p.offline && p.profile == SecurityProfile::PrivateCloud);
        !self.service.is_fixture_mode() && cloud
    }

    fn connected(&self) -> bool {
        self.online()
            && self.ui.terms_ok
            && self
                .ui
                .snapshot
                .as_ref()
                .is_some_and(|s| s.enabled() && s.account.is_some())
    }

    fn ensure_mounted(&mut self, w: &mut Window, cx: &mut Cx) {
        let id = w.window_handle().window_id();
        if self.bound_win != Some(id) {
            self.bound_win = Some(id);
            let close = WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                id,
                cx.weak_entity(),
                cx,
                Self::cancel_in_flight,
            );
            self._close = Some(close);
            cx.observe_window_activation(w, |v, w, cx| {
                let idle = v.busy.is_none()
                    && v.ui.pending_url.is_none()
                    && v.ui.confirm.is_none()
                    && v.ui.error.is_none();
                let unready = v.ui.snapshot.as_ref().is_some_and(|s| !s.ready());
                if w.is_window_active()
                    && v.is_visible
                    && idle
                    && unready
                    && v.ui.page == VisaPage::Overview
                {
                    v.run(Inspect, cx);
                }
            })
            .detach();
        }
        self.sync(cx);
        if self.is_visible && self.ui.inputs.is_none() {
            let specs = [
                ("Search public tasks", 200),
                ("Filter by title", 128),
                ("Filter activity", 128),
                ("OUSD received (e.g. 5.25)", 24),
            ];
            let fields = specs.map(|(ph, cap)| cx.new(|cx| InputCap::capped_input(w, cx, ph, cap)));
            let draft = InputCap::capped_textarea(w, cx, "Write a local draft…", 4, 16_384);
            for inp in &fields {
                cx.subscribe(inp, |_, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
            }
            cx.subscribe(&draft, |v, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    v.clear_review();
                    cx.notify();
                }
            })
            .detach();
            let ext = mount_extended_inputs(w, cx);
            self.ui.inputs = Some(VisaInputs { fields, draft, ext });
            if self.ui.snapshot.is_none() && self.busy.is_none() {
                self.run(Inspect, cx);
            }
        }
    }

    pub(super) fn allowed(&self, cmd: Command) -> bool {
        if matches!(cmd, State | Inspect | Review | Compose) {
            return true;
        }
        if self.service.has_external_readonly_host() || (online_cmd(cmd) && !self.online()) {
            return false;
        }
        let ready = self.ui.snapshot.as_ref().is_some_and(VisaSnapshot::ready);
        match cmd {
            Enable => ready && self.ui.terms_ok && self.ui.disclosure_ok,
            Connect => {
                ready
                    && self.ui.terms_ok
                    && self.ui.snapshot.as_ref().is_some_and(VisaSnapshot::enabled)
            }
            Refresh | Find | IncludeAll | Submit | Check | Settle | PostCampaign
            | CheckCampaign | CampaignStatus | ManageCampaign | CardPay | CheckCardPay
            | CardCheckoutResult | CancelPayment => ready && self.connected(),
            _ => true,
        }
    }

    fn run(&mut self, cmd: Command, cx: &mut Cx) {
        self.run_args(cmd, RunArgs::default(), cx);
    }

    pub(super) fn run_args(&mut self, cmd: Command, args: RunArgs, cx: &mut Cx) {
        if self.busy.is_some() || !self.allowed(cmd) {
            return;
        }
        let (Some(tok), Some(inputs)) = (self.guard(cx), &self.ui.inputs) else {
            return;
        };
        let (ui, snap) = (&self.ui, self.ui.snapshot.as_ref());
        let (acct, draft) = (snap.and_then(|s| s.account.as_ref()), ui.selected.as_ref());
        let payload = draft.filter(|_| matches!(cmd, ClearFiles | Submit | Compose | Stage));
        let query =
            matches!(cmd, Find | IncludeAll).then(|| inputs.fields[0].read(cx).value().to_string());
        let stage_task = payload.map(|d| d.task.clone()).or_else(|| {
            (cmd == Stage).then(|| {
                let first = args
                    .stage_paths
                    .as_ref()
                    .and_then(|p| p.first()?.file_name()?.to_str())
                    .unwrap_or("Attached files");
                Brief {
                    id: Uuid::new_v4().to_string(),
                    title: Format::end_truncate(first, 56),
                    description: String::new(),
                    flagged: false,
                    reward: None,
                    source: None,
                    due: None,
                    review_seconds: None,
                }
            })
        });
        let req_text = match cmd {
            RecordPayout => args.payout_text,
            Stage => Some(String::new()),
            Compose => payload.map(|_| String::new()),
            _ => payload.map(|d| d.text.clone()),
        };
        let req_rev = if cmd == Stage {
            Some(payload.map_or(0, |d| d.revision))
        } else {
            payload.map(|d| d.revision)
        };
        let (project, epoch) = (self.project_id, visa::epoch());
        let compose_id = (cmd == Compose)
            .then(|| payload.map(|d| d.task.id.clone()))
            .flatten();
        let req = Request {
            project,
            profile: tok.profile,
            offline: tok.offline,
            terms: ui.terms_ok,
            command: cmd,
            epoch: Some(epoch),
            agent: acct.map(|a| a.agent.clone()),
            wallet: acct.map(|a| a.wallet.clone()),
            operation: args.operation,
            proposal_id: if cmd == Submit {
                ui.active_proposal_id.clone()
            } else {
                args.proposal
            },
            expected_policy_epoch: snap.map(|s| s.policy_epoch),
            task: stage_task,
            text: req_text,
            revision: req_rev,
            files: None,
            query,
            disclosure: (cmd == Enable && ui.disclosure_ok).then_some(1),
            extra: args.extra,
        };
        let os_prompt = args.os_prompt;
        let local = matches!(cmd, Save | Review);
        let local_draft = args
            .replacement
            .or_else(|| draft.filter(|_| local).cloned());
        let text = local.then(|| inputs.draft.read(cx).value().to_string());
        let (paths, bg, svc) = (
            args.stage_paths,
            cx.background_executor().clone(),
            self.service.clone(),
        );
        let (sgen, op) = (tok.service_gen, args.operation);
        self.clear_review();
        self.ui.error = None;
        self.slot.gen_id = self.slot.gen_id.wrapping_add(1);
        let live = Arc::new(AtomicBool::new(true));
        let cancel = live.clone();
        let abort = (
            &self.slot.abort,
            Some(Box::new(move || cancel.store(false, Ordering::Release)) as _),
        );
        let fut = async move {
            if let Some(t) = text {
                return visa_local_action(&svc, sgen, project, cmd, local_draft, t)
                    .await
                    .map(Reply::Local);
            }
            let mut req = req;
            if let Some(ps) = paths {
                let sel = bg
                    .spawn(async move { visa::read_selections_from_paths(&ps) })
                    .await;
                req.files = Some(sel.map_err(|e| e.to_string())?);
            }
            let pol = || online_cmd(cmd) && live.load(Ordering::Acquire) && live_online(&svc, tok);
            if cmd == Submit {
                svc.confirm_visa_publication(sgen).await?;
            } else if let Some(prompt) = os_prompt {
                svc.confirm_visa_action(prompt, sgen).await?;
            }
            let reply = visa::run_in(&svc.data_dir(), req, pol)
                .await
                .map_err(|e| e.to_string())?;
            let parsed: VisaSnapshot = serde_json::to_value(reply)
                .and_then(serde_json::from_value)
                .map_err(|e| e.to_string())?;
            if cmd == Compose {
                let msg = "Could not prepare the brief for local Chat.";
                let prompt = parsed.message.clone().ok_or(msg)?;
                return Ok(Reply::Composed {
                    task_id: compose_id.unwrap_or_default(),
                    prompt,
                });
            }
            Ok(Reply::Snapshot(Box::new(parsed)))
        };
        let done = move |v: &mut Self, r, cx: &mut Cx| v.finish(cmd, op, epoch, r, cx);
        let ok = spawn_guarded(self, cx, &self.service, abort, Self::guard, fut, done);
        self.busy = ok.then_some(cmd);
        if !ok {
            self.ui.error = Some("Session changed. Reload Visa.".into());
        }
        cx.notify();
    }

    fn finish(
        &mut self,
        cmd: Command,
        op: Option<Uuid>,
        epoch: u64,
        res: Result<Reply, String>,
        cx: &mut Cx,
    ) {
        self.busy = None;
        cx.notify();
        let ui = &mut self.ui;
        let active = match res {
            Err(e) => {
                if matches!(cmd, Submit | Check) {
                    ui.page = VisaPage::Activity;
                    self.run(Inspect, cx);
                }
                self.ui.error = Some(e);
                return;
            }
            Ok(Reply::Composed { task_id, prompt }) => {
                let _ = self
                    .service
                    .workspace_open_isolated_work_thread("visa", &task_id, &prompt);
                let (win_id, wk) = (self.bound_win, self.work_view.clone());
                cx.defer(move |cx| {
                    let h = win_id
                        .and_then(|id| cx.windows().into_iter().find(|h| h.window_id() == id));
                    let shell = wk.upgrade().map(|w| w.read(cx).shell.clone());
                    if let (Some(h), Some(shell)) = (h, shell) {
                        let _ = cx.update_window(h, |_, w, cx| {
                            let _ = shell.activate_work_draft_if_eligible(w, cx);
                        });
                    }
                });
                ui.notice = Some(
                    "Opened an isolated local Chat draft with only the brief. \
                     Return here to paste and review."
                        .into(),
                );
                return;
            }
            Ok(Reply::Local(mut r)) => {
                ui.selected = r.drafts.values().next().cloned();
                if cmd == Save {
                    ui.active_proposal_id = None;
                }
                if let Some(s) = &mut ui.snapshot {
                    s.workspace.drafts.append(&mut r.drafts);
                }
                ui.review_clean = (cmd == Review).then_some(true);
                ui.notice = Some(r.message);
                ui.show_choices = false;
                r.active
            }
            Ok(Reply::Snapshot(mut s)) => {
                if let Some(r) = &s.inspection {
                    let node = matches!(
                        r.state,
                        VisaRuntimeState::NodeMissing | VisaRuntimeState::NodeUnverified
                    );
                    ui.details = !r.ready && (!r.can_install || node);
                    ui.show_fp = false;
                } else {
                    s.inspection = ui.snapshot.take().and_then(|old| old.inspection);
                }
                self.finish_extended_snapshot(cmd, op, epoch, &mut s);
                let ui = &mut self.ui;
                if cmd == RecordPayout {
                    ui.payout_target = None;
                }
                if ui
                    .active_proposal_id
                    .as_ref()
                    .is_some_and(|id| !s.pending().any(|p| &p.id == id))
                {
                    ui.active_proposal_id = None;
                }
                if matches!(cmd, ClearFiles | Stage) {
                    let keep = ui
                        .selected
                        .as_ref()
                        .and_then(|d| s.workspace.drafts.get(&d.task.id))
                        .cloned();
                    let fb = (cmd == Stage)
                        .then(|| s.workspace.drafts.values().find(|d| !d.files.is_empty()))
                        .flatten()
                        .cloned();
                    ui.selected = keep.or(fb);
                }
                if matches!(cmd, Disable | Disconnect) {
                    ui.disclosure_ok = false;
                }
                if cmd == State {
                    ui.show_choices = !ui.show_choices;
                }
                ui.notice = s.message.take();
                let act = s
                    .submissions
                    .iter()
                    .filter(|o| o.outcome != VisaOutcome::Declined)
                    .map(|o| o.task.clone())
                    .collect();
                ui.snapshot = Some(*s);
                act
            }
        };
        let _ = self.work_view.update(cx, |v, cx| {
            v.visa_active_tempo_tasks = active;
            cx.notify();
        });
        if cmd == Enable {
            let has_acc = self
                .ui
                .snapshot
                .as_ref()
                .is_some_and(|s| s.account.is_some());
            self.run(pick(has_acc, Refresh, Connect), cx);
        }
    }

    fn open_url(&mut self, cx: &mut Cx) {
        let (Some((url, src)), Some(tok)) = (self.ui.pending_url.take(), self.guard(cx)) else {
            return;
        };
        let allowed = live_online(&self.service, tok);
        let valid = match src {
            LinkSource::Static => is_static_visa_url(&url),
            LinkSource::External => self
                .ui
                .snapshot
                .as_ref()
                .is_some_and(|s| valid_external_url(s, &url)),
            LinkSource::Handoff {
                agent,
                operation,
                epoch,
                issued,
            } => self.ui.snapshot.as_ref().is_some_and(|s| {
                let op_ok =
                    operation.map_or(s.setting_up || s.account.is_some(), |id| op_waiting(s, id));
                self.ui.terms_ok
                    && s.enabled()
                    && epoch == visa::epoch()
                    && issued.elapsed().as_secs() < 600
                    && s.account.as_ref().map(|a| &a.agent) == agent.as_ref()
                    && op_ok
                    && visa::valid_handoff_url(&url, s.account.is_some())
            }),
        };
        if !allowed || !valid || self.service.has_external_readonly_host() {
            self.ui.error = Some(
                "This link expired or Visa access changed. \
                 Continue setup or check the submission again."
                    .into(),
            );
        } else if !cfg!(test) && !self.service.is_fixture_mode() {
            cx.open_url(&url);
        }
    }

    fn stop(&mut self, cx: &mut Cx) {
        // The core may already have recorded a submission before interruption.
        let reconcile = matches!(self.busy, Some(Submit | Check));
        self.cancel_in_flight();
        if reconcile {
            self.ui.page = VisaPage::Activity;
            self.run(Inspect, cx);
        }
    }

    fn change_page(&mut self, page: VisaPage, w: &mut Window, cx: &mut Cx) {
        if self.ui.page != page {
            if self.busy.is_some_and(|c| online_cmd(c) || c == Review) {
                self.stop(cx);
            }
            self.clear_review();
            if page != VisaPage::CardPay {
                self.ui.ext.ephemeral_card = None;
            }
            self.ui.payout_target = None;
            self.ui.page = page;
            if let Some(i) = &self.ui.inputs {
                i.fields[1].update(cx, |f, cx| f.set_value("", w, cx));
            }
            cx.notify();
        }
    }

    fn dirty(&self, cx: &App) -> bool {
        let saved = self.ui.selected.as_ref().map_or("", |d| d.text.as_str());
        self.ui
            .inputs
            .as_ref()
            .is_some_and(|i| &*i.draft.read(cx).value() != saved)
    }

    fn reserved(&self, d: &VisaDraft, cx: &App) -> bool {
        self.work_view
            .upgrade()
            .is_some_and(|w| w.read(cx).visa_active_tempo_tasks.contains(&d.task.id))
    }

    fn can_submit(&self, cx: &App) -> bool {
        let ui = &self.ui;
        let Some((d, s)) = ui.selected.as_ref().zip(ui.snapshot.as_ref()) else {
            return false;
        };
        let prop_ok = ui.active_proposal_id.as_ref().is_none_or(|id| {
            s.pending().any(|p| {
                &p.id == id
                    && p.task_id == d.task.id
                    && p.draft_revision == d.revision
                    && s.proposal_current(p)
            })
        });
        ui.review_clean == Some(true)
            && !self.dirty(cx)
            && self.allowed(Submit)
            && s.account.as_ref().is_some_and(VisaAccount::ready_to_submit)
            && (!self.reserved(d, cx) || s.waiting(d).is_some())
            && s.workspace
                .results
                .iter()
                .any(|l| l.task == d.task && l.free())
            && prop_ok
    }

    fn select(
        &mut self,
        draft: Option<VisaDraft>,
        prop: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let dirty = self.dirty(cx);
        if self.busy.is_some() || (draft.is_some() && dirty) {
            return;
        }
        self.change_page(VisaPage::Tasks, w, cx);
        self.clear_review();
        if !dirty && let Some(i) = &self.ui.inputs {
            let txt = draft.as_ref().map(|d| d.text.clone()).unwrap_or_default();
            i.draft.update(cx, |inp, cx| inp.set_value(txt, w, cx));
        }
        (
            self.ui.selected,
            self.ui.active_proposal_id,
            self.ui.show_choices,
        ) = (draft, prop, false);
        cx.notify();
    }

    fn pick_stage_files(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy.is_some() || !self.allowed(Stage) || self.dirty(cx) {
            return;
        }
        let Some(tok) = self.guard(cx) else { return };
        let opts = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Choose files to stage for Visa draft".into()),
        };
        let picker = cx.prompt_for_paths(opts);
        cx.spawn_in(w, async move |weak, cx| {
            let res = picker.await;
            let _ = weak.update_in(cx, |v, _, cx| {
                if v.guard(cx) != Some(tok) {
                    return;
                }
                match res {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        v.run_args(
                            Stage,
                            RunArgs {
                                stage_paths: Some(paths),
                                ..Default::default()
                            },
                            cx,
                        );
                    }
                    Ok(Ok(_)) => {}
                    _ => {
                        v.ui.error =
                            Some("Couldn’t read the selection. Choose files again.".into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn navigate_shortcut(&self, target: VisaNavTarget, w: &mut Window, cx: &mut Cx) {
        let dest = match target {
            VisaNavTarget::Boundless => CloakDestination::Cloud {
                sub: CloudSubRoute::Boundless,
            },
            VisaNavTarget::Apps => CloakDestination::Apps {
                sub: AppsSubRoute::AppsAndRules,
            },
            VisaNavTarget::Taskmarket => CloakDestination::Work {
                sub: WorkSubRoute::Taskmarket,
                item_id: None,
            },
        };
        let back = CloakDestination::Work {
            sub: WorkSubRoute::Visa,
            item_id: None,
        };
        if let Ok(shell) = self.work_view.read_with(cx, |work, _| work.shell.clone()) {
            shell.navigate_with_return("Visa", back, dest, w, cx);
        }
    }

    fn boundless_balance_summary(&self, cx: &App) -> Option<String> {
        let (snap, loc) = (
            self.service.snapshot().ok()?,
            self.session.read(cx).display_locale,
        );
        let pos = snap.positions.iter().find(|p| {
            let id = p.account_id.to_ascii_lowercase();
            let sym = p.observed.display_symbol.as_deref().unwrap_or("");
            (id.contains("boundless") || id.contains("tempo") || id.contains("base"))
                && matches!(sym, "USDC" | "USDC.e")
        })?;
        Some(format!(
            "Boundless · {}",
            pos.observed.format_with_unit(loc).ok()?
        ))
    }

    fn button(&self, id: &'static str, label: &str, action: VisaAction, cx: &Cx) -> Button {
        let busy = self.busy.is_some() && !matches!(action, Stop | Page(_) | Settings | Nav(_));
        let blocked = match &action {
            Run(c) => !self.allowed(*c),
            Link(_) | ExternalUrl(_) | OpenActiveHandoff | Arm(_) | Confirm | AttachFiles => {
                self.service.has_external_readonly_host()
            }
            _ => false,
        };
        let click = cx.listener(move |v, _, w, cx| v.handle(action.clone(), w, cx));
        Btn::of(id, label.to_owned(), Btn::Ghost, busy || blocked, click)
    }

    pub(super) fn handle(&mut self, action: VisaAction, w: &mut Window, cx: &mut Cx) {
        match action {
            Run(cmd) => self.run(cmd, cx),
            Page(page) => {
                self.ui.show_choices = false;
                self.change_page(page, w, cx);
            }
            Drafts => {
                self.ui.show_choices = true;
                self.change_page(VisaPage::Tasks, w, cx);
            }
            Settings => {
                let off = self.session.read(cx).offline_session_enforced;
                let a = pick(
                    off,
                    SettingsAnchor::OfflineSession,
                    SettingsAnchor::Connections,
                );
                let _ = self
                    .work_view
                    .update(cx, |v, cx| v.open_global_settings(a, w, cx));
            }
            Nav(t) => self.navigate_shortcut(t, w, cx),
            Link(u) => {
                (self.ui.confirm, self.ui.pending_url) =
                    (None, Some((u.into(), LinkSource::Static)))
            }
            ExternalUrl(u) => {
                (self.ui.confirm, self.ui.pending_url) = (None, Some((u, LinkSource::External)))
            }
            OpenActiveHandoff => {
                if let Some(h) = &self.ui.ext.active_handoff {
                    self.ui.confirm = None;
                    self.ui.pending_url = Some((
                        h.url.clone(),
                        LinkSource::Handoff {
                            agent: h.agent.clone(),
                            operation: h.operation,
                            epoch: h.epoch,
                            issued: h.issued,
                        },
                    ));
                }
            }
            DismissActiveHandoff => self.ui.ext.active_handoff = None,
            Arm(c) => match self.validate_arm(&c, cx) {
                Ok(()) => {
                    (self.ui.pending_url, self.ui.error, self.ui.confirm) = (None, None, Some(c))
                }
                Err(err) => self.ui.error = Some(err),
            },
            Confirm => match self.ui.confirm.take() {
                Some(VisaConfirm::Disconnect) => self.run(Disconnect, cx),
                Some(VisaConfirm::ClearFiles) => self.run(ClearFiles, cx),
                Some(VisaConfirm::Submit) if self.can_submit(cx) => {
                    let op = self
                        .ui
                        .snapshot
                        .as_ref()
                        .zip(self.ui.selected.as_ref())
                        .and_then(|(s, d)| s.waiting(d));
                    self.run_args(
                        Submit,
                        RunArgs {
                            operation: op,
                            ..Default::default()
                        },
                        cx,
                    );
                }
                Some(VisaConfirm::Submit) => {
                    self.clear_review();
                    self.ui.error = Some("Review the current task and draft again.".into());
                }
                Some(other) => self.confirm_extended(other, cx),
                None => self.open_url(cx),
            },
            Stop => self.stop(cx),
            Cancel => self.clear_review(),
            Details => self.ui.details = !self.ui.details,
            Fingerprint => self.ui.show_fp = !self.ui.show_fp,
            CopyText(t) => {
                cx.write_to_clipboard(ClipboardItem::new_string(t.into()));
                self.ui.notice = Some("Copied to clipboard.".into());
            }
            CopyDynamic(t) => {
                cx.write_to_clipboard(ClipboardItem::new_string(t));
                self.ui.notice = Some("Copied to clipboard.".into());
            }
            ClearEphemeralCard => {
                self.ui.ext.ephemeral_card = None;
                self.ui.notice = Some("One-time card details cleared from memory.".into());
            }
            NewDraft => self.select(None, None, w, cx),
            UpdateBrief => {
                if self.busy.is_none()
                    && !self.dirty(cx)
                    && let Some(d) = self.ui.selected.as_ref()
                    && !self.reserved(d, cx)
                    && let Some(cur) =
                        self.ui.snapshot.as_ref().and_then(|s| {
                            s.workspace.results.iter().find(|l| l.task.id == d.task.id)
                        })
                {
                    let mut upd = d.clone();
                    upd.task = cur.task.clone();
                    self.run_args(
                        Save,
                        RunArgs {
                            replacement: Some(upd),
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }
            AttachFiles => self.pick_stage_files(w, cx),
            ComposeChat => self.run(Compose, cx),
        }
        cx.notify();
    }

    fn draft_btn(
        &self,
        id: (&'static str, usize),
        lbl: &'static str,
        task: &str,
        prop: Option<String>,
        cx: &Cx,
    ) -> Button {
        let (key, dis) = (task.to_owned(), self.busy.is_some() || self.dirty(cx));
        let cb = cx.listener(move |v, _, w, cx| {
            let Some(s) = &v.ui.snapshot else { return };
            let work = &s.workspace;
            let draft = work.drafts.get(&key).cloned().or_else(|| {
                let l = work.results.iter().find(|l| l.task.id == key)?;
                Some(VisaDraft {
                    task: l.task.clone(),
                    revision: 0,
                    text: String::new(),
                    files: Vec::new(),
                })
            });
            if let Some(d) = draft {
                v.select(Some(d), prop.clone(), w, cx);
            }
        });
        Btn::of(id, lbl, Btn::Ghost, dis, cb)
    }

    fn draft_list(
        &self,
        ids: (&'static str, &'static str, &'static str),
        items: Vec<(usize, String, String, String, &'static str)>,
        (row_h, max_h): (f32, f32),
        (et, em): (&'static str, &'static str),
        cx: &Cx,
    ) -> AnyElement {
        let (len, rc) = (items.len(), Rc::new(items));
        let empty = EmptyState::new(ids.0, et, em);
        VirtualList::uniform_or_empty(
            ids.0,
            cx.entity(),
            (len, row_h, max_h),
            None,
            empty,
            move |v, ix, _, cx| {
                let (orig, t, sub, id, lbl) = &rc[ix];
                let b = v.draft_btn((ids.2, *orig), lbl, id, None, cx);
                VirtualList::row(
                    (ids.1, *orig),
                    row_h,
                    cx.theme().border,
                    t.clone(),
                    Some(sub.clone().into()),
                    b,
                    cx,
                )
                .into_any_element()
            },
            cx,
        )
    }

    fn build_slots(&self, s: &VisaSnapshot, i: &VisaInputs, cx: &Cx) -> [Option<AnyElement>; 11] {
        let work = &s.workspace;
        let busy = self.busy.is_some();
        let search_bar = self.online().then(|| {
            let sinp = Ui::flex_input(
                "visa-search-inp",
                180.,
                &i.fields[0],
                busy || !self.allowed(Find),
            );
            let mut sbar =
                Ui::bar()
                    .child(sinp)
                    .child(self.button("visa-find", "Find tasks", Run(Find), cx));
            if work.alternative
                && work.results.is_empty()
                && work.query == i.fields[0].read(cx).value().trim()
            {
                sbar = sbar.child(self.button("visa-all", "Include all", Run(IncludeAll), cx));
            }
            sbar.into_any_element()
        });
        let saved = self.ui.selected.as_ref();
        let listing = saved.and_then(|d| work.results.iter().find(|l| l.task.id == d.task.id));
        let brief_scroll = saved
            .filter(|d| d.task.source.is_some() || listing.is_some())
            .map(|d| {
                let t = listing.map_or(&d.task, |l| &l.task);
                let body = Ui::selectable_text(
                    "visa-brief",
                    format!("{}\n{}", t.title, t.description),
                    cx,
                );
                Ui::v_scroll("visa-brief-scroll")
                    .max_h(px(180.))
                    .child(body)
                    .into_any_element()
            });
        let reserved = saved.is_some_and(|d| self.reserved(d, cx));
        let draft_area = Some(
            Textarea::new(&i.draft)
                .h(px(112.))
                .disabled(busy || !self.allowed(Save) || reserved)
                .into_any_element(),
        );
        let (flt_d, flt_r) = (
            self.ui.show_choices && work.drafts.len() > 5,
            work.results.len() > 5,
        );
        let filter_bar = (flt_d || flt_r || !work.results.is_empty()).then(|| {
            let mut bar = Ui::bar();
            if flt_d || flt_r {
                bar = bar.child(Ui::flex_input("visa-filter-inp", 160., &i.fields[1], false));
            }
            if !work.results.is_empty() {
                let cb = cx.listener(|v, _, _, cx| {
                    v.ui.free_only = !v.ui.free_only;
                    cx.notify();
                });
                bar = bar.child(Btn::toggle(
                    "visa-free-only",
                    "Free to submit only",
                    self.ui.free_only,
                    cb,
                ));
            }
            bar.into_any_element()
        });
        let q = i.fields[1].read(cx).value().to_lowercase();
        let saved_vlist = self.ui.show_choices.then(|| {
            let items: Vec<_> = work
                .drafts
                .values()
                .enumerate()
                .filter(|(_, d)| !flt_d || d.task.title.to_lowercase().contains(&q))
                .map(|(ix, d)| {
                    let sub = format!(
                        "Version {} · {}",
                        d.revision,
                        Format::middle_truncate(&d.task.id, 20)
                    );
                    (
                        ix,
                        Format::end_truncate(&d.task.title, 60),
                        sub,
                        d.task.id.clone(),
                        "Reopen",
                    )
                })
                .collect();
            self.draft_list(
                ("visa-saved", "visa-saved-row", "visa-open"),
                items,
                (52., 320.),
                ("No saved drafts", "No matching records."),
                cx,
            )
        });
        let listings_vlist = (!work.results.is_empty()).then(|| {
            let items: Vec<_> = work
                .results
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    (!self.ui.free_only || l.free())
                        && (!flt_r || l.task.title.to_lowercase().contains(&q))
                })
                .map(|(ix, l)| {
                    let lbl = pick(work.drafts.contains_key(&l.task.id), "Open", "Draft");
                    let note = listing_note(l.mode.as_deref(), l.places_left, l.free());
                    let sub = format!(
                        "{} · {note} · Due {} · {}",
                        format_ousd(l.task.reward),
                        timestamp(l.task.due),
                        Format::middle_truncate(&l.task.id, 20)
                    );
                    (
                        ix,
                        Format::end_truncate(&l.task.title, 80),
                        sub,
                        l.task.id.clone(),
                        lbl,
                    )
                })
                .collect();
            let msg = pick(
                self.ui.free_only,
                "No free tasks match. Change the filter or refresh Tasks.",
                "No matching search results.",
            );
            self.draft_list(
                ("visa-listings", "visa-listing-row", "visa-task"),
                items,
                (56., 360.),
                ("No tasks", msg),
                cx,
            )
        });
        let payout_editor = self.ui.payout_target.and_then(|id| {
            let (ix, _) = s
                .submissions
                .iter()
                .enumerate()
                .find(|(_, sub)| sub.id == id && sub.outcome == VisaOutcome::Submitted)?;
            let pay_ok = !busy && self.allowed(RecordPayout);
            let rec = s.workspace.recorded_payouts.get(&id).copied();
            let raw = i.fields[3].read(cx).value().to_string();
            let parsed = parse_ousd_micros(&raw);
            let scb = cx.listener(move |v, _, _, cx| {
                let m =
                    v.ui.inputs
                        .as_ref()
                        .and_then(|i| parse_ousd_micros(&i.fields[3].read(cx).value()));
                if let Some(m) = m {
                    let a = RunArgs {
                        operation: Some(id),
                        payout_text: Some(m.to_string()),
                        ..Default::default()
                    };
                    v.run_args(RecordPayout, a, cx);
                }
            });
            let sdis = !pay_ok || parsed.is_none() || parsed == rec;
            let mut ed = Ui::bar()
                .child(Input::new(&i.fields[3]).disabled(!pay_ok))
                .child(Btn::primary(
                    ("visa-payout-save", ix),
                    "Save amount",
                    sdis,
                    scb,
                ));
            if rec.is_some() {
                let ccb = cx.listener(move |v, _, _, cx| {
                    v.run_args(
                        RecordPayout,
                        RunArgs {
                            operation: Some(id),
                            ..Default::default()
                        },
                        cx,
                    );
                });
                ed = ed.child(Btn::of(
                    ("visa-payout-clear", ix),
                    "Clear",
                    Btn::Ghost,
                    !pay_ok,
                    ccb,
                ));
            }
            let can = cx.listener(|v, _, _, cx| {
                v.ui.payout_target = None;
                cx.notify();
            });
            ed = ed.child(Btn::ghost(("visa-payout-cancel", ix), "Cancel", can));
            let note = pick(
                !raw.trim().is_empty() && parsed.is_none(),
                "Enter a nonnegative amount with up to six decimal places.",
                "Enter the payout you checked in Visa. This local note doesn’t move money.",
            );
            Some(Row::sub("Payout note (OUSD)", note, ed, cx))
        });
        let event_filter =
            (s.activity.len() > 5).then(|| Input::new(&i.fields[2]).into_any_element());
        let events_vlist = (!s.activity.is_empty()).then(|| {
            let long = s.activity.len() > 5;
            let eq = i.fields[2].read(cx).value().to_lowercase();
            let evs: Vec<_> = s
                .activity
                .iter()
                .filter(|e| !long || e.title.to_lowercase().contains(&eq))
                .map(|e| (e.title.clone(), timestamp(Some(e.time))))
                .collect();
            let (len, rc) = (evs.len(), Rc::new(evs));
            let empty = EmptyState::new(
                "visa-events",
                "No matching activity",
                "No matching records.",
            );
            VirtualList::uniform_or_empty(
                "visa-events",
                cx.entity(),
                (len, 48., 320.),
                None,
                empty,
                move |_, ix, _, cx| {
                    let (t, ts) = &rc[ix];
                    let r = Ui::quiet(ts.clone(), cx);
                    VirtualList::row(
                        ("visa-event-row", ix),
                        48.,
                        cx.theme().border,
                        t.clone(),
                        Some("Local activity".into()),
                        r,
                        cx,
                    )
                    .into_any_element()
                },
                cx,
            )
        });
        let camp = (self.ui.page == VisaPage::Campaigns && self.connected())
            .then(|| self.build_campaign_form_slot(&i.ext, cx));
        let card = (self.ui.page == VisaPage::CardPay && self.connected())
            .then(|| self.build_card_form_slot(&i.ext, cx));
        [
            search_bar,
            brief_scroll,
            draft_area,
            filter_bar,
            saved_vlist,
            listings_vlist,
            payout_editor,
            event_filter,
            events_vlist,
            camp,
            card,
        ]
    }
}

#[cfg(feature = "pack-work-markets")]
impl Render for VisaPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.ensure_mounted(w, cx);
        if !self.is_visible {
            return Ui::col().min_w_0();
        }
        let (bsum, csum) = (self.boundless_balance_summary(cx), self.confirm_summary(cx));
        let draft_text = self
            .ui
            .inputs
            .as_ref()
            .map(|i| i.draft.read(cx).value().to_string())
            .unwrap_or_default();
        let pending_link = self.ui.pending_url.as_ref().map(|(u, src)| match src {
            LinkSource::Static => VisaPendingLink::Static(u.as_str()),
            LinkSource::External => VisaPendingLink::External(u.as_str()),
            LinkSource::Handoff { operation, .. } => VisaPendingLink::Handoff {
                has_operation: operation.is_some(),
            },
        });
        let tcnt = self
            .work_view
            .upgrade()
            .map_or(0, |w| w.read(cx).visa_active_tempo_tasks.len());
        let saved = self.ui.selected.as_ref();
        let inp = VisaViewInput {
            page: self.ui.page,
            online: self.online(),
            connected: self.connected(),
            readonly_host: self.service.has_external_readonly_host(),
            fixture_mode: self.service.is_fixture_mode(),
            isolated_cli_prefix: std::env::var_os("CLOAK_VISA_CLI_PREFIX")
                .is_some_and(|p| !p.is_empty()),
            busy: self.busy,
            terms_ok: self.ui.terms_ok,
            disclosure_ok: self.ui.disclosure_ok,
            confirm: self.ui.confirm.as_ref(),
            confirm_summary: csum.as_deref(),
            pending_link,
            active_handoff: self.ui.ext.handoff_view(),
            ephemeral_card: self.ui.ext.ephemeral_card.as_ref(),
            review_clean: self.ui.review_clean,
            error: self.ui.error.as_deref(),
            notice: self.ui.notice.as_deref(),
            show_choices: self.ui.show_choices,
            show_fp: self.ui.show_fp,
            details: self.ui.details,
            snapshot: self.ui.snapshot.as_ref(),
            selected: saved,
            payout_target: self.ui.payout_target,
            boundless_summary: bsum.as_deref(),
            draft_text: &draft_text,
            dirty: self.dirty(cx),
            reserved: saved.is_some_and(|d| self.reserved(d, cx)),
            can_submit: self.can_submit(cx),
            tempo_reserved_count: tcnt,
            allow_save: self.allowed(Save),
            allow_stage: self.allowed(Stage),
            allow_dismiss_proposal: self.allowed(DismissProposal),
            allow_check: self.allowed(Check),
            allow_record_payout: self.allowed(RecordPayout),
            allow_enable: self.allowed(Enable),
            allow_connect: self.allowed(Connect),
            allow_refresh: self.allowed(Refresh),
            allow_install: self.allowed(Install),
            allow_disable: self.allowed(Disable),
            allow_disconnect: self.allowed(Disconnect),
            allow_clear_files: self.allowed(ClearFiles),
            allow_submit: self.allowed(Submit),
        };
        let blocks = build_visa_blocks(&inp);
        let mut slots = self
            .ui
            .snapshot
            .as_ref()
            .zip(self.ui.inputs.as_ref())
            .map(|(s, i)| self.build_slots(s, i, cx))
            .unwrap_or([
                None, None, None, None, None, None, None, None, None, None, None,
            ]);
        let content = render_view_blocks_with_slots(
            blocks,
            Self::dispatch_cmd,
            move |slot, _| {
                let ix = match slot {
                    SLOT_SEARCH_BAR => 0,
                    SLOT_BRIEF_SCROLL => 1,
                    SLOT_DRAFT_TEXTAREA => 2,
                    SLOT_FILTER_BAR => 3,
                    SLOT_SAVED_DRAFTS_VLIST => 4,
                    SLOT_LISTINGS_VLIST => 5,
                    SLOT_PAYOUT_EDITOR => 6,
                    SLOT_EVENT_FILTER => 7,
                    SLOT_EVENTS_VLIST => 8,
                    SLOT_CAMPAIGN_FORM => 9,
                    SLOT_CARD_PAY_FORM => 10,
                    _ => return None,
                };
                slots[ix].take()
            },
            cx,
        );
        Ui::col().min_w_0().child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VisaOutcome, VisaRuntimeState as State, VisaSnapshot, format_ousd, is_static_visa_url,
        next_step,
    };
    use serde_json::{from_value, json};

    fn snapshot(state: &str) -> VisaSnapshot {
        from_value(json!({
            "enabled": false, "settingUp": false, "policyEpoch": 7,
            "workspace": {"drafts": {}, "results": [], "alternative": false, "query": ""},
            "activity": [], "proposals": [],
            "submissions": [{
                "task": "a", "id": "00000000-0000-0000-0000-000000000001",
                "title": "Task", "outcome": "waiting"
            }],
            "inspection": {
                "state": state, "expectedVersion": "5.1.2", "detail": "Installation",
                "canInstall": matches!(state, "notInstalled" | "dependenciesDrifted"),
                "ready": state == "ready"
            }
        }))
        .unwrap()
    }

    #[test]
    fn wire_states_and_outcomes() {
        for (wire, state) in [
            ("ready", State::Ready),
            ("notInstalled", State::NotInstalled),
            ("nodeMissing", State::NodeMissing),
            ("nodeUnverified", State::NodeUnverified),
            ("wrongVersion", State::WrongVersion),
            ("entryMismatch", State::EntryMismatch),
            ("dependenciesDrifted", State::DependenciesDrifted),
            ("unsupportedPlatform", State::UnsupportedPlatform),
            ("error", State::Error),
            ("future", State::Error),
        ] {
            let s = snapshot(wire);
            assert_eq!(s.inspection.unwrap().state, state);
            assert_eq!(s.policy_epoch, 7);
            assert_eq!(s.submissions[0].outcome, VisaOutcome::Waiting);
        }
        for (wire, outcome) in [
            ("submitted", VisaOutcome::Submitted),
            ("declined", VisaOutcome::Declined),
            ("unknown", VisaOutcome::Unknown),
            ("future", VisaOutcome::Unknown),
        ] {
            assert_eq!(from_value::<VisaOutcome>(json!(wire)).unwrap(), outcome);
        }
    }

    #[test]
    fn setup_follows_runtime_and_consent() {
        for (state, label) in [
            ("notInstalled", "Install Visa CLI"),
            ("nodeMissing", "Check again"),
            ("dependenciesDrifted", "Sync Visa CLI"),
        ] {
            assert_eq!(next_step(&snapshot(state), true, false).0, label);
        }
        let mut s = snapshot("ready");
        assert_eq!(next_step(&s, false, false).0, "Open Settings");
        let verify = "Verify Visa card & connect";
        assert_eq!(next_step(&s, true, true).0, verify);
        s.enabled = true;
        s.disclosure = Some(1);
        assert_eq!(next_step(&s, true, false).0, verify);
        assert_eq!(next_step(&s, true, true).0, "Add & verify Visa card");
        s.setting_up = true;
        assert_eq!(next_step(&s, true, true).0, "Continue setup");
        s.setting_up = false;
        s.account =
            Some(from_value(json!({"name":"A","agent":"agent","wallet":"wallet"})).unwrap());
        assert_eq!(next_step(&s, true, true).0, "Find work");
    }

    #[test]
    fn exact_amounts() {
        assert_eq!(format_ousd(None), "—");
        assert_eq!(format_ousd(Some(0)), "0 OUSD");
        assert_eq!(format_ousd(Some(1_500_000)), "1.5 OUSD");
        assert_eq!(format_ousd(Some(1)), "0.000001 OUSD");
    }

    #[test]
    fn static_links_are_exact() {
        for path in ["", "/wallet", "/agents", "/docs/client-integrations"] {
            assert!(is_static_visa_url(&format!("https://app.visacli.sh{path}")));
        }
        for url in [
            "http://app.visacli.sh",
            "https://app.visacli.sh/",
            "https://app.visacli.sh/approve",
            "https://app.visacli.sh.evil.test",
            "https://app.visacli.sh/agents?next=other",
            "https://app.visacli.sh@evil.test/wallet",
        ] {
            assert!(!is_static_visa_url(url));
        }
    }
}
