//! Headless declarative view-model projection for `Work -> Antseed`.

use crate::antseed::{
    AntseedBuyerProbeOutcome, AntseedHealthReadout, AntseedMarketReadout, AntseedOfferSelection,
    AntseedOfferSort, AntseedProjectNav, AntseedSubTab, antseed_activity,
    format_colony_session_fields, non_empty, serving_posture_summary_from_health,
    verifier_cockpit_summary,
};
use cloak_core::antseed_mcp::{
    ANTSEED_MCP_PROPOSE_TOOLS, ANTSEED_MCP_READ_TOOLS, AntseedColonyLedgerFile,
};
use cloak_core::antseed_x402::{AntseedGatewayProbe, AntseedPendingTopupSummary};
use cloak_core::colony_e2e::ColonyPlan;
use cloak_core::colony_transport::AntseedTryAskOutcome;
use cloak_pack_sdk::path_safety::{
    end_truncate, format_bytes, format_usd_micros, middle_truncate, plural,
};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewControl, ViewPage, ViewRow, ViewRows, ViewTone,
};

pub const SLOT_HANDOFFS: u8 = 0;
pub const SLOT_COLONY_JOIN_INPUT: u8 = 1;
pub const SLOT_COLONY_PAYOUT_INPUT: u8 = 2;
pub const SLOT_TRY_ASK_INPUT: u8 = 3;
pub const SLOT_ANTS_AMOUNT_BAR: u8 = 4;
pub const SLOT_X402_TOPUP_BAR: u8 = 5;
pub const SLOT_BASE_USDC_QR: u8 = 6;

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
    PlainAct(&'static str),
    BuyerStart(bool),
    WithAmount(&'static str),
    Propose(&'static str, String),
    CopyPayout(String),
    CopyCliInstall(String),
    CopyText(&'static str, String),
    ToggleDepositQr,
    SelectX402Wallet(String),
    OpenPrivateFunds,
    RefreshRuntime,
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
    pub cloak_evm_wallets: &'a [(String, String)],
    pub pending_x402_topup: Option<&'a AntseedPendingTopupSummary>,
    pub ants_summary: Option<&'a str>,
}

pub struct AntseedViewInput<'a> {
    pub locked: bool,
    pub net_ok: bool,
    pub net_profile: bool,
    pub os_name: &'a str,
    pub show_diagnostics: bool,
    pub show_deposit_qr: bool,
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

impl AntseedViewInput<'_> {
    pub fn buyer_verified_launch(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|r| r.buyer_owned && r.buyer_require_verifier)
    }
}

fn os_label(os: &str) -> &'static str {
    match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        _ => "this OS",
    }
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

fn propose_row(
    rows: &mut ViewRows<AntCmd>,
    id: &str,
    label: &str,
    act: &'static str,
    title: &str,
    step: Option<String>,
    dis: bool,
) {
    let detail = step.unwrap_or_else(|| "Requires owner approval.".into());
    rows.act(
        title,
        detail,
        ViewAction::primary(id, label, dis, AntCmd::Propose(act, title.into())),
    );
}

fn settlement_meta(i: &AntseedViewInput<'_>) -> (String, &'static str, String) {
    let st = &i.ledger.settlement;
    let settled = format_usd_micros(st.settled_claimable_micro_usd);
    let verified = if st.pool_contract_verified
        || i.runtime.as_ref().is_some_and(|r| r.colony_pool_verified)
    {
        "Verified pool"
    } else {
        "Unverified pool"
    };
    let payout = st
        .short_payout_wallet()
        .map_or_else(|| "Payout unlinked".into(), |w| format!("Payout {w}"));
    (settled, verified, payout)
}

pub fn antseed_overview_summary(
    i: &AntseedViewInput<'_>,
) -> (&'static str, ViewTone, [(&'static str, String); 4]) {
    if i.locked {
        let locked = ["Colony", "Verifier", "Models", "Claimable"].map(|k| (k, "Locked".into()));
        return ("Locked", ViewTone::SecurityOrange, locked);
    }
    let (h, rt, is_mac) = (&i.hro.health, i.runtime.as_ref(), i.os_name == "macos");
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
    } else if !is_mac && !matches!(h.colony_phase.as_str(), "stopping" | "paused") {
        ("Stopped", ViewTone::Neutral)
    } else {
        (posture, ViewTone::Neutral)
    };
    let phase = rt.map_or(h.colony_phase.as_str(), |r| r.colony_phase);
    let colony = if !matches!(phase, "" | "off" | "idle" | "stopped") {
        phase.replace('_', " ")
    } else if h.external_colony_running {
        "External".into()
    } else if !is_mac {
        "macOS only".into()
    } else if rt.map_or(h.colony_plan_ready, |r| r.colony_plan_ready) && i.installed_models > 0 {
        "Ready".into()
    } else {
        "Idle".into()
    };
    let models = if i.ledger.sessions.is_empty() {
        format!("{} ready", i.installed_models)
    } else {
        plural(i.ledger.sessions.len(), "session", "sessions")
    };
    let verifier = verifier_cockpit_summary(i.hro.verifier.as_ref(), i.require_verifier).0;
    let claim = format_usd_micros(i.ledger.settlement.settled_claimable_micro_usd);
    (
        status,
        tone,
        [
            ("Colony", colony),
            ("Verifier", verifier.into()),
            ("Models", models),
            ("Claimable", format!("{claim} USDC")),
        ],
    )
}

pub fn build_antseed_cockpit_blocks(i: &AntseedViewInput<'_>) -> Vec<ViewBlock<AntCmd>> {
    let mut p = ViewPage::default();
    let dis = !i.net_ok || i.locked;
    if let Some(err) = &i.hro.error {
        p.banner(
            None,
            ViewTone::Neutral,
            "Antseed status issue",
            Some(err.clone()),
            Vec::new(),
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
        AntseedSubTab::Colony => build_colony_tab(&mut p, i, dis),
        AntseedSubTab::Network => build_network_tab(&mut p, i),
        AntseedSubTab::Use => build_use_tab(&mut p, i, dis),
        AntseedSubTab::Serve => build_serve_tab(&mut p, i, dis),
        AntseedSubTab::Ants => build_ants_tab(&mut p, i, dis),
    }

    if i.show_diagnostics {
        build_diagnostics_section(&mut p, i);
    }
    p.into_blocks()
}

fn build_diagnostics_section(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    p.sec("antseed-health-group", Some("Technical Details"), None, |r| {
        if i.locked {
            r.kv(
                "Runtime Health",
                "Unlock Cloak to inspect live worker, host, and settlement details.",
                "Locked",
            );
        } else {
            let (h, rt, st) = (&i.hro.health, i.runtime.as_ref(), &i.ledger.settlement);
            let phase = rt.map_or(h.colony_phase.as_str(), |r| r.colony_phase);
            let mem = rt
                .and_then(|r| r.colony_memory_lease_bytes)
                .or(h.colony_memory_lease_bytes)
                .or_else(|| i.ledger.sessions.first().and_then(|x| x.memory_lease_bytes))
                .map_or_else(|| "no lease".into(), |b| format!("{} lease", format_bytes(b)));
            let (settled, ver, pay) = settlement_meta(i);
            let (gate_val, gate_pre) = if i.os_name == "macos" {
                (phase.replace('_', " "), "")
            } else {
                (
                    format!("Gated on {}", os_label(i.os_name)),
                    "Gated pending sandbox confinement & drain-stop · ",
                )
            };
            let cli = if h.tool_installed { "installed" } else { "missing" };
            let pwr = if h.host_on_battery { "battery" } else { "plugged in" };
            let therm = if h.host_high_thermal { "hot" } else { "normal temp" };
            r.kv(
                "Runtime & Host",
                format!(
                    "{gate_pre}Colony {phase} · Buyer {} · Seller {} · Yield {} · \
                     CLI {cli} · {pwr}, {therm} · {mem} · {} local, {} downloaded",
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
                format!(
                    "Pending {} · Est. today {}, 7d {}, all-time {} · {ver} ({}) · {pay}",
                    format_usd_micros(st.pending_channel_micro_usd),
                    format_usd_micros(st.pool_est_today_micro_usd),
                    format_usd_micros(st.pool_est_7d_micro_usd),
                    format_usd_micros(st.pool_est_total_micro_usd),
                    st.chain_label(),
                ),
                format!("{settled} USDC"),
            );
        }
        r.kv(
            "Privacy Boundary",
            "Colony uses P-256 E2EE to your local engine (no GPU TEE witness); buyer requests pass through Privacy Shield.",
            "Plane-A isolated",
        )
        .mono(
            "antseed-diagnostics-mcp",
            format!(
                "MCP Read: {}\nMCP Approval: {}",
                ANTSEED_MCP_READ_TOOLS.join(", "),
                ANTSEED_MCP_PROPOSE_TOOLS.join(", ")
            ),
        );
    });
}

fn build_colony_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>, dis: bool) {
    let (h, rt, busy) = (&i.hro.health, i.runtime.as_ref(), i.action_busy);
    let (is_mac, os) = (i.os_name == "macos", os_label(i.os_name));
    let phase = rt.map_or(h.colony_phase.as_str(), |r| r.colony_phase);
    let plan_ok = rt.map_or(h.colony_plan_ready, |r| r.colony_plan_ready);

    if !is_mac {
        p.banner(
            Some("antseed-colony-platform-notice"),
            ViewTone::Neutral,
            "Colony hosting requires macOS",
            Some(format!("On {os}, browse offers or prepare a join plan.")),
            vec![ViewAction::ghost(
                "antseed-colony-open-network",
                "Browse Network",
                false,
                AntCmd::Tab(AntseedSubTab::Network),
            )],
        );
    }

    p.rows("antseed-colony-group", |r| {
        let step = i.hro.colony_step.as_deref().map(str::trim);
        if is_mac && let Some(step) = step.filter(|s| !s.is_empty()) {
            r.kv("Colony Status", step, phase.replace('_', " "));
        }
        if let Some(m) = rt.and_then(|x| x.colony_last_message) {
            r.kv("Live Worker Status", m, phase);
        }
        let warns = [
            h.external_colony_running.then_some(
                "Quit the standalone Antseed Colony app before starting Cloak’s built-in worker.",
            ),
            (is_mac && h.host_high_thermal).then_some(
                "Device is running hot. Colony start stays paused until thermals normalize.",
            ),
            (h.colony_free_limit_needed || rt.is_some_and(|x| x.colony_free_limit_needed))
                .then_some("Set Free requests/hr above 0 for the Free pool."),
        ];
        for msg in warns.into_iter().flatten() {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "Colony",
                Some(msg.into()),
                Vec::new(),
            );
        }
        let plan = rt.map(|x| x.colony_plan);
        let psum = match plan {
            Some(pl) if !pl.pool.trim().is_empty() => format!(
                "Pool {} · Service {} · Local {} ({}) · Free {}/hr",
                end_truncate(pl.pool.trim(), 36),
                non_empty(&pl.service, "unset"),
                non_empty(&pl.model_id, "unset"),
                non_empty(&pl.local_base_url, "no loopback URL"),
                pl.free_per_hour
            ),
            _ => "Import a Colony Join (.command or .zip) file or paste flags below. Parsed as data only."
                .into(),
        };
        r.act(
            "Colony Join Plan",
            psum,
            ViewAction::ghost(
                "antseed-colony-pick-join",
                "Import Join (.command / .zip)…",
                dis || busy,
                AntCmd::PickJoinFile,
            ),
        );
        r.slot(SLOT_COLONY_JOIN_INPUT);
        let bid = i.first_installed_model_id.unwrap_or("qwen3.5-9b");
        let cur_free = plan.map_or(0, |pl| pl.free_per_hour);
        let mut q_acts = vec![ViewAction::ghost(
            "antseed-colony-bind-local",
            format!("Use Local ({})", end_truncate(bid, 24)),
            dis || busy,
            AntCmd::BindLocalModel(bid.into()),
        )];
        for q in [0u32, 10, 30, 60] {
            q_acts.push(ViewAction::active(
                format!("antseed-colony-free-{q}"),
                format!("Free {q}/hr"),
                cur_free == q,
                dis || busy,
                AntCmd::SetFreeQuota(q),
            ));
        }
        r.acts(
            "Local Model & Free Quota",
            "Choose an installed local model and hourly free-pool limit.",
            q_acts,
        );
        let running = matches!(
            phase,
            "connecting" | "waiting" | "sharing" | "paused" | "retrying"
        );
        let unsafe_st = !is_mac || h.external_colony_running || h.host_high_thermal;
        let ctrl_acts = if running {
            let paused = phase == "paused";
            let (id, lbl, d, act) = if paused {
                (
                    "antseed-colony-resume",
                    "Resume Colony",
                    dis || busy,
                    "colony_resume",
                )
            } else {
                ("antseed-colony-pause", "Pause Colony", busy, "colony_pause")
            };
            vec![
                ViewAction::active(id, lbl, paused, d, AntCmd::PlainAct(act)),
                ViewAction::ghost(
                    "antseed-colony-stop",
                    "Stop Colony",
                    busy,
                    AntCmd::PlainAct("colony_stop"),
                ),
            ]
        } else {
            vec![ViewAction::primary(
                "antseed-colony-start-live",
                "Start Colony",
                dis || busy || unsafe_st || !plan_ok,
                AntCmd::PlainAct("colony_start_paid"),
            )]
        };
        let worker_ready = rt.is_some_and(|x| x.colony_worker_ready);
        let worker_addr = rt
            .and_then(|x| x.colony_worker_address)
            .or(i.ledger.settlement.worker_address.as_deref());
        let disabled = i.locked || busy;
        if worker_ready {
            let label = worker_addr.map_or_else(|| "Saved here".into(), |a| middle_truncate(a, 18));
            r.act(
                "Colony payout key",
                label,
                ViewAction::ghost("antseed-colony-backup-key", "Back Up…", disabled, AntCmd::ProvisionColonyWorker),
            );
        } else if rt.is_some() {
            if worker_addr.is_some() {
                r.act(
                    "Colony payout key",
                    "Open your backup in Wallet recovery.",
                    ViewAction::ghost("antseed-colony-key-missing", "Open Cloud", disabled, AntCmd::OpenColonyRecovery),
                );
            } else {
                r.act(
                    "Colony payout key",
                    "Required for payouts.",
                    ViewAction::ghost("antseed-colony-create-key", "Create & Back Up…", disabled, AntCmd::ProvisionColonyWorker),
                );
            }
        }
        let worker_det = if is_mac {
            "Serves encrypted requests from your local model and pauses if Cloak needs memory."
                .into()
        } else {
            format!("Not available on {os} yet.")
        };
        r.acts("Colony Worker", worker_det, ctrl_acts);
        if i.ledger.sessions.is_empty() {
            r.kv("Active Colony Sessions", "No active sessions yet.", "Idle");
        } else {
            for s in i.ledger.sessions.iter().take(4) {
                let (t, d, ph) = format_colony_session_fields(s);
                r.kv(t, d, ph);
            }
        }
        let (earn_det, earn_val) = if i.locked {
            (
                "Unlock Cloak to inspect earnings and payout status.".into(),
                "Locked".into(),
            )
        } else {
            let (settled, ver_s, pay_s) = settlement_meta(i);
            let st = &i.ledger.settlement;
            (
                format!(
                    "Est. today {} · {pay_s} · {ver_s} ({})",
                    format_usd_micros(st.pool_est_today_micro_usd),
                    st.chain_label(),
                ),
                format!("{settled} USDC"),
            )
        };
        r.kv("Earnings & Payout", earn_det, earn_val);
        r.slot(SLOT_COLONY_PAYOUT_INPUT);
        if let Some(code) = i.last_payout_code {
            r.act(
                "Signed Payout Link Code",
                end_truncate(code, 54),
                ViewAction::ghost(
                    "antseed-colony-copy-payout",
                    "Copy Code",
                    false,
                    AntCmd::CopyPayout(code.into()),
                ),
            );
        }
        let (verb, act) = match phase {
            "sharing" => ("Pause", "colony_pause"),
            "paused" => ("Resume", "colony_resume"),
            _ => ("Start", "colony_start_paid"),
        };
        propose_row(
            r,
            "antseed-propose-colony",
            &format!("Propose Colony {verb}…"),
            act,
            &format!("{verb} Antseed Colony Serving"),
            i.hro.colony_attestation.clone().filter(|_| is_mac),
            dis || (act != "colony_pause" && unsafe_st),
        );
    });
}

fn build_network_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>) {
    let updated = i
        .mkt
        .updated_at
        .as_deref()
        .and_then(|t| t.parse().ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| format!("Updated {}", t.format("%Y-%m-%d %H:%M UTC")))
        .unwrap_or_else(|| "Refresh to load the latest offers.".into());
    p.rows("antseed-network-group", |r| {
        r.acts(
            "Antscan",
            updated,
            vec![
                ViewAction::active(
                    "antseed-feed-tor",
                    if i.via_tor {
                        "Feed: Tor"
                    } else {
                        "Feed: Direct HTTPS"
                    },
                    i.via_tor,
                    i.tor_required,
                    AntCmd::ToggleFeedTor,
                ),
                ViewAction::primary(
                    "antseed-refresh",
                    if i.refresh_busy {
                        "Loading…"
                    } else {
                        "Refresh"
                    },
                    !i.market_allowed || i.refresh_busy,
                    AntCmd::RefreshMarket,
                ),
            ],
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
                vec![ViewAction::ghost(
                    "antseed-tor-settings",
                    "Open Settings…",
                    false,
                    AntCmd::OpenTorSettings,
                )],
            );
        }
        note_row(r, i.market_note);
        let qt = i.nav.network_query.trim();
        let mut fc = vec![
            ViewAction::active(
                "antseed-net-filter-0",
                "All offers",
                !i.nav.free_only,
                false,
                AntCmd::SetFreeOnly(false),
            ),
            ViewAction::active(
                "antseed-net-filter-1",
                "Browse free offers",
                i.nav.free_only,
                false,
                AntCmd::SetFreeOnly(true),
            ),
        ];
        for (ix, &(s, lbl)) in AntseedOfferSort::ITEMS.iter().enumerate() {
            fc.push(ViewAction::active(
                format!("antseed-net-sort-{ix}"),
                lbl,
                i.nav.sort == s,
                false,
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
            for (ix, o) in i.mkt.offers.iter().enumerate() {
                let active = sel == Some(&o.offer_id);
                r.act(
                    format!("{} · {}", o.label, o.model_id),
                    format!("{} · {} · {}ms", o.provider_id, o.price_label, o.latency_ms),
                    ViewAction::active(
                        format!("antseed-offer-use-{ix}"),
                        if active {
                            "Selected · Use"
                        } else {
                            "Use offer"
                        },
                        active,
                        i.try_ask_busy,
                        AntCmd::UseOffer(o.clone()),
                    ),
                );
            }
        }
    });
}

fn build_use_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>, dis: bool) {
    let (rt, busy, tbusy) = (i.runtime.as_ref(), i.action_busy, i.try_ask_busy);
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
        _ => "Local buyer proxy (127.0.0.1:8377)".into(),
    };
    let disabled = dis || i.refresh_busy || busy;
    let ver = i.hro.verifier.as_ref();
    let req_v = i.require_verifier;
    p.rows("antseed-use-group", |r| {
        r.act(
            &i.hro.buyer_loopback_url,
            res,
            ViewAction::ghost("antseed-check-buyer", "Check Buyer", disabled, AntCmd::CheckBuyer),
        );
        if let Some(x) = rt && x.cli_ok {
            r.kv(
                "Antseed CLI",
                format!("Node.js {} · @antseed/cli {}", x.cli_node_version.unwrap_or(""), x.cli_version.unwrap_or("")),
                "Ready",
            );
        } else if let Some(x) = rt {
            let install_cmd = if x.cli_version.is_some() {
                "npm install -g @antseed/cli@latest"
            } else {
                "npm install -g @antseed/cli"
            };
            r.banner(
                None,
                ViewTone::InfoBlue,
                "Install @antseed/cli for P2P Buyer",
                Some(format!(
                    "Node.js: {} (20+ required) · @antseed/cli: {} (0.1.289+ required for x402 top-ups). {}",
                    x.cli_node_version.unwrap_or("missing"),
                    x.cli_version.unwrap_or("missing"),
                    x.cli_install_hint
                )),
                vec![
                    ViewAction::ghost(
                        "antseed-copy-cli-install",
                        "Copy Install Command",
                        i.locked,
                        AntCmd::CopyCliInstall(install_cmd.into()),
                    ),
                    ViewAction::primary(
                        "antseed-recheck-cli",
                        if i.runtime_busy {
                            "Checking…"
                        } else {
                            "Check Installation"
                        },
                        i.locked || i.runtime_busy || busy,
                        AntCmd::RefreshRuntime,
                    ),
                ],
            );
        }
        if let Some(AntseedBuyerProbeOutcome::VerificationFailed { detail }) = i.buyer_probe {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "Seller verification failed",
                Some(format!("{detail} The local buyer is reachable; pick another verified seller.")),
                Vec::new(),
            );
        }
        r.act(
            "Peer Verification",
            verifier_cockpit_summary(ver, req_v).1,
            ViewAction::active(
                "antseed-require-verifier",
                if req_v { "Verification: Required" } else { "Verification: Antseed settings" },
                req_v,
                tbusy || busy,
                AntCmd::ToggleRequireVerifier,
            ),
        );
        let owned = rt.is_some_and(|x| x.buyer_owned);
        let v_launch = i.buyer_verified_launch();
        let needs_v = req_v && !v_launch;
        let b_stat = if v_launch {
            "Managed buyer started with verification required.".into()
        } else if needs_v && owned {
            "Restart with verification to send. Your draft stays here.".into()
        } else if needs_v {
            "Stop any external buyer, then start a managed buyer with verification. Your draft stays here.".into()
        } else {
            format!("State: {} · Requires OS owner approval to launch.", rt.map_or("unknown", |x| x.buyer_state))
        };
        let mut b_acts = Vec::new();
        if owned {
            b_acts.push(ViewAction::ghost("antseed-buyer-stop-live", "Stop Buyer", busy, AntCmd::PlainAct("buyer_stop")));
        }
        if !owned || needs_v {
            let lbl = if owned {
                "Restart with verification"
            } else if req_v {
                "Start with verification"
            } else {
                "Start Buyer"
            };
            b_acts.push(ViewAction::primary("antseed-buyer-start-live", lbl, disabled || tbusy, AntCmd::BuyerStart(req_v)));
        }
        r.acts("Local Buyer Process", b_stat, b_acts);
        let pm = match i.buyer_probe {
            Some(AntseedBuyerProbeOutcome::VerifierMismatch { pinned, detail, .. }) => Some((pinned.clone(), detail.clone())),
            _ => None,
        };
        let vs = ver.map(|v| v.status.as_str());
        if vs.is_some_and(|s| s == "drifted" || (s == "missing" && req_v) || s == "unsafe_path") || pm.is_some() {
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
                .filter(|_| vs != Some("unsafe_path") && i.confirming_repair.is_none())
                .map(|pin| {
                    let lbl = format!("{} Verifier ({pin})…", if vs == Some("drifted") { "Repair" } else { "Prepare" });
                    ViewAction::primary("antseed-repair-open", lbl, disabled, AntCmd::OpenRepair(pin))
                })
                .into_iter()
                .collect();
            r.banner(None, ViewTone::SecurityOrange, ttl, Some(body), acts);
        }
        if let Some(pin) = i.confirming_repair {
            r.push(ViewRow::Confirm {
                id: "antseed-repair-confirm-box".into(),
                tone: ViewTone::InfoBlue,
                title: "Confirm Verifier Preparation".into(),
                body: Some(format!(
                    concat!(
                        "Authorize with OS owner presence to run `npm install --ignore-scripts ",
                        "@antseed/antseed-verifier@{}` in ~/.antseed/plugins and auto-restart ",
                        "an owned buyer with --require-verifier."
                    ),
                    pin
                )),
                cancel_id: "antseed-repair-cancel".into(),
                cancel_label: "Cancel".into(),
                cancel_cmd: AntCmd::CancelRepair,
                confirm_id: "antseed-repair-confirm".into(),
                confirm_label: "Confirm with OS Auth & Prepare".into(),
                confirm_style: ViewBtn::Primary,
                confirm_disabled: disabled,
                confirm_cmd: AntCmd::ConfirmRepair,
            });
        }
        note_row(r, i.verifier_note);
        r.slot(SLOT_TRY_ASK_INPUT);
        if let Some(out) = i.try_ask_outcome {
            match out {
                AntseedTryAskOutcome::Answer { content, model, prompt_tokens, completion_tokens } => {
                    r.kv(
                        format!("Buyer Answer · {model}"),
                        end_truncate(content, 260),
                        format!("{prompt_tokens} in · {completion_tokens} out"),
                    );
                }
                AntseedTryAskOutcome::VerifierMismatch { detail, .. } => {
                    r.banner(None, ViewTone::SecurityOrange, "Verifier conflict (draft preserved)", Some(detail.clone()), Vec::new());
                }
                AntseedTryAskOutcome::VerificationFailed { detail }
                | AntseedTryAskOutcome::DepositRequired { detail }
                | AntseedTryAskOutcome::Failed { detail } => {
                    r.banner(None, ViewTone::ErrorRed, "Try / Ask failed (draft preserved)", Some(detail.clone()), Vec::new());
                }
            }
        }
        let wsub = match i.wallet.as_ref() {
            Some(w) if w.error.is_none() => format!(
                "Credits: {} USDC · Wallet: {} USDC · Reserved: {} · Address: {} · {}",
                end_truncate(w.deposits_available.unwrap_or("—"), 14),
                end_truncate(w.usdc_balance.unwrap_or("—"), 14),
                end_truncate(w.deposits_reserved.unwrap_or("0"), 12),
                middle_truncate(w.wallet_address.unwrap_or("none"), 18),
                end_truncate(w.deposit_summary.unwrap_or("no deposit status"), 42)
            ),
            Some(w) => w.error.unwrap_or("Wallet check failed").into(),
            None => "Inspect Base buyer credits, USDC wallet, x402 Gateway, and deposit QR.".into(),
        };
        r.act(
            "Base Buyer Wallet & Deposits",
            wsub,
            ViewAction::ghost(
                "antseed-wallet-check",
                if i.wallet_busy { "Checking…" } else { "Check Wallet" },
                dis || i.wallet_busy,
                AntCmd::LoadWallet,
            ),
        );
        let gw_probe = i.wallet.as_ref().and_then(|w| w.gateway);
        let gw_owned = rt.is_some_and(|x| x.gateway_owned);
        let gw_live = gw_owned || gw_probe.is_some_and(|g| g.reachable);
        let gw_key_ok = rt.is_some_and(|x| x.gateway_key_configured)
            || gw_probe.is_some_and(|g| g.key_configured);
        let gw_hint = rt.and_then(|x| x.gateway_key_hint);
        let gw_desc = match (gw_live, gw_key_ok, gw_probe.and_then(|g| g.topup_enabled)) {
            (true, true, Some(false)) => concat!(
                "Running on 127.0.0.1:8379 · Saved key has top-ups disabled — ",
                "create a new --allow-topup key."
            )
            .into(),
            (true, true, _) => format!(
                "Running on 127.0.0.1:8379 · Seller-relayed x402 ready · Key {}",
                gw_hint.unwrap_or("saved")
            ),
            (true, false, _) => concat!(
                "Running on 127.0.0.1:8379 · Create an encrypted Cloak --allow-topup ",
                "key for instant x402 top-ups."
            )
            .into(),
            (false, _, _) => concat!(
                "Stopped · Start Gateway on 127.0.0.1:8379 for seller-relayed x402 ",
                "top-ups, API keys, and card checkout."
            )
            .into(),
        };
        let mut gw_acts = Vec::new();
        if gw_owned {
            gw_acts.push(ViewAction::ghost(
                "antseed-gateway-stop-live",
                "Stop Gateway",
                busy,
                AntCmd::PlainAct("gateway_stop"),
            ));
        } else {
            gw_acts.push(ViewAction::primary(
                "antseed-gateway-start-live",
                "Start Gateway (x402)",
                disabled || tbusy,
                AntCmd::PlainAct("gateway_start"),
            ));
        }
        gw_acts.push(ViewAction::ghost(
            "antseed-gateway-key-setup",
            if gw_key_ok { "Rotate Top-Up Key" } else { "Create Top-Up Key" },
            disabled,
            AntCmd::PlainAct("gateway_key_setup"),
        ));
        gw_acts.push(ViewAction::ghost(
            "antseed-copy-agent-skill",
            "Copy Agent x402 Setup",
            i.locked,
            AntCmd::CopyText(
                "Agent x402 setup",
                concat!(
                    "Antseed Local Gateway (x402 seller-relayed top-ups, no facilitator):\n",
                    "Base URL: http://127.0.0.1:8379/v1 (Anthropic clients: http://127.0.0.1:8379)\n",
                    "x402 Top-Up: POST http://127.0.0.1:8379/v1/key/topup {\"amount_usd\":\"5\"} with Bearer key (--allow-topup)\n",
                    "Cloak Incognito Firewall: http://127.0.0.1:8742/v1 with header X-Cloak-Route: antseed\n",
                    "Antseed Skill: https://antseed.com/skill.md"
                )
                .into(),
            ),
        ));
        r.acts("Antseed Gateway · Decentralized x402", gw_desc, gw_acts);
        let pending_topup = i
            .wallet
            .as_ref()
            .and_then(|w| w.pending_x402_topup)
            .or_else(|| rt.and_then(|x| x.pending_x402_topup));
        if let Some(p) = pending_topup {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                format!("Pending ${} USDC x402 top-up (idempotent)", p.amount_usd_display),
                Some(format!(
                    "{} Resending checks the same authorization on Base — charged at most once.",
                    p.last_message
                )),
                vec![ViewAction::primary(
                    "antseed-x402-resume-pending",
                    "Check / Resume Pending Top-Up",
                    disabled,
                    AntCmd::PlainAct("x402_resume_pending"),
                )],
            );
        }
        r.slot(SLOT_X402_TOPUP_BAR);
        let has_qr = i
            .wallet
            .as_ref()
            .and_then(|w| w.deposit_qr_uri)
            .is_some();
        let mut alt_acts = vec![
            ViewAction::active(
                "antseed-toggle-deposit-qr",
                if i.show_deposit_qr { "Hide Base USDC QR" } else { "Base USDC QR Code" },
                i.show_deposit_qr,
                i.locked || (!has_qr && i.wallet_busy),
                AntCmd::ToggleDepositQr,
            ),
            ViewAction::ghost(
                "antseed-card-console-link",
                "Card Checkout (Console)…",
                disabled,
                AntCmd::PlainAct("gateway_console_link"),
            ),
        ];
        if let Some(addr) = i.wallet.as_ref().and_then(|w| w.wallet_address) {
            alt_acts.push(ViewAction::ghost(
                "antseed-copy-buyer-address",
                "Copy Base Address",
                i.locked,
                AntCmd::CopyText("Base buyer address", addr.to_owned()),
            ));
        }
        r.acts(
            "No x402 Wallet Yet? Fund via Base USDC QR or Card",
            concat!(
                "Scan a USDC-on-Base QR code (auto-sweeps via Antseed sellers, $0.05 fee, ",
                "no ETH needed) or open the owner-only Console card checkout."
            ),
            alt_acts,
        );
        if i.show_deposit_qr {
            r.slot(SLOT_BASE_USDC_QR);
        }
        r.acts(
            "Buyer Deposit Controls",
            "Owner-authenticated Base USDC channel authorization & withdrawals.",
            vec![
                ViewAction::ghost("antseed-buyer-authorize", "Allow Withdrawals", disabled, AntCmd::PlainAct("authorize_self")),
                ViewAction::ghost("antseed-buyer-withdraw", "Withdraw USDC…", disabled, AntCmd::WithAmount("buyer_withdraw")),
            ],
        );
        if let Some(sel) = &i.nav.selected_offer {
            let rt_s = sel.route.as_deref().map(|x| format!(" · {x}")).unwrap_or_default();
            r.kv(
                format!("Selected Offer · {}", sel.label),
                format!("Offer {} · {} · {}{rt_s}", sel.offer_id, sel.provider_id, sel.model_id),
                &sel.price_label,
            );
        } else {
            r.act(
                "No Offer Selected Yet",
                "Filter offers in Network or browse free peer offers.",
                ViewAction::primary("antseed-browse-free-cta", "Browse free offers", false, AntCmd::BrowseFree),
            );
        }
        let unsafe_v = req_v && vs == Some("unsafe_path");
        let bstep = if unsafe_v {
            Some("Remove symlinks inside ~/.antseed/plugins before starting a verified session.".into())
        } else if req_v && matches!(vs, Some("drifted" | "missing")) {
            Some("Prepare the pinned verifier above before starting with verification required.".into())
        } else if req_v {
            Some("Passes --require-verifier so the buyer prepares its pinned verifier before serving.".into())
        } else {
            None
        };
        propose_row(r, "antseed-propose-buyer", "Propose Buyer Start…", "buyer_start", "Start Antseed P2P Buyer", bstep, dis || unsafe_v);
        r.act(
            "Network",
            "Keep these filters and sort order.",
            ViewAction::ghost("antseed-back-to-network", "← Back to Network", false, AntCmd::Tab(AntseedSubTab::Network)),
        );
    });
}

fn build_serve_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>, dis: bool) {
    let (rt, busy) = (i.runtime.as_ref(), i.action_busy);
    let st = rt.map_or(i.hro.health.seller_state.as_str(), |x| x.seller_state);
    let ctrl = if rt.is_some_and(|x| x.seller_owned) {
        ViewAction::ghost(
            "antseed-seller-stop-live",
            "Stop Seller",
            busy,
            AntCmd::PlainAct("seller_stop"),
        )
    } else {
        ViewAction::primary(
            "antseed-seller-start-live",
            "Start Seller",
            dis || busy,
            AntCmd::PlainAct("seller_start"),
        )
    };
    p.rows("antseed-serve-group", |r| {
        r.kv(
            "Direct P2P Seller vs. Colony",
            "Direct P2P Seller requires a public host:port; Colony serves inference with zero port forwarding.",
            st,
        )
        .acts(
            "Managed P2P Seller Process",
            "Launch or register an owned Antseed P2P Seller behind OS owner presence.",
            vec![
                ctrl,
                ViewAction::ghost(
                    "antseed-seller-register-live",
                    "Register Seller",
                    dis || busy,
                    AntCmd::PlainAct("seller_register"),
                ),
            ],
        );
        propose_row(
            r,
            "antseed-propose-seller",
            "Propose Seller Start…",
            "seller_start",
            "Start Antseed P2P Seller",
            i.hro.seller_step.clone(),
            dis,
        );
    });
}

fn build_ants_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>, dis: bool) {
    let live = i
        .wallet
        .as_ref()
        .and_then(|w| w.ants_summary)
        .unwrap_or("Click Check Wallet in Use or Stake below after owner confirmation.");
    let (pending, claim) = if i.locked {
        ("Locked".into(), "Locked".into())
    } else {
        let settled = format_usd_micros(i.ledger.settlement.settled_claimable_micro_usd);
        (
            format!("{} pending", i.hro.pending_proposals),
            format!("{settled} USDC claimable"),
        )
    };
    p.rows("antseed-ants-group", |r| {
        r.kv("ANTS Staking & Rewards", live, pending).kv(
            "Colony Settlement Ledger",
            format!(
                "Tracked on {} independently of UI receipts.",
                i.ledger.settlement.chain_label()
            ),
            claim,
        );
        r.slot(SLOT_ANTS_AMOUNT_BAR);
        propose_row(
            r,
            "antseed-propose-stake",
            "Propose ANTS Stake…",
            "stake",
            "Stake ANTS on Base",
            None,
            dis,
        );
        propose_row(
            r,
            "antseed-propose-reconcile",
            "Propose Earnings Reconcile…",
            "private_funds_reconcile",
            "Reconcile Antseed Earnings in Private Funds",
            None,
            dis,
        );
    });
}
