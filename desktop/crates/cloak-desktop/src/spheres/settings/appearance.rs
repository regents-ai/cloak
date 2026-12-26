//! Interface and Themes use the same visual choices and sizing as macOS Settings.
use super::SettingsAnchor;
use super::engine::{Page, col, hrow, muted};
use super::schema::{
    ColorSchemePref, InterfaceStylePref, PaneDensityPref, PersistedSettings, SurfaceTheme,
};
use crate::{state::CloakSphere, workspace::WorkspaceWindow};
use cloak_ui_kit::{
    ActionBar, BrandMark, Btn, ConfirmSheet, LucideIcon, ThemeTokens, ToggleRow, UiSurface,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{base::StyledExt as _, prelude::FluentBuilder as _, *};
use std::collections::BTreeSet;

const BEGINNER_HIDDEN_SPHERES: [CloakSphere; 3] = [
    CloakSphere::PrivateFunds,
    CloakSphere::Work,
    CloakSphere::Regents,
];

fn is_beginner_preset(hidden: &BTreeSet<String>) -> bool {
    hidden.len() == BEGINNER_HIDDEN_SPHERES.len()
        && BEGINNER_HIDDEN_SPHERES
            .iter()
            .all(|s| hidden.contains(s.id()))
}

fn outline(sel: bool, cx: &App) -> (Pixels, Hsla) {
    if sel {
        (px(2.5), cx.theme().primary)
    } else {
        (px(0.75), cx.theme().foreground.opacity(0.16))
    }
}

fn tile(label: &'static str, sel: bool, preview: Div, cx: &App) -> Div {
    let fg = if sel {
        cx.theme().foreground
    } else {
        cx.theme().muted_foreground
    };
    v_flex()
        .w_full()
        .items_center()
        .gap(px(5.))
        .child(preview)
        .child(
            div()
                .text_xs()
                .line_height(relative(1.3))
                .text_center()
                .text_color(fg)
                .font_medium()
                .child(if sel {
                    format!("✓ {label}")
                } else {
                    label.to_owned()
                }),
        )
}

fn mini_window(mode: ColorSchemePref, cx: &App) -> Div {
    let (light, dark) = (rgb(0xffffff), rgb(0x1f1f1f));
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

fn thumbnail(sel: bool, sample: Div, cx: &App) -> Div {
    let (stroke, color) = outline(sel, cx);
    let blue = if cx.theme().is_dark() {
        0x0091ff
    } else {
        0x0088ff
    };
    let grad = linear_gradient(
        135.,
        linear_color_stop(cx.theme().primary.opacity(0.45), 0.),
        linear_color_stop(rgb(blue).opacity(0.25), 1.),
    );
    h_flex()
        .w(px(68.))
        .h(px(50.))
        .items_center()
        .justify_center()
        .rounded(px(11.))
        .bg(grad)
        .border(stroke)
        .border_color(color)
        .child(sample)
}

impl SurfaceTheme {
    fn preview(self, sel: bool, dark: bool, cx: &App) -> Div {
        let pal = if dark {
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
        let fg = if dark { white() } else { black() };
        let mf = fg.opacity(0.65);
        let idx: [u8; 8] = match self {
            Self::Neutral => [13, 0, 1, 2, 3, 7, 9, 11],
            Self::WarmPaper => [12, 0, 1, 2, 3, 5, 8, 11],
            Self::CoastalLinen => [5, 7, 6, 4, 8, 1, 10, 11],
            Self::HighContrast => [14, 7, 3, 1, 0, 9, 5, 15],
            Self::AbyssalSlate => [4, 5, 6, 7, 8, 9, 1, 11],
            Self::WarmCharcoal => [1, 2, 0, 12, 4, 5, 9, 11],
            Self::OledMidnight => [7, 6, 9, 10, 3, 1, 2, 11],
        };
        let dots = h_flex().children(idx.into_iter().enumerate().map(|(i, k)| {
            let c = match k {
                13 => fg.opacity(0.6),
                14 => fg,
                15 => mf,
                n => pal[n as usize],
            };
            div()
                .size(px(11.))
                .when(i > 0, |d| d.ml(px(-2.)))
                .rounded_full()
                .bg(c)
        }));
        let (canvas, acc) = self.swatch(dark);
        let (w, edge) = outline(sel, cx);
        let (ink, rev) = if dark {
            (white(), black())
        } else {
            (black(), white())
        };
        let mono = div()
            .font_family(cx.theme().mono_font_family.clone())
            .font_semibold()
            .text_size(px(11.))
            .line_height(px(14.))
            .px(px(5.))
            .py(px(2.))
            .rounded(px(4.))
            .bg(ink.opacity(0.85))
            .text_color(rev)
            .child("~/");
        let top = h_flex()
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
            .child(mono)
            .child(div().rounded(px(3.)).w(px(10.)).h(px(18.)).bg(acc));
        let sample = v_flex()
            .w_full()
            .h(px(64.))
            .rounded(px(12.))
            .items_center()
            .justify_center()
            .gap(px(7.))
            .bg(canvas)
            .border(w)
            .border_color(edge)
            .child(top)
            .child(dots);
        tile(self.label(), sel, sample, cx)
    }
}

fn choice(
    id: String,
    name: &'static str,
    sel: bool,
    dis: bool,
    sample: Div,
    (w, h): (f32, f32),
) -> Button {
    Button::new(id.clone())
        .ghost()
        .p_0()
        .w(rems(w / 14.))
        .h_auto()
        .min_h(px(h))
        .active(|s| s.opacity(0.88))
        .flex_shrink_0()
        .aria_selected(sel)
        .accessibility_id(id)
        .accessibility_label(name)
        .disabled(dis)
        .child(sample)
}

impl WorkspaceWindow {
    fn thumb_strip<T: Copy + PartialEq + 'static>(
        &self,
        (heading, pfx): (&'static str, &'static str),
        (all, active, dis): (&[T], T, bool),
        label_of: fn(T) -> &'static str,
        sample_of: impl Fn(T, &App) -> Div,
        assign: fn(&mut PersistedSettings, T),
        cx: &mut Context<Self>,
    ) -> Div {
        let btns = all.iter().copied().map(|m| {
            let (on, lbl) = (active == m, label_of(m));
            let s = tile(lbl, on, thumbnail(on, sample_of(m, cx), cx), cx);
            choice(format!("{pfx}{lbl}"), lbl, on, dis, s, (68., 68.)).on_click(cx.listener(
                move |t, _, _, cx| {
                    t.update_settings_prefs(cx, |p| assign(p, m));
                },
            ))
        });
        col(8.)
            .child(UiSurface::heading_xs(heading).line_height(relative(1.3)))
            .child(h_flex().gap(px(10.)).flex_wrap().children(btns))
    }

    pub(super) fn render_tab_themes(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (st, prefs) = self.settings_entry(cx);
        let (sections, light, dark, tint_on) = (
            st.sections.clone(),
            prefs.palette(false),
            prefs.palette(true),
            prefs.tint_with_theme,
        );
        let in_break = self.is_any_break_ui_active(cx);
        let dis = self.session.read(cx).locked || in_break;
        let mut p = Page::plain(self, "settings-pane-themes", sections, false, false, cx);
        for (night, title, id, opts, picked, tint_id, note) in [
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
            let active = p.cx.theme().is_dark() == night;
            let tag = if night { "d" } else { "l" };
            let btns = opts.map(|theme| {
                let sel = picked == theme;
                choice(
                    format!("theme-pick-{tag}-{}", theme.label()),
                    theme.label(),
                    sel,
                    dis,
                    theme.preview(sel, night, p.cx),
                    (108., 83.),
                )
                .flex_1()
                .min_w(rems(7.5))
                .max_w(rems(9.))
                .on_click(p.cx.listener(move |t, _, _, cx| {
                    t.update_settings_prefs(cx, |p| {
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
                .children(btns);
            p.sec(id, title, active.then_some(SettingsAnchor::Themes));
            p.mark_active(active);
            p.el(strip);
            p.info_sw(
                tint_id,
                "Tint controls with active theme",
                note,
                tint_on,
                in_break,
                |p, v| p.tint_with_theme = v,
            );
        }
        p.finish()
    }

    pub(super) fn render_tab_interface(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, pr) = self.settings_entry(cx);
        let (sections, scheme, style, density, auto, tint_on) = (
            st.sections.clone(),
            pr.color_scheme,
            pr.interface_style,
            pr.pane_density,
            pr.sidebar_auto_collapse,
            pr.tint_with_theme,
        );
        let shown = workspaces()
            .filter(|s| *s == CloakSphere::Chat || !pr.hidden_spheres.contains(s.id()))
            .count();
        let is_all = pr.hidden_spheres.is_empty();
        let is_beginner = is_beginner_preset(&pr.hidden_spheres);
        let in_break = self.is_any_break_ui_active(cx);
        let dis = self.session.read(cx).locked || in_break;
        let mat = |s: InterfaceStylePref, _: &App| {
            let g = s == InterfaceStylePref::Glass;
            div()
                .size(px(34.))
                .rounded_full()
                .bg(rgba(if g { 0x2626268c } else { 0x141414ff }))
                .border(px(if g { 1.2 } else { 0.5 }))
                .border_color(rgba(if g { 0xffffff73 } else { 0xffffff1a }))
        };
        let thumbs = h_flex()
            .w_full()
            .min_w_0()
            .px_3()
            .py_3()
            .gap(px(18.))
            .items_start()
            .when(narrow, |r| r.flex_col())
            .child(self.thumb_strip(
                ("Color scheme", "iface-scheme-"),
                (ColorSchemePref::ALL, scheme, dis),
                ColorSchemePref::label,
                mini_window,
                |p, v| p.color_scheme = v,
                cx,
            ))
            .when(!narrow, |el| {
                el.child(div().mt(px(18.)).w(px(1.)).h(px(68.)).bg(cx.theme().border))
            })
            .child(self.thumb_strip(
                ("Interface style", "iface-style-"),
                (InterfaceStylePref::ALL, style, dis),
                InterfaceStylePref::label,
                mat,
                |p, v| p.interface_style = v,
                cx,
            ));
        let behavior = self.dropdown(
            ("iface-sidebar-behavior", "Sidebar behavior"),
            vec![("Always show", false), ("Collapse when narrow", true)],
            (auto, dis, true),
            |t, next, _, cx| {
                t.set_sidebar_auto_collapse(next, cx);
                if !next {
                    t.rail_peek_open = false;
                }
            },
            cx,
        );
        let customize = Button::new("iface-customize-sidebar")
            .ghost()
            .w_full()
            .h_auto()
            .px_3()
            .py_2p5()
            .disabled(dis)
            .accessibility_id("iface-customize-sidebar")
            .accessibility_label("Customize sidebar")
            .child(
                hrow(6.)
                    .child(
                        div()
                            .text_sm()
                            .line_height(relative(1.35))
                            .font_medium()
                            .child("Customize sidebar"),
                    )
                    .child(div().flex_1())
                    .child(
                        muted(
                            12.,
                            format!("{shown} of {} visible", workspaces().count()),
                            cx,
                        )
                        .font_features(ThemeTokens::tabular_nums()),
                    )
                    .child(
                        BrandMark::icon(LucideIcon::ChevronRight, 11.)
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .on_click(cx.listener(|this, _, w, cx| this.customize_sidebar(w, cx)));
        let tok = ThemeTokens::of(cx);
        let density_ctrl = h_flex()
            .flex_wrap()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(tok.control_surface)
            .border_1()
            .border_color(tok.divider)
            .children(PaneDensityPref::ALL.iter().copied().map(|v| {
                let ic = if v == PaneDensityPref::Compact {
                    LucideIcon::Columns2
                } else {
                    LucideIcon::LayoutGrid
                };
                Btn::icon_choice(
                    format!("iface-density-{}", v.label()),
                    ic,
                    v.label(),
                    density == v,
                    cx.listener(move |t, _, _, cx| {
                        t.update_settings_prefs(cx, |p| p.pane_density = v);
                    }),
                )
                .disabled(dis)
            }));
        let preset_sub = if is_beginner {
            "Quill, Local, Cloud and Apps. Search still finds all sections."
        } else if is_all {
            "All sections are visible."
        } else {
            "Custom selection."
        };
        let preset_ctrl = UiSurface::row_wrap()
            .gap_1()
            .child(
                Btn::choice(
                    "iface-preset-beginner",
                    "Beginner Mode",
                    is_beginner,
                    cx.listener(|t, _, w, cx| t.apply_beginner_sidebar_preset(w, cx)),
                )
                .disabled(dis),
            )
            .child(
                Btn::choice(
                    "iface-preset-all",
                    "Show All",
                    is_all,
                    cx.listener(|t, _, w, cx| t.restore_all_sidebar_spheres(w, cx)),
                )
                .disabled(dis),
            );
        let mut p = Page::plain(self, "settings-pane-interface", sections, narrow, false, cx);
        p.sec(
            "settings-group-appearance",
            "Appearance",
            Some(SettingsAnchor::Appearance),
        );
        p.el(thumbs);
        p.info_sw(
            "iface-tint-theme",
            "Tint with theme",
            "Applies your active Light or Dark theme accent to controls and subtle surfaces.",
            tint_on,
            in_break,
            |p, v| p.tint_with_theme = v,
        );
        p.sec("settings-group-navigation", "Navigation", None);
        p.row("Sidebar behavior", "", behavior);
        p.row("Sidebar preset", preset_sub, preset_ctrl);
        p.el(customize);
        p.sec("settings-group-panes", "Panes", None);
        p.row("Pane style", "", density_ctrl);
        p.finish()
    }

    fn update_hidden_spheres(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut BTreeSet<String>),
    ) {
        let prev = self.settings_hidden_spheres(cx);
        let saved = self.update_settings_prefs(cx, |p| {
            mutate(&mut p.hidden_spheres);
            p.hidden_spheres.remove(CloakSphere::Chat.id());
        });
        if saved {
            self.apply_sidebar_visibility_change(&prev, w, cx);
        }
    }

    fn apply_beginner_sidebar_preset(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.update_hidden_spheres(w, cx, |h| {
            h.clear();
            for s in BEGINNER_HIDDEN_SPHERES {
                h.insert(s.id().into());
            }
        });
    }

    pub(crate) fn beginner_sidebar(&self, cx: &mut App) -> bool {
        is_beginner_preset(&self.settings_entry(cx).1.hidden_spheres)
    }

    pub(crate) fn restore_all_sidebar_spheres(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.update_hidden_spheres(w, cx, |h| h.clear());
    }

    fn customize_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_dialog(
            "Customize Sidebar",
            420.,
            true,
            window,
            cx,
            |this, w, cx| {
                let hidden = this.settings_entry(cx).1.hidden_spheres.clone();
                let choices = ConfirmSheet::clamped_scroll("iface-sidebar-choices", w).children(
                    workspaces().map(|sphere| {
                        let pinned = sphere == CloakSphere::Chat;
                        let name = match sphere {
                            CloakSphere::Cloud => "Cloud AI",
                            CloakSphere::Apps => "Connected Apps",
                            CloakSphere::PrivateFunds => "Private Funds Wallet",
                            _ => sphere.full_title(),
                        };
                        let mut row = ToggleRow::new(
                            format!("sidebar-vis-{}", sphere.id()),
                            name,
                            pinned || !hidden.contains(sphere.id()),
                            cx.listener(move |ws, show: &bool, w, cx| {
                                let show = *show;
                                ws.update_hidden_spheres(w, cx, |h| {
                                    if show {
                                        h.remove(sphere.id());
                                    } else {
                                        h.insert(sphere.id().into());
                                    }
                                });
                            }),
                        )
                        .icon(WorkspaceWindow::sphere_rail_icon(
                            sphere,
                            cx.theme().muted_foreground,
                        ))
                        .disabled(pinned)
                        .a11y(format!("Show {name}"));
                        if pinned {
                            row = row.sublabel("Always shown");
                        }
                        row.render(cx)
                    }),
                );
                let body = col(8.)
                    .child(UiSurface::quiet(
                        "Choose which sections appear in the sidebar. Use Show All to restore them.",
                        cx,
                    ))
                    .child(choices)
                    .into_any_element();
                let beginner_btn = this
                    .s_btn(
                        "iface-sidebar-beginner",
                        "Beginner Mode",
                        is_beginner_preset(&hidden),
                        |t, w, cx| t.apply_beginner_sidebar_preset(w, cx),
                        cx,
                    )
                    .small();
                let all_btn = this
                    .s_btn(
                        "iface-sidebar-all",
                        "Show All",
                        hidden.is_empty(),
                        |t, w, cx| t.restore_all_sidebar_spheres(w, cx),
                        cx,
                    )
                    .small();
                let done = Btn::act("iface-sidebar-done", "Done", Btn::Primary, |_, w, cx| {
                    w.close_dialog(cx)
                })
                .small();
                let footer = ActionBar::new("iface-sidebar-footer")
                    .leading(Btn::pair(beginner_btn, all_btn))
                    .primary(done)
                    .render(cx)
                    .into_any_element();
                (body, footer)
            },
        );
    }
}

fn workspaces() -> impl Iterator<Item = CloakSphere> {
    CloakSphere::ALL
        .iter()
        .copied()
        .filter(|s| *s != CloakSphere::Settings)
}
