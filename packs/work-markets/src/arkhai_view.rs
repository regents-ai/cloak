//! Headless declarative view-model projection for `Work -> Arkhai SCM`.

use crate::arkhai::{
    ArkhaiStageParams, BOUNTIES, CREDITS, DOMS, GPUS, HOURS, IN_USE_MSG, MECHS, MODES, NETS,
    OFFERINGS, SELL_DOMS, SELLER_ACTS, SHAPES, STOPS, Shape, VRAMS, deal_ttl, dl_past, gpu_ttl,
    in_use, off_name, pub_url,
};
use crate::catalog::{
    arkhai_deal_operation, arkhai_evidence_label, arkhai_stage_label, is_arkhai_deal_in_flight,
    parse_canonical_arkhai_quote_line,
};
use crate::view_dsl::{
    choice_controls, choice_strip, confirm_row, ghost_control, primary_control, quiet,
    toggle_control,
};
use chrono::Utc;
use cloak_core::arkhai::{
    ScmAgreementStage as Stage, ScmDomainKind as Dom, ScmOfferingMode as Off,
    ScmSellerListingStatus as LSt, ScmSettlementMechanism as Mech, *,
};
use cloak_pack_sdk::path_safety::{end_truncate, format_thousands, pick, plural};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewMetric, ViewPage, ViewRows, ViewTone,
};
use std::collections::BTreeSet;

pub const SLOT_REG: u8 = 0;
pub const SLOT_QUOTE: u8 = 1;
pub const SLOT_HW: u8 = 2;
pub const SLOT_DETAIL_MARKET: u8 = 3;
pub const SLOT_DETAIL_DEALS: u8 = 4;
pub const SLOT_SELL_URL: u8 = 5;
pub const SLOT_DETAIL_SELL: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArkhaiTab {
    Market,
    Deals,
    Sell,
    Agents,
}

impl ArkhaiTab {
    pub const ITEMS: &[(Self, &str)] = &[
        (Self::Market, "Market"),
        (Self::Deals, "Deals"),
        (Self::Sell, "Sell"),
        (Self::Agents, "Agents"),
    ];
}

#[derive(Clone)]
pub enum ArkhaiCmd {
    SetTab(ArkhaiTab),
    SetLive(bool),
    SetNet(ArkhaiNetwork),
    Refresh,
    ReconcileTab,
    ManageId(bool),
    Balances,
    CreateWallet,
    SetDomain(Option<Dom>),
    AddReg,
    FetchListings,
    RemoveReg(String),
    SetMech(Mech),
    SetShape(Shape),
    SetHours(u32),
    ToggleRecurring,
    SetStop(ScmStopRule),
    SetCredits(u64),
    Negotiate(ScmCatalogEntry),
    Stage(ArkhaiStageParams),
    SetVram(u32),
    TogglePrivateWeights,
    ToggleDedicatedVm,
    Route,
    Extract,
    DealDrawer(String, &'static str),
    DismissDeal(String),
    VerifyHw(String),
    SettleSim(String),
    InspectPlan(AlkahestDeal),
    ArmClear(bool),
    ConfirmClear,
    SaveDoorKey(ScmAgreementRecord),
    AgAct(ScmAgreementRecord, &'static str),
    SetSellGpu(ArkhaiGpu),
    SetSellHours(u32),
    SetSellBounty(u64),
    StageSell,
    SetSellApi(bool),
    SetOffering(Off),
    ToggleSellMech(Mech),
    SellerAct(&'static str),
    ManageListing(ScmSellerListingRecord, &'static str),
    ApproveProp(AgentDealProposal),
    RejectProp(String),
}

pub enum OrderbookView<'a> {
    NotLoaded,
    Error(&'a str),
    Loaded(&'a LiveOrderbookSnapshot),
}

pub struct ArkhaiViewInput<'a> {
    pub locked: bool,
    pub net_busy: bool,
    pub posture_subtitle: String,
    pub sub_tab: ArkhaiTab,
    pub snap: &'a ArkhaiSnapshot,
    pub orderbook: OrderbookView<'a>,
    pub wallet_address: Option<&'a str>,
    pub wallet_status: Option<&'a ArkhaiWalletStatus>,
    pub wallet_error: Option<&'a str>,
    pub domain_filter: Option<Dom>,
    pub mechanism: Mech,
    pub stop_rule: ScmStopRule,
    pub shape: Shape,
    pub recurring: bool,
    pub api_credit_quantity: u64,
    pub router_vram_gb: u32,
    pub router_hours: u32,
    pub router_private_weights: bool,
    pub router_dedicated_vm: bool,
    pub route: Option<&'a ComputeRouteRecommendation>,
    pub extraction: Option<&'a QuoteExtractionResult>,
    pub contact_reveal: Option<&'a str>,
    pub pending_api_token_ids: BTreeSet<&'a str>,
    pub confirming_clear_deals: bool,
    pub sell_gpu: ArkhaiGpu,
    pub sell_hours: u32,
    pub sell_bounty_cents: u64,
    pub offering: Off,
    pub sell_mechanisms: &'a [Mech],
    pub sell_url_val: &'a str,
}

pub fn build_arkhai_blocks(i: &ArkhaiViewInput<'_>) -> Vec<ViewBlock<ArkhaiCmd>> {
    use ArkhaiCmd::*;
    let snap = i.snap;
    let dis = i.locked || i.net_busy;
    let mut page = ViewPage::default();
    page.header(
        "Arkhai SCM",
        Some(i.posture_subtitle.clone()),
        vec![
            ghost_control("arkhai-load-snapshot", "Refresh", dis, Refresh),
            ghost_control("arkhai-batch-reconcile", "Reconcile", dis, ReconcileTab),
        ],
    );
    page.tabs(
        "arkhai-subtab",
        choice_strip(ArkhaiTab::ITEMS, i.sub_tab, SetTab),
    );
    page.tabs(
        "arkhai-mode",
        choice_strip(MODES, snap.config.live_mode, SetLive),
    );
    page.tabs(
        "arkhai-net",
        choice_strip(NETS, snap.config.network, SetNet),
    );
    let mn = pick(
        snap.config.live_mode,
        "Live escrow requires system confirmation.",
        "Sim applies only to staged escrow.",
    );
    page.quiet(format!("{mn} Storefront actions use the selected service."));
    match i.sub_tab {
        ArkhaiTab::Market => page.rows("arkhai-market-group", |r| build_market(r, i)),
        ArkhaiTab::Deals => page.rows("arkhai-deals-group", |r| build_deals(r, i)),
        ArkhaiTab::Sell => page.rows("arkhai-sell-group", |r| build_sell(r, i)),
        ArkhaiTab::Agents => page.rows("arkhai-agents-group", |r| build_agents(r, i)),
    };
    let tr = format!("{} tracked", format_thousands(snap.deals.len() as u64));
    let fl = plural(
        snap.action_graph.in_flight_tx_count,
        "pending transaction",
        "pending transactions",
    );
    page.metrics(
        None,
        None,
        None,
        vec![
            ViewMetric::new(
                "Active Escrows",
                format_thousands(snap.active_deal_count as u64),
                tr,
            ),
            ViewMetric::new(
                "Reclaimable",
                format_thousands(snap.reclaimable_deal_count as u64),
                fl,
            ),
            ViewMetric::new(
                "Agent Proposals",
                format_thousands(snap.pending_proposal_count as u64),
                "Awaiting review",
            ),
        ],
    );
    page.into_blocks()
}

fn build_market(r: &mut ViewRows<ArkhaiCmd>, i: &ArkhaiViewInput<'_>) {
    use ArkhaiCmd::*;
    let snap = i.snap;
    let busy = i.locked || i.net_busy;
    let blk = busy || !snap.posture.allowed;
    let (sub, bid, blbl, rot) = match &snap.buyer_identity {
        Some(id) => (
            format!(
                "{} · No chain wallet needed for SCM v0.5.0",
                end_truncate(&id.principal, 34)
            ),
            "arkhai-rotate-id",
            "Rotate ID",
            true,
        ),
        None => (
            format!("Create an ID to negotiate or publish · {DEFAULT_ARKHAI_WEBAPP_LOGIN_URL}"),
            "arkhai-create-id",
            "Create Ed25519 ID",
            false,
        ),
    };
    r.act(
        "Marketplace Identity",
        sub,
        ViewAction::ghost(bid, blbl, busy, ManageId(rot)),
    );
    let wt = "Dedicated Arkhai Wallet";
    if let Some(err) = i.wallet_error {
        r.kv(wt, err, "Unavailable");
    } else if let Some(addr) = i.wallet_address {
        let st = i.wallet_status.map_or_else(
            || snap.config.network.label().to_owned(),
            |w| {
                format!(
                    "Gas {} · {} · USDC allowance {}",
                    w.eth_balance_display, w.usdc_balance_display, w.usdc_allowance_display
                )
            },
        );
        r.mono("arkhai-address", addr);
        r.act(
            "ETH and USDC",
            st,
            ViewAction::ghost("arkhai-balances", "Check Balances", blk, Balances),
        );
    } else {
        r.act(
            wt,
            "Needed for live escrow.",
            ViewAction::ghost(
                "arkhai-wallet",
                "Create Arkhai Wallet",
                i.locked,
                CreateWallet,
            ),
        );
    }
    r.slot(SLOT_REG);
    let regs = snap.config.effective_registries();
    let book_s = match i.orderbook {
        OrderbookView::NotLoaded if regs.is_empty() => DEFAULT_ARKHAI_REGISTRY_URL.into(),
        OrderbookView::NotLoaded => plural(regs.len(), "registry", "registries"),
        OrderbookView::Error(reason) => format!("Orderbook error: {reason}"),
        OrderbookView::Loaded(b) => {
            let cnt = b.catalog_entries.len().max(b.listings.len());
            let n = plural(cnt, "listing", "listings");
            let src = plural(b.descriptors.len().max(1), "registry", "registries");
            let v = pick(b.protocol_version == 3, " · v3", "");
            let di = plural(b.dropped_injection_count, "injection", "injections");
            let sc = plural(b.scrubbed_secret_count, "secret", "secrets");
            format!("{n} from {src}{v} (dropped {di}, scrubbed {sc}).")
        }
    };
    let mut ob_ctrls = choice_controls("arkhai-domain", DOMS, i.domain_filter, false, SetDomain);
    ob_ctrls.push(ghost_control(
        "arkhai-save-default-registry",
        "Add Registry",
        busy,
        AddReg,
    ));
    ob_ctrls.push(primary_control(
        "arkhai-fetch-listings",
        "Fetch Live Listings",
        blk,
        FetchListings,
    ));
    r.ctrls("Live SCM Orderbook", book_s, ob_ctrls);
    for (rx, reg) in regs.iter().enumerate() {
        let ttl = reg.label.as_ref().unwrap_or(&reg.url);
        let pin = pick(reg.pinned_principals.is_empty(), "unpinned", "v3 pinned");
        let det = format!(
            "{} · {pin}",
            reg.schema_id.as_deref().unwrap_or("any domain")
        );
        r.act(
            ttl,
            det,
            ViewAction::ghost(
                format!("arkhai-remove-reg-{rx}"),
                "Remove",
                busy,
                RemoveReg(reg.url.clone()),
            ),
        );
    }
    r.slot(SLOT_DETAIL_MARKET);
    r.ctrls(
        "Settlement",
        "Choose terms before negotiating.",
        choice_controls("arkhai-settlement", MECHS, i.mechanism, false, SetMech),
    );
    let mut comp = choice_controls("arkhai-shape", SHAPES, i.shape, false, SetShape);
    comp.extend(choice_controls(
        "arkhai-hours",
        HOURS,
        i.router_hours,
        false,
        SetHours,
    ));
    r.ctrls("Compute", "vCPUs · RAM · disk", comp);
    let mut pre = vec![toggle_control(
        "arkhai-recurring",
        "Recurring VM",
        i.recurring,
        false,
        ToggleRecurring,
    )];
    pre.extend(choice_controls(
        "arkhai-stop",
        STOPS,
        i.stop_rule,
        false,
        SetStop,
    ));
    r.ctrls("Prepaid VM", "Choose when billing stops.", pre);
    r.ctrls(
        "API credits",
        "Quantity to request",
        choice_controls(
            "arkhai-quantity",
            CREDITS,
            i.api_credit_quantity,
            false,
            SetCredits,
        ),
    );
    if let OrderbookView::Loaded(book) = i.orderbook {
        for e in &book.registry_errors {
            r.kv("Registry", e, "Check URL");
        }
        for (ix, e) in book.catalog_entries.iter().enumerate() {
            if i.domain_filter.is_some_and(|d| d != e.domain_kind) {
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
            let det = format!(
                "{} · {} · {pr} · {} · {}",
                off_name(e.offering_mode),
                e.region.as_deref().unwrap_or("global"),
                e.settlement_mechanisms.join(", "),
                e.storefront_url
                    .as_deref()
                    .unwrap_or("Enter a storefront URL above"),
            );
            let mut acts = Vec::new();
            if api || e.storefront_url.is_some() {
                let lbl = pick(api, "Buy Credits", "Negotiate");
                let dis = blk || snap.buyer_identity.is_none();
                acts.push(ViewAction::primary(
                    format!("arkhai-offer-{ix}"),
                    lbl,
                    dis,
                    Negotiate(e.clone()),
                ));
            }
            if !api
                && let (Some(gpu), Some(rate)) = (e.gpu_tier, e.hourly_vm_cents)
                && e.gpu_count > 0
            {
                let p = ArkhaiStageParams {
                    reference: e.reference.clone(),
                    gpu,
                    gpu_count: e.gpu_count,
                    hours: i.router_hours.min(e.max_hours.max(1)),
                    hourly_vm_cents: rate,
                    fees_cents: e.fees_cents,
                };
                acts.push(ViewAction::ghost(
                    format!("arkhai-stage-listing-{ix}"),
                    "Stage Deal",
                    i.locked,
                    Stage(p),
                ));
            }
            r.acts(ttl, det, acts);
        }
    }
    let mut r_ctrls = choice_controls("arkhai-vram", VRAMS, i.router_vram_gb, false, SetVram);
    r_ctrls.extend([
        toggle_control(
            "arkhai-router-private",
            "Private Weights",
            i.router_private_weights,
            false,
            TogglePrivateWeights,
        ),
        toggle_control(
            "arkhai-router-dedicated",
            "Dedicated VM",
            i.router_dedicated_vm,
            false,
            ToggleDedicatedVm,
        ),
        primary_control("arkhai-run-router", "Route Intent", busy, Route),
    ]);
    let r_sub = format!(
        "{} GB VRAM · {} h · Private weights: {} · Dedicated VM: {}",
        i.router_vram_gb,
        i.router_hours,
        pick(i.router_private_weights, "On", "Off"),
        pick(i.router_dedicated_vm, "On", "Off"),
    );
    let q_sub = i.extraction.map_or_else(
        || "Leave empty to try sample quotes. Quotes stay on this device.".into(),
        |ex| {
            format!(
                "{} extracted · {} scrubbed · injection: {}",
                plural(ex.rows.len(), "quote", "quotes"),
                plural(ex.scrubbed_count, "secret", "secrets"),
                pick(ex.injection_flagged, "Flagged", "Clean"),
            )
        },
    );
    r.ctrls("Compare compute options", r_sub, r_ctrls);
    r.slot(SLOT_QUOTE);
    r.act(
        "Compare quotes locally",
        q_sub,
        ViewAction::ghost("arkhai-extract-quotes", "Scrub & Extract", busy, Extract),
    );
    if let Some(rec) = i.route {
        r.kv(
            format!("Recommended: {}", rec.headline),
            &rec.rationale,
            plural(rec.rails.len(), "rail", "rails"),
        );
        for c in &rec.rails {
            let d = c
                .block_reason
                .clone()
                .unwrap_or_else(|| format!("{} · {}", c.privacy_posture, c.summary));
            r.kv(
                format!("{}{}", c.title, pick(c.recommended, " ★", "")),
                d,
                pick(c.eligible, "Eligible", "Blocked"),
            );
        }
    }
    if let Some(ex) = i.extraction {
        let fb = i.router_hours.max(1);
        for (ix, q) in ex.rows.iter().enumerate() {
            let (gpu_count, hours, hourly_vm_cents, fees_cents) =
                parse_canonical_arkhai_quote_line(&q.canonical_line)
                    .unwrap_or_else(|| (1, fb, (q.total_cents / u64::from(fb)).max(1), 0));
            let p = ArkhaiStageParams {
                reference: q.reference.clone(),
                gpu: q.gpu,
                gpu_count,
                hours,
                hourly_vm_cents,
                fees_cents,
            };
            r.act(
                gpu_ttl(&p.reference, p.gpu_count, p.gpu),
                end_truncate(&q.canonical_line, 72),
                ViewAction::ghost(
                    format!("arkhai-stage-quote-{ix}"),
                    "Stage Deal",
                    i.locked,
                    Stage(p),
                ),
            );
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
        r.kv(
            format!("{} (chain {})", pin.name, pin.chain_id),
            format!(
                "{} · {}",
                end_truncate(&pin.address, 44),
                arkhai_evidence_label(pin.evidence_state)
            ),
            b,
        );
    }
}

fn build_deals(r: &mut ViewRows<ArkhaiCmd>, i: &ArkhaiViewInput<'_>) {
    use ArkhaiCmd::*;
    let snap = i.snap;
    r.slot(SLOT_DETAIL_DEALS).slot(SLOT_HW);
    if let Some(rev) = i.contact_reveal {
        r.banner(
            None,
            ViewTone::InfoBlue,
            "Counterparty contact · session only",
            Some(rev.to_owned()),
            vec![],
        );
    }
    if snap.deals.is_empty() {
        r.kv(
            "No Arkhai Escrows Tracked",
            "Stage a deal from Market, Sell, or an Agent proposal to inspect ERC-7730 lock/reclaim.",
            "0 deals",
        );
    }
    let now = Utc::now();
    let lb = i.locked || i.net_busy;
    for (ix, deal) in snap.deals.iter().enumerate() {
        let busy = lb || deal.needs_receipt() || deal.is_ended();
        let off = deal.live_broadcast
            && (!snap.posture.allowed
                || i.wallet_address.is_none()
                || !snap.config.live_mode
                || snap.config.network != deal.network);
        let past = dl_past(&deal.terms.reclaim_deadline_utc, now);
        let mut acts = Vec::new();
        if let Some(op) = arkhai_deal_operation(deal) {
            let (lbl, dis) = match op {
                "arkhai.erc7730_lock.v3" => ("Review & Lock", past != Some(false)),
                "arkhai.erc7730_reclaim.v3" => (
                    "Review & Reclaim",
                    deal.live_broadcast && past != Some(true),
                ),
                _ => ("Release Escrow", false),
            };
            acts.push(ViewAction::primary(
                format!("arkhai-deal-review-{ix}"),
                lbl,
                busy || off || dis,
                DealDrawer(deal.deal_id.clone(), op),
            ));
        }
        let did = deal.deal_id.clone();
        match deal.stage {
            AlkahestStage::Demand
                if deal.approve_tx_hash.is_none()
                    && deal.escrow_tx_hash.is_none()
                    && deal.escrow_uid.is_none() =>
            {
                acts.push(ViewAction::ghost(
                    format!("arkhai-deal-dismiss-{ix}"),
                    "Dismiss",
                    busy,
                    DismissDeal(did),
                ));
            }
            AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck | AlkahestStage::Disputed => {
                let dis = busy || (deal.live_broadcast && deal.escrow_uid.is_none());
                acts.push(ViewAction::primary(
                    format!("arkhai-deal-hw-{ix}"),
                    "Verify Hardware",
                    dis,
                    VerifyHw(did),
                ));
            }
            AlkahestStage::Fulfilled if !deal.live_broadcast => {
                acts.push(ViewAction::primary(
                    format!("arkhai-deal-settle-{ix}"),
                    "Settle Sim",
                    busy,
                    SettleSim(did),
                ));
            }
            _ => {}
        }
        acts.push(ViewAction::ghost(
            format!("arkhai-deal-plan-{ix}"),
            "Node / Funding Plan",
            lb,
            InspectPlan(deal.clone()),
        ));
        let out = match deal.settlement_outcome {
            Some(AlkahestSettlementOutcome::ManualRequired) => " · Manual review (open)",
            Some(AlkahestSettlementOutcome::Collected) => " · Collected (open)",
            Some(AlkahestSettlementOutcome::Expired) => " · Ended: expired",
            Some(AlkahestSettlementOutcome::Reclaimed) => " · Ended: reclaimed",
            Some(AlkahestSettlementOutcome::Failed) => " · Ended: failed",
            None => "",
        };
        let mut sub = format!(
            "{} · {} ({}) · {} · deadline {}{out}",
            arkhai_stage_label(deal.stage),
            format_usd_cents(deal.terms.total_cents),
            pick(deal.live_broadcast, "Live", "Sim"),
            deal.network.label(),
            end_truncate(&deal.terms.reclaim_deadline_utc, 20),
        );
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
            r.mono(format!("arkhai-pending-{ix}"), format!("{lbl}: {h}"));
        }
        if off {
            sub.push_str(" · Select Live, the matching network and an available Arkhai wallet.");
        }
        if let Some(u) = &deal.escrow_uid {
            r.mono(format!("arkhai-uid-{ix}"), format!("Escrow UID: {u}"));
        }
        r.acts(deal_ttl(&deal.terms), sub, acts);
    }
    for (ix, ag) in snap.agreements.iter().enumerate() {
        push_agreement_row(r, ix, ag, i);
    }
    let clr_dis = lb || in_use(snap) || (snap.deals.is_empty() && snap.proposals.is_empty());
    if i.confirming_clear_deals {
        r.push(confirm_row(
            "arkhai-clear-deals-sheet",
            ViewTone::SecurityOrange,
            "Confirm Clear Local Arkhai Journal",
            Some(
                "Removes local deal and proposal history. This cannot undo a live transaction."
                    .into(),
            ),
            ("arkhai-clear-deals-cancel", "Cancel", ArmClear(false)),
            (
                "arkhai-clear-deals-confirm",
                "Confirm Clear",
                ViewBtn::Primary,
                clr_dis,
                ConfirmClear,
            ),
        ));
    } else {
        r.act(
            "Clear Local Arkhai Journal",
            IN_USE_MSG,
            ViewAction::ghost(
                "arkhai-clear-deals-arm",
                "Clear Local Deals",
                clr_dis,
                ArmClear(true),
            ),
        );
    }
}

fn push_agreement_row(
    r: &mut ViewRows<ArkhaiCmd>,
    ix: usize,
    ag: &ScmAgreementRecord,
    i: &ArkhaiViewInput<'_>,
) {
    let stage = cloak_pack_sdk::path_safety::humanize_debug_enum(&format!("{:?}", ag.stage));
    let mut det = format!("{} · {stage} · {}", ag.mechanism.label(), ag.storefront_url);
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
            let sr =
                cloak_pack_sdk::path_safety::humanize_debug_enum(&format!("{:?}", ag.stop_rule));
            det.push_str(&format!(" · Prepaid · {sr}"));
        }
    }
    for (k, id) in [
        ("Obligation", &ag.obligation_ref),
        ("Reservation", &ag.reservation_id),
    ] {
        if let Some(id) = id {
            det.push_str(&format!(" · {k} {}", end_truncate(id, 18)));
        }
    }
    for n in [
        &ag.agreed_amount_display,
        &ag.last_status_note,
        &ag.api_base_url,
        &ag.door_provider_id,
    ]
    .into_iter()
    .flatten()
    {
        det.push_str(&format!(" · {n}"));
    }
    if ag.contact_redacted {
        det.push_str(" · Contact deleted");
    }
    let mut ops = Vec::new();
    if ag.negotiation_id.is_none() {
        det.push_str(" · Retry the same offer in Market to recover the request.");
    } else if ag.stage == Stage::Negotiating {
        ops.extend([("accept", "Accept"), ("exit", "Exit")]);
    } else if matches!(ag.stage, Stage::Accepted | Stage::Settling) {
        ops.extend([("settle", "Settle"), ("recover", "Recover Status")]);
    } else if ag.stage == Stage::Active {
        ops.push(("recover", "Recover Status"));
        if ag.recurring_prepaid {
            ops.extend([("stop", "Stop VM"), ("lifecycle", "Lifecycle")]);
        }
    }
    if ag.mechanism == Mech::ContactExchangeV1
        && ag.obligation_ref.is_some()
        && !ag.contact_redacted
    {
        ops.extend([
            ("start", "Start Intro"),
            ("read", "Read Contact"),
            ("end", "End & Delete PII"),
        ]);
    }
    if i.pending_api_token_ids.contains(ag.agreement_id.as_str()) {
        ops.push(("save", "Save Key to Cloak Door"));
    }
    let ag_steps = match ag.stage {
        Stage::Negotiating => [
            ("Negotiating", 1u8),
            ("Accepted", 0),
            ("Settling", 0),
            ("Active", 0),
        ],
        Stage::Accepted => [
            ("Negotiating", 2),
            ("Accepted", 1),
            ("Settling", 0),
            ("Active", 0),
        ],
        Stage::Settling => [
            ("Negotiating", 2),
            ("Accepted", 2),
            ("Settling", 1),
            ("Active", 0),
        ],
        Stage::Active | Stage::IntroductionReady => [
            ("Negotiating", 2),
            ("Accepted", 2),
            ("Settling", 2),
            ("Active", 1),
        ],
        Stage::Completed | Stage::Stopped => [
            ("Negotiating", 2),
            ("Accepted", 2),
            ("Settling", 2),
            ("Active", 2),
        ],
        Stage::Failed => [
            ("Negotiating", 2),
            ("Accepted", 2),
            ("Settling", 3),
            ("Active", 0),
        ],
    };
    r.steps(format!("arkhai-ag-steps-{ix}"), ag_steps);
    let acts = ops
        .into_iter()
        .map(|(op, lbl)| {
            let dis = i.net_busy
                || (op != "save" && (!i.snap.posture.allowed || i.snap.buyer_identity.is_none()));
            let cmd = if op == "save" {
                ArkhaiCmd::SaveDoorKey(ag.clone())
            } else {
                ArkhaiCmd::AgAct(ag.clone(), op)
            };
            ViewAction::ghost(format!("arkhai-ag-{ix}-{op}"), lbl, dis, cmd)
        })
        .collect();
    r.acts(&ag.reference, det, acts);
}

fn build_sell(r: &mut ViewRows<ArkhaiCmd>, i: &ArkhaiViewInput<'_>) {
    use ArkhaiCmd::*;
    let gpu = i.sell_gpu;
    let hrs = i.sell_hours.max(1);
    let rate = gpu.reference_hourly_cents_per_gpu();
    let (tot, cap) = checked_escrow_total_cents(rate, u64::from(hrs), 0)
        .map(|(t, b)| (t, be32_to_hex(&b)))
        .unwrap_or((0, "0x0".into()));
    let (m_sub, m_val) =
        match check_bounty_compute_margin("task-margin", i.sell_bounty_cents.max(100), tot) {
            Ok(m) => (
                m.rationale,
                format!(
                    "{}% {}",
                    m.compute_share_pct,
                    pick(m.within_safe_margin, "OK", "Over 60%")
                ),
            ),
            Err(e) => (e.to_string(), "Invalid".into()),
        };
    let calc = format!(
        "1 × {} ({} GB min VRAM) · {}/h · {hrs} h = {} (cap {})",
        gpu.as_str(),
        gpu.expected_min_vram_gb(),
        format_usd_cents(rate),
        format_usd_cents(tot),
        end_truncate(&cap, 22),
    );
    let mut calc_ctrls = choice_controls("arkhai-sell-gpu", GPUS, gpu, false, SetSellGpu);
    calc_ctrls.extend(choice_controls(
        "arkhai-sell-hrs",
        HOURS,
        hrs,
        false,
        SetSellHours,
    ));
    r.ctrls("SCM Offer & Escrow Calculator", calc, calc_ctrls);
    let mut m_ctrls = choice_controls(
        "arkhai-bounty",
        BOUNTIES,
        i.sell_bounty_cents,
        false,
        SetSellBounty,
    );
    m_ctrls.push(quiet(m_val));
    r.ctrls("Bounty Compute Margin Guardrail (<= 60%)", m_sub, m_ctrls);
    r.act(
        "Stage Deal From Offer Terms",
        "Review these terms in Deals before locking funds.",
        ViewAction::primary("arkhai-sell-stage", "Stage Deal", i.locked, StageSell),
    );
    r.slot(SLOT_SELL_URL).slot(SLOT_DETAIL_SELL);
    let mut list_ctrls = choice_controls(
        "arkhai-sell-domain",
        SELL_DOMS,
        i.offering == Off::ApiCredits,
        false,
        SetSellApi,
    );
    list_ctrls.extend(choice_controls(
        "arkhai-offering",
        OFFERINGS,
        i.offering,
        false,
        SetOffering,
    ));
    r.ctrls("Listing", "Select a domain and offering.", list_ctrls);
    let mechs = MECHS
        .iter()
        .enumerate()
        .map(|(ix, &(m, lbl))| {
            toggle_control(
                format!("arkhai-method-{ix}"),
                lbl,
                i.sell_mechanisms.contains(&m),
                false,
                ToggleSellMech(m),
            )
        })
        .collect();
    r.ctrls("Settlement", "Select all accepted methods.", mechs);
    let unav = i.net_busy || !i.snap.posture.allowed || i.snap.buyer_identity.is_none();
    let hint = pick(
        i.snap.buyer_identity.is_none(),
        "Create your Ed25519 ID in Market to publish.",
        "Use a public HTTPS URL and select at least one settlement method.",
    );
    let sell_acts = SELLER_ACTS
        .into_iter()
        .map(|(op, lbl)| {
            let dis = i.sell_mechanisms.is_empty()
                || i.net_busy
                || (op != "draft" && (unav || pub_url(i.sell_url_val).is_none()));
            ViewAction::ghost(format!("arkhai-seller-{op}"), lbl, dis, SellerAct(op))
        })
        .collect();
    r.acts("Publish listing", hint, sell_acts);
    for (ix, l) in i.snap.seller_listings.iter().enumerate() {
        let st = cloak_pack_sdk::path_safety::humanize_debug_enum(&format!("{:?}", l.status));
        let mut ctrls = vec![quiet(st)];
        if l.remote_listing_id.is_some() && matches!(l.status, LSt::Published | LSt::Paused) {
            let tgl = pick(
                l.status == LSt::Paused,
                ("resume", "Resume"),
                ("pause", "Pause"),
            );
            for (op, lbl) in [tgl, ("close", "Close")] {
                ctrls.push(ghost_control(
                    format!("arkhai-listing-{ix}-{op}"),
                    lbl,
                    unav,
                    ManageListing(l.clone(), op),
                ));
            }
        }
        r.ctrls(&l.title, &l.target_url, ctrls);
    }
}

fn build_agents(r: &mut ViewRows<ArkhaiCmd>, i: &ArkhaiViewInput<'_>) {
    use ArkhaiCmd::*;
    let snap = i.snap;
    let tn = plural(arkhai_mcp_tool_definitions().len(), "tool", "tools");
    let call = snap.action_graph.available_agent_tools.join(", ");
    r.kv(
        "Arkhai MCP Tools & Action Graph",
        format!("{tn} defined · Callable: {call}"),
        format!("{} pending", snap.pending_proposal_count),
    );
    for blk in &snap.action_graph.blocked_agent_tools {
        r.kv(
            format!("Blocked Tool · {}", blk.code),
            format!("{} Next: {}", blk.summary, blk.human_action),
            "Gated",
        );
    }
    if snap.proposals.is_empty() {
        r.kv(
            "No Agent Deal Proposals",
            "Agents can propose deals. You decide whether to stage them.",
            "0 proposals",
        );
    }
    for (ix, prop) in snap.proposals.iter().enumerate() {
        let sub = format!(
            "From {} ({}) · {} · {} · deadline {}",
            prop.caller_label,
            pick(prop.is_remote, "Remote MCP", "Local MCP"),
            format_usd_cents(prop.terms.total_cents),
            end_truncate(&prop.rationale, 48),
            end_truncate(&prop.terms.reclaim_deadline_utc, 20),
        );
        let ctrls = match prop.status {
            ArkhaiProposalStatus::Approved => vec![quiet("Approved")],
            ArkhaiProposalStatus::Rejected => vec![quiet("Rejected")],
            ArkhaiProposalStatus::PendingOwnerApproval => vec![
                primary_control(
                    format!("arkhai-prop-review-{ix}"),
                    "Review & Approve",
                    i.locked,
                    ApproveProp(prop.clone()),
                ),
                ghost_control(
                    format!("arkhai-prop-reject-{ix}"),
                    "Reject",
                    i.locked,
                    RejectProp(prop.proposal_id.clone()),
                ),
            ],
        };
        r.ctrls(deal_ttl(&prop.terms), sub, ctrls);
    }
}
