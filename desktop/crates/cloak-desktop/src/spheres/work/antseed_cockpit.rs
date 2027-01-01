//! Malibu-inspired Antseed Serving Cockpit (`Work -> Antseed`) and `Work -> Overview`
//! 28-day Serving Fleet & Activity/Utilization Heatmap, backed by `cloak-pack-p2p-serving`.

#[cfg(feature = "pack-p2p-serving")]
mod worker_backup;
#[cfg(feature = "pack-p2p-serving")]
mod x402_funding;

#[cfg(feature = "pack-p2p-serving")]
use super::pick;
#[cfg(feature = "pack-p2p-serving")]
use super::schema::{LiveLoadState, WorkTabId};
#[cfg(feature = "pack-p2p-serving")]
use super::shell::app_shell::{
    WorkAsyncSlot, WorkPosture, map_tone, render_view_blocks_with_slots,
};
#[cfg(all(test, feature = "pack-p2p-serving"))]
use super::state::AntseedHealthReadout;
#[cfg(feature = "pack-p2p-serving")]
use super::state::{Cx, WorkWorkbenchView};
#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::settings::SettingsAnchor;
#[cfg(feature = "pack-p2p-serving")]
use crate::state::{AppSession, GuardToken};
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::antseed_mcp::{
    AntseedColonyLedgerFile, WorkActivityHeatmapSnapshot, read_antseed_colony_ledger_readonly,
    read_work_activity_heatmap_readonly,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::colony_e2e::ColonyPlan;
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::colony_transport::AntseedTryAskOutcome;
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-p2p-serving")]
use cloak_desktop_service::{
    AntseedActionRequest, AntseedDesktopWalletSnapshot, AntseedRuntimeStatus,
};
#[cfg(feature = "pack-p2p-serving")]
pub(crate) use cloak_pack_p2p_serving::antseed::{
    AntseedBuyerProbeOutcome, AntseedSubTab, OVERVIEW_HEATMAP_DAYS, day_tip, empty_heatmap_28,
    probe_antseed_buyer_http, read_colony_join_file,
};
#[cfg(all(test, feature = "pack-p2p-serving"))]
pub(crate) use cloak_pack_p2p_serving::antseed::{
    classify_antseed_buyer_http_error, serving_posture_summary_from_health,
    verifier_cockpit_summary,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_pack_p2p_serving::antseed_view::{
    AntCmd, AntseedRuntimeView, AntseedViewInput, AntseedWalletView, SLOT_ANTS_AMOUNT_BAR,
    SLOT_COLONY_JOIN_INPUT, SLOT_COLONY_PAYOUT_INPUT, SLOT_HANDOFFS, SLOT_TRY_ASK_INPUT,
    SLOT_X402_TOPUP_BAR, antseed_overview_summary, build_antseed_cockpit_blocks, colony_hero_state,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination, CloudSubRoute, PrivateFundsSubRoute, WorkSubRoute,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_ui_kit::Btn::{self, Ghost, Primary};
#[cfg(feature = "pack-p2p-serving")]
use cloak_ui_kit::NoticeTone::LiveGreen;
#[cfg(feature = "pack-p2p-serving")]
use cloak_ui_kit::{
    BreakUiMode, Format, InputCap, NoticeTone, PageHeader, QrCard, QrMatrix, Row, StatusPill,
    UiSurface,
};
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::base::StyledExt as _;
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::component::input::{InputEvent, InputState};
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::prelude::FluentBuilder as _;
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::*;
#[cfg(feature = "pack-p2p-serving")]
use std::sync::Arc;
#[cfg(feature = "pack-p2p-serving")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "pack-p2p-serving")]
use std::time::{Duration, Instant};

#[cfg(feature = "pack-p2p-serving")]
const COCKPIT_TTL: Duration = Duration::from_secs(8);

#[cfg(feature = "pack-p2p-serving")]
#[derive(Default)]
pub(crate) struct AntseedCockpitState {
    pub ledger_slot: WorkAsyncSlot,
    pub ledger: LiveLoadState<AntseedColonyLedgerFile>,
    pub ledger_checked_at: Option<Instant>,
    pub heatmap_slot: WorkAsyncSlot,
    pub heatmap: LiveLoadState<WorkActivityHeatmapSnapshot>,
    pub heatmap_checked_at: Option<Instant>,
    pub buyer_probe: LiveLoadState<AntseedBuyerProbeOutcome>,
    pub runtime_slot: WorkAsyncSlot,
    pub runtime: LiveLoadState<AntseedRuntimeStatus>,
    pub runtime_checked_at: Option<Instant>,
    pub wallet_slot: WorkAsyncSlot,
    pub wallet: LiveLoadState<AntseedDesktopWalletSnapshot>,
    pub action_slot: WorkAsyncSlot,
    pub action_note: Option<(bool, String)>,
    pub last_payout_code: Option<String>,
    pub try_ask_slot: WorkAsyncSlot,
    pub join_picker_slot: WorkAsyncSlot,
    pub active_work_gen: u64,
    pub try_ask_outcome: Option<AntseedTryAskOutcome>,
    pub try_prompt_input: Option<Entity<InputState>>,
    pub colony_join_input: Option<Entity<InputState>>,
    pub payout_wallet_input: Option<Entity<InputState>>,
    pub ants_amount_input: Option<Entity<InputState>>,
    pub x402_amount_input: Option<Entity<InputState>>,
    pub selected_x402_wallet: Option<String>,
    pub funding_method: u8,
    pub deposit_qr_matrix: Option<std::sync::Arc<QrMatrix>>,
    pub deposit_qr_uri_cached: Option<String>,
    pub deposit_watch_slot: WorkAsyncSlot,
    pub deposit_watch: Option<cloak_core::antseed_x402::AntseedDepositWatchSnapshot>,
    pub last_console_url: Option<String>,
    pub last_x402_tx_url: Option<String>,
    pub show_diagnostics: bool,
    pub colony_setup_expanded: bool,
    pub use_advanced_open: bool,
}

#[cfg(feature = "pack-p2p-serving")]
impl AntseedCockpitState {
    pub(crate) fn cancel_in_flight(&mut self) {
        for s in [
            &mut self.ledger_slot,
            &mut self.heatmap_slot,
            &mut self.runtime_slot,
            &mut self.wallet_slot,
            &mut self.action_slot,
            &mut self.try_ask_slot,
            &mut self.join_picker_slot,
            &mut self.deposit_watch_slot,
        ] {
            s.cancel();
        }
    }

    pub(crate) fn on_posture_down(&mut self, locked: bool) {
        self.cancel_in_flight();
        self.buyer_probe = LiveLoadState::NotLoaded;
        (self.try_ask_outcome, self.action_note) = (None, None);
        if locked {
            self.show_diagnostics = false;
            self.colony_setup_expanded = false;
            self.use_advanced_open = false;
            self.funding_method = 0;
            self.deposit_qr_matrix = None;
            self.deposit_qr_uri_cached = None;
            self.deposit_watch = None;
            self.selected_x402_wallet = None;
            self.last_console_url = None;
            self.last_x402_tx_url = None;
            self.ledger = LiveLoadState::NotLoaded;
            self.heatmap = LiveLoadState::NotLoaded;
            self.runtime = LiveLoadState::NotLoaded;
            self.wallet = LiveLoadState::NotLoaded;
            (
                self.ledger_checked_at,
                self.heatmap_checked_at,
                self.runtime_checked_at,
            ) = (None, None, None);
            self.last_payout_code = None;
        }
    }
}

#[cfg(all(test, feature = "pack-p2p-serving"))]
pub(crate) fn serving_posture_summary(
    hro: &AntseedHealthReadout,
    net: bool,
    locked: bool,
) -> (&'static str, String) {
    serving_posture_summary_from_health(&hro.health, net, locked)
}

#[cfg(feature = "pack-p2p-serving")]
fn preview_colony_ledger(mode: BreakUiMode) -> Option<AntseedColonyLedgerFile> {
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    {
        if matches!(mode, BreakUiMode::Normal | BreakUiMode::Empty) {
            return None;
        }
        cloak_pack_p2p_serving::antseed::preview_colony_ledger(mode == BreakUiMode::WorstCase)
    }
    #[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
    {
        let _ = mode;
        None
    }
}

#[cfg(feature = "pack-p2p-serving")]
fn preview_overview_heatmap(mode: BreakUiMode) -> Option<WorkActivityHeatmapSnapshot> {
    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    {
        let tag = match mode {
            BreakUiMode::Normal => 0,
            BreakUiMode::Empty => 1,
            BreakUiMode::One => 2,
            _ => 3,
        };
        cloak_pack_p2p_serving::antseed::preview_overview_heatmap(tag)
    }
    #[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
    {
        let _ = mode;
        None
    }
}

#[cfg(feature = "pack-p2p-serving")]
fn cell_bg(lvl: u8, dark: bool, cx: &App) -> Hsla {
    if lvl == 0 {
        return cx.theme().background;
    }
    let a = match (lvl, dark) {
        (1, true) => 0.28,
        (1, false) => 0.22,
        (2, true) => 0.50,
        (2, false) => 0.44,
        (3, true) => 0.75,
        (3, false) => 0.70,
        _ => 1.0,
    };
    cx.theme().success.opacity(a)
}

#[cfg(feature = "pack-p2p-serving")]
fn read_inp(inp: &Option<Entity<InputState>>, cx: &App) -> String {
    inp.as_ref()
        .map(|e| e.read(cx).value().to_string())
        .unwrap_or_default()
}

#[cfg(feature = "pack-p2p-serving")]
impl WorkWorkbenchView {
    pub(crate) fn ensure_antseed_inputs_mounted(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut new_x402 = None;
        {
            let st = &mut self.local.antseed_cockpit;
            for (slot, ph, cap, is_x402) in [
                (
                    &mut st.try_prompt_input,
                    "Ask the local Antseed buyer a quick test prompt…",
                    4000usize,
                    false,
                ),
                (
                    &mut st.colony_join_input,
                    "Paste Colony Join flags or wss:// pool URL…",
                    4096,
                    false,
                ),
                (
                    &mut st.payout_wallet_input,
                    "0x… Base payout wallet address",
                    64,
                    false,
                ),
                (
                    &mut st.ants_amount_input,
                    "Amount (optional, e.g. 10.0)",
                    24,
                    false,
                ),
                (&mut st.x402_amount_input, "USD ($2–$500, e.g. 5)", 16, true),
            ] {
                if slot.is_none() {
                    let ent = cx.new(|cx| InputCap::capped_input(w, cx, ph, cap));
                    if is_x402 {
                        new_x402 = Some(ent.clone());
                    }
                    *slot = Some(ent);
                }
            }
        }
        if let Some(inp) = new_x402 {
            cx.subscribe(&inp, |t, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    t.sync_antseed_dynamic_qr(cx);
                    cx.notify();
                }
            })
            .detach();
        }
    }

    fn reconcile_antseed_work_gen(&mut self) {
        let cur = self.fetch_token.generation;
        if self.local.antseed_cockpit.active_work_gen != cur {
            self.local.antseed_cockpit.cancel_in_flight();
            self.local.antseed_cockpit.active_work_gen = cur;
        }
    }

    fn begin_antseed_slot(
        &mut self,
        slot_fn: fn(&mut AntseedCockpitState) -> &mut WorkAsyncSlot,
        (ttl, force, locked): (Option<Instant>, bool, Option<bool>),
        cx: &App,
    ) -> Option<(u64, u64, GuardToken)> {
        self.reconcile_antseed_work_gen();
        if !self.is_visible || locked == Some(true) || self.break_ui_mode(cx) != BreakUiMode::Normal
        {
            return None;
        }
        let s = slot_fn(&mut self.local.antseed_cockpit);
        if !force && (s.is_active() || ttl.is_some_and(|t| t.elapsed() < COCKPIT_TTL)) {
            return None;
        }
        let (work_gen, gid) = (self.fetch_token.generation, s.cancel());
        let initial = self.work_guard(gid, false, cx)?;
        let live = self.service.snapshot().is_ok_and(|snap| {
            WorkPosture::from_snapshot(&snap) == WorkPosture::from_session(self.session.read(cx))
        });
        live.then_some((work_gen, gid, initial))
    }

    fn finish_antseed_slot(
        &mut self,
        slot_fn: fn(&mut AntseedCockpitState) -> &mut WorkAsyncSlot,
        (work_gen, gid, initial): (u64, u64, GuardToken),
        cx: &mut Cx,
    ) -> bool {
        let slot = slot_fn(&mut self.local.antseed_cockpit);
        if slot.gen_id != gid {
            return false;
        }
        slot.finish();
        let valid = self.fetch_token.generation == work_gen
            && self.work_guard(gid, false, cx) == Some(initial)
            && self.service.snapshot().is_ok_and(|snap| {
                WorkPosture::from_snapshot(&snap)
                    == WorkPosture::from_session(self.session.read(cx))
            });
        if !valid {
            cx.notify();
        }
        valid
    }

    fn spawn_slot<T: Send + 'static>(
        &mut self,
        slot_fn: fn(&mut AntseedCockpitState) -> &mut WorkAsyncSlot,
        gate: (Option<Instant>, bool, Option<bool>),
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        let Some(token) = self.begin_antseed_slot(slot_fn, gate, cx) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let join = self
            .service
            .runtime_bridge()
            .handle()
            .spawn_blocking(move || (!flag.load(Ordering::Acquire)).then(work));
        let abort = join.abort_handle();
        let s = slot_fn(&mut self.local.antseed_cockpit);
        s.busy = true;
        s.abort.arm(move || {
            cancel.store(true, Ordering::Release);
            abort.abort();
        });
        s.task = Some(cx.spawn(async move |weak, cx| {
            let out = join.await.ok().flatten();
            let _ = weak.update(cx, |t, cx| {
                if t.finish_antseed_slot(slot_fn, token, cx) {
                    if let Some(v) = out {
                        apply(t, v, cx);
                    }
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn refresh_antseed_runtime_async(
        &mut self,
        s: &AppSession,
        force: bool,
        probe: bool,
        cx: &mut Cx,
    ) {
        let (svc, at) = (
            self.service.clone(),
            self.local.antseed_cockpit.runtime_checked_at,
        );
        self.spawn_slot(
            |c| &mut c.runtime_slot,
            (at, force, Some(s.locked)),
            move || svc.antseed_sync_runtime_health(probe),
            |t, rt, _| {
                if let Some(c) = rt.colony.last_payout_code.clone() {
                    t.local.antseed_cockpit.last_payout_code = Some(c);
                }
                t.local.antseed_cockpit.runtime = LiveLoadState::Loaded(rt);
                t.local.antseed_cockpit.runtime_checked_at = Some(Instant::now());
            },
            cx,
        );
    }

    pub(crate) fn run_antseed_try_ask(&mut self, cx: &mut Cx) {
        let locked = self.session.read(cx).locked;
        if !self.is_visible || locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let prompt = read_inp(&self.local.antseed_cockpit.try_prompt_input, cx);
        let model = self
            .antseed_nav()
            .selected_offer
            .map(|o| o.route.unwrap_or(o.model_id))
            .or_else(|| match &self.local.antseed_cockpit.buyer_probe {
                LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready { model_ids, .. }) => {
                    model_ids.first().cloned()
                }
                _ => None,
            })
            .unwrap_or_default();
        let (svc, req_v) = (self.service.clone(), self.local.antseed_require_verifier);
        self.local.antseed_cockpit.try_ask_outcome = None;
        self.spawn_slot(
            |c| &mut c.try_ask_slot,
            (None, true, Some(locked)),
            move || svc.antseed_try_ask(&model, &prompt, req_v),
            move |t, res, cx| match res {
                Ok(out) => {
                    if let AntseedTryAskOutcome::VerifierMismatch { ref pinned, .. } = out
                        && let Some(p) = pinned.clone()
                    {
                        t.local.antseed_confirming_repair = Some(p);
                    }
                    t.local.antseed_cockpit.try_ask_outcome = Some(out);
                }
                Err(detail) => {
                    t.local.antseed_cockpit.try_ask_outcome =
                        Some(AntseedTryAskOutcome::Failed { detail });
                    let live = t.session.read(cx).clone();
                    t.refresh_antseed_runtime_async(&live, true, false, cx);
                }
            },
            cx,
        );
        cx.notify();
    }

    fn apply_colony_plan_result(&mut self, res: Result<String, String>, cx: &mut Cx) {
        match res {
            Ok(msg) => {
                self.local.antseed_cockpit.action_note = Some((true, msg));
                let s = self.session.read(cx).clone();
                self.refresh_antseed_runtime_async(&s, true, false, cx);
            }
            Err(e) => self.local.antseed_cockpit.action_note = Some((false, e)),
        }
        cx.notify();
    }

    fn import_join(&mut self, raw: &str, name: Option<String>, cx: &mut Cx) {
        let res = self.service.antseed_colony_import_join(raw).map(|p| {
            let svc = p.service.trim();
            name.map_or_else(
                || {
                    let tag = if svc.is_empty() {
                        "pool ready (pick model)"
                    } else {
                        svc
                    };
                    format!(
                        "Imported Colony join plan ({tag} · {}).",
                        ColonyPlan::normalized_pool_url(&p.pool)
                    )
                },
                |n| {
                    if svc.is_empty() {
                        format!("Imported {n}. Select a pool service or local model next.")
                    } else {
                        format!("Imported {n} (service: {svc}).")
                    }
                },
            )
        });
        self.apply_colony_plan_result(res, cx);
    }

    pub(crate) fn apply_colony_join_input(&mut self, cx: &mut Cx) {
        let raw = read_inp(&self.local.antseed_cockpit.colony_join_input, cx);
        self.import_join(&raw, None, cx);
    }

    pub(crate) fn pick_colony_join_file(&mut self, cx: &mut Cx) {
        if self.active_tab != WorkTabId::Antseed {
            return;
        }
        let gate = (None, true, Some(self.session.read(cx).locked));
        let Some(token) = self.begin_antseed_slot(|c| &mut c.join_picker_slot, gate, cx) else {
            return;
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Antseed Colony Join (.command or .zip) file".into()),
        });
        let slot = &mut self.local.antseed_cockpit.join_picker_slot;
        slot.busy = true;
        slot.task = Some(cx.spawn(async move |weak, cx| {
            let picked = rx.await;
            let _ = weak.update(cx, |t, cx| {
                if !t.finish_antseed_slot(|c| &mut c.join_picker_slot, token, cx) {
                    return;
                }
                let Ok(Ok(paths)) = picked else {
                    let msg = "Could not open the file picker. Try again.".into();
                    t.local.antseed_cockpit.action_note = Some((false, msg));
                    return cx.notify();
                };
                if let Some(path) = paths.and_then(|p| p.into_iter().next()) {
                    t.spawn_slot(
                        |c| &mut c.join_picker_slot,
                        (None, true, None),
                        move || read_colony_join_file(&path),
                        |t, res, cx| match res {
                            Ok((body, name)) => {
                                t.import_join(&body, Some(name), cx);
                            }
                            Err(msg) => t.local.antseed_cockpit.action_note = Some((false, msg)),
                        },
                        cx,
                    );
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn update_colony_plan_quick(
        &mut self,
        f: impl FnOnce(&mut ColonyPlan),
        cx: &mut Cx,
    ) {
        let mut plan = self
            .local
            .antseed_cockpit
            .runtime
            .loaded()
            .map(|r| r.colony.plan.clone())
            .unwrap_or_default();
        f(&mut plan);
        let res = self
            .service
            .antseed_colony_save_plan(plan)
            .map(|_| "Updated Colony serving plan.".into());
        self.apply_colony_plan_result(res, cx);
    }

    pub(crate) fn refresh_antseed_cockpit_async(
        &mut self,
        s: &AppSession,
        force: bool,
        cx: &mut Cx,
    ) {
        self.reconcile_antseed_work_gen();
        self.refresh_antseed_runtime_async(s, force, force, cx);
        let Some(dir) = self.data_dir() else { return };
        let at = self.local.antseed_cockpit.ledger_checked_at;
        self.spawn_slot(
            |c| &mut c.ledger_slot,
            (at, force, Some(s.locked)),
            move || read_antseed_colony_ledger_readonly(&dir),
            |t, res, _| {
                t.local.antseed_cockpit.ledger = res.map_or_else(
                    |reason| LiveLoadState::Error { reason },
                    LiveLoadState::Loaded,
                );
                t.local.antseed_cockpit.ledger_checked_at = Some(Instant::now());
            },
            cx,
        );
    }

    pub(crate) fn refresh_overview_heatmap_async(
        &mut self,
        s: &AppSession,
        force: bool,
        cx: &mut Cx,
    ) {
        self.reconcile_antseed_work_gen();
        let Some(dir) = self.data_dir() else { return };
        let at = self.local.antseed_cockpit.heatmap_checked_at;
        self.spawn_slot(
            |c| &mut c.heatmap_slot,
            (at, force, Some(s.locked)),
            move || {
                read_work_activity_heatmap_readonly(&dir, chrono::Utc::now(), OVERVIEW_HEATMAP_DAYS)
            },
            |t, snap, _| {
                t.local.antseed_cockpit.heatmap = LiveLoadState::Loaded(snap);
                t.local.antseed_cockpit.heatmap_checked_at = Some(Instant::now());
            },
            cx,
        );
    }

    fn nav_to(&mut self, target: CloakDestination, w: &mut Window, cx: &mut Cx) {
        self.shell.navigate_with_return(
            "Work → Antseed",
            CloakDestination::Work {
                sub: WorkSubRoute::Antseed,
                item_id: None,
            },
            target,
            w,
            cx,
        );
    }

    fn effective_ledger(&self, s: &AppSession, cx: &App) -> AntseedColonyLedgerFile {
        if let Some(p) = preview_colony_ledger(self.break_ui_mode(cx)) {
            return p;
        }
        if s.locked {
            return AntseedColonyLedgerFile::default();
        }
        self.local
            .antseed_cockpit
            .ledger
            .loaded()
            .cloned()
            .unwrap_or_default()
    }

    fn wallet_positions(&self, s: &AppSession, cx: &App) -> usize {
        if s.locked {
            0
        } else {
            self.funds.read(cx).positions.len()
        }
    }

    fn exec_ant_cmd(&mut self, cmd: AntCmd, w: &mut Window, cx: &mut Cx) {
        match cmd {
            AntCmd::Tab(t) => self.set_antseed_sub_tab(t, w, cx),
            AntCmd::ToggleFeedTor => {
                self.invalidate_in_flight();
                self.local.antseed_via_tor = !self.local.antseed_via_tor;
                self.local.antseed_market_note = None;
                cx.notify();
            }
            AntCmd::RefreshMarket => self.refresh_antseed_market(cx),
            AntCmd::OpenTorSettings => self.open_global_settings(SettingsAnchor::Tor, w, cx),
            AntCmd::SetFreeOnly(free) => {
                self.antseed_nav_mut().free_only = free;
                cx.notify();
            }
            AntCmd::SetSort(sort) => {
                self.antseed_nav_mut().sort = sort;
                cx.notify();
            }
            AntCmd::UseOffer(o) => self.select_antseed_offer_for_use(o, cx),
            AntCmd::CheckBuyer => self.probe_antseed_buyer(cx),
            AntCmd::ToggleRequireVerifier => {
                self.local.antseed_require_verifier = !self.local.antseed_require_verifier;
                self.local.antseed_cockpit.try_ask_outcome = None;
                self.local.antseed_confirming_repair = None;
                if self.local.antseed_require_verifier {
                    let s = self.session.read(cx).clone();
                    self.refresh_antseed_runtime_async(&s, true, false, cx);
                }
                cx.notify();
            }
            AntCmd::OpenRepair(pin) => {
                self.local.antseed_confirming_repair = Some(pin);
                cx.notify();
            }
            AntCmd::CancelRepair => {
                self.local.antseed_confirming_repair = None;
                cx.notify();
            }
            AntCmd::ConfirmRepair => self.execute_antseed_verifier_repair(cx),
            AntCmd::LoadWallet => self.load_antseed_wallet_async(cx),
            AntCmd::BrowseFree => self.browse_free_antseed_offers(w, cx),
            AntCmd::PickJoinFile => self.pick_colony_join_file(cx),
            AntCmd::BindLocalModel(id) => self.update_colony_plan_quick(
                move |p| {
                    if p.local_base_url.trim().is_empty() {
                        p.local_base_url = "http://127.0.0.1:11434".into();
                    }
                    p.model_id = id;
                },
                cx,
            ),
            AntCmd::SetFreeQuota(r) => self.update_colony_plan_quick(|p| p.free_per_hour = r, cx),
            AntCmd::ProvisionColonyWorker => self.prompt_colony_worker_backup(w, cx, None),
            AntCmd::OpenColonyRecovery => self.open_worker_recovery(w, cx),
            AntCmd::ToggleColonySetup => {
                self.local.antseed_cockpit.colony_setup_expanded =
                    !self.local.antseed_cockpit.colony_setup_expanded;
                cx.notify();
            }
            AntCmd::ToggleUseAdvanced => {
                self.local.antseed_cockpit.use_advanced_open =
                    !self.local.antseed_cockpit.use_advanced_open;
                cx.notify();
            }
            AntCmd::PlainAct(a @ ("colony_start_paid" | "colony_start")) => self
                .ensure_colony_worker_then_run(
                    AntseedActionRequest {
                        action: a.into(),
                        ..Default::default()
                    },
                    w,
                    cx,
                ),
            AntCmd::PlainAct(a) => self.run_antseed_owner_action(
                AntseedActionRequest {
                    action: a.into(),
                    ..Default::default()
                },
                cx,
            ),
            AntCmd::BuyerStart(require_verifier) => self.run_antseed_owner_action(
                AntseedActionRequest {
                    action: "buyer_start".into(),
                    require_verifier,
                    ..Default::default()
                },
                cx,
            ),
            AntCmd::WithAmount(a) => self.run_antseed_owner_action(
                AntseedActionRequest {
                    action: a.into(),
                    amount_usdc: Some(read_inp(&self.local.antseed_cockpit.ants_amount_input, cx))
                        .filter(|s| !s.trim().is_empty()),
                    ..Default::default()
                },
                cx,
            ),
            AntCmd::CopyPayout(code) => {
                cx.write_to_clipboard(ClipboardItem::new_string(code));
                self.local.antseed_cockpit.action_note =
                    Some((true, "Copied antseed-link payout code to clipboard.".into()));
                cx.notify();
            }
            AntCmd::CopyCliInstall(cmd) => {
                cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                self.local.antseed_cockpit.action_note =
                    Some((true, format!("Copied `{cmd}` to clipboard.")));
                cx.notify();
            }
            AntCmd::CopyText(label, val) => {
                cx.write_to_clipboard(ClipboardItem::new_string(val));
                self.local.antseed_cockpit.action_note =
                    Some((true, format!("Copied {label} to clipboard.")));
                cx.notify();
            }
            AntCmd::SetFundingMethod(method) => {
                self.set_antseed_funding_method(method, cx);
            }
            AntCmd::SelectX402Wallet(kind) => {
                self.local.antseed_cockpit.selected_x402_wallet = Some(kind);
                if self.break_ui_mode(cx) == BreakUiMode::Normal {
                    self.load_antseed_wallet_async(cx);
                }
                cx.notify();
            }
            AntCmd::OpenPrivateFunds => self.nav_to(
                CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Overview,
                },
                w,
                cx,
            ),
            AntCmd::RefreshRuntime => {
                let live = self.session.read(cx).clone();
                self.local.antseed_cockpit.action_note = None;
                self.refresh_antseed_runtime_async(&live, true, true, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn render_overview_heatmap(
        &self,
        s: &AppSession,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let dark = cx.theme().is_dark();
        let map = preview_overview_heatmap(self.break_ui_mode(cx)).unwrap_or_else(|| {
            if s.locked {
                empty_heatmap_28()
            } else {
                self.local
                    .antseed_cockpit
                    .heatmap
                    .loaded()
                    .cloned()
                    .unwrap_or_else(empty_heatmap_28)
            }
        });
        let (ant, db, mal) = (
            self.is_work_tab_live_running(WorkTabId::Antseed, s, cx),
            self.is_work_tab_live_running(WorkTabId::Darkbloom, s, cx),
            self.is_work_tab_live_running(WorkTabId::Malibu, s, cx),
        );
        let has_activity = !s.locked && map.total_events > 0;
        let running: Vec<_> = [
            (
                "work-fleet-open-antseed",
                "Antseed Colony",
                ant,
                WorkTabId::Antseed,
            ),
            (
                "work-fleet-open-darkbloom",
                "Darkbloom",
                db,
                WorkTabId::Darkbloom,
            ),
            ("work-fleet-open-malibu", "Malibu", mal, WorkTabId::Malibu),
        ]
        .into_iter()
        .filter(|(_, _, run, _)| *run)
        .map(|(id, name, _, tab)| {
            let txt = v_flex()
                .min_w_0()
                .child(div().text_xs().font_medium().truncate().child(name))
                .child(UiSurface::quiet("Running", cx));
            let open = Btn::act(
                id,
                "Open",
                Ghost,
                cx.listener(move |t, _, w, cx| t.select_tab(tab, w, cx)),
            );
            h_flex()
                .flex_1()
                .min_w(px(140.))
                .px_2p5()
                .py_1p5()
                .gap_2()
                .items_center()
                .justify_between()
                .rounded(px(8.))
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_1p5()
                        .items_center()
                        .child(StatusPill::dot(LiveGreen, 7., cx))
                        .child(txt),
                )
                .child(open)
        })
        .collect();
        if !has_activity && running.is_empty() {
            return None;
        }
        let title = if has_activity {
            "Recent Activity"
        } else {
            "Running Now"
        };
        let sum = if has_activity {
            format!(
                "{} active · {} recorded",
                Format::plural(map.active_days, "day", "days"),
                Format::thousands(u64::from(map.total_events)),
            )
        } else {
            Format::plural(running.len(), "active service", "active services")
        };
        let mut header = PageHeader::new(title).compact().subtitle(sum);
        if has_activity {
            let legend = h_flex()
                .gap_1()
                .items_center()
                .flex_shrink_0()
                .child(UiSurface::quiet("Less", cx))
                .children((0u8..=4).map(|l| {
                    div()
                        .size(px(10.))
                        .rounded(px(2.))
                        .bg(cell_bg(l, dark, cx))
                        .border_1()
                        .border_color(cx.theme().border)
                }))
                .child(UiSurface::quiet("More", cx));
            header = header.right(legend);
        }
        let mut card = UiSurface::card("work-overview-heatmap", cx)
            .role(Role::Region)
            .aria_label(title)
            .child(header.render(cx));
        if !running.is_empty() {
            card = card.child(
                h_flex()
                    .id("work-overview-serving-fleet")
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .flex_wrap()
                    .children(running),
            );
        }
        if has_activity {
            let wks = ["3w ago", "2w ago", "Last wk", "This wk"];
            let grid = map.days.chunks(7).enumerate().map(|(w_ix, ch)| {
                let cells = ch.iter().enumerate().map(|(d_ix, d)| {
                    let tip = day_tip(d);
                    div()
                        .id(format!("work-heatmap-day-{}", w_ix * 7 + d_ix))
                        .flex_1()
                        .h(px(16.))
                        .min_w(px(10.))
                        .rounded(px(3.))
                        .bg(cell_bg(d.level, dark, cx))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(d.level > 0, |cell| {
                            let ink = if d.level > 2 {
                                cx.theme().success_foreground
                            } else {
                                cx.theme().foreground
                            };
                            cell.child(
                                div()
                                    .rounded_full()
                                    .h(px(3.))
                                    .w(px(2. * f32::from(d.level)))
                                    .bg(ink),
                            )
                        })
                        .border_1()
                        .border_color(cx.theme().border)
                        .role(Role::Status)
                        .aria_label(tip.clone())
                        .tooltip(UiSurface::hint(tip))
                        .test_support()
                });
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .w(px(44.))
                            .flex_shrink_0()
                            .child(UiSurface::quiet(wks.get(w_ix).copied().unwrap_or(""), cx)),
                    )
                    .children(cells)
            });
            card = card.child(
                v_flex()
                    .id("work-overview-heatmap-grid")
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .children(grid),
            );
        }
        Some(card.test_support().into_any_element())
    }

    fn render_handoffs(&self, view: &AntseedViewInput<'_>, wpos: usize, cx: &Cx) -> AnyElement {
        let (status, tone, chips) = antseed_overview_summary(view);
        let tone = map_tone(tone);
        let hero = colony_hero_state(view);
        let lbl = |b: &str, n: usize, s: &str| {
            if n > 0 {
                format!("{b} ({n}{s})")
            } else {
                b.to_owned()
            }
        };
        let (pend, funds) = if view.locked {
            (0, 0)
        } else {
            (view.hro.pending_proposals, wpos)
        };
        let navs = [
            (
                "antseed-handoff-agent",
                lbl("Agents", pend, " pending"),
                CloakDestination::Apps {
                    sub: AppsSubRoute::AgentHome,
                },
            ),
            (
                "antseed-handoff-wallet",
                lbl("Money", funds, ""),
                CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Overview,
                },
            ),
        ]
        .map(|(id, txt, dst)| {
            Btn::act(
                id,
                txt,
                Ghost,
                cx.listener(move |t, _, w, cx| t.nav_to(dst.clone(), w, cx)),
            )
        });
        let actions = UiSurface::row_wrap()
            .child(Btn::v_win_act(
                "antseed-handoff-models",
                lbl("Local Models", view.installed_models, ""),
                Ghost,
                Self::open_local_models_from_antseed,
                cx,
            ))
            .children(navs)
            .child(
                Btn::toggle(
                    "antseed-diagnostics-toggle",
                    pick(view.show_diagnostics, "Hide details", "Details"),
                    view.show_diagnostics,
                    cx.listener(|t, _, _, cx| {
                        t.local.antseed_cockpit.show_diagnostics =
                            !t.local.antseed_cockpit.show_diagnostics;
                        cx.notify();
                    }),
                )
                .tooltip("Show runtime health, privacy boundary, and MCP tools"),
            );
        let toggle_act = hero.toggle_action;
        let switch_el = Row::new("Active Colony Serving")
            .subtitle(hero.subtitle)
            .help(hero.help)
            .trailing(UiSurface::switch_with_tip(
                ("antseed-colony-active-switch", hero.checked, hero.disabled),
                "Active Colony Serving",
                hero.disabled_reason.map(Into::into),
                cx.listener(move |t, _: &bool, w, cx| {
                    t.exec_ant_cmd(AntCmd::PlainAct(toggle_act), w, cx)
                }),
            ))
            .render(cx);
        let mut top_left = UiSurface::row_wrap()
            .items_center()
            .child(StatusPill::label(status, tone, cx));
        if hero.running {
            let (id, txt, act) = if hero.paused {
                ("antseed-colony-resume", "Resume", "colony_resume")
            } else {
                ("antseed-colony-pause", "Pause", "colony_pause")
            };
            top_left = top_left.child(Btn::with_disabled_reason(
                Btn::of(
                    id,
                    txt,
                    pick(hero.paused, Primary, Ghost),
                    hero.pause_disabled,
                    cx.listener(move |t, _, w, cx| t.exec_ant_cmd(AntCmd::PlainAct(act), w, cx)),
                ),
                hero.pause_disabled,
                hero.pause_disabled_reason,
            ));
        }
        let show_hero_switch = view.nav.active_sub_tab == AntseedSubTab::Colony || hero.running;
        let mut card = UiSurface::card("antseed-desktop-handoffs", cx)
            .role(Role::Region)
            .aria_label("Antseed Overview")
            .child(
                UiSurface::bar()
                    .id("antseed-handoffs-bar")
                    .justify_between()
                    .child(top_left)
                    .child(actions),
            );
        if show_hero_switch {
            card = card.child(
                div()
                    .w_full()
                    .rounded(px(8.))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(switch_el),
            );
        }
        card.child(UiSurface::kv_inline_chips_tips(chips, cx))
            .test_support()
            .into_any_element()
    }

    pub(crate) fn render_antseed_cockpit(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let (nav, hro, ledger) = (
            self.antseed_nav(),
            self.read_only_antseed_health(s),
            self.effective_ledger(s, cx),
        );
        let mkt = self.read_only_antseed_offers(s, &nav, cx);
        let (installed_models, first_id) = {
            let ms = &self.host_readonly.read(cx).host.local_models;
            (
                ms.iter().filter(|m| m.installed).count(),
                ms.iter().find(|m| m.installed).map(|m| m.id.clone()),
            )
        };
        let wpos = self.wallet_positions(s, cx);
        let ck = &self.local.antseed_cockpit;
        let preview = x402_funding::preview_use_bundle(self.break_ui_mode(cx));
        let rt = preview.runtime.as_ref().or_else(|| ck.runtime.loaded());
        let w_eff = preview.wallet.as_ref().or_else(|| ck.wallet.loaded());
        let try_eff = preview.try_ask.as_ref().or(ck.try_ask_outcome.as_ref());
        let watch_eff = preview
            .wallet
            .as_ref()
            .and_then(|w| w.deposit_watch.as_ref())
            .or(ck.deposit_watch.as_ref())
            .or_else(|| w_eff.and_then(|w| w.deposit_watch.as_ref()));
        let busy = ck.action_slot.is_active();
        let tbusy = ck.try_ask_slot.is_active();
        let view_input = AntseedViewInput {
            locked: s.locked,
            net_ok: self.is_network_allowed(s),
            net_profile: !s.offline_session_enforced
                && s.security_profile != SecurityProfile::LocalOnly,
            os_name: self.service.platform_capabilities().os,
            show_diagnostics: ck.show_diagnostics,
            colony_setup_expanded: ck.colony_setup_expanded,
            use_advanced_open: ck.use_advanced_open,
            funding_method: ck.funding_method,
            selected_x402_wallet: ck.selected_x402_wallet.as_deref(),
            via_tor: self.antseed_via_tor(s),
            tor_required: s.security_profile == SecurityProfile::AnonCloud,
            tor_available: s.tor_available,
            require_verifier: self.local.antseed_require_verifier,
            refresh_busy: self.refresh_busy,
            market_allowed: self.antseed_market_allowed(s),
            action_busy: busy,
            runtime_busy: ck.runtime_slot.is_active(),
            try_ask_busy: tbusy,
            wallet_busy: ck.wallet_slot.is_active(),
            installed_models,
            first_installed_model_id: first_id.as_deref(),
            nav: &nav,
            hro: &hro,
            mkt: &mkt,
            ledger: &ledger,
            runtime: rt.map(|r| AntseedRuntimeView {
                colony_phase: &r.colony.phase,
                colony_plan_ready: r.colony.plan_ready,
                colony_worker_ready: r.colony_worker_ready,
                colony_worker_address: r.colony.worker_address.as_deref(),
                colony_memory_lease_bytes: r.colony.memory_lease_bytes,
                colony_last_message: r.colony.last_message.as_deref(),
                colony_free_limit_needed: r.colony.free_limit_needed,
                colony_pool_verified: r.colony.pool_contract_verified,
                colony_plan: &r.colony.plan,
                cli_ok: r.cli.cli_installed && r.cli.node_meets_minimum && r.cli.cli_meets_minimum,
                cli_node_version: r.cli.node_version.as_deref(),
                cli_version: r.cli.cli_version.as_deref(),
                cli_install_hint: &r.cli.install_hint,
                buyer_owned: r.buyer_owned,
                buyer_require_verifier: r.buyer_require_verifier,
                buyer_state: &r.buyer_state,
                seller_owned: r.seller_owned,
                seller_state: &r.seller_state,
                gateway_owned: r.gateway_owned,
                gateway_state: &r.gateway_state,
                gateway_key_configured: r.gateway_key_configured,
                gateway_key_hint: r.gateway_key_hint.as_deref(),
                pending_x402_topup: r.pending_x402_topup.as_ref(),
                cloak_evm_wallets: &r.cloak_evm_wallets,
            }),
            wallet: w_eff.map(|w| AntseedWalletView {
                error: w.error.as_deref(),
                wallet_address: w.wallet_address.as_deref(),
                usdc_balance: w.usdc_balance.as_deref(),
                deposits_available: w.deposits_available.as_deref(),
                deposits_reserved: w.deposits_reserved.as_deref(),
                eth_gas_balance: w.eth_gas_balance.as_deref(),
                deposit_summary: w.deposit_summary.as_deref(),
                deposit_qr_uri: w.deposit_qr_uri.as_deref(),
                gateway: w.gateway.as_ref(),
                cloak_evm_wallets: &w.cloak_evm_wallets,
                pending_x402_topup: w.pending_x402_topup.as_ref(),
                deposit_watch: watch_eff,
                ants_summary: w.ants_summary.as_deref(),
            }),
            buyer_probe: ck.buyer_probe.loaded(),
            buyer_probe_err: ck.buyer_probe.error(),
            try_ask_outcome: try_eff,
            action_note: ck.action_note.as_ref(),
            market_note: self.local.antseed_market_note.as_ref(),
            verifier_note: self.local.antseed_verifier_note.as_ref(),
            confirming_repair: self.local.antseed_confirming_repair.as_deref(),
            last_payout_code: ck.last_payout_code.as_deref(),
        };
        let dis = !view_input.net_ok || s.locked;
        let disabled = dis || self.refresh_busy || busy;
        let needs_v = view_input.require_verifier && !view_input.buyer_verified_launch();
        let blocks = build_antseed_cockpit_blocks(&view_input);
        let join_inp = ck.colony_join_input.clone();
        let payout_inp = ck.payout_wallet_input.clone();
        let try_inp = ck.try_prompt_input.clone();
        let ants_inp = ck.ants_amount_input.clone();
        let x402_inp = ck.x402_amount_input.clone();
        let funding_snap = x402_funding::X402SlotSnapshot::build(
            ck,
            rt,
            w_eff,
            watch_eff,
            &preview,
            (disabled, busy, s.locked),
        );
        let mut handoffs_opt = Some(self.render_handoffs(&view_input, wpos, cx));
        render_view_blocks_with_slots(
            blocks,
            Self::exec_ant_cmd,
            move |slot, cx| match slot {
                SLOT_HANDOFFS => handoffs_opt.take(),
                SLOT_COLONY_JOIN_INPUT => join_inp.as_ref().map(|inp| {
                    let b = Btn::view(
                        "antseed-colony-apply-join",
                        "Apply",
                        Ghost,
                        dis || busy,
                        Self::apply_colony_join_input,
                        cx,
                    );
                    UiSurface::input_bar("antseed-colony-join-input", Some(inp), b)
                        .into_any_element()
                }),
                SLOT_COLONY_PAYOUT_INPUT => payout_inp.as_ref().map(|inp| {
                    let b = Btn::v_win(
                        "antseed-colony-sign-payout",
                        "Sign Payout Link…",
                        Ghost,
                        dis || busy,
                        Self::sign_colony_payout,
                        cx,
                    );
                    UiSurface::input_bar("antseed-colony-payout-input", Some(inp), b)
                        .into_any_element()
                }),
                SLOT_TRY_ASK_INPUT => try_inp.as_ref().map(|inp| {
                    let ask = Btn::view(
                        "antseed-try-ask-send",
                        pick(tbusy, "Asking…", "Try / Ask Buyer"),
                        Primary,
                        disabled || tbusy || needs_v,
                        Self::run_antseed_try_ask,
                        cx,
                    );
                    UiSurface::input_bar("antseed-try-ask-input", Some(inp), ask).into_any_element()
                }),
                SLOT_ANTS_AMOUNT_BAR => ants_inp.as_ref().map(|inp| {
                    let btns = [
                        ("antseed-ants-stake-live", "Stake", "stake", Primary),
                        (
                            "antseed-ants-claim-live",
                            "Claim Rewards",
                            "claim_rewards",
                            Ghost,
                        ),
                        ("antseed-ants-extend-live", "Extend", "extend", Ghost),
                        ("antseed-ants-maxlock-live", "Max Lock", "max_lock", Ghost),
                        ("antseed-ants-withdraw-live", "Withdraw", "withdraw", Ghost),
                    ]
                    .map(|(id, lbl, act, kind)| {
                        Btn::of(
                            id,
                            lbl,
                            kind,
                            dis || busy,
                            cx.listener(move |t, _, w, cx| {
                                t.exec_ant_cmd(AntCmd::WithAmount(act), w, cx)
                            }),
                        )
                    });
                    UiSurface::bar()
                        .gap_1p5()
                        .child(UiSurface::flex_input(
                            "antseed-ants-amount-input",
                            130.,
                            inp,
                            dis || busy,
                        ))
                        .children(btns)
                        .into_any_element()
                }),
                SLOT_X402_TOPUP_BAR => x402_inp
                    .as_ref()
                    .map(|inp| Self::render_x402_funding_card(inp, &funding_snap, cx)),
                _ => None,
            },
            cx,
        )
    }
}

#[cfg(not(feature = "pack-p2p-serving"))]
mod disabled {
    use super::super::state::{Cx, WorkWorkbenchView};
    use crate::state::AppSession;
    use cloak_ui_kit::{EmptyState, UiSurface};
    use gpui_kit::*;

    #[derive(Default)]
    pub(crate) struct AntseedCockpitState;

    impl AntseedCockpitState {
        pub(crate) fn cancel_in_flight(&mut self) {}
        pub(crate) fn on_posture_down(&mut self, _locked: bool) {}
    }

    impl WorkWorkbenchView {
        pub(crate) fn ensure_antseed_inputs_mounted(&mut self, _w: &mut Window, _cx: &mut Cx) {}
        pub(crate) fn refresh_antseed_cockpit_async(
            &mut self,
            _s: &AppSession,
            _force: bool,
            _cx: &mut Cx,
        ) {
        }
        pub(crate) fn refresh_overview_heatmap_async(
            &mut self,
            _s: &AppSession,
            _force: bool,
            _cx: &mut Cx,
        ) {
        }
        pub(crate) fn render_overview_heatmap(
            &self,
            _s: &AppSession,
            _cx: &mut Cx,
        ) -> Option<AnyElement> {
            None
        }
        pub(crate) fn render_antseed_cockpit(&self, _s: &AppSession, cx: &mut Cx) -> Stateful<Div> {
            let _ = (
                self.local.antseed_via_tor,
                self.local.antseed_require_verifier,
            );
            UiSurface::col().id("antseed-pack-disabled").child(
                EmptyState::new(
                    "antseed-pack-disabled-empty",
                    "Antseed isn’t included in this build",
                    "Choose a version of Cloak with P2P Serving to use Antseed.",
                )
                .render(cx),
            )
        }
    }
}

#[cfg(not(feature = "pack-p2p-serving"))]
pub(crate) use disabled::AntseedCockpitState;

#[cfg(test)]
mod tests {
    use super::{
        AntseedBuyerProbeOutcome, AntseedCockpitState, classify_antseed_buyer_http_error,
        empty_heatmap_28, serving_posture_summary, verifier_cockpit_summary,
    };
    use crate::spheres::work::schema::LiveLoadState;
    use crate::spheres::work::state::AntseedHealthReadout;
    use cloak_core::antseed_mcp::{
        AntseedColonyLedgerFile, AntseedOperationalHealthSnapshot, AntseedVerifierStatus,
    };

    #[test]
    fn buyer_http_classifier_separates_verifier_mismatch_and_seller_rejection_from_offline() {
        let mismatch_text = b"Pinned peer 0c90 failed required verification (verifier not prepared: Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13 but version 0.1.14 is installed.)";
        assert_eq!(
            classify_antseed_buyer_http_error(502, mismatch_text),
            AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some("0.1.13".into()),
                installed: Some("0.1.14".into()),
                detail:
                    "Verifier version conflict: 0.1.14 installed, 0.1.13 required by @antseed/cli."
                        .into(),
            }
        );

        let mismatch_json = br#"{"error":{"message":"Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.15 but it is not installed."}}"#;
        assert_eq!(
            classify_antseed_buyer_http_error(503, mismatch_json),
            AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some("0.1.15".into()),
                installed: None,
                detail: "Pinned verifier @antseed/antseed-verifier@0.1.15 is not prepared yet."
                    .into(),
            }
        );

        let rejected = b"Pinned peer 0c90 failed required verification";
        assert_eq!(
            classify_antseed_buyer_http_error(502, rejected),
            AntseedBuyerProbeOutcome::VerificationFailed {
                detail: "Antseed couldn’t verify the selected seller.".into(),
            }
        );

        assert!(matches!(
            classify_antseed_buyer_http_error(503, b"service unavailable"),
            AntseedBuyerProbeOutcome::Offline { .. }
        ));
    }

    #[test]
    fn verifier_and_serving_posture_summaries_remain_honest() {
        let aligned = AntseedVerifierStatus {
            status: "aligned".into(),
            package: "@antseed/antseed-verifier".into(),
            pinned_version: Some("0.1.13".into()),
            installed_version: Some("0.1.13".into()),
            host_peer_version: None,
            plugins_dir: "/tmp".into(),
            repair_command: None,
            detail: None,
        };
        assert_eq!(verifier_cockpit_summary(Some(&aligned), true).0, "Prepared");

        let missing = AntseedVerifierStatus {
            status: "missing".into(),
            installed_version: None,
            ..aligned
        };
        assert_eq!(verifier_cockpit_summary(Some(&missing), true).0, "Required");
        assert_eq!(
            verifier_cockpit_summary(Some(&missing), false).0,
            "Not installed"
        );

        let hro = AntseedHealthReadout {
            health: AntseedOperationalHealthSnapshot {
                colony_phase: "sharing".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            serving_posture_summary(&hro, true, false).0,
            "Serving (E2EE)"
        );
        assert_eq!(serving_posture_summary(&hro, false, false).0, "Paused");
        assert_eq!(serving_posture_summary(&hro, true, true).0, "Locked");
    }

    #[test]
    fn cockpit_posture_down_wipes_sensitive_settlement_and_heatmap_on_lock() {
        let mut st = AntseedCockpitState {
            ledger: LiveLoadState::Loaded(AntseedColonyLedgerFile::default()),
            heatmap: LiveLoadState::Loaded(empty_heatmap_28()),
            buyer_probe: LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready {
                model_count: 2,
                model_ids: vec!["qwen3.5-9b".into()],
            }),
            ..Default::default()
        };
        st.on_posture_down(false);
        assert!(matches!(st.buyer_probe, LiveLoadState::NotLoaded));
        assert!(st.ledger.loaded().is_some());

        st.on_posture_down(true);
        assert!(matches!(st.ledger, LiveLoadState::NotLoaded));
        assert!(matches!(st.heatmap, LiveLoadState::NotLoaded));
    }
}
