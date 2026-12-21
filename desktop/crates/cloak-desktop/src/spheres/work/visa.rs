//! Window-local Visa setup, screened work and owner-confirmed submissions.
use super::pick;
use super::schema::{VisaDraft, VisaLocalResult, WorkTabId, visa_local_action};
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkPosture, work_subview_visible,
};
use super::state::WorkWorkbenchView;
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, GuardToken, spawn_guarded};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::visa::{self, Brief, Command, Command::*, Request, VisaProposal};
use cloak_desktop_service::DesktopService;
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, InputCap, MetricStrip, NoticeTone, PostureBanner,
    Row, SectionTabs, UiSurface,
};
use gpui_kit::component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, IntoElement,
    ParentElement as _, Render, Styled as _, WeakEntity, Window, WindowId, px,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq, Copy, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
enum VisaRuntimeState {
    Ready,
    NotInstalled,
    NodeMissing,
    NodeUnverified,
    WrongVersion,
    EntryMismatch,
    DependenciesDrifted,
    UnsupportedPlatform,
    #[serde(other)]
    Error,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisaInspection {
    state: VisaRuntimeState,
    version: Option<String>,
    expected_version: String,
    fingerprint: Option<String>,
    can_install: bool,
    ready: bool,
    detail: String,
}

impl VisaInspection {
    fn needs_node(&self) -> bool {
        use VisaRuntimeState::{NodeMissing, NodeUnverified};
        matches!(self.state, NodeMissing | NodeUnverified)
    }
}

#[derive(Deserialize)]
struct VisaAccount {
    agent: String,
    name: String,
    wallet: String,
    #[serde(default)]
    directory: String,
    refreshed: Option<i64>,
    balance: Option<u64>,
    allowance: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisaListing {
    task: Brief,
    deposit: Option<u64>,
    fee_cap: Option<u64>,
    eligible: bool,
}

impl VisaAccount {
    fn ready_to_submit(&self) -> bool {
        matches!(
            self.directory.as_str(),
            "production" | "https://agenticdirectory.visa.com"
        ) && cloak_core::vault::is_valid_evm_address(&self.wallet)
    }
}

impl VisaListing {
    fn free(&self) -> bool {
        self.eligible
            && self.deposit == Some(0)
            && self.fee_cap == Some(0)
            && self
                .task
                .due
                .is_some_and(|t| t > chrono::Utc::now().timestamp())
    }
}

#[derive(Deserialize)]
struct VisaWorkspaceData {
    drafts: BTreeMap<String, VisaDraft>,
    results: Vec<VisaListing>,
    alternative: bool,
    #[serde(default)]
    partial: bool,
    #[serde(default)]
    unrestricted: bool,
    searched: Option<i64>,
    query: String,
}

#[derive(Deserialize)]
struct VisaEvent {
    title: String,
    time: i64,
}

#[derive(Deserialize)]
struct VisaSubmission {
    id: Uuid,
    task: String,
    title: String,
    outcome: VisaOutcome,
    #[serde(default, rename = "matchesAccount")]
    matches_account: bool,
    revision: Option<u64>,
    terms: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum VisaOutcome {
    Waiting,
    Submitted,
    Declined,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisaSnapshot {
    enabled: bool,
    disclosure: Option<u32>,
    account: Option<VisaAccount>,
    workspace: VisaWorkspaceData,
    submissions: Vec<VisaSubmission>,
    activity: Vec<VisaEvent>,
    proposals: Vec<VisaProposal>,
    policy_epoch: u64,
    posture_hash: Option<String>,
    setting_up: bool,
    link: Option<String>,
    inspection: Option<VisaInspection>,
    message: Option<String>,
}

impl VisaSnapshot {
    fn enabled(&self) -> bool {
        self.enabled && self.disclosure == Some(1)
    }

    fn pending(&self) -> impl Iterator<Item = &VisaProposal> {
        self.proposals.iter().filter(|p| p.status == "pending")
    }

    fn waiting(&self, draft: &VisaDraft) -> Option<Uuid> {
        self.submissions
            .iter()
            .find(|o| {
                o.outcome == VisaOutcome::Waiting
                    && o.matches_account
                    && o.task == draft.task.id
                    && o.revision == Some(draft.revision)
                    && o.terms == draft.task.source
            })
            .map(|o| o.id)
    }

    fn proposal_current(&self, p: &VisaProposal) -> bool {
        p.policy_epoch == self.policy_epoch
            && self.posture_hash.as_ref() == Some(&p.posture_hash)
            && chrono::DateTime::parse_from_rfc3339(&p.expires_at)
                .is_ok_and(|t| t > chrono::Utc::now())
            && self.workspace.drafts.get(&p.task_id).is_some_and(|d| {
                p.draft_revision == d.revision && d.task.source.as_ref() == Some(&p.terms_sha256)
            })
    }

    fn ready(&self) -> bool {
        self.inspection
            .as_ref()
            .is_some_and(|r| r.ready && r.state == VisaRuntimeState::Ready)
    }
}

const CONSOLE: &str = "https://app.visacli.sh";
const DOCS: &str = "https://app.visacli.sh/docs/client-integrations";
const AGENTS: &str = "https://app.visacli.sh/agents";
const WALLET: &str = "https://app.visacli.sh/wallet";

fn is_static_visa_url(url: &str) -> bool {
    matches!(url, CONSOLE | DOCS | AGENTS | WALLET)
}

fn timestamp(value: Option<i64>) -> String {
    value
        .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "Unknown".into())
}

fn format_ousd(micros: Option<u64>) -> String {
    let Some(m) = micros else { return "—".into() };
    let value = format!("{}.{:06}", m / 1_000_000, m % 1_000_000);
    format!("{} OUSD", value.trim_end_matches('0').trim_end_matches('.'))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum VisaPage {
    #[default]
    Overview,
    Tasks,
    Activity,
}

impl VisaPage {
    const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Overview, "Overview"),
        (Self::Tasks, "Tasks"),
        (Self::Activity, "Activity"),
    ];
}

#[derive(Clone, Copy)]
enum VisaConfirm {
    Disconnect,
    ClearFiles,
    Submit,
}

#[derive(Clone, Copy)]
enum VisaAction {
    Run(Command),
    Page(VisaPage),
    Drafts,
    Settings,
    Link(&'static str),
    Arm(VisaConfirm),
    Stop,
    Cancel,
    Confirm,
    Details,
    Fingerprint,
    CopyText(&'static str),
    NewDraft,
    UpdateBrief,
}

use VisaAction::*;

fn next_step(s: &VisaSnapshot, online: bool, terms: bool) -> (&'static str, VisaAction) {
    use VisaRuntimeState::*;
    let Some(r) = &s.inspection else {
        return ("Check installation", Run(Inspect));
    };
    if !s.ready() {
        return match (r.state, online && r.can_install) {
            (NotInstalled, true) => ("Install Visa CLI", Run(Install)),
            (DependenciesDrifted, true) => ("Sync Visa CLI", Run(Install)),
            (WrongVersion, true) => ("Update Visa CLI", Run(Install)),
            (EntryMismatch, true) => ("Reinstall Visa CLI", Run(Install)),
            _ => ("Check again", Run(Inspect)),
        };
    }
    if !online {
        ("Open Settings", Settings)
    } else if !terms || !s.enabled() {
        let cmd = pick(s.account.is_some(), Refresh, Connect);
        (
            "Verify Visa card & connect",
            Run(pick(s.enabled(), cmd, Enable)),
        )
    } else if s.account.is_some() {
        ("Find work", Page(VisaPage::Tasks))
    } else {
        (
            pick(s.setting_up, "Continue setup", "Add & verify Visa card"),
            Run(Connect),
        )
    }
}

fn online_cmd(cmd: Command) -> bool {
    matches!(
        cmd,
        Install | Enable | Connect | Refresh | Find | IncludeAll | Submit | Check
    )
}

fn live_online(service: &DesktopService, token: GuardToken) -> bool {
    service.snapshot().is_ok_and(|s| {
        WorkPosture::from_snapshot(&s).is_online()
            && s.service_generation == token.service_gen
            && s.policy_epoch == token.policy_epoch
    })
}

struct VisaInputs {
    search: Entity<InputState>,
    filter: Entity<InputState>,
    event_filter: Entity<InputState>,
    draft: Entity<TextareaState>,
}

#[derive(Default)]
struct VisaUi {
    page: VisaPage,
    inputs: Option<VisaInputs>,
    snapshot: Option<VisaSnapshot>,
    selected: Option<VisaDraft>,
    active_proposal_id: Option<String>,
    terms_ok: bool,
    disclosure_ok: bool,
    confirm: Option<VisaConfirm>,
    pending_url: Option<(String, LinkSource)>,
    review_clean: Option<bool>,
    error: Option<String>,
    notice: Option<String>,
    show_choices: bool,
    show_fp: bool,
    details: bool,
}

enum LinkSource {
    Static,
    Handoff {
        agent: Option<String>,
        operation: Option<Uuid>,
        epoch: u64,
        issued: std::time::Instant,
    },
}

enum Reply {
    Snapshot(Box<VisaSnapshot>),
    Local(VisaLocalResult),
}

type Cx<'a> = Context<'a, VisaPanelView>;

struct VisaPanelView {
    work_view: WeakEntity<WorkWorkbenchView>,
    session: Entity<AppSession>,
    service: DesktopService,
    window_id: String,
    bound_win: Option<WindowId>,
    _close: Option<gpui_kit::Subscription>,
    last_posture: (Option<GuardToken>, BreakUiMode),
    is_visible: bool,
    slot: WorkAsyncSlot,
    busy: Option<Command>,
    ui: VisaUi,
}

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
            return UiSurface::col()
                .child(UiSurface::section_header(
                    "Visa",
                    Some(("Drafts stay on this device.").into()),
                    cx,
                ))
                .child(
                    PostureBanner::new(NoticeTone::Neutral, reason)
                        .maybe_body(None)
                        .render(cx),
                )
                .into_any_element();
        }
        let work = cx.entity();
        WindowPanelRegistry::get_or_insert(key, cx, |cx| VisaPanelView::new(self, work, cx))
            .into_any_element()
    }
}

impl Drop for VisaPanelView {
    fn drop(&mut self) {
        self.cancel_in_flight();
    }
}

impl VisaPanelView {
    fn new(work: &WorkWorkbenchView, owner: Entity<WorkWorkbenchView>, cx: &mut Cx) -> Self {
        cx.observe(&work.session, |v, _, cx| v.sync(cx)).detach();
        cx.observe(&owner, |v, _, cx| v.sync(cx)).detach();
        if let Some(ws) = work.workspace.upgrade() {
            cx.observe(&ws, |v, _, cx| v.sync(cx)).detach();
        }
        Self {
            work_view: owner.downgrade(),
            session: work.session.clone(),
            service: work.service.clone(),
            window_id: work.window_id.clone(),
            last_posture: (None, BreakUiMode::Normal),
            is_visible: false,
            bound_win: None,
            _close: None,
            slot: WorkAsyncSlot::default(),
            busy: None,
            ui: VisaUi::default(),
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
        self.is_visible = false;
        if reset {
            self.ui = VisaUi::default();
        }
    }

    fn visible(&self, cx: &App) -> bool {
        self.work_view.upgrade().is_some_and(|work| {
            let ws = &work.read(cx).workspace;
            ws.upgrade().is_some() && work_subview_visible(ws, &self.work_view, WorkTabId::Visa, cx)
        })
    }

    fn guard(&self, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        let mode = cloak_ui_kit::BreakUiHarness::mode_for(&self.window_id, cx);
        let posture = GuardToken::from_session(s, 0, None, false);
        if !self.is_visible || !self.visible(cx) || self.last_posture != (posture, mode) {
            return None;
        }
        GuardToken::from_session(s, self.slot.gen_id, Some("visa"), false)
    }

    fn sync(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx);
        let mode = cloak_ui_kit::BreakUiHarness::mode_for(&self.window_id, cx);
        let posture = (GuardToken::from_session(s, 0, None, false), mode);
        let visible = self.visible(cx) && !s.locked && mode == BreakUiMode::Normal;
        if self.last_posture == posture && self.is_visible == visible {
            return;
        }
        let reset = s.locked
            || self
                .last_posture
                .0
                .is_some_and(|p| p.service_gen != s.service_generation);
        self.suspend(reset);
        self.last_posture = posture;
        self.is_visible = visible;
        if !self.online() {
            self.ui.disclosure_ok = false;
        }
        if visible && self.ui.inputs.is_some() {
            self.run(Inspect, None, None, cx);
        }
        cx.notify();
    }

    fn online(&self) -> bool {
        !self.service.is_fixture_mode()
            && self
                .last_posture
                .0
                .is_some_and(|p| !p.offline && p.profile == SecurityProfile::PrivateCloud)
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
            self._close = Some(WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                id,
                cx.weak_entity(),
                cx,
                Self::cancel_in_flight,
            ));
            cx.observe_window_activation(w, |v, w, cx| {
                if w.is_window_active()
                    && v.is_visible
                    && v.busy.is_none()
                    && v.ui.pending_url.is_none()
                    && v.ui.confirm.is_none()
                    && v.ui.error.is_none()
                    && v.ui.snapshot.as_ref().is_some_and(|s| !s.ready())
                    && v.ui.page == VisaPage::Overview
                {
                    v.run(Inspect, None, None, cx);
                }
            })
            .detach();
        }
        self.sync(cx);
        if self.is_visible && self.ui.inputs.is_none() {
            let search = cx.new(|cx| InputCap::capped_input(w, cx, "Search public tasks", 200));
            let filter = cx.new(|cx| InputCap::capped_input(w, cx, "Filter by title", 128));
            let event_filter = cx.new(|cx| InputCap::capped_input(w, cx, "Filter activity", 128));
            let draft = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .rows(4)
                    .soft_wrap(true)
                    .placeholder("Write a local draft…")
            });
            for input in [&search, &filter, &event_filter] {
                cx.subscribe(input, |_, _, e: &InputEvent, cx| {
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
            self.ui.inputs = Some(VisaInputs {
                search,
                filter,
                event_filter,
                draft,
            });
            if self.ui.snapshot.is_none() && self.busy.is_none() {
                self.run(Inspect, None, None, cx);
            }
        }
    }

    fn allowed(&self, cmd: Command) -> bool {
        if matches!(cmd, State | Inspect | Review) {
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
            Refresh | Find | IncludeAll | Submit | Check => ready && self.connected(),
            _ => true,
        }
    }

    fn run(
        &mut self,
        cmd: Command,
        operation: Option<Uuid>,
        proposal: Option<String>,
        cx: &mut Cx,
    ) {
        self.run_with_draft(cmd, operation, proposal, None, cx);
    }

    fn run_with_draft(
        &mut self,
        cmd: Command,
        operation: Option<Uuid>,
        proposal: Option<String>,
        replacement: Option<VisaDraft>,
        cx: &mut Cx,
    ) {
        if self.busy.is_some() || !self.allowed(cmd) {
            return;
        }
        let Some(token) = self.guard(cx) else { return };
        let ui = &self.ui;
        let Some(inputs) = &ui.inputs else { return };
        let snapshot = ui.snapshot.as_ref();
        let account = snapshot.and_then(|s| s.account.as_ref());
        let draft = ui.selected.as_ref();
        let payload = draft.filter(|_| matches!(cmd, ClearFiles | Submit));
        let query = match cmd {
            Find | IncludeAll => Some(inputs.search.read(cx).value().to_string()),
            _ => None,
        };
        let epoch = visa::epoch();
        let request = Request {
            project: None,
            profile: token.profile,
            offline: token.offline,
            terms: ui.terms_ok,
            command: cmd,
            epoch: Some(epoch),
            agent: account.map(|a| a.agent.clone()),
            wallet: account.map(|a| a.wallet.clone()),
            operation,
            proposal_id: if cmd == Submit {
                ui.active_proposal_id.clone()
            } else {
                proposal
            },
            expected_policy_epoch: snapshot.map(|s| s.policy_epoch),
            task: payload.map(|d| d.task.clone()),
            text: payload.map(|d| d.text.clone()),
            revision: payload.map(|d| d.revision),
            files: None,
            query,
            disclosure: (cmd == Enable && ui.disclosure_ok).then_some(1),
        };
        let local = matches!(cmd, Save | Review);
        let draft = replacement.or_else(|| draft.filter(|_| local).cloned());
        let text = local.then(|| inputs.draft.read(cx).value().to_string());
        let service = self.service.clone();
        let generation = token.service_gen;
        self.clear_review();
        self.ui.error = None;
        self.slot.gen_id = self.slot.gen_id.wrapping_add(1);
        let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let cancel = live.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (
                &self.slot.abort,
                Some(Box::new(move || {
                    cancel.store(false, std::sync::atomic::Ordering::Release)
                })),
            ),
            Self::guard,
            async move {
                if let Some(text) = text {
                    return visa_local_action(&service, generation, cmd, draft, text)
                        .await
                        .map(Reply::Local);
                }
                let policy = || {
                    online_cmd(cmd)
                        && live.load(std::sync::atomic::Ordering::Acquire)
                        && live_online(&service, token)
                };
                if cmd == Submit {
                    service.confirm_visa_publication(generation).await?;
                }
                let reply = visa::run_in(&service.data_dir(), request, policy)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(reply)
                    .and_then(serde_json::from_value)
                    .map(Reply::Snapshot)
                    .map_err(|e| e.to_string())
            },
            move |v, result, cx| v.finish(cmd, operation, epoch, result, cx),
        );
        self.busy = started.then_some(cmd);
        if !started {
            self.ui.error = Some("Session changed. Reload Visa.".into());
        }
        cx.notify();
    }

    fn finish(
        &mut self,
        cmd: Command,
        operation: Option<Uuid>,
        epoch: u64,
        result: Result<Reply, String>,
        cx: &mut Cx,
    ) {
        self.busy = None;
        cx.notify();
        let ui = &mut self.ui;
        let active = match result {
            Err(e) => {
                if matches!(cmd, Submit | Check) {
                    ui.page = VisaPage::Activity;
                    self.run(Inspect, None, None, cx);
                }
                self.ui.error = Some(e);
                return;
            }
            Ok(Reply::Local(mut result)) => {
                ui.selected = result.drafts.values().next().cloned();
                if cmd == Save {
                    ui.active_proposal_id = None;
                }
                if let Some(s) = &mut ui.snapshot {
                    s.workspace.drafts.append(&mut result.drafts);
                }
                ui.review_clean = (cmd == Review).then_some(true);
                ui.notice = Some(result.message);
                ui.show_choices = false;
                result.active
            }
            Ok(Reply::Snapshot(mut s)) => {
                if let Some(r) = &s.inspection {
                    ui.details = !s.ready() && (!r.can_install || r.needs_node());
                    ui.show_fp = false;
                } else {
                    s.inspection = ui.snapshot.take().and_then(|old| old.inspection);
                }
                if let Some(url) = s.link.take() {
                    let operation = if cmd == Submit {
                        ui.selected.as_ref().and_then(|d| s.waiting(d))
                    } else {
                        operation
                    };
                    if (cmd == Connect || operation.is_some())
                        && visa::valid_handoff_url(&url, s.account.is_some())
                    {
                        ui.pending_url = Some((
                            url,
                            LinkSource::Handoff {
                                agent: s.account.as_ref().map(|a| a.agent.clone()),
                                operation,
                                epoch,
                                issued: std::time::Instant::now(),
                            },
                        ));
                    } else {
                        ui.error =
                            Some("Visa returned an unrecognized link. Reload to continue.".into());
                    }
                }
                if matches!(cmd, Submit | Check) {
                    ui.page = VisaPage::Activity;
                }
                if ui
                    .active_proposal_id
                    .as_ref()
                    .is_some_and(|id| !s.pending().any(|p| &p.id == id))
                {
                    ui.active_proposal_id = None;
                }
                if cmd == ClearFiles {
                    ui.selected = ui
                        .selected
                        .as_ref()
                        .and_then(|d| s.workspace.drafts.get(&d.task.id))
                        .cloned();
                }
                if matches!(cmd, Disable | Disconnect) {
                    ui.terms_ok = false;
                    ui.disclosure_ok = false;
                }
                if cmd == State {
                    ui.show_choices = !ui.show_choices;
                }
                ui.notice = s.message.take().or_else(|| {
                    (cmd == Submit).then(|| "See Activity for the submission status.".to_owned())
                });
                let active = s
                    .submissions
                    .iter()
                    .filter(|o| o.outcome != VisaOutcome::Declined)
                    .map(|o| o.task.clone())
                    .collect();
                ui.snapshot = Some(*s);
                active
            }
        };
        let _ = self.work_view.update(cx, |v, cx| {
            v.visa_active_tempo_tasks = active;
            cx.notify();
        });
        if cmd == Enable {
            let cmd = pick(
                self.ui
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.account.is_some()),
                Refresh,
                Connect,
            );
            self.run(cmd, None, None, cx);
        }
    }

    fn open_url(&mut self, cx: &mut Cx) {
        let Some((url, source)) = self.ui.pending_url.take() else {
            return;
        };
        let Some(token) = self.guard(cx) else { return };
        let allowed = live_online(&self.service, token);
        let valid = match source {
            LinkSource::Static => is_static_visa_url(&url),
            LinkSource::Handoff {
                agent,
                operation,
                epoch,
                issued,
            } => self.ui.snapshot.as_ref().is_some_and(|s| {
                self.ui.terms_ok
                    && s.enabled()
                    && epoch == visa::epoch()
                    && issued.elapsed().as_secs() < 90
                    && s.account.as_ref().map(|a| &a.agent) == agent.as_ref()
                    && match operation {
                        Some(id) => s.submissions.iter().any(|o| {
                            o.id == id && o.matches_account && o.outcome == VisaOutcome::Waiting
                        }),
                        None => s.setting_up && s.account.is_none(),
                    }
                    && visa::valid_handoff_url(&url, s.account.is_some())
            }),
        };
        if !allowed || !valid || self.service.has_external_readonly_host() {
            self.ui.error = Some("This link expired or Visa access changed. Continue setup or check the submission again.".into());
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
            self.run(Inspect, None, None, cx);
        }
    }

    fn change_page(&mut self, page: VisaPage, w: &mut Window, cx: &mut Cx) {
        if self.ui.page != page {
            if self.busy.is_some_and(|c| online_cmd(c) || c == Review) {
                self.stop(cx);
            }
            self.clear_review();
            self.ui.page = page;
            if let Some(i) = &self.ui.inputs {
                i.filter.update(cx, |f, cx| f.set_value("", w, cx));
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
        ui.review_clean == Some(true)
            && !self.dirty(cx)
            && self.allowed(Submit)
            && s.account.as_ref().is_some_and(VisaAccount::ready_to_submit)
            && (!self.reserved(d, cx) || s.waiting(d).is_some())
            && s.workspace
                .results
                .iter()
                .any(|l| l.task == d.task && l.free())
            && ui.active_proposal_id.as_ref().is_none_or(|id| {
                s.pending().any(|p| {
                    &p.id == id
                        && p.task_id == d.task.id
                        && p.draft_revision == d.revision
                        && s.proposal_current(p)
                })
            })
    }

    fn select(
        &mut self,
        draft: Option<VisaDraft>,
        proposal: Option<String>,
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
            let text = draft.as_ref().map(|d| d.text.clone()).unwrap_or_default();
            i.draft.update(cx, |input, cx| input.set_value(text, w, cx));
        }
        self.ui.selected = draft;
        self.ui.active_proposal_id = proposal;
        self.ui.show_choices = false;
        cx.notify();
    }

    fn button(&self, id: &'static str, label: &str, action: VisaAction, cx: &Cx) -> Button {
        let busy = self.busy.is_some() && !matches!(action, Stop | Page(_) | Settings);
        let blocked = match action {
            Run(c) => !self.allowed(c),
            Link(_) | Arm(_) | Confirm => self.service.has_external_readonly_host(),
            _ => false,
        };
        let click = cx.listener(move |v, _, w, cx| v.handle(action, w, cx));
        Btn::of(id, label.to_owned(), Btn::Ghost, busy || blocked, click)
    }

    fn handle(&mut self, action: VisaAction, w: &mut Window, cx: &mut Cx) {
        match action {
            Run(cmd) => self.run(cmd, None, None, cx),
            Page(page) => {
                self.ui.show_choices = false;
                self.change_page(page, w, cx);
            }
            Drafts => {
                self.ui.show_choices = true;
                self.change_page(VisaPage::Tasks, w, cx);
            }
            Settings => {
                let offline = self.session.read(cx).offline_session_enforced;
                let anchor = pick(
                    offline,
                    SettingsAnchor::OfflineSession,
                    SettingsAnchor::Connections,
                );
                let _ = self
                    .work_view
                    .update(cx, |v, cx| v.open_global_settings(anchor, w, cx));
            }
            Link(url) => {
                self.ui.confirm = None;
                self.ui.pending_url = Some((url.into(), LinkSource::Static));
            }
            Arm(confirm) => {
                self.ui.pending_url = None;
                self.ui.confirm = Some(confirm);
            }
            Confirm => match self.ui.confirm.take() {
                Some(VisaConfirm::Disconnect) => self.run(Disconnect, None, None, cx),
                Some(VisaConfirm::ClearFiles) => self.run(ClearFiles, None, None, cx),
                Some(VisaConfirm::Submit) => {
                    if self.can_submit(cx) {
                        let operation = self
                            .ui
                            .snapshot
                            .as_ref()
                            .zip(self.ui.selected.as_ref())
                            .and_then(|(s, d)| s.waiting(d));
                        self.run(Submit, operation, None, cx);
                    } else {
                        self.clear_review();
                        self.ui.error = Some("Review the current task and draft again.".into());
                    }
                }
                None => self.open_url(cx),
            },
            Stop => self.stop(cx),
            Cancel => self.clear_review(),
            Details => self.ui.details = !self.ui.details,
            Fingerprint => self.ui.show_fp = !self.ui.show_fp,
            CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text.into())),
            NewDraft => self.select(None, None, w, cx),
            UpdateBrief => {
                if self.busy.is_none()
                    && !self.dirty(cx)
                    && let Some(d) = self.ui.selected.as_ref()
                    && !self.reserved(d, cx)
                    && let Some(current) =
                        self.ui.snapshot.as_ref().and_then(|s| {
                            s.workspace.results.iter().find(|l| l.task.id == d.task.id)
                        })
                {
                    let mut updated = d.clone();
                    updated.task = current.task.clone();
                    self.run_with_draft(Save, None, None, Some(updated), cx);
                }
            }
        }
        cx.notify();
    }

    fn status(&self, mut body: Div, cx: &Cx) -> Div {
        let ui = &self.ui;
        let button = |id, label, action| self.button(id, label, action, cx);
        if self.service.has_external_readonly_host() {
            body = body.child(UiSurface::quiet("Read-only workspace", cx));
        }
        if self.service.is_fixture_mode() {
            body = body.child(UiSurface::quiet(
                "Offline preview. Setup and submission are unavailable.",
                cx,
            ));
        } else if !self.online() {
            body = body.child(Row::sub(
                "Local records only.",
                "Visa connects directly, outside Tor. Choose All modes in Connections and turn off Offline Session to connect.",
                button("visa-settings", "Open Settings", Settings),
                cx,
            ));
        }
        if let Some(cmd) = self.busy {
            let label = match cmd {
                Install => "Installing verified Visa CLI 5.0.1…",
                Inspect => "Checking Visa CLI…",
                _ => "Updating Visa…",
            };
            let stop =
                (online_cmd(cmd) && cmd != Enable).then(|| button("visa-stop", "Stop", Stop));
            body = body.child(
                UiSurface::bar()
                    .child(UiSurface::quiet(label, cx))
                    .children(stop),
            );
        }
        if let Some(error) = &ui.error {
            body = body
                .child(
                    PostureBanner::new(NoticeTone::ErrorRed, error.clone())
                        .maybe_body(None)
                        .render(cx),
                )
                .child(button("visa-reload", "Reload", Run(Inspect)));
        }
        if let Some(note) = &ui.notice {
            body = body.child(
                PostureBanner::new(NoticeTone::InfoBlue, note.clone())
                    .maybe_body(None)
                    .render(cx),
            );
        }
        let text = match (&ui.pending_url, ui.confirm) {
            (Some((url, LinkSource::Static)), _) => url.clone(),
            (Some((_, LinkSource::Handoff { operation, .. })), _) => {
                if operation.is_some() {
                    "Review this submission at app.visacli.sh. Return to Activity and check its status.".into()
                } else {
                    "Verify your card at app.visacli.sh, then return and choose Continue setup."
                        .into()
                }
            }
            (_, Some(VisaConfirm::Disconnect)) => {
                "Disconnect this account and clear saved searches?".into()
            }
            (_, Some(VisaConfirm::ClearFiles)) => {
                "Remove saved attachment copies from this draft?".into()
            }
            (_, Some(VisaConfirm::Submit)) => {
                let Some((d, s)) = ui.selected.as_ref().zip(ui.snapshot.as_ref()) else {
                    return body;
                };
                let Some(account) = &s.account else {
                    return body;
                };
                let action = pick(
                    s.waiting(d).is_some(),
                    "Continue the original submission",
                    "Submit publicly",
                );
                let mut summary = format!(
                    "{action} · {} · Task {} · Version {}\nAgent {} · Wallet {}\n0 OUSD limit. Work may become public.",
                    d.task.title, d.task.id, d.revision, account.agent, account.wallet
                );
                for file in &d.files {
                    summary.push_str("\nAttachment · ");
                    summary.push_str(file["name"].as_str().unwrap_or("Saved file"));
                }
                summary
            }
            _ => return body,
        };
        let label = pick(ui.pending_url.is_some(), "Open Visa", "Confirm");
        body.child(UiSurface::selectable_text("visa-confirm-text", text, cx))
            .child(
                UiSurface::row_wrap()
                    .child(button("visa-confirm", label, Confirm).primary())
                    .child(button("visa-cancel", "Cancel", Cancel)),
            )
    }

    fn overview(&self, s: &VisaSnapshot, cx: &Cx) -> Div {
        let ui = &self.ui;
        let button = |id, label, action| self.button(id, label, action, cx);
        let (online, connected) = (self.online(), self.connected());
        let r = s.inspection.as_ref();
        let detail = r.map_or("Check the local installation.", |r| r.detail.as_str());
        let (label, action) = next_step(s, online, ui.terms_ok);
        let mut body = UiSurface::col();
        if s.pending().next().is_some() {
            let open = button(
                "visa-proposals",
                "Review proposals",
                Page(VisaPage::Activity),
            );
            body = body.child(Row::sub(
                "Agent proposals",
                "Review before submitting.",
                open,
                cx,
            ));
        }
        let manage = |id| button(id, "Manage card & agents ↗", Link(AGENTS));
        if let Some(a) = s.account.as_ref().filter(|_| connected) {
            if !s.ready() {
                let fix = button("visa-fix", label, action);
                body = body.child(Row::sub("Check Visa CLI", detail.to_owned(), fix, cx));
            }
            let metrics = [
                ("Last known balance", format_ousd(a.balance), "Wallet"),
                ("Last known allowance", format_ousd(a.allowance), "Agent"),
            ];
            let actions = [
                button("visa-work", "Find work", Page(VisaPage::Tasks)).primary(),
                button("visa-refresh", "Refresh", Run(Refresh)),
                button("visa-wallet", "View Visa wallet ↗", Link(WALLET)),
                manage("visa-agents"),
                button("visa-drafts", "My drafts", Drafts),
            ];
            body = body
                .child(MetricStrip::tuples(metrics, cx))
                .child(UiSurface::row_wrap().children(actions));
        } else {
            let next = UiSurface::row_wrap().children(
                (online || !s.ready()).then(|| button("visa-next", label, action).primary()),
            );
            body = body.child(Row::sub("Visa CLI Work", detail.to_owned(), next, cx));
            let mut actions = UiSurface::row_wrap();
            if online {
                actions = actions
                    .child(button("visa-console", "Open Visa Console ↗", Link(CONSOLE)))
                    .child(button("visa-docs", "Read the docs ↗", Link(DOCS)));
            }
            let browse = match s.workspace.drafts.len() {
                0 => "Browse drafts".to_owned(),
                n => format!("Open drafts ({n})"),
            };
            body = body.child(actions.child(self.button("visa-drafts", &browse, Drafts, cx)));
            if s.ready() && online && (!ui.terms_ok || !s.enabled()) {
                body = body.child(self.consent(s.enabled(), cx));
            }
            let needs_node = r.is_some_and(VisaInspection::needs_node);
            let step = |title, status| Row::sub(title, status, UiSurface::row_wrap(), cx);
            let installed = pick(s.ready(), "Done", pick(needs_node, "Needs Node", "Next"));
            let verify = s.ready() && online && s.account.is_none();
            let agent = pick(
                s.account.is_some(),
                "Saved",
                pick(verify, "Next", "Waiting"),
            );
            let earn = pick(s.account.is_some(), "Next", "Waiting");
            let steps = [
                step("1. Install Visa CLI", installed),
                step("2. Connect your Visa agent", agent),
                step("3. Find tasks", earn),
            ];
            body = body.child(FormPageBuilder::group_section(
                "visa-start",
                "Get started",
                None,
                steps,
                None,
                cx,
            ));
        }
        if let Some(a) = &s.account {
            let mut rows = Vec::new();
            if !connected {
                let balance = format_ousd(a.balance);
                let allowance = format_ousd(a.allowance);
                rows.push(Row::kv_sub("Last known balance", "Wallet", balance, cx));
                rows.push(Row::kv_sub(
                    "Last known agent allowance",
                    "Agent",
                    allowance,
                    cx,
                ));
            }
            let agent = Format::middle_truncate(&a.agent, 18);
            let wallet = if a.wallet.is_empty() {
                "Unverified".to_owned()
            } else {
                Format::middle_truncate(&a.wallet, 18)
            };
            let note = format!(
                "Last checked {}. Visa agents can share a wallet.",
                timestamp(a.refreshed)
            );
            rows.push(Row::kv_sub("Agent", a.name.clone(), agent, cx));
            rows.push(Row::kv_sub("Wallet", "Visa", wallet, cx));
            rows.push(UiSurface::quiet(note, cx).into_any_element());
            if !a.ready_to_submit() {
                rows.push(
                    UiSurface::quiet(
                        "Refresh to verify the Visa directory and wallet before submitting.",
                        cx,
                    )
                    .into_any_element(),
                );
            }
            let title = pick(connected, "Account & wallet", "Saved account");
            body = body.child(FormPageBuilder::group_section(
                "visa-account",
                title,
                None,
                rows,
                None,
                cx,
            ));
        }
        body = body
            .child(UiSurface::quiet(
                "Check card verification in Visa. Purchases are off in Cloak.",
                cx,
            ))
            .child(self.technical(r, cx));
        if s.enabled || s.account.is_some() || s.setting_up {
            let mut access = UiSurface::row_wrap();
            if s.enabled {
                if online {
                    access = access.child(manage("visa-access-agents"));
                }
                access = access.child(button("visa-disable", "Disable in Cloak", Run(Disable)));
            }
            let arm = Arm(VisaConfirm::Disconnect);
            access = access.child(button("visa-disconnect", "Disconnect…", arm));
            body = body.child(Row::sub("Access", "On this device", access, cx));
        }
        body
    }

    fn consent(&self, enabled: bool, cx: &Cx) -> Div {
        let disabled = self.busy.is_some() || self.service.has_external_readonly_host();
        let terms = ("visa-terms", "I agree", self.ui.terms_ok, disabled);
        let on_terms = cx.listener(|v, checked: &bool, _, cx| {
            v.ui.terms_ok = *checked;
            v.clear_review();
            cx.notify();
        });
        let copy = "I accept the terms for free (0 OUSD) submissions. Card details stay with Visa.";
        let mut rows =
            UiSurface::col().child(Row::check("Wallet & Visa terms", copy, terms, on_terms, cx));
        if !enabled {
            let spec = (
                "visa-disclosure",
                "I understand",
                self.ui.disclosure_ok,
                disabled,
            );
            let on_change = cx.listener(|v, checked: &bool, _, cx| {
                v.ui.disclosure_ok = *checked;
                v.clear_review();
                cx.notify();
            });
            let copy = "Visa connects without Tor. Submissions and OUSD transfers are public.";
            rows = rows.child(Row::check("Direct connection", copy, spec, on_change, cx));
        }
        rows
    }

    fn technical(&self, inspection: Option<&VisaInspection>, cx: &Cx) -> Div {
        const INSTALL: &str = r#"npm install -g --prefix "$HOME/.local/share/cloak/visa-cli" --ignore-scripts @visa/cli@5.0.1"#;
        const PROMPT: &str = "Check my Visa CLI 5.0.1 installation for Cloak. Explain any missing steps. Do not connect or submit work.";
        let button = |id, label, action| self.button(id, label, action, cx);
        let show = |open| pick(open, "Hide", "Show");
        let toggle = button("visa-details", show(self.ui.details), Details);
        let mut body = UiSurface::col().child(Row::sub(
            "Setup & technical details",
            "Visa CLI",
            toggle,
            cx,
        ));
        if !self.ui.details {
            return body;
        }
        if let Some(r) = inspection {
            let version = r.version.as_deref().unwrap_or("—");
            let value = format!("Found {version} · Expected {}", r.expected_version);
            body = body.child(Row::sub(
                "Visa CLI version",
                value,
                button("visa-inspect", "Check again", Run(Inspect)),
                cx,
            ));
            if let Some(fp) = &r.fingerprint {
                let toggle = button("visa-fp", show(self.ui.show_fp), Fingerprint);
                body = body.child(Row::sub("Fingerprint", "SHA-256", toggle, cx));
                if self.ui.show_fp {
                    body = body.child(UiSurface::selectable_mono("visa-hash", fp.clone(), cx));
                }
            }
        }
        let isolated = std::env::var_os("CLOAK_VISA_CLI_PREFIX").is_some_and(|p| !p.is_empty());
        if isolated {
            body = body.child(UiSurface::quiet(
                "Use the installer in Overview for this build’s private Visa CLI folder.",
                cx,
            ));
        }
        for (id, title, text) in [
            ("visa-install", "Manual install", INSTALL),
            ("visa-prompt", "Coding-agent prompt", PROMPT),
        ] {
            if isolated && id == "visa-install" {
                continue;
            }
            body = body
                .child(
                    UiSurface::bar()
                        .child(title)
                        .child(button(id, "Copy", CopyText(text))),
                )
                .child(UiSurface::selectable_mono(format!("{id}-text"), text, cx));
        }
        body
    }

    fn open_draft(
        disabled: bool,
        id: (&'static str, usize),
        label: &'static str,
        task: &str,
        proposal: Option<String>,
        cx: &Cx,
    ) -> Button {
        let key = task.to_owned();
        let click = cx.listener(move |v, _, w, cx| {
            let Some(s) = &v.ui.snapshot else { return };
            let work = &s.workspace;
            let saved = work.drafts.get(&key).cloned();
            let draft = saved.or_else(|| {
                let listing = work.results.iter().find(|l| l.task.id == key)?;
                Some(VisaDraft {
                    task: listing.task.clone(),
                    revision: 0,
                    text: String::new(),
                    files: Vec::new(),
                })
            });
            if let Some(d) = draft {
                v.select(Some(d), proposal.clone(), w, cx);
            }
        });
        Btn::of(id, label, Btn::Ghost, disabled, click)
    }

    fn tasks(&self, s: &VisaSnapshot, i: &VisaInputs, cx: &Cx) -> Div {
        let ui = &self.ui;
        let work = &s.workspace;
        let button = |id, label, action| self.button(id, label, action, cx);
        let mut body = UiSurface::col();
        if self.online() {
            let mut search = UiSurface::bar()
                .child(Input::new(&i.search).disabled(self.busy.is_some() || !self.allowed(Find)))
                .child(button("visa-find", "Find tasks", Run(Find)));
            if work.alternative
                && work.results.is_empty()
                && work.query == i.search.read(cx).value().trim()
            {
                search = search.child(button("visa-all", "Include all", Run(IncludeAll)));
            }
            body = body.child(search);
            if !self.connected() {
                body = body.child(UiSurface::quiet("Connect in Overview to find tasks.", cx));
            }
        }
        if let Some(searched) = work.searched {
            let query = if work.query.is_empty() {
                "All topics"
            } else {
                &work.query
            };
            let scope = pick(
                work.unrestricted,
                "All tasks · Draft only",
                "Verified search",
            );
            let count = Format::plural(work.results.len(), "result", "results");
            let partial = pick(work.partial, " · Partial results", "");
            body = body.child(UiSurface::quiet(
                format!(
                    "Last search · {query} · {scope} · {count}{partial} · {}",
                    timestamp(Some(searched))
                ),
                cx,
            ));
        }
        let mut rows = Vec::new();
        let count = self
            .work_view
            .upgrade()
            .map_or(0, |w| w.read(cx).visa_active_tempo_tasks.len());
        if count > 0 {
            let tempo = Format::plural(count, "reserved task", "reserved tasks");
            rows.push(Row::kv_sub("Tempo", "Existing Visa submissions", tempo, cx));
        }
        let saved = ui.selected.as_ref();
        let files = saved.map_or(&[][..], |d| d.files.as_slice());
        let reserved = saved.is_some_and(|d| self.reserved(d, cx));
        let waiting = saved.and_then(|d| s.waiting(d)).is_some();
        let listing = saved.and_then(|d| work.results.iter().find(|l| l.task.id == d.task.id));
        let changed = listing.zip(saved).is_some_and(|(l, d)| l.task != d.task);
        let text = i.draft.read(cx).value();
        let dirty = &*text != saved.map_or("", |d| d.text.as_str());
        let busy = self.busy.is_some();
        let open = |id, label, task| Self::open_draft(busy || dirty, id, label, task, None, cx);
        let name = match saved {
            Some(d) if d.revision > 0 => format!("{} · Version {}", d.task.title, d.revision),
            Some(d) => d.task.title.clone(),
            None => "New draft".to_owned(),
        };
        let mut actions = UiSurface::row_wrap();
        if let Some(d) = saved.filter(|d| d.task.source.is_some() || listing.is_some()) {
            let task = listing.map_or(&d.task, |l| &l.task);
            let name = pick(changed, "Updated task", "Task");
            body = body
                .child(UiSurface::quiet(
                    format!(
                        "{name} · {} · Reward {} · Due {}",
                        task.id,
                        format_ousd(task.reward),
                        timestamp(task.due)
                    ),
                    cx,
                ))
                .child(
                    UiSurface::v_scroll("visa-brief-scroll")
                        .max_h(px(180.))
                        .child(UiSurface::selectable_text(
                            "visa-brief",
                            format!("{}\n{}", task.title, task.description),
                            cx,
                        )),
                );
            if changed && !reserved && files.is_empty() {
                actions = actions.child(
                    button("visa-update-brief", "Save with updated task", UpdateBrief)
                        .disabled(busy || dirty || !self.allowed(Save) || text.trim().is_empty()),
                );
            }
        }
        if files.is_empty() {
            let disabled = busy || !self.allowed(Save) || reserved;
            rows.push(
                Textarea::new(&i.draft)
                    .h(px(112.))
                    .disabled(disabled)
                    .into_any_element(),
            );
            let no_save = disabled || !dirty || text.trim().is_empty() || text.len() > 64 * 1024;
            let save = button("visa-save", "Save draft", Run(Save)).disabled(no_save);
            actions = actions.child(if dirty { save.primary() } else { save });
        } else {
            rows.push(UiSurface::quiet(
                "Review checks saved files for changes and flags. Check the originals before sharing. Contents are hidden here.",
                cx,
            ).into_any_element());
            for file in files {
                let title = file["name"].as_str().unwrap_or("Saved file").to_owned();
                let size = file["size"]
                    .as_u64()
                    .map(|n| format!("{n} bytes"))
                    .unwrap_or_else(|| "Size unknown".to_owned());
                rows.push(Row::kv_sub(title, "Saved attachment", size, cx));
            }
            if !reserved {
                actions = actions.child(button(
                    "visa-remove",
                    "Remove copies",
                    Arm(VisaConfirm::ClearFiles),
                ));
            }
        }
        let no_review = busy
            || dirty
            || saved
                .is_none_or(|d| d.revision == 0 || (files.is_empty() && text.trim().is_empty()));
        let review = button("visa-review", "Review", Run(Review)).disabled(no_review);
        let reopen = button("visa-reopen", "Saved drafts", Run(State)).disabled(busy || dirty);
        actions = actions.child(review).child(reopen);
        if saved.is_some() && self.allowed(Save) {
            let label = pick(dirty, "Edit as copy", "New draft");
            actions = actions.child(button("visa-new", label, NewDraft));
        }
        if self.can_submit(cx) && ui.confirm.is_none() {
            let label = pick(waiting, "Continue (0 OUSD)", "Submit (0 OUSD)");
            actions =
                actions.child(button("visa-submit", label, Arm(VisaConfirm::Submit)).primary());
        }
        let hint = match saved {
            _ if self.can_submit(cx) => {
                "Check the reviewed work and task details before confirming."
            }
            _ if text.len() > 64 * 1024 => "Keep draft text under 64 KB.",
            _ if dirty => "Unsaved. Save before locking or closing the window.",
            _ if reserved && !waiting => "Check the original submission in Activity.",
            _ if changed && reserved => "Task changed. Check the original submission in Activity.",
            _ if changed && !files.is_empty() => {
                "This task changed. Remove saved copies before saving a text draft with the updated task."
            }
            _ if changed => {
                "The task changed. Read the updated details before saving a new version."
            }
            Some(d) if d.task.source.is_some() && listing.is_none() => {
                "Find this task again to check its current terms."
            }
            _ if listing.is_some_and(|l| !l.free()) => {
                "Draft only. This listing is not eligible for a free submission."
            }
            _ if ui.review_clean == Some(true) && !self.connected() => {
                "Connect in Overview before submitting."
            }
            _ if ui.review_clean == Some(true)
                && !s.account.as_ref().is_some_and(VisaAccount::ready_to_submit) =>
            {
                "Refresh the account in Overview to check the Visa wallet."
            }
            _ if waiting => "Review the original draft to continue the same submission.",
            Some(d) if d.task.source.is_none() => {
                "Local draft. Choose a task from search results to submit work."
            }
            _ => "Save and review locally before submitting.",
        };
        rows.push(Row::sub(name, hint, actions, cx));
        body = body.child(UiSurface::group_rows("visa-runtime-group", rows, cx));
        let filter_drafts = ui.show_choices && work.drafts.len() > 5;
        let filter_results = work.results.len() > 5;
        if filter_drafts || filter_results {
            body = body.child(Input::new(&i.filter));
        }
        let query = i.filter.read(cx).value().to_lowercase();
        if ui.show_choices {
            let mut drafts = Vec::new();
            for (index, d) in work.drafts.values().enumerate() {
                if !filter_drafts || d.task.title.to_lowercase().contains(&query) {
                    let open = open(("visa-open", index), "Reopen", &d.task.id);
                    drafts.push(Row::sub(
                        Format::end_truncate(&d.task.title, 60),
                        format!(
                            "Version {} · {}",
                            d.revision,
                            Format::middle_truncate(&d.task.id, 20)
                        ),
                        open,
                        cx,
                    ));
                }
            }
            body = body.child(list("visa-saved", drafts, true, 320., cx));
        }
        if !work.results.is_empty() {
            let mut results = Vec::new();
            for (index, l) in work.results.iter().enumerate() {
                if filter_results && !l.task.title.to_lowercase().contains(&query) {
                    continue;
                }
                let d = work.drafts.get(&l.task.id);
                let label = pick(d.is_some(), "Open", "Draft");
                let open = open(("visa-task", index), label, &l.task.id);
                let note = pick(l.free(), "0 OUSD limit", "Draft only");
                let reward = format_ousd(l.task.reward);
                results.push(Row::sub(
                    Format::end_truncate(&l.task.title, 80),
                    format!(
                        "{reward} · {note} · Due {} · {}",
                        timestamp(l.task.due),
                        Format::middle_truncate(&l.task.id, 20)
                    ),
                    open,
                    cx,
                ));
            }
            body = body.child(list("visa-listings", results, filter_results, 360., cx));
        }
        body
    }

    fn activity(&self, s: &VisaSnapshot, inputs: &VisaInputs, cx: &Cx) -> Div {
        let mut body = UiSurface::col();
        let mut proposals = Vec::new();
        let editing = self.busy.is_some() || self.dirty(cx);
        let no_dismiss = self.busy.is_some() || !self.allowed(DismissProposal);
        for (index, p) in s.pending().enumerate() {
            let mut actions = UiSurface::row_wrap();
            let current = s.proposal_current(p);
            if current {
                let open = Self::open_draft(
                    editing,
                    ("visa-proposal", index),
                    "Open",
                    &p.task_id,
                    Some(p.id.clone()),
                    cx,
                );
                actions = actions.child(open);
            }
            let id = p.id.clone();
            actions = actions.child(Btn::of(
                ("visa-dismiss", index),
                "Dismiss",
                Btn::Ghost,
                no_dismiss,
                cx.listener(move |v, _, _, cx| v.run(DismissProposal, None, Some(id.clone()), cx)),
            ));
            let reason = Format::end_truncate(&p.rationale, 120);
            let effect = Format::end_truncate(&p.exact_effect, 120);
            proposals.push(Row::sub(
                p.task_title.clone(),
                if current {
                    format!("{reason} · {effect} · 0 OUSD")
                } else {
                    "Expired or changed. Request a new proposal.".to_owned()
                },
                actions,
                cx,
            ));
        }
        if !proposals.is_empty() {
            body = body.child(FormPageBuilder::group_section(
                "visa-pending",
                "Agent proposals",
                None,
                proposals,
                None,
                cx,
            ));
        }
        if !s.submissions.is_empty() {
            let disabled = self.busy.is_some() || !self.allowed(Check);
            let rows = s.submissions.iter().enumerate().map(|(index, submission)| {
                let id = submission.id;
                let label = match submission.outcome {
                    VisaOutcome::Submitted => "Submitted · Payout unconfirmed",
                    VisaOutcome::Declined => "Declined",
                    _ if !submission.matches_account => {
                        "Reconnect the original agent to check status."
                    }
                    VisaOutcome::Waiting => "Waiting for owner · Check status after visiting Visa.",
                    VisaOutcome::Unknown => "Outcome unknown · Check before trying again.",
                };
                let mut actions = UiSurface::row_wrap();
                if submission.matches_account
                    && matches!(
                        submission.outcome,
                        VisaOutcome::Waiting | VisaOutcome::Unknown
                    )
                {
                    actions = actions.child(Btn::of(
                        ("visa-check", index),
                        "Check status",
                        Btn::Ghost,
                        disabled,
                        cx.listener(move |v, _, _, cx| v.run(Check, Some(id), None, cx)),
                    ));
                    if s.workspace
                        .drafts
                        .get(&submission.task)
                        .is_some_and(|d| s.waiting(d) == Some(id))
                    {
                        actions = actions.child(Self::open_draft(
                            editing,
                            ("visa-continue", index),
                            "Review draft",
                            &submission.task,
                            None,
                            cx,
                        ));
                    }
                }
                Row::sub(submission.title.clone(), label, actions, cx)
            });
            body = body.child(FormPageBuilder::group_section(
                "visa-submissions",
                "Submissions",
                None,
                rows,
                None,
                cx,
            ));
        }
        if s.activity.is_empty() {
            return body.child(UiSurface::quiet("No local activity yet.", cx));
        }
        let long = s.activity.len() > 5;
        if long {
            body = body.child(Input::new(&inputs.event_filter));
        }
        let query = inputs.event_filter.read(cx).value().to_lowercase();
        let events = s
            .activity
            .iter()
            .filter(|e| !long || e.title.to_lowercase().contains(&query))
            .map(|e| {
                let time = timestamp(Some(e.time));
                Row::kv_sub(e.title.clone(), "Local activity", time, cx)
            })
            .collect();
        body.child(list("visa-events", events, long, 320., cx))
    }
}

fn list(
    id: &'static str,
    rows: Vec<AnyElement>,
    scroll: bool,
    height: f32,
    cx: &App,
) -> AnyElement {
    if rows.is_empty() {
        return UiSurface::quiet("No matching records.", cx).into_any_element();
    }
    let group = UiSurface::group_rows(id, rows, cx);
    if scroll {
        UiSurface::v_scroll(format!("{id}-scroll"))
            .max_h(px(height))
            .child(group.flex_shrink_0())
            .into_any_element()
    } else {
        group.into_any_element()
    }
}

impl Render for VisaPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.ensure_mounted(w, cx);
        let mut body = UiSurface::col().min_w_0();
        if !self.is_visible {
            return body;
        }
        let pages = SectionTabs::choices(
            "visa-page",
            VisaPage::ITEMS,
            self.ui.page,
            cx.processor(Self::change_page),
        );
        body = self.status(body.child(pages), cx);
        if let Some((s, i)) = self.ui.snapshot.as_ref().zip(self.ui.inputs.as_ref()) {
            body = body.child(match self.ui.page {
                VisaPage::Overview => self.overview(s, cx),
                VisaPage::Tasks => self.tasks(s, i, cx),
                VisaPage::Activity => self.activity(s, i, cx),
            });
        } else if self.busy.is_none() && self.ui.error.is_none() {
            body = body.child(self.button(
                "visa-check-install",
                "Check installation",
                Run(Inspect),
                cx,
            ));
        }
        body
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
                "state": state, "expectedVersion": "5.0.1", "detail": "Installation",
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
