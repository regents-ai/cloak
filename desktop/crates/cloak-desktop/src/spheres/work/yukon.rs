//! Work -> Yukon Research Workbench panel (`Challenges`, `Runs`, `Submissions`, `Settings`).
//!
//! Strictly separates:
//! 1. **Discovery** (`Challenges`): read-only public catalog, history receipts, real GPUI
//!    Frontier progression & Pareto trade-off charts from `rank_leaderboard`, and offline cache.
//! 2. **Supervised Local Execution & Prep** (`Runs`): owner-only local research ledger, isolated
//!    Local Chat brief handoff, and hardened `O_NOFOLLOW` checkout inspection + candidate freeze.
//! 3. **Submission Review** (`Submissions`): trace-capture privacy preflight, Privacy Shield scan,
//!    explicit owner confirmation + `ApprovalBindingV3` local approval, and at-most-once reconcile.
//!
//! Per-window state lives in a GPUI `Global` (`YukonUiGlobal`) with `cx.on_window_closed` eviction
//! so selected track & sub-tab persist across Work tab and sphere switches without touching
//! `work/state.rs`.

use super::schema::WorkTabId;
use super::state::WorkWorkbenchView;
use crate::state::{AbortSlot, AppSession, CloakSphere, GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Duration, Utc};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::yukon::{
    YukonCheckoutInspectReply, YukonCheckoutInspectRequest, YukonError, YukonFetchEvent,
    YukonFetchKind, YukonFrontierPoint, YukonLeaderboard, YukonLedgerEntry, YukonLoadState,
    YukonOfflineCache, YukonOpPhase, YukonPreflightFile, YukonPreflightReply,
    YukonPreflightRequest, YukonProposeSubmissionInput, YukonReceipt, YukonReply,
    YukonStageCandidateInput, YukonSubmissionOp, YukonTracePolicyVerdict, YukonTrack,
    classify_yukon_load_state, decode_and_ingest_catalog_bytes, decode_and_ingest_history_bytes,
    ingest_catalog_into_cache, ingest_history_into_cache,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, PrivacyBadgeTone, act_btn, action_group, action_row, banner, btn,
    capped_input, card_box, choice_btn, choice_strip, col, empty_state_card, end_truncate,
    format_bytes, human_plural, kv_sub, metrics_rows, notice_banner, pick, privacy_pill,
    quiet_value, row_sub, section_sub, status_pill, wrap_bar,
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
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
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

#[derive(Default)]
struct YukonUiGlobal {
    windows: BTreeMap<String, Entity<YukonPanelView>>,
}

impl Global for YukonUiGlobal {}

struct YukonPanelInputs {
    track_search: Entity<InputState>,
    checkout_dir: Entity<InputState>,
    editable_paths: Entity<InputState>,
    ledger_hypothesis: Entity<InputState>,
    ledger_target: Entity<InputState>,
    ledger_baseline: Entity<InputState>,
    ledger_trials: Entity<InputState>,
    proposal_model: Entity<InputState>,
    proposal_harness: Entity<InputState>,
    proposal_note: Entity<InputState>,
    trace_version: Entity<InputState>,
    trace_json: Entity<InputState>,
}

impl YukonPanelInputs {
    fn ledger_fields(&self) -> [&Entity<InputState>; 4] {
        [
            &self.ledger_hypothesis,
            &self.ledger_target,
            &self.ledger_baseline,
            &self.ledger_trials,
        ]
    }
}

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
    fetch_gen: u64,
    browse_gen: u64,
    active_fetch: AbortSlot,
    browse_slot: AbortSlot,
    notice: Option<String>,
    error: Option<String>,
    partial_warning: Option<String>,
    ledger_lens: YukonLedgerLens,
    checkout_arm: bool,
    last_inspection: Option<YukonCheckoutInspectReply>,
    last_preflight: Option<YukonPreflightReply>,
    trace_verdict: Option<YukonTracePolicyVerdict>,
    owner_confirmed_ops: BTreeSet<Uuid>,
    confirm_clear_armed: bool,
    last_policy_epoch: u64,
    last_service_generation: u64,
    last_profile: SecurityProfile,
    last_offline: bool,
    last_locked: bool,
    last_tor_available: bool,
    is_visible: bool,
    inputs: Option<YukonPanelInputs>,
    bound_window_id: Option<WindowId>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for YukonPanelView {
    fn drop(&mut self) {
        self.cancel_active_fetch();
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
        cx: &mut Context<Self>,
    ) -> Self {
        let snap = session.read(cx).clone();
        // Strictly side-effect-free disk read on mount (creates 0 files/dirs on blank profiles).
        let offline_state = service.yukon_load_offline_state(None);
        let default_track = offline_state.cache.tracks.first().map(|t| t.id);
        let load_state = classify_yukon_load_state(
            &offline_state.cache,
            default_track,
            offline_state.error.as_deref(),
            None,
        );

        let sess_sub = cx.observe(&session, |this, s, cx| {
            let next = s.read(cx).clone();
            if this.sync_session_posture(&next) {
                cx.notify();
            }
        });
        let mut subs = vec![sess_sub];
        if let Some(ws) = workspace.upgrade() {
            let ws_sub = cx.observe(&ws, |this, _, cx| {
                let now_vis = this.compute_visibility(cx);
                this.on_visibility_changed(now_vis, cx);
            });
            subs.push(ws_sub);
        }
        if let Some(wb) = work_view.upgrade() {
            let wb_sub = cx.observe(&wb, |this, _, cx| {
                let now_vis = this.compute_visibility(cx);
                this.on_visibility_changed(now_vis, cx);
            });
            subs.push(wb_sub);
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
            cache: offline_state.cache,
            ledger: offline_state.ledger,
            ops: offline_state.ops,
            load_state,
            live_synced_at: None,
            via_tor: false,
            rate_limited_until: None,
            fetch_gen: 1,
            browse_gen: 1,
            active_fetch: AbortSlot::default(),
            browse_slot: AbortSlot::default(),
            notice: None,
            error: offline_state.error,
            partial_warning: None,
            ledger_lens: YukonLedgerLens::Profiler,
            checkout_arm: true,
            last_inspection: None,
            last_preflight: None,
            trace_verdict: None,
            owner_confirmed_ops: BTreeSet::new(),
            confirm_clear_armed: false,
            last_policy_epoch: snap.policy_epoch,
            last_service_generation: snap.service_generation,
            last_profile: snap.security_profile,
            last_offline: snap.offline_session_enforced,
            last_locked: snap.locked,
            last_tor_available: snap.tor_available,
            is_visible: true,
            inputs: None,
            bound_window_id: None,
            _subscriptions: subs,
        }
    }

    fn compute_visibility(&self, cx: &App) -> bool {
        let sphere_vis = self.workspace.upgrade().is_none_or(|ws| {
            let wref = ws.read(cx);
            wref.active_sphere == CloakSphere::Work && !wref.help_open
        });
        let tab_vis = self.work_view.upgrade().is_none_or(|wb| {
            let wref = wb.read(cx);
            wref.active_tab == WorkTabId::Yukon && wref.is_visible
        });
        sphere_vis && tab_vis
    }

    fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        cloak_ui_kit::break_ui_mode_for(&self.window_id, cx)
    }

    fn on_break_ui_mode_changed(&mut self, mode: BreakUiMode, cx: &mut Context<Self>) {
        if mode != BreakUiMode::Normal {
            self.cancel_active_fetch();
            self.cancel_browse();
        }
        cx.notify();
    }

    fn ensure_mounted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live_win_id = window.window_handle().window_id();
        if self.inputs.is_none() {
            const DEFAULT_POLICY: &str = "{\"traceCapture\": false, \"telemetry\": false}";
            let mut input = |placeholder: &'static str, initial: &'static str, cap| {
                cx.new(|cx| {
                    let mut field = capped_input(window, cx, placeholder, cap);
                    if !initial.is_empty() {
                        field.set_value(initial.to_owned(), window, cx);
                    }
                    field
                })
            };
            let inputs = YukonPanelInputs {
                track_search: input("Filter Yukon tracks by title, ID, or rule...", "", 256),
                checkout_dir: input("Choose a local Yukon checkout directory…", "", 4_096),
                editable_paths: input(
                    "Optional comma-separated editablePaths (blank = labinius.fast pinned scope)",
                    "",
                    2_048,
                ),
                ledger_hypothesis: input(
                    "Hypothesis (e.g. Unroll inner GF(2^128) loop with NEON pmull)",
                    "",
                    1_024,
                ),
                ledger_target: input("Target file (e.g. solution-arm/src/lib.rs)", "", 512),
                ledger_baseline: input("Baseline ms (unverified local estimate)", "", 64),
                ledger_trials: input(
                    "Optional comma-separated local trial ms (e.g. 1.91, 1.88, 1.85)",
                    "",
                    512,
                ),
                proposal_model: input("Model attribution (e.g. claude-opus-4-6)", "", 128),
                proposal_harness: input("Harness attribution (e.g. cloak-agent-v1)", "", 128),
                proposal_note: input(
                    "Public submission note (scanned by Privacy Shield before staging)",
                    "",
                    4_096,
                ),
                trace_version: input("Yukon CLI version (e.g. yukon 0.4.2)", "yukon 0.4.2", 128),
                trace_json: input(DEFAULT_POLICY, DEFAULT_POLICY, 16_384),
            };
            let search_sub = cx.subscribe(&inputs.track_search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
            self._subscriptions.push(search_sub);
            self.inputs = Some(inputs);
        }
        if self.bound_window_id != Some(live_win_id) {
            self.bound_window_id = Some(live_win_id);
            let win_key = self.window_id.clone();
            let close_sub = cx.on_window_closed(move |cx, closed_id| {
                if closed_id == live_win_id && cx.has_global::<YukonUiGlobal>() {
                    let should_evict = cx
                        .global::<YukonUiGlobal>()
                        .windows
                        .get(&win_key)
                        .is_some_and(|e| e.read(cx).bound_window_id == Some(closed_id));
                    if should_evict
                        && let Some(ent) = cx.global_mut::<YukonUiGlobal>().windows.remove(&win_key)
                    {
                        ent.update(cx, |v, _| {
                            v.cancel_active_fetch();
                            v.cancel_browse();
                        });
                    }
                }
            });
            self._subscriptions.push(close_sub);
        }
    }

    fn cancel_active_fetch(&mut self) {
        self.fetch_gen = self.fetch_gen.saturating_add(1);
        self.active_fetch.abort_now();
    }

    fn cancel_browse(&mut self) {
        self.browse_gen = self.browse_gen.saturating_add(1);
        self.browse_slot.abort_now();
    }

    fn reclassify(&mut self) {
        self.load_state = classify_yukon_load_state(
            &self.cache,
            self.selected_track_id,
            self.error.as_deref(),
            self.partial_warning.as_deref(),
        );
    }

    fn on_visibility_changed(&mut self, now_visible: bool, cx: &mut Context<Self>) {
        if self.is_visible == now_visible {
            return;
        }
        self.is_visible = now_visible;
        if !now_visible {
            // Unconditionally cancel background fetches on leave; preserve selected track & tab!
            self.cancel_active_fetch();
            self.cancel_browse();
            self.confirm_clear_armed = false;
        } else {
            self.reload_offline_readonly();
        }
        cx.notify();
    }

    fn sync_session_posture(&mut self, sess: &AppSession) -> bool {
        let tightened = sess.locked
            || sess.offline_session_enforced
            || sess.security_profile != SecurityProfile::PrivateCloud;
        let tor_dropped = self.via_tor && !sess.tor_available && self.last_tor_available;
        let drifted = sess.policy_epoch != self.last_policy_epoch
            || sess.service_generation != self.last_service_generation
            || sess.security_profile != self.last_profile
            || sess.offline_session_enforced != self.last_offline
            || sess.locked != self.last_locked
            || sess.tor_available != self.last_tor_available;
        if !drifted {
            return false;
        }
        self.last_policy_epoch = sess.policy_epoch;
        self.last_service_generation = sess.service_generation;
        self.last_profile = sess.security_profile;
        self.last_offline = sess.offline_session_enforced;
        self.last_locked = sess.locked;
        self.last_tor_available = sess.tor_available;
        let had_active = self.active_fetch.is_armed();
        self.cancel_active_fetch();
        self.cancel_browse();
        if had_active && tor_dropped {
            self.notice = Some(
                concat!(
                    "Active Yukon Tor read cancelled because managed Tor stopped. ",
                    "Saved offline cache remains readable."
                )
                .into(),
            );
        } else if had_active && tightened {
            self.notice = Some(
                concat!(
                    "Active Yukon read cancelled due to privacy posture change. ",
                    "Saved offline cache remains readable."
                )
                .into(),
            );
        }
        self.confirm_clear_armed = false;
        if sess.locked {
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
        if let Some(err) = state.error {
            self.error = Some(err);
            if !state.cache.tracks.is_empty() {
                self.cache = state.cache;
            }
            if !state.ledger.is_empty() {
                self.ledger = state.ledger;
            }
            if !state.ops.is_empty() {
                self.ops = state.ops;
            }
        } else {
            self.cache = state.cache;
            self.ledger = state.ledger;
            self.ops = state.ops;
        }
        self.sync_selected_track();
        self.reclassify();
    }

    fn sync_selected_track(&mut self) {
        let tracks = &self.cache.tracks;
        if !tracks.iter().any(|t| Some(t.id) == self.selected_track_id) {
            self.selected_track_id = tracks.first().map(|t| t.id);
        }
    }

    fn save_fetched_cache(&mut self, fetched_at: String, loaded: String, notice: String) {
        self.live_synced_at = Some(fetched_at);
        self.error = None;
        self.partial_warning = None;
        match self.service.yukon_save_offline_cache(&self.cache) {
            Ok(()) => self.notice = Some(notice),
            Err(e) => {
                self.partial_warning = Some(format!(
                    "Loaded {loaded}, but offline cache save failed: {}",
                    e.message
                ));
            }
        }
    }

    fn live_tor_proxy(&self, sess: &AppSession) -> Option<String> {
        self.service
            .discover_managed_tor_endpoint(sess.tor_available)
    }

    fn is_rate_limited(&self) -> bool {
        self.rate_limited_until.is_some_and(|u| Utc::now() < u)
    }

    fn is_online_allowed(&self, sess: &AppSession) -> bool {
        !sess.locked
            && !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::PrivateCloud
    }

    fn fetch_guard(&self, cx: &App) -> Option<GuardToken> {
        let session = self.session.read(cx);
        if !self.is_visible
            || self.break_ui_mode(cx) != BreakUiMode::Normal
            || !self.is_online_allowed(session)
            || (self.via_tor && !session.tor_available)
        {
            return None;
        }
        GuardToken::from_session(
            session,
            self.fetch_gen,
            Some(WorkTabId::Yukon.canonical_slug()),
            self.via_tor,
        )
    }

    fn start_fetch(&mut self, kind: YukonFetchKind, cx: &mut Context<Self>) {
        if let Some(until) = self.rate_limited_until {
            let rem = (until - Utc::now()).num_seconds();
            if rem > 0 {
                self.partial_warning = Some(format!(
                    "Yukon API rate limit active — wait {rem}s before refreshing again."
                ));
                self.reclassify();
                cx.notify();
                return;
            }
            self.rate_limited_until = None;
        }
        self.cancel_active_fetch();
        let generation = self.fetch_gen;
        let via_tor = self.via_tor;
        let tor_available = self.session.read(cx).tor_available;
        let service = self.service.clone();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.active_fetch, None),
            Self::fetch_guard,
            async move {
                let proxy = via_tor
                    .then(|| service.discover_managed_tor_endpoint(tor_available))
                    .flatten();
                // Dropping the handle on cancellation also aborts the underlying HTTP request.
                let (mut handle, rx) = service
                    .yukon_start_fetch(generation, kind, via_tor, proxy)
                    .map_err(|e| e.message)?;
                let event = rx
                    .recv()
                    .await
                    .map_err(|_| "Yukon read interrupted.".to_owned())?;
                handle.mark_finished();
                Ok::<_, String>(event)
            },
            |this, result, cx| match result {
                Ok(event) => this.handle_fetch_event(event, cx),
                Err(message) => {
                    this.error = Some(message);
                    this.reclassify();
                    cx.notify();
                }
            },
        );
        if started {
            self.error = None;
            self.notice = None;
        }
        cx.notify();
    }

    fn handle_fetch_event(&mut self, ev: YukonFetchEvent, cx: &mut Context<Self>) {
        match ev {
            YukonFetchEvent::Completed { generation, reply } if generation == self.fetch_gen => {
                match *reply {
                    YukonReply::Catalog { tracks, fetched_at } => {
                        let count = tracks.len();
                        ingest_catalog_into_cache(&mut self.cache, tracks, fetched_at.clone());
                        self.sync_selected_track();
                        self.save_fetched_cache(
                            fetched_at,
                            format!("{count} track(s)"),
                            format!(
                                "Loaded {} from Yukon (saved to offline cache).",
                                human_plural(count, "track", "tracks")
                            ),
                        );
                    }
                    YukonReply::History {
                        track_id,
                        submissions,
                        leaderboard,
                        fetched_at,
                    } => {
                        let count = submissions.len();
                        ingest_history_into_cache(
                            &mut self.cache,
                            track_id,
                            submissions,
                            leaderboard,
                            fetched_at.clone(),
                        );
                        self.save_fetched_cache(
                            fetched_at,
                            format!("{count} submission(s)"),
                            format!(
                                "Loaded {} and computed frontier/Pareto leaderboard.",
                                human_plural(count, "public submission", "public submissions")
                            ),
                        );
                    }
                    YukonReply::Guidance { content } => {
                        self.notice = Some(format!(
                            "Verified pinned Yukon guidance ({}, SHA-256 matched).",
                            human_plural(content.len(), "byte", "bytes")
                        ));
                    }
                    YukonReply::Cancelled => {
                        self.notice = Some("Yukon read cancelled cleanly.".into());
                    }
                    YukonReply::RateLimited {
                        retry_after_secs,
                        message,
                    } => {
                        let clamped = retry_after_secs.clamp(1, 3600) as i64;
                        self.rate_limited_until = Some(Utc::now() + Duration::seconds(clamped));
                        self.partial_warning =
                            Some(format!("{message} (retry after {retry_after_secs}s)."));
                    }
                }
            }
            YukonFetchEvent::Failed {
                generation,
                message,
                ..
            } if generation == self.fetch_gen => {
                self.error = Some(message);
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

    fn select_track(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.cancel_browse();
        self.selected_track_id = Some(id);
        self.selected_receipt_id = None;
        self.reclassify();
        cx.notify();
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
            self.browse_gen,
            Some("yukon-checkout"),
            false,
        )
    }

    fn browse_checkout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browse_guard(cx).is_none() || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        self.cancel_browse();
        let track = self.selected_track_id;
        let win = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a local Yukon checkout directory".into()),
        });
        spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.browse_slot, None),
            move |this, cx| {
                (this.selected_track_id == track)
                    .then(|| this.browse_guard(cx))
                    .flatten()
            },
            rx,
            move |this, picked, cx| {
                let Some(inputs) = &this.inputs else { return };
                match picked {
                    Ok(Ok(Some(mut paths))) => {
                        let Some(path) = paths.pop() else { return };
                        let _ = cx.update_window(win, |_, window, cx| {
                            inputs.checkout_dir.update(cx, |st, cx| {
                                st.set_value(path.to_string_lossy().into_owned(), window, cx);
                            });
                        });
                    }
                    Ok(Ok(None)) => return,
                    _ => this.error = Some("Could not open the folder picker. Try again.".into()),
                }
                cx.notify();
            },
        );
    }

    fn run_checkout_inspection(&mut self, cx: &mut Context<Self>) {
        let Some(inputs) = &self.inputs else { return };
        let dir_raw = inputs.checkout_dir.read(cx).value().to_string();
        let dir_trim = dir_raw.trim();
        if dir_trim.is_empty() {
            self.error = Some("Enter an absolute local checkout directory path to inspect.".into());
            cx.notify();
            return;
        }
        let ep_raw = inputs.editable_paths.read(cx).value().to_string();
        let editable_paths: Vec<String> = ep_raw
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
                let count = reply.files.len();
                let findings = reply.preflight_findings.len();
                self.last_inspection = Some(reply);
                self.error = None;
                self.notice = Some(if findings == 0 {
                    format!(
                        "Checked {}. No secrets found.",
                        human_plural(count, "file", "files")
                    )
                } else {
                    format!(
                        "Checked {}. Remove {} before staging.",
                        human_plural(count, "file", "files"),
                        human_plural(findings, "possible secret", "possible secrets")
                    )
                });
            }
            Err(err) => {
                self.last_inspection = None;
                self.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn stage_inspected_candidate(&mut self, track: Option<YukonTrack>, cx: &mut Context<Self>) {
        let Some(insp) = self.last_inspection.clone() else {
            self.error = Some("Inspect a local checkout before staging a candidate.".into());
            cx.notify();
            return;
        };
        let (track_id, track_name, track_title, eval_id, closes_at, base_rev, max_bytes) =
            match track {
                Some(t) => {
                    let eval_id = t
                        .eval_key
                        .split(':')
                        .next()
                        .and_then(|raw| Uuid::parse_str(raw.trim()).ok());
                    let base_rev = t.rule_lines.iter().find_map(|line| {
                        line.text
                            .strip_prefix("Revision · ")
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    });
                    (
                        t.id,
                        t.name,
                        Some(t.title),
                        eval_id,
                        t.closes_at,
                        base_rev,
                        t.max_submission_bytes.and_then(|n| usize::try_from(n).ok()),
                    )
                }
                None => (
                    Uuid::new_v4(),
                    "local-staging".into(),
                    Some("Local Staging Candidate".into()),
                    None,
                    None,
                    None,
                    None,
                ),
            };
        let input = YukonStageCandidateInput {
            track_id,
            track_name,
            track_title,
            evaluation_id: eval_id,
            closes_at,
            base_rev,
            max_submission_bytes: max_bytes,
            inspection: insp,
        };
        match self
            .service
            .yukon_stage_candidate(input, Some("Owner".into()))
        {
            Ok(op) => {
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                self.active_sub_tab = YukonSubTab::Submissions;
                self.error = None;
                self.notice = Some(format!(
                    "Staged candidate {} (SHA-256 {}…). Add attribution & confirm in Submissions.",
                    op.op_id,
                    end_truncate(&op.candidate_sha256, 18)
                ));
            }
            Err(err) => self.error = Some(err.message),
        }
        cx.notify();
    }

    fn add_ledger_entry(
        &mut self,
        track: Option<YukonTrack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inputs) = &self.inputs else { return };
        let hyp = inputs.ledger_hypothesis.read(cx).value().trim().to_owned();
        if hyp.is_empty() {
            self.error = Some("Enter a research hypothesis before recording to the ledger.".into());
            cx.notify();
            return;
        }
        let target = inputs.ledger_target.read(cx).value().trim().to_owned();
        let baseline_raw = inputs.ledger_baseline.read(cx).value().trim().to_owned();
        let baseline = match parse_optional_positive_ms(&baseline_raw) {
            Ok(v) => v,
            Err(bad) => {
                self.error = Some(format!(
                    concat!(
                        "Invalid baseline ms value '{}'. ",
                        "Enter a positive number in ms (e.g. 2.40) — your inputs were preserved."
                    ),
                    bad
                ));
                cx.notify();
                return;
            }
        };
        let trials_raw = inputs.ledger_trials.read(cx).value().to_string();
        let trials_ms = match parse_trial_ms_tokens(&trials_raw) {
            Ok(v) => v,
            Err(bad) => {
                self.error = Some(format!(
                    concat!(
                        "Invalid trial ms token '{}'. Enter positive comma-separated numbers in ",
                        "ms (e.g. 1.91, 1.88, 1.85) — your inputs were preserved."
                    ),
                    bad
                ));
                cx.notify();
                return;
            }
        };
        let trial_count = trials_ms.len();
        let status = pick(trial_count == 0, "planned", "measured");
        let track_id = track
            .as_ref()
            .map(|t| t.id.hyphenated().to_string())
            .unwrap_or_else(|| "general".into());
        let entry = YukonLedgerEntry {
            id: Uuid::new_v4(),
            track_id,
            created_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            lens: self.ledger_lens.wire().into(),
            hypothesis: hyp,
            target_file: target,
            baseline_ms: baseline,
            trials_ms,
            status: status.into(),
            notes: String::new(),
            recorded_by: Some("Owner".into()),
        };
        match self.service.yukon_upsert_shared_ledger(entry) {
            Ok(saved) => {
                for field in inputs.ledger_fields() {
                    field.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                }
                self.ledger = self
                    .service
                    .yukon_list_shared_ledger(None)
                    .unwrap_or_default();
                self.error = None;
                let base_note = saved
                    .baseline_ms
                    .map(|b| format!(", baseline {b:.2} ms"))
                    .unwrap_or_default();
                self.notice = Some(if let Some(p50) = saved.median_ms() {
                    format!(
                        "Recorded hypothesis ({}, local dev p50 {p50:.2} ms{base_note}) to local Yukon ledger.",
                        human_plural(trial_count, "trial", "trials")
                    )
                } else {
                    format!(
                        "Recorded hypothesis as planned (0 trials{base_note}) to local Yukon ledger."
                    )
                });
            }
            Err(err) => self.error = Some(err.message),
        }
        cx.notify();
    }

    fn delete_ledger_entry(&mut self, entry_id: Uuid, cx: &mut Context<Self>) {
        if self.break_ui_mode(cx) != BreakUiMode::Normal
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
        {
            return;
        }
        match self.service.yukon_delete_shared_ledger(entry_id) {
            Ok(_) => {
                self.ledger = self
                    .service
                    .yukon_list_shared_ledger(None)
                    .unwrap_or_default();
                self.error = None;
                self.notice = Some("Removed entry from local Yukon ledger.".into());
            }
            Err(err) => self.error = Some(err.message),
        }
        cx.notify();
    }

    fn open_isolated_local_chat(
        &mut self,
        track: Option<YukonTrack>,
        window: &mut Window,
        cx: &mut Context<Self>,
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
            concat!(
                "Isolated Yukon research brief (personal AI Profile & Memory excluded):\n",
                "Track: {} ({})\n",
                "Measure: {}\n",
                "Hardware notes: {}\n",
                "Help design a falsifiable optimization hypothesis and local 5-trial test plan."
            ),
            title, tid, measure, reqs
        );
        let _ = self
            .service
            .workspace_open_isolated_work_thread("yukon", &tid, &prompt);
        self.notice = Some(format!(
            "Opened isolated Local Chat brief for {title} (returning to Work → Yukon keeps this track selected)."
        ));
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |w, cx| w.select_sphere(CloakSphere::Chat, window, cx));
        }
        cx.notify();
    }

    fn run_trace_and_note_preflight(&mut self, cx: &mut Context<Self>) {
        let Some(inputs) = &self.inputs else { return };
        let ver = inputs.trace_version.read(cx).value().to_string();
        let json = inputs.trace_json.read(cx).value().to_string();
        let note = inputs.proposal_note.read(cx).value().to_string();
        match self.service.yukon_verify_trace_policy(&ver, &json) {
            Ok(verdict) => {
                self.trace_verdict = Some(verdict.clone());
                let pre = self.service.yukon_preflight_scan(YukonPreflightRequest {
                    files: Vec::<YukonPreflightFile>::new(),
                    notes: (!note.trim().is_empty()).then_some(note),
                    private_terms: Vec::new(),
                });
                match pre {
                    Ok(reply) => {
                        let scrubbed = reply.scrubbed_count;
                        self.last_preflight = Some(reply);
                        self.error = None;
                        self.notice = Some(if verdict.verified_off {
                            format!(
                                "Trace policy verified OFF (CLI {}) · Note Privacy Shield scrubbed {scrubbed} item(s).",
                                verdict.cli_version
                            )
                        } else {
                            format!(
                                "Trace capture is ENABLED on CLI {} — external submission remains blocked.",
                                verdict.cli_version
                            )
                        });
                    }
                    Err(e) => self.error = Some(e.message),
                }
            }
            Err(err) => {
                self.trace_verdict = None;
                self.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn propose_staged_op(&mut self, op_id: Uuid, cx: &mut Context<Self>) {
        let Some(inputs) = &self.inputs else { return };
        let model = inputs.proposal_model.read(cx).value().trim().to_owned();
        let harness = inputs.proposal_harness.read(cx).value().trim().to_owned();
        let note = inputs.proposal_note.read(cx).value().trim().to_owned();
        let req = YukonProposeSubmissionInput {
            op_id,
            model,
            harness,
            public_note: note,
            reused_submission_ids: Vec::new(),
            coauthors: Vec::new(),
            disclosures: Vec::new(),
        };
        let result = self
            .service
            .yukon_propose_submission(req, &[], Some("Owner".into()));
        let message = "Proposal prepared with Privacy Shield check. Tick owner confirmation below to approve locally.";
        self.show_op_result(result, cx, |_, _| message.into());
    }

    fn show_op_result(
        &mut self,
        result: Result<YukonSubmissionOp, YukonError>,
        cx: &mut Context<Self>,
        success: impl FnOnce(&mut Self, YukonSubmissionOp) -> String,
    ) {
        match result {
            Ok(op) => {
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                let message = success(self, op);
                self.error = None;
                self.notice = Some(message);
            }
            Err(err) => self.error = Some(err.message),
        }
        cx.notify();
    }

    fn approve_pending_op(&mut self, op_id: Uuid, cx: &mut Context<Self>) {
        if self.break_ui_mode(cx) != BreakUiMode::Normal
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
        {
            return;
        }
        if !self.owner_confirmed_ops.contains(&op_id) {
            self.error = Some(
                "Tick the explicit owner confirmation checkbox before approving this submission."
                    .into(),
            );
            cx.notify();
            return;
        }
        let device = format!("cloak-desktop-{}", self.window_id);
        let result = self
            .service
            .yukon_approve_proposal(op_id, Uuid::new_v4(), &device, 300);
        self.show_op_result(result, cx, |this, op| {
            this.owner_confirmed_ops.remove(&op_id);
            let digest = op.approval_digest.as_deref()
                .map(|d| end_truncate(d, 18))
                .unwrap_or_else(|| "minted".into());
            format!("ApprovalBindingV3 minted locally ({digest}…). Native CLI dispatch remains off unless verified.")
        });
    }

    fn withdraw_op(&mut self, op_id: Uuid, cx: &mut Context<Self>) {
        let result = self.service.yukon_withdraw_proposal(op_id);
        self.show_op_result(result, cx, |this, _| {
            this.owner_confirmed_ops.remove(&op_id);
            "Withdrew proposal locally before dispatch.".into()
        });
    }

    fn reconcile_op(&mut self, op_id: Uuid, receipts: &[YukonReceipt], cx: &mut Context<Self>) {
        let result = self
            .service
            .yukon_reconcile_submission(op_id, receipts, None);
        self.show_op_result(result, cx, |_, op| {
            let phase = yukon_op_phase_label(op.phase);
            format!("Reconciled {} -> {phase}.", op.op_id)
        });
    }

    fn resolve_attention_op(&mut self, op_id: Uuid, cx: &mut Context<Self>) {
        let result = self.service.yukon_resolve_needs_attention(
            op_id,
            None,
            "Owner verified external submission status manually.",
        );
        self.show_op_result(result, cx, |_, op| {
            let phase = yukon_op_phase_label(op.phase);
            format!("Resolved {} -> {phase}.", op.op_id)
        });
    }

    fn clear_saved_data(&mut self, cx: &mut Context<Self>) {
        if self.break_ui_mode(cx) != BreakUiMode::Normal
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
        {
            return;
        }
        if !self.confirm_clear_armed {
            self.confirm_clear_armed = true;
            self.notice = Some(
                "Click 'Confirm Clear Cache' to erase saved catalog/history cache (dispatched locks are preserved)."
                    .into(),
            );
            cx.notify();
            return;
        }
        self.confirm_clear_armed = false;
        self.cancel_active_fetch();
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
                self.error = None;
                self.partial_warning = None;
                self.reclassify();
                self.notice = Some(format!(
                    "Cleared saved Yukon offline cache and {} non-dispatched local op(s).",
                    cleared_ops
                ));
            }
            Err(err) => self.error = Some(err.message),
        }
        cx.notify();
    }

    fn choices<T: Copy + PartialEq + 'static>(
        id: &'static str,
        items: &[(T, &'static str)],
        active: T,
        set: fn(&mut Self, T),
        cx: &Context<Self>,
    ) -> Div {
        let weak = cx.weak_entity();
        choice_strip(id, items, active, move |value, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                set(this, value);
                cx.notify();
            });
        })
    }

    fn chart_point(id: String, receipt: Uuid, cx: &Context<Self>) -> Stateful<Div> {
        v_flex()
            .id(id)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected_receipt_id = Some(receipt);
                cx.notify();
            }))
    }

    fn render_frontier_chart(
        &self,
        track: &YukonTrack,
        leaderboard: Option<&YukonLeaderboard>,
        local_p50_ms: Option<f64>,
        compact: bool,
        cx: &mut Context<Self>,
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
            let reason = leaderboard
                .and_then(|lb| lb.unranked_reason.clone())
                .unwrap_or_else(|| {
                    "No comparable accepted scalar scores loaded yet. Refresh track history to plot frontier progression."
                        .into()
                });
            return empty_state_card("yukon-frontier-empty", title, reason, None, cx)
                .into_any_element();
        }

        let is_time_metric = matches!(track.pilot.as_deref(), Some("arm" | "x86"));
        let unit = if is_time_metric { " ms" } else { "" };
        let higher_wins = track.higher_is_better == Some(true);
        let record = points.iter().rev().find(|p| p.is_record).copied();
        // Official range strictly reflects official accepted scores (never polluted by local dev ms).
        let (lo, hi) = chart_range(points.iter().map(|p| p.score_value));
        let max_bars = if compact { 8 } else { 14 };
        let shown = downsample_frontier_points(&points, max_bars, self.selected_receipt_id);

        let active_pt = self
            .selected_receipt_id
            .and_then(|rid| points.iter().find(|p| p.id == rid).copied())
            .or(record);
        let summary = match active_pt {
            Some(pt) => format!(
                "{} · {}{unit}{}",
                pt.solver,
                pt.score_text,
                if pt.promoted {
                    " · Promoted"
                } else if pt.is_record {
                    " · Record"
                } else {
                    ""
                }
            ),
            None => format!("{} accepted", points.len()),
        };

        let bars = shown.into_iter().enumerate().map(|(ix, pt)| {
            let norm = norm_axis(pt.score_value, (lo, hi));
            let fill_frac = 0.20 + 0.80 * if higher_wins { norm } else { 1.0 - norm };
            let bar_h = (fill_frac * 64.0).round() as f32;
            let selected = self.selected_receipt_id == Some(pt.id);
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
                        .h(px(bar_h))
                        .rounded_sm()
                        .bg(point_color(pt.promoted, pt.is_record))
                        .when(selected, |d| {
                            d.border_2().border_color(cx.theme().foreground)
                        }),
                )
                .child(quiet_value(if pt.is_record { "★" } else { "·" }, cx))
                .into_any_element()
        });

        card_box("yukon-frontier-chart", cx)
            .child(summary_header("Frontier Progression (Official Accepted)", summary, cx))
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
                wrap_bar()
                    .gap_2()
                    .child(quiet_value(
                        format!(
                            "Direction: {} · {} accepted · Range {lo:.3}–{hi:.3}{unit}",
                            pick(higher_wins, "Higher wins", "Lower wins"),
                            points.len()
                        ),
                        cx,
                    ))
                    .when_some(local_p50_ms, |bar, est| {
                        let label = if is_time_metric {
                            format!("Local dev p50 {est:.2} ms (unverified)")
                        } else {
                            format!(
                                "Local dev p50 {est:.2} ms (unverified · non-time metric, not directly comparable)"
                            )
                        };
                        bar.child(privacy_pill(label, PrivacyBadgeTone::Caution, cx))
                    }),
            )
            .into_any_element()
    }

    fn render_pareto_chart(
        &self,
        track: &YukonTrack,
        leaderboard: Option<&YukonLeaderboard>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let points: Vec<_> = leaderboard
            .into_iter()
            .flat_map(|lb| &lb.pareto_points)
            .filter(|p| p.x.is_finite() && p.y.is_finite())
            .collect();
        if points.is_empty() {
            let is_pareto_track = track.objectives.as_deref().is_some_and(|o| o.len() >= 2)
                || track.measure.contains("Pareto");
            if is_pareto_track {
                return empty_state_card(
                    "yukon-pareto-empty",
                    "Pareto Trade-Off Frontier",
                    "No comparable accepted multi-objective submissions loaded yet.",
                    None,
                    cx,
                )
                .into_any_element();
            }
            return div().into_any_element();
        }
        let front_count = points.iter().filter(|p| p.on_frontier).count();
        let objective = |index: usize, fallback: &str| {
            track
                .objectives
                .as_deref()
                .and_then(|o| o.get(index))
                .map(|o| format!("{} ({})", o.name, o.direction))
                .unwrap_or_else(|| fallback.to_owned())
        };
        let obj_a = objective(0, "Objective X");
        let obj_b = objective(1, "Objective Y");
        let x_range = chart_range(points.iter().map(|p| p.x));
        let y_range = chart_range(points.iter().map(|p| p.y));
        let bar = |value, range, color: Rgba| {
            let pct = (12.0 + 88.0 * norm_axis(value, range)).round() as f32;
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
            let label = if pt.promoted {
                "Promoted"
            } else {
                pick(pt.on_frontier, "Non-dominated", "Dominated")
            };
            let tone = if pt.on_frontier {
                NoticeTone::LiveGreen
            } else {
                NoticeTone::Neutral
            };
            Self::chart_point(format!("yukon-pareto-{ix}"), pt.id, cx)
                .w_full()
                .gap_1()
                .p_1p5()
                .rounded_sm()
                .border_1()
                .border_color(if self.selected_receipt_id == Some(pt.id) {
                    cx.theme().foreground
                } else {
                    cx.theme().border
                })
                .child(
                    wrap_bar()
                        .justify_between()
                        .child(div().text_xs().font_medium().child(format!(
                            "{} · ({:.3}, {:.3})",
                            end_truncate(&pt.solver, 28),
                            pt.x,
                            pt.y
                        )))
                        .child(status_pill(label, tone, cx)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(bar(pt.x, x_range, point_color(pt.promoted, pt.on_frontier)))
                        .child(bar(pt.y, y_range, rgb(0xe69f00))),
                )
                .into_any_element()
        });

        card_box("yukon-pareto-chart", cx)
            .child(summary_header(
                "Pareto Trade-Off Frontier",
                format!(
                    "{front_count} non-dominated of {} · {obj_a} vs {obj_b}",
                    points.len()
                ),
                cx,
            ))
            .children(rows)
            .into_any_element()
    }

    fn render_challenges_tab(
        &self,
        sess: &AppSession,
        ds: &YukonViewDataset,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tracks = ds.tracks.as_slice();
        let selected = ds.selected.as_ref();
        let submissions = ds.submissions.as_slice();
        let leaderboard = ds.leaderboard.as_ref();
        let load_state = &ds.load_state;
        let busy = self.active_fetch.is_armed();
        let refresh_disabled = busy || self.is_rate_limited() || self.fetch_guard(cx).is_none();
        let search_q = self
            .inputs
            .as_ref()
            .map(|i| i.track_search.read(cx).value().trim().to_ascii_lowercase())
            .unwrap_or_default();
        let filtered: Vec<&YukonTrack> = tracks
            .iter()
            .filter(|t| match self.track_filter {
                YukonTrackFilter::All => true,
                YukonTrackFilter::Open => t.status.eq_ignore_ascii_case("open"),
                YukonTrackFilter::Crypto => t.crypto,
            })
            .filter(|t| {
                search_q.is_empty()
                    || t.title.to_ascii_lowercase().contains(&search_q)
                    || t.name.to_ascii_lowercase().contains(&search_q)
                    || t.id.hyphenated().to_string().contains(&search_q)
            })
            .collect();

        let record = leaderboard.and_then(|lb| lb.frontier.iter().rfind(|p| p.is_record));
        let (frontier_val, frontier_sub) = match record {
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
        let (pareto_val, pareto_sub) = match leaderboard {
            Some(lb) if !lb.pareto_points.is_empty() => {
                let points = &lb.pareto_points;
                let nd = points.iter().filter(|p| p.on_frontier).count();
                (
                    format!("{nd} / {}", points.len()),
                    "Non-dominated Pareto points",
                )
            }
            Some(_) => ("Scalar track".to_owned(), "Single-objective evaluation"),
            None => (load_state.label().to_owned(), "History not loaded"),
        };

        let refresh = |id: &'static str, label: &'static str, style, kind: YukonFetchKind| {
            let cb = cx.listener(move |this, _, _, cx| this.start_fetch(kind.clone(), cx));
            btn(id, label, style, refresh_disabled, cb)
        };
        let browser_link = |id: &'static str, label: &'static str, url: &str| {
            let approved = cloak_core::yukon::valid_external_url(url);
            let destination = url.to_owned();
            btn(
                id,
                pick(approved, label, "Unapproved source"),
                Btn::Ghost,
                !approved || self.fetch_guard(cx).is_none(),
                cx.listener(move |this, _, _, cx| {
                    if approved
                        && this.fetch_guard(cx).is_some()
                        && crate::spheres::regents::browser_session_allowed(&this.service)
                    {
                        cx.open_url(&destination);
                    }
                }),
            )
            .tooltip(url.to_owned())
        };
        let mut body = col()
            .child(metrics_rows(
                [
                    (
                        "Discovery State",
                        load_state.label().to_owned(),
                        human_plural(tracks.len(), "track", "tracks"),
                    ),
                    ("Frontier", frontier_val, frontier_sub),
                    ("Pareto", pareto_val, pareto_sub.into()),
                ],
                cx,
            ))
            .child(
                wrap_bar()
                    .gap_2()
                    .child(refresh(
                        "yukon-refresh-catalog",
                        pick(busy, "Loading…", "Refresh Challenges"),
                        Btn::Primary,
                        YukonFetchKind::Catalog,
                    ))
                    .child(browser_link(
                        "yukon-open-web",
                        "Open Yukon ↗",
                        "https://www.yukon.org/",
                    ))
                    .when_some(
                        selected.and_then(|t| t.source_url.as_deref()),
                        |bar, url| {
                            bar.child(browser_link("yukon-open-source", "Open Source ↗", url))
                        },
                    )
                    .when_some(selected, |bar, tr| {
                        let history = YukonFetchKind::History {
                            track_id: tr.id,
                            eval_key: tr.eval_key.clone(),
                        };
                        bar.child(refresh(
                            "yukon-refresh-history",
                            "Refresh Track History",
                            Btn::Ghost,
                            history,
                        ))
                    })
                    .when(busy, |bar| {
                        bar.child(act_btn(
                            "yukon-cancel-fetch",
                            "Cancel",
                            Btn::Danger,
                            cx.listener(|this, _, _, cx| {
                                this.cancel_active_fetch();
                                this.notice = Some("Cancelled Yukon request.".into());
                                this.reclassify();
                                cx.notify();
                            }),
                        ))
                    })
                    .child(Self::choices(
                        "yukon-track-filter",
                        YukonTrackFilter::ITEMS,
                        self.track_filter,
                        |this, filter| this.track_filter = filter,
                        cx,
                    )),
            );

        if self.via_tor && !sess.tor_available {
            body = body.child(quiet_value("Start Tor to refresh Yukon.", cx));
        }
        if let Some(inp) = self.inputs.as_ref().map(|i| &i.track_search) {
            body = body.child(Input::new(inp));
        }

        if filtered.is_empty() {
            let (title, msg) = match load_state {
                YukonLoadState::NotLoaded => (
                    "Public Yukon Catalog Not Loaded",
                    concat!(
                        "Click Refresh Challenges (when Cloud is allowed) to discover public ",
                        "Yukon tracks. No account or wallet is required for discovery."
                    )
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
            body = body.child(empty_state_card("yukon-tracks-empty", title, msg, None, cx));
        } else {
            let track_rows = filtered.into_iter().take(24).enumerate().map(|(ix, tr)| {
                let is_sel = selected.is_some_and(|s| s.id == tr.id);
                let tid = tr.id;
                let sub = format!(
                    "{} · {} · {}",
                    tr.status,
                    tr.measure,
                    tr.summary_lines
                        .first()
                        .map(String::as_str)
                        .unwrap_or("Public discovery")
                );
                action_row(
                    end_truncate(&tr.title, 48),
                    end_truncate(&sub, 88),
                    (
                        format!("yukon-select-track-{ix}"),
                        pick(is_sel, "Selected", "Select"),
                        if is_sel { Btn::Primary } else { Btn::Ghost },
                        false,
                    ),
                    cx.listener(move |this, _, _, cx| this.select_track(tid, cx)),
                    cx,
                )
            });
            body = body.child(action_group(
                "yukon-track-list",
                "Public Discovery Tracks (Read-Only)",
                Some("Selecting a track persists across Work tabs and sphere switches.".into()),
                track_rows,
                cx,
            ));
        }

        if let Some(tr) = selected {
            let track_id_str = tr.id.hyphenated().to_string();
            let local_p50 = self
                .ledger
                .iter()
                .filter(|e| e.track_id.eq_ignore_ascii_case(&track_id_str))
                .filter_map(YukonLedgerEntry::median_ms)
                .min_by(f64::total_cmp);
            let mut detail_rows = vec![
                kv_sub("Track & Evaluation", &tr.requirements, &tr.measure, cx),
                kv_sub(
                    "Editable Scope",
                    tr.editable_paths
                        .as_deref()
                        .filter(|p| !p.is_empty())
                        .map(|p| p.join(", "))
                        .unwrap_or_else(|| "Inspect repository rules".into()),
                    format!("{} cached receipts", submissions.len()),
                    cx,
                ),
            ];
            for line in tr.summary_lines.iter().take(3) {
                detail_rows.push(kv_sub("Catalog Note", line, "Public", cx));
            }
            body = body
                .child(action_group(
                    "yukon-selected-track-detail",
                    format!("Selected Track · {}", tr.title),
                    Some(format!("Track ID: {track_id_str}").into()),
                    detail_rows,
                    cx,
                ))
                .child(self.render_frontier_chart(tr, leaderboard, local_p50, compact, cx))
                .child(self.render_pareto_chart(tr, leaderboard, cx));
            if let Some(rid) = self.selected_receipt_id
                && let Some(rcpt) = submissions.iter().find(|r| r.id == rid)
            {
                let mut r_rows = vec![receipt_row(rcpt, false, cx)];
                if let Some(ref claimed) = rcpt.claimed_score_text {
                    r_rows.push(kv_sub("Claimed Score", claimed, "Unverified claim", cx));
                }
                if let Some(ref promo) = rcpt.promotion_status {
                    r_rows.push(kv_sub("Promotion Status", promo, "Official", cx));
                }
                for d in rcpt.details.iter().take(3) {
                    let kind = pick(d.mono, "Ref", "Info");
                    r_rows.push(kv_sub("Receipt Detail", &d.text, kind, cx));
                }
                body = body.child(action_group(
                    "yukon-selected-receipt-detail",
                    "Selected Chart Point Receipt",
                    Some(
                        "Click any Frontier bar or Pareto row to inspect its public receipt."
                            .into(),
                    ),
                    r_rows,
                    cx,
                ));
            }
        }
        body.into_any_element()
    }

    fn form_rows(&self, build: impl FnOnce(&YukonPanelInputs, Div) -> Div) -> Vec<AnyElement> {
        match &self.inputs {
            Some(inputs) => vec![build(inputs, v_flex().p_3().gap_2()).into_any_element()],
            None => Vec::new(),
        }
    }

    fn render_runs_tab(&self, selected: Option<&YukonTrack>, cx: &mut Context<Self>) -> AnyElement {
        let track_key = selected.map(|t| t.id.hyphenated().to_string());
        let mut matching_ledger = self
            .ledger
            .iter()
            .filter(|e| {
                track_key
                    .as_deref()
                    .is_none_or(|k| e.track_id.eq_ignore_ascii_case(k) || e.track_id == "general")
            })
            .take(12)
            .peekable();
        let for_track =
            |run: fn(&mut Self, Option<YukonTrack>, &mut Window, &mut Context<Self>)| {
                let track = selected.cloned();
                cx.listener(move |this, _, window, cx| run(this, track.clone(), window, cx))
            };

        let mut body = col()
            .child(banner(
                NoticeTone::Neutral,
                "Supervised Local Prep & Research Ledger (Never Auto-Runs CLI)",
                "Cloak never executes the yukon CLI or coding agents automatically. All local timings are unverified dev estimates.",
                cx,
            ))
            .child(action_group(
                "yukon-local-handoff",
                "Supervised Execution & Isolated Local Chat",
                Some(
                    "Launches a clean Local Chat thread excluding your personal AI Profile & Memory."
                        .into(),
                ),
                [action_row(
                    selected
                        .map(|t| format!("Research Brief · {}", t.title))
                        .unwrap_or_else(|| "Research Brief · General Yukon".into()),
                    "Switching back from Chat returns to this exact selected track.",
                    ("yukon-open-isolated-chat", "Open Isolated Local Chat", Btn::Primary, false),
                    for_track(Self::open_isolated_local_chat),
                    cx,
                )],
                cx,
            ));

        // Hardened O_NOFOLLOW Checkout Inspector + Candidate Staging
        let mut inspect_rows = self.form_rows(|inputs, form| {
            let scope_choices = [
                ("yukon-scope-arm", "Pinned ARM (solution-arm)", true),
                ("yukon-scope-x86", "Pinned x86 (solution)", false),
            ]
            .map(|(id, label, arm)| {
                let choose = cx.listener(move |this, _, _, cx| {
                    this.checkout_arm = arm;
                    cx.notify();
                });
                choice_btn(id, label, self.checkout_arm == arm, choose)
            });
            let path = Input::new(&inputs.checkout_dir).w_full();
            let browse = btn(
                "yukon-checkout-browse-btn",
                "Browse…",
                Btn::Ghost,
                self.browse_guard(cx).is_none(),
                cx.listener(|this, _, window, cx| this.browse_checkout(window, cx)),
            );
            let directory = h_flex()
                .w_full()
                .min_w_0()
                .gap_1p5()
                .items_center()
                .child(div().flex_1().min_w_0().child(path))
                .child(browse);
            let inspect = act_btn(
                "yukon-inspect-checkout-btn",
                "Inspect Checkout",
                Btn::Primary,
                cx.listener(|this, _, _, cx| this.run_checkout_inspection(cx)),
            );
            let actions = wrap_bar()
                .gap_1p5()
                .children(scope_choices)
                .child(inspect)
                .when_some(self.last_inspection.as_ref(), |bar, insp| {
                    let stage =
                        for_track(|this, track, _, cx| this.stage_inspected_candidate(track, cx));
                    bar.child(btn(
                        "yukon-stage-candidate-btn",
                        "Freeze & Stage Candidate",
                        Btn::Ghost,
                        !insp.preflight_findings.is_empty(),
                        stage,
                    ))
                });
            form.child(quiet_value("Checkout folder", cx))
                .child(directory)
                .child(Input::new(&inputs.editable_paths))
                .child(actions)
        });
        if let Some(insp) = &self.last_inspection {
            let files = human_plural(insp.files.len(), "file", "files");
            let bytes = format_bytes(insp.total_bytes as u64);
            let manifest = pick(
                insp.manifest_verified,
                "SHA-256 verified",
                "Unpinned editablePaths",
            );
            let clean = insp.preflight_findings.is_empty();
            inspect_rows.push(kv_sub(
                format!("Inspected Scope · {}", insp.scope_label),
                format!("{files} · {bytes} · Manifest {manifest}"),
                pick(clean, "0 secrets", "Secrets blocked"),
                cx,
            ));
            for f in insp.preflight_findings.iter().take(6) {
                inspect_rows.push(kv_sub(
                    format!("Secret Finding · {}", f.kind),
                    format!("{}:{} (raw value never stored)", f.path, f.line),
                    "Blocked",
                    cx,
                ));
            }
        }
        body = body.child(action_group(
            "yukon-checkout-inspector",
            "Local Checkout Inspector & Candidate Freeze",
            Some(
                "Only regular files are allowed. Cloak rejects symbolic links, hard links, .env files, and .git metadata."
                    .into(),
            ),
            inspect_rows,
            cx,
        ));

        // Shared Local Research Ledger
        let mut ledger_rows = self.form_rows(|inputs, form| {
            let lens = Self::choices(
                "yukon-ledger-lens",
                YukonLedgerLens::ITEMS,
                self.ledger_lens,
                |this, lens| this.ledger_lens = lens,
                cx,
            );
            let add = for_track(Self::add_ledger_entry);
            form.child(lens)
                .children(inputs.ledger_fields().into_iter().map(Input::new))
                .child(act_btn(
                    "yukon-add-ledger-btn",
                    "Record Hypothesis to Local Ledger",
                    Btn::Primary,
                    add,
                ))
        });
        if matching_ledger.peek().is_none() {
            ledger_rows.push(kv_sub(
                "Shared Research Ledger (yukon/ledger.json)",
                "No local hypotheses recorded for this track yet.",
                "0 entries",
                cx,
            ));
        } else {
            for (ix, entry) in matching_ledger.enumerate() {
                let eid = entry.id;
                let timing = entry
                    .median_ms()
                    .map(|m| format!("p50 {m:.2} ms (unverified)"))
                    .or_else(|| entry.baseline_ms.map(|b| format!("base {b:.2} ms")))
                    .unwrap_or_else(|| "no trials".into());
                let title = end_truncate(&entry.hypothesis, 52);
                let detail = format!(
                    "{} · {} · {} · {}",
                    entry.lens, entry.status, timing, entry.target_file
                );
                let remove = (
                    format!("yukon-del-ledger-{ix}"),
                    "Remove",
                    Btn::Ghost,
                    false,
                );
                let delete = cx.listener(move |this, _, _, cx| this.delete_ledger_entry(eid, cx));
                ledger_rows.push(action_row(title, detail, remove, delete, cx));
            }
        }
        body = body.child(action_group(
            "yukon-shared-ledger",
            "Local Owner-Only Research Ledger",
            Some("Persisted locally in yukon/ledger.json; readable offline.".into()),
            ledger_rows,
            cx,
        ));
        body.into_any_element()
    }

    fn render_submissions_tab(
        &self,
        sess: &AppSession,
        selected: Option<&YukonTrack>,
        submissions: &[YukonReceipt],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let online = self.is_online_allowed(sess);
        let ops: &[YukonSubmissionOp] = if self.break_ui_mode(cx) == BreakUiMode::Empty {
            &[]
        } else {
            &self.ops
        };
        let mut matching_ops = ops
            .iter()
            .filter(|op| selected.is_none_or(|t| op.track_id == t.id))
            .take(12)
            .peekable();

        let mut body = col().child(banner(
            NoticeTone::SecurityOrange,
            "Public Submission Review & Owner Confirmation Gate",
            concat!(
                "Strictly separate from discovery and local prep. External dispatch requires ",
                "Privacy Shield preflight, verified trace-capture OFF, and explicit owner approval."
            ),
            cx,
        ));

        // Trace Privacy Preflight + Public Note Scrubbing
        let mut pre_rows = self.form_rows(|inputs, form| {
            let prompt =
                "Verify Yukon CLI trace-capture policy & scan submission attribution/note offline";
            let verify = cx.listener(|this, _, _, cx| this.run_trace_and_note_preflight(cx));
            form.child(quiet_value(prompt, cx))
                .child(Input::new(&inputs.trace_version))
                .child(Input::new(&inputs.trace_json))
                .child(Input::new(&inputs.proposal_model))
                .child(Input::new(&inputs.proposal_harness))
                .child(Input::new(&inputs.proposal_note))
                .child(act_btn(
                    "yukon-verify-preflight-btn",
                    "Run Trace Policy & Privacy Preflight",
                    Btn::Primary,
                    verify,
                ))
        });
        if let Some(v) = &self.trace_verdict {
            pre_rows.push(kv_sub(
                format!("Trace Policy Verdict (CLI {})", v.cli_version),
                if v.verified_off {
                    "Trace capture verified OFF — trace privacy prerequisite satisfied."
                } else {
                    "Trace capture is ON or unverified — external submission stays blocked."
                },
                pick(v.verified_off, "Verified OFF", "Blocked"),
                cx,
            ));
        } else {
            pre_rows.push(kv_sub(
                "Trace Capture Disclosure",
                "Unknown until verified via structured CLI policy JSON above.",
                "Unverified",
                cx,
            ));
        }
        if let Some(pre) = &self.last_preflight {
            pre_rows.push(kv_sub(
                "Privacy Shield Note Preflight",
                pre.scrubbed_notes
                    .as_deref()
                    .map(|n| end_truncate(n, 84))
                    .unwrap_or_else(|| "No note provided.".into()),
                format!(
                    "{} scrubbed · {}",
                    pre.scrubbed_count,
                    human_plural(pre.findings.len(), "secret", "secrets")
                ),
                cx,
            ));
        }
        body = body.child(action_group(
            "yukon-trace-preflight",
            "Trace Privacy & Public Note Preflight",
            Some("Never executes the yukon CLI automatically; validates policy JSON and scrubs notes offline.".into()),
            pre_rows,
            cx,
        ));

        // Staged & Pending Submission Ops (`list_ops`)
        let mut op_rows: Vec<AnyElement> = Vec::new();
        if matching_ops.peek().is_none() {
            op_rows.push(kv_sub(
                "Submission Operations (yukon/ops.json)",
                "No staged candidates or proposals yet. Inspect & stage a clean checkout in Runs.",
                "0 ops",
                cx,
            ));
        } else {
            let receipts = std::rc::Rc::<[YukonReceipt]>::from(submissions);
            for (ix, op) in matching_ops.enumerate() {
                let op_id = op.op_id;
                let sha_short = end_truncate(&op.candidate_sha256, 18);
                let attr = match (&op.model, &op.harness) {
                    (Some(m), Some(h)) => format!("{m} / {h}"),
                    _ => "Attribution pending".into(),
                };
                let confirmed = self.owner_confirmed_ops.contains(&op_id);
                let expired = op.is_approval_expired(Utc::now());
                let trace_ok = self.trace_verdict.as_ref().is_some_and(|v| v.verified_off);
                let phase = yukon_op_phase_label(op.phase);
                let title = format!("{} · {phase} · {sha_short}…", op.track_title);
                let bytes = format_bytes(op.total_bytes as u64);
                let files = human_plural(op.files.len(), "file", "files");
                let summary = format!("{bytes} · {files} · {attr}");
                let actions = v_flex()
                    .gap_1p5()
                    .p_2()
                    .child(summary_header(title, summary, cx))
                    .when_some(op.approval_digest.as_deref(), |c, digest| {
                        let short_d = end_truncate(digest, 18);
                        let gate = if expired {
                            "Approval EXPIRED — re-approve required"
                        } else if trace_ok {
                            "Trace policy OFF · CLI submit off by default"
                        } else {
                            "Verify trace policy OFF above before external submit"
                        };
                        c.child(quiet_value(
                            format!("ApprovalBindingV3 {short_d}… · {gate}"),
                            cx,
                        ))
                    })
                    .when_some(op.status_note.clone(), |c, note| {
                        c.child(quiet_value(note, cx))
                    })
                    .when(op.phase == YukonOpPhase::PendingOwnerApproval, |c| {
                        c.child(
                            Checkbox::new(SharedString::from(format!("yukon-owner-ack-{ix}")))
                                .checked(confirmed)
                                .label(concat!(
                                    "Owner confirmation: I reviewed the frozen candidate SHA-256, ",
                                    "attribution, and public disclosure scope."
                                ))
                                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                    if *checked {
                                        this.owner_confirmed_ops.insert(op_id);
                                    } else {
                                        this.owner_confirmed_ops.remove(&op_id);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .child({
                        let on_op = |run: fn(&mut Self, Uuid, &mut Context<Self>)| {
                            cx.listener(move |this, _, _, cx| run(this, op_id, cx))
                        };
                        let mut bar = wrap_bar().gap_1p5();
                        if op.phase == YukonOpPhase::Staged {
                            bar = bar.child(act_btn(
                                format!("yukon-propose-op-{ix}"),
                                "Attach Attribution & Propose",
                                Btn::Primary,
                                on_op(Self::propose_staged_op),
                            ));
                        }
                        if op.phase == YukonOpPhase::PendingOwnerApproval {
                            bar = bar.child(btn(
                                format!("yukon-approve-op-{ix}"),
                                "Approve Locally (ApprovalBindingV3)",
                                Btn::Primary,
                                !confirmed || !online,
                                on_op(Self::approve_pending_op),
                            ));
                        }
                        if op.phase.is_dispatched_or_later() {
                            let receipts = receipts.clone();
                            let cb = cx.listener(move |this, _, _, cx| {
                                this.reconcile_op(op_id, &receipts, cx)
                            });
                            bar = bar.child(act_btn(
                                format!("yukon-reconcile-op-{ix}"),
                                "Reconcile Against History",
                                Btn::Primary,
                                cb,
                            ));
                        }
                        if op.phase == YukonOpPhase::NeedsAttention {
                            bar = bar.child(act_btn(
                                format!("yukon-resolve-op-{ix}"),
                                "Mark Verified Manually",
                                Btn::Ghost,
                                on_op(Self::resolve_attention_op),
                            ));
                        }
                        if !op.phase.is_dispatched_or_later() && op.phase != YukonOpPhase::Withdrawn
                        {
                            bar = bar.child(act_btn(
                                format!("yukon-withdraw-op-{ix}"),
                                "Withdraw",
                                Btn::Ghost,
                                on_op(Self::withdraw_op),
                            ));
                        }
                        bar
                    });
                op_rows.push(actions.into_any_element());
            }
        }
        body = body.child(action_group(
            "yukon-submission-ops",
            "Staged Candidates & Owner Approval Queue",
            Some(
                "At-most-once dispatch locks; never auto-retries ambiguous network attempts."
                    .into(),
            ),
            op_rows,
            cx,
        ));

        // Public History Receipts
        let receipt_rows: Vec<AnyElement> = if submissions.is_empty() {
            vec![kv_sub(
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
        body = body.child(action_group(
            "yukon-public-receipts",
            "Public Track Submission History (Read-Only)",
            Some("Decoded directly via cloak_core::yukon::decode_history_bytes.".into()),
            receipt_rows,
            cx,
        ));
        body.into_any_element()
    }

    fn render_settings_tab(&self, sess: &AppSession, cx: &mut Context<Self>) -> AnyElement {
        let tor_live = self.live_tor_proxy(sess);
        let routes = [
            ("yukon-tor-off", "Direct HTTPS", false),
            ("yukon-tor-on", "Via Managed Tor", true),
        ]
        .into_iter()
        .map(|(id, label, via_tor)| {
            choice_btn(
                id,
                label,
                self.via_tor == via_tor,
                cx.listener(move |this, _, _, cx| {
                    if this.via_tor != via_tor {
                        this.via_tor = via_tor;
                        this.cancel_active_fetch();
                        cx.notify();
                    }
                }),
            )
        });
        let posture_label = match sess.security_profile {
            SecurityProfile::LocalOnly => "Local only (network paused)",
            SecurityProfile::AnonCloud => "Anonymous Cloud (public Yukon reads paused)",
            SecurityProfile::PrivateCloud => pick(
                sess.offline_session_enforced,
                "Offline Session active",
                "Cloud allowed",
            ),
        };
        col()
            .child(action_group(
                "yukon-settings-transport",
                "Yukon Transport & Privacy Controls",
                Some("Public catalog/history reads follow Settings security posture and optional managed Tor.".into()),
                [
                    kv_sub("Global Security Posture", posture_label, format!("Epoch {}", sess.policy_epoch), cx),
                    row_sub(
                        "Route Public Yukon Reads via Managed Tor",
                        match &tor_live {
                            Some(ep) => format!("Live managed Tor endpoint detected ({ep})."),
                            None => "Managed Tor is not running (never falls back to hardcoded port 9050).".into(),
                        },
                        h_flex().gap_1().children(routes),
                        cx,
                    ),
                    kv_sub(
                        "Offline Storage Summary",
                        format!(
                            "Catalog: {} · Histories: {} · Ledger: {} · Ops: {}",
                            self.cache
                                .catalog_fetched_at
                                .as_deref()
                                .unwrap_or("Not saved"),
                            self.cache.histories.len(),
                            self.ledger.len(),
                            self.ops.len()
                        ),
                        self.load_state.label(),
                        cx,
                    ),
                    action_row(
                        "Clear Saved Yukon Offline Cache",
                        "Removes cached tracks/histories and non-dispatched local ops. Preserves dispatched recovery locks.",
                        (
                            "yukon-clear-cache-btn",
                            pick(self.confirm_clear_armed, "Confirm Clear Cache", "Clear Saved Cache"),
                            if self.confirm_clear_armed {
                                Btn::Danger
                            } else {
                                Btn::Ghost
                            },
                            sess.locked,
                        ),
                        cx.listener(|this, _, _, cx| this.clear_saved_data(cx)),
                        cx,
                    ),
                ],
                cx,
            ))
            .into_any_element()
    }
}

impl Render for YukonPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let sync_badge = match (&self.live_synced_at, self.is_online_allowed(&sess)) {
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

        col()
            .id("yukon-workbench-panel")
            .child(section_sub(
                "Yukon Research Workbench",
                "Discovery, supervised local prep, and explicit owner-confirmed submission review.",
                cx,
            ))
            .child(
                wrap_bar()
                    .gap_1p5()
                    .child(privacy_pill(
                        format!("State: {}", ds.load_state.label()),
                        state_tone,
                        cx,
                    ))
                    .child(status_pill(sync_badge, NoticeTone::Neutral, cx))
                    .when_some(ds.selected.as_ref(), |bar, t| {
                        bar.child(status_pill(
                            format!("Track: {}", end_truncate(&t.title, 28)),
                            NoticeTone::InfoBlue,
                            cx,
                        ))
                    }),
            )
            .children(
                [
                    (&self.error, NoticeTone::ErrorRed),
                    (&self.partial_warning, NoticeTone::SecurityOrange),
                    (&self.notice, NoticeTone::InfoBlue),
                ]
                .into_iter()
                .filter_map(|(message, tone)| {
                    Some(notice_banner(tone, message.as_ref()?.clone(), None, cx))
                }),
            )
            .child(Self::choices(
                "yukon-subtabs",
                YukonSubTab::ITEMS,
                self.active_sub_tab,
                |this, tab| {
                    this.cancel_browse();
                    this.active_sub_tab = tab;
                    this.confirm_clear_armed = false;
                },
                cx,
            ))
            .child(sub_body)
    }
}

/// Builds a BreakUI preview cache strictly through the real `decode_catalog_bytes`,
/// `decode_history_bytes`, and `rank_leaderboard` pipeline (NEVER used in `BreakUiMode::Normal`).
fn build_break_ui_preview_cache(mode: BreakUiMode) -> YukonOfflineCache {
    let mut cache = YukonOfflineCache::default();
    let arm_id = Uuid::parse_str("7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6").expect("arm uuid");
    let eval_id = Uuid::parse_str("11111111-1111-1111-1111-111111111111").expect("eval uuid");
    let pareto_id = Uuid::parse_str("22222222-2222-2222-2222-222222222222").expect("pareto uuid");
    let pareto_eval = Uuid::parse_str("33333333-3333-3333-3333-333333333333").expect("peval uuid");
    let catalog_json = serde_json::json!({
        "benchmarks": [
            {
                "id": arm_id,
                "name": if mode == BreakUiMode::WorstCase {
                    "labinius-fast-arm-preview-with-very-long-unbreakable-benchmark-identifier"
                } else {
                    "labinius-fast-arm"
                },
                "status": "open",
                "hidden": false,
                "activeEvaluationId": eval_id,
                "mode": "scalar",
                "direction": "-",
                "currentBestScoreExact": "1.82",
                "editablePaths": ["solution-arm"]
            },
            {
                "id": pareto_id,
                "name": "kv-cache-pareto-preview",
                "status": "open",
                "hidden": false,
                "activeEvaluationId": pareto_eval,
                "mode": "pareto",
                "objectives": [
                    { "name": "Latency (ms)", "direction": "-" },
                    { "name": "Accuracy (%)", "direction": "+" }
                ],
                "editablePaths": ["solution"]
            }
        ]
    });
    let fetched_at = "2026-01-01T00:00:00Z".to_owned();
    let _ = decode_and_ingest_catalog_bytes(
        &mut cache,
        &serde_json::to_vec(&catalog_json).unwrap_or_default(),
        fetched_at.clone(),
    );
    let hist_arm = serde_json::json!({
        "submissions": [
            {
                "id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1",
                "benchmarkId": arm_id,
                "evaluationId": eval_id,
                "solverAccountId": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb1",
                "solverUsername": "preview-alice",
                "status": "accepted",
                "createdAt": "2026-01-01T00:01:00Z",
                "officialScoreExact": "2.45"
            },
            {
                "id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa2",
                "benchmarkId": arm_id,
                "evaluationId": eval_id,
                "solverAccountId": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb2",
                "solverUsername": "preview-bob",
                "status": "accepted",
                "promotionStatus": "promoted",
                "createdAt": "2026-01-01T00:02:00Z",
                "officialScoreExact": "1.82"
            }
        ]
    });
    let arm_eval_key = format!("{eval_id}:scalar:-");
    let _ = decode_and_ingest_history_bytes(
        &mut cache,
        arm_id,
        &arm_eval_key,
        &serde_json::to_vec(&hist_arm).unwrap_or_default(),
        fetched_at.clone(),
    );
    let hist_pareto = serde_json::json!({
        "submissions": [
            {
                "id": "cccccccc-cccc-cccc-cccc-ccccccccccc1",
                "benchmarkId": pareto_id,
                "evaluationId": pareto_eval,
                "solverAccountId": "dddddddd-dddd-dddd-dddd-ddddddddddd1",
                "solverUsername": "pareto-fast",
                "status": "accepted",
                "promotionStatus": "promoted",
                "createdAt": "2026-01-01T00:01:00Z",
                "objectiveScores": [1.4, 92.5]
            },
            {
                "id": "cccccccc-cccc-cccc-cccc-ccccccccccc2",
                "benchmarkId": pareto_id,
                "evaluationId": pareto_eval,
                "solverAccountId": "dddddddd-dddd-dddd-dddd-ddddddddddd2",
                "solverUsername": "pareto-accurate",
                "status": "accepted",
                "createdAt": "2026-01-01T00:02:00Z",
                "objectiveScores": [2.8, 97.1]
            },
            {
                "id": "cccccccc-cccc-cccc-cccc-ccccccccccc3",
                "benchmarkId": pareto_id,
                "evaluationId": pareto_eval,
                "solverAccountId": "dddddddd-dddd-dddd-dddd-ddddddddddd3",
                "solverUsername": "pareto-dominated",
                "status": "accepted",
                "createdAt": "2026-01-01T00:03:00Z",
                "objectiveScores": [3.5, 90.0]
            }
        ]
    });
    let pareto_eval_key = format!("{pareto_eval}:pareto:-+");
    let _ = decode_and_ingest_history_bytes(
        &mut cache,
        pareto_id,
        &pareto_eval_key,
        &serde_json::to_vec(&hist_pareto).unwrap_or_default(),
        fetched_at,
    );
    cache
}

fn receipt_row(receipt: &YukonReceipt, show_promotion: bool, cx: &App) -> AnyElement {
    let score = receipt.score.as_deref().unwrap_or("Unscored");
    let value = match receipt.promotion_status.as_deref() {
        Some(promo) if show_promotion && !promo.is_empty() => format!("{score} · {promo}"),
        _ => score.to_owned(),
    };
    let timestamp = receipt.created_at.as_deref().unwrap_or("timestamp unknown");
    kv_sub(
        format!("{} · {}", receipt.solver, receipt.decision),
        format!("Receipt {} · {timestamp}", receipt.id),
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
    wrap_bar()
        .justify_between()
        .child(div().text_xs().font_semibold().child(title.into()))
        .child(quiet_value(summary, cx))
}

fn parse_positive_ms_token(raw: &str) -> Result<f64, String> {
    let trimmed = raw.trim();
    match trimmed.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => Err(trimmed.to_owned()),
    }
}

fn parse_optional_positive_ms(raw: &str) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_positive_ms_token(trimmed).map(Some)
}

fn parse_trial_ms_tokens(raw: &str) -> Result<Vec<f64>, String> {
    raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|tok| !tok.is_empty())
        .map(parse_positive_ms_token)
        .collect()
}

/// Downsamples frontier progression points while ALWAYS preserving the selected receipt (if any),
/// the first point, the latest frontier record, and the final point in the timeline.
fn downsample_frontier_points<'a>(
    points: &[&'a YukonFrontierPoint],
    max_bars: usize,
    selected_receipt_id: Option<Uuid>,
) -> Vec<&'a YukonFrontierPoint> {
    if points.len() <= max_bars || max_bars == 0 {
        return points.to_vec();
    }
    let selected_idx = selected_receipt_id.and_then(|rid| points.iter().position(|p| p.id == rid));
    if max_bars == 1 {
        return selected_idx
            .map(|i| points[i])
            .or_else(|| points.iter().rev().find(|p| p.is_record).copied())
            .or_else(|| points.last().copied())
            .into_iter()
            .collect();
    }
    let last_idx = points.len() - 1;
    let latest_rec_idx = points.iter().rposition(|p| p.is_record);
    let mut keep = BTreeSet::new();
    for idx in [selected_idx, Some(last_idx), latest_rec_idx, Some(0)]
        .into_iter()
        .flatten()
    {
        if keep.len() >= max_bars {
            break;
        }
        keep.insert(idx);
    }
    // Prefer promoted & record points in reverse chronological order so recent milestones stay.
    for idx in (0..points.len()).rev() {
        if keep.len() >= max_bars {
            break;
        }
        if points[idx].promoted || points[idx].is_record {
            keep.insert(idx);
        }
    }
    // Fill remaining slots evenly across the timeline.
    if keep.len() < max_bars {
        let slots = max_bars - keep.len();
        for s in 1..=slots {
            let idx = (s * last_idx) / (slots + 1);
            keep.insert(idx);
        }
        for idx in (0..points.len()).rev() {
            if keep.len() >= max_bars {
                break;
            }
            keep.insert(idx);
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
    if !cx.has_global::<YukonUiGlobal>() {
        return;
    }
    if let Some(existing) = cx.global::<YukonUiGlobal>().windows.get(window_id).cloned() {
        existing.update(cx, |v, cx| v.on_break_ui_mode_changed(mode, cx));
    }
}

fn yukon_panel_entity(
    window_id: &str,
    service: DesktopService,
    session: Entity<AppSession>,
    workspace: WeakEntity<WorkspaceWindow>,
    work_view: WeakEntity<WorkWorkbenchView>,
    cx: &mut App,
) -> Entity<YukonPanelView> {
    if !cx.has_global::<YukonUiGlobal>() {
        cx.set_global(YukonUiGlobal::default());
    }
    if let Some(existing) = cx.global::<YukonUiGlobal>().windows.get(window_id).cloned() {
        return existing;
    }
    let wid = window_id.to_owned();
    let created =
        cx.new(|cx| YukonPanelView::new(wid.clone(), service, session, workspace, work_view, cx));
    cx.global_mut::<YukonUiGlobal>()
        .windows
        .insert(wid, created.clone());
    created
}

impl WorkWorkbenchView {
    pub(super) fn render_yukon_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        yukon_panel_entity(
            &self.window_id,
            self.service.clone(),
            self.session.clone(),
            self.workspace.clone(),
            cx.entity().downgrade(),
            cx,
        )
    }
}
