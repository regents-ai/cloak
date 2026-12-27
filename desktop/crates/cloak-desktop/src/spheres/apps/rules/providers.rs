//! Connected Apps borrows Cloud's catalog. Only choosing a route changes routing.
use super::*;
use crate::spheres::cloud::{CloudProviderKey, cloud_provider_display_label, cloud_provider_mark};
use cloak_ui_kit::{BrandMark, SearchInput, ThemeTokens};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{Sizable as _, button::ButtonVariants as _};

fn method_label(route: DoorRoute) -> &'static str {
    match route {
        DoorRoute::Tempo => "Tempo",
        DoorRoute::BoundlessX402 => "Base x402",
        DoorRoute::BoundlessKey => "API key",
        DoorRoute::OrbioIncognito => "Incognito",
        DoorRoute::OrbioGateway => "Gateway",
        DoorRoute::OpenGradientPrivate => "Private",
        DoorRoute::OpenGradientVerified => "Verified",
        _ => cloud_route_short_label(route),
    }
}

impl WorkspaceWindow {
    pub(crate) fn tray_panel_state(
        cloud: &CloudAgentRoutingSnapshot,
        incognito: bool,
        positions: &[wallet_clear_sign_core::Position],
    ) -> cloak_platform::TrayPanelState {
        use crate::spheres::cloud::cloud_provider_logo;
        use cloak_desktop_service::domains::types::CloudRailBalancesSnapshot;
        use cloak_platform::{TrayPanelState, TrayRoute};
        use cloak_ui_kit::CloakAssets;

        let current = CloudProviderKey::ALL
            .iter()
            .copied()
            .find(|key| key.door_routes().contains(&cloud.selected_route))
            .filter(|_| cloud.security_profile.allows_route(cloud.selected_route));
        let provider_logo = current.and_then(cloud_provider_logo).and_then(|logo| {
            let std::borrow::Cow::Borrowed(bytes) =
                CloakAssets.load(logo.asset_path(true)).ok()??
            else {
                return None;
            };
            Some((bytes, logo.is_template()))
        });
        let methods = current.map_or(&[][..], |key| key.door_routes());
        let routes = ALL_CLOUD_ROUTES
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, route)| cloud.security_profile.allows_route(*route))
            .map(|(id, route)| TrayRoute {
                id,
                title: cloud_route_short_label(route),
                selected: route == cloud.selected_route,
                method: (methods.len() > 1 && methods.contains(&route))
                    .then(|| method_label(route)),
            })
            .collect();
        TrayPanelState {
            incognito,
            routed_apps: cloud.routed_agent_count,
            routes,
            provider_logo,
            daily_presets: CAP_PRESETS,
            cloud_balance: if cloud.offline || cloud.security_profile == SecurityProfile::LocalOnly
            {
                None
            } else {
                CloudRailBalancesSnapshot::public_wallet_total(positions).map(Format::usd_micros)
            },
        }
    }

    fn choose_app_route(&mut self, route: DoorRoute, cx: &mut Context<Self>) {
        let result = self
            .service
            .cloud_routing_select_route(route)
            .map(|snapshot| {
                self.update_apps_ui(cx, |ui| ui.quick_connect_methods = None);
                format!("Selected {} for coding agents.", snapshot.route_label)
            });
        self.finish_cloud_op(NoticeTone::InfoBlue, result, true, cx);
    }

    pub(super) fn quick_provider_gallery(
        &self,
        ui: &AppsUiState,
        route: DoorRoute,
        stamp: AppsPostureStamp,
        can_mutate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let all = ui.quick_connect_show_all_providers;
        let disabled = !can_mutate || stamp.offline;
        let current = CloudProviderKey::ALL
            .iter()
            .copied()
            .find(|p| p.door_routes().contains(&route));
        let options = ui
            .quick_connect_methods
            .unwrap_or(current)
            .filter(|p| p.door_routes().len() > 1);
        let mut body = v_flex().min_w_0().gap_2().px_3().py_2p5();
        let toggle = Btn::symbol(
            "qc-toggle-all-providers-btn",
            Format::pick(all, "Fewer providers", "All providers"),
            if all {
                LucideIcon::ChevronUp
            } else {
                LucideIcon::LayoutGrid
            },
            cx.listener(move |t, _, _, cx| {
                t.update_apps_ui(cx, |st| {
                    st.quick_connect_show_all_providers = !all;
                    st.quick_connect_methods = None;
                })
            }),
        )
        .aria_expanded(all);
        let name = cloud_route_short_label(route);
        let heading = UiSurface::row_wrap()
            .gap_2()
            .child(div().text_sm().font_medium().child(name))
            .when_some(CloudSubRoute::from_alias(route.as_str()), |row, sub| {
                row.child(Btn::symbol(
                    "qc-open-provider-settings-btn",
                    format!("Configure {name}"),
                    LucideIcon::Settings,
                    cx.listener(move |t, _, w, cx| {
                        t.navigate_destination(CloakDestination::Cloud { sub }, w, cx);
                    }),
                ))
            })
            .child(toggle);
        body = body.child(heading);
        let mut query = String::new();
        if all {
            let (input, field) = SearchInput::keyed(
                "qc-provider-search",
                "Search providers",
                stamp.service_generation,
                window,
                cx,
            );
            query = input.read(cx).value().trim().to_ascii_lowercase();
            body = body.child(field);
        }
        let mut providers = Vec::new();
        let routes = if all {
            ALL_CLOUD_ROUTES
        } else {
            TRAY_CYCLE_CLOUD_ROUTES
        };
        for &r in routes.iter().chain([route].iter()) {
            if let Some(&key) = CloudProviderKey::ALL
                .iter()
                .find(|p| p.door_routes().contains(&r))
                && !providers.contains(&key)
                && (query.is_empty()
                    || cloud_provider_display_label(key)
                        .to_ascii_lowercase()
                        .contains(&query)
                    || key.door_routes().iter().any(|&m| {
                        cloud_route_short_label(m)
                            .to_ascii_lowercase()
                            .contains(&query)
                    }))
            {
                providers.push(key);
            }
        }
        let colors = ThemeTokens::of(cx);
        let mut logos = UiSurface::row_wrap().gap_1p5();
        if providers.is_empty() {
            logos = logos.child(UiSurface::quiet("No matching providers", cx));
        }
        for key in &providers {
            let key = *key;
            let active = current == Some(key);
            let grouped = key.door_routes().len() > 1;
            let expanded = options == Some(key);
            let label = cloud_provider_display_label(key);
            let id = if grouped {
                format!("qc-group-{}", key.id())
            } else {
                format!("qc-provider-{}", key.door_routes()[0].as_str())
            };
            let logo =
                Btn::interactive(
                    id,
                    cx.listener(move |t, _, _, cx| {
                        if grouped {
                            t.update_apps_ui(cx, |st| {
                                st.quick_connect_methods = Some((!expanded).then_some(key))
                            });
                        } else if !active {
                            t.choose_app_route(key.door_routes()[0], cx);
                        }
                    }),
                )
                .ghost()
                .small()
                .h(px(38.))
                .when(!all, |b| b.w(px(43.)))
                .px_2()
                .rounded(px(10.))
                .accessibility_label(label)
                .aria_selected(active)
                .when(grouped, |b| b.aria_expanded(expanded))
                .disabled(disabled)
                .tooltip(label)
                .border_1()
                .border_color(if active {
                    colors.accent
                } else {
                    colors.accent.opacity(0.)
                })
                .when(active || expanded, |b| b.bg(colors.accent.opacity(0.09)))
                .child(cloud_provider_mark(key, 21., cx))
                .when(all, |b| b.child(div().text_xs().pr_1().child(label)))
                .when(active, |b| {
                    b.child(
                        div().absolute().bottom(px(2.)).right(px(2.)).child(
                            BrandMark::icon(LucideIcon::Check, 10.).text_color(colors.accent),
                        ),
                    )
                });
            logos = logos.child(logo);
        }
        body.child(logos)
            .when_some(options.filter(|k| providers.contains(k)), |body, key| {
                let methods = UiSurface::row_wrap()
                    .gap_1p5()
                    .when(Some(key) != current, |r| {
                        r.child(UiSurface::quiet(cloud_provider_display_label(key), cx))
                    })
                    .children(key.door_routes().iter().copied().map(|r| {
                        let label = method_label(r);
                        Btn::choice(
                            format!("qc-provider-{}", r.as_str()),
                            label,
                            r == route,
                            cx.listener(move |t, _, _, cx| t.choose_app_route(r, cx)),
                        )
                        .accessibility_label(cloud_route_short_label(r))
                        .disabled(disabled)
                    }));
                body.child(methods)
            })
    }
}
