//! Window-local IMD explorer, disclosure review and owner-approved Ethereum requests.

use super::pick;
use super::schema::WorkTabId;
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, capped_field, choice_set,
    spawn_blocking_guarded, work_subview_visible,
};
use super::state::WorkWorkbenchView;
use crate::spheres::settings::SettingsAnchor;
use crate::spheres::shared_integration::{default_struct, open_external_url_confirm_dialog};
use crate::state::{AppSession, CancelTask, CloakSphere, GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::credentials::to_eip55_checksum;
use cloak_core::imd::{
    CachedImdSnapshot, ImdActionGraph, ImdController, ImdDraftCheckReply, ImdInspectReply,
    eip712::{
        IMD_CANONICAL_PAY_TO, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, IMD_MAINNET_TOKEN_DECIMALS,
        IMD_PERMIT2_CONTRACT, PayerAccountKind, ReviewedPaymentInput, format_atomic_units,
        parse_nonzero_address, parse_u256_be, u256_is_unlimited_approval,
    },
    journal::{
        ImdTokenCapRule, ImdTokenSpendPolicy, OrderAdmissionTrack as Adm, OrderPaymentTrack as Pay,
    },
    models::{
        ImdCapabilityMatrix, ImdFactRow, ImdListRow, ImdPageSection, ImdPageView, ImdProgress,
        ImdRoute, ImdTone, ImdWatchEntry, MIN_VALID_UNIX_SECS, parse_imd_lookup,
    },
    paid_flow::{
        CLOAK_TESTED_MAX_GOAL_STEPS, ImdOrderStatusSummary as Order, ImdPreparedQuote,
        ImdProposalState, ImdRemotePreflightResult, ImdRequestProposal,
    },
    wallet::{ImdLocalWalletStatus, ImdOnChainWalletStatus},
};
use cloak_core::storage::{SecretBacking, SecretBackingStatus};
use cloak_desktop_service::{
    DesktopService, ImdPermit2Input, ImdPreflightInput, ImdQuoteInput, ImdServiceSnapshot,
    ImdSpendPolicyInput, ImdSubmitQuoteInput, PresenceEvidence, ServiceError, imd_compare_atomic,
    imd_decimal_to_atomic_string, imd_format_atomic_display, imd_parse_watch_batch,
};
use cloak_ui_kit::{
    ActionBar, BreakUiHarness, BreakUiMode, Btn, ConfirmSheet, CopySecretButton, EmptyState,
    FormPageBuilder, Format, InputCap, MeterCard, MetricStrip, NoticeTone, PostureBanner, Row,
    SearchInput, SectionTabs, StatusPill, TextareaCapGuard, UiSurface, VirtualList,
};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    input::{InputEvent, InputState, TextareaState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::ops::Index;
use std::time::Duration;
use uuid::Uuid;

type Cx<'a> = Context<'a, ImdPanelView>;
type Field = Entity<InputState>;
type Snap = ImdServiceSnapshot;

const DEC: u8 = IMD_MAINNET_TOKEN_DECIMALS;
const OUTPUTS: &[(&str, &str)] = &[
    ("report", "Report"),
    ("website", "Website"),
    ("research_goal", "Research Goal"),
];
const STEPS: &[(u32, &str)] = &[
    (1, "1"),
    (2, "2"),
    (3, "3"),
    (4, "4"),
    (5, "5"),
    (6, "6"),
    (7, "7"),
    (8, "8"),
];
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
const SEC_TABS: [(Sec, &str); 4] = [
    (Sec::Workers, "Workers"),
    (Sec::Request, "Request"),
    (Sec::Activity, "Activity"),
    (Sec::Settings, "Wallet & Settings"),
];
const ACT_TABS: [(ActFlt, &str); 3] = [
    (ActFlt::Network, "Network"),
    (ActFlt::Watching, "Watching"),
    (ActFlt::Mine, "Mine"),
];
const ORD_TABS: [(OrdFlt, &str); 4] = [
    (OrdFlt::All, "All"),
    (OrdFlt::ActionNeeded, "Action needed"),
    (OrdFlt::Active, "Active"),
    (OrdFlt::Settled, "Settled"),
];
const IDENTS: [(&str, &str, &str); 4] = [
    (
        "Watched targets",
        "Public 0x addresses and #seat IDs. Watching grants no control.",
        "Read-only",
    ),
    (
        "Seat ownership",
        "Only the owner can manage a seat on explorer.imd.fun.",
        "External",
    ),
    (
        "Requester wallet",
        "Pays for IMD work separately from your other wallets.",
        "Dedicated",
    ),
    (
        "Managed local workers",
        "Unavailable pending a license.",
        "Unavailable",
    ),
];
const POLICY_FIELDS: [(&str, &str, F); 3] = [
    ("Recipient (payTo)", "imd-recip-in", F::Recip),
    ("Per-request cap in IMD", "imd-per-req-in", F::PerReq),
    ("Cumulative cap in IMD", "imd-cum-in", F::Cum),
];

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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Sec {
    #[default]
    Workers,
    Request,
    Activity,
    Settings,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ActFlt {
    #[default]
    Network,
    Watching,
    Mine,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum OrdFlt {
    #[default]
    All,
    ActionNeeded,
    Active,
    Settled,
}

#[derive(Default)]
enum Seats {
    #[default]
    Unchecked,
    NoneOwned,
    Owns(Vec<u64>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Local = 0,
    Inspect = 1,
    Wallet = 2,
    Paid = 3,
    LocalNft = 4,
    Watch = 5,
}

struct Inputs {
    f: Vec<Field>,
    last_src: String,
    brief: Entity<TextareaState>,
    last_brief: String,
    brief_cap: TextareaCapGuard,
    _sub: Subscription,
    hydrated: Option<ImdTokenSpendPolicy>,
}

impl Index<F> for Inputs {
    type Output = Field;
    fn index(&self, k: F) -> &Field {
        &self.f[k as usize]
    }
}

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

fn amt(atomic: &str, sym: &str) -> String {
    let c = imd_format_atomic_display(atomic, DEC, "", false);
    if imd_decimal_to_atomic_string(&c, DEC).as_deref() == Some(atomic) {
        imd_format_atomic_display(atomic, DEC, sym, !sym.is_empty())
    } else {
        format_atomic_units(atomic, DEC, sym)
            .map(|s| s.trim_end().to_owned())
            .unwrap_or_else(|_| format!("{atomic} atomic units"))
    }
}

fn cap_rule(p: &ImdTokenSpendPolicy) -> Option<&ImdTokenCapRule> {
    p.rules.get(&ImdTokenCapRule::key(
        IMD_MAINNET_CHAIN_ID,
        IMD_MAINNET_TOKEN,
    ))
}

fn payer(s: &Snap) -> Option<&str> {
    s.wallet_status
        .as_ref()
        .filter(|w| w.configured)?
        .address
        .as_deref()
}

fn pol_ready(s: &Snap) -> bool {
    s.policy
        .as_ref()
        .is_some_and(|p| !p.allowed_recipients.is_empty() && cap_rule(p).is_some())
}

fn quote_secs(q: &ImdPreparedQuote) -> u64 {
    let e = q.review.expires_at;
    pick(
        e < MIN_VALID_UNIX_SECS as u64,
        0,
        e.saturating_sub(Utc::now().timestamp().max(0) as u64),
    )
}

fn owned_seats(page: &ImdPageView) -> Vec<u64> {
    let mut s: Vec<_> = page
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter_map(|r| match &r.target {
            Some(ImdRoute::Worker(id)) => Some(*id),
            _ => None,
        })
        .collect();
    s.sort_unstable();
    s.dedup();
    s
}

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
        let parsed = msg
            .split_once("until ")
            .and_then(|(_, t)| t.split_once(')'))
            .and_then(|(d, _)| DateTime::parse_from_rfc3339(d).ok());
        if let Some(u) = parsed {
            self.rate_until = self.rate_until.max(Some(u.with_timezone(&Utc)));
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

struct ImdPanelView {
    workspace: WeakEntity<WorkspaceWindow>,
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

pub(super) fn refresh_imd_panel(window_id: &str, cx: &mut App) {
    if let Some(p) = WindowPanelRegistry::<ImdPanelView>::get(window_id, cx) {
        cx.defer(move |cx| p.update(cx, |v, cx| v.refresh(cx)));
    }
}

pub(super) fn suspend_imd_panel(window_id: &str, locked: bool, cx: &mut App) {
    if let Some(p) = WindowPanelRegistry::<ImdPanelView>::get(window_id, cx) {
        p.update(cx, |v, _| v.suspend(locked));
    }
}

impl Drop for ImdPanelView {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

impl ImdPanelView {
    fn new(work: &WorkWorkbenchView, owner: WeakEntity<WorkWorkbenchView>, cx: &mut Cx) -> Self {
        cx.observe(&work.session, |v, _, cx| v.sync(cx)).detach();
        if let Some(wb) = owner.upgrade() {
            cx.observe(&wb, |v, _, cx| v.sync(cx)).detach();
        }
        if let Some(ws) = work.workspace.upgrade() {
            cx.observe(&ws, |v, _, cx| v.sync(cx)).detach();
        }
        Self {
            workspace: work.workspace.clone(),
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
        self.workspace.upgrade().is_some()
            && self.work_view.upgrade().is_some()
            && work_subview_visible(&self.workspace, &self.work_view, WorkTabId::Imd, cx)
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

    fn create_wallet(&mut self, cx: &mut Cx) {
        self.local(
            Lane::Wallet,
            cx,
            |svc| svc.imd_create_wallet(),
            |v, _, cx| {
                v.ui.notices
                    .succeed("Dedicated IMD wallet created. Save a new .cloakvault backup.");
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
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |win, cx| win.select_sphere(CloakSphere::Chat, w, cx));
        }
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

    fn shortfalls(&self, q: &ImdPreparedQuote) -> Vec<&'static str> {
        if self.ui.contract_bad {
            return vec!["This wallet is a contract. IMD requires an EOA or EIP-7702 account."];
        }
        let Some(st) = &self.ui.onchain else {
            return vec!["Refresh balances to check the payer, IMD, gas and Permit2 allowance."];
        };
        let a = &q.review.amount_atomic;
        [
            (
                !st.payer_address.eq_ignore_ascii_case(&q.review.payer),
                "Refresh balances for the wallet named in the quote.",
            ),
            (
                imd_compare_atomic(&st.token_balance_atomic, a).is_lt(),
                "The IMD balance is below the quoted amount.",
            ),
            (
                imd_compare_atomic(&st.permit2_allowance_atomic, a).is_lt(),
                "The Permit2 allowance is below the quoted amount.",
            ),
            (!st.has_minimum_gas, "Add ETH for gas before paying."),
            (
                st.unlimited_allowance_detected,
                "Revoke the unlimited allowance and set a bounded amount.",
            ),
        ]
        .into_iter()
        .filter_map(|(b, m)| b.then_some(m))
        .collect()
    }

    fn can_pay(&self, s: &Snap, q: &ImdPreparedQuote) -> bool {
        self.can_quote(s)
            && quote_secs(q) > 0
            && self.shortfalls(q).is_empty()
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
}

fn has_q(q: &str, parts: &[&str]) -> bool {
    q.is_empty() || parts.iter().any(|s| s.to_lowercase().contains(q))
}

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

fn notes_ui(
    spec: (&'static str, &'static str, &'static str),
    lines: &[String],
    g: u64,
    w: &mut Window,
    cx: &mut Cx,
) -> Option<Div> {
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
            .child(list),
    )
}

fn add_notes(
    p: FormPageBuilder,
    spec: (&'static str, &'static str, &'static str),
    lines: &[String],
    g: u64,
    w: &mut Window,
    cx: &mut Cx,
) -> FormPageBuilder {
    match notes_ui(spec, lines, g, w, cx) {
        Some(blk) => p.standalone(blk, cx),
        None => p,
    }
}

fn warn(msg: impl Into<SharedString>, cx: &App) -> Div {
    PostureBanner::new(NoticeTone::SecurityOrange, msg).render(cx)
}

fn copy_row(id: &str, lbl: &str, text: &str, dis: bool, cx: &App) -> AnyElement {
    let b = CopySecretButton::labeled(format!("{id}-copy"), "Copy", text.to_owned(), dis);
    Row::selectable(id.to_owned(), lbl.to_owned(), text.to_owned(), true, b, cx)
}

fn add_check(
    p: FormPageBuilder,
    spec: (&'static str, &'static str, &'static str),
    state: (bool, bool),
    set: fn(&mut ImdUi, bool),
    cx: &Cx,
) -> FormPageBuilder {
    let cb = cx.listener(move |v, yes: &bool, _, cx| {
        set(&mut v.ui, *yes);
        cx.notify();
    });
    p.check(spec.0, "", (spec.1, spec.2, state.0, state.1), cb, cx)
}

fn watched<'a>(s: &'a Snap, r: &ImdRoute) -> Option<&'a ImdWatchEntry> {
    s.watchlist.iter().find(|e| match r {
        ImdRoute::Wallet(a) => e.kind == "wallet" && e.value.eq_ignore_ascii_case(a),
        ImdRoute::Worker(n) => e.kind == "seat" && e.value.parse::<u64>().ok() == Some(*n),
        _ => false,
    })
}

fn seat_sum(ids: &[u64]) -> String {
    let c = Format::plural(ids.len(), "Seat NFT", "Seat NFTs");
    let ns = ids
        .iter()
        .take(6)
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(", ");
    if ns.is_empty() {
        c
    } else {
        format!("{c} · {ns}")
    }
}

fn portfolio(ws: &[ImdWatchEntry]) -> String {
    let w = ws.iter().filter(|e| e.kind == "wallet").count();
    let s = ws.iter().filter(|e| e.kind == "seat").count();
    match (w, s) {
        (0, 0) => "No watched wallets or seats yet.".into(),
        (n, 0) => Format::plural(n, "wallet", "wallets"),
        (0, n) => Format::plural(n, "seat", "seats"),
        _ => format!(
            "{} · {}",
            Format::plural(w, "wallet", "wallets"),
            Format::plural(s, "seat", "seats")
        ),
    }
}

fn pay_text(t: &Pay) -> (String, Option<&str>) {
    match t {
        Pay::NotRequired => ("Not required".into(), None),
        Pay::Quoted => ("Quoted".into(), None),
        Pay::SignedPending => ("Signed, pending confirmation".into(), None),
        Pay::Confirmed { tx_hash, .. } => ("Confirmed".into(), tx_hash.as_deref()),
        Pay::Refunded { tx_hash } => ("Refunded".into(), tx_hash.as_deref()),
        Pay::Uncertain { reason } => (format!("Uncertain · {reason}"), None),
        Pay::Failed { reason } => (format!("Failed · {reason}"), None),
    }
}

fn adm_text(t: &Adm) -> String {
    match t {
        Adm::NotSubmitted => "Not submitted".into(),
        Adm::Pending => "Pending".into(),
        Adm::Expired => "Expired".into(),
        Adm::Accepted { job_id, goal_id } => {
            let mut s = "Accepted".to_owned();
            if let Some(id) = job_id {
                s.push_str(&format!(" · Job {id}"));
            }
            if let Some(id) = goal_id {
                s.push_str(&format!(" · Goal {id}"));
            }
            s
        }
        Adm::RefusedAfterPayment {
            reason,
            refund_status,
        } => {
            format!("Refused after payment · Refund {refund_status} · {reason}")
        }
    }
}

fn order_status(o: &Order) -> String {
    let id = o.order_id.as_deref().unwrap_or(&o.operation_id);
    format!(
        "Order {id} · Payment {} · Admission {}",
        pay_text(&o.payment_track).0,
        adm_text(&o.admission_track)
    )
}

fn settled(o: &Order) -> bool {
    let acc = matches!(&o.admission_track, Adm::Accepted { job_id, goal_id } if job_id.is_some() || goal_id.is_some());
    matches!(o.payment_track, Pay::Refunded { .. })
        || (matches!(o.payment_track, Pay::Confirmed { .. }) && acc)
}

impl OrdFlt {
    fn includes(self, o: &Order) -> bool {
        match self {
            Self::All => true,
            Self::ActionNeeded => {
                !settled(o)
                    && (matches!(
                        o.payment_track,
                        Pay::SignedPending
                            | Pay::Uncertain { .. }
                            | Pay::Confirmed { .. }
                            | Pay::Failed { .. }
                    ) || matches!(o.admission_track, Adm::RefusedAfterPayment { .. }))
            }
            Self::Active => {
                matches!(o.payment_track, Pay::Quoted | Pay::SignedPending)
                    || matches!(o.admission_track, Adm::Pending)
            }
            Self::Settled => {
                matches!(
                    o.payment_track,
                    Pay::Confirmed { .. } | Pay::Refunded { .. }
                ) || matches!(o.admission_track, Adm::Accepted { .. })
            }
        }
    }
}

impl Render for ImdPanelView {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.mount(w, cx);
        if !self.visible {
            return UiSurface::col();
        }
        let mut body = UiSurface::col()
            .flex_shrink_0()
            .child(self.header(cx))
            .children(self.ui.notices.banners(cx));
        let secs = self.ui.cooldown();
        if secs > 0 {
            body = body.child(warn(
                format!("IMD paused network requests. Retry in {secs} seconds."),
                cx,
            ));
        }
        let Some(s) = self.ui.snap.clone().filter(|_| self.ui.inputs.is_some()) else {
            let m = pick(
                self.slots[Lane::Local as usize].busy,
                "Reading saved IMD records…",
                "Refresh to read saved IMD records.",
            );
            return body.child(UiSurface::quiet(m, cx));
        };
        let errs = [
            (
                &s.wallet_load_error,
                "Wallet unavailable. Check access to your keychain or restore your .cloakvault backup.",
            ),
            (
                &s.journal_load_error,
                "Payment history unavailable. Restore the journal before spending.",
            ),
            (
                &s.proposals_load_error,
                "Proposals unavailable. Restore the saved proposals before reviewing them.",
            ),
            (
                &s.watchlist_load_error,
                "Watchlist or cache unavailable. Restore the saved files before making changes.",
            ),
        ];
        for (err, ttl) in errs {
            if let Some(d) = err {
                body = body.child(
                    PostureBanner::new(NoticeTone::ErrorRed, ttl)
                        .body(d.clone())
                        .render(cx),
                );
            }
        }
        if self.mode == BreakUiMode::Normal && !self.online() && secs == 0 {
            let def = "Check your connection and refresh IMD to resume network requests.";
            let why = s.capabilities.blocked_reason.as_deref().unwrap_or(def);
            let sb = Btn::ghost(
                "imd-settings",
                "Open Settings",
                cx.listener(|v, _, w, cx| {
                    let a = pick(
                        v.posture.offline,
                        SettingsAnchor::OfflineSession,
                        SettingsAnchor::Connections,
                    );
                    let _ = v
                        .work_view
                        .update(cx, |wk, cx| wk.open_global_settings(a, w, cx));
                }),
            );
            body = body.child(
                PostureBanner::new(NoticeTone::Neutral, why.to_owned())
                    .action(sb)
                    .render(cx),
            );
        }
        if self.ui.presence_lane.is_some() {
            body = body.child(UiSurface::quiet("Waiting for system confirmation…", cx));
        } else if self.slots[Lane::Wallet as usize].busy || self.slots[Lane::Paid as usize].busy {
            body = body.child(UiSurface::quiet("Updating IMD…", cx));
        }
        let tab: AnyElement = match self.ui.section {
            Sec::Workers => UiSurface::col()
                .child(self.guidance(&s, cx))
                .child(self.watchlist(&s, w, cx))
                .child(self.explorer(&s, w, cx))
                .into_any_element(),
            Sec::Request => self.request(&s, w, cx).into_any_element(),
            Sec::Activity => self.activity(&s, w, cx).into_any_element(),
            Sec::Settings => self.settings(&s, w, cx).into_any_element(),
        };
        body.child(tab)
    }
}

impl ImdPanelView {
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

    fn bp(
        &self,
        s: (impl Into<ElementId>, &'static str, bool),
        f: impl Fn(&mut Self, &mut Cx) + 'static,
        cx: &Cx,
    ) -> Button {
        Btn::of(
            s.0,
            s.1,
            Btn::Primary,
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

    fn create_btn(&self, l: &'static str, cx: &Cx) -> Button {
        let can = self.ui.snap.as_ref().is_some_and(|s| {
            s.wallet_load_error.is_none() && s.wallet_status.as_ref().is_some_and(|w| !w.configured)
        });
        self.bp(
            ("imd-create", l, self.busy() || !can),
            Self::create_wallet,
            cx,
        )
    }

    fn bal_btn(&self, cx: &Cx) -> Button {
        self.bg(
            (
                "imd-balances",
                "Refresh Balances",
                self.busy() || !self.online(),
            ),
            Self::balances,
            cx,
        )
    }

    fn preset_btn(&self, l: &'static str, s: &Snap, cx: &Cx) -> Button {
        let dis = self.busy() || s.journal_load_error.is_some();
        Btn::of(
            "imd-preset",
            l,
            Btn::Ghost,
            dis,
            cx.listener(|v, _, w, cx| {
                let Some(i) = &v.ui.inputs else { return };
                i.set(F::Recip, IMD_CANONICAL_PAY_TO, w, cx);
                i.set(F::PerReq, "5", w, cx);
                i.set(F::Cum, "25", w, cx);
                v.ui.req_opt_in_pol = true;
                if let Some(inp) = i.policy_input(true, cx) {
                    v.save_policy(inp, cx);
                }
            }),
        )
    }

    fn order_lock(&self, s: &Snap, cx: &Cx) -> Option<Div> {
        let msg = "A payment was interrupted. Permit2 changes are locked until you reconcile the uncertain orders.";
        s.has_uncertain_orders.then(|| {
            let b = self.bp(
                ("imd-uncertain-orders", "Go to Activity → Mine", false),
                Self::mine,
                cx,
            );
            PostureBanner::new(NoticeTone::SecurityOrange, msg)
                .action(b)
                .render(cx)
        })
    }

    fn header(&self, cx: &Cx) -> Div {
        let tabs = choice_set("imd-section", &SEC_TABS, self.ui.section, Self::section, cx);
        let cancel = self.slots[Lane::Inspect as usize].busy;
        let locked = self.busy() || self.slots[Lane::Watch as usize].busy;
        let (st, tone) = match self.ui.reply.as_ref() {
            Some(r) if !r.from_cache && self.online() => ("Live", NoticeTone::LiveGreen),
            Some(_) => ("Last known", NoticeTone::Neutral),
            None => ("Cached", NoticeTone::Neutral),
        };
        let lead = UiSurface::row_wrap()
            .child(StatusPill::label(st, tone, cx))
            .when_some(self.ui.cached(), |r, p| {
                r.child(UiSurface::quiet(format!("As of {}", p.as_of), cx))
            });
        let tl = pick(self.via_tor, "IMD: Tor", "IMD: Direct HTTPS");
        let tr = self.bg(("imd-transport", tl, locked), Self::toggle_tor, cx);
        let rf = self.bg(
            (
                "imd-refresh",
                pick(cancel, "Cancel", "Refresh"),
                !cancel && locked,
            ),
            Self::refresh,
            cx,
        );
        let bar = ActionBar::new("imd-header-actions")
            .leading(lead)
            .secondary(tr)
            .secondary(rf)
            .render(cx);
        let back = self.ui.stack.last().cloned().map(|par| {
            let b = self.bg(
                ("imd-back", "Back", false),
                move |v, cx| v.route(par.clone(), cx),
                cx,
            );
            UiSurface::bar()
                .child(b)
                .when_some(self.ui.route.as_ref(), |el, r| {
                    el.child(UiSurface::selectable_mono("imd-route", r.cache_key(), cx).flex_1())
                })
        });
        UiSurface::col().child(tabs).child(bar).children(back)
    }

    fn unblock(&self, s: &Snap, cx: &Cx) -> AnyElement {
        if s.has_uncertain_orders {
            let n = Format::plural(s.action_graph.uncertain_order_count, "order", "orders");
            let msg =
                format!("{n} awaiting confirmation. Reconcile before paying or changing Permit2.");
            let b = self.bp(
                ("imd-reconcile-link", "Reconcile Orders", false),
                Self::mine,
                cx,
            );
            return PostureBanner::new(NoticeTone::SecurityOrange, msg)
                .action(b)
                .render(cx)
                .into_any_element();
        }
        let wl = || {
            Some(self.bg(
                ("imd-wallet-link", "Open Wallet & Settings", false),
                |v, cx| v.section(Sec::Settings, cx),
                cx,
            ))
        };
        let (note, act) = if s.wallet_load_error.is_some() || s.journal_load_error.is_some() {
            (
                "Restore access to the wallet and payment history before you pay.",
                wl(),
            )
        } else if payer(s).is_none() {
            (
                "Create a separate wallet to pay for IMD requests.",
                Some(self.create_btn("Create IMD Wallet", cx)),
            )
        } else if !pol_ready(s) {
            (
                "Choose a recipient and spending limits before requesting a quote.",
                Some(self.preset_btn("Trust IMD Treasury (5 / 25 IMD)", s, cx)),
            )
        } else if self.ui.contract_bad {
            (
                "IMD does not support contract wallets. Use an EOA or EIP-7702 account.",
                wl(),
            )
        } else if let Some(st) = &self.ui.onchain {
            let (no_i, no_g) = (
                !imd_compare_atomic(&st.token_balance_atomic, "0").is_gt(),
                !st.has_minimum_gas,
            );
            if st.unlimited_allowance_detected {
                (
                    "The Permit2 allowance is unlimited. Revoke it and set a bounded amount.",
                    wl(),
                )
            } else if no_i || no_g {
                let m = match (no_i, no_g) {
                    (true, true) => "Add IMD and ETH for gas on Ethereum Mainnet.",
                    (true, false) => "Add IMD on Ethereum Mainnet.",
                    _ => "Add ETH for gas on Ethereum Mainnet.",
                };
                (m, wl())
            } else if !imd_compare_atomic(&st.permit2_allowance_atomic, "0").is_gt() {
                ("Set a bounded Permit2 allowance to pay the swarm.", wl())
            } else {
                (
                    "Wallet checks passed. Review the exact amount before paying.",
                    None,
                )
            }
        } else {
            (
                "Check the IMD balance, ETH for gas and Permit2 allowance.",
                Some(self.bal_btn(cx)),
            )
        };
        let r = act.map_or_else(|| div().into_any_element(), IntoElement::into_any_element);
        Row::custom("Readiness", Some(note.into()), r, cx).into_any_element()
    }

    fn seats_row(&self, s: &Snap, cx: &Cx) -> AnyElement {
        let txt = match &self.ui.local_seats {
            Seats::Unchecked => "Checking shares the requester address with IMD.".into(),
            Seats::NoneOwned => "No Seat NFTs found in the requester wallet.".into(),
            Seats::Owns(ids) => format!("Requester wallet · {}", seat_sum(ids)),
        };
        let busy = self.slots[Lane::LocalNft as usize].busy;
        let dis = !self.online() || busy || s.watchlist_load_error.is_some();
        let lbl = pick(busy, "Checking…", "Check Local Seat NFTs");
        let b = self.bg(("imd-check-seats", lbl, dis), Self::check_local_seats, cx);
        Row::sub("Local Seat NFTs", txt, b, cx)
    }

    fn guidance(&self, s: &Snap, cx: &Cx) -> Stateful<Div> {
        let open = self.bp(
            ("imd-open-request", "Open Request", false),
            |v, cx| v.section(Sec::Request, cx),
            cx,
        );
        let sub = concat!(
            "You can hire the swarm without a Seat NFT. ",
            "Keep seats in your external wallet and watch its 0x address or #seat IDs.",
        );
        FormPageBuilder::new("imd-guidance-wrap")
            .section_sub("imd-guidance", "What you can do right now", sub, cx)
            .kv("Watchlist", "", portfolio(&s.watchlist), cx)
            .row(self.unblock(s, cx))
            .when(payer(s).is_some(), |p| p.row(self.seats_row(s, cx)))
            .action_bar(ActionBar::new("imd-guidance-act").primary(open), cx)
            .finish(cx)
    }

    fn watchlist(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Stateful<Div> {
        let Some(i) = &self.ui.inputs else {
            return UiSurface::card("imd-watches", cx);
        };
        let (raw, lbl) = (i.get(F::Targets, cx), i.get(F::Label, cx));
        let (dis, valid) = (self.watch_dis(s), imd_parse_watch_batch(&raw).is_some());
        let bad = !raw.is_empty() && !valid;
        let add = self.bp(
            ("imd-watch-add", "Add to Watchlist", dis || !valid),
            move |v, cx| {
                v.watch(
                    raw.clone(),
                    (!lbl.is_empty()).then(|| lbl.clone()),
                    None,
                    cx,
                );
            },
            cx,
        );
        let (q, flt) = search_box(
            "imd-watch-flt",
            "Filter wallets, seats and labels",
            s.watchlist.len(),
            self.ui.search_gen,
            w,
            cx,
        );
        let rows: Vec<_> = s
            .watchlist
            .iter()
            .enumerate()
            .filter_map(|(ix, e)| {
                let parts = [e.label.as_deref().unwrap_or_default(), &e.kind, &e.value];
                has_q(q.trim_start_matches('#'), &parts).then_some(ix)
            })
            .collect();
        let Some(i) = &self.ui.inputs else {
            return UiSurface::card("imd-watches", cx);
        };
        let t_sub = "Up to 50 addresses or seat IDs, separated by commas, spaces or semicolons";
        let mut p = FormPageBuilder::new("imd-watches-wrap")
            .section_sub(
                "imd-watches",
                "Watched wallets and seats",
                portfolio(&s.watchlist),
                cx,
            )
            .input("Targets", t_sub, "imd-targets-in", &i[F::Targets], dis, cx)
            .input(
                "Label (optional)",
                "",
                "imd-label-in",
                &i[F::Label],
                dis,
                cx,
            );
        if bad {
            p = p.row(EmptyState::padded_quiet(
                "Check each 0x address and numeric seat ID.",
                cx,
            ));
        }
        p = p.action_bar(ActionBar::new("imd-watch-act").primary(add), cx);
        if let Some(f) = flt {
            p = p.row(div().px_3().py_2().child(f));
        }
        if !s.watchlist.is_empty() {
            p = p.standalone(
                vlist("imd-watches-frame", rows, 76., cx, Self::watch_row),
                cx,
            );
        }
        p.finish(cx)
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

    fn explorer(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(i) = &self.ui.inputs else {
            return UiSurface::col();
        };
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
        let hint = "Use a #seat, 0x address, job or goal UUID, or an explorer.imd.fun link.";
        let mut body = UiSurface::col()
            .child(UiSurface::section_header(
                "Find a seat, wallet, job or goal",
                Some(hint.into()),
                cx,
            ))
            .child(bar);
        let (Some(page), Some(route)) = (self.ui.page().cloned(), self.ui.route.clone()) else {
            let msg = "Refresh when connected to IMD, or inspect a saved wallet or seat.";
            return body.child(
                EmptyState::new("imd-no-page", "No results saved for this view", msg).render(cx),
            );
        };
        let chat = Btn::of(
            "imd-chat",
            "Draft in Chat",
            Btn::Ghost,
            self.mode != BreakUiMode::Normal,
            cx.listener(|v, _, w, cx| v.draft_chat(w, cx)),
        );
        let mut act = ActionBar::new("imd-explorer-act").secondary(chat);
        let raw = match &route {
            ImdRoute::Wallet(a) => Some(a.clone()),
            ImdRoute::Worker(n) => Some(format!("#{n}")),
            _ => None,
        };
        if let Some(raw) = raw {
            let ex = watched(s, &route).cloned();
            let l = pick(ex.is_some(), "Watching ✓", "Add to Watchlist");
            act = act.secondary(self.bg(
                ("imd-watch-current", l, self.watch_dis(s)),
                move |v, cx| v.watch(raw.clone(), None, ex.clone(), cx),
                cx,
            ));
        }
        body = body
            .child(UiSurface::selectable_text(
                "imd-summary",
                page.summary.clone(),
                cx,
            ))
            .child(act.render(cx));
        page.sections.iter().enumerate().fold(body, |b, (ix, sec)| {
            b.child(self.page_section(ix, sec, w, cx))
        })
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

    fn proposals(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let pend: Vec<_> = s
            .proposals
            .iter()
            .enumerate()
            .filter(|(_, p)| p.state == ImdProposalState::Prepared)
            .collect();
        if pend.is_empty() {
            return UiSurface::col();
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
        UiSurface::col()
            .child(UiSurface::heading_sm("Pending agent proposals"))
            .children(flt)
            .child(list)
    }

    fn request(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(i) = &self.ui.inputs else {
            return UiSurface::col();
        };
        let frozen = self.mode != BreakUiMode::Normal || self.ui.submitting;
        let url = i.get(F::Source, cx);
        let (bad_url, empty_b) = (
            !url.is_empty() && !url.starts_with("https://"),
            i.brief.read(cx).value().trim().is_empty(),
        );
        let klbl = OUTPUTS
            .iter()
            .find(|(k, _)| *k == self.ui.kind)
            .map_or(self.ui.kind, |(_, t)| *t);
        let kind_el: AnyElement = if frozen {
            UiSurface::quiet(klbl, cx).into_any_element()
        } else {
            SectionTabs::view_choices(
                "imd-kind",
                OUTPUTS,
                self.ui.kind,
                |v: &mut Self, k, cx| {
                    v.edit_draft();
                    v.ui.kind = k;
                    cx.notify();
                },
                cx,
            )
            .into_any_element()
        };
        let disc = self.bp(
            (
                "imd-disclosure",
                "Run Disclosure Check",
                self.busy() || bad_url || empty_b,
            ),
            Self::check_draft,
            cx,
        );
        let Some(i) = &self.ui.inputs else {
            return UiSurface::col();
        };
        let u_sub = pick(
            bad_url,
            "Use a public https:// URL without credentials.",
            "",
        );
        let mut comp = FormPageBuilder::new("imd-compose-wrap")
            .section("imd-compose", "Request output", cx)
            .sub("Output format", "", kind_el, cx);
        if self.ui.kind == "research_goal" {
            let note =
                "Purchased child jobs, schedules, claims and deployments are disabled in Cloak v1.";
            comp = if frozen {
                comp.kv(
                    "Maximum research steps",
                    note,
                    self.ui.steps.to_string(),
                    cx,
                )
            } else {
                comp.view_choices(
                    "Maximum research steps",
                    note,
                    ("imd-steps", STEPS, self.ui.steps),
                    |v: &mut Self, n, cx| {
                        v.edit_draft();
                        v.ui.steps = n.clamp(1, CLOAK_TESTED_MAX_GOAL_STEPS);
                        cx.notify();
                    },
                    cx,
                )
            };
        }
        let comp = comp
            .input(
                "Public source URL (optional)",
                u_sub,
                "imd-source-in",
                &i[F::Source],
                frozen,
                cx,
            )
            .textarea(
                "Request brief · up to 8,000 characters",
                "",
                ("imd-brief-in", 128., frozen),
                &i.brief,
                cx,
            )
            .action_bar(ActionBar::new("imd-compose-act").primary(disc), cx)
            .finish(cx);
        let mut body = UiSurface::col()
            .children(self.order_lock(s, cx))
            .child(self.proposals(s, w, cx));
        if self.ui.proposal_id.is_some() {
            body = body.child(UiSurface::quiet(
                "Reviewing an agent proposal. Editing it creates a separate request.",
                cx,
            ));
        }
        body = body.child(comp);
        if let Some(chk) = self.ui.draft_check.clone() {
            let ok = chk.disclosure_scan.passed;
            let tone = pick(ok, NoticeTone::LiveGreen, NoticeTone::SecurityOrange);
            let ttl = pick(
                ok,
                "Disclosure check passed",
                "Disclosure blocked. Edit the brief or URL and check again.",
            );
            let act = ok.then(|| {
                let dis = self.busy() || !self.posture.links_allowed();
                Btn::of(
                    "imd-open-explorer",
                    "Open on explorer.imd.fun ↗",
                    Btn::Ghost,
                    dis,
                    cx.listener(|v, _, w, cx| v.handoff(w, cx)),
                )
                .into_any_element()
            });
            body = body.child(
                PostureBanner::new(tone, ttl)
                    .body(chk.boundary_notice)
                    .maybe_action(act)
                    .render(cx),
            );
            let spec = (
                "imd-findings",
                "Disclosure findings",
                "Filter disclosure findings",
            );
            body = body.children(notes_ui(
                spec,
                &chk.disclosure_scan.findings,
                self.ui.search_gen,
                w,
                cx,
            ));
        }
        body.child(self.checkout(s, w, cx))
    }

    fn checkout(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let ok = self
            .ui
            .draft_check
            .as_ref()
            .is_some_and(|d| d.disclosure_scan.passed);
        let pre_b = self.bg(
            (
                "imd-preflight",
                "Check Preflight",
                self.busy() || !self.online() || !ok,
            ),
            Self::preflight,
            cx,
        );
        let q_b = self.bp(
            ("imd-quote", "Request Quote", !self.can_quote(s)),
            Self::quote,
            cx,
        );
        let sub = concat!(
            "Preflight sends the checked brief and public URL to IMD. ",
            "Payment requires a separate system confirmation.",
        );
        let mut p =
            FormPageBuilder::new("imd-paid-wrap").section_sub("imd-paid", "Paid request", sub, cx);
        if !s.has_uncertain_orders {
            p = p.row(self.unblock(s, cx));
        }
        let chk = (
            "Mainnet confirmation",
            "imd-request-opt",
            "Allow Ethereum Mainnet IMD spend for this request",
        );
        p = add_check(
            p,
            chk,
            (self.ui.req_opt_in, self.busy()),
            |u, on| {
                u.req_opt_in = on;
                u.quote = None;
            },
            cx,
        )
        .action_bar(
            ActionBar::new("imd-paid-act").secondary(pre_b).primary(q_b),
            cx,
        );
        if let Some(pre) = self.ui.preflight.clone() {
            let ready = pre.blockers.is_empty()
                && !pre.proposes_purchased_child_jobs
                && pre.kind == self.ui.kind;
            let st = pre
                .effective_max_steps
                .map_or_else(String::new, |n| format!("Up to {n} research steps"));
            p = p.kv(
                pick(ready, "Preflight ready", "Preflight blocked"),
                st,
                "",
                cx,
            );
            if let Some(sum) = pre.plan_summary {
                p = p.row(
                    div()
                        .px_3()
                        .py_2()
                        .child(UiSurface::selectable_text("imd-plan", sum, cx)),
                );
            }
            p = add_notes(
                p,
                ("imd-blockers", "Blockers", "Filter blockers"),
                &pre.blockers,
                self.ui.search_gen,
                w,
                cx,
            );
            p = add_notes(
                p,
                ("imd-suggestions", "Suggestions", "Filter suggestions"),
                &pre.suggestions,
                self.ui.search_gen,
                w,
                cx,
            );
        }
        UiSurface::col()
            .child(p.finish(cx))
            .when_some(self.ui.quote.as_ref(), |el, q| {
                el.child(self.quote_card(s, q, cx))
            })
    }

    fn quote_card(&self, s: &Snap, q: &ImdPreparedQuote, cx: &Cx) -> Stateful<Div> {
        let (prev, r, secs) = (self.mode != BreakUiMode::Normal, &q.review, quote_secs(q));
        let exp = if secs == 0 {
            "Expired".into()
        } else if prev {
            "Preview quote · expires January 1, 2100".into()
        } else {
            format!("Expires in {secs} seconds")
        };
        let rows = [
            ("imd-pay-to", "Recipient", r.pay_to.as_str()),
            ("imd-payer", "From", r.payer.as_str()),
            ("imd-quote-id", "Quote ID", r.quote_id.as_str()),
            (
                "imd-hash",
                "Reviewed payload hash",
                q.reviewed_payload_hash.as_str(),
            ),
        ]
        .map(|(id, l, t)| copy_row(id, l, t, prev, cx));
        let close = cx.listener(|v, _, _, cx| {
            v.ui.quote = None;
            cx.notify();
        });
        let ttl = format!("Review payment · {}", amt(&r.amount_atomic, "IMD"));
        let mut sheet = ConfirmSheet::clear_sign("imd-quote-review", ttl, "imd-quote-close", close)
            .subtitle(format!("Ethereum Mainnet (eip155:1) · {exp}"))
            .extra(UiSurface::selectable_text(
                "imd-action",
                format!("{} · Order {}", r.action, q.order_id),
                cx,
            ))
            .extra(UiSurface::group_rows("imd-quote-details", rows, cx));
        if !r.pay_to.eq_ignore_ascii_case(IMD_CANONICAL_PAY_TO) {
            let m = "This recipient differs from the verified IMD treasury. Check the address before paying.";
            sheet = sheet.warning(NoticeTone::SecurityOrange, m, None);
        }
        if secs == 0 {
            sheet = sheet.extra(warn(
                "Quote expired. Request a fresh quote to continue.",
                cx,
            ));
        }
        let issues = self.shortfalls(q);
        for issue in &issues {
            sheet = sheet.extra(warn(*issue, cx));
        }
        let pay = self.bp(
            ("imd-pay", "Approve & Pay", !self.can_pay(s, q)),
            Self::approve_quote,
            cx,
        );
        let mut bar = ActionBar::new("imd-quote-actions").primary(pay);
        if !issues.is_empty() {
            let wl = self.bg(
                ("imd-quote-wallet", "Open Wallet & Settings", false),
                |v, cx| v.section(Sec::Settings, cx),
                cx,
            );
            bar = bar.secondary(self.bal_btn(cx)).secondary(wl);
        }
        sheet.action_bar(bar, cx).render(cx)
    }

    fn activity(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let tabs = choice_set(
            "imd-activity",
            &ACT_TABS,
            self.ui.act_flt,
            |v, f, cx| {
                v.ui.act_flt = f;
                v.section(Sec::Activity, cx);
            },
            cx,
        );
        let body: AnyElement = match self.ui.act_flt {
            ActFlt::Network => self.explorer(s, w, cx).into_any_element(),
            ActFlt::Watching => self.watchlist(s, w, cx).into_any_element(),
            ActFlt::Mine => self.orders(s, w, cx).into_any_element(),
        };
        UiSurface::col().child(tabs).child(body)
    }

    fn orders(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let dis =
            self.busy() || !self.online() || payer(s).is_none() || s.journal_load_error.is_some();
        let rec = self.bg(
            ("imd-recover", "Recover Past Orders", dis),
            Self::recover,
            cx,
        );
        let head = ActionBar::new("imd-orders-head")
            .leading(UiSurface::heading_sm("My orders"))
            .secondary(rec)
            .render(cx);
        let flts = choice_set(
            "imd-orders-filter",
            &ORD_TABS,
            self.ui.ord_flt,
            |v, f, cx| {
                v.ui.ord_flt = f;
                cx.notify();
            },
            cx,
        );
        let body = UiSurface::col().child(head).child(flts);
        if s.orders.is_empty() {
            let m = "Recover past orders with the requester wallet, or start a new request.";
            return body.child(EmptyState::new("imd-no-orders", "No orders saved", m).render(cx));
        }
        let ph = "Search orders, payments and recipients";
        let (q, search) = search_box("imd-ord-flt", ph, s.orders.len(), self.ui.search_gen, w, cx);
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
        body.children(search)
            .child(vlist("imd-orders", rows, 298., cx, Self::order_row))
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

    fn settings(&self, s: &Snap, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(i) = &self.ui.inputs else {
            return UiSurface::col();
        };
        let (prev, dis, can_ch) = (
            self.mode != BreakUiMode::Normal,
            self.busy() || s.journal_load_error.is_some(),
            self.permit_ok(s),
        );
        let (pol_in, grant) = (
            i.policy_input(self.ui.req_opt_in_pol, cx),
            self.grant(s, i, cx),
        );
        let pol_none = pol_in.is_none();
        let save_pol = self.bp(
            ("imd-save-policy", "Save Spend Policy", dis || pol_none),
            move |v, cx| {
                if let Some(inp) = &pol_in {
                    v.save_policy(inp.clone(), cx);
                }
            },
            cx,
        );
        let opt_need = s.policy.as_ref().is_none_or(|p| p.mainnet_opt_in_required);
        let perm_dis = !can_ch || grant.is_none() || (opt_need && !self.ui.permit_opt_in);
        let rev_b = self.bg(
            ("imd-revoke", "Revoke Permit2 (0)", !can_ch),
            |v, cx| v.permit(true, cx),
            cx,
        );
        let app_b = self.bp(
            ("imd-permit", "Approve Permit2", perm_dis),
            |v, cx| v.permit(false, cx),
            cx,
        );
        let w_sub =
            "This Ethereum wallet pays for requests. Include it in your next .cloakvault backup.";
        let mut p = FormPageBuilder::new("imd-settings-page").section_sub(
            "imd-wallet",
            "Dedicated IMD requester wallet",
            w_sub,
            cx,
        );
        if let Some(addr) = payer(s) {
            let chk = parse_nonzero_address(addr)
                .map(|b| to_eip55_checksum(&b))
                .unwrap_or_else(|_| addr.into());
            p = p.row(copy_row(
                "imd-wallet-address",
                "Ethereum address",
                &chk,
                prev,
                cx,
            ));
            if let Some(ws) = &s.wallet_status {
                let b = &ws.backing;
                p = if b.is_os_managed {
                    p.sub(
                        "Key backing",
                        "",
                        StatusPill::label(
                            format!("OS Keychain · {}", b.label),
                            NoticeTone::Neutral,
                            cx,
                        ),
                        cx,
                    )
                } else {
                    p.row(
                        PostureBanner::new(
                            NoticeTone::SecurityOrange,
                            format!("{} · {}", b.label, b.description),
                        )
                        .padded(cx),
                    )
                };
            }
            p = p
                .input(
                    "Secondary Ethereum RPC URL (optional)",
                    "",
                    "imd-rpc-in",
                    &i[F::Rpc],
                    self.busy(),
                    cx,
                )
                .action_bar(
                    ActionBar::new("imd-wallet-act").secondary(self.bal_btn(cx)),
                    cx,
                )
                .row(self.seats_row(s, cx));
        } else if s.wallet_load_error.is_none() {
            let cb = self.create_btn("Create Dedicated IMD Wallet", cx);
            p = p.action_bar(ActionBar::new("imd-wallet-create").primary(cb), cx);
        }
        if self.ui.contract_bad {
            let m = "Contract wallets are unsupported. Use an EOA or an EIP-7702 wallet.";
            p = p.banner(NoticeTone::SecurityOrange, m, None, cx);
        }
        if let Some(st) = &self.ui.onchain {
            let acct = match st.payer_kind {
                PayerAccountKind::Eoa => "EOA",
                PayerAccountKind::Eip7702Delegated => "EIP-7702",
            };
            let tiles = [
                (
                    "IMD Balance",
                    amt(&st.token_balance_atomic, "IMD"),
                    "Ethereum Mainnet",
                ),
                (
                    "ETH Gas Balance",
                    amt(&st.eth_balance_wei, "ETH"),
                    "For transaction fees",
                ),
                (
                    "Permit2 Allowance",
                    amt(&st.permit2_allowance_atomic, "IMD"),
                    "Current limit",
                ),
                ("Account Type", acct.to_owned(), "Requester wallet"),
            ];
            p = p.standalone(MetricStrip::tuples(tiles, cx), cx);
            let w1 = "Low gas balance. Add ETH on Ethereum Mainnet.";
            let w2 = "Unlimited Permit2 allowance detected. Revoke it and set a bounded amount.";
            for (bad, msg) in [
                (!st.has_minimum_gas, w1),
                (st.unlimited_allowance_detected, w2),
            ] {
                if bad {
                    p = p.banner(NoticeTone::SecurityOrange, msg, None, cx);
                }
            }
        }
        if let Some(lk) = self.order_lock(s, cx) {
            p = p.standalone(lk, cx);
        }
        let preset = self.preset_btn("Use Verified IMD Treasury (5 / 25 IMD)", s, cx);
        p = p
            .section(
                "imd-limits",
                "Spending limits & Bounded Permit2 allowance",
                cx,
            )
            .action_bar(ActionBar::new("imd-preset-act").secondary(preset), cx);
        for (l, id, f) in POLICY_FIELDS {
            p = p.input(l, "", id, &i[f], dis, cx);
        }
        let c1 = (
            "Mainnet opt-in",
            "imd-required",
            "Require explicit Mainnet opt-in",
        );
        p = add_check(
            p,
            c1,
            (self.ui.req_opt_in_pol, dis),
            |u, on| u.req_opt_in_pol = on,
            cx,
        );
        if pol_none {
            let m = "Enter a nonzero 0x recipient and decimal caps. The per-request cap cannot exceed the cumulative cap.";
            p = p.row(EmptyState::padded_quiet(m, cx));
        }
        let g_hint = pick(
            grant.is_none(),
            "Choose a positive, bounded allowance within your saved cumulative cap.",
            "",
        );
        let gas_n = "Approval and revocation are Ethereum transactions and cost ETH for gas.";
        p = p
            .action_bar(ActionBar::new("imd-save-pol-act").primary(save_pol), cx)
            .kv("Permit2 gas note", gas_n, "", cx)
            .selectable(
                "imd-spender",
                "Permit2 Spender",
                format!("Spender {IMD_PERMIT2_CONTRACT}"),
                true,
                div(),
                cx,
            )
            .input(
                "Allowance in IMD",
                g_hint,
                "imd-permit-in",
                &i[F::Permit],
                dis,
                cx,
            );
        let c2 = (
            "Permit2 confirmation",
            "imd-permit-opt",
            "Allow this Ethereum Mainnet Permit2 approval",
        );
        p = add_check(
            p,
            c2,
            (self.ui.permit_opt_in, dis),
            |u, on| u.permit_opt_in = on,
            cx,
        );
        let cache_s = format!(
            "{} cached pages · {} quarantined files · Tor endpoint {}",
            s.cached_pages.len(),
            s.quarantined_items.len(),
            pick(s.tor_endpoint_ready, "Ready", "Unavailable"),
        );
        p = p
            .action_bar(
                ActionBar::new("imd-permit-act")
                    .secondary(rev_b)
                    .primary(app_b),
                cx,
            )
            .standalone(self.watchlist(s, w, cx), cx)
            .section("imd-identities", "Four IMD identities", cx)
            .kv_rows(IDENTS, cx)
            .section("imd-diagnostics", "Protocol and capabilities", cx)
            .selectable(
                "imd-capabilities",
                "Capabilities",
                s.capabilities.summary.clone(),
                false,
                div(),
                cx,
            )
            .kv("Cache & Tor", cache_s, "", cx);
        let unk = (
            "imd-unknown-actions",
            "Unknown server actions",
            "Filter server actions",
        );
        p = add_notes(
            p,
            unk,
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
        let qr = (
            "imd-quarantine",
            "Quarantine · file names and sizes only",
            "Filter quarantined files",
        );
        p = add_notes(p, qr, &files, self.ui.search_gen, w, cx);
        UiSurface::col().child(p.finish(cx))
    }
}

// Preview data never opens a profile, contacts IMD or asks the OS for wallet access.
fn preview(mode: BreakUiMode) -> ImdUi {
    const WHEN: &str = "2026-12-21T12:00:00Z";
    const ADDR: &str = "0x1111111111111111111111111111111111111111";
    const MAX: &str =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    let n_rows = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => 0,
        BreakUiMode::One => 1,
        BreakUiMode::WorstCase => 8,
        BreakUiMode::Huge => 1_000,
    };
    let (worst, cfg, h) = (
        mode == BreakUiMode::WorstCase,
        n_rows > 0,
        BreakUiHarness::WORST_HASH,
    );
    let (atomic, label) = (
        pick(worst, MAX, "2500000000000000000"),
        pick(worst, BreakUiHarness::WORST_NAME, "Research team"),
    );
    let detail = if worst {
        format!(
            "{} · {} · {}",
            BreakUiHarness::WORST_CJK_RTL,
            BreakUiHarness::WORST_MARKUP,
            BreakUiHarness::WORST_ZWJ_EMOJI
        )
    } else {
        "Summarize the public research notes.".into()
    };
    let mut cached_pages = BTreeMap::new();
    for route in [ImdRoute::Workers, ImdRoute::Activity] {
        let wkr = route == ImdRoute::Workers;
        let ttl = pick(wkr, "Workers", "Network activity");
        let rows = (0..n_rows)
            .map(|n| {
                let s = pick(worst && n == 0, u64::MAX, n as u64 + 1);
                let tgt = pick(
                    wkr,
                    ImdRoute::Worker(s),
                    ImdRoute::Job(Uuid::from_u128(s.into())),
                );
                ImdListRow::new(
                    format!("{label} · #{s}"),
                    &detail,
                    "Working",
                    ImdTone::Working,
                    Some(tgt),
                )
            })
            .collect();
        let mut sec = ImdPageSection::with_rows(ttl, rows, Some("No records to display."));
        if worst {
            sec.headline = Some(BreakUiHarness::WORST_CJK_RTL.into());
            sec.progress = Some(ImdProgress {
                unit: "steps".into(),
                accepted: u64::MAX - 1,
                total: u64::MAX,
            });
            sec.facts.push(ImdFactRow {
                label: BreakUiHarness::WORST_ZWJ_EMOJI.into(),
                value: h.into(),
                tone: None,
                copyable: true,
            });
        }
        if cfg {
            let page = ImdPageView {
                summary: format!("{ttl} · {n_rows}"),
                sections: vec![sec],
                ..Default::default()
            };
            let c = CachedImdSnapshot {
                route: route.clone(),
                page,
                previous_summary: None,
                received_at: WHEN.into(),
                as_of: WHEN.into(),
                version_commit: None,
            };
            cached_pages.insert(route.cache_key(), c);
        }
    }
    let watchlist = (0..n_rows)
        .map(|n| {
            let w = n % 2 == 1;
            let value = if w {
                format!("0x{n:040x}")
            } else if worst && n == 0 {
                u64::MAX.to_string()
            } else {
                (n + 1).to_string()
            };
            ImdWatchEntry {
                kind: pick(w, "wallet", "seat").into(),
                value,
                label: Some(label.into()),
                added_at: WHEN.into(),
            }
        })
        .collect();
    let proposals = (0..n_rows)
        .map(|n| ImdRequestProposal {
            proposal_id: format!("preview-proposal-{n}"),
            output_kind: "report".into(),
            brief: format!("{detail} · {}", n + 1),
            public_source_url: worst.then(|| BreakUiHarness::WORST_URL.into()),
            goal_bounds: None,
            draft_check_token: String::new(),
            boundary_notice: "Preview only".into(),
            state: ImdProposalState::Prepared,
            created_at: WHEN.into(),
            updated_at: WHEN.into(),
        })
        .collect();
    let mk_conf = || Pay::Confirmed {
        tx_hash: Some(h.into()),
        amount_atomic: atomic.into(),
        payer: ADDR.into(),
    };
    let orders = (0..n_rows)
        .map(|n| {
            let (payment_track, admission_track) = match n % 4 {
                0 if worst => (
                    mk_conf(),
                    Adm::RefusedAfterPayment {
                        reason: BreakUiHarness::WORST_MARKUP.into(),
                        refund_status: "unverified".into(),
                    },
                ),
                1 => (
                    Pay::Uncertain {
                        reason: "Confirmation interrupted".into(),
                    },
                    Adm::Pending,
                ),
                2 => (Pay::Quoted, Adm::NotSubmitted),
                3 => (
                    Pay::Refunded {
                        tx_hash: Some(h.into()),
                    },
                    Adm::Expired,
                ),
                _ => (
                    mk_conf(),
                    Adm::Accepted {
                        job_id: Some(Uuid::from_u128(n as u128 + 1)),
                        goal_id: None,
                    },
                ),
            };
            Order {
                operation_id: format!("preview-operation-{n}"),
                order_id: Some(format!("preview-order-{n}")),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                amount_atomic: atomic.into(),
                pay_to: IMD_CANONICAL_PAY_TO.into(),
                payment_track,
                admission_track,
                created_at: WHEN.into(),
                updated_at: WHEN.into(),
            }
        })
        .collect();
    let policy = if cfg {
        ImdTokenSpendPolicy::with_mainnet_imd_caps(
            IMD_CANONICAL_PAY_TO,
            "5000000000000000000",
            "25000000000000000000",
        )
        .ok()
    } else {
        Some(ImdTokenSpendPolicy::default())
    };
    let mut ui = ImdUi {
        snap: Some(Snap {
            watchlist,
            watchlist_load_error: None,
            cached_pages,
            quarantined_items: worst
                .then(|| (BreakUiHarness::WORST_NAME.into(), u64::MAX))
                .into_iter()
                .collect(),
            wallet_status: Some(ImdLocalWalletStatus {
                configured: cfg,
                address: cfg.then(|| ADDR.into()),
                backing: SecretBackingStatus::from_backing(SecretBacking::MacosKeychain),
            }),
            wallet_load_error: worst
                .then(|| "The saved IMD wallet is corrupted and could not be read.".into()),
            policy,
            orders,
            has_uncertain_orders: n_rows > 1,
            journal_load_error: None,
            proposals,
            proposals_load_error: None,
            capabilities: ImdCapabilityMatrix {
                public_reads_allowed: false,
                unknown_server_actions: worst
                    .then(|| BreakUiHarness::WORST_MARKUP.into())
                    .into_iter()
                    .collect(),
                summary: "Preview only. No IMD connection.".into(),
                blocked_reason: None,
            },
            action_graph: ImdActionGraph {
                network_ready: false,
                local_wallet_configured: cfg,
                wallet_corrupted: worst,
                spend_policy_configured: cfg,
                journal_corrupted: false,
                watched_wallets_count: n_rows / 2,
                watched_seats_count: n_rows.div_ceil(2),
                pending_proposal_count: n_rows,
                uncertain_order_count: n_rows / 4,
                canonical_pay_to: IMD_CANONICAL_PAY_TO.into(),
                ownership_boundary: String::new(),
                actions: Vec::new(),
            },
            tor_endpoint_ready: false,
            service_generation: 0,
            policy_epoch: 0,
        }),
        ..Default::default()
    };
    if cfg {
        ui.onchain = Some(ImdOnChainWalletStatus {
            chain_id: 1,
            payer_address: ADDR.into(),
            payer_kind: PayerAccountKind::Eoa,
            token_address: IMD_MAINNET_TOKEN.into(),
            token_symbol: "IMD".into(),
            token_decimals: DEC,
            token_balance_atomic: atomic.into(),
            token_balance_display: amt(atomic, "IMD"),
            permit2_allowance_atomic: atomic.into(),
            permit2_allowance_display: amt(atomic, "IMD"),
            unlimited_allowance_detected: worst,
            eth_balance_wei: "1000000000000000".into(),
            eth_balance_display: "0.001 ETH".into(),
            has_minimum_gas: true,
        });
        ui.draft_check = Some(ImdDraftCheckReply {
            output_kind: "report".into(),
            draft_check_token: String::new(),
            disclosure_scan: cloak_core::taskmarket::ArtifactLeakScan {
                passed: true,
                ..Default::default()
            },
            browser_handoff_url: "https://explorer.imd.fun/requests/new".into(),
            public_source_url: None,
            boundary_notice: "Synthetic disclosure result. Nothing was sent.".into(),
        });
        ui.preflight = Some(ImdRemotePreflightResult {
            kind: "report".into(),
            normalized_input_hash: h.into(),
            blockers: Vec::new(),
            suggestions: vec![detail],
            plan_summary: Some(label.into()),
            effective_max_steps: None,
            proposes_purchased_child_jobs: false,
        });
        ui.quote = Some(ImdPreparedQuote {
            operation_id: "preview-operation".into(),
            request_key: String::new(),
            order_id: "preview-order".into(),
            bearer_secret_id: String::new(),
            resource: String::new(),
            requester_scope_hash: String::new(),
            policy_version: String::new(),
            valid_after: 0,
            reviewed_payload_hash: h.into(),
            review: ReviewedPaymentInput {
                normalized_input_hash: h.into(),
                payer: ADDR.into(),
                quote_id: "preview-quote".into(),
                quote_hash: h.into(),
                action: "job.open".into(),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                amount_atomic: atomic.into(),
                pay_to: IMD_CANONICAL_PAY_TO.into(),
                expires_at: pick(worst, 0, 4_102_444_800),
            },
        });
    }
    ui
}
