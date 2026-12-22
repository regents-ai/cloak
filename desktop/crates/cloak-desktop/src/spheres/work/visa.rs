//! Window-local Visa setup, screened work, local drafting, and owner-confirmed submissions.

use super::pick;
use super::schema::{VisaDraft, VisaLocalResult, WorkTabId, visa_local_action};
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkPosture, work_subview_visible,
};
use super::state::WorkWorkbenchView;
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, CloakSphere, GuardToken, spawn_guarded};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::visa::{self, Brief, Command, Command::*, Request, VisaProposal};
use cloak_desktop_service::DesktopService;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, CloudSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    ActionBar, BreakUiHarness, BreakUiMode, Btn, ConfirmSheet, EmptyState, FormPageBuilder as Fpb,
    Format, InputCap, MetricStrip, NoticeTone as NT, PostureBanner, Row, SectionTabs,
    UiSurface as Ui, VirtualList,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, WeakEntity, Window, WindowId, div,
    px,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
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
        let dir_ok = matches!(
            self.directory.as_str(),
            "production" | "https://agenticdirectory.visa.com"
        );
        dir_ok && cloak_core::vault::is_valid_evm_address(&self.wallet)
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
        let live = self
            .task
            .due
            .is_some_and(|t| t > chrono::Utc::now().timestamp());
        self.eligible && self.deposit == Some(0) && self.fee_cap == Some(0) && live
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

    fn waiting(&self, d: &VisaDraft) -> Option<Uuid> {
        self.submissions
            .iter()
            .find(|o| {
                o.outcome == VisaOutcome::Waiting
                    && o.matches_account
                    && o.task == d.task.id
                    && o.revision == Some(d.revision)
                    && o.terms == d.task.source
            })
            .map(|o| o.id)
    }

    fn proposal_current(&self, p: &VisaProposal) -> bool {
        let unexp = chrono::DateTime::parse_from_rfc3339(&p.expires_at)
            .is_ok_and(|t| t > chrono::Utc::now());
        let ok_d = self.workspace.drafts.get(&p.task_id).is_some_and(|d| {
            p.draft_revision == d.revision && d.task.source.as_ref() == Some(&p.terms_sha256)
        });
        p.policy_epoch == self.policy_epoch
            && self.posture_hash.as_ref() == Some(&p.posture_hash)
            && unexp
            && ok_d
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

fn timestamp(v: Option<i64>) -> String {
    v.and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "Unknown".into())
}

fn format_plain_ousd(m: u64) -> String {
    let v = format!("{}.{:06}", m / 1_000_000, m % 1_000_000);
    v.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn format_ousd(m: Option<u64>) -> String {
    m.map_or_else(|| "—".into(), |v| format!("{} OUSD", format_plain_ousd(v)))
}

fn parse_ousd_micros(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (w, f) = match s.split_once('.') {
        Some((w, f)) if !w.is_empty() && !f.is_empty() && f.len() <= 6 => (w, f),
        None => (s, ""),
        _ => return None,
    };
    let ok = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    (ok(w) && ok(f))
        .then(|| {
            w.parse::<u64>()
                .ok()?
                .checked_mul(1_000_000)?
                .checked_add(format!("{f:0<6}").parse().ok()?)
        })
        .flatten()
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

fn live_online(service: &DesktopService, tok: GuardToken) -> bool {
    service.snapshot().is_ok_and(|s| {
        WorkPosture::from_snapshot(&s).is_online()
            && s.service_generation == tok.service_gen
            && s.policy_epoch == tok.policy_epoch
    })
}

struct VisaInputs {
    fields: [Entity<InputState>; 4], // 0: search, 1: filter, 2: event_filter, 3: payout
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

#[derive(Default)]
struct RunArgs {
    operation: Option<Uuid>,
    proposal: Option<String>,
    replacement: Option<VisaDraft>,
    stage_paths: Option<Vec<PathBuf>>,
    payout_text: Option<String>,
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
        self.ui.payout_target = None;
        self.is_visible = false;
        if reset {
            self.ui = VisaUi::default();
        }
    }

    fn visible(&self, cx: &App) -> bool {
        self.work_view.upgrade().is_some_and(|w| {
            let ws = &w.read(cx).workspace;
            ws.upgrade().is_some() && work_subview_visible(ws, &self.work_view, WorkTabId::Visa, cx)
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
            let draft = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .rows(4)
                    .soft_wrap(true)
                    .placeholder("Write a local draft…")
            });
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
            self.ui.inputs = Some(VisaInputs { fields, draft });
            if self.ui.snapshot.is_none() && self.busy.is_none() {
                self.run(Inspect, cx);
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

    fn run(&mut self, cmd: Command, cx: &mut Cx) {
        self.run_args(cmd, RunArgs::default(), cx);
    }

    fn run_args(&mut self, cmd: Command, args: RunArgs, cx: &mut Cx) {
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
        };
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
                    let ws = wk.upgrade().and_then(|w| w.read(cx).workspace.upgrade());
                    if let (Some(h), Some(ws)) = (h, ws) {
                        let _ = cx.update_window(h, |_, w, cx| {
                            ws.update(cx, |ws, cx| {
                                if ws.should_activate_taskmarket_draft(cx) {
                                    ws.select_sphere(CloakSphere::Chat, w, cx);
                                }
                            });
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
                if let Some(url) = s.link.take() {
                    let op = if cmd == Submit {
                        ui.selected.as_ref().and_then(|d| s.waiting(d))
                    } else {
                        op
                    };
                    if (cmd == Connect || op.is_some())
                        && visa::valid_handoff_url(&url, s.account.is_some())
                    {
                        let src = LinkSource::Handoff {
                            agent: s.account.as_ref().map(|a| a.agent.clone()),
                            operation: op,
                            epoch,
                            issued: Instant::now(),
                        };
                        ui.pending_url = Some((url, src));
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
            LinkSource::Handoff {
                agent,
                operation,
                epoch,
                issued,
            } => self.ui.snapshot.as_ref().is_some_and(|s| {
                let op_ok = match operation {
                    Some(id) => s.submissions.iter().any(|o| {
                        o.id == id && o.matches_account && o.outcome == VisaOutcome::Waiting
                    }),
                    None => s.setting_up && s.account.is_none(),
                };
                self.ui.terms_ok
                    && s.enabled()
                    && epoch == visa::epoch()
                    && issued.elapsed().as_secs() < 90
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
        let _ = self.work_view.update(cx, |work, cx| {
            if let Some(ws) = work.workspace.upgrade() {
                ws.update(cx, |ws, cx| {
                    ws.navigate_with_return("Visa", back, dest, w, cx)
                });
            }
        });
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
        let blocked = match action {
            Run(c) => !self.allowed(c),
            Link(_) | Arm(_) | Confirm | AttachFiles => self.service.has_external_readonly_host(),
            _ => false,
        };
        let click = cx.listener(move |v, _, w, cx| v.handle(action, w, cx));
        Btn::of(id, label.to_owned(), Btn::Ghost, busy || blocked, click)
    }

    fn handle(&mut self, action: VisaAction, w: &mut Window, cx: &mut Cx) {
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
            Arm(c) => (self.ui.pending_url, self.ui.confirm) = (None, Some(c)),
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

    fn status(&self, mut page: Fpb, cx: &Cx) -> Fpb {
        let ui = &self.ui;
        let btn = |id, l, a| self.button(id, l, a, cx);
        if self.service.has_external_readonly_host() {
            page = page.standalone(Ui::quiet("Read-only workspace", cx), cx);
        }
        if self.service.is_fixture_mode() {
            let msg = "Offline preview. Setup and submission are unavailable.";
            page = page.standalone(Ui::quiet(msg, cx), cx);
        } else if !self.online() {
            let copy = "Visa connects directly, outside Tor. Choose All modes in Connections \
                        and turn off Offline Session to connect.";
            let act = btn("visa-settings", "Open Settings", Settings);
            page = page.bare_section("visa-offline-note", cx).sub(
                "Local records only.",
                copy,
                act,
                cx,
            );
        }
        if let Some(cmd) = self.busy {
            let lbl = match cmd {
                Install => "Installing verified Node.js & Visa CLI 5.0.1…",
                Inspect => "Checking Visa CLI…",
                _ => "Updating Visa…",
            };
            let bar = ActionBar::new("visa-busy-bar")
                .leading(Ui::quiet(lbl, cx))
                .when(online_cmd(cmd) && cmd != Enable, |b| {
                    b.secondary(btn("visa-stop", "Stop", Stop))
                });
            page = page.action_bar(bar, cx);
        }
        if let Some(err) = &ui.error {
            let b = PostureBanner::new(NT::ErrorRed, err.clone())
                .action(btn("visa-reload", "Reload", Run(Inspect)))
                .render(cx);
            page = page.standalone(b, cx);
        }
        if let Some(note) = &ui.notice {
            page = page.banner(NT::InfoBlue, note.clone(), None, cx);
        }
        let info: Option<(&'static str, String)> = match (&ui.pending_url, ui.confirm) {
            (Some((u, LinkSource::Static)), _) => Some(("Open external Visa link?", u.clone())),
            (Some((_, LinkSource::Handoff { operation, .. })), _) => {
                let m = pick(
                    operation.is_some(),
                    "Review this submission at app.visacli.sh. Return to Activity and check its status.",
                    "Enter card details only at app.visacli.sh. Then return and choose Continue setup.",
                );
                Some(("Continue in browser at app.visacli.sh?", m.into()))
            }
            (_, Some(VisaConfirm::Disconnect)) => Some((
                "Disconnect Visa?",
                "Disconnect this account and clear saved searches?".into(),
            )),
            (_, Some(VisaConfirm::ClearFiles)) => Some((
                "Remove saved files?",
                "Remove saved attachment copies from this draft?".into(),
            )),
            (_, Some(VisaConfirm::Submit)) => {
                let Some((d, s)) = ui.selected.as_ref().zip(ui.snapshot.as_ref()) else {
                    return page;
                };
                let Some(a) = &s.account else { return page };
                let act = pick(
                    s.waiting(d).is_some(),
                    "Continue the original submission",
                    "Submit publicly",
                );
                let mut sum = format!(
                    "{act} · {} · Task {} · Version {}\nAgent {} · Wallet {}\n0 OUSD limit. Work may become public.",
                    d.task.title, d.task.id, d.revision, a.agent, a.wallet
                );
                for f in &d.files {
                    sum += "\nAttachment · ";
                    sum += f["name"].as_str().unwrap_or("Saved file");
                }
                Some(("Confirm submission", sum))
            }
            _ => None,
        };
        if let Some((title, text)) = info {
            let lbl = pick(ui.pending_url.is_some(), "Open Visa", "Confirm");
            let dis = self.busy.is_some() || self.service.has_external_readonly_host();
            let cancel = (
                "visa-cancel",
                "Cancel",
                cx.listener(|v, _, w, cx| v.handle(Cancel, w, cx)),
            );
            let ok = (
                "visa-confirm",
                lbl,
                Btn::Primary,
                dis,
                cx.listener(|v, _, w, cx| v.handle(Confirm, w, cx)),
            );
            let sheet = ConfirmSheet::inline(
                "visa-confirm-sheet",
                NT::SecurityOrange,
                title,
                None,
                cancel,
                ok,
                cx,
            );
            page = page
                .standalone(Ui::selectable_text("visa-confirm-text", text, cx), cx)
                .standalone(sheet, cx);
        }
        page
    }

    fn overview(&self, mut page: Fpb, s: &VisaSnapshot, cx: &Cx) -> Fpb {
        let (ui, online, conn) = (&self.ui, self.online(), self.connected());
        let btn = |id, l, a| self.button(id, l, a, cx);
        let r = s.inspection.as_ref();
        let det = r.map_or("Check the local installation.", |r| r.detail.as_str());
        let (nlbl, nact) = next_step(s, online, ui.terms_ok);
        if s.pending().next().is_some() {
            let open = btn(
                "visa-proposals",
                "Review proposals",
                Page(VisaPage::Activity),
            );
            page = page.bare_section("visa-prop-banner", cx).sub(
                "Agent proposals",
                "Review before submitting.",
                open,
                cx,
            );
        }
        if let Some(a) = s.account.as_ref().filter(|_| conn) {
            if !s.ready() {
                let fix = btn("visa-fix", nlbl, nact);
                page = page.bare_section("visa-fix-sec", cx).sub(
                    "Check Visa CLI",
                    det.to_owned(),
                    fix,
                    cx,
                );
            }
            let ms = [
                ("Last known balance", format_ousd(a.balance), "Wallet"),
                ("Last known allowance", format_ousd(a.allowance), "Agent"),
            ];
            let sec = [
                ("visa-refresh", "Refresh", Run(Refresh)),
                ("visa-wallet", "View Visa wallet ↗", Link(WALLET)),
                ("visa-agents", "Manage card & agents ↗", Link(AGENTS)),
                ("visa-drafts", "My drafts", Drafts),
            ]
            .map(|(id, l, a)| btn(id, l, a).into_any_element());
            let lead = btn("visa-work", "Find work", Page(VisaPage::Tasks)).primary();
            let bar = ActionBar::new("visa-conn-bar")
                .leading(lead)
                .secondaries(sec);
            page = page
                .standalone(MetricStrip::tuples(ms, cx), cx)
                .action_bar(bar, cx);
        } else {
            let next = (online || !s.ready())
                .then(|| btn("visa-next", nlbl, nact).primary().into_any_element());
            let browse = match s.workspace.drafts.len() {
                0 => "Browse drafts".to_owned(),
                n => format!("Open drafts ({n})"),
            };
            let mut bar = ActionBar::new("visa-setup-bar").maybe_primary(next);
            if online {
                bar = bar
                    .secondary(btn("visa-console", "Open Visa Console ↗", Link(CONSOLE)))
                    .secondary(btn("visa-docs", "Read the docs ↗", Link(DOCS)));
            }
            bar = bar.secondary(self.button("visa-drafts", &browse, Drafts, cx));
            page = page
                .bare_section("visa-intro", cx)
                .sub("Visa CLI Work", det.to_owned(), div(), cx)
                .action_bar(bar, cx);
            if s.ready() && online && (!ui.terms_ok || !s.enabled()) {
                page = self.consent(page, s.enabled(), cx);
            }
            let verify = s.ready() && online && s.account.is_none();
            let s2 = pick(
                s.account.is_some(),
                "Saved",
                pick(verify, "Next", "Waiting"),
            );
            let steps = [
                ("1. Install Visa CLI", pick(s.ready(), "Done", "Next")),
                ("2. Connect your Visa agent", s2),
                (
                    "3. Find tasks",
                    pick(s.account.is_some(), "Next", "Waiting"),
                ),
            ];
            page = page
                .section("visa-start", "Get started", cx)
                .rows(steps.map(|(t, st)| Row::sub(t, st, div(), cx)));
        }
        let bsum = self
            .boundless_balance_summary(cx)
            .unwrap_or_else(|| "Quick links to Cloud, Apps, and Taskmarket".into());
        let bridges = [
            (
                "visa-bridge-boundless",
                "Boundless Wallet",
                Nav(VisaNavTarget::Boundless),
            ),
            (
                "visa-bridge-apps",
                "Connected Apps",
                Nav(VisaNavTarget::Apps),
            ),
            (
                "visa-bridge-mcp",
                "Copy Visa MCP Prompt",
                CopyText(MCP_PROMPT),
            ),
            (
                "visa-bridge-taskmarket",
                "Taskmarket",
                Nav(VisaNavTarget::Taskmarket),
            ),
        ]
        .map(|(id, l, a)| btn(id, l, a));
        let bridge = Ui::row_wrap().children(bridges);
        page = page.bare_section("visa-bridge", cx).sub(
            "Desktop Wallet & Local Agents",
            bsum,
            bridge,
            cx,
        );
        if let Some(a) = &s.account {
            let ag = Format::middle_truncate(&a.agent, 18);
            let wal = if a.wallet.is_empty() {
                "Unverified".into()
            } else {
                Format::middle_truncate(&a.wallet, 18)
            };
            let note = format!(
                "Last checked {}. Visa agents can share a wallet.",
                timestamp(a.refreshed)
            );
            page = page.section(
                "visa-account",
                pick(conn, "Account & wallet", "Saved account"),
                cx,
            );
            if !conn {
                page = page
                    .kv("Last known balance", "Wallet", format_ousd(a.balance), cx)
                    .kv(
                        "Last known agent allowance",
                        "Agent",
                        format_ousd(a.allowance),
                        cx,
                    );
            }
            page = page
                .kv("Agent", a.name.clone(), ag, cx)
                .kv("Wallet", "Visa", wal, cx)
                .row(EmptyState::padded_quiet(note, cx));
            if !a.ready_to_submit() {
                let m = "Refresh to verify the Visa directory and wallet before submitting.";
                page = page.row(EmptyState::padded_quiet(m, cx));
            }
        }
        let card_note = "Check card verification in Visa. Purchases are off in Cloak.";
        page = self.technical(page.standalone(Ui::quiet(card_note, cx), cx), r, cx);
        if s.enabled || s.account.is_some() || s.setting_up {
            let mut acc = Ui::row_wrap();
            if s.enabled {
                if online {
                    acc = acc.child(btn(
                        "visa-access-agents",
                        "Manage card & agents ↗",
                        Link(AGENTS),
                    ));
                }
                acc = acc.child(btn("visa-disable", "Disable in Cloak", Run(Disable)));
            }
            acc = acc.child(btn(
                "visa-disconnect",
                "Disconnect…",
                Arm(VisaConfirm::Disconnect),
            ));
            page = page
                .bare_section("visa-access", cx)
                .sub("Access", "On this device", acc, cx);
        }
        page
    }

    fn consent(&self, mut page: Fpb, enabled: bool, cx: &Cx) -> Fpb {
        let dis = self.busy.is_some() || self.service.has_external_readonly_host();
        let on_t = cx.listener(|v, c: &bool, _, cx| {
            match v.service.set_visa_terms_accepted(*c) {
                Ok(saved) => (v.ui.terms_ok, v.ui.error) = (saved, None),
                Err(e) => v.ui.error = Some(e),
            }
            v.clear_review();
            cx.notify();
        });
        let copy = "I accept the terms for free (0 OUSD) submissions. Card details stay with Visa.";
        let sp = ("visa-terms", "I agree", self.ui.terms_ok, dis);
        page =
            page.bare_section("visa-consent", cx)
                .check("Wallet & Visa terms", copy, sp, on_t, cx);
        if !enabled {
            let on_d = cx.listener(|v, c: &bool, _, cx| {
                v.ui.disclosure_ok = *c;
                v.clear_review();
                cx.notify();
            });
            let dc = "Visa connects without Tor. Submissions and OUSD transfers are public.";
            let sp = (
                "visa-disclosure",
                "I understand",
                self.ui.disclosure_ok,
                dis,
            );
            page = page.check("Direct connection", dc, sp, on_d, cx);
        }
        page
    }

    fn technical(&self, mut page: Fpb, r: Option<&VisaInspection>, cx: &Cx) -> Fpb {
        const INSTALL: &str = r#"npm install -g --prefix "$HOME/.local/share/cloak/visa-cli" --ignore-scripts @visa/cli@5.0.1"#;
        let btn = |id, l, a| self.button(id, l, a, cx);
        let show = |o| pick(o, "Hide", "Show");
        let tog = btn("visa-details", show(self.ui.details), Details);
        page = page.bare_section("visa-tech", cx).sub(
            "Setup & technical details",
            "Visa CLI",
            tog,
            cx,
        );
        if !self.ui.details {
            return page;
        }
        if let Some(r) = r {
            let ver = format!(
                "Found {} · Expected {}",
                r.version.as_deref().unwrap_or("—"),
                r.expected_version
            );
            let nst = if r.ready {
                "Verified Node.js runtime"
            } else if r.can_install {
                "Auto-installed with verified SHA-256 on Install Visa CLI"
            } else {
                "macOS & Linux only"
            };
            let chk = btn("visa-inspect", "Check again", Run(Inspect));
            page = page.sub("Visa CLI version", ver, chk, cx).kv(
                "Node.js runtime",
                "Pinned v26.15.1 LTS",
                nst,
                cx,
            );
            if let Some(fp) = &r.fingerprint {
                let fb = btn("visa-fp", show(self.ui.show_fp), Fingerprint);
                page = page.sub("Fingerprint", "SHA-256", fb, cx);
                if self.ui.show_fp {
                    page = page.selectable("visa-hash", "SHA-256", fp.clone(), true, div(), cx);
                }
            }
        }
        let isolated = std::env::var_os("CLOAK_VISA_CLI_PREFIX").is_some_and(|p| !p.is_empty());
        if isolated {
            let m = "Use the installer in Overview for this build’s private Visa CLI folder.";
            page = page.row(EmptyState::padded_quiet(m, cx));
        }
        for (id, title, text) in [
            ("visa-install", "Manual install", INSTALL),
            ("visa-prompt", "Coding-agent prompt", MCP_PROMPT),
        ] {
            if !(isolated && id == "visa-install") {
                let cp = btn(id, "Copy", CopyText(text));
                page = page.selectable(format!("{id}-text"), title, text, true, cp, cx);
            }
        }
        page
    }

    fn tasks(&self, mut page: Fpb, s: &VisaSnapshot, i: &VisaInputs, cx: &Cx) -> Fpb {
        let (ui, work, busy) = (&self.ui, &s.workspace, self.busy.is_some());
        let btn = |id, l, a| self.button(id, l, a, cx);
        if self.online() {
            let sinp = Ui::flex_input(
                "visa-search-inp",
                180.,
                &i.fields[0],
                busy || !self.allowed(Find),
            );
            let mut sbar = Ui::bar()
                .child(sinp)
                .child(btn("visa-find", "Find tasks", Run(Find)));
            if work.alternative
                && work.results.is_empty()
                && work.query == i.fields[0].read(cx).value().trim()
            {
                sbar = sbar.child(btn("visa-all", "Include all", Run(IncludeAll)));
            }
            page = page.standalone(sbar, cx);
            if !self.connected() {
                page = page.standalone(Ui::quiet("Connect in Overview to find tasks.", cx), cx);
            }
        }
        if let Some(ts) = work.searched {
            let q = if work.query.is_empty() {
                "All topics"
            } else {
                &work.query
            };
            let sc = pick(
                work.unrestricted,
                "All tasks · Draft only",
                "Verified search",
            );
            let cnt = Format::plural(work.results.len(), "result", "results");
            let part = pick(work.partial, " · Partial results", "");
            let note = format!(
                "Last search · {q} · {sc} · {cnt}{part} · {}",
                timestamp(Some(ts))
            );
            page = page.standalone(Ui::quiet(note, cx), cx);
        }
        let saved = ui.selected.as_ref();
        let files = saved.map_or(&[][..], |d| d.files.as_slice());
        let reserved = saved.is_some_and(|d| self.reserved(d, cx));
        let waiting = saved.and_then(|d| s.waiting(d)).is_some();
        let listing = saved.and_then(|d| work.results.iter().find(|l| l.task.id == d.task.id));
        let changed = listing.zip(saved).is_some_and(|(l, d)| l.task != d.task);
        let text = i.draft.read(cx).value();
        let dirty = &*text != saved.map_or("", |d| d.text.as_str());
        let mut actions = Ui::row_wrap();
        if let Some(d) = saved.filter(|d| d.task.source.is_some() || listing.is_some()) {
            let t = listing.map_or(&d.task, |l| &l.task);
            let hdr = format!(
                "{} · {} · Reward {} · Due {}",
                pick(changed, "Updated task", "Task"),
                t.id,
                format_ousd(t.reward),
                timestamp(t.due)
            );
            let body =
                Ui::selectable_text("visa-brief", format!("{}\n{}", t.title, t.description), cx);
            let sc = Ui::v_scroll("visa-brief-scroll")
                .max_h(px(180.))
                .child(body);
            page = page.standalone(Ui::quiet(hdr, cx), cx).standalone(sc, cx);
            if changed && !reserved && files.is_empty() {
                let dis = busy || dirty || !self.allowed(Save) || text.trim().is_empty();
                actions = actions.child(
                    btn("visa-update-brief", "Save with updated task", UpdateBrief).disabled(dis),
                );
            }
        }
        let tcnt = self
            .work_view
            .upgrade()
            .map_or(0, |w| w.read(cx).visa_active_tempo_tasks.len());
        page = page.bare_section("visa-runtime-group", cx);
        if tcnt > 0 {
            let v = Format::plural(tcnt, "reserved task", "reserved tasks");
            page = page.kv("Tempo", "Existing Visa submissions", v, cx);
        }
        if files.is_empty() {
            let dis = busy || !self.allowed(Save) || reserved;
            page = page.row(Textarea::new(&i.draft).h(px(112.)).disabled(dis));
            let no_save = dis || !dirty || text.trim().is_empty() || text.len() > 64 * 1024;
            let save = btn("visa-save", "Save draft", Run(Save)).disabled(no_save);
            actions = actions.child(if dirty { save.primary() } else { save });
            if !reserved && text.is_empty() && !dirty && self.allowed(Stage) {
                actions = actions.child(btn("visa-attach", "Attach files…", AttachFiles));
            }
        } else {
            let msg = "Review checks saved files for changes and flags. \
                       Check the originals before sharing. Contents are hidden here.";
            page = page.row(EmptyState::padded_quiet(msg, cx));
            for f in files {
                let nm = f["name"].as_str().unwrap_or("Saved file").to_owned();
                let sz = f["size"]
                    .as_u64()
                    .map_or_else(|| "Size unknown".into(), |n| format!("{n} bytes"));
                page = page.kv(nm, "Saved attachment", sz, cx);
            }
            if !reserved {
                actions = actions.child(btn(
                    "visa-remove",
                    "Remove copies",
                    Arm(VisaConfirm::ClearFiles),
                ));
            }
        }
        let no_rev = busy
            || dirty
            || saved
                .is_none_or(|d| d.revision == 0 || (files.is_empty() && text.trim().is_empty()));
        actions = actions
            .child(btn("visa-review", "Review", Run(Review)).disabled(no_rev))
            .child(btn("visa-reopen", "Saved drafts", Run(State)).disabled(busy || dirty));
        if saved.is_some_and(|d| !d.task.flagged) && !reserved && ui.review_clean.is_none() {
            actions = actions
                .child(btn("visa-compose", "Draft in local Chat", ComposeChat).disabled(busy));
        }
        if saved.is_some() && self.allowed(Save) {
            actions = actions.child(btn(
                "visa-new",
                pick(dirty, "Edit as copy", "New draft"),
                NewDraft,
            ));
        }
        if self.can_submit(cx) && ui.confirm.is_none() {
            let lbl = pick(waiting, "Continue (0 OUSD)", "Submit (0 OUSD)");
            actions = actions.child(btn("visa-submit", lbl, Arm(VisaConfirm::Submit)).primary());
        }
        let name = match saved {
            Some(d) if d.revision > 0 => format!("{} · Version {}", d.task.title, d.revision),
            Some(d) => d.task.title.clone(),
            None => "New draft".into(),
        };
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
        page = page.sub(name, hint, actions, cx);
        let (flt_d, flt_r) = (
            ui.show_choices && work.drafts.len() > 5,
            work.results.len() > 5,
        );
        if flt_d || flt_r || !work.results.is_empty() {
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
                    ui.free_only,
                    cb,
                ));
            }
            page = page.standalone(bar, cx);
        }
        let q = i.fields[1].read(cx).value().to_lowercase();
        if ui.show_choices {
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
            let ids = ("visa-saved", "visa-saved-row", "visa-open");
            let empty = ("No saved drafts", "No matching records.");
            page = page.standalone(self.draft_list(ids, items, (52., 320.), empty, cx), cx);
        }
        if !work.results.is_empty() {
            let items: Vec<_> = work
                .results
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    (!ui.free_only || l.free())
                        && (!flt_r || l.task.title.to_lowercase().contains(&q))
                })
                .map(|(ix, l)| {
                    let lbl = pick(work.drafts.contains_key(&l.task.id), "Open", "Draft");
                    let note = pick(l.free(), "Free to submit (0 OUSD)", "View only");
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
                ui.free_only,
                "No free tasks match. Change the filter or refresh Tasks.",
                "No matching search results.",
            );
            let ids = ("visa-listings", "visa-listing-row", "visa-task");
            page = page.standalone(
                self.draft_list(ids, items, (56., 360.), ("No tasks", msg), cx),
                cx,
            );
        }
        page
    }

    fn activity(&self, mut page: Fpb, s: &VisaSnapshot, inputs: &VisaInputs, cx: &Cx) -> Fpb {
        let no_dis = self.busy.is_some() || !self.allowed(DismissProposal);
        let props: Vec<_> = s
            .pending()
            .enumerate()
            .map(|(ix, p)| {
                let cur = s.proposal_current(p);
                let mut acts = Ui::row_wrap();
                if cur {
                    let b = self.draft_btn(
                        ("visa-proposal", ix),
                        "Open",
                        &p.task_id,
                        Some(p.id.clone()),
                        cx,
                    );
                    acts = acts.child(b);
                }
                let id = p.id.clone();
                let cb = cx.listener(move |v, _, _, cx| {
                    v.run_args(
                        DismissProposal,
                        RunArgs {
                            proposal: Some(id.clone()),
                            ..Default::default()
                        },
                        cx,
                    );
                });
                acts = acts.child(Btn::of(
                    ("visa-dismiss", ix),
                    "Dismiss",
                    Btn::Ghost,
                    no_dis,
                    cb,
                ));
                let sub = if cur {
                    let (r, e) = (
                        Format::end_truncate(&p.rationale, 120),
                        Format::end_truncate(&p.exact_effect, 120),
                    );
                    format!("{r} · {e} · 0 OUSD")
                } else {
                    "Expired or changed. Request a new proposal.".into()
                };
                Row::sub(p.task_title.clone(), sub, acts, cx)
            })
            .collect();
        if !props.is_empty() {
            page = page
                .section("visa-pending", "Agent proposals", cx)
                .rows(props);
        }
        if !s.submissions.is_empty() {
            let chk_dis = self.busy.is_some() || !self.allowed(Check);
            let pay_ok = self.busy.is_none() && self.allowed(RecordPayout);
            let mut rows = Vec::new();
            for (ix, sub) in s.submissions.iter().enumerate() {
                let (id, rec) = (sub.id, s.workspace.recorded_payouts.get(&sub.id).copied());
                let lbl = match sub.outcome {
                    VisaOutcome::Submitted => rec.map_or_else(
                        || "Submitted · Payout unconfirmed".into(),
                        |m| format!("Submitted · Recorded payout {}", format_ousd(Some(m))),
                    ),
                    VisaOutcome::Declined => "Declined".into(),
                    _ if !sub.matches_account => {
                        "Reconnect the original agent to check status.".into()
                    }
                    VisaOutcome::Waiting => {
                        "Waiting for owner · Check status after visiting Visa.".into()
                    }
                    VisaOutcome::Unknown => "Outcome unknown · Check before trying again.".into(),
                };
                let mut acts = Ui::row_wrap();
                if sub.matches_account
                    && matches!(sub.outcome, VisaOutcome::Waiting | VisaOutcome::Unknown)
                {
                    let cb = cx.listener(move |v, _, _, cx| {
                        v.run_args(
                            Check,
                            RunArgs {
                                operation: Some(id),
                                ..Default::default()
                            },
                            cx,
                        );
                    });
                    acts = acts.child(Btn::of(
                        ("visa-check", ix),
                        "Check status",
                        Btn::Ghost,
                        chk_dis,
                        cb,
                    ));
                    if s.workspace
                        .drafts
                        .get(&sub.task)
                        .is_some_and(|d| s.waiting(d) == Some(id))
                    {
                        let b = self.draft_btn(
                            ("visa-continue", ix),
                            "Review draft",
                            &sub.task,
                            None,
                            cx,
                        );
                        acts = acts.child(b);
                    }
                }
                if sub.outcome == VisaOutcome::Submitted && self.ui.payout_target != Some(id) {
                    let cb = cx.listener(move |v, _, w, cx| {
                        v.ui.payout_target = Some(id);
                        let init = rec.map(format_plain_ousd).unwrap_or_default();
                        if let Some(inp) = &v.ui.inputs {
                            inp.fields[3].update(cx, |p, cx| p.set_value(init, w, cx));
                        }
                        cx.notify();
                    });
                    let pl = pick(rec.is_some(), "Edit payout", "Record payout");
                    acts = acts.child(Btn::of(
                        ("visa-payout-open", ix),
                        pl,
                        Btn::Ghost,
                        !pay_ok,
                        cb,
                    ));
                }
                rows.push(Row::sub(sub.title.clone(), lbl, acts, cx));
                if sub.outcome == VisaOutcome::Submitted && self.ui.payout_target == Some(id) {
                    let raw = inputs.fields[3].read(cx).value().to_string();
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
                        .child(Input::new(&inputs.fields[3]).disabled(!pay_ok))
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
                    rows.push(Row::sub("Payout note (OUSD)", note, ed, cx));
                }
            }
            page = page
                .section("visa-submissions", "Submissions", cx)
                .rows(rows);
        }
        if s.activity.is_empty() {
            return page.standalone(Ui::quiet("No local activity yet.", cx), cx);
        }
        let long = s.activity.len() > 5;
        if long {
            page = page.standalone(Input::new(&inputs.fields[2]), cx);
        }
        let q = inputs.fields[2].read(cx).value().to_lowercase();
        let evs: Vec<_> = s
            .activity
            .iter()
            .filter(|e| !long || e.title.to_lowercase().contains(&q))
            .map(|e| (e.title.clone(), timestamp(Some(e.time))))
            .collect();
        let (len, rc) = (evs.len(), Rc::new(evs));
        let empty = EmptyState::new(
            "visa-events",
            "No matching activity",
            "No matching records.",
        );
        let list = VirtualList::uniform_or_empty(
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
        );
        page.standalone(list, cx)
    }
}

impl Render for VisaPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.ensure_mounted(w, cx);
        if !self.is_visible {
            return Ui::col().min_w_0();
        }
        let pages = SectionTabs::choices(
            "visa-page",
            VisaPage::ITEMS,
            self.ui.page,
            cx.processor(Self::change_page),
        );
        let mut page = self.status(Fpb::new("visa-panel").standalone(pages, cx), cx);
        if let Some((s, i)) = self.ui.snapshot.as_ref().zip(self.ui.inputs.as_ref()) {
            page = match self.ui.page {
                VisaPage::Overview => self.overview(page, s, cx),
                VisaPage::Tasks => self.tasks(page, s, i, cx),
                VisaPage::Activity => self.activity(page, s, i, cx),
            };
        } else if self.busy.is_none() && self.ui.error.is_none() {
            let b = self.button("visa-check-install", "Check installation", Run(Inspect), cx);
            page = page.standalone(b, cx);
        }
        Ui::col().min_w_0().child(page.finish(cx))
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
