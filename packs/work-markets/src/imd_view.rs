//! Headless declarative view-model projection for `Work -> IMD`.

use crate::imd::{
    IDENTS, ImdOrderFilter, ImdServiceSnapshot, ImdSpendPolicyInput, OUTPUTS, STEPS,
    format_imd_amount as amt, imd_compare_atomic, imd_parse_watch_batch, imd_shortfalls, payer,
    pol_ready, portfolio, quote_secs, seat_sum, watched,
};
use crate::view_dsl::{
    checkbox, choice_controls, choice_strip, copy_control, ghost_control, pill, primary_control,
    quiet,
};
use cloak_core::credentials::to_eip55_checksum;
use cloak_core::imd::ImdDraftCheckReply;
use cloak_core::imd::eip712::{
    IMD_CANONICAL_PAY_TO, IMD_PERMIT2_CONTRACT, PayerAccountKind, parse_nonzero_address,
};
use cloak_core::imd::models::{ImdPageView, ImdRoute, ImdWatchEntry};
use cloak_core::imd::paid_flow::{ImdPreparedQuote, ImdRemotePreflightResult};
use cloak_core::imd::wallet::ImdOnChainWalletStatus;
use cloak_pack_sdk::path_safety::plural;
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewControl, ViewMetric, ViewPage, ViewRows, ViewTone,
};

pub const SLOT_NOTICES: u8 = 0;
pub const SLOT_WATCH_TARGETS: u8 = 1;
pub const SLOT_WATCH_LABEL: u8 = 2;
pub const SLOT_WATCH_FILTER: u8 = 3;
pub const SLOT_WATCH_VLIST: u8 = 4;
pub const SLOT_LOOKUP_BAR: u8 = 5;
pub const SLOT_EXPLORER_SECTIONS: u8 = 6;
pub const SLOT_PROPOSALS: u8 = 7;
pub const SLOT_SOURCE_IN: u8 = 8;
pub const SLOT_BRIEF_AREA: u8 = 9;
pub const SLOT_FINDINGS: u8 = 10;
pub const SLOT_BLOCKERS: u8 = 11;
pub const SLOT_SUGGESTIONS: u8 = 12;
pub const SLOT_ORDERS_SEARCH: u8 = 13;
pub const SLOT_ORDERS_VLIST: u8 = 14;
pub const SLOT_RPC_IN: u8 = 15;
pub const SLOT_POLICY_FIELDS: u8 = 16;
pub const SLOT_PERMIT_IN: u8 = 17;
pub const SLOT_UNKNOWN_ACTIONS: u8 = 18;
pub const SLOT_QUARANTINE: u8 = 19;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ImdSec {
    #[default]
    Workers,
    Request,
    Activity,
    Settings,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ImdActFlt {
    #[default]
    Network,
    Watching,
    Mine,
}

#[derive(Default)]
pub enum ImdSeats {
    #[default]
    Unchecked,
    NoneOwned,
    Owns(Vec<u64>),
}

pub const SEC_TABS: [(ImdSec, &str); 4] = [
    (ImdSec::Workers, "Workers"),
    (ImdSec::Request, "Request"),
    (ImdSec::Activity, "Activity"),
    (ImdSec::Settings, "Wallet & Settings"),
];

pub const ACT_TABS: [(ImdActFlt, &str); 3] = [
    (ImdActFlt::Network, "Network"),
    (ImdActFlt::Watching, "Watching"),
    (ImdActFlt::Mine, "Mine"),
];

pub const ORD_TABS: [(ImdOrderFilter, &str); 4] = [
    (ImdOrderFilter::All, "All"),
    (ImdOrderFilter::ActionNeeded, "Action needed"),
    (ImdOrderFilter::Active, "Active"),
    (ImdOrderFilter::Settled, "Settled"),
];

#[derive(Clone)]
pub enum ImdCmd {
    SetSec(ImdSec),
    SetActFlt(ImdActFlt),
    SetOrdFlt(ImdOrderFilter),
    ToggleTor,
    Refresh,
    Route(ImdRoute),
    OpenSettings,
    GoMine,
    CreateWallet,
    ApplyPreset,
    Balances,
    CheckLocalSeats,
    AddWatch(String, Option<String>),
    ToggleWatch(String, Option<ImdWatchEntry>),
    DraftChat,
    SetKind(&'static str),
    SetSteps(u32),
    CheckDraft,
    OpenExplorer,
    ToggleReqOptIn(bool),
    Preflight,
    Quote,
    CloseQuote,
    ApproveQuote,
    RecoverOrders,
    ToggleReqOptInPol(bool),
    SavePolicy(ImdSpendPolicyInput),
    TogglePermitOptIn(bool),
    Permit(bool),
}

pub struct ImdViewInput<'a> {
    pub section: ImdSec,
    pub act_flt: ImdActFlt,
    pub ord_flt: ImdOrderFilter,
    pub preview: bool,
    pub online: bool,
    pub busy: bool,
    pub local_busy: bool,
    pub inspect_busy: bool,
    pub watch_busy: bool,
    pub local_nft_busy: bool,
    pub wallet_or_paid_busy: bool,
    pub presence_active: bool,
    pub links_allowed: bool,
    pub via_tor: bool,
    pub cooldown_secs: i64,
    pub reply_live: Option<bool>,
    pub cached_as_of: Option<&'a str>,
    pub back_route: Option<&'a ImdRoute>,
    pub current_route: Option<&'a ImdRoute>,
    pub current_page: Option<&'a ImdPageView>,
    pub snap: Option<&'a ImdServiceSnapshot>,
    pub has_inputs: bool,
    pub local_seats: &'a ImdSeats,
    pub onchain: Option<&'a ImdOnChainWalletStatus>,
    pub contract_bad: bool,
    pub watch_targets_val: &'a str,
    pub watch_label_val: &'a str,
    pub has_watch_filter: bool,
    pub kind: &'static str,
    pub steps: u32,
    pub submitting: bool,
    pub source_url_bad: bool,
    pub brief_empty: bool,
    pub reviewing_proposal: bool,
    pub draft_check: Option<&'a ImdDraftCheckReply>,
    pub preflight: Option<&'a ImdRemotePreflightResult>,
    pub quote: Option<&'a ImdPreparedQuote>,
    pub req_opt_in: bool,
    pub can_quote: bool,
    pub can_pay: bool,
    pub has_orders_search: bool,
    pub req_opt_in_pol: bool,
    pub policy_input: Option<ImdSpendPolicyInput>,
    pub permit_opt_in: bool,
    pub permit_ok: bool,
    pub grant_valid: bool,
    pub has_findings: bool,
    pub has_blockers: bool,
    pub has_suggestions: bool,
    pub has_unknown_actions: bool,
    pub has_quarantine: bool,
}

fn pick<T>(cond: bool, yes: T, no: T) -> T {
    if cond { yes } else { no }
}

fn watch_dis(i: &ImdViewInput<'_>, s: &ImdServiceSnapshot) -> bool {
    i.busy || i.watch_busy || s.watchlist_load_error.is_some()
}

fn can_create_wallet(i: &ImdViewInput<'_>, s: &ImdServiceSnapshot) -> bool {
    !i.busy
        && s.wallet_load_error.is_none()
        && s.wallet_status.as_ref().is_some_and(|w| !w.configured)
}

pub fn build_imd_blocks(i: &ImdViewInput<'_>) -> Vec<ViewBlock<ImdCmd>> {
    use ImdCmd::*;
    let mut page = ViewPage::default();
    page.tabs("imd-section", choice_strip(&SEC_TABS, i.section, SetSec));
    let locked = i.busy || i.watch_busy;
    let (st, tone) = match i.reply_live {
        Some(true) if i.online => ("Live", ViewTone::LiveGreen),
        Some(_) => ("Last known", ViewTone::Neutral),
        None => ("Cached", ViewTone::Neutral),
    };
    let mut hdr_ctrls = vec![pill(st, tone)];
    if let Some(as_of) = i.cached_as_of {
        hdr_ctrls.push(quiet(format!("As of {as_of}")));
    }
    hdr_ctrls.push(ghost_control(
        "imd-transport",
        pick(i.via_tor, "IMD: Tor", "IMD: Direct HTTPS"),
        locked,
        ToggleTor,
    ));
    hdr_ctrls.push(ghost_control(
        "imd-refresh",
        pick(i.inspect_busy, "Cancel", "Refresh"),
        !i.inspect_busy && locked,
        Refresh,
    ));
    page.rows("imd-header-actions", |r| {
        r.ctrls("IMD", "", hdr_ctrls);
        if let Some(par) = i.back_route {
            r.act(
                "Navigation",
                "",
                ViewAction::ghost("imd-back", "Back", false, Route(par.clone())),
            );
            if let Some(cur) = i.current_route {
                r.mono("imd-route", cur.cache_key());
            }
        }
    });
    page.slot(SLOT_NOTICES);
    if i.cooldown_secs > 0 {
        page.banner(
            None,
            ViewTone::SecurityOrange,
            format!(
                "IMD paused network requests. Retry in {} seconds.",
                i.cooldown_secs
            ),
            None,
            vec![],
        );
    }
    let Some(s) = i.snap.filter(|_| i.has_inputs) else {
        page.quiet(pick(
            i.local_busy,
            "Reading saved IMD records…",
            "Refresh to read saved IMD records.",
        ));
        return page.into_blocks();
    };
    for (err, ttl) in [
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
        if let Some(d) = err {
            page.banner(None, ViewTone::ErrorRed, ttl, Some(d.clone()), vec![]);
        }
    }
    if !i.preview && !i.online && i.cooldown_secs == 0 {
        let why = s
            .capabilities
            .blocked_reason
            .as_deref()
            .unwrap_or("Check your connection and refresh IMD to resume network requests.");
        page.banner(
            None,
            ViewTone::Neutral,
            why,
            None,
            vec![ViewAction::ghost(
                "imd-settings",
                "Open Settings",
                false,
                OpenSettings,
            )],
        );
    }
    if i.presence_active {
        page.quiet("Waiting for system confirmation…");
    } else if i.wallet_or_paid_busy {
        page.quiet("Updating IMD…");
    }
    match i.section {
        ImdSec::Workers => {
            build_guidance(&mut page, s, i);
            build_watchlist(&mut page, s, i);
            build_explorer(&mut page, s, i);
        }
        ImdSec::Request => build_request(&mut page, s, i),
        ImdSec::Activity => {
            page.tabs(
                "imd-activity",
                choice_strip(&ACT_TABS, i.act_flt, SetActFlt),
            );
            match i.act_flt {
                ImdActFlt::Network => build_explorer(&mut page, s, i),
                ImdActFlt::Watching => build_watchlist(&mut page, s, i),
                ImdActFlt::Mine => build_orders(&mut page, s, i),
            }
        }
        ImdSec::Settings => build_settings(&mut page, s, i),
    }
    page.into_blocks()
}

fn push_unblock(r: &mut ViewRows<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    use ImdCmd::*;
    if s.has_uncertain_orders {
        let n = plural(s.action_graph.uncertain_order_count, "order", "orders");
        r.banner(
            None,
            ViewTone::SecurityOrange,
            format!("{n} awaiting confirmation. Reconcile before paying or changing Permit2."),
            None,
            vec![ViewAction::primary(
                "imd-reconcile-link",
                "Reconcile Orders",
                false,
                GoMine,
            )],
        );
        return;
    }
    let wl = || {
        Some(ghost_control(
            "imd-wallet-link",
            "Open Wallet & Settings",
            false,
            SetSec(ImdSec::Settings),
        ))
    };
    let (note, act): (&str, Option<ViewControl<ImdCmd>>) =
        if s.wallet_load_error.is_some() || s.journal_load_error.is_some() {
            (
                "Restore access to the wallet and payment history before you pay.",
                wl(),
            )
        } else if payer(s).is_none() {
            (
                "Create a separate wallet to pay for IMD requests.",
                Some(primary_control(
                    "imd-create",
                    "Create IMD Wallet",
                    !can_create_wallet(i, s),
                    CreateWallet,
                )),
            )
        } else if !pol_ready(s) {
            (
                "Choose a recipient and spending limits before requesting a quote.",
                Some(ghost_control(
                    "imd-preset",
                    "Trust IMD Treasury (5 / 25 IMD)",
                    i.busy || s.journal_load_error.is_some(),
                    ApplyPreset,
                )),
            )
        } else if i.contract_bad {
            (
                "IMD does not support contract wallets. Use an EOA or EIP-7702 account.",
                wl(),
            )
        } else if let Some(st) = i.onchain {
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
                Some(ghost_control(
                    "imd-balances",
                    "Refresh Balances",
                    i.busy || !i.online,
                    Balances,
                )),
            )
        };
    r.ctrls("Readiness", note, act.into_iter().collect());
}

fn push_seats_row(r: &mut ViewRows<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    let txt = match i.local_seats {
        ImdSeats::Unchecked => "Checking shares the requester address with IMD.".into(),
        ImdSeats::NoneOwned => "No Seat NFTs found in the requester wallet.".into(),
        ImdSeats::Owns(ids) => format!("Requester wallet · {}", seat_sum(ids)),
    };
    let dis = !i.online || i.local_nft_busy || s.watchlist_load_error.is_some();
    let lbl = pick(i.local_nft_busy, "Checking…", "Check Local Seat NFTs");
    r.act(
        "Local Seat NFTs",
        txt,
        ViewAction::ghost("imd-check-seats", lbl, dis, ImdCmd::CheckLocalSeats),
    );
}

fn push_order_lock(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot) {
    if s.has_uncertain_orders {
        page.banner(
            None,
            ViewTone::SecurityOrange,
            "A payment was interrupted. Permit2 changes are locked until you reconcile the uncertain orders.",
            None,
            vec![ViewAction::primary(
                "imd-uncertain-orders",
                "Go to Activity → Mine",
                false,
                ImdCmd::GoMine,
            )],
        );
    }
}

fn build_guidance(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    page.sec(
        "imd-guidance",
        Some("What you can do right now"),
        Some(
            "You can hire the swarm without a Seat NFT. Keep seats in your external wallet and watch its 0x address or #seat IDs."
                .into(),
        ),
        |r| {
            r.kv("Watchlist", "", portfolio(&s.watchlist));
            push_unblock(r, s, i);
            if payer(s).is_some() {
                push_seats_row(r, s, i);
            }
            r.act(
                "Start a request",
                "",
                ViewAction::primary(
                    "imd-open-request",
                    "Open Request",
                    false,
                    ImdCmd::SetSec(ImdSec::Request),
                ),
            );
        },
    );
}

fn build_watchlist(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    let dis = watch_dis(i, s);
    let valid = imd_parse_watch_batch(i.watch_targets_val).is_some();
    let bad = !i.watch_targets_val.is_empty() && !valid;
    page.sec(
        "imd-watches",
        Some("Watched wallets and seats"),
        Some(portfolio(&s.watchlist)),
        |r| {
            r.slot(SLOT_WATCH_TARGETS).slot(SLOT_WATCH_LABEL);
            if bad {
                r.kv("", "Check each 0x address and numeric seat ID.", "");
            }
            r.act(
                "Add targets",
                "",
                ViewAction::primary(
                    "imd-watch-add",
                    "Add to Watchlist",
                    dis || !valid,
                    ImdCmd::AddWatch(
                        i.watch_targets_val.to_owned(),
                        (!i.watch_label_val.is_empty()).then(|| i.watch_label_val.to_owned()),
                    ),
                ),
            );
            if i.has_watch_filter {
                r.slot(SLOT_WATCH_FILTER);
            }
        },
    );
    if !s.watchlist.is_empty() {
        page.slot(SLOT_WATCH_VLIST);
    }
}

fn build_explorer(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    page.sec(
        "imd-explorer-head",
        Some("Find a seat, wallet, job or goal"),
        Some("Use a #seat, 0x address, job or goal UUID, or an explorer.imd.fun link.".into()),
        |r| {
            r.slot(SLOT_LOOKUP_BAR);
        },
    );
    let (Some(pv), Some(route)) = (i.current_page, i.current_route) else {
        page.empty(
            "imd-no-page",
            "No results saved for this view",
            "Refresh when connected to IMD, or inspect a saved wallet or seat.",
        );
        return;
    };
    let mut acts = vec![ViewAction::ghost(
        "imd-chat",
        "Draft in Chat",
        i.preview,
        ImdCmd::DraftChat,
    )];
    let raw = match route {
        ImdRoute::Wallet(a) => Some(a.clone()),
        ImdRoute::Worker(n) => Some(format!("#{n}")),
        _ => None,
    };
    if let Some(raw) = raw {
        let ex = watched(s, route).cloned();
        let lbl = pick(ex.is_some(), "Watching ✓", "Add to Watchlist");
        acts.push(ViewAction::ghost(
            "imd-watch-current",
            lbl,
            watch_dis(i, s),
            ImdCmd::ToggleWatch(raw, ex),
        ));
    }
    page.rows("imd-explorer-act", |r| {
        r.mono("imd-summary", &pv.summary).acts("Actions", "", acts);
    });
    page.slot(SLOT_EXPLORER_SECTIONS);
}

fn build_request(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    use ImdCmd::*;
    push_order_lock(page, s);
    page.slot(SLOT_PROPOSALS);
    if i.reviewing_proposal {
        page.quiet("Reviewing an agent proposal. Editing it creates a separate request.");
    }
    let frozen = i.preview || i.submitting;
    let klbl = OUTPUTS
        .iter()
        .find(|(k, _)| *k == i.kind)
        .map_or(i.kind, |(_, t)| *t);
    page.sec("imd-compose", Some("Request output"), None, |r| {
        if frozen {
            r.kv("Output format", "", klbl);
        } else {
            r.ctrls(
                "Output format",
                "",
                choice_controls("imd-kind", OUTPUTS, i.kind, false, SetKind),
            );
        }
        if i.kind == "research_goal" {
            let note =
                "Purchased child jobs, schedules, claims and deployments are disabled in Cloak v1.";
            if frozen {
                r.kv("Maximum research steps", note, i.steps.to_string());
            } else {
                r.ctrls(
                    "Maximum research steps",
                    note,
                    choice_controls("imd-steps", STEPS, i.steps, false, SetSteps),
                );
            }
        }
        r.slot(SLOT_SOURCE_IN).slot(SLOT_BRIEF_AREA).act(
            "Disclosure check",
            "",
            ViewAction::primary(
                "imd-disclosure",
                "Run Disclosure Check",
                i.busy || i.source_url_bad || i.brief_empty,
                CheckDraft,
            ),
        );
    });
    if let Some(chk_rep) = i.draft_check {
        let ok = chk_rep.disclosure_scan.passed;
        let acts = if ok {
            vec![ViewAction::ghost(
                "imd-open-explorer",
                "Open on explorer.imd.fun ↗",
                i.busy || !i.links_allowed,
                OpenExplorer,
            )]
        } else {
            vec![]
        };
        page.banner(
            None,
            pick(ok, ViewTone::LiveGreen, ViewTone::SecurityOrange),
            pick(
                ok,
                "Disclosure check passed",
                "Disclosure blocked. Edit the brief or URL and check again.",
            ),
            Some(chk_rep.boundary_notice.clone()),
            acts,
        );
        if i.has_findings {
            page.slot(SLOT_FINDINGS);
        }
    }
    let disc_ok = i.draft_check.is_some_and(|d| d.disclosure_scan.passed);
    page.sec(
        "imd-paid",
        Some("Paid request"),
        Some(
            "Preflight sends the checked brief and public URL to IMD. Payment requires a separate system confirmation."
                .into(),
        ),
        |r| {
            if !s.has_uncertain_orders {
                push_unblock(r, s, i);
            }
            r.ctrls(
                "Mainnet confirmation",
                "",
                vec![checkbox(
                    "imd-request-opt",
                    "Allow Ethereum Mainnet IMD spend for this request",
                    i.req_opt_in,
                    i.busy,
                    ToggleReqOptIn(!i.req_opt_in),
                )],
            )
            .acts(
                "Preflight & Quote",
                "",
                vec![
                    ViewAction::ghost(
                        "imd-preflight",
                        "Check Preflight",
                        i.busy || !i.online || !disc_ok,
                        Preflight,
                    ),
                    ViewAction::primary("imd-quote", "Request Quote", !i.can_quote, Quote),
                ],
            );
            if let Some(pre) = i.preflight {
                let ready = pre.blockers.is_empty()
                    && !pre.proposes_purchased_child_jobs
                    && pre.kind == i.kind;
                let st = pre
                    .effective_max_steps
                    .map_or_else(String::new, |n| format!("Up to {n} research steps"));
                r.kv(pick(ready, "Preflight ready", "Preflight blocked"), st, "");
                if let Some(sum) = &pre.plan_summary {
                    r.mono("imd-plan", sum);
                }
            }
        },
    );
    if i.has_blockers {
        page.slot(SLOT_BLOCKERS);
    }
    if i.has_suggestions {
        page.slot(SLOT_SUGGESTIONS);
    }
    if let Some(q) = i.quote {
        build_quote_card(page, q, i);
    }
}

fn build_quote_card(page: &mut ViewPage<ImdCmd>, q: &ImdPreparedQuote, i: &ImdViewInput<'_>) {
    use ImdCmd::*;
    let (r, secs) = (&q.review, quote_secs(q));
    let exp = if secs == 0 {
        "Expired".into()
    } else if i.preview {
        "Preview quote · expires January 1, 2100".into()
    } else {
        format!("Expires in {secs} seconds")
    };
    let issues = imd_shortfalls(i.contract_bad, i.onchain, q);
    page.sec(
        "imd-quote-review",
        Some(&format!("Review payment · {}", amt(&r.amount_atomic, "IMD"))),
        Some(format!("Ethereum Mainnet (eip155:1) · {exp}")),
        |rows| {
            rows.mono("imd-action", format!("{} · Order {}", r.action, q.order_id));
            for (id, lbl, val) in [
                ("imd-pay-to", "Recipient", r.pay_to.as_str()),
                ("imd-payer", "From", r.payer.as_str()),
                ("imd-quote-id", "Quote ID", r.quote_id.as_str()),
                ("imd-hash", "Reviewed payload hash", q.reviewed_payload_hash.as_str()),
            ] {
                rows.ctrls(
                    lbl,
                    val,
                    vec![copy_control(format!("{id}-copy"), "Copy", val, i.preview)],
                );
            }
            if !r.pay_to.eq_ignore_ascii_case(IMD_CANONICAL_PAY_TO) {
                rows.banner(
                    None,
                    ViewTone::SecurityOrange,
                    "This recipient differs from the verified IMD treasury. Check the address before paying.",
                    None,
                    vec![],
                );
            }
            if secs == 0 {
                rows.banner(
                    None,
                    ViewTone::SecurityOrange,
                    "Quote expired. Request a fresh quote to continue.",
                    None,
                    vec![],
                );
            }
            for issue in &issues {
                rows.banner(None, ViewTone::SecurityOrange, *issue, None, vec![]);
            }
            let mut acts = vec![
                ViewAction::primary("imd-pay", "Approve & Pay", !i.can_pay, ApproveQuote),
                ViewAction::ghost("imd-quote-close", "Close", false, CloseQuote),
            ];
            if !issues.is_empty() {
                acts.push(ViewAction::ghost(
                    "imd-balances",
                    "Refresh Balances",
                    i.busy || !i.online,
                    Balances,
                ));
                acts.push(ViewAction::ghost(
                    "imd-quote-wallet",
                    "Open Wallet & Settings",
                    false,
                    SetSec(ImdSec::Settings),
                ));
            }
            rows.acts("Payment Approval", "", acts);
        },
    );
}

fn build_orders(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    let dis = i.busy || !i.online || payer(s).is_none() || s.journal_load_error.is_some();
    page.header(
        "My orders",
        None,
        vec![ghost_control(
            "imd-recover",
            "Recover Past Orders",
            dis,
            ImdCmd::RecoverOrders,
        )],
    );
    page.tabs(
        "imd-orders-filter",
        choice_strip(&ORD_TABS, i.ord_flt, ImdCmd::SetOrdFlt),
    );
    if s.orders.is_empty() {
        page.empty(
            "imd-no-orders",
            "No orders saved",
            "Recover past orders with the requester wallet, or start a new request.",
        );
        return;
    }
    if i.has_orders_search {
        page.slot(SLOT_ORDERS_SEARCH);
    }
    page.slot(SLOT_ORDERS_VLIST);
}

fn build_settings(page: &mut ViewPage<ImdCmd>, s: &ImdServiceSnapshot, i: &ImdViewInput<'_>) {
    use ImdCmd::*;
    let dis = i.busy || s.journal_load_error.is_some();
    let opt_need = s.policy.as_ref().is_none_or(|p| p.mainnet_opt_in_required);
    let perm_dis = !i.permit_ok || !i.grant_valid || (opt_need && !i.permit_opt_in);
    page.sec(
        "imd-wallet",
        Some("Dedicated IMD requester wallet"),
        Some(
            "This Ethereum wallet pays for requests. Include it in your next .cloakvault backup."
                .into(),
        ),
        |r| {
            if let Some(addr) = payer(s) {
                let chk_addr = parse_nonzero_address(addr)
                    .map(|b| to_eip55_checksum(&b))
                    .unwrap_or_else(|_| addr.to_owned());
                r.mono("imd-wallet-address", &chk_addr).ctrls(
                    "Ethereum address",
                    "",
                    vec![copy_control(
                        "imd-wallet-address-copy",
                        "Copy",
                        &chk_addr,
                        i.preview,
                    )],
                );
                if let Some(ws) = &s.wallet_status {
                    let b = &ws.backing;
                    if b.is_os_managed {
                        r.ctrls(
                            "Key backing",
                            "",
                            vec![pill(
                                format!("OS Keychain · {}", b.label),
                                ViewTone::Neutral,
                            )],
                        );
                    } else {
                        r.banner(
                            None,
                            ViewTone::SecurityOrange,
                            format!("{} · {}", b.label, b.description),
                            None,
                            vec![],
                        );
                    }
                }
                r.slot(SLOT_RPC_IN).act(
                    "Balances",
                    "",
                    ViewAction::ghost(
                        "imd-balances",
                        "Refresh Balances",
                        i.busy || !i.online,
                        Balances,
                    ),
                );
                push_seats_row(r, s, i);
            } else if s.wallet_load_error.is_none() {
                r.act(
                    "Wallet setup",
                    "",
                    ViewAction::primary(
                        "imd-create",
                        "Create Dedicated IMD Wallet",
                        !can_create_wallet(i, s),
                        CreateWallet,
                    ),
                );
            }
            if i.contract_bad {
                r.banner(
                    None,
                    ViewTone::SecurityOrange,
                    "Contract wallets are unsupported. Use an EOA or an EIP-7702 wallet.",
                    None,
                    vec![],
                );
            }
        },
    );
    if let Some(st) = i.onchain {
        let acct = match st.payer_kind {
            PayerAccountKind::Eoa => "EOA",
            PayerAccountKind::Eip7702Delegated => "EIP-7702",
        };
        page.metrics(
            None,
            None,
            None,
            vec![
                ViewMetric::new(
                    "IMD Balance",
                    amt(&st.token_balance_atomic, "IMD"),
                    "Ethereum Mainnet",
                ),
                ViewMetric::new(
                    "ETH Gas Balance",
                    amt(&st.eth_balance_wei, "ETH"),
                    "For transaction fees",
                ),
                ViewMetric::new(
                    "Permit2 Allowance",
                    amt(&st.permit2_allowance_atomic, "IMD"),
                    "Current limit",
                ),
                ViewMetric::new("Account Type", acct, "Requester wallet"),
            ],
        );
        for (bad, msg) in [
            (
                !st.has_minimum_gas,
                "Low gas balance. Add ETH on Ethereum Mainnet.",
            ),
            (
                st.unlimited_allowance_detected,
                "Unlimited Permit2 allowance detected. Revoke it and set a bounded amount.",
            ),
        ] {
            if bad {
                page.banner(None, ViewTone::SecurityOrange, msg, None, vec![]);
            }
        }
    }
    push_order_lock(page, s);
    page.sec(
        "imd-limits",
        Some("Spending limits & Bounded Permit2 allowance"),
        None,
        |r| {
            r.act(
                "Treasury preset",
                "",
                ViewAction::ghost(
                    "imd-preset",
                    "Use Verified IMD Treasury (5 / 25 IMD)",
                    dis,
                    ApplyPreset,
                ),
            )
            .slot(SLOT_POLICY_FIELDS)
            .ctrls(
                "Mainnet opt-in",
                "",
                vec![checkbox(
                    "imd-required",
                    "Require explicit Mainnet opt-in",
                    i.req_opt_in_pol,
                    dis,
                    ToggleReqOptInPol(!i.req_opt_in_pol),
                )],
            );
            if let Some(pol_in) = &i.policy_input {
                r.act(
                    "Spend policy",
                    "",
                    ViewAction::primary("imd-save-policy", "Save Spend Policy", dis, SavePolicy(pol_in.clone())),
                );
            } else {
                r.kv(
                    "",
                    "Enter a nonzero 0x recipient and decimal caps. The per-request cap cannot exceed the cumulative cap.",
                    "",
                )
                .act(
                    "Spend policy",
                    "",
                    ViewAction::primary(
                        "imd-save-policy",
                        "Save Spend Policy",
                        true,
                        SavePolicy(ImdSpendPolicyInput {
                            recipient: String::new(),
                            per_request_cap_atomic: String::new(),
                            cumulative_cap_atomic: String::new(),
                            mainnet_opt_in_required: i.req_opt_in_pol,
                        }),
                    ),
                );
            }
            r.kv(
                "Permit2 gas note",
                "Approval and revocation are Ethereum transactions and cost ETH for gas.",
                "",
            )
            .mono("imd-spender", format!("Spender {IMD_PERMIT2_CONTRACT}"))
            .slot(SLOT_PERMIT_IN)
            .ctrls(
                "Permit2 confirmation",
                "",
                vec![checkbox(
                    "imd-permit-opt",
                    "Allow this Ethereum Mainnet Permit2 approval",
                    i.permit_opt_in,
                    dis,
                    TogglePermitOptIn(!i.permit_opt_in),
                )],
            )
            .acts(
                "Permit2 actions",
                "",
                vec![
                    ViewAction::ghost("imd-revoke", "Revoke Permit2 (0)", !i.permit_ok, Permit(true)),
                    ViewAction::primary("imd-permit", "Approve Permit2", perm_dis, Permit(false)),
                ],
            );
        },
    );
    build_watchlist(page, s, i);
    page.sec("imd-identities", Some("Four IMD identities"), None, |r| {
        for (title, detail, value) in IDENTS {
            r.kv(title, detail, value);
        }
    });
    let cache_s = format!(
        "{} cached pages · {} quarantined files · Tor endpoint {}",
        s.cached_pages.len(),
        s.quarantined_items.len(),
        pick(s.tor_endpoint_ready, "Ready", "Unavailable"),
    );
    page.sec(
        "imd-diagnostics",
        Some("Protocol and capabilities"),
        None,
        |r| {
            r.mono("imd-capabilities", &s.capabilities.summary)
                .kv("Cache & Tor", cache_s, "");
        },
    );
    if i.has_unknown_actions {
        page.slot(SLOT_UNKNOWN_ACTIONS);
    }
    if i.has_quarantine {
        page.slot(SLOT_QUARANTINE);
    }
}
