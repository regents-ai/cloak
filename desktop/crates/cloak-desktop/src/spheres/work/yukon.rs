//! Work -> Yukon Research Workbench panel (`Challenges`, `Runs`, `Submissions`, `Settings`)
//! built on the shared Work App Shell and Wave 1 `cloak-ui-kit` primitives.

use super::pick;
use super::schema::WorkTabId;
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, spawn_path_picker,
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
use cloak_ui_kit::Btn::{self, Danger, Ghost, Primary};
use cloak_ui_kit::NoticeTone::{ErrorRed, InfoBlue, LiveGreen, Neutral, SecurityOrange};
use cloak_ui_kit::{
    ActionBar, BreakUiHarness, BreakUiMode, ConfirmSheet, EmptyState, FormPageBuilder, Format,
    InputCap, MeterCard, MetricItem, PageHeader, PrivacyBadgeTone, Row, SearchInput, SectionTabs,
    StatusPill, UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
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
const SUB_TABS: &[(YukonSubTab, &str)] = &[
    (YukonSubTab::Challenges, "Challenges"),
    (YukonSubTab::Runs, "Runs"),
    (YukonSubTab::Submissions, "Submissions"),
    (YukonSubTab::Settings, "Settings"),
];
const TRACK_FILTERS: &[(u8, &str)] = &[(0, "All"), (1, "Open"), (2, "Crypto")];
const LENSES: &[(u8, &str)] = &[
    (0, "Profiler"),
    (1, "Transfer"),
    (2, "Systems"),
    (3, "Contrarian"),
];
const LENS_WIRE: [&str; 4] = ["profiler", "transfer", "systems", "contrarian"];
const DEF_POL: &str = "{\"traceCapture\": false, \"telemetry\": false}";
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
    (DEF_POL, DEF_POL, 16_384),
];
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

type Cx<'a> = Context<'a, YukonPanelView>;
type YukonDs = (
    Vec<YukonTrack>,
    Option<YukonTrack>,
    Vec<YukonReceipt>,
    Option<YukonLeaderboard>,
    YukonLoadState,
);

#[derive(Default)]
struct YukonUi {
    tab: YukonSubTab,
    filter: u8,
    lens: u8,
    track: Option<Uuid>,
    receipt: Option<Uuid>,
    synced_at: Option<String>,
    via_tor: bool,
    rate_until: Option<DateTime<Utc>>,
    arm: bool,
    insp: Option<YukonCheckoutInspectReply>,
    pre: Option<YukonPreflightReply>,
    verdict: Option<YukonTracePolicyVerdict>,
    acked: BTreeSet<Uuid>,
    clear_armed: bool,
    inputs: Option<Vec<Entity<InputState>>>,
    win_id: Option<WindowId>,
}

pub(crate) struct YukonPanelView {
    window_id: String,
    service: DesktopService,
    session: Entity<AppSession>,
    workspace: WeakEntity<WorkspaceWindow>,
    work_view: WeakEntity<WorkWorkbenchView>,
    cache: YukonOfflineCache,
    ledger: Vec<YukonLedgerEntry>,
    ops: Vec<YukonSubmissionOp>,
    load_state: YukonLoadState,
    fetch: WorkAsyncSlot,
    browse: WorkAsyncSlot,
    notices: WorkNotices,
    posture: WorkPosture,
    is_visible: bool,
    ui: YukonUi,
    _subs: Vec<Subscription>,
}

impl Drop for YukonPanelView {
    fn drop(&mut self) {
        self.cancel_all();
    }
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
        let off = service.yukon_load_offline_state(None);
        let track = off.cache.tracks.first().map(|t| t.id);
        let load_state = classify_yukon_load_state(&off.cache, track, off.error.as_deref(), None);
        let mut _subs = vec![cx.observe(&session, |t, s, cx| {
            if t.sync_posture(&s.read(cx).clone()) {
                cx.notify();
            }
        })];
        let sync_vis = |t: &mut Self, cx: &mut Cx| {
            let vis = work_subview_visible(&t.workspace, &t.work_view, WorkTabId::Yukon, cx);
            if t.is_visible != vis {
                t.is_visible = vis;
                if vis {
                    t.reload_offline();
                } else {
                    t.cancel_all();
                    t.ui.clear_armed = false;
                }
                cx.notify();
            }
        };
        if let Some(ws) = workspace.upgrade() {
            _subs.push(cx.observe(&ws, move |t, _, cx| sync_vis(t, cx)));
        }
        if let Some(wb) = work_view.upgrade() {
            _subs.push(cx.observe(&wb, move |t, _, cx| sync_vis(t, cx)));
        }
        Self {
            window_id,
            service,
            session,
            workspace,
            work_view,
            cache: off.cache,
            ledger: off.ledger,
            ops: off.ops,
            load_state,
            fetch: WorkAsyncSlot::new(1),
            browse: WorkAsyncSlot::new(1),
            notices: WorkNotices {
                error: off.error,
                ..Default::default()
            },
            posture: WorkPosture::from_session(&snap),
            is_visible: true,
            ui: YukonUi {
                track,
                arm: true,
                ..Default::default()
            },
            _subs,
        }
    }

    fn mode(&self, cx: &App) -> BreakUiMode {
        BreakUiHarness::mode_for(&self.window_id, cx)
    }
    fn cancel_all(&mut self) {
        self.fetch.cancel();
        self.browse.cancel();
    }
    fn inp(&self, ix: usize, trim: bool, cx: &App) -> String {
        let s = self
            .ui
            .inputs
            .as_ref()
            .and_then(|v| v.get(ix))
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        if trim { s.trim().to_owned() } else { s }
    }
    fn unlocked(&self, cx: &App) -> bool {
        self.mode(cx) == BreakUiMode::Normal && self.service.snapshot().is_ok_and(|s| !s.locked)
    }
    fn fail(&mut self, msg: impl Into<String>, cx: &mut Cx) {
        self.notices.error = Some(msg.into());
        cx.notify();
    }
    fn reclassify(&mut self) {
        let (e, w) = (
            self.notices.error.as_deref(),
            self.notices.warning.as_deref(),
        );
        self.load_state = classify_yukon_load_state(&self.cache, self.ui.track, e, w);
    }

    fn ensure_mounted(&mut self, w: &mut Window, cx: &mut Cx) {
        let wid = w.window_handle().window_id();
        if self.ui.inputs.is_none() {
            let fields: Vec<_> = INPUT_SPECS
                .iter()
                .map(|&(ph, init, cap)| {
                    cx.new(|cx| {
                        let mut f = InputCap::capped_input(w, cx, ph, cap);
                        if !init.is_empty() {
                            f.set_value(init.to_owned(), w, cx);
                        }
                        f
                    })
                })
                .collect();
            self._subs.push(
                cx.subscribe(&fields[IN_SEARCH], |_, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        cx.notify();
                    }
                }),
            );
            self.ui.inputs = Some(fields);
        }
        if self.ui.win_id != Some(wid) {
            self.ui.win_id = Some(wid);
            let sub = WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                wid,
                cx.weak_entity(),
                cx,
                Self::cancel_all,
            );
            self._subs.push(sub);
        }
    }

    fn sync_posture(&mut self, sess: &AppSession) -> bool {
        let next = WorkPosture::from_session(sess);
        if next == self.posture {
            return false;
        }
        let tor_drop = self.ui.via_tor && !next.tor_available && self.posture.tor_available;
        self.posture = next;
        let had = self.fetch.abort.is_armed();
        self.cancel_all();
        if had && (tor_drop || !next.is_online()) {
            let why = pick(
                tor_drop,
                "Tor read cancelled because managed Tor stopped",
                "read cancelled due to privacy posture change",
            );
            self.notices.notice = Some(format!(
                "Active Yukon {why}. Saved offline cache remains readable."
            ));
        }
        self.ui.clear_armed = false;
        if next.locked {
            self.ui.acked.clear();
            (self.ui.insp, self.ui.pre, self.ui.verdict) = (None, None, None);
        }
        self.reclassify();
        true
    }

    fn reload_offline(&mut self) {
        let st = self.service.yukon_load_offline_state(self.ui.track);
        let ok = st.error.is_none();
        if let Some(e) = st.error {
            self.notices.error = Some(e);
        }
        if ok || !st.cache.tracks.is_empty() {
            self.cache = st.cache;
        }
        if ok || !st.ledger.is_empty() {
            self.ledger = st.ledger;
        }
        if ok || !st.ops.is_empty() {
            self.ops = st.ops;
        }
        self.sync_track();
        self.reclassify();
    }

    fn sync_track(&mut self) {
        if !self
            .cache
            .tracks
            .iter()
            .any(|t| Some(t.id) == self.ui.track)
        {
            self.ui.track = self.cache.tracks.first().map(|t| t.id);
        }
    }

    fn save_cache(&mut self, at: String, loaded: String, notice: String) {
        self.ui.synced_at = Some(at);
        self.notices.clear();
        match self.service.yukon_save_offline_cache(&self.cache) {
            Ok(()) => self.notices.notice = Some(notice),
            Err(e) => {
                self.notices.warning = Some(format!(
                    "Loaded {loaded}, but offline cache save failed: {}",
                    e.message
                ))
            }
        }
    }

    fn fetch_guard(&self, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        let ok = self.is_visible
            && self.mode(cx) == BreakUiMode::Normal
            && WorkPosture::from_session(s).is_online()
            && (!self.ui.via_tor || s.tor_available);
        ok.then(|| {
            GuardToken::from_session(
                s,
                self.fetch.gen_id,
                Some(WorkTabId::Yukon.slug()),
                self.ui.via_tor,
            )
        })
        .flatten()
    }

    fn start_fetch(&mut self, kind: YukonFetchKind, cx: &mut Cx) {
        if let Some(u) = self.ui.rate_until {
            let rem = (u - Utc::now()).num_seconds();
            if rem > 0 {
                self.notices.warning = Some(format!(
                    "Yukon API rate limit active — wait {rem}s before refreshing again."
                ));
                self.reclassify();
                return cx.notify();
            }
            self.ui.rate_until = None;
        }
        let (gid, tor, tor_ok) = (
            self.fetch.cancel(),
            self.ui.via_tor,
            self.session.read(cx).tor_available,
        );
        let svc = self.service.clone();
        let fut = async move {
            let proxy = tor
                .then(|| svc.discover_managed_tor_endpoint(tor_ok))
                .flatten();
            let (mut h, rx) = svc
                .yukon_start_fetch(gid, kind, tor, proxy)
                .map_err(|e| e.message)?;
            let ev = rx
                .recv()
                .await
                .map_err(|_| "Yukon read interrupted.".to_owned())?;
            h.mark_finished();
            Ok::<_, String>(ev)
        };
        let done = |t: &mut Self, res: Result<YukonFetchEvent, String>, cx: &mut Cx| match res {
            Ok(ev) => t.on_fetch_ev(ev, cx),
            Err(m) => {
                t.notices.error = Some(m);
                t.reclassify();
                cx.notify();
            }
        };
        if spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.fetch.abort, None),
            Self::fetch_guard,
            fut,
            done,
        ) {
            (self.notices.error, self.notices.notice) = (None, None);
        }
        cx.notify();
    }

    fn on_fetch_ev(&mut self, ev: YukonFetchEvent, cx: &mut Cx) {
        match ev {
            YukonFetchEvent::Completed { generation, reply } if generation == self.fetch.gen_id => {
                match *reply {
                    YukonReply::Catalog { tracks, fetched_at } => {
                        let n = tracks.len();
                        ingest_catalog_into_cache(&mut self.cache, tracks, fetched_at.clone());
                        self.sync_track();
                        let msg = format!(
                            "Loaded {} from Yukon (saved to offline cache).",
                            Format::plural(n, "track", "tracks")
                        );
                        self.save_cache(fetched_at, format!("{n} track(s)"), msg);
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
                        let msg = format!(
                            "Loaded {} and computed frontier/Pareto leaderboard.",
                            Format::plural(n, "public submission", "public submissions")
                        );
                        self.save_cache(fetched_at, format!("{n} submission(s)"), msg);
                    }
                    YukonReply::Guidance { content } => {
                        self.notices.notice = Some(format!(
                            "Verified pinned Yukon guidance ({}, SHA-256 matched).",
                            Format::plural(content.len(), "byte", "bytes")
                        ));
                    }
                    YukonReply::Cancelled => {
                        self.notices.notice = Some("Yukon read cancelled cleanly.".into());
                    }
                    YukonReply::RateLimited {
                        retry_after_secs: s,
                        message,
                    } => {
                        self.ui.rate_until =
                            Some(Utc::now() + Duration::seconds(s.clamp(1, 3600) as i64));
                        self.notices.warning = Some(format!("{message} (retry after {s}s)."));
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

    fn dataset(&self, mode: BreakUiMode) -> YukonDs {
        let prev;
        let (cache, ls) = match mode {
            BreakUiMode::Normal => (&self.cache, self.load_state.clone()),
            BreakUiMode::Empty => {
                prev = YukonOfflineCache::default();
                (&prev, YukonLoadState::Empty)
            }
            _ => {
                prev = build_preview_cache(mode);
                (&prev, YukonLoadState::OfflineCached)
            }
        };
        let sel = self
            .ui
            .track
            .and_then(|id| cache.tracks.iter().find(|t| t.id == id))
            .or_else(|| cache.tracks.first());
        let (subs, lb) = sel
            .and_then(|t| cache.track_history(t.id))
            .map(|h| (h.submissions.clone(), h.leaderboard.clone()))
            .unwrap_or_default();
        (cache.tracks.clone(), sel.cloned(), subs, lb, ls)
    }

    fn browse_guard(&self, cx: &App) -> Option<GuardToken> {
        let ok = self.is_visible
            && self.ui.tab == YukonSubTab::Runs
            && self.mode(cx) == BreakUiMode::Normal
            && !self
                .workspace
                .upgrade()?
                .read(cx)
                .is_any_break_ui_active(cx);
        ok.then(|| {
            GuardToken::from_session(
                self.session.read(cx),
                self.browse.gen_id,
                Some("yukon-checkout"),
                false,
            )
        })
        .flatten()
    }

    fn browse_checkout(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.browse_guard(cx).is_none() || !self.unlocked(cx) {
            return;
        }
        self.browse.cancel();
        let (track, win) = (self.ui.track, w.window_handle());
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
            move |t, cx| (t.ui.track == track).then(|| t.browse_guard(cx)).flatten(),
            move |t, picked, cx| {
                match picked {
                    Ok(Some(p)) => {
                        if let Some(d) = t.ui.inputs.as_ref().and_then(|v| v.get(IN_DIR)) {
                            let _ = cx.update_window(win, |_, w, cx| {
                                d.update(cx, |s, cx| {
                                    s.set_value(p.to_string_lossy().into_owned(), w, cx)
                                })
                            });
                        }
                    }
                    Ok(None) => return,
                    Err(()) => {
                        t.notices.error =
                            Some("Could not open the folder picker. Try again.".into())
                    }
                }
                cx.notify();
            },
        );
    }

    fn inspect_checkout(&mut self, cx: &mut Cx) {
        let dir = self.inp(IN_DIR, true, cx);
        if dir.is_empty() {
            return self.fail(
                "Enter an absolute local checkout directory path to inspect.",
                cx,
            );
        }
        let editable_paths: Vec<_> = self
            .inp(IN_EDITABLE, false, cx)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let req = YukonCheckoutInspectRequest {
            root_dir: PathBuf::from(dir),
            arm: editable_paths.is_empty().then_some(self.ui.arm),
            editable_paths,
        };
        match self.service.yukon_inspect_checkout(req) {
            Ok(r) => {
                let (files, n) = (
                    Format::plural(r.files.len(), "file", "files"),
                    r.preflight_findings.len(),
                );
                self.ui.insp = Some(r);
                self.notices.succeed(if n == 0 {
                    format!("Checked {files}. No secrets found.")
                } else {
                    format!(
                        "Checked {files}. Remove {} before staging.",
                        Format::plural(n, "possible secret", "possible secrets")
                    )
                });
            }
            Err(e) => {
                self.ui.insp = None;
                self.notices.error = Some(e.message);
            }
        }
        cx.notify();
    }

    fn stage_candidate(&mut self, track: Option<YukonTrack>, cx: &mut Cx) {
        let Some(inspection) = self.ui.insp.clone() else {
            return self.fail("Inspect a local checkout before staging a candidate.", cx);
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
        self.show_op(res, cx, |t, op| {
            t.ui.tab = YukonSubTab::Submissions;
            format!(
                "Staged candidate {} (SHA-256 {}…). Add attribution & confirm in Submissions.",
                op.op_id,
                Format::end_truncate(&op.candidate_sha256, 18)
            )
        });
    }

    fn add_ledger(&mut self, track: Option<YukonTrack>, w: &mut Window, cx: &mut Cx) {
        let hypothesis = self.inp(IN_HYP, true, cx);
        if hypothesis.is_empty() {
            return self.fail(
                "Enter a research hypothesis before recording to the ledger.",
                cx,
            );
        }
        let baseline_ms = match parse_opt_ms(&self.inp(IN_BASE, false, cx)) {
            Ok(v) => v,
            Err(b) => return self.fail(format!(
                "Invalid baseline ms value '{b}'. Enter a positive number in ms (e.g. 2.40) — your inputs were preserved."
            ), cx),
        };
        let trials_ms = match parse_trial_ms(&self.inp(IN_TRIALS, false, cx)) {
            Ok(v) => v,
            Err(b) => return self.fail(format!(
                "Invalid trial ms token '{b}'. Enter positive comma-separated numbers in ms — your inputs were preserved."
            ), cx),
        };
        let n = trials_ms.len();
        let entry = YukonLedgerEntry {
            id: Uuid::new_v4(),
            track_id: track.map_or_else(|| "general".into(), |t| t.id.hyphenated().to_string()),
            created_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            lens: LENS_WIRE[usize::from(self.ui.lens).min(3)].into(),
            hypothesis,
            target_file: self.inp(IN_TARGET, true, cx),
            baseline_ms,
            trials_ms,
            status: pick(n == 0, "planned", "measured").into(),
            notes: String::new(),
            recorded_by: Some("Owner".into()),
        };
        match self.service.yukon_upsert_shared_ledger(entry) {
            Ok(saved) => {
                if let Some(ins) = &self.ui.inputs {
                    for f in &ins[IN_HYP..=IN_TRIALS] {
                        f.update(cx, |s, cx| s.set_value(String::new(), w, cx));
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
                let msg = saved.median_ms().map_or_else(
                    || format!("Recorded hypothesis as planned (0 trials{base}) to local Yukon ledger."),
                    |p| format!(
                        "Recorded hypothesis ({}, local dev p50 {p:.2} ms{base}) to local Yukon ledger.",
                        Format::plural(n, "trial", "trials")
                    ),
                );
                self.notices.succeed(msg);
            }
            Err(e) => self.notices.error = Some(e.message),
        }
        cx.notify();
    }

    fn del_ledger(&mut self, id: Uuid, cx: &mut Cx) {
        if !self.unlocked(cx) {
            return;
        }
        match self.service.yukon_delete_shared_ledger(id) {
            Ok(_) => {
                self.ledger = self
                    .service
                    .yukon_list_shared_ledger(None)
                    .unwrap_or_default();
                self.notices
                    .succeed("Removed entry from local Yukon ledger.");
            }
            Err(e) => self.notices.error = Some(e.message),
        }
        cx.notify();
    }

    fn open_chat(&mut self, track: Option<YukonTrack>, w: &mut Window, cx: &mut Cx) {
        let (tid, title, measure, reqs) = track.map_or_else(
            || {
                (
                    "general".into(),
                    "Yukon Research Track".into(),
                    "Local optimization".into(),
                    "Offline local research session".into(),
                )
            },
            |t| {
                (
                    t.id.hyphenated().to_string(),
                    t.title,
                    t.measure,
                    t.requirements,
                )
            },
        );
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
            ws.update(cx, |ws, cx| ws.select_sphere(CloakSphere::Chat, w, cx));
        }
        cx.notify();
    }

    fn run_preflight(&mut self, cx: &mut Cx) {
        let (ver, js, note) = (
            self.inp(IN_TRACE_VER, false, cx),
            self.inp(IN_TRACE_JSON, false, cx),
            self.inp(IN_NOTE, false, cx),
        );
        let v = match self.service.yukon_verify_trace_policy(&ver, &js) {
            Ok(v) => v,
            Err(e) => {
                self.ui.verdict = None;
                return self.fail(e.message, cx);
            }
        };
        self.ui.verdict = Some(v.clone());
        let req = YukonPreflightRequest {
            files: Vec::new(),
            notes: (!note.trim().is_empty()).then_some(note),
            private_terms: Vec::new(),
        };
        match self.service.yukon_preflight_scan(req) {
            Ok(r) => {
                let s = r.scrubbed_count;
                self.ui.pre = Some(r);
                let msg = if v.verified_off {
                    format!(
                        "Trace policy verified OFF (CLI {}) · Note Privacy Shield scrubbed {s} item(s).",
                        v.cli_version
                    )
                } else {
                    format!(
                        "Trace capture is ENABLED on CLI {} — external submission remains blocked.",
                        v.cli_version
                    )
                };
                self.notices.succeed(msg);
            }
            Err(e) => self.notices.error = Some(e.message),
        }
        cx.notify();
    }

    fn show_op(
        &mut self,
        res: Result<YukonSubmissionOp, YukonError>,
        cx: &mut Cx,
        ok: impl FnOnce(&mut Self, YukonSubmissionOp) -> String,
    ) {
        match res {
            Ok(op) => {
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                let msg = ok(self, op);
                self.notices.succeed(msg);
            }
            Err(e) => self.notices.error = Some(e.message),
        }
        cx.notify();
    }

    fn exec_op(&mut self, op_id: Uuid, kind: u8, receipts: &[YukonReceipt], cx: &mut Cx) {
        match kind {
            0 => {
                let req = YukonProposeSubmissionInput {
                    op_id,
                    model: self.inp(IN_MODEL, true, cx),
                    harness: self.inp(IN_HARNESS, true, cx),
                    public_note: self.inp(IN_NOTE, true, cx),
                    reused_submission_ids: Vec::new(),
                    coauthors: Vec::new(),
                    disclosures: Vec::new(),
                };
                let r = self
                    .service
                    .yukon_propose_submission(req, &[], Some("Owner".into()));
                self.show_op(r, cx, |_, _| {
                    "Proposal prepared with Privacy Shield check. Tick owner confirmation below to approve locally.".into()
                });
            }
            1 => {
                if !self.unlocked(cx) {
                    return;
                }
                if !self.ui.acked.contains(&op_id) {
                    return self.fail("Tick the explicit owner confirmation checkbox before approving this submission.", cx);
                }
                let dev = format!("cloak-desktop-{}", self.window_id);
                let r = self
                    .service
                    .yukon_approve_proposal(op_id, Uuid::new_v4(), &dev, 300);
                self.show_op(r, cx, |t, op| {
                    t.ui.acked.remove(&op_id);
                    let d = op.approval_digest.as_deref()
                        .map_or_else(|| "minted".into(), |d| Format::end_truncate(d, 18));
                    format!("ApprovalBindingV3 minted locally ({d}…). Native CLI dispatch remains off unless verified.")
                });
            }
            2 => {
                let r = self
                    .service
                    .yukon_reconcile_submission(op_id, receipts, None);
                self.show_op(r, cx, |_, o| {
                    format!("Reconciled {} -> {}.", o.op_id, op_phase_lbl(o.phase))
                });
            }
            3 => {
                let r = self.service.yukon_resolve_needs_attention(
                    op_id,
                    None,
                    "Owner verified external submission status manually.",
                );
                self.show_op(r, cx, |_, o| {
                    format!("Resolved {} -> {}.", o.op_id, op_phase_lbl(o.phase))
                });
            }
            _ => {
                let r = self.service.yukon_withdraw_proposal(op_id);
                self.show_op(r, cx, |t, _| {
                    t.ui.acked.remove(&op_id);
                    "Withdrew proposal locally before dispatch.".into()
                });
            }
        }
    }

    fn clear_cache(&mut self, cx: &mut Cx) {
        if !self.unlocked(cx) {
            return;
        }
        if !self.ui.clear_armed {
            self.ui.clear_armed = true;
            self.notices.notice = Some(
                "Click 'Confirm Clear Cache' to erase saved catalog/history cache (dispatched locks are preserved).".into(),
            );
            return cx.notify();
        }
        self.ui.clear_armed = false;
        self.fetch.cancel();
        self.ui.acked.clear();
        (self.ui.insp, self.ui.pre, self.ui.verdict) = (None, None, None);
        match self.service.yukon_clear_offline_data(false) {
            Ok(n) => {
                self.cache = YukonOfflineCache::default();
                (self.ui.track, self.ui.receipt, self.ui.synced_at) = (None, None, None);
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                self.notices.clear();
                self.reclassify();
                self.notices.notice = Some(format!(
                    "Cleared saved Yukon offline cache and {n} non-dispatched local op(s)."
                ));
            }
            Err(e) => self.notices.error = Some(e.message),
        }
        cx.notify();
    }

    fn open_ext(&self, url: &str, w: &mut Window, cx: &mut Cx) {
        if cloak_core::yukon::valid_external_url(url)
            && self.fetch_guard(cx).is_some()
            && crate::spheres::regents::browser_session_allowed(&self.service)
        {
            crate::spheres::shared_integration::open_external_url_confirm_dialog(
                &self.service,
                self.window_id.clone(),
                "yukon-ext",
                url.to_owned(),
                w,
                cx,
            );
        }
    }

    fn chart_pt(id: String, rid: Uuid, cx: &Cx) -> Stateful<Div> {
        v_flex()
            .id(id)
            .cursor_pointer()
            .on_click(cx.listener(move |t, _, _, cx| {
                t.ui.receipt = Some(rid);
                cx.notify();
            }))
    }

    fn form_head(&self, f: impl FnOnce(&[Entity<InputState>], Div) -> Div) -> Vec<AnyElement> {
        self.ui
            .inputs
            .as_ref()
            .map(|ins| vec![f(ins, v_flex().p_3().gap_2()).into_any_element()])
            .unwrap_or_default()
    }

    fn fetch_btn(
        id: &'static str,
        lbl: &'static str,
        st: Btn,
        dis: bool,
        k: YukonFetchKind,
        cx: &mut Cx,
    ) -> AnyElement {
        Btn::view(
            id,
            lbl,
            st,
            dis,
            move |t, cx| t.start_fetch(k.clone(), cx),
            cx,
        )
        .into_any_element()
    }

    fn link_btn(id: &'static str, lbl: &'static str, u: &str, g_none: bool, cx: &Cx) -> AnyElement {
        let (ok, dst) = (cloak_core::yukon::valid_external_url(u), u.to_owned());
        let tip = dst.clone();
        Btn::of(
            id,
            pick(ok, lbl, "Unapproved source"),
            Ghost,
            !ok || g_none,
            cx.listener(move |t, _, w, cx| t.open_ext(&dst, w, cx)),
        )
        .tooltip(tip)
        .into_any_element()
    }

    fn frontier_chart(
        &self,
        tr: &YukonTrack,
        lb: Option<&YukonLeaderboard>,
        p50: Option<f64>,
        compact: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let pts: Vec<_> = lb
            .into_iter()
            .flat_map(|l| &l.frontier)
            .filter(|p| p.score_value.is_finite())
            .collect();
        if pts.is_empty() {
            let t = pick(
                lb.is_some(),
                "Frontier Progression (No Ranked Scalar Scores)",
                "Frontier Progression (Not Loaded)",
            );
            let d = lb.and_then(|l| l.unranked_reason.clone()).unwrap_or_else(|| {
                "No comparable accepted scalar scores loaded yet. Refresh track history to plot frontier progression.".into()
            });
            return EmptyState::new("yukon-frontier-empty", t, d)
                .render(cx)
                .into_any_element();
        }
        let (is_time, higher) = (
            matches!(tr.pilot.as_deref(), Some("arm" | "x86")),
            tr.higher_is_better == Some(true),
        );
        let (unit, (lo, hi)) = (
            pick(is_time, " ms", ""),
            chart_range(pts.iter().map(|p| p.score_value)),
        );
        let shown = downsample_pts(&pts, pick(compact, 8, 14), self.ui.receipt);
        let act = self
            .ui
            .receipt
            .and_then(|r| pts.iter().find(|p| p.id == r).copied())
            .or_else(|| pts.iter().rev().find(|p| p.is_record).copied());
        let sum = act.map_or_else(
            || format!("{} accepted", pts.len()),
            |p| {
                format!(
                    "{} · {}{unit}{}",
                    p.solver,
                    p.score_text,
                    pick(
                        p.promoted,
                        " · Promoted",
                        pick(p.is_record, " · Record", "")
                    )
                )
            },
        );
        let bars = shown.into_iter().enumerate().map(|(ix, pt)| {
            let n = norm_axis(pt.score_value, (lo, hi));
            let h = ((0.20 + 0.80 * if higher { n } else { 1.0 - n }) * 64.0).round() as f32;
            let bar = div()
                .w_full()
                .max_w(px(28.))
                .h(px(h))
                .rounded_sm()
                .bg(pt_color(pt.promoted, pt.is_record))
                .when(self.ui.receipt == Some(pt.id), |d| {
                    d.border_2().border_color(cx.theme().foreground)
                });
            Self::chart_pt(format!("yukon-fbar-{ix}"), pt.id, cx)
                .flex_1()
                .min_w(px(14.))
                .items_center()
                .justify_end()
                .gap_0p5()
                .child(bar)
                .child(UiSurface::quiet(pick(pt.is_record, "★", "·"), cx))
                .into_any_element()
        });
        let foot = format!(
            "Direction: {} · {} accepted · Range {lo:.3}–{hi:.3}{unit}",
            pick(higher, "Higher wins", "Lower wins"),
            pts.len()
        );
        let foot_bar = UiSurface::bar()
            .gap_2()
            .child(UiSurface::quiet(foot, cx))
            .when_some(p50, |b, est| {
                let ex = pick(is_time, "", " · non-time metric, not directly comparable");
                b.child(StatusPill::privacy(
                    format!("Local dev p50 {est:.2} ms (unverified{ex})"),
                    PrivacyBadgeTone::Caution,
                    cx,
                ))
            });
        chart_card(
            "yukon-frontier-chart",
            "Frontier Progression (Official Accepted)",
            sum,
            cx,
        )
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
        .child(foot_bar)
        .into_any_element()
    }

    fn pareto_chart(
        &self,
        tr: &YukonTrack,
        lb: Option<&YukonLeaderboard>,
        cx: &mut Cx,
    ) -> AnyElement {
        let pts: Vec<_> = lb
            .into_iter()
            .flat_map(|l| &l.pareto_points)
            .filter(|p| p.x.is_finite() && p.y.is_finite())
            .collect();
        if pts.is_empty() {
            let is_par = tr.objectives.as_deref().is_some_and(|o| o.len() >= 2)
                || tr.measure.contains("Pareto");
            return if is_par {
                EmptyState::new(
                    "yukon-pareto-empty",
                    "Pareto Trade-Off Frontier",
                    "No comparable accepted multi-objective submissions loaded yet.",
                )
                .render(cx)
                .into_any_element()
            } else {
                div().into_any_element()
            };
        }
        let front = pts.iter().filter(|p| p.on_frontier).count();
        let obj = |i: usize, fb: &str| {
            tr.objectives.as_deref().and_then(|o| o.get(i)).map_or_else(
                || fb.to_owned(),
                |o| format!("{} ({})", o.name, o.direction),
            )
        };
        let (xr, yr) = (
            chart_range(pts.iter().map(|p| p.x)),
            chart_range(pts.iter().map(|p| p.y)),
        );
        let bar = |v, r, t| {
            div().flex_1().child(MeterCard::bar(
                (12.0 + 88.0 * norm_axis(v, r)).round() as u64,
                t,
                cx,
            ))
        };
        let rows = pts.iter().take(8).enumerate().map(|(ix, pt)| {
            let lbl = pick(
                pt.promoted,
                "Promoted",
                pick(pt.on_frontier, "Non-dominated", "Dominated"),
            );
            let bt = pick(
                pt.promoted,
                LiveGreen,
                pick(pt.on_frontier, InfoBlue, Neutral),
            );
            let bdr = pick(
                self.ui.receipt == Some(pt.id),
                cx.theme().foreground,
                cx.theme().border,
            );
            let head = format!(
                "{} · ({:.3}, {:.3})",
                Format::end_truncate(&pt.solver, 28),
                pt.x,
                pt.y
            );
            Self::chart_pt(format!("yukon-pareto-{ix}"), pt.id, cx)
                .w_full()
                .gap_1()
                .p_1p5()
                .rounded_sm()
                .border_1()
                .border_color(bdr)
                .child(
                    UiSurface::bar()
                        .justify_between()
                        .child(div().text_xs().font_medium().child(head))
                        .child(StatusPill::label(
                            lbl,
                            pick(pt.on_frontier, LiveGreen, Neutral),
                            cx,
                        )),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(bar(pt.x, xr, bt))
                        .child(bar(pt.y, yr, SecurityOrange)),
                )
                .into_any_element()
        });
        let sub = format!(
            "{front} non-dominated of {} · {} vs {}",
            pts.len(),
            obj(0, "Objective X"),
            obj(1, "Objective Y")
        );
        chart_card("yukon-pareto-chart", "Pareto Trade-Off Frontier", sub, cx)
            .children(rows)
            .into_any_element()
    }

    fn render_challenges(
        &self,
        sess: &AppSession,
        ds: &YukonDs,
        compact: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let (tracks, sel, subs, lb, ls) = (&ds.0, ds.1.as_ref(), &ds.2, ds.3.as_ref(), &ds.4);
        let (busy, g_none) = (self.fetch.abort.is_armed(), self.fetch_guard(cx).is_none());
        let dis = busy || g_none || self.ui.rate_until.is_some_and(|u| Utc::now() < u);
        let q = self.inp(IN_SEARCH, true, cx).to_ascii_lowercase();
        let filtered: Rc<Vec<YukonTrack>> = Rc::new(
            tracks
                .iter()
                .filter(|t| match self.ui.filter {
                    1 => t.status.eq_ignore_ascii_case("open"),
                    2 => t.crypto,
                    _ => true,
                })
                .filter(|t| {
                    q.is_empty()
                        || t.title.to_ascii_lowercase().contains(&q)
                        || t.name.to_ascii_lowercase().contains(&q)
                        || t.id.hyphenated().to_string().contains(&q)
                })
                .cloned()
                .collect(),
        );
        let (fv, fs) = lb
            .and_then(|l| l.frontier.iter().rfind(|p| p.is_record))
            .map_or_else(
                || {
                    (
                        ls.label().to_owned(),
                        pick(
                            sel.is_some(),
                            "Refresh track history for frontier",
                            "No Yukon catalog loaded yet",
                        )
                        .into(),
                    )
                },
                |p| {
                    (
                        p.score_text.clone(),
                        format!("Official record · {}", p.solver),
                    )
                },
            );
        let (pv, ps) = match lb {
            Some(l) if !l.pareto_points.is_empty() => (
                format!(
                    "{} / {}",
                    l.pareto_points.iter().filter(|p| p.on_frontier).count(),
                    l.pareto_points.len()
                ),
                "Non-dominated Pareto points",
            ),
            Some(_) => ("Scalar track".into(), "Single-objective evaluation"),
            None => (ls.label().to_owned(), "History not loaded"),
        };
        let fstrip = SectionTabs::view_choices(
            "yukon-track-filter",
            TRACK_FILTERS,
            self.ui.filter,
            |t, f, cx| {
                t.ui.filter = f;
                cx.notify();
            },
            cx,
        );
        let mut bar = ActionBar::new("yukon-challenges-bar")
            .leading(fstrip)
            .secondary(Self::link_btn(
                "yukon-open-web",
                "Open Yukon ↗",
                "https://www.yukon.org/",
                g_none,
                cx,
            ))
            .primary(Self::fetch_btn(
                "yukon-refresh-catalog",
                pick(busy, "Loading…", "Refresh Challenges"),
                Primary,
                dis,
                YukonFetchKind::Catalog,
                cx,
            ));
        if let Some(u) = sel.and_then(|t| t.source_url.as_deref()) {
            bar = bar.secondary(Self::link_btn(
                "yukon-open-source",
                "Open Source ↗",
                u,
                g_none,
                cx,
            ));
        }
        if let Some(tr) = sel {
            let hk = YukonFetchKind::History {
                track_id: tr.id,
                eval_key: tr.eval_key.clone(),
            };
            bar = bar.secondary(Self::fetch_btn(
                "yukon-refresh-history",
                "Refresh Track History",
                Ghost,
                dis,
                hk,
                cx,
            ));
        }
        if busy {
            bar = bar.danger(Btn::view(
                "yukon-cancel-fetch",
                "Cancel",
                Danger,
                false,
                |t, cx| {
                    t.fetch.cancel();
                    t.notices.notice = Some("Cancelled Yukon request.".into());
                    t.reclassify();
                    cx.notify();
                },
                cx,
            ));
        }
        let (et, em) = match ls {
            YukonLoadState::NotLoaded => ("Public Yukon Catalog Not Loaded",
                "Click Refresh Challenges (when Cloud is allowed) to discover public Yukon tracks. \
                 No account or wallet is required for discovery.".into()),
            YukonLoadState::Failed { reason } => ("Yukon Catalog Load Failed", reason.clone()),
            YukonLoadState::Empty => ("No Public Tracks Returned", "The Yukon catalog returned 0 active visible tracks.".into()),
            _ => ("No Matching Tracks", "Clear or relax the track search filter above.".into()),
        };
        let (sel_id, data) = (sel.map(|t| t.id), filtered.clone());
        let vlist = VirtualList::uniform_or_empty(
            "yukon-tracks",
            cx.entity(),
            (filtered.len(), 54., 320.),
            None,
            EmptyState::new("yukon-tracks-empty", et, em),
            move |_, ix, _, cx| {
                let tr = &data[ix];
                let (tid, on) = (tr.id, sel_id == Some(tr.id));
                let sub = format!(
                    "{} · {} · {}",
                    tr.status,
                    tr.measure,
                    tr.summary_lines
                        .first()
                        .map_or("Public discovery", String::as_str)
                );
                let spec = (
                    format!("yukon-select-track-{ix}"),
                    pick(on, "Selected", "Select"),
                    pick(on, Primary, Ghost),
                    false,
                );
                Row::view_action(
                    Format::end_truncate(&tr.title, 48),
                    Format::end_truncate(&sub, 88),
                    spec,
                    move |t, cx| {
                        t.browse.cancel();
                        t.ui.track = Some(tid);
                        t.ui.receipt = None;
                        t.reclassify();
                        cx.notify();
                    },
                    cx,
                )
            },
            cx,
        );
        let mut tracks_col = UiSurface::col().id("yukon-track-list");
        if !filtered.is_empty() {
            tracks_col = tracks_col.child(UiSurface::section_header(
                "Public Discovery Tracks (Read-Only)",
                Some("Selecting a track persists across Work tabs and sphere switches.".into()),
                cx,
            ));
        }
        let mut page = FormPageBuilder::new("yukon-challenges-tab")
            .gap(10.)
            .metrics(
                [
                    MetricItem::new("Discovery State", ls.label())
                        .subtitle(Format::plural(tracks.len(), "track", "tracks"))
                        .primary(),
                    MetricItem::new("Frontier", fv).subtitle(fs),
                    MetricItem::new("Pareto", pv).subtitle(ps),
                ],
                cx,
            )
            .action_bar(bar, cx)
            .when(self.ui.via_tor && !sess.tor_available, |b| {
                b.standalone(UiSurface::quiet("Start Tor to refresh Yukon.", cx), cx)
            })
            .when_some(
                self.ui.inputs.as_ref().and_then(|v| v.get(IN_SEARCH)),
                |b, inp| b.standalone(SearchInput::field("yukon-track-search", inp, None, cx), cx),
            )
            .standalone(tracks_col.child(vlist), cx);
        if let Some(tr) = sel {
            let tid_s = tr.id.hyphenated().to_string();
            let p50 = self
                .ledger
                .iter()
                .filter(|e| e.track_id.eq_ignore_ascii_case(&tid_s))
                .filter_map(YukonLedgerEntry::median_ms)
                .min_by(f64::total_cmp);
            let scope = tr
                .editable_paths
                .as_deref()
                .filter(|p| !p.is_empty())
                .map_or_else(|| "Inspect repository rules".into(), |p| p.join(", "));
            page = page
                .section_sub(
                    "yukon-selected-track-detail",
                    format!("Selected Track · {}", tr.title),
                    format!("Track ID: {tid_s}"),
                    cx,
                )
                .kv("Track & Evaluation", &tr.requirements, &tr.measure, cx)
                .kv(
                    "Editable Scope",
                    scope,
                    format!("{} cached receipts", subs.len()),
                    cx,
                )
                .rows(
                    tr.summary_lines
                        .iter()
                        .take(3)
                        .map(|l| Row::kv_sub("Catalog Note", l, "Public", cx)),
                )
                .standalone(self.frontier_chart(tr, lb, p50, compact, cx), cx)
                .standalone(self.pareto_chart(tr, lb, cx), cx);
            if let Some(rc) = self
                .ui
                .receipt
                .and_then(|rid| subs.iter().find(|r| r.id == rid))
            {
                page = page
                    .section_sub(
                        "yukon-selected-receipt-detail",
                        "Selected Chart Point Receipt",
                        "Click any Frontier bar or Pareto row to inspect its public receipt.",
                        cx,
                    )
                    .row(receipt_row(rc, false, cx))
                    .when_some(rc.claimed_score_text.as_ref(), |b, c| {
                        b.kv("Claimed Score", c, "Unverified claim", cx)
                    })
                    .when_some(rc.promotion_status.as_ref(), |b, p| {
                        b.kv("Promotion Status", p, "Official", cx)
                    })
                    .rows(rc.details.iter().take(3).map(|d| {
                        Row::kv_sub("Receipt Detail", &d.text, pick(d.mono, "Ref", "Info"), cx)
                    }));
            }
        }
        page.finish(cx).into_any_element()
    }

    fn render_runs(&self, sel: Option<&YukonTrack>, cx: &mut Cx) -> AnyElement {
        let tk = sel.map(|t| t.id.hyphenated().to_string());
        let ledger: Vec<_> = self
            .ledger
            .iter()
            .filter(|e| {
                tk.as_deref()
                    .is_none_or(|k| e.track_id.eq_ignore_ascii_case(k) || e.track_id == "general")
            })
            .take(12)
            .collect();
        let (t1, t2, t3) = (sel.cloned(), sel.cloned(), sel.cloned());
        let mut insp_rows = self.form_head(|ins, form| {
            let scopes = [
                ("yukon-scope-arm", "Pinned ARM (solution-arm)", true),
                ("yukon-scope-x86", "Pinned x86 (solution)", false),
            ]
            .map(|(id, lbl, arm)| {
                Btn::v_choice(
                    id,
                    lbl,
                    self.ui.arm == arm,
                    move |t, cx| {
                        t.ui.arm = arm;
                        cx.notify();
                    },
                    cx,
                )
            });
            let browse = Btn::of(
                "yukon-checkout-browse-btn",
                "Browse…",
                Ghost,
                self.browse_guard(cx).is_none(),
                cx.listener(|t, _, w, cx| t.browse_checkout(w, cx)),
            );
            let mut acts = ActionBar::new("yukon-checkout-actions")
                .leading(UiSurface::row_wrap().children(scopes))
                .primary(Btn::v_primary(
                    "yukon-inspect-checkout-btn",
                    "Inspect Checkout",
                    false,
                    Self::inspect_checkout,
                    cx,
                ));
            if let Some(i) = &self.ui.insp {
                acts = acts.secondary(Btn::view(
                    "yukon-stage-candidate-btn",
                    "Freeze & Stage Candidate",
                    Ghost,
                    !i.preflight_findings.is_empty(),
                    move |t, cx| t.stage_candidate(t2.clone(), cx),
                    cx,
                ));
            }
            form.child(UiSurface::quiet("Checkout folder", cx))
                .child(UiSurface::input_bar(
                    "yukon-checkout-dir",
                    Some(&ins[IN_DIR]),
                    browse,
                ))
                .child(Input::new(&ins[IN_EDITABLE]))
                .child(acts.render(cx))
        });
        if let Some(i) = &self.ui.insp {
            let f = Format::plural(i.files.len(), "file", "files");
            let m = pick(
                i.manifest_verified,
                "SHA-256 verified",
                "Unpinned editablePaths",
            );
            insp_rows.push(Row::kv_sub(
                format!("Inspected Scope · {}", i.scope_label),
                format!(
                    "{f} · {} · Manifest {m}",
                    Format::bytes(i.total_bytes as u64)
                ),
                pick(
                    i.preflight_findings.is_empty(),
                    "0 secrets",
                    "Secrets blocked",
                ),
                cx,
            ));
            insp_rows.extend(i.preflight_findings.iter().take(6).map(|f| {
                Row::kv_sub(
                    format!("Secret Finding · {}", f.kind),
                    format!("{}:{} (raw value never stored)", f.path, f.line),
                    "Blocked",
                    cx,
                )
            }));
        }
        let mut l_rows = self.form_head(|ins, form| {
            form.child(SectionTabs::view_choices(
                "yukon-ledger-lens",
                LENSES,
                self.ui.lens,
                |t, l, cx| {
                    t.ui.lens = l;
                    cx.notify();
                },
                cx,
            ))
            .children(ins[IN_HYP..=IN_TRIALS].iter().map(Input::new))
            .child(Btn::act(
                "yukon-add-ledger-btn",
                "Record Hypothesis to Local Ledger",
                Primary,
                cx.listener(move |t, _, w, cx| t.add_ledger(t3.clone(), w, cx)),
            ))
        });
        if ledger.is_empty() {
            l_rows.push(Row::kv_sub(
                "Shared Research Ledger (yukon/ledger.json)",
                "No local hypotheses recorded for this track yet.",
                "0 entries",
                cx,
            ));
        } else {
            l_rows.extend(ledger.into_iter().enumerate().map(|(ix, e)| {
                let (eid, timing) = (
                    e.id,
                    e.median_ms()
                        .map(|m| format!("p50 {m:.2} ms (unverified)"))
                        .or_else(|| e.baseline_ms.map(|b| format!("base {b:.2} ms")))
                        .unwrap_or_else(|| "no trials".into()),
                );
                Row::view_action(
                    Format::end_truncate(&e.hypothesis, 52),
                    format!("{} · {} · {timing} · {}", e.lens, e.status, e.target_file),
                    (format!("yukon-del-ledger-{ix}"), "Remove", Ghost, false),
                    move |t, cx| t.del_ledger(eid, cx),
                    cx,
                )
            }));
        }
        let b_ttl = sel.map_or_else(
            || "Research Brief · General Yukon".into(),
            |t| format!("Research Brief · {}", t.title),
        );
        FormPageBuilder::new("yukon-runs-tab").gap(10.)
            .banner(Neutral, "Supervised Local Prep & Research Ledger (Never Auto-Runs CLI)",
                Some("Cloak never executes the yukon CLI or coding agents automatically. \
                      All local timings are unverified dev estimates.".into()), cx)
            .section_sub("yukon-local-handoff", "Supervised Execution & Isolated Local Chat",
                "Launches a clean Local Chat thread excluding your personal AI Profile & Memory.", cx)
            .action(b_ttl, "Switching back from Chat returns to this exact selected track.",
                ("yukon-open-isolated-chat", "Open Isolated Local Chat", Primary, false),
                cx.listener(move |t, _, w, cx| t.open_chat(t1.clone(), w, cx)), cx)
            .section_sub("yukon-checkout-inspector", "Local Checkout Inspector & Candidate Freeze",
                "Only regular files are allowed. Cloak rejects symbolic links, hard links, .env files, and .git metadata.", cx)
            .rows(insp_rows)
            .section_sub("yukon-shared-ledger", "Local Owner-Only Research Ledger",
                "Persisted locally in yukon/ledger.json; readable offline.", cx)
            .rows(l_rows).finish(cx).into_any_element()
    }

    fn render_submissions(
        &self,
        sess: &AppSession,
        sel: Option<&YukonTrack>,
        subs: &[YukonReceipt],
        cx: &mut Cx,
    ) -> AnyElement {
        let online = WorkPosture::from_session(sess).is_online();
        let ops: &[YukonSubmissionOp] = if self.mode(cx) == BreakUiMode::Empty {
            &[]
        } else {
            &self.ops
        };
        let matching: Vec<_> = ops
            .iter()
            .filter(|op| sel.is_none_or(|t| op.track_id == t.id))
            .take(12)
            .collect();
        let mut pre_rows = self.form_head(|ins, form| {
            form.child(UiSurface::quiet(
                "Verify Yukon CLI trace-capture policy & scan submission attribution/note offline",
                cx,
            ))
            .children(
                [IN_TRACE_VER, IN_TRACE_JSON, IN_MODEL, IN_HARNESS, IN_NOTE]
                    .map(|i| Input::new(&ins[i])),
            )
            .child(Btn::v_primary(
                "yukon-verify-preflight-btn",
                "Run Trace Policy & Privacy Preflight",
                false,
                Self::run_preflight,
                cx,
            ))
        });
        pre_rows.push(match &self.ui.verdict {
            Some(v) => Row::kv_sub(
                format!("Trace Policy Verdict (CLI {})", v.cli_version),
                pick(
                    v.verified_off,
                    "Trace capture verified OFF — trace privacy prerequisite satisfied.",
                    "Trace capture is ON or unverified — external submission stays blocked.",
                ),
                pick(v.verified_off, "Verified OFF", "Blocked"),
                cx,
            ),
            None => Row::kv_sub(
                "Trace Capture Disclosure",
                "Unknown until verified via structured CLI policy JSON above.",
                "Unverified",
                cx,
            ),
        });
        if let Some(p) = &self.ui.pre {
            let note = p.scrubbed_notes.as_deref().map_or_else(
                || "No note provided.".into(),
                |n| Format::end_truncate(n, 84),
            );
            pre_rows.push(Row::kv_sub(
                "Privacy Shield Note Preflight",
                note,
                format!(
                    "{} scrubbed · {}",
                    p.scrubbed_count,
                    Format::plural(p.findings.len(), "secret", "secrets")
                ),
                cx,
            ));
        }
        let (rcpts, trace_ok) = (
            Rc::<[YukonReceipt]>::from(subs),
            self.ui.verdict.as_ref().is_some_and(|v| v.verified_off),
        );
        let op_rows: Vec<AnyElement> = if matching.is_empty() {
            vec![Row::kv_sub(
                "Submission Operations (yukon/ops.json)",
                "No staged candidates or proposals yet. Inspect & stage a clean checkout in Runs.",
                "0 ops",
                cx,
            )]
        } else {
            matching
                .into_iter()
                .enumerate()
                .map(|(ix, op)| self.render_op(ix, op, &rcpts, online, trace_ok, cx))
                .collect()
        };
        let rdata = rcpts.clone();
        let rlist = VirtualList::uniform_or_empty(
            "yukon-receipts-vlist",
            cx.entity(),
            (rcpts.len().min(60), 54., 300.),
            None,
            EmptyState::new(
                "yukon-receipts-empty",
                "Public History Receipts",
                "No public receipts loaded for the selected track yet.",
            ),
            move |_, ix, _, cx| receipt_row(&rdata[ix], true, cx),
            cx,
        );
        let rblock = UiSurface::col()
            .id("yukon-public-receipts")
            .child(UiSurface::section_header(
                "Public Track Submission History (Read-Only)",
                Some("Decoded directly via cloak_core::yukon::decode_history_bytes.".into()),
                cx,
            ))
            .child(rlist);
        FormPageBuilder::new("yukon-submissions-tab").gap(10.)
            .banner(SecurityOrange, "Public Submission Review & Owner Confirmation Gate",
                Some("Strictly separate from discovery and local prep. External dispatch requires Privacy Shield \
                      preflight, verified trace-capture OFF, and explicit owner approval.".into()), cx)
            .section_sub("yukon-trace-preflight", "Trace Privacy & Public Note Preflight",
                "Never executes the yukon CLI automatically; validates policy JSON and scrubs notes offline.", cx).rows(pre_rows)
            .section_sub("yukon-submission-ops", "Staged Candidates & Owner Approval Queue",
                "At-most-once dispatch locks; never auto-retries ambiguous network attempts.", cx).rows(op_rows)
            .standalone(rblock, cx).finish(cx).into_any_element()
    }

    fn render_op(
        &self,
        ix: usize,
        op: &YukonSubmissionOp,
        rcpts: &Rc<[YukonReceipt]>,
        online: bool,
        trace_ok: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let (oid, ack) = (op.op_id, self.ui.acked.contains(&op.op_id));
        let attr = match (&op.model, &op.harness) {
            (Some(m), Some(h)) => format!("{m} / {h}"),
            _ => "Attribution pending".into(),
        };
        let ttl = format!(
            "{} · {} · {}…",
            op.track_title,
            op_phase_lbl(op.phase),
            Format::end_truncate(&op.candidate_sha256, 18)
        );
        let sum = format!(
            "{} · {} · {attr}",
            Format::bytes(op.total_bytes as u64),
            Format::plural(op.files.len(), "file", "files")
        );
        let mut bar = ActionBar::new(format!("yukon-op-bar-{ix}"));
        let specs = [
            (
                op.phase == YukonOpPhase::Staged,
                0u8,
                "propose",
                "Attach Attribution & Propose",
                Primary,
                false,
            ),
            (
                op.phase == YukonOpPhase::PendingOwnerApproval,
                1,
                "approve",
                "Approve Locally (ApprovalBindingV3)",
                Primary,
                !ack || !online,
            ),
            (
                op.phase.is_dispatched_or_later(),
                2,
                "reconcile",
                "Reconcile Against History",
                Primary,
                false,
            ),
            (
                op.phase == YukonOpPhase::NeedsAttention,
                3,
                "resolve",
                "Mark Verified Manually",
                Ghost,
                false,
            ),
            (
                !op.phase.is_dispatched_or_later() && op.phase != YukonOpPhase::Withdrawn,
                4,
                "withdraw",
                "Withdraw",
                Ghost,
                false,
            ),
        ];
        for (show, kind, slug, lbl, style, dis) in specs {
            if !show {
                continue;
            }
            let r = rcpts.clone();
            let b = Btn::view(
                format!("yukon-{slug}-op-{ix}"),
                lbl,
                style,
                dis,
                move |t, cx| t.exec_op(oid, kind, &r, cx),
                cx,
            );
            bar = if style == Primary {
                bar.primary(b)
            } else {
                bar.secondary(b)
            };
        }
        let mut box_el = v_flex().gap_1p5().p_2().child(
            PageHeader::new(ttl)
                .compact()
                .right(UiSurface::quiet(sum, cx))
                .render(cx),
        );
        if let Some(d) = op.approval_digest.as_deref() {
            let gate = if op.is_approval_expired(Utc::now()) {
                "Approval EXPIRED — re-approve required"
            } else if trace_ok {
                "Trace policy OFF · CLI submit off by default"
            } else {
                "Verify trace policy OFF above before external submit"
            };
            box_el = box_el.child(UiSurface::quiet(
                format!(
                    "ApprovalBindingV3 {}… · {gate}",
                    Format::end_truncate(d, 18)
                ),
                cx,
            ));
        }
        if let Some(n) = &op.status_note {
            box_el = box_el.child(UiSurface::quiet(n.clone(), cx));
        }
        if op.phase == YukonOpPhase::PendingOwnerApproval {
            let cb = cx.listener(move |t, ck: &bool, _, cx| {
                if *ck {
                    t.ui.acked.insert(oid);
                } else {
                    t.ui.acked.remove(&oid);
                }
                cx.notify();
            });
            box_el = box_el.child(UiSurface::checkbox(
                format!("yukon-owner-ack-{ix}"),
                "Owner confirmation: I reviewed the frozen candidate SHA-256, attribution, and public disclosure scope.",
                ack, false, cb,
            ));
        }
        box_el.child(bar.render(cx)).into_any_element()
    }

    fn render_settings(&self, sess: &AppSession, cx: &mut Cx) -> AnyElement {
        let tor_sub = self
            .service
            .discover_managed_tor_endpoint(sess.tor_available)
            .map_or_else(
                || "Managed Tor is not running (never falls back to hardcoded port 9050).".into(),
                |ep| format!("Live managed Tor endpoint detected ({ep})."),
            );
        let pos = match sess.security_profile {
            SecurityProfile::LocalOnly => "Local only (network paused)",
            SecurityProfile::AnonCloud => "Anonymous Cloud (public Yukon reads paused)",
            SecurityProfile::PrivateCloud => pick(
                sess.offline_session_enforced,
                "Offline Session active",
                "Cloud allowed",
            ),
        };
        let store = format!(
            "Catalog: {} · Histories: {} · Ledger: {} · Ops: {}",
            self.cache
                .catalog_fetched_at
                .as_deref()
                .unwrap_or("Not saved"),
            self.cache.histories.len(),
            self.ledger.len(),
            self.ops.len()
        );
        let clear_desc = "Removes cached tracks/histories and non-dispatched local ops. Preserves dispatched recovery locks.";
        let page = FormPageBuilder::new("yukon-settings-tab")
            .section_sub("yukon-settings-transport", "Yukon Transport & Privacy Controls",
                "Public catalog/history reads follow Settings security posture and optional managed Tor.", cx)
            .kv("Global Security Posture", pos, format!("Epoch {}", sess.policy_epoch), cx)
            .view_choices("Route Public Yukon Reads via Managed Tor", tor_sub,
                ("yukon-tor", &[(false, "Direct HTTPS"), (true, "Via Managed Tor")], self.ui.via_tor),
                |t, v, cx| if t.ui.via_tor != v { t.ui.via_tor = v; t.fetch.cancel(); cx.notify(); }, cx)
            .kv("Offline Storage Summary", store, self.load_state.label(), cx);
        let page = if self.ui.clear_armed {
            page.standalone(
                ConfirmSheet::inline(
                    "yukon-clear-confirm",
                    ErrorRed,
                    "Confirm Clear Saved Yukon Offline Cache",
                    Some(clear_desc.into()),
                    (
                        "yukon-clear-cancel",
                        "Cancel",
                        cx.listener(|t, _, _, cx| {
                            t.ui.clear_armed = false;
                            cx.notify();
                        }),
                    ),
                    (
                        "yukon-clear-cache-btn",
                        "Confirm Clear Cache",
                        Danger,
                        sess.locked,
                        cx.listener(|t, _, _, cx| t.clear_cache(cx)),
                    ),
                    cx,
                ),
                cx,
            )
        } else {
            page.view_action(
                "Clear Saved Yukon Offline Cache",
                clear_desc,
                (
                    "yukon-clear-cache-btn",
                    "Clear Saved Cache",
                    Ghost,
                    sess.locked,
                ),
                Self::clear_cache,
                cx,
            )
        };
        page.finish(cx).into_any_element()
    }
}

impl Render for YukonPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.ensure_mounted(w, cx);
        let sess = self.session.read(cx).clone();
        let _ = self.sync_posture(&sess);
        let (compact, ds) = (
            w.viewport_size().width < px(640.),
            self.dataset(self.mode(cx)),
        );
        let tone = match &ds.4 {
            YukonLoadState::OfflineCached => PrivacyBadgeTone::LocalOnly,
            YukonLoadState::Partial => PrivacyBadgeTone::PrivateCloud,
            YukonLoadState::Failed { .. } => PrivacyBadgeTone::Caution,
            _ => PrivacyBadgeTone::Neutral,
        };
        let sync = match (
            &self.ui.synced_at,
            WorkPosture::from_session(&sess).is_online(),
        ) {
            (Some(_), true) => "Live synced · Cached offline",
            (None, false) => "Offline mode · Cache readable",
            _ => ds.4.label(),
        };
        let body = match self.ui.tab {
            YukonSubTab::Challenges => self.render_challenges(&sess, &ds, compact, cx),
            YukonSubTab::Runs => self.render_runs(ds.1.as_ref(), cx),
            YukonSubTab::Submissions => self.render_submissions(&sess, ds.1.as_ref(), &ds.2, cx),
            YukonSubTab::Settings => self.render_settings(&sess, cx),
        };
        let pills = UiSurface::bar()
            .gap_1p5()
            .child(StatusPill::privacy(
                format!("State: {}", ds.4.label()),
                tone,
                cx,
            ))
            .child(StatusPill::label(sync, Neutral, cx))
            .when_some(ds.1.as_ref(), |b, t| {
                b.child(StatusPill::label(
                    format!("Track: {}", Format::end_truncate(&t.title, 28)),
                    InfoBlue,
                    cx,
                ))
            });
        let tabs = SectionTabs::view_choices(
            "yukon-subtabs",
            SUB_TABS,
            self.ui.tab,
            |t, tab, cx| {
                t.browse.cancel();
                t.ui.tab = tab;
                t.ui.clear_armed = false;
                cx.notify();
            },
            cx,
        );
        UiSurface::col().id("yukon-workbench-panel")
            .child(UiSurface::section_header("Yukon Research Workbench",
                Some("Discovery, supervised local prep, and explicit owner-confirmed submission review.".into()), cx))
            .child(pills).children(self.notices.banners(cx)).child(tabs).child(body)
    }
}

fn chart_card(id: &'static str, title: &'static str, right: String, cx: &App) -> Stateful<Div> {
    UiSurface::card(id, cx).child(
        PageHeader::new(title)
            .compact()
            .right(UiSurface::quiet(right, cx))
            .render(cx),
    )
}

fn build_preview_cache(mode: BreakUiMode) -> YukonOfflineCache {
    const ARM: &str = "7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6";
    const AEV: &str = "11111111-1111-1111-1111-111111111111";
    const PAR: &str = "22222222-2222-2222-2222-222222222222";
    const PEV: &str = "33333333-3333-3333-3333-333333333333";
    const HA: &str = concat!(
        r#"{"submissions":[{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1","#,
        r#""benchmarkId":"7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6","#,
        r#""evaluationId":"11111111-1111-1111-1111-111111111111","#,
        r#""solverAccountId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb1","solverUsername":"preview-alice","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:01:00Z","officialScoreExact":"2.45"},"#,
        r#"{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa2","#,
        r#""benchmarkId":"7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6","#,
        r#""evaluationId":"11111111-1111-1111-1111-111111111111","#,
        r#""solverAccountId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb2","solverUsername":"preview-bob","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:02:00Z","promotionStatus":"promoted","#,
        r#""officialScoreExact":"1.82"}]}"#
    );
    const HP: &str = concat!(
        r#"{"submissions":[{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc1","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd1","solverUsername":"pareto-fast","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:01:00Z","promotionStatus":"promoted","#,
        r#""objectiveScores":[1.4,92.5]},{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc2","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd2","solverUsername":"pareto-accurate","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:02:00Z","objectiveScores":[2.8,97.1]},"#,
        r#"{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc3","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd3","solverUsername":"pareto-dominated","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:03:00Z","objectiveScores":[3.5,90.0]}]}"#
    );
    let (mut c, ts) = (
        YukonOfflineCache::default(),
        "2026-01-01T00:00:00Z".to_owned(),
    );
    let nm = pick(
        mode == BreakUiMode::WorstCase,
        "labinius-fast-arm-preview-with-very-long-unbreakable-benchmark-identifier",
        "labinius-fast-arm",
    );
    let cat = format!(
        concat!(
            r#"{{"benchmarks":[{{"id":"{0}","name":"{1}","status":"open","hidden":false,"activeEvaluationId":"{2}","#,
            r#""mode":"scalar","direction":"-","currentBestScoreExact":"1.82","editablePaths":["solution-arm"]}},"#,
            r#"{{"id":"{3}","name":"kv-cache-pareto-preview","status":"open","hidden":false,"activeEvaluationId":"{4}","#,
            r#""mode":"pareto","objectives":[{{"name":"Latency (ms)","direction":"-"}},"#,
            r#"{{"name":"Accuracy (%)","direction":"+"}}],"editablePaths":["solution"]}}]}}"#
        ),
        ARM, nm, AEV, PAR, PEV
    );
    let _ = decode_and_ingest_catalog_bytes(&mut c, cat.as_bytes(), ts.clone());
    for (tid, ek, raw) in [
        (ARM, format!("{AEV}:scalar:-"), HA),
        (PAR, format!("{PEV}:pareto:-+"), HP),
    ] {
        let _ = decode_and_ingest_history_bytes(
            &mut c,
            Uuid::parse_str(tid).expect("uuid"),
            &ek,
            raw.as_bytes(),
            ts.clone(),
        );
    }
    c
}

fn receipt_row(r: &YukonReceipt, promo: bool, cx: &App) -> AnyElement {
    let sc = r.score.as_deref().unwrap_or("Unscored");
    let val = match r.promotion_status.as_deref() {
        Some(p) if promo && !p.is_empty() => format!("{sc} · {p}"),
        _ => sc.into(),
    };
    Row::kv_sub(
        format!("{} · {}", r.solver, r.decision),
        format!(
            "Receipt {} · {}",
            r.id,
            r.created_at.as_deref().unwrap_or("timestamp unknown")
        ),
        val,
        cx,
    )
}
fn chart_range(vals: impl Iterator<Item = f64>) -> (f64, f64) {
    vals.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
        (a.min(v), b.max(v))
    })
}
fn norm_axis(v: f64, (lo, hi): (f64, f64)) -> f64 {
    let s = hi - lo;
    if !s.is_finite() || s.abs() < 1e-12 {
        0.5
    } else {
        let n = (v - lo) / s;
        if n.is_finite() { n.clamp(0., 1.) } else { 0.5 }
    }
}
fn pt_color(promo: bool, front: bool) -> Rgba {
    match (promo, front) {
        (true, _) => rgb(0x16a34a),
        (_, true) => rgb(0x007aff),
        _ => rgb(0x6b7280),
    }
}
fn parse_pos_ms(s: &str) -> Result<f64, String> {
    let t = s.trim();
    t.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.)
        .ok_or_else(|| t.into())
}
fn parse_opt_ms(s: &str) -> Result<Option<f64>, String> {
    let t = s.trim();
    if t.is_empty() {
        Ok(None)
    } else {
        parse_pos_ms(t).map(Some)
    }
}
fn parse_trial_ms(s: &str) -> Result<Vec<f64>, String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(parse_pos_ms)
        .collect()
}
fn keep_pt(keep: &mut BTreeSet<usize>, max: usize, i: usize) {
    if keep.len() < max {
        keep.insert(i);
    }
}

fn downsample_pts<'a>(
    pts: &[&'a YukonFrontierPoint],
    max: usize,
    sel: Option<Uuid>,
) -> Vec<&'a YukonFrontierPoint> {
    if pts.len() <= max || max == 0 {
        return pts.to_vec();
    }
    let sel_i = sel.and_then(|rid| pts.iter().position(|p| p.id == rid));
    if max == 1 {
        return sel_i
            .map(|i| pts[i])
            .or_else(|| pts.iter().rev().find(|p| p.is_record).copied())
            .or_else(|| pts.last().copied())
            .into_iter()
            .collect();
    }
    let (last, mut keep) = (pts.len() - 1, BTreeSet::new());
    for i in [
        sel_i,
        Some(last),
        pts.iter().rposition(|p| p.is_record),
        Some(0),
    ]
    .into_iter()
    .flatten()
    {
        keep_pt(&mut keep, max, i);
    }
    for i in (0..pts.len())
        .rev()
        .filter(|&i| pts[i].promoted || pts[i].is_record)
    {
        keep_pt(&mut keep, max, i);
    }
    if keep.len() < max {
        let slots = max - keep.len();
        for s in 1..=slots {
            keep_pt(&mut keep, max, (s * last) / (slots + 1));
        }
        for i in (0..pts.len()).rev() {
            keep_pt(&mut keep, max, i);
        }
    }
    keep.into_iter().map(|i| pts[i]).collect()
}

const fn op_phase_lbl(p: YukonOpPhase) -> &'static str {
    match p {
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
    if let Some(v) = WindowPanelRegistry::<YukonPanelView>::get(window_id, cx) {
        v.update(cx, |v, cx| {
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
