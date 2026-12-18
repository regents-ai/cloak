//! Cloak 0.11.6–0.11.7 appearance. The sample tiles and the live theme share the same swatches.
use super::schema::{ColorSchemePref, InterfaceStylePref, PersistedSettings, SurfaceTheme};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::{App, Hsla, WindowAppearance, rgb};

const DEFAULT_ACCENT: u32 = 0x007aff;

impl SurfaceTheme {
    pub(super) fn swatch(self, dark: bool) -> (Hsla, Hsla) {
        // AppSettings.swift: previewCanvas, darkDefaultCanvas and accentRGB.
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
    #[cfg(target_os = "macos")]
    icons: super::AppIconVisibility,
}

impl PersistedSettings {
    pub(super) fn palette(&self, dark: bool) -> SurfaceTheme {
        let (chosen, options) = if dark {
            (self.dark_theme, SurfaceTheme::DARK_OPTIONS)
        } else {
            (self.light_theme, SurfaceTheme::LIGHT_OPTIONS)
        };
        if options.contains(&chosen) {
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
            #[cfg(target_os = "macos")]
            icons: self.app_icon_visibility,
        }
    }
}

impl Appearance {
    pub(super) fn apply(self, cx: &mut App) {
        #[cfg(target_os = "macos")]
        crate::workspace::apply_app_icons(self.icons, cx);
        // The native title bar, borders and sheets follow the app's choice.
        // Clear a forced mode before asking macOS for its current appearance.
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
        // Kit loads its own defaults when switching modes. Project Cloak's colors
        // afterwards so components, text, scrollbars and all windows stay in sync.
        if cx.theme().mode != mode {
            Theme::change(mode, None, cx);
        }
        let dark = mode.is_dark();
        let pair = |light, night| Hsla::from(rgb(if dark { night } else { light }));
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
            #[cfg(target_os = "macos")]
            let hex = cloak_platform::macos::control_accent_rgb().unwrap_or(DEFAULT_ACCENT);
            #[cfg(not(target_os = "macos"))]
            let hex = DEFAULT_ACCENT;
            rgb(hex).into()
        };
        let black = Hsla::from(rgb(0x000000));
        let white = Hsla::from(rgb(0xffffff));
        let ink = if dark { white } else { black };
        let layer = |amount| bg.blend(ink.opacity(amount));
        let fg = layer(0.85);
        let quiet = layer(if dark { 0.55 } else { 0.51 });
        let card = layer(if dark { 0.045 } else { 0.024 });
        let default_light = self.glass && neutral && !dark;
        let separator = if default_light {
            rgb(0xe6e6e6).into()
        } else {
            layer(if dark { 0.12 } else { 0.10 })
        };
        let hover = layer(0.055);
        let pressed = layer(0.095);
        let default_selection = default_light && accent == Hsla::from(rgb(DEFAULT_ACCENT));
        let selected = if default_selection {
            rgb(0xe3edff).into()
        } else {
            bg.blend(accent.opacity(if dark { 0.25 } else { 0.11 }))
        };
        let rail = if self.glass && neutral {
            pair(0xeeeef0, 0x242426)
        } else {
            layer(0.066)
        };
        let over_accent = if dark && !neutral && self.tint {
            black
        } else {
            white
        };
        let accent_hover = accent.blend(ink.opacity(0.08));
        let accent_pressed = accent.blend(black.opacity(0.18));
        Theme::update(cx, |theme| {
            let c = &mut theme.colors;
            c.background = bg;
            c.foreground = fg;
            c.title_bar = bg;
            c.title_bar_border = separator;
            c.border = separator;
            c.window_border = separator;
            c.overlay = black.opacity(if dark { 0.46 } else { 0.22 });
            c.popover = bg;
            c.popover_foreground = fg;
            c.primary = accent;
            c.primary_foreground = over_accent;
            c.primary_hover = accent_hover;
            c.primary_active = accent_pressed;
            c.button_primary = accent;
            c.button_primary_foreground = over_accent;
            c.button_primary_hover = accent_hover;
            c.button_primary_active = accent_pressed;
            c.button = if dark { pressed } else { base };
            c.button_hover = hover;
            c.button_active = pressed;
            c.button_foreground = fg;
            // These also carry status text on the canvas, with a separate foreground
            // reserved for labels on solid action buttons.
            c.danger = pair(0xb42318, 0xff7168);
            c.danger_foreground = if dark { black } else { white };
            c.danger_hover = c.danger.blend(ink.opacity(0.08));
            c.danger_active = c.danger.blend(ink.opacity(0.15));
            c.warning = pair(0x994400, 0xffb340);
            c.warning_foreground = c.danger_foreground;
            c.warning_hover = c.warning.blend(ink.opacity(0.08));
            c.warning_active = c.warning.blend(ink.opacity(0.15));
            c.success = pair(0x146b2c, 0x54d873);
            c.success_foreground = c.danger_foreground;
            c.success_hover = c.success.blend(ink.opacity(0.08));
            c.success_active = c.success.blend(ink.opacity(0.15));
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
            c.input = separator;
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
            c.link_hover = accent_hover;
            c.link_active = accent_pressed;
            c.accent = selected;
            c.accent_foreground = fg;
            c.sidebar = rail;
            c.sidebar_foreground = rail.blend(ink.opacity(0.5));
            c.sidebar_border = separator;
            c.sidebar_accent = if default_selection {
                rgb(0xcddbf3).into()
            } else {
                rail.blend(accent.opacity(0.16))
            };
            c.sidebar_accent_foreground = fg;
            c.sidebar_primary = accent;
            c.sidebar_primary_foreground = over_accent;
            c.list = bg;
            c.list_active = selected;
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
            c.table_active = selected;
            c.table_active_border = accent;
            c.table_even = card;
            c.table_hover = hover;
            c.table_head = card;
            c.table_head_foreground = fg;
            c.table_foot = card;
            c.table_foot_foreground = quiet;
            c.table_row_border = separator;
            c.scrollbar_thumb = ink.opacity(0.27);
            c.scrollbar_thumb_hover = ink.opacity(0.42);
        });
    }
}
