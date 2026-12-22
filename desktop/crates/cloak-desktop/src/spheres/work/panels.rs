//! Domain-specific detail panels plugged into `WorkWorkbenchShell` for all 12 Local Work tabs,
//! wired directly to `cloak_core` registries, posture checks, and side-effect-free disk reads.

use super::darkbloom::is_apple_silicon_host;
use super::schema::{LiveLoadState, PlatformSupportKind, WORK_TAB_SPECS, WorkTabId};
use super::shell::app_shell::choice_set;
use super::state::{AntseedOfferSort, AntseedProjectNav, Cx, WorkWorkbenchView};
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, gallery};
use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::{
    Btn, Format, GalleryGrid, MetricStrip, NoticeTone, PostureBanner, Row, UiSurface,
};
use gpui_kit::component::{Disableable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

type PanelAction = fn(&mut WorkWorkbenchView, &mut Cx);

pub(super) fn count_metric(
    label: &'static str,
    value: usize,
    detail: impl Into<String>,
) -> (&'static str, String, String) {
    (label, value.to_string(), detail.into())
}

pub(super) fn ghost_row_action(
    id: &'static str,
    label: &'static str,
    disabled: bool,
) -> (&'static str, &'static str, Btn, bool) {
    (id, label, Btn::Ghost, disabled)
}

pub(super) fn panel_header(title: &'static str, detail: impl Into<SharedString>, cx: &App) -> Div {
    UiSurface::col().child(UiSurface::section_header(title, Some(detail.into()), cx))
}

pub(super) fn snapshot_prompt<T>(
    top: Div,
    state: &LiveLoadState<T>,
    (slug, error_title): (&str, &'static str),
    (title, detail): (&'static str, impl Into<SharedString>),
    (notice, first): (Option<Div>, Option<AnyElement>),
    load: PanelAction,
    cx: &mut Cx,
) -> Div {
    if let LiveLoadState::Error { reason } = state {
        let error = PostureBanner::new(NoticeTone::ErrorRed, error_title)
            .body(reason.clone())
            .render(cx);
        return top.child(error).child(Btn::v_ghost(
            format!("{slug}-retry-btn"),
            "Retry Load",
            load,
            cx,
        ));
    }
    let action = (
        format!("{slug}-load-btn"),
        "Load Snapshot",
        Btn::Primary,
        false,
    );
    let row = Row::view_action(title, detail, action, load, cx);
    top.children(notice).child(UiSurface::group_rows(
        format!("{slug}-not-loaded"),
        first.into_iter().chain([row]),
        cx,
    ))
}

fn preflight_banner(note: Option<&(bool, String)>, cx: &App) -> Option<Div> {
    let (ok, m) = note?;
    let t = super::pick(*ok, NoticeTone::InfoBlue, NoticeTone::ErrorRed);
    Some(PostureBanner::new(t, m.clone()).render(cx))
}

impl WorkWorkbenchView {
    pub(super) fn antseed_proposal_row(
        &self,
        (id, label, act, title): (&'static str, &str, &'static str, &str),
        step: Option<String>,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let detail = step.unwrap_or_else(|| "Requires owner approval.".into());
        let proposal = title.to_owned();
        Row::view_action(
            title.to_owned(),
            detail,
            (id, label.to_owned(), Btn::Primary, dis),
            move |this: &mut Self, cx: &mut Cx| {
                this.stage_antseed_owner_proposal(act, &proposal, cx)
            },
            cx,
        )
    }

    pub(crate) fn render_domain_panel(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        use WorkTabId as T;
        match self.active_tab {
            T::Overview => self.render_overview_panel(s, cx).into_any_element(),
            T::Darkbloom => self.render_darkbloom_panel(s, cx),
            T::Antseed => self.render_antseed_cockpit(s, cx).into_any_element(),
            T::Malibu => self.render_malibu_panel(s, cx).into_any_element(),
            T::Taskmarket => self.render_taskmarket_panel(s, cx).into_any_element(),
            T::Poidh => self.render_poidh_panel_view(s, cx).into_any_element(),
            T::Arkhai => self.render_arkhai_panel(s, cx).into_any_element(),
            T::Yukon => self.render_yukon_panel(cx).into_any_element(),
            T::Bio => self.render_bio_workbench(s, cx).into_any_element(),
            T::Pearl => self.render_pearl_workbench(s, cx).into_any_element(),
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
        let integrations = WORK_TAB_SPECS
            .iter()
            .filter(|x| x.id != WorkTabId::Overview);
        let total = integrations.clone().count();
        let shared = integrations
            .clone()
            .filter(|x| x.support == PlatformSupportKind::CrossPlatform)
            .count();
        let (pv, ps) = match self.read_only_pearl_spend() {
            Some((sp, cap)) => (
                Format::usd_micros(sp.effective_today_micro_usd),
                format!("of {} UTC cap", Format::usd_micros(cap)),
            ),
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
                let support = match sp.support {
                    PlatformSupportKind::CrossPlatform => "3-OS",
                    PlatformSupportKind::MacOsAppleSiliconHostOnly => "macOS Host",
                    PlatformSupportKind::ClientAllOsHostMacSilicon => "3-OS / MLX",
                };
                let hay = [
                    sp.label,
                    sp.slug,
                    sp.subtitle,
                    sp.category.label(),
                    sp.mcp_domain,
                    support,
                ];
                if !query.is_empty() && !hay.iter().any(|f| f.to_lowercase().contains(&query)) {
                    return None;
                }
                let key = if sp.id == WorkTabId::Arkhai && pins.contains("work.arkhai scm") {
                    "work.arkhai scm".to_owned()
                } else {
                    format!("work.{}", sp.slug)
                };
                Some((sp, key, support))
            })
            .collect();
        cards.sort_by_key(|(_, key, _)| !pins.contains(key));
        let shown = cards.len();
        let quick = GalleryGrid {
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
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(super::shell::work_tab_mark(tgt, 24., cx))
                            .child(
                                UiSurface::section_header(
                                    sp.label,
                                    Some(sp.category.label().into()),
                                    cx,
                                )
                                .flex_1(),
                            ),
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
            is_apple_silicon_host(&caps),
            "MLX & Darkbloom host capable",
            "Shared Work routes active",
        );
        let summary = MetricStrip::tuples(
            [
                count_metric(
                    "Work Integrations",
                    total,
                    format!("{shared} portable across 3 OSes"),
                ),
                count_metric("Pending Reconcile", pend, "Checked before new writes"),
                (
                    "Host Platform",
                    format!("{}/{}", caps.os, caps.arch),
                    plat_s.into(),
                ),
                ("Pearl Daily Spend", pv, ps),
            ],
            cx,
        );
        let title = if query.is_empty() {
            "Quick Launch".to_owned()
        } else {
            format!("Quick Launch · {shown} of {total}")
        };
        let hdr_s = format!(
            "Policy epoch {} · All tabs follow Settings posture.",
            s.policy_epoch
        );
        let heatmap = self.render_overview_heatmap(s, cx);
        let gallery = UiSurface::col()
            .child(UiSurface::section_header(title, Some(hdr_s.into()), cx))
            .when(shown == 0, |el| {
                el.child(UiSurface::quiet(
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

    pub(super) fn render_antseed_network_tab(
        &self,
        s: &AppSession,
        nav: &AntseedProjectNav,
        cx: &mut Cx,
    ) -> AnyElement {
        let mkt = self.read_only_antseed_offers(s, nav, cx);
        let via_tor = self.antseed_via_tor(s);
        let required = s.security_profile == SecurityProfile::AnonCloud;
        let feed = Btn::v_toggle(
            "antseed-feed-tor",
            Format::pick(via_tor, "Feed: Tor", "Feed: Direct HTTPS"),
            via_tor,
            |view: &mut Self, cx| {
                view.invalidate_in_flight();
                view.local.antseed_via_tor = !view.local.antseed_via_tor;
                view.local.antseed_market_note = None;
                cx.notify();
            },
            cx,
        )
        .disabled(required);
        let refresh = Btn::v_primary(
            "antseed-refresh",
            Format::pick(self.refresh_busy, "Loading…", "Refresh"),
            !self.antseed_market_allowed(s) || self.refresh_busy,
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
            let warning = PostureBanner::new(NoticeTone::SecurityOrange, "Tor is off")
                .body(text)
                .action(Btn::ghost("antseed-tor-settings", "Open Settings…", open))
                .render(cx);
            rows.push(warning.into_any_element());
        }
        if let Some(note) = preflight_banner(self.local.antseed_market_note.as_ref(), cx) {
            rows.push(note.into_any_element());
        }
        let qt = nav.network_query.trim();
        let q = Format::pick(qt.is_empty(), "(none)", qt);
        let flt = choice_set(
            "antseed-net-filter",
            &[(false, "All offers"), (true, "Browse free offers")],
            nav.free_only,
            |t: &mut Self, free, cx| {
                t.antseed_nav_mut().free_only = free;
                cx.notify();
            },
            cx,
        );
        let srt = choice_set(
            "antseed-net-sort",
            AntseedOfferSort::ITEMS,
            nav.sort,
            |t: &mut Self, sort, cx| {
                t.antseed_nav_mut().sort = sort;
                cx.notify();
            },
            cx,
        );
        let sub = format!(
            "Filter: {} · Query: {q} · Showing {}",
            Format::pick(nav.free_only, "Free offers only", "All offers"),
            Format::plural(mkt.offers.len(), "offer", "offers"),
        );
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
            let row = Row::custom(
                "Network Offers",
                Some(message.into()),
                UiSurface::quiet("0 offers", cx),
                cx,
            )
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
                let ttl = format!("{} · {}", o.label, o.model_id);
                let name = format!("{label} · {ttl} · {}", o.provider_id);
                let kind = super::pick(active, Btn::Primary, Btn::Ghost);
                let cb =
                    cx.listener(move |t, _, _, cx| t.select_antseed_offer_for_use(o.clone(), cx));
                let button = Btn::act(format!("antseed-offer-use-{ix}"), label, kind, cb)
                    .accessibility_label(name);
                rows.push(Row::sub(ttl, det, button, cx));
            }
        }
        UiSurface::group_rows("antseed-network-group", rows, cx).into_any_element()
    }

    fn render_malibu_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let port = self.host_readonly.read(cx).host.door_port;
        let caps = self.service.platform_capabilities();
        let top = panel_header(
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
        let (host_s, host_b) = if is_apple_silicon_host(&caps) {
            let summary = format!(
                "CLI: {} · LaunchAgent: {} · Config: {} · Manifest: {}",
                Format::pick(ro.cli_present, "Present", "Missing"),
                Format::pick(ro.launch_agent_present, "Installed", "Not installed"),
                Format::pick(ro.config_present, "Saved", "None"),
                Format::pick(ro.install_manifest_present, "Present", "None"),
            );
            (
                summary,
                Format::pick(ro.cli_present, "Host CLI found", "Capable (not installed)"),
            )
        } else {
            (
                format!(
                    "Client-only on {}/{}. Local MLX hosting requires macOS Apple Silicon.",
                    caps.os, caps.arch
                ),
                "Client only",
            )
        };
        let route_s = format!(
            "127.0.0.1:{port} -> Privacy Shield -> {} ({})",
            ro.api_base, ro.default_model
        );
        let eg_s = ro
            .egress_reason
            .clone()
            .unwrap_or_else(|| "Direct Private Cloud HTTPS allowed.".into());
        let eg_b = Format::pick(
            ro.egress_allowed && self.is_network_allowed(s),
            "Allowed",
            "Paused",
        );
        let mut rows = vec![
            Row::view_action(
                "Cloak Incognito Client Route (3-OS)",
                route_s,
                ghost_row_action("malibu-refresh-local", "Refresh Local", false),
                Self::load_malibu_state,
                cx,
            ),
            Row::kv_sub("Egress Posture", eg_s, eg_b, cx),
            Row::kv_sub("Local MLX Host Availability", host_s, host_b, cx),
            Row::kv_sub(
                "Plaintext & Verification Boundary",
                format!("{} {}", ro.plaintext_boundary, ro.verification_boundary),
                "Honest disclosure",
                cx,
            ),
            Row::kv_sub(
                "App Attest & Beta Credits",
                format!("{} {}", ro.app_attest_boundary, ro.credits_notice),
                Format::plural(ro.proposals.len(), "proposal", "proposals"),
                cx,
            ),
        ];
        if let Some(obs) = &ro.last_observed_at {
            let v = ro.last_cli_version.as_deref().unwrap_or("unknown");
            let pl = ro.last_pool_status.as_deref().unwrap_or("none");
            rows.push(Row::kv_sub(
                "Last Host Observation",
                format!("CLI {v} · Pool {pl}"),
                obs.clone(),
                cx,
            ));
        }
        top.child(UiSurface::group_rows("malibu-route-group", rows, cx))
    }

    fn render_taskmarket_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        panel_header(
            "Taskmarket 10x · Highlighted Listings & Isolated Local Chat",
            "Paste taskmarket.dev/tasks/<id> or search above; isolated drafts exclude personal context.",
            cx,
        )
        .child(self.render_taskmarket_panel_body(s, cx))
    }
}
