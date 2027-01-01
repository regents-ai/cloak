//! Headless declarative view-model projection for `Work -> Antseed`.

use crate::antseed::{
    AntseedBuyerProbeOutcome, AntseedHealthReadout, AntseedMarketReadout, AntseedOfferSelection,
    AntseedOfferSort, AntseedProjectNav, AntseedSubTab, antseed_activity,
    format_colony_session_fields, non_empty, serving_posture_summary_from_health,
    verifier_cockpit_summary,
};
use cloak_core::antseed_mcp::{
    ANTSEED_MCP_PROPOSE_TOOLS, ANTSEED_MCP_READ_TOOLS, AntseedColonyLedgerFile,
    AntseedDurableSettlement,
};
use cloak_core::antseed_x402::{
    AntseedDepositWatchSnapshot, AntseedGatewayProbe, AntseedPendingTopupSummary,
};
use cloak_core::colony_e2e::ColonyPlan;
use cloak_core::colony_transport::AntseedTryAskOutcome;
use cloak_core::x402_exact::{CloakEvmWalletOption, format_usdc_usd_display};
use cloak_pack_sdk::path_safety::{
    end_truncate, format_bytes, format_thousands, format_usd_micros, middle_truncate, plural,
};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewConfirm, ViewControl, ViewMetric, ViewPage, ViewRow,
    ViewRows, ViewTone,
};

pub const SLOT_HANDOFFS: u8 = 0;
pub const SLOT_COLONY_JOIN_INPUT: u8 = 1;
pub const SLOT_COLONY_PAYOUT_INPUT: u8 = 2;
pub const SLOT_TRY_ASK_INPUT: u8 = 3;
pub const SLOT_ANTS_AMOUNT_BAR: u8 = 4;
pub const SLOT_X402_TOPUP_BAR: u8 = 5;

const UNLOCK_TIP: &str = "Unlock Cloak first";
const CLOUD_TIP: &str = "Turn on Cloud in Settings first";
const BUSY_TIP: &str = "Wait for the current action to finish";

#[derive(Debug, Clone)]
pub enum AntCmd {
    Tab(AntseedSubTab),
    ToggleFeedTor,
    RefreshMarket,
    OpenTorSettings,
    SetFreeOnly(bool),
    SetSort(AntseedOfferSort),
    UseOffer(AntseedOfferSelection),
    CheckBuyer,
    ToggleRequireVerifier,
    OpenRepair(String),
    CancelRepair,
    ConfirmRepair,
    LoadWallet,
    BrowseFree,
    PickJoinFile,
    BindLocalModel(String),
    SetFreeQuota(u32),
    ProvisionColonyWorker,
    OpenColonyRecovery,
    ToggleColonySetup,
    ToggleUseAdvanced,
    PlainAct(&'static str),
    BuyerStart(bool),
    WithAmount(&'static str),
    CopyPayout(String),
    CopyCliInstall(String),
    CopyText(&'static str, String),
    SetFundingMethod(u8),
    SelectX402Wallet(String),
    OpenPrivateFunds,
    RefreshRuntime,
}

impl AntCmd {
    fn id_label(&self) -> (&'static str, &'static str) {
        match self {
            Self::OpenTorSettings => ("antseed-tor-settings", "Open Settings…"),
            Self::CheckBuyer => ("antseed-check-buyer", "Check Buyer"),
            Self::BrowseFree => ("antseed-browse-free-cta", "Browse free offers"),
            Self::OpenColonyRecovery => ("antseed-colony-key-missing", "Open Recovery…"),
            Self::OpenPrivateFunds => ("antseed-open-private-funds", "Open Private Funds"),
            Self::CopyPayout(_) => ("antseed-colony-copy-payout", "Copy Code"),
            Self::CopyCliInstall(_) => ("antseed-copy-cli-install", "Copy Install Command"),
            Self::CopyText(..) => ("antseed-copy-agent-skill", "Copy Agent Setup"),
            Self::SetFundingMethod(0) => ("antseed-dep-topup-x402", "Top Up via x402"),
            Self::SetFundingMethod(1) => ("antseed-dep-topup-qr", "Base USDC QR"),
            Self::SetFreeOnly(false) => ("antseed-net-filter-0", "All offers"),
            Self::SetFreeOnly(true) => ("antseed-net-filter-1", "Browse free offers"),
            Self::WithAmount("buyer_withdraw") => ("antseed-buyer-withdraw", "Withdraw USDC…"),
            Self::PlainAct("gateway_stop") => ("antseed-gateway-stop-live", "Stop Gateway"),
            Self::PlainAct("gateway_bootstrap") => {
                ("antseed-gateway-bootstrap-rt", "Enable Gateway")
            }
            Self::PlainAct("buyer_stop") => ("antseed-buyer-stop-live", "Stop Buyer"),
            Self::PlainAct("authorize_self") => ("antseed-buyer-authorize", "Allow Withdrawals"),
            Self::PlainAct("seller_stop") => ("antseed-seller-stop-live", "Stop Seller"),
            Self::PlainAct("seller_start") => ("antseed-seller-start-live", "Start Seller"),
            Self::PlainAct("seller_register") => {
                ("antseed-seller-register-live", "Register Seller")
            }
            _ => ("antseed-action", "Action"),
        }
    }

    fn btn(self, st: ViewBtn, why: Option<&str>) -> ViewAction<Self> {
        let (id, lbl) = self.id_label();
        act(id, lbl, st, why, self)
    }
    fn ghost(self, why: Option<&str>) -> ViewAction<Self> {
        self.btn(ViewBtn::Ghost, why)
    }
    fn primary(self, why: Option<&str>) -> ViewAction<Self> {
        self.btn(ViewBtn::Primary, why)
    }
    fn seg(self, on: bool, why: Option<&str>) -> ViewAction<Self> {
        self.btn(ViewBtn::Segment(on), why)
    }
}

pub struct AntseedRuntimeView<'a> {
    pub colony_phase: &'a str,
    pub colony_plan_ready: bool,
    pub colony_worker_ready: bool,
    pub colony_worker_address: Option<&'a str>,
    pub colony_memory_lease_bytes: Option<u64>,
    pub colony_last_message: Option<&'a str>,
    pub colony_free_limit_needed: bool,
    pub colony_pool_verified: bool,
    pub colony_plan: &'a ColonyPlan,
    pub cli_ok: bool,
    pub cli_node_version: Option<&'a str>,
    pub cli_version: Option<&'a str>,
    pub cli_install_hint: &'a str,
    pub buyer_owned: bool,
    pub buyer_require_verifier: bool,
    pub buyer_state: &'a str,
    pub seller_owned: bool,
    pub seller_state: &'a str,
    pub gateway_owned: bool,
    pub gateway_state: &'a str,
    pub gateway_key_configured: bool,
    pub gateway_key_hint: Option<&'a str>,
    pub pending_x402_topup: Option<&'a AntseedPendingTopupSummary>,
    pub cloak_evm_wallets: &'a [CloakEvmWalletOption],
}

pub struct AntseedWalletView<'a> {
    pub error: Option<&'a str>,
    pub wallet_address: Option<&'a str>,
    pub usdc_balance: Option<&'a str>,
    pub deposits_available: Option<&'a str>,
    pub deposits_reserved: Option<&'a str>,
    pub eth_gas_balance: Option<&'a str>,
    pub deposit_summary: Option<&'a str>,
    pub deposit_qr_uri: Option<&'a str>,
    pub gateway: Option<&'a AntseedGatewayProbe>,
    pub cloak_evm_wallets: &'a [CloakEvmWalletOption],
    pub pending_x402_topup: Option<&'a AntseedPendingTopupSummary>,
    pub deposit_watch: Option<&'a AntseedDepositWatchSnapshot>,
    pub ants_summary: Option<&'a str>,
}

pub struct AntseedViewInput<'a> {
    pub locked: bool,
    pub net_ok: bool,
    pub net_profile: bool,
    pub os_name: &'a str,
    pub show_diagnostics: bool,
    pub colony_setup_expanded: bool,
    pub use_advanced_open: bool,
    pub funding_method: u8,
    pub selected_x402_wallet: Option<&'a str>,
    pub via_tor: bool,
    pub tor_required: bool,
    pub tor_available: bool,
    pub require_verifier: bool,
    pub refresh_busy: bool,
    pub market_allowed: bool,
    pub action_busy: bool,
    pub runtime_busy: bool,
    pub try_ask_busy: bool,
    pub wallet_busy: bool,
    pub installed_models: usize,
    pub first_installed_model_id: Option<&'a str>,
    pub nav: &'a AntseedProjectNav,
    pub hro: &'a AntseedHealthReadout,
    pub mkt: &'a AntseedMarketReadout,
    pub ledger: &'a AntseedColonyLedgerFile,
    pub runtime: Option<AntseedRuntimeView<'a>>,
    pub wallet: Option<AntseedWalletView<'a>>,
    pub buyer_probe: Option<&'a AntseedBuyerProbeOutcome>,
    pub buyer_probe_err: Option<&'a str>,
    pub try_ask_outcome: Option<&'a AntseedTryAskOutcome>,
    pub action_note: Option<&'a (bool, String)>,
    pub market_note: Option<&'a (bool, String)>,
    pub verifier_note: Option<&'a (bool, String)>,
    pub confirming_repair: Option<&'a str>,
    pub last_payout_code: Option<&'a str>,
}

struct ColonyFacts<'a> {
    is_mac: bool,
    phase: &'a str,
    running: bool,
    paused: bool,
    plan: Option<&'a ColonyPlan>,
    plan_ok: bool,
    model_ok: bool,
    free_needed: bool,
    worker_ready: bool,
    worker_addr: Option<&'a str>,
    cur_model: Option<&'a str>,
}

impl AntseedViewInput<'_> {
    pub fn buyer_verified_launch(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|r| r.buyer_owned && r.buyer_require_verifier)
    }

    fn colony_facts(&self) -> ColonyFacts<'_> {
        let (h, rt) = (&self.hro.health, self.runtime.as_ref());
        let phase = rt.map_or(h.colony_phase.as_str(), |r| r.colony_phase);
        let plan = rt.map(|x| x.colony_plan);
        ColonyFacts {
            is_mac: self.os_name == "macos",
            phase,
            running: colony_is_active_phase(phase),
            paused: phase == "paused",
            plan,
            plan_ok: rt.map_or(h.colony_plan_ready, |r| r.colony_plan_ready),
            model_ok: plan.is_some_and(|pl| pl.local_model_problem().is_none()),
            free_needed: h.colony_free_limit_needed
                || rt.is_some_and(|x| x.colony_free_limit_needed),
            worker_ready: rt.is_some_and(|x| x.colony_worker_ready),
            worker_addr: rt.and_then(|x| x.colony_worker_address).or(self
                .ledger
                .settlement
                .worker_address
                .as_deref()),
            cur_model: plan.map(|pl| pl.model_id.trim()).filter(|m| !m.is_empty()),
        }
    }
}

/// Type-safe action builders: `why == Some(reason)` disables the control with a hover explanation.
fn act(
    id: impl Into<String>,
    lbl: impl Into<String>,
    st: ViewBtn,
    why: Option<&str>,
    cmd: AntCmd,
) -> ViewAction<AntCmd> {
    ViewAction::new(id, lbl, st, why.is_some(), cmd).maybe_disabled_reason(why)
}
fn g(
    id: impl Into<String>,
    lbl: impl Into<String>,
    why: Option<&str>,
    cmd: AntCmd,
) -> ViewAction<AntCmd> {
    act(id, lbl, ViewBtn::Ghost, why, cmd)
}
fn pr(
    id: impl Into<String>,
    lbl: impl Into<String>,
    why: Option<&str>,
    cmd: AntCmd,
) -> ViewAction<AntCmd> {
    act(id, lbl, ViewBtn::Primary, why, cmd)
}
fn seg(
    id: impl Into<String>,
    lbl: impl Into<String>,
    on: bool,
    why: Option<&str>,
    cmd: AntCmd,
) -> ViewAction<AntCmd> {
    act(id, lbl, ViewBtn::Segment(on), why, cmd)
}

fn pban(p: &mut ViewPage<AntCmd>, tone: ViewTone, title: &str, body: impl Into<String>) {
    p.banner(None, tone, title, Some(body.into()), Vec::new());
}
fn rban(r: &mut ViewRows<AntCmd>, tone: ViewTone, title: &str, body: impl Into<String>) {
    r.banner(None, tone, title, Some(body.into()), Vec::new());
}

fn os_label(os: &str) -> &'static str {
    match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        _ => "this OS",
    }
}

fn title_case_phase(phase: &str) -> String {
    match phase.trim() {
        "" | "off" => "Off".into(),
        "stop_unconfirmed" => "Stopping".into(),
        s => {
            let mut cs = s.chars();
            cs.next().map_or_else(
                || "Idle".into(),
                |f| format!("{}{}", f.to_uppercase(), cs.as_str().replace('_', " ")),
            )
        }
    }
}

fn friendly_model(id: &str) -> String {
    let t = id.trim();
    if t.is_empty() {
        return "Local Model".into();
    }
    if t.eq_ignore_ascii_case("small-lead-gguf-grammar") {
        return "Starter Local Model".into();
    }
    end_truncate(
        t.strip_suffix("-gguf-grammar")
            .or_else(|| t.strip_suffix("-gguf"))
            .unwrap_or(t),
        28,
    )
}

fn short_chain(chain_label: &str) -> &str {
    chain_label
        .split('(')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Base")
}

fn net_why(locked: bool, net_ok: bool, busy: bool) -> Option<&'static str> {
    if locked {
        Some(UNLOCK_TIP)
    } else if !net_ok {
        Some(CLOUD_TIP)
    } else if busy {
        Some(BUSY_TIP)
    } else {
        None
    }
}

fn ledger_breakdown(st: &AntseedDurableSettlement) -> String {
    format!(
        "Pending {} · Today {} · 7d {} · All-time {}",
        format_usd_micros(st.pending_channel_micro_usd),
        format_usd_micros(st.pool_est_today_micro_usd),
        format_usd_micros(st.pool_est_7d_micro_usd),
        format_usd_micros(st.pool_est_total_micro_usd),
    )
}

fn note_row(rows: &mut ViewRows<AntCmd>, note: Option<&(bool, String)>) {
    if let Some((ok, msg)) = note {
        let tone = if *ok {
            ViewTone::InfoBlue
        } else {
            ViewTone::ErrorRed
        };
        rows.banner(None, tone, msg.clone(), None, Vec::new());
    }
}

pub struct ColonyHeroState {
    pub checked: bool,
    pub disabled: bool,
    pub disabled_reason: Option<String>,
    pub toggle_action: &'static str,
    pub running: bool,
    pub paused: bool,
    pub subtitle: String,
    pub help: &'static str,
    pub pause_disabled: bool,
    pub pause_disabled_reason: Option<String>,
}

pub fn colony_is_active_phase(phase: &str) -> bool {
    matches!(
        phase,
        "starting"
            | "connecting"
            | "waiting"
            | "sharing"
            | "paused"
            | "retrying"
            | "stop_unconfirmed"
    )
}

pub fn colony_hero_state(i: &AntseedViewInput<'_>) -> ColonyHeroState {
    let (h, rt, f, busy) = (
        &i.hro.health,
        i.runtime.as_ref(),
        i.colony_facts(),
        i.action_busy,
    );
    let mdl = f
        .cur_model
        .map_or_else(|| "your local model".into(), friendly_model);
    let (subtitle, reason): (String, Option<&'static str>) = if f.running {
        let sub = match f.phase {
            "sharing" => format!("Serving encrypted requests with {mdl}."),
            "paused" => "Paused — resume to accept requests again, or switch off to stop.".into(),
            "stop_unconfirmed" => "Waiting for Colony worker to finish stopping…".into(),
            _ => rt
                .and_then(|r| r.colony_last_message)
                .map_or_else(|| "Connecting to Colony pool…".into(), str::to_owned),
        };
        let why = if f.phase == "stop_unconfirmed" {
            Some("Waiting for Colony worker to finish stopping")
        } else {
            busy.then_some(BUSY_TIP)
        };
        (sub, why)
    } else if i.locked {
        (
            "Unlock Cloak to manage Colony serving.".into(),
            Some(UNLOCK_TIP),
        )
    } else if i.runtime_busy && rt.is_none() {
        (
            "Checking Colony status…".into(),
            Some("Checking Colony status"),
        )
    } else if !i.net_ok {
        (
            "Cloud connections are off in Settings. Turn on Cloud to serve.".into(),
            Some(CLOUD_TIP),
        )
    } else if h.external_colony_running {
        (
            "Quit the standalone Antseed Colony app in the menu bar to serve from Cloak.".into(),
            Some("Quit the standalone Antseed Colony app first"),
        )
    } else if h.host_high_thermal {
        (
            "Waiting for your Mac to cool down before starting Colony serving.".into(),
            Some("Waiting for your Mac to cool down"),
        )
    } else if !f.is_mac {
        (
            format!(
                "Colony serving requires macOS. On {}, browse offers in Network or Use.",
                os_label(i.os_name)
            ),
            Some("Colony serving requires macOS"),
        )
    } else if !f.plan_ok {
        (
            "Step 1: Import a Colony Join file below to turn serving on.".into(),
            Some("Import a Colony Join file below first"),
        )
    } else if !f.model_ok {
        let sub = if i.installed_models == 0 {
            "Step 2: Install a local model in Local Models, then select it below."
        } else {
            "Step 2: Choose a local model below to turn serving on."
        };
        (sub.into(), Some("Choose a local model below first"))
    } else if f.free_needed {
        (
            "Set the Free hourly limit above Off below to serve this Free pool.".into(),
            Some("Set the Free hourly limit above Off below"),
        )
    } else {
        let sub = if f.worker_ready {
            format!("Ready to serve {mdl}. Switch on to start.")
        } else {
            format!("Ready — switch on to create your payout key and serve {mdl}.")
        };
        (sub, busy.then_some(BUSY_TIP))
    };

    let pause_why = if f.paused {
        net_why(i.locked, i.net_ok, busy)
    } else if busy {
        Some(BUSY_TIP)
    } else if f.phase != "sharing" {
        Some("Available once Colony is actively sharing")
    } else {
        None
    };
    ColonyHeroState {
        checked: f.running,
        disabled: reason.is_some(),
        disabled_reason: reason.map(str::to_owned),
        toggle_action: if f.running {
            "colony_stop"
        } else {
            "colony_start_paid"
        },
        running: f.running,
        paused: f.paused,
        subtitle,
        help: concat!(
            "Buyer requests are encrypted end-to-end to your Mac (no hardware enclave). ",
            "Colony pauses automatically if Cloak needs memory for local chat."
        ),
        pause_disabled: pause_why.is_some(),
        pause_disabled_reason: pause_why.map(str::to_owned),
    }
}

fn settlement_meta(i: &AntseedViewInput<'_>) -> (String, &'static str, String) {
    let st = &i.ledger.settlement;
    let ver = if st.pool_contract_verified
        || i.runtime.as_ref().is_some_and(|r| r.colony_pool_verified)
    {
        "Verified pool"
    } else {
        "Unverified pool"
    };
    let pay = st
        .short_payout_wallet()
        .map_or_else(|| "Payout unlinked".into(), |w| format!("Payout {w}"));
    (format_usd_micros(st.settled_claimable_micro_usd), ver, pay)
}

pub fn antseed_overview_summary(
    i: &AntseedViewInput<'_>,
) -> (
    &'static str,
    ViewTone,
    [(&'static str, String, Option<String>); 4],
) {
    if i.locked {
        let locked = ["Colony", "Verifier", "Models", "Claimable"]
            .map(|k| (k, "Locked".into(), Some("Unlock Cloak to view".into())));
        return ("Locked", ViewTone::SecurityOrange, locked);
    }
    let (h, f) = (&i.hro.health, i.colony_facts());
    let (b, s, c) = antseed_activity(h);
    let posture = serving_posture_summary_from_health(h, i.net_ok, false).0;
    let (status, tone) = if !i.net_ok {
        (posture, ViewTone::SecurityOrange)
    } else if b || s || c {
        (posture, ViewTone::LiveGreen)
    } else if h.buyer_state == "failed"
        || h.seller_state == "failed"
        || matches!(h.colony_phase.as_str(), "failed" | "stop_unconfirmed")
    {
        (posture, ViewTone::ErrorRed)
    } else if !f.is_mac && !matches!(h.colony_phase.as_str(), "stopping" | "paused") {
        ("Stopped", ViewTone::Neutral)
    } else {
        (posture, ViewTone::Neutral)
    };
    let models = if i.ledger.sessions.is_empty() {
        format!("{} ready", i.installed_models)
    } else {
        plural(i.ledger.sessions.len(), "session", "sessions")
    };
    let m_cnt = plural(i.installed_models, "local model", "local models");
    let model_tip = f.cur_model.map_or_else(
        || format!("{m_cnt} installed on this Mac"),
        |m| format!("{m_cnt} installed · Colony bound to {m}"),
    );
    let (settled, ver_pool, pay_status) = settlement_meta(i);
    let st = &i.ledger.settlement;
    let claim_tip = format!(
        "Settled on {} · {ver_pool} · {pay_status}",
        st.chain_label()
    );
    let chips = if i.nav.active_sub_tab == AntseedSubTab::Colony {
        let (pool_val, pool_tip) = match f.plan.filter(|pl| !pl.pool.trim().is_empty()) {
            Some(pl) => {
                let svc = pl.service.trim();
                let val = if svc.is_empty() {
                    "Pool set".into()
                } else {
                    end_truncate(svc, 20)
                };
                (
                    val,
                    format!(
                        "Pool {} · Service {}",
                        pl.pool.trim(),
                        non_empty(&pl.service, "unset")
                    ),
                )
            }
            None => (
                "Not set".into(),
                "Import a Colony Join file below to connect to a pool.".into(),
            ),
        };
        [
            ("Pool", pool_val, Some(pool_tip)),
            ("Models", models, Some(model_tip)),
            (
                "Est. today",
                format_usd_micros(st.pool_est_today_micro_usd),
                Some(ledger_breakdown(st)),
            ),
            ("Claimable", format!("{settled} USDC"), Some(claim_tip)),
        ]
    } else {
        let colony = if !matches!(f.phase, "" | "off" | "idle" | "stopped") {
            title_case_phase(f.phase)
        } else if h.external_colony_running {
            "External".into()
        } else if !f.is_mac {
            "macOS only".into()
        } else if f.plan_ok && i.installed_models > 0 {
            "Ready".into()
        } else {
            "Idle".into()
        };
        let (ver_lbl, ver_detail) =
            verifier_cockpit_summary(i.hro.verifier.as_ref(), i.require_verifier);
        [
            (
                "Colony",
                colony,
                Some(format!(
                    "Colony worker status: {}",
                    title_case_phase(f.phase)
                )),
            ),
            ("Verifier", ver_lbl.into(), Some(ver_detail)),
            ("Models", models, Some(model_tip)),
            ("Claimable", format!("{settled} USDC"), Some(claim_tip)),
        ]
    };
    (status, tone, chips)
}

pub fn build_antseed_cockpit_blocks(i: &AntseedViewInput<'_>) -> Vec<ViewBlock<AntCmd>> {
    let mut p = ViewPage::default();
    if let Some(err) = &i.hro.error {
        pban(
            &mut p,
            ViewTone::Neutral,
            "Antseed status issue",
            err.clone(),
        );
    }
    p.slot(SLOT_HANDOFFS);
    p.tabs(
        "antseed-tab",
        AntseedSubTab::ITEMS
            .iter()
            .map(|&(t, l)| (l.into(), t == i.nav.active_sub_tab, AntCmd::Tab(t)))
            .collect(),
    );
    if i.action_busy {
        p.banner(None, ViewTone::InfoBlue, "Working…", None, Vec::new());
    } else if i.action_note.is_some() {
        p.rows("antseed-action-result", |r| note_row(r, i.action_note));
    }
    match i.nav.active_sub_tab {
        AntseedSubTab::Colony => build_colony_tab(&mut p, i),
        AntseedSubTab::Network => build_network_tab(&mut p, i),
        AntseedSubTab::Use => build_use_tab(&mut p, i),
        AntseedSubTab::Serve => build_serve_tab(&mut p, i),
        AntseedSubTab::Ants => build_ants_tab(&mut p, i),
    }
    if i.show_diagnostics {
        build_diagnostics_section(&mut p, i);
    }
    p.into_blocks()
}

fn build_diagnostics_section(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    p.sec("antseed-health-group", Some("Technical Details"), None, |r| {
        if i.locked {
            r.kv("Runtime Health", "Unlock Cloak to inspect live worker, host, and settlement details.", "Locked");
        } else {
            let (h, rt, st, f) = (&i.hro.health, i.runtime.as_ref(), &i.ledger.settlement, i.colony_facts());
            let mem = rt
                .and_then(|r| r.colony_memory_lease_bytes)
                .or(h.colony_memory_lease_bytes)
                .or_else(|| i.ledger.sessions.first().and_then(|x| x.memory_lease_bytes))
                .map_or_else(|| "no lease".into(), |b| format!("{} lease", format_bytes(b)));
            let (settled, ver, pay) = settlement_meta(i);
            let (gate_val, gate_pre) = if f.is_mac {
                (f.phase.replace('_', " "), "")
            } else {
                (format!("Gated on {}", os_label(i.os_name)), "Gated pending sandbox confinement & drain-stop · ")
            };
            let cli = if h.tool_installed { "installed" } else { "missing" };
            let pwr = if h.host_on_battery { "battery" } else { "plugged in" };
            let therm = if h.host_high_thermal { "hot" } else { "normal temp" };
            r.kv(
                "Runtime & Host",
                format!(
                    "{gate_pre}Colony {} · Buyer {} · Seller {} · Yield {} · CLI {cli} · {pwr}, {therm} · {mem} · \
                     {} local, {} downloaded",
                    f.phase,
                    rt.map_or(h.buyer_state.as_str(), |r| r.buyer_state),
                    rt.map_or(h.seller_state.as_str(), |r| r.seller_state),
                    h.serving_yield_state,
                    h.local_model_count,
                    h.downloaded_cloak_model_count,
                ),
                gate_val,
            )
            .kv(
                "Settlement Ledger",
                format!("{} · {ver} ({}) · {pay}", ledger_breakdown(st), st.chain_label()),
                format!("{settled} USDC"),
            );
        }
        r.kv(
            "Privacy Boundary",
            concat!(
                "Colony encrypts buyer requests end-to-end to your local model ",
                "(no hardware enclave); buyer requests pass through Privacy Shield."
            ),
            "E2EE · Local GPU",
        )
        .mono(
            "antseed-diagnostics-mcp",
            format!("MCP Read: {}\nMCP Approval: {}", ANTSEED_MCP_READ_TOOLS.join(", "), ANTSEED_MCP_PROPOSE_TOOLS.join(", ")),
        );
    });
}

fn build_colony_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    let (h, rt, f, busy) = (
        &i.hro.health,
        i.runtime.as_ref(),
        i.colony_facts(),
        i.action_busy,
    );
    if !f.is_mac {
        p.banner(
            Some("antseed-colony-platform-notice"),
            ViewTone::Neutral,
            "Colony hosting requires macOS",
            Some(format!(
                "On {}, browse offers or prepare a join plan.",
                os_label(i.os_name)
            )),
            vec![g(
                "antseed-colony-open-network",
                "Browse Network",
                None,
                AntCmd::Tab(AntseedSubTab::Network),
            )],
        );
    }
    for msg in [
        h.external_colony_running.then_some(concat!(
            "Quit the standalone Antseed Colony app in the menu bar ",
            "before starting Cloak’s built-in worker."
        )),
        (f.is_mac && h.host_high_thermal).then_some(
            "Your Mac is running warm. Colony serving stays paused until it cools down.",
        ),
        f.free_needed
            .then_some("Set the Free hourly limit above Off to serve this Free pool."),
    ]
    .into_iter()
    .flatten()
    {
        pban(p, ViewTone::SecurityOrange, "Action needed", msg);
    }

    let setup_ok = f.plan_ok && f.model_ok && f.worker_ready;
    let why = net_why(i.locked, i.net_ok, busy);
    let bid = i.first_installed_model_id.unwrap_or("qwen3.5-9b");
    let cur_free = f.plan.map_or(0, |pl| pl.free_per_hour);
    let free_lbl = if cur_free == 0 {
        "Off".to_owned()
    } else {
        format!("{cur_free}/hr")
    };
    let populate_setup = |r: &mut ViewRows<AntCmd>| {
        if !setup_ok {
            let st_m = if f.model_ok {
                2
            } else if f.plan_ok {
                1
            } else {
                0
            };
            let st_k = if f.worker_ready {
                2
            } else if f.plan_ok && f.model_ok {
                1
            } else {
                0
            };
            r.steps(
                "antseed-colony-steps",
                [
                    ("1. Pool join", if f.plan_ok { 2 } else { 1 }),
                    ("2. Local model", st_m),
                    ("3. Payout key", st_k),
                ],
            );
        }
        let (join_det, join_lbl, join_st, join_help) = match f.plan {
            Some(pl) if !pl.pool.trim().is_empty() => {
                let target = if pl.service.trim().is_empty() {
                    end_truncate(pl.pool.trim(), 34)
                } else {
                    pl.service.trim().to_owned()
                };
                (
                    format!("Connected to {target}"),
                    "Change Join File…",
                    ViewBtn::Ghost,
                    format!(
                        "Pool: {} · Service: {}. Cloak parses join flags as plain data and never runs the script.",
                        pl.pool.trim(),
                        non_empty(&pl.service, "unset")
                    ),
                )
            }
            _ => (
                "Import a .command or .zip Join file, or paste a pool URL below.".into(),
                "Import Join File…",
                ViewBtn::Primary,
                "Cloak reads the pool address and service name as plain text without executing the .command script.".into(),
            ),
        };
        r.act(
            "Pool Join File",
            join_det,
            act(
                "antseed-colony-pick-join",
                join_lbl,
                join_st,
                why,
                AntCmd::PickJoinFile,
            ),
        )
        .with_help(join_help);
        r.slot(SLOT_COLONY_JOIN_INPUT);
        let (m_det, m_help) = match f.cur_model {
            Some(m) => (
                format!("Serving {} · Free limit: {free_lbl}", friendly_model(m)),
                format!(
                    "Bound model ID: {m}. Free limit caps unpaid requests per hour on Free pools."
                ),
            ),
            None => (
                "Choose an installed local model and optional hourly free limit.".into(),
                format!(
                    "Quick-bind uses installed model `{bid}`. Free limit caps unpaid requests per hour."
                ),
            ),
        };
        let bind_st = if f.plan_ok && !f.model_ok {
            ViewBtn::Primary
        } else {
            ViewBtn::Ghost
        };
        let mut q_acts = vec![
            act(
                "antseed-colony-bind-local",
                format!("Use {}", friendly_model(bid)),
                bind_st,
                why,
                AntCmd::BindLocalModel(bid.into()),
            )
            .with_tooltip(format!("Bind local model `{bid}`")),
        ];
        for (q, lbl) in [(0u32, "Off"), (10, "10/hr"), (30, "30/hr"), (60, "60/hr")] {
            q_acts.push(seg(
                format!("antseed-colony-free-{q}"),
                lbl,
                cur_free == q,
                why,
                AntCmd::SetFreeQuota(q),
            ));
        }
        r.acts("Local Model & Free Limit", m_det, q_acts)
            .with_help(m_help);
    };

    if setup_ok {
        let svc = f.plan.map_or("Pool connected", |pl| {
            non_empty(&pl.service, "Pool connected")
        });
        let mdl = f
            .cur_model
            .map_or_else(|| "Model ready".into(), friendly_model);
        p.disclosure(
            "antseed-colony-setup-disclosure",
            "Setup",
            Some(format!("Connected · {svc} · {mdl} · Free: {free_lbl}")),
            i.colony_setup_expanded,
            AntCmd::ToggleColonySetup,
            populate_setup,
        );
    } else {
        p.sec(
            "antseed-colony-group",
            Some("Setup"),
            Some("Connect a pool and choose which local model to share.".into()),
            populate_setup,
        );
    }

    p.sec(
        "antseed-colony-payouts-group",
        Some("Earnings & Payouts"),
        Some("Manage your worker key and link a Base wallet for payouts.".into()),
        |r| {
            let key_why = if i.locked {
                Some(UNLOCK_TIP)
            } else if busy {
                Some(BUSY_TIP)
            } else {
                None
            };
            if f.worker_ready {
                let lbl = f
                    .worker_addr
                    .map_or_else(|| "Saved on this Mac".into(), |a| middle_truncate(a, 18));
                r.act(
                    "Payout Key",
                    format!("Worker key {lbl}"),
                    g(
                        "antseed-colony-backup-key",
                        "Back Up Key…",
                        key_why,
                        AntCmd::ProvisionColonyWorker,
                    ),
                )
                .with_help(
                    "Stored in Cloak’s OS-sealed vault and used to sign payout links to Base.",
                );
            } else if rt.is_some() && f.worker_addr.is_some() {
                r.act(
                    "Payout Key",
                    "Saved key not found on this Mac. Restore from your backup.",
                    AntCmd::OpenColonyRecovery.ghost(key_why),
                )
                .with_help("Restore your backed-up worker key to resume claiming payouts on Base.");
            } else if rt.is_some() {
                let st = if f.plan_ok && f.model_ok {
                    ViewBtn::Primary
                } else {
                    ViewBtn::Ghost
                };
                r.act(
                    "Payout Key",
                    "Create and back up a worker key to receive payouts.",
                    act(
                        "antseed-colony-create-key",
                        "Create & Back Up…",
                        st,
                        key_why,
                        AntCmd::ProvisionColonyWorker,
                    ),
                )
                .with_help(
                    "Creates an isolated worker signing key in Cloak’s encrypted vault for Base.",
                );
            }
            let (earn_det, earn_val, earn_help) = if i.locked {
                (
                    "Unlock Cloak to inspect earnings and payout status.".into(),
                    "Locked".into(),
                    "Unlock Cloak to read settled earnings.".into(),
                )
            } else {
                let (settled, ver_s, pay_s) = settlement_meta(i);
                let st = &i.ledger.settlement;
                (
                    format!(
                        "Est. today {} · {pay_s} · {ver_s} ({})",
                        format_usd_micros(st.pool_est_today_micro_usd),
                        short_chain(&st.chain_label())
                    ),
                    format!("{settled} USDC"),
                    format!("{} · Network: {}", ledger_breakdown(st), st.chain_label()),
                )
            };
            r.kv("Earnings", earn_det, earn_val).with_help(earn_help);
            r.slot(SLOT_COLONY_PAYOUT_INPUT);
            if let Some(code) = i.last_payout_code {
                r.act(
                    "Signed Payout Link Code",
                    end_truncate(code, 54),
                    AntCmd::CopyPayout(code.into()).ghost(None),
                );
            }
        },
    );

    if f.running || !i.ledger.sessions.is_empty() {
        let ph_lbl = title_case_phase(f.phase);
        p.sec(
            "antseed-colony-activity-group",
            Some("Activity"),
            None,
            |r| {
                if let Some(m) = rt.and_then(|x| x.colony_last_message) {
                    r.kv("Live Worker", m, ph_lbl.clone());
                }
                if i.ledger.sessions.is_empty() {
                    r.kv(
                        "Sessions",
                        "Connected — waiting for the first encrypted buyer request.",
                        ph_lbl,
                    );
                } else {
                    for s in i.ledger.sessions.iter().take(4) {
                        let (t, d, ph) = format_colony_session_fields(s);
                        r.kv(t, d, title_case_phase(&ph));
                    }
                }
            },
        );
    }
}

fn build_network_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    let updated = i
        .mkt
        .updated_at
        .as_deref()
        .and_then(|t| t.parse().ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || "Refresh to load the latest offers.".into(),
            |t| format!("Updated {}", t.format("%Y-%m-%d %H:%M UTC")),
        );
    let ref_why = if i.refresh_busy {
        Some("Loading latest offers…")
    } else if !i.market_allowed {
        Some(if i.locked {
            UNLOCK_TIP
        } else if i.via_tor && !i.tor_available {
            "Start Tor in Settings or switch feed to Direct HTTPS"
        } else {
            CLOUD_TIP
        })
    } else {
        None
    };
    let tor_why = i
        .tor_required
        .then_some("Tor is locked on by your Anonymous Cloud profile");
    p.rows("antseed-network-group", |r| {
        r.acts(
            "Antscan",
            updated,
            vec![
                seg(
                    "antseed-feed-tor",
                    if i.via_tor {
                        "Feed: Tor"
                    } else {
                        "Feed: Direct HTTPS"
                    },
                    i.via_tor,
                    tor_why,
                    AntCmd::ToggleFeedTor,
                ),
                pr(
                    "antseed-refresh",
                    if i.refresh_busy {
                        "Loading…"
                    } else {
                        "Refresh"
                    },
                    ref_why,
                    AntCmd::RefreshMarket,
                ),
            ],
        )
        .with_help(
            "Public peer marketplace directory listing available models, latency, and pricing.",
        );
        if i.net_profile && i.via_tor && !i.tor_available {
            let text = if i.tor_required {
                "Anonymous cloud requires Tor. Start Tor in Settings."
            } else {
                "Feed: Tor is on. Switch to Direct HTTPS or start Tor in Settings."
            };
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "Tor is off",
                Some(text.into()),
                vec![AntCmd::OpenTorSettings.ghost(None)],
            );
        }
        note_row(r, i.market_note);
        let qt = i.nav.network_query.trim();
        let mut fc = vec![
            AntCmd::SetFreeOnly(false).seg(!i.nav.free_only, None),
            AntCmd::SetFreeOnly(true).seg(i.nav.free_only, None),
        ];
        for (ix, &(s, lbl)) in AntseedOfferSort::ITEMS.iter().enumerate() {
            fc.push(seg(
                format!("antseed-net-sort-{ix}"),
                lbl,
                i.nav.sort == s,
                None,
                AntCmd::SetSort(s),
            ));
        }
        r.acts(
            "Offer Filter & Sort",
            format!(
                "Filter: {} · Query: {} · Showing {}",
                if i.nav.free_only {
                    "Free offers only"
                } else {
                    "All offers"
                },
                if qt.is_empty() { "(none)" } else { qt },
                plural(i.mkt.offers.len(), "offer", "offers"),
            ),
            fc,
        );
        if let Some(err) = &i.mkt.error {
            r.kv("Market Search Status", err, "Blocked");
        } else if i.mkt.offers.is_empty() {
            let msg = if !i.mkt.has_cache {
                "Select Refresh to load offers from Antscan."
            } else if i.nav.free_only || !qt.is_empty() {
                "No offers match the current filters."
            } else {
                "Antscan returned no offers. Try refreshing later."
            };
            r.ctrls(
                "Network Offers",
                msg,
                vec![ViewControl::Quiet("0 offers".into())],
            );
        } else {
            let sel = i.nav.selected_offer.as_ref().map(|o| &o.offer_id);
            let ask_why = i.try_ask_busy.then_some(BUSY_TIP);
            for (ix, o) in i.mkt.offers.iter().enumerate() {
                let on = sel == Some(&o.offer_id);
                let lbl = if on { "Selected · Use" } else { "Use offer" };
                r.act(
                    format!("{} · {}", o.label, o.model_id),
                    format!("{} · {} · {}ms", o.provider_id, o.price_label, o.latency_ms),
                    seg(
                        format!("antseed-offer-use-{ix}"),
                        lbl,
                        on,
                        ask_why,
                        AntCmd::UseOffer(o.clone()),
                    ),
                );
            }
        }
    });
}

fn push_try_ask(r: &mut ViewRows<AntCmd>, out: &AntseedTryAskOutcome) {
    match out {
        AntseedTryAskOutcome::Answer {
            content,
            model,
            prompt_tokens,
            completion_tokens,
        } => {
            r.kv(
                format!("Buyer Answer · {model}"),
                end_truncate(content, 260),
                format!(
                    "{} in · {} out",
                    format_thousands(*prompt_tokens),
                    format_thousands(*completion_tokens)
                ),
            );
        }
        AntseedTryAskOutcome::VerifierMismatch { detail, .. } => {
            rban(
                r,
                ViewTone::SecurityOrange,
                "Verifier conflict (draft preserved)",
                detail.clone(),
            );
        }
        AntseedTryAskOutcome::DepositRequired { detail } => {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "More Antseed credits needed (draft preserved)",
                Some(detail.clone()),
                vec![
                    AntCmd::SetFundingMethod(0).primary(None),
                    AntCmd::SetFundingMethod(1).ghost(None),
                    g(
                        "antseed-dep-browse-free",
                        "Try Free Model ($0.00)",
                        None,
                        AntCmd::BrowseFree,
                    ),
                ],
            );
        }
        AntseedTryAskOutcome::VerificationFailed { detail }
        | AntseedTryAskOutcome::Failed { detail } => {
            rban(
                r,
                ViewTone::ErrorRed,
                "Try / Ask failed (draft preserved)",
                detail.clone(),
            );
        }
    }
}

fn build_use_gateway_rows(
    r: &mut ViewRows<AntCmd>,
    i: &AntseedViewInput<'_>,
    act_why: Option<&'static str>,
    ask_act_why: Option<&'static str>,
    wal_why: Option<&'static str>,
) {
    let (rt, w, busy, req_v) = (
        i.runtime.as_ref(),
        i.wallet.as_ref(),
        i.action_busy,
        i.require_verifier,
    );
    let (lock_why, busy_why) = (i.locked.then_some(UNLOCK_TIP), busy.then_some(BUSY_TIP));
    let gw_probe = w.and_then(|x| x.gateway);
    let gw_owned = rt.is_some_and(|x| x.gateway_owned);
    let gw_live = gw_owned || gw_probe.is_some_and(|g| g.reachable);
    let gw_key_ok =
        rt.is_some_and(|x| x.gateway_key_configured) || gw_probe.is_some_and(|g| g.key_configured);
    if let Some(err) = w.and_then(|x| x.error) {
        let lbl = if i.wallet_busy {
            "Checking…"
        } else {
            "Check Wallet"
        };
        r.banner(
            None,
            ViewTone::SecurityOrange,
            "Wallet status unavailable",
            Some(err.to_owned()),
            vec![g("antseed-wallet-retry", lbl, wal_why, AntCmd::LoadWallet)],
        );
    }
    if let Some(x) = rt
        && !x.cli_ok
    {
        let cmd = if x.cli_version.is_some() {
            "npm install -g @antseed/cli@latest"
        } else {
            "npm install -g @antseed/cli"
        };
        let body = format!(
            "Node.js: {} (20+ required) · @antseed/cli: {} (0.1.289+ required for x402 top-ups). {}",
            x.cli_node_version
                .map_or("missing", |v| non_empty(v, "missing")),
            x.cli_version.map_or("missing", |v| non_empty(v, "missing")),
            x.cli_install_hint
        );
        let chk_lbl = if i.runtime_busy {
            "Checking…"
        } else {
            "Check Installation"
        };
        let acts = vec![
            AntCmd::CopyCliInstall(cmd.into()).ghost(lock_why),
            pr(
                "antseed-recheck-cli",
                chk_lbl,
                net_why(i.locked, true, i.runtime_busy || busy),
                AntCmd::RefreshRuntime,
            ),
        ];
        r.banner(
            None,
            ViewTone::InfoBlue,
            "Install @antseed/cli for P2P Buyer & x402 Gateway",
            Some(body),
            acts,
        );
    }
    if let Some(AntseedBuyerProbeOutcome::VerificationFailed { detail }) = i.buyer_probe {
        rban(
            r,
            ViewTone::SecurityOrange,
            "Seller verification failed",
            format!("{detail} Pick another verified seller."),
        );
    }
    let (owned, v_launch) = (rt.is_some_and(|x| x.buyer_owned), i.buyer_verified_launch());
    let needs_v = req_v && !v_launch;
    let bal_lbl = if i.wallet_busy {
        "Checking…"
    } else {
        "Refresh Balances"
    };
    let mut rt_acts = vec![g(
        "antseed-wallet-check",
        bal_lbl,
        wal_why,
        AntCmd::LoadWallet,
    )];
    let (rt_title, rt_desc, rt_help) = if gw_live {
        if gw_owned {
            rt_acts.push(AntCmd::PlainAct("gateway_stop").ghost(busy_why));
        }
        let kl = if gw_key_ok {
            "Rotate Top-Up Key"
        } else {
            "Create Top-Up Key"
        };
        rt_acts.push(g(
            "antseed-gateway-key-setup",
            kl,
            act_why,
            AntCmd::PlainAct("gateway_key_setup"),
        ));
        let desc = if gw_key_ok && gw_probe.and_then(|g| g.topup_enabled) != Some(false) {
            format!(
                "Active · x402 ready · Key {}",
                rt.and_then(|x| x.gateway_key_hint).unwrap_or("saved")
            )
        } else {
            "Active · Create a top-up key to enable automatic x402 funding.".into()
        };
        (
            "Gateway & Paired Buyer",
            desc,
            "Local OpenAI/Anthropic gateway on 127.0.0.1:8379 paired with local buyer on 127.0.0.1:8377.",
        )
    } else {
        rt_acts.push(AntCmd::PlainAct("gateway_bootstrap").primary(ask_act_why));
        if owned {
            rt_acts.push(AntCmd::PlainAct("buyer_stop").ghost(busy_why));
        }
        if !owned || needs_v {
            let lbl = if owned {
                "Restart Buyer (Verified)"
            } else if req_v {
                "Standalone Buyer (Verified)"
            } else {
                "Standalone Buyer"
            };
            rt_acts.push(g(
                "antseed-buyer-start-live",
                lbl,
                ask_act_why,
                AntCmd::BuyerStart(req_v),
            ));
        }
        let desc = if v_launch {
            "Standalone managed buyer active with peer verification.".into()
        } else if needs_v && owned {
            "Restart standalone buyer with verification, or enable Gateway.".into()
        } else {
            format!(
                "Gateway off · Buyer {}",
                title_case_phase(rt.map_or("off", |x| x.buyer_state))
            )
        };
        (
            "Gateway & Local Buyer",
            desc,
            "Supervises the local x402 gateway (127.0.0.1:8379) and buyer proxy (127.0.0.1:8377).",
        )
    };
    let setup_txt = concat!(
        "Antseed Local Gateway (x402 seller-relayed top-ups, no facilitator):\n",
        "Base URL: http://127.0.0.1:8379/v1 (Anthropic clients: http://127.0.0.1:8379)\n",
        "x402 Top-Up: POST http://127.0.0.1:8379/v1/key/topup {\"amount_usd\":\"5\"} with Bearer key (--allow-topup)\n",
        "Cloak Incognito Firewall: http://127.0.0.1:8742/v1 with header X-Cloak-Route: antseed\n",
        "Antseed Skill: https://antseed.com/skill.md"
    );
    rt_acts.push(AntCmd::CopyText("Agent x402 setup", setup_txt.into()).ghost(lock_why));
    r.acts(rt_title, rt_desc, rt_acts).with_help(rt_help);
    r.slot(SLOT_TRY_ASK_INPUT);
    if let Some(out) = i.try_ask_outcome {
        push_try_ask(r, out);
    }
    if let Some(sel) = &i.nav.selected_offer {
        let rt_s = sel
            .route
            .as_deref()
            .map_or(String::new(), |x| format!(" · {x}"));
        r.kv(
            format!("Selected Offer · {}", sel.label),
            format!("{} · {}{rt_s}", sel.provider_id, sel.model_id),
            &sel.price_label,
        )
        .with_help(format!("Offer ID: {}", sel.offer_id));
    } else {
        r.act(
            "No Offer Selected Yet",
            "Filter offers in Network or browse free peer offers.",
            AntCmd::BrowseFree.primary(None),
        );
    }
    r.act(
        "Network",
        "Keep your current filters and sort order.",
        g(
            "antseed-back-to-network",
            "← Back to Network",
            None,
            AntCmd::Tab(AntseedSubTab::Network),
        ),
    );
}

fn build_use_advanced_rows(
    r: &mut ViewRows<AntCmd>,
    i: &AntseedViewInput<'_>,
    res: String,
    act_why: Option<&'static str>,
    pm: Option<(Option<String>, String)>,
    ver_attn: bool,
) {
    let (rt, ver, req_v, busy, tbusy) = (
        i.runtime.as_ref(),
        i.hro.verifier.as_ref(),
        i.require_verifier,
        i.action_busy,
        i.try_ask_busy,
    );
    let vs = ver.map(|v| v.status.as_str());
    r.act("Local Buyer", res, AntCmd::CheckBuyer.ghost(act_why))
        .with_help(format!(
            "Local loopback endpoint: {}",
            i.hro.buyer_loopback_url
        ));
    if let Some(x) = rt
        && x.cli_ok
    {
        let nv = x.cli_node_version.map_or("20+", |v| non_empty(v, "20+"));
        let cv = x
            .cli_version
            .map_or("0.1.289+", |v| non_empty(v, "0.1.289+"));
        r.kv(
            "Antseed CLI",
            format!("Node.js {nv} · @antseed/cli {cv}"),
            "Ready",
        );
    }
    let v_lbl = if req_v {
        "Verification: Required"
    } else {
        "Verification: Antseed settings"
    };
    r.act(
        "Peer Verification",
        verifier_cockpit_summary(ver, req_v).1,
        seg(
            "antseed-require-verifier",
            v_lbl,
            req_v,
            (tbusy || busy).then_some(BUSY_TIP),
            AntCmd::ToggleRequireVerifier,
        ),
    )
    .with_help("Checks seller peer proofs with the pinned @antseed/antseed-verifier plugin.");
    if ver_attn && i.confirming_repair.is_none() {
        let ttl = match vs {
            Some("unsafe_path") => "Unsafe plugins folder",
            Some("drifted") => "Verifier version drift",
            Some("missing") => "Prepare pinned verifier before serving",
            _ => "Verifier version conflict",
        };
        let body = ver
            .and_then(|v| v.detail.clone())
            .or_else(|| pm.as_ref().map(|(_, d)| d.clone()))
            .unwrap_or_else(|| "Pinned verifier needs attention before starting.".into());
        let acts = ver
            .and_then(|v| v.pinned_version.clone())
            .or_else(|| pm.and_then(|(p, _)| p))
            .filter(|_| vs != Some("unsafe_path"))
            .map(|pin| {
                let verb = if vs == Some("drifted") {
                    "Repair"
                } else {
                    "Prepare"
                };
                pr(
                    "antseed-repair-open",
                    format!("{verb} Verifier ({pin})…"),
                    act_why,
                    AntCmd::OpenRepair(pin),
                )
            })
            .into_iter()
            .collect();
        r.banner(None, ViewTone::SecurityOrange, ttl, Some(body), acts);
    }
    if let Some(pin) = i.confirming_repair {
        let body = format!(
            concat!(
                "Authorize with OS owner presence to run `npm install --ignore-scripts ",
                "@antseed/antseed-verifier@{}` in ~/.antseed/plugins and auto-restart ",
                "an owned buyer with --require-verifier."
            ),
            pin
        );
        r.push(ViewRow::Confirm(Box::new(ViewConfirm::new(
            "antseed-repair-confirm-box",
            ViewTone::InfoBlue,
            "Confirm Verifier Preparation",
            Some(body),
            ("antseed-repair-cancel", "Cancel", AntCmd::CancelRepair),
            (
                "antseed-repair-confirm",
                "Confirm with OS Auth & Prepare",
                ViewBtn::Primary,
                act_why.is_some(),
                AntCmd::ConfirmRepair,
            ),
        ))));
    }
    note_row(r, i.verifier_note);
    r.acts(
        "Buyer Deposit Controls",
        "Owner-authenticated Base USDC channel authorization & withdrawals.",
        vec![
            AntCmd::PlainAct("authorize_self").ghost(act_why),
            AntCmd::WithAmount("buyer_withdraw").ghost(act_why),
        ],
    )
    .with_help("Authorizes your Base wallet to withdraw unused USDC from buyer payment channels.");
}

fn build_use_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    let (busy, tbusy, ver, req_v, w) = (
        i.action_busy,
        i.try_ask_busy,
        i.hro.verifier.as_ref(),
        i.require_verifier,
        i.wallet.as_ref(),
    );
    let res = match (i.buyer_probe, i.buyer_probe_err) {
        (
            Some(AntseedBuyerProbeOutcome::Ready {
                model_count,
                model_ids,
            }),
            _,
        ) => {
            let c = plural(*model_count, "model discovered", "models discovered");
            if model_ids.is_empty() {
                c
            } else {
                format!("{c} · {}", end_truncate(&model_ids.join(", "), 48))
            }
        }
        (
            Some(
                AntseedBuyerProbeOutcome::VerifierMismatch { detail, .. }
                | AntseedBuyerProbeOutcome::VerificationFailed { detail },
            ),
            _,
        ) => detail.clone(),
        (Some(AntseedBuyerProbeOutcome::Offline { reason }), _) => reason.clone(),
        (_, Some(reason)) => reason.to_owned(),
        _ => "Local buyer proxy".into(),
    };
    let fmt = |opt: Option<&str>| opt.map_or_else(|| "—".into(), format_usdc_usd_display);
    let addr_sub = w.and_then(|x| x.wallet_address).map_or_else(
        || "Refresh to load Base address".into(),
        |a| format!("Base {}", middle_truncate(a, 14)),
    );
    let w_help = w.and_then(|x| x.wallet_address).map_or_else(
        || "Select Refresh Balances to load your Base buyer wallet.".into(),
        |a| format!("Buyer wallet on Base (Chain 8453): {a}"),
    );
    p.metrics(
        Some("antseed-use-balance-hero"),
        None,
        None,
        vec![
            ViewMetric::new(
                "Credits Available",
                fmt(w.and_then(|x| x.deposits_available)),
                "Ready to spend across peers",
            )
            .with_help("Deposited Base USDC available immediately for peer inference requests."),
            ViewMetric::new(
                "Buyer Base Wallet",
                fmt(w.and_then(|x| x.usdc_balance)),
                addr_sub,
            )
            .with_help(w_help),
            ViewMetric::new(
                "Reserved in Channels",
                fmt(w.and_then(|x| x.deposits_reserved)),
                w.and_then(|x| x.deposit_summary)
                    .map_or_else(|| "Base USDC".into(), |s| end_truncate(s, 42)),
            )
            .with_help(
                "USDC currently locked in active seller payment channels on Base (Chain 8453).",
            ),
        ],
    );
    p.slot(SLOT_X402_TOPUP_BAR);
    let act_why = net_why(i.locked, i.net_ok, busy || i.refresh_busy);
    let ask_act_why = net_why(i.locked, i.net_ok, busy || i.refresh_busy || tbusy);
    let wal_why = net_why(i.locked, i.net_ok, i.wallet_busy);
    let pm = match i.buyer_probe {
        Some(AntseedBuyerProbeOutcome::VerifierMismatch { pinned, detail, .. }) => {
            Some((pinned.clone(), detail.clone()))
        }
        _ => None,
    };
    let vs = ver.map(|v| v.status.as_str());
    let ver_attn = vs
        .is_some_and(|s| s == "drifted" || (s == "missing" && req_v) || s == "unsafe_path")
        || pm.is_some()
        || i.confirming_repair.is_some();
    p.sec(
        "antseed-use-group",
        Some("Gateway & Ask"),
        Some("Run the local Antseed gateway or send a test prompt.".into()),
        |r| build_use_gateway_rows(r, i, act_why, ask_act_why, wal_why),
    );
    let adv_det = if ver_attn {
        "Verifier attention needed · Local buyer probe and deposit controls"
    } else {
        "Local buyer probe, peer verification, CLI status, and deposit controls"
    };
    p.disclosure(
        "antseed-use-advanced",
        "Advanced",
        Some(adv_det.into()),
        i.use_advanced_open || ver_attn,
        AntCmd::ToggleUseAdvanced,
        |r| build_use_advanced_rows(r, i, res, act_why, pm, ver_attn),
    );
}

fn build_serve_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    let (rt, busy) = (i.runtime.as_ref(), i.action_busy);
    let st = title_case_phase(rt.map_or(i.hro.health.seller_state.as_str(), |x| x.seller_state));
    let why = net_why(i.locked, i.net_ok, busy);
    let ctrl = if rt.is_some_and(|x| x.seller_owned) {
        AntCmd::PlainAct("seller_stop").ghost(busy.then_some(BUSY_TIP))
    } else {
        AntCmd::PlainAct("seller_start").primary(why)
    };
    p.rows("antseed-serve-group", |r| {
        r.kv("Direct P2P Seller vs. Colony", "Direct P2P Seller requires a public host:port; Colony needs no port forwarding.", st)
            .with_help("Use Colony for home or laptop serving behind NAT. Use Direct P2P Seller only for a reachable public endpoint.")
            .acts(
                "Managed P2P Seller Process",
                "Launch or register an owned Antseed P2P Seller with OS confirmation.",
                vec![ctrl, AntCmd::PlainAct("seller_register").ghost(why)],
            );
    });
}

fn build_ants_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    let live = i
        .wallet
        .as_ref()
        .and_then(|w| w.ants_summary)
        .unwrap_or("Refresh Balances in Use or stake below after owner confirmation.");
    let (pending, claim) = if i.locked {
        ("Locked".into(), "Locked".into())
    } else {
        let settled = format_usd_micros(i.ledger.settlement.settled_claimable_micro_usd);
        (
            format!("{} pending", i.hro.pending_proposals),
            format!("{settled} USDC claimable"),
        )
    };
    let chain = short_chain(&i.ledger.settlement.chain_label());
    let why = net_why(i.locked, i.net_ok, false);
    p.rows("antseed-ants-group", |r| {
        r.kv("ANTS Staking & Rewards", live, pending)
            .with_help("Stake ANTS tokens or claim accumulated staking rewards on Base.")
            .act(
                "Colony Settlement Ledger",
                format!("{claim} tracked on {chain}."),
                AntCmd::OpenPrivateFunds.ghost(why),
            )
            .with_help(format!(
                "Tracked durably on {} independently of UI receipts.",
                i.ledger.settlement.chain_label()
            ));
        r.slot(SLOT_ANTS_AMOUNT_BAR);
    });
}
