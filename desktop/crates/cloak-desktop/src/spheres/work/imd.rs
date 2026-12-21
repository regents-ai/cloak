//! Window-local IMD explorer, disclosure review and owner-approved Ethereum requests.

use super::schema::WorkTabId;
use super::shell::app_shell::{
    WindowPanelRegistry, WorkAsyncSlot, WorkNotices, WorkPosture, choice_set,
    spawn_blocking_guarded, work_subview_visible,
};
use super::state::WorkWorkbenchView;
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, CancelTask, CloakSphere, GuardToken, spawn_guarded};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, Utc};
use cloak_core::credentials::to_eip55_checksum;
use cloak_core::imd::eip712::{
    IMD_CANONICAL_PAY_TO, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, IMD_MAINNET_TOKEN_DECIMALS,
    IMD_PERMIT2_CONTRACT, PayerAccountKind, ReviewedPaymentInput, format_atomic_units,
    parse_nonzero_address, parse_u256_be, u256_is_unlimited_approval,
};
use cloak_core::imd::journal::{
    ImdTokenCapRule, ImdTokenSpendPolicy, OrderAdmissionTrack as Admission,
    OrderPaymentTrack as Payment,
};
use cloak_core::imd::models::{
    ImdCapabilityMatrix, ImdFactRow, ImdListRow, ImdPageSection, ImdPageView, ImdProgress,
    ImdRoute, ImdTone, ImdWatchEntry, MIN_VALID_UNIX_SECS, parse_imd_lookup,
};
use cloak_core::imd::paid_flow::{
    CLOAK_TESTED_MAX_GOAL_STEPS, ImdOrderStatusSummary, ImdPreparedQuote, ImdProposalState,
    ImdRemotePreflightResult, ImdRequestProposal,
};
use cloak_core::imd::wallet::{ImdLocalWalletStatus, ImdOnChainWalletStatus};
use cloak_core::imd::{
    CachedImdSnapshot, ImdActionGraph, ImdController, ImdDraftCheckReply, ImdInspectReply,
};
use cloak_core::storage::{SecretBacking, SecretBackingStatus};
use cloak_desktop_service::{
    DesktopService, ImdPermit2Input, ImdPreflightInput, ImdQuoteInput, ImdServiceSnapshot,
    ImdSpendPolicyInput, ImdSubmitQuoteInput, PresenceEvidence, ServiceError, imd_compare_atomic,
    imd_decimal_to_atomic_string, imd_format_atomic_display, imd_parse_watch_batch,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, TextareaCapGuard, WORST_CJK_RTL, WORST_HASH, WORST_MARKUP,
    WORST_NAME, WORST_URL, WORST_ZWJ_EMOJI, break_ui_mode_for, btn, cap_textarea_entity,
    capped_input, card_box, choice_strip, col, empty_state_card, end_truncate,
    external_confirm_bar, format_bytes, grouped_rows, human_plural, kv_sub, labeled_checkbox,
    metrics_rows, middle_truncate, notice_banner, progress_bar, quiet_value, section_heading_sm,
    section_heading_xs, selectable_mono, selectable_text, status_pill, v_scroll,
    virtual_list_frame, vlist_row, wrap_bar,
};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;
use uuid::Uuid;

type Cx<'a> = Context<'a, ImdPanelView>;
type Field = Entity<InputState>;
type Order = ImdOrderStatusSummary;
const DECIMALS: u8 = IMD_MAINNET_TOKEN_DECIMALS;
const OUTPUTS: &[(&str, &str)] = &[
    ("report", "Report"),
    ("website", "Website"),
    ("research_goal", "Research Goal"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ImdSection {
    #[default]
    Workers,
    Request,
    Activity,
    Settings,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ImdActivityFilter {
    #[default]
    Network,
    Watching,
    Mine,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ImdOrderFilter {
    #[default]
    All,
    ActionNeeded,
    Active,
    Settled,
}

enum ImdLocalAccountReadiness {
    Corrupted,
    NotCreated,
    CreatedUnchecked,
    ContractUnsupported,
    NeedsFunding {
        missing_imd: bool,
        missing_gas: bool,
    },
    NeedsSpendPolicy,
    LockedByUncertainOrders(usize),
    UnlimitedPermit2,
    NeedsPermit2,
    Ready,
}

enum WatchPortfolio {
    Empty,
    WalletsOnly(usize),
    SeatsOnly(usize),
    Both { wallets: usize, seats: usize },
}

#[derive(Default)]
enum SeatOwnership {
    #[default]
    Unchecked,
    NoneOwned,
    OwnsSeats(Vec<u64>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Local,
    Inspect,
    Wallet,
    Paid,
    LocalNft,
    Watch,
}

struct Inputs {
    lookup: Field,
    targets: Field,
    label: Field,
    watch_filter: Field,
    proposal_filter: Field,
    order_search: Field,
    findings: Field,
    blockers: Field,
    suggestions: Field,
    quarantine: Field,
    unknown_actions: Field,
    page_filters: BTreeMap<usize, Field>,
    source: Field,
    last_source: String,
    brief: Entity<TextareaState>,
    last_brief: String,
    brief_cap: TextareaCapGuard,
    _brief_subscription: Subscription,
    rpc: Field,
    recipient: Field,
    per_request: Field,
    cumulative: Field,
    permit: Field,
    last_hydrated: Option<ImdTokenSpendPolicy>,
}

fn field(w: &mut Window, cx: &mut Cx, hint: &'static str, cap: usize) -> Field {
    let input = cx.new(|cx| capped_input(w, cx, hint, cap));
    cx.subscribe(&input, |v, input, e: &InputEvent, cx| {
        if matches!(e, InputEvent::Change)
            && let Some(i) = &mut v.ui.inputs
        {
            if input == i.source {
                if v.break_mode != BreakUiMode::Normal {
                    return;
                }
                let cur = i.source.read(cx).value().to_string();
                if cur != i.last_source {
                    i.last_source = cur;
                    v.edit_draft();
                }
            } else if input == i.rpc {
                v.clear_balance();
            }
            cx.notify();
        }
    })
    .detach();
    input
}

fn value(input: &Field, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}

fn set(input: &Field, text: impl Into<String>, w: &mut Window, cx: &mut App) {
    let text = text.into();
    input.update(cx, |i, cx| i.set_value(text, w, cx));
}

impl Inputs {
    fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let brief = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(5)
                .soft_wrap(true)
                .placeholder("Describe the result you want from the swarm.")
        });
        let weak = cx.weak_entity();
        let (subscription, brief_cap) =
            cap_textarea_entity(&brief, 8_000, w, cx, move |too_long, cx| {
                let _ = weak.update(cx, |v, cx| {
                    if v.break_mode != BreakUiMode::Normal {
                        return;
                    }
                    let Some(i) = &mut v.ui.inputs else { return };
                    let cur = i.brief.read(cx).value().to_string();
                    if cur != i.last_brief {
                        i.last_brief = cur;
                        v.edit_draft();
                    }
                    if too_long {
                        v.ui.notices
                            .fail("Keep the request brief within 8,000 characters.");
                    }
                    cx.notify();
                });
            });
        Self {
            lookup: field(w, cx, "#17, 0x…, job ID or explorer.imd.fun link", 256),
            targets: field(w, cx, "0x…, #17, #42", 2_500),
            label: field(w, cx, "Optional label", 64),
            watch_filter: field(w, cx, "Filter wallets, seats and labels", 128),
            proposal_filter: field(w, cx, "Filter proposals", 128),
            order_search: field(w, cx, "Search orders, payments and recipients", 128),
            findings: field(w, cx, "Filter disclosure findings", 128),
            blockers: field(w, cx, "Filter blockers", 128),
            suggestions: field(w, cx, "Filter suggestions", 128),
            quarantine: field(w, cx, "Filter quarantined files", 128),
            unknown_actions: field(w, cx, "Filter server actions", 128),
            page_filters: BTreeMap::new(),
            source: field(w, cx, "https://…", 1_024),
            last_source: String::new(),
            brief,
            last_brief: String::new(),
            brief_cap,
            _brief_subscription: subscription,
            rpc: field(w, cx, "https://…", 1_024),
            recipient: field(w, cx, "0x…", 42),
            per_request: field(w, cx, "5", 80),
            cumulative: field(w, cx, "25", 80),
            permit: field(w, cx, "10", 80),
            last_hydrated: None,
        }
    }

    fn set_draft(&mut self, proposal: &ImdRequestProposal, w: &mut Window, cx: &mut App) {
        self.last_brief.clone_from(&proposal.brief);
        self.last_source = proposal.public_source_url.clone().unwrap_or_default();
        self.brief_cap
            .set_value(&self.brief, self.last_brief.clone(), w, cx);
        set(&self.source, self.last_source.clone(), w, cx);
    }

    fn rpc_url(&self, cx: &App) -> Option<String> {
        let url = value(&self.rpc, cx);
        (!url.is_empty()).then_some(url)
    }

    fn policy_input(&self, required: bool, cx: &App) -> Option<ImdSpendPolicyInput> {
        let recipient = value(&self.recipient, cx);
        parse_nonzero_address(&recipient).ok()?;
        let per = decimal(&self.per_request, cx)?;
        let total = decimal(&self.cumulative, cx)?;
        (!imd_compare_atomic(&per, &total).is_gt()).then_some(ImdSpendPolicyInput {
            recipient,
            per_request_cap_atomic: per,
            cumulative_cap_atomic: total,
            mainnet_opt_in_required: required,
        })
    }
}

fn decimal(input: &Field, cx: &App) -> Option<String> {
    let text = value(input, cx);
    if !text.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return None;
    }
    imd_decimal_to_atomic_string(&text, DECIMALS)
}

// The shared compact formatter shows six fractional digits. Never lose a smaller unit
// when reviewing a payment or loading an editable limit.
fn amount(atomic: &str, symbol: &str) -> String {
    let compact = imd_format_atomic_display(atomic, DECIMALS, "", false);
    if imd_decimal_to_atomic_string(&compact, DECIMALS).as_deref() == Some(atomic) {
        imd_format_atomic_display(atomic, DECIMALS, symbol, !symbol.is_empty())
    } else {
        format_atomic_units(atomic, DECIMALS, symbol)
            .map(|s| s.trim_end().to_owned())
            .unwrap_or_else(|_| format!("{atomic} atomic units"))
    }
}

fn imd(atomic: &str) -> String {
    amount(atomic, "IMD")
}

fn rule(policy: &ImdTokenSpendPolicy) -> Option<&ImdTokenCapRule> {
    policy.rules.get(&ImdTokenCapRule::key(
        IMD_MAINNET_CHAIN_ID,
        IMD_MAINNET_TOKEN,
    ))
}

fn payer(s: &ImdServiceSnapshot) -> Option<&str> {
    s.wallet_status
        .as_ref()
        .filter(|w| w.configured)?
        .address
        .as_deref()
}

fn policy_ready(s: &ImdServiceSnapshot) -> bool {
    s.policy
        .as_ref()
        .is_some_and(|p| !p.allowed_recipients.is_empty() && rule(p).is_some())
}

fn mainnet_opt_in_needed(s: &ImdServiceSnapshot) -> bool {
    s.policy.as_ref().is_none_or(|p| p.mainnet_opt_in_required)
}

fn quote_seconds(q: &ImdPreparedQuote) -> u64 {
    let expiry = q.review.expires_at;
    if expiry < MIN_VALID_UNIX_SECS as u64 {
        return 0;
    }
    expiry.saturating_sub(Utc::now().timestamp().max(0) as u64)
}

fn owned_seats(page: &ImdPageView) -> Vec<u64> {
    let mut seats: Vec<_> = page
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter_map(|row| match &row.target {
            Some(ImdRoute::Worker(id)) => Some(*id),
            _ => None,
        })
        .collect();
    seats.sort_unstable();
    seats.dedup();
    seats
}

#[derive(Default)]
struct ImdUi {
    section: ImdSection,
    activity_filter: ImdActivityFilter,
    order_filter: ImdOrderFilter,
    route_stack: Vec<ImdRoute>,
    current_route: Option<ImdRoute>,
    inputs: Option<Inputs>,
    clear_watch_inputs: bool,
    snapshot: Option<ImdServiceSnapshot>,
    reply: Option<ImdInspectReply>,
    notices: WorkNotices,
    rate_limit_until: Option<DateTime<Utc>>,
    discovered_wallet_seats: BTreeMap<String, Vec<u64>>,
    local_wallet_seats: SeatOwnership,
    onchain_status: Option<ImdOnChainWalletStatus>,
    contract_unsupported: bool,
    mainnet_opt_in_required: bool,
    permit2_mainnet_opt_in: bool,
    request_mainnet_opt_in: bool,
    output_kind: &'static str,
    goal_steps: u32,
    active_proposal_id: Option<String>,
    draft_check: Option<ImdDraftCheckReply>,
    remote_preflight: Option<ImdRemotePreflightResult>,
    prepared_quote: Option<ImdPreparedQuote>,
    confirm_browser_handoff: bool,
    pending_presence: Option<Lane>,
    tracking_draft: bool,
    submitting: bool,
}

impl ImdUi {
    fn new() -> Self {
        Self {
            current_route: Some(ImdRoute::Workers),
            output_kind: "report",
            goal_steps: 4,
            mainnet_opt_in_required: true,
            ..Self::default()
        }
    }

    fn page(&self) -> Option<&ImdPageView> {
        let route = self.current_route.as_ref()?;
        if let Some(reply) = self.reply.as_ref().filter(|r| &r.route == route) {
            return Some(&reply.page);
        }
        self.cached().map(|c| &c.page)
    }

    fn cached(&self) -> Option<&CachedImdSnapshot> {
        let route = self.current_route.as_ref()?;
        self.snapshot
            .as_ref()?
            .cached_pages
            .get(&route.cache_key())
            .filter(|c| &c.route == route)
    }

    fn cooldown(&self) -> i64 {
        self.rate_limit_until.map_or(0, |until| {
            ((until - Utc::now()).num_milliseconds() + 999).max(0) / 1000
        })
    }

    fn record_error(&mut self, message: String) {
        if let Some(until) = message
            .split_once("until ")
            .and_then(|(_, tail)| tail.split_once(')'))
            .and_then(|(date, _)| DateTime::parse_from_rfc3339(date).ok())
        {
            self.rate_limit_until = self.rate_limit_until.max(Some(until.with_timezone(&Utc)));
        } else {
            self.notices.fail(message);
        }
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
    break_mode: BreakUiMode,
    via_tor: bool,
    local_slot: WorkAsyncSlot,
    inspect_slot: WorkAsyncSlot,
    wallet_slot: WorkAsyncSlot,
    paid_slot: WorkAsyncSlot,
    local_nft_slot: WorkAsyncSlot,
    watch_slot: WorkAsyncSlot,
    tick: Option<Task<()>>,
    tick_generation: u64,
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
            return notice_banner(
                NoticeTone::Neutral,
                "Unlock Cloak to inspect IMD state or manage requests.",
                None,
                cx,
            )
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
    if let Some(panel) = WindowPanelRegistry::<ImdPanelView>::get(window_id, cx) {
        // The workbench is being updated. Read its visibility after that update returns.
        cx.defer(move |cx| panel.update(cx, |v, cx| v.refresh(cx)));
    }
}

pub(super) fn suspend_imd_panel(window_id: &str, locked: bool, cx: &mut App) {
    if let Some(panel) = WindowPanelRegistry::<ImdPanelView>::get(window_id, cx) {
        panel.update(cx, |v, _| v.suspend(locked));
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
            break_mode: BreakUiMode::Normal,
            via_tor: true,
            local_slot: WorkAsyncSlot::default(),
            inspect_slot: WorkAsyncSlot::default(),
            wallet_slot: WorkAsyncSlot::default(),
            paid_slot: WorkAsyncSlot::default(),
            local_nft_slot: WorkAsyncSlot::default(),
            watch_slot: WorkAsyncSlot::default(),
            tick: None,
            tick_generation: 0,
            ui: ImdUi::new(),
        }
    }

    fn cancel_all(&mut self) {
        self.local_slot.cancel();
        self.inspect_slot.cancel();
        self.wallet_slot.cancel();
        self.paid_slot.cancel();
        self.local_nft_slot.cancel();
        self.watch_slot.cancel();
        self.tick_generation = self.tick_generation.saturating_add(1);
        self.tick = None;
    }

    fn suspend(&mut self, reset: bool) {
        self.cancel_all();
        self.visible = false;
        if reset {
            self.ui = ImdUi::new();
            self.via_tor = true;
        } else {
            self.ui.prepared_quote = None;
            self.ui.pending_presence = None;
            self.ui.confirm_browser_handoff = false;
            self.ui.remote_preflight = None;
            self.ui.draft_check = None;
            self.ui.tracking_draft = false;
            self.ui.submitting = false;
            self.ui.request_mainnet_opt_in = false;
            self.ui.permit2_mainnet_opt_in = false;
            self.ui.reply = None;
            self.ui.notices.clear();
        }
    }

    fn is_visible(&self, cx: &App) -> bool {
        self.workspace.upgrade().is_some()
            && self.work_view.upgrade().is_some()
            && work_subview_visible(&self.workspace, &self.work_view, WorkTabId::Imd, cx)
    }

    fn sync(&mut self, cx: &mut Cx) {
        let posture = WorkPosture::from_session(self.session.read(cx));
        let mode = break_ui_mode_for(&self.window_id, cx);
        let visible = !posture.locked && self.is_visible(cx);
        if self.visible == visible && self.posture == posture && self.break_mode == mode {
            return;
        }
        self.suspend(
            posture.locked
                || self.posture.service_generation != posture.service_generation
                || self.break_mode != mode,
        );
        self.posture = posture;
        self.visible = visible;
        self.break_mode = mode;
        if visible {
            if mode == BreakUiMode::Normal {
                let root = matches!(
                    self.ui.current_route,
                    Some(ImdRoute::Workers | ImdRoute::Activity)
                );
                self.reload(root && self.ui.snapshot.is_none(), cx);
            } else {
                self.ui = preview(mode);
            }
        }
        cx.notify();
    }

    fn guard(&self, lane: Lane, cx: &App) -> Option<GuardToken> {
        let session = self.session.read(cx);
        if !self.visible
            || !self.is_visible(cx)
            || self.break_mode != BreakUiMode::Normal
            || break_ui_mode_for(&self.window_id, cx) != BreakUiMode::Normal
            || WorkPosture::from_session(session) != self.posture
        {
            return None;
        }
        let slot = match lane {
            Lane::Local => &self.local_slot,
            Lane::Inspect => &self.inspect_slot,
            Lane::Wallet => &self.wallet_slot,
            Lane::Paid => &self.paid_slot,
            Lane::LocalNft => &self.local_nft_slot,
            Lane::Watch => &self.watch_slot,
        };
        GuardToken::from_session(session, slot.gen_id, Some("imd"), self.via_tor)
    }

    fn live(&self, cx: &App) -> bool {
        self.guard(Lane::Local, cx).is_some()
            && self
                .service
                .snapshot()
                .is_ok_and(|s| WorkPosture::from_snapshot(&s) == self.posture)
    }

    fn online(&self) -> bool {
        self.break_mode == BreakUiMode::Normal
            && self.visible
            && self.posture.is_online()
            && self.ui.cooldown() == 0
            && self.ui.snapshot.as_ref().is_some_and(|s| {
                (!self.via_tor || (self.posture.tor_available && s.tor_endpoint_ready))
                    && s.capabilities.public_reads_allowed
                    && s.service_generation == self.posture.service_generation
                    && s.policy_epoch == self.posture.policy_epoch
            })
    }

    fn busy(&self) -> bool {
        self.break_mode != BreakUiMode::Normal
            || self.local_slot.busy
            || self.wallet_slot.busy
            || self.paid_slot.busy
    }

    fn slot(&mut self, lane: Lane) -> &mut WorkAsyncSlot {
        match lane {
            Lane::Local => &mut self.local_slot,
            Lane::Inspect => &mut self.inspect_slot,
            Lane::Wallet => &mut self.wallet_slot,
            Lane::Paid => &mut self.paid_slot,
            Lane::LocalNft => &mut self.local_nft_slot,
            Lane::Watch => &mut self.watch_slot,
        }
    }

    fn start(&mut self, lane: Lane) -> crate::state::AbortSlot {
        let slot = self.slot(lane);
        slot.cancel();
        slot.busy = true;
        slot.abort.clone()
    }

    fn local<T: Send + 'static>(
        &mut self,
        lane: Lane,
        cx: &mut Cx,
        work: impl FnOnce(DesktopService) -> Result<T, ServiceError> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
    ) {
        let abort = self.start(lane);
        let service = self.service.clone();
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &abort,
            move |v, cx| v.guard(lane, cx),
            move |cancel| {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return None;
                }
                Some(work(service))
            },
            move |v, result, cx| {
                v.slot(lane).finish();
                if lane == Lane::Paid {
                    v.ui.tracking_draft = false;
                }
                match result.flatten() {
                    Some(Ok(output)) => apply(v, output, cx),
                    Some(Err(e)) => v.ui.record_error(e.to_string()),
                    None => {
                        v.ui.notices
                            .fail("The local IMD operation stopped. Refresh to check its status.")
                    }
                }
                cx.notify();
            },
        );
        if !started {
            self.slot(lane).finish();
            if lane == Lane::Paid {
                self.ui.tracking_draft = false;
            }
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
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&abort, cancel),
            move |v, cx| v.guard(lane, cx),
            work,
            move |v, result, cx| {
                v.slot(lane).finish();
                if let Err(e) = &result {
                    v.ui.record_error(e.to_string());
                }
                apply(v, result, cx);
                cx.notify();
            },
        );
        if !started {
            self.slot(lane).finish();
            if self.ui.pending_presence == Some(lane) {
                self.ui.pending_presence = None;
            }
            if lane == Lane::Paid {
                self.ui.submitting = false;
                self.ui.tracking_draft = false;
            }
        }
        cx.notify();
    }

    fn reload(&mut self, fetch: bool, cx: &mut Cx) {
        let via = self.via_tor;
        let requested = self.ui.current_route.clone().filter(|_| fetch);
        let inspect_gen = self.inspect_slot.gen_id;
        self.local(
            Lane::Local,
            cx,
            move |svc| svc.imd_local_snapshot(via),
            move |v, snapshot, cx| {
                if snapshot.service_generation != v.posture.service_generation
                    || snapshot.policy_epoch != v.posture.policy_epoch
                {
                    return;
                }
                let old = v.ui.snapshot.as_ref();
                let policy_changed =
                    old.and_then(|s| s.policy.as_ref()) != snapshot.policy.as_ref();
                if old.and_then(payer) != payer(&snapshot) {
                    v.clear_balance();
                    v.ui.local_wallet_seats = SeatOwnership::Unchecked;
                }
                if policy_changed
                    || snapshot.has_uncertain_orders
                    || snapshot.journal_load_error.is_some()
                {
                    v.ui.prepared_quote = None;
                }
                if let Some(id) = &v.ui.active_proposal_id
                    && !snapshot
                        .proposals
                        .iter()
                        .any(|p| p.proposal_id == *id && p.state == ImdProposalState::Prepared)
                {
                    v.edit_draft();
                }
                for cached in snapshot.cached_pages.values() {
                    if let ImdRoute::Wallet(address) = &cached.route {
                        v.ui.discovered_wallet_seats
                            .insert(address.to_ascii_lowercase(), owned_seats(&cached.page));
                    }
                }
                v.ui.snapshot = Some(snapshot);
                if let Some(route) = requested
                    && v.inspect_slot.gen_id == inspect_gen
                    && v.ui.current_route.as_ref() == Some(&route)
                    && v.online()
                {
                    v.inspect(route, false, cx);
                }
            },
        );
    }

    fn refresh(&mut self, cx: &mut Cx) {
        if self.inspect_slot.busy {
            self.inspect_slot.cancel();
            self.ui.reply = None;
            cx.notify();
        } else if self.live(cx) && !self.busy() && !self.watch_slot.busy {
            self.ui.notices.clear();
            self.reload(true, cx);
        }
    }

    fn clear_balance(&mut self) {
        self.ui.onchain_status = None;
        self.ui.contract_unsupported = false;
        self.ui.prepared_quote = None;
    }

    fn inspect(&mut self, route: ImdRoute, local_nft: bool, cx: &mut Cx) {
        if !self.online()
            || self
                .ui
                .snapshot
                .as_ref()
                .is_none_or(|s| s.watchlist_load_error.is_some())
        {
            return;
        }
        let via = self.via_tor;
        let lane = if local_nft {
            Lane::LocalNft
        } else {
            Lane::Inspect
        };
        let req_id = format!("gpui-imd-{}", Uuid::new_v4());
        let cid = req_id.clone();
        let cancel: CancelTask = Box::new(move || ImdController::cancel(&cid));
        let service = self.service.clone();
        let work = async move { service.imd_inspect_route(route, via, Some(req_id)).await };
        self.run(lane, Some(cancel), cx, work, move |v, result, _| {
            let Ok(reply) = result else {
                if !local_nft {
                    v.ui.reply = None;
                }
                return;
            };
            if let ImdRoute::Wallet(address) = &reply.route {
                let seats = owned_seats(&reply.page);
                v.ui.discovered_wallet_seats
                    .insert(address.to_ascii_lowercase(), seats.clone());
                if local_nft
                    && !reply.from_cache
                    && v.ui
                        .snapshot
                        .as_ref()
                        .and_then(payer)
                        .is_some_and(|p| p.eq_ignore_ascii_case(address))
                {
                    v.ui.local_wallet_seats = if seats.is_empty() {
                        SeatOwnership::NoneOwned
                    } else {
                        SeatOwnership::OwnsSeats(seats)
                    };
                }
            }
            if let Some(s) = &mut v.ui.snapshot {
                s.capabilities = reply.capabilities.clone();
                s.cached_pages.insert(
                    reply.route.cache_key(),
                    CachedImdSnapshot {
                        route: reply.route.clone(),
                        page: reply.page.clone(),
                        previous_summary: reply.previous_summary.clone(),
                        received_at: reply.received_at.clone(),
                        as_of: reply.as_of.clone(),
                        version_commit: reply.version_commit.clone(),
                    },
                );
            }
            if !local_nft {
                v.ui.reply = Some(reply);
            }
        });
    }

    fn check_seats(&mut self, cx: &mut Cx) {
        if let Some(address) = self.ui.snapshot.as_ref().and_then(payer) {
            self.inspect(ImdRoute::Wallet(address.to_ascii_lowercase()), true, cx);
        }
    }

    fn route(&mut self, next: ImdRoute, cx: &mut Cx) {
        self.inspect_slot.cancel();
        let activity = matches!(
            next,
            ImdRoute::Activity | ImdRoute::Job(_) | ImdRoute::Goal(_)
        );
        self.ui.section = if activity {
            ImdSection::Activity
        } else {
            ImdSection::Workers
        };
        self.ui.activity_filter = ImdActivityFilter::Network;
        let root = if activity {
            ImdRoute::Activity
        } else {
            ImdRoute::Workers
        };
        if next == root {
            self.ui.route_stack.clear();
        } else if let Some(index) = self.ui.route_stack.iter().position(|r| r == &next) {
            self.ui.route_stack.truncate(index);
        } else if self.ui.current_route.as_ref() != Some(&next) {
            if self.ui.route_stack.first() == Some(&root) {
                if let Some(previous) = self.ui.current_route.take() {
                    self.ui.route_stack.push(previous);
                }
            } else {
                self.ui.route_stack = vec![root];
            }
        }
        self.ui.current_route = Some(next.clone());
        self.ui.reply = None;
        if let Some(inputs) = &mut self.ui.inputs {
            inputs.page_filters.clear();
        }
        self.inspect(next, false, cx);
        cx.notify();
    }

    fn section(&mut self, next: ImdSection, cx: &mut Cx) {
        self.inspect_slot.cancel();
        self.ui.confirm_browser_handoff = false;
        self.ui.route_stack.clear();
        self.ui.current_route = None;
        self.ui.reply = None;
        self.ui.section = next;
        match next {
            ImdSection::Workers => self.route(ImdRoute::Workers, cx),
            ImdSection::Activity if self.ui.activity_filter == ImdActivityFilter::Network => {
                self.route(ImdRoute::Activity, cx);
            }
            _ => cx.notify(),
        }
    }

    fn mine(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(i) = &self.ui.inputs {
            set(&i.order_search, "", w, cx);
        }
        self.ui.activity_filter = ImdActivityFilter::Mine;
        self.ui.order_filter = ImdOrderFilter::ActionNeeded;
        self.section(ImdSection::Activity, cx);
    }

    fn draft_chat(&self, window: &mut Window, cx: &mut Cx) {
        if !self.live(cx) {
            return;
        }
        let Some(route) = &self.ui.current_route else {
            return;
        };
        let draft = if let Some(reply) = self.ui.reply.as_ref().filter(|r| &r.route == route) {
            if reply.from_cache {
                reply.safe_chat_draft_stale.clone()
            } else {
                reply.safe_chat_draft_fresh.clone()
            }
        } else if let Some(cache) = self.ui.cached() {
            cache
                .page
                .safe_chat_draft(route, &cache.as_of, true, cache.previous_summary.as_deref())
        } else {
            return;
        };
        self.service
            .workspace_open_isolated_work_thread("imd", &route.cache_key(), &draft);
        if let Some(workspace) = self.workspace.upgrade() {
            workspace.update(cx, |w, cx| w.select_sphere(CloakSphere::Chat, window, cx));
        }
    }

    fn watch(
        &mut self,
        raw: String,
        label: Option<String>,
        remove: Option<ImdWatchEntry>,
        cx: &mut Cx,
    ) {
        if self.watch_slot.busy
            || self
                .ui
                .snapshot
                .as_ref()
                .is_none_or(|s| s.watchlist_load_error.is_some())
        {
            return;
        }
        let adding = remove.is_none();
        self.local(
            Lane::Watch,
            cx,
            move |svc| {
                if let Some(entry) = remove {
                    svc.imd_remove_watch_target(&entry.kind, &entry.value)
                } else {
                    svc.imd_add_watch_target(&raw, label.as_deref())
                }
            },
            move |v, list, _| {
                if let Some(s) = &mut v.ui.snapshot {
                    s.watchlist = list;
                }
                if adding {
                    v.ui.clear_watch_inputs = true;
                }
                v.ui.notices.succeed("Watchlist updated.");
            },
        );
    }

    fn mount(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.close.is_none() {
            self.close = Some(WindowPanelRegistry::bind_close(
                self.window_id.clone(),
                w.window_handle().window_id(),
                cx.weak_entity(),
                cx,
                Self::cancel_all,
            ));
        }
        self.sync(cx);
        if !self.visible {
            return;
        }
        let page_sections: Vec<_> = self
            .ui
            .page()
            .into_iter()
            .flat_map(|p| p.sections.iter().enumerate())
            .filter_map(|(index, sec)| (!sec.rows.is_empty()).then_some(index))
            .collect();
        let Some(s) = &self.ui.snapshot else { return };
        let inputs = self.ui.inputs.get_or_insert_with(|| Inputs::new(w, cx));
        if std::mem::take(&mut self.ui.clear_watch_inputs) {
            set(&inputs.targets, "", w, cx);
            set(&inputs.label, "", w, cx);
        }
        for (empty, field) in [
            (s.watchlist.is_empty(), &inputs.watch_filter),
            (
                !s.proposals
                    .iter()
                    .any(|p| p.state == ImdProposalState::Prepared),
                &inputs.proposal_filter,
            ),
            (s.orders.is_empty(), &inputs.order_search),
            (s.quarantined_items.is_empty(), &inputs.quarantine),
            (
                s.capabilities.unknown_server_actions.is_empty(),
                &inputs.unknown_actions,
            ),
            (
                self.ui
                    .draft_check
                    .as_ref()
                    .is_none_or(|d| d.disclosure_scan.findings.is_empty()),
                &inputs.findings,
            ),
            (
                self.ui
                    .remote_preflight
                    .as_ref()
                    .is_none_or(|p| p.blockers.is_empty()),
                &inputs.blockers,
            ),
            (
                self.ui
                    .remote_preflight
                    .as_ref()
                    .is_none_or(|p| p.suggestions.is_empty()),
                &inputs.suggestions,
            ),
        ] {
            if empty && !field.read(cx).value().is_empty() {
                set(field, "", w, cx);
            }
        }
        if s.orders.is_empty() {
            self.ui.order_filter = ImdOrderFilter::All;
        }
        inputs
            .page_filters
            .retain(|index, _| page_sections.contains(index));
        for index in page_sections {
            inputs
                .page_filters
                .entry(index)
                .or_insert_with(|| field(w, cx, "Filter these results", 128));
        }
        if let Some(policy) = &s.policy
            && inputs.last_hydrated.as_ref() != Some(policy)
        {
            inputs.last_hydrated = Some(policy.clone());
            self.ui.mainnet_opt_in_required = policy.mainnet_opt_in_required;
            set(
                &inputs.recipient,
                policy
                    .allowed_recipients
                    .first()
                    .cloned()
                    .unwrap_or_default(),
                w,
                cx,
            );
            if let Some(r) = rule(policy) {
                set(
                    &inputs.per_request,
                    amount(&r.per_request_cap_atomic, ""),
                    w,
                    cx,
                );
                set(
                    &inputs.cumulative,
                    amount(&r.cumulative_cap_atomic, ""),
                    w,
                    cx,
                );
            }
        }
        if self.break_mode != BreakUiMode::Normal
            && self.break_mode != BreakUiMode::Empty
            && inputs.brief.read(cx).value().is_empty()
            && let Some(p) = s.proposals.first()
        {
            inputs.set_draft(p, w, cx);
        }
        self.schedule_tick(cx);
    }

    fn schedule_tick(&mut self, cx: &mut Cx) {
        if self.tick.is_some()
            || self.break_mode != BreakUiMode::Normal
            || (self.ui.cooldown() == 0
                && self
                    .ui
                    .prepared_quote
                    .as_ref()
                    .is_none_or(|q| quote_seconds(q) == 0))
        {
            return;
        }
        self.tick_generation = self.tick_generation.saturating_add(1);
        let generation = self.tick_generation;
        self.tick = Some(cx.spawn(async move |weak, cx| {
            let next_second = 1_000 - u64::from(Utc::now().timestamp_subsec_millis());
            smol::Timer::after(Duration::from_millis(next_second)).await;
            let _ = weak.update(cx, |v, cx| {
                if generation == v.tick_generation && v.live(cx) {
                    v.tick = None;
                    cx.notify();
                }
            });
        }));
    }
}

fn filter_visible(count: usize, query: &str) -> bool {
    count > 0 && (count > 5 || !query.trim().is_empty())
}

fn matches_filter(query: &str, parts: &[&str]) -> bool {
    query.is_empty() || parts.iter().any(|s| s.to_lowercase().contains(query))
}

fn list(
    id: impl Into<String>,
    indices: Vec<usize>,
    height: f32,
    cx: &Cx,
    row: impl Fn(&ImdPanelView, usize, &Cx) -> Option<AnyElement> + 'static,
) -> AnyElement {
    if indices.is_empty() {
        return quiet_value("No matches. Clear the filter to see all results.", cx)
            .into_any_element();
    }
    let id = id.into();
    let frame_height = (height * indices.len() as f32).min(420.);
    let sizes = Rc::new(vec![size(px(0.), px(height)); indices.len()]);
    let body = v_virtual_list(
        cx.entity(),
        format!("{id}-list"),
        sizes,
        move |v, range, _, cx| {
            range
                .filter_map(|index| row(v, *indices.get(index)?, cx))
                .collect()
        },
    )
    .size_full();
    virtual_list_frame(id, frame_height, body, cx)
        .flex_shrink_0()
        .into_any_element()
}

fn copy_button(id: String, label: impl Into<SharedString>, text: String, preview: bool) -> Button {
    btn(id, label, Btn::Ghost, preview, move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    })
}

fn field_row(label: &'static str, input: &Field, disabled: bool) -> Div {
    col()
        .gap_1()
        .child(section_heading_xs(label))
        .child(Input::new(input).aria_label(label).disabled(disabled))
}

fn warning(msg: impl Into<SharedString>, cx: &App) -> Div {
    notice_banner(NoticeTone::SecurityOrange, msg, None, cx)
}

fn address_line(id: &str, label: &str, text: &str, preview: bool, cx: &App) -> Div {
    col()
        .gap_1()
        .child(
            wrap_bar()
                .justify_between()
                .child(section_heading_xs(label.to_owned()))
                .child(copy_button(
                    format!("{id}-copy"),
                    "Copy",
                    text.to_owned(),
                    preview,
                )),
        )
        .child(selectable_mono(id.to_owned(), text.to_owned(), cx))
}

fn watch_route(entry: &ImdWatchEntry) -> Option<ImdRoute> {
    match entry.kind.as_str() {
        "wallet" => Some(ImdRoute::Wallet(entry.value.clone())),
        "seat" => Some(ImdRoute::Worker(entry.value.parse().ok()?)),
        _ => None,
    }
}

fn watch_value(route: &ImdRoute) -> Option<String> {
    match route {
        ImdRoute::Wallet(addr) => Some(addr.clone()),
        ImdRoute::Worker(seat) => Some(format!("#{seat}")),
        _ => None,
    }
}

fn watched<'a>(s: &'a ImdServiceSnapshot, route: &ImdRoute) -> Option<&'a ImdWatchEntry> {
    s.watchlist.iter().find(|e| match route {
        ImdRoute::Wallet(addr) => e.kind == "wallet" && e.value.eq_ignore_ascii_case(addr),
        ImdRoute::Worker(seat) => e.kind == "seat" && e.value.parse::<u64>().ok() == Some(*seat),
        _ => false,
    })
}

fn seat_summary(ids: &[u64]) -> String {
    let count = human_plural(ids.len(), "Seat NFT", "Seat NFTs");
    let names = ids
        .iter()
        .take(6)
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(", ");
    if names.is_empty() {
        count
    } else {
        format!("{count} · {names}")
    }
}

fn portfolio(watches: &[ImdWatchEntry]) -> String {
    let wallets = watches.iter().filter(|e| e.kind == "wallet").count();
    let seats = watches.iter().filter(|e| e.kind == "seat").count();
    let state = match (wallets, seats) {
        (0, 0) => WatchPortfolio::Empty,
        (n, 0) => WatchPortfolio::WalletsOnly(n),
        (0, n) => WatchPortfolio::SeatsOnly(n),
        _ => WatchPortfolio::Both { wallets, seats },
    };
    match state {
        WatchPortfolio::Empty => "No watched wallets or seats yet.".into(),
        WatchPortfolio::WalletsOnly(n) => human_plural(n, "wallet", "wallets"),
        WatchPortfolio::SeatsOnly(n) => human_plural(n, "seat", "seats"),
        WatchPortfolio::Both { wallets, seats } => format!(
            "{} · {}",
            human_plural(wallets, "wallet", "wallets"),
            human_plural(seats, "seat", "seats")
        ),
    }
}

impl Render for ImdPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.mount(window, cx);
        if !self.visible {
            return col();
        }
        let mut body = col()
            .flex_shrink_0()
            .child(self.header(cx))
            .children(self.ui.notices.banners(cx));
        let seconds = self.ui.cooldown();
        if seconds > 0 {
            body = body.child(warning(
                format!("IMD paused network requests. Retry in {seconds} seconds."),
                cx,
            ));
        }
        let (Some(s), Some(i)) = (&self.ui.snapshot, &self.ui.inputs) else {
            return body.child(quiet_value(
                if self.local_slot.busy {
                    "Reading saved IMD records…"
                } else {
                    "Refresh to read saved IMD records."
                },
                cx,
            ));
        };
        for (error, title) in [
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
        ] {
            if let Some(detail) = error {
                body = body.child(notice_banner(
                    NoticeTone::ErrorRed,
                    title,
                    Some(detail.clone().into()),
                    cx,
                ));
            }
        }
        if self.break_mode == BreakUiMode::Normal && !self.online() && seconds == 0 {
            let reason = s
                .capabilities
                .blocked_reason
                .as_deref()
                .unwrap_or("Check your connection and refresh IMD to resume network requests.");
            body = body.child(
                wrap_bar()
                    .child(quiet_value(reason.to_owned(), cx))
                    .child(btn(
                        "imd-settings",
                        "Open Settings",
                        Btn::Ghost,
                        false,
                        cx.listener(|v, _, w, cx| {
                            let anchor = if v.posture.offline {
                                SettingsAnchor::OfflineSession
                            } else {
                                SettingsAnchor::Connections
                            };
                            let _ = v
                                .work_view
                                .update(cx, |work, cx| work.open_global_settings(anchor, w, cx));
                        }),
                    )),
            );
        }
        if self.ui.pending_presence.is_some() {
            body = body.child(quiet_value("Waiting for system confirmation…", cx));
        } else if self.wallet_slot.busy || self.paid_slot.busy {
            body = body.child(quiet_value("Updating IMD…", cx));
        }
        body.child(match self.ui.section {
            ImdSection::Workers => col()
                .child(self.guidance(s, cx))
                .child(self.watchlist(s, i, cx))
                .child(self.explorer(s, i, cx)),
            ImdSection::Request => self.request(s, i, cx),
            ImdSection::Activity => self.activity(s, i, cx),
            ImdSection::Settings => self.settings(s, i, cx),
        })
    }
}

impl ImdPanelView {
    fn header(&self, cx: &Cx) -> Div {
        let tabs = choice_set(
            "imd-section",
            &[
                (ImdSection::Workers, "Workers"),
                (ImdSection::Request, "Request"),
                (ImdSection::Activity, "Activity"),
                (ImdSection::Settings, "Wallet & Settings"),
            ],
            self.ui.section,
            Self::section,
            cx,
        );
        let via = if self.via_tor {
            "IMD: Tor"
        } else {
            "IMD: Direct HTTPS"
        };
        let cancel = self.inspect_slot.busy;
        let mut bar = wrap_bar()
            .child(btn(
                "imd-transport",
                via,
                Btn::Ghost,
                self.busy() || self.watch_slot.busy,
                cx.listener(|v, _, _, cx| {
                    if !v.live(cx) {
                        return;
                    }
                    v.local_slot.cancel();
                    v.inspect_slot.cancel();
                    v.wallet_slot.cancel();
                    v.paid_slot.cancel();
                    v.local_nft_slot.cancel();
                    v.watch_slot.cancel();
                    v.ui.reply = None;
                    v.ui.remote_preflight = None;
                    v.ui.prepared_quote = None;
                    v.ui.pending_presence = None;
                    v.ui.tracking_draft = false;
                    v.ui.submitting = false;
                    v.ui.notices.clear();
                    v.via_tor = !v.via_tor;
                    v.reload(false, cx);
                }),
            ))
            .child(btn(
                "imd-refresh",
                if cancel { "Cancel" } else { "Refresh" },
                Btn::Ghost,
                !cancel && (self.busy() || self.watch_slot.busy),
                cx.listener(|v, _, _, cx| v.refresh(cx)),
            ));
        let (status, tone) = match self.ui.reply.as_ref() {
            Some(reply) if !reply.from_cache && self.online() => {
                ("Live".to_owned(), NoticeTone::LiveGreen)
            }
            Some(_) => ("Last known".into(), NoticeTone::Neutral),
            None => ("Cached".into(), NoticeTone::Neutral),
        };
        bar = bar.child(status_pill(status, tone, cx));
        if let Some(page) = self.ui.cached() {
            bar = bar.child(quiet_value(format!("As of {}", page.as_of), cx));
        }
        if let Some(parent) = self.ui.route_stack.last().cloned() {
            bar = bar.child(btn(
                "imd-back",
                "Back",
                Btn::Ghost,
                false,
                cx.listener(move |v, _, _, cx| v.route(parent.clone(), cx)),
            ));
            if let Some(route) = &self.ui.current_route {
                bar = bar.child(selectable_mono("imd-route", route.cache_key(), cx).flex_1());
            }
        }
        col().child(tabs).child(bar)
    }

    fn readiness(&self, s: &ImdServiceSnapshot) -> ImdLocalAccountReadiness {
        use ImdLocalAccountReadiness::*;
        if s.wallet_load_error.is_some() || s.journal_load_error.is_some() {
            return Corrupted;
        }
        if payer(s).is_none() {
            return NotCreated;
        }
        if s.has_uncertain_orders {
            return LockedByUncertainOrders(s.action_graph.uncertain_order_count);
        }
        if !policy_ready(s) {
            return NeedsSpendPolicy;
        }
        if self.ui.contract_unsupported {
            return ContractUnsupported;
        }
        let Some(status) = &self.ui.onchain_status else {
            return CreatedUnchecked;
        };
        if status.unlimited_allowance_detected {
            return UnlimitedPermit2;
        }
        let missing_imd = !imd_compare_atomic(&status.token_balance_atomic, "0").is_gt();
        let missing_gas = !status.has_minimum_gas;
        if missing_imd || missing_gas {
            return NeedsFunding {
                missing_imd,
                missing_gas,
            };
        }
        if !imd_compare_atomic(&status.permit2_allowance_atomic, "0").is_gt() {
            return NeedsPermit2;
        }
        Ready
    }

    fn wallet_link(&self, cx: &Cx) -> Button {
        btn(
            "imd-wallet-link",
            "Open Wallet & Settings",
            Btn::Ghost,
            false,
            cx.listener(|v, _, _, cx| v.section(ImdSection::Settings, cx)),
        )
    }

    fn unblock(&self, s: &ImdServiceSnapshot, cx: &Cx) -> Div {
        use ImdLocalAccountReadiness::*;
        let mut bar = wrap_bar();
        let state = self.readiness(s);
        let note = match state {
            Corrupted => "Restore access to the wallet and payment history before you pay.",
            NotCreated => "Create a separate wallet to pay for IMD requests.",
            CreatedUnchecked => "Check the IMD balance, ETH for gas and Permit2 allowance.",
            ContractUnsupported => {
                "IMD does not support contract wallets. Use an EOA or EIP-7702 account."
            }
            NeedsFunding {
                missing_imd,
                missing_gas,
            } => match (missing_imd, missing_gas) {
                (true, true) => "Add IMD and ETH for gas on Ethereum Mainnet.",
                (true, false) => "Add IMD on Ethereum Mainnet.",
                _ => "Add ETH for gas on Ethereum Mainnet.",
            },
            NeedsSpendPolicy => "Choose a recipient and spending limits before requesting a quote.",
            LockedByUncertainOrders(n) => {
                return bar.child(warning(format!(
                    "{} awaiting confirmation. Reconcile before paying or changing Permit2.", human_plural(n, "order", "orders")
                ), cx)).child(btn("imd-reconcile-link", "Reconcile Orders", Btn::Primary, false,
                    cx.listener(|v, _, w, cx| v.mine(w, cx))));
            }
            UnlimitedPermit2 => "The Permit2 allowance is unlimited. Revoke it and choose a limit.",
            NeedsPermit2 => "Set a bounded Permit2 allowance to pay the swarm.",
            Ready => "Wallet checks passed. Review the exact amount before paying.",
        };
        bar = bar.child(quiet_value(note, cx));
        match state {
            NotCreated => bar.child(self.create_button("Create IMD Wallet", cx)),
            NeedsSpendPolicy => {
                bar.child(self.preset_button("Trust IMD Treasury (5 / 25 IMD)", s, cx))
            }
            CreatedUnchecked => bar.child(self.balance_button(cx)),
            Ready => bar,
            _ => bar.child(self.wallet_link(cx)),
        }
    }

    fn guidance(&self, s: &ImdServiceSnapshot, cx: &Cx) -> Div {
        let mut card = card_box("imd-guidance", cx)
            .child(section_heading_sm("What you can do right now"))
            .child(quiet_value(
                "You can hire the swarm without a Seat NFT. Keep seats in your external wallet and watch its 0x address or #seat IDs.",
                cx,
            ))
            .child(quiet_value(portfolio(&s.watchlist), cx))
            .child(self.unblock(s, cx))
            .child(btn("imd-open-request", "Open Request", Btn::Primary, false,
                cx.listener(|v, _, _, cx| v.section(ImdSection::Request, cx))));
        if payer(s).is_some() {
            card = card.child(self.seats(s, cx));
        }
        col().child(card)
    }

    fn seats(&self, s: &ImdServiceSnapshot, cx: &Cx) -> Div {
        let text = match &self.ui.local_wallet_seats {
            SeatOwnership::Unchecked => "Checking shares the requester address with IMD.".into(),
            SeatOwnership::NoneOwned => "No Seat NFTs found in the requester wallet.".into(),
            SeatOwnership::OwnsSeats(ids) => format!("Requester wallet · {}", seat_summary(ids)),
        };
        wrap_bar().child(quiet_value(text, cx)).child(btn(
            "imd-check-seats",
            if self.local_nft_slot.busy {
                "Checking…"
            } else {
                "Check Local Seat NFTs"
            },
            Btn::Ghost,
            !self.online() || self.local_nft_slot.busy || s.watchlist_load_error.is_some(),
            cx.listener(|v, _, _, cx| v.check_seats(cx)),
        ))
    }

    fn watchlist(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let raw = value(&i.targets, cx);
        let label = value(&i.label, cx);
        let disabled = self.watch_disabled(s);
        let valid = imd_parse_watch_batch(&raw).is_some();
        let query = value(&i.watch_filter, cx).to_lowercase();
        let mut card = card_box("imd-watches", cx)
            .child(section_heading_sm("Watched wallets and seats"))
            .child(quiet_value(portfolio(&s.watchlist), cx))
            .child(field_row(
                "Up to 50 addresses or seat IDs, separated by commas, spaces or semicolons",
                &i.targets,
                disabled,
            ))
            .child(field_row("Label (optional)", &i.label, disabled))
            .when(!raw.is_empty() && !valid, |b| {
                b.child(quiet_value(
                    "Check each 0x address and numeric seat ID.",
                    cx,
                ))
            })
            .child(btn(
                "imd-watch-add",
                "Add to Watchlist",
                Btn::Primary,
                disabled || !valid,
                cx.listener(move |v, _, _, cx| {
                    v.watch(
                        raw.clone(),
                        (!label.is_empty()).then(|| label.clone()),
                        None,
                        cx,
                    )
                }),
            ));
        if filter_visible(s.watchlist.len(), &query) {
            card = card.child(Input::new(&i.watch_filter).aria_label("Filter watched targets"));
        }
        if !s.watchlist.is_empty() {
            let rows = s
                .watchlist
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let label = entry.label.as_deref().unwrap_or_default();
                    matches_filter(
                        query.trim_start_matches('#'),
                        &[label, &entry.kind, &entry.value],
                    )
                    .then_some(index)
                })
                .collect();
            card = card.child(list("imd-watches-frame", rows, 76., cx, Self::watch_row));
        }
        col().child(card)
    }

    fn watch_disabled(&self, s: &ImdServiceSnapshot) -> bool {
        self.busy() || self.watch_slot.busy || s.watchlist_load_error.is_some()
    }

    fn inspect_button(&self, id: String, label: &'static str, route: ImdRoute, cx: &Cx) -> Button {
        let available = self.ui.snapshot.as_ref().is_some_and(|s| {
            (self.online() && s.watchlist_load_error.is_none())
                || s.cached_pages.contains_key(&route.cache_key())
        });
        btn(
            id,
            label,
            Btn::Ghost,
            !available || self.break_mode != BreakUiMode::Normal,
            cx.listener(move |v, _, _, cx| v.route(route.clone(), cx)),
        )
    }

    fn watch_row(&self, index: usize, cx: &Cx) -> Option<AnyElement> {
        let s = self.ui.snapshot.as_ref()?;
        let entry = s.watchlist.get(index)?.clone();
        let wallet = entry.kind == "wallet";
        let kind = if wallet { "Wallet" } else { "Seat" };
        let title = if wallet {
            middle_truncate(&entry.value, 24)
        } else {
            format!("#{}", entry.value)
        };
        let mut detail = entry.label.clone().unwrap_or_default();
        if wallet
            && let Some(ids) = self
                .ui
                .discovered_wallet_seats
                .get(&entry.value.to_ascii_lowercase())
        {
            detail = format!("{detail}  {}", seat_summary(ids));
        }
        let mut actions = wrap_bar()
            .w_auto()
            .child(status_pill(kind, NoticeTone::Neutral, cx));
        if let Some(route) = watch_route(&entry) {
            actions = actions.child(self.inspect_button(
                format!("imd-inspect-{index}"),
                "Inspect",
                route,
                cx,
            ));
        }
        actions = actions.child(btn(
            ("imd-remove", index),
            "Remove",
            Btn::Ghost,
            self.watch_disabled(s),
            cx.listener(move |v, _, _, cx| v.watch(String::new(), None, Some(entry.clone()), cx)),
        ));
        Some(
            vlist_row(
                ("imd-watch", index),
                76.,
                cx.theme().border,
                title,
                Some(detail.into()),
                actions,
                cx,
            )
            .into_any_element(),
        )
    }

    fn explorer(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let input = value(&i.lookup, cx);
        let lookup = parse_imd_lookup(&input);
        let mut bar = wrap_bar().child(
            Input::new(&i.lookup)
                .aria_label("Find an IMD record")
                .flex_1(),
        );
        if let Some(route) = lookup {
            bar = bar.child(self.inspect_button("imd-lookup".into(), "Inspect", route, cx));
            if let Ok(id) = Uuid::parse_str(&input) {
                bar = bar.child(self.inspect_button(
                    "imd-lookup-goal".into(),
                    "Inspect Goal",
                    ImdRoute::Goal(id),
                    cx,
                ));
            }
        } else {
            bar = bar.child(btn("imd-lookup", "Inspect", Btn::Ghost, true, |_, _, _| {}));
        }
        let mut body = col()
            .child(section_heading_sm("Find a seat, wallet, job or goal"))
            .child(bar)
            .child(quiet_value(
                "Use a #seat, 0x address, job or goal UUID, or an explorer.imd.fun link.",
                cx,
            ));
        let (Some(page), Some(route)) = (self.ui.page(), &self.ui.current_route) else {
            return body.child(empty_state_card(
                "imd-no-page",
                "No results saved for this view",
                "Refresh when connected to IMD, or inspect a saved wallet or seat.",
                None,
                cx,
            ));
        };
        let mut actions = wrap_bar().child(btn(
            "imd-chat",
            "Draft in Chat",
            Btn::Ghost,
            self.break_mode != BreakUiMode::Normal,
            cx.listener(|v, _, w, cx| v.draft_chat(w, cx)),
        ));
        if let Some(raw) = watch_value(route) {
            let existing = watched(s, route).cloned();
            let title = if existing.is_some() {
                "Watching ✓"
            } else {
                "Add to Watchlist"
            };
            actions = actions.child(btn(
                "imd-watch-current",
                title,
                Btn::Ghost,
                self.watch_disabled(s),
                cx.listener(move |v, _, _, cx| v.watch(raw.clone(), None, existing.clone(), cx)),
            ));
        }
        body = body
            .child(selectable_text("imd-summary", page.summary.clone(), cx))
            .child(actions);
        for (index, sec) in page.sections.iter().enumerate() {
            body = body.child(self.page_section(index, sec, i, cx));
        }
        body
    }

    fn page_section(
        &self,
        index: usize,
        sec: &ImdPageSection,
        i: &Inputs,
        cx: &Cx,
    ) -> Stateful<Div> {
        let mut card =
            card_box(("imd-page", index), cx).child(section_heading_sm(sec.title.clone()));
        if let Some(headline) = &sec.headline {
            card = card.child(selectable_text(
                format!("imd-headline-{index}"),
                headline.clone(),
                cx,
            ));
        }
        if let Some(p) = &sec.progress {
            let pct = (u128::from(p.accepted) * 100 / u128::from(p.total.max(1))).min(100) as u64;
            card = card
                .child(quiet_value(
                    format!("{} of {} {}", p.accepted, p.total, p.unit),
                    cx,
                ))
                .child(progress_bar(pct, cx));
        }
        if !sec.facts.is_empty() {
            let rows = sec.facts.iter().enumerate().map(|(n, fact)| {
                let id = format!("imd-fact-{index}-{n}");
                if fact.copyable {
                    address_line(
                        &id,
                        &fact.label,
                        &fact.value,
                        self.break_mode != BreakUiMode::Normal,
                        cx,
                    )
                    .into_any_element()
                } else {
                    kv_sub(fact.label.clone(), "", fact.value.clone(), cx)
                }
            });
            card = card.child(grouped_rows(("imd-facts", index), rows, cx));
        }
        if sec.rows.is_empty() {
            if let Some(empty) = &sec.empty_text {
                card = card.child(quiet_value(empty.clone(), cx));
            }
        } else if let Some(filter) = i.page_filters.get(&index) {
            let query = value(filter, cx).to_lowercase();
            if filter_visible(sec.rows.len(), &query) {
                card = card.child(Input::new(filter).aria_label("Filter results"));
            }
            let rows = sec
                .rows
                .iter()
                .enumerate()
                .filter_map(|(n, r)| {
                    matches_filter(&query, &[&r.title, &r.detail, &r.status]).then_some(n)
                })
                .collect();
            card = card.child(list(
                format!("imd-page-rows-{index}"),
                rows,
                76.,
                cx,
                move |v, n, cx| v.page_row(index, n, cx),
            ));
        }
        if let Some(footer) = &sec.footer {
            card = card.child(quiet_value(footer.clone(), cx));
        }
        card
    }

    fn page_row(&self, index: usize, n: usize, cx: &Cx) -> Option<AnyElement> {
        let row = self.ui.page()?.sections.get(index)?.rows.get(n)?;
        let s = self.ui.snapshot.as_ref()?;
        let id = format!("imd-page-{index}-{n}");
        let mut actions = wrap_bar().w_auto();
        if let Some(target) = &row.target {
            if matches!(self.ui.current_route, Some(ImdRoute::Wallet(_)))
                && let ImdRoute::Worker(seat) = target
            {
                let raw = format!("#{seat}");
                let pinned = watched(s, target).is_some();
                actions = actions.child(btn(
                    format!("{id}-pin"),
                    if pinned { "Pinned" } else { "Pin Seat" },
                    Btn::Ghost,
                    pinned || self.watch_disabled(s),
                    cx.listener(move |v, _, _, cx| v.watch(raw.clone(), None, None, cx)),
                ));
            }
            actions = actions.child(self.inspect_button(
                format!("{id}-inspect"),
                "Inspect",
                target.clone(),
                cx,
            ));
        }
        if let Some(copy) = &row.copy_value {
            actions = actions.child(copy_button(
                format!("{id}-copy"),
                row.copy_label.clone().unwrap_or_else(|| "Copy".into()),
                copy.clone(),
                self.break_mode != BreakUiMode::Normal,
            ));
        }
        let detail = format!("{} · {}", row.status, row.detail);
        Some(
            vlist_row(
                id,
                76.,
                cx.theme().border,
                row.title.clone(),
                Some(detail.into()),
                actions,
                cx,
            )
            .into_any_element(),
        )
    }
}

fn order_lock(s: &ImdServiceSnapshot, cx: &Cx) -> Option<Div> {
    s.has_uncertain_orders.then(|| col()
        .child(warning("A payment was interrupted. Permit2 changes are locked until you reconcile the uncertain orders.", cx))
        .child(btn("imd-uncertain-orders", "Go to Activity → Mine", Btn::Primary, false,
            cx.listener(|v, _, w, cx| v.mine(w, cx)))))
}

fn notes(id: &'static str, title: &'static str, lines: &[String], filter: &Field, cx: &Cx) -> Div {
    let query = value(filter, cx).to_lowercase();
    let mut body = col().child(section_heading_xs(title));
    if filter_visible(lines.len(), &query) {
        body = body.child(Input::new(filter).aria_label("Filter results"));
    }
    let rows: Vec<_> = lines
        .iter()
        .filter(|text| matches_filter(&query, &[text]))
        .cloned()
        .collect();
    body.child(list(
        id,
        (0..rows.len()).collect(),
        60.,
        cx,
        move |_, n, cx| {
            Some(
                vlist_row(
                    format!("{id}-{n}"),
                    60.,
                    cx.theme().border,
                    rows.get(n)?.clone(),
                    None,
                    div(),
                    cx,
                )
                .into_any_element(),
            )
        },
    ))
}

impl ImdPanelView {
    fn edit_draft(&mut self) {
        if self.ui.tracking_draft {
            self.paid_slot.cancel();
            self.ui.tracking_draft = false;
            self.ui.pending_presence = None;
        }
        self.ui.draft_check = None;
        self.ui.remote_preflight = None;
        self.ui.prepared_quote = None;
        self.ui.confirm_browser_handoff = false;
        self.ui.active_proposal_id = None;
        self.ui.request_mainnet_opt_in = false;
    }

    fn review(&mut self, proposal: &ImdRequestProposal, w: &mut Window, cx: &mut Cx) {
        if self.busy() || !self.live(cx) || proposal.state != ImdProposalState::Prepared {
            return;
        }
        let Some(&(kind, _)) = OUTPUTS
            .iter()
            .find(|(kind, _)| *kind == proposal.output_kind)
        else {
            self.ui
                .notices
                .fail("This proposal uses an unsupported output format.");
            cx.notify();
            return;
        };
        let steps = proposal.goal_bounds.as_ref().map_or(4, |b| b.max_steps);
        if !(1..=CLOAK_TESTED_MAX_GOAL_STEPS).contains(&steps)
            || proposal
                .goal_bounds
                .as_ref()
                .is_some_and(|b| b.allow_purchased_child_jobs)
            || proposal.brief.chars().count() > 8_000
            || proposal
                .public_source_url
                .as_ref()
                .is_some_and(|url| url.chars().count() > 1_024 || url.contains(['\n', '\r']))
        {
            self.ui.notices.fail("This proposal exceeds the supported request limits. Ask the agent for a new proposal.");
            cx.notify();
            return;
        }
        self.edit_draft();
        let Some(i) = &mut self.ui.inputs else { return };
        i.set_draft(proposal, w, cx);
        self.ui.output_kind = kind;
        self.ui.goal_steps = steps;
        self.ui.active_proposal_id = Some(proposal.proposal_id.clone());
        self.check_draft(cx);
    }

    fn dismiss(&mut self, id: String, cx: &mut Cx) {
        if self.busy() {
            return;
        }
        if self.ui.active_proposal_id.as_ref() == Some(&id) {
            self.edit_draft();
        }
        self.local(
            Lane::Paid,
            cx,
            move |svc| svc.imd_dismiss_proposal(&id, "Dismissed by owner"),
            |v, proposals, _| {
                if let Some(s) = &mut v.ui.snapshot {
                    s.proposals = proposals;
                }
                v.ui.notices.succeed("Proposal dismissed.");
            },
        );
    }

    fn check_draft(&mut self, cx: &mut Cx) {
        if self.busy() {
            return;
        }
        let Some(i) = &self.ui.inputs else { return };
        let brief = i.brief.read(cx).value().to_string();
        let source = value(&i.source, cx);
        let kind = self.ui.output_kind;
        self.ui.notices.clear();
        self.ui.draft_check = None;
        self.ui.confirm_browser_handoff = false;
        self.ui.remote_preflight = None;
        self.ui.prepared_quote = None;
        self.ui.tracking_draft = true;
        self.local(
            Lane::Paid,
            cx,
            move |svc| {
                svc.imd_check_draft_disclosure(
                    kind,
                    &brief,
                    (!source.is_empty()).then_some(source.as_str()),
                )
            },
            |v, check, _| {
                v.ui.tracking_draft = false;
                v.ui.draft_check = Some(check);
            },
        );
    }

    fn handoff(&mut self, cx: &mut Cx) {
        if !self.live(cx) || !std::mem::take(&mut self.ui.confirm_browser_handoff) {
            return;
        }
        if let Some(check) = &self.ui.draft_check
            && check.disclosure_scan.passed
            && self
                .service
                .snapshot()
                .is_ok_and(|s| WorkPosture::from_snapshot(&s).links_allowed())
        {
            let handoff_url = &check.browser_handoff_url;
            cx.open_url(handoff_url);
        }
        cx.notify();
    }

    fn steps(&self) -> Option<u32> {
        (self.ui.output_kind == "research_goal").then_some(self.ui.goal_steps)
    }

    fn preflight(&mut self, cx: &mut Cx) {
        if !self.online() || self.busy() {
            return;
        }
        let (Some(check), Some(i)) = (&self.ui.draft_check, &self.ui.inputs) else {
            return;
        };
        if !check.disclosure_scan.passed {
            return;
        }
        let input = ImdPreflightInput {
            output_kind: self.ui.output_kind.into(),
            brief: i.brief.read(cx).value().to_string(),
            public_source_url: check.public_source_url.clone(),
            draft_check_token: check.draft_check_token.clone(),
            requested_goal_steps: self.steps(),
            via_tor: self.via_tor,
        };
        self.ui.remote_preflight = None;
        self.ui.prepared_quote = None;
        self.ui.confirm_browser_handoff = false;
        self.ui.tracking_draft = true;
        let service = self.service.clone();
        self.run(
            Lane::Paid,
            None,
            cx,
            async move { service.imd_run_remote_preflight(input).await },
            |v, result, _| {
                v.ui.tracking_draft = false;
                v.ui.remote_preflight = result.ok();
            },
        );
    }

    fn can_quote(&self, s: &ImdServiceSnapshot) -> bool {
        self.online()
            && !self.busy()
            && payer(s).is_some()
            && policy_ready(s)
            && s.wallet_load_error.is_none()
            && s.journal_load_error.is_none()
            && !s.has_uncertain_orders
            && (!mainnet_opt_in_needed(s) || self.ui.request_mainnet_opt_in)
            && self
                .ui
                .draft_check
                .as_ref()
                .is_some_and(|d| d.disclosure_scan.passed)
            && self.ui.remote_preflight.as_ref().is_some_and(|p| {
                p.blockers.is_empty()
                    && !p.proposes_purchased_child_jobs
                    && p.kind == self.ui.output_kind
                    && !p.normalized_input_hash.is_empty()
            })
    }

    fn quote(&mut self, cx: &mut Cx) {
        let (Some(s), Some(i), Some(check), Some(pre)) = (
            &self.ui.snapshot,
            &self.ui.inputs,
            &self.ui.draft_check,
            &self.ui.remote_preflight,
        ) else {
            return;
        };
        if !self.can_quote(s) {
            return;
        }
        let input = ImdQuoteInput {
            output_kind: self.ui.output_kind.into(),
            brief: i.brief.read(cx).value().to_string(),
            public_source_url: check.public_source_url.clone(),
            normalized_input_hash: pre.normalized_input_hash.clone(),
            requested_goal_steps: self.steps(),
            mainnet_opt_in: self.ui.request_mainnet_opt_in,
            via_tor: self.via_tor,
        };
        self.ui.prepared_quote = None;
        self.ui.tracking_draft = true;
        let service = self.service.clone();
        self.run(
            Lane::Paid,
            None,
            cx,
            async move { service.imd_request_paid_quote(input).await },
            |v, result, _| {
                v.ui.tracking_draft = false;
                v.ui.prepared_quote = result.ok();
            },
        );
    }

    fn presence(
        &mut self,
        lane: Lane,
        reason: String,
        cx: &mut Cx,
        approved: impl FnOnce(&mut Self, PresenceEvidence, &mut Cx) + 'static,
    ) {
        if !self.online() || self.busy() || !self.live(cx) {
            return;
        }
        let service = self.service.clone();
        let generation = self.posture.service_generation;
        self.ui.pending_presence = Some(lane);
        self.ui.tracking_draft = lane == Lane::Paid;
        self.run(
            lane,
            None,
            cx,
            async move {
                service
                    .request_owner_presence_async(reason, generation)
                    .recv()
                    .await
                    .map_err(|_| {
                        ServiceError::Runtime("System confirmation was interrupted.".into())
                    })?
            },
            move |v, result, cx| {
                if v.ui.pending_presence.take() != Some(lane) {
                    return;
                }
                v.ui.tracking_draft = false;
                if let Ok(evidence) = result
                    && v.online()
                    && v.live(cx)
                {
                    approved(v, evidence, cx);
                }
            },
        );
    }

    fn shortfalls(&self, quote: &ImdPreparedQuote) -> Vec<&'static str> {
        let mut issues = Vec::new();
        if self.ui.contract_unsupported {
            issues.push("This wallet is a contract. IMD requires an EOA or EIP-7702 account.");
        } else if let Some(status) = &self.ui.onchain_status {
            let total = &quote.review.amount_atomic;
            if !status
                .payer_address
                .eq_ignore_ascii_case(&quote.review.payer)
            {
                issues.push("Refresh balances for the wallet named in the quote.");
            }
            if imd_compare_atomic(&status.token_balance_atomic, total).is_lt() {
                issues.push("The IMD balance is below the quoted amount.");
            }
            if imd_compare_atomic(&status.permit2_allowance_atomic, total).is_lt() {
                issues.push("The Permit2 allowance is below the quoted amount.");
            }
            if !status.has_minimum_gas {
                issues.push("Add ETH for gas before paying.");
            }
            if status.unlimited_allowance_detected {
                issues.push("Revoke the unlimited allowance and set a bounded amount.");
            }
        } else {
            issues.push("Refresh balances to check the payer, IMD, gas and Permit2 allowance.");
        }
        issues
    }

    fn can_pay(&self, s: &ImdServiceSnapshot, q: &ImdPreparedQuote) -> bool {
        self.can_quote(s)
            && quote_seconds(q) > 0
            && self.shortfalls(q).is_empty()
            && q.review.chain_id == IMD_MAINNET_CHAIN_ID
            && q.review
                .token_address
                .eq_ignore_ascii_case(IMD_MAINNET_TOKEN)
            && payer(s).is_some_and(|p| p.eq_ignore_ascii_case(&q.review.payer))
            && self
                .ui
                .remote_preflight
                .as_ref()
                .is_some_and(|pre| pre.normalized_input_hash == q.review.normalized_input_hash)
    }

    fn approve_quote(&mut self, cx: &mut Cx) {
        let (Some(s), Some(q), Some(i)) =
            (&self.ui.snapshot, &self.ui.prepared_quote, &self.ui.inputs)
        else {
            return;
        };
        if !self.can_pay(s, q) {
            return;
        }
        let reason = format!(
            "Pay {} on Ethereum Mainnet to {} for IMD order {}.",
            imd(&q.review.amount_atomic),
            q.review.pay_to,
            q.order_id
        );
        let input = ImdSubmitQuoteInput {
            prepared: q.clone(),
            expected_reviewed_payload_hash: q.reviewed_payload_hash.clone(),
            mainnet_opt_in: self.ui.request_mainnet_opt_in,
            proposal_id: self.ui.active_proposal_id.clone(),
            via_tor: self.via_tor,
            rpc_url_override: i.rpc_url(cx),
            expected_service_generation: s.service_generation,
            expected_policy_epoch: s.policy_epoch,
        };
        self.presence(Lane::Paid, reason, cx, move |v, evidence, cx| {
            let (Some(s), Some(q)) = (&v.ui.snapshot, &v.ui.prepared_quote) else {
                return;
            };
            if q != &input.prepared || !v.can_pay(s, q) {
                v.ui.notices
                    .fail("The quote expired or changed. Request a fresh quote.");
                v.ui.prepared_quote = None;
                return;
            }
            v.ui.submitting = true;
            let service = v.service.clone();
            v.run(
                Lane::Paid,
                None,
                cx,
                async move { service.imd_submit_approved_quote(input, &evidence).await },
                |v, result, cx| {
                    v.ui.submitting = false;
                    v.ui.prepared_quote = None;
                    v.ui.request_mainnet_opt_in = false;
                    v.ui.onchain_status = None;
                    if let Ok(order) = result {
                        v.ui.notices.succeed(order_status(&order));
                        v.ui.active_proposal_id = None;
                        v.ui.remote_preflight = None;
                    }
                    v.reload(false, cx);
                },
            );
        });
    }

    fn proposals(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let query = value(&i.proposal_filter, cx).to_lowercase();
        let pending: Vec<_> = s
            .proposals
            .iter()
            .enumerate()
            .filter(|(_, p)| p.state == ImdProposalState::Prepared)
            .collect();
        if pending.is_empty() {
            return col();
        }
        let mut body = col().child(section_heading_sm("Pending agent proposals"));
        if filter_visible(pending.len(), &query) {
            body = body.child(Input::new(&i.proposal_filter).aria_label("Filter proposals"));
        }
        let rows = pending
            .into_iter()
            .filter_map(|(n, p)| {
                matches_filter(&query, &[&p.brief, &p.output_kind, &p.created_at]).then_some(n)
            })
            .collect();
        body.child(list("imd-proposals", rows, 76., cx, |v, n, cx| {
            let p = v.ui.snapshot.as_ref()?.proposals.get(n)?.clone();
            let id = p.proposal_id.clone();
            let title = format!("{} · {}", p.output_kind, p.created_at);
            let brief = end_truncate(&p.brief, 160);
            let actions = wrap_bar()
                .w_auto()
                .child(btn(
                    ("imd-review", n),
                    "Review",
                    Btn::Primary,
                    v.busy(),
                    cx.listener(move |v, _, w, cx| v.review(&p, w, cx)),
                ))
                .child(btn(
                    ("imd-dismiss", n),
                    "Dismiss",
                    Btn::Ghost,
                    v.busy(),
                    cx.listener(move |v, _, _, cx| v.dismiss(id.clone(), cx)),
                ));
            Some(
                vlist_row(
                    ("imd-proposal", n),
                    76.,
                    cx.theme().border,
                    title,
                    Some(brief.into()),
                    actions,
                    cx,
                )
                .into_any_element(),
            )
        }))
    }

    fn request(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let frozen = self.break_mode != BreakUiMode::Normal || self.ui.submitting;
        let weak = cx.weak_entity();
        let mut composer = card_box("imd-compose", cx).child(section_heading_sm("Request output"));
        if frozen {
            let title = OUTPUTS
                .iter()
                .find(|(kind, _)| *kind == self.ui.output_kind)
                .map_or(self.ui.output_kind, |(_, title)| *title);
            composer = composer.child(quiet_value(title, cx));
        } else {
            composer = composer.child(choice_strip(
                "imd-kind",
                OUTPUTS,
                self.ui.output_kind,
                move |kind, _, cx| {
                    let _ = weak.update(cx, |v, cx| {
                        v.edit_draft();
                        v.ui.output_kind = kind;
                        cx.notify();
                    });
                },
            ));
        }
        if self.ui.output_kind == "research_goal" {
            let steps = [
                (1, "1"),
                (2, "2"),
                (3, "3"),
                (4, "4"),
                (5, "5"),
                (6, "6"),
                (7, "7"),
                (8, "8"),
            ];
            composer = composer.child(section_heading_xs("Maximum research steps"))
                .when(!frozen, |el| el.child(choice_set("imd-steps", &steps, self.ui.goal_steps, |v, steps, cx| {
                    v.edit_draft();
                    v.ui.goal_steps = steps.clamp(1, CLOAK_TESTED_MAX_GOAL_STEPS);
                    cx.notify();
                }, cx)))
                .child(quiet_value("Purchased child jobs, schedules, claims and deployments are disabled in Cloak v1.", cx));
        }
        let url = value(&i.source, cx);
        let invalid_url = !url.is_empty() && !url.starts_with("https://");
        composer = composer
            .child(field_row("Public source URL (optional)", &i.source, frozen))
            .when(invalid_url, |el| {
                el.child(quiet_value(
                    "Use a public https:// URL without credentials.",
                    cx,
                ))
            })
            .child(section_heading_xs("Request brief · up to 8,000 characters"))
            .child(
                Textarea::new(&i.brief)
                    .aria_label("Request brief")
                    .h(px(128.))
                    .disabled(frozen),
            )
            .child(btn(
                "imd-disclosure",
                "Run Disclosure Check",
                Btn::Primary,
                self.busy() || invalid_url || i.brief.read(cx).value().trim().is_empty(),
                cx.listener(|v, _, _, cx| v.check_draft(cx)),
            ));
        let mut body = col()
            .children(order_lock(s, cx))
            .child(self.proposals(s, i, cx))
            .when(self.ui.active_proposal_id.is_some(), |el| {
                el.child(quiet_value(
                    "Reviewing an agent proposal. Editing it creates a separate request.",
                    cx,
                ))
            })
            .child(composer);
        if let Some(check) = &self.ui.draft_check {
            let passed = check.disclosure_scan.passed;
            let (tone, title) = if passed {
                (NoticeTone::LiveGreen, "Disclosure check passed")
            } else {
                (
                    NoticeTone::SecurityOrange,
                    "Disclosure blocked. Edit the brief or URL and check again.",
                )
            };
            body = body.child(notice_banner(
                tone,
                title,
                Some(check.boundary_notice.clone().into()),
                cx,
            ));
            if !check.disclosure_scan.findings.is_empty() {
                body = body.child(notes(
                    "imd-findings",
                    "Disclosure findings",
                    &check.disclosure_scan.findings,
                    &i.findings,
                    cx,
                ));
            }
            if passed {
                let disabled = self.busy() || !self.posture.links_allowed();
                body = body.child(btn(
                    "imd-open-explorer",
                    "Open on explorer.imd.fun ↗",
                    Btn::Ghost,
                    disabled,
                    cx.listener(|v, _, _, cx| {
                        v.ui.confirm_browser_handoff = true;
                        cx.notify();
                    }),
                ));
                if self.ui.confirm_browser_handoff {
                    body = body.child(external_confirm_bar(
                        "imd-browser",
                        "Open the IMD request page outside Cloak?",
                        check.browser_handoff_url.clone(),
                        (
                            "imd-browser-cancel",
                            cx.listener(|v, _, _, cx| {
                                v.ui.confirm_browser_handoff = false;
                                cx.notify();
                            }),
                        ),
                        (
                            "imd-browser-confirm",
                            disabled,
                            cx.listener(|v, _, _, cx| v.handoff(cx)),
                        ),
                        cx,
                    ));
                }
            }
        }
        body.child(self.checkout(s, i, cx))
    }

    fn checkout(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let checked = self
            .ui
            .draft_check
            .as_ref()
            .is_some_and(|d| d.disclosure_scan.passed);
        let mut card = card_box("imd-paid", cx)
            .child(section_heading_sm("Paid request"))
            .when(!s.has_uncertain_orders, |el| el.child(self.unblock(s, cx)))
            .child(quiet_value(
                "Preflight sends the checked brief and public URL to IMD. Payment requires a separate system confirmation.",
                cx,
            ))
            .child(labeled_checkbox("imd-request-opt", "Allow Ethereum Mainnet IMD spend for this request",
                self.ui.request_mainnet_opt_in, self.busy(), cx.listener(|v, on, _, cx| {
                    v.ui.request_mainnet_opt_in = *on;
                    v.ui.prepared_quote = None;
                    cx.notify();
                })))
            .child(wrap_bar()
                .child(btn("imd-preflight", "Check Preflight", Btn::Ghost, self.busy() || !self.online() || !checked,
                    cx.listener(|v, _, _, cx| v.preflight(cx))))
                .child(btn("imd-quote", "Request Quote", Btn::Primary, !self.can_quote(s),
                    cx.listener(|v, _, _, cx| v.quote(cx)))));
        if let Some(pre) = &self.ui.remote_preflight {
            let ready = pre.blockers.is_empty()
                && !pre.proposes_purchased_child_jobs
                && pre.kind == self.ui.output_kind;
            card = card.child(section_heading_xs(if ready {
                "Preflight ready"
            } else {
                "Preflight blocked"
            }));
            if let Some(summary) = &pre.plan_summary {
                card = card.child(selectable_text("imd-plan", summary.clone(), cx));
            }
            if let Some(n) = pre.effective_max_steps {
                card = card.child(quiet_value(format!("Up to {n} research steps"), cx));
            }
            if !pre.blockers.is_empty() {
                card = card.child(notes(
                    "imd-blockers",
                    "Blockers",
                    &pre.blockers,
                    &i.blockers,
                    cx,
                ));
            }
            if !pre.suggestions.is_empty() {
                card = card.child(notes(
                    "imd-suggestions",
                    "Suggestions",
                    &pre.suggestions,
                    &i.suggestions,
                    cx,
                ));
            }
        }
        let mut body = col().child(card);
        if let Some(q) = &self.ui.prepared_quote {
            body = body.child(self.quote_card(s, q, cx));
        }
        body
    }

    fn quote_card(&self, s: &ImdServiceSnapshot, q: &ImdPreparedQuote, cx: &Cx) -> Div {
        let preview = self.break_mode != BreakUiMode::Normal;
        let r = &q.review;
        let seconds = quote_seconds(q);
        let mut card = card_box("imd-quote-review", cx)
            .child(section_heading_sm(format!("Review payment · {}", imd(&r.amount_atomic))))
            .child(quiet_value("Ethereum Mainnet (eip155:1)", cx))
            .child(selectable_text("imd-action", format!("{} · Order {}", r.action, q.order_id), cx))
            .child(address_line("imd-pay-to", "Recipient", &r.pay_to, preview, cx))
            .when(!r.pay_to.eq_ignore_ascii_case(IMD_CANONICAL_PAY_TO), |el| {
                el.child(warning("This recipient differs from the verified IMD treasury. Check the address before paying.", cx))
            })
            .child(address_line("imd-payer", "From", &r.payer, preview, cx))
            .child(address_line("imd-quote-id", "Quote ID", &r.quote_id, preview, cx))
            .child(address_line("imd-hash", "Reviewed payload hash", &q.reviewed_payload_hash, preview, cx));
        if seconds == 0 {
            card = card.child(warning(
                "Quote expired. Request a fresh quote to continue.",
                cx,
            ));
        } else if preview {
            card = card.child(quiet_value("Preview quote · expires January 1, 2100", cx));
        } else {
            card = card.child(quiet_value(format!("Expires in {seconds} seconds"), cx));
        }
        let shortfalls = self.shortfalls(q);
        if !shortfalls.is_empty() {
            for issue in shortfalls {
                card = card.child(warning(issue, cx));
            }
            card = card.child(wrap_bar().child(self.balance_button(cx)).child(btn(
                "imd-quote-wallet",
                "Open Wallet & Settings",
                Btn::Ghost,
                false,
                cx.listener(|v, _, _, cx| v.section(ImdSection::Settings, cx)),
            )));
        }
        col().child(card.child(btn(
            "imd-pay",
            "Approve & Pay",
            Btn::Primary,
            !self.can_pay(s, q),
            cx.listener(|v, _, _, cx| v.approve_quote(cx)),
        )))
    }
}

fn payment_text(track: &Payment) -> (String, Option<&str>) {
    match track {
        Payment::NotRequired => ("Not required".into(), None),
        Payment::Quoted => ("Quoted".into(), None),
        Payment::SignedPending => ("Signed, pending confirmation".into(), None),
        Payment::Confirmed { tx_hash, .. } => ("Confirmed".into(), tx_hash.as_deref()),
        Payment::Refunded { tx_hash } => ("Refunded".into(), tx_hash.as_deref()),
        Payment::Uncertain { reason } => (format!("Uncertain · {reason}"), None),
        Payment::Failed { reason } => (format!("Failed · {reason}"), None),
    }
}

fn admission_text(track: &Admission) -> String {
    match track {
        Admission::NotSubmitted => "Not submitted".into(),
        Admission::Pending => "Pending".into(),
        Admission::Expired => "Expired".into(),
        Admission::Accepted { job_id, goal_id } => {
            let mut text = "Accepted".to_owned();
            if let Some(id) = job_id {
                text.push_str(&format!(" · Job {id}"));
            }
            if let Some(id) = goal_id {
                text.push_str(&format!(" · Goal {id}"));
            }
            text
        }
        Admission::RefusedAfterPayment {
            reason,
            refund_status,
        } => {
            format!("Refused after payment · Refund {refund_status} · {reason}")
        }
    }
}

fn order_status(o: &Order) -> String {
    format!(
        "Order {} · Payment {} · Admission {}",
        o.order_id.as_deref().unwrap_or(&o.operation_id),
        payment_text(&o.payment_track).0,
        admission_text(&o.admission_track)
    )
}

fn fully_settled_terminal(o: &Order) -> bool {
    matches!(o.payment_track, Payment::Refunded { .. })
        || (matches!(o.payment_track, Payment::Confirmed { .. })
            && matches!(&o.admission_track, Admission::Accepted { job_id, goal_id } if job_id.is_some() || goal_id.is_some()))
}

impl ImdOrderFilter {
    fn includes(self, o: &Order) -> bool {
        match self {
            Self::All => true,
            Self::ActionNeeded => {
                !fully_settled_terminal(o)
                    && (matches!(
                        o.payment_track,
                        Payment::SignedPending
                            | Payment::Uncertain { .. }
                            | Payment::Confirmed { .. }
                            | Payment::Failed { .. }
                    ) || matches!(o.admission_track, Admission::RefusedAfterPayment { .. }))
            }
            Self::Active => {
                matches!(o.payment_track, Payment::Quoted | Payment::SignedPending)
                    || matches!(o.admission_track, Admission::Pending)
            }
            Self::Settled => {
                matches!(
                    o.payment_track,
                    Payment::Confirmed { .. } | Payment::Refunded { .. }
                ) || matches!(o.admission_track, Admission::Accepted { .. })
            }
        }
    }
}

impl ImdPanelView {
    fn recover(&mut self, cx: &mut Cx) {
        if !self.online() || self.busy() {
            return;
        }
        let via = self.via_tor;
        let svc = self.service.clone();
        self.run(
            Lane::Paid,
            None,
            cx,
            async move { svc.imd_recover_orders_by_payer(via).await },
            |v, result, cx| {
                if let Ok(n) = result {
                    v.ui.notices
                        .succeed(format!("Recovered {}.", human_plural(n, "order", "orders")));
                }
                v.reload(false, cx);
            },
        );
    }

    fn reconcile(&mut self, operation: String, cx: &mut Cx) {
        if !self.online() || self.busy() {
            return;
        }
        let via = self.via_tor;
        let svc = self.service.clone();
        self.run(
            Lane::Paid,
            None,
            cx,
            async move { svc.imd_reconcile_order(&operation, via).await },
            |v, result, cx| {
                if let Ok(o) = result {
                    v.ui.notices.succeed(order_status(&o));
                }
                v.reload(false, cx);
            },
        );
    }

    fn activity(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        use ImdActivityFilter::*;
        let tabs = choice_set(
            "imd-activity",
            &[(Network, "Network"), (Watching, "Watching"), (Mine, "Mine")],
            self.ui.activity_filter,
            |v, filter, cx| {
                v.ui.activity_filter = filter;
                v.section(ImdSection::Activity, cx);
            },
            cx,
        );
        col().child(tabs).child(match self.ui.activity_filter {
            Network => self.explorer(s, i, cx),
            Watching => self.watchlist(s, i, cx),
            Mine => self.orders(s, i, cx),
        })
    }

    fn orders(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        use ImdOrderFilter::*;
        let mut body = col()
            .child(wrap_bar().child(section_heading_sm("My orders")).child(btn(
                "imd-recover",
                "Recover Past Orders",
                Btn::Ghost,
                self.busy()
                    || !self.online()
                    || payer(s).is_none()
                    || s.journal_load_error.is_some(),
                cx.listener(|v, _, _, cx| v.recover(cx)),
            )))
            .child(choice_set(
                "imd-orders-filter",
                &[
                    (All, "All"),
                    (ActionNeeded, "Action needed"),
                    (Active, "Active"),
                    (Settled, "Settled"),
                ],
                self.ui.order_filter,
                |v, filter, cx| {
                    v.ui.order_filter = filter;
                    cx.notify();
                },
                cx,
            ));
        if s.orders.is_empty() {
            return body.child(empty_state_card(
                "imd-no-orders",
                "No orders saved",
                "Recover past orders with the requester wallet, or start a new request.",
                None,
                cx,
            ));
        }
        let query = value(&i.order_search, cx).to_lowercase();
        if filter_visible(s.orders.len(), &query) {
            body = body.child(Input::new(&i.order_search).aria_label("Search orders"));
        }
        let rows = s
            .orders
            .iter()
            .enumerate()
            .filter_map(|(n, o)| {
                if !self.ui.order_filter.includes(o) {
                    return None;
                }
                if query.is_empty() {
                    return Some(n);
                }
                let (payment, tx) = payment_text(&o.payment_track);
                matches_filter(
                    &query,
                    &[
                        &o.operation_id,
                        o.order_id.as_deref().unwrap_or_default(),
                        &o.pay_to,
                        &payment,
                        tx.unwrap_or_default(),
                        &admission_text(&o.admission_track),
                        &imd(&o.amount_atomic),
                    ],
                )
                .then_some(n)
            })
            .collect();
        body.child(list("imd-orders", rows, 298., cx, Self::order_row))
    }

    fn order_row(&self, n: usize, cx: &Cx) -> Option<AnyElement> {
        let o = self.ui.snapshot.as_ref()?.orders.get(n)?;
        let id = format!("imd-order-{n}");
        let (payment, tx) = payment_text(&o.payment_track);
        let preview = self.break_mode != BreakUiMode::Normal;
        let mut actions = wrap_bar();
        if let Admission::Accepted { job_id, goal_id } = &o.admission_track {
            if let Some(job) = job_id {
                actions = actions.child(self.inspect_button(
                    format!("{id}-job"),
                    "Inspect Job",
                    ImdRoute::Job(*job),
                    cx,
                ));
            }
            if let Some(goal) = goal_id {
                actions = actions.child(self.inspect_button(
                    format!("{id}-goal"),
                    "Inspect Goal",
                    ImdRoute::Goal(*goal),
                    cx,
                ));
            }
        }
        if !fully_settled_terminal(o) {
            let operation = o.operation_id.clone();
            actions = actions.child(btn(
                format!("{id}-reconcile"),
                "Reconcile",
                Btn::Ghost,
                !self.online() || self.busy(),
                cx.listener(move |v, _, _, cx| v.reconcile(operation.clone(), cx)),
            ));
        }
        let mut details = col()
            .gap_1()
            .flex_shrink_0()
            .child(section_heading_sm(format!(
                "Order {}",
                o.order_id.as_deref().unwrap_or("awaiting ID")
            )))
            .child(selectable_mono(
                format!("{id}-op"),
                format!("Operation {}", o.operation_id),
                cx,
            ))
            .child(quiet_value(
                format!("Created {} · Updated {}", o.created_at, o.updated_at),
                cx,
            ))
            .child(selectable_mono(
                format!("{id}-value"),
                format!("{} → {}", imd(&o.amount_atomic), o.pay_to),
                cx,
            ))
            .child(selectable_text(
                format!("{id}-payment"),
                format!("Payment · {payment}"),
                cx,
            ))
            .child(selectable_text(
                format!("{id}-admission"),
                format!("Admission · {}", admission_text(&o.admission_track)),
                cx,
            ));
        if let Some(hash) = tx {
            details = details.child(
                wrap_bar()
                    .child(selectable_mono(format!("{id}-tx"), hash.to_owned(), cx).flex_1())
                    .child(copy_button(
                        format!("{id}-copy"),
                        "Copy transaction",
                        hash.to_owned(),
                        preview,
                    )),
            );
        }
        let card = col()
            .h(px(298.))
            .gap_1()
            .p_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                v_scroll(format!("{id}-details"))
                    .flex_1()
                    .min_h_0()
                    .child(details),
            )
            .child(actions.flex_shrink_0());
        Some(card.into_any_element())
    }

    fn create_button(&self, label: &'static str, cx: &Cx) -> Button {
        let can_create = self.ui.snapshot.as_ref().is_some_and(|s| {
            s.wallet_load_error.is_none() && s.wallet_status.as_ref().is_some_and(|w| !w.configured)
        });
        btn(
            "imd-create",
            label,
            Btn::Primary,
            self.busy() || !can_create,
            cx.listener(|v, _, _, cx| {
                v.local(
                    Lane::Wallet,
                    cx,
                    |svc| svc.imd_create_wallet(),
                    |v, _, cx| {
                        v.ui.notices.succeed(
                            "Dedicated IMD wallet created. Save a new .cloakvault backup.",
                        );
                        v.reload(false, cx);
                    },
                );
            }),
        )
    }

    fn balance_button(&self, cx: &Cx) -> Button {
        btn(
            "imd-balances",
            "Refresh Balances",
            Btn::Ghost,
            self.busy() || !self.online(),
            cx.listener(|v, _, _, cx| v.balances(cx)),
        )
    }

    fn balances(&mut self, cx: &mut Cx) {
        if !self.online() || self.busy() {
            return;
        }
        let Some(i) = &self.ui.inputs else { return };
        let via = self.via_tor;
        let rpc = i.rpc_url(cx);
        let svc = self.service.clone();
        self.run(
            Lane::Wallet,
            None,
            cx,
            async move { svc.imd_fetch_onchain_status(via, rpc).await },
            |v, result, _| match result {
                Ok(status)
                    if v.ui
                        .snapshot
                        .as_ref()
                        .and_then(payer)
                        .is_some_and(|p| p.eq_ignore_ascii_case(&status.payer_address)) =>
                {
                    v.ui.contract_unsupported = false;
                    v.ui.onchain_status = Some(status);
                }
                Ok(_) => {
                    v.clear_balance();
                    v.ui.notices
                        .fail("The wallet changed. Refresh IMD before continuing.");
                }
                Err(e) => {
                    v.clear_balance();
                    v.ui.contract_unsupported =
                        e.to_string().contains("contract wallets are unsupported");
                }
            },
        );
    }

    fn save_policy(&mut self, input: ImdSpendPolicyInput, cx: &mut Cx) {
        if self.busy()
            || self
                .ui
                .snapshot
                .as_ref()
                .is_none_or(|s| s.journal_load_error.is_some())
        {
            return;
        }
        self.ui.prepared_quote = None;
        self.local(
            Lane::Wallet,
            cx,
            move |svc| svc.imd_save_spend_policy(input),
            |v, policy, cx| {
                if let Some(s) = &mut v.ui.snapshot {
                    s.policy = Some(policy);
                }
                v.ui.notices.succeed("IMD spending limits saved.");
                v.reload(false, cx);
            },
        );
    }

    fn preset_button(&self, title: &'static str, s: &ImdServiceSnapshot, cx: &Cx) -> Button {
        btn(
            "imd-preset",
            title,
            Btn::Ghost,
            self.busy() || s.journal_load_error.is_some(),
            cx.listener(|v, _, w, cx| {
                let Some(i) = &v.ui.inputs else { return };
                set(&i.recipient, IMD_CANONICAL_PAY_TO, w, cx);
                set(&i.per_request, "5", w, cx);
                set(&i.cumulative, "25", w, cx);
                v.ui.mainnet_opt_in_required = true;
                if let Some(input) = i.policy_input(true, cx) {
                    v.save_policy(input, cx);
                }
            }),
        )
    }

    fn grant(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &App) -> Option<String> {
        let total = &rule(s.policy.as_ref()?)?.cumulative_cap_atomic;
        let atomic = decimal(&i.permit, cx)?;
        let word = parse_u256_be(&atomic).ok()?;
        (atomic != "0"
            && !u256_is_unlimited_approval(&word)
            && !imd_compare_atomic(&atomic, total).is_gt())
        .then_some(atomic)
    }

    fn permit_allowed(&self, s: &ImdServiceSnapshot) -> bool {
        !self.busy()
            && self.online()
            && !s.has_uncertain_orders
            && s.journal_load_error.is_none()
            && s.wallet_load_error.is_none()
            && payer(s).is_some()
            && !self.ui.contract_unsupported
            && self
                .ui
                .onchain_status
                .as_ref()
                .is_none_or(|status| status.has_minimum_gas)
    }

    fn permit(&mut self, revoke: bool, cx: &mut Cx) {
        let (Some(s), Some(i)) = (&self.ui.snapshot, &self.ui.inputs) else {
            return;
        };
        if !self.permit_allowed(s) {
            return;
        }
        let Some(address) = payer(s) else { return };
        let amount_atomic = if revoke {
            "0".to_owned()
        } else {
            if mainnet_opt_in_needed(s) && !self.ui.permit2_mainnet_opt_in {
                return;
            }
            let Some(grant) = self.grant(s, i, cx) else {
                return;
            };
            grant
        };
        let reason = format!(
            "Set the Ethereum Mainnet Permit2 allowance to {} for {}. Spender {}.",
            imd(&amount_atomic),
            address,
            IMD_PERMIT2_CONTRACT
        );
        let input = ImdPermit2Input {
            expected_payer: address.to_owned(),
            amount_atomic,
            mainnet_opt_in: !revoke && self.ui.permit2_mainnet_opt_in,
            via_tor: self.via_tor,
            rpc_url_override: i.rpc_url(cx),
            expected_service_generation: s.service_generation,
            expected_policy_epoch: s.policy_epoch,
        };
        self.presence(Lane::Wallet, reason, cx, move |v, evidence, cx| {
            let Some(s) = &v.ui.snapshot else { return };
            if !v.permit_allowed(s)
                || (!revoke && mainnet_opt_in_needed(s) && !v.ui.permit2_mainnet_opt_in)
                || !payer(s).is_some_and(|addr| addr.eq_ignore_ascii_case(&input.expected_payer))
            {
                return;
            }
            v.clear_balance();
            v.ui.permit2_mainnet_opt_in = false;
            let svc = v.service.clone();
            v.run(
                Lane::Wallet,
                None,
                cx,
                async move { svc.imd_approve_permit2(input, &evidence).await },
                |v, result, cx| {
                    if let Ok(receipt) = result {
                        v.ui.notices.succeed(format!(
                            "Permit2 transaction submitted · {}",
                            receipt.tx_hash
                        ));
                        v.balances(cx);
                    }
                },
            );
        });
    }

    fn wallet_card(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let preview = self.break_mode != BreakUiMode::Normal;
        let mut card = card_box("imd-wallet", cx).child(section_heading_sm("Dedicated IMD requester wallet"))
            .child(quiet_value("This Ethereum wallet pays for requests. Include it in your next .cloakvault backup.", cx));
        if let Some(address) = payer(s) {
            let checksum = parse_nonzero_address(address)
                .map(|bytes| to_eip55_checksum(&bytes))
                .unwrap_or_else(|_| address.into());
            card = card.child(address_line(
                "imd-wallet-address",
                "Ethereum address",
                &checksum,
                preview,
                cx,
            ));
            if let Some(wallet) = &s.wallet_status {
                let backing = &wallet.backing;
                if backing.is_os_managed {
                    card = card.child(status_pill(
                        format!("OS Keychain · {}", backing.label),
                        NoticeTone::Neutral,
                        cx,
                    ));
                } else {
                    card = card.child(warning(
                        format!("{} · {}", backing.label, backing.description),
                        cx,
                    ));
                }
            }
            card = card
                .child(field_row(
                    "Secondary Ethereum RPC URL (optional)",
                    &i.rpc,
                    self.busy(),
                ))
                .child(self.balance_button(cx))
                .child(self.seats(s, cx));
        } else if s.wallet_load_error.is_none() {
            card = card.child(self.create_button("Create Dedicated IMD Wallet", cx));
        }
        if self.ui.contract_unsupported {
            card = card.child(warning(
                "Contract wallets are unsupported. Use an EOA or an EIP-7702 wallet.",
                cx,
            ));
        }
        if let Some(status) = &self.ui.onchain_status {
            let account = match status.payer_kind {
                PayerAccountKind::Eoa => "EOA",
                PayerAccountKind::Eip7702Delegated => "EIP-7702",
            };
            card = card.child(metrics_rows(
                [
                    (
                        "IMD Balance",
                        imd(&status.token_balance_atomic),
                        "Ethereum Mainnet",
                    ),
                    (
                        "ETH Gas Balance",
                        amount(&status.eth_balance_wei, "ETH"),
                        "For transaction fees",
                    ),
                    (
                        "Permit2 Allowance",
                        imd(&status.permit2_allowance_atomic),
                        "Current limit",
                    ),
                    ("Account Type", account.to_owned(), "Requester wallet"),
                ],
                cx,
            ));
            if !status.has_minimum_gas {
                card = card.child(warning("Low gas balance. Add ETH on Ethereum Mainnet.", cx));
            }
            if status.unlimited_allowance_detected {
                card = card.child(warning(
                    "Unlimited Permit2 allowance detected. Revoke it and set a bounded amount.",
                    cx,
                ));
            }
        }
        col().child(card)
    }

    fn limits(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let disabled = self.busy() || s.journal_load_error.is_some();
        let input = i.policy_input(self.ui.mainnet_opt_in_required, cx);
        let grant = self.grant(s, i, cx);
        let can_change = self.permit_allowed(s);
        let card = card_box("imd-limits", cx)
            .child(section_heading_sm("Spending limits"))
            .children(order_lock(s, cx))
            .child(self.preset_button("Use Verified IMD Treasury (5 / 25 IMD)", s, cx))
            .child(field_row("Recipient (payTo)", &i.recipient, disabled))
            .child(field_row("Per-request cap in IMD", &i.per_request, disabled))
            .child(field_row("Cumulative cap in IMD", &i.cumulative, disabled))
            .child(labeled_checkbox("imd-required", "Require explicit Mainnet opt-in", self.ui.mainnet_opt_in_required, disabled,
                cx.listener(|v, on, _, cx| {
                    v.ui.mainnet_opt_in_required = *on;
                    cx.notify();
                })))
            .when(input.is_none(), |el| el.child(quiet_value(
                "Enter a nonzero 0x recipient and decimal caps. The per-request cap cannot exceed the cumulative cap.", cx)))
            .child(btn("imd-save-policy", "Save Spend Policy", Btn::Primary, disabled || input.is_none(),
                cx.listener(move |v, _, _, cx| {
                    if let Some(input) = &input { v.save_policy(input.clone(), cx); }
                })))
            .child(section_heading_sm("Bounded Permit2 allowance"))
            .child(quiet_value("Approval and revocation are Ethereum transactions and cost ETH for gas.", cx))
            .child(selectable_mono("imd-spender", format!("Spender {IMD_PERMIT2_CONTRACT}"), cx))
            .child(field_row("Allowance in IMD", &i.permit, disabled))
            .when(grant.is_none(), |el| el.child(quiet_value(
                "Choose a positive, bounded allowance within your saved cumulative cap.", cx)))
            .child(labeled_checkbox("imd-permit-opt", "Allow this Ethereum Mainnet Permit2 approval",
                self.ui.permit2_mainnet_opt_in, disabled, cx.listener(|v, on, _, cx| {
                    v.ui.permit2_mainnet_opt_in = *on;
                    cx.notify();
                })))
            .child(wrap_bar()
                .child(btn("imd-permit", "Approve Permit2", Btn::Primary,
                    !can_change || grant.is_none() || (mainnet_opt_in_needed(s) && !self.ui.permit2_mainnet_opt_in),
                    cx.listener(|v, _, _, cx| v.permit(false, cx))))
                .child(btn("imd-revoke", "Revoke Permit2 (0)", Btn::Ghost, !can_change,
                    cx.listener(|v, _, _, cx| v.permit(true, cx)))));
        col().child(card)
    }

    fn settings(&self, s: &ImdServiceSnapshot, i: &Inputs, cx: &Cx) -> Div {
        let identities = card_box("imd-identities", cx)
            .child(section_heading_sm("Four IMD identities"))
            .child(quiet_value("Watched targets are public 0x addresses and #seat IDs. Watching grants no control.", cx))
            .child(quiet_value("Only the owner can manage a seat on explorer.imd.fun.", cx))
            .child(quiet_value("The dedicated requester wallet pays for IMD work separately from your other wallets.", cx))
            .child(quiet_value("Managed local workers are unavailable pending a license.", cx));
        let tor = if s.tor_endpoint_ready {
            "Ready"
        } else {
            "Unavailable"
        };
        let mut diagnostics = card_box("imd-diagnostics", cx)
            .child(section_heading_sm("Protocol and capabilities"))
            .child(selectable_text(
                "imd-capabilities",
                s.capabilities.summary.clone(),
                cx,
            ))
            .child(quiet_value(
                format!(
                    "{} cached pages · {} quarantined files · Tor endpoint {tor}",
                    s.cached_pages.len(),
                    s.quarantined_items.len()
                ),
                cx,
            ));
        if !s.capabilities.unknown_server_actions.is_empty() {
            diagnostics = diagnostics.child(notes(
                "imd-unknown-actions",
                "Unknown server actions",
                &s.capabilities.unknown_server_actions,
                &i.unknown_actions,
                cx,
            ));
        }
        if !s.quarantined_items.is_empty() {
            let files = s
                .quarantined_items
                .iter()
                .map(|(name, bytes)| format!("{name} · {}", format_bytes(*bytes)))
                .collect::<Vec<_>>();
            diagnostics = diagnostics.child(notes(
                "imd-quarantine",
                "Quarantine · file names and sizes only",
                &files,
                &i.quarantine,
                cx,
            ));
        }
        col()
            .child(self.wallet_card(s, i, cx))
            .child(self.limits(s, i, cx))
            .child(self.watchlist(s, i, cx))
            .child(identities)
            .child(diagnostics)
    }
}

// Preview data never opens a profile, contacts IMD or asks the OS for wallet access.
fn preview(mode: BreakUiMode) -> ImdUi {
    const WHEN: &str = "2026-12-21T12:00:00Z";
    const ADDRESS: &str = "0x1111111111111111111111111111111111111111";
    const MAX: &str =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    let count: usize = match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => 0,
        BreakUiMode::One => 1,
        BreakUiMode::WorstCase => 8,
        BreakUiMode::Huge => 1_000,
    };
    let worst = mode == BreakUiMode::WorstCase;
    let configured = count > 0;
    let atomic = if worst { MAX } else { "2500000000000000000" };
    let label = if worst { WORST_NAME } else { "Research team" };
    let detail = if worst {
        format!("{WORST_CJK_RTL} · {WORST_MARKUP} · {WORST_ZWJ_EMOJI}")
    } else {
        "Summarize the public research notes.".into()
    };
    let mut cached_pages = BTreeMap::new();
    for route in [ImdRoute::Workers, ImdRoute::Activity] {
        let workers = route == ImdRoute::Workers;
        let title = if workers {
            "Workers"
        } else {
            "Network activity"
        };
        let rows = (0..count)
            .map(|n| {
                let seat = if worst && n == 0 {
                    u64::MAX
                } else {
                    n as u64 + 1
                };
                let target = if workers {
                    ImdRoute::Worker(seat)
                } else {
                    ImdRoute::Job(Uuid::from_u128(seat.into()))
                };
                ImdListRow::new(
                    format!("{label} · #{seat}"),
                    &detail,
                    "Working",
                    ImdTone::Working,
                    Some(target),
                )
            })
            .collect();
        let mut section = ImdPageSection::with_rows(title, rows, Some("No records to display."));
        if worst {
            section.headline = Some(WORST_CJK_RTL.into());
            section.progress = Some(ImdProgress {
                unit: "steps".into(),
                accepted: u64::MAX - 1,
                total: u64::MAX,
            });
            section.facts.push(ImdFactRow {
                label: WORST_ZWJ_EMOJI.into(),
                value: WORST_HASH.into(),
                tone: None,
                copyable: true,
            });
        }
        if configured {
            cached_pages.insert(
                route.cache_key(),
                CachedImdSnapshot {
                    route,
                    page: ImdPageView {
                        summary: format!("{title} · {count}"),
                        sections: vec![section],
                        ..Default::default()
                    },
                    previous_summary: None,
                    received_at: WHEN.into(),
                    as_of: WHEN.into(),
                    version_commit: None,
                },
            );
        }
    }
    let watchlist = (0..count)
        .map(|n| {
            let wallet = n % 2 == 1;
            ImdWatchEntry {
                kind: if wallet { "wallet" } else { "seat" }.into(),
                value: if wallet {
                    format!("0x{n:040x}")
                } else if worst && n == 0 {
                    u64::MAX.to_string()
                } else {
                    (n + 1).to_string()
                },
                label: Some(label.into()),
                added_at: WHEN.into(),
            }
        })
        .collect();
    let proposals = (0..count)
        .map(|n| ImdRequestProposal {
            proposal_id: format!("preview-proposal-{n}"),
            output_kind: "report".into(),
            brief: format!("{detail} · {}", n + 1),
            public_source_url: worst.then(|| WORST_URL.into()),
            goal_bounds: None,
            draft_check_token: String::new(),
            boundary_notice: "Preview only".into(),
            state: ImdProposalState::Prepared,
            created_at: WHEN.into(),
            updated_at: WHEN.into(),
        })
        .collect();
    let orders = (0..count)
        .map(|n| {
            let (payment_track, admission_track) = match n % 4 {
                0 if worst => (
                    Payment::Confirmed {
                        tx_hash: Some(WORST_HASH.into()),
                        amount_atomic: atomic.into(),
                        payer: ADDRESS.into(),
                    },
                    Admission::RefusedAfterPayment {
                        reason: WORST_MARKUP.into(),
                        refund_status: "unverified".into(),
                    },
                ),
                1 => (
                    Payment::Uncertain {
                        reason: "Confirmation interrupted".into(),
                    },
                    Admission::Pending,
                ),
                2 => (Payment::Quoted, Admission::NotSubmitted),
                3 => (
                    Payment::Refunded {
                        tx_hash: Some(WORST_HASH.into()),
                    },
                    Admission::Expired,
                ),
                _ => (
                    Payment::Confirmed {
                        tx_hash: Some(WORST_HASH.into()),
                        amount_atomic: atomic.into(),
                        payer: ADDRESS.into(),
                    },
                    Admission::Accepted {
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
    let policy = if configured {
        ImdTokenSpendPolicy::with_mainnet_imd_caps(
            IMD_CANONICAL_PAY_TO,
            "5000000000000000000",
            "25000000000000000000",
        )
        .ok()
    } else {
        Some(ImdTokenSpendPolicy::default())
    };
    let snapshot = ImdServiceSnapshot {
        watchlist,
        watchlist_load_error: None,
        cached_pages,
        quarantined_items: if worst {
            vec![(WORST_NAME.into(), u64::MAX)]
        } else {
            Vec::new()
        },
        wallet_status: Some(ImdLocalWalletStatus {
            configured,
            address: configured.then(|| ADDRESS.into()),
            backing: SecretBackingStatus::from_backing(SecretBacking::MacosKeychain),
        }),
        wallet_load_error: worst
            .then(|| "The saved IMD wallet is corrupted and could not be read.".into()),
        policy,
        orders,
        has_uncertain_orders: count > 1,
        journal_load_error: None,
        proposals,
        proposals_load_error: None,
        capabilities: ImdCapabilityMatrix {
            public_reads_allowed: false,
            unknown_server_actions: if worst {
                vec![WORST_MARKUP.into()]
            } else {
                vec![]
            },
            summary: "Preview only. No IMD connection.".into(),
            blocked_reason: None,
        },
        action_graph: ImdActionGraph {
            network_ready: false,
            local_wallet_configured: configured,
            wallet_corrupted: worst,
            spend_policy_configured: configured,
            journal_corrupted: false,
            watched_wallets_count: count / 2,
            watched_seats_count: count.div_ceil(2),
            pending_proposal_count: count,
            uncertain_order_count: count / 4,
            canonical_pay_to: IMD_CANONICAL_PAY_TO.into(),
            ownership_boundary: String::new(),
            actions: Vec::new(),
        },
        tor_endpoint_ready: false,
        service_generation: 0,
        policy_epoch: 0,
    };
    let mut ui = ImdUi::new();
    ui.snapshot = Some(snapshot);
    if configured {
        ui.onchain_status = Some(ImdOnChainWalletStatus {
            chain_id: 1,
            payer_address: ADDRESS.into(),
            payer_kind: PayerAccountKind::Eoa,
            token_address: IMD_MAINNET_TOKEN.into(),
            token_symbol: "IMD".into(),
            token_decimals: DECIMALS,
            token_balance_atomic: atomic.into(),
            token_balance_display: imd(atomic),
            permit2_allowance_atomic: atomic.into(),
            permit2_allowance_display: imd(atomic),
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
        ui.remote_preflight = Some(ImdRemotePreflightResult {
            kind: "report".into(),
            normalized_input_hash: WORST_HASH.into(),
            blockers: Vec::new(),
            suggestions: vec![detail],
            plan_summary: Some(label.into()),
            effective_max_steps: None,
            proposes_purchased_child_jobs: false,
        });
        ui.prepared_quote = Some(ImdPreparedQuote {
            operation_id: "preview-operation".into(),
            request_key: String::new(),
            order_id: "preview-order".into(),
            bearer_secret_id: String::new(),
            resource: String::new(),
            requester_scope_hash: String::new(),
            policy_version: String::new(),
            valid_after: 0,
            reviewed_payload_hash: WORST_HASH.into(),
            review: ReviewedPaymentInput {
                normalized_input_hash: WORST_HASH.into(),
                payer: ADDRESS.into(),
                quote_id: "preview-quote".into(),
                quote_hash: WORST_HASH.into(),
                action: "job.open".into(),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                amount_atomic: atomic.into(),
                pay_to: IMD_CANONICAL_PAY_TO.into(),
                expires_at: if worst { 0 } else { 4_102_444_800 },
            },
        });
    }
    ui
}
