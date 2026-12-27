//! Cloak 0.11.6–0.11.7 appearance. The sample tiles and the live theme share the same swatches.
use super::schema::{ColorSchemePref, InterfaceStylePref, PersistedSettings, SurfaceTheme};
use crate::shared_shell::tray::apply_app_icons;
use gpui_kit::base::{TextViewDefaults, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::{App, HighlightStyle, Hsla, StyleRefinement, Styled as _, WindowAppearance, rgb};

impl SurfaceTheme {
    pub(super) fn swatch(self, dark: bool) -> (Hsla, Hsla) {
        const DARK_BLUE_ACCENT: u32 = 0x248aff;
        let (paper, accent) = match (self, dark) {
            (Self::WarmPaper, false) => (0xfaf2e3, 0x963a15),
            (Self::CoastalLinen, false) => (0xf0f5f7, 0x005e6a),
            (Self::HighContrast, false) => (0xffffff, 0x124bbd),
            (Self::AbyssalSlate, true) => (0x121c29, 0x29c79e),
            (Self::WarmCharcoal, true) => (0x211c1a, 0xeb9938),
            (Self::OledMidnight, true) => (0x0a0a0d, DARK_BLUE_ACCENT),
            (_, false) => (0xf5f5f7, 0x0051b7),
            (_, true) => (0x1c1f24, DARK_BLUE_ACCENT),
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
        let (c, o) = if dark {
            (self.dark_theme, SurfaceTheme::DARK_OPTIONS)
        } else {
            (self.light_theme, SurfaceTheme::LIGHT_OPTIONS)
        };
        if o.contains(&c) {
            c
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
        apply_app_icons(self.icons, cx);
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
        let surf = if dark { self.dark } else { self.light };
        let (paper, swatch) = surf.swatch(dark);
        let neutral = surf == SurfaceTheme::Neutral;
        let base = pair(0xffffff, 0x1e1e1e);
        let bg = if !self.glass {
            paper
        } else if neutral {
            base
        } else {
            base.blend(paper.opacity(if dark { 0.55 } else { 0.45 }))
        };
        let acc = if self.tint && !neutral {
            swatch
        } else {
            SurfaceTheme::Neutral.swatch(dark).1
        };
        let (blk, wht) = (Hsla::from(rgb(0x000000)), Hsla::from(rgb(0xffffff)));
        let ink = if dark { wht } else { blk };
        let layer = |a| bg.blend(ink.opacity(a));
        let (fg, quiet) = (layer(0.85), layer(if dark { 0.68 } else { 0.66 }));
        let card = layer(if dark { 0.045 } else { 0.024 });
        let def_l = self.glass && neutral && !dark;
        let sep = if def_l {
            rgb(0xe6e6e6).into()
        } else {
            layer(if dark { 0.12 } else { 0.10 })
        };
        let (hov, prs) = (layer(0.055), layer(0.095));
        let ctrl_track = layer(if dark { 0.075 } else { 0.055 });
        let sel = if def_l {
            rgb(0xe3edff).into()
        } else {
            bg.blend(acc.opacity(if dark { 0.21 } else { 0.11 }))
        };
        let rail = if self.glass && neutral {
            pair(0xeeeef0, 0x242426)
        } else {
            layer(0.066)
        };
        let over = if dark { blk } else { wht };
        let (button, label, shade) =
            if dark && (!self.tint || neutral || surf == SurfaceTheme::OledMidnight) {
                (Hsla::from(rgb(0x007aff)), wht, blk)
            } else {
                (acc, over, ink)
            };
        let (ah, ap) = (acc.blend(ink.opacity(0.08)), acc.blend(ink.opacity(0.15)));
        let tone = |l, n| {
            let b = pair(l, n);
            (b, b.blend(ink.opacity(0.08)), b.blend(ink.opacity(0.15)))
        };
        Theme::update(cx, |theme| {
            let c = &mut theme.colors;
            macro_rules! set_c {
                ($v:expr => $($f:ident),+) => { $(c.$f = $v;)+ };
            }
            set_c!(bg => background, title_bar, popover, list, tab_bar, tab_active, table);
            set_c!(fg => foreground, popover_foreground, button_foreground, secondary_foreground,
                button_secondary_foreground, group_box_foreground, accent_foreground,
                sidebar_accent_foreground, tab_active_foreground, table_head_foreground);
            set_c!(sep => title_bar_border, border, window_border, input, sidebar_border, table_row_border);
            set_c!(acc => primary, ring, caret, slider_bar, progress_bar,
                sidebar_primary, list_active_border, list_highlight_foreground, table_active_border);
            set_c!(card => secondary, group_box, list_even, list_head, tab, table_even, table_head, table_foot);
            set_c!(hov => secondary_hover, list_hover, table_hover);
            set_c!(ctrl_track => muted);
            c.secondary_active = prs;
            c.button_secondary = layer(if dark { 0.11 } else { 0.075 });
            set_c!(layer(if dark { 0.17 } else { 0.12 }) => button_hover, button_secondary_hover);
            set_c!(layer(if dark { 0.22 } else { 0.17 }) => button_active, button_secondary_active);
            set_c!(over => primary_foreground, sidebar_primary_foreground);
            set_c!(ah => primary_hover, link_hover);
            set_c!(ap => primary_active, link_active);
            c.button_primary = button;
            c.button_primary_foreground = label;
            c.button_primary_hover = button.blend(shade.opacity(0.08));
            c.button_primary_active = button.blend(shade.opacity(0.15));
            set_c!(sel => accent, list_active, table_active);
            set_c!(quiet => muted_foreground, tab_foreground, table_foot_foreground);
            set_c!(over => danger_foreground, warning_foreground, success_foreground);
            (c.danger, c.danger_hover, c.danger_active) = tone(0xa61e16, 0xff9387);
            (c.warning, c.warning_hover, c.warning_active) = tone(0x884000, 0xffac33);
            (c.success, c.success_hover, c.success_active) = tone(0x11632a, 0x30d158);
            c.green = c.success;
            c.overlay = blk.opacity(if dark { 0.46 } else { 0.22 });
            c.button = if dark { prs } else { base };
            c.selection = acc.opacity(0.28);
            c.switch = layer(0.16);
            c.switch_thumb = wht;
            c.link = acc;
            c.sidebar = rail;
            c.sidebar_foreground = rail.blend(ink.opacity(if dark { 0.68 } else { 0.66 }));
            c.sidebar_accent = if def_l {
                rgb(0xcddbf3).into()
            } else {
                rail.blend(acc.opacity(0.11))
            };
            c.scrollbar_thumb = ink.opacity(0.27);
            c.scrollbar_thumb_hover = ink.opacity(0.42);
        });
        let t = cx.theme();
        let rnd = StyleRefinement::default().rounded(t.radius);
        let hd = StyleRefinement::default()
            .bg(t.table_head)
            .text_color(t.table_head_foreground);
        let tv = TextViewStyle::default()
            .with_foreground(fg)
            .with_muted_foreground(quiet)
            .with_link(t.link)
            .with_link_hover(t.link_hover)
            .with_selection(t.selection)
            .with_code_background(t.muted)
            .with_border(t.border)
            .with_code_block(rnd.clone())
            .with_table(rnd)
            .with_table_head(hd)
            .with_table_row_hover(t.table_hover)
            .with_inline_code(HighlightStyle {
                background_color: Some(t.accent),
                ..Default::default()
            })
            .with_strong(HighlightStyle {
                color: Some(ink.opacity(if dark { 0.96 } else { 0.98 })),
                ..Default::default()
            })
            .with_dark(dark);
        TextViewDefaults::new()
            .with_style(tv)
            .with_inherit_text_color(true)
            .install(cx);
    }
}
