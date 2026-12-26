//! Work -> Yukon Research Workbench panel backed by `cloak-pack-work-markets`.

#[cfg(feature = "pack-work-markets")]
use super::pick;
#[cfg(feature = "pack-work-markets")]
use super::schema::WorkTabId;
#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, render_view_blocks_with_slots,
    spawn_path_picker, work_subview_visible,
};
#[cfg(feature = "pack-work-markets")]
use super::state::WorkWorkbenchView;
#[cfg(feature = "pack-work-markets")]
use crate::shared_shell::ShellHandle;
#[cfg(feature = "pack-work-markets")]
use crate::spheres::shared_integration::{ApprovalArea, spawn_owner_presence_op};
#[cfg(feature = "pack-work-markets")]
use crate::state::{AppSession, CloakSphere, GuardToken, spawn_guarded};
#[cfg(feature = "pack-work-markets")]
use chrono::{DateTime, Duration, Utc};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::domains::yukon::{
    YukonCheckoutInspectReply, YukonCheckoutInspectRequest, YukonError, YukonFetchEvent,
    YukonFetchKind, YukonFrontierPoint, YukonLeaderboard, YukonLedgerEntry, YukonLoadState,
    YukonOfflineCache, YukonOpPhase, YukonPreflightReply, YukonPreflightRequest,
    YukonProposeSubmissionInput, YukonReceipt, YukonReply, YukonStageCandidateInput,
    YukonSubmissionOp, YukonTracePolicyVerdict, YukonTrack, classify_yukon_load_state,
    ingest_catalog_into_cache, ingest_history_into_cache,
};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::{DesktopService, PresenceEvidence, ServiceError};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::yukon::{
    YUKON_INPUT_SPECS as INPUT_SPECS, YUKON_LENS_WIRE as LENS_WIRE, build_preview_cache,
    build_yukon_chat_prompt, chart_range, downsample_indices, norm_axis, op_phase_lbl,
    parse_opt_ms, parse_trial_ms, pin_receipt_into_cache, unpin_receipt_from_cache,
};
#[cfg(feature = "pack-work-markets")]
pub(crate) use cloak_pack_work_markets::yukon_view::YukonSubTab;
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::yukon_view::{
    ResearchFocus, SLOT_CHECKOUT_INPUTS, SLOT_FRONTIER_CHART, SLOT_LEDGER_INPUTS, SLOT_NOTICES,
    SLOT_PARETO_CHART, SLOT_PREFLIGHT_INPUTS, SLOT_RECEIPTS_VLIST, SLOT_RESEARCH_SEARCH,
    SLOT_SEARCH, SLOT_TRACKS_VLIST, YukonCmd, YukonViewInput, build_yukon_blocks,
};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::Btn::{Ghost, Primary};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::NoticeTone::{InfoBlue, LiveGreen, Neutral, SecurityOrange};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, Btn, EmptyState, Format, InputCap, MeterCard, PageHeader,
    PrivacyBadgeTone, Row, SearchInput, StatusPill, UiSurface, VirtualList,
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::base::StyledExt as _;
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::input::{Input, InputEvent, InputState};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::prelude::FluentBuilder as _;
#[cfg(feature = "pack-work-markets")]
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use std::collections::BTreeSet;
#[cfg(feature = "pack-work-markets")]
use std::path::PathBuf;
#[cfg(feature = "pack-work-markets")]
use std::rc::Rc;
#[cfg(feature = "pack-work-markets")]
use uuid::Uuid;

#[cfg(feature = "pack-work-markets")]
const IN_SEARCH: usize = 0;
#[cfg(feature = "pack-work-markets")]
const IN_RESEARCH: usize = 12;
#[cfg(feature = "pack-work-markets")]
const IN_DIR: usize = 1;
#[cfg(feature = "pack-work-markets")]
const IN_EDITABLE: usize = 2;
#[cfg(feature = "pack-work-markets")]
const IN_HYP: usize = 3;
#[cfg(feature = "pack-work-markets")]
const IN_TARGET: usize = 4;
#[cfg(feature = "pack-work-markets")]
const IN_BASE: usize = 5;
#[cfg(feature = "pack-work-markets")]
const IN_TRIALS: usize = 6;
#[cfg(feature = "pack-work-markets")]
const IN_MODEL: usize = 7;
#[cfg(feature = "pack-work-markets")]
const IN_HARNESS: usize = 8;
#[cfg(feature = "pack-work-markets")]
const IN_NOTE: usize = 9;
#[cfg(feature = "pack-work-markets")]
const IN_TRACE_VER: usize = 10;
#[cfg(feature = "pack-work-markets")]
const IN_TRACE_JSON: usize = 11;

#[cfg(feature = "pack-work-markets")]
type Cx<'a> = Context<'a, YukonPanelView>;
#[cfg(feature = "pack-work-markets")]
type YukonDs = (
    Vec<YukonTrack>,
    Option<YukonTrack>,
    Vec<YukonReceipt>,
    Option<YukonLeaderboard>,
    YukonLoadState,
);

#[cfg(feature = "pack-work-markets")]
#[derive(Default)]
struct YukonUi {
    research: ResearchFocus,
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

#[cfg(feature = "pack-work-markets")]
pub(crate) struct YukonPanelView {
    window_id: String,
    service: DesktopService,
    session: Entity<AppSession>,
    shell: ShellHandle,
    work_view: WeakEntity<WorkWorkbenchView>,
    cache: YukonOfflineCache,
    ledger: Vec<YukonLedgerEntry>,
    ops: Vec<YukonSubmissionOp>,
    load_state: YukonLoadState,
    fetch: WorkAsyncSlot,
    browse: WorkAsyncSlot,
    approve: WorkAsyncSlot,
    notices: WorkNotices,
    posture: WorkPosture,
    is_visible: bool,
    ui: YukonUi,
    _subs: Vec<Subscription>,
}

#[cfg(feature = "pack-work-markets")]
impl Drop for YukonPanelView {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

#[cfg(feature = "pack-work-markets")]
impl YukonPanelView {
    fn new(
        window_id: String,
        service: DesktopService,
        session: Entity<AppSession>,
        shell: ShellHandle,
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
            let vis = work_subview_visible(&t.shell, &t.work_view, WorkTabId::Yukon, cx);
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
        if let Some(wb) = work_view.upgrade() {
            _subs.push(cx.observe(&wb, move |t, _, cx| sync_vis(t, cx)));
        }
        Self {
            window_id,
            service,
            session,
            shell,
            work_view,
            cache: off.cache,
            ledger: off.ledger,
            ops: off.ops,
            load_state,
            fetch: WorkAsyncSlot::new(1),
            browse: WorkAsyncSlot::new(1),
            approve: WorkAsyncSlot::new(1),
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

    fn exec_cmd(&mut self, cmd: YukonCmd, w: &mut Window, cx: &mut Cx) {
        use YukonCmd::*;
        match cmd {
            SetTab(tab) => {
                self.browse.cancel();
                self.approve.cancel();
                self.ui.tab = tab;
                if tab == YukonSubTab::Runs && self.unlocked(cx) {
                    self.refresh_research();
                }
                self.ui.clear_armed = false;
                cx.notify();
            }
            SetFilter(f) => {
                self.ui.filter = f;
                cx.notify();
            }
            StartFetch(k) => self.start_fetch(k, cx),
            CancelFetch => {
                self.fetch.cancel();
                self.notices.notice = Some("Cancelled Yukon request.".into());
                self.reclassify();
                cx.notify();
            }
            OpenExt(u) => self.open_ext(&u, w, cx),
            OpenChat => {
                let sel = self.dataset(self.mode(cx)).1;
                self.open_chat(sel, w, cx);
            }
            SetArm(arm) => {
                self.ui.arm = arm;
                cx.notify();
            }
            InspectCheckout => self.inspect_checkout(cx),
            StageCandidate => {
                let sel = self.dataset(self.mode(cx)).1;
                self.stage_candidate(sel, cx);
            }
            SetLens(l) => {
                self.ui.lens = l;
                cx.notify();
            }
            RefreshResearch => {
                if self.unlocked(cx) {
                    self.refresh_research();
                }
                cx.notify();
            }
            Watch(name) => {
                let f = &mut self.ui.research;
                if !f.watched.remove(&name) {
                    f.watched.insert(name);
                }
                if f.watched.is_empty() {
                    f.only_watched = false;
                }
                cx.notify();
            }
            WatchedOnly => {
                let f = &mut self.ui.research;
                f.only_watched = !f.only_watched;
                f.page = 0;
                cx.notify();
            }
            TrackOnly => {
                let f = &mut self.ui.research;
                f.track_only = !f.track_only;
                f.page = 0;
                cx.notify();
            }
            ResearchPage(n) => {
                self.ui.research.page = n;
                cx.notify();
            }
            InspectResult(id) => {
                let selected = &mut self.ui.research.selected;
                *selected = (*selected != Some(id)).then_some(id);
                cx.notify();
            }
            AddLedger => {
                let sel = self.dataset(self.mode(cx)).1;
                self.add_ledger(sel, w, cx);
            }
            DelLedger(id) => self.del_ledger(id, cx),
            RunPreflight => self.run_preflight(cx),
            ToggleAck(oid) => {
                if !self.ui.acked.insert(oid) {
                    self.ui.acked.remove(&oid);
                    self.approve.cancel();
                }
                cx.notify();
            }
            ExecOp(oid, kind) => {
                let receipts = self.dataset(self.mode(cx)).2;
                self.exec_op(oid, kind, &receipts, cx);
            }
            SetViaTor(v) => {
                if self.ui.via_tor != v {
                    self.ui.via_tor = v;
                    self.fetch.cancel();
                    cx.notify();
                }
            }
            PinReceipt(track, receipt) => self.toggle_pin(track, receipt.map(|r| *r), cx),
            ClearCache => self.clear_cache(cx),
            CancelClear => {
                self.ui.clear_armed = false;
                cx.notify();
            }
        }
    }

    fn mode(&self, cx: &App) -> BreakUiMode {
        BreakUiHarness::mode_for(&self.window_id, cx)
    }
    fn cancel_all(&mut self) {
        self.fetch.cancel();
        self.browse.cancel();
        self.approve.cancel();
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
            self._subs.push(
                cx.subscribe(&fields[IN_RESEARCH], |this, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.ui.research.page = 0;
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
                prev = build_preview_cache(mode == BreakUiMode::WorstCase);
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
            && !self.shell.is_break_ui_active(cx)?;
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

    fn refresh_research(&mut self) {
        match self.service.yukon_list_shared_ledger(None) {
            Ok(entries) => self.ledger = entries,
            Err(e) => self.notices.error = Some(e.message),
        }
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
        let prompt = build_yukon_chat_prompt(&tid, &title, &measure, &reqs);
        let _ = self
            .service
            .workspace_open_isolated_work_thread("yukon", &tid, &prompt);
        self.notices.notice = Some(format!(
            "Opened isolated Local Chat brief for {title} (returning to Work → Yukon keeps this track selected)."
        ));
        self.shell.select_sphere(CloakSphere::Chat, w, cx);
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
            1 => self.approve_op(op_id, cx),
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
                self.approve.cancel();
                let r = self.service.yukon_withdraw_proposal(op_id);
                self.show_op(r, cx, |t, _| {
                    t.ui.acked.remove(&op_id);
                    "Withdrew proposal locally before dispatch.".into()
                });
            }
        }
    }

    fn approve_op(&mut self, op_id: Uuid, cx: &mut Cx) {
        if self.approve.is_active() || !self.is_visible || self.mode(cx) != BreakUiMode::Normal {
            return;
        }
        let sess = self.session.read(cx).clone();
        if sess.locked {
            return self.fail("Unlock Cloak before approving a Yukon submission.", cx);
        }
        let expected_posture = WorkPosture::from_session(&sess);
        if !expected_posture.is_online() {
            return self.fail(
                "Approving a Yukon submission requires Cloud allowed with Offline Session off.",
                cx,
            );
        }
        if !self.ui.acked.contains(&op_id) {
            return self.fail(
                "Tick the explicit owner confirmation checkbox before approving this submission.",
                cx,
            );
        }
        let fresh_ops = match self.service.yukon_list_ops(None) {
            Ok(ops) => {
                self.ops = ops;
                &self.ops
            }
            Err(e) => return self.fail(e.message, cx),
        };
        let Some(op) = fresh_ops
            .iter()
            .find(|o| o.op_id == op_id && o.phase == YukonOpPhase::PendingOwnerApproval)
            .cloned()
        else {
            self.ui.acked.remove(&op_id);
            return self.fail(
                "Proposal changed or is no longer awaiting approval. Review it again.",
                cx,
            );
        };
        if op.candidate_sha256.trim().is_empty()
            || op.model.as_deref().unwrap_or("").is_empty()
            || op.harness.as_deref().unwrap_or("").is_empty()
        {
            return self.fail(
                "Model attribution and candidate digest are required before approval.",
                cx,
            );
        }
        let expected_sha = op.candidate_sha256.clone();
        let expected_model = op.model.clone();
        let expected_harness = op.harness.clone();
        let expected_note = op.public_note.clone();
        let (sgen, epoch) = (sess.service_generation, sess.policy_epoch);
        let approve_gen = self.approve.cancel();
        self.approve.busy = true;
        self.notices.succeed("Waiting for owner confirmation…");
        cx.notify();
        let prompt = format!(
            "Approve Yukon submission for {} (candidate {}…)",
            op.track_title,
            Format::end_truncate(&expected_sha, 16)
        );
        let sha_check = expected_sha.clone();
        let sha_work = expected_sha;
        spawn_owner_presence_op(
            cx,
            &self.service,
            ApprovalArea::Work,
            prompt,
            (sgen, epoch, false),
            move |t, err, _, cx| {
                if t.approve.gen_id == approve_gen {
                    t.approve.finish();
                    t.fail(err, cx);
                }
            },
            move |t, valid, cx| {
                if t.approve.gen_id != approve_gen {
                    return false;
                }
                let posture_ok =
                    valid.is_some_and(|s| WorkPosture::from_snapshot(s) == expected_posture);
                if !posture_ok
                    || !t.is_visible
                    || t.mode(cx) != BreakUiMode::Normal
                    || !t.ui.acked.contains(&op_id)
                {
                    t.approve.finish();
                    t.fail(
                        "Session, posture, or confirmation changed during approval; nothing was approved.",
                        cx,
                    );
                    return false;
                }
                let latest = match t.service.yukon_list_ops(None) {
                    Ok(ops) => {
                        t.ops = ops;
                        t.ops.iter().find(|o| o.op_id == op_id).cloned()
                    }
                    Err(e) => {
                        t.approve.finish();
                        t.fail(e.message, cx);
                        return false;
                    }
                };
                let unchanged = latest.is_some_and(|cur| {
                    cur.phase == YukonOpPhase::PendingOwnerApproval
                        && cur.candidate_sha256 == sha_check
                        && cur.model == expected_model
                        && cur.harness == expected_harness
                        && cur.public_note == expected_note
                });
                if !unchanged {
                    t.ui.acked.remove(&op_id);
                    t.approve.finish();
                    t.fail(
                        "Proposal changed during confirmation. Review the updated proposal again.",
                        cx,
                    );
                    return false;
                }
                t.notices
                    .succeed("Owner verified — recording Yukon approval…");
                cx.notify();
                true
            },
            move |svc: DesktopService, presence: PresenceEvidence| {
                svc.yukon_approve_proposal(op_id, &sha_work, &presence, sgen, epoch, 300)
                    .map_err(|e| ServiceError::ExecutionBlocked(e.message))
            },
            move |t, res, _, cx| {
                if t.approve.gen_id != approve_gen {
                    return;
                }
                t.approve.finish();
                t.ops = t.service.yukon_list_ops(None).unwrap_or_default();
                match res {
                    Ok(approved) => {
                        t.ui.acked.remove(&op_id);
                        let d = approved
                            .approval_digest
                            .as_deref()
                            .map_or_else(|| "minted".into(), |d| Format::end_truncate(d, 18));
                        t.notices.succeed(format!(
                            "ApprovalBindingV3 minted locally ({d}…) with verified owner presence. \
                             Native CLI dispatch remains off unless verified."
                        ));
                        cx.notify();
                    }
                    Err(e) => t.fail(e.to_string(), cx),
                }
            },
        );
    }

    fn toggle_pin(&mut self, track_id: Uuid, receipt: Option<YukonReceipt>, cx: &mut Cx) {
        if !self.unlocked(cx) {
            return;
        }
        let previous = self.cache.pinned_receipt(track_id).cloned();
        let saving = receipt.is_some();
        if let Some(receipt) = receipt {
            pin_receipt_into_cache(&mut self.cache, track_id, receipt, Utc::now().to_rfc3339());
        } else {
            unpin_receipt_from_cache(&mut self.cache, track_id);
        }
        match self.service.yukon_save_offline_cache(&self.cache) {
            Ok(()) => {
                self.notices.error = None;
                self.notices.notice =
                    Some(pick(saving, "Saved receipt offline.", "Unpinned receipt.").into());
            }
            Err(err) => {
                unpin_receipt_from_cache(&mut self.cache, track_id);
                if let Some(previous) = previous {
                    self.cache
                        .pinned_receipts
                        .insert(track_id.to_string(), previous);
                }
                self.notices.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn clear_cache(&mut self, cx: &mut Cx) {
        if !self.unlocked(cx) {
            return;
        }
        if !self.ui.clear_armed {
            self.ui.clear_armed = true;
            self.notices.notice = Some(
                "Click 'Confirm Clear Cache' to erase the saved catalog, history and pinned receipts (dispatched locks are preserved).".into(),
            );
            return cx.notify();
        }
        self.ui.clear_armed = false;
        self.fetch.cancel();
        self.approve.cancel();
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
            && let Some(request) = self.fetch_guard(cx)
            && self
                .service
                .snapshot()
                .is_ok_and(|s| request.matches_snapshot(&s))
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
                .bg(pt_color(pt.promoted, pt.is_record, cx))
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
                .child(UiSurface::quiet(
                    match (pt.promoted, pt.is_record) {
                        (true, true) => "↑★",
                        (true, false) => "↑",
                        (false, true) => "★",
                        _ => "·",
                    },
                    cx,
                ))
                .into_any_element()
        });
        let foot = format!(
            "Direction: {} · {} accepted · Range {lo:.3}–{hi:.3}{unit} · ↑ Promoted · ★ Record",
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

    fn tracks_slot(&self, ds: &YukonDs, cx: &mut Cx) -> AnyElement {
        let (tracks, sel, ls) = (&ds.0, ds.1.as_ref(), &ds.4);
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
        let mut col = UiSurface::col().id("yukon-track-list");
        if !filtered.is_empty() {
            col = col.child(UiSurface::section_header(
                "Public Discovery Tracks (Read-Only)",
                Some("Selecting a track persists across Work tabs and sphere switches.".into()),
                cx,
            ));
        }
        col.child(vlist).into_any_element()
    }

    fn receipts_slot(&self, subs: &[YukonReceipt], cx: &mut Cx) -> AnyElement {
        let rdata = Rc::<[YukonReceipt]>::from(subs);
        let rlist = VirtualList::uniform_or_empty(
            "yukon-receipts-vlist",
            cx.entity(),
            (rdata.len().min(60), 54., 300.),
            None,
            EmptyState::new(
                "yukon-receipts-empty",
                "Public History Receipts",
                "No public receipts loaded for the selected track yet.",
            ),
            move |_, ix, _, cx| {
                let r = &rdata[ix];
                let sc = r.score.as_deref().unwrap_or("Unscored");
                let val = match r.promotion_status.as_deref() {
                    Some(p) if !p.is_empty() => format!("{sc} · {p}"),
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
            },
            cx,
        );
        UiSurface::col()
            .id("yukon-public-receipts")
            .child(UiSurface::section_header(
                "Public Track Submission History (Read-Only)",
                Some("Decoded directly via cloak_core::yukon::decode_history_bytes.".into()),
                cx,
            ))
            .child(rlist)
            .into_any_element()
    }
}

#[cfg(feature = "pack-work-markets")]
impl Render for YukonPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.ensure_mounted(w, cx);
        let sess = self.session.read(cx).clone();
        let _ = self.sync_posture(&sess);
        let compact = w.viewport_size().width < px(640.);
        let mode = self.mode(cx);
        let ds = self.dataset(mode);
        let tor_ep = self
            .service
            .discover_managed_tor_endpoint(sess.tor_available);
        let ops: &[YukonSubmissionOp] = if mode == BreakUiMode::Empty {
            &[]
        } else {
            &self.ops
        };
        let sel_rc = self
            .ui
            .receipt
            .and_then(|rid| ds.2.iter().find(|r| r.id == rid));
        let query = self.inp(IN_RESEARCH, true, cx);
        let inp = YukonViewInput {
            focus: &self.ui.research,
            search: &query,
            tab: self.ui.tab,
            filter: self.ui.filter,
            lens: self.ui.lens,
            arm: self.ui.arm,
            via_tor: self.ui.via_tor,
            tor_available: sess.tor_available,
            tor_endpoint: tor_ep.as_deref(),
            online: WorkPosture::from_session(&sess).is_online(),
            locked: sess.locked,
            security_profile: sess.security_profile,
            offline_enforced: sess.offline_session_enforced,
            policy_epoch: sess.policy_epoch,
            synced_at: self.ui.synced_at.as_deref(),
            load_state: &ds.4,
            busy: self.fetch.abort.is_armed(),
            guard_none: self.fetch_guard(cx).is_none(),
            rate_limited: self.ui.rate_until.is_some_and(|u| Utc::now() < u),
            tracks: &ds.0,
            selected: ds.1.as_ref(),
            receipts: &ds.2,
            selected_receipt: sel_rc,
            leaderboard: ds.3.as_ref(),
            cache: &self.cache,
            ledger: &self.ledger,
            ops,
            insp: self.ui.insp.as_ref(),
            pre: self.ui.pre.as_ref(),
            verdict: self.ui.verdict.as_ref(),
            acked: &self.ui.acked,
            clear_armed: self.ui.clear_armed,
            has_inputs: self.ui.inputs.is_some(),
        };
        let blocks = build_yukon_blocks(&inp);
        let p50 = ds.1.as_ref().and_then(|tr| {
            let tid_s = tr.id.hyphenated().to_string();
            self.ledger
                .iter()
                .filter(|e| e.track_id.eq_ignore_ascii_case(&tid_s))
                .filter_map(YukonLedgerEntry::median_ms)
                .min_by(f64::total_cmp)
        });
        let mut notices_el = {
            let bs = self.notices.banners(cx);
            (!bs.is_empty()).then(|| UiSurface::col().children(bs).into_any_element())
        };
        let mut research_search = self.ui.inputs.as_ref().map(|ins| {
            SearchInput::field("research-search", &ins[IN_RESEARCH], None, cx).into_any_element()
        });
        let mut search_el = self
            .ui
            .inputs
            .as_ref()
            .and_then(|v| v.get(IN_SEARCH))
            .map(|inp| {
                SearchInput::labeled("yukon-track-search", inp, "Search Yukon tracks", None, cx)
                    .into_any_element()
            });
        let mut tracks_el =
            (self.ui.tab == YukonSubTab::Challenges).then(|| self.tracks_slot(&ds, cx));
        let mut frontier_el =
            ds.1.as_ref()
                .filter(|_| self.ui.tab == YukonSubTab::Challenges)
                .map(|tr| self.frontier_chart(tr, ds.3.as_ref(), p50, compact, cx));
        let mut pareto_el =
            ds.1.as_ref()
                .filter(|_| self.ui.tab == YukonSubTab::Challenges)
                .map(|tr| self.pareto_chart(tr, ds.3.as_ref(), cx));
        let mut checkout_el = self.ui.inputs.as_ref().map(|ins| {
            let browse = Btn::of(
                "yukon-checkout-browse-btn",
                "Browse…",
                Ghost,
                self.browse_guard(cx).is_none(),
                cx.listener(|t, _, w, cx| t.browse_checkout(w, cx)),
            );
            v_flex()
                .p_3()
                .gap_2()
                .child(UiSurface::quiet("Checkout folder", cx))
                .child(UiSurface::input_bar(
                    "yukon-checkout-dir",
                    Some(&ins[IN_DIR]),
                    browse,
                ))
                .child(Input::new(&ins[IN_EDITABLE]))
                .into_any_element()
        });
        let mut ledger_el = self.ui.inputs.as_ref().map(|ins| {
            v_flex()
                .p_3()
                .gap_2()
                .children(ins[IN_HYP..=IN_TRIALS].iter().map(Input::new))
                .into_any_element()
        });
        let mut preflight_el = self.ui.inputs.as_ref().map(|ins| {
            v_flex()
                .p_3()
                .gap_2()
                .children(
                    [IN_TRACE_VER, IN_TRACE_JSON, IN_MODEL, IN_HARNESS, IN_NOTE]
                        .map(|i| Input::new(&ins[i])),
                )
                .into_any_element()
        });
        let mut receipts_el =
            (self.ui.tab == YukonSubTab::Submissions).then(|| self.receipts_slot(&ds.2, cx));
        render_view_blocks_with_slots(
            blocks,
            Self::exec_cmd,
            move |slot, _| match slot {
                SLOT_NOTICES => notices_el.take(),
                SLOT_RESEARCH_SEARCH => research_search.take(),
                SLOT_SEARCH => search_el.take(),
                SLOT_TRACKS_VLIST => tracks_el.take(),
                SLOT_FRONTIER_CHART => frontier_el.take(),
                SLOT_PARETO_CHART => pareto_el.take(),
                SLOT_CHECKOUT_INPUTS => checkout_el.take(),
                SLOT_LEDGER_INPUTS => ledger_el.take(),
                SLOT_PREFLIGHT_INPUTS => preflight_el.take(),
                SLOT_RECEIPTS_VLIST => receipts_el.take(),
                _ => None,
            },
            cx,
        )
        .id("yukon-workbench-panel")
    }
}

#[cfg(feature = "pack-work-markets")]
fn chart_card(id: &'static str, title: &'static str, right: String, cx: &App) -> Stateful<Div> {
    UiSurface::card(id, cx).child(
        PageHeader::new(title)
            .compact()
            .right(UiSurface::quiet(right, cx))
            .render(cx),
    )
}

#[cfg(feature = "pack-work-markets")]
fn pt_color(promo: bool, front: bool, cx: &App) -> Hsla {
    match (promo, front) {
        (true, _) => cx.theme().success,
        (_, true) => cx.theme().link,
        _ => cx.theme().muted_foreground,
    }
}

#[cfg(feature = "pack-work-markets")]
fn downsample_pts<'a>(
    pts: &[&'a YukonFrontierPoint],
    max: usize,
    sel: Option<Uuid>,
) -> Vec<&'a YukonFrontierPoint> {
    let meta: Vec<_> = pts
        .iter()
        .map(|p| (p.id, p.promoted, p.is_record))
        .collect();
    downsample_indices(&meta, max, sel)
        .into_iter()
        .map(|i| pts[i])
        .collect()
}

#[cfg(feature = "pack-work-markets")]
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

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    pub(super) fn render_yukon_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (wid, svc, sess, shell, work) = (
            self.window_id.clone(),
            self.service.clone(),
            self.session.clone(),
            self.shell.clone(),
            cx.entity().downgrade(),
        );
        WindowPanelRegistry::get_or_insert(&self.window_id, cx, move |cx| {
            YukonPanelView::new(wid, svc, sess, shell, work, cx)
        })
    }
}

#[cfg(not(feature = "pack-work-markets"))]
pub(super) fn on_yukon_break_ui_changed(
    _window_id: &str,
    _mode: cloak_ui_kit::BreakUiMode,
    _cx: &mut gpui_kit::App,
) {
}

#[cfg(not(feature = "pack-work-markets"))]
impl super::state::WorkWorkbenchView {
    pub(super) fn render_yukon_panel(
        &self,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use cloak_ui_kit::{EmptyState, UiSurface};
        use gpui_kit::*;
        UiSurface::col().child(
            UiSurface::card("yukon-pack-disabled", cx).child(
                EmptyState::new(
                    "yukon-pack-disabled-empty",
                    "Work Markets Pack Not Installed",
                    "Enable the `pack-work-markets` feature to use Yukon Research Workbench.",
                )
                .render(cx),
            ),
        )
    }
}
