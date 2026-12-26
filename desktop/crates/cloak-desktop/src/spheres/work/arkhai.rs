//! Arkhai SCM v0.5.0 marketplace, dedicated wallet and owner-reviewed escrow.
#[cfg(feature = "pack-work-markets")]
use super::panels::{panel_header, snapshot_prompt};
#[cfg(feature = "pack-work-markets")]
use super::pick;
use super::schema::WorkProposalDrawer;
#[cfg(feature = "pack-work-markets")]
use super::schema::{LiveLoadState, WorkItemRow, WorkTabId, arkhai_stage_label};
#[cfg(feature = "pack-work-markets")]
use super::shell::app_shell::{WorkAsyncSlot, WorkPosture, render_view_blocks_with_slots};
use super::state::{Cx, WorkWorkbenchView};
#[cfg(feature = "pack-work-markets")]
use crate::spheres::shared_integration::default_struct;
use crate::state::AppSession;
#[cfg(feature = "pack-work-markets")]
use chrono::Utc;
#[cfg(feature = "pack-work-markets")]
use cloak_core::arkhai::identity::load_signer;
#[cfg(feature = "pack-work-markets")]
use cloak_core::arkhai::registry::clear_live_orderbook_cache;
#[cfg(feature = "pack-work-markets")]
use cloak_core::arkhai::{
    ScmDomainKind as Dom, ScmOfferingMode as Off, ScmSettlementMechanism as Mech, *,
};
#[cfg(feature = "pack-work-markets")]
use cloak_core::credentials::WalletSigningKey as ZeroizingString;
#[cfg(feature = "pack-work-markets")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-work-markets")]
use cloak_core::vault::WalletKind;
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::arkhai::{
    AgreementActionRequest, ArkhaiNet as Net, ArkhaiStageParams as StageP, DealReviewInput,
    IN_USE_MSG, NegotiateDraftInput, Shape, build_live_deal_review_notes, build_negotiate_request,
    build_seller_listing_input, contact_map, in_use, net_err, open_vault, pub_url,
    read_wallet_addr, registry_pins, uid,
};
#[cfg(feature = "pack-work-markets")]
use cloak_pack_work_markets::arkhai_view::{
    ArkhaiCmd, ArkhaiTab, ArkhaiViewInput, OrderbookView, SLOT_DETAIL_DEALS, SLOT_DETAIL_MARKET,
    SLOT_DETAIL_SELL, SLOT_HW, SLOT_QUOTE, SLOT_REG, SLOT_SELL_URL, build_arkhai_blocks,
};
#[cfg(feature = "pack-work-markets")]
use cloak_ui_kit::{BreakUiMode, Format, InputCap, Row};
#[cfg(not(feature = "pack-work-markets"))]
use cloak_ui_kit::{EmptyState, UiSurface};
#[cfg(feature = "pack-work-markets")]
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
#[cfg(feature = "pack-work-markets")]
use serde_json::json;
#[cfg(feature = "pack-work-markets")]
use std::collections::BTreeMap;
#[cfg(feature = "pack-work-markets")]
use std::path::Path;

#[cfg(feature = "pack-work-markets")]
#[derive(Clone, Copy)]
enum In {
    Reg,
    Quote,
    Hw,
    Detail,
    Sell,
}

#[cfg(feature = "pack-work-markets")]
const IN_PH: [&str; 5] = [
    "https://your-scm-registry.example (v0.5.0 HTTPS registry)",
    "Paste raw GPU / compute quotes to scrub & compare locally…",
    "Paste nvidia-smi CSV output (e.g. NVIDIA H200, 141 GiB, ECC Enabled)",
    "Fulfillment UID (0x…), payer account, or contact handle (JSON or key=value)",
    "Target HTTPS registry or storefront URL for publishing listings",
];

#[cfg(not(feature = "pack-work-markets"))]
#[derive(Default)]
pub(crate) struct ArkhaiUiState(());

#[cfg(not(feature = "pack-work-markets"))]
impl ArkhaiUiState {
    pub(super) fn cancel_read_only(&mut self) {}

    pub(super) fn cancel_and_clear_ephemeral(&mut self, _locked: bool) {}
}

#[cfg(not(feature = "pack-work-markets"))]
impl WorkWorkbenchView {
    pub(super) fn ensure_arkhai_inputs(&mut self, _w: &mut Window, _cx: &mut Cx) {}

    pub(super) fn on_arkhai_posture_changed(&mut self, _s: &AppSession, _d: bool, _p: bool) {}

    pub(super) fn load_arkhai_snapshot(&mut self, _cx: &mut Cx) {}

    pub(super) fn arkhai_approval_block(
        &self,
        _d: &WorkProposalDrawer,
        _s: &AppSession,
    ) -> Option<String> {
        Some("Work Markets pack not installed.".into())
    }

    pub(super) fn open_arkhai_deal_drawer(&mut self, _id: &str, _op: &str, _cx: &mut Cx) {}

    pub(super) fn execute_arkhai_approved_drawer(
        &mut self,
        _ds: &WorkProposalDrawer,
        _cx: &mut Cx,
    ) {
    }

    pub(super) fn reconcile_arkhai_deals(&mut self, _cx: &mut Cx) {}

    pub(super) fn render_arkhai_panel(&self, _s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        UiSurface::col().child(
            EmptyState::new(
                "arkhai-pack-disabled",
                "Work Markets pack not installed",
                "Enable the optional `pack-work-markets` feature to use Arkhai SCM.",
            )
            .render(cx),
        )
    }
}

#[cfg(feature = "pack-work-markets")]
default_struct! {
    pub(crate) struct ArkhaiUiState {
        inputs: Vec<Entity<InputState>>,
        input_subs: Vec<Subscription>,
        vals: [String; 5],
        net_slot: WorkAsyncSlot,
        net_read_only: bool,
        wallet_address: Option<String>,
        wallet_status: Option<ArkhaiWalletStatus>,
        wallet_error: Option<String>,
        pending_fulfillment_uid: Option<String>,
        pending_api_tokens: BTreeMap<String, ZeroizingString>,
        contact_reveal: Option<ZeroizingString>,
        mechanism: Mech = Mech::AlkahestV1,
        stop_rule: ScmStopRule = ScmStopRule::StartedPeriod,
        shape: Shape,
        recurring: bool,
        api_credit_quantity: u64 = 100,
        offering: Off = Off::Vm,
        sell_mechanisms: Vec<Mech> = vec![Mech::AlkahestV1],
        sub_tab: ArkhaiTab = ArkhaiTab::Market,
        pub(super) snapshot: LiveLoadState<ArkhaiSnapshot> = LiveLoadState::NotLoaded,
        orderbook: LiveLoadState<LiveOrderbookSnapshot> = LiveLoadState::NotLoaded,
        domain_filter: Option<Dom>,
        route: Option<ComputeRouteRecommendation>,
        router_vram_gb: u32 = 80,
        router_hours: u32 = 4,
        router_private_weights: bool,
        router_dedicated_vm: bool,
        extraction: Option<QuoteExtractionResult>,
        sell_gpu: ArkhaiGpu = ArkhaiGpu::H200,
        sell_hours: u32 = 4,
        sell_bounty_cents: u64 = 4_000,
        pub(super) confirming_clear_deals: bool,
    }
}

#[cfg(feature = "pack-work-markets")]
impl ArkhaiUiState {
    fn val(&self, k: In) -> &str {
        self.vals[k as usize].trim()
    }

    fn clear_inputs(&mut self) {
        self.input_subs.clear();
        self.inputs.clear();
        for k in [In::Reg, In::Sell, In::Hw] {
            self.vals[k as usize].clear();
        }
        for k in [In::Detail, In::Quote] {
            drop(ZeroizingString::new(std::mem::take(
                &mut self.vals[k as usize],
            )));
        }
    }

    pub(super) fn cancel_read_only(&mut self) {
        if self.net_read_only {
            self.net_slot.cancel();
            self.net_read_only = false;
        }
    }

    pub(super) fn cancel_and_clear_ephemeral(&mut self, locked: bool) {
        self.net_slot.cancel();
        self.net_read_only = false;
        self.pending_api_tokens.clear();
        self.contact_reveal = None;
        self.pending_fulfillment_uid = None;
        self.wallet_status = None;
        self.route = None;
        self.extraction = None;
        self.orderbook = LiveLoadState::NotLoaded;
        clear_live_orderbook_cache();
        self.confirming_clear_deals = false;
        self.clear_inputs();
        if locked {
            self.wallet_error = None;
            self.wallet_address = None;
            self.snapshot = LiveLoadState::NotLoaded;
        }
    }
}

#[cfg(feature = "pack-work-markets")]
impl WorkWorkbenchView {
    fn exec_arkhai_cmd(&mut self, cmd: ArkhaiCmd, _w: &mut Window, cx: &mut Cx) {
        use ArkhaiCmd::*;
        if self.break_ui_mode(cx) != BreakUiMode::Normal
            && !matches!(
                cmd,
                SetTab(_)
                    | SetDomain(_)
                    | SetMech(_)
                    | SetShape(_)
                    | SetHours(_)
                    | ToggleRecurring
                    | SetStop(_)
                    | SetCredits(_)
                    | SetVram(_)
                    | TogglePrivateWeights
                    | ToggleDedicatedVm
                    | SetSellGpu(_)
                    | SetSellHours(_)
                    | SetSellBounty(_)
                    | SetSellApi(_)
                    | SetOffering(_)
                    | ToggleSellMech(_)
            )
        {
            return;
        }
        match cmd {
            SetTab(t) => self.set_tab(t, cx),
            SetLive(live) => {
                self.edit_j(cx, |j| j.update_config(None, Some(live), None, None));
            }
            SetNet(net) => {
                self.edit_j(cx, |j| j.update_config(Some(net), None, None, None));
            }
            Refresh => self.load_arkhai_snapshot(cx),
            ReconcileTab => self.batch_reconcile_active_tab(cx),
            ManageId(rot) => {
                let prior = self
                    .arkhai
                    .snapshot
                    .loaded()
                    .and_then(|s| s.buyer_identity.as_ref())
                    .map(|id| id.principal.clone());
                if rot != prior.is_some() {
                    return self.fail("Refresh Arkhai before changing the buyer ID.", cx);
                }
                crate::spheres::shared_integration::choose_new_wallet_backup(
                    &self.service,
                    &self.window_id,
                    if rot { "Rotate Arkhai ID" } else { "Arkhai ID" },
                    _w,
                    cx,
                    move |view, backup, cx| {
                        let prior = prior.clone();
                        view.run_arkhai_setup(cx, move |svc, generation| {
                            svc.create_arkhai_identity(generation, prior.as_deref(), backup)
                        });
                    },
                )
            }
            Balances => self.check_balances(cx),
            CreateWallet => crate::spheres::shared_integration::choose_new_wallet_backup(
                &self.service,
                &self.window_id,
                "Arkhai wallet",
                _w,
                cx,
                |view, backup, cx| {
                    view.run_arkhai_setup(cx, move |svc, generation| {
                        svc.save_cloud_wallet_backup(
                            generation,
                            &backup.destination,
                            &backup.passphrase,
                            Some(WalletKind::Arkhai),
                        )
                    });
                },
            ),
            SetDomain(d) => {
                self.arkhai.domain_filter = d;
                cx.notify();
            }
            AddReg => self.add_registry(cx),
            FetchListings => self.fetch_listings(cx),
            RemoveReg(url) => {
                self.edit_j(cx, |j| j.remove_registry(&url));
                self.arkhai.orderbook = LiveLoadState::NotLoaded;
            }
            SetMech(m) => {
                self.arkhai.mechanism = m;
                cx.notify();
            }
            SetShape(s) => {
                self.arkhai.shape = s;
                cx.notify();
            }
            SetHours(h) => {
                self.arkhai.router_hours = h;
                self.arkhai.route = None;
                cx.notify();
            }
            ToggleRecurring => {
                self.arkhai.recurring = !self.arkhai.recurring;
                cx.notify();
            }
            SetStop(s) => {
                self.arkhai.stop_rule = s;
                cx.notify();
            }
            SetCredits(q) => {
                self.arkhai.api_credit_quantity = q;
                cx.notify();
            }
            Negotiate(e) => self.negotiate(&e, cx),
            Stage(p) => self.stage_deal(p, cx),
            SetVram(v) => {
                self.arkhai.router_vram_gb = v;
                self.run_router(cx);
            }
            TogglePrivateWeights => {
                self.arkhai.router_private_weights = !self.arkhai.router_private_weights;
                self.run_router(cx);
            }
            ToggleDedicatedVm => {
                self.arkhai.router_dedicated_vm = !self.arkhai.router_dedicated_vm;
                self.run_router(cx);
            }
            Route => self.run_router(cx),
            Extract => self.extract_quotes(cx),
            DealDrawer(id, op) => self.open_arkhai_deal_drawer(&id, op, cx),
            DismissDeal(id) => {
                self.edit_j(cx, |j| j.dismiss_deal(&id));
            }
            VerifyHw(id) => self.verify_hw(&id, cx),
            SettleSim(id) => {
                self.edit_j(cx, |j| j.settle_or_reclaim(&id, "settle", Utc::now()));
            }
            InspectPlan(d) => self.inspect_plan(&d, cx),
            ArmClear(on) => {
                self.arkhai.confirming_clear_deals = on;
                cx.notify();
            }
            ConfirmClear => self.confirm_clear(cx),
            SaveDoorKey(ag) => self.save_door_key(ag, cx),
            AgAct(ag, op) => self.ag_act(ag, op, cx),
            SetSellGpu(g) => {
                self.arkhai.sell_gpu = g;
                cx.notify();
            }
            SetSellHours(h) => {
                self.arkhai.sell_hours = h;
                cx.notify();
            }
            SetSellBounty(b) => {
                self.arkhai.sell_bounty_cents = b;
                cx.notify();
            }
            StageSell => self.stage_sell_deal(cx),
            SetSellApi(api) => {
                self.arkhai.offering = pick(api, Off::ApiCredits, Off::Vm);
                cx.notify();
            }
            SetOffering(o) => {
                self.arkhai.offering = o;
                cx.notify();
            }
            ToggleSellMech(m) => {
                let vs = &mut self.arkhai.sell_mechanisms;
                if vs.contains(&m) {
                    vs.retain(|k| *k != m);
                } else {
                    vs.push(m);
                }
                cx.notify();
            }
            SellerAct(op) => self.seller_act(op, cx),
            ManageListing(l, op) => self.manage_listing(l, op, cx),
            ApproveProp(p) => {
                self.open_proposal_for_row(&WorkItemRow::from_arkhai_proposal(&p), cx)
            }
            RejectProp(id) => {
                self.edit_j(cx, |j| j.resolve_proposal(&id, false, Utc::now()));
            }
        }
    }

    pub(super) fn ensure_arkhai_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.arkhai.inputs.is_empty() || self.session.read(cx).locked {
            return;
        }
        for (ix, &ph) in IN_PH.iter().enumerate() {
            let inp = cx.new(|cx| InputCap::capped_input(w, cx, ph, 4096));
            let sub = cx.subscribe_in(&inp, w, move |v, st, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    v.arkhai.vals[ix] = st.read(cx).value().to_string();
                    cx.notify();
                }
            });
            self.arkhai.input_subs.push(sub);
            self.arkhai.inputs.push(inp);
        }
    }

    fn arkhai_tor(&self, s: &AppSession) -> Option<String> {
        (s.security_profile == SecurityProfile::AnonCloud)
            .then(|| self.service.discover_managed_tor_endpoint(s.tor_available))
            .flatten()
    }

    fn arkhai_pos(&self, s: &AppSession) -> ArkhaiNetworkPosture {
        let p = self.arkhai_tor(s);
        evaluate_arkhai_network_posture_with_tor(
            s.security_profile,
            s.offline_session_enforced,
            p.as_deref(),
        )
    }

    pub(super) fn on_arkhai_posture_changed(&mut self, s: &AppSession, down: bool, p_chg: bool) {
        let reset = s.locked || s.service_generation != self.last_posture.service_generation;
        if down || p_chg || reset || s.policy_epoch != self.last_posture.policy_epoch {
            self.arkhai.cancel_and_clear_ephemeral(reset);
            if self.active_tab == WorkTabId::Arkhai {
                self.notices.clear();
            }
        }
        if self.arkhai.snapshot.loaded().is_some() {
            let pos = self.arkhai_pos(s);
            let snap = self.data_dir().and_then(|d| {
                ArkhaiJournal::open(&d)
                    .and_then(|j| j.snapshot_readonly(pos, Utc::now()))
                    .ok()
            });
            self.arkhai.snapshot = snap.map_or(LiveLoadState::NotLoaded, LiveLoadState::Loaded);
        }
    }

    fn spawn_net<T: Send + 'static, F: Future<Output = Result<T, ArkhaiError>> + Send + 'static>(
        &mut self,
        msg: &'static str,
        (cancellable, read_only): (bool, bool),
        start: impl FnOnce(Net) -> F,
        on_res: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.arkhai.net_slot.busy {
            return self.fail("Wait for the current Arkhai request.", cx);
        }
        let Some(snap) = self.unlocked_snapshot("Unlock Cloak to connect.", cx) else {
            return;
        };
        let exp = WorkPosture::from_snapshot(&snap);
        let s = self.session.read(cx);
        let proxy = self.arkhai_tor(s);
        let profile = exp.profile;
        let pos = evaluate_arkhai_network_posture_with_tor(profile, exp.offline, proxy.as_deref());
        let gid = self.arkhai.net_slot.cancel();
        let tor_bad =
            profile == SecurityProfile::AnonCloud && (!exp.tor_available || proxy.is_none());
        let bad = !pos.allowed
            || tor_bad
            || WorkPosture::from_session(s) != exp
            || self.service.is_fixture_mode()
            || self.work_guard(gid, pos.via_tor, cx).is_none()
            || self.active_tab != WorkTabId::Arkhai;
        if bad {
            let def = "Check your connection settings and refresh Arkhai.";
            return self.fail(pos.block_reason.unwrap_or_else(|| def.into()), cx);
        }
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile unavailable.", cx);
        };
        let net = Net {
            dir,
            profile,
            proxy: proxy.clone(),
        };
        let join = self.service.runtime_bridge().handle().spawn(start(net));
        let slot = &mut self.arkhai.net_slot;
        slot.busy = true;
        self.arkhai.net_read_only = read_only;
        if cancellable {
            let ab = join.abort_handle();
            self.arkhai.net_slot.abort.arm(move || ab.abort());
        }
        self.arkhai.net_slot.task = Some(cx.spawn(async move |weak, cx| {
            let res = join.await;
            let _ = weak.update(cx, |v, cx| {
                if v.arkhai.net_slot.gen_id != gid {
                    return;
                }
                v.arkhai.net_read_only = false;
                v.arkhai.net_slot.finish();
                cx.notify();
                let live = v.session.read(cx);
                let ok = WorkPosture::from_session(live) == exp
                    && v.arkhai_tor(live) == proxy
                    && v.service
                        .snapshot()
                        .is_ok_and(|s| WorkPosture::from_snapshot(&s) == exp)
                    && v.active_tab == WorkTabId::Arkhai
                    && v.work_guard(gid, pos.via_tor, cx).is_some();
                if !ok {
                    return;
                }
                match res {
                    Ok(Ok(val)) => on_res(v, val, cx),
                    Ok(Err(e)) => {
                        v.load_arkhai_snapshot(cx);
                        v.fail(net_err(e), cx);
                    }
                    Err(_) => v.fail("Request interrupted. Check status before retrying.", cx),
                }
            });
        }));
        self.succeed(msg, cx);
    }

    fn edit_j<T>(
        &mut self,
        cx: &mut Cx,
        f: impl FnOnce(&ArkhaiJournal) -> Result<T, ArkhaiError>,
    ) -> Option<T> {
        let j = self.proposal_journal(cx)?;
        match f(&j) {
            Ok(v) => {
                self.load_arkhai_snapshot(cx);
                Some(v)
            }
            Err(e) => {
                self.fail(e.to_string(), cx);
                None
            }
        }
    }

    fn set_tab(&mut self, tab: ArkhaiTab, cx: &mut Cx) {
        if self.arkhai.sub_tab != tab {
            self.arkhai.contact_reveal = None;
        }
        self.arkhai.sub_tab = tab;
        self.arkhai.confirming_clear_deals = false;
        cx.notify();
    }

    pub(super) fn load_arkhai_snapshot(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx);
        if s.locked {
            return;
        }
        let pos = self.arkhai_pos(s);
        let build = move |dir: &Path, _: &Path| {
            let addr = read_wallet_addr(dir);
            let snap = ArkhaiJournal::open(dir)
                .and_then(|j| j.snapshot_readonly(pos, Utc::now()))
                .map_err(|e| e.to_string())?;
            let n = Format::plural(snap.deals.len(), "deal", "deals");
            let p = snap.pending_proposal_count;
            Ok((
                (snap, addr),
                format!("Loaded Arkhai SCM snapshot ({n}, {p} pending approval)."),
            ))
        };
        let apply =
            |t: &mut Self, st: LiveLoadState<(ArkhaiSnapshot, Result<Option<String>, String>)>| {
                t.arkhai.snapshot = match st {
                    LiveLoadState::Loaded((snap, addr)) => {
                        t.arkhai.wallet_error = addr.as_ref().err().cloned();
                        let a = addr.unwrap_or_default();
                        let chg = t
                            .arkhai
                            .wallet_status
                            .as_ref()
                            .is_some_and(|w| w.network != snap.config.network);
                        if t.arkhai.wallet_address != a || chg {
                            t.arkhai.wallet_status = None;
                        }
                        t.arkhai.wallet_address = a;
                        LiveLoadState::Loaded(snap)
                    }
                    LiveLoadState::Error { reason } => LiveLoadState::Error { reason },
                    LiveLoadState::NotLoaded => LiveLoadState::NotLoaded,
                };
            };
        self.run_local_load(
            WorkTabId::Arkhai,
            "Arkhai snapshot failed",
            build,
            apply,
            cx,
        );
    }

    fn add_registry(&mut self, cx: &mut Cx) {
        let raw = self.arkhai.val(In::Reg);
        let Some(u) = pub_url(pick(raw.is_empty(), DEFAULT_ARKHAI_REGISTRY_URL, raw)) else {
            return self.fail("Enter a public HTTPS registry URL.", cx);
        };
        let dup = self
            .arkhai
            .snapshot
            .loaded()
            .is_some_and(|s| s.config.effective_registries().iter().any(|r| r.url == u));
        if dup {
            return self.fail("Registry already saved. Enter another HTTPS URL.", cx);
        }
        self.edit_j(cx, |j| j.upsert_registry(ScmRegistryEntry::new(&u)));
        self.arkhai.orderbook = LiveLoadState::NotLoaded;
    }

    fn fetch_listings(&mut self, cx: &mut Cx) {
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let mut regs = snap.config.effective_registries();
        if regs.is_empty() {
            regs.push(ScmRegistryEntry::new(DEFAULT_ARKHAI_REGISTRY_URL));
        }
        let q = ScmDiscoveryQuery {
            domain: self.arkhai.domain_filter,
            default_hours: self.arkhai.router_hours,
            force_refresh: true,
            ..Default::default()
        };
        self.arkhai.orderbook = LiveLoadState::NotLoaded;
        let go = move |n: Net| async move {
            let sg = load_signer(&n.dir)?;
            let ctx = ScmDiscoveryContext {
                security_profile: n.profile,
                offline: false,
                now: Utc::now(),
                allow_loopback_http: false,
                read_api_key: None,
            };
            discover_registries_with_tor(&regs, sg.as_ref(), &q, ctx, n.proxy.as_deref()).await
        };
        let done = |v: &mut Self, b, cx: &mut Cx| {
            v.arkhai.orderbook = LiveLoadState::Loaded(b);
            v.succeed("Listings updated.", cx);
        };
        self.spawn_net("Fetching listings…", (true, true), go, done, cx);
    }

    fn run_arkhai_setup(
        &mut self,
        cx: &mut Cx,
        run: impl FnOnce(cloak_desktop_service::DesktopService, u64) -> Result<String, String>
        + Send
        + 'static,
    ) {
        let Ok(session) = self.service.snapshot() else {
            return;
        };
        let generation = session.service_generation;
        let svc = self.service.clone();
        crate::spheres::shared_integration::spawn_bg_ui(
            cx,
            move || run(svc, generation),
            move |view, result, cx| {
                if !view
                    .service
                    .snapshot()
                    .is_ok_and(|s| !s.locked && s.service_generation == generation)
                {
                    return;
                }
                match result {
                    Ok(message) => {
                        view.load_arkhai_snapshot(cx);
                        view.succeed(message, cx);
                    }
                    Err(message) => view.fail(message, cx),
                }
            },
        );
    }

    fn check_balances(&mut self, cx: &mut Cx) {
        let Some(addr) = self.arkhai.wallet_address.clone() else {
            return;
        };
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let net = snap.config.network;
        let rpc = snap.config.custom_rpc_url.clone();
        self.arkhai.wallet_status = None;
        let go = move |n: Net| async move {
            fetch_wallet_status_with_tor(net, rpc.as_deref(), &addr, n.tr()).await
        };
        let done = |v: &mut Self, st: ArkhaiWalletStatus, cx: &mut Cx| {
            let ok = v.arkhai.wallet_address.as_ref() == Some(&st.wallet_address)
                && v.arkhai
                    .snapshot
                    .loaded()
                    .is_some_and(|s| s.config.network == st.network);
            if ok {
                v.arkhai.wallet_status = Some(st);
                v.succeed("Arkhai balances updated.", cx);
            }
        };
        self.spawn_net("Checking balances…", (true, true), go, done, cx);
    }

    fn run_router(&mut self, cx: &mut Cx) {
        let Some(dir) = self.unlocked_data_dir("Unlock to compare compute options.", cx) else {
            return;
        };
        let s = self.session.read(cx);
        let ctx = ArkhaiMcpContext {
            security_profile: Some(s.security_profile),
            offline_session_enforced: Some(s.offline_session_enforced),
            has_tor_socket: s.tor_available,
            ..Default::default()
        };
        let a = &self.arkhai;
        let args = json!({
            "requiredVramGb": a.router_vram_gb, "hours": a.router_hours,
            "preferPrivateWeights": a.router_private_weights,
            "needsDedicatedVm": a.router_dedicated_vm,
        });
        let p = self.arkhai_tor(s);
        let r = dispatch_arkhai_mcp_tool_with_tor(
            &dir,
            "cloak_arkhai_route_intent",
            &args,
            &ctx,
            p.as_deref(),
        );
        self.arkhai.route = r.ok().and_then(|v| serde_json::from_value(v).ok());
        match &self.arkhai.route {
            Some(rec) => self.succeed(rec.headline.clone(), cx),
            None => self.fail("Could not compare compute options.", cx),
        }
    }

    fn extract_quotes(&mut self, cx: &mut Cx) {
        self.arkhai.extraction = None;
        let raw = self.arkhai.val(In::Quote);
        let sample = "seller-alpha: 1x H200 $3.10/hr 4h dedicated fees $0.50\nseller-beta: 1x H100 $2.35/hr 4h fixed-term";
        let inp = pick(raw.is_empty(), sample, raw);
        let hrs = self.arkhai.router_hours;
        match extract_and_scrub_quotes(inp, ArkhaiGpu::H200, 1, hrs, Utc::now(), &[], &[]) {
            Ok(r) if !r.injection_flagged && !r.disclosure_blocked => {
                self.arkhai.extraction = Some(r);
                self.succeed("Quotes compared on this device.", cx);
            }
            _ => {
                let m = "Check the quote format and remove sensitive or suspicious content.";
                self.fail(m, cx);
            }
        }
    }

    fn stage_deal(&mut self, p: StageP, cx: &mut Cx) {
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let net = snap.config.network;
        let live = snap.config.live_mode;
        if live && !net.live_escrow_supported() {
            return self.fail("Choose Ethereum or Base Sepolia for live escrow.", cx);
        }
        let req = CreateDealRequest {
            reference: p.reference,
            gpu: p.gpu,
            gpu_count: p.gpu_count.max(1),
            hours: p.hours.max(1),
            hourly_vm_cents: p.hourly_vm_cents.max(1),
            fees_cents: p.fees_cents,
            arbiter_kind: ArbiterKind::HardwareTruthProbe,
            reclaim_deadline_utc: None,
            contract_address: live
                .then(|| net.escrow_contract().map(str::to_owned))
                .flatten(),
            chain_id: Some(net.chain_id()),
            live_broadcast: live,
            proposal_source: Some("Cloak Desktop Work".into()),
        };
        if self
            .edit_j(cx, |j| j.create_deal(req, Utc::now()))
            .is_some()
        {
            self.set_tab(ArkhaiTab::Deals, cx);
            let m = pick(live, net.label(), "simulation");
            self.succeed(
                format!("Deal staged for {m}. Review & Lock to continue."),
                cx,
            );
        }
    }

    fn stage_sell_deal(&mut self, cx: &mut Cx) {
        let gpu = self.arkhai.sell_gpu;
        let hours = self.arkhai.sell_hours.max(1);
        let p = StageP {
            reference: format!("scm-{}-{}h", gpu.as_str().to_ascii_lowercase(), hours),
            gpu,
            gpu_count: 1,
            hours,
            hourly_vm_cents: gpu.reference_hourly_cents_per_gpu(),
            fees_cents: 0,
        };
        self.stage_deal(p, cx);
    }

    pub(super) fn arkhai_approval_block(
        &self,
        d: &WorkProposalDrawer,
        s: &AppSession,
    ) -> Option<String> {
        let local = d.operation_id == "arkhai.approve_agent_proposal.v3"
            || d.clear_sign_lines
                .iter()
                .any(|(k, v)| k == "Mode" && v == "Local Simulation");
        if local {
            return None;
        }
        if self.arkhai.net_slot.busy {
            return Some("Wait for the current request.".into());
        }
        let pos = self.arkhai_pos(s);
        (!pos.allowed).then(|| pos.block_reason.unwrap_or(pos.summary))
    }

    fn review(&self, deal: &AlkahestDeal, op: &str, s: &AppSession) -> Result<WorkItemRow, String> {
        let mut row = WorkItemRow::from_arkhai_deal(deal);
        if row.proposal_operation_id.as_deref() != Some(op) || deal.is_ended() {
            return Err("Deal changed. Reconcile and review again.".into());
        }
        if !deal.live_broadcast {
            return Ok(row);
        }
        let cfg = &self
            .arkhai
            .snapshot
            .loaded()
            .ok_or("Refresh Arkhai first.")?
            .config;
        let dir = self.data_dir();
        let inp = DealReviewInput {
            deal,
            op,
            live_mode: cfg.live_mode,
            cfg_network: cfg.network,
            wallet_address: self.arkhai.wallet_address.as_deref(),
            pending_fulfillment_uid: self.arkhai.pending_fulfillment_uid.as_deref(),
            data_dir: dir.as_deref(),
            security_profile: s.security_profile,
            offline_session_enforced: s.offline_session_enforced,
            now: Utc::now(),
        };
        row.detail_notes =
            build_live_deal_review_notes(&inp, std::mem::take(&mut row.detail_notes))?;
        Ok(row)
    }

    pub(super) fn open_arkhai_deal_drawer(&mut self, id: &str, op: &str, cx: &mut Cx) {
        let Some(j) = self.proposal_journal(cx) else {
            return;
        };
        let Ok(deal) = j.get_deal(id) else {
            return self.fail("Refresh to find this deal.", cx);
        };
        self.arkhai.pending_fulfillment_uid = (op == "arkhai.erc7730_arbitrate.v3")
            .then(|| {
                uid(self.arkhai.val(In::Detail))
                    .or_else(|| deal.fulfillment_uid.as_deref().and_then(uid))
                    .map(str::to_owned)
            })
            .flatten();
        let row = match self.review(&deal, op, self.session.read(cx)) {
            Ok(r) => r,
            Err(e) => return self.fail(e, cx),
        };
        self.open_review_drawer(&row, cx);
        if deal.live_broadcast
            && let Some(d) = &mut self.proposal_drawer
        {
            d.title = "Review live escrow · ERC-7730".into();
            d.summary =
                "Confirming opens system authentication before sending a live transaction.".into();
            d.required_ack_text =
                "I understand system approval will sign and send this transaction.".into();
        }
    }

    pub(super) fn execute_arkhai_approved_drawer(&mut self, ds: &WorkProposalDrawer, cx: &mut Cx) {
        let Some(j) = self.proposal_journal(cx) else {
            return;
        };
        let id = &ds.row_id;
        let now = Utc::now();
        if ds.operation_id == "arkhai.approve_agent_proposal.v3" {
            let sub = "Review the staged deal in Deals. No funds locked.".into();
            return match j.resolve_proposal(id, true, now) {
                Ok(_) => self.finish_drawer_ok("Proposal approved.".into(), sub, true, cx),
                Err(e) => self.fail(e.to_string(), cx),
            };
        }
        let Ok(deal) = j.get_deal(id) else {
            return self.fail("Deal unavailable.", cx);
        };
        let rev_ok = self
            .review(&deal, &ds.operation_id, self.session.read(cx))
            .is_ok_and(|r| {
                ds.clear_sign_lines.ends_with(&r.detail_notes) && ds.chain_id == r.chain_id
            });
        if !rev_ok {
            return self.fail("Deal or wallet changed. Open a new review.", cx);
        }
        if !deal.live_broadcast {
            let res = if ds.operation_id == "arkhai.erc7730_lock.v3" {
                let a = if deal.step_a_approved_at_utc.is_none() {
                    j.approve_step_a(id, &deal.terms.approval_digest_a, now)
                } else {
                    Ok(deal)
                };
                a.and_then(|d| j.approve_step_b(id, &d.terms.approval_digest_b, true, false, now))
            } else {
                j.settle_or_reclaim(id, "reclaim", now)
            };
            return match res {
                Ok(d) => {
                    let m = format!("Simulation · {}", arkhai_stage_label(d.stage));
                    self.finish_drawer_ok(m.clone(), m, true, cx);
                }
                Err(e) => self.fail(e.to_string(), cx),
            };
        }
        if self.service.is_fixture_mode() {
            return self.fail("Live escrow is unavailable in preview.", cx);
        }
        let act = match ds.operation_id.as_str() {
            "arkhai.erc7730_lock.v3" => "Lock",
            "arkhai.erc7730_reclaim.v3" => "Reclaim",
            _ => "Approve & Release",
        };
        let amt = format_usd_cents(deal.terms.total_cents);
        let net_l = deal.network.label();
        let prompt = format!("{act} {amt} USDC on {net_l}. This sends a live transaction.");
        let ds = ds.clone();
        let auth = self
            .service
            .request_owner_presence_async(prompt, ds.posture.service_generation);
        let slot = &mut self.arkhai.net_slot;
        let gid = slot.cancel();
        slot.busy = true;
        self.arkhai.net_read_only = false;
        self.arkhai.net_slot.task = Some(cx.spawn(async move |weak, cx| {
            let ok = auth
                .recv()
                .await
                .is_ok_and(|r| r.is_ok_and(|p| p.is_verified()));
            let _ = weak.update(cx, |v, cx| {
                if v.arkhai.net_slot.gen_id != gid {
                    return;
                }
                v.arkhai.net_read_only = false;
                v.arkhai.net_slot.finish();
                cx.notify();
                if !ok {
                    return v.fail("Owner confirmation cancelled. Nothing sent.", cx);
                }
                let d_ok = v.proposal_drawer.as_ref().is_some_and(|d| {
                    d.ack_checked
                        && d.stale_reason.is_none()
                        && d.effect_digest_sha256 == ds.effect_digest_sha256
                        && d.bound_revision == v.fetch_token.revision
                });
                let p_ok = v.is_visible
                    && v.active_tab == WorkTabId::Arkhai
                    && v.service
                        .snapshot()
                        .is_ok_and(|s| WorkPosture::from_snapshot(&s) == ds.posture);
                if d_ok && p_ok {
                    let same = v
                        .review(&deal, &ds.operation_id, v.session.read(cx))
                        .is_ok_and(|r| ds.clear_sign_lines.ends_with(&r.detail_notes));
                    if !same {
                        return v.fail("Review changed. Nothing sent.", cx);
                    }
                    v.broadcast(deal, ds, ok, cx);
                }
            });
        }));
        cx.notify();
    }

    fn broadcast(
        &mut self,
        deal: AlkahestDeal,
        ds: WorkProposalDrawer,
        verified: bool,
        cx: &mut Cx,
    ) {
        let Some(addr) = self.arkhai.wallet_address.clone() else {
            return;
        };
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let rpc = snap.config.custom_rpc_url.clone();
        let ful = self.arkhai.pending_fulfillment_uid.take();
        self.proposal_drawer = None;
        self.arkhai.wallet_status = None;
        let go = move |n: Net| n.broadcast_deal(deal, ds.operation_id, addr, rpc, ful, verified);
        let done = |v: &mut Self, m, cx: &mut Cx| {
            v.load_arkhai_snapshot(cx);
            v.succeed(m, cx);
        };
        self.spawn_net("Sending transaction…", (false, false), go, done, cx);
    }

    pub(super) fn reconcile_arkhai_deals(&mut self, cx: &mut Cx) {
        if self.arkhai.net_slot.busy {
            return self.fail("Wait for the current request.", cx);
        }
        let Some(j) = self.proposal_journal(cx) else {
            return;
        };
        let Ok((chg, pend)) = j
            .reconcile(Utc::now())
            .and_then(|n| Ok((n, j.list_in_flight_live_deals()?)))
        else {
            return self.fail("Could not reconcile local deals.", cx);
        };
        self.load_arkhai_snapshot(cx);
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let rc = snap.reclaimable_deal_count;
        let pp = snap.pending_proposal_count;
        let sum = format!("{rc} reclaimable · {chg} deadline changes · {pp} pending proposals");
        if pend.is_empty() {
            return self.succeed(sum, cx);
        }
        if !self.arkhai_pos(self.session.read(cx)).allowed {
            let n = pend.len();
            return self.succeed(
                format!("{sum} · {n} transactions waiting for a connection."),
                cx,
            );
        }
        let cfg = snap.config.clone();
        let go = move |n: Net| async move {
            let mut out = Vec::new();
            for d in pend {
                let rpc = cfg
                    .custom_rpc_url
                    .as_deref()
                    .filter(|_| cfg.network == d.network);
                if let Some(tx) = d.latest_tx() {
                    let r = reconcile_onchain_tx_with_tor(d.network, rpc, tx, n.tr())
                        .await
                        .and_then(|rec| {
                            j.apply_onchain_reconcile(&d.deal_id, &rec)?;
                            Ok(rec)
                        });
                    out.push(r);
                }
            }
            Ok(out)
        };
        self.spawn_net(
            "Checking transaction receipts…",
            (true, true),
            go,
            move |v, res, cx| {
                let (mut ok, mut p, mut rev, mut err) = (0, 0, 0, 0);
                for r in res {
                    match r.as_ref().map(|x| x.status.as_str()) {
                        Ok("confirmed") => ok += 1,
                        Ok("reverted") => rev += 1,
                        Ok(_) => p += 1,
                        Err(_) => err += 1,
                    }
                }
                v.load_arkhai_snapshot(cx);
                let m =
                    format!("{sum} · {ok} confirmed · {p} pending · {rev} reverted · {err} errors");
                v.succeed(m, cx);
            },
            cx,
        );
    }

    fn verify_hw(&mut self, id: &str, cx: &mut Cx) {
        let raw = self.arkhai.val(In::Hw);
        if raw.is_empty() {
            let m = "Paste one nvidia-smi CSV row per GPU above. Separate rows with semicolons.";
            return self.fail(m, cx);
        }
        let pr = HardwareProbeInput {
            raw_text: Some(raw.replace(';', "\n")),
            ..Default::default()
        };
        if let Some(d) = self.edit_j(cx, |j| j.record_hardware_probe(id, &pr, Utc::now())) {
            let ok = d.hardware_report.is_some_and(|r| r.passed);
            let m = pick(
                ok,
                "Hardware matches.",
                "Hardware mismatch. Review the dispute.",
            );
            self.succeed(m, cx);
        }
    }

    fn inspect_plan(&mut self, d: &AlkahestDeal, cx: &mut Cx) {
        let pos = self.arkhai_pos(self.session.read(cx));
        let nd = build_ephemeral_node_spec(d, "Qwen/Qwen3-32B-FP8", "vllm", &pos);
        let note = build_shielded_funding_plan(d)
            .map(|p| format!("{} · {}", p.privacy_rail, p.ephemeral_buyer_note))
            .unwrap_or_else(|e| e.to_string());
        let m = format!("{}: {} ({}) · {note}", d.deal_id, nd.engine, nd.transport);
        self.succeed(m, cx);
    }

    fn confirm_clear(&mut self, cx: &mut Cx) {
        if !self.arkhai.confirming_clear_deals {
            return;
        }
        self.arkhai.confirming_clear_deals = false;
        let pos = self.arkhai_pos(self.session.read(cx));
        let ok = self.edit_j(cx, |j| {
            if in_use(&j.snapshot_readonly(pos, Utc::now())?) {
                return Err(ArkhaiError::coded("in_use", IN_USE_MSG));
            }
            j.clear_journal()
        });
        if ok.is_some() {
            clear_live_orderbook_cache();
            self.arkhai.orderbook = LiveLoadState::NotLoaded;
            self.succeed("Cleared local Arkhai deals and proposals.", cx);
        }
    }

    fn pins(&self, url: &str) -> Vec<ScmPrincipal> {
        self.arkhai
            .snapshot
            .loaded()
            .map(|s| registry_pins(s, url))
            .unwrap_or_default()
    }

    fn save_ag(&mut self, mut ag: ScmAgreementRecord, cx: &mut Cx) {
        ag.updated_at_utc = Utc::now().to_rfc3339();
        if self.edit_j(cx, |j| j.upsert_agreement(ag)).is_some() {
            self.set_tab(ArkhaiTab::Deals, cx);
            self.succeed("Storefront agreement updated.", cx);
        }
    }

    fn negotiate(&mut self, entry: &ScmCatalogEntry, cx: &mut Cx) {
        let a = &self.arkhai;
        let Some(snap) = a.snapshot.loaded() else {
            return;
        };
        let draft = NegotiateDraftInput {
            entry,
            snap,
            raw_detail: a.val(In::Detail),
            mechanism: a.mechanism,
            shape: a.shape,
            router_hours: a.router_hours,
            recurring: a.recurring,
            stop_rule: a.stop_rule,
            api_credit_quantity: a.api_credit_quantity,
        };
        let req = match build_negotiate_request(&draft) {
            Ok(r) => r,
            Err(e) => return self.fail(e, cx),
        };
        let go = move |n: Net| n.negotiate_new(req);
        self.spawn_net("Requesting terms…", (true, false), go, Self::save_ag, cx);
    }

    fn ag_act(&mut self, ag: ScmAgreementRecord, act: &'static str, cx: &mut Cx) {
        let Some(id) = ag.negotiation_id.clone() else {
            return;
        };
        let raw = self.arkhai.val(In::Detail);
        let contact = if act == "start" {
            let Some(m) = contact_map(raw) else {
                let m = "Enter a contact handle or up to eight short contact fields.";
                return self.fail(m, cx);
            };
            Some(m)
        } else {
            None
        };
        let esc = uid(raw)
            .or_else(|| ag.obligation_ref.as_deref().and_then(uid))
            .map(str::to_owned);
        let wallet = self.arkhai.wallet_address.clone();
        let miss = ag.mechanism == Mech::AlkahestV1
            && matches!(act, "settle" | "recover")
            && (esc.is_none() || (act == "settle" && wallet.is_none()));
        if miss {
            let m = "Check the dedicated wallet and paste this agreement’s escrow UID above.";
            return self.fail(m, cx);
        }
        self.arkhai.contact_reveal = None;
        if matches!(act, "start" | "end") {
            self.arkhai.clear_inputs();
        }
        let pins = self.pins(&ag.storefront_url);
        let req = AgreementActionRequest {
            ag,
            id,
            act,
            pins,
            contact,
            esc,
            wallet,
        };
        let go = move |n: Net| n.execute_agreement_action(req);
        let done = |v: &mut Self,
                    (ag, tok, rev): (
            ScmAgreementRecord,
            Option<ZeroizingString>,
            Option<ZeroizingString>,
        ),
                    cx: &mut Cx| {
            if let Some(t) = tok {
                v.arkhai
                    .pending_api_tokens
                    .insert(ag.agreement_id.clone(), t);
            }
            v.save_ag(ag, cx);
            v.arkhai.contact_reveal = rev;
        };
        self.spawn_net("Contacting storefront…", (true, false), go, done, cx);
    }

    fn save_door_key(&mut self, mut ag: ScmAgreementRecord, cx: &mut Cx) {
        let Some(dir) = self.unlocked_data_dir("Unlock to save a key.", cx) else {
            return;
        };
        let Some(tok) = self.arkhai.pending_api_tokens.get(&ag.agreement_id) else {
            return;
        };
        let prov = format!("arkhai_apicredits_{}", ag.agreement_id);
        let res = open_vault(&dir, false, |st| {
            st.set_provider_api_key(&prov, Some(tok.as_str().to_owned()))
                .map_err(|e| e.to_string())
        });
        if res.is_err() {
            return self.fail("Could not save the key. Unlock the vault and retry.", cx);
        }
        self.service.door_gateway_reload_credentials();
        self.arkhai.pending_api_tokens.remove(&ag.agreement_id);
        ag.door_provider_id = Some(prov);
        self.save_ag(ag, cx);
        if self.notices.error.is_none() {
            self.succeed("Key saved to Cloak Door.", cx);
        }
    }

    fn save_listing(&mut self, mut l: ScmSellerListingRecord, cx: &mut Cx) {
        l.updated_at_utc = Utc::now().to_rfc3339();
        if let Some(s) = self.edit_j(cx, |j| j.upsert_seller_listing(l)) {
            let st = cloak_ui_kit::Format::humanize_enum(&format!("{:?}", s.status));
            self.succeed(format!("{} · {st}", s.title), cx);
        }
    }

    fn seller_act(&mut self, act: &'static str, cx: &mut Cx) {
        let a = &self.arkhai;
        let Some(snap) = a.snapshot.loaded() else {
            return;
        };
        let built = build_seller_listing_input(
            snap,
            a.val(In::Sell),
            a.val(In::Detail),
            a.offering,
            a.sell_gpu,
            &a.sell_mechanisms,
            act,
        );
        let input = match built {
            Ok(v) => v,
            Err(e) => return self.fail(e, cx),
        };
        let Some((extra, pins)) = input.publish else {
            return self.save_listing(input.listing, cx);
        };
        let reg = act == "publish";
        let go = move |n: Net| n.publish(input.listing, reg, extra, pins);
        self.spawn_net(
            "Publishing listing…",
            (true, false),
            go,
            Self::save_listing,
            cx,
        );
    }

    fn manage_listing(&mut self, l: ScmSellerListingRecord, act: &'static str, cx: &mut Cx) {
        let Some(id) = l.remote_listing_id.clone() else {
            return;
        };
        let pins = self.pins(&l.target_url);
        let go = move |n: Net| n.manage_listing(l, id, act, pins);
        self.spawn_net(
            "Updating listing…",
            (true, false),
            go,
            Self::save_listing,
            cx,
        );
    }

    pub(super) fn render_arkhai_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let mode = self.break_ui_mode(cx);
        let preview = mode != BreakUiMode::Normal;
        let pv = super::arkhai_break_ui::arkhai_preview(mode);
        let pos = self.arkhai_pos(s);
        let subtitle = if preview {
            "BreakUI preview fixture · Live escrows and storefront calls paused.".into()
        } else {
            pos.block_reason.unwrap_or(pos.summary)
        };
        let Some(snap) = pv
            .as_ref()
            .map(|p| &p.snapshot)
            .or_else(|| self.arkhai.snapshot.loaded())
        else {
            let top = panel_header("Arkhai SCM", subtitle, cx);
            let sub = "Read saved terms, wallet address and proposals without connecting.";
            let err = ("arkhai", "Could not read Arkhai records");
            let t = ("Local deals and listings", sub);
            return snapshot_prompt(
                top,
                &self.arkhai.snapshot,
                err,
                t,
                (None, None),
                Self::load_arkhai_snapshot,
                cx,
            );
        };
        if !preview && self.arkhai.inputs.is_empty() {
            return panel_header("Arkhai SCM", subtitle, cx);
        }
        let a = &self.arkhai;
        let orderbook = if let Some(ref p) = pv {
            p.orderbook
                .as_ref()
                .map_or(OrderbookView::NotLoaded, OrderbookView::Loaded)
        } else {
            match &a.orderbook {
                LiveLoadState::NotLoaded => OrderbookView::NotLoaded,
                LiveLoadState::Error { reason } => OrderbookView::Error(reason.as_str()),
                LiveLoadState::Loaded(b) => OrderbookView::Loaded(b),
            }
        };
        let inp = ArkhaiViewInput {
            locked: s.locked || preview,
            net_busy: a.net_slot.busy || preview,
            posture_subtitle: subtitle,
            sub_tab: a.sub_tab,
            snap,
            orderbook,
            wallet_address: pv
                .as_ref()
                .map_or(a.wallet_address.as_deref(), |p| p.wallet_address.as_deref()),
            wallet_status: pv
                .as_ref()
                .map_or(a.wallet_status.as_ref(), |p| p.wallet_status.as_ref()),
            wallet_error: if preview {
                None
            } else {
                a.wallet_error.as_deref()
            },
            domain_filter: a.domain_filter,
            mechanism: a.mechanism,
            stop_rule: a.stop_rule,
            shape: a.shape,
            recurring: a.recurring,
            api_credit_quantity: a.api_credit_quantity,
            router_vram_gb: a.router_vram_gb,
            router_hours: a.router_hours,
            router_private_weights: a.router_private_weights,
            router_dedicated_vm: a.router_dedicated_vm,
            route: pv.as_ref().map_or(a.route.as_ref(), |p| p.route.as_ref()),
            extraction: pv
                .as_ref()
                .map_or(a.extraction.as_ref(), |p| p.extraction.as_ref()),
            contact_reveal: pv
                .as_ref()
                .map_or(a.contact_reveal.as_ref().map(|z| z.as_str()), |p| {
                    p.contact_reveal.as_deref()
                }),
            pending_api_token_ids: if preview {
                Default::default()
            } else {
                a.pending_api_tokens.keys().map(String::as_str).collect()
            },
            confirming_clear_deals: !preview && a.confirming_clear_deals,
            sell_gpu: a.sell_gpu,
            sell_hours: a.sell_hours,
            sell_bounty_cents: a.sell_bounty_cents,
            offering: a.offering,
            sell_mechanisms: &a.sell_mechanisms,
            sell_url_val: if preview { "" } else { a.val(In::Sell) },
        };
        let blocks = build_arkhai_blocks(&inp);
        let ins: Vec<Entity<InputState>> = a.inputs.clone();
        render_view_blocks_with_slots(
            blocks,
            Self::exec_arkhai_cmd,
            move |slot, cx| {
                let (lbl, id, idx) = match slot {
                    SLOT_REG => ("Registry URL", "arkhai-reg-in", In::Reg),
                    SLOT_QUOTE => ("Compute quotes", "arkhai-quote-in", In::Quote),
                    SLOT_HW => ("Hardware check", "arkhai-hw-in", In::Hw),
                    SLOT_DETAIL_MARKET => (
                        "Storefront URL or fiat payer account",
                        "arkhai-detail-in",
                        In::Detail,
                    ),
                    SLOT_DETAIL_DEALS => (
                        "Fulfillment UID, settlement escrow UID or contact details",
                        "arkhai-deal-detail-in",
                        In::Detail,
                    ),
                    SLOT_SELL_URL => ("Publish to", "arkhai-sell-url-in", In::Sell),
                    SLOT_DETAIL_SELL => (
                        "Optional capacity_source and settlement_options JSON",
                        "arkhai-sell-detail-in",
                        In::Detail,
                    ),
                    _ => return None,
                };
                let ent = ins.get(idx as usize)?;
                Some(Row::input(lbl, "", id, ent, preview, cx))
            },
            cx,
        )
    }
}
