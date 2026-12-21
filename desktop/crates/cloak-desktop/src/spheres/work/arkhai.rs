//! Arkhai SCM v0.5.0 marketplace, dedicated wallet and owner-reviewed escrow.
use super::panels::{count_metric, ghost_row_action, panel_header, snapshot_prompt};
use super::pick;
use super::schema::{
    ArkhaiSubTab, LiveLoadState, WorkItemRow, WorkProposalDrawer, WorkTabId, arkhai_deal_operation,
    arkhai_evidence_label, arkhai_stage_label, is_arkhai_deal_in_flight,
    parse_canonical_arkhai_quote_line,
};
use super::shell::app_shell::{WorkAsyncSlot, WorkPosture, choice_set, vs};
use super::state::{Cx, WorkWorkbenchView};
use crate::spheres::shared_integration::{plain_sel_row, with_vault_lock};
use crate::state::AppSession;
use chrono::Utc;
use cloak_core::arkhai::identity::{ensure_identity, load_signer, rotate_identity};
use cloak_core::arkhai::registry::clear_live_orderbook_cache;
use cloak_core::arkhai::*;
use cloak_core::arkhai::{
    ScmAgreementStage as Stage, ScmSellerListingStatus as ListingStatus,
    ScmSettlementMechanism as Mechanism,
};
use cloak_core::credentials::{EncryptedCredentialStore, WalletSigningKey as ZeroizingString};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::SecretStore;
use cloak_core::vault::WalletKind;
use cloak_ui_kit::{
    Btn, NoticeTone, act_btn, action_row, banner, btn, btn_pair, capped_input, col, end_truncate,
    grouped_rows, human_plural, kv_sub, metrics_rows, quiet_value, row_sub, row_wrap, v_btn,
    v_choice_strip, v_ghost, v_primary, v_row_btn, v_toggle, wrap_bar,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

type PanelAction = fn(&mut WorkWorkbenchView, &mut Cx);

#[derive(Clone)]
struct ArkhaiDealStageParams {
    reference: String,
    gpu: ArkhaiGpu,
    gpu_count: u32,
    hours: u32,
    hourly_vm_cents: u64,
    fees_cents: u64,
}

struct ArkhaiInputs {
    registry_url: Entity<InputState>,
    quote_text: Entity<InputState>,
    hw_probe: Entity<InputState>,
    storefront_detail: Entity<InputState>,
    seller_url: Entity<InputState>,
}

const MECHANISMS: &[(Mechanism, &str)] = &[
    (Mechanism::AlkahestV1, "Alkahest"),
    (Mechanism::ArkhaiPaymentsV1, "Fiat"),
    (Mechanism::ContactExchangeV1, "Contact Intro"),
];
const HOURS: &[(u32, &str)] = &[(2, "2 h"), (4, "4 h"), (8, "8 h")];
const JOURNAL_IN_USE_MESSAGE: &str =
    "Keep records while transactions, agreements or listings are present.";

pub(crate) struct ArkhaiUiState {
    inputs: Option<ArkhaiInputs>,
    input_subs: Vec<Subscription>,
    registry_url: String,
    quote_text: String,
    hw_probe: String,
    storefront_detail: String,
    seller_url: String,
    net_slot: WorkAsyncSlot,
    wallet_address: Option<String>,
    wallet_status: Option<ArkhaiWalletStatus>,
    wallet_error: Option<String>,
    pending_fulfillment_uid: Option<String>,
    pending_api_tokens: BTreeMap<String, ZeroizingString>,
    contact_reveal: Option<ZeroizingString>,
    mechanism: Mechanism,
    stop_rule: ScmStopRule,
    shape: Option<(u32, u32, u32)>,
    recurring: bool,
    api_credit_quantity: u64,
    offering: ScmOfferingMode,
    sell_mechanisms: Vec<Mechanism>,
    sub_tab: ArkhaiSubTab,
    pub(super) snapshot: LiveLoadState<ArkhaiSnapshot>,
    orderbook: LiveLoadState<LiveOrderbookSnapshot>,
    domain_filter: Option<ScmDomainKind>,
    route: Option<ComputeRouteRecommendation>,
    router_vram_gb: u32,
    router_hours: u32,
    router_private_weights: bool,
    router_dedicated_vm: bool,
    extraction: Option<QuoteExtractionResult>,
    sell_gpu: ArkhaiGpu,
    sell_hours: u32,
    sell_bounty_cents: u64,
    pub(super) confirming_clear_deals: bool,
}

impl Default for ArkhaiUiState {
    fn default() -> Self {
        Self {
            inputs: None,
            input_subs: Vec::new(),
            registry_url: String::new(),
            quote_text: String::new(),
            hw_probe: String::new(),
            storefront_detail: String::new(),
            seller_url: String::new(),
            net_slot: WorkAsyncSlot::default(),
            wallet_address: None,
            wallet_status: None,
            wallet_error: None,
            pending_fulfillment_uid: None,
            pending_api_tokens: BTreeMap::new(),
            contact_reveal: None,
            mechanism: Mechanism::AlkahestV1,
            stop_rule: ScmStopRule::StartedPeriod,
            shape: None,
            recurring: false,
            api_credit_quantity: 100,
            offering: ScmOfferingMode::Vm,
            sell_mechanisms: vec![Mechanism::AlkahestV1],
            sub_tab: ArkhaiSubTab::Market,
            snapshot: LiveLoadState::NotLoaded,
            orderbook: LiveLoadState::NotLoaded,
            domain_filter: None,
            route: None,
            router_vram_gb: 80,
            router_hours: 4,
            router_private_weights: false,
            router_dedicated_vm: false,
            extraction: None,
            sell_gpu: ArkhaiGpu::H200,
            sell_hours: 4,
            sell_bounty_cents: 4_000,
            confirming_clear_deals: false,
        }
    }
}
impl ArkhaiUiState {
    fn clear_inputs(&mut self) {
        self.input_subs.clear();
        self.inputs = None;
        self.registry_url.clear();
        self.seller_url.clear();
        self.hw_probe.clear();
        for text in [&mut self.storefront_detail, &mut self.quote_text] {
            drop(ZeroizingString::new(std::mem::take(text)));
        }
    }

    pub(super) fn cancel_and_clear_ephemeral(&mut self, locked: bool) {
        self.net_slot.cancel();
        self.pending_api_tokens.clear();
        self.contact_reveal = None;
        self.pending_fulfillment_uid = None;
        self.wallet_status = None;
        self.orderbook = LiveLoadState::NotLoaded;
        clear_live_orderbook_cache();
        self.confirming_clear_deals = false;
        self.route = None;
        self.extraction = None;
        self.clear_inputs();
        if locked {
            self.wallet_error = None;
            self.wallet_address = None;
            self.snapshot = LiveLoadState::NotLoaded;
        }
    }
}

struct Network {
    dir: PathBuf,
    profile: SecurityProfile,
    proxy: Option<String>,
}

impl Network {
    fn transport(&self) -> ArkhaiTransport<'_> {
        ArkhaiTransport {
            security_profile: self.profile,
            offline: false,
            tor_socks_proxy: self.proxy.as_deref(),
            allow_loopback_http: false,
        }
    }

    fn signer(&self) -> Result<ScmEd25519Signer, ArkhaiError> {
        load_signer(&self.dir)?.ok_or_else(|| {
            ArkhaiError::coded("identity_required", "Create an Ed25519 ID in Market first.")
        })
    }
}

fn network_error(error: ArkhaiError) -> String {
    // Only display known messages. Storefront errors can contain the request body.
    match error.code() {
        "registry_redirect" => {
            let status = pick(
                error.to_string().contains("HTTP 308"),
                "HTTP 308",
                "Redirect",
            );
            format!(
                "{status} during rollout. Try {DEFAULT_ARKHAI_WEBAPP_LOGIN_URL} or add a v0.5.0 HTTPS registry."
            )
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

fn read_arkhai_wallet_address(dir: &Path) -> Result<Option<String>, String> {
    let path = dir.join("credentials.enc");
    let Some(bytes) = EncryptedCredentialStore::read_sealed_if_present(&path)
        .map_err(|_| "Cannot read saved credentials.")?
    else {
        return Ok(None);
    };
    let store = SecretStore::new(dir);
    // Decoding while a legacy key exists can migrate it and remove the file.
    if cfg!(unix) && store.legacy_local_key_path().try_exists().unwrap_or(true) {
        return Err("Finish migrating the legacy Cloak key before checking the wallet.".into());
    }
    let vault = EncryptedCredentialStore::open_from_bytes(path, store, &bytes)
        .map_err(|_| "Unlock your credential store to check the Arkhai wallet.")?;
    Ok(vault
        .wallet_address_for_kind(WalletKind::Arkhai)
        .map(str::to_owned))
}

fn public_endpoint(raw: &str) -> Option<String> {
    let url = evm::validate_https_endpoint(raw, false).ok()?;
    (url.query().is_none() && url.fragment().is_none())
        .then(|| url.as_str().trim_end_matches('/').to_owned())
}

fn uid(raw: &str) -> Option<&str> {
    let hex = raw.trim().strip_prefix("0x")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(raw.trim())
}

fn gpu_title(reference: &str, count: u32, gpu: ArkhaiGpu) -> String {
    format!("{reference} · {count} × {}", gpu.as_str())
}

fn deal_title(terms: &DealTerms) -> String {
    let title = gpu_title(&terms.reference, terms.gpu_count, terms.gpu);
    format!("{title} ({} h)", terms.hours)
}

fn journal_in_use(snap: &ArkhaiSnapshot) -> bool {
    snap.action_graph.in_flight_tx_count > 0
        || !snap.agreements.is_empty()
        || !snap.seller_listings.is_empty()
}

fn verify_arkhai_live_pin(deal: &AlkahestDeal, lbl: &str) -> Result<(), String> {
    let addr = deal
        .escrow_contract
        .as_deref()
        .or_else(|| deal.network.escrow_contract())
        .unwrap_or("");
    if !deal
        .network
        .escrow_contract()
        .is_some_and(|pin| pin.eq_ignore_ascii_case(addr))
        || deal.arbiter_address.as_ref().is_some_and(|a| {
            !deal
                .network
                .arbiter_address(deal.arbiter_kind)
                .is_some_and(|pin| pin.eq_ignore_ascii_case(a))
        })
    {
        return Err("The escrow or arbiter address changed. Review the deal again.".into());
    }
    verify_arkhai_contract(deal.network.chain_id(), addr, true)
        .map(|_| ())
        .map_err(|e| format!("{lbl} contract pin check refused: {e}"))
}

fn deadline_passed(raw: &str, now: chrono::DateTime<chrono::Utc>) -> Option<bool> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dl| now >= dl.with_timezone(&chrono::Utc))
}

impl WorkWorkbenchView {
    pub(super) fn ensure_arkhai_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.arkhai.inputs.is_some() || self.session.read(cx).locked {
            return;
        }
        let mut input = |ph: &'static str, field: fn(&mut ArkhaiUiState) -> &mut String| {
            let inp = cx.new(|cx| capped_input(w, cx, ph, 4096));
            let sub = cx.subscribe_in(&inp, w, move |view, state, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    *field(&mut view.arkhai) = state.read(cx).value().to_string();
                    cx.notify();
                }
            });
            self.arkhai.input_subs.push(sub);
            inp
        };
        self.arkhai.inputs = Some(ArkhaiInputs {
            registry_url: input(
                "https://your-scm-registry.example (v0.5.0 HTTPS registry)",
                |a| &mut a.registry_url,
            ),
            quote_text: input(
                "Paste raw GPU / compute quotes to scrub & compare locally…",
                |a| &mut a.quote_text,
            ),
            hw_probe: input(
                "Paste nvidia-smi CSV output (e.g. NVIDIA H200, 141 GiB, ECC Enabled)",
                |a| &mut a.hw_probe,
            ),
            storefront_detail: input(
                "Fulfillment UID (0x…), payer account, or contact handle (JSON or key=value)",
                |a| &mut a.storefront_detail,
            ),
            seller_url: input(
                "Target HTTPS registry or storefront URL for publishing listings",
                |a| &mut a.seller_url,
            ),
        });
    }

    fn arkhai_tor_proxy(&self, s: &AppSession) -> Option<String> {
        if s.security_profile == SecurityProfile::AnonCloud {
            self.service.discover_managed_tor_endpoint(s.tor_available)
        } else {
            None
        }
    }

    fn arkhai_posture_sess(&self, s: &AppSession) -> ArkhaiNetworkPosture {
        evaluate_arkhai_network_posture_with_tor(
            s.security_profile,
            s.offline_session_enforced,
            self.arkhai_tor_proxy(s).as_deref(),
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
            let pos = self.arkhai_posture_sess(s);
            self.arkhai.snapshot = match self.data_dir().and_then(|dir| {
                ArkhaiJournal::open(&dir)
                    .and_then(|j| j.snapshot_readonly(pos, Utc::now()))
                    .ok()
            }) {
                Some(snap) => LiveLoadState::Loaded(snap),
                None => LiveLoadState::NotLoaded,
            };
        }
    }

    fn spawn_arkhai_net<
        T: Send + 'static,
        F: Future<Output = Result<T, ArkhaiError>> + Send + 'static,
    >(
        &mut self,
        msg: &'static str,
        cancellable: bool,
        start: impl FnOnce(Network) -> F,
        on_res: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.arkhai.net_slot.busy {
            return self.fail("Wait for the current Arkhai request.", cx);
        }
        let Some(snap) = self.unlocked_snapshot("Unlock Cloak to connect.", cx) else {
            return;
        };
        let expected = WorkPosture::from_snapshot(&snap);
        let session = self.session.read(cx);
        let proxy = self.arkhai_tor_proxy(session);
        let profile = expected.profile;
        let pos =
            evaluate_arkhai_network_posture_with_tor(profile, expected.offline, proxy.as_deref());
        let gen_id = self.arkhai.net_slot.cancel();
        if !pos.allowed
            || (profile == SecurityProfile::AnonCloud
                && (!expected.tor_available || proxy.is_none()))
            || WorkPosture::from_session(session) != expected
            || self.service.is_fixture_mode()
            || self.work_guard(gen_id, pos.via_tor, cx).is_none()
            || self.active_tab != WorkTabId::Arkhai
        {
            return self.fail(
                pos.block_reason
                    .unwrap_or_else(|| "Check your connection settings and refresh Arkhai.".into()),
                cx,
            );
        }
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile unavailable.", cx);
        };
        let work = start(Network {
            dir,
            profile,
            proxy: proxy.clone(),
        });
        let join = self.service.runtime_bridge().handle().spawn(work);
        let slot = &mut self.arkhai.net_slot;
        slot.busy = true;
        // Dropping the UI task must let a submitted broadcast finish writing its journal entry.
        if cancellable {
            let abort = join.abort_handle();
            slot.abort.arm(move || abort.abort());
        }
        slot.task = Some(cx.spawn(async move |weak, cx| {
            let result = join.await;
            let _ = weak.update(cx, |view, cx| {
                if view.arkhai.net_slot.gen_id != gen_id {
                    return;
                }
                view.arkhai.net_slot.finish();
                cx.notify();
                let live = view.session.read(cx);
                if WorkPosture::from_session(live) != expected
                    || view.arkhai_tor_proxy(live) != proxy
                    || !view
                        .service
                        .snapshot()
                        .is_ok_and(|s| WorkPosture::from_snapshot(&s) == expected)
                    || view.active_tab != WorkTabId::Arkhai
                    || view.work_guard(gen_id, pos.via_tor, cx).is_none()
                {
                    return;
                }
                match result {
                    Ok(Ok(value)) => on_res(view, value, cx),
                    Ok(Err(e)) => {
                        // A request ID may have been saved before the connection was lost.
                        view.load_arkhai_snapshot(cx);
                        view.fail(network_error(e), cx);
                    }
                    Err(_) => view.fail("Request interrupted. Check status before retrying.", cx),
                }
            });
        }));
        self.succeed(msg, cx);
    }

    fn edit_arkhai<T>(
        &mut self,
        cx: &mut Cx,
        change: impl FnOnce(&ArkhaiJournal) -> Result<T, ArkhaiError>,
    ) -> Option<T> {
        let journal = self.proposal_journal(cx)?;
        match change(&journal) {
            Ok(value) => {
                self.load_arkhai_snapshot(cx);
                Some(value)
            }
            Err(e) => {
                self.fail(e.to_string(), cx);
                None
            }
        }
    }

    fn set_arkhai_sub_tab(&mut self, tab: ArkhaiSubTab, cx: &mut Cx) {
        if self.arkhai.sub_tab != tab {
            self.arkhai.clear_inputs();
            self.arkhai.contact_reveal = None;
        }
        self.arkhai.sub_tab = tab;
        self.arkhai.confirming_clear_deals = false;
        cx.notify();
    }

    pub(super) fn load_arkhai_snapshot(&mut self, cx: &mut Cx) {
        let session = self.session.read(cx);
        if session.locked {
            return;
        }
        let pos = self.arkhai_posture_sess(session);
        let build = move |dir: &Path, _: &Path| {
            let address = read_arkhai_wallet_address(dir);
            let snap = ArkhaiJournal::open(dir)
                .and_then(|j| j.snapshot_readonly(pos, Utc::now()))
                .map_err(|e| e.to_string())?;
            let n = human_plural(snap.deals.len(), "deal", "deals");
            let m = format!(
                "Loaded Arkhai SCM snapshot ({n}, {} pending approval).",
                snap.pending_proposal_count
            );
            Ok(((snap, address), m))
        };
        self.run_local_load(
            WorkTabId::Arkhai,
            "Arkhai snapshot failed",
            build,
            |t, st| {
                t.arkhai.snapshot = match st {
                    LiveLoadState::Loaded((snap, address)) => {
                        t.arkhai.wallet_error = address.as_ref().err().cloned();
                        let address = address.unwrap_or_default();
                        if t.arkhai.wallet_address != address
                            || t.arkhai
                                .wallet_status
                                .as_ref()
                                .is_some_and(|w| w.network != snap.config.network)
                        {
                            t.arkhai.wallet_status = None;
                        }
                        t.arkhai.wallet_address = address;
                        LiveLoadState::Loaded(snap)
                    }
                    LiveLoadState::Error { reason } => LiveLoadState::Error { reason },
                    LiveLoadState::NotLoaded => LiveLoadState::NotLoaded,
                };
            },
            cx,
        );
    }

    fn update_arkhai_config(
        &mut self,
        net: Option<ArkhaiNetwork>,
        live: Option<bool>,
        cx: &mut Cx,
    ) {
        self.edit_arkhai(cx, |j| j.update_config(net, live, None, None));
    }

    fn ensure_or_rotate_arkhai_identity(&mut self, rotate: bool, cx: &mut Cx) {
        let lk = "Unlock Cloak before managing Arkhai identity.";
        let Some(dir) = self.unlocked_data_dir(lk, cx) else {
            return;
        };
        let result = match rotate {
            true => rotate_identity(&dir).map(|(id, _)| id),
            false => ensure_identity(&dir).map(|(id, _)| id),
        };
        let principal = match result {
            Ok(id) => end_truncate(&id.principal, 34),
            Err(e) => return self.fail(e.to_string(), cx),
        };
        self.load_arkhai_snapshot(cx);
        self.succeed(format!("Arkhai identity ready · {principal}"), cx);
    }

    fn fetch_arkhai_live_listings(&mut self, cx: &mut Cx) {
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let mut entries = snap.config.effective_registries();
        if entries.is_empty() {
            entries.push(ScmRegistryEntry::new(DEFAULT_ARKHAI_REGISTRY_URL))
        }
        let query = ScmDiscoveryQuery {
            domain: self.arkhai.domain_filter,
            default_hours: self.arkhai.router_hours,
            force_refresh: true,
            ..Default::default()
        };
        self.arkhai.orderbook = LiveLoadState::NotLoaded;
        self.spawn_arkhai_net(
            "Fetching listings…",
            true,
            move |net| async move {
                let signer = load_signer(&net.dir)?;
                let ctx = ScmDiscoveryContext {
                    security_profile: net.profile,
                    offline: false,
                    now: Utc::now(),
                    allow_loopback_http: false,
                    read_api_key: None,
                };
                discover_registries_with_tor(
                    &entries,
                    signer.as_ref(),
                    &query,
                    ctx,
                    net.proxy.as_deref(),
                )
                .await
            },
            |view, book, cx| {
                view.arkhai.orderbook = LiveLoadState::Loaded(book);
                view.succeed("Listings updated.", cx);
            },
            cx,
        );
    }

    fn create_arkhai_wallet(&mut self, cx: &mut Cx) {
        let Some(dir) = self.unlocked_data_dir("Unlock Cloak to create a wallet.", cx) else {
            return;
        };
        let result = with_vault_lock(&dir, |p| {
            let mut store = EncryptedCredentialStore::open(p, SecretStore::new(&dir))
                .map_err(|e| e.to_string())?;
            if let Some(address) = store.wallet_address_for_kind(WalletKind::Arkhai) {
                return Ok(address.to_owned());
            }
            store
                .create_wallet(WalletKind::Arkhai, "Arkhai Wallet")
                .map(|w| w.address)
                .map_err(|e| e.to_string())
        });
        let Ok(addr) = result else {
            return self.fail(
                "Could not create the Arkhai wallet. Unlock the credential store.",
                cx,
            );
        };
        self.arkhai.wallet_address = Some(addr);
        self.load_arkhai_snapshot(cx);
        self.succeed(
            "Wallet ready. Your next .cloakvault export includes the wallet and any Ed25519 ID.",
            cx,
        );
    }

    fn check_arkhai_balances(&mut self, cx: &mut Cx) {
        let (Some(addr), Some(snap)) = (
            self.arkhai.wallet_address.clone(),
            self.arkhai.snapshot.loaded(),
        ) else {
            return;
        };
        let (network, rpc) = (snap.config.network, snap.config.custom_rpc_url.clone());
        self.arkhai.wallet_status = None;
        self.spawn_arkhai_net(
            "Checking balances…",
            true,
            move |net| async move {
                fetch_wallet_status_with_tor(network, rpc.as_deref(), &addr, net.transport()).await
            },
            |view, status, cx| {
                if view.arkhai.wallet_address.as_ref() == Some(&status.wallet_address)
                    && view
                        .arkhai
                        .snapshot
                        .loaded()
                        .is_some_and(|s| s.config.network == status.network)
                {
                    view.arkhai.wallet_status = Some(status);
                    view.succeed("Arkhai balances updated.", cx);
                }
            },
            cx,
        );
    }

    fn run_arkhai_route_intent(&mut self, cx: &mut Cx) {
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
        let args = json!({
            "requiredVramGb": self.arkhai.router_vram_gb, "hours": self.arkhai.router_hours,
            "preferPrivateWeights": self.arkhai.router_private_weights,
            "needsDedicatedVm": self.arkhai.router_dedicated_vm,
        });
        // Use the local router with the same managed endpoint as discovery.
        let proxy = self.arkhai_tor_proxy(s);
        let result = dispatch_arkhai_mcp_tool_with_tor(
            &dir,
            "cloak_arkhai_route_intent",
            &args,
            &ctx,
            proxy.as_deref(),
        );
        self.arkhai.route = result.ok().and_then(|v| serde_json::from_value(v).ok());
        match &self.arkhai.route {
            Some(rec) => self.succeed(rec.headline.clone(), cx),
            None => self.fail("Could not compare compute options.", cx),
        }
    }

    fn run_arkhai_extract_quotes(&mut self, cx: &mut Cx) {
        let raw = self.arkhai.quote_text.trim();
        let sample = "seller-alpha: 1x H200 $3.10/hr 4h dedicated fees $0.50\nseller-beta: 1x H100 $2.35/hr 4h fixed-term";
        let input = pick(raw.is_empty(), sample, raw);
        let hours = self.arkhai.router_hours;
        self.arkhai.extraction = None;
        match extract_and_scrub_quotes(input, ArkhaiGpu::H200, 1, hours, Utc::now(), &[], &[]) {
            Ok(res) if !res.injection_flagged && !res.disclosure_blocked => {
                self.arkhai.extraction = Some(res);
                self.succeed("Quotes compared on this device.", cx);
            }
            _ => self.fail(
                "Check the quote format and remove sensitive or suspicious content.",
                cx,
            ),
        }
    }

    fn stage_arkhai_deal(&mut self, p: ArkhaiDealStageParams, cx: &mut Cx) {
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let (net, live) = (snap.config.network, snap.config.live_mode);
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
            arbiter_kind: cloak_core::arkhai::ArbiterKind::HardwareTruthProbe,
            reclaim_deadline_utc: None,
            contract_address: live
                .then(|| net.escrow_contract().map(str::to_string))
                .flatten(),
            chain_id: Some(net.chain_id()),
            live_broadcast: live,
            proposal_source: Some("Cloak Desktop Work".into()),
        };
        if self
            .edit_arkhai(cx, |j| j.create_deal(req, Utc::now()))
            .is_some()
        {
            self.set_arkhai_sub_tab(ArkhaiSubTab::Deals, cx);
            let mode = pick(live, net.label(), "simulation");
            self.succeed(
                format!("Deal staged for {mode}. Review & Lock to continue."),
                cx,
            );
        }
    }

    pub(super) fn arkhai_approval_block(
        &self,
        d: &WorkProposalDrawer,
        s: &AppSession,
    ) -> Option<String> {
        if d.operation_id == "arkhai.approve_agent_proposal.v3"
            || d.clear_sign_lines
                .iter()
                .any(|(k, v)| k == "Mode" && v == "Local Simulation")
        {
            return None;
        }
        if self.arkhai.net_slot.busy {
            return Some("Wait for the current request.".into());
        }
        let pos = self.arkhai_posture_sess(s);
        if !pos.allowed {
            return Some(pos.block_reason.unwrap_or(pos.summary));
        }
        None
    }

    fn arkhai_review(
        &self,
        deal: &AlkahestDeal,
        op: &str,
        s: &AppSession,
    ) -> Result<WorkItemRow, String> {
        let mut row = WorkItemRow::from_arkhai_deal(deal);
        if row.proposal_operation_id.as_deref() != Some(op) || deal.is_ended() {
            return Err("Deal changed. Reconcile and review again.".into());
        }
        if !deal.live_broadcast {
            return Ok(row);
        }
        let now = Utc::now();
        verify_arkhai_live_pin(deal, "Escrow")?;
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
        let address = self
            .arkhai
            .wallet_address
            .as_deref()
            .ok_or("Create the dedicated Arkhai wallet in Market first.")?;
        let notes = &mut row.detail_notes;
        notes.push(("Signing wallet".into(), address.into()));
        let digest =
            cloak_core::jcs::sha256_prefixed_jcs(deal).map_err(|_| "Cannot verify deal terms.")?;
        notes.push(("Deal SHA-256".into(), digest));
        let deadline = deadline_passed(&deal.terms.reclaim_deadline_utc, now)
            .ok_or("Invalid reclaim deadline.")?;
        if op == "arkhai.erc7730_arbitrate.v3" {
            let arbiter = deal
                .network
                .arbiter_address(deal.arbiter_kind)
                .ok_or("Unknown arbiter.")?;
            let fulfillment = self.arkhai.pending_fulfillment_uid.as_deref().and_then(uid)
                .ok_or("Paste 0x fulfillment UID (32 bytes) in the input field above to release escrow.")?;
            let escrow = deal
                .escrow_uid
                .as_deref()
                .and_then(uid)
                .ok_or("Reconcile to find the escrow UID.")?;
            notes.push(("Action".into(), "Approve & Release".into()));
            notes.push(("Arbiter".into(), arbiter.into()));
            notes.push(("Fulfillment UID".into(), fulfillment.into()));
            notes.push(("Escrow UID".into(), escrow.into()));
        } else {
            let reclaim = op == "arkhai.erc7730_reclaim.v3";
            if deadline != reclaim {
                return Err("Check the deadline and reconcile this deal first.".into());
            }
            let dir = self.data_dir().ok_or("Profile unavailable.")?;
            let posture = arkhai_live_policy_snapshot(
                &dir,
                s.security_profile,
                s.offline_session_enforced,
                now,
            )
            .map_err(|_| "Refresh the current privacy settings.")?;
            let action = pick(reclaim, "reclaim", "lock");
            let preview =
                build_arkhai_clear_sign_preview(deal, action, Some(address), &posture, now)
                    .map_err(|e| e.to_string())?;
            for step in preview.steps {
                notes.push((step.step_label, step.contract_address));
                notes.push(("Method".into(), step.method_signature));
                notes.push(("Selector".into(), step.selector_hex));
                notes.push(("Calldata SHA-256".into(), step.calldata_sha256));
                notes.extend(step.fields.into_iter().map(|f| (f.label, f.value)));
            }
        }
        // The shared drawer truncates each value at 44 characters.
        for (label, value) in std::mem::take(notes) {
            let mut chars = value.chars();
            for i in 0.. {
                let part: String = chars.by_ref().take(42).collect();
                if part.is_empty() {
                    break;
                }
                notes.push((pick(i == 0, label.clone(), "continued".into()), part));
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
        self.arkhai.pending_fulfillment_uid = if op == "arkhai.erc7730_arbitrate.v3" {
            uid(&self.arkhai.storefront_detail)
                .or_else(|| deal.fulfillment_uid.as_deref().and_then(uid))
                .map(str::to_owned)
        } else {
            None
        };
        let row = match self.arkhai_review(&deal, op, self.session.read(cx)) {
            Ok(row) => row,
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

    fn open_arkhai_proposal_drawer(&mut self, prop: &AgentDealProposal, cx: &mut Cx) {
        self.open_proposal_for_row(&WorkItemRow::from_arkhai_proposal(prop), cx);
    }

    pub(super) fn execute_arkhai_approved_drawer(&mut self, ds: &WorkProposalDrawer, cx: &mut Cx) {
        let Some(j) = self.proposal_journal(cx) else {
            return;
        };
        let id = &ds.row_id;
        let now = Utc::now();
        if ds.operation_id == "arkhai.approve_agent_proposal.v3" {
            return match j.resolve_proposal(id, true, now) {
                Ok(_) => self.finish_drawer_ok(
                    "Proposal approved.".into(),
                    "Review the staged deal in Deals. No funds locked.".into(),
                    true,
                    cx,
                ),
                Err(e) => self.fail(e.to_string(), cx),
            };
        }
        let Ok(deal) = j.get_deal(id) else {
            return self.fail("Deal unavailable.", cx);
        };
        let review = self.arkhai_review(&deal, &ds.operation_id, self.session.read(cx));
        if !review.is_ok_and(|r| {
            ds.clear_sign_lines.ends_with(&r.detail_notes) && ds.chain_id == r.chain_id
        }) {
            return self.fail("Deal or wallet changed. Open a new review.", cx);
        }
        if !deal.live_broadcast {
            let result = if ds.operation_id == "arkhai.erc7730_lock.v3" {
                let a = if deal.step_a_approved_at_utc.is_none() {
                    j.approve_step_a(id, &deal.terms.approval_digest_a, now)
                } else {
                    Ok(deal)
                };
                a.and_then(|d| j.approve_step_b(id, &d.terms.approval_digest_b, true, false, now))
            } else {
                j.settle_or_reclaim(id, "reclaim", now)
            };
            return match result {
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
        let action = match ds.operation_id.as_str() {
            "arkhai.erc7730_lock.v3" => "Lock",
            "arkhai.erc7730_reclaim.v3" => "Reclaim",
            _ => "Approve & Release",
        };
        let prompt = format!(
            "{action} {} USDC on {}. This sends a live transaction.",
            format_usd_cents(deal.terms.total_cents),
            deal.network.label()
        );
        let ds = ds.clone();
        let auth = self
            .service
            .request_owner_presence_async(prompt, ds.posture.service_generation);
        let slot = &mut self.arkhai.net_slot;
        let gen_id = slot.cancel();
        slot.busy = true;
        slot.task = Some(cx.spawn(async move |weak, cx| {
            let verified = auth
                .recv()
                .await
                .is_ok_and(|res| res.is_ok_and(|p| p.is_verified()));
            let _ = weak.update(cx, |view, cx| {
                if view.arkhai.net_slot.gen_id != gen_id {
                    return;
                }
                view.arkhai.net_slot.finish();
                cx.notify();
                if !verified {
                    return view.fail("Owner confirmation cancelled. Nothing sent.", cx);
                }
                if view.proposal_drawer.as_ref().is_some_and(|d| {
                    d.ack_checked
                        && d.stale_reason.is_none()
                        && d.effect_digest_sha256 == ds.effect_digest_sha256
                        && d.bound_revision == view.fetch_token.revision
                }) && view
                    .service
                    .snapshot()
                    .is_ok_and(|s| WorkPosture::from_snapshot(&s) == ds.posture)
                {
                    let review = view.arkhai_review(&deal, &ds.operation_id, view.session.read(cx));
                    if !review.is_ok_and(|row| ds.clear_sign_lines.ends_with(&row.detail_notes)) {
                        return view.fail("Review changed. Nothing sent.", cx);
                    }
                    view.broadcast_arkhai(deal, ds, verified, cx);
                }
            });
        }));
        cx.notify();
    }

    fn broadcast_arkhai(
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
        let fulfillment = self.arkhai.pending_fulfillment_uid.take();
        self.proposal_drawer = None;
        self.arkhai.wallet_status = None;
        self.spawn_arkhai_net(
            "Sending transaction…",
            false,
            move |net| async move {
                let id = &deal.deal_id;
                let _guard = ArkhaiLiveDealGuard::acquire(&net.dir, id)?;
                let j = ArkhaiJournal::open(&net.dir)?;
                let cfg = j.config()?;
                if j.get_deal(id)? != deal
                    || !cfg.live_mode
                    || cfg.network != deal.network
                    || cfg.custom_rpc_url != rpc
                {
                    return Err(ArkhaiError::coded("deal_changed", "Open a new review."));
                }
                let private_key_hex = with_vault_lock(&net.dir, |p| {
                    let store =
                        EncryptedCredentialStore::open_existing(p, SecretStore::new(&net.dir))
                            .map_err(|e| e.to_string())?;
                    if store.wallet_address_for_kind(WalletKind::Arkhai) != Some(addr.as_str()) {
                        return Err("Wallet changed.".into());
                    }
                    store
                        .wallet_signing_key_for_kind(WalletKind::Arkhai)
                        .ok_or("Missing key.".into())
                })
                .map_err(|_| {
                    ArkhaiError::coded("wallet_unavailable", "Unlock the reviewed wallet.")
                })?;
                let transport = net.transport();
                let (network, custom_rpc, expected_address) =
                    (deal.network, rpc.as_deref(), addr.as_str());
                let t = &deal.terms;
                let arbiter_kind = deal.arbiter_kind;
                let now = Utc::now();
                let escrow_uid = deal.escrow_uid.as_deref().unwrap_or_default();
                let updated = match ds.operation_id.as_str() {
                    "arkhai.erc7730_lock.v3" => {
                        if deal.step_a_approved_at_utc.is_none() {
                            j.approve_step_a(id, &t.approval_digest_a, now)?;
                        }
                        let (_, amount_micro_usd, expiration_unix) =
                            j.validate_live_lock_ready(id, &t.approval_digest_b, verified, now)?;
                        let demand = evm::build_demand_commitment_bytes(
                            id,
                            &t.approval_digest_a,
                            &t.approval_digest_b,
                            arbiter_kind,
                            &addr,
                        )?;
                        let out = broadcast_create_escrow_with_tor(LiveEscrowBroadcastRequest {
                            network,
                            custom_rpc,
                            private_key_hex,
                            expected_address,
                            arbiter_kind,
                            demand_bytes: &demand,
                            amount_micro_usd,
                            expiration_unix,
                            transport,
                        })
                        .await?;
                        j.record_live_escrow_outcome(id, &out, Utc::now())?
                    }
                    "arkhai.erc7730_reclaim.v3" => {
                        if deadline_passed(&t.reclaim_deadline_utc, now) != Some(true)
                            || uid(escrow_uid).is_none()
                        {
                            return Err(ArkhaiError::coded(
                                "invalid_transition",
                                "Check deadline and escrow UID.",
                            ));
                        }
                        let out = broadcast_reclaim_escrow_with_tor(LiveReclaimBroadcastRequest {
                            network,
                            custom_rpc,
                            private_key_hex,
                            expected_address,
                            escrow_uid,
                            transport,
                        })
                        .await?;
                        j.record_live_reclaim_outcome(id, &out)?
                    }
                    "arkhai.erc7730_arbitrate.v3" => {
                        let fulfillment_uid = fulfillment
                            .as_deref()
                            .and_then(uid)
                            .ok_or_else(|| ArkhaiError::coded("invalid_input", "Missing UID."))?;
                        let demand = build_raw_demand_commitment_bytes(
                            id,
                            &t.approval_digest_a,
                            &t.approval_digest_b,
                        );
                        let out = broadcast_arbiter_release_with_tor(LiveArbiterReleaseRequest {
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
                        })
                        .await?;
                        j.record_live_arbiter_outcome(id, fulfillment_uid, &out, Utc::now())?
                    }
                    _ => return Err(ArkhaiError::coded("invalid_input", "Unknown action.")),
                };
                let tx = match ds.operation_id.as_str() {
                    "arkhai.erc7730_arbitrate.v3" => updated.arbiter_tx_hash,
                    "arkhai.erc7730_reclaim.v3" => updated.reclaim_tx_hash,
                    _ => updated.escrow_tx_hash.or(updated.approve_tx_hash),
                };
                Ok(format!(
                    "{} · {} · escrow UID {}",
                    updated.broadcast_status.unwrap_or_default(),
                    tx.unwrap_or_default(),
                    updated.escrow_uid.as_deref().unwrap_or("unavailable")
                ))
            },
            |view, notice, cx| {
                view.load_arkhai_snapshot(cx);
                view.succeed(notice, cx);
            },
            cx,
        );
    }

    pub(super) fn reconcile_arkhai_deals(&mut self, cx: &mut Cx) {
        if self.arkhai.net_slot.busy {
            return self.fail("Wait for the current request.", cx);
        }
        let Some(j) = self.proposal_journal(cx) else {
            return;
        };
        let Ok((changes, pending)) = j
            .reconcile(Utc::now())
            .and_then(|count| Ok((count, j.list_in_flight_live_deals()?)))
        else {
            return self.fail("Could not reconcile local deals.", cx);
        };
        self.load_arkhai_snapshot(cx);
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return;
        };
        let summary = format!(
            "{} reclaimable · {changes} deadline changes · {} pending proposals",
            snap.reclaimable_deal_count, snap.pending_proposal_count
        );
        if pending.is_empty() {
            return self.succeed(summary, cx);
        }
        if !self.arkhai_posture_sess(self.session.read(cx)).allowed {
            return self.succeed(
                format!(
                    "{summary} · {} transactions waiting for a connection.",
                    pending.len()
                ),
                cx,
            );
        }
        let cfg = snap.config.clone();
        self.spawn_arkhai_net(
            "Checking transaction receipts…",
            true,
            move |net| async move {
                let mut results = Vec::new();
                for d in pending {
                    let hash = if d.broadcast_status.as_deref() == Some("arbiterPending") {
                        d.arbiter_tx_hash.as_ref()
                    } else {
                        d.reclaim_tx_hash
                            .as_ref()
                            .or(d.escrow_tx_hash.as_ref())
                            .or(d.approve_tx_hash.as_ref())
                    };
                    let rpc = cfg
                        .custom_rpc_url
                        .as_deref()
                        .filter(|_| cfg.network == d.network);
                    if let Some(tx) = hash {
                        let res =
                            reconcile_onchain_tx_with_tor(d.network, rpc, tx, net.transport())
                                .await;
                        results.push((d, res));
                    }
                }
                Ok(results)
            },
            move |view, results, cx| {
                let (mut confirmed, mut pending, mut reverted, mut errors) = (0, 0, 0, 0);
                for (deal, result) in results {
                    let id = &deal.deal_id;
                    let Ok(receipt) = result else {
                        errors += 1;
                        continue;
                    };
                    if !j.get_deal(id).is_ok_and(|current| current == deal)
                        || j.apply_onchain_reconcile_at(id, &receipt, Utc::now())
                            .is_err()
                    {
                        errors += 1;
                        continue;
                    }
                    match receipt.status.as_str() {
                        "confirmed" => confirmed += 1,
                        "reverted" => reverted += 1,
                        _ => pending += 1,
                    }
                }
                view.load_arkhai_snapshot(cx);
                let counts = format!("{confirmed} confirmed · {pending} pending");
                let counts = format!("{counts} · {reverted} reverted · {errors} errors");
                view.succeed(format!("{summary} · {counts}"), cx);
            },
            cx,
        );
    }

    fn verify_arkhai_deal_hardware(&mut self, id: &str, cx: &mut Cx) {
        let raw = self.arkhai.hw_probe.trim();
        if raw.is_empty() {
            return self.fail(
                "Paste one nvidia-smi CSV row per GPU above. Separate rows with semicolons.",
                cx,
            );
        }
        let probe = HardwareProbeInput {
            raw_text: Some(raw.replace(';', "\n")),
            ..Default::default()
        };
        if let Some(deal) =
            self.edit_arkhai(cx, |j| j.record_hardware_probe(id, &probe, Utc::now()))
        {
            let passed = deal.hardware_report.is_some_and(|r| r.passed);
            self.succeed(
                pick(
                    passed,
                    "Hardware matches.",
                    "Hardware mismatch. Review the dispute.",
                ),
                cx,
            );
        }
    }

    fn inspect_arkhai_deal_plan(&mut self, deal: &AlkahestDeal, cx: &mut Cx) {
        let pos = self.arkhai_posture_sess(self.session.read(cx));
        let node = build_ephemeral_node_spec(deal, "Qwen/Qwen3-32B-FP8", "vllm", &pos);
        let note = build_shielded_funding_plan(deal)
            .map(|p| format!("{} · {}", p.privacy_rail, p.ephemeral_buyer_note))
            .unwrap_or_else(|e| e.to_string());
        self.succeed(
            format!(
                "{}: {} ({}) · {note}",
                deal.deal_id, node.engine, node.transport
            ),
            cx,
        );
    }

    fn arm_clear_arkhai_deals(&mut self, armed: bool, cx: &mut Cx) {
        self.arkhai.confirming_clear_deals = armed;
        cx.notify();
    }

    fn confirm_clear_arkhai_deals(&mut self, cx: &mut Cx) {
        if !self.arkhai.confirming_clear_deals {
            return;
        }
        self.arkhai.confirming_clear_deals = false;
        let pos = self.arkhai_posture_sess(self.session.read(cx));
        let cleared = self.edit_arkhai(cx, |j| {
            let live = j.snapshot_readonly(pos, Utc::now())?;
            if journal_in_use(&live) {
                return Err(ArkhaiError::coded("in_use", JOURNAL_IN_USE_MESSAGE));
            }
            j.clear_journal()
        });
        if cleared.is_some() {
            clear_live_orderbook_cache();
            self.arkhai.orderbook = LiveLoadState::NotLoaded;
            self.succeed("Cleared local Arkhai deals and proposals.", cx);
        }
    }

    pub(super) fn render_arkhai_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let pos = self.arkhai_posture_sess(s);
        let top = panel_header("Arkhai SCM", pos.block_reason.unwrap_or(pos.summary), cx);
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            return snapshot_prompt(
                top,
                &self.arkhai.snapshot,
                ("arkhai", "Could not read Arkhai records"),
                (
                    "Local deals and listings",
                    "Read saved terms, wallet address and proposals without connecting.",
                ),
                (None, None),
                Self::load_arkhai_snapshot,
                cx,
            );
        };
        let Some(inputs) = &self.arkhai.inputs else {
            return top;
        };
        let body = match self.arkhai.sub_tab {
            ArkhaiSubTab::Market => self.render_arkhai_market_tab(snap, inputs, s, cx),
            ArkhaiSubTab::Deals => self.render_arkhai_deals_tab(snap, inputs, s, cx),
            ArkhaiSubTab::Sell => self.render_arkhai_sell_tab(snap, inputs, s, cx),
            ArkhaiSubTab::Agents => self.render_arkhai_agents_tab(snap, s, cx),
        };
        let set_lm = |t: &mut Self, lm, cx: &mut Cx| t.update_arkhai_config(None, Some(lm), cx);
        let set_net = |t: &mut Self, n, cx: &mut Cx| t.update_arkhai_config(Some(n), None, cx);
        let modes = &[(false, "Sim"), (true, "Live")];
        let bar = wrap_bar()
            .gap_1p5()
            .child(choice_set(
                "arkhai-subtab",
                ArkhaiSubTab::ITEMS,
                self.arkhai.sub_tab,
                Self::set_arkhai_sub_tab,
                cx,
            ))
            .child(choice_set(
                "arkhai-mode",
                modes,
                snap.config.live_mode,
                set_lm,
                cx,
            ))
            .child(v_ghost(
                "arkhai-load-snapshot",
                "Refresh",
                Self::load_arkhai_snapshot,
                cx,
            ))
            .child(v_btn(
                "arkhai-batch-reconcile",
                "Reconcile",
                Btn::Ghost,
                s.locked || self.arkhai.net_slot.busy,
                Self::batch_reconcile_active_tab,
                cx,
            ));
        let nets = [
            (ArkhaiNetwork::EthereumMainnet, "Ethereum (1)"),
            (ArkhaiNetwork::BaseSepolia, "Base Sepolia"),
            (ArkhaiNetwork::BaseMainnet, "Base RO"),
        ];
        let m = [
            count_metric(
                "Active Escrows",
                snap.active_deal_count,
                format!("{} tracked", snap.deals.len()),
            ),
            count_metric(
                "Reclaimable",
                snap.reclaimable_deal_count,
                format!(
                    "{} pending transactions",
                    snap.action_graph.in_flight_tx_count
                ),
            ),
            count_metric(
                "Agent Proposals",
                snap.pending_proposal_count,
                "Awaiting review",
            ),
        ];
        let mode = if snap.config.live_mode {
            "Live escrow requires system confirmation."
        } else {
            "Sim applies only to staged escrow."
        };
        let networks = choice_set("arkhai-net", &nets, snap.config.network, set_net, cx);
        top.child(bar)
            .child(networks)
            .child(quiet_value(
                format!("{mode} Storefront actions use the selected service."),
                cx,
            ))
            .child(body)
            .child(metrics_rows(m, cx))
    }

    fn render_arkhai_market_tab(
        &self,
        snap: &ArkhaiSnapshot,
        inputs: &ArkhaiInputs,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let (sub, bid, blbl, rotate) = if let Some(id) = &snap.buyer_identity {
            let principal = end_truncate(&id.principal, 34);
            let sub = format!("{principal} · No chain wallet needed for SCM v0.5.0");
            (sub, "arkhai-rotate-id", "Rotate ID", true)
        } else {
            let login = DEFAULT_ARKHAI_WEBAPP_LOGIN_URL;
            let sub = format!("Create an ID to negotiate or publish · {login}");
            (sub, "arkhai-create-id", "Create Ed25519 ID", false)
        };
        let a = &self.arkhai;
        let locked_or_busy = s.locked || a.net_slot.busy;
        let blocked = locked_or_busy || !snap.posture.allowed;
        let cb = cx.listener(move |t, _, _, cx| t.ensure_or_rotate_arkhai_identity(rotate, cx));
        let action = ghost_row_action(bid, blbl, locked_or_busy);
        let mut rows = vec![action_row("Marketplace Identity", sub, action, cb, cx)];
        let title = "Dedicated Arkhai Wallet";
        if let Some(error) = &a.wallet_error {
            rows.push(kv_sub(title, error.clone(), "Unavailable", cx));
        } else if let Some(addr) = &a.wallet_address {
            let status = a.wallet_status.as_ref().map_or_else(
                || snap.config.network.label().to_owned(),
                |w| {
                    format!(
                        "Gas {} · {} · USDC allowance {}",
                        w.eth_balance_display, w.usdc_balance_display, w.usdc_allowance_display
                    )
                },
            );
            rows.push(plain_sel_row("arkhai-address", title, addr.clone(), cx));
            let check = ghost_row_action("arkhai-balances", "Check Balances", blocked);
            rows.push(v_row_btn(
                "ETH and USDC",
                status,
                check,
                Self::check_arkhai_balances,
                cx,
            ));
        } else {
            let create = ghost_row_action("arkhai-wallet", "Create Arkhai Wallet", s.locked);
            rows.push(v_row_btn(
                title,
                "Needed for live escrow.",
                create,
                Self::create_arkhai_wallet,
                cx,
            ));
        }
        rows.push(field("Registry URL", &inputs.registry_url, cx));
        let regs = snap.config.effective_registries();
        let book_s = match &a.orderbook {
            LiveLoadState::NotLoaded if regs.is_empty() => DEFAULT_ARKHAI_REGISTRY_URL.into(),
            LiveLoadState::NotLoaded => human_plural(regs.len(), "registry", "registries"),
            LiveLoadState::Error { reason } => format!("Orderbook error: {reason}"),
            LiveLoadState::Loaded(b) => {
                let n = b.catalog_entries.len().max(b.listings.len());
                let listings = human_plural(n, "listing", "listings");
                let sources = human_plural(b.descriptors.len().max(1), "registry", "registries");
                let version = pick(b.protocol_version == 3, " · v3", "");
                let di = human_plural(b.dropped_injection_count, "injection", "injections");
                let sc = human_plural(b.scrubbed_secret_count, "secret", "secrets");
                format!("{listings} from {sources}{version} (dropped {di}, scrubbed {sc}).")
            }
        };
        let fl = "Fetch Live Listings";
        let domains = [
            (None, "All"),
            (Some(ScmDomainKind::Compute), "Compute"),
            (Some(ScmDomainKind::ApiCredits), "API Credits"),
        ];
        let filter = a.domain_filter;
        let strip = preference(
            "arkhai-domain",
            &domains,
            filter,
            |a, domain| a.domain_filter = domain,
            cx,
        );
        let cb = cx.listener(|t, _, _, cx| {
            let raw = t.arkhai.registry_url.trim();
            let Some(url) = public_endpoint(pick(raw.is_empty(), DEFAULT_ARKHAI_REGISTRY_URL, raw))
            else {
                return t.fail("Enter a public HTTPS registry URL.", cx);
            };
            if t.arkhai
                .snapshot
                .loaded()
                .is_some_and(|s| s.config.effective_registries().iter().any(|r| r.url == url))
            {
                return t.fail("Registry already saved. Enter another HTTPS URL.", cx);
            }
            t.edit_arkhai(cx, |j| j.upsert_registry(ScmRegistryEntry::new(&url)));
            t.arkhai.orderbook = LiveLoadState::NotLoaded;
        });
        let add_id = "arkhai-save-default-registry";
        let add = btn(add_id, "Add Registry", Btn::Ghost, locked_or_busy, cb);
        let fetch = Self::fetch_arkhai_live_listings;
        let live = v_primary("arkhai-fetch-listings", fl, blocked, fetch, cx);
        let book_acts = row_wrap().child(strip).child(add).child(live);
        rows.push(row_sub("Live SCM Orderbook", book_s, book_acts, cx));
        for (rx, reg) in regs.iter().enumerate() {
            let title = reg.label.as_ref().unwrap_or(&reg.url).clone();
            let schema = reg.schema_id.as_deref().unwrap_or("any domain");
            let pin = pick(reg.pinned_principals.is_empty(), "unpinned", "v3 pinned");
            let url = reg.url.clone();
            let cb = cx.listener(move |t, _, _, cx| {
                t.edit_arkhai(cx, |j| j.remove_registry(&url));
                t.arkhai.orderbook = LiveLoadState::NotLoaded;
            });
            let id = format!("arkhai-remove-reg-{rx}");
            let action = (id, "Remove", Btn::Ghost, locked_or_busy);
            let detail = format!("{schema} · {pin}");
            rows.push(action_row(title, detail, action, cb, cx));
        }
        rows.extend(self.render_market_options(inputs, cx));
        let stage_button = |id: String, terms: ArkhaiDealStageParams, cx: &mut Cx| {
            v_btn(
                id,
                "Stage Deal",
                Btn::Ghost,
                s.locked,
                move |v, cx| v.stage_arkhai_deal(terms.clone(), cx),
                cx,
            )
        };
        if let Some(book) = a.orderbook.loaded() {
            for error in &book.registry_errors {
                rows.push(kv_sub("Registry", error.clone(), "Check URL", cx));
            }
            for (ix, e) in book.catalog_entries.iter().enumerate() {
                if filter.is_some_and(|domain| domain != e.domain_kind) {
                    continue;
                }
                let api = e.domain_kind == ScmDomainKind::ApiCredits;
                let title = if api {
                    e.api_service_name
                        .clone()
                        .unwrap_or_else(|| e.reference.clone())
                } else {
                    format!(
                        "{} · {}",
                        e.reference,
                        e.gpu_model.as_ref().map_or_else(
                            || "CPU-only".into(),
                            |m| format!("{} × {m}", e.gpu_count)
                        )
                    )
                };
                let price = e
                    .asking_rate_display
                    .clone()
                    .or_else(|| {
                        e.hourly_vm_cents
                            .map(|v| format!("{}/h", format_usd_cents(v)))
                    })
                    .unwrap_or_else(|| "Ask for price".into());
                let url = e
                    .storefront_url
                    .as_deref()
                    .unwrap_or("Enter a storefront URL above");
                let detail = format!(
                    "{} · {} · {price} · {} · {url}",
                    offering_name(e.offering_mode),
                    e.region.as_deref().unwrap_or("global"),
                    e.settlement_mechanisms.join(", ")
                );
                let mut actions = row_wrap();
                if api || e.storefront_url.is_some() {
                    let entry = e.clone();
                    let label = pick(api, "Buy Credits", "Negotiate");
                    let dis = blocked || snap.buyer_identity.is_none();
                    actions = actions.child(v_primary(
                        format!("arkhai-offer-{ix}"),
                        label,
                        dis,
                        move |v, cx| v.negotiate_arkhai_catalog_entry(&entry, cx),
                        cx,
                    ));
                }
                if !api
                    && let (Some(gpu), Some(hourly_vm_cents)) = (e.gpu_tier, e.hourly_vm_cents)
                    && e.gpu_count > 0
                {
                    let p = ArkhaiDealStageParams {
                        reference: e.reference.clone(),
                        gpu,
                        gpu_count: e.gpu_count,
                        hours: a.router_hours.min(e.max_hours.max(1)),
                        hourly_vm_cents,
                        fees_cents: e.fees_cents,
                    };
                    let id = format!("arkhai-stage-listing-{ix}");
                    actions = actions.child(stage_button(id, p, cx));
                }
                rows.push(row_sub(title, detail, actions, cx));
            }
        }
        let vrams = &[(24u32, "24 GB"), (80, "80 GB"), (141, "141 GB")];
        let set_v = |t: &mut Self, v, cx: &mut Cx| {
            t.arkhai.router_vram_gb = v;
            t.run_arkhai_route_intent(cx);
        };
        let tgl_pw: PanelAction = |t, cx| {
            t.arkhai.router_private_weights = !t.arkhai.router_private_weights;
            t.run_arkhai_route_intent(cx);
        };
        let tgl_vm: PanelAction = |t, cx| {
            t.arkhai.router_dedicated_vm = !t.arkhai.router_dedicated_vm;
            t.run_arkhai_route_intent(cx);
        };
        let private = a.router_private_weights;
        let dedicated = a.router_dedicated_vm;
        let (vr, hr) = (a.router_vram_gb, a.router_hours);
        let options = [
            ("arkhai-router-private", "Private Weights", private, tgl_pw),
            ("arkhai-router-dedicated", "Dedicated VM", dedicated, tgl_vm),
        ];
        let r_acts = row_wrap()
            .child(choice_set("arkhai-vram", vrams, vr, set_v, cx))
            .children(
                options.map(|(id, label, active, change)| v_toggle(id, label, active, change, cx)),
            )
            .child(v_primary(
                "arkhai-run-router",
                "Route Intent",
                false,
                Self::run_arkhai_route_intent,
                cx,
            ));
        let q_sub = a.extraction.as_ref().map_or_else(
            || "Leave empty to try sample quotes. Quotes stay on this device.".into(),
            |ex| {
                let n = human_plural(ex.rows.len(), "quote", "quotes");
                let inj = pick(ex.injection_flagged, "Flagged", "Clean");
                format!(
                    "{n} extracted · {} scrubbed · injection: {inj}",
                    human_plural(ex.scrubbed_count, "secret", "secrets")
                )
            },
        );
        let pw = pick(private, "On", "Off");
        let vm = pick(dedicated, "On", "Off");
        let r_sub = format!("{vr} GB VRAM · {hr} h · Private weights: {pw} · Dedicated VM: {vm}");
        let ex_b = ghost_row_action("arkhai-extract-quotes", "Scrub & Extract", false);
        rows.push(row_sub("Compare compute options", r_sub, r_acts, cx));
        rows.push(field("Compute quotes", &inputs.quote_text, cx));
        rows.push(v_row_btn(
            "Compare quotes locally",
            q_sub,
            ex_b,
            Self::run_arkhai_extract_quotes,
            cx,
        ));
        if let Some(rec) = &a.route {
            let t = format!("Recommended: {}", rec.headline);
            rows.push(kv_sub(
                t,
                rec.rationale.clone(),
                format!("{} rails", rec.rails.len()),
                cx,
            ));
            for c in &rec.rails {
                let d = c
                    .block_reason
                    .clone()
                    .unwrap_or_else(|| format!("{} · {}", c.privacy_posture, c.summary));
                let t = format!("{}{}", c.title, pick(c.recommended, " ★", ""));
                rows.push(kv_sub(t, d, pick(c.eligible, "Eligible", "Blocked"), cx));
            }
        }
        if let Some(ex) = &a.extraction {
            let fb = hr.max(1);
            for (ix, q) in ex.rows.iter().enumerate() {
                let (cnt, hrs, rate, fees) = parse_canonical_arkhai_quote_line(&q.canonical_line)
                    .unwrap_or_else(|| (1, fb, (q.total_cents / u64::from(fb)).max(1), 0));
                let p = ArkhaiDealStageParams {
                    reference: q.reference.clone(),
                    gpu: q.gpu,
                    gpu_count: cnt,
                    hours: hrs,
                    hourly_vm_cents: rate,
                    fees_cents: fees,
                };
                let sub = end_truncate(&q.canonical_line, 72);
                let title = gpu_title(&p.reference, p.gpu_count, p.gpu);
                let stage = stage_button(format!("arkhai-stage-quote-{ix}"), p, cx);
                rows.push(row_sub(title, sub, stage, cx));
            }
        }
        for pin in &snap.contracts {
            let ro = verify_arkhai_contract(pin.chain_id, &pin.address, false).is_ok();
            let rw = verify_arkhai_contract(pin.chain_id, &pin.address, true).is_ok();
            let b = if ro && rw {
                "Verified R/W"
            } else {
                pick(ro, "Verified RO", "Unpinned")
            };
            let t = format!("{} (chain {})", pin.name, pin.chain_id);
            let d = format!(
                "{} · {}",
                end_truncate(&pin.address, 44),
                arkhai_evidence_label(pin.evidence_state)
            );
            rows.push(kv_sub(t, d, b, cx));
        }
        grouped_rows("arkhai-market-group", rows, cx).into_any_element()
    }

    fn render_arkhai_deals_tab(
        &self,
        snap: &ArkhaiSnapshot,
        inputs: &ArkhaiInputs,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let mut rows = vec![
            field(
                "Fulfillment UID, settlement escrow UID or contact details",
                &inputs.storefront_detail,
                cx,
            ),
            field("Hardware check", &inputs.hw_probe, cx),
        ];
        if let Some(reveal) = &self.arkhai.contact_reveal {
            rows.push(
                banner(
                    NoticeTone::InfoBlue,
                    "Counterparty contact · session only",
                    reveal.as_str().to_owned(),
                    cx,
                )
                .into_any_element(),
            );
        }
        if snap.deals.is_empty() {
            let d = "Stage a deal from Market, Sell, or an Agent proposal to inspect ERC-7730 lock/reclaim.";
            rows.push(kv_sub("No Arkhai Escrows Tracked", d, "0 deals", cx));
        }
        let now = Utc::now();
        let locked_or_busy = s.locked || self.arkhai.net_slot.busy;
        for (ix, deal) in snap.deals.iter().enumerate() {
            let busy = locked_or_busy || is_arkhai_deal_in_flight(deal) || deal.is_ended();
            let offline = deal.live_broadcast
                && (!snap.posture.allowed
                    || self.arkhai.wallet_address.is_none()
                    || !snap.config.live_mode
                    || snap.config.network != deal.network);
            let past = deadline_passed(&deal.terms.reclaim_deadline_utc, now);
            let mut buttons = row_wrap();
            if let Some(op) = arkhai_deal_operation(deal) {
                let (label, disabled) = match op {
                    "arkhai.erc7730_lock.v3" => ("Review & Lock", past != Some(false)),
                    "arkhai.erc7730_reclaim.v3" => (
                        "Review & Reclaim",
                        deal.live_broadcast && past != Some(true),
                    ),
                    _ => ("Release Escrow", false),
                };
                let id = deal.deal_id.clone();
                buttons = buttons.child(v_primary(
                    format!("arkhai-deal-review-{ix}"),
                    label,
                    busy || offline || disabled,
                    move |v, cx| v.open_arkhai_deal_drawer(&id, op, cx),
                    cx,
                ));
            }
            let id = deal.deal_id.clone();
            match deal.stage {
                AlkahestStage::Demand
                    if deal.approve_tx_hash.is_none()
                        && deal.escrow_tx_hash.is_none()
                        && deal.escrow_uid.is_none() =>
                {
                    buttons = buttons.child(v_btn(
                        format!("arkhai-deal-dismiss-{ix}"),
                        "Dismiss",
                        Btn::Ghost,
                        busy,
                        move |v, cx| {
                            v.edit_arkhai(cx, |j| j.dismiss_deal(&id));
                        },
                        cx,
                    ));
                }
                AlkahestStage::EscrowLocked
                | AlkahestStage::ArbiterCheck
                | AlkahestStage::Disputed => {
                    buttons = buttons.child(v_primary(
                        format!("arkhai-deal-hw-{ix}"),
                        "Verify Hardware",
                        busy || (deal.live_broadcast && deal.escrow_uid.is_none()),
                        move |v, cx| v.verify_arkhai_deal_hardware(&id, cx),
                        cx,
                    ));
                }
                AlkahestStage::Fulfilled if !deal.live_broadcast => {
                    buttons = buttons.child(v_primary(
                        format!("arkhai-deal-settle-{ix}"),
                        "Settle Sim",
                        busy,
                        move |v, cx| {
                            v.edit_arkhai(cx, |j| j.settle_or_reclaim(&id, "settle", Utc::now()));
                        },
                        cx,
                    ));
                }
                _ => {}
            }
            let plan = deal.clone();
            buttons = buttons.child(v_ghost(
                format!("arkhai-deal-plan-{ix}"),
                "Node / Funding Plan",
                move |v, cx| v.inspect_arkhai_deal_plan(&plan, cx),
                cx,
            ));
            let st = arkhai_stage_label(deal.stage);
            let amt = format_usd_cents(deal.terms.total_cents);
            let md = pick(deal.live_broadcast, "Live", "Sim");
            let dl = end_truncate(&deal.terms.reclaim_deadline_utc, 20);
            let outcome = match deal.settlement_outcome {
                Some(AlkahestSettlementOutcome::ManualRequired) => " · Manual review (open)",
                Some(AlkahestSettlementOutcome::Collected) => " · Collected (open)",
                Some(AlkahestSettlementOutcome::Expired) => " · Ended: expired",
                Some(AlkahestSettlementOutcome::Reclaimed) => " · Ended: reclaimed",
                Some(AlkahestSettlementOutcome::Failed) => " · Ended: failed",
                None => "",
            };
            let net = deal.network.label();
            let mut sub = format!("{st} · {amt} ({md}) · {net} · deadline {dl}{outcome}");
            if let Some(status) = &deal.broadcast_status {
                sub.push_str(&format!(" · {status}"))
            }
            if offline {
                sub.push_str(" · Select Live, the matching network and an available Arkhai wallet.")
            }
            if let Some(uid) = &deal.escrow_uid {
                rows.push(plain_sel_row(
                    format!("arkhai-uid-{ix}"),
                    "Escrow UID",
                    uid.clone(),
                    cx,
                ));
            }
            rows.push(row_sub(deal_title(&deal.terms), sub, buttons, cx));
        }
        for (ix, ag) in snap.agreements.iter().enumerate() {
            rows.push(self.agreement_row(ix, ag, snap, cx));
        }
        let clear_disabled = locked_or_busy
            || journal_in_use(snap)
            || (snap.deals.is_empty() && snap.proposals.is_empty());
        if self.arkhai.confirming_clear_deals {
            let on_cancel = cx.listener(|t, _, _, cx| t.arm_clear_arkhai_deals(false, cx));
            let cancel = act_btn("arkhai-clear-deals-cancel", "Cancel", Btn::Ghost, on_cancel);
            let confirm = v_primary(
                "arkhai-clear-deals-confirm",
                "Confirm Clear",
                clear_disabled,
                Self::confirm_clear_arkhai_deals,
                cx,
            );
            let sub =
                "Removes local deal and proposal history. This cannot undo a live transaction.";
            rows.push(row_sub(
                "Confirm Clear Local Arkhai Journal",
                sub,
                btn_pair(cancel, confirm),
                cx,
            ));
        } else {
            let cb = cx.listener(|t, _, _, cx| t.arm_clear_arkhai_deals(true, cx));
            let action = ghost_row_action(
                "arkhai-clear-deals-arm",
                "Clear Local Deals",
                clear_disabled,
            );
            rows.push(action_row(
                "Clear Local Arkhai Journal",
                JOURNAL_IN_USE_MESSAGE,
                action,
                cb,
                cx,
            ));
        }
        grouped_rows("arkhai-deals-group", rows, cx).into_any_element()
    }

    fn render_arkhai_sell_tab(
        &self,
        snap: &ArkhaiSnapshot,
        inputs: &ArkhaiInputs,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let (gpu, hrs) = (self.arkhai.sell_gpu, self.arkhai.sell_hours.max(1));
        let rate = gpu.reference_hourly_cents_per_gpu();
        let (tot, cap_hex) = checked_escrow_total_cents(rate, u64::from(hrs), 0)
            .map(|(t, b)| (t, cloak_core::arkhai::be32_to_hex(&b)))
            .unwrap_or((0, "0x0".into()));
        let margin =
            check_bounty_compute_margin("task-margin", self.arkhai.sell_bounty_cents.max(100), tot);
        let (m_sub, m_val) = match margin {
            Ok(m) => {
                let label = pick(m.within_safe_margin, "OK", "Over 60%");
                (m.rationale, format!("{}% {label}", m.compute_share_pct))
            }
            Err(e) => (e.to_string(), "Invalid".into()),
        };
        let gpus = [
            ArkhaiGpu::A100,
            ArkhaiGpu::H100,
            ArkhaiGpu::H200,
            ArkhaiGpu::B200,
        ]
        .map(|gpu| (gpu, gpu.as_str()));
        let bounties = &[(2_500u64, "$25"), (4_000, "$40"), (10_000, "$100")];
        let bounty = self.arkhai.sell_bounty_cents;
        let gpu_choice = preference("arkhai-sell-gpu", &gpus, gpu, |a, g| a.sell_gpu = g, cx);
        let hours = preference("arkhai-sell-hrs", HOURS, hrs, |a, h| a.sell_hours = h, cx);
        let payout = preference(
            "arkhai-bounty",
            bounties,
            bounty,
            |a, b| a.sell_bounty_cents = b,
            cx,
        );
        let o_acts = row_wrap().child(gpu_choice).child(hours);
        let m_acts = row_wrap().child(payout).child(quiet_value(m_val, cx));
        let (rn, tn, ch) = (
            format_usd_cents(rate),
            format_usd_cents(tot),
            end_truncate(&cap_hex, 22),
        );
        let (gn, mv) = (gpu.as_str(), gpu.expected_min_vram_gb());
        let calc_s = format!("1 × {gn} ({mv} GB min VRAM) · {rn}/h · {hrs} h = {tn} (cap {ch})");
        let st_cb = cx.listener(move |t, _, _, cx| {
            let rf = format!("scm-{}-{}h", gpu.as_str().to_ascii_lowercase(), hrs);
            let p = ArkhaiDealStageParams {
                reference: rf,
                gpu,
                gpu_count: 1,
                hours: hrs,
                hourly_vm_cents: rate,
                fees_cents: 0,
            };
            t.stage_arkhai_deal(p, cx);
        });
        let sd = "Review these terms in Deals before locking funds.";
        let sb = ("arkhai-sell-stage", "Stage Deal", Btn::Primary, s.locked);
        let mut rows = vec![
            row_sub("SCM Offer & Escrow Calculator", calc_s, o_acts, cx),
            row_sub(
                "Bounty Compute Margin Guardrail (<= 60%)",
                m_sub,
                m_acts,
                cx,
            ),
            action_row("Stage Deal From Offer Terms", sd, sb, st_cb, cx),
        ];
        rows.extend(self.seller_rows(snap, inputs, cx));
        grouped_rows("arkhai-sell-group", rows, cx).into_any_element()
    }

    fn render_arkhai_agents_tab(
        &self,
        snap: &ArkhaiSnapshot,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let tn = human_plural(arkhai_mcp_tool_definitions().len(), "tool", "tools");
        let ts = format!(
            "{tn} defined · Callable: {}",
            snap.action_graph.available_agent_tools.join(", ")
        );
        let pend = format!("{} pending", snap.pending_proposal_count);
        let mut rows = vec![kv_sub("Arkhai MCP Tools & Action Graph", ts, pend, cx)];
        for blk in &snap.action_graph.blocked_agent_tools {
            let t = format!("Blocked Tool · {}", blk.code);
            let d = format!("{} Next: {}", blk.summary, blk.human_action);
            rows.push(kv_sub(t, d, "Gated", cx));
        }
        if snap.proposals.is_empty() {
            let d = "Agents can propose deals. You decide whether to stage them.";
            rows.push(kv_sub("No Agent Deal Proposals", d, "0 proposals", cx));
        }
        for (ix, prop) in snap.proposals.iter().enumerate() {
            let mcp = pick(prop.is_remote, "Remote MCP", "Local MCP");
            let amt = format_usd_cents(prop.terms.total_cents);
            let (rat, dl) = (
                end_truncate(&prop.rationale, 48),
                end_truncate(&prop.terms.reclaim_deadline_utc, 20),
            );
            let sub = format!(
                "From {} ({mcp}) · {amt} · {rat} · deadline {dl}",
                prop.caller_label
            );
            let right = match prop.status {
                ArkhaiProposalStatus::Approved => quiet_value("Approved", cx).into_any_element(),
                ArkhaiProposalStatus::Rejected => quiet_value("Rejected", cx).into_any_element(),
                ArkhaiProposalStatus::PendingOwnerApproval => {
                    let (proposal, id) = (prop.clone(), prop.proposal_id.clone());
                    let review = cx
                        .listener(move |t, _, _, cx| t.open_arkhai_proposal_drawer(&proposal, cx));
                    let reject = cx.listener(move |t, _, _, cx| {
                        t.edit_arkhai(cx, |j| j.resolve_proposal(&id, false, Utc::now()));
                    });
                    let review_id = format!("arkhai-prop-review-{ix}");
                    let reject_id = format!("arkhai-prop-reject-{ix}");
                    btn_pair(
                        btn(
                            review_id,
                            "Review & Approve",
                            Btn::Primary,
                            s.locked,
                            review,
                        ),
                        btn(reject_id, "Reject", Btn::Ghost, s.locked, reject),
                    )
                    .into_any_element()
                }
            };
            rows.push(row_sub(deal_title(&prop.terms), sub, right, cx));
        }
        grouped_rows("arkhai-agents-group", rows, cx).into_any_element()
    }
}

fn contact_map(raw: &str) -> Option<BTreeMap<String, String>> {
    let fields: BTreeMap<String, String> = if raw.starts_with('{') {
        serde_json::from_str(raw).ok()?
    } else {
        let (key, value) = raw.split_once('=').unwrap_or(("contact", raw));
        BTreeMap::from([(key.trim().into(), value.trim().into())])
    };
    ((1..=8).contains(&fields.len())
        && fields.iter().all(|(k, v)| {
            !k.trim().is_empty()
                && k.len() <= 64
                && !v.trim().is_empty()
                && v.chars().count() <= 512
        }))
    .then_some(fields)
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn save_negotiation(
    mut ag: ScmAgreementRecord,
    result: StorefrontNegotiateResult,
) -> ScmAgreementRecord {
    ag.negotiation_id = Some(result.negotiation_id);
    ag.agreed_amount_display = result.agreed_amount_display.or(ag.agreed_amount_display);
    ag.obligation_ref = result.obligation_ref.or(ag.obligation_ref);
    ag.stage = match result.status.to_ascii_lowercase().as_str() {
        "accept" | "accepted" | "agreed" => Stage::Accepted,
        "exit" | "exited" | "rejected" | "declined" => Stage::Stopped,
        "failed" | "expired" => Stage::Failed,
        _ => Stage::Negotiating,
    };
    ag
}

impl WorkWorkbenchView {
    fn arkhai_pins(&self, url: &str) -> Vec<ScmPrincipal> {
        self.arkhai
            .snapshot
            .loaded()
            .and_then(|s| s.config.registries.iter().find(|r| r.url == url))
            .map(|r| r.pinned_principals.clone())
            .unwrap_or_default()
    }

    fn save_agreement(&mut self, mut ag: ScmAgreementRecord, cx: &mut Cx) {
        ag.updated_at_utc = Utc::now().to_rfc3339();
        if self.edit_arkhai(cx, |j| j.upsert_agreement(ag)).is_some() {
            self.set_arkhai_sub_tab(ArkhaiSubTab::Deals, cx);
            self.succeed("Storefront agreement updated.", cx);
        }
    }

    fn negotiate_arkhai_catalog_entry(&mut self, e: &ScmCatalogEntry, cx: &mut Cx) {
        let a = &self.arkhai;
        let Some(snap) = a.snapshot.loaded() else {
            return;
        };
        let raw = a.storefront_detail.trim();
        let options = serde_json::from_str::<Value>(raw).unwrap_or_default();
        let fallback = options["storefront_url"].as_str().unwrap_or(raw);
        let Some(url) = public_endpoint(e.storefront_url.as_deref().unwrap_or(fallback)) else {
            return self.fail(
                "Paste the storefront HTTPS URL in the storefront field above.",
                cx,
            );
        };
        let mechanism = a.mechanism;
        let network = snap.config.network;
        if mechanism == Mechanism::AlkahestV1 && !network.live_escrow_supported() {
            return self.fail("Select Ethereum or Base Sepolia for Alkahest.", cx);
        }
        let api = e.domain_kind == ScmDomainKind::ApiCredits;
        let quantity = a.api_credit_quantity;
        let (vcpu_count, ram_gb, disk_gb) = if api {
            (None, None, None)
        } else {
            a.shape
                .map(|(c, r, d)| (Some(c), Some(r), Some(d)))
                .unwrap_or((e.vcpu_count, e.ram_gb, e.disk_gb))
        };
        let option = vs(&options, &["option_id"]).unwrap_or_else(|| mechanism.wire_id().into());
        let payer = (mechanism == Mechanism::ArkhaiPaymentsV1)
            .then(|| {
                vs(&options, &["payer_account"])
                    .or_else(|| raw.strip_prefix("payer_account=").map(str::to_owned))
                    .or_else(|| {
                        (!raw.is_empty() && !raw.starts_with(['{', '[']) && !raw.contains("://"))
                            .then(|| raw.to_owned())
                    })
            })
            .flatten();
        let reference = if api {
            format!("{} · {quantity} API credits", e.reference)
        } else {
            e.reference.clone()
        };
        let duration_hours = a.router_hours.min(e.max_hours.max(1));
        let recurring_prepaid = !api && a.recurring && e.offering_mode == ScmOfferingMode::Vm;
        let mut ag = ScmAgreementRecord {
            agreement_id: new_id(),
            request_id: new_id(),
            listing_id: e.listing_id.clone(),
            reference,
            storefront_url: url,
            domain_kind: e.domain_kind,
            mechanism,
            stage: Stage::Negotiating,
            vcpu_count,
            ram_gb,
            disk_gb,
            duration_hours,
            recurring_prepaid,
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
        // A reply can get lost after the storefront has accepted a request.
        if let Some(previous) = snap.agreements.iter().find(|old| {
            old.negotiation_id.is_none()
                && old.domain_kind == ag.domain_kind
                && old.listing_id == ag.listing_id
                && old.storefront_url == ag.storefront_url
                && old.mechanism == mechanism
                && old.reference == ag.reference
                && (api || old.duration_hours == duration_hours)
                && old.recurring_prepaid == recurring_prepaid
                && (api || old.stop_rule == ag.stop_rule)
                && (old.vcpu_count, old.ram_gb, old.disk_gb) == (vcpu_count, ram_gb, disk_gb)
        }) {
            ag = previous.clone();
        }
        let duration_hours = ag.duration_hours;
        let pins = self.arkhai_pins(&ag.storefront_url);
        self.spawn_arkhai_net(
            "Requesting terms…",
            true,
            move |net| async move {
                let signer = net.signer()?;
                let origin = chrono::DateTime::parse_from_rfc3339(&ag.updated_at_utc)
                    .map_err(|_| ArkhaiError::coded("invalid_input", "Invalid timestamp."))?
                    .timestamp() as u64;
                let peer = StorefrontPeer {
                    base_url: &ag.storefront_url,
                    expected_principals: &pins,
                    request_origin: Some(origin),
                    ..Default::default()
                };
                let params = StorefrontNegotiateParams {
                    agreement: &ag,
                    option_id: &option,
                    escrow_network: Some(network),
                    expiration_unix: Some(origin + 3600 * (1 + u64::from(duration_hours))),
                    initial_amount: None,
                    ssh_public_key: options["ssh_public_key"].as_str(),
                    payer_account: payer.as_deref(),
                    api_credit_quantity: api.then_some(quantity),
                };
                ArkhaiJournal::open(&net.dir)?.upsert_agreement(ag.clone())?;
                let result =
                    negotiate_storefront_new(&signer, &peer, &params, net.transport()).await?;
                Ok(save_negotiation(ag, result))
            },
            Self::save_agreement,
            cx,
        );
    }

    fn agreement_action(&mut self, mut ag: ScmAgreementRecord, action: &'static str, cx: &mut Cx) {
        let Some(id) = ag.negotiation_id.clone() else {
            return;
        };
        let raw = self.arkhai.storefront_detail.trim();
        let contact = if action == "start" {
            let Some(map) = contact_map(raw) else {
                return self.fail(
                    "Enter a contact handle or up to eight short contact fields.",
                    cx,
                );
            };
            Some(map)
        } else {
            None
        };
        let escrow = uid(raw)
            .or_else(|| ag.obligation_ref.as_deref().and_then(uid))
            .map(str::to_owned);
        let wallet = self.arkhai.wallet_address.clone();
        if ag.mechanism == Mechanism::AlkahestV1
            && matches!(action, "settle" | "recover")
            && (escrow.is_none() || (action == "settle" && wallet.is_none()))
        {
            return self.fail(
                "Check the dedicated wallet and paste this agreement’s escrow UID above.",
                cx,
            );
        }
        self.arkhai.contact_reveal = None;
        if matches!(action, "start" | "end") {
            self.arkhai.clear_inputs();
        }
        let pins = self.arkhai_pins(&ag.storefront_url);
        self.spawn_arkhai_net(
            "Contacting storefront…",
            true,
            move |net| async move {
                let signer = net.signer()?;
                let transport = net.transport();
                let peer = StorefrontPeer {
                    base_url: &ag.storefront_url,
                    expected_principals: &pins,
                    ..Default::default()
                };
                let key = format!("{}-{action}", ag.request_id);
                let (mut token, mut reveal) = (None, None);
                match action {
                    "accept" | "exit" => {
                        let res = negotiate_storefront_continue(
                            &signer, &peer, &id, action, &key, transport,
                        )
                        .await?;
                        ag = save_negotiation(ag, res);
                        if action == "exit" {
                            ag.stage = Stage::Stopped
                        }
                    }
                    "settle" | "recover" => {
                        let res = if action == "recover" {
                            let target = if ag.mechanism == Mechanism::AlkahestV1 {
                                escrow.as_deref().unwrap_or(&id)
                            } else {
                                &id
                            };
                            get_storefront_settle_status(&signer, &peer, target, transport).await?
                        } else {
                            let params = StorefrontSettleParams {
                                negotiation_id: &id,
                                mechanism: ag.mechanism,
                                request_id: &key,
                                escrow_uid: escrow.as_deref(),
                                buyer_evm_address: wallet.as_deref(),
                            };
                            ag.stage = Stage::Settling;
                            ArkhaiJournal::open(&net.dir)?.upsert_agreement(ag.clone())?;
                            settle_storefront_deal(&signer, &peer, &params, transport).await?
                        };
                        let clean = |s: &String| {
                            !res.api_token
                                .as_ref()
                                .is_some_and(|t| s.contains(t.as_str()))
                        };
                        ag.reservation_id = res.reservation_id.filter(clean).or(ag.reservation_id);
                        ag.obligation_ref = res.obligation_ref.filter(clean).or(ag.obligation_ref);
                        ag.api_base_url = res.api_base_url.filter(clean).or(ag.api_base_url);
                        ag.stage = match res.status.to_ascii_lowercase().as_str() {
                            "failed" | "reverted" if !res.retryable => Stage::Failed,
                            "stopped" => Stage::Stopped,
                            "introduction_ready" => Stage::IntroductionReady,
                            "settled" | "active" | "fulfilled" | "completed" | "success"
                            | "provisioned" | "reserved" => Stage::Active,
                            _ if res.api_token.is_some() => Stage::Active,
                            _ => Stage::Settling,
                        };
                        if ag.mechanism != Mechanism::ContactExchangeV1
                            && ag.domain_kind != ScmDomainKind::ApiCredits
                        {
                            ag.last_status_note = res.note.filter(clean);
                        }
                        if ag.domain_kind == ScmDomainKind::ApiCredits {
                            token = res.api_token;
                        }
                    }
                    "start" | "read" | "end" => {
                        let obligation = ag.obligation_ref.as_deref().unwrap_or_default();
                        if action == "end" {
                            let reply = end_contact_introduction(
                                &signer, &peer, &id, obligation, transport,
                            )
                            .await?;
                            if reply["ok"] == false || reply["deleted"] == false {
                                return Err(ArkhaiError::coded(
                                    "delete_unconfirmed",
                                    "Check the introduction.",
                                ));
                            }
                            ag.contact_redacted = true;
                        } else {
                            let res = if let Some(fields) = contact {
                                start_contact_introduction(
                                    &signer, &peer, &id, obligation, fields, transport,
                                )
                                .await?
                            } else {
                                read_contact_introduction(&signer, &peer, obligation, transport)
                                    .await?
                            };
                            ag.contact_redacted = res.deleted;
                            if !res.deleted {
                                ag.stage = Stage::IntroductionReady;
                                let text = res
                                    .counterparty_contact
                                    .into_iter()
                                    .take(8)
                                    .map(|(k, v)| format!("{k} = {v}"))
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                reveal = Some(ZeroizingString::new(text));
                            }
                        }
                        if ag.contact_redacted {
                            ArkhaiJournal::open(&net.dir)?
                                .mark_agreement_contact_redacted(&ag.agreement_id, Utc::now())?;
                            ag.stage = Stage::Completed;
                        }
                    }
                    "stop" | "lifecycle" => {
                        let res = if action == "stop" {
                            submit_vm_lifecycle(
                                &signer,
                                &peer,
                                &id,
                                "stop",
                                ag.stop_rule,
                                &key,
                                transport,
                            )
                            .await?
                        } else {
                            read_vm_lifecycle(&signer, &peer, &id, transport).await?
                        };
                        let status = vs(&res, &["status", "state"]);
                        if matches!(
                            status.as_deref(),
                            Some("stopped" | "terminated" | "completed")
                        ) {
                            ag.stage = Stage::Stopped
                        }
                        ag.last_status_note = vs(&res, &["note", "message"]).or(status);
                    }
                    _ => return Err(ArkhaiError::coded("invalid_input", "Unknown action.")),
                }
                Ok((ag, token, reveal))
            },
            |view, (ag, token, reveal), cx| {
                if let Some(t) = token {
                    view.arkhai
                        .pending_api_tokens
                        .insert(ag.agreement_id.clone(), t);
                }
                view.save_agreement(ag, cx);
                view.arkhai.contact_reveal = reveal;
            },
            cx,
        );
    }

    fn save_door_key(&mut self, mut ag: ScmAgreementRecord, cx: &mut Cx) {
        let Some(dir) = self.unlocked_data_dir("Unlock to save a key.", cx) else {
            return;
        };
        let Some(token) = self.arkhai.pending_api_tokens.get(&ag.agreement_id) else {
            return;
        };
        let provider = format!("arkhai_apicredits_{}", ag.agreement_id);
        let result = with_vault_lock(&dir, |p| {
            EncryptedCredentialStore::open(p, SecretStore::new(&dir))
                .and_then(|mut store| {
                    store.set_provider_api_key(&provider, Some(token.as_str().to_owned()))
                })
                .map_err(|e| e.to_string())
        });
        if result.is_err() {
            return self.fail("Could not save the key. Unlock the vault and retry.", cx);
        }
        self.service.door_gateway_reload_credentials();
        self.arkhai.pending_api_tokens.remove(&ag.agreement_id);
        ag.door_provider_id = Some(provider);
        self.save_agreement(ag, cx);
        if self.notices.error.is_none() {
            self.succeed("Key saved to Cloak Door.", cx)
        }
    }
}

fn offering_name(mode: ScmOfferingMode) -> &'static str {
    match mode {
        ScmOfferingMode::Vm => "vm",
        ScmOfferingMode::BareMetal => "bare_metal",
        ScmOfferingMode::Container => "container",
        ScmOfferingMode::ApiCredits => "api_credits",
    }
}

impl WorkWorkbenchView {
    fn save_listing(&mut self, mut listing: ScmSellerListingRecord, cx: &mut Cx) {
        listing.updated_at_utc = Utc::now().to_rfc3339();
        if let Some(saved) = self.edit_arkhai(cx, |j| j.upsert_seller_listing(listing)) {
            self.succeed(format!("{} · {:?}", saved.title, saved.status), cx);
        }
    }

    fn seller_action(&mut self, action: &'static str, cx: &mut Cx) {
        let a = &self.arkhai;
        let Some(snap) = a.snapshot.loaded() else {
            return;
        };
        let url = public_endpoint(&a.seller_url);
        if url.is_none() && (action != "draft" || !a.seller_url.trim().is_empty()) {
            return self.fail(
                "Enter a public HTTPS registry or storefront URL without a query.",
                cx,
            );
        }
        if a.sell_mechanisms.is_empty() {
            return self.fail("Choose a settlement option.", cx);
        }
        let api = a.offering == ScmOfferingMode::ApiCredits;
        let gpu = a.sell_gpu.as_str();
        let target_url = url.unwrap_or_default();
        let mut listing = snap
            .seller_listings
            .iter()
            .find(|l| {
                l.status == ListingStatus::Draft
                    && (l.target_url == target_url || l.target_url.is_empty())
                    && l.offering_mode == a.offering
                    && l.mechanisms == a.sell_mechanisms
                    && (api || l.gpu_model.as_deref() == Some(gpu))
            })
            .cloned()
            .unwrap_or_else(|| ScmSellerListingRecord {
                local_id: new_id(),
                remote_listing_id: None,
                request_id: new_id(),
                target_url: String::new(),
                domain_kind: pick(api, ScmDomainKind::ApiCredits, ScmDomainKind::Compute),
                offering_mode: a.offering,
                title: if api {
                    "API Credits".into()
                } else {
                    format!("{gpu} {}", offering_name(a.offering))
                },
                gpu_model: (!api).then(|| gpu.to_owned()),
                gpu_count: u32::from(!api),
                hourly_cents: pick(api, 0, a.sell_gpu.reference_hourly_cents_per_gpu()),
                mechanisms: a.sell_mechanisms.clone(),
                status: ListingStatus::Draft,
                updated_at_utc: Utc::now().to_rfc3339(),
            });
        listing.target_url = target_url;
        if action == "draft" {
            return self.save_listing(listing, cx);
        }
        let raw = a.storefront_detail.trim();
        let Ok(extra) = serde_json::from_str::<Value>(pick(raw.is_empty(), "{}", raw)) else {
            return self.fail("Enter seller details as JSON or leave the field empty.", cx);
        };
        if !extra.is_object()
            || extra
                .get("settlement_options")
                .is_some_and(|v| !v.is_array())
        {
            return self.fail(
                "Use a JSON object with an optional settlement_options array.",
                cx,
            );
        }
        let pins = self.arkhai_pins(&listing.target_url);
        self.spawn_arkhai_net(
            "Publishing listing…",
            true,
            move |net| net.publish_listing(listing, action == "publish", extra, pins),
            Self::save_listing,
            cx,
        );
    }

    fn manage_listing(
        &mut self,
        mut listing: ScmSellerListingRecord,
        action: &'static str,
        cx: &mut Cx,
    ) {
        let Some(id) = listing.remote_listing_id.clone() else {
            return;
        };
        let pins = self.arkhai_pins(&listing.target_url);
        self.spawn_arkhai_net(
            "Updating listing…",
            true,
            move |net| async move {
                let signer = net.signer()?;
                let peer = StorefrontPeer {
                    base_url: &listing.target_url,
                    expected_principals: &pins,
                    ..Default::default()
                };
                let result =
                    mutate_storefront_listing(&signer, &peer, &id, action, net.transport()).await?;
                if result["ok"] == false {
                    return Err(ArkhaiError::coded(
                        "listing_unchanged",
                        "Listing unchanged.",
                    ));
                }
                listing.status = match action {
                    "pause" => ListingStatus::Paused,
                    "resume" => ListingStatus::Published,
                    _ => ListingStatus::Closed,
                };
                Ok(listing)
            },
            Self::save_listing,
            cx,
        );
    }
}

impl Network {
    async fn publish_listing(
        self,
        mut listing: ScmSellerListingRecord,
        registry: bool,
        extra: Value,
        pins: Vec<ScmPrincipal>,
    ) -> Result<ScmSellerListingRecord, ArkhaiError> {
        let signer = self.signer()?;
        let transport = self.transport();
        let api = listing.domain_kind == ScmDomainKind::ApiCredits;
        let source = extra.get("capacity_source").cloned().unwrap_or_else(
            || json!({"kind": "local", "site_id": "local", "resource_id": listing.local_id}),
        );
        let default_option = |m: &Mechanism| {
            let mut opt = json!({"option_id": m.wire_id(), "settlement": {"schema": m.wire_id()}});
            if !api && *m != Mechanism::ContactExchangeV1 {
                let rate = json!({"per": "hour", "value": listing.hourly_cents.to_string()});
                opt["price"] = json!({"asset": "USD/2", "rates": [rate]});
            }
            opt
        };
        let options = extra["settlement_options"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| listing.mechanisms.iter().map(default_option).collect());
        ArkhaiJournal::open(&self.dir)?.upsert_seller_listing(listing.clone())?;
        let result = if registry {
            let resource = if api {
                json!({
                    "kind": "api_credits.v1", "service_name": listing.title,
                    "capacity_site_id": source["site_id"], "resource_id": source["resource_id"],
                })
            } else {
                json!({
                    "title": listing.title, "offering_mode": offering_name(listing.offering_mode),
                    "gpu_model": listing.gpu_model, "gpu_count": listing.gpu_count,
                })
            };
            let mut body = json!({"listing_resource": resource, "settlement_options": options});
            if let Some(url) = extra["storefront_url"].as_str().and_then(public_endpoint) {
                body["storefront_url"] = url.into();
            }
            let request = || RegistryPublishRequest {
                registry_url: &listing.target_url,
                pinned_principals: &pins,
                write_token: None,
                listing_body: &body,
                request_id: &listing.request_id,
                now: Utc::now(),
                transport,
            };
            let valid = validate_registry_publish(&signer, request()).await?;
            if valid["valid"] == false || valid["ok"] == false {
                return Err(ArkhaiError::coded(
                    "invalid_listing",
                    "Review listing terms.",
                ));
            }
            publish_registry_listing(&signer, request()).await?
        } else {
            let peer = StorefrontPeer {
                base_url: &listing.target_url,
                expected_principals: &pins,
                capacity_source: Some(&source),
                settlement_options: &options,
                ..Default::default()
            };
            create_storefront_listing(&signer, &peer, &listing, transport).await?
        };
        let keys = &["listing_id", "id"];
        let remote = vs(&result, keys)
            .or_else(|| vs(&result["listing"], keys))
            .ok_or_else(|| ArkhaiError::coded("invalid_response", "Missing listing ID."))?;
        listing.remote_listing_id = Some(remote);
        listing.status = ListingStatus::Published;
        Ok(listing)
    }
}

fn preference<T: Copy + PartialEq + 'static>(
    id: &'static str,
    items: &[(T, &'static str)],
    current: T,
    set: fn(&mut ArkhaiUiState, T),
    cx: &mut Cx,
) -> Div {
    v_choice_strip(
        id,
        items,
        current,
        move |view: &mut WorkWorkbenchView, value, cx| {
            set(&mut view.arkhai, value);
            cx.notify();
        },
        cx,
    )
}

fn field(label: &'static str, input: &Entity<InputState>, cx: &App) -> AnyElement {
    col()
        .p_2()
        .child(quiet_value(label, cx))
        .child(Input::new(input))
        .into_any_element()
}

impl WorkWorkbenchView {
    fn render_market_options(&self, inputs: &ArkhaiInputs, cx: &mut Cx) -> Vec<AnyElement> {
        let a = &self.arkhai;
        let shapes = [
            (None, "Default"),
            (Some((4, 16, 80)), "4c·16G·80G"),
            (Some((16, 64, 250)), "16c·64G·250G"),
        ];
        let stops = [
            (ScmStopRule::StartedPeriod, "Started Period"),
            (ScmStopRule::LastBoundary, "Last Boundary"),
            (ScmStopRule::Stop, "Stop"),
        ];
        let credits = [(100, "100"), (1000, "1k"), (10000, "10k")];
        let settlement = preference(
            "arkhai-settlement",
            MECHANISMS,
            a.mechanism,
            |a, m| a.mechanism = m,
            cx,
        );
        let shape = preference("arkhai-shape", &shapes, a.shape, |a, v| a.shape = v, cx);
        let hours = preference(
            "arkhai-hours",
            HOURS,
            a.router_hours,
            |a, h| {
                a.router_hours = h;
                a.route = None;
            },
            cx,
        );
        let stop = preference(
            "arkhai-stop",
            &stops,
            a.stop_rule,
            |a, v| a.stop_rule = v,
            cx,
        );
        let toggle = v_toggle(
            "arkhai-recurring",
            "Recurring VM",
            a.recurring,
            |v: &mut Self, cx| {
                v.arkhai.recurring = !v.arkhai.recurring;
                cx.notify()
            },
            cx,
        );
        let quantity = preference(
            "arkhai-quantity",
            &credits,
            a.api_credit_quantity,
            |a, q| a.api_credit_quantity = q,
            cx,
        );
        vec![
            field(
                "Storefront URL or fiat payer account",
                &inputs.storefront_detail,
                cx,
            ),
            row_sub(
                "Settlement",
                "Choose terms before negotiating.",
                settlement,
                cx,
            ),
            row_sub(
                "Compute",
                "vCPUs · RAM · disk",
                row_wrap().child(shape).child(hours),
                cx,
            ),
            row_sub(
                "Prepaid VM",
                "Choose when billing stops.",
                row_wrap().child(toggle).child(stop),
                cx,
            ),
            row_sub("API credits", "Quantity to request", quantity, cx),
        ]
    }

    fn agreement_row(
        &self,
        ix: usize,
        ag: &ScmAgreementRecord,
        snap: &ArkhaiSnapshot,
        cx: &mut Cx,
    ) -> AnyElement {
        let mut detail = format!(
            "{} · {:?} · {}",
            ag.mechanism.label(),
            ag.stage,
            ag.storefront_url
        );
        if ag.domain_kind == ScmDomainKind::Compute {
            detail.push_str(&format!(" · {} h", ag.duration_hours));
            for (v, unit) in [
                (ag.vcpu_count, "vCPU"),
                (ag.ram_gb, "GB RAM"),
                (ag.disk_gb, "GB disk"),
            ] {
                if let Some(n) = v {
                    detail.push_str(&format!(" · {n} {unit}"));
                }
            }
            if ag.recurring_prepaid {
                detail.push_str(&format!(" · Prepaid · {:?}", ag.stop_rule))
            }
        }
        for (k, id) in [
            ("Obligation", &ag.obligation_ref),
            ("Reservation", &ag.reservation_id),
        ] {
            if let Some(id) = id {
                detail.push_str(&format!(" · {k} {}", end_truncate(id, 18)))
            }
        }
        for note in [
            &ag.agreed_amount_display,
            &ag.last_status_note,
            &ag.api_base_url,
            &ag.door_provider_id,
        ]
        .into_iter()
        .flatten()
        {
            detail.push_str(&format!(" · {note}"));
        }
        if ag.contact_redacted {
            detail.push_str(" · Contact deleted")
        }
        let mut actions = Vec::new();
        if ag.negotiation_id.is_none() {
            detail.push_str(" · Retry the same offer in Market to recover the request.");
        } else if ag.stage == Stage::Negotiating {
            actions.extend([("accept", "Accept"), ("exit", "Exit")]);
        } else if matches!(ag.stage, Stage::Accepted | Stage::Settling) {
            actions.extend([("settle", "Settle"), ("recover", "Recover Status")]);
        } else if ag.stage == Stage::Active {
            actions.push(("recover", "Recover Status"));
            if ag.recurring_prepaid {
                actions.extend([("stop", "Stop VM"), ("lifecycle", "Lifecycle")]);
            }
        }
        if ag.mechanism == Mechanism::ContactExchangeV1
            && ag.obligation_ref.is_some()
            && !ag.contact_redacted
        {
            actions.extend([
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
            actions.push(("save", "Save Key to Cloak Door"));
        }
        let buttons = actions.into_iter().map(|(op, label)| {
            let a = ag.clone();
            let dis = self.arkhai.net_slot.busy
                || (op != "save" && (!snap.posture.allowed || snap.buyer_identity.is_none()));
            v_btn(
                format!("arkhai-ag-{ix}-{op}"),
                label,
                Btn::Ghost,
                dis,
                move |v: &mut Self, cx| {
                    if op == "save" {
                        v.save_door_key(a.clone(), cx)
                    } else {
                        v.agreement_action(a.clone(), op, cx)
                    }
                },
                cx,
            )
        });
        row_sub(
            ag.reference.clone(),
            detail,
            row_wrap().children(buttons),
            cx,
        )
    }

    fn seller_rows(
        &self,
        snap: &ArkhaiSnapshot,
        inputs: &ArkhaiInputs,
        cx: &mut Cx,
    ) -> Vec<AnyElement> {
        use ScmOfferingMode::{ApiCredits, BareMetal, Container, Vm};
        let a = &self.arkhai;
        let domains = [(false, "Compute"), (true, "API Credits")];
        let modes = [
            (Vm, "VM"),
            (BareMetal, "Bare Metal"),
            (Container, "Container"),
            (ApiCredits, "API Credits"),
        ];
        let domain = preference(
            "arkhai-sell-domain",
            &domains,
            a.offering == ApiCredits,
            |a, api| a.offering = pick(api, ApiCredits, Vm),
            cx,
        );
        let mode = preference(
            "arkhai-offering",
            &modes,
            a.offering,
            |a, m| a.offering = m,
            cx,
        );
        let mechanisms =
            row_wrap().children(MECHANISMS.iter().enumerate().map(|(ix, &(m, label))| {
                v_toggle(
                    format!("arkhai-method-{ix}"),
                    label,
                    a.sell_mechanisms.contains(&m),
                    move |v: &mut Self, cx| {
                        let values = &mut v.arkhai.sell_mechanisms;
                        if values.contains(&m) {
                            values.retain(|k| *k != m)
                        } else {
                            values.push(m)
                        }
                        cx.notify();
                    },
                    cx,
                )
            }));
        let unavailable = a.net_slot.busy || !snap.posture.allowed || snap.buyer_identity.is_none();
        let hint = if snap.buyer_identity.is_none() {
            "Create your Ed25519 ID in Market to publish."
        } else {
            "Use a public HTTPS URL and select at least one settlement method."
        };
        let actions = [
            ("draft", "Save Draft"),
            ("publish", "Publish to Registry"),
            ("create", "Create on Storefront"),
        ];
        let buttons = row_wrap().children(actions.map(|(op, label)| {
            let disabled = a.sell_mechanisms.is_empty()
                || a.net_slot.busy
                || (op != "draft" && (unavailable || public_endpoint(&a.seller_url).is_none()));
            v_btn(
                format!("arkhai-seller-{op}"),
                label,
                Btn::Ghost,
                disabled,
                move |v: &mut Self, cx| v.seller_action(op, cx),
                cx,
            )
        }));
        let mut rows = vec![
            field("Publish to", &inputs.seller_url, cx),
            field(
                "Optional capacity_source and settlement_options JSON",
                &inputs.storefront_detail,
                cx,
            ),
            row_sub(
                "Listing",
                "Select a domain and offering.",
                row_wrap().child(domain).child(mode),
                cx,
            ),
            row_sub("Settlement", "Select all accepted methods.", mechanisms, cx),
            row_sub("Publish listing", hint, buttons, cx),
        ];
        for (ix, l) in snap.seller_listings.iter().enumerate() {
            let mut buttons = row_wrap().child(quiet_value(format!("{:?}", l.status), cx));
            if l.remote_listing_id.is_some()
                && matches!(l.status, ListingStatus::Published | ListingStatus::Paused)
            {
                let toggle = pick(
                    l.status == ListingStatus::Paused,
                    ("resume", "Resume"),
                    ("pause", "Pause"),
                );
                for (op, label) in [toggle, ("close", "Close")] {
                    let listing = l.clone();
                    buttons = buttons.child(v_btn(
                        format!("arkhai-listing-{ix}-{op}"),
                        label,
                        Btn::Ghost,
                        unavailable,
                        move |v, cx| v.manage_listing(listing.clone(), op, cx),
                        cx,
                    ));
                }
            }
            rows.push(row_sub(l.title.clone(), l.target_url.clone(), buttons, cx));
        }
        rows
    }
}
