//! Schema-driven Cloud & Credits sphere renderer:
//! Overview (`wallets`), provider groups resolved by stable route ID, Cloud Activity ledger,
//! per-window `on_window_closed` eviction, and unconditional `LocalOnly`/`Offline`/Tor teardown.

mod abliterated_providers;
mod blackthorn;
mod boundless;
pub(crate) use boundless::BoundlessUi;
mod break_ui;
mod detail;
mod fireworks;
mod models;
mod openrouter_credits;
pub(crate) use openrouter_credits::OpenRouterCreditsUi;
mod overview;
#[cfg(feature = "pack-work-markets")]
mod pearl;
#[cfg(feature = "pack-work-markets")]
pub(crate) use pearl::PearlUi;
mod schema;
mod state;
mod traces;
mod zkapi;

pub(super) use self::schema::CloudProviderKey;
use self::schema::{CloudTab, build_provider_schemas, visible_cloud_tabs};
pub(super) use self::state::LiveProviderModel;
use self::state::{CloudSphereGlobal, CloudUiState};
use crate::spheres::settings::cloud_settings_anchor;
use crate::workspace::WorkspaceWindow;
use cloak_core::provider_registry::ProviderRegistry;
use cloak_core::security_profile::SecurityProfile;
use cloak_platform::chrome::{CloakDestination, CloudSubRoute};
use cloak_ui_kit::{
    BrandLogo, BrandMark, BreakUiHarness, BreakUiMode, Btn, Format, LucideIcon, NoticeTone,
    PostureBanner, PrivacyBadgeTone, StatusPill, ThemeTokens, UiSurface, WindowStore,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) const fn cloud_provider_display_label(key: CloudProviderKey) -> &'static str {
    match key {
        CloudProviderKey::Zkapi => "Anon Inference",
        _ => key.short_label(),
    }
}

pub(super) const fn provider_sub_route(key: CloudProviderKey) -> CloudSubRoute {
    cloud_sub_route_for_tab(CloudTab::Provider(key))
}

const fn cloud_sub_route_for_tab(tab: CloudTab) -> CloudSubRoute {
    match tab {
        CloudTab::Overview => CloudSubRoute::Overview,
        CloudTab::Wallets => CloudSubRoute::Wallets,
        CloudTab::Activity => CloudSubRoute::Activity,
        CloudTab::Provider(key) => match key {
            CloudProviderKey::Zkapi => CloudSubRoute::ZkApi,
            CloudProviderKey::Near => CloudSubRoute::Near,
            CloudProviderKey::Phala => CloudSubRoute::Phala,
            CloudProviderKey::Orbio => CloudSubRoute::Orbio,
            CloudProviderKey::OpenGradient => CloudSubRoute::OpenGradient,
            CloudProviderKey::Venice => CloudSubRoute::Venice,
            CloudProviderKey::Surplus => CloudSubRoute::Surplus,
            CloudProviderKey::Pearl => CloudSubRoute::Pearl,
            CloudProviderKey::Boundless => CloudSubRoute::Boundless,
            CloudProviderKey::PrimeInference => CloudSubRoute::Prime,
            CloudProviderKey::OpenRouter => CloudSubRoute::OpenRouter,
            CloudProviderKey::Engy => CloudSubRoute::Engy,
            CloudProviderKey::DeepInfra => CloudSubRoute::DeepInfra,
            CloudProviderKey::AkashMl => CloudSubRoute::AkashMl,
            CloudProviderKey::Dolphin => CloudSubRoute::Dolphin,
            CloudProviderKey::Fireworks => CloudSubRoute::Fireworks,
            CloudProviderKey::Lutheos => CloudSubRoute::Lutheos,
            CloudProviderKey::Morph => CloudSubRoute::Morph,
            CloudProviderKey::Fluence => CloudSubRoute::Fluence,
            CloudProviderKey::OffRouter => CloudSubRoute::OffRouter,
            CloudProviderKey::Malibu => CloudSubRoute::Malibu,
            CloudProviderKey::Antseed => CloudSubRoute::Antseed,
            CloudProviderKey::Chutes => CloudSubRoute::Chutes,
            CloudProviderKey::Blackthorn => CloudSubRoute::Blackthorn,
            CloudProviderKey::Gray => CloudSubRoute::Gray,
        },
    }
}

pub(super) fn gray_brand_mark(size_px: f32, cx: &App) -> AnyElement {
    let mark = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="36 36 108 108"><path d="{}"/></svg>"#,
        cloak_core::GRAY_BRAND_MARK_SVG_PATH
    );
    svg()
        .data(mark.as_bytes())
        .size(px(size_px))
        .text_color(cx.theme().foreground)
        .into_any_element()
}

pub(super) fn cloud_provider_mark(key: CloudProviderKey, size_px: f32, cx: &App) -> AnyElement {
    match cloud_provider_logo(key) {
        Some(logo) => BrandMark::logo(logo, size_px, cx.theme().is_dark()),
        None if key == CloudProviderKey::Zkapi => BrandMark::zk_api_circle(size_px, cx),
        None => gray_brand_mark(size_px, cx),
    }
}

pub(super) fn cloud_provider_logo(key: CloudProviderKey) -> Option<BrandLogo> {
    Some(match key {
        CloudProviderKey::Zkapi | CloudProviderKey::Gray => return None,
        CloudProviderKey::Near => BrandLogo::Near,
        CloudProviderKey::Phala => BrandLogo::Phala,
        CloudProviderKey::Orbio => BrandLogo::Orbio,
        CloudProviderKey::OpenGradient => BrandLogo::OpenGradient,
        CloudProviderKey::Venice => BrandLogo::Venice,
        CloudProviderKey::Surplus => BrandLogo::Surplus,
        CloudProviderKey::Pearl => BrandLogo::Pearl,
        CloudProviderKey::Boundless => BrandLogo::Boundless,
        CloudProviderKey::PrimeInference => BrandLogo::Prime,
        CloudProviderKey::OpenRouter => BrandLogo::OpenRouter,
        CloudProviderKey::Engy => BrandLogo::Engy,
        CloudProviderKey::DeepInfra => BrandLogo::DeepInfra,
        CloudProviderKey::AkashMl => BrandLogo::AkashMl,
        CloudProviderKey::Dolphin => BrandLogo::Dolphin,
        CloudProviderKey::Fireworks => BrandLogo::Fireworks,
        CloudProviderKey::Lutheos => BrandLogo::Lutheos,
        CloudProviderKey::Morph => BrandLogo::Morph,
        CloudProviderKey::Fluence => BrandLogo::Fluence,
        CloudProviderKey::OffRouter => BrandLogo::OffRouter,
        CloudProviderKey::Malibu => BrandLogo::Malibu,
        CloudProviderKey::Antseed => BrandLogo::Antseed,
        CloudProviderKey::Chutes => BrandLogo::Chutes,
        CloudProviderKey::Blackthorn => BrandLogo::Blackthorn,
    })
}

pub(super) const CLOUD_PROVIDER_TIERS: &[(&str, PrivacyBadgeTone, &str, &[CloudProviderKey])] = {
    use CloudProviderKey::*;
    &[
        (
            "Anonymous Network",
            PrivacyBadgeTone::AnonymousTor,
            "One-time tickets · Tor",
            &[Zkapi],
        ),
        (
            "Encrypted & Attested",
            PrivacyBadgeTone::LocalOnly,
            "TEE · E2EE",
            &[Near, Phala, Orbio, Blackthorn],
        ),
        (
            "Zero-Retention",
            PrivacyBadgeTone::PrivateCloud,
            "ZDR",
            &[Venice, Surplus, Fireworks, Lutheos, Fluence],
        ),
        (
            "Oblivious Forwarding",
            PrivacyBadgeTone::PrivateCloud,
            "OHTTP relay",
            &[OpenGradient],
        ),
        (
            "Direct & Gateway",
            PrivacyBadgeTone::Neutral,
            "Retention varies",
            &[
                Boundless,
                Pearl,
                Morph,
                Dolphin,
                Engy,
                OpenRouter,
                OffRouter,
                Gray,
                PrimeInference,
                DeepInfra,
                Chutes,
                AkashMl,
                Malibu,
                Antseed,
            ],
        ),
    ]
};

pub(super) fn live_models_for_provider(
    window_id: &str,
    key: CloudProviderKey,
    session: &crate::state::AppSession,
    cx: &App,
) -> std::sync::Arc<[LiveProviderModel]> {
    let profile = session.security_profile;
    let offline = session.offline_session_enforced;
    if session.locked || offline || profile == SecurityProfile::LocalOnly {
        return Default::default();
    }
    let Some(ui) = cx
        .try_global::<CloudSphereGlobal>()
        .and_then(|g| g.0.windows.get(window_id))
    else {
        return Default::default();
    };
    let stamp = ui.live_stamp(
        session.policy_epoch,
        session.service_generation,
        profile,
        offline,
        session.tor_available,
    );
    ui.provider_health
        .get(&key)
        .filter(|r| r.ok && r.stamp == stamp)
        .map(|r| r.live_models.clone())
        .unwrap_or_default()
}

impl WorkspaceWindow {
    pub(super) fn update_cloud_ui(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut state::CloudUiState),
    ) {
        f(cx.default_global::<CloudSphereGlobal>()
            .entry_mut(&self.window_id));
        cx.notify();
    }

    pub fn apply_cloud_sub_route(
        &self,
        sub: Option<&str>,
        item_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.update_cloud_ui(cx, |st| st.apply_sub_route(sub, item_id));
        self.sync_selected_pearl_profile(cx);
    }

    fn sync_selected_pearl_profile(&self, cx: &mut App) {
        if !self.session.read(cx).locked
            && self.cloud_ui(cx).is_some_and(|ui| {
                ui.hydrated_from_config
                    && ui.active_tab == CloudTab::Provider(CloudProviderKey::Pearl)
            })
        {
            CloudSphereGlobal::sync_pearl_from_disk(&self.window_id, &self.service.data_dir(), cx);
        }
    }

    fn take_cloud_route(&self, cx: &mut App) -> Option<&'static str> {
        match crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |dest| {
            matches!(dest, CloakDestination::Cloud { .. })
        })? {
            CloakDestination::Cloud { sub } => Some(sub.canonical_slug()),
            _ => None,
        }
    }

    pub(crate) fn sync_cloud_from_router(&self, cx: &mut Context<Self>) -> bool {
        let Some(sub) = self.take_cloud_route(cx) else {
            return false;
        };
        self.apply_cloud_sub_route(Some(sub), None, cx);
        true
    }

    fn cloud_ui<'a>(&self, cx: &'a App) -> Option<&'a CloudUiState> {
        let global = cx.try_global::<CloudSphereGlobal>()?;
        global.0.windows.get(&self.window_id)
    }

    pub(crate) fn current_cloud_destination(&self, cx: &App) -> CloakDestination {
        let sub = self.cloud_ui(cx).map_or(CloudSubRoute::Overview, |ui| {
            if ui.active_tab == CloudTab::Provider(CloudProviderKey::Pearl)
                || (ui.active_tab == CloudTab::Overview && ui.pearl_section != CloudSubRoute::Pearl)
            {
                ui.pearl_section
            } else {
                cloud_sub_route_for_tab(ui.active_tab)
            }
        });
        CloakDestination::Cloud { sub }
    }

    pub(super) fn select_cloud_tab(&mut self, tab: CloudTab, cx: &mut Context<Self>) {
        let prev = self.current_cloud_destination(cx);
        self.update_cloud_ui(cx, |ui| {
            let tab_changed = ui.active_tab != tab;
            if tab_changed || !matches!(tab, CloudTab::Provider(_)) {
                ui.selected_item_id = None;
            }
            if tab_changed {
                ui.wallet_center.reset();
                ui.clear_idle_wallet_setup();
            }
            ui.pearl_section = CloudSubRoute::Pearl;
            ui.active_tab = tab;
            ui.providers_menu_open = false;
            ui.status_notice = None;
        });
        let next = self.current_cloud_destination(cx);
        if prev != next {
            self.record_sub_navigation(prev, next, cx);
        }
        self.sync_selected_pearl_profile(cx);
    }

    pub(crate) fn close_cloud_providers_menu(&self, cx: &mut Context<Self>) -> bool {
        let open = self.cloud_ui(cx).is_some_and(|ui| ui.providers_menu_open);
        if open {
            self.update_cloud_ui(cx, |ui| ui.providers_menu_open = false);
        }
        open
    }

    pub(crate) fn render_cloud_sphere(
        &self,
        tor_ready: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let session = self.session.read(cx);
        let shown = crate::state::SessionPosture::from_session(session);
        let epoch = session.policy_epoch;
        let generation = session.service_generation;
        let tor = session.tor_available;
        let offline = session.offline_session_enforced;
        let locked = session.locked;
        let profile = if offline {
            SecurityProfile::LocalOnly
        } else {
            session.security_profile
        };
        let pending_sub = self.take_cloud_route(cx);
        let live = (!locked).then(|| self.service.door_route_settings());
        let route_changed = |ui: &state::CloudUiState| {
            live.as_ref().is_some_and(|rs| {
                ui.token_tor != rs.token_tor
                    || ui.venice_pays_with_key != (rs.venice_pays == cloak_core::VenicePays::Key)
                    || ui.venice_all_tiers != rs.venice_all_tiers
            })
        };
        let (ui, stamp) = if pending_sub.is_none()
            && let Some(ui) = self.cloud_ui(cx)
            && (locked || ui.hydrated_from_config)
            && !route_changed(ui)
            && !ui.needs_reconcile(epoch, generation, profile, offline, tor)
        {
            (
                ui.clone(),
                ui.live_stamp(epoch, generation, profile, offline, tor),
            )
        } else {
            let ui = cx
                .default_global::<CloudSphereGlobal>()
                .entry_mut(&self.window_id);
            if let Some(sub) = pending_sub {
                ui.apply_sub_route(Some(sub), None);
            }
            if !ui.hydrated_from_config
                && let Some(rs) = live.as_ref()
            {
                ui.hydrate_from_route_settings(rs);
                ui.hydrate_pearl_from_disk(&self.service.data_dir());
            } else if pending_sub.is_some()
                && !locked
                && ui.active_tab == CloudTab::Provider(CloudProviderKey::Pearl)
            {
                ui.hydrate_pearl_from_disk(&self.service.data_dir());
            }
            if let Some(rs) = live.as_ref()
                && route_changed(ui)
            {
                detail::reset_cloud_transport(ui);
                ui.token_tor = rs.token_tor;
                ui.venice_pays_with_key = rs.venice_pays == cloak_core::VenicePays::Key;
                ui.venice_all_tiers = rs.venice_all_tiers;
            }
            let stamp = ui.reconcile_posture_persistent(epoch, generation, profile, offline, tor);
            (ui.clone(), stamp)
        };

        let tabs = visible_cloud_tabs(profile, offline);
        let privacy_ctx = ui.privacy_context(tor && tor_ready);
        let taxonomy = ProviderRegistry::bundled().evaluate_taxonomy(&privacy_ctx);
        let schemas = build_provider_schemas(&privacy_ctx, &taxonomy, &ui);
        let active_notice = ui
            .status_notice
            .as_ref()
            .and_then(|n| n.current(stamp))
            .map(str::to_owned);
        let win_id_evict = self.window_id.clone();
        let preview = self.break_ui_mode(cx);

        v_flex()
            .id("cloud-sphere-surface")
            .size_full()
            .min_w_0()
            .child(WindowStore::mount_hook(move |window, cx| {
                CloudSphereGlobal::ensure_window_eviction(&win_id_evict, window, cx);
            }))
            .child(Self::render_cloud_header_bar(&ui, &tabs, cx))
            .when(preview != BreakUiMode::Normal, |el| {
                el.child(div().px_4().pt_2().child(BreakUiHarness::preview_banner(
                    preview,
                    "Synthetic preview fixture data is displayed (not live account balances or spend).",
                    cx,
                )))
            })
            .when_some(active_notice, |el, note| {
                el.child(
                    div()
                        .px_4()
                        .pt_2()
                        .child(PostureBanner::new(NoticeTone::InfoBlue, note).render(cx)),
                )
            })
            .when(tabs.is_empty() && ui.active_tab != CloudTab::Wallets, |el| {
                let title = Format::pick(
                    offline,
                    "Strict Offline Session is active",
                    "Local only mode is active",
                );
                #[cfg(feature = "pack-work-markets")]
                if !locked && preview == BreakUiMode::Normal && ui.pearl_section != CloudSubRoute::Pearl {
                    return el.child(
                        UiSurface::scroll_pane(format!("saved-{}", ui.pearl_section.canonical_slug()))
                            .child(UiSurface::col().flex_shrink_0().gap_3()
                                .child(PostureBanner::new(NoticeTone::Neutral, "Pearl · Saved on this device")
                                    .body("Requests and payments are paused.").render(cx))
                                .child(self.pearl_sections(ui.pearl_section, cx))
                                .child(self.render_pearl_workbench(ui.pearl_section, cx)))
                    );
                }
                el.child(
                    UiSurface::scroll_pane("cloud-catalog-scroll")
                        .child(UiSurface::col().flex_shrink_0().gap_3()
                        .child(
                            PostureBanner::new(NoticeTone::Neutral, title)
                                .body("Browse offline. Requests and payments are paused.")
                                .action(
                                    h_flex()
                                        .gap_1p5()
                                        .flex_wrap()
                                        .when(!offline, |row| {
                                            row.child(Btn::act(
                                                "cloud-switch-private-cloud",
                                                "Switch to Normal Web",
                                                Btn::Primary,
                                                cx.listener(move |this, _, _, cx| {
                                                    let _ = this.set_security_profile_from_ui_checked(
                                                        SecurityProfile::PrivateCloud,
                                                        shown,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                        .child(Btn::act(
                                            "cloud-open-settings",
                                            "Open Settings",
                                            if offline { Btn::Primary } else { Btn::Ghost },
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_settings_at(
                                                    cloud_settings_anchor(offline),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )),
                                )
                                .render(cx),
                        )
                        .child(self.provider_gallery(&ui, &schemas, &taxonomy, stamp, None, cx))),
                )
            })
            .when(ui.active_tab == CloudTab::Wallets, |el| {
                el.child(self.render_wallet_center(&ui, cx))
            })
            .when(!tabs.is_empty() && ui.active_tab != CloudTab::Wallets, |el| {
                let pane = div().flex_1().min_h_0().w_full().min_w_0().overflow_hidden();
                el.child(if ui.active_tab == CloudTab::Activity {
                    pane.child(self.render_cloud_activity_tab(&ui, cx))
                } else if let CloudTab::Provider(key) = ui.active_tab
                    && let Some(schema) = schemas.iter().find(|schema| schema.key == key)
                {
                    pane.child(self.render_provider_detail(schema, &taxonomy, stamp, cx))
                } else {
                    pane.child(self.render_cloud_overview(&ui, &schemas, &taxonomy, stamp, cx))
                })
            })
    }

    fn render_cloud_header_bar(
        ui: &CloudUiState,
        tabs: &[CloudTab],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let tab_button = |tab, id: &'static str, icon, label: &'static str| {
            Btn::icon_choice(
                id,
                icon,
                label,
                ui.active_tab == tab,
                cx.listener(move |this, _, _, cx| this.select_cloud_tab(tab, cx)),
            )
        };
        let row = UiSurface::bar().justify_between().child(
            h_flex()
                .id("cloud-tab-strip")
                .max_w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .gap_1()
                .p(px(2.))
                .rounded(px(ThemeTokens::RADIUS_ROW))
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(tab_button(
                    CloudTab::Overview,
                    "cloud-tab-overview",
                    LucideIcon::LayoutGrid,
                    "Overview",
                ))
                .when(!tabs.is_empty(), |row| {
                    row.child(Self::cloud_provider_button(ui, None, cx))
                })
                .child(tab_button(
                    CloudTab::Wallets,
                    "cloud-tab-wallets",
                    LucideIcon::KeyRound,
                    "Wallets",
                ))
                .when(!tabs.is_empty(), |row| {
                    row.child(tab_button(
                        CloudTab::Activity,
                        "cloud-tab-activity",
                        LucideIcon::Activity,
                        "Activity",
                    ))
                }),
        );
        UiSurface::col()
            .id("cloud-sphere-tabs-header")
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(row)
            .when(!tabs.is_empty() && ui.providers_menu_open, |el| {
                el.child(Self::render_cloud_providers_menu(ui, tabs, cx))
            })
    }

    // The trigger follows the active provider. Menu buttons always show their own provider.
    fn cloud_provider_button(
        ui: &CloudUiState,
        target: Option<CloudProviderKey>,
        cx: &Context<Self>,
    ) -> Button {
        let active = match ui.active_tab {
            CloudTab::Provider(key) => Some(key),
            _ => None,
        };
        let (icon, label) = match target.or(active) {
            Some(key) => (
                cloud_provider_mark(key, 14.0, cx),
                cloud_provider_display_label(key),
            ),
            None => (
                BrandMark::icon(LucideIcon::Cloud, 13.0).into_any_element(),
                "Providers",
            ),
        };
        let (button, selected) = if let Some(key) = target {
            let button = Button::new(format!("cloud-tab-{}", key.id())).on_click(cx.listener(
                move |this, _, _, cx| this.select_cloud_tab(CloudTab::Provider(key), cx),
            ));
            (button, active == Some(key))
        } else {
            let button = Button::new("cloud-providers-menu-toggle")
                .accessibility_label(if active.is_some() {
                    format!("Provider: {label}")
                } else {
                    label.to_owned()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_cloud_ui(cx, |ui| ui.providers_menu_open = !ui.providers_menu_open);
                }));
            (button, active.is_some() || ui.providers_menu_open)
        };
        let button = button.xsmall().child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(icon)
                .child(div().text_xs().font_medium().child(label))
                .when(target.is_none(), |row| {
                    row.child(BrandMark::icon(LucideIcon::ChevronDown, 12.0))
                }),
        );
        if selected {
            let accent = cx.theme().primary;
            button.outline().custom(
                ButtonCustomVariant::new(cx)
                    .color(accent)
                    .foreground(cx.theme().foreground)
                    .hover(accent.opacity(0.22))
                    .active(accent.opacity(0.28)),
            )
        } else {
            button.ghost()
        }
    }

    fn render_cloud_providers_menu(
        ui: &CloudUiState,
        tabs: &[CloudTab],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut sections = Vec::new();
        for &(tier, tone, badge, keys) in CLOUD_PROVIDER_TIERS {
            let mut allowed = keys
                .iter()
                .copied()
                .filter(|key| tabs.contains(&CloudTab::Provider(*key)))
                .peekable();
            if allowed.peek().is_none() {
                continue;
            }
            let buttons = allowed.map(|key| Self::cloud_provider_button(ui, Some(key), cx));
            let heading = UiSurface::heading_xs(tier).text_color(cx.theme().muted_foreground);
            let header = h_flex()
                .items_center()
                .gap_2()
                .child(heading)
                .child(StatusPill::privacy(badge, tone, cx));
            sections.push(
                UiSurface::col()
                    .gap_1p5()
                    .child(header)
                    .child(h_flex().w_full().gap_1p5().flex_wrap().children(buttons)),
            );
        }

        UiSurface::card("cloud-providers-menu", cx)
            .gap_3()
            .max_h(px(360.))
            .overflow_y_scroll()
            .children(sections)
    }
}
