//! Temporary thin forwarding shims from legacy flat `cloak-ui-kit` helper names onto the
//! 4-layer deep primitives (`shell`, `workbenches`, `controls`, `tokens`, `assets`).
//!
//! Delete once the Wave 1 sphere migrations (`@uikit-primitives`, `@work-local-slim`,
//! `@private-wallet-slim`) finish rewriting the 30 merged feature files onto Wave 1 APIs.

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState, TextareaState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::{
    AgentDetailsSpec, BrandLogo, BrandMark, BreakUiHarness, BreakUiMode, Btn, ConfirmSheet,
    EmptyState, FormPageBuilder, Format, InputCap, LucideIcon, MeterCard, MetricStrip, NoticeTone,
    PageHeader, PostureBanner, PrivacyBadgeTone, QrCard, QrMatrix, Row, SectionTabs, StatusPill,
    TextareaCapGuard, UiSurface, VirtualList, WindowStore, WindowStoreGlobal,
};

pub const WORST_NAME: &str = BreakUiHarness::WORST_NAME;
pub const WORST_EMAIL: &str = BreakUiHarness::WORST_EMAIL;
pub const WORST_URL: &str = BreakUiHarness::WORST_URL;
pub const WORST_HASH: &str = BreakUiHarness::WORST_HASH;
pub const WORST_CJK_RTL: &str = BreakUiHarness::WORST_CJK_RTL;
pub const WORST_ZWJ_EMOJI: &str = BreakUiHarness::WORST_ZWJ_EMOJI;
pub const WORST_VIETNAMESE: &str = BreakUiHarness::WORST_VIETNAMESE;
pub const WORST_SHORT_NAME: &str = BreakUiHarness::WORST_SHORT_NAME;
pub const WORST_SUFFIX_NAME: &str = BreakUiHarness::WORST_SUFFIX_NAME;
pub const WORST_MARKUP: &str = BreakUiHarness::WORST_MARKUP;
pub const WORST_MULTILINE: &str = BreakUiHarness::WORST_MULTILINE;

pub const INPUT_MAX_SHORT: usize = InputCap::SHORT;
pub const INPUT_MAX_NAME: usize = InputCap::NAME;
pub const INPUT_MAX_PATH: usize = InputCap::PATH;
pub const INPUT_MAX_PROMPT: usize = InputCap::PROMPT;
pub const INPUT_MAX_LONG: usize = InputCap::LONG;

pub const fn pick<'a>(cond: bool, t: &'a str, f: &'a str) -> &'a str {
    Format::pick(cond, t, f)
}
pub fn pipe_parse<T>(rows: &[&str], min_cols: usize, f: impl Fn(&[&str]) -> T) -> Vec<T> {
    Format::pipe_parse(rows, min_cols, f)
}
pub fn middle_truncate(input: &str, max_chars: usize) -> String {
    Format::middle_truncate(input, max_chars)
}
pub fn end_truncate(input: &str, max_chars: usize) -> String {
    Format::end_truncate(input, max_chars)
}
pub fn human_plural(count: usize, singular: &str, plural: &str) -> String {
    Format::plural(count, singular, plural)
}
pub fn format_thousands(n: u64) -> String {
    Format::thousands(n)
}
pub fn format_bytes(bytes: u64) -> String {
    Format::bytes(bytes)
}
pub fn format_usd_micros(micros: u64) -> String {
    Format::usd_micros(micros)
}

pub fn lucide_icon(icon: LucideIcon, size_px: f32) -> Icon {
    BrandMark::icon(icon, size_px)
}
pub fn brand_logo(logo: BrandLogo, size_px: f32, is_dark: bool) -> AnyElement {
    BrandMark::logo(logo, size_px, is_dark)
}
pub fn brand_logo_sized(
    logo: BrandLogo,
    width_px: f32,
    height_px: f32,
    is_dark: bool,
) -> AnyElement {
    BrandMark::logo_sized(logo, width_px, height_px, is_dark)
}
pub fn zk_api_circle_mark(size_px: f32, cx: &App) -> AnyElement {
    BrandMark::zk_api_circle(size_px, cx)
}
pub fn regents_crown_mark(size_px: f32, color: Hsla) -> Div {
    BrandMark::crown(size_px, color)
}
pub fn encode_qr(payload: &[u8]) -> Option<Arc<QrMatrix>> {
    QrCard::encode(payload)
}
pub fn qr_code_card(
    id: impl Into<ElementId>,
    matrix: Option<Arc<QrMatrix>>,
    target_px: f32,
    cx: &App,
) -> AnyElement {
    QrCard::render(id, matrix, target_px, cx)
}

pub fn cap_input_len(state: InputState, max_chars: usize) -> InputState {
    InputCap::cap_input(state, max_chars)
}
pub fn capped_input(
    window: &mut Window,
    cx: &mut Context<InputState>,
    placeholder: impl Into<SharedString>,
    max_chars: usize,
) -> InputState {
    InputCap::capped_input(window, cx, placeholder, max_chars)
}
pub fn cap_textarea_entity(
    textarea: &Entity<TextareaState>,
    max_chars: usize,
    window: &mut Window,
    cx: &mut App,
    on_change: impl FnMut(bool, &mut App) + 'static,
) -> (Subscription, TextareaCapGuard) {
    InputCap::cap_textarea(textarea, max_chars, window, cx, on_change)
}

pub fn break_ui_mode_for(window_id: &str, cx: &App) -> BreakUiMode {
    BreakUiHarness::mode_for(window_id, cx)
}
pub fn set_break_ui_mode_for(window_id: &str, mode: BreakUiMode, cx: &mut App) -> BreakUiMode {
    BreakUiHarness::set_mode_for(window_id, mode, cx)
}
pub fn dev_preview_banner(mode: BreakUiMode, detail: impl Into<SharedString>, cx: &App) -> Div {
    BreakUiHarness::preview_banner(mode, detail, cx)
}
pub fn window_mount_hook(on_mount: impl FnOnce(&mut Window, &mut App) + 'static) -> AnyElement {
    WindowStore::mount_hook(on_mount)
}
pub fn ensure_global_window_eviction<T: 'static, G: WindowStoreGlobal<T>>(
    window_id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    WindowStore::ensure_eviction::<T, G>(window_id, window, cx)
}
pub fn ensure_global_window_eviction_with<T: 'static, G: WindowStoreGlobal<T>>(
    window_id: &str,
    window: &mut Window,
    cx: &mut App,
    on_evict: impl Fn(&mut T, &mut App) + Clone + 'static,
) {
    WindowStore::ensure_eviction_with::<T, G>(window_id, window, cx, on_evict)
}

pub fn agent_details_tooltip_text(
    spec: &AgentDetailsSpec,
    cli: Option<&str>,
    endpoint: Option<&str>,
) -> String {
    spec.tooltip_text(cli, endpoint)
}
pub fn agent_details_badge(
    id: impl Into<ElementId>,
    spec: &AgentDetailsSpec,
    cli: Option<&str>,
    endpoint: Option<&str>,
    enabled: bool,
    cx: &App,
) -> Option<Button> {
    spec.badge(id, cli, endpoint, enabled, cx)
}

pub fn col() -> Div {
    UiSurface::col()
}
pub fn row_wrap() -> Div {
    UiSurface::row_wrap()
}
pub fn wrap_bar() -> Div {
    UiSurface::bar()
}
pub fn v_scroll(id: impl Into<ElementId>) -> Stateful<Div> {
    UiSurface::v_scroll(id)
}
pub fn scroll_pane(id: impl Into<ElementId>) -> Stateful<Div> {
    UiSurface::scroll_pane(id)
}
pub fn card_box(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    UiSurface::card(id, cx)
}
pub fn settings_group(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    UiSurface::group_box(id, cx)
}
pub fn row_divider(cx: &App) -> Div {
    UiSurface::divider(cx)
}
pub fn quiet_value(text: impl Into<SharedString>, cx: &App) -> Div {
    UiSurface::quiet(text, cx)
}
pub fn padded_quiet(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    EmptyState::padded_quiet(text, cx)
}
pub fn inset_text_box(text: impl Into<SharedString>, muted: bool, cx: &App) -> Div {
    UiSurface::inset_text(text, muted, cx)
}
pub fn section_heading_xs(text: impl Into<SharedString>) -> Div {
    UiSurface::heading_xs(text)
}
pub fn section_heading_sm(text: impl Into<SharedString>) -> Div {
    UiSurface::heading_sm(text)
}
pub fn section_sub(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> Div {
    UiSurface::section_header(title, Some(subtitle.into()), cx)
}
pub fn section_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::titled_card(id, title, subtitle, None, cx)
}
pub fn selectable_text(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
    UiSurface::selectable_text(id, text, cx)
}
pub fn selectable_mono(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
    UiSurface::selectable_mono(id, text, cx)
}
pub fn selectable_row(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    detail: impl Into<String>,
    mono: bool,
    right: impl IntoElement,
    cx: &App,
) -> AnyElement {
    Row::selectable(id, title, detail, mono, right, cx)
}
pub fn input_bar(
    id: impl Into<ElementId>,
    input: Option<&Entity<InputState>>,
    action: impl IntoElement,
) -> Div {
    UiSurface::input_bar(id, input, action)
}
pub fn link_hover_bar(
    id: impl Into<ElementId>,
    badge: impl Into<SharedString>,
    href: &str,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::link_hover_bar(id, badge, href, cx)
}
pub fn labeled_checkbox(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Checkbox {
    UiSurface::checkbox(id, label, checked, disabled, on_change)
}

pub fn btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Btn::of(id, label, kind, disabled, on_click)
}
pub fn act_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Btn::act(id, label, kind, on_click)
}
pub fn btn_pair(a: impl IntoElement, b: impl IntoElement) -> Div {
    Btn::pair(a, b)
}
pub fn choice_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Btn::choice(id, label, active, on_click)
}
pub fn toggle_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Btn::toggle(id, label, active, on_click)
}
pub fn v_btn<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
    dis: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    Btn::view(id, label, kind, dis, f, cx)
}
pub fn v_ghost<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    Btn::v_ghost(id, label, f, cx)
}
pub fn v_primary<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    dis: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    Btn::v_primary(id, label, dis, f, cx)
}
pub fn v_toggle<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    Btn::v_toggle(id, label, active, f, cx)
}
pub fn choice_strip<T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    items: &[(T, &'static str)],
    active: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    SectionTabs::choices(prefix, items, active, on_select)
}
pub fn v_choice_strip<V: 'static, T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    items: &[(T, &'static str)],
    active: T,
    f: impl Fn(&mut V, T, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Div {
    SectionTabs::view_choices(prefix, items, active, f, cx)
}

pub fn adaptive_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> Div {
    Row::custom(title, subtitle, right, cx)
}
pub fn row_sub(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> AnyElement {
    Row::sub(title, subtitle, right, cx)
}
pub fn kv_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    value: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    Row::kv(title, subtitle, value, cx)
}
pub fn kv_sub(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    value: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    Row::kv_sub(title, subtitle, value, cx)
}
pub fn action_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    Row::action(title, subtitle, action, on_click, cx)
}
pub fn v_row_btn<V: 'static>(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    Row::view_action(title, subtitle, action, f, cx)
}
pub fn switch_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    spec: (impl Into<ElementId>, bool, bool),
    on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    Row::switch(title, subtitle, spec, on_click, cx)
}
pub fn v_switch_row<V: 'static>(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    spec: (impl Into<ElementId>, bool, bool),
    f: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    Row::view_switch(title, subtitle, spec, f, cx)
}
pub fn check_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    spec: (impl Into<ElementId>, impl Into<SharedString>, bool, bool),
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    Row::check(title, subtitle, spec, on_change, cx)
}

pub fn grouped_rows(
    id: impl Into<ElementId>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::group_rows(id, rows, cx)
}
pub fn maybe_group_rows(
    id: impl Into<ElementId>,
    empty_msg: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    if rows.is_empty() {
        EmptyState::quiet_group(id, empty_msg, cx)
    } else {
        UiSurface::group_rows(id, rows, cx)
    }
}
pub fn action_group(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    sub: Option<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    let mut b = FormPageBuilder::new("compat-ag");
    b = match sub {
        Some(s) => b.section_sub(id, title, s, cx),
        None => b.section(id, title, cx),
    };
    UiSurface::col().child(b.rows(rows).finish(cx))
}
pub fn kv_group<K: Into<SharedString>, S: Into<SharedString>, V: Into<SharedString>>(
    id: impl Into<ElementId>,
    rows: impl IntoIterator<Item = (K, S, V)>,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::group_rows(
        id,
        rows.into_iter().map(|(k, s, v)| Row::kv_sub(k, s, v, cx)),
        cx,
    )
}
pub fn section_kv<K: Into<SharedString>, S: Into<SharedString>, V: Into<SharedString>>(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    sub: Option<SharedString>,
    rows: impl IntoIterator<Item = (K, S, V)>,
    cx: &App,
) -> Div {
    action_group(
        id,
        title,
        sub,
        rows.into_iter().map(|(k, s, v)| Row::kv_sub(k, s, v, cx)),
        cx,
    )
}

pub fn status_pill(label: impl Into<SharedString>, tone: NoticeTone, cx: &App) -> Div {
    StatusPill::label(label, tone, cx)
}
pub fn status_dot(tone: NoticeTone, size_px: f32, cx: &App) -> Div {
    StatusPill::dot(tone, size_px, cx)
}
pub fn privacy_pill(label: impl Into<SharedString>, tone: PrivacyBadgeTone, cx: &App) -> Div {
    StatusPill::privacy(label, tone, cx)
}
pub fn notice_banner(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: Option<SharedString>,
    cx: &App,
) -> Div {
    PostureBanner::new(tone, title).maybe_body(body).render(cx)
}
pub fn banner(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &App,
) -> Div {
    PostureBanner::new(tone, title).body(body).render(cx)
}
pub fn padded_notice(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: Option<SharedString>,
    cx: &App,
) -> AnyElement {
    PostureBanner::new(tone, title).maybe_body(body).padded(cx)
}
pub fn metrics_rows<L: Into<SharedString>, V: Into<SharedString>, S: Into<SharedString>>(
    rows: impl IntoIterator<Item = (L, V, S)>,
    cx: &App,
) -> Div {
    MetricStrip::tuples(rows, cx)
}
pub fn progress_bar(pct: u64, cx: &App) -> Div {
    MeterCard::bar(pct, NoticeTone::InfoBlue, cx)
}
pub fn progress_bar_toned(pct: u64, tone: NoticeTone, cx: &App) -> Div {
    MeterCard::bar(pct, tone, cx)
}
pub fn header_bar(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: Option<AnyElement>,
    cx: &App,
) -> Div {
    PageHeader::new(title)
        .compact()
        .maybe_subtitle(subtitle)
        .maybe_right(right)
        .render(cx)
}
pub fn page_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right_slot: Option<AnyElement>,
    cx: &App,
) -> Div {
    PageHeader::new(title)
        .maybe_subtitle(subtitle)
        .maybe_right(right_slot)
        .render(cx)
}
pub fn empty_state_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    action: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    EmptyState::new(id, title, body)
        .maybe_action(action)
        .render(cx)
}
pub fn list_or_notice<C: std::ops::Deref<Target = App>, E: IntoElement>(
    empty: bool,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &mut C,
    build_list: impl FnOnce(&mut C) -> E,
) -> AnyElement {
    VirtualList::or_empty(empty, title, body, cx, build_list)
}
pub fn virtual_list_frame(
    id: impl Into<ElementId>,
    height_px: f32,
    list: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    VirtualList::fixed(id, height_px, list, cx)
}
pub fn vlist_flex_frame(
    id: impl Into<ElementId>,
    min_h_px: f32,
    list: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    VirtualList::flex(id, min_h_px, list, cx)
}
pub fn vlist_row(
    id: impl Into<ElementId>,
    height_px: f32,
    border_col: Hsla,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    VirtualList::row(id, height_px, border_col, title, subtitle, right, cx)
}
pub fn selectable_vlist_row(
    id: impl Into<ElementId>,
    height_px: f32,
    selected: bool,
    text: (SharedString, Option<SharedString>, Option<SharedString>),
    right: impl IntoElement,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    VirtualList::selectable_row(id, height_px, selected, text, right, on_select, cx)
}
pub fn modal_frame(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    close_id: impl Into<ElementId>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    ConfirmSheet::modal(id, title, subtitle, close_id, on_close, cx)
}
pub fn external_confirm_bar(
    id: impl Into<ElementId>,
    headline: impl Into<SharedString>,
    url_display: impl Into<SharedString>,
    cancel: (
        impl Into<ElementId>,
        impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ),
    confirm: (
        impl Into<ElementId>,
        bool,
        impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ),
    cx: &App,
) -> Stateful<Div> {
    ConfirmSheet::external_url(id, headline, url_display, cancel, confirm, cx)
}
pub fn sidebar_rail(id: impl Into<ElementId>, width_px: f32, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(width_px))
        .h_full()
        .flex_shrink_0()
        .border_r_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .overflow_y_scroll()
}
pub fn horizontal_scroll(strip: Stateful<Div>) -> Stateful<Div> {
    SectionTabs::horizontal_scroll(strip)
}
pub fn clamped_sheet(id: impl Into<ElementId>, window: &Window) -> Stateful<Div> {
    ConfirmSheet::clamped_scroll(id, window)
}
pub fn sidebar_button(button: Button, selected: bool, cx: &App) -> Button {
    button.ghost().aria_selected(selected).map(|button| {
        if selected {
            button.bg(cx.theme().accent).text_color(cx.theme().primary)
        } else {
            button.text_color(cx.theme().foreground.opacity(0.82))
        }
    })
}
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
