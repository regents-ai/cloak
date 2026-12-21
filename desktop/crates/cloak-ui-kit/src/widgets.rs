//! Composable responsive UI primitives, shared `/break-ui` fixtures, and per-window lifecycle helpers.

use crate::{
    BreakUiMode, NoticeTone, labeled_stack, metric_tile, notice_banner, quiet_value,
    rounded_surface, row_divider, section_header, settings_group,
};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState, TextareaState},
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// Shared `/break-ui` worst-case stress strings reused across spheres.
pub const WORST_NAME: &str = "Aleksandra Wiśniewska-Kowalczyk · 日本語ドキュメント · Tiếng Việt";
pub const WORST_EMAIL: &str = "bartholomew.fitzgerald@northwind-industries-holdings.example.com";
pub const WORST_URL: &str =
    "https://huggingface.co/northwind-holdings/DeepSeek-V4.1-GGUF/resolve/9f8e7d6c/model-01.gguf";
pub const WORST_HASH: &str =
    "sha256:9f4e2a8c7d10b4c6f891a2e554d0c7e138b6a192e5f0d8a3c4b712e904a6c11f";
pub const WORST_CJK_RTL: &str = "日本語・한국어・Tiếng Việt Kiểm Tra · مرحبا بالعالم";
pub const WORST_ZWJ_EMOJI: &str = "👩🏽‍💻 Priya";
pub const WORST_VIETNAMESE: &str = "Đặng Thị Ngọc Hân";
pub const WORST_SHORT_NAME: &str = "J";
pub const WORST_SUFFIX_NAME: &str = "Christopher Alexander Montgomery III";
pub const WORST_MARKUP: &str = "<script>alert(1)</script> **bold**";
pub const WORST_MULTILINE: &str = "Line one\nLine two";

/// Shared text-field character caps matching single-line and long-form desktop inputs.
pub const INPUT_MAX_SHORT: usize = 128;
pub const INPUT_MAX_NAME: usize = 256;
pub const INPUT_MAX_PATH: usize = 4_096;
pub const INPUT_MAX_PROMPT: usize = 16_384;
pub const INPUT_MAX_LONG: usize = 65_536;

/// Rejects single-line edits with embedded line breaks or more than `max_chars` Unicode scalars.
pub fn cap_input_len(state: InputState, max_chars: usize) -> InputState {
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
    cap_input_len(
        InputState::new(window, cx).placeholder(placeholder),
        max_chars,
    )
}

/// Tracks the last accepted text & Unicode scalar count for [`cap_textarea_entity`].
#[derive(Clone, Default)]
pub struct TextareaCapGuard(Arc<Mutex<(String, usize)>>);

fn scalar_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

impl TextareaCapGuard {
    /// Updates the guard to match a programmatic change (`set_value` does not emit `Change`)
    /// and returns the previous buffer so callers can wipe sensitive drafts if needed.
    pub fn sync(&self, value: &str) -> String {
        let count = scalar_len(value);
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::mem::replace(&mut g.0, value.to_owned());
        g.1 = count;
        prev
    }

    /// Sets `textarea`'s value programmatically while keeping the cap guard synchronized,
    /// returning the previous buffer for optional wiping.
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

/// Rejects multi-line `TextareaState` edits that grow past `max_chars` Unicode scalars by
/// reverting to the last accepted text instead of truncating the tail (`gpui-base` only
/// exposes `InputState::validate` on single-line inputs). Pre-existing oversized text can
/// still be trimmed. Callers must sync programmatic `set_value` writes via the returned guard.
pub fn cap_textarea_entity(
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

/// Parses pipe-delimited fixture rows with at least `min_cols` fields.
pub fn pipe_parse<T>(rows: &[&str], min_cols: usize, f: impl Fn(&[&str]) -> T) -> Vec<T> {
    rows.iter()
        .filter_map(|raw| {
            let p: Vec<&str> = raw.split('|').collect();
            (p.len() >= min_cols).then(|| f(&p))
        })
        .collect()
}

pub const fn pick<'a>(cond: bool, t: &'a str, f: &'a str) -> &'a str {
    if cond { t } else { f }
}

pub fn scroll_pane(id: impl Into<ElementId>) -> Stateful<Div> {
    v_scroll(id).p_4()
}

pub fn banner(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &App,
) -> Div {
    notice_banner(tone, title, Some(body.into()), cx)
}

pub fn section_sub(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> Div {
    section_header(title, Some(subtitle.into()), cx)
}

pub fn empty_group(
    id: impl Into<ElementId>,
    msg: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    settings_group(id, cx).p_3().child(quiet_value(msg, cx))
}

pub fn check_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    spec: (impl Into<ElementId>, impl Into<SharedString>, bool, bool),
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    row_sub(
        title,
        subtitle,
        labeled_checkbox(spec.0, spec.1, spec.2, spec.3, on_change),
        cx,
    )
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

/// Renders a compact browser-style link destination preview strip for `TextView::on_link_hover`.
pub fn link_hover_bar(
    id: impl Into<ElementId>,
    badge: impl Into<SharedString>,
    href: &str,
    cx: &App,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .px_2p5()
        .py_1()
        .gap_2()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child(badge.into()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(href.to_owned()),
        )
}

pub fn switch_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    spec: (impl Into<ElementId>, bool, bool),
    on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let title: SharedString = title.into();
    let el_id: ElementId = spec.0.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    let sw = Switch::new(el_id)
        .checked(spec.1)
        .disabled(spec.2)
        .accessibility_label(title.clone())
        .when_some(a11y_id, |s, aid| s.accessibility_id(aid))
        .on_click(on_click);
    row_sub(title, subtitle, sw, cx)
}

pub fn metrics_rows<L, V, S>(rows: impl IntoIterator<Item = (L, V, S)>, cx: &App) -> Div
where
    L: Into<SharedString>,
    V: Into<SharedString>,
    S: Into<SharedString>,
{
    h_flex().w_full().min_w_0().gap_2().flex_wrap().children(
        rows.into_iter()
            .map(|(l, v, s)| metric_tile(l.into(), v.into(), Some(s.into()), cx)),
    )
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
    let border: Hsla = if selected {
        cx.theme().primary
    } else {
        cx.theme().border
    };
    let (title, sub, meta) = text;
    h_flex()
        .id(id)
        .w_full()
        .h(rems(height_px / 16.0))
        .min_w_0()
        .px_3()
        .py_2()
        .gap_2()
        .items_start()
        .justify_between()
        .overflow_hidden()
        .border_b_1()
        .border_color(border)
        .when(selected, |row| row.bg(cx.theme().accent))
        .cursor_pointer()
        .on_click(on_select)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_0p5()
                .child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .font_medium()
                        .truncate()
                        .child(title),
                )
                .when_some(sub, |c, s| c.child(quiet_value(s, cx).min_w_0().truncate()))
                .when_some(meta, |c, m| {
                    c.child(quiet_value(m, cx).min_w_0().truncate())
                }),
        )
        .child(v_flex().flex_shrink_0().items_end().gap_1().child(right))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Ghost,
    Danger,
}

pub fn btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    let b = Button::new(el_id)
        .xsmall()
        .max_w_full()
        .min_w_0()
        .label(label)
        .disabled(disabled)
        .when_some(a11y_id, |b, aid| b.accessibility_id(aid))
        .on_click(on_click);
    match kind {
        Btn::Primary => b.primary(),
        Btn::Ghost => b.ghost(),
        Btn::Danger => b.danger(),
    }
}

pub fn act_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    btn(id, label, kind, false, on_click)
}

pub fn v_btn<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
    dis: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    btn(
        id,
        label,
        kind,
        dis,
        cx.listener(move |v, _, _, cx| f(v, cx)),
    )
}

pub fn v_ghost<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    v_btn(id, label, Btn::Ghost, false, f, cx)
}

pub fn v_primary<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    dis: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    v_btn(id, label, Btn::Primary, dis, f, cx)
}

/// Single-choice view-bound pill button (suppresses re-selecting when already active).
pub fn v_choice<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    choice_btn(id, label, active, cx.listener(move |v, _, _, cx| f(v, cx)))
}

/// Reversible view-bound toggle pill button (`aria-pressed`, always clickable while active).
pub fn v_toggle<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    toggle_btn(id, label, active, cx.listener(move |v, _, _, cx| f(v, cx)))
}

pub fn v_row_btn<V: 'static>(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let b = v_btn(action.0, action.1, action.2, action.3, f, cx);
    row_sub(title, subtitle, b, cx)
}

pub fn labeled_checkbox(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .label(label.into())
        .checked(checked)
        .disabled(disabled)
        .on_change(on_change)
}

/// Reversible toggle pill button (`toggled` ARIA state, always clickable when active).
pub fn toggle_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    act_btn(
        id,
        label,
        if active { Btn::Primary } else { Btn::Ghost },
        on_click,
    )
    .toggled(active)
}

/// Single-choice pill button (`aria_selected`, ignores clicks when already active).
pub fn choice_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    act_btn(
        id,
        label,
        if active { Btn::Primary } else { Btn::Ghost },
        move |ev, window, cx| {
            if !active {
                on_click(ev, window, cx);
            }
        },
    )
    .aria_selected(active)
}

/// Segmented pill button with a leading Lucide icon matching Cloak Stable's `SettingsSubTabBar`.
pub fn icon_choice_btn(
    id: impl Into<ElementId>,
    icon: crate::LucideIcon,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    let label: SharedString = label.into();
    let b = Button::new(el_id)
        .xsmall()
        .accessibility_label(label.clone())
        .when_some(a11y_id, |b, aid| b.accessibility_id(aid))
        .aria_selected(active)
        .on_click(on_click)
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(div().flex_shrink_0().child(crate::lucide_icon(icon, 13.0)))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .whitespace_nowrap()
                        .child(label),
                ),
        );
    if active { b.primary() } else { b.ghost() }
}

pub fn choice_strip<T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    items: &[(T, &'static str)],
    active: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let cb = Rc::new(on_select);
    h_flex()
        .gap_1()
        .flex_wrap()
        .children(items.iter().enumerate().map(move |(ix, &(val, label))| {
            let cb_c = cb.clone();
            choice_btn(
                format!("{prefix}-{ix}"),
                label,
                active == val,
                move |_, w, cx| cb_c(val, w, cx),
            )
        }))
}

pub fn compact_scroll_tabs<T: Copy + PartialEq + 'static>(
    id: &'static str,
    prefix: &'static str,
    items: &[(T, &'static str)],
    active: T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let cb = Rc::new(on_select);
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .min_h(rems(2.1))
        .py_1()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .overflow_x_scroll()
        .children(items.iter().enumerate().map(move |(ix, &(val, label))| {
            let cb_c = cb.clone();
            div().flex_shrink_0().child(choice_btn(
                format!("{prefix}-{ix}"),
                label,
                active == val,
                move |_, w, cx| cb_c(val, w, cx),
            ))
        }))
}

pub fn col() -> Div {
    v_flex().w_full().min_w_0().gap_2()
}

pub fn row_wrap() -> Div {
    h_flex()
        .max_w_full()
        .min_w_0()
        .gap_1p5()
        .items_center()
        .flex_wrap()
}

pub fn wrap_bar() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .items_center()
        .flex_wrap()
}

pub fn adaptive_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> Div {
    let left = labeled_stack(
        div().text_sm().font_medium().child(title.into()),
        subtitle,
        cx,
    )
    .flex_1()
    .min_w(px(140.));
    h_flex()
        .w_full()
        .min_w_0()
        .px_3()
        .py_2p5()
        .gap_2()
        .items_start()
        .justify_between()
        .flex_wrap()
        .child(left)
        .child(row_wrap().flex_shrink_0().max_w_full().child(right))
}

pub fn row_sub(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> AnyElement {
    adaptive_row(title, Some(subtitle.into()), right, cx).into_any_element()
}

pub fn grouped_rows(
    id: impl Into<ElementId>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let mut grp = settings_group(id, cx);
    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            grp = grp.child(row_divider(cx));
        }
        grp = grp.child(row);
    }
    grp
}

pub fn kv_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    value: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    adaptive_row(title, subtitle, quiet_value(value, cx), cx).into_any_element()
}

pub fn kv_sub(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    value: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    kv_row(title, Some(subtitle.into()), value, cx)
}

pub fn kv_group<K, S, V>(
    id: impl Into<ElementId>,
    rows: impl IntoIterator<Item = (K, S, V)>,
    cx: &App,
) -> Stateful<Div>
where
    K: Into<SharedString>,
    S: Into<SharedString>,
    V: Into<SharedString>,
{
    grouped_rows(
        id,
        rows.into_iter().map(|(k, s, v)| kv_sub(k, s, v, cx)),
        cx,
    )
}

pub fn action_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    row_sub(
        title,
        subtitle,
        btn(action.0, action.1, action.2, action.3, on_click),
        cx,
    )
}

pub fn header_bar(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: Option<AnyElement>,
    cx: &App,
) -> Div {
    wrap_bar()
        .justify_between()
        .child(
            section_header(title, subtitle, cx)
                .w_auto()
                .flex_1()
                .min_w(px(160.))
                .max_w_full(),
        )
        .when_some(right, |el, r| el.child(r))
}

pub fn card_box(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    rounded_surface(id, cx).p_3().gap_2()
}

pub fn muted_card_box(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .p_3()
        .gap_2()
        .rounded(px(10.))
        .border_1()
        .border_color(cx.theme().border)
}

pub fn sub_surface(cx: &App) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .p_2()
        .gap_1()
        .rounded_sm()
        .bg(cx.theme().secondary)
}

pub fn inset_text_box(text: impl Into<SharedString>, muted: bool, cx: &App) -> Div {
    let fg = if muted {
        cx.theme().muted_foreground
    } else {
        cx.theme().foreground
    };
    div()
        .w_full()
        .p_2()
        .rounded(px(6.))
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(fg)
        .child(text.into())
}

pub fn section_heading_xs(text: impl Into<SharedString>) -> Div {
    div().text_xs().font_semibold().child(text.into())
}

pub fn section_heading_sm(text: impl Into<SharedString>) -> Div {
    div().text_sm().font_semibold().child(text.into())
}

pub fn btn_pair(a: impl IntoElement, b: impl IntoElement) -> Div {
    row_wrap().child(a).child(b)
}

pub fn input_bar(
    id: impl Into<ElementId>,
    input: Option<&Entity<InputState>>,
    action: impl IntoElement,
) -> Div {
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    h_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .items_center()
        .flex_wrap()
        .when_some(input, |el, inp| {
            el.child(
                div().flex_1().min_w(px(120.)).max_w_full().child(
                    Input::new(inp)
                        .id(el_id)
                        .when_some(a11y_id, |i, aid| i.accessibility_id(aid))
                        .w_full(),
                ),
            )
        })
        .child(div().flex_shrink_0().child(action))
}

pub fn progress_bar(pct: u64, cx: &App) -> Div {
    progress_bar_toned(pct, NoticeTone::InfoBlue, cx)
}

pub fn progress_bar_toned(pct: u64, tone: NoticeTone, cx: &App) -> Div {
    div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .bg(cx.theme().border)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative((pct.min(100) as f32) / 100.0))
                .rounded_full()
                .bg(rgb(tone.border_hex(cx.theme().is_dark()))),
        )
}

pub fn padded_notice(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: Option<SharedString>,
    cx: &App,
) -> AnyElement {
    div()
        .px_3()
        .py_2()
        .child(notice_banner(tone, title, body, cx))
        .into_any_element()
}

pub fn maybe_group_rows(
    id: impl Into<ElementId>,
    empty_msg: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    if rows.is_empty() {
        empty_group(id, empty_msg, cx)
    } else {
        grouped_rows(id, rows, cx)
    }
}

pub fn list_or_notice<C, E>(
    empty: bool,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    cx: &mut C,
    build_list: impl FnOnce(&mut C) -> E,
) -> AnyElement
where
    C: std::ops::Deref<Target = App>,
    E: IntoElement,
{
    if empty {
        banner(NoticeTone::Neutral, title, body, cx).into_any_element()
    } else {
        build_list(cx).into_any_element()
    }
}

crate::impl_window_store_global!(tuple GlobalBreakUiStore, BreakUiMode);

/// Registers window-close eviction for a window's single global `BreakUiMode` slot.
pub fn bind_break_ui_window_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
    if crate::SHOW_BREAK_UI {
        ensure_global_window_eviction::<BreakUiMode, GlobalBreakUiStore>(window_id, window, cx);
    }
}

/// Returns the active per-window `BreakUiMode` (`BreakUiMode::Normal` when `SHOW_BREAK_UI` is off).
pub fn break_ui_mode_for(window_id: &str, cx: &App) -> BreakUiMode {
    if !crate::SHOW_BREAK_UI {
        return BreakUiMode::Normal;
    }
    cx.try_global::<GlobalBreakUiStore>()
        .map_or(BreakUiMode::Normal, |g| g.0.read_for(window_id))
}

/// Updates a window's single global `BreakUiMode` slot and returns the previous value.
pub fn set_break_ui_mode_for(window_id: &str, mode: BreakUiMode, cx: &mut App) -> BreakUiMode {
    if !crate::SHOW_BREAK_UI {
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

pub fn break_ui_toolbar(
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
        .rounded(px(8.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .children(BreakUiMode::ALL.iter().copied().map(move |mode| {
            let cb_click = cb.clone();
            choice_btn(
                format!("{id_prefix}-{}", mode.id()),
                mode.label(),
                current == mode,
                move |_, w, cx| cb_click(&mode, w, cx),
            )
        }))
}

pub fn dev_preview_banner(mode: BreakUiMode, detail: impl Into<SharedString>, cx: &App) -> Div {
    banner(
        NoticeTone::InfoBlue,
        format!("BreakUI Preview ({})", mode.label()),
        detail,
        cx,
    )
}

pub fn empty_state_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    action: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    card_box(id, cx)
        .p_4()
        .child(section_heading_sm(title))
        .child(quiet_value(body, cx))
        .when_some(action, |el, act| el.child(act))
}

pub fn virtual_list_frame(
    id: impl Into<ElementId>,
    height_px: f32,
    list: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    settings_group(id, cx).h(px(height_px)).child(list)
}

pub fn vlist_flex_frame(
    id: impl Into<ElementId>,
    min_h_px: f32,
    list: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    settings_group(id, cx)
        .flex_1()
        .min_h(px(min_h_px))
        .child(list)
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
    let title = title.into();
    let tip: SharedString = match subtitle.as_deref() {
        Some(sub) if !sub.is_empty() => format!("{title}\n{sub}").into(),
        _ => title.clone(),
    };
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .h(px(height_px))
        .px_3()
        .gap_2()
        .items_center()
        .justify_between()
        .overflow_hidden()
        .border_b_1()
        .border_color(border_col)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_0p5()
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .font_medium()
                        .truncate()
                        .child(title),
                )
                .when_some(subtitle, |c, s| {
                    c.child(quiet_value(s, cx).min_w_0().truncate())
                }),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap_1p5()
                .items_center()
                .child(right),
        )
}

/// Compact inline status, following Cloak's CalmStatusLabel.
pub fn status_pill(label: impl Into<SharedString>, tone: NoticeTone, cx: &App) -> Div {
    let ink = match tone {
        NoticeTone::Neutral | NoticeTone::LiveGreen => cx.theme().muted_foreground,
        NoticeTone::InfoBlue => cx.theme().link,
        NoticeTone::SecurityOrange => cx.theme().warning,
        NoticeTone::ErrorRed => cx.theme().danger,
    };
    h_flex()
        .max_w_full()
        .min_w_0()
        .items_center()
        .gap(px(5.))
        .text_xs()
        .text_color(ink)
        .when(tone != NoticeTone::Neutral, |row| {
            row.font_medium().child(
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(tone.border_hex(cx.theme().is_dark()))),
            )
        })
        .child(div().min_w_0().truncate().child(label.into()))
}

pub fn modal_frame(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    close_id: impl Into<ElementId>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let head = labeled_stack(section_heading_sm(title), subtitle, cx)
        .flex_1()
        .min_w_0();
    card_box(id, cx).bg(cx.theme().background).child(
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .justify_between()
            .gap_2()
            .child(head)
            .child(act_btn(close_id, "Close", Btn::Ghost, on_close)),
    )
}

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

pub fn window_mount_hook(on_mount: impl FnOnce(&mut Window, &mut App) + 'static) -> AnyElement {
    WindowMountHook { cb: on_mount }.into_any_element()
}

pub fn v_scroll(id: impl Into<ElementId>) -> Stateful<Div> {
    v_flex()
        .id(id)
        .size_full()
        .min_w_0()
        .gap_3()
        .overflow_y_scroll()
}

pub fn padded_quiet(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .px_3()
        .py_2()
        .child(quiet_value(text, cx))
        .into_any_element()
}

pub fn action_group(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    sub: Option<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    col()
        .child(section_header(title, sub, cx))
        .child(grouped_rows(id, rows, cx))
}

pub fn section_kv<K, S, V>(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    sub: Option<SharedString>,
    rows: impl IntoIterator<Item = (K, S, V)>,
    cx: &App,
) -> Div
where
    K: Into<SharedString>,
    S: Into<SharedString>,
    V: Into<SharedString>,
{
    action_group(
        id,
        title,
        sub,
        rows.into_iter().map(|(k, s, v)| kv_sub(k, s, v, cx)),
        cx,
    )
}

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

/// Match the lighter selection used in the secondary navigation column.
pub fn sidebar_button(button: Button, selected: bool, cx: &App) -> Button {
    button.ghost().aria_selected(selected).map(|button| {
        if selected {
            button.bg(cx.theme().accent).text_color(cx.theme().primary)
        } else {
            button.text_color(cx.theme().foreground.opacity(0.82))
        }
    })
}

pub fn sidebar_rail(id: impl Into<ElementId>, width_px: f32, cx: &App) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w(px(width_px))
        .flex_shrink_0()
        .h_full()
        .p_2()
        .gap_1()
        .border_r_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_y_scroll()
}

pub fn mark_deep_link_consumed(dl: &str) -> String {
    format!("{dl} · opened")
}

/// Renders natively selectable, word-wrapping body text (`SelectableText`).
pub fn selectable_text(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .text_sm()
        .line_height(rems(1.38))
        .text_color(cx.theme().foreground)
        .child(SelectableText::new(id.into(), text.into()))
}

/// Renders natively selectable monospace text for hashes, addresses, endpoints, and receipts.
pub fn selectable_mono(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .line_height(rems(1.32))
        .text_color(cx.theme().foreground)
        .child(SelectableText::new(id.into(), text.into()))
}

/// Renders an adaptive settings row whose detail text is natively selectable.
pub fn selectable_row(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    detail: impl Into<String>,
    mono: bool,
    right: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let body = if mono {
        selectable_mono(id, detail, cx)
    } else {
        selectable_text(id, detail, cx)
    };
    let left = v_flex()
        .flex_1()
        .min_w(px(140.))
        .gap_0p5()
        .child(
            div()
                .text_sm()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(title.into()),
        )
        .child(body);
    h_flex()
        .w_full()
        .min_w_0()
        .px_3()
        .py_2p5()
        .gap_2()
        .items_start()
        .justify_between()
        .flex_wrap()
        .child(left)
        .child(row_wrap().flex_shrink_0().max_w_full().child(right))
        .into_any_element()
}

/// Clamps modal/sheet vertical scroll height against the live viewport and rem size
/// so controls stay reachable on short windows or zoomed fonts.
pub fn clamped_sheet(id: impl Into<ElementId>, window: &Window) -> Stateful<Div> {
    let vh = window.viewport_size().height;
    let max_h = (vh * 0.66)
        .min(vh - px(136.) - window.rem_size() * 2.5)
        .max(px(80.));
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .max_h(max_h)
        .overflow_y_scroll()
}

/// Picks a compact label when viewport width drops below `20rem` (adapts to font zoom).
pub fn compact_label(window: &Window, full: &'static str, short: &'static str) -> &'static str {
    if window.viewport_size().width < window.rem_size() * 20. {
        short
    } else {
        full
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

pub fn ensure_global_window_eviction<T, G>(window_id: &str, window: &mut Window, cx: &mut App)
where
    T: 'static,
    G: WindowStoreGlobal<T>,
{
    ensure_global_window_eviction_with::<T, G>(window_id, window, cx, |_, _| {});
}

pub fn ensure_global_window_eviction_with<T, G>(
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

/// Encodes `payload` into a monochrome QR matrix (ISO/IEC 18004, EC Level M via `qrcode`).
/// Returns `None` if `payload` is empty or exceeds QR capacity.
pub fn encode_qr(payload: &[u8]) -> Option<Arc<QrMatrix>> {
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

/// Renders a pre-encoded, camera-scannable monochrome QR symbol on a solid white card with a full
/// ISO/IEC 18004 4-module quiet zone on all four sides (never inverted in dark mode).
pub fn qr_code_card(
    id: impl Into<ElementId>,
    matrix: Option<Arc<QrMatrix>>,
    target_px: f32,
    cx: &App,
) -> AnyElement {
    let Some(matrix) = matrix.filter(|m| m.is_valid()) else {
        return quiet_value("QR payload exceeds capacity — copy link instead.", cx)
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
        .rounded(px(10.))
        .bg(rgb(0xFFFFFF))
        .border_1()
        .border_color(cx.theme().border)
        .flex_shrink_0()
        .child(qr_canvas)
        .into_any_element()
}

/// Compact colored status indicator dot (`LiveGreen`, `SecurityOrange`, `ErrorRed`, etc.).
pub fn status_dot(tone: NoticeTone, size_px: f32, cx: &App) -> Div {
    div()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded_full()
        .bg(rgb(tone.border_hex(cx.theme().is_dark())))
}

/// View-bound switch row wrapping `switch_row` with `cx.listener`.
pub fn v_switch_row<V: 'static>(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    spec: (impl Into<ElementId>, bool, bool),
    f: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    switch_row(
        title,
        subtitle,
        spec,
        cx.listener(move |v, checked: &bool, _, cx| f(v, *checked, cx)),
        cx,
    )
}

/// View-bound single-choice strip backed by `choice_strip`.
pub fn v_choice_strip<V: 'static, T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    items: &[(T, &'static str)],
    active: T,
    f: impl Fn(&mut V, T, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Div {
    let weak = cx.weak_entity();
    let f = Rc::new(f);
    choice_strip(prefix, items, active, move |val, _, cx| {
        let f = f.clone();
        let _ = weak.update(cx, |v, cx| f(v, val, cx));
    })
}

/// Renders a standard key-value row whose trailing value is a semantic `status_pill`.
pub fn kv_badge_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    badge: (impl Into<SharedString>, NoticeTone),
    cx: &App,
) -> AnyElement {
    row_sub(title, subtitle, status_pill(badge.0, badge.1, cx), cx)
}

/// Card surface with standard header (`title`, optional `subtitle`, optional `right` control).
pub fn titled_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    right: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    card_box(id, cx).child(
        wrap_bar()
            .justify_between()
            .child(
                labeled_stack(section_heading_xs(title), subtitle, cx)
                    .flex_1()
                    .min_w(px(140.)),
            )
            .when_some(right, |bar, el| bar.child(el)),
    )
}

/// Renders a unified notice stack (optional BreakUI preview banner, posture/error/status banners).
pub fn notice_stack(
    preview: Option<(BreakUiMode, &'static str)>,
    error: Option<SharedString>,
    status: Option<SharedString>,
    cx: &App,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some((mode, detail)) = preview
        && mode != BreakUiMode::Normal
    {
        out.push(dev_preview_banner(mode, detail, cx).into_any_element());
    }
    if let Some(err) = error {
        out.push(notice_banner(NoticeTone::ErrorRed, err, None, cx).into_any_element());
    }
    if let Some(info) = status {
        out.push(notice_banner(NoticeTone::InfoBlue, info, None, cx).into_any_element());
    }
    out
}

/// Shared external-browser destination confirmation bar (`Cancel` / `Open in Browser`).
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
    wrap_bar()
        .id(id)
        .px_3()
        .py_2()
        .gap_3()
        .justify_between()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(rgb(
            NoticeTone::SecurityOrange.border_hex(cx.theme().is_dark())
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(section_heading_xs(headline))
                .child(quiet_value(url_display, cx)),
        )
        .child(btn_pair(
            act_btn(cancel.0, "Cancel", Btn::Ghost, cancel.1),
            btn(
                confirm.0,
                "Open in Browser",
                Btn::Primary,
                confirm.1,
                confirm.2,
            ),
        ))
}

/// Standard responsive integration workbench frame: optional left sidebar rail on wide viewports
/// plus scrollable main content pane with compact-aware padding.
pub fn workbench_frame(
    shell_id: impl Into<ElementId>,
    main_id: impl Into<ElementId>,
    compact: bool,
    sidebar: Option<AnyElement>,
    children: impl IntoIterator<Item = AnyElement>,
) -> Stateful<Div> {
    let main = v_flex()
        .id(main_id)
        .flex_1()
        .min_w_0()
        .h_full()
        .when(compact, |el| el.p_2().gap_2())
        .when(!compact, |el| el.p_4().gap_3())
        .overflow_y_scroll()
        .children(children);
    h_flex()
        .id(shell_id)
        .size_full()
        .min_w_0()
        .overflow_hidden()
        .when(!compact, |row| row.children(sidebar))
        .child(main)
}
