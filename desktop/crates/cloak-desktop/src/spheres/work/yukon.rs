//! Work -> Yukon Research Workbench panel (`Challenges`, `Runs`, `Submissions`, `Settings`)
//! built on the shared Work App Shell (`WindowPanelRegistry`, `WorkPosture`, `WorkAsyncSlot`,
//! `WorkNotices`, `choice_set`, `spawn_path_picker`, `work_subview_visible`).

use super::pick;
use super::schema::WorkTabId;
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, choice_set, spawn_path_picker,
    work_subview_visible,
};
use super::state::WorkWorkbenchView;
use crate::state::{AppSession, CloakSphere, GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Duration, Utc};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::yukon::{
    YukonCheckoutInspectReply, YukonCheckoutInspectRequest, YukonError, YukonFetchEvent,
    YukonFetchKind, YukonFrontierPoint, YukonLeaderboard, YukonLedgerEntry, YukonLoadState,
    YukonOfflineCache, YukonOpPhase, YukonPreflightReply, YukonPreflightRequest,
    YukonProposeSubmissionInput, YukonReceipt, YukonReply, YukonStageCandidateInput,
    YukonSubmissionOp, YukonTracePolicyVerdict, YukonTrack, classify_yukon_load_state,
    decode_and_ingest_catalog_bytes, decode_and_ingest_history_bytes, ingest_catalog_into_cache,
    ingest_history_into_cache,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, InputCap, MetricStrip, NoticeTone,
    PostureBanner, PrivacyBadgeTone, Row, StatusPill, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum YukonSubTab {
    #[default]
    Challenges,
    Runs,
    Submissions,
    Settings,
}
impl YukonSubTab {
    const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Challenges, "Challenges"),
        (Self::Runs, "Runs"),
        (Self::Submissions, "Submissions"),
        (Self::Settings, "Settings"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum YukonTrackFilter {
    #[default]
    All,
    Open,
    Crypto,
}
impl YukonTrackFilter {
    const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::All, "All"),
        (Self::Open, "Open"),
        (Self::Crypto, "Crypto"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum YukonLedgerLens {
    #[default]
    Profiler,
    Transfer,
    Systems,
    Contrarian,
}
impl YukonLedgerLens {
    const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Profiler, "Profiler"),
        (Self::Transfer, "Transfer"),
        (Self::Systems, "Systems"),
        (Self::Contrarian, "Contrarian"),
    ];
    const fn wire(self) -> &'static str {
        match self {
            Self::Profiler => "profiler",
            Self::Transfer => "transfer",
            Self::Systems => "systems",
            Self::Contrarian => "contrarian",
        }
    }
}

const IN_SEARCH: usize = 0;
const IN_DIR: usize = 1;
const IN_EDITABLE: usize = 2;
const IN_HYP: usize = 3;
const IN_TARGET: usize = 4;
const IN_BASE: usize = 5;
const IN_TRIALS: usize = 6;
const IN_MODEL: usize = 7;
const IN_HARNESS: usize = 8;
const IN_NOTE: usize = 9;
const IN_TRACE_VER: usize = 10;
const IN_TRACE_JSON: usize = 11;
const DEFAULT_POLICY: &str = "{\"traceCapture\": false, \"telemetry\": false}";
const INPUT_SPECS: [(&str, &str, usize); 12] = [
    ("Filter Yukon tracks by title, ID, or rule...", "", 256),
    ("Choose a local Yukon checkout directory…", "", 4_096),
    (
        "Optional comma-separated editablePaths (blank = labinius.fast pinned scope)",
        "",
        2_048,
    ),
    (
        "Hypothesis (e.g. Unroll inner GF(2^128) loop with NEON pmull)",
        "",
        1_024,
    ),
    ("Target file (e.g. solution-arm/src/lib.rs)", "", 512),
    ("Baseline ms (unverified local estimate)", "", 64),
    (
        "Optional comma-separated local trial ms (e.g. 1.91, 1.88, 1.85)",
        "",
        512,
    ),
    ("Model attribution (e.g. claude-opus-4-6)", "", 128),
    ("Harness attribution (e.g. cloak-agent-v1)", "", 128),
    (
        "Public submission note (scanned by Privacy Shield before staging)",
        "",
        4_096,
    ),
    ("Yukon CLI version (e.g. yukon 0.4.2)", "yukon 0.4.2", 128),
    (DEFAULT_POLICY, DEFAULT_POLICY, 16_384),
];

type Cx<'a> = Context<'a, YukonPanelView>;

pub(crate) struct YukonPanelView {
    window_id: String,
    service: DesktopService,
    session: Entity<AppSession>,
    workspace: WeakEntity<WorkspaceWindow>,
    work_view: WeakEntity<WorkWorkbenchView>,
    active_sub_tab: YukonSubTab,
    track_filter: YukonTrackFilter,
    selected_track_id: Option<Uuid>,
    selected_receipt_id: Option<Uuid>,
    cache: YukonOfflineCache,
    ledger: Vec<YukonLedgerEntry>,
    ops: Vec<YukonSubmissionOp>,
    load_state: YukonLoadState,
    live_synced_at: Option<String>,
    via_tor: bool,
    rate_limited_until: Option<DateTime<Utc>>,
    fetch: WorkAsyncSlot,
    browse: WorkAsyncSlot,
    notices: WorkNotices,
    ledger_lens: YukonLedgerLens,
    checkout_arm: bool,
    last_inspection: Option<YukonCheckoutInspectReply>,
    last_preflight: Option<YukonPreflightReply>,
    trace_verdict: Option<YukonTracePolicyVerdict>,
    owner_confirmed_ops: BTreeSet<Uuid>,
    confirm_clear_armed: bool,
    posture: WorkPosture,
    is_visible: bool,
    inputs: Option<Vec<Entity<InputState>>>,
    bound_window_id: Option<WindowId>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for YukonPanelView {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

struct YukonViewDataset {
    tracks: Vec<YukonTrack>,
    selected: Option<YukonTrack>,
    submissions: Vec<YukonReceipt>,
    leaderboard: Option<YukonLeaderboard>,
    load_state: YukonLoadState,
}

impl YukonPanelView {
    fn new(
        window_id: String,
        service: DesktopService,
        session: Entity<AppSession>,
        workspace: WeakEntity<WorkspaceWindow>,
        work_view: WeakEntity<WorkWorkbenchView>,
        cx: &mut Cx,
    ) -> Self {
        let snap = session.read(cx).clone();
        let offline = service.yukon_load_offline_state(None);
        let default_track = offline.cache.tracks.first().map(|t| t.id);
        let load_state = classify_yukon_load_state(
            &offline.cache,
            default_track,
            offline.error.as_deref(),
            None,
        );
        let mut subs = vec![cx.observe(&session, |this, s, cx| {
            if this.sync_session_posture(&s.read(cx).clone()) {
                cx.notify();
            }
        })];
        let sync_vis = |this: &mut Self, cx: &mut Cx| {
            let vis = work_subview_visible(&this.workspace, &this.work_view, WorkTabId::Yukon, cx);
            if this.is_visible != vis {
                this.is_visible = vis;
                if !vis {
                    this.cancel_all();
                    this.confirm_clear_armed = false;
                } else {
                    this.reload_offline_readonly();
                }
                cx.notify();
            }
        };
        if let Some(ws) = workspace.upgrade() {
            subs.push(cx.observe(&ws, move |t, _, cx| sync_vis(t, cx)));
        }
        if let Some(wb) = work_view.upgrade() {
            subs.push(cx.observe(&wb, move |t, _, cx| sync_vis(t, cx)));
        }
        Self {
            window_id,
            service,
            session,
            workspace,
            work_view,
            active_sub_tab: YukonSubTab::Challenges,
            track_filter: YukonTrackFilter::All,
            selected_track_id: default_track,
            selected_receipt_id: None,
            cache: offline.cache,
            ledger: offline.ledger,
            ops: offline.ops,
            load_state,
            live_synced_at: None,
            via_tor: false,
            rate_limited_until: None,
            fetch: WorkAsyncSlot::new(1),
            browse: WorkAsyncSlot::new(1),
            notices: WorkNotices {
                error: offline.error,
                ..Default::default()
            },
            ledger_lens: YukonLedgerLens::Profiler,
            checkout_arm: true,
            last_inspection: None,
            last_preflight: None,
            trace_verdict: None,
            owner_confirmed_ops: BTreeSet::new(),
            confirm_clear_armed: false,
            posture: WorkPosture::from_session(&snap),
            is_visible: true,
            inputs: None,
            bound_window_id: None,
            _subscriptions: subs,
        }
    }

    fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        cloak_ui_kit::BreakUiHarness::mode_for(&self.window_id, cx)
    }

    fn cancel_all(&mut self) {
        self.fetch.cancel();
        self.browse.cancel();
    }

    fn input_val(&self, ix: usize, cx: &App) -> String {
        self.inputs
            .as_ref()
            .and_then(|v| v.get(ix))
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
    }

    fn unlocked_normal(&self, cx: &App) -> bool {
        self.break_ui_mode(cx) == BreakUiMode::Normal
            && self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn ensure_mounted(&mut self, window: &mut Window, cx: &mut Cx) {
        let win_id = window.window_handle().window_id();
        if self.inputs.is_none() {
            let fields: Vec<_> = INPUT_SPECS
                .iter()
                .map(|&(ph, init, cap)| {
                    cx.new(|cx| {
                        let mut f = InputCap::capped_input(window, cx, ph, cap);
                        if !init.is_empty() {
                            f.set_value(init.to_owned(), window, cx);
                        }
                        f
                    })
                })
                .collect();
            let sub = cx.subscribe(&fields[IN_SEARCH], |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
            self._subscriptions.push(sub);
            self.inputs = Some(fields);
        }
        if self.bound_window_id != Some(win_id) {
            self.bound_window_id = Some(win_id);
            let sub = WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                win_id,
                cx.weak_entity(),
                cx,
                Self::cancel_all,
            );
            self._subscriptions.push(sub);
        }
    }

    fn reclassify(&mut self) {
        self.load_state = classify_yukon_load_state(
            &self.cache,
            self.selected_track_id,
            self.notices.error.as_deref(),
            self.notices.warning.as_deref(),
        );
    }

    fn sync_session_posture(&mut self, sess: &AppSession) -> bool {
        let next = WorkPosture::from_session(sess);
        if next == self.posture {
            return false;
        }
        let tor_dropped = self.via_tor && !next.tor_available && self.posture.tor_available;
        self.posture = next;
        let had_active = self.fetch.abort.is_armed();
        self.cancel_all();
        if had_active && tor_dropped {
            self.notices.notice = Some(
                "Active Yukon Tor read cancelled because managed Tor stopped. Saved offline cache remains readable.".into(),
            );
        } else if had_active && !next.is_online() {
            self.notices.notice = Some(
                "Active Yukon read cancelled due to privacy posture change. Saved offline cache remains readable.".into(),
            );
        }
        self.confirm_clear_armed = false;
        if next.locked {
            self.owner_confirmed_ops.clear();
            self.last_inspection = None;
            self.last_preflight = None;
            self.trace_verdict = None;
        }
        self.reclassify();
        true
    }

    fn reload_offline_readonly(&mut self) {
        let state = self
            .service
            .yukon_load_offline_state(self.selected_track_id);
        let has_err = state.error.is_some();
        if let Some(err) = state.error {
            self.notices.error = Some(err);
        }
        if !has_err || !state.cache.tracks.is_empty() {
            self.cache = state.cache;
        }
        if !has_err || !state.ledger.is_empty() {
            self.ledger = state.ledger;
        }
        if !has_err || !state.ops.is_empty() {
            self.ops = state.ops;
        }
        self.sync_selected_track();
        self.reclassify();
    }

    fn sync_selected_track(&mut self) {
        if !self
            .cache
            .tracks
            .iter()
            .any(|t| Some(t.id) == self.selected_track_id)
        {
            self.selected_track_id = self.cache.tracks.first().map(|t| t.id);
        }
    }

    fn save_fetched_cache(&mut self, fetched_at: String, loaded: String, notice: String) {
        self.live_synced_at = Some(fetched_at);
        self.notices.clear();
        match self.service.yukon_save_offline_cache(&self.cache) {
            Ok(()) => self.notices.notice = Some(notice),
            Err(e) => {
                self.notices.warning = Some(format!(
                    "Loaded {loaded}, but offline cache save failed: {}",
                    e.message
                ));
            }
        }
    }

    fn fetch_guard(&self, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        if !self.is_visible
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || !WorkPosture::from_session(s).is_online()
            || (self.via_tor && !s.tor_available)
        {
            return None;
        }
        GuardToken::from_session(
            s,
            self.fetch.gen_id,
            Some(WorkTabId::Yukon.slug()),
            self.via_tor,
        )
    }

    fn start_fetch(&mut self, kind: YukonFetchKind, cx: &mut Cx) {
        if let Some(until) = self.rate_limited_until {
            let rem = (until - Utc::now()).num_seconds();
            if rem > 0 {
                self.notices.warning = Some(format!(
                    "Yukon API rate limit active — wait {rem}s before refreshing again."
                ));
                self.reclassify();
                return cx.notify();
            }
            self.rate_limited_until = None;
        }
        let gen_id = self.fetch.cancel();
        let (via_tor, tor_ok) = (self.via_tor, self.session.read(cx).tor_available);
        let svc = self.service.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.fetch.abort, None),
            Self::fetch_guard,
            async move {
                let proxy = via_tor
                    .then(|| svc.discover_managed_tor_endpoint(tor_ok))
                    .flatten();
                let (mut handle, rx) = svc
                    .yukon_start_fetch(gen_id, kind, via_tor, proxy)
                    .map_err(|e| e.message)?;
                let ev = rx
                    .recv()
                    .await
                    .map_err(|_| "Yukon read interrupted.".to_owned())?;
                handle.mark_finished();
                Ok::<_, String>(ev)
            },
            |this, res, cx| match res {
                Ok(ev) => this.handle_fetch_event(ev, cx),
                Err(msg) => {
                    this.notices.error = Some(msg);
                    this.reclassify();
                    cx.notify();
                }
            },
        );
        if started {
            self.notices.error = None;
            self.notices.notice = None;
        }
        cx.notify();
    }

    fn handle_fetch_event(&mut self, ev: YukonFetchEvent, cx: &mut Cx) {
        match ev {
            YukonFetchEvent::Completed { generation, reply } if generation == self.fetch.gen_id => {
                match *reply {
                    YukonReply::Catalog { tracks, fetched_at } => {
                        let n = tracks.len();
                        ingest_catalog_into_cache(&mut self.cache, tracks, fetched_at.clone());
                        self.sync_selected_track();
                        let lbl = Format::plural(n, "track", "tracks");
                        self.save_fetched_cache(
                            fetched_at,
                            format!("{n} track(s)"),
                            format!("Loaded {lbl} from Yukon (saved to offline cache)."),
                        );
                    }
                    YukonReply::History {
                        track_id,
                        submissions,
                        leaderboard,
                        fetched_at,
                    } => {
                        let n = submissions.len();
                        ingest_history_into_cache(
                            &mut self.cache,
                            track_id,
                            submissions,
                            leaderboard,
                            fetched_at.clone(),
                        );
                        let lbl = Format::plural(n, "public submission", "public submissions");
                        self.save_fetched_cache(
                            fetched_at,
                            format!("{n} submission(s)"),
                            format!("Loaded {lbl} and computed frontier/Pareto leaderboard."),
                        );
                    }
                    YukonReply::Guidance { content } => {
                        let b = Format::plural(content.len(), "byte", "bytes");
                        self.notices.notice = Some(format!(
                            "Verified pinned Yukon guidance ({b}, SHA-256 matched)."
                        ));
                    }
                    YukonReply::Cancelled => {
                        self.notices.notice = Some("Yukon read cancelled cleanly.".into());
                    }
                    YukonReply::RateLimited {
                        retry_after_secs,
                        message,
                    } => {
                        self.rate_limited_until = Some(
                            Utc::now() + Duration::seconds(retry_after_secs.clamp(1, 3600) as i64),
                        );
                        self.notices.warning =
                            Some(format!("{message} (retry after {retry_after_secs}s)."));
                    }
                }
            }
            YukonFetchEvent::Failed {
                generation,
                message,
                ..
            } if generation == self.fetch.gen_id => {
                self.notices.error = Some(message);
            }
            _ => return,
        }
        self.reclassify();
        cx.notify();
    }

    fn effective_dataset(&self, mode: BreakUiMode) -> YukonViewDataset {
        let preview;
        let (cache, load_state) = match mode {
            BreakUiMode::Normal => (&self.cache, self.load_state.clone()),
            BreakUiMode::Empty => {
                preview = YukonOfflineCache::default();
                (&preview, YukonLoadState::Empty)
            }
            _ => {
                preview = build_break_ui_preview_cache(mode);
                (&preview, YukonLoadState::OfflineCached)
            }
        };
        let selected = self
            .selected_track_id
            .and_then(|id| cache.tracks.iter().find(|t| t.id == id))
            .or_else(|| cache.tracks.first());
        let (submissions, leaderboard) = selected
            .and_then(|t| cache.track_history(t.id))
            .map(|h| (h.submissions.clone(), h.leaderboard.clone()))
            .unwrap_or_default();
        YukonViewDataset {
            tracks: cache.tracks.clone(),
            selected: selected.cloned(),
            submissions,
            leaderboard,
            load_state,
        }
    }

    fn browse_guard(&self, cx: &App) -> Option<GuardToken> {
        if !self.is_visible
            || self.active_sub_tab != YukonSubTab::Runs
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || self
                .workspace
                .upgrade()?
                .read(cx)
                .is_any_break_ui_active(cx)
        {
            return None;
        }
        GuardToken::from_session(
            self.session.read(cx),
            self.browse.gen_id,
            Some("yukon-checkout"),
            false,
        )
    }

    fn browse_checkout(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.browse_guard(cx).is_none() || !self.unlocked_normal(cx) {
            return;
        }
        self.browse.cancel();
        let (track, win) = (self.selected_track_id, window.window_handle());
        let opts = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a local Yukon checkout directory".into()),
        };
        spawn_path_picker(
            self,
            cx,
            &self.service,
            &self.browse.abort,
            opts,
            move |t, cx| {
                (t.selected_track_id == track)
                    .then(|| t.browse_guard(cx))
                    .flatten()
            },
            move |this, picked, cx| {
                match picked {
                    Ok(Some(path)) => {
                        if let Some(dir) = this.inputs.as_ref().and_then(|v| v.get(IN_DIR)) {
                            let _ = cx.update_window(win, |_, w, cx| {
                                dir.update(cx, |st, cx| {
                                    st.set_value(path.to_string_lossy().into_owned(), w, cx);
                                });
                            });
                        }
                    }
                    Ok(None) => return,
                    Err(()) => {
                        this.notices.error =
                            Some("Could not open the folder picker. Try again.".into());
                    }
                }
                cx.notify();
            },
        );
    }

    fn run_checkout_inspection(&mut self, cx: &mut Cx) {
        let dir_raw = self.input_val(IN_DIR, cx);
        let dir_trim = dir_raw.trim();
        if dir_trim.is_empty() {
            self.notices.error =
                Some("Enter an absolute local checkout directory path to inspect.".into());
            return cx.notify();
        }
        let editable_paths: Vec<String> = self
            .input_val(IN_EDITABLE, cx)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let req = YukonCheckoutInspectRequest {
            root_dir: PathBuf::from(dir_trim),
            arm: editable_paths.is_empty().then_some(self.checkout_arm),
            editable_paths,
        };
        match self.service.yukon_inspect_checkout(req) {
            Ok(reply) => {
                let files = Format::plural(reply.files.len(), "file", "files");
                let findings = reply.preflight_findings.len();
                self.last_inspection = Some(reply);
                let msg = if findings == 0 {
                    format!("Checked {files}. No secrets found.")
                } else {
                    let sec = Format::plural(findings, "possible secret", "possible secrets");
                    format!("Checked {files}. Remove {sec} before staging.")
                };
                self.notices.succeed(msg);
            }
            Err(err) => {
                self.last_inspection = None;
                self.notices.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn stage_inspected_candidate(&mut self, track: Option<YukonTrack>, cx: &mut Cx) {
        let Some(inspection) = self.last_inspection.clone() else {
            self.notices.error =
                Some("Inspect a local checkout before staging a candidate.".into());
            return cx.notify();
        };
        let input = match track {
            Some(t) => YukonStageCandidateInput {
                track_id: t.id,
                track_name: t.name,
                track_title: Some(t.title),
                evaluation_id: t
                    .eval_key
                    .split(':')
                    .next()
                    .and_then(|s| Uuid::parse_str(s.trim()).ok()),
                closes_at: t.closes_at,
                base_rev: t.rule_lines.iter().find_map(|l| {
                    l.text
                        .strip_prefix("Revision · ")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                }),
                max_submission_bytes: t.max_submission_bytes.and_then(|n| usize::try_from(n).ok()),
                inspection,
            },
            None => YukonStageCandidateInput {
                track_id: Uuid::new_v4(),
                track_name: "local-staging".into(),
                track_title: Some("Local Staging Candidate".into()),
                evaluation_id: None,
                closes_at: None,
                base_rev: None,
                max_submission_bytes: None,
                inspection,
            },
        };
        let res = self
            .service
            .yukon_stage_candidate(input, Some("Owner".into()));
        self.show_op_result(res, cx, |this, op| {
            this.active_sub_tab = YukonSubTab::Submissions;
            let sha = Format::end_truncate(&op.candidate_sha256, 18);
            format!(
                "Staged candidate {} (SHA-256 {sha}…). Add attribution & confirm in Submissions.",
                op.op_id
            )
        });
    }

    fn add_ledger_entry(&mut self, track: Option<YukonTrack>, window: &mut Window, cx: &mut Cx) {
        let hyp = self.input_val(IN_HYP, cx).trim().to_owned();
        if hyp.is_empty() {
            self.notices.error =
                Some("Enter a research hypothesis before recording to the ledger.".into());
            return cx.notify();
        }
        let baseline = match parse_optional_positive_ms(&self.input_val(IN_BASE, cx)) {
            Ok(v) => v,
            Err(bad) => {
                self.notices.error = Some(format!(
                    "Invalid baseline ms value '{bad}'. Enter a positive number in ms (e.g. 2.40) — your inputs were preserved."
                ));
                return cx.notify();
            }
        };
        let trials_ms = match parse_trial_ms_tokens(&self.input_val(IN_TRIALS, cx)) {
            Ok(v) => v,
            Err(bad) => {
                self.notices.error = Some(format!(
                    "Invalid trial ms token '{bad}'. Enter positive comma-separated numbers in ms \
                     (e.g. 1.91, 1.88, 1.85) — your inputs were preserved."
                ));
                return cx.notify();
            }
        };
        let n = trials_ms.len();
        let entry = YukonLedgerEntry {
            id: Uuid::new_v4(),
            track_id: track.map_or_else(|| "general".into(), |t| t.id.hyphenated().to_string()),
            created_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            lens: self.ledger_lens.wire().into(),
            hypothesis: hyp,
            target_file: self.input_val(IN_TARGET, cx).trim().to_owned(),
            baseline_ms: baseline,
            trials_ms,
            status: pick(n == 0, "planned", "measured").into(),
            notes: String::new(),
            recorded_by: Some("Owner".into()),
        };
        match self.service.yukon_upsert_shared_ledger(entry) {
            Ok(saved) => {
                if let Some(inputs) = &self.inputs {
                    for f in &inputs[IN_HYP..=IN_TRIALS] {
                        f.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    }
                }
                self.ledger = self
                    .service
                    .yukon_list_shared_ledger(None)
                    .unwrap_or_default();
                let base = saved
                    .baseline_ms
                    .map(|b| format!(", baseline {b:.2} ms"))
                    .unwrap_or_default();
                let msg = if let Some(p50) = saved.median_ms() {
                    let tr = Format::plural(n, "trial", "trials");
                    format!(
                        "Recorded hypothesis ({tr}, local dev p50 {p50:.2} ms{base}) to local Yukon ledger."
                    )
                } else {
                    format!(
                        "Recorded hypothesis as planned (0 trials{base}) to local Yukon ledger."
                    )
                };
                self.notices.succeed(msg);
            }
            Err(err) => self.notices.error = Some(err.message),
        }
        cx.notify();
    }

    fn delete_ledger_entry(&mut self, entry_id: Uuid, cx: &mut Cx) {
        if !self.unlocked_normal(cx) {
            return;
        }
        match self.service.yukon_delete_shared_ledger(entry_id) {
            Ok(_) => {
                self.ledger = self
                    .service
                    .yukon_list_shared_ledger(None)
                    .unwrap_or_default();
                self.notices
                    .succeed("Removed entry from local Yukon ledger.");
            }
            Err(err) => self.notices.error = Some(err.message),
        }
        cx.notify();
    }

    fn open_isolated_local_chat(
        &mut self,
        track: Option<YukonTrack>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let (tid, title, measure, reqs) = match track {
            Some(t) => (
                t.id.hyphenated().to_string(),
                t.title,
                t.measure,
                t.requirements,
            ),
            None => (
                "general".into(),
                "Yukon Research Track".into(),
                "Local optimization".into(),
                "Offline local research session".into(),
            ),
        };
        let prompt = format!(
            "Isolated Yukon research brief (personal AI Profile & Memory excluded):\n\
             Track: {title} ({tid})\nMeasure: {measure}\nHardware notes: {reqs}\n\
             Help design a falsifiable optimization hypothesis and local 5-trial test plan."
        );
        let _ = self
            .service
            .workspace_open_isolated_work_thread("yukon", &tid, &prompt);
        self.notices.notice = Some(format!(
            "Opened isolated Local Chat brief for {title} (returning to Work → Yukon keeps this track selected)."
        ));
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |w, cx| w.select_sphere(CloakSphere::Chat, window, cx));
        }
        cx.notify();
    }

    fn run_trace_and_note_preflight(&mut self, cx: &mut Cx) {
        let (ver, json_s, note) = (
            self.input_val(IN_TRACE_VER, cx),
            self.input_val(IN_TRACE_JSON, cx),
            self.input_val(IN_NOTE, cx),
        );
        match self.service.yukon_verify_trace_policy(&ver, &json_s) {
            Ok(verdict) => {
                self.trace_verdict = Some(verdict.clone());
                let req = YukonPreflightRequest {
                    files: Vec::new(),
                    notes: (!note.trim().is_empty()).then_some(note),
                    private_terms: Vec::new(),
                };
                match self.service.yukon_preflight_scan(req) {
                    Ok(reply) => {
                        let scrubbed = reply.scrubbed_count;
                        self.last_preflight = Some(reply);
                        let msg = if verdict.verified_off {
                            format!(
                                "Trace policy verified OFF (CLI {}) · Note Privacy Shield scrubbed {scrubbed} item(s).",
                                verdict.cli_version
                            )
                        } else {
                            format!(
                                "Trace capture is ENABLED on CLI {} — external submission remains blocked.",
                                verdict.cli_version
                            )
                        };
                        self.notices.succeed(msg);
                    }
                    Err(e) => self.notices.error = Some(e.message),
                }
            }
            Err(err) => {
                self.trace_verdict = None;
                self.notices.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn show_op_result(
        &mut self,
        result: Result<YukonSubmissionOp, YukonError>,
        cx: &mut Cx,
        success: impl FnOnce(&mut Self, YukonSubmissionOp) -> String,
    ) {
        match result {
            Ok(op) => {
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                let msg = success(self, op);
                self.notices.succeed(msg);
            }
            Err(err) => self.notices.error = Some(err.message),
        }
        cx.notify();
    }

    fn approve_pending_op(&mut self, op_id: Uuid, cx: &mut Cx) {
        if !self.unlocked_normal(cx) {
            return;
        }
        if !self.owner_confirmed_ops.contains(&op_id) {
            self.notices.error = Some(
                "Tick the explicit owner confirmation checkbox before approving this submission."
                    .into(),
            );
            return cx.notify();
        }
        let device = format!("cloak-desktop-{}", self.window_id);
        let res = self
            .service
            .yukon_approve_proposal(op_id, Uuid::new_v4(), &device, 300);
        self.show_op_result(res, cx, |this, op| {
            this.owner_confirmed_ops.remove(&op_id);
            let d = op
                .approval_digest
                .as_deref()
                .map_or_else(|| "minted".into(), |d| Format::end_truncate(d, 18));
            format!(
                "ApprovalBindingV3 minted locally ({d}…). Native CLI dispatch remains off unless verified."
            )
        });
    }

    fn clear_saved_data(&mut self, cx: &mut Cx) {
        if !self.unlocked_normal(cx) {
            return;
        }
        if !self.confirm_clear_armed {
            self.confirm_clear_armed = true;
            self.notices.notice = Some(
                "Click 'Confirm Clear Cache' to erase saved catalog/history cache (dispatched locks are preserved).".into(),
            );
            return cx.notify();
        }
        self.confirm_clear_armed = false;
        self.fetch.cancel();
        self.owner_confirmed_ops.clear();
        self.last_inspection = None;
        self.last_preflight = None;
        self.trace_verdict = None;
        match self.service.yukon_clear_offline_data(false) {
            Ok(cleared_ops) => {
                self.cache = YukonOfflineCache::default();
                self.selected_track_id = None;
                self.selected_receipt_id = None;
                self.live_synced_at = None;
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                self.notices.clear();
                self.reclassify();
                self.notices.notice = Some(format!(
                    "Cleared saved Yukon offline cache and {cleared_ops} non-dispatched local op(s)."
                ));
            }
            Err(err) => self.notices.error = Some(err.message),
        }
        cx.notify();
    }

    fn chart_point(id: String, receipt: Uuid, cx: &Cx) -> Stateful<Div> {
        v_flex()
            .id(id)
            .cursor_pointer()
            .on_click(cx.listener(move |t, _, _, cx| {
                t.selected_receipt_id = Some(receipt);
                cx.notify();
            }))
    }

    fn form_head(&self, build: impl FnOnce(&[Entity<InputState>], Div) -> Div) -> Vec<AnyElement> {
        self.inputs
            .as_ref()
            .map(|ins| vec![build(ins, v_flex().p_3().gap_2()).into_any_element()])
            .unwrap_or_default()
    }

    fn render_frontier_chart(
        &self,
        track: &YukonTrack,
        leaderboard: Option<&YukonLeaderboard>,
        local_p50_ms: Option<f64>,
        compact: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let points: Vec<_> = leaderboard
            .into_iter()
            .flat_map(|lb| &lb.frontier)
            .filter(|p| p.score_value.is_finite())
            .collect();
        if points.is_empty() {
            let title = pick(
                leaderboard.is_some(),
                "Frontier Progression (No Ranked Scalar Scores)",
                "Frontier Progression (Not Loaded)",
            );
            let reason = leaderboard.and_then(|lb| lb.unranked_reason.clone()).unwrap_or_else(|| {
                "No comparable accepted scalar scores loaded yet. Refresh track history to plot frontier progression.".into()
            });
            return EmptyState::new("yukon-frontier-empty", title, reason)
                .maybe_action(None)
                .render(cx)
                .into_any_element();
        }
        let is_time = matches!(track.pilot.as_deref(), Some("arm" | "x86"));
        let unit = pick(is_time, " ms", "");
        let higher = track.higher_is_better == Some(true);
        let (lo, hi) = chart_range(points.iter().map(|p| p.score_value));
        let shown =
            downsample_frontier_points(&points, pick(compact, 8, 14), self.selected_receipt_id);
        let active = self
            .selected_receipt_id
            .and_then(|rid| points.iter().find(|p| p.id == rid).copied())
            .or_else(|| points.iter().rev().find(|p| p.is_record).copied());
        let summary = active.map_or_else(
            || format!("{} accepted", points.len()),
            |pt| {
                let tag = pick(
                    pt.promoted,
                    " · Promoted",
                    pick(pt.is_record, " · Record", ""),
                );
                format!("{} · {}{unit}{tag}", pt.solver, pt.score_text)
            },
        );
        let bars = shown.into_iter().enumerate().map(|(ix, pt)| {
            let norm = norm_axis(pt.score_value, (lo, hi));
            let h = ((0.20 + 0.80 * if higher { norm } else { 1.0 - norm }) * 64.0).round() as f32;
            Self::chart_point(format!("yukon-fbar-{ix}"), pt.id, cx)
                .flex_1()
                .min_w(px(14.))
                .items_center()
                .justify_end()
                .gap_0p5()
                .child(
                    div()
                        .w_full()
                        .max_w(px(28.))
                        .h(px(h))
                        .rounded_sm()
                        .bg(point_color(pt.promoted, pt.is_record))
                        .when(self.selected_receipt_id == Some(pt.id), |d| {
                            d.border_2().border_color(cx.theme().foreground)
                        }),
                )
                .child(UiSurface::quiet(pick(pt.is_record, "★", "·"), cx))
                .into_any_element()
        });
        let foot = format!(
            "Direction: {} · {} accepted · Range {lo:.3}–{hi:.3}{unit}",
            pick(higher, "Higher wins", "Lower wins"),
            points.len()
        );
        UiSurface::card("yukon-frontier-chart", cx)
            .child(summary_header(
                "Frontier Progression (Official Accepted)",
                summary,
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .h(px(86.))
                    .px_1()
                    .pt_2()
                    .gap_1()
                    .items_end()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .children(bars),
            )
            .child(
                UiSurface::bar()
                    .gap_2()
                    .child(UiSurface::quiet(foot, cx))
                    .when_some(local_p50_ms, |bar, est| {
                        let extra =
                            pick(is_time, "", " · non-time metric, not directly comparable");
                        bar.child(StatusPill::privacy(
                            format!("Local dev p50 {est:.2} ms (unverified{extra})"),
                            PrivacyBadgeTone::Caution,
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_pareto_chart(
        &self,
        track: &YukonTrack,
        leaderboard: Option<&YukonLeaderboard>,
        cx: &mut Cx,
    ) -> AnyElement {
        let points: Vec<_> = leaderboard
            .into_iter()
            .flat_map(|lb| &lb.pareto_points)
            .filter(|p| p.x.is_finite() && p.y.is_finite())
            .collect();
        if points.is_empty() {
            let is_pareto = track.objectives.as_deref().is_some_and(|o| o.len() >= 2)
                || track.measure.contains("Pareto");
            return if is_pareto {
                EmptyState::new(
                    "yukon-pareto-empty",
                    "Pareto Trade-Off Frontier",
                    "No comparable accepted multi-objective submissions loaded yet.",
                )
                .maybe_action(None)
                .render(cx)
                .into_any_element()
            } else {
                div().into_any_element()
            };
        }
        let front = points.iter().filter(|p| p.on_frontier).count();
        let obj_lbl = |i: usize, fb: &str| {
            track
                .objectives
                .as_deref()
                .and_then(|o| o.get(i))
                .map_or_else(
                    || fb.to_owned(),
                    |o| format!("{} ({})", o.name, o.direction),
                )
        };
        let (xr, yr) = (
            chart_range(points.iter().map(|p| p.x)),
            chart_range(points.iter().map(|p| p.y)),
        );
        let bar = |val, range, color: Rgba| {
            let pct = (12.0 + 88.0 * norm_axis(val, range)).round() as f32;
            div()
                .flex_1()
                .h(px(6.))
                .rounded_sm()
                .bg(cx.theme().border)
                .child(
                    div()
                        .h_full()
                        .w(relative(pct / 100.0))
                        .rounded_sm()
                        .bg(color),
                )
        };
        let rows = points.iter().take(8).enumerate().map(|(ix, pt)| {
            let lbl = pick(
                pt.promoted,
                "Promoted",
                pick(pt.on_frontier, "Non-dominated", "Dominated"),
            );
            let tone = pick(pt.on_frontier, NoticeTone::LiveGreen, NoticeTone::Neutral);
            let border = pick(
                self.selected_receipt_id == Some(pt.id),
                cx.theme().foreground,
                cx.theme().border,
            );
            let head = format!(
                "{} · ({:.3}, {:.3})",
                Format::end_truncate(&pt.solver, 28),
                pt.x,
                pt.y
            );
            Self::chart_point(format!("yukon-pareto-{ix}"), pt.id, cx)
                .w_full()
                .gap_1()
                .p_1p5()
                .rounded_sm()
                .border_1()
                .border_color(border)
                .child(
                    UiSurface::bar()
                        .justify_between()
                        .child(div().text_xs().font_medium().child(head))
                        .child(StatusPill::label(lbl, tone, cx)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(bar(pt.x, xr, point_color(pt.promoted, pt.on_frontier)))
                        .child(bar(pt.y, yr, rgb(0xe69f00))),
                )
                .into_any_element()
        });
        let sub = format!(
            "{front} non-dominated of {} · {} vs {}",
            points.len(),
            obj_lbl(0, "Objective X"),
            obj_lbl(1, "Objective Y")
        );
        UiSurface::card("yukon-pareto-chart", cx)
            .child(summary_header("Pareto Trade-Off Frontier", sub, cx))
            .children(rows)
            .into_any_element()
    }

    fn render_challenges_tab(
        &self,
        sess: &AppSession,
        ds: &YukonViewDataset,
        compact: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let (tracks, selected, submissions, leaderboard, load_state) = (
            ds.tracks.as_slice(),
            ds.selected.as_ref(),
            ds.submissions.as_slice(),
            ds.leaderboard.as_ref(),
            &ds.load_state,
        );
        let busy = self.fetch.abort.is_armed();
        let rate_lim = self.rate_limited_until.is_some_and(|u| Utc::now() < u);
        let refresh_dis = busy || rate_lim || self.fetch_guard(cx).is_none();
        let q = self.input_val(IN_SEARCH, cx).trim().to_ascii_lowercase();
        let filtered: Vec<&YukonTrack> = tracks
            .iter()
            .filter(|t| match self.track_filter {
                YukonTrackFilter::All => true,
                YukonTrackFilter::Open => t.status.eq_ignore_ascii_case("open"),
                YukonTrackFilter::Crypto => t.crypto,
            })
            .filter(|t| {
                q.is_empty()
                    || t.title.to_ascii_lowercase().contains(&q)
                    || t.name.to_ascii_lowercase().contains(&q)
                    || t.id.hyphenated().to_string().contains(&q)
            })
            .collect();
        let (f_val, f_sub) =
            match leaderboard.and_then(|lb| lb.frontier.iter().rfind(|p| p.is_record)) {
                Some(p) => (
                    p.score_text.clone(),
                    format!("Official record · {}", p.solver),
                ),
                None => (
                    load_state.label().to_owned(),
                    pick(
                        selected.is_some(),
                        "Refresh track history for frontier",
                        "No Yukon catalog loaded yet",
                    )
                    .into(),
                ),
            };
        let (p_val, p_sub) = match leaderboard {
            Some(lb) if !lb.pareto_points.is_empty() => (
                format!(
                    "{} / {}",
                    lb.pareto_points.iter().filter(|p| p.on_frontier).count(),
                    lb.pareto_points.len()
                ),
                "Non-dominated Pareto points",
            ),
            Some(_) => ("Scalar track".to_owned(), "Single-objective evaluation"),
            None => (load_state.label().to_owned(), "History not loaded"),
        };
        let fetch_btn = |id: &'static str, lbl: &'static str, st, kind: YukonFetchKind| {
            Btn::of(
                id,
                lbl,
                st,
                refresh_dis,
                cx.listener(move |t, _, _, cx| t.start_fetch(kind.clone(), cx)),
            )
        };
        let link_btn = |id: &'static str, lbl: &'static str, url: &str| {
            let ok = cloak_core::yukon::valid_external_url(url);
            let dst = url.to_owned();
            Btn::of(
                id,
                pick(ok, lbl, "Unapproved source"),
                Btn::Ghost,
                !ok || self.fetch_guard(cx).is_none(),
                cx.listener(move |t, _, _, cx| {
                    if ok
                        && t.fetch_guard(cx).is_some()
                        && crate::spheres::regents::browser_session_allowed(&t.service)
                    {
                        cx.open_url(&dst);
                    }
                }),
            )
            .tooltip(url.to_owned())
        };
        let bar = UiSurface::bar()
            .gap_2()
            .child(fetch_btn(
                "yukon-refresh-catalog",
                pick(busy, "Loading…", "Refresh Challenges"),
                Btn::Primary,
                YukonFetchKind::Catalog,
            ))
            .child(link_btn(
                "yukon-open-web",
                "Open Yukon ↗",
                "https://www.yukon.org/",
            ))
            .when_some(selected.and_then(|t| t.source_url.as_deref()), |b, u| {
                b.child(link_btn("yukon-open-source", "Open Source ↗", u))
            })
            .when_some(selected, |b, tr| {
                b.child(fetch_btn(
                    "yukon-refresh-history",
                    "Refresh Track History",
                    Btn::Ghost,
                    YukonFetchKind::History {
                        track_id: tr.id,
                        eval_key: tr.eval_key.clone(),
                    },
                ))
            })
            .when(busy, |b| {
                b.child(Btn::act(
                    "yukon-cancel-fetch",
                    "Cancel",
                    Btn::Danger,
                    cx.listener(|t, _, _, cx| {
                        t.fetch.cancel();
                        t.notices.notice = Some("Cancelled Yukon request.".into());
                        t.reclassify();
                        cx.notify();
                    }),
                ))
            })
            .child(choice_set(
                "yukon-track-filter",
                YukonTrackFilter::ITEMS,
                self.track_filter,
                |t, f, cx| {
                    t.track_filter = f;
                    cx.notify();
                },
                cx,
            ));
        let mut body = UiSurface::col()
            .child(MetricStrip::tuples(
                [
                    (
                        "Discovery State",
                        load_state.label().to_owned(),
                        Format::plural(tracks.len(), "track", "tracks"),
                    ),
                    ("Frontier", f_val, f_sub),
                    ("Pareto", p_val, p_sub.into()),
                ],
                cx,
            ))
            .child(bar)
            .when(self.via_tor && !sess.tor_available, |b| {
                b.child(UiSurface::quiet("Start Tor to refresh Yukon.", cx))
            })
            .when_some(
                self.inputs.as_ref().and_then(|v| v.get(IN_SEARCH)),
                |b, inp| b.child(Input::new(inp)),
            );
        if filtered.is_empty() {
            let (title, msg) = match load_state {
                YukonLoadState::NotLoaded => (
                    "Public Yukon Catalog Not Loaded",
                    "Click Refresh Challenges (when Cloud is allowed) to discover public Yukon \
                     tracks. No account or wallet is required for discovery."
                        .to_owned(),
                ),
                YukonLoadState::Failed { reason } => ("Yukon Catalog Load Failed", reason.clone()),
                YukonLoadState::Empty => (
                    "No Public Tracks Returned",
                    "The Yukon catalog returned 0 active visible tracks.".to_owned(),
                ),
                _ => (
                    "No Matching Tracks",
                    "Clear or relax the track search filter above.".to_owned(),
                ),
            };
            body = body.child(
                EmptyState::new("yukon-tracks-empty", title, msg)
                    .maybe_action(None)
                    .render(cx),
            );
        } else {
            let rows = filtered.into_iter().take(24).enumerate().map(|(ix, tr)| {
                let is_sel = selected.is_some_and(|s| s.id == tr.id);
                let tid = tr.id;
                let sub = format!(
                    "{} · {} · {}",
                    tr.status,
                    tr.measure,
                    tr.summary_lines
                        .first()
                        .map_or("Public discovery", String::as_str)
                );
                let cb = cx.listener(move |t, _, _, cx| {
                    t.browse.cancel();
                    t.selected_track_id = Some(tid);
                    t.selected_receipt_id = None;
                    t.reclassify();
                    cx.notify();
                });
                Row::action(
                    Format::end_truncate(&tr.title, 48),
                    Format::end_truncate(&sub, 88),
                    (
                        format!("yukon-select-track-{ix}"),
                        pick(is_sel, "Selected", "Select"),
                        pick(is_sel, Btn::Primary, Btn::Ghost),
                        false,
                    ),
                    cb,
                    cx,
                )
            });
            body = body.child(FormPageBuilder::group_section(
                "yukon-track-list",
                "Public Discovery Tracks (Read-Only)",
                Some("Selecting a track persists across Work tabs and sphere switches.".into()),
                rows,
                None,
                cx,
            ));
        }
        if let Some(tr) = selected {
            let tid_str = tr.id.hyphenated().to_string();
            let local_p50 = self
                .ledger
                .iter()
                .filter(|e| e.track_id.eq_ignore_ascii_case(&tid_str))
                .filter_map(YukonLedgerEntry::median_ms)
                .min_by(f64::total_cmp);
            let scope = tr
                .editable_paths
                .as_deref()
                .filter(|p| !p.is_empty())
                .map_or_else(|| "Inspect repository rules".into(), |p| p.join(", "));
            let mut det = vec![
                Row::kv_sub("Track & Evaluation", &tr.requirements, &tr.measure, cx),
                Row::kv_sub(
                    "Editable Scope",
                    scope,
                    format!("{} cached receipts", submissions.len()),
                    cx,
                ),
            ];
            det.extend(
                tr.summary_lines
                    .iter()
                    .take(3)
                    .map(|l| Row::kv_sub("Catalog Note", l, "Public", cx)),
            );
            body = body
                .child(FormPageBuilder::group_section(
                    "yukon-selected-track-detail",
                    format!("Selected Track · {}", tr.title),
                    Some(format!("Track ID: {tid_str}").into()),
                    det,
                    None,
                    cx,
                ))
                .child(self.render_frontier_chart(tr, leaderboard, local_p50, compact, cx))
                .child(self.render_pareto_chart(tr, leaderboard, cx));
            if let Some(rcpt) = self
                .selected_receipt_id
                .and_then(|rid| submissions.iter().find(|r| r.id == rid))
            {
                let mut r_rows = vec![receipt_row(rcpt, false, cx)];
                if let Some(c) = &rcpt.claimed_score_text {
                    r_rows.push(Row::kv_sub("Claimed Score", c, "Unverified claim", cx));
                }
                if let Some(p) = &rcpt.promotion_status {
                    r_rows.push(Row::kv_sub("Promotion Status", p, "Official", cx));
                }
                r_rows.extend(rcpt.details.iter().take(3).map(|d| {
                    Row::kv_sub("Receipt Detail", &d.text, pick(d.mono, "Ref", "Info"), cx)
                }));
                body = body.child(FormPageBuilder::group_section(
                    "yukon-selected-receipt-detail",
                    "Selected Chart Point Receipt",
                    Some(
                        "Click any Frontier bar or Pareto row to inspect its public receipt."
                            .into(),
                    ),
                    r_rows,
                    None,
                    cx,
                ));
            }
        }
        body.into_any_element()
    }

    fn render_runs_tab(&self, selected: Option<&YukonTrack>, cx: &mut Cx) -> AnyElement {
        let track_key = selected.map(|t| t.id.hyphenated().to_string());
        let mut ledger = self
            .ledger
            .iter()
            .filter(|e| {
                track_key
                    .as_deref()
                    .is_none_or(|k| e.track_id.eq_ignore_ascii_case(k) || e.track_id == "general")
            })
            .take(12)
            .peekable();
        let tr_opt = selected.cloned();
        let t1 = tr_opt.clone();
        let handoff = [Row::action(
            selected.map_or_else(
                || "Research Brief · General Yukon".into(),
                |t| format!("Research Brief · {}", t.title),
            ),
            "Switching back from Chat returns to this exact selected track.",
            (
                "yukon-open-isolated-chat",
                "Open Isolated Local Chat",
                Btn::Primary,
                false,
            ),
            cx.listener(move |t, _, w, cx| t.open_isolated_local_chat(t1.clone(), w, cx)),
            cx,
        )];
        let mut insp_rows = self.form_head(|inputs, form| {
            let scopes = [
                ("yukon-scope-arm", "Pinned ARM (solution-arm)", true),
                ("yukon-scope-x86", "Pinned x86 (solution)", false),
            ]
            .map(|(id, lbl, arm)| {
                Btn::choice(
                    id,
                    lbl,
                    self.checkout_arm == arm,
                    cx.listener(move |t, _, _, cx| {
                        t.checkout_arm = arm;
                        cx.notify();
                    }),
                )
            });
            let dir_row = h_flex()
                .w_full()
                .min_w_0()
                .gap_1p5()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&inputs[IN_DIR]).w_full()),
                )
                .child(Btn::of(
                    "yukon-checkout-browse-btn",
                    "Browse…",
                    Btn::Ghost,
                    self.browse_guard(cx).is_none(),
                    cx.listener(|t, _, w, cx| t.browse_checkout(w, cx)),
                ));
            let t2 = tr_opt.clone();
            let acts = UiSurface::bar()
                .gap_1p5()
                .children(scopes)
                .child(Btn::act(
                    "yukon-inspect-checkout-btn",
                    "Inspect Checkout",
                    Btn::Primary,
                    cx.listener(|t, _, _, cx| t.run_checkout_inspection(cx)),
                ))
                .when_some(self.last_inspection.as_ref(), |b, insp| {
                    b.child(Btn::of(
                        "yukon-stage-candidate-btn",
                        "Freeze & Stage Candidate",
                        Btn::Ghost,
                        !insp.preflight_findings.is_empty(),
                        cx.listener(move |t, _, _, cx| t.stage_inspected_candidate(t2.clone(), cx)),
                    ))
                });
            form.child(UiSurface::quiet("Checkout folder", cx))
                .child(dir_row)
                .child(Input::new(&inputs[IN_EDITABLE]))
                .child(acts)
        });
        if let Some(insp) = &self.last_inspection {
            let files = Format::plural(insp.files.len(), "file", "files");
            let manifest = pick(
                insp.manifest_verified,
                "SHA-256 verified",
                "Unpinned editablePaths",
            );
            insp_rows.push(Row::kv_sub(
                format!("Inspected Scope · {}", insp.scope_label),
                format!(
                    "{files} · {} · Manifest {manifest}",
                    Format::bytes(insp.total_bytes as u64)
                ),
                pick(
                    insp.preflight_findings.is_empty(),
                    "0 secrets",
                    "Secrets blocked",
                ),
                cx,
            ));
            insp_rows.extend(insp.preflight_findings.iter().take(6).map(|f| {
                Row::kv_sub(
                    format!("Secret Finding · {}", f.kind),
                    format!("{}:{} (raw value never stored)", f.path, f.line),
                    "Blocked",
                    cx,
                )
            }));
        }
        let mut l_rows = self.form_head(|inputs, form| {
            let t3 = tr_opt.clone();
            form.child(choice_set(
                "yukon-ledger-lens",
                YukonLedgerLens::ITEMS,
                self.ledger_lens,
                |t, lens, cx| {
                    t.ledger_lens = lens;
                    cx.notify();
                },
                cx,
            ))
            .children(inputs[IN_HYP..=IN_TRIALS].iter().map(Input::new))
            .child(Btn::act(
                "yukon-add-ledger-btn",
                "Record Hypothesis to Local Ledger",
                Btn::Primary,
                cx.listener(move |t, _, w, cx| t.add_ledger_entry(t3.clone(), w, cx)),
            ))
        });
        if ledger.peek().is_none() {
            l_rows.push(Row::kv_sub(
                "Shared Research Ledger (yukon/ledger.json)",
                "No local hypotheses recorded for this track yet.",
                "0 entries",
                cx,
            ));
        } else {
            l_rows.extend(ledger.enumerate().map(|(ix, e)| {
                let eid = e.id;
                let timing = e
                    .median_ms()
                    .map(|m| format!("p50 {m:.2} ms (unverified)"))
                    .or_else(|| e.baseline_ms.map(|b| format!("base {b:.2} ms")))
                    .unwrap_or_else(|| "no trials".into());
                Row::action(
                    Format::end_truncate(&e.hypothesis, 52),
                    format!("{} · {} · {timing} · {}", e.lens, e.status, e.target_file),
                    (
                        format!("yukon-del-ledger-{ix}"),
                        "Remove",
                        Btn::Ghost,
                        false,
                    ),
                    cx.listener(move |t, _, _, cx| t.delete_ledger_entry(eid, cx)),
                    cx,
                )
            }));
        }
        UiSurface::col()
            .child(
                PostureBanner::new(
                    NoticeTone::Neutral,
                    "Supervised Local Prep & Research Ledger (Never Auto-Runs CLI)",
                )
                .body(
                    "Cloak never executes the yukon CLI or coding agents automatically. \
                     All local timings are unverified dev estimates.",
                )
                .render(cx),
            )
            .child(FormPageBuilder::group_section(
                "yukon-local-handoff",
                "Supervised Execution & Isolated Local Chat",
                Some(
                    "Launches a clean Local Chat thread excluding your personal AI Profile & Memory."
                        .into(),
                ),
                handoff,
                None,
                cx,
            ))
            .child(FormPageBuilder::group_section(
                "yukon-checkout-inspector",
                "Local Checkout Inspector & Candidate Freeze",
                Some(
                    "Only regular files are allowed. Cloak rejects symbolic links, hard links, \
                     .env files, and .git metadata."
                        .into(),
                ),
                insp_rows,
                None,
                cx,
            ))
            .child(FormPageBuilder::group_section(
                "yukon-shared-ledger",
                "Local Owner-Only Research Ledger",
                Some("Persisted locally in yukon/ledger.json; readable offline.".into()),
                l_rows,
                None,
                cx,
            ))
            .into_any_element()
    }

    fn render_submissions_tab(
        &self,
        sess: &AppSession,
        selected: Option<&YukonTrack>,
        submissions: &[YukonReceipt],
        cx: &mut Cx,
    ) -> AnyElement {
        let online = WorkPosture::from_session(sess).is_online();
        let ops: &[YukonSubmissionOp] = if self.break_ui_mode(cx) == BreakUiMode::Empty {
            &[]
        } else {
            &self.ops
        };
        let mut matching = ops
            .iter()
            .filter(|op| selected.is_none_or(|t| op.track_id == t.id))
            .take(12)
            .peekable();
        let mut pre_rows = self.form_head(|inputs, form| {
            form.child(UiSurface::quiet(
                "Verify Yukon CLI trace-capture policy & scan submission attribution/note offline",
                cx,
            ))
            .children(
                [IN_TRACE_VER, IN_TRACE_JSON, IN_MODEL, IN_HARNESS, IN_NOTE]
                    .map(|i| Input::new(&inputs[i])),
            )
            .child(Btn::act(
                "yukon-verify-preflight-btn",
                "Run Trace Policy & Privacy Preflight",
                Btn::Primary,
                cx.listener(|t, _, _, cx| t.run_trace_and_note_preflight(cx)),
            ))
        });
        if let Some(v) = &self.trace_verdict {
            let det = pick(
                v.verified_off,
                "Trace capture verified OFF — trace privacy prerequisite satisfied.",
                "Trace capture is ON or unverified — external submission stays blocked.",
            );
            pre_rows.push(Row::kv_sub(
                format!("Trace Policy Verdict (CLI {})", v.cli_version),
                det,
                pick(v.verified_off, "Verified OFF", "Blocked"),
                cx,
            ));
        } else {
            pre_rows.push(Row::kv_sub(
                "Trace Capture Disclosure",
                "Unknown until verified via structured CLI policy JSON above.",
                "Unverified",
                cx,
            ));
        }
        if let Some(pre) = &self.last_preflight {
            let note = pre.scrubbed_notes.as_deref().map_or_else(
                || "No note provided.".into(),
                |n| Format::end_truncate(n, 84),
            );
            pre_rows.push(Row::kv_sub(
                "Privacy Shield Note Preflight",
                note,
                format!(
                    "{} scrubbed · {}",
                    pre.scrubbed_count,
                    Format::plural(pre.findings.len(), "secret", "secrets")
                ),
                cx,
            ));
        }
        let op_rows: Vec<AnyElement> = if matching.peek().is_none() {
            vec![Row::kv_sub(
                "Submission Operations (yukon/ops.json)",
                "No staged candidates or proposals yet. Inspect & stage a clean checkout in Runs.",
                "0 ops",
                cx,
            )]
        } else {
            let receipts = Rc::<[YukonReceipt]>::from(submissions);
            let trace_ok = self.trace_verdict.as_ref().is_some_and(|v| v.verified_off);
            matching
                .enumerate()
                .map(|(ix, op)| {
                    let op_id = op.op_id;
                    let confirmed = self.owner_confirmed_ops.contains(&op_id);
                    let attr = match (&op.model, &op.harness) {
                        (Some(m), Some(h)) => format!("{m} / {h}"),
                        _ => "Attribution pending".into(),
                    };
                    let title = format!(
                        "{} · {} · {}…",
                        op.track_title,
                        yukon_op_phase_label(op.phase),
                        Format::end_truncate(&op.candidate_sha256, 18)
                    );
                    let summary = format!(
                        "{} · {} · {attr}",
                        Format::bytes(op.total_bytes as u64),
                        Format::plural(op.files.len(), "file", "files")
                    );
                    let mut bar = UiSurface::bar().gap_1p5();
                    if op.phase == YukonOpPhase::Staged {
                        let cb = cx.listener(move |t, _, _, cx| {
                            let req = YukonProposeSubmissionInput {
                                op_id,
                                model: t.input_val(IN_MODEL, cx).trim().to_owned(),
                                harness: t.input_val(IN_HARNESS, cx).trim().to_owned(),
                                public_note: t.input_val(IN_NOTE, cx).trim().to_owned(),
                                reused_submission_ids: Vec::new(),
                                coauthors: Vec::new(),
                                disclosures: Vec::new(),
                            };
                            let res =
                                t.service
                                    .yukon_propose_submission(req, &[], Some("Owner".into()));
                            t.show_op_result(res, cx, |_, _| {
                            "Proposal prepared with Privacy Shield check. Tick owner confirmation \
                             below to approve locally."
                                .into()
                        });
                        });
                        bar = bar.child(Btn::act(
                            format!("yukon-propose-op-{ix}"),
                            "Attach Attribution & Propose",
                            Btn::Primary,
                            cb,
                        ));
                    }
                    if op.phase == YukonOpPhase::PendingOwnerApproval {
                        let cb = cx.listener(move |t, _, _, cx| t.approve_pending_op(op_id, cx));
                        bar = bar.child(Btn::of(
                            format!("yukon-approve-op-{ix}"),
                            "Approve Locally (ApprovalBindingV3)",
                            Btn::Primary,
                            !confirmed || !online,
                            cb,
                        ));
                    }
                    if op.phase.is_dispatched_or_later() {
                        let r = receipts.clone();
                        let cb = cx.listener(move |t, _, _, cx| {
                            let res = t.service.yukon_reconcile_submission(op_id, &r, None);
                            t.show_op_result(res, cx, |_, op| {
                                format!(
                                    "Reconciled {} -> {}.",
                                    op.op_id,
                                    yukon_op_phase_label(op.phase)
                                )
                            });
                        });
                        bar = bar.child(Btn::act(
                            format!("yukon-reconcile-op-{ix}"),
                            "Reconcile Against History",
                            Btn::Primary,
                            cb,
                        ));
                    }
                    if op.phase == YukonOpPhase::NeedsAttention {
                        let cb = cx.listener(move |t, _, _, cx| {
                            let note = "Owner verified external submission status manually.";
                            let res = t.service.yukon_resolve_needs_attention(op_id, None, note);
                            t.show_op_result(res, cx, |_, op| {
                                format!(
                                    "Resolved {} -> {}.",
                                    op.op_id,
                                    yukon_op_phase_label(op.phase)
                                )
                            });
                        });
                        bar = bar.child(Btn::act(
                            format!("yukon-resolve-op-{ix}"),
                            "Mark Verified Manually",
                            Btn::Ghost,
                            cb,
                        ));
                    }
                    if !op.phase.is_dispatched_or_later() && op.phase != YukonOpPhase::Withdrawn {
                        let cb = cx.listener(move |t, _, _, cx| {
                            let res = t.service.yukon_withdraw_proposal(op_id);
                            t.show_op_result(res, cx, |this, _| {
                                this.owner_confirmed_ops.remove(&op_id);
                                "Withdrew proposal locally before dispatch.".into()
                            });
                        });
                        bar = bar.child(Btn::act(
                            format!("yukon-withdraw-op-{ix}"),
                            "Withdraw",
                            Btn::Ghost,
                            cb,
                        ));
                    }
                    v_flex()
                        .gap_1p5()
                        .p_2()
                        .child(summary_header(title, summary, cx))
                        .when_some(op.approval_digest.as_deref(), |c, d| {
                            let gate = if op.is_approval_expired(Utc::now()) {
                                "Approval EXPIRED — re-approve required"
                            } else if trace_ok {
                                "Trace policy OFF · CLI submit off by default"
                            } else {
                                "Verify trace policy OFF above before external submit"
                            };
                            let text = format!(
                                "ApprovalBindingV3 {}… · {gate}",
                                Format::end_truncate(d, 18)
                            );
                            c.child(UiSurface::quiet(text, cx))
                        })
                        .when_some(op.status_note.clone(), |c, n| {
                            c.child(UiSurface::quiet(n, cx))
                        })
                        .when(op.phase == YukonOpPhase::PendingOwnerApproval, |c| {
                            let ack_lbl = "Owner confirmation: I reviewed the frozen candidate \
                                       SHA-256, attribution, and public disclosure scope.";
                            c.child(
                                Checkbox::new(SharedString::from(format!("yukon-owner-ack-{ix}")))
                                    .checked(confirmed)
                                    .label(ack_lbl)
                                    .on_click(cx.listener(move |t, ck: &bool, _, cx| {
                                        if *ck {
                                            t.owner_confirmed_ops.insert(op_id);
                                        } else {
                                            t.owner_confirmed_ops.remove(&op_id);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(bar)
                        .into_any_element()
                })
                .collect()
        };
        let r_rows: Vec<AnyElement> = if submissions.is_empty() {
            vec![Row::kv_sub(
                "Public History Receipts",
                "No public receipts loaded for the selected track yet.",
                "0 receipts",
                cx,
            )]
        } else {
            submissions
                .iter()
                .take(15)
                .map(|r| receipt_row(r, true, cx))
                .collect()
        };
        UiSurface::col()
            .child(
                PostureBanner::new(
                    NoticeTone::SecurityOrange,
                    "Public Submission Review & Owner Confirmation Gate",
                )
                .body(
                    "Strictly separate from discovery and local prep. External dispatch requires \
                     Privacy Shield preflight, verified trace-capture OFF, and explicit owner \
                     approval.",
                )
                .render(cx),
            )
            .child(FormPageBuilder::group_section(
                "yukon-trace-preflight",
                "Trace Privacy & Public Note Preflight",
                Some(
                    "Never executes the yukon CLI automatically; validates policy JSON and scrubs \
                     notes offline."
                        .into(),
                ),
                pre_rows,
                None,
                cx,
            ))
            .child(FormPageBuilder::group_section(
                "yukon-submission-ops",
                "Staged Candidates & Owner Approval Queue",
                Some(
                    "At-most-once dispatch locks; never auto-retries ambiguous network attempts."
                        .into(),
                ),
                op_rows,
                None,
                cx,
            ))
            .child(FormPageBuilder::group_section(
                "yukon-public-receipts",
                "Public Track Submission History (Read-Only)",
                Some("Decoded directly via cloak_core::yukon::decode_history_bytes.".into()),
                r_rows,
                None,
                cx,
            ))
            .into_any_element()
    }

    fn render_settings_tab(&self, sess: &AppSession, cx: &mut Cx) -> AnyElement {
        let tor_live = self
            .service
            .discover_managed_tor_endpoint(sess.tor_available);
        let routes = [
            ("yukon-tor-off", "Direct HTTPS", false),
            ("yukon-tor-on", "Via Managed Tor", true),
        ]
        .map(|(id, lbl, via_tor)| {
            Btn::choice(
                id,
                lbl,
                self.via_tor == via_tor,
                cx.listener(move |t, _, _, cx| {
                    if t.via_tor != via_tor {
                        t.via_tor = via_tor;
                        t.fetch.cancel();
                        cx.notify();
                    }
                }),
            )
        });
        let posture_lbl = match sess.security_profile {
            SecurityProfile::LocalOnly => "Local only (network paused)",
            SecurityProfile::AnonCloud => "Anonymous Cloud (public Yukon reads paused)",
            SecurityProfile::PrivateCloud => pick(
                sess.offline_session_enforced,
                "Offline Session active",
                "Cloud allowed",
            ),
        };
        let tor_sub = tor_live.map_or_else(
            || "Managed Tor is not running (never falls back to hardcoded port 9050).".into(),
            |ep| format!("Live managed Tor endpoint detected ({ep})."),
        );
        let store_sub = format!(
            "Catalog: {} · Histories: {} · Ledger: {} · Ops: {}",
            self.cache
                .catalog_fetched_at
                .as_deref()
                .unwrap_or("Not saved"),
            self.cache.histories.len(),
            self.ledger.len(),
            self.ops.len()
        );
        let rows = [
            Row::kv_sub(
                "Global Security Posture",
                posture_lbl,
                format!("Epoch {}", sess.policy_epoch),
                cx,
            ),
            Row::sub(
                "Route Public Yukon Reads via Managed Tor",
                tor_sub,
                h_flex().gap_1().children(routes),
                cx,
            ),
            Row::kv_sub(
                "Offline Storage Summary",
                store_sub,
                self.load_state.label(),
                cx,
            ),
            Row::action(
                "Clear Saved Yukon Offline Cache",
                "Removes cached tracks/histories and non-dispatched local ops. Preserves dispatched recovery locks.",
                (
                    "yukon-clear-cache-btn",
                    pick(
                        self.confirm_clear_armed,
                        "Confirm Clear Cache",
                        "Clear Saved Cache",
                    ),
                    pick(self.confirm_clear_armed, Btn::Danger, Btn::Ghost),
                    sess.locked,
                ),
                cx.listener(|t, _, _, cx| t.clear_saved_data(cx)),
                cx,
            ),
        ];
        UiSurface::col()
            .child(FormPageBuilder::group_section(
                "yukon-settings-transport",
                "Yukon Transport & Privacy Controls",
                Some(
                    "Public catalog/history reads follow Settings security posture and optional \
                     managed Tor."
                        .into(),
                ),
                rows,
                None,
                cx,
            ))
            .into_any_element()
    }
}

impl Render for YukonPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.ensure_mounted(window, cx);
        let sess = self.session.read(cx).clone();
        let _ = self.sync_session_posture(&sess);
        let compact = window.viewport_size().width < px(640.);
        let ds = self.effective_dataset(self.break_ui_mode(cx));
        let state_tone = match &ds.load_state {
            YukonLoadState::OfflineCached => PrivacyBadgeTone::LocalOnly,
            YukonLoadState::Partial => PrivacyBadgeTone::PrivateCloud,
            YukonLoadState::Failed { .. } => PrivacyBadgeTone::Caution,
            YukonLoadState::NotLoaded | YukonLoadState::Empty => PrivacyBadgeTone::Neutral,
        };
        let sync_badge = match (
            &self.live_synced_at,
            WorkPosture::from_session(&sess).is_online(),
        ) {
            (Some(_), true) => "Live synced · Cached offline",
            (None, false) => "Offline mode · Cache readable",
            _ => ds.load_state.label(),
        };
        let sub_body = match self.active_sub_tab {
            YukonSubTab::Challenges => self.render_challenges_tab(&sess, &ds, compact, cx),
            YukonSubTab::Runs => self.render_runs_tab(ds.selected.as_ref(), cx),
            YukonSubTab::Submissions => {
                self.render_submissions_tab(&sess, ds.selected.as_ref(), &ds.submissions, cx)
            }
            YukonSubTab::Settings => self.render_settings_tab(&sess, cx),
        };
        UiSurface::col()
            .id("yukon-workbench-panel")
            .child(UiSurface::section_header(
                "Yukon Research Workbench",
                Some(
                    "Discovery, supervised local prep, and explicit owner-confirmed submission \
                     review."
                        .into(),
                ),
                cx,
            ))
            .child(
                UiSurface::bar()
                    .gap_1p5()
                    .child(StatusPill::privacy(
                        format!("State: {}", ds.load_state.label()),
                        state_tone,
                        cx,
                    ))
                    .child(StatusPill::label(sync_badge, NoticeTone::Neutral, cx))
                    .when_some(ds.selected.as_ref(), |bar, t| {
                        bar.child(StatusPill::label(
                            format!("Track: {}", Format::end_truncate(&t.title, 28)),
                            NoticeTone::InfoBlue,
                            cx,
                        ))
                    }),
            )
            .children(self.notices.banners(cx))
            .child(choice_set(
                "yukon-subtabs",
                YukonSubTab::ITEMS,
                self.active_sub_tab,
                |t, tab, cx| {
                    t.browse.cancel();
                    t.active_sub_tab = tab;
                    t.confirm_clear_armed = false;
                    cx.notify();
                },
                cx,
            ))
            .child(sub_body)
    }
}

const YUKON_PREVIEW_ARM_ID: &str = "7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6";
const YUKON_PREVIEW_EVAL_ID: &str = "11111111-1111-1111-1111-111111111111";
const YUKON_PREVIEW_PAR_ID: &str = "22222222-2222-2222-2222-222222222222";
const YUKON_PREVIEW_PAR_EVAL: &str = "33333333-3333-3333-3333-333333333333";

fn build_break_ui_preview_cache(mode: BreakUiMode) -> YukonOfflineCache {
    let mut cache = YukonOfflineCache::default();
    let uid = |s| Uuid::parse_str(s).expect("preview uuid");
    let (arm_id, par_id) = (uid(YUKON_PREVIEW_ARM_ID), uid(YUKON_PREVIEW_PAR_ID));
    let arm_name = pick(
        mode == BreakUiMode::WorstCase,
        "labinius-fast-arm-preview-with-very-long-unbreakable-benchmark-identifier",
        "labinius-fast-arm",
    );
    let ts = "2026-01-01T00:00:00Z".to_owned();
    let cat = format!(
        concat!(
            r#"{{"benchmarks":[{{"id":"{arm}","name":"{name}","status":"open","hidden":false,"#,
            r#""activeEvaluationId":"{ev}","mode":"scalar","direction":"-","#,
            r#""currentBestScoreExact":"1.82","editablePaths":["solution-arm"]}},"#,
            r#"{{"id":"{par}","name":"kv-cache-pareto-preview","status":"open","hidden":false,"#,
            r#""activeEvaluationId":"{pev}","mode":"pareto","#,
            r#""objectives":[{{"name":"Latency (ms)","direction":"-"}},"#,
            r#"{{"name":"Accuracy (%)","direction":"+"}}],"editablePaths":["solution"]}}]}}"#
        ),
        arm = YUKON_PREVIEW_ARM_ID,
        name = arm_name,
        ev = YUKON_PREVIEW_EVAL_ID,
        par = YUKON_PREVIEW_PAR_ID,
        pev = YUKON_PREVIEW_PAR_EVAL,
    );
    let _ = decode_and_ingest_catalog_bytes(&mut cache, cat.as_bytes(), ts.clone());
    let sub = |id, bid, eid, sid, user, promo: Option<&str>, at, extra: (&str, &str)| {
        let p = promo.map_or(String::new(), |v| format!(r#","promotionStatus":"{v}""#));
        format!(
            concat!(
                r#"{{"id":"{0}","benchmarkId":"{1}","evaluationId":"{2}","#,
                r#""solverAccountId":"{3}","solverUsername":"{4}","status":"accepted","#,
                r#""createdAt":"{5}"{6},"{7}":{8}}}"#
            ),
            id, bid, eid, sid, user, at, p, extra.0, extra.1
        )
    };
    let h_arm = format!(
        r#"{{"submissions":[{},{}]}}"#,
        sub(
            "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1",
            YUKON_PREVIEW_ARM_ID,
            YUKON_PREVIEW_EVAL_ID,
            "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb1",
            "preview-alice",
            None,
            "2026-01-01T00:01:00Z",
            ("officialScoreExact", r#""2.45""#),
        ),
        sub(
            "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa2",
            YUKON_PREVIEW_ARM_ID,
            YUKON_PREVIEW_EVAL_ID,
            "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb2",
            "preview-bob",
            Some("promoted"),
            "2026-01-01T00:02:00Z",
            ("officialScoreExact", r#""1.82""#),
        ),
    );
    let _ = decode_and_ingest_history_bytes(
        &mut cache,
        arm_id,
        &format!("{YUKON_PREVIEW_EVAL_ID}:scalar:-"),
        h_arm.as_bytes(),
        ts.clone(),
    );
    let h_par = format!(
        r#"{{"submissions":[{},{},{}]}}"#,
        sub(
            "cccccccc-cccc-cccc-cccc-ccccccccccc1",
            YUKON_PREVIEW_PAR_ID,
            YUKON_PREVIEW_PAR_EVAL,
            "dddddddd-dddd-dddd-dddd-ddddddddddd1",
            "pareto-fast",
            Some("promoted"),
            "2026-01-01T00:01:00Z",
            ("objectiveScores", "[1.4,92.5]"),
        ),
        sub(
            "cccccccc-cccc-cccc-cccc-ccccccccccc2",
            YUKON_PREVIEW_PAR_ID,
            YUKON_PREVIEW_PAR_EVAL,
            "dddddddd-dddd-dddd-dddd-ddddddddddd2",
            "pareto-accurate",
            None,
            "2026-01-01T00:02:00Z",
            ("objectiveScores", "[2.8,97.1]"),
        ),
        sub(
            "cccccccc-cccc-cccc-cccc-ccccccccccc3",
            YUKON_PREVIEW_PAR_ID,
            YUKON_PREVIEW_PAR_EVAL,
            "dddddddd-dddd-dddd-dddd-ddddddddddd3",
            "pareto-dominated",
            None,
            "2026-01-01T00:03:00Z",
            ("objectiveScores", "[3.5,90.0]"),
        ),
    );
    let _ = decode_and_ingest_history_bytes(
        &mut cache,
        par_id,
        &format!("{YUKON_PREVIEW_PAR_EVAL}:pareto:-+"),
        h_par.as_bytes(),
        ts,
    );
    cache
}

fn receipt_row(receipt: &YukonReceipt, show_promotion: bool, cx: &App) -> AnyElement {
    let score = receipt.score.as_deref().unwrap_or("Unscored");
    let value = match receipt.promotion_status.as_deref() {
        Some(p) if show_promotion && !p.is_empty() => format!("{score} · {p}"),
        _ => score.to_owned(),
    };
    let ts = receipt.created_at.as_deref().unwrap_or("timestamp unknown");
    Row::kv_sub(
        format!("{} · {}", receipt.solver, receipt.decision),
        format!("Receipt {} · {ts}", receipt.id),
        value,
        cx,
    )
}

fn chart_range(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    })
}

fn norm_axis(value: f64, (lo, hi): (f64, f64)) -> f64 {
    let span = hi - lo;
    if !span.is_finite() || span.abs() < 1e-12 {
        return 0.5;
    }
    let n = (value - lo) / span;
    if n.is_finite() {
        n.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

fn point_color(promoted: bool, frontier: bool) -> Rgba {
    match (promoted, frontier) {
        (true, _) => rgb(0x16a34a),
        (_, true) => rgb(0x007aff),
        _ => rgb(0x6b7280),
    }
}

fn summary_header(title: impl Into<SharedString>, summary: String, cx: &App) -> Div {
    UiSurface::bar()
        .justify_between()
        .child(div().text_xs().font_semibold().child(title.into()))
        .child(UiSurface::quiet(summary, cx))
}

fn parse_positive_ms_token(raw: &str) -> Result<f64, String> {
    let t = raw.trim();
    match t.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => Err(t.to_owned()),
    }
}

fn parse_optional_positive_ms(raw: &str) -> Result<Option<f64>, String> {
    let t = raw.trim();
    if t.is_empty() {
        Ok(None)
    } else {
        parse_positive_ms_token(t).map(Some)
    }
}

fn parse_trial_ms_tokens(raw: &str) -> Result<Vec<f64>, String> {
    raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|tok| !tok.is_empty())
        .map(parse_positive_ms_token)
        .collect()
}

fn downsample_frontier_points<'a>(
    points: &[&'a YukonFrontierPoint],
    max_bars: usize,
    selected_receipt_id: Option<Uuid>,
) -> Vec<&'a YukonFrontierPoint> {
    if points.len() <= max_bars || max_bars == 0 {
        return points.to_vec();
    }
    let sel_idx = selected_receipt_id.and_then(|rid| points.iter().position(|p| p.id == rid));
    if max_bars == 1 {
        return sel_idx
            .map(|i| points[i])
            .or_else(|| points.iter().rev().find(|p| p.is_record).copied())
            .or_else(|| points.last().copied())
            .into_iter()
            .collect();
    }
    let last = points.len() - 1;
    let mut keep = BTreeSet::new();
    let add = |keep: &mut BTreeSet<usize>, idx: usize| {
        if keep.len() < max_bars {
            keep.insert(idx);
        }
    };
    for idx in [
        sel_idx,
        Some(last),
        points.iter().rposition(|p| p.is_record),
        Some(0),
    ]
    .into_iter()
    .flatten()
    {
        add(&mut keep, idx);
    }
    for idx in (0..points.len()).rev() {
        if points[idx].promoted || points[idx].is_record {
            add(&mut keep, idx);
        }
    }
    if keep.len() < max_bars {
        let slots = max_bars - keep.len();
        for s in 1..=slots {
            add(&mut keep, (s * last) / (slots + 1));
        }
        for idx in (0..points.len()).rev() {
            add(&mut keep, idx);
        }
    }
    keep.into_iter().map(|i| points[i]).collect()
}

const fn yukon_op_phase_label(phase: YukonOpPhase) -> &'static str {
    match phase {
        YukonOpPhase::Staged => "Staged",
        YukonOpPhase::PendingOwnerApproval => "Pending owner approval",
        YukonOpPhase::Approved => "Approved",
        YukonOpPhase::Dispatched => "Dispatched",
        YukonOpPhase::CheckingSubmission => "Checking submission",
        YukonOpPhase::NeedsAttention => "Needs attention",
        YukonOpPhase::Accepted => "Accepted",
        YukonOpPhase::Rejected => "Rejected",
        YukonOpPhase::Promoted => "Promoted",
        YukonOpPhase::Cancelled => "Cancelled",
        YukonOpPhase::Withdrawn => "Withdrawn",
    }
}

pub(super) fn on_yukon_break_ui_changed(window_id: &str, mode: BreakUiMode, cx: &mut App) {
    if let Some(existing) = WindowPanelRegistry::<YukonPanelView>::get(window_id, cx) {
        existing.update(cx, |v, cx| {
            if mode != BreakUiMode::Normal {
                v.cancel_all();
            }
            cx.notify();
        });
    }
}

impl WorkWorkbenchView {
    pub(super) fn render_yukon_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (wid, svc, sess, ws, work) = (
            self.window_id.clone(),
            self.service.clone(),
            self.session.clone(),
            self.workspace.clone(),
            cx.entity().downgrade(),
        );
        WindowPanelRegistry::get_or_insert(&self.window_id, cx, move |cx| {
            YukonPanelView::new(wid, svc, sess, ws, work, cx)
        })
    }
}
