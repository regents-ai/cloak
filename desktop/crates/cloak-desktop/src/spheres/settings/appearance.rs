//! Interface and Themes use the same visual choices and sizing as macOS Settings.
use super::SettingsAnchor;
use super::{
    group_rows, info_row,
    schema::{ColorSchemePref, InterfaceStylePref, PaneDensityPref, SettingsGlobal, SurfaceTheme},
    settings_pane,
};
use crate::{state::CloakSphere, workspace::WorkspaceWindow};
use cloak_ui_kit::{LucideIcon, lucide_icon};
use gpui_kit::{
    base::StyledExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

fn outline(selected: bool, cx: &App) -> (Pixels, Hsla) {
    if selected {
        (px(2.5), cx.theme().primary)
    } else {
        (px(0.75), cx.theme().foreground.opacity(0.16))
    }
}

fn tile(label: &'static str, selected: bool, preview: Div, cx: &App) -> Div {
    v_flex()
        .w_full()
        .items_center()
        .gap(px(5.))
        .child(preview)
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(13.))
                .text_color(if selected {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                })
                .when(selected, |el| el.font_semibold())
                .child(label),
        )
}

fn mini_window(mode: ColorSchemePref, cx: &App) -> Div {
    let light = rgb(0xffffff);
    let dark = rgb(0x1f1f1f);
    let lights = if cx.theme().is_dark() {
        [0xff4245, 0xffd600, 0x30d158]
    } else {
        [0xff383c, 0xffcc00, 0x34c759]
    };
    h_flex()
        .relative()
        .w(px(46.))
        .h(px(34.))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(if mode == ColorSchemePref::Dark {
            dark
        } else {
            light
        })
        .when(mode == ColorSchemePref::Auto, |el| {
            el.child(
                div()
                    .absolute()
                    .right_0()
                    .w(px(23.))
                    .h_full()
                    .rounded_r(px(6.))
                    .bg(dark),
            )
        })
        .child(
            h_flex()
                .absolute()
                .left(px(4.))
                .top(px(4.))
                .gap(px(2.))
                .children(lights.map(|c| div().size(px(3.5)).rounded_full().bg(rgb(c)))),
        )
        .border(px(0.5))
        .border_color(rgba(0x00000033))
}

fn material(style: InterfaceStylePref) -> Div {
    let glass = style == InterfaceStylePref::Glass;
    div()
        .size(px(34.))
        .rounded_full()
        .bg(if glass {
            rgba(0x2626268c)
        } else {
            rgba(0x141414ff)
        })
        .border(px(if glass { 1.2 } else { 0.5 }))
        .border_color(if glass {
            rgba(0xffffff73)
        } else {
            rgba(0xffffff1a)
        })
}

fn thumbnail(selected: bool, sample: Div, cx: &App) -> Div {
    let (stroke, color) = outline(selected, cx);
    let blue = if cx.theme().is_dark() {
        0x0091ff
    } else {
        0x0088ff
    };
    h_flex()
        .w(px(68.))
        .h(px(50.))
        .items_center()
        .justify_center()
        .rounded(px(11.))
        .bg(linear_gradient(
            135.,
            linear_color_stop(cx.theme().primary.opacity(0.45), 0.),
            linear_color_stop(rgb(blue).opacity(0.25), 1.),
        ))
        .border(stroke)
        .border_color(color)
        .child(sample)
}

impl SurfaceTheme {
    fn dots(self, cx: &App) -> [Hsla; 8] {
        let dark = cx.theme().is_dark();
        // System color roles from SettingsChrome.swift, in the order used by each tile.
        let [
            red,
            orange,
            yellow,
            green,
            mint,
            teal,
            cyan,
            blue,
            indigo,
            purple,
            pink,
            gray,
            brown,
        ] = if dark {
            [
                0xff4245, 0xff9230, 0xffd600, 0x30d158, 0x00dac3, 0x00d2e0, 0x3cd3fe, 0x0091ff,
                0x6d7cff, 0xdb34f2, 0xff375f, 0x98989d, 0xb78a66,
            ]
        } else {
            [
                0xff383c, 0xff8d28, 0xffcc00, 0x34c759, 0x00c8b3, 0x00c3d0, 0x00c0e8, 0x0088ff,
                0x6155f5, 0xcb30e0, 0xff2d55, 0x8e8e93, 0xac7f5e,
            ]
        }
        .map(|c| Hsla::from(rgb(c)));
        let fg = cx.theme().foreground;
        match self {
            Self::Neutral => [
                fg.opacity(0.6),
                red,
                orange,
                yellow,
                green,
                blue,
                purple,
                gray,
            ],
            Self::WarmPaper => [brown, red, orange, yellow, green, teal, indigo, gray],
            Self::CoastalLinen => [teal, blue, cyan, mint, indigo, orange, pink, gray],
            Self::HighContrast => [
                fg,
                blue,
                green,
                orange,
                red,
                purple,
                teal,
                cx.theme().muted_foreground,
            ],
            Self::AbyssalSlate => [mint, teal, cyan, blue, indigo, purple, orange, gray],
            Self::WarmCharcoal => [orange, yellow, red, brown, mint, teal, purple, gray],
            Self::OledMidnight => [blue, cyan, purple, pink, green, orange, yellow, gray],
        }
    }

    fn preview(self, selected: bool, dark: bool, cx: &App) -> Div {
        let (canvas, accent) = self.swatch(dark);
        let (width, edge) = outline(selected, cx);
        let (ink, reverse) = if dark {
            (white(), black())
        } else {
            (black(), white())
        };
        let sample = v_flex()
            .w_full()
            .h(px(64.))
            .rounded(px(12.))
            .items_center()
            .justify_center()
            .gap(px(7.))
            .bg(canvas)
            .border(width)
            .border_color(edge)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(ink)
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(19.))
                            .font_semibold()
                            .child("Aa"),
                    )
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .font_semibold()
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .px(px(5.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(ink.opacity(0.85))
                            .text_color(reverse)
                            .child("~/"),
                    )
                    .child(div().rounded(px(3.)).w(px(10.)).h(px(18.)).bg(accent)),
            )
            .child(
                h_flex().children(self.dots(cx).into_iter().enumerate().map(|(i, dot)| {
                    div()
                        .size(px(11.))
                        .when(i > 0, |d| d.ml(px(-2.)))
                        .rounded_full()
                        .bg(dot)
                })),
            );
        tile(self.label(), selected, sample, cx)
    }
}

fn section(title: &'static str, active: bool, content: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .flex_shrink_0()
        .child(
            h_flex()
                .gap(px(6.))
                .px(px(10.))
                .text_size(px(13.))
                .line_height(px(16.))
                .font_semibold()
                .child(title)
                .when(active, |el| {
                    el.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("— Active"),
                    )
                }),
        )
        .child(content)
}

fn choice(
    id: String,
    name: &'static str,
    selected: bool,
    disabled: bool,
    sample: Div,
    w: f32,
    h: f32,
) -> Button {
    Button::new(id)
        .ghost()
        .p_0()
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
        .aria_selected(selected)
        .accessibility_label(name)
        .disabled(disabled)
        .child(sample)
}

impl WorkspaceWindow {
    /// Copy only known Swift appearance values. Preserve every absent or incompatible choice.
    #[cfg(target_os = "macos")]
    pub(in crate::spheres) fn apply_macos_appearance(
        &self,
        data: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> &'static str {
        use serde_json::from_value;
        let scheme = from_value::<ColorSchemePref>(data["colorSchemePreference"].clone()).ok();
        let style = from_value::<InterfaceStylePref>(data["interfaceStyle"].clone()).ok();
        let density = from_value::<PaneDensityPref>(data["paneDensity"].clone()).ok();
        let tint = data["tintWithTheme"].as_bool();
        let light = from_value::<SurfaceTheme>(data["lightTheme"].clone())
            .ok()
            .filter(|t| SurfaceTheme::LIGHT_OPTIONS.contains(t));
        let dark = from_value::<SurfaceTheme>(data["darkTheme"].clone())
            .ok()
            .filter(|t| SurfaceTheme::DARK_OPTIONS.contains(t));
        if scheme.is_none()
            && style.is_none()
            && density.is_none()
            && tint.is_none()
            && light.is_none()
            && dark.is_none()
        {
            return "No compatible appearance settings were found. Your current settings are unchanged.";
        }
        if self.update_settings_prefs(cx, |p| {
            p.color_scheme = scheme.unwrap_or(p.color_scheme);
            p.interface_style = style.unwrap_or(p.interface_style);
            p.pane_density = density.unwrap_or(p.pane_density);
            p.tint_with_theme = tint.unwrap_or(p.tint_with_theme);
            p.light_theme = light.unwrap_or(p.light_theme);
            p.dark_theme = dark.unwrap_or(p.dark_theme);
        }) {
            "Copied compatible appearance settings. Review them in Settings under Interface and Themes."
        } else {
            "Couldn’t save the appearance changes. Open Settings to check the saved preferences."
        }
    }

    fn tint_row(
        &self,
        id: &'static str,
        title: &'static str,
        help: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tinted = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx)
            .1
            .tint_with_theme;
        info_row(
            id,
            title,
            help,
            self.pref_switch(
                id,
                tinted,
                self.is_any_break_ui_active(cx),
                title,
                |p, v| p.tint_with_theme = v,
                cx,
            ),
            cx,
        )
    }

    pub(super) fn render_tab_themes(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (st, prefs) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
        let sections = st.d.sections.clone();
        let (light, dark) = (prefs.palette(false), prefs.palette(true));
        let disabled = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let mut pane = settings_pane("settings-pane-themes").gap(px(30.));
        for (night, title, id, options, picked, tint_id, note) in [
            (
                false,
                "Light Mode",
                "settings-themes-light",
                SurfaceTheme::LIGHT_OPTIONS,
                light,
                "themes-tint-light",
                "Matches buttons and highlights to your selected light mode palette.",
            ),
            (
                true,
                "Dark Mode",
                "settings-themes-dark",
                SurfaceTheme::DARK_OPTIONS,
                dark,
                "themes-tint-dark",
                "Matches buttons and highlights to your selected dark mode palette.",
            ),
        ] {
            let tag = if night { "d" } else { "l" };
            let buttons = options.map(|theme| {
                let selected = picked == theme;
                choice(
                    format!("theme-pick-{tag}-{}", theme.label()),
                    theme.label(),
                    selected,
                    disabled,
                    theme.preview(selected, night, cx),
                    108.,
                    83.,
                )
                .flex_1()
                .min_w(px(92.))
                .max_w(px(108.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_settings_prefs(cx, |p| {
                        if night {
                            p.dark_theme = theme
                        } else {
                            p.light_theme = theme
                        }
                    });
                }))
            });
            let strip = h_flex()
                .id(format!("{id}-strip"))
                .w_full()
                .min_w_0()
                .gap_x(px(12.))
                .gap_y(px(9.))
                .pl(px(10.))
                .pr(px(8.))
                .py(px(14.))
                .flex_wrap()
                .children(buttons);
            let tint = self.tint_row(tint_id, "Tint controls with active theme", note, cx);
            let group = section(
                title,
                cx.theme().is_dark() == night,
                group_rows(id, [strip.into_any_element(), tint], cx),
                cx,
            );
            pane = if night == cx.theme().is_dark() {
                pane.child(sections.mark(SettingsAnchor::Themes, group, cx))
            } else {
                pane.child(group)
            };
        }
        pane
    }

    pub(super) fn render_tab_interface(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, p) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
        let sections = st.d.sections.clone();
        let (scheme, style, density, auto) = (
            p.color_scheme,
            p.interface_style,
            p.pane_density,
            p.sidebar_auto_collapse,
        );
        let shown = workspaces()
            .filter(|s| *s == CloakSphere::Chat || !p.hidden_spheres.contains(s.id()))
            .count();
        let disabled = self.session.read(cx).locked || self.is_any_break_ui_active(cx);
        let scheme_buttons = ColorSchemePref::ALL
            .iter()
            .copied()
            .map(|mode| {
                let on = scheme == mode;
                let sample = tile(
                    mode.label(),
                    on,
                    thumbnail(on, mini_window(mode, cx), cx),
                    cx,
                );
                choice(
                    format!("iface-scheme-{}", mode.label()),
                    mode.label(),
                    on,
                    disabled,
                    sample,
                    68.,
                    68.,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_settings_prefs(cx, |p| p.color_scheme = mode);
                }))
            })
            .collect::<Vec<_>>();
        let style_buttons = InterfaceStylePref::ALL
            .iter()
            .copied()
            .map(|mode| {
                let on = style == mode;
                let sample = tile(mode.label(), on, thumbnail(on, material(mode), cx), cx);
                choice(
                    format!("iface-style-{}", mode.label()),
                    mode.label(),
                    on,
                    disabled,
                    sample,
                    68.,
                    68.,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_settings_prefs(cx, |p| p.interface_style = mode);
                }))
            })
            .collect::<Vec<_>>();
        let samples = |heading: &'static str, buttons: Vec<Button>| {
            v_flex()
                .gap(px(8.))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(10.))
                        .line_height(px(13.))
                        .text_color(cx.theme().muted_foreground)
                        .child(heading),
                )
                .child(h_flex().gap(px(10.)).flex_wrap().children(buttons))
        };
        let thumbs = h_flex()
            .w_full()
            .min_w_0()
            .px(px(10.))
            .py(px(14.))
            .gap(px(18.))
            .items_start()
            .when(narrow, |r| r.flex_col())
            .child(samples("Color scheme", scheme_buttons))
            .when(!narrow, |el| {
                el.child(div().mt(px(18.)).w(px(1.)).h(px(68.)).bg(cx.theme().border))
            })
            .child(samples("Interface style", style_buttons))
            .into_any_element();
        let tint = self.tint_row(
            "iface-tint-theme",
            "Tint with theme",
            "Applies your active Light or Dark theme accent to controls and subtle surfaces.",
            cx,
        );
        let owner = cx.weak_entity();
        let behavior = Button::new("iface-sidebar-behavior")
            .small()
            .ghost()
            .px(px(3.))
            .disabled(disabled)
            .accessibility_label("Sidebar behavior")
            .child(
                h_flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(13.))
                    .child(if auto {
                        "Collapse when narrow"
                    } else {
                        "Always show"
                    })
                    .child(
                        h_flex()
                            .size(px(20.))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(cx.theme().foreground.opacity(0.07))
                            .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.)),
                    ),
            )
            .dropdown_menu(move |menu, _, _| {
                [("Always show", false), ("Collapse when narrow", true)]
                    .into_iter()
                    .fold(menu, |menu, (title, next)| {
                        let owner = owner.clone();
                        menu.item(PopupMenuItem::new(title).checked(next == auto).on_click(
                            move |_, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.set_sidebar_auto_collapse(next, cx);
                                    if !next {
                                        this.rail_peek_open = false;
                                    }
                                });
                            },
                        ))
                    })
            });
        let customize = Button::new("iface-customize-sidebar")
            .ghost()
            .w_full()
            .h(px(36.))
            .px(px(10.))
            .disabled(disabled)
            .accessibility_label("Customize sidebar")
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(5.))
                    .child(div().text_size(px(13.)).child("Customize sidebar"))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{shown} of {} visible", workspaces().count())),
                    )
                    .child(
                        lucide_icon(LucideIcon::ChevronRight, 11.)
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .on_click(cx.listener(|this, _, w, cx| this.customize_sidebar(w, cx)));
        let density_buttons = PaneDensityPref::ALL
            .iter()
            .copied()
            .map(|v| {
                let selected = density == v;
                Button::new(format!("iface-density-{}", v.label()))
                    .ghost()
                    .small()
                    .disabled(disabled)
                    .rounded_full()
                    .aria_selected(selected)
                    .accessibility_label(v.label())
                    .when(selected, |b| {
                        b.bg(cx.theme().foreground.opacity(0.14)).font_semibold()
                    })
                    .px(px(10.))
                    .h(px(25.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .text_size(px(12.))
                            .child(
                                lucide_icon(
                                    if v == PaneDensityPref::Compact {
                                        LucideIcon::Columns2
                                    } else {
                                        LucideIcon::LayoutGrid
                                    },
                                    13.,
                                )
                                .text_color(cx.theme().muted_foreground),
                            )
                            .child(v.label()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_settings_prefs(cx, |p| p.pane_density = v);
                    }))
            })
            .collect::<Vec<_>>();
        let density_control = h_flex()
            .flex_wrap()
            .p(px(3.))
            .gap(px(4.))
            .rounded_full()
            .bg(cx.theme().foreground.opacity(0.06))
            .children(density_buttons);
        let labeled = |label: &'static str, right: AnyElement| {
            h_flex()
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .gap(px(6.))
                .items_center()
                .justify_between()
                .flex_wrap()
                .child(div().text_size(px(13.)).child(label))
                .child(right)
                .into_any_element()
        };
        settings_pane("settings-pane-interface")
            .gap(px(30.))
            .child(sections.mark(
                SettingsAnchor::Appearance,
                section(
                    "Appearance",
                    false,
                    group_rows("settings-group-appearance", [thumbs, tint], cx),
                    cx,
                ),
                cx,
            ))
            .child(section(
                "Navigation",
                false,
                group_rows(
                    "settings-group-navigation",
                    [
                        labeled("Sidebar behavior", behavior.into_any_element()),
                        customize.into_any_element(),
                    ],
                    cx,
                ),
                cx,
            ))
            .child(section(
                "Panes",
                false,
                group_rows(
                    "settings-group-panes",
                    [labeled("Pane style", density_control.into_any_element())],
                    cx,
                ),
                cx,
            ))
    }

    fn customize_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(ws) = owner.upgrade() else {
                return dialog;
            };
            let (key, db) = {
                let view = ws.read(cx);
                (view.window_id.clone(), view.service.db_path())
            };
            let hidden = SettingsGlobal::ensure(&key, &db, cx)
                .1
                .hidden_spheres
                .clone();
            let mut choices = v_flex()
                .id("iface-sidebar-choices")
                .w_full()
                .flex_shrink_0();
            for sphere in workspaces() {
                let pinned = sphere == CloakSphere::Chat;
                let owner = owner.clone();
                let name = match sphere {
                    CloakSphere::Cloud => "Cloud AI",
                    CloakSphere::Apps => "Connected Apps",
                    CloakSphere::PrivateFunds => "Private Funds Wallet",
                    _ => sphere.full_title(),
                };
                let switch = Switch::new(format!("sidebar-vis-{}", sphere.id()))
                    .checked(pinned || !hidden.contains(sphere.id()))
                    .disabled(pinned)
                    .accessibility_label(format!("Show {name}"))
                    .on_click(move |show, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            let saved = this.update_settings_prefs(cx, |p| {
                                if *show {
                                    p.hidden_spheres.remove(sphere.id());
                                } else {
                                    p.hidden_spheres.insert(sphere.id().into());
                                }
                            });
                            if saved && !*show {
                                if this.active_sphere == sphere {
                                    this.in_workspace(window, cx, |ws, w, cx| {
                                        ws.select_sphere(CloakSphere::Chat, w, cx)
                                    });
                                } else {
                                    this.on_sphere_hidden(sphere, cx);
                                }
                            }
                        });
                    });
                choices = choices.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .px_2()
                        .py_1p5()
                        .items_center()
                        .gap_2()
                        .child(WorkspaceWindow::sphere_rail_icon(
                            sphere,
                            cx.theme().muted_foreground,
                        ))
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .text_size(px(13.))
                                .child(name)
                                .when(pinned, |el| {
                                    el.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child("Always shown"),
                                    )
                                }),
                        )
                        .child(switch),
                );
            }
            let reset = owner.clone();
            dialog
                .entrance(gpui_kit::component::dialog::DialogEntrance::None)
                .title("Customize Sidebar")
                .centered()
                .w(px(420.))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Hide workspaces you don't use to keep Cloak's left rail uncluttered.",
                        ),
                )
                .child(choices)
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(
                            Button::new("iface-sidebar-all")
                                .small()
                                .label("Show All")
                                .disabled(hidden.is_empty())
                                .on_click(move |_, _, cx| {
                                    let _ = reset.update(cx, |this, cx| {
                                        this.update_settings_prefs(cx, |p| {
                                            p.hidden_spheres.clear()
                                        });
                                    });
                                }),
                        )
                        .child(
                            Button::new("iface-sidebar-done")
                                .small()
                                .primary()
                                .label("Done")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        ),
                )
        });
    }
}

fn workspaces() -> impl Iterator<Item = CloakSphere> {
    CloakSphere::ALL
        .iter()
        .copied()
        .filter(|s| *s != CloakSphere::Settings)
}
