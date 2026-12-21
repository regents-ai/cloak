//! Shared Cloak UI Kit primitives over GPUI Kit `1.1+`.
//!
//! Implements `docs/design-guide.md` (Apple macOS System Settings craft):
//! calm neutral grouped surfaces with hairline borders, strict color discipline,
//! Okabe-Ito colorblind-safe privacy posture badges, safe formatters,
//! opt-in Agent Details cards, and dev-only `/break-ui` `BreakUiMode`.

extern crate gpui_kit as gpui;

mod assets;
mod widgets;
pub use assets::{
    BrandLogo, CROWN_13_BLOCKS, CloakAssets, brand_logo, brand_logo_sized, lucide_icon,
    regents_crown_mark, regents_crown_tile, settings_squircle_spec, squircle_icon,
    zk_api_circle_mark,
};
pub use gpui_kit::assets::IconName as LucideIcon;
pub use widgets::{
    Btn, INPUT_MAX_LONG, INPUT_MAX_NAME, INPUT_MAX_PATH, INPUT_MAX_PROMPT, INPUT_MAX_SHORT,
    QrMatrix, SphereViewRegistry, TextareaCapGuard, WORST_CJK_RTL, WORST_EMAIL, WORST_HASH,
    WORST_MARKUP, WORST_MULTILINE, WORST_NAME, WORST_SHORT_NAME, WORST_SUFFIX_NAME, WORST_URL,
    WORST_VIETNAMESE, WORST_ZWJ_EMOJI, WindowStateStore, WindowStoreGlobal,
    a11y_id_from_element_id, act_btn, action_group, action_row, adaptive_row, banner,
    bind_break_ui_window_eviction, break_ui_mode_for, break_ui_toolbar, btn, btn_pair,
    cap_input_len, cap_textarea_entity, capped_input, card_box, check_row, choice_btn,
    choice_strip, clamped_sheet, col, compact_label, compact_scroll_tabs, dev_preview_banner,
    empty_group, empty_state_card, encode_qr, ensure_global_window_eviction,
    ensure_global_window_eviction_with, external_confirm_bar, grouped_rows, header_bar,
    icon_choice_btn, input_bar, inset_text_box, kv_badge_row, kv_group, kv_row, kv_sub,
    labeled_checkbox, link_hover_bar, list_or_notice, mark_deep_link_consumed, maybe_group_rows,
    metrics_rows, modal_frame, muted_card_box, notice_stack, padded_notice, padded_quiet, pick,
    pipe_parse, progress_bar, progress_bar_toned, qr_code_card, row_sub, row_wrap, scroll_pane,
    section_heading_sm, section_heading_xs, section_kv, section_sub, selectable_mono,
    selectable_row, selectable_text, selectable_vlist_row, set_break_ui_mode_for, sidebar_button,
    sidebar_rail, status_dot, status_pill, sub_surface, switch_row, titled_card, toggle_btn, v_btn,
    v_choice, v_choice_strip, v_ghost, v_primary, v_row_btn, v_scroll, v_switch_row, v_toggle,
    virtual_list_frame, vlist_flex_frame, vlist_row, window_mount_hook, workbench_frame, wrap_bar,
};

/// Single-source compile-time flag enabling dev-only `/break-ui` tooling and preview datasets.
pub const SHOW_BREAK_UI: bool = cfg!(any(debug_assertions, feature = "fixture-pilot"));

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::LazyLock;
use unicode_segmentation::UnicodeSegmentation as _;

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

/// Okabe-Ito colorblind-safe privacy posture tones paired with non-color prefixes.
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

/// Strict color discipline for notice banners (`docs/design-guide.md §2`).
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
}

pub(crate) fn rounded_surface(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
}

/// Keep trackpad swipes in a horizontal strip from also moving the enclosing page.
pub fn horizontal_scroll(strip: Stateful<Div>) -> Stateful<Div> {
    strip
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .on_scroll(|ev, w, cx| {
            let delta = ev.delta.pixel_delta(w.line_height());
            if delta.x.abs() > delta.y.abs() {
                cx.stop_propagation();
            }
        })
}

/// Match the release's wide segments, tighter segments and finally a menu.
pub fn section_picker<T: Copy + Eq + 'static>(
    tabs: impl IntoIterator<Item = (T, &'static str, SharedString, Option<LucideIcon>)>,
    selected: Option<T>,
    width: Pixels,
    window: &Window,
    cx: &App,
    select: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
    let select = std::rc::Rc::new(select);
    let tabs: Vec<_> = tabs.into_iter().collect();
    let size = window.rem_size() * (12. / 14.);
    let mut style = window.text_style();
    style.font_weight = FontWeight::SEMIBOLD;
    let labels = tabs.iter().fold(px(8.), |total, (_, _, text, _)| {
        let line =
            window
                .text_system()
                .shape_line(text.clone(), size, &[style.to_run(text.len())], None);
        total + line.width.ceil() + px(2.)
    });
    let Some(padding) = [10., 6.]
        .into_iter()
        .find(|pad| labels + px(2. * pad * tabs.len() as f32) <= width)
    else {
        let (id, label) = tabs
            .iter()
            .find(|(tab, ..)| Some(*tab) == selected)
            .map_or(("section-menu", "Sections".into()), |(_, id, label, _)| {
                (*id, label.clone())
            });
        return Button::new(id)
            .small()
            .max_w_full()
            .accessibility_id(id)
            .label(label)
            .child(lucide_icon(LucideIcon::ChevronsUpDown, 12.))
            .dropdown_menu(move |menu, _, _| {
                tabs.iter().fold(menu, |menu, (tab, _, label, icon)| {
                    let tab = *tab;
                    let select = select.clone();
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .when_some(icon.filter(|_| Some(tab) != selected), |item, icon| {
                                item.icon(lucide_icon(icon, 14.))
                            })
                            .checked(Some(tab) == selected)
                            .on_click(move |_, window, cx| {
                                if Some(tab) != selected {
                                    select(&tab, window, cx)
                                }
                            }),
                    )
                })
            })
            .into_any_element();
    };
    let fg = cx.theme().foreground;
    let dark = cx.theme().is_dark();
    h_flex()
        .p(px(3.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(fg.opacity(0.055))
        .border(px(0.5))
        .border_color(fg.opacity(0.08))
        .children(tabs.into_iter().map(|(tab, id, label, _)| {
            let active = Some(tab) == selected;
            let select = select.clone();
            Button::new(id)
                .ghost()
                .rounded(px(6.))
                .h(size + px(12.))
                .px(px(padding))
                .min_w_0()
                .aria_selected(active)
                .accessibility_id(id)
                .accessibility_label(label.clone())
                .when(active, |b| {
                    b.bg(if dark {
                        white().opacity(0.14)
                    } else {
                        cx.theme().background
                    })
                    .border(px(0.5))
                    .border_color(fg.opacity(if dark { 0.18 } else { 0.10 }))
                    .shadow_sm()
                })
                .child(
                    div()
                        .text_size(size)
                        .whitespace_nowrap()
                        .text_color(if active { fg } else { fg.opacity(0.65) })
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .child(label),
                )
                .on_click(move |_, window, cx| {
                    if !active {
                        select(&tab, window, cx)
                    }
                })
        }))
        .into_any_element()
}

/// Fit whole columns to the content pane. A partial final row keeps the same tracks.
#[derive(IntoElement)]
pub struct GalleryGrid {
    pub id: &'static str,
    pub min: f32,
    pub max: f32,
    pub gap: f32,
    pub cards: Vec<Stateful<Div>>,
}

impl RenderOnce for GalleryGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            min,
            max,
            gap,
            cards,
        } = self;
        let columns = window.use_keyed_state(id, cx, |_, _| 0u16);
        let count = *columns.read(cx);
        let grid = div()
            .id(id)
            .w_full()
            .min_w_0()
            .gap(px(gap))
            .when_else(
                count == 0,
                |g| g.flex().flex_wrap(),
                |g| g.grid().grid_cols(count),
            )
            .children(cards.into_iter().map(|card| {
                card.max_w(px(max))
                    .when(count == 0, |tile| tile.w(px(min)).flex_grow(1.))
            }));
        div()
            .w_full()
            .min_w_0()
            .on_children_prepainted(move |bounds, window, cx| {
                let width = f32::from(bounds[0].size.width);
                let next = ((width + gap) / (min + gap)).max(1.) as u16;
                if count != next {
                    columns.update(cx, |value, _| *value = next);
                    // GPUI ignores redraw requests made during prepaint.
                    window.on_next_frame(|window, _| window.refresh());
                }
            })
            .child(grid)
    }
}

/// The search field belongs to a single mounted gallery in one window.
pub fn gallery_search(
    id: &'static str,
    label: &'static str,
    generation: u64,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<InputState>, Div) {
    let state = window.use_keyed_state((id, generation), cx, |w, cx| {
        capped_input(w, cx, label, 120)
    });
    let field = h_flex()
        .w(px(220.))
        .max_w_full()
        .min_w_0()
        .px(px(9.))
        .py(px(3.))
        .gap(px(6.))
        .rounded_full()
        .bg(cx.theme().foreground.opacity(0.06))
        .child(lucide_icon(LucideIcon::Search, 13.).text_color(cx.theme().muted_foreground))
        .child(
            Input::new(&state)
                .id(id)
                .appearance(false)
                .cleanable(true)
                .small()
                .flex_1()
                .min_w_0(),
        );
    (state, field)
}

/// Renders a quiet muted metadata label.
pub fn quiet_value(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub(crate) fn labeled_stack(title: Div, subtitle: Option<SharedString>, cx: &App) -> Div {
    v_flex()
        .gap_0p5()
        .child(title.text_color(cx.theme().foreground))
        .when_some(subtitle, |col, sub| col.child(quiet_value(sub, cx)))
}

/// Renders a compact Okabe-Ito privacy posture pill with explicit text + shape marker.
pub fn privacy_pill(label: impl Into<SharedString>, tone: PrivacyBadgeTone, cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .max_w_full()
        .min_w_0()
        .px_2()
        .py_0p5()
        .gap_1()
        .items_center()
        .rounded_full()
        .bg(
            Hsla::from(rgb(tone.accent_hex())).opacity(if cx.theme().is_dark() {
                0.22
            } else {
                0.14
            }),
        )
        .text_xs()
        .text_color(cx.theme().foreground)
        .whitespace_nowrap()
        .truncate()
        .child(format!("{} {}", tone.shape_marker(), label.into()))
}

/// Renders an Apple System Settings grouped surface card (`10px` radius, hairline border).
pub fn section_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    rounded_surface(id, cx)
        .p_3()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title.into()),
        )
        .when_some(subtitle, |c, sub| c.child(quiet_value(sub, cx)))
}

/// Renders an Apple System Settings section header placed *above* a grouped card.
pub fn section_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    cx: &App,
) -> Div {
    labeled_stack(
        div().text_sm().font_semibold().child(title.into()),
        subtitle,
        cx,
    )
    .w_full()
    .min_w_0()
}

/// Renders a clean Apple Settings grouped container (`10px` radius, hairline border, vertical rows).
pub fn settings_group(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    rounded_surface(id, cx).flex_shrink_0().overflow_hidden()
}

/// Renders an inset hairline divider between rows inside `settings_group`.
pub fn row_divider(cx: &App) -> Div {
    div().w_full().h(px(1.)).bg(cx.theme().border)
}

/// Renders a single labeled Apple Settings row with guaranteed flex-overflow safety.
pub fn settings_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> Div {
    adaptive_row(title, subtitle, right, cx)
}

/// Renders a disciplined Cloak notice callout (Neutral / InfoBlue / LiveGreen / SecurityOrange / ErrorRed).
pub fn notice_banner(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: Option<SharedString>,
    cx: &App,
) -> Div {
    labeled_stack(
        div().text_xs().font_semibold().child(title.into()),
        body,
        cx,
    )
    .w_full()
    .min_w_0()
    .px_3()
    .py_2p5()
    .gap_1()
    .rounded(px(10.))
    .bg(cx.theme().secondary)
    .border_1()
    .border_color(rgb(tone.border_hex(cx.theme().is_dark())))
}

/// Renders a calm sphere page header with title, optional subtitle, and optional right action slot.
pub fn page_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right_slot: Option<AnyElement>,
    cx: &App,
) -> Div {
    let left = labeled_stack(
        div().text_lg().font_semibold().child(title.into()),
        subtitle,
        cx,
    )
    .flex_1()
    .min_w_0();
    h_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .items_start()
        .justify_between()
        .flex_wrap()
        .child(left)
        .when_some(right_slot, |el, right| {
            el.child(
                h_flex()
                    .max_w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(right),
            )
        })
}

/// Renders a compact key-value metric cell (tabular, quiet, zero jitter).
pub fn metric_tile(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    sub: Option<SharedString>,
    cx: &App,
) -> Div {
    v_flex()
        .flex_1()
        .min_w(px(130.))
        .max_w_full()
        .p_3()
        .gap_0p5()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .child(quiet_value(label, cx))
        .child(
            div()
                .min_w_0()
                .text_base()
                .font_semibold()
                .font_features(tabular_nums_features())
                .text_color(cx.theme().foreground)
                .child(value.into()),
        )
        .when_some(sub, |t, s| t.child(quiet_value(s, cx)))
}

/// Cached `tnum` OpenType feature (zero allocation per metric tile frame).
pub fn tabular_nums_features() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]));
    TNUM.clone()
}

/// Formats a plain-text / Markdown Agent Details summary with optional CLI command and endpoint.
pub fn agent_details_tooltip_text(
    spec: &AgentDetailsSpec,
    cli: Option<&str>,
    endpoint: Option<&str>,
) -> String {
    let mut out = spec.markdown_summary();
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

/// Builds a structured hover tooltip view displaying Agent Details, MCP tools, CLI, and endpoint.
pub fn agent_details_tooltip_view(
    spec: &AgentDetailsSpec,
    cli: Option<&str>,
    endpoint: Option<&str>,
    copy_hint: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let header = format!("{} · {}", spec.element_id, spec.tier.label());
    let boundary = spec.boundary.to_owned();
    let tools = if spec.mcp_tools.is_empty() {
        "MCP: none".to_owned()
    } else {
        format!("MCP: {}", spec.mcp_tools.join(", "))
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
            .child(quiet_value(boundary.clone(), cx))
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
                el.child(quiet_value("Click to copy for agent", cx))
            })
    })
    .build(window, cx)
}

/// Renders a compact opt-in hover/copy Agent Details button when `enabled` is true.
/// Returns `None` when disabled so zero extra elements are mounted.
pub fn agent_details_badge(
    id: impl Into<ElementId>,
    spec: &AgentDetailsSpec,
    cli: Option<&str>,
    endpoint: Option<&str>,
    enabled: bool,
    cx: &App,
) -> Option<Button> {
    if !enabled {
        return None;
    }
    let copy_md = agent_details_tooltip_text(spec, cli, endpoint);
    let tip_text = format!("{copy_md}\nClick to copy for agent");
    let a11y_label = format!("Agent Details: {} — click to copy", spec.element_id);
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    Some(
        Button::new(el_id)
            .xsmall()
            .outline()
            .h_auto()
            .px(px(5.))
            .py(px(2.))
            .rounded(px(6.))
            .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
            .accessibility_label(a11y_label)
            .when_some(a11y_id, |b, aid| b.accessibility_id(aid))
            .tooltip(tip_text)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(copy_md.clone()));
            })
            .child(Icon::new(IconName::Bot).xsmall()),
    )
}

/// Renders a compact opt-in hover/copy Agent Context badge for a dual-context setting row.
/// Returns `None` when `enabled` is false so default UI and screen readers stay human-only.
pub fn agent_context_badge(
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
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    Some(
        Button::new(el_id)
            .xsmall()
            .outline()
            .h_auto()
            .px(px(5.))
            .py(px(2.))
            .rounded(px(6.))
            .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
            .accessibility_label(a11y_label)
            .when_some(a11y_id, |b, aid| b.accessibility_id(aid))
            .tooltip(tip_text)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(agent_markdown.clone()));
            })
            .child(Icon::new(IconName::Bot).xsmall()),
    )
}

/// Renders an opt-in Agent Details bar when `show_agent_tooltips` is enabled in Advanced settings.
pub fn agent_details_strip(
    spec: &AgentDetailsSpec,
    on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let tools = if spec.mcp_tools.is_empty() {
        "MCP: none".to_owned()
    } else {
        format!("MCP: {}", spec.mcp_tools.join(", "))
    };
    let tip_spec = spec.clone();
    h_flex()
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1p5()
        .gap_2()
        .items_center()
        .justify_between()
        .flex_wrap()
        .rounded(px(8.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
        .child(
            h_flex()
                .id(format!("agent-details-info-{}", spec.element_id))
                .flex_1()
                .min_w_0()
                .gap_2()
                .items_center()
                .flex_wrap()
                .tooltip(move |window, cx| {
                    agent_details_tooltip_view(&tip_spec, None, None, false, window, cx)
                })
                .child(Icon::new(IconName::Bot).xsmall())
                .child(div().text_xs().font_semibold().child(format!(
                    "{} · {}",
                    spec.element_id,
                    spec.tier.label()
                )))
                .child(quiet_value(format!("{} · {}", spec.boundary, tools), cx)),
        )
        .child(
            Button::new(format!("agent-copy-{}", spec.element_id))
                .xsmall()
                .ghost()
                .accessibility_id(format!("agent-copy-{}", spec.element_id))
                .label("Copy for Agent")
                .tooltip("Copy Agent Details as Markdown")
                .on_click(on_copy),
        )
}

/// Truncates a long identifier, hash, path, or email in the middle by Unicode grapheme clusters.
pub fn middle_truncate(input: &str, max_chars: usize) -> String {
    if max_chars < 3 {
        return end_truncate(input, max_chars);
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
pub fn human_plural(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{} {plural}", format_thousands(count as u64))
    }
}

/// Formats integer counts with thousands separators (`1,284`).
pub fn format_thousands(n: u64) -> String {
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
pub fn format_bytes(bytes: u64) -> String {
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

/// Formats integer micro-USD (`1_000_000 = $1.00`) without floating-point drift or double currency tags.
pub fn format_usd_micros(micros: u64) -> String {
    if (1..=99).contains(&micros) {
        return "<$0.0001".to_owned();
    }
    let dollars = micros / 1_000_000;
    let cents = (micros % 1_000_000) / 10_000;
    let frac = micros % 10_000;
    if dollars == 0 && cents == 0 && frac > 0 {
        format!("${}.{:04}", dollars, micros / 100)
    } else {
        format!("${}.{:02}", format_thousands(dollars), cents)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AgentDetailsSpec, BreakUiMode, ElementTier, NoticeTone, PrivacyBadgeTone, TextareaCapGuard,
        WORST_ZWJ_EMOJI, encode_qr, end_truncate, format_bytes, format_thousands,
        format_usd_micros, human_plural, middle_truncate, pick, pipe_parse,
    };

    #[::core::prelude::v1::test]
    fn truncators_preserve_grapheme_boundaries() {
        assert_eq!(end_truncate("hello", 0), "");
        assert_eq!(end_truncate("hello", 1), "…");
        assert_eq!(end_truncate("hello", 5), "hello");
        assert_eq!(end_truncate("hello world", 6), "hello…");
        assert_eq!(end_truncate(WORST_ZWJ_EMOJI, 3), "👩🏽‍💻 …");
        assert_eq!(middle_truncate("abcdef", 6), "abcdef");
        assert_eq!(middle_truncate("abcdefghij", 5), "ab…ij");
        assert_eq!(middle_truncate("abcdefghij", 2), "a…");
    }

    #[::core::prelude::v1::test]
    fn numeric_and_plural_formatters_avoid_drift() {
        assert_eq!(human_plural(0, "item", "items"), "0 items");
        assert_eq!(human_plural(1, "item", "items"), "1 item");
        assert_eq!(human_plural(1_284, "row", "rows"), "1,284 rows");
        assert_eq!(format_thousands(0), "0");
        assert_eq!(format_thousands(1_000_000), "1,000,000");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1024 * 1024 * 2), "2.0 MB");
        assert_eq!(format_usd_micros(0), "$0.00");
        assert_eq!(format_usd_micros(50), "<$0.0001");
        assert_eq!(format_usd_micros(4_200), "$0.0042");
        assert_eq!(format_usd_micros(1_234_560_000), "$1,234.56");
    }

    #[::core::prelude::v1::test]
    fn widget_helpers_pipe_parse_pick_cap_guard_and_qr() {
        let parsed = pipe_parse(&["a|1|ok", "too-short", "b|2|yes"], 3, |p| {
            (p[0].to_owned(), p[1].parse::<u32>().unwrap_or(0))
        });
        assert_eq!(parsed, vec![("a".into(), 1), ("b".into(), 2)]);
        assert_eq!(pick(true, "yes", "no"), "yes");
        assert_eq!(pick(false, "yes", "no"), "no");

        let guard = TextareaCapGuard::default();
        assert_eq!(guard.sync("first"), "");
        assert_eq!(guard.sync("second"), "first");

        let qr = encode_qr(b"cloak://local/models").expect("encode qr");
        assert!(qr.size >= 21);
    }

    #[::core::prelude::v1::test]
    fn design_tokens_and_agent_details_cover_all_variants() {
        assert_eq!(BreakUiMode::ALL.len(), 5);
        assert_eq!(PrivacyBadgeTone::LocalOnly.shape_marker(), "[L]");
        assert_ne!(
            NoticeTone::LiveGreen.border_hex(true),
            NoticeTone::LiveGreen.border_hex(false)
        );
        let spec = AgentDetailsSpec {
            element_id: "chat-composer",
            tier: ElementTier::Action,
            boundary: "Local",
            mcp_tools: &["cloak_chat_send"],
        };
        let md = spec.markdown_summary();
        assert!(md.contains("`chat-composer` (Action)"));
        assert!(md.contains("cloak_chat_send"));
    }
}
