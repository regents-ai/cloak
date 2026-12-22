//! Pure IMD domain constants, policy/seat/quote helpers, and BreakUi preview fixture builder.

use chrono::{DateTime, Utc};
use cloak_core::imd::{
    CachedImdSnapshot, ImdActionGraph, ImdDraftCheckReply,
    eip712::{
        IMD_CANONICAL_PAY_TO, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, IMD_MAINNET_TOKEN_DECIMALS,
        PayerAccountKind, ReviewedPaymentInput,
    },
    journal::{
        ImdTokenCapRule, ImdTokenSpendPolicy, OrderAdmissionTrack as Adm, OrderPaymentTrack as Pay,
    },
    models::{
        ImdCapabilityMatrix, ImdFactRow, ImdListRow, ImdPageSection, ImdPageView, ImdProgress,
        ImdRoute, ImdTone, ImdWatchEntry, MIN_VALID_UNIX_SECS,
    },
    paid_flow::{
        ImdOrderStatusSummary as Order, ImdPreparedQuote, ImdProposalState,
        ImdRemotePreflightResult, ImdRequestProposal,
    },
    wallet::{ImdLocalWalletStatus, ImdOnChainWalletStatus},
};
use cloak_core::storage::{SecretBacking, SecretBackingStatus};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const DEC: u8 = IMD_MAINNET_TOKEN_DECIMALS;

pub const OUTPUTS: &[(&str, &str)] = &[
    ("report", "Report"),
    ("website", "Website"),
    ("research_goal", "Research Goal"),
];

pub const STEPS: &[(u32, &str)] = &[
    (1, "1"),
    (2, "2"),
    (3, "3"),
    (4, "4"),
    (5, "5"),
    (6, "6"),
    (7, "7"),
    (8, "8"),
];

pub const IDENTS: [(&str, &str, &str); 4] = [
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

pub fn cap_rule(p: &ImdTokenSpendPolicy) -> Option<&ImdTokenCapRule> {
    p.rules.get(&ImdTokenCapRule::key(
        IMD_MAINNET_CHAIN_ID,
        IMD_MAINNET_TOKEN,
    ))
}

pub fn quote_secs(q: &ImdPreparedQuote) -> u64 {
    let e = q.review.expires_at;
    if e < MIN_VALID_UNIX_SECS as u64 {
        0
    } else {
        e.saturating_sub(Utc::now().timestamp().max(0) as u64)
    }
}

pub fn owned_seats(page: &ImdPageView) -> Vec<u64> {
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

pub fn parse_rate_limit_until(msg: &str) -> Option<DateTime<Utc>> {
    msg.split_once("until ")
        .and_then(|(_, t)| t.split_once(')'))
        .and_then(|(d, _)| DateTime::parse_from_rfc3339(d).ok())
        .map(|d| d.with_timezone(&Utc))
}

pub struct ImdPreviewSeed<'a> {
    pub n_rows: usize,
    pub worst: bool,
    pub worst_name: &'a str,
    pub worst_hash: &'a str,
    pub worst_cjk: &'a str,
    pub worst_markup: &'a str,
    pub worst_emoji: &'a str,
    pub worst_url: &'a str,
}

pub struct ImdPreviewBundle {
    pub watchlist: Vec<ImdWatchEntry>,
    pub cached_pages: BTreeMap<String, CachedImdSnapshot>,
    pub quarantined_items: Vec<(String, u64)>,
    pub wallet_status: Option<ImdLocalWalletStatus>,
    pub wallet_load_error: Option<String>,
    pub policy: Option<ImdTokenSpendPolicy>,
    pub orders: Vec<Order>,
    pub has_uncertain_orders: bool,
    pub proposals: Vec<ImdRequestProposal>,
    pub capabilities: ImdCapabilityMatrix,
    pub action_graph: ImdActionGraph,
    pub onchain: Option<ImdOnChainWalletStatus>,
    pub draft_check: Option<ImdDraftCheckReply>,
    pub preflight: Option<ImdRemotePreflightResult>,
    pub quote: Option<ImdPreparedQuote>,
}

/// Preview data never opens a profile, contacts IMD, or asks the OS for wallet access.
pub fn build_preview_bundle(
    seed: &ImdPreviewSeed<'_>,
    format_amt: impl Fn(&str, &str) -> String,
) -> ImdPreviewBundle {
    const WHEN: &str = "2026-12-21T12:00:00Z";
    const ADDR: &str = "0x1111111111111111111111111111111111111111";
    const MAX: &str =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    let (n_rows, worst, h) = (seed.n_rows, seed.worst, seed.worst_hash);
    let cfg = n_rows > 0;
    let atomic = if worst { MAX } else { "2500000000000000000" };
    let label = if worst {
        seed.worst_name
    } else {
        "Research team"
    };
    let detail = if worst {
        format!(
            "{} · {} · {}",
            seed.worst_cjk, seed.worst_markup, seed.worst_emoji
        )
    } else {
        "Summarize the public research notes.".into()
    };
    let mut cached_pages = BTreeMap::new();
    for route in [ImdRoute::Workers, ImdRoute::Activity] {
        let wkr = route == ImdRoute::Workers;
        let ttl = if wkr { "Workers" } else { "Network activity" };
        let rows = (0..n_rows)
            .map(|n| {
                let s = if worst && n == 0 {
                    u64::MAX
                } else {
                    n as u64 + 1
                };
                let tgt = if wkr {
                    ImdRoute::Worker(s)
                } else {
                    ImdRoute::Job(Uuid::from_u128(s.into()))
                };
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
            sec.headline = Some(seed.worst_cjk.into());
            sec.progress = Some(ImdProgress {
                unit: "steps".into(),
                accepted: u64::MAX - 1,
                total: u64::MAX,
            });
            sec.facts.push(ImdFactRow {
                label: seed.worst_emoji.into(),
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
                kind: if w { "wallet" } else { "seat" }.into(),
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
            public_source_url: worst.then(|| seed.worst_url.into()),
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
                        reason: seed.worst_markup.into(),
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
    let (onchain, draft_check, preflight, quote) = if cfg {
        (
            Some(ImdOnChainWalletStatus {
                chain_id: 1,
                payer_address: ADDR.into(),
                payer_kind: PayerAccountKind::Eoa,
                token_address: IMD_MAINNET_TOKEN.into(),
                token_symbol: "IMD".into(),
                token_decimals: DEC,
                token_balance_atomic: atomic.into(),
                token_balance_display: format_amt(atomic, "IMD"),
                permit2_allowance_atomic: atomic.into(),
                permit2_allowance_display: format_amt(atomic, "IMD"),
                unlimited_allowance_detected: worst,
                eth_balance_wei: "1000000000000000".into(),
                eth_balance_display: "0.001 ETH".into(),
                has_minimum_gas: true,
            }),
            Some(ImdDraftCheckReply {
                output_kind: "report".into(),
                draft_check_token: String::new(),
                disclosure_scan: cloak_core::taskmarket::ArtifactLeakScan {
                    passed: true,
                    ..Default::default()
                },
                browser_handoff_url: "https://explorer.imd.fun/requests/new".into(),
                public_source_url: None,
                boundary_notice: "Synthetic disclosure result. Nothing was sent.".into(),
            }),
            Some(ImdRemotePreflightResult {
                kind: "report".into(),
                normalized_input_hash: h.into(),
                blockers: Vec::new(),
                suggestions: vec![detail],
                plan_summary: Some(label.into()),
                effective_max_steps: None,
                proposes_purchased_child_jobs: false,
            }),
            Some(ImdPreparedQuote {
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
                    expires_at: if worst { 0 } else { 4_102_444_800 },
                },
            }),
        )
    } else {
        (None, None, None, None)
    };
    ImdPreviewBundle {
        watchlist,
        cached_pages,
        quarantined_items: worst
            .then(|| (seed.worst_name.into(), u64::MAX))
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
        proposals,
        capabilities: ImdCapabilityMatrix {
            public_reads_allowed: false,
            unknown_server_actions: worst
                .then(|| seed.worst_markup.into())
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
        onchain,
        draft_check,
        preflight,
        quote,
    }
}
