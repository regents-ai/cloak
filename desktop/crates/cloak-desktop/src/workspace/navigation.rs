//! The workspace sidebar and the current page share the same destination labels.
use super::*;
use crate::spheres::shared_integration::open_external_url_confirm_dialog;

struct RailItemSpec {
    id: &'static str,
    label: &'static str,
    icon: AnyElement,
    cue: Option<AnyElement>,
    selected: bool,
    compact: bool,
    layout: LayoutTier,
    badge: Option<(usize, Hsla)>,
    unread_dot: bool,
}

fn rail_item_button(
    spec: RailItemSpec,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Button {
    let tokens = ThemeTokens::of(cx);
    let icon_only = spec.layout == LayoutTier::Medium;
    let indicator = if let Some((n, color)) = spec.badge.filter(|(n, _)| *n > 0) {
        let count = if n > 99 {
            "99+".to_owned()
        } else {
            n.to_string()
        };
        Some(
            cloak_ui_kit::StatusPill::count(count, cx).when(icon_only, |d| {
                d.bg(color)
                    .text_color(cx.theme().warning_foreground)
                    .border_0()
                    .px(px(4.))
                    .py_0()
                    .text_size(px(9.))
            }),
        )
    } else {
        spec.unread_dot
            .then(|| div().size(px(7.)).rounded_full().bg(tokens.accent))
    };
    let content = h_flex()
        .relative()
        .w_full()
        .h(px(if spec.compact { 32. } else { 36. }))
        .items_center()
        .when_else(icon_only, |r| r.justify_center(), |r| r.px_2().gap_2())
        .child(
            h_flex()
                .relative()
                .w(px(22.))
                .flex_shrink_0()
                .justify_center()
                .child(spec.icon)
                .children(spec.cue),
        )
        .when(!icon_only, |r| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when_else(spec.selected, |d| d.font_semibold(), |d| d.font_medium())
                    .text_color(if spec.selected {
                        tokens.nav_active_fg
                    } else {
                        tokens.nav_muted_fg
                    })
                    .truncate()
                    .child(spec.label),
            )
        })
        .when_some(indicator, |r, dot| {
            r.child(
                dot.flex_shrink_0()
                    .when(icon_only, |d| d.absolute().top(px(3.)).right(px(2.))),
            )
        });
    Btn::interactive(spec.id, on_click)
        .ghost()
        .selected(spec.selected)
        .aria_selected(spec.selected)
        .when(spec.selected, |b| b.bg(tokens.nav_active_bg))
        .w_full()
        .h_auto()
        .p_0()
        .border_0()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .accessibility_id(spec.id)
        .accessibility_label(spec.label)
        .when(icon_only, |b| b.tooltip(spec.label))
        .child(content)
}

impl WorkspaceWindow {
    pub(crate) fn external_link(
        id: &'static str,
        label: impl Into<SharedString>,
        url: impl Into<String>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        Self::external_url_btn((id, label, id), url, disabled, cx)
    }

    /// Support distinct row IDs while preserving the confirmation dialog's stable ID.
    pub(crate) fn external_url_btn(
        (id, label, prefix): (impl Into<ElementId>, impl Into<SharedString>, &'static str),
        url: impl Into<String>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        let url = url.into();
        Btn::v_win(
            id,
            label,
            Btn::Ghost,
            disabled,
            move |this, w, cx| {
                open_external_url_confirm_dialog(
                    &this.service,
                    this.window_id.clone(),
                    prefix,
                    url.clone(),
                    w,
                    cx,
                );
            },
            cx,
        )
        .child(BrandMark::icon(LucideIcon::ExternalLink, 12.))
    }

    pub(super) fn render_sidebar(
        &self,
        door: &DoorGatewaySnapshot,
        layout: LayoutTier,
        compact: bool,
        rail_w: Pixels,
        can_fold: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        const TOP_SPHERES: [CloakSphere; 7] = [
            CloakSphere::Chat,
            CloakSphere::Local,
            CloakSphere::Cloud,
            CloakSphere::Apps,
            CloakSphere::PrivateFunds,
            CloakSphere::Work,
            CloakSphere::Regents,
        ];
        let pending = self.inbox.read(cx).pending_count();
        let sess = self.session.read(cx).clone();
        let hidden = self.settings_hidden_spheres(cx);
        let show_tips = !sess.locked && self.settings_show_agent_tooltips(cx);
        let door_port = door.bound_port.unwrap_or(door.configured_port);
        let paranoid_ep = format!("http://127.0.0.1:{door_port}/v1/cloak/paranoid/status");
        let icon_only = layout == LayoutTier::Medium;
        let dark = cx.theme().is_dark();
        let orange: Hsla = NoticeTone::SecurityOrange.border_color(cx).into();
        let purple: Hsla = rgb(if dark { 0xdb34f2 } else { 0xcb30e0 }).into();
        let (profile_lbl, profile_dot) = if door.paranoid.enabled {
            let degraded = door.paranoid.status.missing_prerequisite.is_some()
                || sess.offline_session_enforced;
            ("Paranoid", if degraded { orange } else { purple })
        } else if sess.offline_session_enforced {
            ("Offline", orange)
        } else {
            match sess.security_profile {
                SecurityProfile::LocalOnly => ("Local", cx.theme().muted_foreground),
                SecurityProfile::AnonCloud => ("Anon", purple),
                SecurityProfile::PrivateCloud => ("Normal", cx.theme().primary),
            }
        };
        let rail_color = |sel| {
            if sel {
                cx.theme().sidebar_primary
            } else {
                cx.theme().sidebar_foreground
            }
        };
        let top_items: Vec<AnyElement> = TOP_SPHERES
            .into_iter()
            .filter(|s| *s == self.active_sphere || !is_hidden_in_set(*s, &hidden))
            .map(|sphere| {
                let selected = !self.help_open && self.active_sphere == sphere;
                let id = sphere.id();
                let label = sphere.rail_label();
                rail_item_button(
                    RailItemSpec {
                        id,
                        cue: self.voice_ring(id, label, "sidebar", true, selected, cx),
                        label,
                        icon: Self::sphere_rail_icon(sphere, rail_color(selected)),
                        selected,
                        compact,
                        layout,
                        badge: (sphere == CloakSphere::Apps && pending > 0)
                            .then_some((pending, cx.theme().warning)),
                        unread_dot: sphere == CloakSphere::Chat && self.has_unread_answer,
                    },
                    cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.close_transient_popovers();
                        let is_chat_dbl = sphere == CloakSphere::Chat
                            && ev.click_count() >= 2
                            && ev.click_count().is_multiple_of(2)
                            && this.chat_is_open()
                            && !this.help_open;
                        if is_chat_dbl {
                            if !std::mem::take(&mut this.entered_chat_on_first_click) {
                                this.toggle_chat_sidebar(cx);
                            } else {
                                cx.notify();
                            }
                        } else {
                            this.entered_chat_on_first_click = sphere == CloakSphere::Chat
                                && (!this.chat_is_open() || this.help_open);
                            this.return_link = None;
                            this.select_sphere(sphere, window, cx);
                        }
                    }),
                    cx,
                )
                .into_any_element()
            })
            .collect();

        let settings_sel = !self.help_open && self.active_sphere == CloakSphere::Settings;
        let muted_fg = cx.theme().muted_foreground;
        let tokens = ThemeTokens::of(cx);
        let footer_btn = |id,
                          label,
                          icon,
                          selected,
                          act: fn(&mut Self, &mut Window, &mut Context<Self>),
                          cx: &Context<Self>| {
            rail_item_button(
                RailItemSpec {
                    id,
                    cue: self.voice_ring(id, label, "sidebar", true, selected, cx),
                    label,
                    icon,
                    selected,
                    compact,
                    layout,
                    badge: None,
                    unread_dot: false,
                },
                cx.listener(move |this, _, window, cx| act(this, window, cx)),
                cx,
            )
        };
        let help_btn = footer_btn(
            "sidebar-open-help",
            "Help",
            BrandMark::icon(LucideIcon::CircleQuestionMark, 16.)
                .text_color(rail_color(self.help_open))
                .into_any_element(),
            self.help_open,
            |this, window, cx| {
                this.open_help_guide(None, window, cx);
                this.rail_peek_open = false;
            },
            cx,
        );
        let settings_btn = footer_btn(
            CloakSphere::Settings.id(),
            "Settings",
            Self::sphere_rail_icon(CloakSphere::Settings, rail_color(settings_sel)),
            settings_sel,
            |this, window, cx| {
                this.entered_chat_on_first_click = false;
                this.select_sphere(CloakSphere::Settings, window, cx);
            },
            cx,
        );
        let profile_pill = Button::new("rail-security-profile-pill")
            .xsmall()
            .h_auto()
            .max_w_full()
            .px(px(if icon_only { 2. } else { 8. }))
            .py(px(3.))
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .accessibility_id("rail-security-profile-pill")
            .accessibility_label(format!("Security Profile: {profile_lbl}"))
            .tooltip("Connection settings")
            .custom(neutral_pill_variant(muted_fg, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_workspace_setting(SettingsAnchor::Connections, window, cx);
            }))
            .child(
                h_flex()
                    .max_w_full()
                    .gap_1()
                    .when(icon_only, |r| r.flex_col().gap_0p5())
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(profile_dot),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when_else(icon_only, |d| d.text_size(px(9.5)), |d| d.text_xs())
                            .font_medium()
                            .text_color(tokens.nav_muted_fg)
                            .child(profile_lbl),
                    ),
            );
        let profile_badge = SECURITY_PROFILE_AGENT_SPEC.badge(
            "agent-badge-security-profile",
            Some("cloak capabilities --json"),
            Some(&paranoid_ep),
            show_tips,
            cx,
        );
        v_flex()
            .id("cloak-sphere-rail")
            .w(rail_w)
            .max_w_full()
            .when(self.rail_peek_open, |r| {
                r.absolute().top_0().left_0().occlude()
            })
            .flex_shrink_0()
            .h_full()
            .px(px(if icon_only { 5. } else { 8. }))
            .pt(px(if can_fold { 0. } else { 8. }))
            .pb(px(12.))
            .gap(px(if compact { 3. } else { 4. }))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(tokens.border_subtle)
            .bg(tokens.sidebar_surface)
            .when(can_fold, |rail| {
                let toggle = Btn::symbol(
                    "rail-toggle",
                    Format::pick(icon_only, "Expand sidebar", "Collapse sidebar"),
                    if icon_only {
                        LucideIcon::PanelLeftOpen
                    } else {
                        LucideIcon::PanelLeft
                    },
                    cx.listener(|this, _, _, cx| {
                        this.rail_collapsed = !this.rail_collapsed;
                        cx.notify();
                    }),
                )
                .aria_expanded(!icon_only)
                .border_1()
                .border_color(tokens.border_subtle)
                .text_color(tokens.muted_fg);
                rail.child(
                    h_flex()
                        .h(px(44.))
                        .flex_shrink_0()
                        .items_center()
                        .when_else(
                            icon_only,
                            |r| r.justify_center(),
                            |r| {
                                r.pl_2()
                                    .gap_2()
                                    .child(BrandMark::crown(18., tokens.fg))
                                    .child(div().flex_1().font_semibold().text_sm().child("Cloak"))
                            },
                        )
                        .child(toggle),
                )
            })
            .children(top_items)
            .child(
                v_flex()
                    .mt_auto()
                    .pt_2()
                    .border_t_1()
                    .border_color(tokens.divider)
                    .gap(px(if compact { 5. } else { 8. }))
                    .items_center()
                    .child(profile_pill)
                    .children(profile_badge)
                    .child(help_btn)
                    .child(settings_btn),
            )
    }

    pub(super) fn location(&self, layout: LayoutTier, locked: bool, cx: &Context<Self>) -> Div {
        let tokens = ThemeTokens::of(cx);
        let (parent, page) = if self.help_open {
            (None, "Cloak Guide")
        } else if locked {
            (None, self.active_sphere.rail_label())
        } else if self.active_sphere == CloakSphere::Chat {
            (
                Some("Quill"),
                self.quill_page.map_or("Chat", QuillSubRoute::label),
            )
        } else {
            crate::router::destination_labels(&self.current_destination(cx))
        };
        let parent = parent.filter(|p| *p != page);
        h_flex()
            .min_w_0()
            .gap_2()
            .items_center()
            .text_sm()
            .when_some(parent, |r, label| {
                r.when(!layout.is_compact(), |r| {
                    r.child(Self::sphere_rail_icon(self.active_sphere, tokens.muted_fg))
                })
                .child(div().text_color(tokens.muted_fg).child(label))
                .child(BrandMark::icon(LucideIcon::ChevronRight, 12.).text_color(tokens.muted_fg))
            })
            .child(div().min_w_0().truncate().font_semibold().child(page))
    }
}
