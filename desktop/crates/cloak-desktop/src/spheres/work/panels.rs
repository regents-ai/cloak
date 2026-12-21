//! Domain-specific detail panels plugged into `WorkWorkbenchShell` for all 12 Local Work tabs,
//! wired directly to `cloak_core` registries, posture checks, and side-effect-free disk reads.

use super::darkbloom::is_apple_silicon_host;
use super::schema::{LiveLoadState, PlatformSupportKind, WORK_TAB_SPECS, WorkTabId};
use super::shell::app_shell::choice_set;
use super::state::{AntseedOfferSort, AntseedProjectNav, Cx, WorkWorkbenchView};
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, gallery};
use cloak_core::imd::models::ImdRoute;
use cloak_core::notebooks::{
    NotebookTemplateKind, PINNED_MARIMO_VERSION, PINNED_PYTHON_VERSION, notebook_template_catalog,
};
use cloak_core::science::{
    COMPILED_SCIENCE_CONTRACTS, EvidenceState, LEGAL_OWNERSHIP_WARNING,
    MOLECULE_PRIVATE_ENCRYPTED_LABEL, RIGHTS_INTERPRETATION_NOT_COMPUTED,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::{
    Btn, NoticeTone, act_btn, banner, btn, btn_pair, card_box, col, end_truncate,
    format_usd_micros, grouped_rows, human_plural, kv_group, kv_sub, metrics_rows, notice_banner,
    pick, quiet_value, row_sub, section_sub, v_ghost, v_primary, v_row_btn, v_toggle, wrap_bar,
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

fn button_style(primary: bool) -> Btn {
    if primary { Btn::Primary } else { Btn::Ghost }
}

pub(super) fn ghost_row_action(
    id: &'static str,
    label: &'static str,
    disabled: bool,
) -> (&'static str, &'static str, Btn, bool) {
    (id, label, Btn::Ghost, disabled)
}

pub(super) fn panel_header(title: &'static str, detail: impl Into<SharedString>, cx: &App) -> Div {
    col().child(section_sub(title, detail, cx))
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
        let error = banner(NoticeTone::ErrorRed, error_title, reason.clone(), cx);
        return top.child(error).child(v_ghost(
            format!("{slug}-retry-btn"),
            "Retry Load",
            load,
            cx,
        ));
    }
    let id = format!("{slug}-load-btn");
    let action = (id, "Load Snapshot", Btn::Primary, false);
    let row = v_row_btn(title, detail, action, load, cx);
    top.children(notice).child(grouped_rows(
        format!("{slug}-not-loaded"),
        first.into_iter().chain([row]),
        cx,
    ))
}

fn refresh_bar(id: &'static str, load: PanelAction, cx: &mut Cx) -> Div {
    wrap_bar()
        .gap_1p5()
        .child(v_ghost(id, "Refresh Local", load, cx))
}

fn feed_bar(
    (id, load): (&'static str, PanelAction),
    (toggle_id, route_label, via_tor, toggle): (&'static str, &'static str, bool, PanelAction),
    (fetch_id, label, disabled, fetch): (&'static str, &'static str, bool, PanelAction),
    (check_id, check_label, check): (&'static str, &'static str, PanelAction),
    cx: &mut Cx,
) -> Div {
    let bar = refresh_bar(id, load, cx);
    bar.child(v_toggle(toggle_id, route_label, via_tor, toggle, cx))
        .child(v_primary(fetch_id, label, disabled, fetch, cx))
        .child(v_ghost(check_id, check_label, check, cx))
}

fn load_badge<T>(st: &LiveLoadState<T>, is_empty: fn(&T) -> bool) -> &'static str {
    match st {
        LiveLoadState::NotLoaded => "Not loaded",
        LiveLoadState::Error { .. } => "Error",
        LiveLoadState::Loaded(v) if is_empty(v) => "Empty",
        LiveLoadState::Loaded(_) => "Loaded",
    }
}

fn preflight_banner(note: Option<&(bool, String)>, cx: &App) -> Option<Div> {
    let (ok, m) = note?;
    let t = if *ok {
        NoticeTone::InfoBlue
    } else {
        NoticeTone::ErrorRed
    };
    Some(notice_banner(t, m.clone(), None, cx))
}

impl WorkWorkbenchView {
    fn panel_choices<V: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        items: &[(V, &'static str)],
        cur: V,
        f: fn(&mut Self, V, &mut Cx),
        cx: &mut Cx,
    ) -> Div {
        choice_set(id, items, cur, f, cx)
    }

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
        v_row_btn(title.to_owned(), detail, button, request, cx)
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
                let c = format_usd_micros(cap);
                (
                    format_usd_micros(sp.effective_today_micro_usd),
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
                        card_box(format!("work-card-{}", sp.slug), cx),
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
                            .child(section_sub(sp.label, sp.category.label(), cx).flex_1()),
                    )
                    .child(quiet_value(sp.subtitle, cx))
                    .child(
                        wrap_bar()
                            .mt_auto()
                            .justify_between()
                            .child(quiet_value(support, cx))
                            .child(actions),
                    )
                })
                .collect(),
        };
        let plat_s = pick(
            mac_si,
            "MLX & Darkbloom host capable",
            "Shared Work routes active",
        );
        let coverage = format!("{shared} portable across 3 OSes");
        let platform = format!("{}/{}", caps.os, caps.arch);
        let m = [
            count_metric("Work Integrations", total, coverage),
            count_metric("Pending Reconcile", pend, "Checked before new writes"),
            ("Host Platform", platform, plat_s.into()),
            ("Pearl Daily Spend", pv, ps),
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
        let summary = metrics_rows(m, cx);
        let heatmap = self.render_overview_heatmap(s, cx);
        let gallery = col()
            .child(section_sub(title, hdr_s, cx))
            .when(shown == 0, |el| {
                el.child(quiet_value(
                    "No matching integrations. Try a name or category.",
                    cx,
                ))
            })
            .when(shown > 0, |el| el.child(quick));
        if query.is_empty() {
            col().child(summary).child(heatmap).child(gallery)
        } else {
            col().child(gallery).child(heatmap).child(summary)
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
        let route = pick(via_tor, "Feed: Tor", "Feed: Direct HTTPS");
        let toggle = |view: &mut Self, cx: &mut Cx| {
            view.invalidate_in_flight();
            view.local.antseed_via_tor = !view.local.antseed_via_tor;
            view.local.antseed_market_note = None;
            cx.notify();
        };
        let feed = v_toggle("antseed-feed-tor", route, via_tor, toggle, cx).disabled(required);
        let dis = !self.antseed_market_allowed(s) || self.refresh_busy;
        let label = pick(self.refresh_busy, "Loading…", "Refresh");
        let refresh = v_primary(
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
        let mut rows = vec![row_sub("Antscan", updated, btn_pair(feed, refresh), cx)];
        let net_profile =
            !s.offline_session_enforced && s.security_profile != SecurityProfile::LocalOnly;
        if net_profile && via_tor && !s.tor_available {
            let text = pick(
                required,
                "Anonymous cloud requires Tor. Start Tor in Settings.",
                "Feed: Tor is on. Switch to Direct HTTPS or start Tor in Settings.",
            );
            let open =
                cx.listener(|t, _, w, cx| t.open_global_settings(SettingsAnchor::Tor, w, cx));
            let settings = act_btn("antseed-tor-settings", "Open Settings…", Btn::Ghost, open);
            let warning = banner(NoticeTone::SecurityOrange, "Tor is off", text, cx);
            rows.push(warning.child(settings).into_any_element());
        }
        if let Some(note) = preflight_banner(self.local.antseed_market_note.as_ref(), cx) {
            rows.push(note.into_any_element());
        }
        let qt = nav.network_query.trim();
        let q = pick(qt.is_empty(), "(none)", qt);
        let fo = &[(false, "All offers"), (true, "Browse free offers")];
        let set_filter = |t: &mut Self, free, cx: &mut Cx| {
            t.antseed_nav_mut().free_only = free;
            cx.notify();
        };
        let set_sort = |t: &mut Self, sort, cx: &mut Cx| {
            t.antseed_nav_mut().sort = sort;
            cx.notify();
        };
        let sorts = AntseedOfferSort::ITEMS;
        let flt = self.panel_choices("antseed-net-filter", fo, nav.free_only, set_filter, cx);
        let srt = self.panel_choices("antseed-net-sort", sorts, nav.sort, set_sort, cx);
        let fl = pick(nav.free_only, "Free offers only", "All offers");
        let n = human_plural(mkt.offers.len(), "offer", "offers");
        let sub = format!("Filter: {fl} · Query: {q} · Showing {n}");
        rows.push(row_sub("Offer Filter & Sort", sub, btn_pair(flt, srt), cx));
        if let Some(err) = mkt.error {
            rows.push(kv_sub("Market Search Status", err, "Blocked", cx));
        } else if mkt.offers.is_empty() {
            let message = if !mkt.has_cache {
                "Select Refresh to load offers from Antscan."
            } else if nav.free_only || !qt.is_empty() {
                "No offers match the current filters."
            } else {
                "Antscan returned no offers. Try refreshing later."
            };
            let count = quiet_value("0 offers", cx);
            let row = cloak_ui_kit::adaptive_row("Network Offers", Some(message.into()), count, cx)
                .id("antseed-market-empty")
                .role(Role::Status)
                .aria_label(message)
                .test_support();
            rows.push(row.into_any_element());
        } else {
            let selected = nav.selected_offer.as_ref().map(|o| &o.offer_id);
            for (ix, o) in mkt.offers.into_iter().enumerate() {
                let active = selected == Some(&o.offer_id);
                let label = pick(active, "Selected · Use", "Use offer");
                let det = format!("{} · {} · {}ms", o.provider_id, o.price_label, o.latency_ms);
                let id = format!("antseed-offer-use-{ix}");
                let ttl = format!("{} · {}", o.label, o.model_id);
                let name = format!("{label} · {ttl} · {}", o.provider_id);
                let cb =
                    cx.listener(move |t, _, _, cx| t.select_antseed_offer_for_use(o.clone(), cx));
                let button = act_btn(id, label, button_style(active), cb).accessibility_label(name);
                rows.push(row_sub(ttl, det, button, cx));
            }
        }
        grouped_rows("antseed-network-group", rows, cx).into_any_element()
    }

    fn render_malibu_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let (port, caps) = (
            self.host_readonly.read(cx).host.door_port,
            self.service.platform_capabilities(),
        );
        let mac_si = is_apple_silicon_host(&caps);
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
        let (host_s, host_b) = if mac_si {
            let c = pick(ro.cli_present, "Present", "Missing");
            let la = pick(ro.launch_agent_present, "Installed", "Not installed");
            let cf = pick(ro.config_present, "Saved", "None");
            let mf = pick(ro.install_manifest_present, "Present", "None");
            let summary = format!("CLI: {c} · LaunchAgent: {la} · Config: {cf} · Manifest: {mf}");
            (
                summary,
                pick(ro.cli_present, "Host CLI found", "Capable (not installed)"),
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
        let eg_b = pick(allowed, "Allowed", "Paused");
        let pb = format!("{} {}", ro.plaintext_boundary, ro.verification_boundary);
        let ab = format!("{} {}", ro.app_attest_boundary, ro.credits_notice);
        let np = human_plural(ro.proposals.len(), "proposal", "proposals");
        let rb = ghost_row_action("malibu-refresh-local", "Refresh Local", false);
        let r0 = v_row_btn(
            "Cloak Incognito Client Route (3-OS)",
            route_s,
            rb,
            Self::load_malibu_state,
            cx,
        );
        let boundary = "Plaintext & Verification Boundary";
        let mut rows = vec![
            r0,
            kv_sub("Egress Posture", eg_s, eg_b, cx),
            kv_sub("Local MLX Host Availability", host_s, host_b, cx),
            kv_sub(boundary, pb, "Honest disclosure", cx),
            kv_sub("App Attest & Beta Credits", ab, np, cx),
        ];
        if let Some(obs) = &ro.last_observed_at {
            let v = ro.last_cli_version.as_deref().unwrap_or("unknown");
            let pl = ro.last_pool_status.as_deref().unwrap_or("none");
            rows.push(kv_sub(
                "Last Host Observation",
                format!("CLI {v} · Pool {pl}"),
                obs.clone(),
                cx,
            ));
        }
        top.child(grouped_rows("malibu-route-group", rows, cx))
    }

    fn render_taskmarket_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let ht = "Taskmarket 10x · Highlighted Listings & Isolated Local Chat";
        let hs = "Paste taskmarket.dev/tasks/<id> or search above; isolated drafts exclude personal context.";
        panel_header(ht, hs, cx).child(self.render_taskmarket_panel_body(s, cx))
    }

    fn render_poidh_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        self.render_poidh_panel_view(s, cx)
    }

    fn render_bio_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let preview = self.break_ui_mode(cx) != cloak_ui_kit::BreakUiMode::Normal;
        let busy = self.local.bio_slot.busy;
        let disabled = s.locked || preview || busy;
        let warn = format!(
            "{LEGAL_OWNERSHIP_WARNING} {MOLECULE_PRIVATE_ENCRYPTED_LABEL} (not zero-knowledge). \
             Unscanned files stay Local Confidential."
        );
        let top = col()
            .child(banner(
                NoticeTone::SecurityOrange,
                RIGHTS_INTERPRETATION_NOT_COMPUTED,
                warn,
                cx,
            ))
            .child(self.render_bio_molecule_viewer(s, cx));
        if s.locked || preview || (busy && self.local.bio.loaded().is_none()) {
            let label = match (s.locked, preview) {
                (true, _) => "Unlock to load",
                (_, true) => "Load unavailable in preview",
                _ => "Loading workspace…",
            };
            let load = v_primary("bio-load-btn", label, true, Self::load_bio_state, cx);
            return top.child(load);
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
                pick(gate.via_tor, "Allowed (Tor)", "Research Allowed")
            } else {
                "Local Only"
            };
            let pre_kv = kv_sub("Science Network Gate", sci_s, badge, cx);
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
        let labs = human_plural(ro.local_labs_count, "local lab", "local labs");
        let drafts = human_plural(ro.openlabs_drafts_count, "draft", "drafts");
        let cached = ro.cached_research_count;
        let ws_s = format!("{sci_s} · {labs}, {drafts}, {cached} cached research.");
        let hub = pick(ro.hub_config.configured, "Yes", "No (offline local-first)");
        let nb_s =
            format!("marimo {PINNED_MARIMO_VERSION} (Python {PINNED_PYTHON_VERSION}) · Hub: {hub}");
        let rb = ghost_row_action("bio-refresh-local", "Refresh Local", disabled);
        let r0 = v_row_btn(
            "Science Network Gate & Local Workspace",
            ws_s,
            rb,
            Self::load_bio_state,
            cx,
        );
        let nb_n = human_plural(ro.notebooks.len(), "notebook", "notebooks");
        let id_n = format!("{}/{} ready", ids.len(), ro.identities.len());
        let mut rows = vec![
            r0,
            kv_sub("Local Notebooks & marimoHub", nb_s, nb_n, cx),
            kv_sub("Isolated Science Identities", ids.join(", "), id_n, cx),
        ];
        if let Some(p) = &self.local.bio_preview {
            let ex = end_truncate(&p.source_excerpt, 72);
            let ps = format!(
                "{} · {} · {} · {ex}",
                human_plural(p.cell_count, "cell", "cells"),
                human_plural(p.byte_len, "byte", "bytes"),
                p.wasm_note
            );
            let pt = format!("Template Preview (In-Memory) · {}", p.title);
            rows.push(kv_sub(
                pt,
                ps,
                pick(p.wasm_compatible, "WASM OK", "Native Py"),
                cx,
            ));
        }
        for tpl in notebook_template_catalog() {
            if let Some(kind) = NotebookTemplateKind::parse(&tpl.id) {
                let on_p = cx.listener(move |t, _, _, cx| t.preview_bio_template(kind, cx));
                let on_s = cx.listener(move |t, _, _, cx| t.stage_bio_template_notebook(kind, cx));
                let preview = format!("bio-preview-tpl-{}", tpl.id);
                let stage = format!("bio-stage-tpl-{}", tpl.id);
                let b1 = act_btn(preview, "Preview", Btn::Ghost, on_p);
                let b2 = btn(stage, "Stage Notebook", Btn::Primary, disabled, on_s);
                let sub = end_truncate(&tpl.subtitle, 80);
                rows.push(row_sub(tpl.title.clone(), sub, btn_pair(b1, b2), cx));
            }
        }
        top.child(grouped_rows("bio-molecule-group", rows, cx))
    }

    fn render_pearl_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        self.render_pearl_workbench(s, cx)
    }

    fn render_imd_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let top = panel_header(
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
                let c = pick(r.from_cache, "Yes", "Live");
                format!("{} (as of {} · cache: {c})", r.summary, r.as_of)
            }
        };
        let f_dis = self.refresh_busy || s.locked || ro.capabilities.blocked_reason.is_some();
        let fl = pick(self.refresh_busy, "Loading…", "Fetch Workers");
        let tor_l = pick(self.local.imd_via_tor, "IMD: Tor", "IMD: Direct HTTPS");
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
        let w_sub = pick(
            ro.wallet_seal_present,
            "Wallet seal present",
            "No local wallet",
        );
        let op_v = format!("{} / {}", ro.journal.entries.len(), pend);
        let watched = format!("{} watched targets", ro.watchlist.len());
        let m = [
            count_metric("Offline Cache", ro.cached_pages.len(), watched),
            count_metric("Quarantine", ro.quarantined_items.len(), "imd/quarantine/"),
            ("Orders & Proposals", op_v, w_sub.into()),
        ];
        let kvs = [
            (
                "Network & Capability Gate",
                cap_s,
                pick(ro.capabilities.public_reads_allowed, "Ready", "Paused"),
            ),
            (
                "Live Swarm Readout",
                live_s,
                load_badge(&self.local.imd_live, |_| false),
            ),
            (
                "Dedicated IMD Wallet & Permit2 Policy",
                pol_s,
                pick(ro.wallet_seal_present, "Wallet Sealed", "Read-Only"),
            ),
        ];
        top.child(metrics_rows(m, cx))
            .child(bar)
            .children(preflight_banner(self.local.imd_note.as_ref(), cx))
            .child(kv_group("imd-group", kvs, cx))
    }
}
