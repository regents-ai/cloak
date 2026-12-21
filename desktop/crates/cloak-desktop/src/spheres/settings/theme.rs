//! Cloak 0.11.6–0.11.7 appearance. The sample tiles and the live theme share the same swatches.
use super::schema::{ColorSchemePref, InterfaceStylePref, PersistedSettings, SurfaceTheme};
use gpui_kit::base::{TextViewDefaults, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::{App, HighlightStyle, Hsla, StyleRefinement, Styled as _, WindowAppearance, rgb};

impl SurfaceTheme {
    pub(super) fn swatch(self, dark: bool) -> (Hsla, Hsla) {
        let (paper, accent) = match (self, dark) {
            (Self::WarmPaper, false) => (0xfaf2e3, 0xd16330),
            (Self::CoastalLinen, false) => (0xf0f5f7, 0x148f9e),
            (Self::HighContrast, false) => (0xffffff, 0x1f6beb),
            (Self::AbyssalSlate, true) => (0x121c29, 0x29c79e),
            (Self::WarmCharcoal, true) => (0x211c1a, 0xeb9938),
            (Self::OledMidnight, true) => (0x0a0a0d, 0x5c9eff),
            (_, false) => (0xf5f5f7, 0x147dfa),
            (_, true) => (0x1c1f24, 0x147dfa),
        };
        (rgb(paper).into(), rgb(accent).into())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Appearance {
    scheme: ColorSchemePref,
    light: SurfaceTheme,
    dark: SurfaceTheme,
    glass: bool,
    tint: bool,
    icons: super::AppIconVisibility,
}

impl PersistedSettings {
    pub(super) fn palette(&self, dark: bool) -> SurfaceTheme {
        let (chosen, opts) = if dark {
            (self.dark_theme, SurfaceTheme::DARK_OPTIONS)
        } else {
            (self.light_theme, SurfaceTheme::LIGHT_OPTIONS)
        };
        if opts.contains(&chosen) {
            chosen
        } else {
            SurfaceTheme::Neutral
        }
    }

    pub(super) fn appearance(&self) -> Appearance {
        Appearance {
            scheme: self.color_scheme,
            light: self.palette(false),
            dark: self.palette(true),
            glass: self.interface_style == InterfaceStylePref::Glass,
            tint: self.tint_with_theme,
            icons: self.app_icon_visibility,
        }
    }
}

impl Appearance {
    pub(super) fn apply(self, cx: &mut App) {
        crate::workspace::apply_app_icons(self.icons, cx);
        let forced = match self.scheme {
            ColorSchemePref::Auto => None,
            ColorSchemePref::Light => Some(WindowAppearance::Light),
            ColorSchemePref::Dark => Some(WindowAppearance::Dark),
        };
        cx.set_window_appearance(forced);
        self.paint(forced.unwrap_or_else(|| cx.window_appearance()), cx);
    }

    pub(super) fn paint(self, appearance: WindowAppearance, cx: &mut App) {
        let mode = ThemeMode::from(appearance);
        if cx.theme().mode != mode {
            Theme::change(mode, None, cx);
        }
        let dark = mode.is_dark();
        let pair = |l, n| Hsla::from(rgb(if dark { n } else { l }));
        let surface = if dark { self.dark } else { self.light };
        let (paper, swatch) = surface.swatch(dark);
        let neutral = surface == SurfaceTheme::Neutral;
        let base = pair(0xffffff, 0x1e1e1e);
        let bg = if !self.glass {
            paper
        } else if neutral {
            base
        } else {
            base.blend(paper.opacity(if dark { 0.55 } else { 0.45 }))
        };
        let accent = if self.tint && !neutral {
            swatch
        } else {
            rgb(0x007aff).into()
        };
        let (black, white) = (Hsla::from(rgb(0x000000)), Hsla::from(rgb(0xffffff)));
        let ink = if dark { white } else { black };
        let layer = |a| bg.blend(ink.opacity(a));
        let fg = layer(0.85);
        let quiet = layer(if dark { 0.55 } else { 0.51 });
        let card = layer(if dark { 0.045 } else { 0.024 });
        let def_light = self.glass && neutral && !dark;
        let sep = if def_light {
            rgb(0xe6e6e6).into()
        } else {
            layer(if dark { 0.12 } else { 0.10 })
        };
        let (hover, pressed) = (layer(0.055), layer(0.095));
        let sel = if def_light {
            rgb(0xe3edff).into()
        } else {
            bg.blend(accent.opacity(if dark { 0.25 } else { 0.11 }))
        };
        let rail = if self.glass && neutral {
            pair(0xeeeef0, 0x242426)
        } else {
            layer(0.066)
        };
        let over_acc = if dark && !neutral && self.tint {
            black
        } else {
            white
        };
        let (acc_h, acc_p) = (
            accent.blend(ink.opacity(0.08)),
            accent.blend(black.opacity(0.18)),
        );
        let st_fg = if dark { black } else { white };
        let tone = |l, n| {
            let b = pair(l, n);
            (b, b.blend(ink.opacity(0.08)), b.blend(ink.opacity(0.15)))
        };
        Theme::update(cx, |theme| {
            let c = &mut theme.colors;
            c.background = bg;
            c.foreground = fg;
            c.title_bar = bg;
            c.popover = bg;
            c.popover_foreground = fg;
            c.title_bar_border = sep;
            c.border = sep;
            c.window_border = sep;
            c.input = sep;
            c.sidebar_border = sep;
            c.table_row_border = sep;
            c.overlay = black.opacity(if dark { 0.46 } else { 0.22 });
            c.primary = accent;
            c.primary_foreground = over_acc;
            c.primary_hover = acc_h;
            c.primary_active = acc_p;
            c.button_primary = accent;
            c.button_primary_foreground = over_acc;
            c.button_primary_hover = acc_h;
            c.button_primary_active = acc_p;
            c.button = if dark { pressed } else { base };
            c.button_hover = hover;
            c.button_active = pressed;
            c.button_foreground = fg;
            (c.danger, c.danger_hover, c.danger_active) = tone(0xb42318, 0xff7168);
            (c.warning, c.warning_hover, c.warning_active) = tone(0x994400, 0xffb340);
            (c.success, c.success_hover, c.success_active) = tone(0x146b2c, 0x54d873);
            c.danger_foreground = st_fg;
            c.warning_foreground = st_fg;
            c.success_foreground = st_fg;
            c.green = c.success;
            c.secondary = card;
            c.secondary_hover = hover;
            c.secondary_active = pressed;
            c.secondary_foreground = fg;
            c.button_secondary = card;
            c.button_secondary_hover = hover;
            c.button_secondary_active = pressed;
            c.button_secondary_foreground = fg;
            c.group_box = layer(0.032);
            c.group_box_foreground = fg;
            c.muted = hover;
            c.muted_foreground = quiet;
            c.ring = accent;
            c.caret = accent;
            c.selection = accent.opacity(0.28);
            c.switch = layer(0.16);
            c.switch_thumb = white;
            c.slider_bar = accent;
            c.progress_bar = accent;
            c.link = if self.tint && !neutral {
                accent
            } else {
                pair(0x0068da, 0x419cff)
            };
            c.link_hover = acc_h;
            c.link_active = acc_p;
            c.accent = sel;
            c.accent_foreground = fg;
            c.sidebar = rail;
            c.sidebar_foreground = rail.blend(ink.opacity(0.5));
            c.sidebar_accent = if def_light {
                rgb(0xcddbf3).into()
            } else {
                rail.blend(accent.opacity(0.16))
            };
            c.sidebar_accent_foreground = fg;
            c.sidebar_primary = accent;
            c.sidebar_primary_foreground = over_acc;
            c.list = bg;
            c.list_active = sel;
            c.list_active_border = accent;
            c.list_even = card;
            c.list_hover = hover;
            c.list_head = card;
            c.list_highlight_foreground = accent;
            c.tab = card;
            c.tab_bar = bg;
            c.tab_foreground = quiet;
            c.tab_active = bg;
            c.tab_active_foreground = fg;
            c.table = bg;
            c.table_active = sel;
            c.table_active_border = accent;
            c.table_even = card;
            c.table_hover = hover;
            c.table_head = card;
            c.table_head_foreground = fg;
            c.table_foot = card;
            c.table_foot_foreground = quiet;
            c.scrollbar_thumb = ink.opacity(0.27);
            c.scrollbar_thumb_hover = ink.opacity(0.42);
        });
        let (
            radius,
            link,
            link_hover,
            selection,
            muted,
            border,
            table_head,
            table_head_fg,
            table_hover,
            accent_bg,
        ) = {
            let t = cx.theme();
            (
                t.radius,
                t.link,
                t.link_hover,
                t.selection,
                t.muted,
                t.border,
                t.table_head,
                t.table_head_foreground,
                t.table_hover,
                t.accent,
            )
        };
        let mut table = StyleRefinement::default();
        table.corner_radii.top_left = Some(radius.into());
        table.corner_radii.top_right = Some(radius.into());
        table.corner_radii.bottom_left = Some(radius.into());
        table.corner_radii.bottom_right = Some(radius.into());
        let code_block = StyleRefinement {
            corner_radii: table.corner_radii.clone(),
            ..Default::default()
        };
        let table_head_style = StyleRefinement::default()
            .bg(table_head)
            .text_color(table_head_fg);
        let strong_color = ink.opacity(if dark { 0.96 } else { 0.98 });
        let tv_style = TextViewStyle::default()
            .with_foreground(fg)
            .with_muted_foreground(quiet)
            .with_link(link)
            .with_link_hover(link_hover)
            .with_selection(selection)
            .with_code_background(muted)
            .with_border(border)
            .with_code_block(code_block)
            .with_table(table)
            .with_table_head(table_head_style)
            .with_table_row_hover(table_hover)
            .with_inline_code(HighlightStyle {
                background_color: Some(accent_bg),
                ..Default::default()
            })
            .with_strong(HighlightStyle {
                color: Some(strong_color),
                ..Default::default()
            })
            .with_dark(dark);
        TextViewDefaults::new()
            .with_style(tv_style)
            .with_inherit_text_color(true)
            .install(cx);
    }
}
