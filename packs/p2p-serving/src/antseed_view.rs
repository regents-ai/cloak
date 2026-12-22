//! Headless declarative view-model projection for `Work -> Antseed`.

use crate::antseed::{
    AntseedBuyerProbeOutcome, AntseedHealthReadout, AntseedMarketReadout, AntseedOfferSelection,
    AntseedOfferSort, AntseedProjectNav, AntseedSubTab, format_colony_session_fields, non_empty,
    serving_posture_summary_from_health, verifier_cockpit_summary,
};
use cloak_core::antseed_mcp::{
    ANTSEED_MCP_PROPOSE_TOOLS, ANTSEED_MCP_READ_TOOLS, AntseedColonyLedgerFile,
};
use cloak_core::colony_e2e::ColonyPlan;
use cloak_core::colony_transport::AntseedTryAskOutcome;
use cloak_pack_sdk::path_safety::{end_truncate, format_bytes, format_usd_micros, plural};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewControl, ViewMetric, ViewPage, ViewRow, ViewRows, ViewTone,
};

pub const SLOT_HANDOFFS: u8 = 0;
pub const SLOT_COLONY_JOIN_INPUT: u8 = 1;
pub const SLOT_COLONY_PAYOUT_INPUT: u8 = 2;
pub const SLOT_TRY_ASK_INPUT: u8 = 3;
pub const SLOT_ANTS_AMOUNT_BAR: u8 = 4;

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
    BackToNetwork,
    OpenLocalModels,
    OpenPrivateFunds,
    PickJoinFile,
    BindLocalModel(String),
    SetFreeQuota(u32),
    PlainAct(&'static str),
    BuyerStart(bool),
    WithAmount(&'static str),
    Propose(&'static str, String),
    CopyPayout(String),
}

pub struct AntseedRuntimeView<'a> {
    pub colony_phase: &'a str,
    pub colony_plan_ready: bool,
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
}

pub struct AntseedWalletView<'a> {
    pub error: Option<&'a str>,
    pub wallet_address: Option<&'a str>,
    pub usdc_balance: Option<&'a str>,
    pub eth_gas_balance: Option<&'a str>,
    pub deposit_summary: Option<&'a str>,
    pub ants_summary: Option<&'a str>,
}

pub struct AntseedViewInput<'a> {
    pub locked: bool,
    pub net_ok: bool,
    pub net_profile: bool,
    pub is_macos: bool,
    pub via_tor: bool,
    pub tor_required: bool,
    pub tor_available: bool,
    pub require_verifier: bool,
    pub refresh_busy: bool,
    pub market_allowed: bool,
    pub action_busy: bool,
    pub try_ask_busy: bool,
    pub wallet_busy: bool,
    pub installed_models: usize,
    pub first_installed_model_id: Option<&'a str>,
    pub installed_model_names: &'a [&'a str],
    pub wallet_positions: usize,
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
    pub has_join_input: bool,
    pub has_payout_input: bool,
    pub has_try_input: bool,
    pub has_ants_input: bool,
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

fn local_models_row(rows: &mut ViewRows<AntCmd>, names: &[&str]) {
    let det = if names.is_empty() {
        "Download or start a local engine in Local → Models to serve Colony.".into()
    } else {
        format!(
            "Ready for zero-download Colony reuse · {}",
            names.join(", ")
        )
    };
    rows.act(
        "Local Models",
        det,
        ViewAction::ghost(
            "antseed-open-local-models",
            "Open Local → Models",
            false,
            AntCmd::OpenLocalModels,
        ),
    );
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

pub fn build_antseed_cockpit_blocks(i: &AntseedViewInput<'_>) -> Vec<ViewBlock<AntCmd>> {
    let mut p = ViewPage::default();
    let h = &i.hro.health;
    let dis = !i.net_ok || i.locked;
    let (pv, ps) = serving_posture_summary_from_health(h, i.net_ok, i.locked);
    let (vv, vs) = verifier_cockpit_summary(i.hro.verifier.as_ref(), i.require_verifier);
    let mv = if !i.ledger.sessions.is_empty() {
        plural(i.ledger.sessions.len(), "active session", "active sessions")
    } else {
        format!(
            "{} local · {} ready",
            h.local_model_count, i.installed_models
        )
    };
    let lsub = h
        .colony_memory_lease_bytes
        .or_else(|| i.ledger.sessions.first().and_then(|x| x.memory_lease_bytes))
        .map_or_else(
            || "No active MemoryGovernor lease".into(),
            |b| format!("{} MemoryGovernor lease", format_bytes(b)),
        );
    let (wv, ws) = if i.locked {
        (
            "Locked".into(),
            "Unlock to inspect settlement ledger".into(),
        )
    } else if i.ledger.ledger_present {
        let st = format_usd_micros(i.ledger.settlement.settled_claimable_micro_usd);
        let lk = i
            .ledger
            .settlement
            .short_payout_wallet()
            .map_or_else(|| "Payout unlinked".into(), |w| format!("Payout {w}"));
        (
            format!("{st} USDC"),
            format!(
                "Claimable · Est. today {} · {lk}",
                format_usd_micros(i.ledger.settlement.pool_est_today_micro_usd)
            ),
        )
    } else {
        let note = if i.wallet_positions > 0 {
            format!(
                "{} in Private Funds · Durable ledger separate from UI receipts",
                plural(i.wallet_positions, "wallet position", "wallet positions")
            )
        } else {
            "Durable settlement ledger · Separate from UI receipts".into()
        };
        ("$0.00 USDC".into(), note)
    };

    let hdr_s = format!(
        "Serve local inference with Antseed Colony · Read: {} · Approval: {}",
        ANTSEED_MCP_READ_TOOLS.join(", "),
        ANTSEED_MCP_PROPOSE_TOOLS.join(", ")
    );
    p.header(
        "Antseed · Serving Inference with Colony",
        Some(hdr_s),
        Vec::new(),
    );
    if let Some(err) = &i.hro.error {
        p.banner(
            None,
            ViewTone::Neutral,
            "Antseed health readout",
            Some(err.clone()),
            Vec::new(),
        );
    }
    p.metrics(
        Some("antseed-cockpit-metrics"),
        None,
        None,
        vec![
            ViewMetric::new("Serving Posture", pv, ps),
            ViewMetric::new("Pinned Verifier", vv, vs),
            ViewMetric::new("Colony & Models", mv, lsub),
            ViewMetric::new("Wallet & Settlement", wv, ws),
        ],
    );
    p.slot(SLOT_HANDOFFS);
    p.tabs(
        "antseed-tab",
        AntseedSubTab::ITEMS
            .iter()
            .map(|&(t, l)| (l.into(), t == i.nav.active_sub_tab, AntCmd::Tab(t)))
            .collect(),
    );

    match i.nav.active_sub_tab {
        AntseedSubTab::Colony => build_colony_tab(&mut p, i, dis),
        AntseedSubTab::Network => build_network_tab(&mut p, i),
        AntseedSubTab::Use => build_use_tab(&mut p, i, dis),
        AntseedSubTab::Serve => build_serve_tab(&mut p, i, dis),
        AntseedSubTab::Ants => build_ants_tab(&mut p, i, dis),
    }

    if matches!(
        i.nav.active_sub_tab,
        AntseedSubTab::Colony | AntseedSubTab::Ants
    ) {
        p.rows("antseed-funds-row", |r| {
            r.act(
                "Private Funds",
                "Inspect Base USDC balances and settlement wallets.",
                ViewAction::ghost(
                    "antseed-funds",
                    "Private Funds…",
                    false,
                    AntCmd::OpenPrivateFunds,
                ),
            );
        });
    }
    p.rows("antseed-health-group", |r| {
        r.kv(
            "Plane-A Operational Health (Read-Only)",
            format!(
                "Colony: {} · Buyer: {} · Seller: {} · Yield: {}",
                h.colony_phase, h.buyer_state, h.seller_state, h.serving_yield_state
            ),
            if h.tool_installed { "Installed" } else { "Not installed" },
        )
        .kv(
            "Honest Serving & Privacy Boundary",
            "Colony uses P-256 E2EE to your local engine (no GPU TEE witness); buyer requests pass through Privacy Shield.",
            "Plane-A isolated",
        );
    });
    p.into_blocks()
}

fn build_colony_tab(p: &mut ViewPage<AntCmd>, i: &AntseedViewInput<'_>, dis: bool) {
    let (h, rt, busy) = (&i.hro.health, i.runtime.as_ref(), i.action_busy);
    let phase = rt.map_or(h.colony_phase.as_str(), |r| r.colony_phase);
    let status = if i.is_macos {
        rt.map(|r| r.colony_phase.replace('_', " "))
            .or_else(|| i.hro.colony_status.as_deref().map(|s| s.replace('_', " ")))
            .unwrap_or_else(|| "Idle".into())
    } else {
        "Gated pending sandbox confinement & drain-stop".into()
    };
    let plan_ok = rt.map_or(h.colony_plan_ready, |r| r.colony_plan_ready);
    let mem = rt
        .and_then(|r| r.colony_memory_lease_bytes)
        .or(h.colony_memory_lease_bytes)
        .map_or_else(|| "No active lease".into(), format_bytes);
    let suf = i
        .hro
        .colony_step
        .as_deref()
        .filter(|_| i.is_macos)
        .map(|s| format!(" {s}"))
        .unwrap_or_default();
    let host = format!(
        "{} · {} · Memory {mem} · {} · {} local · {} downloaded.{suf}",
        if h.host_on_battery {
            "On battery"
        } else {
            "Plugged in"
        },
        if h.host_high_thermal {
            "Running hot"
        } else {
            "Normal temperature"
        },
        if plan_ok {
            "Plan ready"
        } else {
            "Plan incomplete"
        },
        h.local_model_count,
        h.downloaded_cloak_model_count
    );

    p.rows("antseed-colony-group", |r| {
        r.kv("Colony Serving Readiness", host, status);
        note_row(r, i.action_note);
        if let Some(m) = rt.and_then(|x| x.colony_last_message) {
            r.kv("Live Worker Status", m, phase);
        }
        if h.external_colony_running {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "Colony",
                Some("Quit the standalone Antseed Colony app before starting Cloak’s built-in worker.".into()),
                Vec::new(),
            );
        }
        if h.colony_free_limit_needed || rt.is_some_and(|x| x.colony_free_limit_needed) {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "Colony",
                Some("Set Free requests/hr above 0 for the Free pool.".into()),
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
            _ => "Import a Colony Join (.command) file or paste flags below (pure-data parser; never executes shell code).".into(),
        };
        r.act(
            "Colony Join Plan",
            psum,
            ViewAction::ghost("antseed-colony-pick-join", "Import .command File…", dis || busy, AntCmd::PickJoinFile),
        );
        if i.has_join_input {
            r.slot(SLOT_COLONY_JOIN_INPUT);
        }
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
            "Reuse a running loopback local engine (zero extra download) and set hourly free-pool allowance.",
            q_acts,
        );
        let running = matches!(phase, "connecting" | "waiting" | "sharing" | "paused" | "retrying");
        let unsafe_st = !i.is_macos || h.external_colony_running || h.host_high_thermal;
        let ctrl_acts = if running {
            vec![
                if phase == "paused" {
                    ViewAction::primary("antseed-colony-resume", "Resume Colony", dis || busy, AntCmd::PlainAct("colony_resume"))
                } else {
                    ViewAction::ghost("antseed-colony-pause", "Pause Colony", busy, AntCmd::PlainAct("colony_pause"))
                },
                ViewAction::ghost("antseed-colony-stop", "Stop Colony", busy, AntCmd::PlainAct("colony_stop")),
            ]
        } else {
            vec![ViewAction::primary(
                "antseed-colony-start-live",
                "Start Colony (E2EE v3)",
                dis || busy || unsafe_st || !plan_ok,
                AntCmd::PlainAct("colony_start_paid"),
            )]
        };
        r.acts(
            "Built-In Pure-Rust Colony Worker",
            "Acquires a checkpointable MemoryGovernor lease and serves P-256 E2EE v3 requests directly.",
            ctrl_acts,
        );
        if i.ledger.sessions.is_empty() {
            r.kv(
                "Active Colony Sessions",
                "No active Colony sessions recorded yet. Start a downloaded local model or join a pool to serve inference.",
                "Idle",
            );
        } else {
            for s in i.ledger.sessions.iter().take(4) {
                let (t, d, ph) = format_colony_session_fields(s);
                r.kv(t, d, ph);
            }
        }
        let st = &i.ledger.settlement;
        let settled = format_usd_micros(st.settled_claimable_micro_usd);
        let ver_s = if st.pool_contract_verified || rt.is_some_and(|x| x.colony_pool_verified) {
            "Verified pool contract"
        } else {
            "Unverified pool"
        };
        let pay_s = st.short_payout_wallet().map_or_else(
            || "No payout wallet linked yet".into(),
            |w| format!("Linked payout {w}"),
        );
        r.kv(
            "Durable Earnings & Settlement",
            format!(
                "Claimable {settled} · Pending channel {} · Pool estimates (informational): today {}, 7d {}, all-time {}. \
                 {ver_s} on {} · {pay_s}. Separate from UI receipts.",
                format_usd_micros(st.pending_channel_micro_usd),
                format_usd_micros(st.pool_est_today_micro_usd),
                format_usd_micros(st.pool_est_7d_micro_usd),
                format_usd_micros(st.pool_est_total_micro_usd),
                st.chain_label(),
            ),
            format!("{settled} USDC"),
        );
        if i.has_payout_input {
            r.slot(SLOT_COLONY_PAYOUT_INPUT);
        }
        if let Some(code) = i.last_payout_code {
            r.act(
                "Signed Payout Link Code",
                end_truncate(code, 54),
                ViewAction::ghost("antseed-colony-copy-payout", "Copy Code", false, AntCmd::CopyPayout(code.into())),
            );
        }
        local_models_row(r, i.installed_model_names);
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
            i.hro.colony_attestation.clone().filter(|_| i.is_macos),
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
                        false,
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
        if let Some(x) = rt && !x.cli_ok {
            r.banner(
                None,
                ViewTone::InfoBlue,
                "Install @antseed/cli for P2P Buyer",
                Some(format!(
                    "Node.js: {} (20+ required) · @antseed/cli: {} (0.1.278+ required). {}",
                    x.cli_node_version.unwrap_or("missing"),
                    x.cli_version.unwrap_or("missing"),
                    x.cli_install_hint
                )),
                Vec::new(),
            );
        }
        note_row(r, i.action_note);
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
        let v_launch = rt.is_some_and(|x| x.buyer_owned && x.buyer_require_verifier);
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
        if i.has_try_input {
            r.slot(SLOT_TRY_ASK_INPUT);
        }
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
                "Wallet: {} · USDC: {} · Gas: {} · {}",
                end_truncate(w.wallet_address.unwrap_or("none"), 20),
                end_truncate(w.usdc_balance.unwrap_or("unknown"), 16),
                end_truncate(w.eth_gas_balance.unwrap_or("unknown"), 16),
                end_truncate(w.deposit_summary.unwrap_or("no deposit status"), 48)
            ),
            Some(w) => w.error.unwrap_or("Wallet check failed").into(),
            None => "Inspect Base buyer identity, USDC balance, ETH gas, and deposit status (desktop-only).".into(),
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
        )
        .acts(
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
            ViewAction::ghost("antseed-back-to-network", "← Back to Network", false, AntCmd::BackToNetwork),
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
                ViewAction::ghost("antseed-seller-register-live", "Register Seller", dis || busy, AntCmd::PlainAct("seller_register")),
            ],
        );
        local_models_row(r, i.installed_model_names);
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
    p.rows("antseed-ants-group", |r| {
        r.kv(
            "ANTS Staking & Rewards",
            live,
            format!("{} pending", i.hro.pending_proposals),
        )
        .kv(
            "Colony Settlement Ledger",
            format!(
                "Tracked on {} independently of UI receipts.",
                i.ledger.settlement.chain_label()
            ),
            format!(
                "{} USDC claimable",
                format_usd_micros(i.ledger.settlement.settled_claimable_micro_usd)
            ),
        );
        if i.has_ants_input {
            r.slot(SLOT_ANTS_AMOUNT_BAR);
        }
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
