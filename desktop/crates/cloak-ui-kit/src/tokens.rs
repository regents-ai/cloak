//! Layer 4: Shared design tokens, semantic posture tones, safe formatters,
//! `/break-ui` stress harness, dual Human+Agent details, QR cards, input caps,
//! and per-window lifecycle stores.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::Button,
    h_flex,
    input::{InputEvent, InputState, TextareaState},
};
use gpui_kit::*;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::controls::{Btn, CraftLayoutExt as _, PostureBanner, UiSurface, a11y_btn, h_row};

/// Single-source compile-time flag enabling dev-only `/break-ui` tooling and preview datasets.
pub const SHOW_BREAK_UI: bool = cfg!(any(debug_assertions, feature = "fixture-pilot"));

#[inline]
pub(crate) fn safe_px(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        fallback
    }
}

#[inline]
pub(crate) fn safe_nonneg_px(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        fallback
    }
}

#[inline]
pub(crate) fn clamp_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(crate) fn paint_poly(window: &mut Window, pts: &[Point<Pixels>], color: Hsla) {
    let mut pb = PathBuilder::fill();
    pb.add_polygon(pts, true);
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Cohesive semantic tokens derived from the active GPUI theme (Light/Dark + all Cloak palettes).
#[derive(Clone, Copy, Debug)]
pub struct ThemeTokens {
    pub dark: bool,
    pub canvas: Hsla,
    pub sidebar_surface: Hsla,
    pub card_surface: Hsla,
    pub control_surface: Hsla,
    pub nav_active_bg: Hsla,
    pub nav_active_fg: Hsla,
    pub nav_muted_fg: Hsla,
    pub border_subtle: Hsla,
    pub divider: Hsla,
    pub fg: Hsla,
    pub muted_fg: Hsla,
    pub accent: Hsla,
}

impl ThemeTokens {
    pub const RADIUS_INPUT: f32 = 6.0;
    pub const RADIUS_ROW: f32 = 8.0;
    pub const RADIUS_CARD: f32 = 10.0;
    pub const RADIUS_MODAL: f32 = 12.0;

    pub fn of(cx: &App) -> Self {
        let t = cx.theme();
        let dark = t.is_dark();
        let a = |d, l| if dark { d } else { l };
        let ink = Hsla::from(rgb(if dark { 0xFFFFFF } else { 0x000000 }));
        let sidebar_surface = t.sidebar;
        Self {
            dark,
            canvas: t.background,
            sidebar_surface,
            card_surface: t.secondary,
            control_surface: t.muted,
            nav_active_bg: sidebar_surface.blend(ink.opacity(a(0.11, 0.07))),
            nav_active_fg: t.foreground,
            nav_muted_fg: t.foreground.opacity(a(0.72, 0.76)),
            border_subtle: t.border,
            divider: t.foreground.opacity(a(0.08, 0.07)),
            fg: t.foreground,
            muted_fg: t.muted_foreground,
            accent: t.primary,
        }
    }

    pub fn tabular_nums() -> FontFeatures {
        static TNUM: LazyLock<FontFeatures> =
            LazyLock::new(|| FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]));
        TNUM.clone()
    }
}

/// Extracts a stable accessibility identifier (`AXIdentifier` / `AutomationId` / AT-SPI id)
/// from a string-backed [`ElementId`] (`Name` or `NamedInteger`).
pub fn a11y_id_from_element_id(id: &ElementId) -> Option<SharedString> {
    match id {
        ElementId::Name(name) => Some(name.clone()),
        ElementId::NamedInteger(name, ix) => Some(format!("{name}-{ix}").into()),
        _ => None,
    }
}

/// Strict color discipline for notice banners and status indicators (`docs/design-guide.md §2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    Neutral,
    InfoBlue,
    LiveGreen,
    SecurityOrange,
    ErrorRed,
}

impl NoticeTone {
    pub fn border_hex(self, dark: bool) -> u32 {
        let (d, l) = match self {
            Self::Neutral => (0x3A3A3C, 0xD1D1D6),
            Self::InfoBlue => (0x0A84FF, 0x007AFF),
            Self::LiveGreen => (0x30D158, 0x34C759),
            Self::SecurityOrange => (0xFF9F0A, 0xFF9500),
            Self::ErrorRed => (0xFF453A, 0xFF3B30),
        };
        if dark { d } else { l }
    }

    pub fn border_color(self, cx: &App) -> Rgba {
        rgb(self.border_hex(cx.theme().is_dark()))
    }

    pub fn subtle_border(self, cx: &App) -> Hsla {
        let tok = ThemeTokens::of(cx);
        if self == Self::Neutral {
            tok.border_subtle
        } else {
            Hsla::from(self.border_color(cx)).opacity(if tok.dark { 0.48 } else { 0.38 })
        }
    }
}

/// Semantic privacy posture tones paired with explicit non-color shape markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivacyBadgeTone {
    LocalOnly,
    AnonymousTor,
    PrivateCloud,
    Caution,
    Neutral,
}

impl PrivacyBadgeTone {
    const fn meta(self) -> (NoticeTone, u32, &'static str) {
        match self {
            Self::LocalOnly => (NoticeTone::LiveGreen, 0x34C759, "[L]"),
            Self::AnonymousTor => (NoticeTone::InfoBlue, 0x007AFF, "[T]"),
            Self::PrivateCloud => (NoticeTone::SecurityOrange, 0xFF9500, "[C]"),
            Self::Caution => (NoticeTone::ErrorRed, 0xFF3B30, "[!]"),
            Self::Neutral => (NoticeTone::Neutral, 0x8E8E93, "[-]"),
        }
    }

    pub const fn notice_tone(self) -> NoticeTone {
        self.meta().0
    }

    pub const fn accent_hex(self) -> u32 {
        self.meta().1
    }

    pub fn accent_color(self, cx: &App) -> Rgba {
        self.notice_tone().border_color(cx)
    }

    pub const fn shape_marker(self) -> &'static str {
        self.meta().2
    }
}

/// Standard Element Tier (`docs/design-guide.md §4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementTier {
    Surface,
    Group,
    Row,
    Action,
    Notice,
}

impl ElementTier {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Surface => "Surface",
            Self::Group => "Group",
            Self::Row => "Row",
            Self::Action => "Action",
            Self::Notice => "Notice",
        }
    }
}

/// Metadata copied on demand via `Settings -> Advanced -> Show agent controls`.
#[derive(Debug, Clone)]
pub struct AgentDetailsSpec {
    pub element_id: &'static str,
    pub tier: ElementTier,
    pub boundary: &'static str,
    pub mcp_tools: &'static [&'static str],
}

impl AgentDetailsSpec {
    fn tools_csv(&self) -> String {
        if self.mcp_tools.is_empty() {
            "none".into()
        } else {
            self.mcp_tools.join(", ")
        }
    }

    pub fn markdown_summary(&self) -> String {
        let (id, tier, boundary) = (self.element_id, self.tier.label(), self.boundary);
        format!(
            "Element: `{id}` ({tier})\nBoundary: {boundary}\nMCP tools: {}",
            self.tools_csv()
        )
    }

    fn copy_text(&self, cli: Option<&str>, endpoint: Option<&str>) -> String {
        let mut out = self.markdown_summary();
        for (label, opt) in [("CLI", cli), ("Endpoint", endpoint)] {
            if let Some(val) = opt.map(str::trim).filter(|s| !s.is_empty()) {
                out.push_str(&format!("\n{label}: `{val}`"));
            }
        }
        out
    }

    fn copy_badge(
        id: impl Into<ElementId>,
        element_id: &'static str,
        payload: String,
        is_context: bool,
        enabled: bool,
        cx: &App,
    ) -> Option<Button> {
        let border = NoticeTone::InfoBlue.border_color(cx);
        let kind = if is_context { "Context" } else { "Details" };
        enabled.then(|| {
            a11y_btn(id)
                .xsmall()
                .outline()
                .h_auto()
                .px(px(5.))
                .py(px(2.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .border_color(border)
                .accessibility_label(format!("Agent {kind}: {element_id} — click to copy"))
                .tooltip("Copy for agent")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()));
                })
                .child(Icon::new(IconName::Bot).xsmall())
        })
    }

    pub fn badge(
        &self,
        id: impl Into<ElementId>,
        cli: Option<&str>,
        endpoint: Option<&str>,
        enabled: bool,
        cx: &App,
    ) -> Option<Button> {
        let md = self.copy_text(cli, endpoint);
        Self::copy_badge(id, self.element_id, md, false, enabled, cx)
    }

    pub fn context_badge(
        id: impl Into<ElementId>,
        element_id: &'static str,
        agent_markdown: String,
        enabled: bool,
        cx: &App,
    ) -> Option<Button> {
        Self::copy_badge(id, element_id, agent_markdown, true, enabled, cx)
    }

    pub fn strip(&self, on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Div {
        let copy = Btn::ghost(
            format!("agent-copy-{}", self.element_id),
            "Copy for agent",
            on_copy,
        )
        .accessibility_label(format!("Copy agent details for {}", self.element_id));
        h_row(8.).justify_end().child(copy)
    }
}

/// Safe, drift-free string, plural, byte, and micro-USD formatters.
pub struct Format;

impl Format {
    pub const fn pick<'a>(cond: bool, t: &'a str, f: &'a str) -> &'a str {
        if cond { t } else { f }
    }

    pub fn pipe_parse<T>(rows: &[&str], min_cols: usize, f: impl Fn(&[&str]) -> T) -> Vec<T> {
        rows.iter()
            .map(|raw| raw.split('|').collect::<Vec<_>>())
            .filter(|p| p.len() >= min_cols)
            .map(|p| f(&p))
            .collect()
    }

    fn graphemes_if_over(input: &str, max_chars: usize) -> Option<Vec<&str>> {
        let g: Vec<&str> = input.graphemes(true).collect();
        (g.len() > max_chars).then_some(g)
    }

    pub fn middle_truncate(input: &str, max_chars: usize) -> String {
        if max_chars < 3 {
            return Self::end_truncate(input, max_chars);
        }
        let Some(g) = Self::graphemes_if_over(input, max_chars) else {
            return input.to_owned();
        };
        let head = (max_chars - 1) / 2;
        let tail = g.len() - (max_chars - 1 - head);
        format!("{}…{}", g[..head].concat(), g[tail..].concat())
    }

    pub fn end_truncate(input: &str, max_chars: usize) -> String {
        if max_chars == 0 {
            return String::new();
        }
        let Some(g) = Self::graphemes_if_over(input, max_chars) else {
            return input.to_owned();
        };
        format!("{}…", g[..max_chars - 1].concat())
    }

    pub fn plural(count: usize, singular: &str, plural: &str) -> String {
        if count == 1 {
            format!("1 {singular}")
        } else {
            format!("{} {plural}", Self::thousands(count as u64))
        }
    }

    pub fn thousands(n: u64) -> String {
        let s = n.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (idx, ch) in s.chars().enumerate() {
            if idx > 0 && (s.len() - idx).is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }

    pub fn bytes(bytes: u64) -> String {
        [
            (1 << 40, "TB"),
            (1 << 30, "GB"),
            (1 << 20, "MB"),
            (1 << 10, "KB"),
        ]
        .into_iter()
        .find(|&(u, _)| bytes >= u)
        .map_or_else(
            || format!("{bytes} B"),
            |(u, l)| format!("{:.1} {l}", bytes as f64 / u as f64),
        )
    }

    pub fn usd_micros(micros: u64) -> String {
        if (1..=99).contains(&micros) {
            return "<$0.0001".to_owned();
        }
        let (dollars, cents) = (micros / 1_000_000, (micros % 1_000_000) / 10_000);
        if dollars == 0 && cents == 0 && !micros.is_multiple_of(10_000) {
            format!("$0.{:04}", micros / 100)
        } else {
            format!("${}.{:02}", Self::thousands(dollars), cents)
        }
    }

    pub fn countdown(secs: i64) -> String {
        let s = secs.max(0);
        if s < 60 {
            format!("{s}s")
        } else if s < 3_600 {
            format!("{}m {:02}s", s / 60, s % 60)
        } else {
            format!("{}h {:02}m", s / 3_600, (s % 3_600) / 60)
        }
    }

    /// Converts a Rust enum/identifier name (PascalCase or snake_case) into clean human text
    /// so UI never prints raw `{:?}` Debug identifiers.
    pub fn humanize_enum(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len() + 4);
        let mut prev_ld = false;
        for ch in raw.trim().chars() {
            if ch == '_' || ch == '-' {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                prev_ld = false;
                continue;
            }
            if ch.is_ascii_uppercase() && prev_ld && !out.ends_with(' ') {
                out.push(' ');
            }
            if out.is_empty() {
                out.extend(ch.to_uppercase());
            } else {
                out.extend(ch.to_lowercase());
            }
            prev_ld = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
        out
    }
}

/// Dev-only `/break-ui` data-boundary stress mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BreakUiMode {
    #[default]
    Normal,
    WorstCase,
    Empty,
    One,
    Huge,
}

impl BreakUiMode {
    pub const ALL: &'static [Self] = &[
        Self::Normal,
        Self::WorstCase,
        Self::Empty,
        Self::One,
        Self::Huge,
    ];

    const fn meta(self) -> (&'static str, &'static str) {
        match self {
            Self::Normal => ("Live", "break-ui-normal"),
            Self::WorstCase => ("Worst case", "break-ui-worst"),
            Self::Empty => ("Empty", "break-ui-empty"),
            Self::One => ("One", "break-ui-one"),
            Self::Huge => ("1,000 rows", "break-ui-huge"),
        }
    }

    pub const fn label(self) -> &'static str {
        self.meta().0
    }

    pub const fn id(self) -> &'static str {
        self.meta().1
    }
}

/// Shared `/break-ui` worst-case fixtures, per-window store, toolbar, and preview banner.
pub struct BreakUiHarness;

impl BreakUiHarness {
    pub const WORST_NAME: &'static str =
        "Aleksandra Wiśniewska-Kowalczyk · 日本語ドキュメント · Tiếng Việt";
    pub const WORST_EMAIL: &'static str =
        "bartholomew.fitzgerald@northwind-industries-holdings.example.com";
    pub const WORST_URL: &'static str = "https://huggingface.co/northwind-holdings/DeepSeek-V4.1-GGUF/resolve/9f8e7d6c/model-01.gguf";
    pub const WORST_HASH: &'static str =
        "sha256:9f4e2a8c7d10b4c6f891a2e554d0c7e138b6a192e5f0d8a3c4b712e904a6c11f";
    pub const WORST_CJK_RTL: &'static str = "日本語・한국어・Tiếng Việt Kiểm Tra · مرحبا بالعالم";
    pub const WORST_ZWJ_EMOJI: &'static str = "👩🏽‍💻 Priya";
    pub const WORST_VIETNAMESE: &'static str = "Đặng Thị Ngọc Hân";
    pub const WORST_SHORT_NAME: &'static str = "J";
    pub const WORST_SUFFIX_NAME: &'static str = "Christopher Alexander Montgomery III";
    pub const WORST_MARKUP: &'static str = "<script>alert(1)</script> **bold**";
    pub const WORST_MULTILINE: &'static str = "Line one\nLine two";

    pub fn bind_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
        if SHOW_BREAK_UI {
            WindowStore::ensure_eviction::<BreakUiMode, GlobalBreakUiStore>(window_id, window, cx);
        }
    }

    pub fn mode_for(window_id: &str, cx: &App) -> BreakUiMode {
        cx.try_global::<GlobalBreakUiStore>()
            .filter(|_| SHOW_BREAK_UI)
            .map(|g| g.0.read_for(window_id))
            .unwrap_or_default()
    }

    pub fn set_mode_for(window_id: &str, mode: BreakUiMode, cx: &mut App) -> BreakUiMode {
        if !SHOW_BREAK_UI {
            return BreakUiMode::Normal;
        }
        let slot = cx
            .default_global::<GlobalBreakUiStore>()
            .0
            .entry_mut(window_id);
        std::mem::replace(slot, mode)
    }

    pub fn toolbar(
        id_prefix: &'static str,
        current: BreakUiMode,
        on_select: impl Fn(&BreakUiMode, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let (cb, t) = (Rc::new(on_select), cx.theme());
        h_flex()
            .id(format!("{id_prefix}-break-ui-bar"))
            .aria_label("BreakUI stress mode")
            .max_w_full()
            .flex_wrap()
            .gap_0p5()
            .p_0p5()
            .card_chrome(ThemeTokens::RADIUS_ROW, t.secondary, t.border)
            .children(BreakUiMode::ALL.iter().copied().map(move |m| {
                let cb = cb.clone();
                let id = format!("{id_prefix}-{}", m.id());
                Btn::choice(id, m.label(), current == m, move |_, w, cx| cb(&m, w, cx))
            }))
    }

    pub fn preview_banner(mode: BreakUiMode, detail: impl Into<SharedString>, cx: &App) -> Div {
        let title = format!("BreakUI Preview ({})", mode.label());
        PostureBanner::note(NoticeTone::InfoBlue, title, detail, cx)
    }
}

/// Shared text-field character caps and safe input guards.
pub struct InputCap;

impl InputCap {
    pub const SHORT: usize = 128;
    pub const NAME: usize = 256;
    pub const PATH: usize = 4_096;
    pub const PROMPT: usize = 16_384;
    pub const LONG: usize = 65_536;

    pub fn cap_input(state: InputState, max_chars: usize) -> InputState {
        state.validate(move |text, _| {
            !text.contains(['\n', '\r'])
                && (text.len() <= max_chars || scalar_len(text) <= max_chars)
        })
    }

    pub fn capped_input(
        window: &mut Window,
        cx: &mut Context<InputState>,
        placeholder: impl Into<SharedString>,
        max_chars: usize,
    ) -> InputState {
        Self::cap_input(
            InputState::new(window, cx).placeholder(placeholder),
            max_chars,
        )
    }

    pub fn capped_textarea(
        window: &mut Window,
        cx: &mut App,
        placeholder: impl Into<SharedString>,
        rows: usize,
        max_chars: usize,
    ) -> Entity<TextareaState> {
        let ph: SharedString = placeholder.into();
        let ent = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(rows)
                .soft_wrap(true)
                .placeholder(ph)
        });
        let (sub, _) = Self::cap_textarea(&ent, max_chars, window, cx, |_, _| {});
        sub.detach();
        ent
    }

    pub fn cap_textarea(
        textarea: &Entity<TextareaState>,
        max_chars: usize,
        window: &mut Window,
        cx: &mut App,
        mut on_change: impl FnMut(bool, &mut App) + 'static,
    ) -> (Subscription, TextareaCapGuard) {
        let guard = TextareaCapGuard::default();
        let _ = guard.sync(textarea.read(cx).value().as_ref());
        let sub_guard = guard.clone();
        let sub = window.subscribe(textarea, cx, move |state, ev: &InputEvent, window, cx| {
            if !matches!(ev, InputEvent::Change) || state.read(cx).is_composing() {
                return;
            }
            let current = state.read(cx).value();
            if let Some(prev) = sub_guard.check_or_update(current.as_ref(), max_chars) {
                state.update(cx, |st, cx| st.set_value(prev, window, cx));
                on_change(true, cx);
            } else {
                on_change(false, cx);
            }
        });
        (sub, guard)
    }
}

fn scalar_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

/// Tracks the last accepted text & Unicode scalar count for [`InputCap::cap_textarea`].
#[derive(Clone, Default)]
pub struct TextareaCapGuard(Arc<Mutex<(String, usize)>>);

impl TextareaCapGuard {
    fn check_or_update(&self, current: &str, max_chars: usize) -> Option<String> {
        let new_chars = scalar_len(current);
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if new_chars > max_chars && new_chars > g.1 {
            return Some(g.0.clone());
        }
        g.0.clear();
        g.0.push_str(current);
        g.1 = new_chars;
        None
    }

    pub fn sync(&self, value: &str) -> String {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.1 = scalar_len(value);
        std::mem::replace(&mut g.0, value.to_owned())
    }

    pub fn set_value(
        &self,
        textarea: &Entity<TextareaState>,
        value: String,
        window: &mut Window,
        cx: &mut App,
    ) -> String {
        let prev = self.sync(&value);
        textarea.update(cx, |st, cx| st.set_value(value, window, cx));
        prev
    }
}

const QR_QUIET_MODULES: usize = 4;

/// Monochrome QR symbol matrix (`size × size` modules, row-major, `true` = dark).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    #[inline]
    pub fn is_valid(&self) -> bool {
        self.size > 0 && self.size.checked_mul(self.size) == Some(self.modules.len())
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        x < self.size
            && y < self.size
            && y.checked_mul(self.size)
                .and_then(|r| r.checked_add(x))
                .and_then(|i| self.modules.get(i))
                .copied()
                .unwrap_or(false)
    }
}

/// ISO/IEC 18004 camera-scannable QR encoder and high-contrast white quiet-zone card.
pub struct QrCard;

impl QrCard {
    pub fn encode(payload: &[u8]) -> Option<Arc<QrMatrix>> {
        if payload.is_empty() {
            return None;
        }
        let code = qrcode::QrCode::with_error_correction_level(payload, qrcode::EcLevel::M).ok()?;
        let (size, colors) = (code.width(), code.into_colors());
        let modules = colors
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect();
        let matrix = QrMatrix { size, modules };
        matrix.is_valid().then(|| Arc::new(matrix))
    }

    pub fn render(
        id: impl Into<ElementId>,
        matrix: Option<Arc<QrMatrix>>,
        target_px: f32,
        cx: &App,
    ) -> AnyElement {
        let Some(matrix) = matrix.filter(|m| m.is_valid()) else {
            return UiSurface::quiet("QR payload exceeds capacity — copy link instead.", cx)
                .into_any_element();
        };
        let total = matrix.size + QR_QUIET_MODULES * 2;
        let min_cell = if total <= 57 { 3.0 } else { 2.5 };
        let cell = (safe_px(target_px, 184.0).min(512.0) / total as f32)
            .floor()
            .max(min_cell);
        let side = cell * total as f32;
        let qr_canvas = canvas(
            |b, _, _| b,
            move |b, _, w, _| {
                w.paint_quad(fill(b, rgb(0xFFFFFF)));
                for y in 0..matrix.size {
                    let mut x = 0;
                    while x < matrix.size {
                        if !matrix.get(x, y) {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < matrix.size && matrix.get(x, y) {
                            x += 1;
                        }
                        let off = |u| px((QR_QUIET_MODULES + u) as f32 * cell);
                        let origin = point(b.origin.x + off(start), b.origin.y + off(y));
                        let sz = size(px((x - start) as f32 * cell), px(cell));
                        w.paint_quad(fill(Bounds::new(origin, sz), rgb(0x000000)));
                    }
                }
            },
        )
        .size(px(side))
        .flex_shrink_0();
        div()
            .id(id)
            .role(Role::Image)
            .aria_label("QR code")
            .p_1p5()
            .card_chrome(
                ThemeTokens::RADIUS_CARD,
                rgb(0xFFFFFF).into(),
                cx.theme().border,
            )
            .flex_shrink_0()
            .child(qr_canvas)
            .into_any_element()
    }
}

/// Per-window entity registry for stateful child Sphere views.
pub struct SphereViewRegistry<V: 'static> {
    pub views: BTreeMap<EntityId, Entity<V>>,
}

impl<V: 'static> Default for SphereViewRegistry<V> {
    fn default() -> Self {
        Self {
            views: BTreeMap::new(),
        }
    }
}

impl<V: 'static> Global for SphereViewRegistry<V> {}

impl<V: 'static> SphereViewRegistry<V> {
    pub fn get_or_insert(
        ws_id: EntityId,
        cx: &mut App,
        build: impl FnOnce(&mut Context<V>) -> V,
    ) -> Entity<V> {
        if let Some(existing) = Self::get(ws_id, cx) {
            return existing;
        }
        let created = cx.new(build);
        cx.default_global::<Self>()
            .views
            .insert(ws_id, created.clone());
        created
    }

    pub fn get(ws_id: EntityId, cx: &App) -> Option<Entity<V>> {
        cx.try_global::<Self>()
            .and_then(|reg| reg.views.get(&ws_id).cloned())
    }

    pub fn remove(ws_id: EntityId, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|reg, _| {
                reg.views.remove(&ws_id);
            });
        }
    }
}

pub struct WindowStateStore<T> {
    pub windows: BTreeMap<String, T>,
    pub bound_windows: BTreeMap<String, WindowId>,
    pub window_subs: BTreeMap<String, Vec<Subscription>>,
}

impl<T> Default for WindowStateStore<T> {
    fn default() -> Self {
        Self {
            windows: BTreeMap::new(),
            bound_windows: BTreeMap::new(),
            window_subs: BTreeMap::new(),
        }
    }
}

impl<T> WindowStateStore<T> {
    fn evict(&mut self, key: &str) -> Option<T> {
        self.window_subs.remove(key);
        self.windows.remove(key)
    }

    fn sub_slot(&mut self, window_id: &str) -> &mut Vec<Subscription> {
        self.window_subs.entry(window_id.to_owned()).or_default()
    }

    pub fn add_subscription(&mut self, window_id: &str, sub: Subscription) {
        self.sub_slot(window_id).push(sub);
    }

    pub fn extend_subscriptions(
        &mut self,
        window_id: &str,
        subs: impl IntoIterator<Item = Subscription>,
    ) {
        self.sub_slot(window_id).extend(subs);
    }
}

impl<T: Default> WindowStateStore<T> {
    pub fn read_for(&self, window_id: &str) -> T
    where
        T: Clone,
    {
        self.windows.get(window_id).cloned().unwrap_or_default()
    }

    pub fn entry_mut(&mut self, window_id: &str) -> &mut T {
        self.windows.entry(window_id.to_owned()).or_default()
    }
}

pub trait WindowStoreGlobal<T: 'static>: Global + Default + 'static {
    fn store(&self) -> &WindowStateStore<T>;
    fn store_mut(&mut self) -> &mut WindowStateStore<T>;
}

#[macro_export]
macro_rules! impl_window_store_global {
    (@impl $name:ident, $val:ty, $field:tt) => {
        impl gpui_kit::Global for $name {}
        impl $crate::WindowStoreGlobal<$val> for $name {
            fn store(&self) -> &$crate::WindowStateStore<$val> { &self.$field }
            fn store_mut(&mut self) -> &mut $crate::WindowStateStore<$val> { &mut self.$field }
        }
    };
    ($vis:vis $name:ident, $val:ty) => {
        #[derive(Default)]
        $vis struct $name { $vis inner: $crate::WindowStateStore<$val> }
        $crate::impl_window_store_global!(@impl $name, $val, inner);
    };
    (tuple $vis:vis $name:ident, $val:ty) => {
        #[derive(Default)]
        $vis struct $name($vis $crate::WindowStateStore<$val>);
        $crate::impl_window_store_global!(@impl $name, $val, 0);
    };
}

crate::impl_window_store_global!(tuple GlobalBreakUiStore, BreakUiMode);

#[derive(IntoElement)]
struct WindowMountHook<F: FnOnce(&mut Window, &mut App) + 'static>(F);

impl<F: FnOnce(&mut Window, &mut App) + 'static> RenderOnce for WindowMountHook<F> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.0)(window, cx);
        div()
    }
}

/// Window lifecycle hooks, global store eviction, and viewport-adaptive label helpers.
pub struct WindowStore;

impl WindowStore {
    pub fn entity_or_init<T: 'static, G: WindowStoreGlobal<Entity<T>>>(
        window_id: &str,
        cx: &mut App,
        init: impl FnOnce(&mut Context<T>) -> T,
    ) -> Entity<T> {
        if let Some(ent) = cx
            .try_global::<G>()
            .and_then(|g| g.store().windows.get(window_id).cloned())
        {
            return ent;
        }
        let ent = cx.new(init);
        cx.default_global::<G>()
            .store_mut()
            .windows
            .insert(window_id.to_owned(), ent.clone());
        ent
    }

    pub fn entity_for<T: Default + 'static, G: WindowStoreGlobal<Entity<T>>>(
        window_id: &str,
        cx: &mut App,
    ) -> Entity<T> {
        Self::entity_or_init::<T, G>(window_id, cx, |_| T::default())
    }

    pub fn mount_hook(on_mount: impl FnOnce(&mut Window, &mut App) + 'static) -> AnyElement {
        WindowMountHook(on_mount).into_any_element()
    }

    pub fn compact_label(window: &Window, full: &'static str, short: &'static str) -> &'static str {
        if window.viewport_size().width < window.rem_size() * 20. {
            short
        } else {
            full
        }
    }

    pub fn ensure_eviction<T: 'static, G: WindowStoreGlobal<T>>(
        window_id: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::ensure_eviction_with::<T, G>(window_id, window, cx, |_, _| {});
    }

    pub fn ensure_eviction_with<T: 'static, G: WindowStoreGlobal<T>>(
        window_id: &str,
        window: &mut Window,
        cx: &mut App,
        on_evict: impl Fn(&mut T, &mut App) + Clone + 'static,
    ) {
        let live_id = window.window_handle().window_id();
        let bound = cx
            .try_global::<G>()
            .and_then(|g| g.store().bound_windows.get(window_id).copied());
        if bound == Some(live_id) {
            return;
        }
        let (win_key, close_key, on_close) =
            (window_id.to_owned(), window_id.to_owned(), on_evict.clone());
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id != live_id {
                return;
            }
            if let Some(mut val) = cx
                .has_global::<G>()
                .then(|| {
                    cx.update_global::<G, Option<T>>(|g, _| {
                        let s = g.store_mut();
                        if s.bound_windows.get(&close_key) != Some(&closed_id) {
                            return None;
                        }
                        s.bound_windows.remove(&close_key);
                        s.evict(&close_key)
                    })
                })
                .flatten()
            {
                on_close(&mut val, cx);
            }
        });
        let s = cx.default_global::<G>().store_mut();
        let prev = s
            .bound_windows
            .insert(win_key.clone(), live_id)
            .filter(|&p| p != live_id)
            .and_then(|_| s.evict(&win_key));
        s.sub_slot(&win_key).push(close_sub);
        if let Some(mut val) = prev {
            on_evict(&mut val, cx);
        }
    }
}
