//! Headless declarative view-model projection for `Work -> POIDH v3`.

use crate::catalog::row_from_poidh_op;
use crate::poidh::{
    BountyOp, FEED_NETS, NETWORKS, PROVIDERS, SORTS, TYPES, format_poidh_account_summary,
    normalize_poidh_link, parse_eth_to_wei, poidh_chat_brief, poidh_expected_snapshot,
    poidh_listing_brief, route_lbl, ts,
};
use crate::view_dsl::{checkbox, choice_strip, ghost_control, pill, primary_control};
use cloak_core::poidh::*;
use cloak_core::vault::is_valid_evm_address;
use cloak_pack_sdk::json_util::{arr, js, ju};
use cloak_pack_sdk::path_safety::{
    end_truncate, format_bytes, format_usd_micros, middle_truncate, pick, plural,
};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewControl, ViewMetric, ViewPage, ViewTone,
};
use serde_json::Value;

pub const SLOT_NOTICES: u8 = 0;
pub const SLOT_LINK: u8 = 1;
pub const SLOT_ACCOUNT: u8 = 2;
pub const SLOT_CLAIM_TITLE: u8 = 3;
pub const SLOT_CLAIM_DESC: u8 = 4;
pub const SLOT_CLAIM_PROOF: u8 = 5;
pub const SLOT_ACT_ETH: u8 = 6;
pub const SLOT_ACT_CLAIM: u8 = 7;
pub const SLOT_CREATE_TITLE: u8 = 8;
pub const SLOT_CREATE_DESC: u8 = 9;
pub const SLOT_CREATE_ETH: u8 = 10;
pub const SLOT_IMPORT_KEY: u8 = 11;
pub const SLOT_LOOKUP_ACCOUNT: u8 = 12;
pub const SLOT_PIN_CRED: u8 = 13;
pub const SLOT_SHIELD_TO: u8 = 14;
pub const SLOT_SHIELD_ETH: u8 = 15;
pub const SLOT_MEDIA_BASE: u8 = 20;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PoidhTab {
    #[default]
    Discover,
    Inspect,
    Create,
    Wallet,
}

pub const TABS: [(PoidhTab, &str); 4] = [
    (PoidhTab::Discover, "Discover"),
    (PoidhTab::Inspect, "Inspect"),
    (PoidhTab::Create, "Create"),
    (PoidhTab::Wallet, "Wallet"),
];

#[derive(Clone)]
pub enum PoidhCmd {
    SetTab(PoidhTab),
    SetFeedNet(Option<PoidhNetwork>),
    SetFeedSort(PoidhFeedSort),
    ToggleFlag(u8),
    SetCreateNet(PoidhNetwork),
    SetCreateOpen(bool),
    SetLookupNet(PoidhNetwork),
    SetPinProv(PoidhPinningProvider),
    ToggleShieldAck,
    Refresh,
    ToggleTor,
    FetchFeed(PoidhFeedFilter, bool),
    ReconcileAll,
    ValidateUrl(String),
    InspectLink(Option<PoidhCanonicalId>),
    CheckAcct(String, bool),
    Verify(Option<PoidhExpectedSnapshot>),
    Chat(String, bool),
    PinA(PoidhFeedItem),
    PinB(PoidhFeedItem),
    ClearCmp,
    BrowseRecent,
    Claims(u64),
    Media(String),
    ClaimAct(u64, BountyOp),
    Prepare(PoidhTxAction),
    PickProof(bool),
    PinProof(String, String, bool),
    SaveDraft,
    LoadDraft(Option<PoidhLocalDraft>),
    DeleteDraft(String),
    CopyAddr(String),
    RevealKey,
    CopyKey,
    WipeKey,
    CreateWallet,
    ImportKey,
    Balances(Option<String>),
    CheckWd(String),
    SavePin,
    ClearPin,
    SendShield(String, Option<String>),
    ReviewOp(String),
    DismissOp(String),
    ReconcileOp(String),
}

pub struct PoidhViewInput<'a> {
    pub sub_tab: PoidhTab,
    pub via_tor: bool,
    pub tor_available: bool,
    pub online: bool,
    pub policy_epoch: u64,
    pub policy_ok: bool,
    pub policy_err: Option<&'a str>,
    pub tor_policy_ok: bool,
    pub tor_policy_err: Option<&'a str>,
    pub blocked: bool,
    pub any_slot_busy: bool,
    pub file_slot_busy: bool,
    pub net_slot_busy: bool,
    pub pres_slot_busy: bool,
    pub work_slot_busy: bool,
    pub local_loaded: bool,
    pub wallet: Option<&'a PoidhWalletStatus>,
    pub pinning: Option<&'a PoidhPinningStatus>,
    pub ops: &'a [PoidhOpRecord],
    pub drafts: &'a [PoidhLocalDraft],
    pub registry_len: usize,
    pub review_details: Option<String>,
    pub feed_items_len: Option<(usize, bool)>,
    pub filter_query: &'a str,
    pub feed_net: Option<PoidhNetwork>,
    pub solo_only: bool,
    pub open_only: bool,
    pub zero_claims: bool,
    pub feed_sort: PoidhFeedSort,
    pub cmp_a: Option<&'a PoidhFeedItem>,
    pub cmp_b: Option<&'a PoidhFeedItem>,
    pub last_sel: Option<&'a str>,
    pub focused: Option<&'a PoidhCanonicalId>,
    pub focused_item: Option<&'a PoidhFeedItem>,
    pub ver: Option<&'a PoidhChainVerification>,
    pub indexed: Option<&'a Value>,
    pub claims: &'a [OnChainClaim],
    pub claims_off: u64,
    pub claims_more: bool,
    pub loaded_media: &'a [(String, String, bool)],
    pub acct: Option<(&'a str, &'a Value, bool)>,
    pub proof_rep: Option<&'a PoidhProofPreflightReport>,
    pub pinned: Option<&'a PoidhPinnedClaimArtifact>,
    pub create_net: PoidhNetwork,
    pub create_open: bool,
    pub editing_draft: bool,
    pub bals: &'a [PoidhChainBalance],
    pub eth_usd: Option<&'a PoidhEthUsdQuote>,
    pub lookup_net: PoidhNetwork,
    pub lookup_wd: Option<&'a PoidhPendingWithdrawal>,
    pub pin_prov: PoidhPinningProvider,
    pub exported_key: Option<&'a str>,
    pub shield_ack: bool,
    pub shield_rec: Option<&'a PoidhShieldTransferReceipt>,
    pub link_val: &'a str,
    pub account_val: &'a str,
    pub claim_title_val: &'a str,
    pub claim_desc_val: &'a str,
    pub claim_proof_val: &'a str,
    pub act_eth_val: &'a str,
    pub act_claim_val: &'a str,
    pub create_title_val: &'a str,
    pub create_desc_val: &'a str,
    pub create_eth_val: &'a str,
    pub import_key_empty: bool,
    pub pin_jwt_len: usize,
    pub shield_to_val: &'a str,
    pub shield_eth_val: &'a str,
}

fn pb(l: &str, dis: bool, cmd: PoidhCmd) -> ViewControl<PoidhCmd> {
    ghost_control(format!("poidh-{l}"), l, dis, cmd)
}

fn wallet_addr<'a>(i: &'a PoidhViewInput<'a>) -> Option<&'a str> {
    i.wallet?.wallet_address.as_deref()
}

fn effective_account(i: &PoidhViewInput<'_>) -> String {
    if !i.account_val.is_empty() {
        i.account_val.to_owned()
    } else {
        wallet_addr(i).unwrap_or_default().to_owned()
    }
}

fn chat_ctrl(i: &PoidhViewInput<'_>) -> ViewControl<PoidhCmd> {
    let brief = poidh_chat_brief(i.focused, i.focused_item, i.indexed);
    let empty = brief.is_empty();
    pb(
        "Open Unsent Brief in Local Chat",
        empty,
        PoidhCmd::Chat(brief, false),
    )
}

fn verify_ctrl(lbl: &str, primary: bool, i: &PoidhViewInput<'_>) -> ViewControl<PoidhCmd> {
    let exp = i.focused_item.map(poidh_expected_snapshot);
    let id = format!("poidh-{lbl}");
    if primary {
        primary_control(id, lbl, i.blocked, PoidhCmd::Verify(exp))
    } else {
        ghost_control(id, lbl, i.blocked, PoidhCmd::Verify(exp))
    }
}

pub fn build_poidh_blocks(i: &PoidhViewInput<'_>) -> Vec<ViewBlock<PoidhCmd>> {
    let mut page = ViewPage::default();
    page.tabs(
        "poidh-tabs",
        choice_strip(&TABS, i.sub_tab, PoidhCmd::SetTab),
    );
    page.slot(SLOT_NOTICES);
    if !i.local_loaded {
        page.rows("poidh-refresh-wrap", |r| {
            r.ctrls(
                "Local POIDH State",
                "",
                vec![pb("Refresh Local", false, PoidhCmd::Refresh)],
            );
        });
    } else if matches!(i.sub_tab, PoidhTab::Create | PoidhTab::Inspect) && wallet_addr(i).is_none()
    {
        page.quiet("Set up or unlock your POIDH wallet in Wallet to prepare transactions.");
    }
    if let Some(det) = &i.review_details {
        page.rows("poidh-review-wrap", |r| {
            r.mono("poidh-review-details", det);
        });
    }
    let net_txt = i
        .policy_err
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Network via {}", route_lbl(i.via_tor)));
    page.quiet(net_txt);
    if i.any_slot_busy {
        page.banner(
            None,
            ViewTone::InfoBlue,
            "POIDH request in progress…",
            None,
            vec![],
        );
    }
    match i.sub_tab {
        PoidhTab::Discover => build_discover(&mut page, i),
        PoidhTab::Inspect => build_inspect(&mut page, i),
        PoidhTab::Create => build_create(&mut page, i),
        PoidhTab::Wallet => build_wallet(&mut page, i),
    }
    page.into_blocks()
}

fn build_discover(page: &mut ViewPage<PoidhCmd>, i: &PoidhViewInput<'_>) {
    use PoidhCmd::*;
    let cnt = if i.local_loaded {
        format!("{} / {}", i.ops.len(), i.drafts.len())
    } else {
        "—".into()
    };
    let px = i
        .eth_usd
        .map_or_else(|| "—".into(), |q| format!("USD {:.2}", q.price_usd));
    let wal = wallet_addr(i).map_or_else(|| "—".into(), |a| middle_truncate(a, 18));
    let chains = if i.local_loaded { i.registry_len } else { 3 }.to_string();
    page.metrics(
        None,
        None,
        None,
        vec![
            ViewMetric::new("Pinned v3 Chains", chains, "Ethereum · Base · Arbitrum"),
            ViewMetric::new("Local Ops & Drafts", cnt, "Saved on this device"),
            ViewMetric::new("Dedicated Wallet", wal, "Manage in Wallet"),
            ViewMetric::new("ETH/USD", px, "Check in Wallet"),
        ],
    );
    let flt = PoidhFeedFilter {
        network: i.feed_net,
        solo_only: i.solo_only,
        open_only: i.open_only,
        zero_claims_only: i.zero_claims,
        sort: i.feed_sort,
        query: (!i.filter_query.is_empty()).then(|| i.filter_query.to_owned()),
        limit: Some(50),
        cursor: None,
        base_url_override: None,
    };
    let mut bar = Vec::new();
    if i.local_loaded {
        bar.push(pb("Refresh Local", false, Refresh));
    }
    bar.extend([
        pb(
            pick(i.via_tor, "Feed: Tor", "Feed: Direct HTTPS"),
            i.work_slot_busy,
            ToggleTor,
        ),
        primary_control(
            "poidh-Fetch Live Feed",
            "Fetch Live Feed",
            i.blocked,
            FetchFeed(flt, i.via_tor),
        ),
        pb(
            "Reconcile Pending Ops",
            i.blocked || i.work_slot_busy,
            ReconcileAll,
        ),
    ]);
    page.rows("poidh-disc-bar", |r| {
        r.ctrls("Feed & Operations", "", bar);
    });
    page.tabs(
        "poidh-net",
        choice_strip(&FEED_NETS, i.feed_net, SetFeedNet),
    );
    page.tabs("poidh-sort", choice_strip(&SORTS, i.feed_sort, SetFeedSort));
    page.rows("poidh-flags-row", |r| {
        r.ctrls(
            "Filters",
            "",
            vec![
                checkbox(
                    "poidh-flag-0",
                    "Solo Only",
                    i.solo_only,
                    false,
                    ToggleFlag(0),
                ),
                checkbox(
                    "poidh-flag-1",
                    "Open Only",
                    i.open_only,
                    false,
                    ToggleFlag(1),
                ),
                checkbox(
                    "poidh-flag-2",
                    "Zero Claims Only",
                    i.zero_claims,
                    false,
                    ToggleFlag(2),
                ),
            ],
        );
    });
    if let Some((n, via)) = i.feed_items_len {
        page.quiet(format!(
            "{} via {}",
            plural(n, "bounty", "bounties"),
            route_lbl(via)
        ));
    }
    let url = normalize_poidh_link(i.link_val);
    let parsed = PoidhCanonicalId::parse_link(&url).ok();
    let addr = effective_account(i);
    let acc_dis = i.blocked || !is_valid_evm_address(&addr);
    page.rows("poidh-lookup-group", |r| {
        r.slot(SLOT_LINK)
            .ctrls(
                "Bounty link",
                "",
                vec![
                    pb(
                        "Validate URL",
                        i.link_val.is_empty(),
                        ValidateUrl(i.link_val.to_owned()),
                    ),
                    pb(
                        "Inspect Link",
                        i.blocked || parsed.is_none(),
                        InspectLink(parsed),
                    ),
                ],
            )
            .slot(SLOT_ACCOUNT)
            .ctrls(
                "Public account",
                "",
                vec![pb("Check Account", acc_dis, CheckAcct(addr, i.via_tor))],
            );
        if let Some((a, d, via)) = i.acct {
            let (name, det) = format_poidh_account_summary(a, d);
            r.kv(name, det, route_lbl(via));
        }
    });
    if let Some(x) = i
        .focused_item
        .filter(|x| i.last_sel == Some(&format!("poidh-{}-{}", x.network.slug(), x.id)))
    {
        page.rows("poidh-selected-feed", |r| {
            r.ctrls(
                end_truncate(&x.title, 72),
                "",
                vec![
                    verify_ctrl("Inspect On-Chain", false, i),
                    pb("Pin A", false, PinA(x.clone())),
                    pb("Compare B", false, PinB(x.clone())),
                    chat_ctrl(i),
                ],
            );
        });
    }
    if i.cmp_a.is_some() || i.cmp_b.is_some() {
        let brief = i
            .cmp_a
            .zip(i.cmp_b)
            .map(|(a, b)| format!("{}\n\n{}", poidh_listing_brief(a), poidh_listing_brief(b)));
        let dis = brief.is_none();
        page.sec("poidh-compare", Some("Compare Bounties"), None, |r| {
            for (nm, it) in [("A", i.cmp_a), ("B", i.cmp_b)] {
                let txt = it.map_or_else(|| format!("Choose bounty {nm}"), poidh_listing_brief);
                r.mono(format!("poidh-cmp-{nm}"), format!("{nm}\n{txt}"));
            }
            r.ctrls(
                "Compare",
                "",
                vec![
                    pb(
                        "Compare in Isolated Chat",
                        dis,
                        Chat(brief.unwrap_or_default(), true),
                    ),
                    pb("Clear Compare", false, ClearCmp),
                ],
            );
        });
    }
}

fn build_inspect(page: &mut ViewPage<PoidhCmd>, i: &PoidhViewInput<'_>) {
    use PoidhCmd::*;
    let Some(id) = i.focused else {
        page.quiet("Pick a bounty from Discover or inspect a POIDH link.");
        page.rows("poidh-empty-inspect", |r| {
            r.ctrls(
                "Recent Bounties",
                "",
                vec![pb("Browse 30 Recent Bounties", i.blocked, BrowseRecent)],
            );
        });
        build_proof(page, i);
        return;
    };
    page.sec(
        "poidh-chain",
        Some("On-Chain Truth"),
        Some(id.canonical_url.clone()),
        |r| {
            r.ctrls(
                "Verification",
                "",
                vec![
                    verify_ctrl("Verify On-Chain", true, i),
                    pb("Load Detail & Claims", i.blocked, Claims(0)),
                    chat_ctrl(i),
                ],
            );
            if let Some(v) = i.ver {
                let (lbl, tone) = match v.status {
                    PoidhVerificationStatus::Verified => ("Verified", ViewTone::LiveGreen),
                    PoidhVerificationStatus::Mismatch => ("Mismatch", ViewTone::ErrorRed),
                    PoidhVerificationStatus::NotFound => ("Not Found", ViewTone::SecurityOrange),
                };
                let eth =
                    |x: &Option<String>| x.as_deref().map_or_else(|| "—".into(), format_wei_exact);
                let people = v
                    .participant_count
                    .map_or_else(|| "—".into(), |n| n.to_string());
                let ext = v
                    .ever_had_external_contributor
                    .map_or("Unknown", |b| pick(b, "Yes", "No"));
                r.ctrls(
                    "Status",
                    "",
                    vec![pill(format!("{lbl} · {}", route_lbl(v.verified_via_tor)), tone)],
                )
                .kv(
                    v.on_chain_stage.map_or("—", |s| s.as_str()),
                    &v.checked_at_utc,
                    eth(&v.on_chain_amount_wei),
                )
                .kv(
                    "Parties",
                    format!(
                        "Issuer {} · Claimer {}",
                        v.on_chain_issuer.as_deref().unwrap_or("—"),
                        v.on_chain_claimer.as_deref().unwrap_or("—")
                    ),
                    "",
                )
                .kv(
                    "Limits",
                    format!(
                        "Minimum bounty {} · contribution {} · {people} participants · External contributor {ext}",
                        eth(&v.min_bounty_wei),
                        eth(&v.min_contribution_wei)
                    ),
                    "",
                );
                if let Some(n) = v.voting_claim_id {
                    r.kv(format!("Vote on claim #{n}"), "", "");
                }
                if let Some(t) = &v.vote_tracker {
                    r.kv(
                        "Vote tracker",
                        format!(
                            "Yes {} wei · No {} wei · Deadline {}",
                            t.yes_wei,
                            t.no_wei,
                            ts(t.deadline_unix)
                        ),
                        "",
                    );
                }
                for m in &v.mismatches {
                    r.kv("Mismatch", m, "");
                }
            }
        },
    );
    let open = i
        .ver
        .and_then(|r| r.participant_count)
        .map(|n| n > 0)
        .or_else(|| i.focused_item.map(|x| x.is_multiplayer));
    let wal = wallet_addr(i);
    let issuer = wal
        .zip(i.ver.and_then(|r| r.on_chain_issuer.as_deref()))
        .map(|(a, b)| a.eq_ignore_ascii_case(b));
    let unavail = i.blocked
        || wal.is_none()
        || i.ver
            .is_some_and(|r| r.status != PoidhVerificationStatus::Verified);
    let inactive = i
        .ver
        .and_then(|r| r.on_chain_stage)
        .is_some_and(|s| s != OnChainBountyStage::Open);
    page.sec("poidh-claims", Some("Claims & Proof Media"), None, |r| {
        for c in i.claims {
            let n = c.id;
            let hdr = format!("#{n} · {}", end_truncate(&c.name, 64));
            r.kv(hdr, &c.issuer, "")
                .mono(format!("poidh-claim-text-{n}"), &c.description);
            let uri = i.indexed.and_then(|d| {
                arr(d, "claims")
                    .iter()
                    .find(|x| ju(x, "claimId") == Some(n))
                    .and_then(|x| js(x, "uri"))
            });
            let mut ctrls = Vec::new();
            if let Some(uri) = uri {
                r.kv("Proof URI", &uri, "");
                if let Some((mix, (_, cap, via))) = i
                    .loaded_media
                    .iter()
                    .enumerate()
                    .find(|(_, (u, _, _))| u == &uri)
                {
                    r.slot(SLOT_MEDIA_BASE + mix as u8);
                    r.kv("Media", format!("{cap} · {}", route_lbl(*via)), "");
                } else {
                    ctrls.push(ghost_control(
                        format!("poidh-claim-media-{n}"),
                        "Load Proof Media",
                        i.blocked,
                        Media(uri),
                    ));
                }
            }
            let vote = open == Some(true);
            let dis = unavail || c.accepted || inactive || issuer == Some(false);
            let op = pick(vote, BountyOp::SubmitVote(n), BountyOp::Accept(n));
            let lbl = pick(vote, "Submit for Vote", "Accept");
            ctrls.push(ghost_control(
                format!("poidh-claim-act-{n}"),
                lbl,
                dis,
                ClaimAct(n, op),
            ));
            r.ctrls(format!("Claim #{n}"), "", ctrls);
        }
        if i.claims_more {
            r.ctrls(
                "More Claims",
                "",
                vec![pb("Load More Claims", i.blocked, Claims(i.claims_off))],
            );
        }
    });
    build_proof(page, i);
    build_bounty_actions(page, &id.canonical_url, open, issuer, unavail, i);
}

fn build_bounty_actions(
    page: &mut ViewPage<PoidhCmd>,
    url: &str,
    open: Option<bool>,
    issuer: Option<bool>,
    blocked: bool,
    i: &PoidhViewInput<'_>,
) {
    use BountyOp::*;
    let name = i.claim_title_val.to_owned();
    let desc = i.claim_desc_val.to_owned();
    let proof_url = i.claim_proof_val.to_owned();
    let claim_ok = !name.is_empty() && !desc.is_empty() && validate_proof_url(&proof_url).is_ok();
    let join = parse_eth_to_wei(i.act_eth_val).ok();
    let cid = i.act_claim_val.parse::<u64>().ok().filter(|n| *n > 0);
    let solo = open == Some(false);
    let multi = open == Some(true);
    let st = i.ver.and_then(|r| r.on_chain_stage);
    let ext = i
        .ver
        .is_some_and(|r| r.ever_had_external_contributor == Some(true));
    let inact = st.is_some_and(|s| s != OnChainBountyStage::Open);
    let no_vote = solo || st.is_some_and(|s| s != OnChainBountyStage::Voting);
    let no_rev = inact || issuer == Some(false) || cid.is_none();
    let no_ent = inact || issuer == Some(true);
    let no_can = inact || issuer == Some(false);
    let no_ref =
        solo || issuer == Some(true) || st.is_some_and(|s| s != OnChainBountyStage::Canceled);
    let c = cid.unwrap_or(0);
    let tx = |lbl: &str, dis: bool, a: PoidhTxAction| {
        ghost_control(
            format!("poidh-bounty-{lbl}"),
            lbl,
            blocked || dis,
            PoidhCmd::Prepare(a),
        )
    };
    let bar: Vec<_> = [
        ("Accept Claim", no_rev || ext, Accept(c)),
        ("Submit for Vote", solo || no_rev, SubmitVote(c)),
        ("Vote Yes", no_vote, Vote(true)),
        ("Vote No", no_vote, Vote(false)),
        ("Resolve Vote", no_vote, Resolve),
        ("Withdraw Contribution", solo || no_ent, Withdraw),
        ("Cancel Solo", multi || no_can, CancelSolo),
        ("Cancel Open", solo || no_can, CancelOpen),
        ("Claim Cancelled Refund", no_ref, Refund),
    ]
    .into_iter()
    .map(|(l, d, op)| tx(l, d, op.into_action(url.to_owned())))
    .collect();
    let cr = PoidhTxAction::CreateClaim {
        bounty_url: url.into(),
        name,
        description: desc,
        proof_url,
    };
    let jn = PoidhTxAction::JoinOpenBounty {
        bounty_url: url.into(),
        amount_wei: join.clone().unwrap_or_default(),
    };
    page.sec(
        "poidh-actions",
        Some("Bounty Actions"),
        Some("Prepare an unsigned transaction for review.".into()),
        |r| {
            r.slot(SLOT_CLAIM_PROOF)
                .ctrls(
                    "Claim",
                    "",
                    vec![tx("Submit Claim", no_ent || !claim_ok, cr)],
                )
                .slot(SLOT_ACT_ETH)
                .ctrls(
                    "Join",
                    "",
                    vec![tx("Join Open Bounty", solo || no_ent || join.is_none(), jn)],
                )
                .slot(SLOT_ACT_CLAIM)
                .ctrls("Lifecycle Actions", "", bar);
        },
    );
}

fn build_proof(page: &mut ViewPage<PoidhCmd>, i: &PoidhViewInput<'_>) {
    use PoidhCmd::*;
    let busy = i.file_slot_busy || i.net_slot_busy;
    page.sec(
        "poidh-proof",
        Some("Local Proof Preflight & IPFS Pinning"),
        None,
        |r| {
            r.slot(SLOT_CLAIM_TITLE)
                .slot(SLOT_CLAIM_DESC)
                .ctrls("Proof File", "", vec![pb("Check Proof File…", busy, PickProof(false))]);
            let Some(rep) = i.proof_rep else {
                return;
            };
            let pin = i.pinning.filter(|p| p.configured);
            let kubo = pin.is_some_and(|p| p.provider == Some(PoidhPinningProvider::LocalKubo));
            let dis = busy
                || !rep.ready
                || pin.is_none()
                || i.claim_title_val.is_empty()
                || i.claim_desc_val.is_empty()
                || pick(kubo, !i.online, i.blocked);
            let rm = rep.metadata_report.removed_fields.join(", ");
            let det = format!(
                "{} · {} · {} → {}\nRemoved metadata · {}\nOriginal SHA-256 {}\nScrubbed SHA-256 {}",
                rep.file_name,
                rep.format,
                format_bytes(rep.original_size_bytes as u64),
                format_bytes(rep.scrubbed_size_bytes as u64),
                pick(rm.is_empty(), "None", rm.as_str()),
                rep.original_sha256,
                rep.scrubbed_sha256
            );
            let hint = match pin {
                None => "Configure pinning in Wallet.",
                Some(_) if kubo => {
                    "Kubo publishes the proof and claim text on public IPFS outside Tor."
                }
                Some(_) => "Pinata publishes the proof and claim text on public IPFS.",
            };
            let (tone, bt, bd) = if rep.ready {
                (
                    ViewTone::LiveGreen,
                    "Ready to save",
                    "Check the visible content before sharing.".into(),
                )
            } else {
                (
                    ViewTone::ErrorRed,
                    "Resolve disclosure blockers",
                    rep.blockers.join("\n"),
                )
            };
            r.mono("poidh-digests", det)
                .banner(None, tone, bt, Some(bd), vec![])
                .ctrls(
                    "Export & Pin",
                    hint,
                    vec![
                        pb("Save Scrubbed Copy…", busy || !rep.ready, PickProof(true)),
                        pb(
                            "Pin Scrubbed Proof to IPFS",
                            dis,
                            PinProof(i.claim_title_val.into(), i.claim_desc_val.into(), kubo),
                        ),
                    ],
                );
            if let Some(a) = i.pinned {
                r.mono(
                    "poidh-pinned",
                    format!(
                        "Media {}\nMetadata {}\nPreview {}",
                        a.media_uri, a.metadata_uri, a.gateway_preview_url
                    ),
                );
            }
        },
    );
}

fn build_create(page: &mut ViewPage<PoidhCmd>, i: &PoidhViewInput<'_>) {
    use PoidhCmd::*;
    let wei = parse_eth_to_wei(i.create_eth_val);
    let busy = i.file_slot_busy;
    let inv = busy || i.create_title_val.is_empty() || i.create_desc_val.is_empty() || wei.is_err();
    let mut prev = match &wei {
        Ok(w) => format!("{w} wei"),
        Err(e) => e.clone(),
    };
    if wei.is_ok()
        && let (Some(q), Ok(a)) = (i.eth_usd, i.create_eth_val.parse::<f64>())
        && a.is_finite()
        && a > 0.0
        && let Some(micros) = cloak_core::checked_micro_usd_from_f64(q.price_usd * a)
    {
        prev.push_str(&format!(" · about {}", format_usd_micros(micros)));
    }
    let amount_wei = wei.unwrap_or_default();
    let tx = if i.create_open {
        PoidhTxAction::CreateOpenBounty {
            network: i.create_net,
            name: i.create_title_val.into(),
            description: i.create_desc_val.into(),
            amount_wei,
        }
    } else {
        PoidhTxAction::CreateSoloBounty {
            network: i.create_net,
            name: i.create_title_val.into(),
            description: i.create_desc_val.into(),
            amount_wei,
        }
    };
    let lbl = pick(i.editing_draft, "Update Draft", "Save Local Draft");
    let prep_dis = i.blocked || inv || wallet_addr(i).is_none();
    page.tabs(
        "poidh-chain-create",
        choice_strip(&NETWORKS, i.create_net, SetCreateNet),
    );
    page.tabs(
        "poidh-type",
        choice_strip(&TYPES, i.create_open, SetCreateOpen),
    );
    page.rows("poidh-create-form", |r| {
        r.slot(SLOT_CREATE_TITLE)
            .slot(SLOT_CREATE_DESC)
            .slot(SLOT_CREATE_ETH)
            .ctrls(
                "Bounty Draft",
                prev,
                vec![
                    primary_control(format!("poidh-{lbl}"), lbl, inv, SaveDraft),
                    pb("New Blank Draft", busy, LoadDraft(None)),
                    pb("Prepare On-Chain Bounty Tx", prep_dis, Prepare(tx)),
                ],
            );
    });
    page.sec("poidh-drafts", Some("Saved Local Drafts"), None, |r| {
        for d in i.drafts {
            let id = &d.draft_id;
            let info = format!(
                "{} · {} · {} · {}",
                d.network.display_name(),
                pick(d.is_open, "Open", "Solo"),
                d.amount_eth,
                d.updated_at_utc
            );
            r.acts(
                end_truncate(&d.name, 72),
                info,
                vec![
                    ViewAction::ghost(
                        format!("poidh-draft-load-{id}"),
                        "Load",
                        busy,
                        LoadDraft(Some(d.clone())),
                    ),
                    ViewAction::ghost(
                        format!("poidh-draft-del-{id}"),
                        "Delete",
                        busy,
                        DeleteDraft(id.clone()),
                    ),
                ],
            );
        }
    });
}

fn build_wallet(page: &mut ViewPage<PoidhCmd>, i: &PoidhViewInput<'_>) {
    use PoidhCmd::*;
    if !i.local_loaded {
        page.quiet("Refresh local operations to see this wallet and its pinning settings.");
        return;
    }
    let busy = i.file_slot_busy || i.pres_slot_busy || i.net_slot_busy;
    let addr = wallet_addr(i);
    page.sec(
        "poidh-wallet",
        Some("Dedicated POIDH Work Wallet"),
        None,
        |r| {
            if let Some(w) = i.wallet {
                r.kv(
                    pick(w.configured, "Configured", "Locked"),
                    &w.secret_backing,
                    pick(w.secret_backing_os_managed, "OS Keychain", "Vault"),
                );
                if let Some(a) = addr {
                    r.mono("poidh-address", a).ctrls(
                        "Wallet Actions",
                        "",
                        vec![
                            pb("Copy Address", false, CopyAddr(a.to_owned())),
                            pb(
                                "Reveal Recovery Key (Owner Presence)",
                                busy || i.exported_key.is_some(),
                                RevealKey,
                            ),
                        ],
                    );
                    if let Some(k) = i.exported_key {
                        r.ctrls(
                            "Recovery Key",
                            middle_truncate(k, 14),
                            vec![
                                pb("Copy Key (30s auto-clear)", false, CopyKey),
                                pb("Hide & Wipe", false, WipeKey),
                            ],
                        );
                    }
                }
            } else {
                r.ctrls(
                    "Wallet Setup",
                    "Not created. Create a wallet or import an existing key.",
                    vec![primary_control(
                        "poidh-Create POIDH Wallet",
                        "Create POIDH Wallet",
                        busy,
                        CreateWallet,
                    )],
                )
                .slot(SLOT_IMPORT_KEY)
                .ctrls(
                    "Import",
                    "",
                    vec![pb("Import Key", busy || i.import_key_empty, ImportKey)],
                );
            }
        },
    );
    let wal = addr.map(str::to_owned);
    let acc = effective_account(i);
    page.sec(
        "poidh-balances",
        Some("Balances & Pull-Payment Withdrawals"),
        None,
        |r| {
            r.ctrls(
                "Balances",
                i.eth_usd.map_or_else(String::new, |q| {
                    format!("ETH/USD {:.2} · {}", q.price_usd, ts(q.updated_at_unix))
                }),
                vec![pb(
                    "Check Balances & ETH/USD",
                    i.blocked || wal.is_none(),
                    Balances(wal),
                )],
            );
            for bal in i.bals {
                let net = bal.network;
                let det = format!(
                    "{} · {} pending",
                    pick(bal.is_eoa, "EOA", "Contract"),
                    bal.pending_withdrawal_eth
                );
                if bal.has_withdrawable {
                    r.act(
                        format!("{} · {}", net.display_name(), bal.balance_eth),
                        det,
                        ViewAction::ghost(
                            format!("poidh-withdraw-{}", net.slug()),
                            "Prepare Withdraw",
                            i.blocked || !bal.is_eoa,
                            Prepare(PoidhTxAction::Withdraw { network: net }),
                        ),
                    );
                } else {
                    r.kv(net.display_name(), det, &bal.balance_eth);
                }
            }
            r.slot(SLOT_LOOKUP_ACCOUNT);
        },
    );
    page.tabs(
        "poidh-lookup",
        choice_strip(&NETWORKS, i.lookup_net, SetLookupNet),
    );
    page.rows("poidh-lookup-action", |r| {
        r.ctrls(
            "Withdrawals Lookup",
            "",
            vec![pb(
                "Check Withdrawals",
                i.blocked || !is_valid_evm_address(&acc),
                CheckWd(acc),
            )],
        );
        if let Some(w) = i.lookup_wd {
            r.kv(w.network.display_name(), &w.address, &w.amount_eth);
        }
    });
    let (plbl, pstate) = match i.pinning {
        None => ("Not configured", "Set up a provider"),
        Some(s) if !s.configured => ("Locked", "Unlock the saved configuration"),
        Some(s) if s.provider == Some(PoidhPinningProvider::LocalKubo) => {
            ("Local Kubo", pick(i.online, "Configured", "Paused"))
        }
        Some(_) => ("Pinata (JWT)", pick(i.policy_ok, "Configured", "Paused")),
    };
    let jwt = i.pin_prov == PoidhPinningProvider::PinataJwt;
    page.sec(
        "poidh-pinning",
        Some("IPFS Pinning Configuration"),
        None,
        |r| {
            r.kv(
                plbl,
                i.pinning
                    .and_then(|s| s.endpoint_display.as_deref())
                    .unwrap_or_default(),
                pstate,
            );
        },
    );
    page.tabs(
        "poidh-provider",
        choice_strip(&PROVIDERS, i.pin_prov, SetPinProv),
    );
    page.rows("poidh-pinning-fields", |r| {
        r.slot(SLOT_PIN_CRED).ctrls(
            "Pinning Actions",
            "",
            vec![
                pb("Save Pinning", busy || (jwt && i.pin_jwt_len < 16), SavePin),
                pb("Clear Pinning", busy || i.pinning.is_none(), ClearPin),
            ],
        );
    });
    let shield_dis = addr.is_none() || busy || i.work_slot_busy;
    let why = i
        .tor_policy_err
        .unwrap_or("Tor routes the request. This first transfer remains public on Base.");
    let wei = parse_eth_to_wei(i.shield_eth_val).ok();
    let zero = i.shield_to_val.bytes().skip(2).all(|x| x == b'0');
    let blk = shield_dis
        || !i.tor_policy_ok
        || !i.shield_ack
        || !is_valid_evm_address(i.shield_to_val)
        || wei.is_none()
        || zero;
    page.sec(
        "poidh-shield",
        Some("Step 1 · Fund Private Funds on Base"),
        None,
        |r| {
            r.ctrls(
                "Tor Posture",
                why,
                vec![pill(
                    pick(i.tor_policy_ok, "Tor Ready", "Blocked"),
                    pick(i.tor_policy_ok, ViewTone::LiveGreen, ViewTone::SecurityOrange),
                )],
            )
            .slot(SLOT_SHIELD_TO)
            .slot(SLOT_SHIELD_ETH)
            .ctrls(
                "Confirm Transfer",
                "",
                vec![
                    checkbox(
                        "poidh-shield-ack",
                        "I understand this Base ETH transfer is irreversible and must go through Tor.",
                        i.shield_ack,
                        shield_dis,
                        ToggleShieldAck,
                    ),
                    pb(
                        "Authorize & Send via Tor (Owner Presence)",
                        blk,
                        SendShield(i.shield_to_val.to_owned(), wei),
                    ),
                ],
            );
            if let Some(rec) = i.shield_rec {
                r.mono(
                    "poidh-transfer",
                    format!(
                        "{} · {}\nFrom {}\nTo {}",
                        rec.tx_hash, rec.amount_eth, rec.from_address, rec.to_address
                    ),
                );
            }
        },
    );
    let ep = Some(i.policy_epoch)
        .filter(|e| *e > 0)
        .or_else(|| i.wallet.and_then(|w| w.live_policy_epoch));
    page.sec(
        "poidh-queue",
        Some("Prepared & In-Flight Operations"),
        None,
        |r| {
            r.act(
                "Queue",
                "",
                ViewAction::ghost(
                    "poidh-queue-refresh",
                    "Refresh Local",
                    i.work_slot_busy,
                    Refresh,
                ),
            );
            for op in i.ops {
                let row = row_from_poidh_op(op, chrono::Utc::now(), ep);
                let id = &op.op_id;
                let mut acts = Vec::new();
                if op.status == PoidhOpStatus::Prepared {
                    let valid = row.proposal_operation_id.is_some();
                    if valid {
                        acts.push(ViewAction::primary(
                            format!("poidh-op-review-{id}"),
                            "Review & Sign",
                            i.work_slot_busy || addr.is_none(),
                            ReviewOp(id.clone()),
                        ));
                    }
                    acts.push(ViewAction::ghost(
                        format!("poidh-op-dismiss-{id}"),
                        pick(valid, "Dismiss", "Dismiss Stale"),
                        i.work_slot_busy,
                        DismissOp(id.clone()),
                    ));
                } else if row.needs_reconcile {
                    let dis =
                        i.blocked || i.work_slot_busy || (op.verified_via_tor && !i.tor_available);
                    acts.push(ViewAction::ghost(
                        format!("poidh-op-rec-{id}"),
                        "Reconcile",
                        dis,
                        ReconcileOp(id.clone()),
                    ));
                }
                r.acts(
                    format!("{} · {}", row.title, row.status_label),
                    &op.value_eth,
                    acts,
                );
                if let Some(h) = &op.tx_hash {
                    r.mono(format!("poidh-hash-{id}"), h);
                }
            }
        },
    );
}
