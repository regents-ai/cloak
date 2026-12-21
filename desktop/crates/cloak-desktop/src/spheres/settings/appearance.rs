//! Interface and Themes use the same visual choices and sizing as macOS Settings.
use super::SettingsAnchor;
use super::engine::muted;
use super::schema::{
    ColorSchemePref, InterfaceStylePref, PaneDensityPref, PersistedSettings, SettingsGlobal,
    SurfaceTheme,
};
use crate::{state::CloakSphere, workspace::WorkspaceWindow};
use cloak_ui_kit::{BrandMark, Btn, ConfirmSheet, LucideIcon, ThemeTokens, UiSurface};
use gpui_kit::{
    base::StyledExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

fn outline(sel: bool, cx: &App) -> (Pixels, Hsla) {
    if sel {
        (px(2.5), cx.theme().primary)
    } else {
        (px(0.75), cx.theme().foreground.opacity(0.16))
    }
}

fn tile(label: &'static str, sel: bool, preview: Div, cx: &App) -> Div {
    let col = if sel {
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
                .text_size(px(10.))
                .line_height(px(13.))
                .text_color(col)
                .when(sel, |el| el.font_semibold())
                .child(label),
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

fn material(style: InterfaceStylePref) -> Div {
    let glass = style == InterfaceStylePref::Glass;
    div()
        .size(px(34.))
        .rounded_full()
        .bg(rgba(if glass { 0x2626268c } else { 0x141414ff }))
        .border(px(if glass { 1.2 } else { 0.5 }))
        .border_color(rgba(if glass { 0xffffff73 } else { 0xffffff1a }))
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
    fn dots(self, cx: &App) -> [Hsla; 8] {
        // Palette: 0:red 1:orange 2:yellow 3:green 4:mint 5:teal 6:cyan 7:blue 8:indigo 9:purple 10:pink 11:gray 12:brown
        let pal = if cx.theme().is_dark() {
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
        let (fg, mf) = (cx.theme().foreground, cx.theme().muted_foreground);
        let idx: [u8; 8] = match self {
            Self::Neutral => [13, 0, 1, 2, 3, 7, 9, 11],
            Self::WarmPaper => [12, 0, 1, 2, 3, 5, 8, 11],
            Self::CoastalLinen => [5, 7, 6, 4, 8, 1, 10, 11],
            Self::HighContrast => [14, 7, 3, 1, 0, 9, 5, 15],
            Self::AbyssalSlate => [4, 5, 6, 7, 8, 9, 1, 11],
            Self::WarmCharcoal => [1, 2, 0, 12, 4, 5, 9, 11],
            Self::OledMidnight => [7, 6, 9, 10, 3, 1, 2, 11],
        };
        idx.map(|k| match k {
            13 => fg.opacity(0.6),
            14 => fg,
            15 => mf,
            n => pal[n as usize],
        })
    }

    fn preview(self, sel: bool, dark: bool, cx: &App) -> Div {
        let (canvas, accent) = self.swatch(dark);
        let (width, edge) = outline(sel, cx);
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
            .child(div().rounded(px(3.)).w(px(10.)).h(px(18.)).bg(accent));
        let dots = h_flex().children(self.dots(cx).into_iter().enumerate().map(|(i, dot)| {
            div()
                .size(px(11.))
                .when(i > 0, |d| d.ml(px(-2.)))
                .rounded_full()
                .bg(dot)
        }));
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
    w: f32,
    h: f32,
) -> Button {
    Button::new(id)
        .ghost()
        .p_0()
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
        .aria_selected(sel)
        .accessibility_label(name)
        .disabled(dis)
        .child(sample)
}

impl WorkspaceWindow {
    fn thumb_strip<T: Copy + PartialEq + 'static>(
        &self,
        (heading, id_prefix): (&'static str, &'static str),
        (all, active, disabled): (&[T], T, bool),
        label_of: fn(T) -> &'static str,
        sample_of: impl Fn(T, &App) -> Div,
        assign: fn(&mut PersistedSettings, T),
        cx: &mut Context<Self>,
    ) -> Div {
        let btns = all.iter().copied().map(|m| {
            let (on, lbl) = (active == m, label_of(m));
            let s = tile(lbl, on, thumbnail(on, sample_of(m, cx), cx), cx);
            choice(format!("{id_prefix}{lbl}"), lbl, on, disabled, s, 68., 68.).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.update_settings_prefs(cx, |p| assign(p, m));
                }),
            )
        });
        v_flex()
            .gap(px(8.))
            .min_w_0()
            .child(muted(10., heading, cx).line_height(px(13.)))
            .child(h_flex().gap(px(10.)).flex_wrap().children(btns))
    }

    pub(super) fn render_tab_themes(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (st, prefs) = self.settings_entry(cx);
        let (sections, light, dark, tint_on) = (
            st.d.sections.clone(),
            prefs.palette(false),
            prefs.palette(true),
            prefs.tint_with_theme,
        );
        let in_break = self.is_any_break_ui_active(cx);
        let disabled = self.session.read(cx).locked || in_break;
        let specs = [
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
        ];
        let mut p = self.page_builder(false, sections, cx);
        for (night, title, id, opts, picked, tint_id, note) in specs {
            let active = p.cx.theme().is_dark() == night;
            p.open(
                id,
                Some(title.into()),
                None,
                active,
                active.then_some(SettingsAnchor::Themes),
            );
            let tag = if night { "d" } else { "l" };
            let btns = opts.map(|theme| {
                let sel = picked == theme;
                let prev = theme.preview(sel, night, p.cx);
                choice(
                    format!("theme-pick-{tag}-{}", theme.label()),
                    theme.label(),
                    sel,
                    disabled,
                    prev,
                    108.,
                    83.,
                )
                .flex_1()
                .min_w(px(92.))
                .max_w(px(108.))
                .on_click(p.cx.listener(move |this, _, _, cx| {
                    this.update_settings_prefs(cx, |p| {
                        if night {
                            p.dark_theme = theme
                        } else {
                            p.light_theme = theme
                        }
                    });
                }))
            });
            p.push(
                h_flex()
                    .id(format!("{id}-strip"))
                    .w_full()
                    .min_w_0()
                    .gap_x(px(12.))
                    .gap_y(px(9.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .py(px(14.))
                    .flex_wrap()
                    .children(btns),
            );
            p.info_sw(
                tint_id,
                "Tint controls with active theme",
                note,
                tint_on,
                in_break,
                |p, v| p.tint_with_theme = v,
            );
        }
        p.finish("settings-pane-themes")
    }

    pub(super) fn render_tab_interface(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, p) = self.settings_entry(cx);
        let (sections, scheme, style, density, auto, tint_on) = (
            st.d.sections.clone(),
            p.color_scheme,
            p.interface_style,
            p.pane_density,
            p.sidebar_auto_collapse,
            p.tint_with_theme,
        );
        let shown = workspaces()
            .filter(|s| *s == CloakSphere::Chat || !p.hidden_spheres.contains(s.id()))
            .count();
        let in_break = self.is_any_break_ui_active(cx);
        let disabled = self.session.read(cx).locked || in_break;
        let thumbs = h_flex()
            .w_full()
            .min_w_0()
            .px(px(10.))
            .py(px(14.))
            .gap(px(18.))
            .items_start()
            .when(narrow, |r| r.flex_col())
            .child(self.thumb_strip(
                ("Color scheme", "iface-scheme-"),
                (ColorSchemePref::ALL, scheme, disabled),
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
                (InterfaceStylePref::ALL, style, disabled),
                InterfaceStylePref::label,
                |m, _| material(m),
                |p, v| p.interface_style = v,
                cx,
            ));
        let behavior = self.dropdown(
            ("iface-sidebar-behavior", "Sidebar behavior"),
            vec![("Always show", false), ("Collapse when narrow", true)],
            (auto, disabled, true),
            |this, next, cx| {
                this.set_sidebar_auto_collapse(next, cx);
                if !next {
                    this.rail_peek_open = false;
                }
            },
            cx,
        );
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
                        muted(
                            11.,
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
        let density_ctrl = h_flex()
            .flex_wrap()
            .p(px(3.))
            .gap(px(4.))
            .rounded_full()
            .bg(cx.theme().foreground.opacity(0.06))
            .children(PaneDensityPref::ALL.iter().copied().map(|v| {
                let sel = density == v;
                let ic = if v == PaneDensityPref::Compact {
                    LucideIcon::Columns2
                } else {
                    LucideIcon::LayoutGrid
                };
                let inner = h_flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .child(BrandMark::icon(ic, 13.).text_color(cx.theme().muted_foreground))
                    .child(v.label());
                Button::new(format!("iface-density-{}", v.label()))
                    .ghost()
                    .small()
                    .disabled(disabled)
                    .rounded_full()
                    .aria_selected(sel)
                    .accessibility_label(v.label())
                    .when(sel, |b| {
                        b.bg(cx.theme().foreground.opacity(0.14)).font_semibold()
                    })
                    .px(px(10.))
                    .h(px(25.))
                    .child(inner)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_settings_prefs(cx, |p| p.pane_density = v);
                    }))
            }));
        let mut p = self.page_builder(narrow, sections, cx);
        p.sec_at(
            "settings-group-appearance",
            "Appearance",
            SettingsAnchor::Appearance,
        );
        p.push(thumbs);
        let tint_help =
            "Applies your active Light or Dark theme accent to controls and subtle surfaces.";
        p.info_sw(
            "iface-tint-theme",
            "Tint with theme",
            tint_help,
            tint_on,
            in_break,
            |p, v| p.tint_with_theme = v,
        );
        p.sec("settings-group-navigation", "Navigation");
        p.lbl("Sidebar behavior", behavior);
        p.push(customize);
        p.sec("settings-group-panes", "Panes");
        p.lbl("Pane style", density_ctrl);
        p.finish("settings-pane-interface")
    }

    fn customize_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let Some(ws) = owner.upgrade() else {
                return dialog;
            };
            let (key, db) = {
                let v = ws.read(cx);
                (v.window_id.clone(), v.service.db_path())
            };
            let hidden = SettingsGlobal::ensure(&key, &db, cx)
                .1
                .hidden_spheres
                .clone();
            let choices = ConfirmSheet::clamped_scroll("iface-sidebar-choices", window).children(
                workspaces().map(|sphere| {
                    let (pinned, owner) = (sphere == CloakSphere::Chat, owner.clone());
                    let name = match sphere {
                        CloakSphere::Cloud => "Cloud AI",
                        CloakSphere::Apps => "Connected Apps",
                        CloakSphere::PrivateFunds => "Private Funds Wallet",
                        _ => sphere.full_title(),
                    };
                    let sw = Switch::new(format!("sidebar-vis-{}", sphere.id()))
                        .checked(pinned || !hidden.contains(sphere.id()))
                        .disabled(pinned)
                        .accessibility_label(format!("Show {name}"))
                        .on_click(move |show, w, cx| {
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
                                        this.in_workspace(w, cx, |ws, w, cx| {
                                            ws.select_sphere(CloakSphere::Chat, w, cx)
                                        });
                                    } else {
                                        this.on_sphere_hidden(sphere, cx);
                                    }
                                }
                            });
                        });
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
                                .when(pinned, |el| el.child(muted(11., "Always shown", cx))),
                        )
                        .child(sw)
                }),
            );
            let reset = owner.clone();
            let all_btn = Btn::of(
                "iface-sidebar-all",
                "Show All",
                Btn::Ghost,
                hidden.is_empty(),
                move |_, _, cx| {
                    let _ = reset.update(cx, |this, cx| {
                        this.update_settings_prefs(cx, |p| p.hidden_spheres.clear());
                    });
                },
            )
            .with_variant(ButtonVariant::Default)
            .small();
            let done = Btn::act("iface-sidebar-done", "Done", Btn::Primary, |_, w, cx| {
                w.close_dialog(cx)
            })
            .small();
            ConfirmSheet::dialog(dialog, "Customize Sidebar", 420.)
                .child(UiSurface::quiet(
                    "Hide workspaces you don't use to keep Cloak's left rail uncluttered.",
                    cx,
                ))
                .child(choices)
                .footer(
                    UiSurface::bar()
                        .justify_between()
                        .child(all_btn)
                        .child(done),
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
