//! Window-local IMD explorer, disclosure review and owner-approved Ethereum requests.

#[cfg(feature = "pack-work-markets")]
use super::pick;
#[cfg(feature = "pack-work-markets")]
use super::schema::WorkTabId;
#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, capped_field,
    render_view_blocks_with_slots, spawn_blocking_guarded, work_subview_visible,
};
use super::state::WorkWorkbenchView;
#[cfg(feature = "pack-work-markets")]
use crate::shared_shell::ShellHandle;
#[cfg(feature = "pack-work-markets")]
use crate::spheres::settings::SettingsAnchor;
#[cfg(feature = "pack-work-markets")]
use crate::spheres::shared_integration::{default_struct, open_external_url_confirm_dialog};
use crate::state::AppSession;
#[cfg(feature = "pack-work-markets")]
use crate::state::{CancelTask, CloakSphere, GuardToken, spawn_guarded};
#[cfg(feature = "pack-work-markets")]
use chrono::{DateTime, Utc};
#[cfg(feature = "pack-work-markets")]
use cloak_core::imd::{
    CachedImdSnapshot, ImdController, ImdDraftCheckReply, ImdInspectReply,
    eip712::{
        IMD_CANONICAL_PAY_TO, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, IMD_PERMIT2_CONTRACT,
        parse_nonzero_address, parse_u256_be, u256_is_unlimited_approval,
    },
    journal::{ImdTokenSpendPolicy, OrderAdmissionTrack as Adm},
    models::{ImdPageSection, ImdPageView, ImdRoute, ImdWatchEntry, parse_imd_lookup},
    paid_flow::{
        CLOAK_TESTED_MAX_GOAL_STEPS, ImdPreparedQuote, ImdProposalState, ImdRemotePreflightResult,
        ImdRequestProposal,
    },
    wallet::ImdOnChainWalletStatus,
};
#[cfg(feature = "pack-work-markets")]
use cloak_desktop_service::{
    DesktopService, ImdPermit2Input, ImdPreflightInput, ImdQuoteInput, ImdServiceSnapshot,
    ImdSpendPolicyInput, ImdSubmitQuoteInput, PresenceEvidence, ServiceError, imd_compare_atomic,
    imd_decimal_to_atomic_string,
};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::imd::{
    DEC, ImdOrderFilter as OrdFlt, ImdPreviewSeed, OUTPUTS, adm_text, build_preview_bundle,
    cap_rule, format_imd_amount as amt, imd_shortfalls, order_settled as settled, order_status,
    owned_seats, parse_rate_limit_until, pay_text, payer, pol_ready, quote_secs, seat_sum, watched,
};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::imd_view::{
    ImdActFlt as ActFlt, ImdCmd, ImdSeats as Seats, ImdSec as Sec, ImdViewInput, SLOT_BLOCKERS,
    SLOT_BRIEF_AREA, SLOT_EXPLORER_SECTIONS, SLOT_FINDINGS, SLOT_LOOKUP_BAR, SLOT_NOTICES,
    SLOT_ORDERS_SEARCH, SLOT_ORDERS_VLIST, SLOT_PERMIT_IN, SLOT_POLICY_FIELDS, SLOT_PROPOSALS,
    SLOT_QUARANTINE, SLOT_RPC_IN, SLOT_SOURCE_IN, SLOT_SUGGESTIONS, SLOT_UNKNOWN_ACTIONS,
    SLOT_WATCH_FILTER, SLOT_WATCH_LABEL, SLOT_WATCH_TARGETS, SLOT_WATCH_VLIST, build_imd_blocks,
};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, Btn, CopySecretButton, Format, InputCap, MeterCard, NoticeTone,
    PostureBanner, Row, SearchInput, StatusPill, TextareaCapGuard, VirtualList,
};
use cloak_ui_kit::{EmptyState, UiSurface};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    input::{InputEvent, InputState, Textarea, TextareaState},
};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use std::collections::BTreeMap;
#[cfg(feature = "pack-work-markets")]
use std::ops::Index;
#[cfg(feature = "pack-work-markets")]
use std::time::Duration;
#[cfg(feature = "pack-work-markets")]
use uuid::Uuid;

#[cfg(feature = "pack-work-markets")]
type Cx<'a> = Context<'a, ImdPanelView>;
#[cfg(feature = "pack-work-markets")]
type Field = Entity<InputState>;
#[cfg(feature = "pack-work-markets")]
type Snap = ImdServiceSnapshot;

#[cfg(feature = "pack-work-markets")]
const PF_IDS: [&str; 12] = [
    "imd-pf-0",
    "imd-pf-1",
    "imd-pf-2",
    "imd-pf-3",
    "imd-pf-4",
    "imd-pf-5",
    "imd-pf-6",
    "imd-pf-7",
    "imd-pf-8",
    "imd-pf-9",
    "imd-pf-10",
    "imd-pf-11",
];
#[cfg(feature = "pack-work-markets")]
const SPECS: [(&str, usize); 9] = [
    ("#17, 0x…, job ID or explorer.imd.fun link", 256),
    ("0x…, #17, #42", 2_500),
    ("Optional label", 64),
    ("https://…", 1_024),
    ("https://…", 1_024),
    ("0x…", 42),
    ("5", 80),
    ("25", 80),
    ("10", 80),
];
#[cfg(feature = "pack-work-markets")]
const POLICY_FIELDS: [(&str, &str, F); 3] = [
    ("Recipient (payTo)", "imd-recip-in", F::Recip),
    ("Per-request cap in IMD", "imd-per-req-in", F::PerReq),
    ("Cumulative cap in IMD", "imd-cum-in", F::Cum),
];

#[cfg(feature = "pack-work-markets")]
#[derive(Clone, Copy)]
enum F {
    Lookup,
    Targets,
    Label,
    Source,
    Rpc,
    Recip,
    PerReq,
    Cum,
    Permit,
}

#[cfg(feature = "pack-work-markets")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Local = 0,
    Inspect = 1,
    Wallet = 2,
    Paid = 3,
    LocalNft = 4,
    Watch = 5,
}

#[cfg(feature = "pack-work-markets")]
struct Inputs {
    f: Vec<Field>,
    last_src: String,
    brief: Entity<TextareaState>,
    last_brief: String,
    brief_cap: TextareaCapGuard,
    _sub: Subscription,
    hydrated: Option<ImdTokenSpendPolicy>,
}

#[cfg(feature = "pack-work-markets")]
impl Index<F> for Inputs {
    type Output = Field;
    fn index(&self, k: F) -> &Field {
        &self.f[k as usize]
    }
}

#[cfg(feature = "pack-work-markets")]
impl Inputs {
    fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let ph = "Describe the result you want from the swarm.";
        let brief = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(5)
                .soft_wrap(true)
                .placeholder(ph)
        });
        let weak = cx.weak_entity();
        let (_sub, brief_cap) = InputCap::cap_textarea(&brief, 8_000, w, cx, move |over, cx| {
            let _ = weak.update(cx, |v, cx| {
                if v.mode != BreakUiMode::Normal {
                    return;
                }
                let Some(i) = &mut v.ui.inputs else { return };
                let cur = i.brief.read(cx).value().to_string();
                if cur != i.last_brief {
                    i.last_brief = cur;
                    v.edit_draft();
                }
                if over {
                    v.ui.notices
                        .fail("Keep the request brief within 8,000 characters.");
                }
                cx.notify();
            });
        });
        let f = SPECS
            .iter()
            .map(|&(hint, cap)| {
                let inp = capped_field(w, cx, hint, cap);
                cx.subscribe(&inp, |v, ed, e: &InputEvent, cx| {
                    if !matches!(e, InputEvent::Change) {
                        return;
                    }
                    let (mut src, mut rpc) = (false, false);
                    if let Some(i) = &mut v.ui.inputs {
                        if ed == i[F::Source] {
                            if v.mode != BreakUiMode::Normal {
                                return;
                            }
                            let cur = i[F::Source].read(cx).value().to_string();
                            if cur != i.last_src {
                                i.last_src = cur;
                                src = true;
                            }
                        } else if ed == i[F::Rpc] {
                            rpc = true;
                        }
                    }
                    if src {
                        v.edit_draft();
                    }
                    if rpc {
                        v.clear_bal();
                    }
                    cx.notify();
                })
                .detach();
                inp
            })
            .collect();
        Self {
            f,
            last_src: String::new(),
            brief,
            last_brief: String::new(),
            brief_cap,
            _sub,
            hydrated: None,
        }
    }

    fn get(&self, k: F, cx: &App) -> String {
        self[k].read(cx).value().trim().to_owned()
    }

    fn set(&self, k: F, text: impl Into<String>, w: &mut Window, cx: &mut App) {
        let t = text.into();
        self[k].update(cx, |i, cx| i.set_value(t, w, cx));
    }

    fn dec(&self, k: F, cx: &App) -> Option<String> {
        let t = self.get(k, cx);
        t.bytes()
            .all(|c| c.is_ascii_digit() || c == b'.')
            .then(|| imd_decimal_to_atomic_string(&t, DEC))
            .flatten()
    }

    fn rpc(&self, cx: &App) -> Option<String> {
        let u = self.get(F::Rpc, cx);
        (!u.is_empty()).then_some(u)
    }

    fn set_draft(&mut self, p: &ImdRequestProposal, w: &mut Window, cx: &mut App) {
        self.last_brief.clone_from(&p.brief);
        self.last_src = p.public_source_url.clone().unwrap_or_default();
        self.brief_cap
            .set_value(&self.brief, self.last_brief.clone(), w, cx);
        self.set(F::Source, self.last_src.clone(), w, cx);
    }

    fn policy_input(&self, req: bool, cx: &App) -> Option<ImdSpendPolicyInput> {
        let recipient = self.get(F::Recip, cx);
        parse_nonzero_address(&recipient).ok()?;
        let (per, tot) = (self.dec(F::PerReq, cx)?, self.dec(F::Cum, cx)?);
        (!imd_compare_atomic(&per, &tot).is_gt()).then_some(ImdSpendPolicyInput {
            recipient,
            per_request_cap_atomic: per,
            cumulative_cap_atomic: tot,
            mainnet_opt_in_required: req,
        })
    }
}

#[cfg(feature = "pack-work-markets")]
default_struct! {
    struct ImdUi {
        section: Sec,
        act_flt: ActFlt,
        ord_flt: OrdFlt,
        stack: Vec<ImdRoute>,
        route: Option<ImdRoute> = Some(ImdRoute::Workers),
        inputs: Option<Inputs>,
        clear_watch: bool,
        search_gen: u64,
        snap: Option<Snap>,
        reply: Option<ImdInspectReply>,
        notices: WorkNotices,
        rate_until: Option<DateTime<Utc>>,
        wallet_seats: BTreeMap<String, Vec<u64>>,
        local_seats: Seats,
        onchain: Option<ImdOnChainWalletStatus>,
        contract_bad: bool,
        req_opt_in_pol: bool = true,
        permit_opt_in: bool,
        req_opt_in: bool,
        kind: &'static str = "report",
        steps: u32 = 4,
        proposal_id: Option<String>,
        draft_check: Option<ImdDraftCheckReply>,
        preflight: Option<ImdRemotePreflightResult>,
        quote: Option<ImdPreparedQuote>,
        presence_lane: Option<Lane>,
        tracking_draft: bool,
        submitting: bool,
    }
}

#[cfg(feature = "pack-work-markets")]
impl ImdUi {
    fn page(&self) -> Option<&ImdPageView> {
        let r = self.route.as_ref()?;
        self.reply
            .as_ref()
            .filter(|x| &x.route == r)
            .map(|x| &x.page)
            .or_else(|| self.cached().map(|c| &c.page))
    }

    fn cached(&self) -> Option<&CachedImdSnapshot> {
        let r = self.route.as_ref()?;
        let c = self.snap.as_ref()?.cached_pages.get(&r.cache_key())?;
        (&c.route == r).then_some(c)
    }

    fn cooldown(&self) -> i64 {
        self.rate_until.map_or(0, |u| {
            ((u - Utc::now()).num_milliseconds() + 999).max(0) / 1000
        })
    }

    fn record_err(&mut self, msg: String) {
        if let Some(u) = parse_rate_limit_until(&msg) {
            self.rate_until = self.rate_until.max(Some(u));
        } else {
            self.notices.fail(msg);
        }
    }

    fn clear_transient(&mut self) {
        (
            self.quote,
            self.presence_lane,
            self.preflight,
            self.draft_check,
            self.reply,
        ) = (None, None, None, None, None);
        (
            self.tracking_draft,
            self.submitting,
            self.req_opt_in,
            self.permit_opt_in,
        ) = (false, false, false, false);
        self.notices.clear();
    }
}

#[cfg(feature = "pack-work-markets")]
struct ImdPanelView {
    shell: ShellHandle,
    work_view: WeakEntity<WorkWorkbenchView>,
    session: Entity<AppSession>,
    service: DesktopService,
    window_id: String,
    close: Option<Subscription>,
    posture: WorkPosture,
    visible: bool,
    mode: BreakUiMode,
    via_tor: bool,
    slots: [WorkAsyncSlot; 6],
    tick: Option<Task<()>>,
    tick_gen: u64,
    ui: ImdUi,
}

#[cfg(not(feature = "pack-work-markets"))]
impl WorkWorkbenchView {
    pub(super) fn render_imd_panel(
        &self,
        _s: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        UiSurface::col().child(
            EmptyState::new(
                "imd-pack-disabled",
                "Work Markets pack not installed",
                "Enable the optional `pack-work-markets` feature to use IMD.",
            )
            .render(cx),
        )
    }
}

#[cfg(not(feature = "pack-work-markets"))]
pub(super) fn refresh_imd_panel(_window_id: &str, _cx: &mut App) {}

#[cfg(not(feature = "pack-work-markets"))]
pub(super) fn suspend_imd_panel(_window_id: &str, _locked: bool, _cx: &mut App) {}

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    pub(super) fn render_imd_panel(
        &self,
        s: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if s.locked {
            suspend_imd_panel(&self.window_id, true, cx);
            let msg = "Unlock Cloak to inspect IMD state or manage requests.";
            return PostureBanner::new(NoticeTone::Neutral, msg)
                .render(cx)
                .into_any_element();
        }
        let owner = cx.weak_entity();
        WindowPanelRegistry::get_or_insert(&self.window_id, cx, |cx| {
            ImdPanelView::new(self, owner, cx)
        })
        .into_any_element()
    }
}

#[cfg(feature = "pack-work-markets")]
pub(super) fn refresh_imd_panel(window_id: &str, cx: &mut App) {
    if let Some(p) = WindowPanelRegistry::<ImdPanelView>::get(window_id, cx) {
        cx.defer(move |cx| p.update(cx, |v, cx| v.refresh(cx)));
    }
}

#[cfg(feature = "pack-work-markets")]
pub(super) fn suspend_imd_panel(window_id: &str, locked: bool, cx: &mut App) {
    if let Some(p) = WindowPanelRegistry::<ImdPanelView>::get(window_id, cx) {
        p.update(cx, |v, _| v.suspend(locked));
    }
}

#[cfg(feature = "pack-work-markets")]
impl Drop for ImdPanelView {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

#[cfg(feature = "pack-work-markets")]
impl ImdPanelView {
    fn new(work: &WorkWorkbenchView, owner: WeakEntity<WorkWorkbenchView>, cx: &mut Cx) -> Self {
        cx.observe(&work.session, |v, _, cx| v.sync(cx)).detach();
        if let Some(wb) = owner.upgrade() {
            cx.observe(&wb, |v, _, cx| v.sync(cx)).detach();
        }
        Self {
            shell: work.shell.clone(),
            work_view: owner,
            session: work.session.clone(),
            service: work.service.clone(),
            window_id: work.window_id.clone(),
            close: None,
            posture: WorkPosture::from_session(work.session.read(cx)),
            visible: false,
            mode: BreakUiMode::Normal,
            via_tor: true,
            slots: Default::default(),
            tick: None,
            tick_gen: 0,
            ui: ImdUi::default(),
        }
    }

    fn dispatch_cmd(&mut self, cmd: ImdCmd, w: &mut Window, cx: &mut Cx) {
        use ImdCmd::*;
        match cmd {
            SetSec(s) => self.section(s, cx),
            SetActFlt(f) => {
                self.ui.act_flt = f;
                self.section(Sec::Activity, cx);
            }
            SetOrdFlt(f) => {
                self.ui.ord_flt = f;
                cx.notify();
            }
            ToggleTor => self.toggle_tor(cx),
            Refresh => self.refresh(cx),
            Route(r) => self.route(r, cx),
            OpenSettings => {
                let a = pick(
                    self.posture.offline,
                    SettingsAnchor::OfflineSession,
                    SettingsAnchor::Connections,
                );
                let _ = self
                    .work_view
                    .update(cx, |wk, cx| wk.open_global_settings(a, w, cx));
            }
            GoMine => self.mine(cx),
            CreateWallet => crate::spheres::shared_integration::choose_new_wallet_backup(
                &self.service,
                &self.window_id,
                "IMD wallet",
                w,
                cx,
                |view, backup, cx| view.create_wallet(backup, cx),
            ),
            ApplyPreset => {
                let Some(i) = &self.ui.inputs else { return };
                i.set(F::Recip, IMD_CANONICAL_PAY_TO, w, cx);
                i.set(F::PerReq, "5", w, cx);
                i.set(F::Cum, "25", w, cx);
                self.ui.req_opt_in_pol = true;
                if let Some(inp) = i.policy_input(true, cx) {
                    self.save_policy(inp, cx);
                }
            }
            Balances => self.balances(cx),
            CheckLocalSeats => self.check_local_seats(cx),
            AddWatch(raw, lbl) => self.watch(raw, lbl, None, cx),
            ToggleWatch(raw, ex) => self.watch(raw, None, ex, cx),
            DraftChat => self.draft_chat(w, cx),
            SetKind(k) => {
                self.edit_draft();
                self.ui.kind = k;
                cx.notify();
            }
            SetSteps(n) => {
                self.edit_draft();
                self.ui.steps = n.clamp(1, CLOAK_TESTED_MAX_GOAL_STEPS);
                cx.notify();
            }
            CheckDraft => self.check_draft(cx),
            OpenExplorer => self.handoff(w, cx),
            ToggleReqOptIn(on) => {
                self.ui.req_opt_in = on;
                self.ui.quote = None;
                cx.notify();
            }
            Preflight => self.preflight(cx),
            Quote => self.quote(cx),
            CloseQuote => {
                self.ui.quote = None;
                cx.notify();
            }
            ApproveQuote => self.approve_quote(cx),
            RecoverOrders => self.recover(cx),
            ToggleReqOptInPol(on) => {
                self.ui.req_opt_in_pol = on;
                cx.notify();
            }
            SavePolicy(inp) => {
                if !inp.recipient.is_empty() {
                    self.save_policy(inp, cx);
                }
            }
            TogglePermitOptIn(on) => {
                self.ui.permit_opt_in = on;
                cx.notify();
            }
            Permit(revoke) => self.permit(revoke, cx),
        }
    }

    fn cancel_all(&mut self) {
        for s in &mut self.slots {
            s.cancel();
        }
        self.tick_gen = self.tick_gen.saturating_add(1);
        self.tick = None;
    }

    fn suspend(&mut self, reset: bool) {
        self.cancel_all();
        self.visible = false;
        if reset {
            let g = self.ui.search_gen.wrapping_add(1);
            self.ui = ImdUi {
                search_gen: g,
                ..Default::default()
            };
            self.via_tor = true;
        } else {
            self.ui.clear_transient();
        }
    }

    fn is_vis(&self, cx: &App) -> bool {
        self.shell.is_alive()
            && self.work_view.upgrade().is_some()
            && work_subview_visible(&self.shell, &self.work_view, WorkTabId::Imd, cx)
    }

    fn sync(&mut self, cx: &mut Cx) {
        let (p, m) = (
            WorkPosture::from_session(self.session.read(cx)),
            BreakUiHarness::mode_for(&self.window_id, cx),
        );
        let vis = !p.locked && self.is_vis(cx);
        if (self.visible, self.posture, self.mode) == (vis, p, m) {
            return;
        }
        let reset =
            p.locked || self.posture.service_generation != p.service_generation || self.mode != m;
        self.suspend(reset);
        (self.posture, self.visible, self.mode) = (p, vis, m);
        if vis {
            if m == BreakUiMode::Normal {
                let root = matches!(self.ui.route, Some(ImdRoute::Workers | ImdRoute::Activity));
                self.reload(root && self.ui.snap.is_none(), cx);
            } else {
                self.ui = preview(m);
            }
        }
        cx.notify();
    }

    fn guard(&self, lane: Lane, cx: &App) -> Option<GuardToken> {
        let s = self.session.read(cx);
        let ok = self.visible
            && self.is_vis(cx)
            && self.mode == BreakUiMode::Normal
            && BreakUiHarness::mode_for(&self.window_id, cx) == BreakUiMode::Normal
            && WorkPosture::from_session(s) == self.posture;
        ok.then(|| {
            GuardToken::from_session(
                s,
                self.slots[lane as usize].gen_id,
                Some("imd"),
                self.via_tor,
            )
        })
        .flatten()
    }

    fn live(&self, cx: &App) -> bool {
        self.guard(Lane::Local, cx).is_some()
            && self
                .service
                .snapshot()
                .is_ok_and(|s| WorkPosture::from_snapshot(&s) == self.posture)
    }

    fn online(&self) -> bool {
        self.mode == BreakUiMode::Normal
            && self.visible
            && self.posture.is_online()
            && self.ui.cooldown() == 0
            && self.ui.snap.as_ref().is_some_and(|s| {
                (!self.via_tor || (self.posture.tor_available && s.tor_endpoint_ready))
                    && s.capabilities.public_reads_allowed
                    && s.service_generation == self.posture.service_generation
                    && s.policy_epoch == self.posture.policy_epoch
            })
    }

    fn busy(&self) -> bool {
        self.mode != BreakUiMode::Normal
            || [Lane::Local, Lane::Wallet, Lane::Paid]
                .iter()
                .any(|l| self.slots[*l as usize].busy)
    }

    fn start(&mut self, lane: Lane) -> crate::state::AbortSlot {
        let s = &mut self.slots[lane as usize];
        s.cancel();
        s.busy = true;
        s.abort.clone()
    }

    fn done_lane(&mut self, lane: Lane, aborted: bool) {
        self.slots[lane as usize].finish();
        if aborted && self.ui.presence_lane == Some(lane) {
            self.ui.presence_lane = None;
        }
        if lane == Lane::Paid {
            self.ui.tracking_draft = false;
            if aborted {
                self.ui.submitting = false;
            }
        }
    }

    fn clear_bal(&mut self) {
        (self.ui.onchain, self.ui.contract_bad, self.ui.quote) = (None, false, None);
    }

    fn local<T: Send + 'static>(
        &mut self,
        lane: Lane,
        cx: &mut Cx,
        work: impl FnOnce(DesktopService) -> Result<T, ServiceError> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
    ) {
        let (abort, svc) = (self.start(lane), self.service.clone());
        let ok = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &abort,
            move |v, cx| v.guard(lane, cx),
            move |c| (!c.load(std::sync::atomic::Ordering::Acquire)).then(|| work(svc)),
            move |v, res, cx| {
                v.done_lane(lane, false);
                match res.flatten() {
                    Some(Ok(out)) => apply(v, out, cx),
                    Some(Err(e)) => v.ui.record_err(e.to_string()),
                    None => {
                        v.ui.notices
                            .fail("The local IMD operation stopped. Refresh to check its status.")
                    }
                }
                cx.notify();
            },
        );
        if !ok {
            self.done_lane(lane, true);
        }
        cx.notify();
    }

    fn run<T: Send + 'static>(
        &mut self,
        lane: Lane,
        cancel: Option<CancelTask>,
        cx: &mut Cx,
        work: impl Future<Output = Result<T, ServiceError>> + Send + 'static,
        apply: impl FnOnce(&mut Self, Result<T, ServiceError>, &mut Cx) + 'static,
    ) {
        let abort = self.start(lane);
        let ok = spawn_guarded(
            self,
            cx,
            &self.service,
            (&abort, cancel),
            move |v, cx| v.guard(lane, cx),
            work,
            move |v, res, cx| {
                v.slots[lane as usize].finish();
                if let Err(e) = &res {
                    v.ui.record_err(e.to_string());
                }
                apply(v, res, cx);
                cx.notify();
            },
        );
        if !ok {
            self.done_lane(lane, true);
        }
        cx.notify();
    }

    fn net<T: Send + 'static, Fut: Future<Output = Result<T, ServiceError>> + Send + 'static>(
        &mut self,
        lane: Lane,
        cx: &mut Cx,
        mk: impl FnOnce(DesktopService, bool) -> Fut,
        apply: impl FnOnce(&mut Self, Result<T, ServiceError>, &mut Cx) + 'static,
    ) {
        if !self.online() || self.busy() {
            return;
        }
        let (svc, via) = (self.service.clone(), self.via_tor);
        self.run(lane, None, cx, mk(svc, via), apply);
    }

    fn reload(&mut self, fetch: bool, cx: &mut Cx) {
        let (via, req, igen) = (
            self.via_tor,
            self.ui.route.clone().filter(|_| fetch),
            self.slots[Lane::Inspect as usize].gen_id,
        );
        self.local(
            Lane::Local,
            cx,
            move |svc| svc.imd_local_snapshot(via),
            move |v, snap, cx| {
                if snap.service_generation != v.posture.service_generation
                    || snap.policy_epoch != v.posture.policy_epoch
                {
                    return;
                }
                let payer_chg = v.ui.snap.as_ref().and_then(payer) != payer(&snap);
                let pol_chg =
                    v.ui.snap.as_ref().and_then(|s| s.policy.as_ref()) != snap.policy.as_ref();
                if payer_chg {
                    v.clear_bal();
                    v.ui.local_seats = Seats::Unchecked;
                }
                if pol_chg || snap.has_uncertain_orders || snap.journal_load_error.is_some() {
                    v.ui.quote = None;
                }
                if let Some(id) = &v.ui.proposal_id
                    && !snap
                        .proposals
                        .iter()
                        .any(|p| p.proposal_id == *id && p.state == ImdProposalState::Prepared)
                {
                    v.edit_draft();
                }
                for c in snap.cached_pages.values() {
                    if let ImdRoute::Wallet(a) = &c.route {
                        v.ui.wallet_seats
                            .insert(a.to_ascii_lowercase(), owned_seats(&c.page));
                    }
                }
                v.ui.snap = Some(snap);
                if let Some(r) = req
                    && v.slots[Lane::Inspect as usize].gen_id == igen
                    && v.ui.route.as_ref() == Some(&r)
                    && v.online()
                {
                    v.inspect(r, false, cx);
                }
            },
        );
    }

    fn refresh(&mut self, cx: &mut Cx) {
        if self.slots[Lane::Inspect as usize].busy {
            self.slots[Lane::Inspect as usize].cancel();
            self.ui.reply = None;
            cx.notify();
        } else if self.live(cx) && !self.busy() && !self.slots[Lane::Watch as usize].busy {
            self.ui.notices.clear();
            self.reload(true, cx);
        }
    }

    fn toggle_tor(&mut self, cx: &mut Cx) {
        if self.live(cx) {
            self.cancel_all();
            self.ui.clear_transient();
            self.via_tor = !self.via_tor;
            self.reload(false, cx);
        }
    }

    fn create_wallet(&mut self, backup: cloak_core::credentials::NewWalletBackup, cx: &mut Cx) {
        self.local(
            Lane::Wallet,
            cx,
            move |svc| svc.imd_create_wallet(backup),
            |v, _, cx| {
                v.ui.notices.succeed("IMD wallet ready · Backup verified.");
                v.reload(false, cx);
            },
        );
    }

    fn check_local_seats(&mut self, cx: &mut Cx) {
        if let Some(a) = self.ui.snap.as_ref().and_then(payer) {
            self.inspect(ImdRoute::Wallet(a.to_ascii_lowercase()), true, cx);
        }
    }

    fn inspect(&mut self, route: ImdRoute, local_nft: bool, cx: &mut Cx) {
        if !self.online()
            || self
                .ui
                .snap
                .as_ref()
                .is_none_or(|s| s.watchlist_load_error.is_some())
        {
            return;
        }
        let (lane, via, svc) = (
            pick(local_nft, Lane::LocalNft, Lane::Inspect),
            self.via_tor,
            self.service.clone(),
        );
        let rid = format!("gpui-imd-{}", Uuid::new_v4());
        let cid = rid.clone();
        let cancel: CancelTask = Box::new(move || ImdController::cancel(&cid));
        let fut = async move { svc.imd_inspect_route(route, via, Some(rid)).await };
        self.run(lane, Some(cancel), cx, fut, move |v, res, _| {
            let Ok(rep) = res else {
                if !local_nft {
                    v.ui.reply = None;
                }
                return;
            };
            if let ImdRoute::Wallet(a) = &rep.route {
                let seats = owned_seats(&rep.page);
                v.ui.wallet_seats
                    .insert(a.to_ascii_lowercase(), seats.clone());
                let is_payer =
                    v.ui.snap
                        .as_ref()
                        .and_then(payer)
                        .is_some_and(|p| p.eq_ignore_ascii_case(a));
                if local_nft && !rep.from_cache && is_payer {
                    v.ui.local_seats = if seats.is_empty() {
                        Seats::NoneOwned
                    } else {
                        Seats::Owns(seats)
                    };
                }
            }
            if let Some(s) = &mut v.ui.snap {
                s.capabilities = rep.capabilities.clone();
                let cached = CachedImdSnapshot {
                    route: rep.route.clone(),
                    page: rep.page.clone(),
                    previous_summary: rep.previous_summary.clone(),
                    received_at: rep.received_at.clone(),
                    as_of: rep.as_of.clone(),
                    version_commit: rep.version_commit.clone(),
                };
                s.cached_pages.insert(rep.route.cache_key(), cached);
            }
            if !local_nft {
                v.ui.reply = Some(rep);
            }
        });
    }

    fn route(&mut self, next: ImdRoute, cx: &mut Cx) {
        self.slots[Lane::Inspect as usize].cancel();
        let act = matches!(
            next,
            ImdRoute::Activity | ImdRoute::Job(_) | ImdRoute::Goal(_)
        );
        (self.ui.section, self.ui.act_flt) =
            (pick(act, Sec::Activity, Sec::Workers), ActFlt::Network);
        let root = pick(act, ImdRoute::Activity, ImdRoute::Workers);
        if next == root {
            self.ui.stack.clear();
        } else if let Some(ix) = self.ui.stack.iter().position(|r| r == &next) {
            self.ui.stack.truncate(ix);
        } else if self.ui.route.as_ref() != Some(&next) {
            if self.ui.stack.first() == Some(&root) {
                if let Some(prev) = self.ui.route.take() {
                    self.ui.stack.push(prev);
                }
            } else {
                self.ui.stack = vec![root];
            }
        }
        (self.ui.route, self.ui.reply) = (Some(next.clone()), None);
        self.ui.search_gen = self.ui.search_gen.wrapping_add(1);
        self.inspect(next, false, cx);
        cx.notify();
    }

    fn section(&mut self, next: Sec, cx: &mut Cx) {
        self.slots[Lane::Inspect as usize].cancel();
        self.ui.stack.clear();
        (self.ui.route, self.ui.reply, self.ui.section) = (None, None, next);
        match next {
            Sec::Workers => self.route(ImdRoute::Workers, cx),
            Sec::Activity if self.ui.act_flt == ActFlt::Network => {
                self.route(ImdRoute::Activity, cx)
            }
            _ => cx.notify(),
        }
    }

    fn mine(&mut self, cx: &mut Cx) {
        self.ui.search_gen = self.ui.search_gen.wrapping_add(1);
        (self.ui.act_flt, self.ui.ord_flt) = (ActFlt::Mine, OrdFlt::ActionNeeded);
        self.section(Sec::Activity, cx);
    }

    fn draft_chat(&self, w: &mut Window, cx: &mut Cx) {
        let Some(r) = self.ui.route.as_ref().filter(|_| self.live(cx)) else {
            return;
        };
        let draft = if let Some(rep) = self.ui.reply.as_ref().filter(|x| &x.route == r) {
            pick(
                rep.from_cache,
                &rep.safe_chat_draft_stale,
                &rep.safe_chat_draft_fresh,
            )
            .clone()
        } else if let Some(c) = self.ui.cached() {
            c.page
                .safe_chat_draft(r, &c.as_of, true, c.previous_summary.as_deref())
        } else {
            return;
        };
        self.service
            .workspace_open_isolated_work_thread("imd", &r.cache_key(), &draft);
        self.shell.select_sphere(CloakSphere::Chat, w, cx);
    }

    fn watch(&mut self, raw: String, lbl: Option<String>, rm: Option<ImdWatchEntry>, cx: &mut Cx) {
        if self.slots[Lane::Watch as usize].busy
            || self
                .ui
                .snap
                .as_ref()
                .is_none_or(|s| s.watchlist_load_error.is_some())
        {
            return;
        }
        let add = rm.is_none();
        let work = move |svc: DesktopService| match rm {
            Some(e) => svc.imd_remove_watch_target(&e.kind, &e.value),
            None => svc.imd_add_watch_target(&raw, lbl.as_deref()),
        };
        self.local(Lane::Watch, cx, work, move |v, list, _| {
            if let Some(s) = &mut v.ui.snap {
                s.watchlist = list;
            }
            v.ui.clear_watch |= add;
            v.ui.notices.succeed("Watchlist updated.");
        });
    }

    fn mount(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.close.is_none() {
            let wid = w.window_handle().window_id();
            self.close = Some(WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                wid,
                cx.weak_entity(),
                cx,
                Self::cancel_all,
            ));
        }
        self.sync(cx);
        let Some(s) = self.ui.snap.as_ref().filter(|_| self.visible) else {
            return;
        };
        let i = self.ui.inputs.get_or_insert_with(|| Inputs::new(w, cx));
        if std::mem::take(&mut self.ui.clear_watch) {
            i.set(F::Targets, "", w, cx);
            i.set(F::Label, "", w, cx);
        }
        if s.orders.is_empty() {
            self.ui.ord_flt = OrdFlt::All;
        }
        if let Some(pol) = &s.policy
            && i.hydrated.as_ref() != Some(pol)
        {
            i.hydrated = Some(pol.clone());
            self.ui.req_opt_in_pol = pol.mainnet_opt_in_required;
            i.set(
                F::Recip,
                pol.allowed_recipients.first().cloned().unwrap_or_default(),
                w,
                cx,
            );
            if let Some(r) = cap_rule(pol) {
                i.set(F::PerReq, amt(&r.per_request_cap_atomic, ""), w, cx);
                i.set(F::Cum, amt(&r.cumulative_cap_atomic, ""), w, cx);
            }
        }
        if !matches!(self.mode, BreakUiMode::Normal | BreakUiMode::Empty)
            && i.brief.read(cx).value().is_empty()
            && let Some(p) = s.proposals.first()
        {
            i.set_draft(p, w, cx);
        }
        self.schedule_tick(cx);
    }

    fn schedule_tick(&mut self, cx: &mut Cx) {
        let live_q = self.ui.quote.as_ref().is_some_and(|q| quote_secs(q) > 0);
        if self.tick.is_some()
            || self.mode != BreakUiMode::Normal
            || (self.ui.cooldown() == 0 && !live_q)
        {
            return;
        }
        self.tick_gen = self.tick_gen.saturating_add(1);
        let g = self.tick_gen;
        self.tick = Some(cx.spawn(async move |weak, cx| {
            let ms = 1_000 - u64::from(Utc::now().timestamp_subsec_millis());
            smol::Timer::after(Duration::from_millis(ms)).await;
            let _ = weak.update(cx, |v, cx| {
                if g == v.tick_gen && v.live(cx) {
                    v.tick = None;
                    cx.notify();
                }
            });
        }));
    }

    fn edit_draft(&mut self) {
        if self.ui.tracking_draft {
            self.slots[Lane::Paid as usize].cancel();
            (self.ui.tracking_draft, self.ui.presence_lane) = (false, None);
        }
        (self.ui.draft_check, self.ui.preflight, self.ui.quote) = (None, None, None);
        (self.ui.proposal_id, self.ui.req_opt_in) = (None, false);
    }

    fn review(&mut self, p: &ImdRequestProposal, w: &mut Window, cx: &mut Cx) {
        if self.busy() || !self.live(cx) || p.state != ImdProposalState::Prepared {
            return;
        }
        let Some(&(kind, _)) = OUTPUTS.iter().find(|(k, _)| *k == p.output_kind) else {
            self.ui
                .notices
                .fail("This proposal uses an unsupported output format.");
            return cx.notify();
        };
        let steps = p.goal_bounds.as_ref().map_or(4, |b| b.max_steps);
        let bad_url = p
            .public_source_url
            .as_ref()
            .is_some_and(|u| u.chars().count() > 1_024 || u.contains(['\n', '\r']));
        let bad = !(1..=CLOAK_TESTED_MAX_GOAL_STEPS).contains(&steps)
            || p.goal_bounds
                .as_ref()
                .is_some_and(|b| b.allow_purchased_child_jobs)
            || p.brief.chars().count() > 8_000
            || bad_url;
        if bad {
            let m = "This proposal exceeds the supported request limits. Ask the agent for a new proposal.";
            self.ui.notices.fail(m);
            return cx.notify();
        }
        self.edit_draft();
        let Some(i) = &mut self.ui.inputs else { return };
        i.set_draft(p, w, cx);
        (self.ui.kind, self.ui.steps, self.ui.proposal_id) =
            (kind, steps, Some(p.proposal_id.clone()));
        self.check_draft(cx);
    }

    fn dismiss(&mut self, id: String, cx: &mut Cx) {
        if self.busy() {
            return;
        }
        if self.ui.proposal_id.as_ref() == Some(&id) {
            self.edit_draft();
        }
        let work = move |svc: DesktopService| svc.imd_dismiss_proposal(&id, "Dismissed by owner");
        self.local(Lane::Paid, cx, work, |v, ps, _| {
            if let Some(s) = &mut v.ui.snap {
                s.proposals = ps;
            }
            v.ui.notices.succeed("Proposal dismissed.");
        });
    }

    fn check_draft(&mut self, cx: &mut Cx) {
        let Some(i) = self.ui.inputs.as_ref().filter(|_| !self.busy()) else {
            return;
        };
        let (brief, src, kind) = (
            i.brief.read(cx).value().to_string(),
            i.get(F::Source, cx),
            self.ui.kind,
        );
        self.ui.notices.clear();
        (
            self.ui.draft_check,
            self.ui.preflight,
            self.ui.quote,
            self.ui.tracking_draft,
        ) = (None, None, None, true);
        let work = move |svc: DesktopService| {
            svc.imd_check_draft_disclosure(kind, &brief, (!src.is_empty()).then_some(src.as_str()))
        };
        self.local(Lane::Paid, cx, work, |v, check, _| {
            (v.ui.tracking_draft, v.ui.draft_check) = (false, Some(check))
        });
    }

    fn handoff(&mut self, w: &mut Window, cx: &mut Cx) {
        let ok = self
            .ui
            .draft_check
            .as_ref()
            .filter(|c| c.disclosure_scan.passed && self.live(cx));
        if let Some(c) = ok {
            let url = c.browser_handoff_url.clone();
            open_external_url_confirm_dialog(
                &self.service,
                self.window_id.clone(),
                "imd-browser",
                url,
                w,
                cx,
            );
        }
    }

    fn preflight(&mut self, cx: &mut Cx) {
        let (Some(c), Some(i)) = (&self.ui.draft_check, &self.ui.inputs) else {
            return;
        };
        if !c.disclosure_scan.passed {
            return;
        }
        let inp = ImdPreflightInput {
            output_kind: self.ui.kind.into(),
            brief: i.brief.read(cx).value().to_string(),
            public_source_url: c.public_source_url.clone(),
            draft_check_token: c.draft_check_token.clone(),
            requested_goal_steps: (self.ui.kind == "research_goal").then_some(self.ui.steps),
            via_tor: self.via_tor,
        };
        (self.ui.preflight, self.ui.quote, self.ui.tracking_draft) = (None, None, true);
        self.net(
            Lane::Paid,
            cx,
            move |svc, _| async move { svc.imd_run_remote_preflight(inp).await },
            |v, res, _| {
                (v.ui.tracking_draft, v.ui.preflight) = (false, res.ok());
            },
        );
    }

    fn can_quote(&self, s: &Snap) -> bool {
        let opt_need = s.policy.as_ref().is_none_or(|p| p.mainnet_opt_in_required);
        self.online()
            && !self.busy()
            && payer(s).is_some()
            && pol_ready(s)
            && s.wallet_load_error.is_none()
            && s.journal_load_error.is_none()
            && !s.has_uncertain_orders
            && (!opt_need || self.ui.req_opt_in)
            && self
                .ui
                .draft_check
                .as_ref()
                .is_some_and(|d| d.disclosure_scan.passed)
            && self.ui.preflight.as_ref().is_some_and(|p| {
                p.blockers.is_empty()
                    && !p.proposes_purchased_child_jobs
                    && p.kind == self.ui.kind
                    && !p.normalized_input_hash.is_empty()
            })
    }

    fn quote(&mut self, cx: &mut Cx) {
        let (Some(s), Some(i), Some(c), Some(pre)) = (
            &self.ui.snap,
            &self.ui.inputs,
            &self.ui.draft_check,
            &self.ui.preflight,
        ) else {
            return;
        };
        if !self.can_quote(s) {
            return;
        }
        let inp = ImdQuoteInput {
            output_kind: self.ui.kind.into(),
            brief: i.brief.read(cx).value().to_string(),
            public_source_url: c.public_source_url.clone(),
            normalized_input_hash: pre.normalized_input_hash.clone(),
            requested_goal_steps: (self.ui.kind == "research_goal").then_some(self.ui.steps),
            mainnet_opt_in: self.ui.req_opt_in,
            via_tor: self.via_tor,
        };
        (self.ui.quote, self.ui.tracking_draft) = (None, true);
        self.net(
            Lane::Paid,
            cx,
            move |svc, _| async move { svc.imd_request_paid_quote(inp).await },
            |v, res, cx| {
                (v.ui.tracking_draft, v.ui.quote) = (false, res.ok());
                v.schedule_tick(cx);
            },
        );
    }

    fn presence(
        &mut self,
        lane: Lane,
        why: String,
        cx: &mut Cx,
        ok: impl FnOnce(&mut Self, PresenceEvidence, &mut Cx) + 'static,
    ) {
        if self.busy() || !self.online() || !self.live(cx) {
            return;
        }
        let sgen = self.posture.service_generation;
        self.ui.presence_lane = Some(lane);
        self.ui.tracking_draft = lane == Lane::Paid;
        let rx = self.service.request_owner_presence_async(why, sgen);
        let fut = async move {
            rx.recv()
                .await
                .map_err(|_| ServiceError::Runtime("System confirmation was interrupted.".into()))?
        };
        self.run(lane, None, cx, fut, move |v, res, cx| {
            if v.ui.presence_lane.take() != Some(lane) {
                return;
            }
            v.ui.tracking_draft = false;
            if let Ok(ev) = res
                && v.online()
                && v.live(cx)
            {
                ok(v, ev, cx);
            }
        });
    }

    fn can_pay(&self, s: &Snap, q: &ImdPreparedQuote) -> bool {
        self.can_quote(s)
            && quote_secs(q) > 0
            && imd_shortfalls(self.ui.contract_bad, self.ui.onchain.as_ref(), q).is_empty()
            && q.review.chain_id == IMD_MAINNET_CHAIN_ID
            && q.review
                .token_address
                .eq_ignore_ascii_case(IMD_MAINNET_TOKEN)
            && payer(s).is_some_and(|p| p.eq_ignore_ascii_case(&q.review.payer))
            && self
                .ui
                .preflight
                .as_ref()
                .is_some_and(|p| p.normalized_input_hash == q.review.normalized_input_hash)
    }

    fn approve_quote(&mut self, cx: &mut Cx) {
        let (Some(s), Some(q), Some(i)) = (&self.ui.snap, &self.ui.quote, &self.ui.inputs) else {
            return;
        };
        if !self.can_pay(s, q) {
            return;
        }
        let why = format!(
            "Pay {} on Ethereum Mainnet to {} for IMD order {}.",
            amt(&q.review.amount_atomic, "IMD"),
            q.review.pay_to,
            q.order_id
        );
        let inp = ImdSubmitQuoteInput {
            prepared: q.clone(),
            expected_reviewed_payload_hash: q.reviewed_payload_hash.clone(),
            mainnet_opt_in: self.ui.req_opt_in,
            proposal_id: self.ui.proposal_id.clone(),
            via_tor: self.via_tor,
            rpc_url_override: i.rpc(cx),
            expected_service_generation: s.service_generation,
            expected_policy_epoch: s.policy_epoch,
        };
        self.presence(Lane::Paid, why, cx, move |v, ev, cx| {
            let (Some(s), Some(q)) = (&v.ui.snap, &v.ui.quote) else {
                return;
            };
            if q != &inp.prepared || !v.can_pay(s, q) {
                v.ui.notices
                    .fail("The quote expired or changed. Request a fresh quote.");
                v.ui.quote = None;
                return;
            }
            v.ui.submitting = true;
            let svc = v.service.clone();
            let fut = async move { svc.imd_submit_approved_quote(inp, &ev).await };
            v.run(Lane::Paid, None, cx, fut, |v, res, cx| {
                (v.ui.submitting, v.ui.quote, v.ui.req_opt_in, v.ui.onchain) =
                    (false, None, false, None);
                if let Ok(o) = res {
                    v.ui.notices.succeed(order_status(&o));
                    (v.ui.proposal_id, v.ui.preflight) = (None, None);
                }
                v.reload(false, cx);
            });
        });
    }

    fn recover(&mut self, cx: &mut Cx) {
        self.net(
            Lane::Paid,
            cx,
            |svc, via| async move { svc.imd_recover_orders_by_payer(via).await },
            |v, res, cx| {
                if let Ok(n) = res {
                    v.ui.notices.succeed(format!(
                        "Recovered {}.",
                        Format::plural(n, "order", "orders")
                    ));
                }
                v.reload(false, cx);
            },
        );
    }

    fn reconcile(&mut self, op: String, cx: &mut Cx) {
        self.net(
            Lane::Paid,
            cx,
            move |svc, via| async move { svc.imd_reconcile_order(&op, via).await },
            |v, res, cx| {
                if let Ok(o) = res {
                    v.ui.notices.succeed(order_status(&o));
                }
                v.reload(false, cx);
            },
        );
    }

    fn balances(&mut self, cx: &mut Cx) {
        let Some(rpc) = self.ui.inputs.as_ref().map(|i| i.rpc(cx)) else {
            return;
        };
        let mk = move |svc: DesktopService, via| async move {
            svc.imd_fetch_onchain_status(via, rpc).await
        };
        self.net(Lane::Wallet, cx, mk, |v, res, _| match res {
            Ok(st)
                if v.ui
                    .snap
                    .as_ref()
                    .and_then(payer)
                    .is_some_and(|p| p.eq_ignore_ascii_case(&st.payer_address)) =>
            {
                (v.ui.contract_bad, v.ui.onchain) = (false, Some(st));
            }
            Ok(_) => {
                v.clear_bal();
                v.ui.notices
                    .fail("The wallet changed. Refresh IMD before continuing.");
            }
            Err(e) => {
                v.clear_bal();
                v.ui.contract_bad = e.to_string().contains("contract wallets are unsupported");
            }
        });
    }

    fn save_policy(&mut self, inp: ImdSpendPolicyInput, cx: &mut Cx) {
        if self.busy()
            || self
                .ui
                .snap
                .as_ref()
                .is_none_or(|s| s.journal_load_error.is_some())
        {
            return;
        }
        self.ui.quote = None;
        self.local(
            Lane::Wallet,
            cx,
            move |svc| svc.imd_save_spend_policy(inp),
            |v, pol, cx| {
                if let Some(s) = &mut v.ui.snap {
                    s.policy = Some(pol);
                }
                v.ui.notices.succeed("IMD spending limits saved.");
                v.reload(false, cx);
            },
        );
    }

    fn grant(&self, s: &Snap, i: &Inputs, cx: &App) -> Option<String> {
        let tot = &cap_rule(s.policy.as_ref()?)?.cumulative_cap_atomic;
        let a = i.dec(F::Permit, cx)?;
        let w = parse_u256_be(&a).ok()?;
        (a != "0" && !u256_is_unlimited_approval(&w) && !imd_compare_atomic(&a, tot).is_gt())
            .then_some(a)
    }

    fn permit_ok(&self, s: &Snap) -> bool {
        !self.busy()
            && self.online()
            && !s.has_uncertain_orders
            && s.journal_load_error.is_none()
            && s.wallet_load_error.is_none()
            && payer(s).is_some()
            && !self.ui.contract_bad
            && self.ui.onchain.as_ref().is_none_or(|st| st.has_minimum_gas)
    }

    fn permit(&mut self, revoke: bool, cx: &mut Cx) {
        let (Some(s), Some(i)) = (&self.ui.snap, &self.ui.inputs) else {
            return;
        };
        let Some(addr) = payer(s).filter(|_| self.permit_ok(s)) else {
            return;
        };
        let opt_need = s.policy.as_ref().is_none_or(|p| p.mainnet_opt_in_required);
        let amount_atomic = if revoke {
            "0".to_owned()
        } else if opt_need && !self.ui.permit_opt_in {
            return;
        } else if let Some(g) = self.grant(s, i, cx) {
            g
        } else {
            return;
        };
        let why = format!(
            "Set the Ethereum Mainnet Permit2 allowance to {} for {}. Spender {IMD_PERMIT2_CONTRACT}.",
            amt(&amount_atomic, "IMD"),
            addr
        );
        let inp = ImdPermit2Input {
            expected_payer: addr.to_owned(),
            amount_atomic,
            mainnet_opt_in: !revoke && self.ui.permit_opt_in,
            via_tor: self.via_tor,
            rpc_url_override: i.rpc(cx),
            expected_service_generation: s.service_generation,
            expected_policy_epoch: s.policy_epoch,
        };
        self.presence(Lane::Wallet, why, cx, move |v, ev, cx| {
            let Some(s) = &v.ui.snap else { return };
            let need = s.policy.as_ref().is_none_or(|p| p.mainnet_opt_in_required);
            let bad = !v.permit_ok(s)
                || (!revoke && need && !v.ui.permit_opt_in)
                || !payer(s).is_some_and(|a| a.eq_ignore_ascii_case(&inp.expected_payer));
            if bad {
                return;
            }
            v.clear_bal();
            v.ui.permit_opt_in = false;
            let svc = v.service.clone();
            let fut = async move { svc.imd_approve_permit2(inp, &ev).await };
            v.run(Lane::Wallet, None, cx, fut, |v, res, cx| {
                if let Ok(r) = res {
                    v.ui.notices
                        .succeed(format!("Permit2 transaction submitted · {}", r.tx_hash));
                    v.balances(cx);
                }
            });
        });
    }

    fn bg(
        &self,
        s: (impl Into<ElementId>, &'static str, bool),
        f: impl Fn(&mut Self, &mut Cx) + 'static,
        cx: &Cx,
    ) -> Button {
        Btn::of(
            s.0,
            s.1,
            Btn::Ghost,
            s.2,
            cx.listener(move |v, _, _, cx| f(v, cx)),
        )
    }

    fn route_btn(&self, id: String, l: &'static str, r: ImdRoute, cx: &Cx) -> Button {
        let ok = self.ui.snap.as_ref().is_some_and(|s| {
            (self.online() && s.watchlist_load_error.is_none())
                || s.cached_pages.contains_key(&r.cache_key())
        });
        self.bg(
            (id, l, !ok || self.mode != BreakUiMode::Normal),
            move |v, cx| v.route(r.clone(), cx),
            cx,
        )
    }

    fn watch_dis(&self, s: &Snap) -> bool {
        self.busy() || self.slots[Lane::Watch as usize].busy || s.watchlist_load_error.is_some()
    }

    fn watch_row(&self, ix: usize, cx: &Cx) -> Option<AnyElement> {
        let s = self.ui.snap.as_ref()?;
        let e = s.watchlist.get(ix)?.clone();
        let wal = e.kind == "wallet";
        let ttl = if wal {
            Format::middle_truncate(&e.value, 24)
        } else {
            format!("#{}", e.value)
        };
        let mut det = e.label.clone().unwrap_or_default();
        if wal && let Some(ids) = self.ui.wallet_seats.get(&e.value.to_ascii_lowercase()) {
            det = format!("{det}  {}", seat_sum(ids));
        }
        let route = match e.kind.as_str() {
            "wallet" => Some(ImdRoute::Wallet(e.value.clone())),
            "seat" => e.value.parse().ok().map(ImdRoute::Worker),
            _ => None,
        };
        let rm = self.bg(
            (("imd-remove", ix), "Remove", self.watch_dis(s)),
            move |v, cx| v.watch(String::new(), None, Some(e.clone()), cx),
            cx,
        );
        let pill = StatusPill::label(pick(wal, "Wallet", "Seat"), NoticeTone::Neutral, cx);
        let acts = UiSurface::row_wrap()
            .child(pill)
            .when_some(route, |a, r| {
                a.child(self.route_btn(format!("imd-inspect-{ix}"), "Inspect", r, cx))
            })
            .child(rm);
        Some(vrow(
            ("imd-watch", ix),
            76.,
            ttl,
            Some(det.into()),
            acts,
            cx,
        ))
    }

    fn page_section(
        &self,
        ix: usize,
        sec: &ImdPageSection,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let mut card =
            UiSurface::card(("imd-page", ix), cx).child(UiSurface::heading_sm(sec.title.clone()));
        if let Some(h) = &sec.headline {
            card = card.child(UiSurface::selectable_text(
                format!("imd-headline-{ix}"),
                h.clone(),
                cx,
            ));
        }
        if let Some(p) = &sec.progress {
            let pct = (u128::from(p.accepted) * 100 / u128::from(p.total.max(1))).min(100) as u64;
            let lbl = format!("{} of {} {}", p.accepted, p.total, p.unit);
            card = card.child(UiSurface::quiet(lbl, cx)).child(MeterCard::bar(
                pct,
                NoticeTone::InfoBlue,
                cx,
            ));
        }
        if !sec.facts.is_empty() {
            let dis = self.mode != BreakUiMode::Normal;
            let rows = sec.facts.iter().enumerate().map(|(n, f)| {
                if f.copyable {
                    copy_row(&format!("imd-fact-{ix}-{n}"), &f.label, &f.value, dis, cx)
                } else {
                    Row::kv_sub(f.label.clone(), "", f.value.clone(), cx)
                }
            });
            card = card.child(UiSurface::group_rows(("imd-facts", ix), rows, cx));
        }
        if sec.rows.is_empty() {
            if let Some(e) = &sec.empty_text {
                card = card.child(UiSurface::quiet(e.clone(), cx));
            }
        } else {
            let key = PF_IDS.get(ix).copied().unwrap_or("imd-pf-11");
            let (q, flt) = search_box(
                key,
                "Filter these results",
                sec.rows.len(),
                self.ui.search_gen,
                w,
                cx,
            );
            let rows = sec
                .rows
                .iter()
                .enumerate()
                .filter_map(|(n, r)| has_q(&q, &[&r.title, &r.detail, &r.status]).then_some(n))
                .collect();
            let list = vlist(
                format!("imd-page-rows-{ix}"),
                rows,
                76.,
                cx,
                move |v, n, cx| v.page_row(ix, n, cx),
            );
            card = card.children(flt).child(list);
        }
        card.when_some(sec.footer.as_ref(), |c, f| {
            c.child(UiSurface::quiet(f.clone(), cx))
        })
    }

    fn page_row(&self, ix: usize, n: usize, cx: &Cx) -> Option<AnyElement> {
        let row = self.ui.page()?.sections.get(ix)?.rows.get(n)?;
        let s = self.ui.snap.as_ref()?;
        let id = format!("imd-page-{ix}-{n}");
        let mut acts = UiSurface::row_wrap();
        if let Some(tgt) = &row.target {
            if matches!(self.ui.route, Some(ImdRoute::Wallet(_)))
                && let ImdRoute::Worker(seat) = tgt
            {
                let (raw, pin) = (format!("#{seat}"), watched(s, tgt).is_some());
                let lbl = pick(pin, "Pinned", "Pin Seat");
                let b = self.bg(
                    (format!("{id}-pin"), lbl, pin || self.watch_dis(s)),
                    move |v, cx| v.watch(raw.clone(), None, None, cx),
                    cx,
                );
                acts = acts.child(b);
            }
            acts = acts.child(self.route_btn(format!("{id}-inspect"), "Inspect", tgt.clone(), cx));
        }
        if let Some(copy) = &row.copy_value {
            let lbl = row.copy_label.clone().unwrap_or_else(|| "Copy".into());
            acts = acts.child(CopySecretButton::labeled(
                format!("{id}-copy"),
                lbl,
                copy.clone(),
                self.mode != BreakUiMode::Normal,
            ));
        }
        Some(vrow(
            id,
            76.,
            row.title.clone(),
            Some(format!("{} · {}", row.status, row.detail).into()),
            acts,
            cx,
        ))
    }

    fn proposals_slot(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Option<AnyElement> {
        let pend: Vec<_> = s
            .proposals
            .iter()
            .enumerate()
            .filter(|(_, p)| p.state == ImdProposalState::Prepared)
            .collect();
        if pend.is_empty() {
            return None;
        }
        let (q, flt) = search_box(
            "imd-prop-flt",
            "Filter proposals",
            pend.len(),
            self.ui.search_gen,
            w,
            cx,
        );
        let rows = pend
            .iter()
            .filter_map(|&(n, p)| {
                has_q(&q, &[&p.brief, &p.output_kind, &p.created_at]).then_some(n)
            })
            .collect();
        let list = vlist("imd-proposals", rows, 76., cx, |v, n, cx| {
            let p = v.ui.snap.as_ref()?.proposals.get(n)?.clone();
            let (ttl, brief, id) = (
                format!("{} · {}", p.output_kind, p.created_at),
                Format::end_truncate(&p.brief, 160),
                p.proposal_id.clone(),
            );
            let rev = Btn::primary(
                ("imd-review", n),
                "Review",
                v.busy(),
                cx.listener(move |v, _, w, cx| v.review(&p, w, cx)),
            );
            let dis = v.bg(
                (("imd-dismiss", n), "Dismiss", v.busy()),
                move |v, cx| v.dismiss(id.clone(), cx),
                cx,
            );
            Some(vrow(
                ("imd-proposal", n),
                76.,
                ttl,
                Some(brief.into()),
                Btn::pair(rev, dis),
                cx,
            ))
        });
        Some(
            UiSurface::col()
                .child(UiSurface::heading_sm("Pending agent proposals"))
                .children(flt)
                .child(list)
                .into_any_element(),
        )
    }

    fn order_row(&self, n: usize, cx: &Cx) -> Option<AnyElement> {
        let o = self.ui.snap.as_ref()?.orders.get(n)?;
        let (id, (pay, tx), prev) = (
            format!("imd-order-{n}"),
            pay_text(&o.payment_track),
            self.mode != BreakUiMode::Normal,
        );
        let mut acts = UiSurface::row_wrap();
        if let Adm::Accepted { job_id, goal_id } = &o.admission_track {
            if let Some(j) = job_id {
                acts = acts.child(self.route_btn(
                    format!("{id}-job"),
                    "Inspect Job",
                    ImdRoute::Job(*j),
                    cx,
                ));
            }
            if let Some(g) = goal_id {
                acts = acts.child(self.route_btn(
                    format!("{id}-goal"),
                    "Inspect Goal",
                    ImdRoute::Goal(*g),
                    cx,
                ));
            }
        }
        if !settled(o) {
            let (op, dis) = (o.operation_id.clone(), !self.online() || self.busy());
            acts = acts.child(self.bg(
                (format!("{id}-reconcile"), "Reconcile", dis),
                move |v, cx| v.reconcile(op.clone(), cx),
                cx,
            ));
        }
        let oid = o.order_id.as_deref().unwrap_or("awaiting ID");
        let lines = [
            ("op", format!("Operation {}", o.operation_id), true),
            (
                "value",
                format!("{} → {}", amt(&o.amount_atomic, "IMD"), o.pay_to),
                true,
            ),
            ("payment", format!("Payment · {pay}"), false),
            (
                "admission",
                format!("Admission · {}", adm_text(&o.admission_track)),
                false,
            ),
        ];
        let mut det = UiSurface::col()
            .gap_1()
            .flex_shrink_0()
            .child(UiSurface::heading_sm(format!("Order {oid}")))
            .child(UiSurface::quiet(
                format!("Created {} · Updated {}", o.created_at, o.updated_at),
                cx,
            ));
        for (sfx, txt, mono) in lines {
            let lid = format!("{id}-{sfx}");
            det = det.child(if mono {
                UiSurface::selectable_mono(lid, txt, cx)
            } else {
                UiSurface::selectable_text(lid, txt, cx)
            });
        }
        if let Some(h) = tx {
            let cp = CopySecretButton::labeled(
                format!("{id}-copy"),
                "Copy transaction",
                h.to_owned(),
                prev,
            );
            let tx_el = UiSurface::selectable_mono(format!("{id}-tx"), h.to_owned(), cx).flex_1();
            det = det.child(UiSurface::bar().child(tx_el).child(cp));
        }
        let scr = UiSurface::v_scroll(format!("{id}-details"))
            .flex_1()
            .min_h_0()
            .child(det);
        Some(
            UiSurface::col()
                .h(px(298.))
                .gap_1()
                .p_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(scr)
                .child(acts.flex_shrink_0())
                .into_any_element(),
        )
    }
}

#[cfg(feature = "pack-work-markets")]
fn has_q(q: &str, parts: &[&str]) -> bool {
    q.is_empty() || parts.iter().any(|s| s.to_lowercase().contains(q))
}

#[cfg(feature = "pack-work-markets")]
fn vrow(
    id: impl Into<ElementId>,
    h: f32,
    ttl: impl Into<SharedString>,
    sub: Option<SharedString>,
    r: impl IntoElement,
    cx: &App,
) -> AnyElement {
    VirtualList::row(id, h, cx.theme().border, ttl, sub, r, cx).into_any_element()
}

#[cfg(feature = "pack-work-markets")]
fn vlist(
    id: impl Into<SharedString>,
    ixs: Vec<usize>,
    h: f32,
    cx: &Cx,
    f: impl Fn(&ImdPanelView, usize, &Cx) -> Option<AnyElement> + 'static,
) -> AnyElement {
    let id: SharedString = id.into();
    let empty = EmptyState::new(
        id.clone(),
        "No matching records",
        "No matches. Clear the filter to see all results.",
    );
    VirtualList::uniform_or_empty(
        id,
        cx.entity(),
        (ixs.len(), h, 420.0),
        None,
        empty,
        move |v, i, _, cx| {
            ixs.get(i)
                .and_then(|&n| f(v, n, cx))
                .unwrap_or_else(|| div().into_any_element())
        },
        cx,
    )
}

#[cfg(feature = "pack-work-markets")]
fn search_box(
    id: &'static str,
    ph: &'static str,
    count: usize,
    g: u64,
    w: &mut Window,
    cx: &mut App,
) -> (String, Option<Div>) {
    let (st, field) = SearchInput::keyed(id, ph, g, w, cx);
    let q = st.read(cx).value().trim().to_lowercase();
    (
        q.clone(),
        (count > 0 && (count > 5 || !q.is_empty())).then_some(field),
    )
}

#[cfg(feature = "pack-work-markets")]
fn notes_ui(
    spec: (&'static str, &'static str, &'static str),
    lines: &[String],
    g: u64,
    w: &mut Window,
    cx: &mut Cx,
) -> Option<AnyElement> {
    if lines.is_empty() {
        return None;
    }
    let (id, ttl, ph) = spec;
    let (q, flt) = search_box(id, ph, lines.len(), g, w, cx);
    let rows: Vec<_> = lines.iter().filter(|t| has_q(&q, &[t])).cloned().collect();
    let list = vlist(id, (0..rows.len()).collect(), 60., cx, move |_, n, cx| {
        Some(vrow(
            format!("{id}-{n}"),
            60.,
            rows.get(n)?.clone(),
            None,
            div(),
            cx,
        ))
    });
    Some(
        UiSurface::col()
            .child(UiSurface::heading_xs(ttl))
            .children(flt)
            .child(list)
            .into_any_element(),
    )
}

#[cfg(feature = "pack-work-markets")]
fn copy_row(id: &str, lbl: &str, text: &str, dis: bool, cx: &App) -> AnyElement {
    let b = CopySecretButton::labeled(format!("{id}-copy"), "Copy", text.to_owned(), dis);
    Row::selectable(id.to_owned(), lbl.to_owned(), text.to_owned(), true, b, cx)
}

#[cfg(feature = "pack-work-markets")]
impl Render for ImdPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.mount(w, cx);
        if !self.visible {
            return UiSurface::col();
        }
        let mut slots: [Option<AnyElement>; 20] = std::array::from_fn(|_| None);
        let bs = self.ui.notices.banners(cx);
        if !bs.is_empty() {
            slots[SLOT_NOTICES as usize] = Some(UiSurface::col().children(bs).into_any_element());
        }
        let snap = self.ui.snap.clone();
        let (mut watch_targets_val, mut watch_label_val) = (String::new(), String::new());
        let (mut source_url_bad, mut brief_empty) = (false, true);
        let mut policy_input = None;
        let mut grant_valid = false;
        let show_watch = matches!(self.ui.section, Sec::Workers | Sec::Settings)
            || (self.ui.section == Sec::Activity && self.ui.act_flt == ActFlt::Watching);
        let show_explorer = self.ui.section == Sec::Workers
            || (self.ui.section == Sec::Activity && self.ui.act_flt == ActFlt::Network);
        if let (Some(s), Some(i)) = (snap.as_ref(), self.ui.inputs.as_ref()) {
            let dis_w = self.watch_dis(s);
            if show_watch {
                watch_targets_val = i.get(F::Targets, cx);
                watch_label_val = i.get(F::Label, cx);
                let t_sub =
                    "Up to 50 addresses or seat IDs, separated by commas, spaces or semicolons";
                slots[SLOT_WATCH_TARGETS as usize] = Some(Row::input(
                    "Targets",
                    t_sub,
                    "imd-targets-in",
                    &i[F::Targets],
                    dis_w,
                    cx,
                ));
                slots[SLOT_WATCH_LABEL as usize] = Some(Row::input(
                    "Label (optional)",
                    "",
                    "imd-label-in",
                    &i[F::Label],
                    dis_w,
                    cx,
                ));
                let (q, flt) = search_box(
                    "imd-watch-flt",
                    "Filter wallets, seats and labels",
                    s.watchlist.len(),
                    self.ui.search_gen,
                    w,
                    cx,
                );
                if let Some(f) = flt {
                    slots[SLOT_WATCH_FILTER as usize] =
                        Some(div().px_3().py_2().child(f).into_any_element());
                }
                if !s.watchlist.is_empty() {
                    let rows: Vec<_> = s
                        .watchlist
                        .iter()
                        .enumerate()
                        .filter_map(|(ix, e)| {
                            let parts = [e.label.as_deref().unwrap_or_default(), &e.kind, &e.value];
                            has_q(q.trim_start_matches('#'), &parts).then_some(ix)
                        })
                        .collect();
                    slots[SLOT_WATCH_VLIST as usize] =
                        Some(vlist("imd-watches-frame", rows, 76., cx, Self::watch_row));
                }
            }
            if show_explorer {
                let input = i.get(F::Lookup, cx);
                let mut bar = UiSurface::bar().child(UiSurface::flex_input(
                    "imd-lookup-in",
                    180.,
                    &i[F::Lookup],
                    false,
                ));
                if let Some(r) = parse_imd_lookup(&input) {
                    bar = bar.child(self.route_btn("imd-lookup".into(), "Inspect", r, cx));
                    if let Ok(id) = Uuid::parse_str(&input) {
                        bar = bar.child(self.route_btn(
                            "imd-lookup-goal".into(),
                            "Inspect Goal",
                            ImdRoute::Goal(id),
                            cx,
                        ));
                    }
                } else {
                    bar = bar.child(Btn::of(
                        "imd-lookup",
                        "Inspect",
                        Btn::Ghost,
                        true,
                        |_, _, _| {},
                    ));
                }
                slots[SLOT_LOOKUP_BAR as usize] = Some(bar.into_any_element());
                if let Some(pv) = self.ui.page().cloned() {
                    let mut col = UiSurface::col();
                    for (ix, sec) in pv.sections.iter().enumerate() {
                        col = col.child(self.page_section(ix, sec, w, cx));
                    }
                    slots[SLOT_EXPLORER_SECTIONS as usize] = Some(col.into_any_element());
                }
            }
            if self.ui.section == Sec::Request {
                let frozen = self.mode != BreakUiMode::Normal || self.ui.submitting;
                let url = i.get(F::Source, cx);
                source_url_bad = !url.is_empty() && !url.starts_with("https://");
                brief_empty = i.brief.read(cx).value().trim().is_empty();
                slots[SLOT_PROPOSALS as usize] = self.proposals_slot(s, w, cx);
                let u_sub = pick(
                    source_url_bad,
                    "Use a public https:// URL without credentials.",
                    "",
                );
                slots[SLOT_SOURCE_IN as usize] = Some(Row::input(
                    "Public source URL (optional)",
                    u_sub,
                    "imd-source-in",
                    &i[F::Source],
                    frozen,
                    cx,
                ));
                slots[SLOT_BRIEF_AREA as usize] = Some(
                    UiSurface::col()
                        .p_3()
                        .gap_1()
                        .child(UiSurface::heading_xs(
                            "Request brief · up to 8,000 characters",
                        ))
                        .child(Textarea::new(&i.brief).h(px(128.)).disabled(frozen))
                        .into_any_element(),
                );
                if let Some(chk) = self.ui.draft_check.clone() {
                    slots[SLOT_FINDINGS as usize] = notes_ui(
                        (
                            "imd-findings",
                            "Disclosure findings",
                            "Filter disclosure findings",
                        ),
                        &chk.disclosure_scan.findings,
                        self.ui.search_gen,
                        w,
                        cx,
                    );
                }
                if let Some(pre) = self.ui.preflight.clone() {
                    slots[SLOT_BLOCKERS as usize] = notes_ui(
                        ("imd-blockers", "Blockers", "Filter blockers"),
                        &pre.blockers,
                        self.ui.search_gen,
                        w,
                        cx,
                    );
                    slots[SLOT_SUGGESTIONS as usize] = notes_ui(
                        ("imd-suggestions", "Suggestions", "Filter suggestions"),
                        &pre.suggestions,
                        self.ui.search_gen,
                        w,
                        cx,
                    );
                }
            }
            if self.ui.section == Sec::Activity
                && self.ui.act_flt == ActFlt::Mine
                && !s.orders.is_empty()
            {
                let (q, search) = search_box(
                    "imd-ord-flt",
                    "Search orders, payments and recipients",
                    s.orders.len(),
                    self.ui.search_gen,
                    w,
                    cx,
                );
                slots[SLOT_ORDERS_SEARCH as usize] = search.map(IntoElement::into_any_element);
                let rows = s
                    .orders
                    .iter()
                    .enumerate()
                    .filter_map(|(n, o)| {
                        if !self.ui.ord_flt.includes(o) {
                            return None;
                        }
                        if q.is_empty() {
                            return Some(n);
                        }
                        let (pay, tx) = pay_text(&o.payment_track);
                        let parts = [
                            o.operation_id.as_str(),
                            o.order_id.as_deref().unwrap_or_default(),
                            o.pay_to.as_str(),
                            pay.as_str(),
                            tx.unwrap_or_default(),
                            &adm_text(&o.admission_track),
                            &amt(&o.amount_atomic, "IMD"),
                        ];
                        has_q(&q, &parts).then_some(n)
                    })
                    .collect();
                slots[SLOT_ORDERS_VLIST as usize] =
                    Some(vlist("imd-orders", rows, 298., cx, Self::order_row));
            }
            if self.ui.section == Sec::Settings {
                let dis = self.busy() || s.journal_load_error.is_some();
                policy_input = i.policy_input(self.ui.req_opt_in_pol, cx);
                let grant = self.grant(s, i, cx);
                grant_valid = grant.is_some();
                if payer(s).is_some() {
                    slots[SLOT_RPC_IN as usize] = Some(Row::input(
                        "Secondary Ethereum RPC URL (optional)",
                        "",
                        "imd-rpc-in",
                        &i[F::Rpc],
                        self.busy(),
                        cx,
                    ));
                }
                let mut pol_col = UiSurface::col();
                for (l, id, f) in POLICY_FIELDS {
                    pol_col = pol_col.child(Row::input(l, "", id, &i[f], dis, cx));
                }
                slots[SLOT_POLICY_FIELDS as usize] = Some(pol_col.into_any_element());
                let g_hint = pick(
                    !grant_valid,
                    "Choose a positive, bounded allowance within your saved cumulative cap.",
                    "",
                );
                slots[SLOT_PERMIT_IN as usize] = Some(Row::input(
                    "Allowance in IMD",
                    g_hint,
                    "imd-permit-in",
                    &i[F::Permit],
                    dis,
                    cx,
                ));
                slots[SLOT_UNKNOWN_ACTIONS as usize] = notes_ui(
                    (
                        "imd-unknown-actions",
                        "Unknown server actions",
                        "Filter server actions",
                    ),
                    &s.capabilities.unknown_server_actions,
                    self.ui.search_gen,
                    w,
                    cx,
                );
                let files: Vec<_> = s
                    .quarantined_items
                    .iter()
                    .map(|(n, sz)| format!("{n} · {}", Format::bytes(*sz)))
                    .collect();
                slots[SLOT_QUARANTINE as usize] = notes_ui(
                    (
                        "imd-quarantine",
                        "Quarantine · file names and sizes only",
                        "Filter quarantined files",
                    ),
                    &files,
                    self.ui.search_gen,
                    w,
                    cx,
                );
            }
        }
        let can_q = snap.as_ref().is_some_and(|s| self.can_quote(s));
        let can_p = snap
            .as_ref()
            .zip(self.ui.quote.as_ref())
            .is_some_and(|(s, q)| self.can_pay(s, q));
        let perm_ok = snap.as_ref().is_some_and(|s| self.permit_ok(s));
        let inp = ImdViewInput {
            section: self.ui.section,
            act_flt: self.ui.act_flt,
            ord_flt: self.ui.ord_flt,
            preview: self.mode != BreakUiMode::Normal,
            online: self.online(),
            busy: self.busy(),
            local_busy: self.slots[Lane::Local as usize].busy,
            inspect_busy: self.slots[Lane::Inspect as usize].busy,
            watch_busy: self.slots[Lane::Watch as usize].busy,
            local_nft_busy: self.slots[Lane::LocalNft as usize].busy,
            wallet_or_paid_busy: self.slots[Lane::Wallet as usize].busy
                || self.slots[Lane::Paid as usize].busy,
            presence_active: self.ui.presence_lane.is_some(),
            links_allowed: self.posture.links_allowed(),
            via_tor: self.via_tor,
            cooldown_secs: self.ui.cooldown(),
            reply_live: self.ui.reply.as_ref().map(|r| !r.from_cache),
            cached_as_of: self.ui.cached().map(|c| c.as_of.as_str()),
            back_route: self.ui.stack.last(),
            current_route: self.ui.route.as_ref(),
            current_page: self.ui.page(),
            snap: snap.as_ref(),
            has_inputs: self.ui.inputs.is_some(),
            local_seats: &self.ui.local_seats,
            onchain: self.ui.onchain.as_ref(),
            contract_bad: self.ui.contract_bad,
            watch_targets_val: &watch_targets_val,
            watch_label_val: &watch_label_val,
            has_watch_filter: slots[SLOT_WATCH_FILTER as usize].is_some(),
            kind: self.ui.kind,
            steps: self.ui.steps,
            submitting: self.ui.submitting,
            source_url_bad,
            brief_empty,
            reviewing_proposal: self.ui.proposal_id.is_some(),
            draft_check: self.ui.draft_check.as_ref(),
            preflight: self.ui.preflight.as_ref(),
            quote: self.ui.quote.as_ref(),
            req_opt_in: self.ui.req_opt_in,
            can_quote: can_q,
            can_pay: can_p,
            has_orders_search: slots[SLOT_ORDERS_SEARCH as usize].is_some(),
            req_opt_in_pol: self.ui.req_opt_in_pol,
            policy_input,
            permit_opt_in: self.ui.permit_opt_in,
            permit_ok: perm_ok,
            grant_valid,
            has_findings: slots[SLOT_FINDINGS as usize].is_some(),
            has_blockers: slots[SLOT_BLOCKERS as usize].is_some(),
            has_suggestions: slots[SLOT_SUGGESTIONS as usize].is_some(),
            has_unknown_actions: slots[SLOT_UNKNOWN_ACTIONS as usize].is_some(),
            has_quarantine: slots[SLOT_QUARANTINE as usize].is_some(),
        };
        let blocks = build_imd_blocks(&inp);
        render_view_blocks_with_slots(
            blocks,
            Self::dispatch_cmd,
            move |slot, _| slots.get_mut(slot as usize).and_then(Option::take),
            cx,
        )
        .flex_shrink_0()
    }
}

// Preview data never opens a profile, contacts IMD or asks the OS for wallet access.
#[cfg(feature = "pack-work-markets")]
fn preview(mode: BreakUiMode) -> ImdUi {
    let n_rows = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => 0,
        BreakUiMode::One => 1,
        BreakUiMode::WorstCase => 8,
        BreakUiMode::Huge => 1_000,
    };
    let seed = ImdPreviewSeed {
        n_rows,
        worst: mode == BreakUiMode::WorstCase,
        worst_name: BreakUiHarness::WORST_NAME,
        worst_hash: BreakUiHarness::WORST_HASH,
        worst_cjk: BreakUiHarness::WORST_CJK_RTL,
        worst_markup: BreakUiHarness::WORST_MARKUP,
        worst_emoji: BreakUiHarness::WORST_ZWJ_EMOJI,
        worst_url: BreakUiHarness::WORST_URL,
    };
    let b = build_preview_bundle(&seed, amt);
    ImdUi {
        snap: Some(Snap {
            watchlist: b.watchlist,
            watchlist_load_error: None,
            cached_pages: b.cached_pages,
            quarantined_items: b.quarantined_items,
            wallet_status: b.wallet_status,
            wallet_load_error: b.wallet_load_error,
            policy: b.policy,
            orders: b.orders,
            has_uncertain_orders: b.has_uncertain_orders,
            journal_load_error: None,
            proposals: b.proposals,
            proposals_load_error: None,
            capabilities: b.capabilities,
            action_graph: b.action_graph,
            tor_endpoint_ready: false,
            service_generation: 0,
            policy_epoch: 0,
        }),
        onchain: b.onchain,
        draft_check: b.draft_check,
        preflight: b.preflight,
        quote: b.quote,
        ..Default::default()
    }
}
