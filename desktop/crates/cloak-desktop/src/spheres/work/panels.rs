//! Domain-specific detail panels plugged into `WorkWorkbenchShell` for all 12 Local Work tabs,
//! wired directly to `cloak_core` registries, posture checks, and side-effect-free disk reads.

use super::darkbloom::is_apple_silicon_host;
use super::schema::{LiveLoadState, PlatformSupportKind, WORK_TAB_SPECS, WorkTabId};
use super::state::{Cx, WorkWorkbenchView};
use crate::state::{AppSession, gallery};
use cloak_ui_kit::{
    Btn, Format, GalleryGrid, MetricStrip, NoticeTone, PostureBanner, Row, UiSurface,
};
use gpui_kit::component::h_flex;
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

impl WorkWorkbenchView {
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
