//! Domain-specific detail panels plugged into `WorkWorkbenchShell` for all 12 Local Work tabs,
//! wired directly to `cloak_core` registries, posture checks, and side-effect-free disk reads.

use super::darkbloom::is_apple_silicon_host;
use super::schema::{
    ArkhaiSubTab, LiveLoadState, PlatformSupportKind, WORK_TAB_SPECS, WorkTabId,
    arkhai_evidence_label, arkhai_stage_label, is_arkhai_deal_in_flight,
    parse_canonical_arkhai_quote_line,
};
use super::shell::app_shell::choice_set;
use super::state::{
    AntseedOfferSort, AntseedProjectNav, AntseedSubTab, ArkhaiDealStageParams, Cx,
    WorkWorkbenchView, antseed_activity,
};
use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, gallery};
use cloak_core::antseed_mcp::{ANTSEED_MCP_PROPOSE_TOOLS, ANTSEED_MCP_READ_TOOLS};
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
    Btn, NoticeTone, act_btn, action_row, banner, btn, btn_pair, card_box, choice_strip, col,
    end_truncate, format_usd_micros, grouped_rows, human_plural, kv_group, kv_sub, metrics_rows,
    notice_banner, pick, quiet_value, row_sub, row_wrap, section_sub, v_btn, v_ghost, v_primary,
    v_row_btn, v_toggle, wrap_bar,
};
use gpui_kit::component::{Disableable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

type PanelAction = fn(&mut WorkWorkbenchView, &mut Cx);

fn count_metric(
    label: &'static str,
    value: usize,
    detail: impl Into<String>,
) -> (&'static str, String, String) {
    (label, value.to_string(), detail.into())
}

fn button_style(primary: bool) -> Btn {
    if primary { Btn::Primary } else { Btn::Ghost }
}

fn ghost_row_action(
    id: &'static str,
    label: &'static str,
    disabled: bool,
) -> (&'static str, &'static str, Btn, bool) {
    (id, label, Btn::Ghost, disabled)
}

fn panel_header(title: &'static str, detail: impl Into<SharedString>, cx: &App) -> Div {
    col().child(section_sub(title, detail, cx))
}

fn snapshot_prompt<T>(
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

fn gpu_title(reference: &str, count: u32, gpu: ArkhaiGpu) -> String {
    format!("{reference} · {count} × {}", gpu.as_str())
}

fn deal_title(terms: &DealTerms) -> String {
    let title = gpu_title(&terms.reference, terms.gpu_count, terms.gpu);
    format!("{title} ({} h)", terms.hours)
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

    fn antseed_proposal_row(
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
        let mac_si = is_apple_silicon_host(caps);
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
            col().child(summary).child(gallery)
        } else {
            col().child(gallery).child(summary)
        }
    }

    fn render_antseed_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let (nav, hro) = (self.antseed_nav(), self.read_only_antseed_health(s));
        let h = &hro.health;
        let fail =
            h.buyer_state == "failed" || h.seller_state == "failed" || h.colony_phase == "failed";
        let off = h.buyer_state == "off"
            && h.seller_state == "off"
            && matches!(h.colony_phase.as_str(), "idle" | "stopped");
        let applied = match antseed_activity(h) {
            (true, true, _) => "Buyer + Seller active",
            (true, false, true) => "Buyer + Colony active",
            (true, false, false) => "Buyer (Use) active",
            (false, true, _) => "P2P Seller active",
            (false, false, true) => "Colony worker active",
            _ if h.colony_phase == "paused" => "Colony paused",
            _ if fail => "Faulted (check Plane-A health)",
            _ if off => "Off (no service mode applied)",
            _ => "Configured (standby)",
        };
        let run_s = format!(
            "Buyer: {} · Seller: {} · Colony: {} · Yield: {}",
            h.buyer_state, h.seller_state, h.colony_phase, h.serving_yield_state
        );
        let dis = !self.is_network_allowed(s) || s.locked;
        let open_local = |cx: &mut Cx| {
            let models = &self.host_readonly.read(cx).host.local_models;
            let names: Vec<_> = models
                .iter()
                .filter(|m| m.installed)
                .take(2)
                .map(|m| m.display_name.as_str())
                .collect();
            let reuse = if names.is_empty() {
                "Manage model downloads in Local.".into()
            } else {
                format!("Ready for reuse · {}", names.join(", "))
            };
            let cb = cx.listener(|this, _, w, cx| this.open_local_models_from_antseed(w, cx));
            let b = ghost_row_action("antseed-open-local-models", "Open Local → Models", false);
            action_row("Local Models", reuse, b, cb, cx)
        };
        use AntseedSubTab as Tab;
        let active = nav.active_sub_tab;
        let sub_body = match active {
            Tab::Colony => {
                let is_macos = self.service.platform_capabilities().os == "macos";
                let status = if is_macos {
                    hro.colony_status
                        .as_deref()
                        .unwrap_or("Unknown")
                        .replace('_', " ")
                } else {
                    "Gated pending sandbox confinement & drain-stop".into()
                };
                let power = pick(h.host_on_battery, "On battery", "Plugged in");
                let heat = pick(h.host_high_thermal, "Running hot", "Normal temperature");
                let plan = pick(h.colony_plan_ready, "Plan ready", "Plan incomplete");
                let memory = h
                    .colony_memory_lease_bytes
                    .map(cloak_ui_kit::format_bytes)
                    .unwrap_or_else(|| "Unknown".into());
                let suffix = hro
                    .colony_step
                    .filter(|_| is_macos)
                    .map(|step| format!(" {step}"))
                    .unwrap_or_default();
                let host = format!(
                    "{power} · {heat} · Memory {memory} · {plan} · {} local · {} downloaded.{suffix}",
                    h.local_model_count, h.downloaded_cloak_model_count
                );
                let mut rows = vec![kv_sub("Host Readiness & Next Step", host, status, cx)];
                let warn = |text| banner(NoticeTone::SecurityOrange, "Colony", text, cx);
                if h.external_colony_running {
                    let quit = "Quit the standalone Antseed Colony app before starting Cloak’s built-in worker.";
                    rows.push(warn(quit).into_any_element());
                }
                if h.colony_free_limit_needed {
                    let limit = "Set Free requests/hr above 0 for the Free pool.";
                    rows.push(warn(limit).into_any_element());
                }
                rows.push(open_local(cx));
                if is_macos && h.local_model_count == 0 && h.downloaded_cloak_model_count > 0 {
                    let model = (
                        "antseed-start-downloaded",
                        "Start Downloaded Cloak Model…",
                        "start_downloaded_model",
                        "Start Downloaded Cloak Model",
                    );
                    let step = Some("No extra download.".into());
                    rows.push(self.antseed_proposal_row(model, step, dis, cx));
                }
                let (verb, act) = match h.colony_phase.as_str() {
                    "sharing" => ("Pause", "colony_pause"),
                    "paused" => ("Resume", "colony_resume"),
                    _ => ("Start", "colony_start_paid"),
                };
                let unsafe_start = !is_macos || h.external_colony_running || h.host_high_thermal;
                let blocked = dis || (act != "colony_pause" && unsafe_start);
                let label = format!("Propose Colony {verb}…");
                let title = format!("{verb} Antseed Colony Serving");
                let action = (
                    "antseed-propose-colony",
                    label.as_str(),
                    act,
                    title.as_str(),
                );
                let detail = hro.colony_attestation.filter(|_| is_macos);
                rows.push(self.antseed_proposal_row(action, detail, blocked, cx));
                grouped_rows("antseed-colony-group", rows, cx).into_any_element()
            }
            Tab::Network => self.render_antseed_network_tab(s, &nav, cx),
            Tab::Use => {
                self.render_antseed_use_tab(&nav, hro.buyer_loopback_url, hro.verifier, dis, cx)
            }
            Tab::Serve => {
                let pr = (
                    "antseed-propose-seller",
                    "Propose Seller Start…",
                    "seller_start",
                    "Start Antseed P2P Seller",
                );
                let start = self.antseed_proposal_row(pr, hro.seller_step, dis, cx);
                let rows = [open_local(cx), start];
                grouped_rows("antseed-serve-group", rows, cx).into_any_element()
            }
            Tab::Ants => {
                let sub =
                    "Balances stay isolated from Plane-A reads; staking requires confirmation.";
                let pr = (
                    "antseed-propose-stake",
                    "Propose ANTS Stake…",
                    "stake",
                    "Stake ANTS on Base",
                );
                let pending = format!("{} pending", hro.pending_proposals);
                let r0 = kv_sub("ANTS Staking & Rewards", sub, pending, cx);
                let rows = [r0, self.antseed_proposal_row(pr, None, dis, cx)];
                grouped_rows("antseed-ants-group", rows, cx).into_any_element()
            }
        };
        let rt = ANTSEED_MCP_READ_TOOLS.join(", ");
        let pt = ANTSEED_MCP_PROPOSE_TOOLS.join(", ");
        let hdr_s = format!("Read: {rt} · Approval: {pt} · Applied: {applied}");
        let wt = cx.weak_entity();
        let on_tab = move |tab, w: &mut Window, cx: &mut App| {
            _ = wt.update(cx, |this, cx| this.set_antseed_sub_tab(tab, w, cx))
        };
        let tabs = choice_strip("antseed-tab", Tab::ITEMS, active, on_tab);
        let ht = "Antseed · Colony, Network Offers, Buyer Use, Serve & ANTS";
        let il = pick(h.tool_installed, "Installed", "Not installed");
        let hr = [("Plane-A Operational Health (Read-Only)", run_s, il)];
        let show_funds = matches!(active, Tab::Colony | Tab::Ants);
        panel_header(ht, hdr_s, cx)
            .when_some(hro.error, |el, e| {
                el.child(banner(NoticeTone::Neutral, "Antseed health readout", e, cx))
            })
            .child(tabs)
            .child(sub_body)
            .when(show_funds, |el| {
                let cb = cx.listener(|t, _, w, cx| t.open_private_funds_from_antseed(w, cx));
                el.child(act_btn("antseed-funds", "Private Funds…", Btn::Ghost, cb))
            })
            .child(kv_group("antseed-health-group", hr, cx))
    }

    fn render_antseed_use_tab(
        &self,
        nav: &AntseedProjectNav,
        url: String,
        verifier: Option<cloak_core::antseed_mcp::AntseedVerifierStatus>,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let result = match &self.local.antseed_buyer_probe {
            LiveLoadState::Loaded(p) => human_plural(p.model_count, "model found", "models found"),
            LiveLoadState::Error { reason } => reason.clone(),
            LiveLoadState::NotLoaded => "Local buyer".into(),
        };
        let disabled = dis || self.refresh_busy;
        let check = ghost_row_action("antseed-check-buyer", "Check Buyer", disabled);
        let mut rows = vec![v_row_btn(url, result, check, Self::probe_antseed_buyer, cx)];
        let req_v = self.local.antseed_require_verifier;
        let v_summary = match verifier.as_ref().map(|v| v.status.as_str()) {
            Some("aligned") => format!(
                "Aligned ({})",
                verifier
                    .as_ref()
                    .and_then(|v| v.pinned_version.as_deref())
                    .unwrap_or("pinned")
            ),
            Some("drifted") => format!(
                "Drifted: {} installed · {} required",
                verifier
                    .as_ref()
                    .and_then(|v| v.installed_version.as_deref())
                    .unwrap_or("?"),
                verifier
                    .as_ref()
                    .and_then(|v| v.pinned_version.as_deref())
                    .unwrap_or("?")
            ),
            Some("missing") => format!(
                "Missing ({} required)",
                verifier
                    .as_ref()
                    .and_then(|v| v.pinned_version.as_deref())
                    .unwrap_or("pinned")
            ),
            Some("unsafe_path") => "Unsafe ~/.antseed/plugins symlink".into(),
            _ => "Checks pinned verifier before serving verified peers.".into(),
        };
        let toggle_v = |view: &mut Self, cx: &mut Cx| {
            view.local.antseed_require_verifier = !view.local.antseed_require_verifier;
            cx.notify();
        };
        let v_btn = v_toggle(
            "antseed-require-verifier",
            pick(
                req_v,
                "Verification: Required",
                "Verification: Antseed settings",
            ),
            req_v,
            toggle_v,
            cx,
        );
        rows.push(row_sub("Peer Verification", v_summary, v_btn, cx));
        if let Some(v) = verifier.as_ref()
            && (v.status == "drifted"
                || (v.status == "missing" && req_v)
                || v.status == "unsafe_path")
        {
            let title = match v.status.as_str() {
                "drifted" => "Verifier version drift",
                "missing" => "Pinned verifier not installed",
                _ => "Unsafe plugins folder",
            };
            let body = v
                .detail
                .clone()
                .unwrap_or_else(|| "Pinned verifier needs attention.".into());
            let mut warn = banner(NoticeTone::SecurityOrange, title, body, cx);
            if let Some(pin) = v.pinned_version.clone()
                && v.status != "unsafe_path"
                && self.local.antseed_confirming_repair.is_none()
            {
                let label = if v.status == "drifted" {
                    format!("Repair Verifier ({pin})…")
                } else {
                    format!("Install Verifier ({pin})…")
                };
                let cb = cx.listener(move |t, _, _, cx| {
                    t.local.antseed_confirming_repair = Some(pin.clone());
                    cx.notify();
                });
                warn = warn.child(btn(
                    "antseed-repair-open",
                    label,
                    Btn::Primary,
                    disabled,
                    cb,
                ));
            }
            rows.push(warn.into_any_element());
        }
        if let Some(pin) = self.local.antseed_confirming_repair.clone() {
            let msg = format!(
                "Run `npm install --ignore-scripts @antseed/antseed-verifier@{pin}` in ~/.antseed/plugins and verify {pin}."
            );
            let confirm = v_primary(
                "antseed-repair-confirm",
                "Confirm & Repair",
                disabled,
                Self::execute_antseed_verifier_repair,
                cx,
            );
            let cancel_cb = cx.listener(|t, _, _, cx| {
                t.local.antseed_confirming_repair = None;
                cx.notify();
            });
            let cancel = act_btn("antseed-repair-cancel", "Cancel", Btn::Ghost, cancel_cb);
            let box_el = banner(NoticeTone::InfoBlue, "Confirm Verifier Repair", msg, cx)
                .child(btn_pair(confirm, cancel));
            rows.push(box_el.into_any_element());
        }
        if let Some(note) = preflight_banner(self.local.antseed_verifier_note.as_ref(), cx) {
            rows.push(note.into_any_element());
        }
        if let Some(sel) = &nav.selected_offer {
            let mut sd = format!(
                "Offer {} · {} · {}",
                sel.offer_id, sel.provider_id, sel.model_id
            );
            if let Some(route) = &sel.route {
                sd.push_str(&format!(" · {route}"));
            }
            let t = format!("Selected Offer · {}", sel.label);
            rows.push(kv_sub(t, sd, sel.price_label.clone(), cx));
        } else {
            let cb = cx.listener(|t, _, w, cx| t.browse_free_antseed_offers(w, cx));
            let b = (
                "antseed-browse-free-cta",
                "Browse free offers",
                Btn::Primary,
                false,
            );
            let d = "Filter offers in Network or browse free peer offers.";
            rows.push(action_row("No Offer Selected Yet", d, b, cb, cx));
        }
        let buyer = (
            "antseed-propose-buyer",
            "Propose Buyer Start…",
            "buyer_start",
            "Start Antseed P2P Buyer",
        );
        rows.push(self.antseed_proposal_row(buyer, None, dis, cx));
        let back = cx.listener(|t, _, w, cx| t.set_antseed_sub_tab(AntseedSubTab::Network, w, cx));
        let b = ghost_row_action("antseed-back-to-network", "← Back to Network", false);
        rows.push(action_row(
            "Network",
            "Keep these filters and sort order.",
            b,
            back,
            cx,
        ));
        grouped_rows("antseed-use-group", rows, cx).into_any_element()
    }

    fn render_antseed_network_tab(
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
        let mac_si = is_apple_silicon_host(caps);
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
        let top = panel_header(
            "POIDH v3 · Chain Pins, Local Cache, Proof Preflight & Tor Step-1",
            "Zero disk writes on read; Step-1 shield routes over Tor with zero clearnet fallback.",
            cx,
        );
        let Some(ro) = self.local.poidh.loaded() else {
            let eg_detail = eg.reason.clone().unwrap_or_else(|| {
                pick(
                    eg.use_tor,
                    "Allowed over Tor SOCKS5.",
                    "Allowed over Direct HTTPS.",
                )
                .into()
            });
            let eg_kv = kv_sub(
                "Feed Egress Posture",
                eg_detail,
                pick(eg.allowed, "Allowed", "Blocked"),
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
                let n = human_plural(f.items.len(), "v3 bounty", "v3 bounties");
                let vt = pick(f.verified_via_tor, "Yes", "Direct HTTPS");
                (
                    format!("{n} loaded ({} scanned, via Tor: {vt}).", f.total_scanned),
                    badge,
                )
            }
        };
        let tor_l = pick(self.local.poidh_via_tor, "Feed: Tor", "Feed: Direct HTTPS");
        let fl = pick(self.refresh_busy, "Loading…", "Fetch Live Feed");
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
            count_metric("Pinned v3 Chains", ro.registry.len(), chains),
            ("Local Ops & Drafts", ops_v, "ops.json · drafts.json".into()),
            ("Dedicated Wallet", wallet_badge.into(), wallet_detail),
        ];
        let kvs = [
            ("Live Bounty Feed", feed_s, feed_badge),
            ("IPFS Proof Pinning", pin_s, pin_badge),
            (
                "Tor Step-1 Egress Policy",
                s1_s,
                pick(s1.allowed && s1.use_tor, "Tor Ready", "Blocked"),
            ),
        ];
        top.child(metrics_rows(m, cx))
            .child(bar)
            .children(preflight_banner(self.local.poidh_note.as_ref(), cx))
            .child(kv_group("poidh-group", kvs, cx))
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
        let top = panel_header(
            "Arkhai SCM · Alkahest Escrow, Live Orderbook & Agent Proposals",
            hs,
            cx,
        );
        let Some(snap) = self.arkhai.snapshot.loaded() else {
            let bn = banner(
                NoticeTone::Neutral,
                "Arkhai SCM snapshot not loaded yet",
                "Click Load Snapshot for zero-write local inspection.",
                cx,
            );
            let kv = kv_sub(
                "Live Network Posture",
                pos.block_reason.unwrap_or(pos.summary),
                pick(pos.allowed, "Allowed", "Paused"),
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
        let bar = wrap_bar()
            .gap_1p5()
            .child(self.panel_choices(
                "arkhai-subtab",
                ArkhaiSubTab::ITEMS,
                self.arkhai.sub_tab,
                Self::set_arkhai_sub_tab,
                cx,
            ))
            .child(self.panel_choices("arkhai-mode", modes, snap.config.live_mode, set_lm, cx))
            .child(v_ghost(
                "arkhai-load-snapshot",
                "Refresh",
                Self::load_arkhai_snapshot,
                cx,
            ))
            .child(v_btn(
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
        let total = format!("{} total tracked", snap.deals.len());
        let inf = format!("{} in-flight tx", snap.action_graph.in_flight_tx_count);
        let writable = format!("{rw} write-capable");
        let m = [
            count_metric("Active Escrows", snap.active_deal_count, total),
            count_metric("Reclaimable", snap.reclaimable_deal_count, inf),
            count_metric(
                "Agent Proposals",
                snap.pending_proposal_count,
                "PendingOwnerApproval",
            ),
            count_metric("Pinned Contracts", snap.contracts.len(), writable),
        ];
        let tone = if snap.config.live_mode {
            NoticeTone::SecurityOrange
        } else {
            NoticeTone::InfoBlue
        };
        let hb = format!(
            "{} · Next: {}",
            snap.action_graph.headline, snap.action_graph.next_step
        );
        let n_strip = self.panel_choices("arkhai-net", &nets, snap.config.network, set_net, cx);
        top.child(bar)
            .child(body)
            .child(metrics_rows(m, cx))
            .child(n_strip)
            .child(banner(tone, snap.honesty_notice.clone(), hb, cx))
            .when_some(snap.action_graph.blockers.first().cloned(), |el, blk| {
                let t = format!("Action Graph · {}", blk.summary);
                el.child(banner(NoticeTone::SecurityOrange, t, blk.human_action, cx))
            })
    }

    fn render_arkhai_market_tab(
        &self,
        snap: &ArkhaiSnapshot,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let (sub, bid, blbl, rotate) = if let Some(id) = &snap.buyer_identity {
            let principal = end_truncate(&id.principal, 34);
            let sub = format!("{principal} · No chain wallet needed for SCM v0.5.0");
            (sub, "arkhai-rotate-id", "Rotate ID", true)
        } else {
            let login = DEFAULT_ARKHAI_WEBAPP_LOGIN_URL;
            let sub = format!("Not created · No chain wallet needed · Hosted: {login}");
            (sub, "arkhai-create-id", "Create Ed25519 ID", false)
        };
        let cb = cx.listener(move |t, _, _, cx| t.ensure_or_rotate_arkhai_identity(rotate, cx));
        let action = ghost_row_action(bid, blbl, s.locked);
        let mut rows = vec![action_row("Marketplace Identity", sub, action, cb, cx)];
        let regs = snap.config.effective_registries();
        let book_s = match &self.arkhai.orderbook {
            LiveLoadState::NotLoaded if regs.is_empty() => DEFAULT_ARKHAI_REGISTRY_URL.into(),
            LiveLoadState::NotLoaded => human_plural(regs.len(), "registry", "registries"),
            LiveLoadState::Error { reason } => format!("Orderbook error: {reason}"),
            LiveLoadState::Loaded(b) => {
                let n = b.catalog_entries.len().max(b.listings.len());
                let listings = human_plural(n, "listing", "listings");
                let sources = human_plural(b.descriptors.len().max(1), "registry", "registries");
                let version = pick(b.protocol_version == 3, " · v3", "");
                let di = human_plural(b.dropped_injection_count, "injection", "injections");
                let sc = human_plural(b.scrubbed_secret_count, "secret", "secrets");
                format!("{listings} from {sources}{version} (dropped {di}, scrubbed {sc}).")
            }
        };
        let fl = pick(self.refresh_busy, "Loading…", "Fetch Live Listings");
        let f_dis = self.refresh_busy || s.locked || !snap.posture.allowed;
        let domains = [
            (None, "All"),
            (Some(ScmDomainKind::Compute), "Compute"),
            (Some(ScmDomainKind::ApiCredits), "API Credits"),
        ];
        let filter = self.arkhai.domain_filter;
        let choose = Self::set_arkhai_domain_filter;
        let strip = self.panel_choices("arkhai-domain", &domains, filter, choose, cx);
        let cb = cx.listener(|t, _, _, cx| {
            let raw = t.filter_query.trim();
            let https = raw.starts_with("https://");
            let url = pick(https, raw, DEFAULT_ARKHAI_REGISTRY_URL);
            t.add_arkhai_registry(url.to_owned(), cx);
        });
        let add_id = "arkhai-save-default-registry";
        let add = btn(add_id, "Add Registry", Btn::Ghost, s.locked, cb);
        let fetch = Self::fetch_arkhai_live_listings;
        let live = v_primary("arkhai-fetch-listings", fl, f_dis, fetch, cx);
        let book_acts = row_wrap().child(strip).child(add).child(live);
        rows.push(row_sub("Live SCM Orderbook", book_s, book_acts, cx));
        for (rx, reg) in regs.iter().enumerate() {
            let title = reg.label.as_ref().unwrap_or(&reg.url).clone();
            let schema = reg.schema_id.as_deref().unwrap_or("any domain");
            let pin = pick(reg.pinned_principals.is_empty(), "unpinned", "v3 pinned");
            let url = reg.url.clone();
            let cb = cx.listener(move |t, _, _, cx| t.remove_arkhai_registry(&url, cx));
            let id = format!("arkhai-remove-reg-{rx}");
            let action = (id, "Remove", Btn::Ghost, s.locked);
            let detail = format!("{schema} · {pin}");
            rows.push(action_row(title, detail, action, cb, cx));
        }
        let stage = |id: String, detail: String, params: ArkhaiDealStageParams, cx: &mut Cx| {
            let title = gpu_title(&params.reference, params.gpu_count, params.gpu);
            let action = (id, "Stage Deal", Btn::Ghost, s.locked);
            let cb = cx.listener(move |view, _, _, cx| view.stage_arkhai_deal(params.clone(), cx));
            action_row(title, detail, action, cb, cx)
        };
        if let LiveLoadState::Loaded(book) = &self.arkhai.orderbook {
            for (ix, e) in book.catalog_entries.iter().take(8).enumerate() {
                let price = match (&e.asking_rate_display, e.hourly_vm_cents) {
                    (Some(display), _) => display.clone(),
                    (None, Some(c)) => format!("{}/h", format_usd_cents(c)),
                    _ => "Unpriced".into(),
                };
                let mechs = e.settlement_mechanisms.join(", ");
                let mechs = pick(e.settlement_mechanisms.is_empty(), "unspecified", &mechs);
                if e.domain_kind == ScmDomainKind::ApiCredits {
                    let title = e.api_service_name.as_ref().unwrap_or(&e.reference).clone();
                    let detail = format!("{price} · {mechs}");
                    rows.push(kv_sub(title, detail, "API Credits", cx));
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
                    rows.push(kv_sub(title, detail, "Browse only", cx));
                }
            }
            if book.catalog_entries.is_empty() {
                for (ix, it) in book.listings.iter().take(6).enumerate() {
                    let hv = format_usd_cents(it.hourly_vm_cents);
                    let fv = format_usd_cents(it.fees_cents);
                    let alk = pick(it.alkahest_supported, "Supported", "Unverified");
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
                rows.push(kv_sub("Registry Warning", err.clone(), "Error", cx));
            }
        }
        let vrams = &[(24u32, "24 GB"), (80, "80 GB"), (141, "141 GB")];
        let set_v = |t: &mut Self, v, cx: &mut Cx| {
            t.arkhai.router_vram_gb = v;
            t.run_arkhai_route_intent(cx);
        };
        let tgl_pw: PanelAction = |t, cx| {
            t.arkhai.router_private_weights = !t.arkhai.router_private_weights;
            t.run_arkhai_route_intent(cx);
        };
        let tgl_vm: PanelAction = |t, cx| {
            t.arkhai.router_dedicated_vm = !t.arkhai.router_dedicated_vm;
            t.run_arkhai_route_intent(cx);
        };
        let private = self.arkhai.router_private_weights;
        let dedicated = self.arkhai.router_dedicated_vm;
        let (vr, hr) = (self.arkhai.router_vram_gb, self.arkhai.router_hours);
        let options = [
            ("arkhai-router-private", "Private Weights", private, tgl_pw),
            ("arkhai-router-dedicated", "Dedicated VM", dedicated, tgl_vm),
        ];
        let r_acts = row_wrap()
            .child(self.panel_choices("arkhai-vram", vrams, vr, set_v, cx))
            .children(
                options.map(|(id, label, active, change)| v_toggle(id, label, active, change, cx)),
            )
            .child(v_primary(
                "arkhai-run-router",
                "Route Intent",
                false,
                Self::run_arkhai_route_intent,
                cx,
            ));
        let q_sub = self.arkhai.extraction.as_ref().map_or_else(
            || "Paste raw quotes in the search bar or run a local $0 sample scrub.".into(),
            |ex| {
                let n = human_plural(ex.rows.len(), "quote", "quotes");
                let inj = pick(ex.injection_flagged, "Flagged", "Clean");
                format!(
                    "{n} extracted · {} scrubbed · injection: {inj}",
                    human_plural(ex.scrubbed_count, "secret", "secrets")
                )
            },
        );
        let pw = pick(private, "On", "Off");
        let vm = pick(dedicated, "On", "Off");
        let r_sub = format!("{vr} GB VRAM · {hr} h · Private weights: {pw} · Dedicated VM: {vm}");
        let ex_cb = cx.listener(|t, _, _, cx| t.run_arkhai_extract_quotes(true, cx));
        let ex_b = ghost_row_action("arkhai-extract-quotes", "Scrub & Extract", false);
        rows.push(row_sub(
            "Compute Intent Router (route_compute_intent)",
            r_sub,
            r_acts,
            cx,
        ));
        rows.push(action_row(
            "Local Quote Scrub & Compare (extract_and_scrub_quotes)",
            q_sub,
            ex_b,
            ex_cb,
            cx,
        ));
        if let Some(rec) = &self.arkhai.route {
            let t = format!("Recommended: {}", rec.headline);
            rows.push(kv_sub(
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
                let t = format!("{}{}", c.title, pick(c.recommended, " ★", ""));
                rows.push(kv_sub(t, d, pick(c.eligible, "Eligible", "Blocked"), cx));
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
                let sub = end_truncate(&q.canonical_line, 72);
                rows.push(stage(format!("arkhai-stage-quote-{ix}"), sub, p, cx));
            }
        }
        for pin in &snap.contracts {
            let ro = verify_arkhai_contract(pin.chain_id, &pin.address, false).is_ok();
            let rw = verify_arkhai_contract(pin.chain_id, &pin.address, true).is_ok();
            let b = if ro && rw {
                "Verified R/W"
            } else {
                pick(ro, "Verified RO", "Unpinned")
            };
            let t = format!("{} (chain {})", pin.name, pin.chain_id);
            let d = format!(
                "{} · {}",
                end_truncate(&pin.address, 44),
                arkhai_evidence_label(pin.evidence_state)
            );
            rows.push(kv_sub(t, d, b, cx));
        }
        grouped_rows("arkhai-market-group", rows, cx).into_any_element()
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
            rows.push(kv_sub("No Arkhai Escrows Tracked", d, "0 deals", cx));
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
                    btn(format!("arkhai-deal-{sfx}-{ix}"), l, st, dis, cb).into_any_element(),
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
            let md = pick(deal.live_broadcast, "Live", "Sim");
            let dl = end_truncate(&deal.terms.reclaim_deadline_utc, 20);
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
            rows.push(row_sub(
                deal_title(&deal.terms),
                sub,
                row_wrap().children(btns),
                cx,
            ));
        }
        let c_dis = s.locked
            || snap.action_graph.in_flight_tx_count > 0
            || (snap.deals.is_empty() && snap.proposals.is_empty());
        if self.arkhai.confirming_clear_deals {
            let on_c = cx.listener(|t, _, _, cx| t.arm_clear_arkhai_deals(false, cx));
            let can = act_btn("arkhai-clear-deals-cancel", "Cancel", Btn::Ghost, on_c);
            let ok = v_primary(
                "arkhai-clear-deals-confirm",
                "Confirm Clear",
                c_dis,
                Self::confirm_clear_arkhai_deals,
                cx,
            );
            let sub =
                "Removes local simulation deals/proposals. Blocked if any live tx is in flight.";
            rows.push(row_sub(
                "Confirm Clear Local Arkhai Journal",
                sub,
                btn_pair(can, ok),
                cx,
            ));
        } else {
            let cb = cx.listener(|t, _, _, cx| t.arm_clear_arkhai_deals(true, cx));
            let d = "Two-step confirmation required; never clears with in-flight txs.";
            let b = ghost_row_action("arkhai-clear-deals-arm", "Clear Local Deals", c_dis);
            rows.push(action_row("Clear Local Arkhai Journal", d, b, cb, cx));
        }
        grouped_rows("arkhai-deals-group", rows, cx).into_any_element()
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
                let label = pick(m.within_safe_margin, "OK", "Over 60%");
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
        let bounty = self.arkhai.sell_bounty_cents;
        let set_gpu = |t: &mut Self, gpu, cx: &mut Cx| {
            t.arkhai.sell_gpu = gpu;
            cx.notify();
        };
        let set_hours = |t: &mut Self, hrs, cx: &mut Cx| {
            t.arkhai.sell_hours = hrs;
            cx.notify();
        };
        let set_bounty = |t: &mut Self, amount, cx: &mut Cx| {
            t.arkhai.sell_bounty_cents = amount;
            cx.notify();
        };
        let o_acts = row_wrap()
            .child(self.panel_choices("arkhai-sell-gpu", &gpus, gpu, set_gpu, cx))
            .child(self.panel_choices("arkhai-sell-hrs", hours, hrs, set_hours, cx));
        let m_acts = row_wrap()
            .child(self.panel_choices("arkhai-bounty", bounties, bounty, set_bounty, cx))
            .child(quiet_value(m_val, cx));
        let (rn, tn, ch) = (
            format_usd_cents(rate),
            format_usd_cents(tot),
            end_truncate(&cap_hex, 22),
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
            row_sub("SCM Offer & Escrow Calculator", calc_s, o_acts, cx),
            row_sub(
                "Bounty Compute Margin Guardrail (<= 60%)",
                m_sub,
                m_acts,
                cx,
            ),
            action_row("Stage Deal From Offer Terms", sd, sb, st_cb, cx),
        ];
        grouped_rows("arkhai-sell-group", rows, cx).into_any_element()
    }

    fn render_arkhai_agents_tab(
        &self,
        snap: &ArkhaiSnapshot,
        s: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        let tn = human_plural(arkhai_mcp_tool_definitions().len(), "tool", "tools");
        let ts = format!(
            "{tn} defined · Callable: {}",
            snap.action_graph.available_agent_tools.join(", ")
        );
        let pend = format!("{} pending", snap.pending_proposal_count);
        let mut rows = vec![kv_sub("Arkhai MCP Tools & Action Graph", ts, pend, cx)];
        for blk in &snap.action_graph.blocked_agent_tools {
            let t = format!("Blocked Tool · {}", blk.code);
            let d = format!("{} Next: {}", blk.summary, blk.human_action);
            rows.push(kv_sub(t, d, "Gated", cx));
        }
        if snap.proposals.is_empty() {
            let d = "Agents can propose deals via cloak_arkhai_propose_deal; owner approval always required.";
            rows.push(kv_sub("No Agent Deal Proposals", d, "0 proposals", cx));
        }
        for (ix, prop) in snap.proposals.iter().enumerate() {
            let mcp = pick(prop.is_remote, "Remote MCP", "Local MCP");
            let amt = format_usd_cents(prop.terms.total_cents);
            let (rat, dl) = (
                end_truncate(&prop.rationale, 48),
                end_truncate(&prop.terms.reclaim_deadline_utc, 20),
            );
            let sub = format!(
                "From {} ({mcp}) · {amt} · {rat} · deadline {dl}",
                prop.caller_label
            );
            let right = match prop.status {
                ArkhaiProposalStatus::Approved => quiet_value("Approved", cx).into_any_element(),
                ArkhaiProposalStatus::Rejected => quiet_value("Rejected", cx).into_any_element(),
                ArkhaiProposalStatus::PendingOwnerApproval => {
                    let (proposal, id) = (prop.clone(), prop.proposal_id.clone());
                    let review = cx
                        .listener(move |t, _, _, cx| t.open_arkhai_proposal_drawer(&proposal, cx));
                    let reject = cx.listener(move |t, _, _, cx| t.reject_arkhai_proposal(&id, cx));
                    let review_id = format!("arkhai-prop-review-{ix}");
                    let reject_id = format!("arkhai-prop-reject-{ix}");
                    btn_pair(
                        btn(
                            review_id,
                            "Review & Approve",
                            Btn::Primary,
                            s.locked,
                            review,
                        ),
                        btn(reject_id, "Reject", Btn::Ghost, s.locked, reject),
                    )
                    .into_any_element()
                }
            };
            rows.push(row_sub(deal_title(&prop.terms), sub, right, cx));
        }
        grouped_rows("arkhai-agents-group", rows, cx).into_any_element()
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
        let top = panel_header(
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
        let tor_l = pick(prof.via_tor, "Route: Tor", "Route: Direct HTTPS");
        let zp = "$0 Local Egress Preview";
        let mut bar = refresh_bar("pearl-refresh-local", Self::load_pearl_state, cx)
            .child(self.panel_choices(
                "pearl-res",
                &res_o,
                prof.residency,
                Self::set_pearl_residency,
                cx,
            ))
            .child(v_toggle(
                "pearl-tor-toggle",
                tor_l,
                prof.via_tor,
                Self::toggle_pearl_via_tor,
                cx,
            ))
            .child(v_primary(
                "pearl-zero-egress-preview",
                zp,
                false,
                Self::run_pearl_zero_dollar_egress_preview,
                cx,
            ));
        #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
        {
            let cb = cx.listener(|t, _, _, cx| t.record_pearl_preview_usage(250_000, cx));
            bar = bar.child(btn(
                "pearl-add-preview-usage",
                "+$0.25 Durable Receipt",
                Btn::Ghost,
                s.locked,
                cb,
            ));
        }
        bar = bar.child(v_btn(
            "pearl-reset-session",
            "Reset Session",
            Btn::Ghost,
            s.locked || ro.spend.session_settled_micro_usd == 0,
            Self::reset_pearl_session_spend,
            cx,
        ));
        let clr_l = "Clear UI Receipts (Keeps Spend)";
        bar = bar.child(v_btn(
            "pearl-clear-ui-receipts",
            clr_l,
            Btn::Ghost,
            s.locked || rcpts == 0,
            Self::clear_pearl_ui_receipts,
            cx,
        ));
        let agents = PEARL_CODING_AGENTS.iter().map(|&(id, label, detail)| {
            let Some(tool) = ro.detected_tools.iter().find(|t| t.id == id) else {
                return kv_sub(label, detail, "Not detected", cx);
            };
            let status = pick(tool.wired, "Wired", "Installed");
            kv_sub(label, format!("{detail} · {}", tool.path), status, cx)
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
        let cap = format_usd_micros(prof.daily_spend_cap_micro_usd);
        let sp_s = format!(
            "{} · Cap {cap} · {} settled turns",
            ro.spend.utc_day, ro.spend.daily_spend.settled_turns
        );
        let k_s = pick(ro.has_api_key, "API key stored", "No API key");
        let f_s = pick(ro.state_file_exists, "pearl_state.json", "Defaults only");
        let sp_v = format_usd_micros(ro.spend.effective_today_micro_usd);
        let catalog = human_plural(models, "model", "models");
        let details = format!("{k_s} · {f_s} · {catalog}");
        let session_cap = if prof.session_spend_cap_micro_usd > 0 {
            format!(
                "Cap {}",
                format_usd_micros(prof.session_spend_cap_micro_usd)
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
        let m = [
            ("UTC Daily Spend", sp_v, sp_s),
            (
                "Session Spend",
                format_usd_micros(ro.spend.session_effective_micro_usd),
                session_cap,
            ),
            count_metric("Displayed Receipts", rcpts, details),
            ("Residency", prof.residency.label().into(), ep),
            ("Telemetry", verified, tel_sub),
        ];
        top.child(notice_banner(tone, rh, rn, cx))
            .when(prof.via_tor && !s.tor_available, |el| {
                el.child(notice_banner(
                    NoticeTone::SecurityOrange,
                    "Pearl Tor routing is enabled while Tor is stopped.",
                    Some(
                        "Start Tor before sending Pearl requests, or switch to Direct HTTPS."
                            .into(),
                    ),
                    cx,
                ))
            })
            .child(metrics_rows(m, cx))
            .child(bar)
            .child(grouped_rows("pearl-agents-group", agents, cx))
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
