//! Layer 4: Shared design tokens, semantic posture tones, safe formatters,
//! `/break-ui` stress harness, dual Human+Agent details, QR cards, input caps,
//! and per-window lifecycle stores.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::controls::{Btn, PostureBanner, UiSurface};

/// Single-source compile-time flag enabling dev-only `/break-ui` tooling and preview datasets.
pub const SHOW_BREAK_UI: bool = cfg!(any(debug_assertions, feature = "fixture-pilot"));

/// Cohesive semantic tokens derived from the active GPUI theme (Light/Dark + all Cloak palettes).
///
/// Enforces calm neutral contrast (90%+ neutrals, varied radii by element size, subtle hairlines,
/// and tabular numerals for telemetry/financial data).
#[derive(Clone, Copy, Debug)]
pub struct ThemeTokens {
    pub dark: bool,
    pub canvas: Hsla,
    pub sidebar_surface: Hsla,
    pub card_surface: Hsla,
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
        let ink = if dark {
            Hsla::from(rgb(0xFFFFFF))
        } else {
            Hsla::from(rgb(0x000000))
        };
        let sidebar_surface = t
            .background
            .blend(ink.opacity(if dark { 0.035 } else { 0.022 }));
        let nav_active_bg = sidebar_surface.blend(ink.opacity(if dark { 0.11 } else { 0.07 }));
        let divider = t.foreground.opacity(if dark { 0.10 } else { 0.07 });
        Self {
            dark,
            canvas: t.background,
            sidebar_surface,
            card_surface: t.secondary,
            nav_active_bg,
            nav_active_fg: t.foreground,
            nav_muted_fg: t.foreground.opacity(if dark { 0.72 } else { 0.76 }),
            border_subtle: t.border,
            divider,
            fg: t.foreground,
            muted_fg: t.muted_foreground,
            accent: t.primary,
        }
    }

    /// Tabular numeral OpenType feature (`tnum`) so counts, prices, and timers never jitter.
    pub fn tabular_nums() -> FontFeatures {
        FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)]))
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
        match (self, dark) {
            (Self::Neutral, true) => 0x3A3A3C,
            (Self::Neutral, false) => 0xD1D1D6,
            (Self::InfoBlue, true) => 0x0A84FF,
            (Self::InfoBlue, false) => 0x007AFF,
            (Self::LiveGreen, true) => 0x30D158,
            (Self::LiveGreen, false) => 0x34C759,
            (Self::SecurityOrange, true) => 0xFF9230,
            (Self::SecurityOrange, false) => 0xFF8D28,
            (Self::ErrorRed, true) => 0xFF4245,
            (Self::ErrorRed, false) => 0xFF383C,
        }
    }
}

/// Okabe-Ito colorblind-safe privacy posture tones paired with explicit non-color shape markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivacyBadgeTone {
    LocalOnly,
    AnonymousTor,
    PrivateCloud,
    Caution,
    Neutral,
}

impl PrivacyBadgeTone {
    pub const fn accent_hex(self) -> u32 {
        match self {
            Self::LocalOnly => 0x009E73,
            Self::AnonymousTor => 0x56B4E9,
            Self::PrivateCloud => 0xE69F00,
            Self::Caution => 0xD55E00,
            Self::Neutral => 0x6B7280,
        }
    }

    pub const fn shape_marker(self) -> &'static str {
        match self {
            Self::LocalOnly => "[L]",
            Self::AnonymousTor => "[T]",
            Self::PrivateCloud => "[C]",
            Self::Caution => "[!]",
            Self::Neutral => "[-]",
        }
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

/// Metadata surfaced when `Settings -> Advanced -> Show Agent Tooltips` is enabled.
#[derive(Debug, Clone)]
pub struct AgentDetailsSpec {
    pub element_id: &'static str,
    pub tier: ElementTier,
    pub boundary: &'static str,
    pub mcp_tools: &'static [&'static str],
}

impl AgentDetailsSpec {
    pub fn markdown_summary(&self) -> String {
        let tools = if self.mcp_tools.is_empty() {
            "none".to_owned()
        } else {
            self.mcp_tools.join(", ")
        };
        format!(
            "Element: `{}` ({})\nBoundary: {}\nMCP tools: {}",
            self.element_id,
            self.tier.label(),
            self.boundary,
            tools
        )
    }

    pub fn tooltip_text(&self, cli: Option<&str>, endpoint: Option<&str>) -> String {
        let mut out = self.markdown_summary();
        if let Some(cmd) = cli.filter(|s| !s.trim().is_empty()) {
            out.push_str("\nCLI: `");
            out.push_str(cmd.trim());
            out.push('`');
        }
        if let Some(url) = endpoint.filter(|s| !s.trim().is_empty()) {
            out.push_str("\nEndpoint: `");
            out.push_str(url.trim());
            out.push('`');
        }
        out
    }

    fn tooltip_view(
        &self,
        cli: Option<&str>,
        endpoint: Option<&str>,
        copy_hint: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let header = format!("{} · {}", self.element_id, self.tier.label());
        let boundary = self.boundary.to_owned();
        let tools = if self.mcp_tools.is_empty() {
            "MCP: none".to_owned()
        } else {
            format!("MCP: {}", self.mcp_tools.join(", "))
        };
        let cli_line = cli
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("CLI: {s}"));
        let endpoint_line = endpoint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("Endpoint: {s}"));

        Tooltip::element(move |_, cx| {
            v_flex()
                .max_w(px(340.))
                .py_0p5()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(Icon::new(IconName::Bot).xsmall())
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().popover_foreground)
                                .child(header.clone()),
                        ),
                )
                .child(UiSurface::quiet(boundary.clone(), cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().popover_foreground)
                        .child(tools.clone()),
                )
                .when_some(cli_line.clone(), |el, line| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().popover_foreground)
                            .child(line),
                    )
                })
                .when_some(endpoint_line.clone(), |el, line| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().popover_foreground)
                            .child(line),
                    )
                })
                .when(copy_hint, |el| {
                    el.child(UiSurface::quiet("Click to copy for agent", cx))
                })
        })
        .build(window, cx)
    }

    /// Compact opt-in hover/copy Agent Details badge. Returns `None` when disabled.
    pub fn badge(
        &self,
        id: impl Into<ElementId>,
        cli: Option<&str>,
        endpoint: Option<&str>,
        enabled: bool,
        cx: &App,
    ) -> Option<Button> {
        if !enabled {
            return None;
        }
        let copy_md = self.tooltip_text(cli, endpoint);
        let tip_text = format!("{copy_md}\nClick to copy for agent");
        let a11y_label = format!("Agent Details: {} — click to copy", self.element_id);
        Some(
            Button::new(id)
                .xsmall()
                .outline()
                .h_auto()
                .px(px(5.))
                .py(px(2.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
                .accessibility_label(a11y_label)
                .tooltip(tip_text)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_md.clone()));
                })
                .child(Icon::new(IconName::Bot).xsmall()),
        )
    }

    /// Compact opt-in hover/copy Agent Context badge for dual-context settings rows.
    pub fn context_badge(
        id: impl Into<ElementId>,
        element_id: &'static str,
        agent_markdown: String,
        enabled: bool,
        cx: &App,
    ) -> Option<Button> {
        if !enabled {
            return None;
        }
        let tip_text = format!("{agent_markdown}\nClick to copy agent context");
        let a11y_label = format!("Agent Context: {element_id} — click to copy");
        Some(
            Button::new(id)
                .xsmall()
                .outline()
                .h_auto()
                .px(px(5.))
                .py(px(2.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
                .accessibility_label(a11y_label)
                .tooltip(tip_text)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(agent_markdown.clone()));
                })
                .child(Icon::new(IconName::Bot).xsmall()),
        )
    }

    /// Full opt-in Agent Details bar with hover tooltip and one-click Markdown copy.
    pub fn strip(
        &self,
        on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Div {
        let tools = if self.mcp_tools.is_empty() {
            "MCP: none".to_owned()
        } else {
            format!("MCP: {}", self.mcp_tools.join(", "))
        };
        let tip_spec = self.clone();
        h_flex()
            .w_full()
            .min_w_0()
            .px_2p5()
            .py_1p5()
            .gap_2()
            .items_center()
            .justify_between()
            .flex_wrap()
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
            .child(
                h_flex()
                    .id(format!("agent-details-info-{}", self.element_id))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .tooltip(move |window, cx| tip_spec.tooltip_view(None, None, false, window, cx))
                    .child(Icon::new(IconName::Bot).xsmall())
                    .child(div().text_xs().font_semibold().child(format!(
                        "{} · {}",
                        self.element_id,
                        self.tier.label()
                    )))
                    .child(UiSurface::quiet(
                        format!("{} · {}", self.boundary, tools),
                        cx,
                    )),
            )
            .child(
                Button::new(format!("agent-copy-{}", self.element_id))
                    .xsmall()
                    .ghost()
                    .label("Copy for Agent")
                    .tooltip("Copy Agent Details as Markdown")
                    .on_click(on_copy),
            )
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
            .filter_map(|raw| {
                let p: Vec<&str> = raw.split('|').collect();
                (p.len() >= min_cols).then(|| f(&p))
            })
            .collect()
    }

    /// Truncates a long identifier, hash, path, or email in the middle by Unicode grapheme clusters.
    pub fn middle_truncate(input: &str, max_chars: usize) -> String {
        if max_chars < 3 {
            return Self::end_truncate(input, max_chars);
        }
        let graphemes: Vec<&str> = input.graphemes(true).collect();
        if graphemes.len() <= max_chars {
            return input.to_owned();
        }
        let keep_start = (max_chars - 1) / 2;
        let keep_end = max_chars - 1 - keep_start;
        let mut out = graphemes[..keep_start].concat();
        out.push('…');
        out.push_str(&graphemes[graphemes.len() - keep_end..].concat());
        out
    }

    /// Truncates trailing metadata cleanly at Unicode grapheme cluster boundaries with an ellipsis.
    pub fn end_truncate(input: &str, max_chars: usize) -> String {
        if max_chars == 0 {
            return String::new();
        }
        let graphemes: Vec<&str> = input.graphemes(true).collect();
        if graphemes.len() <= max_chars {
            return input.to_owned();
        }
        if max_chars == 1 {
            return "…".to_owned();
        }
        let mut out = graphemes[..max_chars - 1].concat();
        out.push('…');
        out
    }

    /// Singular/plural formatter so the UI never prints `"1 items"` or `"0 item"`.
    pub fn plural(count: usize, singular: &str, plural: &str) -> String {
        if count == 1 {
            format!("1 {singular}")
        } else {
            format!("{} {plural}", Self::thousands(count as u64))
        }
    }

    /// Formats integer counts with thousands separators (`1,284`).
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

    /// Formats byte counts cleanly without raw floats or `NaN`.
    pub fn bytes(bytes: u64) -> String {
        const KB: u64 = 1024;
        const MB: u64 = 1024 * 1024;
        const GB: u64 = 1024 * 1024 * 1024;
        const TB: u64 = 1024 * 1024 * 1024 * 1024;
        if bytes >= TB {
            format!("{:.1} TB", bytes as f64 / TB as f64)
        } else if bytes >= GB {
            format!("{:.1} GB", bytes as f64 / GB as f64)
        } else if bytes >= MB {
            format!("{:.1} MB", bytes as f64 / MB as f64)
        } else if bytes >= KB {
            format!("{:.1} KB", bytes as f64 / KB as f64)
        } else {
            format!("{bytes} B")
        }
    }

    /// Formats integer micro-USD (`1_000_000 = $1.00`) without floating-point drift.
    pub fn usd_micros(micros: u64) -> String {
        if (1..=99).contains(&micros) {
            return "<$0.0001".to_owned();
        }
        let dollars = micros / 1_000_000;
        let cents = (micros % 1_000_000) / 10_000;
        let frac = micros % 10_000;
        if dollars == 0 && cents == 0 && frac > 0 {
            format!("${}.{:04}", dollars, micros / 100)
        } else {
            format!("${}.{:02}", Self::thousands(dollars), cents)
        }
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Live",
            Self::WorstCase => "Worst case",
            Self::Empty => "Empty",
            Self::One => "One",
            Self::Huge => "1,000 rows",
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Normal => "break-ui-normal",
            Self::WorstCase => "break-ui-worst",
            Self::Empty => "break-ui-empty",
            Self::One => "break-ui-one",
            Self::Huge => "break-ui-huge",
        }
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
        if !SHOW_BREAK_UI {
            return BreakUiMode::Normal;
        }
        cx.try_global::<GlobalBreakUiStore>()
            .map_or(BreakUiMode::Normal, |g| g.0.read_for(window_id))
    }

    pub fn set_mode_for(window_id: &str, mode: BreakUiMode, cx: &mut App) -> BreakUiMode {
        if !SHOW_BREAK_UI {
            return BreakUiMode::Normal;
        }
        let slot = cx
            .default_global::<GlobalBreakUiStore>()
            .0
            .entry_mut(window_id);
        let prev = *slot;
        *slot = mode;
        prev
    }

    pub fn toolbar(
        id_prefix: &'static str,
        current: BreakUiMode,
        on_select: impl Fn(&BreakUiMode, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let cb = Rc::new(on_select);
        h_flex()
            .id(format!("{id_prefix}-break-ui-bar"))
            .max_w_full()
            .flex_wrap()
            .gap_0p5()
            .p_0p5()
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .children(BreakUiMode::ALL.iter().copied().map(move |mode| {
                let cb_click = cb.clone();
                Btn::choice(
                    format!("{id_prefix}-{}", mode.id()),
                    mode.label(),
                    current == mode,
                    move |_, w, cx| cb_click(&mode, w, cx),
                )
            }))
    }

    pub fn preview_banner(mode: BreakUiMode, detail: impl Into<SharedString>, cx: &App) -> Div {
        PostureBanner::new(
            NoticeTone::InfoBlue,
            format!("BreakUI Preview ({})", mode.label()),
        )
        .body(detail)
        .render(cx)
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

    /// Rejects single-line edits with embedded line breaks or more than `max_chars` Unicode scalars.
    pub fn cap_input(state: InputState, max_chars: usize) -> InputState {
        state.validate(move |text, _| {
            !text.contains(['\n', '\r'])
                && (text.len() <= max_chars || text.chars().count() <= max_chars)
        })
    }

    /// Builds a single-line `InputState` with placeholder, newline rejection, and a character cap.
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

    /// Caps multi-line `TextareaState` edits at `max_chars` Unicode scalars by reverting oversized
    /// insertions without truncating pre-existing text.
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
            let new_chars = scalar_len(current.as_ref());
            let restore = {
                let mut g = sub_guard.0.lock().unwrap_or_else(|e| e.into_inner());
                if new_chars > max_chars && new_chars > g.1 {
                    Some(g.0.clone())
                } else {
                    g.0.clear();
                    g.0.push_str(current.as_ref());
                    g.1 = new_chars;
                    None
                }
            };
            if let Some(prev) = restore {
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
    pub fn sync(&self, value: &str) -> String {
        let count = scalar_len(value);
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::mem::replace(&mut g.0, value.to_owned());
        g.1 = count;
        prev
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
        self.size > 0
            && self
                .size
                .checked_mul(self.size)
                .is_some_and(|n| self.modules.len() == n)
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        if x >= self.size || y >= self.size {
            return false;
        }
        y.checked_mul(self.size)
            .and_then(|row| row.checked_add(x))
            .and_then(|idx| self.modules.get(idx))
            .copied()
            .unwrap_or(false)
    }
}

/// ISO/IEC 18004 camera-scannable QR encoder and high-contrast white quiet-zone card.
pub struct QrCard;

impl QrCard {
    /// Encodes `payload` into a monochrome QR matrix (EC Level M). Returns `None` if empty/oversized.
    pub fn encode(payload: &[u8]) -> Option<Arc<QrMatrix>> {
        if payload.is_empty() {
            return None;
        }
        let code = qrcode::QrCode::with_error_correction_level(payload, qrcode::EcLevel::M).ok()?;
        let size = code.width();
        let modules = code
            .into_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect();
        let matrix = QrMatrix { size, modules };
        matrix.is_valid().then(|| Arc::new(matrix))
    }

    /// Renders a pre-encoded QR symbol on a solid white card (never inverted in dark mode).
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
        let safe_target = if target_px.is_finite() && target_px > 0.0 {
            target_px
        } else {
            160.0
        };
        let total_mods = matrix.size + QR_QUIET_MODULES * 2;
        let cell_px = (safe_target / total_mods as f32).floor().max(2.0);
        let side_px = cell_px * total_mods as f32;

        let qr_canvas = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                let white = rgb(0xFFFFFF);
                let black = rgb(0x000000);
                window.paint_quad(fill(bounds, white));
                let n = matrix.size;
                for y in 0..n {
                    let mut x = 0usize;
                    while x < n {
                        if !matrix.get(x, y) {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < n && matrix.get(x, y) {
                            x += 1;
                        }
                        let rx = bounds.origin.x + px((QR_QUIET_MODULES + start) as f32 * cell_px);
                        let ry = bounds.origin.y + px((QR_QUIET_MODULES + y) as f32 * cell_px);
                        let rw = px((x - start) as f32 * cell_px);
                        let rh = px(cell_px);
                        window.paint_quad(fill(Bounds::new(point(rx, ry), size(rw, rh)), black));
                    }
                }
            },
        )
        .w(px(side_px))
        .h(px(side_px))
        .flex_shrink_0();

        div()
            .id(id)
            .p_1p5()
            .rounded(px(ThemeTokens::RADIUS_CARD))
            .bg(rgb(0xFFFFFF))
            .border_1()
            .border_color(cx.theme().border)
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
        if let Some(existing) = cx
            .try_global::<Self>()
            .and_then(|reg| reg.views.get(&ws_id).cloned())
        {
            return existing;
        }
        let created = cx.new(build);
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.update_global::<Self, _>(|reg, _| {
            reg.views.insert(ws_id, created.clone());
        });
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

impl<T: Default + Clone> WindowStateStore<T> {
    pub fn read_for(&self, window_id: &str) -> T {
        self.windows.get(window_id).cloned().unwrap_or_default()
    }
}

impl<T: Default> WindowStateStore<T> {
    pub fn entry_mut(&mut self, window_id: &str) -> &mut T {
        self.windows.entry(window_id.to_owned()).or_default()
    }
}

impl<T> WindowStateStore<T> {
    pub fn add_subscription(&mut self, window_id: &str, sub: Subscription) {
        self.window_subs
            .entry(window_id.to_owned())
            .or_default()
            .push(sub);
    }

    pub fn extend_subscriptions(
        &mut self,
        window_id: &str,
        subs: impl IntoIterator<Item = Subscription>,
    ) {
        self.window_subs
            .entry(window_id.to_owned())
            .or_default()
            .extend(subs);
    }
}

pub trait WindowStoreGlobal<T: 'static>: Global + Default + 'static {
    fn store(&self) -> &WindowStateStore<T>;
    fn store_mut(&mut self) -> &mut WindowStateStore<T>;
}

#[macro_export]
macro_rules! impl_window_store_global {
    ($vis:vis $name:ident, $val:ty) => {
        #[derive(Default)]
        $vis struct $name {
            $vis inner: $crate::WindowStateStore<$val>,
        }
        impl gpui_kit::Global for $name {}
        impl $crate::WindowStoreGlobal<$val> for $name {
            fn store(&self) -> &$crate::WindowStateStore<$val> {
                &self.inner
            }
            fn store_mut(&mut self) -> &mut $crate::WindowStateStore<$val> {
                &mut self.inner
            }
        }
    };
    (tuple $vis:vis $name:ident, $val:ty) => {
        #[derive(Default)]
        $vis struct $name($vis $crate::WindowStateStore<$val>);
        impl gpui_kit::Global for $name {}
        impl $crate::WindowStoreGlobal<$val> for $name {
            fn store(&self) -> &$crate::WindowStateStore<$val> {
                &self.0
            }
            fn store_mut(&mut self) -> &mut $crate::WindowStateStore<$val> {
                &mut self.0
            }
        }
    };
}

crate::impl_window_store_global!(tuple GlobalBreakUiStore, BreakUiMode);

#[derive(IntoElement)]
struct WindowMountHook<F: FnOnce(&mut Window, &mut App) + 'static> {
    cb: F,
}

impl<F: FnOnce(&mut Window, &mut App) + 'static> RenderOnce for WindowMountHook<F> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.cb)(window, cx);
        div()
    }
}

/// Window lifecycle hooks, global store eviction, and viewport-adaptive label helpers.
pub struct WindowStore;

impl WindowStore {
    pub fn mount_hook(on_mount: impl FnOnce(&mut Window, &mut App) + 'static) -> AnyElement {
        WindowMountHook { cb: on_mount }.into_any_element()
    }

    pub fn compact_label(window: &Window, full: &'static str, short: &'static str) -> &'static str {
        if window.viewport_size().width < window.rem_size() * 20. {
            short
        } else {
            full
        }
    }

    pub fn ensure_eviction<T, G>(window_id: &str, window: &mut Window, cx: &mut App)
    where
        T: 'static,
        G: WindowStoreGlobal<T>,
    {
        Self::ensure_eviction_with::<T, G>(window_id, window, cx, |_, _| {});
    }

    pub fn ensure_eviction_with<T, G>(
        window_id: &str,
        window: &mut Window,
        cx: &mut App,
        on_evict: impl Fn(&mut T, &mut App) + Clone + 'static,
    ) where
        T: 'static,
        G: WindowStoreGlobal<T>,
    {
        let live_id = window.window_handle().window_id();
        if cx
            .try_global::<G>()
            .and_then(|g| g.store().bound_windows.get(window_id))
            == Some(&live_id)
        {
            return;
        }
        let (win_key, close_key) = (window_id.to_owned(), window_id.to_owned());
        let on_close = on_evict.clone();
        let close_sub = cx.on_window_closed(move |cx, closed_id| {
            if closed_id == live_id {
                let key = close_key.clone();
                let cb = on_close.clone();
                cx.defer(move |cx| {
                    let removed = if cx.has_global::<G>() {
                        cx.update_global::<G, Option<T>>(|g, _| {
                            let s = g.store_mut();
                            if s.bound_windows.get(&key) == Some(&closed_id) {
                                s.bound_windows.remove(&key);
                                s.window_subs.remove(&key);
                                s.windows.remove(&key)
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    };
                    if let Some(mut val) = removed {
                        cb(&mut val, cx);
                    }
                });
            }
        });
        let s = cx.default_global::<G>().store_mut();
        let prev_removed = if s
            .bound_windows
            .get(&win_key)
            .is_some_and(|&prev| prev != live_id)
        {
            s.window_subs.remove(&win_key);
            s.windows.remove(&win_key)
        } else {
            None
        };
        s.bound_windows.insert(win_key.clone(), live_id);
        s.window_subs.entry(win_key).or_default().push(close_sub);
        if let Some(mut val) = prev_removed {
            on_evict(&mut val, cx);
        }
    }
}
