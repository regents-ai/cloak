//! Window-local Visa setup, screened work, local drafting, and owner-confirmed submissions.
use super::pick;
use super::schema::{VisaDraft, VisaLocalResult, WorkTabId, visa_local_action};
use super::state::WorkWorkbenchView;
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AbortSlot, AppSession, CloakSphere, GuardToken, spawn_guarded};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::visa::{self, Brief, Command, Command::*, Request, VisaProposal};
use cloak_desktop_service::DesktopService;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, CloudSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, action_group, btn, capped_input, check_row, choice_strip, col,
    end_truncate, grouped_rows, human_plural, kv_sub, metrics_rows, middle_truncate, notice_banner,
    quiet_value, row_sub, row_wrap, section_sub, selectable_mono, selectable_text, toggle_btn,
    v_scroll, wrap_bar,
};
use gpui_kit::component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, Global, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, WeakEntity, Window, WindowId, px,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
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

impl VisaAccount {
    fn ready_to_submit(&self) -> bool {
        matches!(
            self.directory.as_str(),
            "production" | "https://agenticdirectory.visa.com"
        ) && cloak_core::vault::is_valid_evm_address(&self.wallet)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisaListing {
    task: Brief,
    deposit: Option<u64>,
    fee_cap: Option<u64>,
    eligible: bool,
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
#[serde(rename_all = "camelCase")]
struct VisaWorkspaceData {
    drafts: BTreeMap<String, VisaDraft>,
    #[serde(default)]
    recorded_payouts: BTreeMap<Uuid, u64>,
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
        self.inspection.as_ref().is_some_and(|r| r.ready)
    }
}

const CONSOLE: &str = "https://app.visacli.sh";
const DOCS: &str = "https://app.visacli.sh/docs/client-integrations";
const AGENTS: &str = "https://app.visacli.sh/agents";
const WALLET: &str = "https://app.visacli.sh/wallet";
const MCP_PROMPT: &str = concat!(
    "Use Cloak's local Visa MCP tools (cloak_visa_status, cloak_visa_list_tasks, ",
    "cloak_visa_draft_save, cloak_visa_review_draft, cloak_visa_propose_submission) ",
    "to draft and stage a free 0 OUSD bounty submission for my review. ",
    "Never bypass Cloak's disclosure checks or spend funds."
);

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

fn format_plain_ousd(micros: u64) -> String {
    let value = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
    value.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn parse_ousd_micros(raw: &str) -> Option<u64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let (whole, frac) = match text.split_once('.') {
        Some((w, f)) if !w.is_empty() && !f.is_empty() && f.len() <= 6 => (w, f),
        None => (text, ""),
        _ => return None,
    };
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole_val = whole.parse::<u64>().ok()?;
    let frac_val = format!("{frac:0<6}").parse::<u64>().ok()?;
    whole_val.checked_mul(1_000_000)?.checked_add(frac_val)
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
enum VisaNavTarget {
    Boundless,
    Apps,
    Taskmarket,
}

#[derive(Clone, Copy)]
enum VisaAction {
    Run(Command),
    Page(VisaPage),
    Drafts,
    Settings,
    Nav(VisaNavTarget),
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
    AttachFiles,
    ComposeChat,
}

use VisaAction::*;

fn next_step(s: &VisaSnapshot, online: bool, terms: bool) -> (&'static str, VisaAction) {
    use VisaRuntimeState::*;
    let Some(r) = &s.inspection else {
        return ("Check installation", Run(Inspect));
    };
    if !r.ready {
        return match (r.state, online && r.can_install) {
            (NotInstalled | NodeMissing | NodeUnverified, true) => {
                ("Install Visa CLI", Run(Install))
            }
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
        !s.locked
            && s.service_generation == token.service_gen
            && s.policy_epoch == token.policy_epoch
            && s.security_profile == SecurityProfile::PrivateCloud
            && !s.offline_session_enforced
    })
}

#[derive(Default)]
struct VisaUiGlobal {
    windows: BTreeMap<String, Entity<VisaPanelView>>,
}

impl Global for VisaUiGlobal {}

struct VisaInputs {
    search: Entity<InputState>,
    filter: Entity<InputState>,
    event_filter: Entity<InputState>,
    payout: Entity<InputState>,
    draft: Entity<TextareaState>,
}

#[derive(Default)]
struct VisaUi {
    page: VisaPage,
    inputs: Option<VisaInputs>,
    snapshot: Option<VisaSnapshot>,
    selected: Option<VisaDraft>,
    active_proposal_id: Option<String>,
    payout_target: Option<Uuid>,
    free_only: bool,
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
        issued: Instant,
    },
}

enum Reply {
    Snapshot(Box<VisaSnapshot>),
    Local(VisaLocalResult),
    Composed { task_id: String, prompt: String },
}

struct RunArgs {
    operation: Option<Uuid>,
    proposal: Option<String>,
    replacement: Option<VisaDraft>,
    stage_paths: Option<Vec<PathBuf>>,
    payout_text: Option<String>,
}

impl RunArgs {
    fn none() -> Self {
        Self {
            operation: None,
            proposal: None,
            replacement: None,
            stage_paths: None,
            payout_text: None,
        }
    }
}

type Cx<'a> = Context<'a, VisaPanelView>;

struct VisaPanelView {
    work_view: WeakEntity<WorkWorkbenchView>,
    session: Entity<AppSession>,
    service: DesktopService,
    window_id: String,
    project_id: Option<Uuid>,
    bound_win: Option<WindowId>,
    _close: Option<gpui_kit::Subscription>,
    last_posture: (Option<GuardToken>, BreakUiMode),
    is_visible: bool,
    op_gen: u64,
    slot: AbortSlot,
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
        let panel = cx
            .try_global::<VisaUiGlobal>()
            .and_then(|g| g.windows.get(key))
            .cloned();
        if s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            if let Some(panel) = panel {
                panel.update(cx, |v, _| v.suspend(s.locked));
            }
            let reason = pick(s.locked, "Unlock to see drafts.", "Exit preview to edit.");
            return col()
                .child(section_sub("Visa", "Drafts stay on this device.", cx))
                .child(notice_banner(NoticeTone::Neutral, reason, None, cx))
                .into_any_element();
        }
        panel
            .unwrap_or_else(|| {
                let work = cx.entity();
                let panel = cx.new(|cx| VisaPanelView::new(self, work, cx));
                cx.default_global::<VisaUiGlobal>()
                    .windows
                    .insert(key.clone(), panel.clone());
                panel
            })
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
        let terms_ok = work.service.visa_terms_accepted_readonly();
        let project_id = work.service.active_project_id_readonly();
        Self {
            work_view: owner.downgrade(),
            session: work.session.clone(),
            service: work.service.clone(),
            window_id: work.window_id.clone(),
            project_id,
            last_posture: (None, BreakUiMode::Normal),
            is_visible: false,
            bound_win: None,
            _close: None,
            op_gen: 0,
            slot: AbortSlot::default(),
            busy: None,
            ui: VisaUi {
                terms_ok,
                ..VisaUi::default()
            },
        }
    }

    fn cancel_in_flight(&mut self) {
        self.op_gen = self.op_gen.wrapping_add(1);
        // Abort this window’s worker without cancelling requests in other windows.
        self.slot.abort_now();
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
        self.ui.payout_target = None;
        self.is_visible = false;
        if reset {
            self.ui = VisaUi::default();
        }
    }

    fn visible(&self, cx: &App) -> bool {
        self.work_view.upgrade().is_some_and(|work| {
            let v = work.read(cx);
            v.is_visible
                && v.active_tab == WorkTabId::Visa
                && v.workspace.upgrade().is_some_and(|ws| {
                    let ws = ws.read(cx);
                    ws.active_sphere == CloakSphere::Work && !ws.help_open
                })
        })
    }

    fn guard(&self, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        let mode = cloak_ui_kit::break_ui_mode_for(&self.window_id, cx);
        let posture = GuardToken::from_session(s, 0, None, false);
        if !self.is_visible || !self.visible(cx) || self.last_posture != (posture, mode) {
            return None;
        }
        GuardToken::from_session(s, self.op_gen, Some("visa"), false)
    }

    fn sync(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx);
        let mode = cloak_ui_kit::break_ui_mode_for(&self.window_id, cx);
        let posture = (GuardToken::from_session(s, 0, None, false), mode);
        let visible = self.visible(cx) && !s.locked && mode == BreakUiMode::Normal;
        let next_project = if visible {
            self.service.active_project_id_readonly()
        } else {
            self.project_id
        };
        let project_changed = visible && next_project != self.project_id;
        if self.last_posture == posture && self.is_visible == visible && !project_changed {
            return;
        }
        let reset = s.locked
            || self
                .last_posture
                .0
                .is_some_and(|p| p.service_gen != s.service_generation)
            || project_changed;
        let was_locked_or_init = self.last_posture.0.is_none();
        self.suspend(reset);
        self.project_id = next_project;
        self.last_posture = posture;
        self.is_visible = visible;
        if visible && (reset || was_locked_or_init) {
            self.ui.terms_ok = self.service.visa_terms_accepted_readonly();
        }
        if !self.online() {
            self.ui.disclosure_ok = false;
        }
        if visible && self.bound_win.is_some() {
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
            let key = self.window_id.clone();
            let owner = cx.weak_entity();
            self._close = Some(cx.on_window_closed(move |cx, closed| {
                if closed == id {
                    let windows = &mut cx.global_mut::<VisaUiGlobal>().windows;
                    if windows.get(&key).is_some_and(|panel| owner == *panel)
                        && let Some(panel) = windows.remove(&key)
                    {
                        panel.update(cx, |v, _| v.cancel_in_flight());
                    }
                }
            }));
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
            let search = cx.new(|cx| capped_input(w, cx, "Search public tasks", 200));
            let filter = cx.new(|cx| capped_input(w, cx, "Filter by title", 128));
            let event_filter = cx.new(|cx| capped_input(w, cx, "Filter activity", 128));
            let payout = cx.new(|cx| capped_input(w, cx, "OUSD received (e.g. 5.25)", 24));
            let draft = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .rows(4)
                    .soft_wrap(true)
                    .placeholder("Write a local draft…")
            });
            for input in [&search, &filter, &event_filter, &payout] {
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
                payout,
                draft,
            });
            if self.ui.snapshot.is_none() && self.busy.is_none() {
                self.run(Inspect, None, None, cx);
            }
        }
    }

    fn allowed(&self, cmd: Command) -> bool {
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
        self.run_args(
            cmd,
            RunArgs {
                operation,
                proposal,
                ..RunArgs::none()
            },
            cx,
        );
    }

    fn run_args(&mut self, cmd: Command, args: RunArgs, cx: &mut Cx) {
        if self.busy.is_some() || !self.allowed(cmd) {
            return;
        }
        let Some(token) = self.guard(cx) else { return };
        let ui = &self.ui;
        let Some(inputs) = &ui.inputs else { return };
        let snapshot = ui.snapshot.as_ref();
        let account = snapshot.and_then(|s| s.account.as_ref());
        let draft = ui.selected.as_ref();
        let payload = draft.filter(|_| matches!(cmd, ClearFiles | Submit | Compose | Stage));
        let query = match cmd {
            Find | IncludeAll => Some(inputs.search.read(cx).value().to_string()),
            _ => None,
        };
        let stage_task = if cmd == Stage {
            payload.map(|d| d.task.clone()).or_else(|| {
                let first_name = args
                    .stage_paths
                    .as_ref()
                    .and_then(|p| p.first())
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("Attached files");
                Some(Brief {
                    id: Uuid::new_v4().to_string(),
                    title: end_truncate(first_name, 56),
                    description: String::new(),
                    flagged: false,
                    reward: None,
                    source: None,
                    due: None,
                    review_seconds: None,
                })
            })
        } else {
            payload.map(|d| d.task.clone())
        };
        let req_text = match cmd {
            RecordPayout => args.payout_text,
            Stage => Some(String::new()),
            Compose => payload.map(|_| String::new()),
            _ => payload.map(|d| d.text.clone()),
        };
        let req_revision = match cmd {
            Stage => Some(payload.map_or(0, |d| d.revision)),
            _ => payload.map(|d| d.revision),
        };
        let project = self.project_id;
        let epoch = visa::epoch();
        let compose_task_id = (cmd == Compose)
            .then(|| payload.map(|d| d.task.id.clone()))
            .flatten();
        let request = Request {
            project,
            profile: token.profile,
            offline: token.offline,
            terms: ui.terms_ok,
            command: cmd,
            epoch: Some(epoch),
            agent: account.map(|a| a.agent.clone()),
            wallet: account.map(|a| a.wallet.clone()),
            operation: args.operation,
            proposal_id: if cmd == Submit {
                ui.active_proposal_id.clone()
            } else {
                args.proposal
            },
            expected_policy_epoch: snapshot.map(|s| s.policy_epoch),
            task: stage_task,
            text: req_text,
            revision: req_revision,
            files: None,
            query,
            disclosure: (cmd == Enable && ui.disclosure_ok).then_some(1),
        };
        let local = matches!(cmd, Save | Review);
        let local_draft = args
            .replacement
            .or_else(|| draft.filter(|_| local).cloned());
        let text = local.then(|| inputs.draft.read(cx).value().to_string());
        let stage_paths = args.stage_paths;
        let bg = cx.background_executor().clone();
        let service = self.service.clone();
        let generation = token.service_gen;
        let operation = args.operation;
        self.clear_review();
        self.ui.error = None;
        self.op_gen = self.op_gen.wrapping_add(1);
        let live = Arc::new(AtomicBool::new(true));
        let cancel = live.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (
                &self.slot,
                Some(Box::new(move || cancel.store(false, Ordering::Release))),
            ),
            Self::guard,
            async move {
                if let Some(text) = text {
                    return visa_local_action(
                        &service,
                        generation,
                        project,
                        cmd,
                        local_draft,
                        text,
                    )
                    .await
                    .map(Reply::Local);
                }
                let mut request = request;
                if let Some(paths) = stage_paths {
                    let selections = bg
                        .spawn(async move { visa::read_selections_from_paths(&paths) })
                        .await
                        .map_err(|e| e.to_string())?;
                    request.files = Some(selections);
                }
                let policy = || {
                    online_cmd(cmd) && live.load(Ordering::Acquire) && live_online(&service, token)
                };
                if cmd == Submit {
                    service.confirm_visa_publication(generation).await?;
                }
                let reply = visa::run_in(&service.data_dir(), request, policy)
                    .await
                    .map_err(|e| e.to_string())?;
                let parsed: VisaSnapshot = serde_json::to_value(reply)
                    .and_then(serde_json::from_value)
                    .map_err(|e| e.to_string())?;
                if cmd == Compose {
                    let prompt = parsed
                        .message
                        .clone()
                        .ok_or_else(|| "Could not prepare the brief for local Chat.".to_owned())?;
                    let task_id = compose_task_id.unwrap_or_default();
                    return Ok(Reply::Composed { task_id, prompt });
                }
                Ok(Reply::Snapshot(Box::new(parsed)))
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
            Ok(Reply::Composed { task_id, prompt }) => {
                let _ = self
                    .service
                    .workspace_open_isolated_work_thread("visa", &task_id, &prompt);
                let win_id = self.bound_win;
                let work_weak = self.work_view.clone();
                cx.defer(move |cx| {
                    let handle = win_id
                        .and_then(|id| cx.windows().into_iter().find(|h| h.window_id() == id));
                    let ws = work_weak
                        .upgrade()
                        .and_then(|work| work.read(cx).workspace.upgrade());
                    if let (Some(handle), Some(ws)) = (handle, ws) {
                        let _ = cx.update_window(handle, |_, w, cx| {
                            ws.update(cx, |ws, cx| {
                                if ws.should_activate_taskmarket_draft(cx) {
                                    ws.select_sphere(CloakSphere::Chat, w, cx);
                                }
                            });
                        });
                    }
                });
                ui.notice = Some(
                    "Opened an isolated local Chat draft with only the brief. Return here to paste and review."
                        .into(),
                );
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
                    ui.details = !r.ready && (!r.can_install || r.needs_node());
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
                                issued: Instant::now(),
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
                    ui.selected = ui
                        .selected
                        .as_ref()
                        .and_then(|d| s.workspace.drafts.get(&d.task.id))
                        .cloned()
                        .or_else(|| {
                            (cmd == Stage)
                                .then(|| s.workspace.drafts.values().find(|d| !d.files.is_empty()))
                                .flatten()
                                .cloned()
                        });
                }
                if matches!(cmd, Disable | Disconnect) {
                    ui.disclosure_ok = false;
                }
                if cmd == State {
                    ui.show_choices = !ui.show_choices;
                }
                ui.notice = s.message.take();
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
            let next = pick(
                self.ui
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.account.is_some()),
                Refresh,
                Connect,
            );
            self.run(next, None, None, cx);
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
            self.ui.error = Some(
                "This link expired or Visa access changed. Continue setup or check the submission again."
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
            self.run(Inspect, None, None, cx);
        }
    }

    fn change_page(&mut self, page: VisaPage, w: &mut Window, cx: &mut Cx) {
        if self.ui.page != page {
            if self.busy.is_some_and(|c| online_cmd(c) || c == Review) {
                self.stop(cx);
            }
            self.clear_review();
            self.ui.payout_target = None;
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

    fn pick_stage_files(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy.is_some() || !self.allowed(Stage) || self.dirty(cx) {
            return;
        }
        let Some(token) = self.guard(cx) else { return };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Choose files to stage for Visa draft".into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = picker.await;
            let _ = weak.update_in(cx, |v, _, cx| {
                if v.guard(cx) != Some(token) {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        v.run_args(
                            Stage,
                            RunArgs {
                                stage_paths: Some(paths),
                                ..RunArgs::none()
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
        let _ = self.work_view.update(cx, |work, cx| {
            if let Some(ws) = work.workspace.upgrade() {
                ws.update(cx, |ws, cx| {
                    ws.navigate_with_return("Visa", back, dest, w, cx);
                });
            }
        });
    }

    fn boundless_balance_summary(&self, cx: &App) -> Option<String> {
        let snap = self.service.snapshot().ok()?;
        let locale = self.session.read(cx).display_locale;
        let pos = snap.positions.iter().find(|p| {
            let id = p.account_id.to_ascii_lowercase();
            let sym = p.observed.display_symbol.as_deref().unwrap_or("");
            (id.contains("boundless") || id.contains("tempo") || id.contains("base"))
                && matches!(sym, "USDC" | "USDC.e")
        })?;
        let formatted = pos.observed.format_with_unit(locale).ok()?;
        Some(format!("Boundless · {formatted}"))
    }

    fn button(&self, id: &'static str, label: &str, action: VisaAction, cx: &Cx) -> Button {
        let busy = self.busy.is_some() && !matches!(action, Stop | Page(_) | Settings | Nav(_));
        let blocked = match action {
            Run(c) => !self.allowed(c),
            Link(_) | Arm(_) | Confirm | AttachFiles => self.service.has_external_readonly_host(),
            _ => false,
        };
        let click = cx.listener(move |v, _, w, cx| v.handle(action, w, cx));
        btn(id, label.to_owned(), Btn::Ghost, busy || blocked, click)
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
                let anchor = pick(offline, SettingsAnchor::OfflineSession, SettingsAnchor::Tor);
                let _ = self
                    .work_view
                    .update(cx, |v, cx| v.open_global_settings(anchor, w, cx));
            }
            Nav(target) => self.navigate_shortcut(target, w, cx),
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
            CopyText(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
                self.ui.notice = Some("Copied to clipboard.".into());
            }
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
                    self.run_args(
                        Save,
                        RunArgs {
                            replacement: Some(updated),
                            ..RunArgs::none()
                        },
                        cx,
                    );
                }
            }
            AttachFiles => self.pick_stage_files(w, cx),
            ComposeChat => self.run(Compose, None, None, cx),
        }
        cx.notify();
    }

    fn status(&self, mut body: Div, cx: &Cx) -> Div {
        let ui = &self.ui;
        let button = |id, label, action| self.button(id, label, action, cx);
        if self.service.has_external_readonly_host() {
            body = body.child(quiet_value("Read-only workspace", cx));
        }
        if self.service.is_fixture_mode() {
            body = body.child(quiet_value(
                "Offline preview. Setup and submission are unavailable.",
                cx,
            ));
        } else if !self.online() {
            body = body.child(row_sub(
                "Local records only.",
                "Visa connects directly and needs Cloud allowed with Strict Offline Session off.",
                button("visa-settings", "Open Settings", Settings),
                cx,
            ));
        }
        if let Some(cmd) = self.busy {
            let label = match cmd {
                Install => "Installing verified Node.js & Visa CLI 5.0.1…",
                Inspect => "Checking Visa CLI…",
                _ => "Updating Visa…",
            };
            let stop =
                (online_cmd(cmd) && cmd != Enable).then(|| button("visa-stop", "Stop", Stop));
            body = body.child(wrap_bar().child(quiet_value(label, cx)).children(stop));
        }
        if let Some(error) = &ui.error {
            body = body
                .child(notice_banner(NoticeTone::ErrorRed, error.clone(), None, cx))
                .child(button("visa-reload", "Reload", Run(Inspect)));
        }
        if let Some(note) = &ui.notice {
            body = body.child(notice_banner(NoticeTone::InfoBlue, note.clone(), None, cx));
        }
        let text = match (&ui.pending_url, ui.confirm) {
            (Some((url, LinkSource::Static)), _) => url.clone(),
            (Some((_, LinkSource::Handoff { operation, .. })), _) => {
                if operation.is_some() {
                    "Review this submission at app.visacli.sh. Return to Activity and check its status."
                        .into()
                } else {
                    "Enter card details only at app.visacli.sh. Then return and choose Continue setup."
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
        body.child(selectable_text("visa-confirm-text", text, cx))
            .child(
                row_wrap()
                    .child(button("visa-confirm", label, Confirm).primary())
                    .child(button("visa-cancel", "Cancel", Cancel)),
            )
    }

    fn workflow_bridge(&self, cx: &Cx) -> Div {
        let button = |id, label, action| self.button(id, label, action, cx);
        let summary = self
            .boundless_balance_summary(cx)
            .unwrap_or_else(|| "Quick links to Cloud, Apps, and Taskmarket".into());
        let links = row_wrap()
            .child(button(
                "visa-bridge-boundless",
                "Boundless Wallet",
                Nav(VisaNavTarget::Boundless),
            ))
            .child(button(
                "visa-bridge-apps",
                "Connected Apps",
                Nav(VisaNavTarget::Apps),
            ))
            .child(button(
                "visa-bridge-mcp",
                "Copy Visa MCP Prompt",
                CopyText(MCP_PROMPT),
            ))
            .child(button(
                "visa-bridge-taskmarket",
                "Taskmarket",
                Nav(VisaNavTarget::Taskmarket),
            ));
        col().child(row_sub("Desktop Wallet & Local Agents", summary, links, cx))
    }

    fn overview(&self, s: &VisaSnapshot, cx: &Cx) -> Div {
        let ui = &self.ui;
        let button = |id, label, action| self.button(id, label, action, cx);
        let (online, connected) = (self.online(), self.connected());
        let r = s.inspection.as_ref();
        let detail = r.map_or("Check the local installation.", |r| r.detail.as_str());
        let (label, action) = next_step(s, online, ui.terms_ok);
        let mut body = col();
        if s.pending().next().is_some() {
            let open = button(
                "visa-proposals",
                "Review proposals",
                Page(VisaPage::Activity),
            );
            body = body.child(row_sub(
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
                body = body.child(row_sub("Check Visa CLI", detail.to_owned(), fix, cx));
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
                .child(metrics_rows(metrics, cx))
                .child(row_wrap().children(actions));
        } else {
            let next = row_wrap().children(
                (online || !s.ready()).then(|| button("visa-next", label, action).primary()),
            );
            body = body.child(row_sub("Visa CLI Work", detail.to_owned(), next, cx));
            let mut actions = row_wrap();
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
            let step = |title, status| row_sub(title, status, row_wrap(), cx);
            let installed = pick(s.ready(), "Done", "Next");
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
            body = body.child(action_group("visa-start", "Get started", None, steps, cx));
        }
        body = body.child(self.workflow_bridge(cx));
        if let Some(a) = &s.account {
            let mut rows = Vec::new();
            if !connected {
                let balance = format_ousd(a.balance);
                let allowance = format_ousd(a.allowance);
                rows.push(kv_sub("Last known balance", "Wallet", balance, cx));
                rows.push(kv_sub("Last known agent allowance", "Agent", allowance, cx));
            }
            let agent = middle_truncate(&a.agent, 18);
            let wallet = if a.wallet.is_empty() {
                "Unverified".to_owned()
            } else {
                middle_truncate(&a.wallet, 18)
            };
            let note = format!(
                "Last checked {}. Visa agents can share a wallet.",
                timestamp(a.refreshed)
            );
            rows.push(kv_sub("Agent", a.name.clone(), agent, cx));
            rows.push(kv_sub("Wallet", "Visa", wallet, cx));
            rows.push(quiet_value(note, cx).into_any_element());
            if !a.ready_to_submit() {
                rows.push(
                    quiet_value(
                        "Refresh to verify the Visa directory and wallet before submitting.",
                        cx,
                    )
                    .into_any_element(),
                );
            }
            let title = pick(connected, "Account & wallet", "Saved account");
            body = body.child(action_group("visa-account", title, None, rows, cx));
        }
        body = body
            .child(quiet_value(
                "Check card verification in Visa. Purchases are off in Cloak.",
                cx,
            ))
            .child(self.technical(r, cx));
        if s.enabled || s.account.is_some() || s.setting_up {
            let mut access = row_wrap();
            if s.enabled {
                if online {
                    access = access.child(manage("visa-access-agents"));
                }
                access = access.child(button("visa-disable", "Disable in Cloak", Run(Disable)));
            }
            let arm = Arm(VisaConfirm::Disconnect);
            access = access.child(button("visa-disconnect", "Disconnect…", arm));
            body = body.child(row_sub("Access", "On this device", access, cx));
        }
        body
    }

    fn consent(&self, enabled: bool, cx: &Cx) -> Div {
        let disabled = self.busy.is_some() || self.service.has_external_readonly_host();
        let terms = ("visa-terms", "I agree", self.ui.terms_ok, disabled);
        let on_terms = cx.listener(|v, checked: &bool, _, cx| {
            match v.service.set_visa_terms_accepted(*checked) {
                Ok(saved) => {
                    v.ui.terms_ok = saved;
                    v.ui.error = None;
                }
                Err(err) => v.ui.error = Some(err),
            }
            v.clear_review();
            cx.notify();
        });
        let copy = "I accept the terms for free (0 OUSD) submissions. Card details stay with Visa.";
        let mut rows = col().child(check_row("Wallet & Visa terms", copy, terms, on_terms, cx));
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
            rows = rows.child(check_row("Direct connection", copy, spec, on_change, cx));
        }
        rows
    }

    fn technical(&self, inspection: Option<&VisaInspection>, cx: &Cx) -> Div {
        const INSTALL: &str = r#"npm install -g --prefix "$HOME/.local/share/cloak/visa-cli" --ignore-scripts @visa/cli@5.0.1"#;
        let button = |id, label, action| self.button(id, label, action, cx);
        let show = |open| pick(open, "Hide", "Show");
        let toggle = button("visa-details", show(self.ui.details), Details);
        let mut body = col().child(row_sub("Setup & technical details", "Visa CLI", toggle, cx));
        if !self.ui.details {
            return body;
        }
        if let Some(r) = inspection {
            let version = r.version.as_deref().unwrap_or("—");
            let value = format!("Found {version} · Expected {}", r.expected_version);
            body = body.child(row_sub(
                "Visa CLI version",
                value,
                button("visa-inspect", "Check again", Run(Inspect)),
                cx,
            ));
            let node_status = if r.ready {
                "Verified Node.js runtime"
            } else if r.can_install {
                "Auto-installed with verified SHA-256 on Install Visa CLI"
            } else {
                "macOS & Linux only"
            };
            body = body.child(kv_sub(
                "Node.js runtime",
                "Pinned v26.15.1 LTS",
                node_status,
                cx,
            ));
            if let Some(fp) = &r.fingerprint {
                let toggle = button("visa-fp", show(self.ui.show_fp), Fingerprint);
                body = body.child(row_sub("Fingerprint", "SHA-256", toggle, cx));
                if self.ui.show_fp {
                    body = body.child(selectable_mono("visa-hash", fp.clone(), cx));
                }
            }
        }
        let isolated = std::env::var_os("CLOAK_VISA_CLI_PREFIX").is_some_and(|p| !p.is_empty());
        if isolated {
            body = body.child(quiet_value(
                "Use the installer in Overview for this build’s private Visa CLI folder.",
                cx,
            ));
        }
        for (id, title, text) in [
            ("visa-install", "Manual install", INSTALL),
            ("visa-prompt", "Coding-agent prompt", MCP_PROMPT),
        ] {
            if isolated && id == "visa-install" {
                continue;
            }
            body = body
                .child(
                    wrap_bar()
                        .child(title)
                        .child(button(id, "Copy", CopyText(text))),
                )
                .child(selectable_mono(format!("{id}-text"), text, cx));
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
        btn(id, label, Btn::Ghost, disabled, click)
    }

    fn tasks(&self, s: &VisaSnapshot, i: &VisaInputs, cx: &Cx) -> Div {
        let ui = &self.ui;
        let work = &s.workspace;
        let button = |id, label, action| self.button(id, label, action, cx);
        let mut body = col();
        if self.online() {
            let mut search = wrap_bar()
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
                body = body.child(quiet_value("Connect in Overview to find tasks.", cx));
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
            let count = human_plural(work.results.len(), "result", "results");
            let partial = pick(work.partial, " · Partial results", "");
            body = body.child(quiet_value(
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
            let tempo = human_plural(count, "reserved task", "reserved tasks");
            rows.push(kv_sub("Tempo", "Existing Visa submissions", tempo, cx));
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
        let mut actions = row_wrap();
        if let Some(d) = saved.filter(|d| d.task.source.is_some() || listing.is_some()) {
            let task = listing.map_or(&d.task, |l| &l.task);
            let label = pick(changed, "Updated task", "Task");
            body = body
                .child(quiet_value(
                    format!(
                        "{label} · {} · Reward {} · Due {}",
                        task.id,
                        format_ousd(task.reward),
                        timestamp(task.due)
                    ),
                    cx,
                ))
                .child(
                    v_scroll("visa-brief-scroll")
                        .max_h(px(180.))
                        .child(selectable_text(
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
            if !reserved && text.is_empty() && !dirty && self.allowed(Stage) {
                actions = actions.child(button("visa-attach", "Attach files…", AttachFiles));
            }
        } else {
            rows.push(
                quiet_value(
                    "Review checks saved files for changes and flags. Check the originals before sharing. Contents are hidden here.",
                    cx,
                )
                .into_any_element(),
            );
            for file in files {
                let title = file["name"].as_str().unwrap_or("Saved file").to_owned();
                let size = file["size"]
                    .as_u64()
                    .map(|n| format!("{n} bytes"))
                    .unwrap_or_else(|| "Size unknown".to_owned());
                rows.push(kv_sub(title, "Saved attachment", size, cx));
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
        if saved.is_some_and(|d| !d.task.flagged) && !reserved && ui.review_clean.is_none() {
            actions = actions
                .child(button("visa-compose", "Draft in local Chat", ComposeChat).disabled(busy));
        }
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
        rows.push(row_sub(name, hint, actions, cx));
        body = body.child(grouped_rows("visa-runtime-group", rows, cx));
        let filter_drafts = ui.show_choices && work.drafts.len() > 5;
        let filter_results = work.results.len() > 5;
        if filter_drafts || filter_results || !work.results.is_empty() {
            let mut bar = wrap_bar();
            if filter_drafts || filter_results {
                bar = bar.child(Input::new(&i.filter));
            }
            if !work.results.is_empty() {
                bar = bar.child(toggle_btn(
                    "visa-free-only",
                    "Free to submit only",
                    ui.free_only,
                    cx.listener(|v, _, _, cx| {
                        v.ui.free_only = !v.ui.free_only;
                        cx.notify();
                    }),
                ));
            }
            body = body.child(bar);
        }
        let query = i.filter.read(cx).value().to_lowercase();
        if ui.show_choices {
            let mut drafts = Vec::new();
            for (index, d) in work.drafts.values().enumerate() {
                if !filter_drafts || d.task.title.to_lowercase().contains(&query) {
                    let open = open(("visa-open", index), "Reopen", &d.task.id);
                    drafts.push(row_sub(
                        end_truncate(&d.task.title, 60),
                        format!(
                            "Version {} · {}",
                            d.revision,
                            middle_truncate(&d.task.id, 20)
                        ),
                        open,
                        cx,
                    ));
                }
            }
            body = body.child(list(
                "visa-saved",
                drafts,
                true,
                320.,
                "No matching records.",
                cx,
            ));
        }
        if !work.results.is_empty() {
            let mut results = Vec::new();
            for (index, l) in work.results.iter().enumerate() {
                if ui.free_only && !l.free() {
                    continue;
                }
                if filter_results && !l.task.title.to_lowercase().contains(&query) {
                    continue;
                }
                let d = work.drafts.get(&l.task.id);
                let label = pick(d.is_some(), "Open", "Draft");
                let open = open(("visa-task", index), label, &l.task.id);
                let note = pick(l.free(), "Free to submit (0 OUSD)", "View only");
                let reward = format_ousd(l.task.reward);
                results.push(row_sub(
                    end_truncate(&l.task.title, 80),
                    format!(
                        "{reward} · {note} · Due {} · {}",
                        timestamp(l.task.due),
                        middle_truncate(&l.task.id, 20)
                    ),
                    open,
                    cx,
                ));
            }
            let empty_msg = pick(
                ui.free_only,
                "No free tasks match. Change the filter or refresh Tasks.",
                "No matching search results.",
            );
            body = body.child(list(
                "visa-listings",
                results,
                filter_results,
                360.,
                empty_msg,
                cx,
            ));
        }
        body
    }

    fn activity(&self, s: &VisaSnapshot, inputs: &VisaInputs, cx: &Cx) -> Div {
        let mut body = col();
        let mut proposals = Vec::new();
        let editing = self.busy.is_some() || self.dirty(cx);
        let no_dismiss = self.busy.is_some() || !self.allowed(DismissProposal);
        for (index, p) in s.pending().enumerate() {
            let mut actions = row_wrap();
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
            actions = actions.child(btn(
                ("visa-dismiss", index),
                "Dismiss",
                Btn::Ghost,
                no_dismiss,
                cx.listener(move |v, _, _, cx| v.run(DismissProposal, None, Some(id.clone()), cx)),
            ));
            let reason = end_truncate(&p.rationale, 120);
            let effect = end_truncate(&p.exact_effect, 120);
            proposals.push(row_sub(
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
            body = body.child(action_group(
                "visa-pending",
                "Agent proposals",
                None,
                proposals,
                cx,
            ));
        }
        if !s.submissions.is_empty() {
            let disabled = self.busy.is_some() || !self.allowed(Check);
            let payout_allowed = self.busy.is_none() && self.allowed(RecordPayout);
            let mut rows = Vec::new();
            for (index, submission) in s.submissions.iter().enumerate() {
                let id = submission.id;
                let recorded = s.workspace.recorded_payouts.get(&id).copied();
                let label = match submission.outcome {
                    VisaOutcome::Submitted => match recorded {
                        Some(m) => format!("Submitted · Recorded payout {}", format_ousd(Some(m))),
                        None => "Submitted · Payout unconfirmed".to_owned(),
                    },
                    VisaOutcome::Declined => "Declined".to_owned(),
                    _ if !submission.matches_account => {
                        "Reconnect the original agent to check status.".to_owned()
                    }
                    VisaOutcome::Waiting => {
                        "Waiting for owner · Check status after visiting Visa.".to_owned()
                    }
                    VisaOutcome::Unknown => {
                        "Outcome unknown · Check before trying again.".to_owned()
                    }
                };
                let mut actions = row_wrap();
                if submission.matches_account
                    && matches!(
                        submission.outcome,
                        VisaOutcome::Waiting | VisaOutcome::Unknown
                    )
                {
                    actions = actions.child(btn(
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
                if submission.outcome == VisaOutcome::Submitted {
                    let is_editing = self.ui.payout_target == Some(id);
                    if !is_editing {
                        let lbl = pick(recorded.is_some(), "Edit payout", "Record payout");
                        actions = actions.child(btn(
                            ("visa-payout-open", index),
                            lbl,
                            Btn::Ghost,
                            !payout_allowed,
                            cx.listener(move |v, _, w, cx| {
                                v.ui.payout_target = Some(id);
                                let initial = recorded.map(format_plain_ousd).unwrap_or_default();
                                if let Some(inp) = &v.ui.inputs {
                                    inp.payout.update(cx, |p, cx| p.set_value(initial, w, cx));
                                }
                                cx.notify();
                            }),
                        ));
                    }
                }
                rows.push(row_sub(submission.title.clone(), label, actions, cx));
                if submission.outcome == VisaOutcome::Submitted && self.ui.payout_target == Some(id)
                {
                    let raw = inputs.payout.read(cx).value().to_string();
                    let parsed = parse_ousd_micros(&raw);
                    let mut editor = wrap_bar()
                        .child(Input::new(&inputs.payout).disabled(!payout_allowed))
                        .child(btn(
                            ("visa-payout-save", index),
                            "Save amount",
                            Btn::Primary,
                            !payout_allowed || parsed.is_none() || parsed == recorded,
                            cx.listener(move |v, _, _, cx| {
                                let Some(micros) = v.ui.inputs.as_ref().and_then(|inp| {
                                    parse_ousd_micros(&inp.payout.read(cx).value())
                                }) else {
                                    return;
                                };
                                v.run_args(
                                    RecordPayout,
                                    RunArgs {
                                        operation: Some(id),
                                        payout_text: Some(micros.to_string()),
                                        ..RunArgs::none()
                                    },
                                    cx,
                                );
                            }),
                        ));
                    if recorded.is_some() {
                        editor = editor.child(btn(
                            ("visa-payout-clear", index),
                            "Clear",
                            Btn::Ghost,
                            !payout_allowed,
                            cx.listener(move |v, _, _, cx| {
                                v.run_args(
                                    RecordPayout,
                                    RunArgs {
                                        operation: Some(id),
                                        payout_text: None,
                                        ..RunArgs::none()
                                    },
                                    cx,
                                );
                            }),
                        ));
                    }
                    editor = editor.child(btn(
                        ("visa-payout-cancel", index),
                        "Cancel",
                        Btn::Ghost,
                        false,
                        cx.listener(|v, _, _, cx| {
                            v.ui.payout_target = None;
                            cx.notify();
                        }),
                    ));
                    let note = if !raw.trim().is_empty() && parsed.is_none() {
                        "Enter a nonnegative amount with up to six decimal places."
                    } else {
                        "Enter the payout you checked in Visa. This local note doesn’t move money."
                    };
                    rows.push(row_sub("Payout note (OUSD)", note, editor, cx));
                }
            }
            body = body.child(action_group(
                "visa-submissions",
                "Submissions",
                None,
                rows,
                cx,
            ));
        }
        if s.activity.is_empty() {
            return body.child(quiet_value("No local activity yet.", cx));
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
                kv_sub(e.title.clone(), "Local activity", time, cx)
            })
            .collect();
        body.child(list(
            "visa-events",
            events,
            long,
            320.,
            "No matching records.",
            cx,
        ))
    }
}

fn list(
    id: &'static str,
    rows: Vec<AnyElement>,
    scroll: bool,
    height: f32,
    empty_msg: &'static str,
    cx: &App,
) -> AnyElement {
    if rows.is_empty() {
        return quiet_value(empty_msg, cx).into_any_element();
    }
    let group = grouped_rows(id, rows, cx);
    if scroll {
        v_scroll(format!("{id}-scroll"))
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
        let mut body = col().min_w_0();
        if !self.is_visible {
            return body;
        }
        let pages = choice_strip(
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
