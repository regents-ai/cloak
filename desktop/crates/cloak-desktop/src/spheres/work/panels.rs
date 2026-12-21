//! Domain-specific detail panels plugged into `WorkWorkbenchShell` for all 12 Local Work tabs,
//! wired directly to `cloak_core` registries, posture checks, and side-effect-free disk reads.

use super::darkbloom::is_apple_silicon_host;
use super::pick;
use super::schema::{
    ArkhaiSubTab, LiveLoadState, PlatformSupportKind, WORK_TAB_SPECS, WorkTabId,
    arkhai_evidence_label, arkhai_stage_label, is_arkhai_deal_in_flight,
    parse_canonical_arkhai_quote_line,
};
use super::state::{
    AntseedOfferSort, AntseedProjectNav, ArkhaiDealStageParams, Cx, WorkWorkbenchView,
};
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, gallery};
use cloak_core::arkhai::{
    AlkahestSettlementOutcome, AlkahestStage, ArkhaiGpu, ArkhaiNetwork, ArkhaiProposalStatus,
    ArkhaiSnapshot, DEFAULT_ARKHAI_REGISTRY_URL, DEFAULT_ARKHAI_WEBAPP_LOGIN_URL, DealTerms,
    ScmDomainKind, ScmOfferingMode, arkhai_mcp_tool_definitions, check_bounty_compute_margin,
    checked_escrow_total_cents, compiled_arkhai_contracts, evaluate_arkhai_network_posture,
    format_usd_cents, verify_arkhai_contract,
};
use cloak_core::imd::models::ImdRoute;
use cloak_core::notebooks::{
    NotebookTemplateKind, PINNED_MARIMO_VERSION, PINNED_PYTHON_VERSION, notebook_template_catalog,
};
use cloak_core::pearl::{
    PEARL_CODING_AGENTS, PEARL_EU_BASE_URL, PEARL_GLOBAL_BASE_URL, PearlResidency,
    summarize_pearl_telemetry,
};
use cloak_core::poidh::{PoidhPinningProvider, evaluate_poidh_egress};
use cloak_core::science::{
    COMPILED_SCIENCE_CONTRACTS, EvidenceState, LEGAL_OWNERSHIP_WARNING,
    MOLECULE_PRIVATE_ENCRYPTED_LABEL, RIGHTS_INTERPRETATION_NOT_COMPUTED,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::{
    Btn, EmptyState, FormPageBuilder, Format, MetricItem, MetricStrip, NoticeTone, PageHeader,
    PostureBanner, Row, SectionTabs, UiSurface,
};
use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

type PanelAction = fn(&mut WorkWorkbenchView, &mut Cx);

fn panel_page(
    id: &'static str,
    title: &'static str,
    detail: impl Into<SharedString>,
    cx: &App,
) -> FormPageBuilder {
    FormPageBuilder::new(id).gap(10.).standalone(
        UiSurface::section_header(title, Some(detail.into()), cx),
        cx,
    )
}

fn snapshot_prompt<T>(
    page: FormPageBuilder,
    state: &LiveLoadState<T>,
    (slug, error_title): (&str, &'static str),
    (title, detail): (&'static str, impl Into<SharedString>),
    (notice, first): (Option<Div>, Option<AnyElement>),
    load: PanelAction,
    cx: &mut Cx,
) -> Stateful<Div> {
    if let LiveLoadState::Error { reason } = state {
        let retry = Btn::v_ghost(format!("{slug}-retry-btn"), "Retry Load", load, cx);
        let bn = PostureBanner::new(NoticeTone::ErrorRed, error_title)
            .body(reason.clone())
            .action(retry)
            .render(cx);
        return page.standalone(bn, cx).finish(cx);
    }
    let btn = (
        format!("{slug}-load-btn"),
        "Load Snapshot",
        Btn::Primary,
        false,
    );
    page.when_some(notice, |p, n| p.standalone(n, cx))
        .bare_section(format!("{slug}-not-loaded"), cx)
        .rows(first)
        .view_action(title, detail, btn, load, cx)
        .finish(cx)
}

fn note_banner(page: FormPageBuilder, note: Option<&(bool, String)>, cx: &App) -> FormPageBuilder {
    let Some((ok, msg)) = note else { return page };
    page.banner(
        pick(*ok, NoticeTone::InfoBlue, NoticeTone::ErrorRed),
        msg.clone(),
        None,
        cx,
    )
}

fn feed_bar(
    (id, load): (&'static str, PanelAction),
    (toggle_id, route_label, via_tor, toggle): (&'static str, &'static str, bool, PanelAction),
    (fetch_id, label, disabled, fetch): (&'static str, &'static str, bool, PanelAction),
    (check_id, check_label, check): (&'static str, &'static str, PanelAction),
    cx: &mut Cx,
) -> Div {
    UiSurface::bar()
        .gap_1p5()
        .child(Btn::v_ghost(id, "Refresh Local", load, cx))
        .child(Btn::v_toggle(toggle_id, route_label, via_tor, toggle, cx))
        .child(Btn::v_primary(fetch_id, label, disabled, fetch, cx))
        .child(Btn::v_ghost(check_id, check_label, check, cx))
}

fn load_badge<T>(st: &LiveLoadState<T>, is_empty: fn(&T) -> bool) -> &'static str {
    match st {
        LiveLoadState::NotLoaded => "Not loaded",
        LiveLoadState::Error { .. } => "Error",
        LiveLoadState::Loaded(v) if is_empty(v) => "Empty",
        LiveLoadState::Loaded(_) => "Loaded",
    }
}

fn gpu_title(reference: &str, count: u32, gpu: ArkhaiGpu) -> String {
    format!("{reference} · {count} × {}", gpu.as_str())
}

fn deal_title(terms: &DealTerms) -> String {
    format!(
        "{} ({} h)",
        gpu_title(&terms.reference, terms.gpu_count, terms.gpu),
        terms.hours
    )
}

impl WorkWorkbenchView {
    pub(super) fn antseed_proposal_row(
        &self,
        (id, label, act, title): (&'static str, &str, &'static str, &str),
        step: Option<String>,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let button = (id, label.to_owned(), Btn::Primary, dis);
        let detail = step.unwrap_or_else(|| "Requires owner approval.".into());
        let proposal = title.to_owned();
        let request = move |this: &mut Self, cx: &mut Cx| {
            this.stage_antseed_owner_proposal(act, &proposal, cx);
        };
        Row::view_action(title.to_owned(), detail, button, request, cx)
    }

    pub(crate) fn render_domain_panel(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        use WorkTabId as T;
        match self.active_tab {
            T::Overview => self.render_overview_panel(s, cx).into_any_element(),
            T::Darkbloom => self.render_darkbloom_panel(s, cx),
            T::Antseed => self.render_antseed_panel(s, cx).into_any_element(),
            T::Malibu => self.render_malibu_panel(s, cx).into_any_element(),
            T::Taskmarket => self.render_taskmarket_panel(s, cx).into_any_element(),
            T::Poidh => self.render_poidh_panel(s, cx).into_any_element(),
            T::Arkhai => self.render_arkhai_panel(s, cx).into_any_element(),
            T::Yukon => self.render_yukon_panel(cx).into_any_element(),
            T::Bio => self.render_bio_panel(s, cx).into_any_element(),
            T::Pearl => self.render_pearl_panel(s, cx).into_any_element(),
            T::Imd => self.render_imd_panel(s, cx).into_any_element(),
            T::Visa => self.render_visa_panel(s, cx).into_any_element(),
        }
    }

    fn render_overview_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let caps = self.service.platform_capabilities();
        let pend: usize = WorkTabId::ALL
            .iter()
            .map(|&t| self.pending_reconcile_count(t, cx))
            .sum();
        let mac_si = is_apple_silicon_host(&caps);
        let integrations = WORK_TAB_SPECS
            .iter()
            .filter(|x| x.id != WorkTabId::Overview);
        let total = integrations.clone().count();
        let shared = integrations
            .clone()
            .filter(|x| x.support == PlatformSupportKind::CrossPlatform)
            .count();
        let (pv, ps) = match self.read_only_pearl_spend() {
            Some((sp, cap)) => {
                let c = Format::usd_micros(cap);
                (
                    Format::usd_micros(sp.effective_today_micro_usd),
                    format!("of {c} UTC cap"),
                )
            }
            None => (
                "Not loaded".into(),
                "Open Pearl to inspect durable spend".into(),
            ),
        };
        let pins = self
            .workspace
            .read_with(cx, |ws, cx| ws.command_wheel_state(cx).pinned_sphere_apps)
            .unwrap_or_default();
        let query = self.filter_query.trim().to_lowercase();
        let mut cards: Vec<_> = integrations
            .filter_map(|sp| {
                let tgt = sp.id;
                let support = match sp.support {
                    PlatformSupportKind::CrossPlatform => "3-OS",
                    PlatformSupportKind::MacOsAppleSiliconHostOnly => "macOS Host",
                    PlatformSupportKind::ClientAllOsHostMacSilicon => "3-OS / MLX",
                };
                if !query.is_empty()
                    && ![
                        sp.label,
                        sp.slug,
                        sp.subtitle,
                        sp.category.label(),
                        sp.mcp_domain,
                        support,
                    ]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
                {
                    return None;
                }
                let key = if tgt == WorkTabId::Arkhai && pins.contains("work.arkhai scm") {
                    "work.arkhai scm".to_owned()
                } else {
                    format!("work.{}", sp.slug)
                };
                Some((sp, key, support))
            })
            .collect();
        cards.sort_by_key(|(_, key, _)| !pins.contains(key));
        let shown = cards.len();
        let quick = cloak_ui_kit::GalleryGrid {
            id: "work-quick-launch",
            min: 230.,
            max: 420.,
            gap: 12.,
            cards: cards
                .into_iter()
                .map(|(sp, key, support)| {
                    let tgt = sp.id;
                    let (card, actions) = gallery::card(
                        UiSurface::card(format!("work-card-{}", sp.slug), cx),
                        self.workspace.clone(),
                        (&pins, key),
                        sp.label,
                        (format!("work-quick-{}", sp.slug), "Open"),
                        cx,
                        move |this, w, cx| this.select_tab(tgt, w, cx),
                    );
                    card.child(
                        PageHeader::new(sp.label)
                            .compact()
                            .mark(super::shell::work_tab_mark(tgt, 24., cx))
                            .subtitle(sp.category.label())
                            .render(cx),
                    )
                    .child(UiSurface::quiet(sp.subtitle, cx))
                    .child(
                        UiSurface::bar()
                            .mt_auto()
                            .justify_between()
                            .child(UiSurface::quiet(support, cx))
                            .child(actions),
                    )
                })
                .collect(),
        };
        let plat_s = Format::pick(
            mac_si,
            "MLX & Darkbloom host capable",
            "Shared Work routes active",
        );
        let cov = format!("{shared} portable across 3 OSes");
        let plat = format!("{}/{}", caps.os, caps.arch);
        let m = [
            MetricItem::new("Work Integrations", total.to_string())
                .subtitle(cov)
                .primary(),
            MetricItem::new("Pending Reconcile", pend.to_string())
                .subtitle("Checked before new writes"),
            MetricItem::new("Host Platform", plat).subtitle(plat_s),
            MetricItem::new("Pearl Daily Spend", pv).subtitle(ps),
        ];
        let hdr_s = format!(
            "Policy epoch {} · All tabs follow Settings posture.",
            s.policy_epoch
        );
        let title = if query.is_empty() {
            "Quick Launch".to_owned()
        } else {
            format!("Quick Launch · {shown} of {total}")
        };
        let summary = MetricStrip::render(m, cx);
        let heatmap = self.render_overview_heatmap(s, cx);
        let gallery = UiSurface::col()
            .child(UiSurface::section_header(title, Some((hdr_s).into()), cx))
            .when(shown == 0, |el| {
                el.child(EmptyState::padded_quiet(
                    "No matching integrations. Try a name or category.",
                    cx,
                ))
            })
            .when(shown > 0, |el| el.child(quick));
        if query.is_empty() {
            UiSurface::col()
                .child(summary)
                .child(heatmap)
                .child(gallery)
        } else {
            UiSurface::col()
                .child(gallery)
                .child(heatmap)
                .child(summary)
        }
    }

    fn render_antseed_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        self.render_antseed_cockpit(s, cx)
    }

    pub(super) fn render_antseed_network_tab(
        &self,
        s: &AppSession,
        nav: &AntseedProjectNav,
        cx: &mut Cx,
    ) -> AnyElement {
        let mkt = self.read_only_antseed_offers(s, nav, cx);
        let via_tor = self.antseed_via_tor(s);
        let required = s.security_profile == SecurityProfile::AnonCloud;
        let route = Format::pick(via_tor, "Feed: Tor", "Feed: Direct HTTPS");
        let toggle = |view: &mut Self, cx: &mut Cx| {
            view.invalidate_in_flight();
            view.local.antseed_via_tor = !view.local.antseed_via_tor;
            view.local.antseed_market_note = None;
            cx.notify();
        };
        let feed = Btn::v_toggle("antseed-feed-tor", route, via_tor, toggle, cx).disabled(required);
        let dis = !self.antseed_market_allowed(s) || self.refresh_busy;
        let label = Format::pick(self.refresh_busy, "Loading…", "Refresh");
        let refresh = Btn::v_primary(
            "antseed-refresh",
            label,
            dis,
            Self::refresh_antseed_market,
            cx,
        );
        let updated = mkt
            .updated_at
            .as_deref()
            .and_then(|t| t.parse().ok())
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| format!("Updated {}", t.format("%Y-%m-%d %H:%M UTC")))
            .unwrap_or_else(|| "Refresh to load the latest offers.".into());
        let mut rows = vec![Row::sub("Antscan", updated, Btn::pair(feed, refresh), cx)];
        let net_profile =
            !s.offline_session_enforced && s.security_profile != SecurityProfile::LocalOnly;
        if net_profile && via_tor && !s.tor_available {
            let text = Format::pick(
                required,
                "Anonymous cloud requires Tor. Start Tor in Settings.",
                "Feed: Tor is on. Switch to Direct HTTPS or start Tor in Settings.",
            );
            let open =
                cx.listener(|t, _, w, cx| t.open_global_settings(SettingsAnchor::Tor, w, cx));
            let settings = Btn::act("antseed-tor-settings", "Open Settings…", Btn::Ghost, open);
            let bn = PostureBanner::new(NoticeTone::SecurityOrange, "Tor is off")
                .body(text)
                .action(settings)
                .render(cx);
            rows.push(bn.into_any_element());
        }
        if let Some((ok, msg)) = self.local.antseed_market_note.as_ref() {
            let tone = pick(*ok, NoticeTone::InfoBlue, NoticeTone::ErrorRed);
            rows.push(
                PostureBanner::new(tone, msg.clone())
                    .render(cx)
                    .into_any_element(),
            );
        }
        let qt = nav.network_query.trim();
        let q = Format::pick(qt.is_empty(), "(none)", qt);
        let fo = &[(false, "All offers"), (true, "Browse free offers")];
        let set_f = |t: &mut Self, free, cx: &mut Cx| {
            t.antseed_nav_mut().free_only = free;
            cx.notify();
        };
        let set_s = |t: &mut Self, sort, cx: &mut Cx| {
            t.antseed_nav_mut().sort = sort;
            cx.notify();
        };
        let flt = SectionTabs::view_choices("antseed-net-filter", fo, nav.free_only, set_f, cx);
        let srt = SectionTabs::view_choices(
            "antseed-net-sort",
            AntseedOfferSort::ITEMS,
            nav.sort,
            set_s,
            cx,
        );
        let fl = Format::pick(nav.free_only, "Free offers only", "All offers");
        let n = Format::plural(mkt.offers.len(), "offer", "offers");
        let sub = format!("Filter: {fl} · Query: {q} · Showing {n}");
        rows.push(Row::sub(
            "Offer Filter & Sort",
            sub,
            Btn::pair(flt, srt),
            cx,
        ));
        if let Some(err) = mkt.error {
            rows.push(Row::kv_sub("Market Search Status", err, "Blocked", cx));
        } else if mkt.offers.is_empty() {
            let message = if !mkt.has_cache {
                "Select Refresh to load offers from Antscan."
            } else if nav.free_only || !qt.is_empty() {
                "No offers match the current filters."
            } else {
                "Antscan returned no offers. Try refreshing later."
            };
            let count = UiSurface::quiet("0 offers", cx);
            let row = cloak_ui_kit::Row::custom("Network Offers", Some(message.into()), count, cx)
                .id("antseed-market-empty")
                .role(Role::Status)
                .aria_label(message)
                .test_support();
            rows.push(row.into_any_element());
        } else {
            let selected = nav.selected_offer.as_ref().map(|o| &o.offer_id);
            for (ix, o) in mkt.offers.into_iter().enumerate() {
                let active = selected == Some(&o.offer_id);
                let label = Format::pick(active, "Selected · Use", "Use offer");
                let det = format!("{} · {} · {}ms", o.provider_id, o.price_label, o.latency_ms);
                let id = format!("antseed-offer-use-{ix}");
                let ttl = format!("{} · {}", o.label, o.model_id);
                let name = format!("{label} · {ttl} · {}", o.provider_id);
                let cb =
                    cx.listener(move |t, _, _, cx| t.select_antseed_offer_for_use(o.clone(), cx));
                let button = Btn::act(id, label, pick(active, Btn::Primary, Btn::Ghost), cb)
                    .accessibility_label(name);
                rows.push(Row::sub(ttl, det, button, cx));
            }
        }
        UiSurface::group_rows("antseed-network-group", rows, cx).into_any_element()
    }

    fn render_malibu_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let (port, caps) = (
            self.host_readonly.read(cx).host.door_port,
            self.service.platform_capabilities(),
        );
        let mac_si = is_apple_silicon_host(&caps);
        let top = panel_page(
            "malibu-panel",
            "Malibu · 3-OS Incognito Client & Apple Silicon MLX Host",
            "Client routes through Privacy Shield on 3 OSes; local MLX host is Apple Silicon only.",
            cx,
        );
        let Some(ro) = self.local.malibu.loaded() else {
            return snapshot_prompt(
                top,
                &self.local.malibu,
                ("malibu", "Malibu local inspection failed"),
                (
                    "Malibu Local Status Not Loaded",
                    "Inspect read-only Malibu disclosures, egress posture, and local host state (zero writes).",
                ),
                (None, None),
                Self::load_malibu_state,
                cx,
            );
        };
        let (host_s, host_b) = if mac_si {
            let c = Format::pick(ro.cli_present, "Present", "Missing");
            let la = Format::pick(ro.launch_agent_present, "Installed", "Not installed");
            let cf = Format::pick(ro.config_present, "Saved", "None");
            let mf = Format::pick(ro.install_manifest_present, "Present", "None");
            let summary = format!("CLI: {c} · LaunchAgent: {la} · Config: {cf} · Manifest: {mf}");
            (
                summary,
                Format::pick(ro.cli_present, "Host CLI found", "Capable (not installed)"),
            )
        } else {
            let (os, ar) = (caps.os, caps.arch);
            let summary = format!(
                "Client-only on {os}/{ar}. Local MLX hosting requires macOS Apple Silicon."
            );
            (summary, "Client only")
        };
        let route_s = format!(
            "127.0.0.1:{port} -> Privacy Shield -> {} ({})",
            ro.api_base, ro.default_model
        );
        let eg_s = ro
            .egress_reason
            .clone()
            .unwrap_or_else(|| "Direct Private Cloud HTTPS allowed.".into());
        let allowed = ro.egress_allowed && self.is_network_allowed(s);
        let eg_b = Format::pick(allowed, "Allowed", "Paused");
        let pb = format!("{} {}", ro.plaintext_boundary, ro.verification_boundary);
        let ab = format!("{} {}", ro.app_attest_boundary, ro.credits_notice);
        let np = Format::plural(ro.proposals.len(), "proposal", "proposals");
        let mut page = top
            .bare_section("malibu-route-group", cx)
            .view_action(
                "Cloak Incognito Client Route (3-OS)",
                route_s,
                ("malibu-refresh-local", "Refresh Local", Btn::Ghost, false),
                Self::load_malibu_state,
                cx,
            )
            .kv("Egress Posture", eg_s, eg_b, cx)
            .kv("Local MLX Host Availability", host_s, host_b, cx)
            .kv(
                "Plaintext & Verification Boundary",
                pb,
                "Honest disclosure",
                cx,
            )
            .kv("App Attest & Beta Credits", ab, np, cx);
        if let Some(obs) = &ro.last_observed_at {
            let v = ro.last_cli_version.as_deref().unwrap_or("unknown");
            let pl = ro.last_pool_status.as_deref().unwrap_or("none");
            page = page.kv(
                "Last Host Observation",
                format!("CLI {v} · Pool {pl}"),
                obs.clone(),
                cx,
            );
        }
        page.finish(cx)
    }

    fn render_taskmarket_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let ht = "Taskmarket 10x · Highlighted Listings & Isolated Local Chat";
        let hs = "Paste taskmarket.dev/tasks/<id> or search above; isolated drafts exclude personal context.";
        UiSurface::col()
            .child(UiSurface::section_header(ht, Some(hs.into()), cx))
            .child(self.render_taskmarket_panel_body(s, cx))
    }

    fn render_poidh_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let tor = self.live_tor_proxy_uri(s.tor_available);
        let egress = |via_tor| {
            evaluate_poidh_egress(
                s.security_profile,
                s.offline_session_enforced,
                via_tor,
                tor.as_deref(),
            )
        };
        let eg = egress(self.local.poidh_via_tor);
        let s1 = egress(true);
        let top = panel_page(
            "poidh-panel",
            "POIDH v3 · Chain Pins, Local Cache, Proof Preflight & Tor Step-1",
            "Zero disk writes on read; Step-1 shield routes over Tor with zero clearnet fallback.",
            cx,
        );
        let Some(ro) = self.local.poidh.loaded() else {
            let eg_detail = eg.reason.clone().unwrap_or_else(|| {
                Format::pick(
                    eg.use_tor,
                    "Allowed over Tor SOCKS5.",
                    "Allowed over Direct HTTPS.",
                )
                .into()
            });
            let eg_kv = Row::kv_sub(
                "Feed Egress Posture",
                eg_detail,
                Format::pick(eg.allowed, "Allowed", "Blocked"),
                cx,
            );
            return snapshot_prompt(
                top,
                &self.local.poidh,
                ("poidh", "POIDH local state error"),
                (
                    "POIDH Local State Not Loaded",
                    "Inspect pinned v3 contracts (Ethereum, Base, Arbitrum), local ops, drafts, and IPFS pinning.",
                ),
                (None, Some(eg_kv)),
                Self::load_poidh_state,
                cx,
            );
        };
        let chains = ro
            .registry
            .iter()
            .map(|c| format!("{} ({})", c.display_name, c.chain_id))
            .collect::<Vec<_>>()
            .join(", ");
        let why = eg
            .reason
            .as_deref()
            .unwrap_or("Blocked by privacy posture.");
        let badge = load_badge(&self.local.poidh_feed, |f| f.items.is_empty());
        let (feed_s, feed_badge) = match &self.local.poidh_feed {
            LiveLoadState::NotLoaded if s.locked => {
                ("Unlock Cloak to fetch live bounties.".into(), "Locked")
            }
            LiveLoadState::NotLoaded if !eg.allowed => (why.to_owned(), "Blocked"),
            LiveLoadState::NotLoaded => ("Not fetched yet — click Fetch Live Feed.".into(), badge),
            LiveLoadState::Error { reason } => (format!("Feed error: {reason}"), badge),
            LiveLoadState::Loaded(f) => {
                let n = Format::plural(f.items.len(), "v3 bounty", "v3 bounties");
                let vt = Format::pick(f.verified_via_tor, "Yes", "Direct HTTPS");
                (
                    format!("{n} loaded ({} scanned, via Tor: {vt}).", f.total_scanned),
                    badge,
                )
            }
        };
        let tor_l = Format::pick(self.local.poidh_via_tor, "Feed: Tor", "Feed: Direct HTTPS");
        let fl = Format::pick(self.refresh_busy, "Loading…", "Fetch Live Feed");
        let f_dis = self.refresh_busy || s.locked || !eg.allowed;
        let on_tor = |t: &mut Self, cx: &mut Cx| {
            t.local.poidh_via_tor = !t.local.poidh_via_tor;
            t.invalidate_in_flight();
            cx.notify();
        };
        let bar = feed_bar(
            ("poidh-refresh-local", Self::load_poidh_state),
            ("poidh-tor-toggle", tor_l, self.local.poidh_via_tor, on_tor),
            ("poidh-fetch-feed", fl, f_dis, Self::fetch_poidh_feed),
            (
                "poidh-preflight-check",
                "Validate Link / Proof URL",
                Self::check_poidh_input,
            ),
            cx,
        );
        let (wallet_badge, wallet_detail) = match &ro.wallet {
            Some(w) if w.configured => (
                "Configured",
                w.wallet_address
                    .clone()
                    .unwrap_or_else(|| "Address unavailable".into()),
            ),
            Some(w) if w.key_stored_in_vault => {
                ("Locked", "wallet.seal present (could not unlock)".into())
            }
            _ => ("Not created", "No wallet.seal (zero-write check)".into()),
        };
        let (pin_s, pin_badge) = match &ro.pinning {
            None => ("No pinning configuration saved.".into(), "Not configured"),
            Some(x) if !x.configured => {
                ("pinning.seal present (could not unlock).".into(), "Locked")
            }
            Some(x) => {
                let ep = x
                    .endpoint_display
                    .as_ref()
                    .map(|ep| format!(" · {ep}"))
                    .unwrap_or_default();
                match x.provider {
                    Some(PoidhPinningProvider::PinataJwt) if eg.allowed => {
                        (format!("Pinata (JWT){ep}"), "Configured")
                    }
                    Some(PoidhPinningProvider::PinataJwt) => {
                        (format!("Pinata (JWT){ep} · paused: {why}"), "Paused")
                    }
                    Some(PoidhPinningProvider::LocalKubo) if self.is_network_allowed(s) => {
                        (format!("Local Kubo{ep}"), "Configured (Local)")
                    }
                    Some(PoidhPinningProvider::LocalKubo) => (
                        format!(
                            "Local Kubo{ep} · paused: requires Cloud allowed with Offline Session off."
                        ),
                        "Paused",
                    ),
                    None => (format!("Unknown provider{ep}"), "Configured"),
                }
            }
        };
        let s1_s = s1.reason.clone().unwrap_or_else(|| {
            "Routing strictly through Tor SOCKS5 (zero clearnet fallback).".into()
        });
        let ops_v = format!("{} / {}", ro.ops.len(), ro.drafts.len());
        let m = [
            MetricItem::new("Pinned v3 Chains", ro.registry.len().to_string())
                .subtitle(chains)
                .primary(),
            MetricItem::new("Local Ops & Drafts", ops_v).subtitle("ops.json · drafts.json"),
            MetricItem::new("Dedicated Wallet", wallet_badge).subtitle(wallet_detail),
        ];
        let kvs = [
            ("Live Bounty Feed", feed_s, feed_badge),
            ("IPFS Proof Pinning", pin_s, pin_badge),
            (
                "Tor Step-1 Egress Policy",
                s1_s,
                Format::pick(s1.allowed && s1.use_tor, "Tor Ready", "Blocked"),
            ),
        ];
        note_banner(
            top.metrics(m, cx).standalone(bar, cx),
            self.local.poidh_note.as_ref(),
            cx,
        )
        .standalone(FormPageBuilder::kv_group("poidh-group", kvs, cx), cx)
        .finish(cx)
    }

    fn render_arkhai_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let pos = evaluate_arkhai_network_posture(
            s.security_profile,
            s.offline_session_enforced,
            s.tor_available,
        );
        let hs = format!(
            "{DEFAULT_ARKHAI_REGISTRY_URL} · Read-only snapshots separated from owner-gated lock/reclaim."
        );
        let top = panel_page(
            "arkhai-panel",
            "Arkhai SCM · Alkahest Escrow, Live Orderbook & Agent Proposals",
            hs,
            cx,
        );
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            let bn = PostureBanner::new(NoticeTone::Neutral, "Arkhai SCM snapshot not loaded yet")
                .body("Click Load Snapshot for zero-write local inspection.")
                .render(cx);
            let kv = Row::kv_sub(
                "Live Network Posture",
                pos.block_reason.unwrap_or(pos.summary),
                Format::pick(pos.allowed, "Allowed", "Paused"),
                cx,
            );
            let nl = format!(
                "{} pinned contracts compiled in cloak-core; journal not read yet.",
                compiled_arkhai_contracts().len()
            );
            return snapshot_prompt(
                top,
                &self.arkhai.snapshot,
                ("arkhai", "Arkhai SCM snapshot could not be loaded"),
                ("Load Live ArkhaiSnapshot", nl),
                (Some(bn), Some(kv)),
                Self::load_arkhai_snapshot,
                cx,
            );
        };
        let rw = snap.contracts.iter().filter(|c| c.write_supported).count();
        let body = match self.arkhai.sub_tab {
            ArkhaiSubTab::Market => self.render_arkhai_market_tab(snap, s, cx),
            ArkhaiSubTab::Deals => self.render_arkhai_deals_tab(snap, s, cx),
            ArkhaiSubTab::Sell => self.render_arkhai_sell_tab(s, cx),
            ArkhaiSubTab::Agents => self.render_arkhai_agents_tab(snap, s, cx),
        };
        let set_lm = |t: &mut Self, lm, cx: &mut Cx| t.update_arkhai_config(None, Some(lm), cx);
        let set_net = |t: &mut Self, n, cx: &mut Cx| t.update_arkhai_config(Some(n), None, cx);
        let modes = &[(false, "Sim"), (true, "Live")];
        let tabs = SectionTabs::view_choices(
            "arkhai-subtab",
            ArkhaiSubTab::ITEMS,
            self.arkhai.sub_tab,
            Self::set_arkhai_sub_tab,
            cx,
        );
        let mode =
            SectionTabs::view_choices("arkhai-mode", modes, snap.config.live_mode, set_lm, cx);
        let bar = UiSurface::bar()
            .gap_1p5()
            .child(tabs)
            .child(mode)
            .child(Btn::v_ghost(
                "arkhai-load-snapshot",
                "Refresh",
                Self::load_arkhai_snapshot,
                cx,
            ))
            .child(Btn::view(
                "arkhai-batch-reconcile",
                "Reconcile",
                Btn::Ghost,
                s.locked,
                Self::batch_reconcile_active_tab,
                cx,
            ));
        let nets = [
            (ArkhaiNetwork::EthereumMainnet, "Ethereum (1)"),
            (ArkhaiNetwork::BaseSepolia, "Base Sepolia"),
            (ArkhaiNetwork::BaseMainnet, "Base RO"),
        ];
        let tot = format!("{} total tracked", snap.deals.len());
        let inf = format!("{} in-flight tx", snap.action_graph.in_flight_tx_count);
        let m = [
            MetricItem::new("Active Escrows", snap.active_deal_count.to_string())
                .subtitle(tot)
                .primary(),
            MetricItem::new("Reclaimable", snap.reclaimable_deal_count.to_string()).subtitle(inf),
            MetricItem::new("Agent Proposals", snap.pending_proposal_count.to_string())
                .subtitle("PendingOwnerApproval"),
            MetricItem::new("Pinned Contracts", snap.contracts.len().to_string())
                .subtitle(format!("{rw} write-capable")),
        ];
        let tone = pick(
            snap.config.live_mode,
            NoticeTone::SecurityOrange,
            NoticeTone::InfoBlue,
        );
        let hb = format!(
            "{} · Next: {}",
            snap.action_graph.headline, snap.action_graph.next_step
        );
        let n_strip =
            SectionTabs::view_choices("arkhai-net", &nets, snap.config.network, set_net, cx);
        top.standalone(bar, cx)
            .standalone(body, cx)
            .metrics(m, cx)
            .standalone(n_strip, cx)
            .banner(tone, snap.honesty_notice.clone(), Some(hb.into()), cx)
            .when_some(snap.action_graph.blockers.first(), |p, blk| {
                let t = format!("Action Graph · {}", blk.summary);
                p.banner(
                    NoticeTone::SecurityOrange,
                    t,
                    Some(blk.human_action.clone().into()),
                    cx,
                )
            })
            .finish(cx)
    }

    fn render_arkhai_market_tab(
        &self,
        snap: &ArkhaiSnapshot,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let (sub, bid, blbl, rotate) = if let Some(id) = &snap.buyer_identity {
            let principal = Format::end_truncate(&id.principal, 34);
            let sub = format!("{principal} · No chain wallet needed for SCM v0.5.0");
            (sub, "arkhai-rotate-id", "Rotate ID", true)
        } else {
            let login = DEFAULT_ARKHAI_WEBAPP_LOGIN_URL;
            let sub = format!("Not created · No chain wallet needed · Hosted: {login}");
            (sub, "arkhai-create-id", "Create Ed25519 ID", false)
        };
        let cb = cx.listener(move |t, _, _, cx| t.ensure_or_rotate_arkhai_identity(rotate, cx));
        let act = (bid, blbl, Btn::Ghost, s.locked);
        let mut rows = vec![Row::action("Marketplace Identity", sub, act, cb, cx)];
        let regs = snap.config.effective_registries();
        let book_s = match &self.arkhai.orderbook {
            LiveLoadState::NotLoaded if regs.is_empty() => DEFAULT_ARKHAI_REGISTRY_URL.into(),
            LiveLoadState::NotLoaded => Format::plural(regs.len(), "registry", "registries"),
            LiveLoadState::Error { reason } => format!("Orderbook error: {reason}"),
            LiveLoadState::Loaded(b) => {
                let n = b.catalog_entries.len().max(b.listings.len());
                let listings = Format::plural(n, "listing", "listings");
                let sources = Format::plural(b.descriptors.len().max(1), "registry", "registries");
                let version = Format::pick(b.protocol_version == 3, " · v3", "");
                let di = Format::plural(b.dropped_injection_count, "injection", "injections");
                let sc = Format::plural(b.scrubbed_secret_count, "secret", "secrets");
                format!("{listings} from {sources}{version} (dropped {di}, scrubbed {sc}).")
            }
        };
        let fl = Format::pick(self.refresh_busy, "Loading…", "Fetch Live Listings");
        let f_dis = self.refresh_busy || s.locked || !snap.posture.allowed;
        let domains = [
            (None, "All"),
            (Some(ScmDomainKind::Compute), "Compute"),
            (Some(ScmDomainKind::ApiCredits), "API Credits"),
        ];
        let strip = SectionTabs::view_choices(
            "arkhai-domain",
            &domains,
            self.arkhai.domain_filter,
            Self::set_arkhai_domain_filter,
            cx,
        );
        let cb = cx.listener(|t, _, _, cx| {
            let raw = t.filter_query.trim();
            let https = raw.starts_with("https://");
            let url = Format::pick(https, raw, DEFAULT_ARKHAI_REGISTRY_URL);
            t.add_arkhai_registry(url.to_owned(), cx);
        });
        let add_id = "arkhai-save-default-registry";
        let add = Btn::of(add_id, "Add Registry", Btn::Ghost, s.locked, cb);
        let fetch = Self::fetch_arkhai_live_listings;
        let live = Btn::v_primary("arkhai-fetch-listings", fl, f_dis, fetch, cx);
        let book_acts = UiSurface::row_wrap().child(strip).child(add).child(live);
        rows.push(Row::sub("Live SCM Orderbook", book_s, book_acts, cx));
        for (rx, reg) in regs.iter().enumerate() {
            let title = reg.label.as_ref().unwrap_or(&reg.url).clone();
            let schema = reg.schema_id.as_deref().unwrap_or("any domain");
            let pin = Format::pick(reg.pinned_principals.is_empty(), "unpinned", "v3 pinned");
            let url = reg.url.clone();
            let cb = cx.listener(move |t, _, _, cx| t.remove_arkhai_registry(&url, cx));
            let id = format!("arkhai-remove-reg-{rx}");
            let action = (id, "Remove", Btn::Ghost, s.locked);
            let detail = format!("{schema} · {pin}");
            rows.push(Row::action(title, detail, action, cb, cx));
        }
        let stage = |id: String, detail: String, params: ArkhaiDealStageParams, cx: &mut Cx| {
            let title = gpu_title(&params.reference, params.gpu_count, params.gpu);
            let action = (id, "Stage Deal", Btn::Ghost, s.locked);
            let cb = cx.listener(move |view, _, _, cx| view.stage_arkhai_deal(params.clone(), cx));
            Row::action(title, detail, action, cb, cx)
        };
        if let LiveLoadState::Loaded(book) = &self.arkhai.orderbook {
            for (ix, e) in book.catalog_entries.iter().take(8).enumerate() {
                let price = match (&e.asking_rate_display, e.hourly_vm_cents) {
                    (Some(display), _) => display.clone(),
                    (None, Some(c)) => format!("{}/h", format_usd_cents(c)),
                    _ => "Unpriced".into(),
                };
                let mechs = e.settlement_mechanisms.join(", ");
                let mechs = Format::pick(e.settlement_mechanisms.is_empty(), "unspecified", &mechs);
                if e.domain_kind == ScmDomainKind::ApiCredits {
                    let title = e.api_service_name.as_ref().unwrap_or(&e.reference).clone();
                    let detail = format!("{price} · {mechs}");
                    rows.push(Row::kv_sub(title, detail, "API Credits", cx));
                    continue;
                }
                let mode = match e.offering_mode {
                    ScmOfferingMode::Vm => "VM",
                    ScmOfferingMode::BareMetal => "Bare Metal",
                    ScmOfferingMode::Container => "Container",
                    ScmOfferingMode::ApiCredits => "API",
                };
                let region = e.region.as_deref().unwrap_or("global");
                let detail = format!("{mode} · {region} · {price} · {mechs}");
                if let (Some(gpu), Some(rate)) = (e.gpu_tier, e.hourly_vm_cents)
                    && e.gpu_count >= 1
                {
                    let p = ArkhaiDealStageParams {
                        reference: e.reference.clone(),
                        gpu,
                        gpu_count: e.gpu_count,
                        hours: self.arkhai.router_hours.max(1).min(e.max_hours.max(1)),
                        hourly_vm_cents: rate,
                        fees_cents: e.fees_cents,
                    };
                    rows.push(stage(format!("arkhai-stage-listing-{ix}"), detail, p, cx));
                } else {
                    let title = match &e.gpu_model {
                        Some(m) => format!("{} · {} × {m}", e.reference, e.gpu_count),
                        None => format!("{} · CPU-only", e.reference),
                    };
                    rows.push(Row::kv_sub(title, detail, "Browse only", cx));
                }
            }
            if book.catalog_entries.is_empty() {
                for (ix, it) in book.listings.iter().take(6).enumerate() {
                    let hv = format_usd_cents(it.hourly_vm_cents);
                    let fv = format_usd_cents(it.fees_cents);
                    let alk = Format::pick(it.alkahest_supported, "Supported", "Unverified");
                    let sub = format!("{hv}/h + {fv} fees · Alkahest: {alk}");
                    let p = ArkhaiDealStageParams {
                        reference: it.reference.clone(),
                        gpu: it.gpu,
                        gpu_count: it.gpu_count,
                        hours: self.arkhai.router_hours.max(1).min(it.max_hours.max(1)),
                        hourly_vm_cents: it.hourly_vm_cents,
                        fees_cents: it.fees_cents,
                    };
                    rows.push(stage(format!("arkhai-stage-listing-{ix}"), sub, p, cx));
                }
            }
            for err in book.registry_errors.iter().take(3) {
                rows.push(Row::kv_sub("Registry Warning", err.clone(), "Error", cx));
            }
        }
        let vrams = &[(24u32, "24 GB"), (80, "80 GB"), (141, "141 GB")];
        let (private, dedicated) = (
            self.arkhai.router_private_weights,
            self.arkhai.router_dedicated_vm,
        );
        let (vr, hr) = (self.arkhai.router_vram_gb, self.arkhai.router_hours);
        let tgl_pw: PanelAction = |t, cx| {
            t.arkhai.router_private_weights = !t.arkhai.router_private_weights;
            t.run_arkhai_route_intent(cx);
        };
        let tgl_vm: PanelAction = |t, cx| {
            t.arkhai.router_dedicated_vm = !t.arkhai.router_dedicated_vm;
            t.run_arkhai_route_intent(cx);
        };
        let options = [
            ("arkhai-router-private", "Private Weights", private, tgl_pw),
            ("arkhai-router-dedicated", "Dedicated VM", dedicated, tgl_vm),
        ];
        let set_v = |t: &mut Self, v, cx: &mut Cx| {
            t.arkhai.router_vram_gb = v;
            t.run_arkhai_route_intent(cx);
        };
        let vram_strip = SectionTabs::view_choices("arkhai-vram", vrams, vr, set_v, cx);
        let run_r = Btn::v_primary(
            "arkhai-run-router",
            "Route Intent",
            false,
            Self::run_arkhai_route_intent,
            cx,
        );
        let r_acts =
            UiSurface::row_wrap()
                .child(vram_strip)
                .children(options.map(|(id, label, active, change)| {
                    Btn::v_toggle(id, label, active, change, cx)
                }))
                .child(run_r);
        let q_sub = self.arkhai.extraction.as_ref().map_or_else(
            || "Paste raw quotes in the search bar or run a local $0 sample scrub.".into(),
            |ex| {
                let n = Format::plural(ex.rows.len(), "quote", "quotes");
                let inj = Format::pick(ex.injection_flagged, "Flagged", "Clean");
                format!(
                    "{n} extracted · {} scrubbed · injection: {inj}",
                    Format::plural(ex.scrubbed_count, "secret", "secrets")
                )
            },
        );
        let pw = Format::pick(private, "On", "Off");
        let vm = Format::pick(dedicated, "On", "Off");
        let r_sub = format!("{vr} GB VRAM · {hr} h · Private weights: {pw} · Dedicated VM: {vm}");
        rows.push(Row::sub(
            "Compute Intent Router (route_compute_intent)",
            r_sub,
            r_acts,
            cx,
        ));
        let ex_act = (
            "arkhai-extract-quotes",
            "Scrub & Extract",
            Btn::Ghost,
            false,
        );
        rows.push(Row::view_action(
            "Local Quote Scrub & Compare (extract_and_scrub_quotes)",
            q_sub,
            ex_act,
            |t, cx| t.run_arkhai_extract_quotes(true, cx),
            cx,
        ));
        if let Some(rec) = &self.arkhai.route {
            let t = format!("Recommended: {}", rec.headline);
            rows.push(Row::kv_sub(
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
                let t = format!("{}{}", c.title, Format::pick(c.recommended, " ★", ""));
                rows.push(Row::kv_sub(
                    t,
                    d,
                    Format::pick(c.eligible, "Eligible", "Blocked"),
                    cx,
                ));
            }
        }
        if let Some(ex) = &self.arkhai.extraction {
            let fb = self.arkhai.router_hours.max(1);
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
                let sub = Format::end_truncate(&q.canonical_line, 72);
                rows.push(stage(format!("arkhai-stage-quote-{ix}"), sub, p, cx));
            }
        }
        for pin in &snap.contracts {
            let ro = verify_arkhai_contract(pin.chain_id, &pin.address, false).is_ok();
            let rw = verify_arkhai_contract(pin.chain_id, &pin.address, true).is_ok();
            let b = if ro && rw {
                "Verified R/W"
            } else {
                Format::pick(ro, "Verified RO", "Unpinned")
            };
            let t = format!("{} (chain {})", pin.name, pin.chain_id);
            let d = format!(
                "{} · {}",
                Format::end_truncate(&pin.address, 44),
                arkhai_evidence_label(pin.evidence_state)
            );
            rows.push(Row::kv_sub(t, d, b, cx));
        }
        UiSurface::group_rows("arkhai-market-group", rows, cx).into_any_element()
    }

    fn render_arkhai_deals_tab(
        &self,
        snap: &ArkhaiSnapshot,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let mut rows = Vec::new();
        if snap.deals.is_empty() {
            let d = "Stage a deal from Market, Sell, or an Agent proposal to inspect ERC-7730 lock/reclaim.";
            rows.push(Row::kv_sub("No Arkhai Escrows Tracked", d, "0 deals", cx));
        }
        let now = chrono::Utc::now();
        for (ix, deal) in snap.deals.iter().enumerate() {
            let busy = s.locked || is_arkhai_deal_in_flight(deal);
            let unconf = deal.live_broadcast
                && deal.broadcast_status.as_deref() != Some("confirmed")
                && deal.escrow_uid.is_none();
            let has_tx = deal.approve_tx_hash.is_some()
                || deal.escrow_tx_hash.is_some()
                || deal.reclaim_tx_hash.is_some()
                || deal.escrow_uid.is_some();
            let past = chrono::DateTime::parse_from_rfc3339(&deal.terms.reclaim_deadline_utc)
                .ok()
                .is_some_and(|dl| now >= dl.with_timezone(&chrono::Utc));
            let no_uid = deal
                .escrow_uid
                .as_deref()
                .is_none_or(|u| u.trim().is_empty());
            let rec_blk = deal.live_broadcast && (!past || no_uid);
            let mut btns: Vec<AnyElement> = Vec::new();
            let mut push_b = |sfx: &str, l: &str, st: Btn, dis: bool, op: u8| {
                let d = deal.clone();
                let cb = cx.listener(move |t, _, _, cx| match op {
                    0 => t.open_arkhai_deal_drawer(&d, "arkhai.erc7730_lock.v3", cx),
                    1 => t.dismiss_arkhai_deal(&d.deal_id, cx),
                    2 => t.verify_arkhai_deal_hardware(&d.deal_id, cx),
                    3 => t.settle_arkhai_simulation_deal(&d.deal_id, cx),
                    4 => t.open_arkhai_deal_drawer(&d, "arkhai.erc7730_reclaim.v3", cx),
                    _ => t.inspect_arkhai_deal_plan(&d, cx),
                });
                btns.push(
                    Btn::of(format!("arkhai-deal-{sfx}-{ix}"), l, st, dis, cb).into_any_element(),
                );
            };
            if deal.stage == AlkahestStage::Demand {
                push_b("lock", "Review & Lock", Btn::Primary, busy, 0);
                push_b("dismiss", "Dismiss", Btn::Ghost, busy || has_tx, 1);
            }
            if matches!(
                deal.stage,
                AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck | AlkahestStage::Disputed
            ) {
                push_b("hw", "Verify Hardware", Btn::Primary, busy || unconf, 2);
            }
            if deal.stage == AlkahestStage::Fulfilled && !deal.live_broadcast {
                push_b("settle", "Settle Sim", Btn::Primary, s.locked, 3);
            }
            if matches!(
                deal.stage,
                AlkahestStage::Reclaimable | AlkahestStage::Disputed
            ) {
                push_b(
                    "reclaim",
                    "Review & Reclaim",
                    Btn::Primary,
                    busy || rec_blk,
                    4,
                );
            }
            push_b("plan", "Node / Funding Plan", Btn::Ghost, false, 5);
            let st = arkhai_stage_label(deal.stage);
            let amt = format_usd_cents(deal.terms.total_cents);
            let md = Format::pick(deal.live_broadcast, "Live", "Sim");
            let dl = Format::end_truncate(&deal.terms.reclaim_deadline_utc, 20);
            let outcome = match deal.settlement_outcome {
                Some(AlkahestSettlementOutcome::ManualRequired) => " · Manual review (open)",
                Some(AlkahestSettlementOutcome::Collected) => " · Collected (open)",
                Some(AlkahestSettlementOutcome::Expired) => " · Ended: expired",
                Some(AlkahestSettlementOutcome::Reclaimed) => " · Ended: reclaimed",
                Some(AlkahestSettlementOutcome::Failed) => " · Ended: failed",
                None => "",
            };
            let net = deal.network.label();
            let sub = format!("{st} · {amt} ({md}) · {net} · deadline {dl}{outcome}");
            rows.push(Row::sub(
                deal_title(&deal.terms),
                sub,
                UiSurface::row_wrap().children(btns),
                cx,
            ));
        }
        let c_dis = s.locked
            || snap.action_graph.in_flight_tx_count > 0
            || (snap.deals.is_empty() && snap.proposals.is_empty());
        if self.arkhai.confirming_clear_deals {
            let on_c = cx.listener(|t, _, _, cx| t.arm_clear_arkhai_deals(false, cx));
            let can = Btn::act("arkhai-clear-deals-cancel", "Cancel", Btn::Ghost, on_c);
            let ok = Btn::v_primary(
                "arkhai-clear-deals-confirm",
                "Confirm Clear",
                c_dis,
                Self::confirm_clear_arkhai_deals,
                cx,
            );
            let sub =
                "Removes local simulation deals/proposals. Blocked if any live tx is in flight.";
            rows.push(Row::sub(
                "Confirm Clear Local Arkhai Journal",
                sub,
                Btn::pair(can, ok),
                cx,
            ));
        } else {
            let act = (
                "arkhai-clear-deals-arm",
                "Clear Local Deals",
                Btn::Ghost,
                c_dis,
            );
            rows.push(Row::view_action(
                "Clear Local Arkhai Journal",
                "Two-step confirmation required; never clears with in-flight txs.",
                act,
                |t, cx| t.arm_clear_arkhai_deals(true, cx),
                cx,
            ));
        }
        UiSurface::group_rows("arkhai-deals-group", rows, cx).into_any_element()
    }

    fn render_arkhai_sell_tab(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let (gpu, hrs) = (self.arkhai.sell_gpu, self.arkhai.sell_hours.max(1));
        let rate = gpu.reference_hourly_cents_per_gpu();
        let (tot, cap_hex) = checked_escrow_total_cents(rate, u64::from(hrs), 0)
            .map(|(t, b)| (t, cloak_core::arkhai::be32_to_hex(&b)))
            .unwrap_or((0, "0x0".into()));
        let margin =
            check_bounty_compute_margin("task-margin", self.arkhai.sell_bounty_cents.max(100), tot);
        let (m_sub, m_val) = match margin {
            Ok(m) => {
                let label = Format::pick(m.within_safe_margin, "OK", "Over 60%");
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
        let hours = &[(2u32, "2 h"), (4, "4 h"), (8, "8 h")];
        let bounties = &[(2_500u64, "$25"), (4_000, "$40"), (10_000, "$100")];
        let set_g = |t: &mut Self, v, cx: &mut Cx| {
            t.arkhai.sell_gpu = v;
            cx.notify();
        };
        let set_h = |t: &mut Self, v, cx: &mut Cx| {
            t.arkhai.sell_hours = v;
            cx.notify();
        };
        let set_b = |t: &mut Self, v, cx: &mut Cx| {
            t.arkhai.sell_bounty_cents = v;
            cx.notify();
        };
        let o_acts = Btn::pair(
            SectionTabs::view_choices("arkhai-sell-gpu", &gpus, gpu, set_g, cx),
            SectionTabs::view_choices("arkhai-sell-hrs", hours, hrs, set_h, cx),
        );
        let b_strip = SectionTabs::view_choices(
            "arkhai-bounty",
            bounties,
            self.arkhai.sell_bounty_cents,
            set_b,
            cx,
        );
        let m_acts = Btn::pair(b_strip, UiSurface::quiet(m_val, cx));
        let (rn, tn, ch) = (
            format_usd_cents(rate),
            format_usd_cents(tot),
            Format::end_truncate(&cap_hex, 22),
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
        let sd = "Stages a Demand record with RFC 8785 Step A & Step B digests (no funds locked).";
        let sb = ("arkhai-sell-stage", "Stage Deal", Btn::Primary, s.locked);
        let rows = [
            Row::sub("SCM Offer & Escrow Calculator", calc_s, o_acts, cx),
            Row::sub(
                "Bounty Compute Margin Guardrail (<= 60%)",
                m_sub,
                m_acts,
                cx,
            ),
            Row::action("Stage Deal From Offer Terms", sd, sb, st_cb, cx),
        ];
        UiSurface::group_rows("arkhai-sell-group", rows, cx).into_any_element()
    }

    fn render_arkhai_agents_tab(
        &self,
        snap: &ArkhaiSnapshot,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let tn = Format::plural(arkhai_mcp_tool_definitions().len(), "tool", "tools");
        let ts = format!(
            "{tn} defined · Callable: {}",
            snap.action_graph.available_agent_tools.join(", ")
        );
        let pend = format!("{} pending", snap.pending_proposal_count);
        let mut rows = vec![Row::kv_sub("Arkhai MCP Tools & Action Graph", ts, pend, cx)];
        for blk in &snap.action_graph.blocked_agent_tools {
            let t = format!("Blocked Tool · {}", blk.code);
            let d = format!("{} Next: {}", blk.summary, blk.human_action);
            rows.push(Row::kv_sub(t, d, "Gated", cx));
        }
        if snap.proposals.is_empty() {
            let d = "Agents can propose deals via cloak_arkhai_propose_deal; owner approval always required.";
            rows.push(Row::kv_sub("No Agent Deal Proposals", d, "0 proposals", cx));
        }
        for (ix, prop) in snap.proposals.iter().enumerate() {
            let mcp = Format::pick(prop.is_remote, "Remote MCP", "Local MCP");
            let amt = format_usd_cents(prop.terms.total_cents);
            let (rat, dl) = (
                Format::end_truncate(&prop.rationale, 48),
                Format::end_truncate(&prop.terms.reclaim_deadline_utc, 20),
            );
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
                    let (proposal, id) = (prop.clone(), prop.proposal_id.clone());
                    let review = cx
                        .listener(move |t, _, _, cx| t.open_arkhai_proposal_drawer(&proposal, cx));
                    let reject = cx.listener(move |t, _, _, cx| t.reject_arkhai_proposal(&id, cx));
                    let review_id = format!("arkhai-prop-review-{ix}");
                    let reject_id = format!("arkhai-prop-reject-{ix}");
                    Btn::pair(
                        Btn::of(
                            review_id,
                            "Review & Approve",
                            Btn::Primary,
                            s.locked,
                            review,
                        ),
                        Btn::of(reject_id, "Reject", Btn::Ghost, s.locked, reject),
                    )
                    .into_any_element()
                }
            };
            rows.push(Row::sub(deal_title(&prop.terms), sub, right, cx));
        }
        UiSurface::group_rows("arkhai-agents-group", rows, cx).into_any_element()
    }

    fn render_bio_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let preview = self.break_ui_mode(cx) != cloak_ui_kit::BreakUiMode::Normal;
        let busy = self.local.bio_slot.busy;
        let disabled = s.locked || preview || busy;
        let warn = format!(
            "{LEGAL_OWNERSHIP_WARNING} {MOLECULE_PRIVATE_ENCRYPTED_LABEL} (not zero-knowledge). \
             Unscanned files stay Local Confidential."
        );
        let viewer = self.render_bio_molecule_viewer(s, cx).into_any_element();
        let top = FormPageBuilder::new("bio-panel")
            .gap(10.)
            .banner(
                NoticeTone::SecurityOrange,
                RIGHTS_INTERPRETATION_NOT_COMPUTED,
                Some(warn.into()),
                cx,
            )
            .standalone(viewer, cx);
        if s.locked || preview || (busy && self.local.bio.loaded().is_none()) {
            let label = match (s.locked, preview) {
                (true, _) => "Unlock to load",
                (_, true) => "Load unavailable in preview",
                _ => "Loading workspace…",
            };
            let load = Btn::v_primary("bio-load-btn", label, true, Self::load_bio_state, cx);
            return top.standalone(load, cx).finish(cx);
        }
        let gate = self.evaluate_bio_gate(s);
        let sci_s = gate.reason.unwrap_or_else(|| {
            let n = COMPILED_SCIENCE_CONTRACTS.len();
            let live = COMPILED_SCIENCE_CONTRACTS.iter()
                .filter(|c| c.evidence_state == EvidenceState::LiveVerified)
                .count();
            format!("{live} of {n} compiled read-only contracts verified live. The rest are documented or observed in source.")
        });
        let Some(ro) = self.local.bio.loaded() else {
            let badge = if gate.allowed {
                Format::pick(gate.via_tor, "Allowed (Tor)", "Research Allowed")
            } else {
                "Local Only"
            };
            let pre_kv = Row::kv_sub("Science Network Gate", sci_s, badge, cx);
            let n = notebook_template_catalog().len();
            let nl = format!("Inspect local notebooks, identities, operations, and {n} templates.");
            return snapshot_prompt(
                top,
                &self.local.bio,
                ("bio", "Bio & Molecule local state error"),
                ("Bio & marimo Local Workspace Not Loaded", nl),
                (None, Some(pre_kv)),
                Self::load_bio_state,
                cx,
            );
        };
        let ids: Vec<&str> = ro
            .identities
            .iter()
            .filter(|i| i.configured)
            .map(|i| i.label.as_str())
            .collect();
        let labs = Format::plural(ro.local_labs_count, "local lab", "local labs");
        let drafts = Format::plural(ro.openlabs_drafts_count, "draft", "drafts");
        let cached = ro.cached_research_count;
        let ws_s = format!("{sci_s} · {labs}, {drafts}, {cached} cached research.");
        let hub = Format::pick(ro.hub_config.configured, "Yes", "No (offline local-first)");
        let nb_s =
            format!("marimo {PINNED_MARIMO_VERSION} (Python {PINNED_PYTHON_VERSION}) · Hub: {hub}");
        let r0 = Row::view_action(
            "Science Network Gate & Local Workspace",
            ws_s,
            ("bio-refresh-local", "Refresh Local", Btn::Ghost, disabled),
            Self::load_bio_state,
            cx,
        );
        let nb_n = Format::plural(ro.notebooks.len(), "notebook", "notebooks");
        let id_n = format!("{}/{} ready", ids.len(), ro.identities.len());
        let mut rows = vec![
            r0,
            Row::kv_sub("Local Notebooks & marimoHub", nb_s, nb_n, cx),
            Row::kv_sub("Isolated Science Identities", ids.join(", "), id_n, cx),
        ];
        if let Some(p) = &self.local.bio_preview {
            let ex = Format::end_truncate(&p.source_excerpt, 72);
            let ps = format!(
                "{} · {} · {} · {ex}",
                Format::plural(p.cell_count, "cell", "cells"),
                Format::plural(p.byte_len, "byte", "bytes"),
                p.wasm_note
            );
            let pt = format!("Template Preview (In-Memory) · {}", p.title);
            rows.push(Row::kv_sub(
                pt,
                ps,
                Format::pick(p.wasm_compatible, "WASM OK", "Native Py"),
                cx,
            ));
        }
        for tpl in notebook_template_catalog() {
            if let Some(kind) = NotebookTemplateKind::parse(&tpl.id) {
                let on_p = cx.listener(move |t, _, _, cx| t.preview_bio_template(kind, cx));
                let on_s = cx.listener(move |t, _, _, cx| t.stage_bio_template_notebook(kind, cx));
                let preview = format!("bio-preview-tpl-{}", tpl.id);
                let stage = format!("bio-stage-tpl-{}", tpl.id);
                let b1 = Btn::act(preview, "Preview", Btn::Ghost, on_p);
                let b2 = Btn::of(stage, "Stage Notebook", Btn::Primary, disabled, on_s);
                let sub = Format::end_truncate(&tpl.subtitle, 80);
                rows.push(Row::sub(tpl.title.clone(), sub, Btn::pair(b1, b2), cx));
            }
        }
        top.bare_section("bio-molecule-group", cx)
            .rows(rows)
            .finish(cx)
    }

    fn render_pearl_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let top = panel_page(
            "pearl-panel",
            "Pearl · Durable UTC Spend Ledger, Residency & Detected Coding Agents",
            "Persisted in pearl_state.json; clearing displayed receipts never resets today's durable UTC spend.",
            cx,
        );
        let Some(ro) = self.local.pearl.loaded() else {
            return snapshot_prompt(
                top,
                &self.local.pearl,
                ("pearl", "Pearl state could not be read"),
                (
                    "Pearl Local State Not Loaded",
                    "Read durable UTC spend, residency, cached catalog, and installed coding tools (zero writes).",
                ),
                (None, None),
                Self::load_pearl_state,
                cx,
            );
        };
        let prof = &ro.persisted.profile;
        let ep = match prof.residency {
            PearlResidency::Global => PEARL_GLOBAL_BASE_URL.into(),
            PearlResidency::EnterpriseEu => PEARL_EU_BASE_URL.into(),
            PearlResidency::EnterpriseCustom => prof
                .custom_base_url
                .clone()
                .unwrap_or_else(|| "Custom HTTPS not configured".into()),
        };
        let models = ro
            .persisted
            .cached_catalog
            .as_ref()
            .map_or(0, |c| c.models.len());
        let rcpts = ro.persisted.recent_receipts.len();
        let res_o = [
            PearlResidency::Global,
            PearlResidency::EnterpriseEu,
            PearlResidency::EnterpriseCustom,
        ]
        .map(|res| (res, res.label()));
        let tor_l = Format::pick(prof.via_tor, "Route: Tor", "Route: Direct HTTPS");
        let zp = "$0 Local Egress Preview";
        let res_s = SectionTabs::view_choices(
            "pearl-res",
            &res_o,
            prof.residency,
            Self::set_pearl_residency,
            cx,
        );
        let mut bar = UiSurface::bar()
            .gap_1p5()
            .child(Btn::v_ghost(
                "pearl-refresh-local",
                "Refresh Local",
                Self::load_pearl_state,
                cx,
            ))
            .child(res_s)
            .child(Btn::v_toggle(
                "pearl-tor-toggle",
                tor_l,
                prof.via_tor,
                Self::toggle_pearl_via_tor,
                cx,
            ))
            .child(Btn::v_primary(
                "pearl-zero-egress-preview",
                zp,
                false,
                Self::run_pearl_zero_dollar_egress_preview,
                cx,
            ));
        #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
        {
            let cb = cx.listener(|t, _, _, cx| t.record_pearl_preview_usage(250_000, cx));
            bar = bar.child(Btn::of(
                "pearl-add-preview-usage",
                "+$0.25 Durable Receipt",
                Btn::Ghost,
                s.locked,
                cb,
            ));
        }
        let r_dis = s.locked || ro.spend.session_settled_micro_usd == 0;
        bar = bar
            .child(Btn::view(
                "pearl-reset-session",
                "Reset Session",
                Btn::Ghost,
                r_dis,
                Self::reset_pearl_session_spend,
                cx,
            ))
            .child(Btn::view(
                "pearl-clear-ui-receipts",
                "Clear UI Receipts (Keeps Spend)",
                Btn::Ghost,
                s.locked || rcpts == 0,
                Self::clear_pearl_ui_receipts,
                cx,
            ));
        let agents = PEARL_CODING_AGENTS.iter().map(|&(id, label, detail)| {
            let Some(tool) = ro.detected_tools.iter().find(|t| t.id == id) else {
                return Row::kv_sub(label, detail, "Not detected", cx);
            };
            let status = Format::pick(tool.wired, "Wired", "Installed");
            Row::kv_sub(label, format!("{detail} · {}", tool.path), status, cx)
        });
        let tone = if ro.blocker_count == 0 {
            NoticeTone::InfoBlue
        } else {
            NoticeTone::Neutral
        };
        let rh = format!(
            "Readiness ({}): {}",
            ro.readiness_state, ro.readiness_summary
        );
        let rn =
            (!ro.readiness_next_step.is_empty()).then(|| ro.readiness_next_step.clone().into());
        let cap = Format::usd_micros(prof.daily_spend_cap_micro_usd);
        let sp_s = format!(
            "{} · Cap {cap} · {} settled turns",
            ro.spend.utc_day, ro.spend.daily_spend.settled_turns
        );
        let k_s = Format::pick(ro.has_api_key, "API key stored", "No API key");
        let f_s = Format::pick(ro.state_file_exists, "pearl_state.json", "Defaults only");
        let sp_v = Format::usd_micros(ro.spend.effective_today_micro_usd);
        let catalog = Format::plural(models, "model", "models");
        let details = format!("{k_s} · {f_s} · {catalog}");
        let session_cap = if prof.session_spend_cap_micro_usd > 0 {
            format!(
                "Cap {}",
                Format::usd_micros(prof.session_spend_cap_micro_usd)
            )
        } else {
            "No session cap".into()
        };
        let tel = summarize_pearl_telemetry(&ro.persisted);
        let verified = format!(
            "{}/{} verified",
            tel.verified_receipt_count, tel.total_receipt_count
        );
        let tel_sub = [
            tel.avg_latency_ms.map(|ms| format!("{ms} ms avg")),
            tel.cache_hit_pct.map(|p| format!("{p}% cache")),
            (tel.total_privacy_masked > 0).then(|| format!("{} masked", tel.total_privacy_masked)),
            Some("Local AI $0.00".into()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let sess_v = Format::usd_micros(ro.spend.session_effective_micro_usd);
        let m = [
            MetricItem::new("UTC Daily Spend", sp_v.clone())
                .subtitle(sp_s.clone())
                .primary(),
            MetricItem::new("Session Spend", sess_v).subtitle(session_cap),
            MetricItem::new("Displayed Receipts", rcpts.to_string()).subtitle(details),
            MetricItem::new("Residency", prof.residency.label()).subtitle(ep),
            MetricItem::new("Telemetry", verified).subtitle(tel_sub),
        ];
        let mut page = top.banner(tone, rh, rn, cx);
        if prof.via_tor && !s.tor_available {
            let b =
                Some("Start Tor before sending Pearl requests, or switch to Direct HTTPS.".into());
            page = page.banner(
                NoticeTone::SecurityOrange,
                "Pearl Tor routing is enabled while Tor is stopped.",
                b,
                cx,
            );
        }
        page = page.metrics(m, cx);
        if prof.daily_spend_cap_micro_usd > 0 {
            let pct = ((ro.spend.effective_today_micro_usd as u128 * 100)
                / prof.daily_spend_cap_micro_usd as u128)
                .min(100) as u64;
            let mtone = pick(pct >= 85, NoticeTone::SecurityOrange, NoticeTone::InfoBlue);
            let sum = (format!("{sp_v} / {cap}"), Some(sp_s.into()));
            page = page.meter_linear(
                "pearl-daily-cap-meter",
                "UTC Daily Spend Cap",
                pct,
                sum,
                mtone,
                cx,
            );
        }
        page.standalone(bar, cx)
            .bare_section("pearl-agents-group", cx)
            .rows(agents)
            .finish(cx)
    }

    fn render_imd_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let top = panel_page(
            "imd-panel",
            "IMD Phase 2C+2D · Offline Cache, Quarantine & Permit2 Checkout",
            "Zero disk writes on read; offline snapshots stay inspectable in Local only and Offline Session.",
            cx,
        );
        let Some(ro) = self.local.imd.loaded() else {
            return snapshot_prompt(
                top,
                &self.local.imd,
                ("imd", "IMD local state error"),
                (
                    "IMD Local Cache Not Loaded",
                    "Inspect watchlist, offline cached pages, quarantine folder, proposals, and Permit2 journal.",
                ),
                (None, None),
                Self::load_imd_state,
                cx,
            );
        };
        let pend = ro
            .proposals
            .iter()
            .filter(|p| !p.state.is_terminal())
            .count();
        let live_s = match &self.local.imd_live {
            LiveLoadState::NotLoaded => {
                "Not fetched this session — click Fetch Workers when network is allowed.".into()
            }
            LiveLoadState::Error { reason } => format!("Fetch error: {reason}"),
            LiveLoadState::Loaded(r) => {
                let c = Format::pick(r.from_cache, "Yes", "Live");
                format!("{} (as of {} · cache: {c})", r.summary, r.as_of)
            }
        };
        let f_dis = self.refresh_busy || s.locked || ro.capabilities.blocked_reason.is_some();
        let fl = Format::pick(self.refresh_busy, "Loading…", "Fetch Workers");
        let tor_l = Format::pick(self.local.imd_via_tor, "IMD: Tor", "IMD: Direct HTTPS");
        let on_tor = |t: &mut Self, cx: &mut Cx| {
            t.local.imd_via_tor = !t.local.imd_via_tor;
            t.invalidate_in_flight();
            t.load_imd_state(cx);
        };
        let on_f = |t: &mut Self, cx: &mut Cx| t.fetch_imd_public_route(ImdRoute::Workers, cx);
        let bar = feed_bar(
            ("imd-refresh-local", Self::load_imd_state),
            ("imd-tor-toggle", tor_l, self.local.imd_via_tor, on_tor),
            ("imd-fetch-workers", fl, f_dis, on_f),
            (
                "imd-check-disclosure",
                "Check Draft Disclosure",
                Self::check_imd_draft_disclosure,
            ),
            cx,
        );
        let cap_s = ro
            .capabilities
            .blocked_reason
            .clone()
            .unwrap_or_else(|| ro.capabilities.summary.clone());
        let (rl, al) = (
            ro.journal.policy.rules.len(),
            ro.journal.policy.allowed_recipients.len(),
        );
        let pol_s = format!("{rl} token cap rule(s) · {al} allowed recipient(s)");
        let w_sub = Format::pick(
            ro.wallet_seal_present,
            "Wallet seal present",
            "No local wallet",
        );
        let op_v = format!("{} / {}", ro.journal.entries.len(), pend);
        let watched = format!("{} watched targets", ro.watchlist.len());
        let m = [
            MetricItem::new("Offline Cache", ro.cached_pages.len().to_string())
                .subtitle(watched)
                .primary(),
            MetricItem::new("Quarantine", ro.quarantined_items.len().to_string())
                .subtitle("imd/quarantine/"),
            MetricItem::new("Orders & Proposals", op_v).subtitle(w_sub),
        ];
        let kvs = [
            (
                "Network & Capability Gate",
                cap_s,
                Format::pick(ro.capabilities.public_reads_allowed, "Ready", "Paused"),
            ),
            (
                "Live Swarm Readout",
                live_s,
                load_badge(&self.local.imd_live, |_| false),
            ),
            (
                "Dedicated IMD Wallet & Permit2 Policy",
                pol_s,
                Format::pick(ro.wallet_seal_present, "Wallet Sealed", "Read-Only"),
            ),
        ];
        note_banner(
            top.metrics(m, cx).standalone(bar, cx),
            self.local.imd_note.as_ref(),
            cx,
        )
        .standalone(FormPageBuilder::kv_group("imd-group", kvs, cx), cx)
        .finish(cx)
    }
}
