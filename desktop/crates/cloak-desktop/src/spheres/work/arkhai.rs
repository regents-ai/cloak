//! Arkhai SCM v0.5.0 marketplace, dedicated wallet and owner-reviewed escrow.
use super::panels::{count_metric, panel_header, snapshot_prompt};
use super::pick;
use super::schema::{
    ArkhaiSubTab, LiveLoadState, WorkItemRow, WorkProposalDrawer, WorkTabId, arkhai_deal_operation,
    arkhai_evidence_label, arkhai_stage_label, is_arkhai_deal_in_flight,
    parse_canonical_arkhai_quote_line,
};
use super::shell::app_shell::{WorkAsyncSlot, WorkPosture, choice_set, vs};
use super::state::{Cx, WorkWorkbenchView};
use crate::spheres::shared_integration::{default_struct, with_vault_lock};
use crate::state::AppSession;
use chrono::{DateTime, Utc};
use cloak_core::arkhai::identity::{ensure_identity, load_signer, rotate_identity};
use cloak_core::arkhai::registry::clear_live_orderbook_cache;
use cloak_core::arkhai::{
    ScmAgreementStage as Stage, ScmDomainKind as Dom, ScmOfferingMode as Off,
    ScmSellerListingStatus as LSt, ScmSettlementMechanism as Mech, *,
};
use cloak_core::credentials::{EncryptedCredentialStore, WalletSigningKey as ZeroizingString};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::SecretStore;
use cloak_core::vault::WalletKind;
use cloak_ui_kit::{
    Btn, ConfirmSheet, Format, InputCap, MetricStrip, NoticeTone, PostureBanner, Row, SectionTabs,
    UiSurface,
};
use gpui_kit::component::{
    button::Button,
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

type Shape = Option<(u32, u32, u32)>;

#[derive(Clone, Copy)]
enum In {
    Reg,
    Quote,
    Hw,
    Detail,
    Sell,
}

const IN_PH: [&str; 5] = [
    "https://your-scm-registry.example (v0.5.0 HTTPS registry)",
    "Paste raw GPU / compute quotes to scrub & compare locally…",
    "Paste nvidia-smi CSV output (e.g. NVIDIA H200, 141 GiB, ECC Enabled)",
    "Fulfillment UID (0x…), payer account, or contact handle (JSON or key=value)",
    "Target HTTPS registry or storefront URL for publishing listings",
];
const MECHS: &[(Mech, &str)] = &[
    (Mech::AlkahestV1, "Alkahest"),
    (Mech::ArkhaiPaymentsV1, "Fiat"),
    (Mech::ContactExchangeV1, "Contact Intro"),
];
const HOURS: &[(u32, &str)] = &[(2, "2 h"), (4, "4 h"), (8, "8 h")];
const MODES: &[(bool, &str)] = &[(false, "Sim"), (true, "Live")];
const NETS: &[(ArkhaiNetwork, &str)] = &[
    (ArkhaiNetwork::EthereumMainnet, "Ethereum (1)"),
    (ArkhaiNetwork::BaseSepolia, "Base Sepolia"),
    (ArkhaiNetwork::BaseMainnet, "Base RO"),
];
const DOMS: &[(Option<Dom>, &str)] = &[
    (None, "All"),
    (Some(Dom::Compute), "Compute"),
    (Some(Dom::ApiCredits), "API Credits"),
];
const VRAMS: &[(u32, &str)] = &[(24, "24 GB"), (80, "80 GB"), (141, "141 GB")];
const SHAPES: &[(Shape, &str)] = &[
    (None, "Default"),
    (Some((4, 16, 80)), "4c·16G·80G"),
    (Some((16, 64, 250)), "16c·64G·250G"),
];
const STOPS: &[(ScmStopRule, &str)] = &[
    (ScmStopRule::StartedPeriod, "Started Period"),
    (ScmStopRule::LastBoundary, "Last Boundary"),
    (ScmStopRule::Stop, "Stop"),
];
const CREDITS: &[(u64, &str)] = &[(100, "100"), (1000, "1k"), (10000, "10k")];
const GPUS: &[(ArkhaiGpu, &str)] = &[
    (ArkhaiGpu::A100, "A100"),
    (ArkhaiGpu::H100, "H100"),
    (ArkhaiGpu::H200, "H200"),
    (ArkhaiGpu::B200, "B200"),
];
const BOUNTIES: &[(u64, &str)] = &[(2_500, "$25"), (4_000, "$40"), (10_000, "$100")];
const SELL_DOMS: &[(bool, &str)] = &[(false, "Compute"), (true, "API Credits")];
const OFFERINGS: &[(Off, &str)] = &[
    (Off::Vm, "VM"),
    (Off::BareMetal, "Bare Metal"),
    (Off::Container, "Container"),
    (Off::ApiCredits, "API Credits"),
];
const SELLER_ACTS: [(&str, &str); 3] = [
    ("draft", "Save Draft"),
    ("publish", "Publish to Registry"),
    ("create", "Create on Storefront"),
];
const IN_USE_MSG: &str = "Keep records while transactions, agreements or listings are present.";

#[derive(Clone)]
struct StageP {
    reference: String,
    gpu: ArkhaiGpu,
    gpu_count: u32,
    hours: u32,
    hourly_vm_cents: u64,
    fees_cents: u64,
}

#[derive(Clone)]
enum Cmd {
    Refresh,
    ReconcileTab,
    ManageId(bool),
    Balances,
    CreateWallet,
    AddReg,
    FetchListings,
    RemoveReg(String),
    Negotiate(ScmCatalogEntry),
    Stage(StageP),
    StageSell,
    Route,
    Extract,
    DealDrawer(String, &'static str),
    DismissDeal(String),
    VerifyHw(String),
    SettleSim(String),
    InspectPlan(AlkahestDeal),
    ArmClear(bool),
    SaveDoorKey(ScmAgreementRecord),
    AgAct(ScmAgreementRecord, &'static str),
    SellerAct(&'static str),
    ManageListing(ScmSellerListingRecord, &'static str),
    ApproveProp(AgentDealProposal),
    RejectProp(String),
}

default_struct! {
    pub(crate) struct ArkhaiUiState {
        inputs: Vec<Entity<InputState>>,
        input_subs: Vec<Subscription>,
        vals: [String; 5],
        net_slot: WorkAsyncSlot,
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
        sub_tab: ArkhaiSubTab = ArkhaiSubTab::Market,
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

impl ArkhaiUiState {
    fn val(&self, k: In) -> &str {
        self.vals[k as usize].trim()
    }

    fn inp(&self, k: In) -> &Entity<InputState> {
        &self.inputs[k as usize]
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

    pub(super) fn cancel_and_clear_ephemeral(&mut self, locked: bool) {
        self.net_slot.cancel();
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

struct Net {
    dir: PathBuf,
    profile: SecurityProfile,
    proxy: Option<String>,
}

impl Net {
    fn tr(&self) -> ArkhaiTransport<'_> {
        ArkhaiTransport {
            security_profile: self.profile,
            offline: false,
            tor_socks_proxy: self.proxy.as_deref(),
            allow_loopback_http: false,
        }
    }

    fn signer(&self) -> Result<ScmEd25519Signer, ArkhaiError> {
        let msg = "Create an Ed25519 ID in Market first.";
        load_signer(&self.dir)?.ok_or_else(|| ArkhaiError::coded("identity_required", msg))
    }

    fn peer<'a>(&self, url: &'a str, pins: &'a [ScmPrincipal]) -> StorefrontPeer<'a> {
        StorefrontPeer {
            base_url: url,
            expected_principals: pins,
            ..Default::default()
        }
    }
}

fn open_vault<T>(
    dir: &Path,
    existing: bool,
    f: impl FnOnce(&mut EncryptedCredentialStore) -> Result<T, String>,
) -> Result<T, String> {
    with_vault_lock(dir, |p| {
        let sec = SecretStore::new(dir);
        let mut st = if existing {
            EncryptedCredentialStore::open_existing(p, sec)
        } else {
            EncryptedCredentialStore::open(p, sec)
        }
        .map_err(|e| e.to_string())?;
        f(&mut st)
    })
}

fn net_err(e: ArkhaiError) -> String {
    match e.code() {
        "registry_redirect" => {
            let st = pick(e.to_string().contains("HTTP 308"), "HTTP 308", "Redirect");
            let u = DEFAULT_ARKHAI_WEBAPP_LOGIN_URL;
            format!("{st} during rollout. Try {u} or add a v0.5.0 HTTPS registry.")
        }
        "identity_required" => "Create an Ed25519 ID in Market first.".into(),
        "insufficient_balance" | "insufficient_gas" => {
            "Check the wallet’s ETH and USDC balances.".into()
        }
        "wallet_unavailable" => "Unlock the reviewed wallet and refresh.".into(),
        "deal_changed" => "Deal changed. Open a new review.".into(),
        code => format!("Arkhai request failed ({code}). Check status before retrying."),
    }
}

fn read_wallet_addr(dir: &Path) -> Result<Option<String>, String> {
    let path = dir.join("credentials.enc");
    let Some(bytes) = EncryptedCredentialStore::read_sealed_if_present(&path)
        .map_err(|_| "Cannot read saved credentials.")?
    else {
        return Ok(None);
    };
    let store = SecretStore::new(dir);
    if cfg!(unix) && store.legacy_local_key_path().try_exists().unwrap_or(true) {
        return Err("Finish migrating the legacy Cloak key before checking the wallet.".into());
    }
    let v = EncryptedCredentialStore::open_from_bytes(path, store, &bytes)
        .map_err(|_| "Unlock your credential store to check the Arkhai wallet.")?;
    Ok(v.wallet_address_for_kind(WalletKind::Arkhai)
        .map(str::to_owned))
}

fn pub_url(raw: &str) -> Option<String> {
    let u = evm::validate_https_endpoint(raw, false).ok()?;
    (u.query().is_none() && u.fragment().is_none())
        .then(|| u.as_str().trim_end_matches('/').to_owned())
}

fn uid(raw: &str) -> Option<&str> {
    let s = raw.trim();
    let h = s.strip_prefix("0x")?;
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

fn gpu_ttl(r: &str, c: u32, g: ArkhaiGpu) -> String {
    format!("{r} · {c} × {}", g.as_str())
}

fn deal_ttl(t: &DealTerms) -> String {
    format!(
        "{} ({} h)",
        gpu_ttl(&t.reference, t.gpu_count, t.gpu),
        t.hours
    )
}

fn in_use(s: &ArkhaiSnapshot) -> bool {
    s.action_graph.in_flight_tx_count > 0
        || !s.agreements.is_empty()
        || !s.seller_listings.is_empty()
}

fn verify_pin(d: &AlkahestDeal, lbl: &str) -> Result<(), String> {
    let a = d
        .escrow_contract
        .as_deref()
        .or_else(|| d.network.escrow_contract())
        .unwrap_or("");
    let bad_e = !d
        .network
        .escrow_contract()
        .is_some_and(|p| p.eq_ignore_ascii_case(a));
    let bad_a = d.arbiter_address.as_ref().is_some_and(|x| {
        !d.network
            .arbiter_address(d.arbiter_kind)
            .is_some_and(|p| p.eq_ignore_ascii_case(x))
    });
    if bad_e || bad_a {
        return Err("The escrow or arbiter address changed. Review the deal again.".into());
    }
    verify_arkhai_contract(d.network.chain_id(), a, true)
        .map(|_| ())
        .map_err(|e| format!("{lbl} contract pin check refused: {e}"))
}

fn dl_past(raw: &str, now: DateTime<Utc>) -> Option<bool> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| now >= d.with_timezone(&Utc))
}

fn off_name(m: Off) -> &'static str {
    match m {
        Off::Vm => "vm",
        Off::BareMetal => "bare_metal",
        Off::Container => "container",
        Off::ApiCredits => "api_credits",
    }
}

fn nid() -> String {
    Uuid::new_v4().simple().to_string()
}

fn contact_map(raw: &str) -> Option<BTreeMap<String, String>> {
    let m: BTreeMap<String, String> = if raw.starts_with('{') {
        serde_json::from_str(raw).ok()?
    } else {
        let (k, v) = raw.split_once('=').unwrap_or(("contact", raw));
        BTreeMap::from([(k.trim().into(), v.trim().into())])
    };
    let ok = (1..=8).contains(&m.len())
        && m.iter().all(|(k, v)| {
            !k.trim().is_empty()
                && k.len() <= 64
                && !v.trim().is_empty()
                && v.chars().count() <= 512
        });
    ok.then_some(m)
}

fn save_neg(mut ag: ScmAgreementRecord, r: StorefrontNegotiateResult) -> ScmAgreementRecord {
    ag.negotiation_id = Some(r.negotiation_id);
    ag.agreed_amount_display = r.agreed_amount_display.or(ag.agreed_amount_display);
    ag.obligation_ref = r.obligation_ref.or(ag.obligation_ref);
    ag.stage = match r.status.to_ascii_lowercase().as_str() {
        "accept" | "accepted" | "agreed" => Stage::Accepted,
        "exit" | "exited" | "rejected" | "declined" => Stage::Stopped,
        "failed" | "expired" => Stage::Failed,
        _ => Stage::Negotiating,
    };
    ag
}

struct Rows {
    items: Vec<AnyElement>,
}

impl Rows {
    fn new() -> Self {
        Self { items: Vec::new() }
    }

    fn push(&mut self, el: impl IntoElement) {
        self.items.push(el.into_any_element());
    }

    fn kv(
        &mut self,
        t: impl Into<SharedString>,
        d: impl Into<SharedString>,
        v: impl Into<SharedString>,
        cx: &App,
    ) {
        self.items.push(Row::kv_sub(t, d, v, cx));
    }

    fn sub(
        &mut self,
        t: impl Into<SharedString>,
        d: impl Into<SharedString>,
        r: impl IntoElement,
        cx: &App,
    ) {
        self.items.push(Row::sub(t, d, r, cx));
    }

    fn fld(&mut self, l: &'static str, id: &'static str, inp: &Entity<InputState>, cx: &App) {
        self.items.push(Row::input(l, "", id, inp, false, cx));
    }

    fn sel(&mut self, id: impl Into<SharedString>, t: &'static str, v: String, cx: &App) {
        self.items.push(Row::selectable(id, t, v, true, div(), cx));
    }

    fn finish(self, id: &'static str, cx: &App) -> AnyElement {
        UiSurface::group_rows(id, self.items, cx).into_any_element()
    }
}

fn ch<T: Copy + PartialEq + 'static>(
    spec: (&'static str, &[(T, &'static str)], T),
    set: fn(&mut ArkhaiUiState, T),
    cx: &mut Cx,
) -> Div {
    SectionTabs::view_choices(
        spec.0,
        spec.1,
        spec.2,
        move |v: &mut WorkWorkbenchView, val, cx| {
            set(&mut v.arkhai, val);
            cx.notify();
        },
        cx,
    )
}

fn btn(id: impl Into<ElementId>, l: &'static str, dis: bool, cmd: Cmd, cx: &mut Cx) -> Button {
    Btn::view(
        id,
        l,
        Btn::Ghost,
        dis,
        move |v: &mut WorkWorkbenchView, cx| v.exec(cmd.clone(), cx),
        cx,
    )
}

fn pri(id: impl Into<ElementId>, l: &'static str, dis: bool, cmd: Cmd, cx: &mut Cx) -> Button {
    Btn::v_primary(
        id,
        l,
        dis,
        move |v: &mut WorkWorkbenchView, cx| v.exec(cmd.clone(), cx),
        cx,
    )
}

impl WorkWorkbenchView {
    fn exec(&mut self, cmd: Cmd, cx: &mut Cx) {
        use Cmd::*;
        match cmd {
            Refresh => self.load_arkhai_snapshot(cx),
            ReconcileTab => self.batch_reconcile_active_tab(cx),
            ManageId(rot) => self.manage_id(rot, cx),
            Balances => self.check_balances(cx),
            CreateWallet => self.create_wallet(cx),
            AddReg => self.add_registry(cx),
            FetchListings => self.fetch_listings(cx),
            RemoveReg(url) => {
                self.edit_j(cx, |j| j.remove_registry(&url));
                self.arkhai.orderbook = LiveLoadState::NotLoaded;
            }
            Negotiate(e) => self.negotiate(&e, cx),
            Stage(p) => self.stage_deal(p, cx),
            StageSell => self.stage_sell_deal(cx),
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
            ArmClear(on) => self.arm_clear(on, cx),
            SaveDoorKey(ag) => self.save_door_key(ag, cx),
            AgAct(ag, op) => self.ag_act(ag, op, cx),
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
        cancellable: bool,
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
        if cancellable {
            let ab = join.abort_handle();
            slot.abort.arm(move || ab.abort());
        }
        slot.task = Some(cx.spawn(async move |weak, cx| {
            let res = join.await;
            let _ = weak.update(cx, |v, cx| {
                if v.arkhai.net_slot.gen_id != gid {
                    return;
                }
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

    fn set_tab(&mut self, tab: ArkhaiSubTab, cx: &mut Cx) {
        if self.arkhai.sub_tab != tab {
            self.arkhai.clear_inputs();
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

    fn set_live(&mut self, live: bool, cx: &mut Cx) {
        self.edit_j(cx, |j| j.update_config(None, Some(live), None, None));
    }

    fn set_net(&mut self, net: ArkhaiNetwork, cx: &mut Cx) {
        self.edit_j(cx, |j| j.update_config(Some(net), None, None, None));
    }

    fn set_vram(&mut self, v: u32, cx: &mut Cx) {
        self.arkhai.router_vram_gb = v;
        self.run_router(cx);
    }

    fn toggle_pw(&mut self, cx: &mut Cx) {
        self.arkhai.router_private_weights = !self.arkhai.router_private_weights;
        self.run_router(cx);
    }

    fn toggle_vm(&mut self, cx: &mut Cx) {
        self.arkhai.router_dedicated_vm = !self.arkhai.router_dedicated_vm;
        self.run_router(cx);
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

    fn manage_id(&mut self, rot: bool, cx: &mut Cx) {
        let lk = "Unlock Cloak before managing Arkhai identity.";
        let Some(dir) = self.unlocked_data_dir(lk, cx) else {
            return;
        };
        let res = if rot {
            rotate_identity(&dir).map(|(id, _)| id)
        } else {
            ensure_identity(&dir).map(|(id, _)| id)
        };
        match res {
            Ok(id) => {
                self.load_arkhai_snapshot(cx);
                let p = Format::end_truncate(&id.principal, 34);
                self.succeed(format!("Arkhai identity ready · {p}"), cx);
            }
            Err(e) => self.fail(e.to_string(), cx),
        }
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
        self.spawn_net("Fetching listings…", true, go, done, cx);
    }

    fn create_wallet(&mut self, cx: &mut Cx) {
        let Some(dir) = self.unlocked_data_dir("Unlock Cloak to create a wallet.", cx) else {
            return;
        };
        let res = open_vault(&dir, false, |st| {
            if let Some(a) = st.wallet_address_for_kind(WalletKind::Arkhai) {
                return Ok(a.to_owned());
            }
            st.create_wallet(WalletKind::Arkhai, "Arkhai Wallet")
                .map(|w| w.address)
                .map_err(|e| e.to_string())
        });
        let Ok(addr) = res else {
            let m = "Could not create the Arkhai wallet. Unlock the credential store.";
            return self.fail(m, cx);
        };
        self.arkhai.wallet_address = Some(addr);
        self.load_arkhai_snapshot(cx);
        let m =
            "Wallet ready. Your next .cloakvault export includes the wallet and any Ed25519 ID.";
        self.succeed(m, cx);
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
        self.spawn_net("Checking balances…", true, go, done, cx);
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
            self.set_tab(ArkhaiSubTab::Deals, cx);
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
        let now = Utc::now();
        verify_pin(deal, "Escrow")?;
        let cfg = &self
            .arkhai
            .snapshot
            .loaded()
            .ok_or("Refresh Arkhai first.")?
            .config;
        if !cfg.live_mode || cfg.network != deal.network {
            return Err(format!(
                "Select Live and {} for this deal.",
                deal.network.label()
            ));
        }
        let addr = self
            .arkhai
            .wallet_address
            .as_deref()
            .ok_or("Create the dedicated Arkhai wallet in Market first.")?;
        let dig =
            cloak_core::jcs::sha256_prefixed_jcs(deal).map_err(|_| "Cannot verify deal terms.")?;
        let notes = &mut row.detail_notes;
        notes.extend([
            ("Signing wallet".into(), addr.into()),
            ("Deal SHA-256".into(), dig),
        ]);
        let dl =
            dl_past(&deal.terms.reclaim_deadline_utc, now).ok_or("Invalid reclaim deadline.")?;
        if op == "arkhai.erc7730_arbitrate.v3" {
            let arb = deal
                .network
                .arbiter_address(deal.arbiter_kind)
                .ok_or("Unknown arbiter.")?;
            let msg =
                "Paste 0x fulfillment UID (32 bytes) in the input field above to release escrow.";
            let ful = self
                .arkhai
                .pending_fulfillment_uid
                .as_deref()
                .and_then(uid)
                .ok_or(msg)?;
            let esc = deal
                .escrow_uid
                .as_deref()
                .and_then(uid)
                .ok_or("Reconcile to find the escrow UID.")?;
            notes.extend([
                ("Action".into(), "Approve & Release".into()),
                ("Arbiter".into(), arb.into()),
                ("Fulfillment UID".into(), ful.into()),
                ("Escrow UID".into(), esc.into()),
            ]);
        } else {
            let rec = op == "arkhai.erc7730_reclaim.v3";
            if dl != rec {
                return Err("Check the deadline and reconcile this deal first.".into());
            }
            let dir = self.data_dir().ok_or("Profile unavailable.")?;
            let pos = arkhai_live_policy_snapshot(
                &dir,
                s.security_profile,
                s.offline_session_enforced,
                now,
            )
            .map_err(|_| "Refresh the current privacy settings.")?;
            let act = pick(rec, "reclaim", "lock");
            let prev = build_arkhai_clear_sign_preview(deal, act, Some(addr), &pos, now)
                .map_err(|e| e.to_string())?;
            for st in prev.steps {
                notes.extend([
                    (st.step_label, st.contract_address),
                    ("Method".into(), st.method_signature),
                    ("Selector".into(), st.selector_hex),
                    ("Calldata SHA-256".into(), st.calldata_sha256),
                ]);
                notes.extend(st.fields.into_iter().map(|f| (f.label, f.value)));
            }
        }
        // The shared drawer truncates each value at 44 characters.
        for (lbl, val) in std::mem::take(notes) {
            let mut ch = val.chars();
            for i in 0.. {
                let p: String = ch.by_ref().take(42).collect();
                if p.is_empty() {
                    break;
                }
                notes.push((pick(i == 0, lbl.clone(), "continued".into()), p));
            }
        }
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
        slot.task = Some(cx.spawn(async move |weak, cx| {
            let ok = auth
                .recv()
                .await
                .is_ok_and(|r| r.is_ok_and(|p| p.is_verified()));
            let _ = weak.update(cx, |v, cx| {
                if v.arkhai.net_slot.gen_id != gid {
                    return;
                }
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
                let p_ok = v
                    .service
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
        let go = move |n: Net| async move {
            let id = &deal.deal_id;
            let _g = ArkhaiLiveDealGuard::acquire(&n.dir, id)?;
            let j = ArkhaiJournal::open(&n.dir)?;
            let c = j.config()?;
            if j.get_deal(id)? != deal
                || !c.live_mode
                || c.network != deal.network
                || c.custom_rpc_url != rpc
            {
                return Err(ArkhaiError::coded("deal_changed", "Open a new review."));
            }
            let private_key_hex = open_vault(&n.dir, true, |st| {
                if st.wallet_address_for_kind(WalletKind::Arkhai) != Some(addr.as_str()) {
                    return Err("Wallet changed.".into());
                }
                st.wallet_signing_key_for_kind(WalletKind::Arkhai)
                    .ok_or_else(|| "Missing key.".into())
            })
            .map_err(|_| ArkhaiError::coded("wallet_unavailable", "Unlock the reviewed wallet."))?;
            let transport = n.tr();
            let network = deal.network;
            let custom_rpc = rpc.as_deref();
            let expected_address = addr.as_str();
            let t = &deal.terms;
            let arbiter_kind = deal.arbiter_kind;
            let now = Utc::now();
            let escrow_uid = deal.escrow_uid.as_deref().unwrap_or_default();
            match ds.operation_id.as_str() {
                "arkhai.erc7730_lock.v3" => {
                    if deal.step_a_approved_at_utc.is_none() {
                        j.approve_step_a(id, &t.approval_digest_a, now)?;
                    }
                    let (rev, amount_micro_usd, expiration_unix) =
                        j.validate_live_lock_ready(id, &t.approval_digest_b, verified, now)?;
                    let demand = evm::build_demand_commitment_bytes(
                        id,
                        &t.approval_digest_a,
                        &t.approval_digest_b,
                        arbiter_kind,
                        &addr,
                    )?;
                    let req = LiveEscrowBroadcastRequest {
                        network,
                        custom_rpc,
                        private_key_hex,
                        expected_address,
                        arbiter_kind,
                        demand_bytes: &demand,
                        amount_micro_usd,
                        expiration_unix,
                        transport,
                    };
                    j.submit_escrow(&rev, req).await?;
                }
                "arkhai.erc7730_reclaim.v3" => {
                    if dl_past(&t.reclaim_deadline_utc, now) != Some(true)
                        || uid(escrow_uid).is_none()
                    {
                        let m = "Check deadline and escrow UID.";
                        return Err(ArkhaiError::coded("invalid_transition", m));
                    }
                    let req = LiveReclaimBroadcastRequest {
                        network,
                        custom_rpc,
                        private_key_hex,
                        expected_address,
                        escrow_uid,
                        transport,
                    };
                    j.submit_reclaim(&deal, req).await?;
                }
                "arkhai.erc7730_arbitrate.v3" => {
                    let fulfillment_uid = ful
                        .as_deref()
                        .and_then(uid)
                        .ok_or_else(|| ArkhaiError::coded("invalid_input", "Missing UID."))?;
                    let demand = build_raw_demand_commitment_bytes(
                        id,
                        &t.approval_digest_a,
                        &t.approval_digest_b,
                    );
                    let req = LiveArbiterReleaseRequest {
                        network,
                        custom_rpc,
                        private_key_hex,
                        expected_address,
                        arbiter_kind,
                        escrow_uid,
                        fulfillment_uid,
                        demand_bytes: &demand,
                        decision: true,
                        transport,
                    };
                    j.submit_arbiter_release(&deal, req).await?;
                }
                _ => return Err(ArkhaiError::coded("invalid_input", "Unknown action.")),
            }
            let u = j.get_deal(id)?;
            let st = u.broadcast_status.as_deref().unwrap_or_default();
            let tx = u.latest_tx().unwrap_or_default();
            let eu = u.escrow_uid.as_deref().unwrap_or("unavailable");
            Ok(format!("{st} · {tx} · escrow UID {eu}"))
        };
        let done = |v: &mut Self, m, cx: &mut Cx| {
            v.load_arkhai_snapshot(cx);
            v.succeed(m, cx);
        };
        self.spawn_net("Sending transaction…", false, go, done, cx);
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
            true,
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

    fn arm_clear(&mut self, on: bool, cx: &mut Cx) {
        self.arkhai.confirming_clear_deals = on;
        cx.notify();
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
            .and_then(|s| s.config.registries.iter().find(|r| r.url == url))
            .map(|r| r.pinned_principals.clone())
            .unwrap_or_default()
    }

    fn save_ag(&mut self, mut ag: ScmAgreementRecord, cx: &mut Cx) {
        ag.updated_at_utc = Utc::now().to_rfc3339();
        if self.edit_j(cx, |j| j.upsert_agreement(ag)).is_some() {
            self.set_tab(ArkhaiSubTab::Deals, cx);
            self.succeed("Storefront agreement updated.", cx);
        }
    }

    fn negotiate(&mut self, e: &ScmCatalogEntry, cx: &mut Cx) {
        let a = &self.arkhai;
        let Some(snap) = a.snapshot.loaded() else {
            return;
        };
        let raw = a.val(In::Detail);
        let opts = serde_json::from_str::<Value>(raw).unwrap_or_default();
        let fb = opts["storefront_url"].as_str().unwrap_or(raw);
        let Some(url) = pub_url(e.storefront_url.as_deref().unwrap_or(fb)) else {
            let m = "Paste the storefront HTTPS URL in the storefront field above.";
            return self.fail(m, cx);
        };
        let mech = a.mechanism;
        let net = snap.config.network;
        if mech == Mech::AlkahestV1 && !net.live_escrow_supported() {
            return self.fail("Select Ethereum or Base Sepolia for Alkahest.", cx);
        }
        let api = e.domain_kind == Dom::ApiCredits;
        let qty = a.api_credit_quantity;
        let shape = if api {
            (None, None, None)
        } else {
            a.shape
                .map(|(c, r, d)| (Some(c), Some(r), Some(d)))
                .unwrap_or((e.vcpu_count, e.ram_gb, e.disk_gb))
        };
        let opt = vs(&opts, &["option_id"]).unwrap_or_else(|| mech.wire_id().into());
        let payer = (mech == Mech::ArkhaiPaymentsV1)
            .then(|| {
                vs(&opts, &["payer_account"])
                    .or_else(|| raw.strip_prefix("payer_account=").map(str::to_owned))
                    .or_else(|| {
                        (!raw.is_empty() && !raw.starts_with(['{', '[']) && !raw.contains("://"))
                            .then(|| raw.to_owned())
                    })
            })
            .flatten();
        let reference = if api {
            format!("{} · {qty} API credits", e.reference)
        } else {
            e.reference.clone()
        };
        let hrs = a.router_hours.min(e.max_hours.max(1));
        let recur = !api && a.recurring && e.offering_mode == Off::Vm;
        let mut ag = ScmAgreementRecord {
            agreement_id: nid(),
            request_id: nid(),
            listing_id: e.listing_id.clone(),
            reference,
            storefront_url: url,
            domain_kind: e.domain_kind,
            mechanism: mech,
            stage: Stage::Negotiating,
            vcpu_count: shape.0,
            ram_gb: shape.1,
            disk_gb: shape.2,
            duration_hours: hrs,
            recurring_prepaid: recur,
            stop_rule: a.stop_rule,
            negotiation_id: None,
            agreed_amount_display: None,
            obligation_ref: None,
            reservation_id: None,
            api_base_url: None,
            door_provider_id: None,
            contact_redacted: false,
            last_status_note: None,
            updated_at_utc: Utc::now().to_rfc3339(),
        };
        if let Some(old) = snap.agreements.iter().find(|o| {
            o.negotiation_id.is_none()
                && o.domain_kind == ag.domain_kind
                && o.listing_id == ag.listing_id
                && o.storefront_url == ag.storefront_url
                && o.mechanism == mech
                && o.reference == ag.reference
                && (api || o.duration_hours == hrs)
                && o.recurring_prepaid == recur
                && (api || o.stop_rule == ag.stop_rule)
                && (o.vcpu_count, o.ram_gb, o.disk_gb) == shape
        }) {
            ag = old.clone();
        }
        let hrs = ag.duration_hours;
        let pins = self.pins(&ag.storefront_url);
        let go = move |n: Net| async move {
            let sg = n.signer()?;
            let orig = DateTime::parse_from_rfc3339(&ag.updated_at_utc)
                .map_err(|_| ArkhaiError::coded("invalid_input", "Invalid timestamp."))?
                .timestamp() as u64;
            let mut peer = n.peer(&ag.storefront_url, &pins);
            peer.request_origin = Some(orig);
            let params = StorefrontNegotiateParams {
                agreement: &ag,
                option_id: &opt,
                escrow_network: Some(net),
                expiration_unix: Some(orig + 3600 * (1 + u64::from(hrs))),
                initial_amount: None,
                ssh_public_key: opts["ssh_public_key"].as_str(),
                payer_account: payer.as_deref(),
                api_credit_quantity: api.then_some(qty),
            };
            ArkhaiJournal::open(&n.dir)?.upsert_agreement(ag.clone())?;
            let res = negotiate_storefront_new(&sg, &peer, &params, n.tr()).await?;
            Ok(save_neg(ag, res))
        };
        self.spawn_net("Requesting terms…", true, go, Self::save_ag, cx);
    }

    fn ag_act(&mut self, mut ag: ScmAgreementRecord, act: &'static str, cx: &mut Cx) {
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
        let go = move |n: Net| async move {
            let sg = n.signer()?;
            let tr = n.tr();
            let key = format!("{}-{act}", ag.request_id);
            let (mut tok, mut rev) = (None, None);
            let url = ag.storefront_url.clone();
            let peer = n.peer(&url, &pins);
            match act {
                "accept" | "exit" => {
                    let res = negotiate_storefront_continue(&sg, &peer, &id, act, &key, tr).await?;
                    ag = save_neg(ag, res);
                    if act == "exit" {
                        ag.stage = Stage::Stopped;
                    }
                }
                "settle" | "recover" => {
                    let res = if act == "recover" {
                        let tgt = pick(
                            ag.mechanism == Mech::AlkahestV1,
                            esc.as_deref().unwrap_or(&id),
                            &id,
                        );
                        get_storefront_settle_status(&sg, &peer, tgt, tr).await?
                    } else {
                        let p = StorefrontSettleParams {
                            negotiation_id: &id,
                            mechanism: ag.mechanism,
                            request_id: &key,
                            escrow_uid: esc.as_deref(),
                            buyer_evm_address: wallet.as_deref(),
                        };
                        ag.stage = Stage::Settling;
                        ArkhaiJournal::open(&n.dir)?.upsert_agreement(ag.clone())?;
                        settle_storefront_deal(&sg, &peer, &p, tr).await?
                    };
                    let ok = |s: &String| {
                        !res.api_token
                            .as_ref()
                            .is_some_and(|t| s.contains(t.as_str()))
                    };
                    ag.reservation_id = res.reservation_id.filter(ok).or(ag.reservation_id);
                    ag.obligation_ref = res.obligation_ref.filter(ok).or(ag.obligation_ref);
                    ag.api_base_url = res.api_base_url.filter(ok).or(ag.api_base_url);
                    ag.stage = match res.status.to_ascii_lowercase().as_str() {
                        "failed" | "reverted" if !res.retryable => Stage::Failed,
                        "stopped" => Stage::Stopped,
                        "introduction_ready" => Stage::IntroductionReady,
                        "settled" | "active" | "fulfilled" | "completed" | "success"
                        | "provisioned" | "reserved" => Stage::Active,
                        _ if res.api_token.is_some() => Stage::Active,
                        _ => Stage::Settling,
                    };
                    if ag.mechanism != Mech::ContactExchangeV1 && ag.domain_kind != Dom::ApiCredits
                    {
                        ag.last_status_note = res.note.filter(ok);
                    }
                    if ag.domain_kind == Dom::ApiCredits {
                        tok = res.api_token;
                    }
                }
                "start" | "read" | "end" => {
                    let ob = ag.obligation_ref.as_deref().unwrap_or_default();
                    if act == "end" {
                        let rep = end_contact_introduction(&sg, &peer, &id, ob, tr).await?;
                        if rep["ok"] == false || rep["deleted"] == false {
                            let m = "Check the introduction.";
                            return Err(ArkhaiError::coded("delete_unconfirmed", m));
                        }
                        ag.contact_redacted = true;
                    } else {
                        let res = match contact {
                            Some(f) => {
                                start_contact_introduction(&sg, &peer, &id, ob, f, tr).await?
                            }
                            None => read_contact_introduction(&sg, &peer, ob, tr).await?,
                        };
                        ag.contact_redacted = res.deleted;
                        if !res.deleted {
                            ag.stage = Stage::IntroductionReady;
                            let txt = res
                                .counterparty_contact
                                .into_iter()
                                .take(8)
                                .map(|(k, v)| format!("{k} = {v}"))
                                .collect::<Vec<_>>()
                                .join(" · ");
                            rev = Some(ZeroizingString::new(txt));
                        }
                    }
                    if ag.contact_redacted {
                        ArkhaiJournal::open(&n.dir)?
                            .mark_agreement_contact_redacted(&ag.agreement_id, Utc::now())?;
                        ag.stage = Stage::Completed;
                    }
                }
                "stop" | "lifecycle" => {
                    let res = if act == "stop" {
                        submit_vm_lifecycle(&sg, &peer, &id, "stop", ag.stop_rule, &key, tr).await?
                    } else {
                        read_vm_lifecycle(&sg, &peer, &id, tr).await?
                    };
                    let st = vs(&res, &["status", "state"]);
                    if matches!(st.as_deref(), Some("stopped" | "terminated" | "completed")) {
                        ag.stage = Stage::Stopped;
                    }
                    ag.last_status_note = vs(&res, &["note", "message"]).or(st);
                }
                _ => return Err(ArkhaiError::coded("invalid_input", "Unknown action.")),
            }
            Ok((ag, tok, rev))
        };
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
        self.spawn_net("Contacting storefront…", true, go, done, cx);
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
            self.succeed(format!("{} · {:?}", s.title, s.status), cx);
        }
    }

    fn seller_act(&mut self, act: &'static str, cx: &mut Cx) {
        let a = &self.arkhai;
        let Some(snap) = a.snapshot.loaded() else {
            return;
        };
        let url = pub_url(a.val(In::Sell));
        if url.is_none() && (act != "draft" || !a.val(In::Sell).is_empty()) {
            let m = "Enter a public HTTPS registry or storefront URL without a query.";
            return self.fail(m, cx);
        }
        if a.sell_mechanisms.is_empty() {
            return self.fail("Choose a settlement option.", cx);
        }
        let api = a.offering == Off::ApiCredits;
        let gpu = a.sell_gpu.as_str();
        let target_url = url.unwrap_or_default();
        let mut l = snap
            .seller_listings
            .iter()
            .find(|x| {
                x.status == LSt::Draft
                    && (x.target_url == target_url || x.target_url.is_empty())
                    && x.offering_mode == a.offering
                    && x.mechanisms == a.sell_mechanisms
                    && (api || x.gpu_model.as_deref() == Some(gpu))
            })
            .cloned()
            .unwrap_or_else(|| ScmSellerListingRecord {
                local_id: nid(),
                remote_listing_id: None,
                request_id: nid(),
                target_url: String::new(),
                domain_kind: pick(api, Dom::ApiCredits, Dom::Compute),
                offering_mode: a.offering,
                title: if api {
                    "API Credits".into()
                } else {
                    format!("{gpu} {}", off_name(a.offering))
                },
                gpu_model: (!api).then(|| gpu.to_owned()),
                gpu_count: u32::from(!api),
                hourly_cents: pick(api, 0, a.sell_gpu.reference_hourly_cents_per_gpu()),
                mechanisms: a.sell_mechanisms.clone(),
                status: LSt::Draft,
                updated_at_utc: Utc::now().to_rfc3339(),
            });
        l.target_url = target_url;
        if act == "draft" {
            return self.save_listing(l, cx);
        }
        let raw = a.val(In::Detail);
        let Ok(extra) = serde_json::from_str::<Value>(pick(raw.is_empty(), "{}", raw)) else {
            return self.fail("Enter seller details as JSON or leave the field empty.", cx);
        };
        if !extra.is_object()
            || extra
                .get("settlement_options")
                .is_some_and(|v| !v.is_array())
        {
            let m = "Use a JSON object with an optional settlement_options array.";
            return self.fail(m, cx);
        }
        let pins = self.pins(&l.target_url);
        let reg = act == "publish";
        let go = move |n: Net| n.publish(l, reg, extra, pins);
        self.spawn_net("Publishing listing…", true, go, Self::save_listing, cx);
    }

    fn manage_listing(&mut self, mut l: ScmSellerListingRecord, act: &'static str, cx: &mut Cx) {
        let Some(id) = l.remote_listing_id.clone() else {
            return;
        };
        let pins = self.pins(&l.target_url);
        let go = move |n: Net| async move {
            let sg = n.signer()?;
            let peer = n.peer(&l.target_url, &pins);
            let res = mutate_storefront_listing(&sg, &peer, &id, act, n.tr()).await?;
            if res["ok"] == false {
                return Err(ArkhaiError::coded(
                    "listing_unchanged",
                    "Listing unchanged.",
                ));
            }
            l.status = match act {
                "pause" => LSt::Paused,
                "resume" => LSt::Published,
                _ => LSt::Closed,
            };
            Ok(l)
        };
        self.spawn_net("Updating listing…", true, go, Self::save_listing, cx);
    }
}

impl Net {
    async fn publish(
        self,
        mut l: ScmSellerListingRecord,
        reg: bool,
        extra: Value,
        pins: Vec<ScmPrincipal>,
    ) -> Result<ScmSellerListingRecord, ArkhaiError> {
        let sg = self.signer()?;
        let tr = self.tr();
        let api = l.domain_kind == Dom::ApiCredits;
        let src = extra.get("capacity_source").cloned().unwrap_or_else(
            || json!({"kind": "local", "site_id": "local", "resource_id": l.local_id}),
        );
        let opts = extra["settlement_options"].as_array().cloned().unwrap_or_else(|| {
            l.mechanisms
                .iter()
                .map(|m| {
                    let mut o = json!({"option_id": m.wire_id(), "settlement": {"schema": m.wire_id()}});
                    if !api && *m != Mech::ContactExchangeV1 {
                        let r = json!({"per": "hour", "value": l.hourly_cents.to_string()});
                        o["price"] = json!({"asset": "USD/2", "rates": [r]});
                    }
                    o
                })
                .collect()
        });
        ArkhaiJournal::open(&self.dir)?.upsert_seller_listing(l.clone())?;
        let res = if reg {
            let res_o = if api {
                json!({"kind": "api_credits.v1", "service_name": l.title,
                    "capacity_site_id": src["site_id"], "resource_id": src["resource_id"]})
            } else {
                json!({"title": l.title, "offering_mode": off_name(l.offering_mode),
                    "gpu_model": l.gpu_model, "gpu_count": l.gpu_count})
            };
            let mut body = json!({"listing_resource": res_o, "settlement_options": opts});
            if let Some(u) = extra["storefront_url"].as_str().and_then(pub_url) {
                body["storefront_url"] = u.into();
            }
            let mk = || RegistryPublishRequest {
                registry_url: &l.target_url,
                pinned_principals: &pins,
                write_token: None,
                listing_body: &body,
                request_id: &l.request_id,
                now: Utc::now(),
                transport: tr,
            };
            let v = validate_registry_publish(&sg, mk()).await?;
            if v["valid"] == false || v["ok"] == false {
                return Err(ArkhaiError::coded(
                    "invalid_listing",
                    "Review listing terms.",
                ));
            }
            publish_registry_listing(&sg, mk()).await?
        } else {
            let mut peer = self.peer(&l.target_url, &pins);
            peer.capacity_source = Some(&src);
            peer.settlement_options = &opts;
            create_storefront_listing(&sg, &peer, &l, tr).await?
        };
        let keys = &["listing_id", "id"];
        let rem = vs(&res, keys)
            .or_else(|| vs(&res["listing"], keys))
            .ok_or_else(|| ArkhaiError::coded("invalid_response", "Missing listing ID."))?;
        l.remote_listing_id = Some(rem);
        l.status = LSt::Published;
        Ok(l)
    }
}

impl WorkWorkbenchView {
    pub(super) fn render_arkhai_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        use Cmd::*;
        let pos = self.arkhai_pos(s);
        let top = panel_header("Arkhai SCM", pos.block_reason.unwrap_or(pos.summary), cx);
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            let sub = "Read saved terms, wallet address and proposals without connecting.";
            let err = ("arkhai", "Could not read Arkhai records");
            let t = ("Local deals and listings", sub);
            let ld = Self::load_arkhai_snapshot;
            return snapshot_prompt(top, &self.arkhai.snapshot, err, t, (None, None), ld, cx);
        };
        if self.arkhai.inputs.is_empty() {
            return top;
        }
        let body = match self.arkhai.sub_tab {
            ArkhaiSubTab::Market => self.market_tab(snap, s, cx),
            ArkhaiSubTab::Deals => self.deals_tab(snap, s, cx),
            ArkhaiSubTab::Sell => self.sell_tab(snap, s, cx),
            ArkhaiSubTab::Agents => self.agents_tab(snap, s, cx),
        };
        let dis = s.locked || self.arkhai.net_slot.busy;
        let tabs = choice_set(
            "arkhai-subtab",
            ArkhaiSubTab::ITEMS,
            self.arkhai.sub_tab,
            Self::set_tab,
            cx,
        );
        let md = choice_set(
            "arkhai-mode",
            MODES,
            snap.config.live_mode,
            Self::set_live,
            cx,
        );
        let rf = btn("arkhai-load-snapshot", "Refresh", false, Refresh, cx);
        let rec = btn("arkhai-batch-reconcile", "Reconcile", dis, ReconcileTab, cx);
        let bar = UiSurface::bar()
            .gap_1p5()
            .child(tabs)
            .child(md)
            .child(rf)
            .child(rec);
        let tr = format!("{} tracked", snap.deals.len());
        let fl = format!(
            "{} pending transactions",
            snap.action_graph.in_flight_tx_count
        );
        let m = [
            count_metric("Active Escrows", snap.active_deal_count, tr),
            count_metric("Reclaimable", snap.reclaimable_deal_count, fl),
            count_metric(
                "Agent Proposals",
                snap.pending_proposal_count,
                "Awaiting review",
            ),
        ];
        let mn = pick(
            snap.config.live_mode,
            "Live escrow requires system confirmation.",
            "Sim applies only to staged escrow.",
        );
        let note = format!("{mn} Storefront actions use the selected service.");
        let nets = choice_set("arkhai-net", NETS, snap.config.network, Self::set_net, cx);
        top.child(bar)
            .child(nets)
            .child(UiSurface::quiet(note, cx))
            .child(body)
            .child(MetricStrip::tuples(m, cx))
    }

    fn market_tab(&self, snap: &ArkhaiSnapshot, s: &AppSession, cx: &mut Cx) -> AnyElement {
        use Cmd::*;
        let a = &self.arkhai;
        let busy = s.locked || a.net_slot.busy;
        let blk = busy || !snap.posture.allowed;
        let mut r = Rows::new();
        let (sub, bid, blbl, rot) = match &snap.buyer_identity {
            Some(id) => {
                let p = Format::end_truncate(&id.principal, 34);
                (
                    format!("{p} · No chain wallet needed for SCM v0.5.0"),
                    "arkhai-rotate-id",
                    "Rotate ID",
                    true,
                )
            }
            None => {
                let u = DEFAULT_ARKHAI_WEBAPP_LOGIN_URL;
                (
                    format!("Create an ID to negotiate or publish · {u}"),
                    "arkhai-create-id",
                    "Create Ed25519 ID",
                    false,
                )
            }
        };
        let id_b = btn(bid, blbl, busy, ManageId(rot), cx);
        r.sub("Marketplace Identity", sub, id_b, cx);
        let wt = "Dedicated Arkhai Wallet";
        if let Some(err) = &a.wallet_error {
            r.kv(wt, err.clone(), "Unavailable", cx);
        } else if let Some(addr) = &a.wallet_address {
            let st = a.wallet_status.as_ref().map_or_else(
                || snap.config.network.label().to_owned(),
                |w| {
                    let (e, u, al) = (
                        &w.eth_balance_display,
                        &w.usdc_balance_display,
                        &w.usdc_allowance_display,
                    );
                    format!("Gas {e} · {u} · USDC allowance {al}")
                },
            );
            r.sel("arkhai-address", wt, addr.clone(), cx);
            let b = btn("arkhai-balances", "Check Balances", blk, Balances, cx);
            r.sub("ETH and USDC", st, b, cx);
        } else {
            let b = btn(
                "arkhai-wallet",
                "Create Arkhai Wallet",
                s.locked,
                CreateWallet,
                cx,
            );
            r.sub(wt, "Needed for live escrow.", b, cx);
        }
        r.fld("Registry URL", "arkhai-reg-in", a.inp(In::Reg), cx);
        let regs = snap.config.effective_registries();
        let book_s = match &a.orderbook {
            LiveLoadState::NotLoaded if regs.is_empty() => DEFAULT_ARKHAI_REGISTRY_URL.into(),
            LiveLoadState::NotLoaded => Format::plural(regs.len(), "registry", "registries"),
            LiveLoadState::Error { reason } => format!("Orderbook error: {reason}"),
            LiveLoadState::Loaded(b) => {
                let cnt = b.catalog_entries.len().max(b.listings.len());
                let n = Format::plural(cnt, "listing", "listings");
                let src = Format::plural(b.descriptors.len().max(1), "registry", "registries");
                let v = pick(b.protocol_version == 3, " · v3", "");
                let di = Format::plural(b.dropped_injection_count, "injection", "injections");
                let sc = Format::plural(b.scrubbed_secret_count, "secret", "secrets");
                format!("{n} from {src}{v} (dropped {di}, scrubbed {sc}).")
            }
        };
        let flt = a.domain_filter;
        let strip = ch(("arkhai-domain", DOMS, flt), |a, d| a.domain_filter = d, cx);
        let add = btn(
            "arkhai-save-default-registry",
            "Add Registry",
            busy,
            AddReg,
            cx,
        );
        let live = pri(
            "arkhai-fetch-listings",
            "Fetch Live Listings",
            blk,
            FetchListings,
            cx,
        );
        let ob_acts = UiSurface::row_wrap().child(strip).child(add).child(live);
        r.sub("Live SCM Orderbook", book_s, ob_acts, cx);
        for (rx, reg) in regs.iter().enumerate() {
            let ttl = reg.label.as_ref().unwrap_or(&reg.url).clone();
            let pin = pick(reg.pinned_principals.is_empty(), "unpinned", "v3 pinned");
            let det = format!(
                "{} · {pin}",
                reg.schema_id.as_deref().unwrap_or("any domain")
            );
            let id = format!("arkhai-remove-reg-{rx}");
            let b = btn(id, "Remove", busy, RemoveReg(reg.url.clone()), cx);
            r.sub(ttl, det, b, cx);
        }
        self.push_market_opts(&mut r, cx);
        if let Some(book) = a.orderbook.loaded() {
            for e in &book.registry_errors {
                r.kv("Registry", e.clone(), "Check URL", cx);
            }
            for (ix, e) in book.catalog_entries.iter().enumerate() {
                if flt.is_some_and(|d| d != e.domain_kind) {
                    continue;
                }
                let api = e.domain_kind == Dom::ApiCredits;
                let ttl = if api {
                    e.api_service_name
                        .clone()
                        .unwrap_or_else(|| e.reference.clone())
                } else {
                    let g = e
                        .gpu_model
                        .as_ref()
                        .map_or_else(|| "CPU-only".into(), |m| format!("{} × {m}", e.gpu_count));
                    format!("{} · {g}", e.reference)
                };
                let pr = e
                    .asking_rate_display
                    .clone()
                    .or_else(|| {
                        e.hourly_vm_cents
                            .map(|v| format!("{}/h", format_usd_cents(v)))
                    })
                    .unwrap_or_else(|| "Ask for price".into());
                let off = off_name(e.offering_mode);
                let reg_s = e.region.as_deref().unwrap_or("global");
                let ms = e.settlement_mechanisms.join(", ");
                let su = e
                    .storefront_url
                    .as_deref()
                    .unwrap_or("Enter a storefront URL above");
                let det = format!("{off} · {reg_s} · {pr} · {ms} · {su}");
                let mut acts = UiSurface::row_wrap();
                if api || e.storefront_url.is_some() {
                    let lbl = pick(api, "Buy Credits", "Negotiate");
                    let dis = blk || snap.buyer_identity.is_none();
                    let id = format!("arkhai-offer-{ix}");
                    acts = acts.child(pri(id, lbl, dis, Negotiate(e.clone()), cx));
                }
                if !api
                    && let (Some(gpu), Some(rate)) = (e.gpu_tier, e.hourly_vm_cents)
                    && e.gpu_count > 0
                {
                    let p = StageP {
                        reference: e.reference.clone(),
                        gpu,
                        gpu_count: e.gpu_count,
                        hours: a.router_hours.min(e.max_hours.max(1)),
                        hourly_vm_cents: rate,
                        fees_cents: e.fees_cents,
                    };
                    let id = format!("arkhai-stage-listing-{ix}");
                    acts = acts.child(btn(id, "Stage Deal", s.locked, Stage(p), cx));
                }
                r.sub(ttl, det, acts, cx);
            }
        }
        let pw = a.router_private_weights;
        let vm = a.router_dedicated_vm;
        let vr = a.router_vram_gb;
        let hr = a.router_hours;
        let v_c = choice_set("arkhai-vram", VRAMS, vr, Self::set_vram, cx);
        let t_pw = Btn::v_toggle(
            "arkhai-router-private",
            "Private Weights",
            pw,
            Self::toggle_pw,
            cx,
        );
        let t_vm = Btn::v_toggle(
            "arkhai-router-dedicated",
            "Dedicated VM",
            vm,
            Self::toggle_vm,
            cx,
        );
        let r_b = pri("arkhai-run-router", "Route Intent", false, Route, cx);
        let r_acts = UiSurface::row_wrap()
            .child(v_c)
            .child(t_pw)
            .child(t_vm)
            .child(r_b);
        let pws = pick(pw, "On", "Off");
        let vms = pick(vm, "On", "Off");
        let r_sub = format!("{vr} GB VRAM · {hr} h · Private weights: {pws} · Dedicated VM: {vms}");
        let q_sub = a.extraction.as_ref().map_or_else(
            || "Leave empty to try sample quotes. Quotes stay on this device.".into(),
            |ex| {
                let n = Format::plural(ex.rows.len(), "quote", "quotes");
                let sc = Format::plural(ex.scrubbed_count, "secret", "secrets");
                let inj = pick(ex.injection_flagged, "Flagged", "Clean");
                format!("{n} extracted · {sc} scrubbed · injection: {inj}")
            },
        );
        let ex_b = btn(
            "arkhai-extract-quotes",
            "Scrub & Extract",
            false,
            Extract,
            cx,
        );
        r.sub("Compare compute options", r_sub, r_acts, cx);
        r.fld("Compute quotes", "arkhai-quote-in", a.inp(In::Quote), cx);
        r.sub("Compare quotes locally", q_sub, ex_b, cx);
        if let Some(rec) = &a.route {
            let t = format!("Recommended: {}", rec.headline);
            let cnt = format!("{} rails", rec.rails.len());
            r.kv(t, rec.rationale.clone(), cnt, cx);
            for c in &rec.rails {
                let d = c
                    .block_reason
                    .clone()
                    .unwrap_or_else(|| format!("{} · {}", c.privacy_posture, c.summary));
                let t = format!("{}{}", c.title, pick(c.recommended, " ★", ""));
                r.kv(t, d, pick(c.eligible, "Eligible", "Blocked"), cx);
            }
        }
        if let Some(ex) = &a.extraction {
            let fb = hr.max(1);
            for (ix, q) in ex.rows.iter().enumerate() {
                let (gpu_count, hours, hourly_vm_cents, fees_cents) =
                    parse_canonical_arkhai_quote_line(&q.canonical_line)
                        .unwrap_or_else(|| (1, fb, (q.total_cents / u64::from(fb)).max(1), 0));
                let p = StageP {
                    reference: q.reference.clone(),
                    gpu: q.gpu,
                    gpu_count,
                    hours,
                    hourly_vm_cents,
                    fees_cents,
                };
                let ttl = gpu_ttl(&p.reference, p.gpu_count, p.gpu);
                let sub = Format::end_truncate(&q.canonical_line, 72);
                let id = format!("arkhai-stage-quote-{ix}");
                r.sub(ttl, sub, btn(id, "Stage Deal", s.locked, Stage(p), cx), cx);
            }
        }
        for pin in &snap.contracts {
            let ro = verify_arkhai_contract(pin.chain_id, &pin.address, false).is_ok();
            let rw = verify_arkhai_contract(pin.chain_id, &pin.address, true).is_ok();
            let b = pick(
                ro && rw,
                "Verified R/W",
                pick(ro, "Verified RO", "Unpinned"),
            );
            let t = format!("{} (chain {})", pin.name, pin.chain_id);
            let addr = Format::end_truncate(&pin.address, 44);
            let d = format!("{addr} · {}", arkhai_evidence_label(pin.evidence_state));
            r.kv(t, d, b, cx);
        }
        r.finish("arkhai-market-group", cx)
    }

    fn push_market_opts(&self, r: &mut Rows, cx: &mut Cx) {
        let a = &self.arkhai;
        let set_h = |a: &mut ArkhaiUiState, h| {
            a.router_hours = h;
            a.route = None;
        };
        let set_r = |v: &mut Self, cx: &mut Cx| {
            v.arkhai.recurring = !v.arkhai.recurring;
            cx.notify();
        };
        let s = ch(
            ("arkhai-settlement", MECHS, a.mechanism),
            |a, m| a.mechanism = m,
            cx,
        );
        let sh = ch(("arkhai-shape", SHAPES, a.shape), |a, v| a.shape = v, cx);
        let hr = ch(("arkhai-hours", HOURS, a.router_hours), set_h, cx);
        let st = ch(
            ("arkhai-stop", STOPS, a.stop_rule),
            |a, v| a.stop_rule = v,
            cx,
        );
        let tgl = Btn::v_toggle("arkhai-recurring", "Recurring VM", a.recurring, set_r, cx);
        let qty = ch(
            ("arkhai-quantity", CREDITS, a.api_credit_quantity),
            |a, q| a.api_credit_quantity = q,
            cx,
        );
        r.fld(
            "Storefront URL or fiat payer account",
            "arkhai-detail-in",
            a.inp(In::Detail),
            cx,
        );
        r.sub("Settlement", "Choose terms before negotiating.", s, cx);
        r.sub("Compute", "vCPUs · RAM · disk", Btn::pair(sh, hr), cx);
        r.sub(
            "Prepaid VM",
            "Choose when billing stops.",
            Btn::pair(tgl, st),
            cx,
        );
        r.sub("API credits", "Quantity to request", qty, cx);
    }

    fn deals_tab(&self, snap: &ArkhaiSnapshot, s: &AppSession, cx: &mut Cx) -> AnyElement {
        use Cmd::*;
        let a = &self.arkhai;
        let mut r = Rows::new();
        r.fld(
            "Fulfillment UID, settlement escrow UID or contact details",
            "arkhai-deal-detail-in",
            a.inp(In::Detail),
            cx,
        );
        r.fld("Hardware check", "arkhai-hw-in", a.inp(In::Hw), cx);
        if let Some(rev) = &a.contact_reveal {
            let b = PostureBanner::new(NoticeTone::InfoBlue, "Counterparty contact · session only")
                .body(rev.as_str().to_owned())
                .render(cx);
            r.push(b);
        }
        if snap.deals.is_empty() {
            let d = "Stage a deal from Market, Sell, or an Agent proposal to inspect ERC-7730 lock/reclaim.";
            r.kv("No Arkhai Escrows Tracked", d, "0 deals", cx);
        }
        let now = Utc::now();
        let lb = s.locked || a.net_slot.busy;
        for (ix, deal) in snap.deals.iter().enumerate() {
            let busy = lb || deal.needs_receipt() || deal.is_ended();
            let off = deal.live_broadcast
                && (!snap.posture.allowed
                    || a.wallet_address.is_none()
                    || !snap.config.live_mode
                    || snap.config.network != deal.network);
            let past = dl_past(&deal.terms.reclaim_deadline_utc, now);
            let mut btns = UiSurface::row_wrap();
            if let Some(op) = arkhai_deal_operation(deal) {
                let (lbl, dis) = match op {
                    "arkhai.erc7730_lock.v3" => ("Review & Lock", past != Some(false)),
                    "arkhai.erc7730_reclaim.v3" => (
                        "Review & Reclaim",
                        deal.live_broadcast && past != Some(true),
                    ),
                    _ => ("Release Escrow", false),
                };
                let bid = format!("arkhai-deal-review-{ix}");
                let cmd = DealDrawer(deal.deal_id.clone(), op);
                btns = btns.child(pri(bid, lbl, busy || off || dis, cmd, cx));
            }
            let did = deal.deal_id.clone();
            match deal.stage {
                AlkahestStage::Demand
                    if deal.approve_tx_hash.is_none()
                        && deal.escrow_tx_hash.is_none()
                        && deal.escrow_uid.is_none() =>
                {
                    let bid = format!("arkhai-deal-dismiss-{ix}");
                    btns = btns.child(btn(bid, "Dismiss", busy, DismissDeal(did), cx));
                }
                AlkahestStage::EscrowLocked
                | AlkahestStage::ArbiterCheck
                | AlkahestStage::Disputed => {
                    let bid = format!("arkhai-deal-hw-{ix}");
                    let dis = busy || (deal.live_broadcast && deal.escrow_uid.is_none());
                    btns = btns.child(pri(bid, "Verify Hardware", dis, VerifyHw(did), cx));
                }
                AlkahestStage::Fulfilled if !deal.live_broadcast => {
                    let bid = format!("arkhai-deal-settle-{ix}");
                    btns = btns.child(pri(bid, "Settle Sim", busy, SettleSim(did), cx));
                }
                _ => {}
            }
            let pid = format!("arkhai-deal-plan-{ix}");
            btns = btns.child(btn(
                pid,
                "Node / Funding Plan",
                false,
                InspectPlan(deal.clone()),
                cx,
            ));
            let out = match deal.settlement_outcome {
                Some(AlkahestSettlementOutcome::ManualRequired) => " · Manual review (open)",
                Some(AlkahestSettlementOutcome::Collected) => " · Collected (open)",
                Some(AlkahestSettlementOutcome::Expired) => " · Ended: expired",
                Some(AlkahestSettlementOutcome::Reclaimed) => " · Ended: reclaimed",
                Some(AlkahestSettlementOutcome::Failed) => " · Ended: failed",
                None => "",
            };
            let st = arkhai_stage_label(deal.stage);
            let amt = format_usd_cents(deal.terms.total_cents);
            let md = pick(deal.live_broadcast, "Live", "Sim");
            let dl = Format::end_truncate(&deal.terms.reclaim_deadline_utc, 20);
            let net_l = deal.network.label();
            let mut sub = format!("{st} · {amt} ({md}) · {net_l} · deadline {dl}{out}");
            if let Some(bs) = &deal.broadcast_status {
                sub.push_str(&format!(" · {bs}"));
            }
            if deal.needs_receipt()
                && let Some(h) = deal.latest_tx()
            {
                let lbl = pick(
                    is_arkhai_deal_in_flight(deal),
                    "Pending transaction",
                    "Lock confirmed, waiting for escrow ID",
                );
                r.sel(format!("arkhai-pending-{ix}"), lbl, h.to_owned(), cx);
            }
            if off {
                sub.push_str(
                    " · Select Live, the matching network and an available Arkhai wallet.",
                );
            }
            if let Some(u) = &deal.escrow_uid {
                r.sel(format!("arkhai-uid-{ix}"), "Escrow UID", u.clone(), cx);
            }
            r.sub(deal_ttl(&deal.terms), sub, btns, cx);
        }
        for (ix, ag) in snap.agreements.iter().enumerate() {
            r.push(self.ag_row(ix, ag, snap, cx));
        }
        let clr_dis = lb || in_use(snap) || (snap.deals.is_empty() && snap.proposals.is_empty());
        if a.confirming_clear_deals {
            let sub =
                "Removes local deal and proposal history. This cannot undo a live transaction.";
            let c1 = (
                "arkhai-clear-deals-cancel",
                "Cancel",
                cx.listener(|t, _, _, cx| t.arm_clear(false, cx)),
            );
            let c2 = (
                "arkhai-clear-deals-confirm",
                "Confirm Clear",
                Btn::Primary,
                clr_dis,
                cx.listener(|t, _, _, cx| t.confirm_clear(cx)),
            );
            let sh = ConfirmSheet::inline(
                "arkhai-clear-deals-sheet",
                NoticeTone::SecurityOrange,
                "Confirm Clear Local Arkhai Journal",
                Some(sub.into()),
                c1,
                c2,
                cx,
            );
            r.push(sh);
        } else {
            let b = btn(
                "arkhai-clear-deals-arm",
                "Clear Local Deals",
                clr_dis,
                ArmClear(true),
                cx,
            );
            r.sub("Clear Local Arkhai Journal", IN_USE_MSG, b, cx);
        }
        r.finish("arkhai-deals-group", cx)
    }

    fn ag_row(
        &self,
        ix: usize,
        ag: &ScmAgreementRecord,
        snap: &ArkhaiSnapshot,
        cx: &mut Cx,
    ) -> AnyElement {
        let mut det = format!(
            "{} · {:?} · {}",
            ag.mechanism.label(),
            ag.stage,
            ag.storefront_url
        );
        if ag.domain_kind == Dom::Compute {
            det.push_str(&format!(" · {} h", ag.duration_hours));
            for (v, u) in [
                (ag.vcpu_count, "vCPU"),
                (ag.ram_gb, "GB RAM"),
                (ag.disk_gb, "GB disk"),
            ] {
                if let Some(n) = v {
                    det.push_str(&format!(" · {n} {u}"));
                }
            }
            if ag.recurring_prepaid {
                det.push_str(&format!(" · Prepaid · {:?}", ag.stop_rule));
            }
        }
        for (k, id) in [
            ("Obligation", &ag.obligation_ref),
            ("Reservation", &ag.reservation_id),
        ] {
            if let Some(id) = id {
                det.push_str(&format!(" · {k} {}", Format::end_truncate(id, 18)));
            }
        }
        let notes = [
            &ag.agreed_amount_display,
            &ag.last_status_note,
            &ag.api_base_url,
            &ag.door_provider_id,
        ];
        for n in notes.into_iter().flatten() {
            det.push_str(&format!(" · {n}"));
        }
        if ag.contact_redacted {
            det.push_str(" · Contact deleted");
        }
        let mut acts = Vec::new();
        if ag.negotiation_id.is_none() {
            det.push_str(" · Retry the same offer in Market to recover the request.");
        } else if ag.stage == Stage::Negotiating {
            acts.extend([("accept", "Accept"), ("exit", "Exit")]);
        } else if matches!(ag.stage, Stage::Accepted | Stage::Settling) {
            acts.extend([("settle", "Settle"), ("recover", "Recover Status")]);
        } else if ag.stage == Stage::Active {
            acts.push(("recover", "Recover Status"));
            if ag.recurring_prepaid {
                acts.extend([("stop", "Stop VM"), ("lifecycle", "Lifecycle")]);
            }
        }
        if ag.mechanism == Mech::ContactExchangeV1
            && ag.obligation_ref.is_some()
            && !ag.contact_redacted
        {
            acts.extend([
                ("start", "Start Intro"),
                ("read", "Read Contact"),
                ("end", "End & Delete PII"),
            ]);
        }
        if self
            .arkhai
            .pending_api_tokens
            .contains_key(&ag.agreement_id)
        {
            acts.push(("save", "Save Key to Cloak Door"));
        }
        let btns = acts.into_iter().map(|(op, lbl)| {
            let id = format!("arkhai-ag-{ix}-{op}");
            let dis = self.arkhai.net_slot.busy
                || (op != "save" && (!snap.posture.allowed || snap.buyer_identity.is_none()));
            let cmd = if op == "save" {
                Cmd::SaveDoorKey(ag.clone())
            } else {
                Cmd::AgAct(ag.clone(), op)
            };
            btn(id, lbl, dis, cmd, cx)
        });
        Row::sub(
            ag.reference.clone(),
            det,
            UiSurface::row_wrap().children(btns),
            cx,
        )
    }

    fn sell_tab(&self, snap: &ArkhaiSnapshot, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let gpu = self.arkhai.sell_gpu;
        let hrs = self.arkhai.sell_hours.max(1);
        let rate = gpu.reference_hourly_cents_per_gpu();
        let (tot, cap) = checked_escrow_total_cents(rate, u64::from(hrs), 0)
            .map(|(t, b)| (t, be32_to_hex(&b)))
            .unwrap_or((0, "0x0".into()));
        let margin =
            check_bounty_compute_margin("task-margin", self.arkhai.sell_bounty_cents.max(100), tot);
        let (m_sub, m_val) = match margin {
            Ok(m) => {
                let tag = pick(m.within_safe_margin, "OK", "Over 60%");
                (m.rationale, format!("{}% {tag}", m.compute_share_pct))
            }
            Err(e) => (e.to_string(), "Invalid".into()),
        };
        let gc = ch(("arkhai-sell-gpu", GPUS, gpu), |a, g| a.sell_gpu = g, cx);
        let hc = ch(("arkhai-sell-hrs", HOURS, hrs), |a, h| a.sell_hours = h, cx);
        let bc = ch(
            ("arkhai-bounty", BOUNTIES, self.arkhai.sell_bounty_cents),
            |a, b| a.sell_bounty_cents = b,
            cx,
        );
        let gn = gpu.as_str();
        let mv = gpu.expected_min_vram_gb();
        let rn = format_usd_cents(rate);
        let tn = format_usd_cents(tot);
        let ch_s = Format::end_truncate(&cap, 22);
        let calc = format!("1 × {gn} ({mv} GB min VRAM) · {rn}/h · {hrs} h = {tn} (cap {ch_s})");
        let st_b = pri(
            "arkhai-sell-stage",
            "Stage Deal",
            s.locked,
            Cmd::StageSell,
            cx,
        );
        let mut r = Rows::new();
        r.sub("SCM Offer & Escrow Calculator", calc, Btn::pair(gc, hc), cx);
        let m_right = Btn::pair(bc, UiSurface::quiet(m_val, cx));
        r.sub(
            "Bounty Compute Margin Guardrail (<= 60%)",
            m_sub,
            m_right,
            cx,
        );
        r.sub(
            "Stage Deal From Offer Terms",
            "Review these terms in Deals before locking funds.",
            st_b,
            cx,
        );
        self.push_seller_rows(&mut r, snap, cx);
        r.finish("arkhai-sell-group", cx)
    }

    fn push_seller_rows(&self, r: &mut Rows, snap: &ArkhaiSnapshot, cx: &mut Cx) {
        let a = &self.arkhai;
        let dom = ch(
            (
                "arkhai-sell-domain",
                SELL_DOMS,
                a.offering == Off::ApiCredits,
            ),
            |a, api| a.offering = pick(api, Off::ApiCredits, Off::Vm),
            cx,
        );
        let md = ch(
            ("arkhai-offering", OFFERINGS, a.offering),
            |a, m| a.offering = m,
            cx,
        );
        let mechs =
            UiSurface::row_wrap().children(MECHS.iter().enumerate().map(|(ix, &(m, lbl))| {
                let id = format!("arkhai-method-{ix}");
                let on = a.sell_mechanisms.contains(&m);
                let cb = move |v: &mut Self, cx: &mut Cx| {
                    let vs = &mut v.arkhai.sell_mechanisms;
                    if vs.contains(&m) {
                        vs.retain(|k| *k != m);
                    } else {
                        vs.push(m);
                    }
                    cx.notify();
                };
                Btn::v_toggle(id, lbl, on, cb, cx)
            }));
        let unav = a.net_slot.busy || !snap.posture.allowed || snap.buyer_identity.is_none();
        let hint = pick(
            snap.buyer_identity.is_none(),
            "Create your Ed25519 ID in Market to publish.",
            "Use a public HTTPS URL and select at least one settlement method.",
        );
        let btns = UiSurface::row_wrap().children(SELLER_ACTS.map(|(op, lbl)| {
            let dis = a.sell_mechanisms.is_empty()
                || a.net_slot.busy
                || (op != "draft" && (unav || pub_url(a.val(In::Sell)).is_none()));
            btn(
                format!("arkhai-seller-{op}"),
                lbl,
                dis,
                Cmd::SellerAct(op),
                cx,
            )
        }));
        r.fld("Publish to", "arkhai-sell-url-in", a.inp(In::Sell), cx);
        r.fld(
            "Optional capacity_source and settlement_options JSON",
            "arkhai-sell-detail-in",
            a.inp(In::Detail),
            cx,
        );
        r.sub(
            "Listing",
            "Select a domain and offering.",
            Btn::pair(dom, md),
            cx,
        );
        r.sub("Settlement", "Select all accepted methods.", mechs, cx);
        r.sub("Publish listing", hint, btns, cx);
        for (ix, l) in snap.seller_listings.iter().enumerate() {
            let mut b =
                UiSurface::row_wrap().child(UiSurface::quiet(format!("{:?}", l.status), cx));
            if l.remote_listing_id.is_some() && matches!(l.status, LSt::Published | LSt::Paused) {
                let tgl = pick(
                    l.status == LSt::Paused,
                    ("resume", "Resume"),
                    ("pause", "Pause"),
                );
                for (op, lbl) in [tgl, ("close", "Close")] {
                    let id = format!("arkhai-listing-{ix}-{op}");
                    b = b.child(btn(id, lbl, unav, Cmd::ManageListing(l.clone(), op), cx));
                }
            }
            r.sub(l.title.clone(), l.target_url.clone(), b, cx);
        }
    }

    fn agents_tab(&self, snap: &ArkhaiSnapshot, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let tn = Format::plural(arkhai_mcp_tool_definitions().len(), "tool", "tools");
        let call = snap.action_graph.available_agent_tools.join(", ");
        let pend = format!("{} pending", snap.pending_proposal_count);
        let mut r = Rows::new();
        r.kv(
            "Arkhai MCP Tools & Action Graph",
            format!("{tn} defined · Callable: {call}"),
            pend,
            cx,
        );
        for blk in &snap.action_graph.blocked_agent_tools {
            let t = format!("Blocked Tool · {}", blk.code);
            let d = format!("{} Next: {}", blk.summary, blk.human_action);
            r.kv(t, d, "Gated", cx);
        }
        if snap.proposals.is_empty() {
            let d = "Agents can propose deals. You decide whether to stage them.";
            r.kv("No Agent Deal Proposals", d, "0 proposals", cx);
        }
        for (ix, prop) in snap.proposals.iter().enumerate() {
            let mcp = pick(prop.is_remote, "Remote MCP", "Local MCP");
            let amt = format_usd_cents(prop.terms.total_cents);
            let rat = Format::end_truncate(&prop.rationale, 48);
            let dl = Format::end_truncate(&prop.terms.reclaim_deadline_utc, 20);
            let sub = format!(
                "From {} ({mcp}) · {amt} · {rat} · deadline {dl}",
                prop.caller_label
            );
            let right = match prop.status {
                ArkhaiProposalStatus::Approved => {
                    UiSurface::quiet("Approved", cx).into_any_element()
                }
                ArkhaiProposalStatus::Rejected => {
                    UiSurface::quiet("Rejected", cx).into_any_element()
                }
                ArkhaiProposalStatus::PendingOwnerApproval => {
                    let rev_id = format!("arkhai-prop-review-{ix}");
                    let rej_id = format!("arkhai-prop-reject-{ix}");
                    let rev = pri(
                        rev_id,
                        "Review & Approve",
                        s.locked,
                        Cmd::ApproveProp(prop.clone()),
                        cx,
                    );
                    let rej = btn(
                        rej_id,
                        "Reject",
                        s.locked,
                        Cmd::RejectProp(prop.proposal_id.clone()),
                        cx,
                    );
                    Btn::pair(rev, rej).into_any_element()
                }
            };
            r.sub(deal_ttl(&prop.terms), sub, right, cx);
        }
        r.finish("arkhai-agents-group", cx)
    }
}
