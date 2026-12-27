//! Domain-specific detail panels plugged into `WorkWorkbenchShell` for all Local Work tabs,
//! wired directly to `cloak_core` registries, posture checks, and side-effect-free disk reads.

use super::darkbloom::is_apple_silicon_host;
use super::schema::{LiveLoadState, PlatformSupportKind, WORK_TAB_SPECS, WorkTabId};
use super::state::{Cx, WorkWorkbenchView};
use crate::state::{AppSession, gallery};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    Btn, Format, GalleryGrid, MetricStrip, NoticeTone, PostureBanner, Row, StatusPill, UiSurface,
};
use gpui_kit::component::{h_flex, v_flex};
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
            #[cfg(feature = "pack-work-markets")]
            T::Taskmarket => self.render_taskmarket_panel(s, cx).into_any_element(),
            #[cfg(feature = "pack-work-markets")]
            T::Poidh => self.render_poidh_panel_view(s, cx).into_any_element(),
            #[cfg(feature = "pack-work-markets")]
            T::Arkhai => self.render_arkhai_panel(s, cx).into_any_element(),
            #[cfg(feature = "pack-work-markets")]
            T::Yukon => self.render_yukon_panel(cx).into_any_element(),
            T::Bio => self.render_bio_workbench(s, cx).into_any_element(),
            #[cfg(feature = "pack-work-markets")]
            T::Imd => self.render_imd_panel(s, cx).into_any_element(),
            #[cfg(feature = "pack-work-markets")]
            T::Visa => self.render_visa_panel(s, cx).into_any_element(),
            #[cfg(not(feature = "pack-work-markets"))]
            T::Taskmarket | T::Poidh | T::Arkhai | T::Yukon | T::Imd | T::Visa => {
                let tab = self.active_tab.spec();
                let id = format!("{}-pack-disabled", tab.slug);
                UiSurface::col()
                    .id(id.clone())
                    .child(
                        cloak_ui_kit::EmptyState::new(
                            format!("{id}-empty"),
                            format!("{} isn’t included in this build", tab.label),
                            "Choose a version of Cloak with Work Markets.",
                        )
                        .render(cx),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_overview_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let caps = self.service.platform_capabilities();
        let mac_host = is_apple_silicon_host(&caps);
        let pend: usize = if s.locked {
            0
        } else {
            WorkTabId::ALL
                .iter()
                .map(|&t| self.pending_reconcile_count(t, cx))
                .sum()
        };
        let integrations = WORK_TAB_SPECS
            .iter()
            .filter(|x| x.id != WorkTabId::Overview);
        let total = integrations.clone().count() + 1;
        let pins = self.shell.pinned_sphere_apps(cx);
        let query = self.filter_query.trim().to_lowercase();
        let mut cards: Vec<_> = integrations
            .filter_map(|sp| {
                let hay = [
                    sp.label,
                    sp.slug,
                    sp.subtitle,
                    sp.category.label(),
                    sp.mcp_domain,
                ];
                if !query.is_empty() && !hay.iter().any(|f| f.to_lowercase().contains(&query)) {
                    return None;
                }
                let key = if sp.id == WorkTabId::Arkhai && pins.contains("work.arkhai scm") {
                    "work.arkhai scm".to_owned()
                } else {
                    format!("work.{}", sp.slug)
                };
                Some((sp, key))
            })
            .collect();
        cards.sort_by_key(|(_, key)| !pins.contains(key));
        let show_account =
            "coinbase for agents payments x402 limits spot trades money account".contains(&query);
        let pin_key = "private.coinbase";
        let position = if pins.contains(pin_key) {
            0
        } else {
            cards.iter().take_while(|(_, k)| pins.contains(k)).count()
        };
        let shown = cards.len() + usize::from(show_account);
        let mut quick = GalleryGrid {
            id: "work-quick-launch",
            min: 220.,
            max: 420.,
            gap: 12.,
            cards: cards
                .into_iter()
                .map(|(sp, key)| {
                    let tgt = sp.id;
                    let tab_pend = if s.locked {
                        0
                    } else {
                        self.pending_reconcile_count(tgt, cx)
                    };
                    let is_live = self.is_work_tab_live_running(tgt, s, cx);
                    let shell = self.shell.clone();
                    let (card, actions) = gallery::card(
                        UiSurface::card(format!("work-card-{}", sp.slug), cx),
                        move |key, cx| shell.toggle_sphere_pin(key, cx),
                        (&pins, key),
                        sp.label,
                        (format!("work-quick-{}", sp.slug), "Open"),
                        cx,
                        move |this, w, cx| this.select_tab(tgt, w, cx),
                    );
                    let status = if tab_pend > 0 {
                        StatusPill::label(
                            format!("{tab_pend} pending"),
                            NoticeTone::SecurityOrange,
                            cx,
                        )
                        .into_any_element()
                    } else if is_live {
                        StatusPill::label("Running", NoticeTone::LiveGreen, cx).into_any_element()
                    } else if sp.support == PlatformSupportKind::MacOsAppleSiliconHostOnly
                        && !mac_host
                    {
                        UiSurface::quiet("macOS only", cx).into_any_element()
                    } else {
                        div().into_any_element()
                    };
                    card.child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .min_w_0()
                            .child(super::shell::work_tab_mark(tgt, 56., cx))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(UiSurface::heading_sm(sp.label).truncate())
                                    .child(UiSurface::quiet(sp.category.label(), cx)),
                            ),
                    )
                    .child(UiSurface::quiet(sp.subtitle, cx))
                    .child(
                        UiSurface::bar()
                            .mt_auto()
                            .justify_between()
                            .gap_2()
                            .child(status)
                            .child(
                                actions
                                    .justify_end()
                                    .children(tgt.value_card().map(|c| c.info_button())),
                            ),
                    )
                })
                .collect(),
        };
        if show_account {
            let shell = self.shell.clone();
            let (card, actions) = gallery::card(
                UiSurface::card("work-card-coinbase", cx),
                move |key, cx| shell.toggle_sphere_pin(key, cx),
                (&pins, pin_key.to_owned()),
                "Coinbase for Agents",
                ("work-quick-coinbase".to_owned(), "Open in Money"),
                cx,
                |this, w, cx| {
                    this.shell.navigate_with_return(
                        "Work",
                        CloakDestination::work(WorkSubRoute::Overview),
                        CloakDestination::PrivateFunds {
                            sub: PrivateFundsSubRoute::Coinbase,
                        },
                        w,
                        cx,
                    )
                },
            );
            let heading = h_flex()
                .gap_3()
                .items_center()
                .min_w_0()
                .child(crate::spheres::private_funds::coinbase_mark(48.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(UiSurface::heading_sm("Coinbase for Agents"))
                        .child(UiSurface::quiet("Money · Accounts", cx)),
                );
            let detail = "Check spending limits and review x402 payments or spot trades your agents propose.";
            quick.cards.insert(
                position,
                card.child(heading)
                    .child(UiSurface::quiet(detail, cx))
                    .child(actions.mt_auto().justify_end()),
            );
        }
        let title = if query.is_empty() {
            "Work & Earn".to_owned()
        } else {
            format!("Work & Earn · {shown} of {total}")
        };
        let gallery = UiSurface::col()
            .child(UiSurface::section_header(title, None, cx))
            .when(shown == 0, |el| {
                el.child(UiSurface::quiet(
                    "No matching integrations. Try a name or category.",
                    cx,
                ))
            })
            .when(shown > 0, |el| el.child(quick));

        let mut activity = Vec::new();
        if pend > 0 {
            activity.push(count_metric(
                "Needs Review",
                pend,
                Format::plural(pend, "pending item", "pending items"),
            ));
        }
        let heatmap = self.render_overview_heatmap(s, cx);
        UiSurface::col()
            .child(gallery)
            .when(!activity.is_empty(), |col| {
                col.child(MetricStrip::tuples(activity, cx))
            })
            .children(heatmap)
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
                    "Inspect read-only Malibu details and local status.",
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

    #[cfg(feature = "pack-work-markets")]
    fn render_taskmarket_panel(&self, s: &AppSession, cx: &mut Cx) -> impl IntoElement {
        panel_header(
            "Find a task",
            "Search or paste a task link. Local drafts exclude personal context.",
            cx,
        )
        .child(self.render_taskmarket_panel_body(s, cx))
    }
}
