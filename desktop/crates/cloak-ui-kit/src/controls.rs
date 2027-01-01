//! Layer 3: Composable Rows, Meters & Controls — 14 deep primitives plus unified `Btn` & `UiSurface`:
//! `Row`, `ToggleRow`, `ProgressRow`, `MetricStrip`/`MetricItem`, `MeterCard`, `VirtualList`,
//! `StatusPill`, `PostureBanner`, `EmptyState`, `ConfirmSheet`/`ClearSignSheet`, `SearchInput`,
//! `CopySecretButton`, `ActionBar`, `WaterfallTierList`.

use std::rc::Rc;

use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, VirtualListScrollHandle, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::{Dialog, DialogEntrance, DialogId},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    switch::Switch,
    tooltip::Tooltip,
    v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::{BrandMark, LucideIcon};
use crate::shell::SectionTabs;
use crate::tokens::{
    BreakUiHarness, BreakUiMode, InputCap, NoticeTone, PrivacyBadgeTone, ThemeTokens,
    a11y_id_from_element_id, clamp_unit, paint_poly, safe_px,
};

pub(crate) trait CraftLayoutExt: Styled + Sized {
    fn wrap_safe(self) -> Self {
        self.min_w_0().max_w_full()
    }

    fn flex_grow_min(self, min_px: f32) -> Self {
        self.flex_1().min_w(px(min_px)).max_w_full()
    }

    fn flex_fill(self) -> Self {
        self.flex_1().min_w_0().h_full().overflow_hidden()
    }

    fn card_chrome(self, radius: f32, bg: Hsla, border: Hsla) -> Self {
        self.rounded(px(radius))
            .bg(bg)
            .border_1()
            .border_color(border)
    }

    fn toned_card(self, radius: f32, tone: NoticeTone, cx: &App) -> Self {
        self.card_chrome(
            radius,
            ThemeTokens::of(cx).card_surface,
            tone.subtle_border(cx),
        )
    }
}

impl<T: Styled + Sized> CraftLayoutExt for T {}

pub(crate) fn h_row(gap_px: f32) -> Div {
    h_flex().w_full().min_w_0().items_center().gap(px(gap_px))
}

pub(crate) fn h_between(gap_px: f32) -> Div {
    h_row(gap_px).justify_between()
}

pub(crate) fn v_col(gap_px: f32) -> Div {
    v_flex().w_full().min_w_0().gap(px(gap_px))
}

pub(crate) fn trunc(text: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(text.into())
}

pub(crate) fn shrink0(el: impl IntoElement) -> Div {
    div().flex_shrink_0().child(el)
}

pub(crate) fn tab_quiet(text: impl Into<SharedString>, cx: &App) -> Div {
    UiSurface::quiet(text, cx).font_features(ThemeTokens::tabular_nums())
}

pub(crate) fn tab_trunc(text: impl Into<SharedString>, max_px: f32, cx: &App) -> Div {
    tab_quiet(text, cx)
        .flex_shrink_0()
        .max_w(px(max_px))
        .truncate()
}

pub(crate) fn a11y_btn(id: impl Into<ElementId>) -> Button {
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    Button::new(el_id).when_some(a11y_id, |b, aid| b.accessibility_id(aid))
}

fn a11y_input(id: impl Into<ElementId>, state: &Entity<InputState>) -> Input {
    let el_id: ElementId = id.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    Input::new(state)
        .id(el_id)
        .when_some(a11y_id, |i, aid| i.accessibility_id(aid))
        .w_full()
}

fn make_switch(
    spec: (impl Into<ElementId>, bool, bool),
    a11y: SharedString,
    on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Switch {
    let el_id: ElementId = spec.0.into();
    let a11y_id = a11y_id_from_element_id(&el_id);
    Switch::new(el_id)
        .checked(spec.1)
        .disabled(spec.2)
        .accessibility_label(a11y)
        .when_some(a11y_id, |s, aid| s.accessibility_id(aid))
        .on_click(on_click)
}

macro_rules! btn_shorthands {
    () => {};
    (click $name:ident ( $( $extra:ident : $ety:ty ),* ) => $kind:expr, $dis:expr; $($rest:tt)*) => {
        pub fn $name(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            $( $extra: $ety, )*
            on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        ) -> Button {
            Self::of(id, label, $kind, $dis, on_click)
        }
        btn_shorthands!($($rest)*);
    };
    (view $name:ident ( $( $extra:ident : $ety:ty ),* ) => $target:ident ( $( $arg:expr ),* ); $($rest:tt)*) => {
        pub fn $name<V: 'static>(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            $( $extra: $ety, )*
            f: impl Fn(&mut V, &mut Context<V>) + 'static,
            cx: &mut Context<V>,
        ) -> Button {
            Self::$target(id, label, $( $arg, )* cx.listener(move |v, _, _, cx| f(v, cx)))
        }
        btn_shorthands!($($rest)*);
    };
    (view_w $name:ident ( $( $extra:ident : $ety:ty ),* ) => $target:ident ( $( $arg:expr ),* ); $($rest:tt)*) => {
        pub fn $name<V: 'static>(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            $( $extra: $ety, )*
            f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
            cx: &Context<V>,
        ) -> Button {
            Self::$target(id, label, $( $arg, )* cx.listener(move |v, _, w, cx| f(v, w, cx)))
        }
        btn_shorthands!($($rest)*);
    };
}

/// Unified button hierarchy & factory constructors (Primary / Secondary / Ghost / Danger / Choice / Toggle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

impl Btn {
    /// Shared pointer feedback for labelled buttons and custom navigation content.
    pub fn interactive(
        id: impl Into<ElementId>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        crate::motion::ButtonTint::attach(a11y_btn(id), on_click)
    }

    pub const fn active_kind(active: bool) -> Self {
        if active { Self::Primary } else { Self::Ghost }
    }

    fn build(
        id: impl Into<ElementId>,
        kind: Self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let b = Self::interactive(id, on_click)
            .xsmall()
            .wrap_safe()
            .min_h(px(24.))
            .px(px(8.))
            .rounded(px(ThemeTokens::RADIUS_INPUT));
        match kind {
            Self::Primary => b.primary(),
            Self::Secondary => b.small().outline(),
            Self::Ghost => b.ghost(),
            Self::Danger => b.danger(),
        }
    }

    fn choice_btn(
        id: impl Into<ElementId>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::build(id, Self::active_kind(active), move |ev, w, cx| {
            if !active {
                on_click(ev, w, cx);
            }
        })
        .aria_selected(active)
    }

    pub fn segment(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        disabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Button {
        SectionTabs::tab(
            Self::interactive(id, on_click)
                .label(label)
                .disabled(disabled),
            active,
            cx,
        )
    }

    pub fn of(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Self,
        disabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::build(id, kind, on_click)
            .label(label)
            .disabled(disabled)
    }

    pub fn with_disabled_reason(
        btn: Button,
        disabled: bool,
        reason: Option<impl Into<SharedString>>,
    ) -> Button {
        if disabled && let Some(tip) = reason {
            btn.tooltip(tip)
        } else {
            btn
        }
    }

    pub fn choice(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::choice_btn(id, active, on_click).label(label)
    }

    pub fn toggle(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::act(id, label, Self::active_kind(active), on_click).toggled(active)
    }

    btn_shorthands! {
        click act(kind: Self) => kind, false;
        click primary(disabled: bool) => Self::Primary, disabled;
        click ghost() => Self::Ghost, false;
        view view(kind: Self, dis: bool) => of(kind, dis);
        view v_ghost() => of(Self::Ghost, false);
        view v_primary(dis: bool) => of(Self::Primary, dis);
        view v_choice(active: bool) => choice(active);
        view v_toggle(active: bool) => toggle(active);
        view_w v_win(kind: Self, dis: bool) => of(kind, dis);
        view_w v_win_act(kind: Self) => of(kind, false);
    }

    /// An icon with a persistent accessible name and a short hover label.
    pub fn symbol(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        icon: LucideIcon,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let label = label.into();
        Self::interactive(id, on_click)
            .ghost()
            .xsmall()
            .size(px(28.))
            .p_0()
            .rounded(px(7.))
            .accessibility_label(label.clone())
            .tooltip(label)
            .child(BrandMark::icon(icon, 15.))
    }

    pub fn close_icon(
        id: impl Into<ElementId>,
        a11y_label: impl Into<SharedString>,
        size: f32,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::interactive(id, on_click)
            .xsmall()
            .ghost()
            .accessibility_label(a11y_label)
            .child(BrandMark::icon(LucideIcon::X, size))
    }

    pub fn icon_choice(
        id: impl Into<ElementId>,
        icon: LucideIcon,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let label: SharedString = label.into();
        let inner = h_flex()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .child(shrink0(BrandMark::icon(icon, 13.0)))
            .child(trunc(label.clone()).text_xs().font_medium());
        Self::choice_btn(id, active, on_click)
            .accessibility_label(label)
            .child(inner)
    }

    pub fn pair(a: impl IntoElement, b: impl IntoElement) -> Div {
        UiSurface::row_wrap().child(a).child(b)
    }
}

/// Calm neutral surfaces, grouped containers, typography helpers, and scroll stacks.
pub struct UiSurface;

impl UiSurface {
    /// A short, theme-aware hover label. Keep technical detail in the inspector.
    pub fn hint(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
        let text = text.into();
        move |window, cx| {
            Tooltip::new(text.clone())
                .max_w(rems(18.))
                .text_xs()
                .line_height(relative(1.35))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(6.))
                .shadow_sm()
                .build(window, cx)
        }
    }

    /// Quiet inline `?` help indicator with hover/focus tooltip so rows stay scannable.
    pub fn help_tip(
        id: impl Into<ElementId>,
        tip: impl Into<SharedString>,
        cx: &App,
    ) -> AnyElement {
        let tip: SharedString = tip.into();
        div()
            .id(id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(16.))
            .rounded_full()
            .text_color(cx.theme().muted_foreground)
            .hover(|s| s.text_color(cx.theme().foreground))
            .role(Role::Button)
            .aria_label(tip.clone())
            .tooltip(Self::hint(tip))
            .child(BrandMark::icon(LucideIcon::CircleQuestionMark, 12.5))
            .into_any_element()
    }

    /// Recessed macOS segmented-control track for neutral tabs and choices.
    pub fn segmented_bar(cx: &App) -> Div {
        SectionTabs::track(cx).flex_wrap()
    }

    /// Full-row clickable disclosure header (`ChevronDown` / `ChevronRight`) for progressive disclosure.
    pub fn disclosure_row(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        detail: Option<SharedString>,
        open: bool,
        on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let el_id: ElementId = id.into();
        let a11y_id = a11y_id_from_element_id(&el_id);
        let title: SharedString = title.into();
        let chevron = if open {
            LucideIcon::ChevronDown
        } else {
            LucideIcon::ChevronRight
        };
        let hover_bg = ThemeTokens::of(cx).fg.opacity(0.04);
        let label_el = Self::labeled_stack(
            div()
                .wrap_safe()
                .text_sm()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(title.clone()),
            detail,
            cx,
        )
        .flex_grow_min(120.);
        div()
            .id(el_id)
            .w_full()
            .px_3()
            .py_2()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(title)
            .when_some(a11y_id, |el, aid| el.accessibility_id(aid))
            .on_click(on_toggle)
            .child(h_between(8.).child(label_el).child(
                shrink0(BrandMark::icon(chevron, 14.)).text_color(cx.theme().muted_foreground),
            ))
            .into_any_element()
    }

    /// Native switch control with an optional hover tooltip explaining why it is disabled.
    pub fn switch_with_tip(
        spec: (impl Into<ElementId>, bool, bool),
        a11y: impl Into<SharedString>,
        disabled_reason: Option<SharedString>,
        on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let el_id: ElementId = spec.0.into();
        let dis = spec.2;
        let sw = make_switch((el_id.clone(), spec.1, dis), a11y.into(), on_click);
        if dis && let Some(tip) = disabled_reason {
            div()
                .id(format!("{el_id}-tip"))
                .flex_shrink_0()
                .tooltip(Self::hint(tip))
                .child(sw)
                .into_any_element()
        } else {
            sw.into_any_element()
        }
    }

    fn bordered(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        v_col(0.)
            .id(id)
            .rounded(px(ThemeTokens::RADIUS_CARD))
            .border_1()
            .border_color(cx.theme().border)
    }

    pub fn rounded(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::bordered(id, cx).bg(cx.theme().secondary)
    }

    pub fn card(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::rounded(id, cx).p_3().gap_2()
    }

    pub fn outlined_card(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::bordered(id, cx).p_3().gap_2()
    }

    pub fn titled_card(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        right: Option<AnyElement>,
        cx: &App,
    ) -> Stateful<Div> {
        let head = Self::labeled_stack(Self::heading_xs(title), subtitle, cx).flex_grow_min(140.);
        let bar = Self::bar().justify_between().child(head).children(right);
        Self::card(id, cx).child(bar)
    }

    pub fn group_box(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::rounded(id, cx).flex_shrink_0().overflow_hidden()
    }

    pub fn group_rows(
        id: impl Into<ElementId>,
        rows: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Stateful<Div> {
        rows.into_iter()
            .enumerate()
            .fold(Self::group_box(id, cx), |grp, (i, row)| {
                grp.when(i > 0, |g| g.child(Self::divider(cx).w_auto().mx_3()))
                    .child(row)
            })
    }

    pub fn sub(cx: &App) -> Div {
        v_col(4.)
            .p_2()
            .rounded(px(ThemeTokens::RADIUS_INPUT))
            .bg(ThemeTokens::of(cx).control_surface)
    }

    pub fn inset_text(text: impl Into<SharedString>, muted: bool, cx: &App) -> Div {
        let t = cx.theme();
        let fg = if muted {
            t.muted_foreground
        } else {
            t.foreground
        };
        div()
            .w_full()
            .min_w_0()
            .p_2()
            .card_chrome(ThemeTokens::RADIUS_INPUT, t.background, t.border)
            .text_xs()
            .text_color(fg)
            .child(text.into())
    }

    pub fn divider(cx: &App) -> Div {
        div()
            .w_full()
            .flex_shrink_0()
            .h(px(1.))
            .bg(ThemeTokens::of(cx).divider)
    }

    pub fn col() -> Div {
        v_col(8.)
    }

    pub fn bar() -> Div {
        h_row(8.).flex_wrap()
    }

    pub fn banner_bar(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::bar()
            .id(id)
            .px_4()
            .py_2()
            .gap_3()
            .justify_between()
            .bg(cx.theme().secondary)
            .border_b_1()
            .border_color(cx.theme().border)
    }

    pub fn row_wrap() -> Div {
        h_flex().wrap_safe().gap_1p5().items_center().flex_wrap()
    }

    pub fn v_scroll(id: impl Into<ElementId>) -> Stateful<Div> {
        v_col(12.).id(id).size_full().overflow_y_scroll()
    }

    pub fn scroll_pane(id: impl Into<ElementId>) -> Stateful<Div> {
        Self::v_scroll(id).p_4()
    }

    pub fn heading_xs(text: impl Into<SharedString>) -> Div {
        div().text_xs().font_semibold().child(text.into())
    }

    pub fn heading_sm(text: impl Into<SharedString>) -> Div {
        div().text_sm().font_semibold().child(text.into())
    }

    pub fn section_header(
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        cx: &App,
    ) -> Div {
        Self::labeled_stack(Self::heading_sm(title), subtitle, cx)
            .w_full()
            .min_w_0()
    }

    pub fn quiet(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .wrap_safe()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    pub fn quiet_wrap(text: impl Into<SharedString>, cx: &App) -> Div {
        Self::quiet(text, cx)
    }

    pub fn quiet_trunc(text: impl Into<SharedString>, cx: &App) -> Div {
        Self::quiet(text, cx).min_w_0().truncate()
    }

    pub(crate) fn labeled_stack(title: Div, subtitle: Option<SharedString>, cx: &App) -> Div {
        v_flex()
            .gap_0p5()
            .child(title.wrap_safe().text_color(cx.theme().foreground))
            .when_some(subtitle, |col, sub| col.child(Self::quiet_wrap(sub, cx)))
    }

    fn selectable_box(id: SharedString, text: String, mono: bool, cx: &App) -> Div {
        let t = cx.theme();
        let d = div().w_full().min_w_0().text_color(t.foreground);
        let d = if mono {
            d.font_family(t.mono_font_family.clone())
                .text_xs()
                .line_height(rems(1.32))
        } else {
            d.text_sm().line_height(rems(1.38))
        };
        d.child(SelectableText::new(id, text))
    }

    pub fn selectable_text(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
        Self::selectable_box(id.into(), text.into(), false, cx)
    }

    pub fn selectable_mono(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
        Self::selectable_box(id.into(), text.into(), true, cx)
    }

    pub fn checkbox(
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

    pub fn padded(el: impl IntoElement) -> Div {
        div().px_3().py_2().child(el)
    }

    pub fn input_bar(
        id: impl Into<ElementId>,
        input: Option<&Entity<InputState>>,
        action: impl IntoElement,
    ) -> Div {
        Self::bar()
            .when_some(input, |el, inp| {
                el.child(div().flex_grow_min(120.).child(a11y_input(id, inp)))
            })
            .child(shrink0(action))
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

    pub fn flex_input(
        id: impl Into<ElementId>,
        min_w_px: f32,
        state: &Entity<InputState>,
        disabled: bool,
    ) -> Div {
        div()
            .flex_grow_min(safe_px(min_w_px, 120.0))
            .child(a11y_input(id, state).disabled(disabled))
    }

    pub fn masked_input(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        state: &Entity<InputState>,
        disabled: bool,
    ) -> Div {
        div().flex_grow_min(140.0).child(
            a11y_input(id, state)
                .aria_label(label)
                .mask_toggle()
                .disabled(disabled),
        )
    }

    pub fn labeled_input(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        state: &Entity<InputState>,
        disabled: bool,
        cx: &App,
    ) -> Div {
        let label: SharedString = label.into();
        v_col(4.)
            .flex_grow_min(140.0)
            .child(Self::quiet_trunc(label.clone(), cx).font_medium())
            .child(a11y_input(id, state).aria_label(label).disabled(disabled))
    }

    pub fn kv_inline_chips<K: Into<SharedString>, V: Into<SharedString>>(
        pairs: impl IntoIterator<Item = (K, V)>,
        cx: &App,
    ) -> Div {
        Self::kv_inline_chips_tips(
            pairs.into_iter().map(|(k, v)| (k, v, None::<SharedString>)),
            cx,
        )
    }

    pub fn kv_inline_chips_tips<
        K: Into<SharedString>,
        V: Into<SharedString>,
        T: Into<SharedString>,
    >(
        items: impl IntoIterator<Item = (K, V, Option<T>)>,
        cx: &App,
    ) -> Div {
        let t = ThemeTokens::of(cx);
        Self::row_wrap()
            .gap_1()
            .children(items.into_iter().enumerate().map(|(ix, (k, v, tip))| {
                let k_str: SharedString = k.into();
                let chip = h_flex()
                    .id(format!("kv-chip-{ix}-{k_str}"))
                    .max_w_full()
                    .min_w_0()
                    .px_2()
                    .py_0p5()
                    .gap_1()
                    .items_center()
                    .card_chrome(ThemeTokens::RADIUS_INPUT, t.card_surface, t.border_subtle)
                    .child(Self::quiet_trunc(k_str, cx))
                    .child(
                        trunc(v)
                            .text_xs()
                            .font_medium()
                            .font_features(ThemeTokens::tabular_nums())
                            .text_color(t.fg),
                    );
                match tip {
                    Some(text) => {
                        let tip_text: SharedString = text.into();
                        chip.tooltip(Self::hint(tip_text))
                    }
                    None => chip,
                }
            }))
    }

    /// Compact metadata or capability chip with optional icon, semantic tint, and hover tooltip.
    pub fn hover_chip(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        icon: Option<LucideIcon>,
        tone: NoticeTone,
        tip: Option<SharedString>,
        cx: &App,
    ) -> AnyElement {
        let t = ThemeTokens::of(cx);
        let accent = Hsla::from(tone.border_color(cx));
        let (bg, fg) = if tone == NoticeTone::Neutral {
            (t.control_surface, t.muted_fg)
        } else {
            (accent.opacity(if t.dark { 0.14 } else { 0.10 }), accent)
        };
        let label: SharedString = label.into();
        let chip = h_flex()
            .id(id)
            .max_w_full()
            .min_w_0()
            .px_2()
            .py_0p5()
            .gap_1()
            .items_center()
            .card_chrome(ThemeTokens::RADIUS_INPUT, bg, tone.subtle_border(cx))
            .text_color(fg)
            .hover(move |s| s.text_color(t.fg))
            .when_some(icon, |el, ic| el.child(shrink0(BrandMark::icon(ic, 11.5))))
            .child(
                trunc(label)
                    .text_xs()
                    .font_medium()
                    .font_features(ThemeTokens::tabular_nums()),
            );
        match tip {
            Some(text) => chip
                .aria_label(text.clone())
                .tooltip(Self::hint(text))
                .into_any_element(),
            None => chip.into_any_element(),
        }
    }

    /// Distinct area container with optional semantic tint/border and Tour spotlight ring.
    pub fn zone_card(
        id: impl Into<ElementId>,
        accent: Option<NoticeTone>,
        spotlight: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let t = ThemeTokens::of(cx);
        let info = Hsla::from(NoticeTone::InfoBlue.border_color(cx));
        let border = if spotlight {
            info
        } else {
            accent.map_or(t.border_subtle, |a| a.subtle_border(cx))
        };
        let bg = if spotlight {
            t.card_surface
                .blend(info.opacity(if t.dark { 0.08 } else { 0.05 }))
        } else if let Some(a) = accent.filter(|a| *a != NoticeTone::Neutral) {
            t.card_surface
                .blend(Hsla::from(a.border_color(cx)).opacity(if t.dark { 0.05 } else { 0.03 }))
        } else {
            t.card_surface
        };
        v_col(8.)
            .id(id)
            .p_3()
            .card_chrome(ThemeTokens::RADIUS_CARD, bg, border)
            .when(spotlight, |d| d.shadow_sm())
    }

    /// Reusable multi-stage progress strip (`0=pending`, `1=active`, `2=done`, `3=error`).
    pub fn step_progress(
        id: impl Into<ElementId>,
        steps: &[(&str, u8)],
        cx: &App,
    ) -> Stateful<Div> {
        let t = ThemeTokens::of(cx);
        Self::row_wrap()
            .id(id)
            .w_full()
            .gap_1p5()
            .children(steps.iter().map(|&(label, st)| {
                let tone = match st {
                    2 => NoticeTone::LiveGreen,
                    1 => NoticeTone::InfoBlue,
                    3 => NoticeTone::ErrorRed,
                    _ => NoticeTone::Neutral,
                };
                h_flex()
                    .wrap_safe()
                    .px_2()
                    .py_0p5()
                    .gap_1()
                    .items_center()
                    .toned_card(ThemeTokens::RADIUS_INPUT, tone, cx)
                    .child(StatusPill::dot(tone, 6.0, cx))
                    .child(
                        div()
                            .text_xs()
                            .when(st == 1 || st == 2, |d| d.font_medium())
                            .text_color(if st == 0 { t.muted_fg } else { t.fg })
                            .child(label.to_owned()),
                    )
            }))
    }
}

builder_struct! {
    /// Unified declarative Row builder replacing narrow static row wrappers.
    pub struct Row(title: impl Into<SharedString> => title: SharedString = title.into()) {
        opt_into subtitle, maybe_subtitle: SharedString;
        opt_into help, maybe_help: SharedString;
        priv body: Option<AnyElement> = None;
        opt_el trailing;
        val stacked: bool = false;
    }
}

macro_rules! row_sub_fns {
    ($(
        $fn:ident $(<$v:ident>)? (
            $( $arg:ident : $aty:ty ),*;
            $cx:ident : $cxty:ty
        ) => |$t:ident| $ctrl:expr;
    )*) => {
        $(
            pub fn $fn $(<$v: 'static>)? (
                title: impl Into<SharedString>,
                subtitle: impl Into<SharedString>,
                $( $arg: $aty, )*
                $cx: $cxty,
            ) -> AnyElement {
                let $t: SharedString = title.into();
                let ctrl = $ctrl;
                Self::custom($t, Some(subtitle.into()), ctrl, $cx).into_any_element()
            }
        )*
    };
}

impl Row {
    pub fn value(self, val: impl Into<SharedString>, cx: &App) -> Self {
        self.trailing(tab_quiet(val, cx).wrap_safe())
    }

    pub fn status(self, label: impl Into<SharedString>, tone: NoticeTone, cx: &App) -> Self {
        self.trailing(StatusPill::label(label, tone, cx))
    }

    pub fn privacy(self, label: impl Into<SharedString>, tone: PrivacyBadgeTone, cx: &App) -> Self {
        self.trailing(StatusPill::privacy(label, tone, cx))
    }

    pub fn render(self, cx: &App) -> Div {
        let has_body = self.body.is_some();
        // Give descriptions a readable measure before trailing controls wrap underneath.
        let min_width = if self.subtitle.is_some() { 192. } else { 120. };
        let title_str = self.title.clone();
        let title_text = div()
            .wrap_safe()
            .text_sm()
            .line_height(relative(1.35))
            .font_medium()
            .text_color(cx.theme().foreground)
            .child(self.title);
        let title_el = match self.help {
            Some(tip) => h_flex()
                .min_w_0()
                .gap_1()
                .items_center()
                .child(title_text)
                .child(UiSurface::help_tip(
                    format!("row-help-{title_str}"),
                    tip,
                    cx,
                )),
            None => title_text,
        };
        let left = match self.body {
            Some(body) => v_flex().gap_0p5().child(title_el).child(body),
            None => UiSurface::labeled_stack(title_el, self.subtitle, cx),
        }
        .flex_grow_min(min_width);
        let stacked = self.stacked;
        let row = if stacked {
            v_col(8.)
        } else if has_body {
            h_between(8.).items_start().flex_wrap()
        } else {
            h_between(8.).items_center().flex_wrap()
        };
        row.px_3()
            .py_2p5()
            .child(left)
            .when_some(self.trailing, |el, right| {
                let wrap = UiSurface::row_wrap().child(right);
                el.child(if stacked {
                    wrap.w_full()
                } else {
                    wrap.flex_shrink_0()
                })
            })
    }

    pub fn kv(
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        value: impl Into<SharedString>,
        cx: &App,
    ) -> AnyElement {
        Self::custom(title, subtitle, tab_quiet(value, cx).wrap_safe(), cx).into_any_element()
    }

    pub fn custom(
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        right: impl IntoElement,
        cx: &App,
    ) -> Div {
        Self::new(title)
            .maybe_subtitle(subtitle)
            .trailing(right)
            .render(cx)
    }

    row_sub_fns! {
        kv_sub(val: impl Into<SharedString>; cx: &App) => |_t| tab_quiet(val, cx).wrap_safe();
        sub(right: impl IntoElement; cx: &App) => |_t| right;
        action(a: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
               cb: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static; cx: &App)
            => |_t| Btn::of(a.0, a.1, a.2, a.3, cb);
        view_action<V>(a: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
                       f: impl Fn(&mut V, &mut Context<V>) + 'static; cx: &mut Context<V>)
            => |_t| Btn::view(a.0, a.1, a.2, a.3, f, cx);
        switch(s: (impl Into<ElementId>, bool, bool),
               cb: impl Fn(&bool, &mut Window, &mut App) + 'static; cx: &App)
            => |t| make_switch(s, t.clone(), cb);
        view_switch<V>(s: (impl Into<ElementId>, bool, bool),
                       f: impl Fn(&mut V, bool, &mut Context<V>) + 'static; cx: &mut Context<V>)
            => |t| make_switch(s, t.clone(), cx.listener(move |v, c: &bool, _, cx| f(v, *c, cx)));
        check(s: (impl Into<ElementId>, impl Into<SharedString>, bool, bool),
              cb: impl Fn(&bool, &mut Window, &mut App) + 'static; cx: &App)
            => |_t| UiSurface::checkbox(s.0, s.1, s.2, s.3, cb);
    }

    pub fn selectable(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        detail: impl Into<String>,
        mono: bool,
        right: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        let mut row = Self::new(title).trailing(right);
        row.body =
            Some(UiSurface::selectable_box(id.into(), detail.into(), mono, cx).into_any_element());
        row.render(cx).into_any_element()
    }

    pub fn input(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        id: impl Into<ElementId>,
        state: &Entity<InputState>,
        disabled: bool,
        cx: &App,
    ) -> AnyElement {
        let title: SharedString = title.into();
        let field = a11y_input(id, state)
            .aria_label(title.clone())
            .disabled(disabled);
        Self::new(title)
            .subtitle(subtitle)
            .trailing(div().flex_grow_min(180.).child(field))
            .render(cx)
            .into_any_element()
    }

    pub fn input_action(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        id: impl Into<ElementId>,
        state: &Entity<InputState>,
        action: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        let title: SharedString = title.into();
        let field = a11y_input(id, state).aria_label(title.clone());
        let bar = UiSurface::bar()
            .child(div().flex_grow_min(120.).child(field))
            .child(shrink0(action));
        Self::new(title)
            .subtitle(subtitle)
            .stacked(true)
            .trailing(bar)
            .render(cx)
            .into_any_element()
    }

    pub fn textarea(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        spec: (impl Into<ElementId>, f32, bool),
        state: &Entity<TextareaState>,
        cx: &App,
    ) -> AnyElement {
        let title: SharedString = title.into();
        let (id, height_px, disabled) = spec;
        let editor = div().id(id).w_full().min_w_0().child(
            Textarea::new(state)
                .w_full()
                .h(px(safe_px(height_px, 120.0)))
                .aria_label(title.clone())
                .disabled(disabled),
        );
        Self::new(title)
            .subtitle(subtitle)
            .stacked(true)
            .trailing(editor)
            .render(cx)
            .into_any_element()
    }

    pub fn secret_input(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        spec: (impl Into<ElementId>, bool),
        state: &Entity<InputState>,
        actions: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        let title: SharedString = title.into();
        let bar = UiSurface::bar()
            .child(UiSurface::masked_input(
                spec.0,
                title.clone(),
                state,
                spec.1,
            ))
            .child(shrink0(actions));
        Self::new(title)
            .subtitle(subtitle)
            .stacked(true)
            .trailing(bar)
            .render(cx)
            .into_any_element()
    }

    pub fn copy_value(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        copy: (impl Into<ElementId>, impl Into<SharedString>, String, bool),
        cx: &App,
    ) -> AnyElement {
        let title: SharedString = title.into();
        let (id, display_val, copy_text, disabled) = copy;
        let right = h_flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap_1p5()
            .child(tab_quiet(display_val, cx).wrap_safe())
            .child(CopySecretButton::plain(
                id,
                format!("Copy {title}"),
                format!("Copy {title}"),
                copy_text,
                disabled,
            ));
        Self::custom(title, Some(subtitle.into()), right, cx).into_any_element()
    }

    pub fn detail_badge(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        badge_label: impl Into<SharedString>,
        tone: NoticeTone,
        cx: &App,
    ) -> AnyElement {
        Self::new(title)
            .subtitle(subtitle)
            .status(badge_label, tone, cx)
            .render(cx)
            .into_any_element()
    }

    pub fn field_strip(fields: impl IntoIterator<Item = AnyElement>) -> AnyElement {
        UiSurface::bar()
            .px_3()
            .py_2()
            .children(fields)
            .into_any_element()
    }
}

fn compact_row(
    leading: Option<AnyElement>,
    title: SharedString,
    subtitle: Option<SharedString>,
    trailing: AnyElement,
    cx: &App,
) -> Div {
    let label = trunc(title)
        .text_size(px(12.5))
        .font_medium()
        .text_color(cx.theme().foreground);
    let text = v_flex()
        .flex_1()
        .min_w_0()
        .child(label)
        .when_some(subtitle, |c, sub| c.child(UiSurface::quiet_trunc(sub, cx)));
    let left = h_row(8.)
        .flex_1()
        .when_some(leading, |r, ic| r.child(shrink0(ic)))
        .child(text);
    h_between(8.)
        .px(px(8.))
        .py(px(5.))
        .child(left)
        .child(shrink0(trailing))
}

type ToggleCb = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

builder_struct! {
    /// Compact sidebar/list toggle row (leading icon/brand mark + label + optional sublabel + Switch).
    pub struct ToggleRow(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        label: impl Into<SharedString> => label: SharedString = label.into(),
        checked: bool => checked: bool = checked,
        on_toggle: impl Fn(&bool, &mut Window, &mut App) + 'static => on_toggle: ToggleCb = Rc::new(on_toggle),
    ) {
        opt_el icon;
        opt_into sublabel: SharedString;
        val disabled: bool = false;
        opt_into a11y: SharedString;
    }
}

impl ToggleRow {
    pub fn render(self, cx: &App) -> Div {
        let cb = self.on_toggle;
        let a11y = self.a11y.unwrap_or_else(|| self.label.clone());
        let sw = make_switch(
            (self.id, self.checked, self.disabled),
            a11y,
            move |c, w, cx| cb(c, w, cx),
        )
        .into_any_element();
        compact_row(self.icon, self.label, self.sublabel, sw, cx)
    }
}

builder_struct! {
    /// Live progress / benchmark score row with GPU-painted circular ring and tabular score/percent.
    pub struct ProgressRow(
        title: impl Into<SharedString> => title: SharedString = title.into(),
        progress_0_to_1: f32 => progress: f32 = clamp_unit(progress_0_to_1),
        trailing: impl Into<SharedString> => trailing: SharedString = trailing.into(),
    ) {
        opt_into subtitle: SharedString;
        val tone: NoticeTone = NoticeTone::InfoBlue;
    }
}

impl ProgressRow {
    pub fn render(self, cx: &App) -> Div {
        let (progress, track) = (self.progress, cx.theme().border);
        let arc: Hsla = self.tone.border_color(cx).into();
        let ring = canvas(
            |b, _, _| b,
            move |b, _, w, _| {
                let side = f32::from(b.size.width.min(b.size.height));
                if !side.is_finite() || side <= 1.0 {
                    return;
                }
                let half = side * 0.5;
                let (cx_p, cy_p) = (f32::from(b.origin.x) + half, f32::from(b.origin.y) + half);
                let paint_arc = |w: &mut Window, frac: f32, color: Hsla| {
                    use std::f32::consts::{FRAC_PI_2, TAU};
                    let steps = ((frac * 28.0).ceil() as usize).max(2);
                    let pt = |r: f32, i: usize| {
                        let a = -FRAC_PI_2 + frac * TAU * (i as f32 / steps as f32);
                        point(px(cx_p + r * a.cos()), px(cy_p + r * a.sin()))
                    };
                    let pts: Vec<_> = (0..=steps)
                        .map(|i| pt(side * 0.46, i))
                        .chain((0..=steps).rev().map(|i| pt(side * 0.31, i)))
                        .collect();
                    paint_poly(w, &pts, color);
                };
                paint_arc(w, 1.0, track);
                if progress > 0.01 {
                    paint_arc(w, progress, arc);
                }
            },
        )
        .size(px(18.))
        .flex_shrink_0()
        .into_any_element();
        let trailing = tab_trunc(self.trailing, 112., cx)
            .font_medium()
            .into_any_element();
        compact_row(Some(ring), self.title, self.subtitle, trailing, cx)
    }
}

/// One metric entry for [`MetricStrip`].
#[derive(Default)]
pub struct MetricItem {
    pub label: SharedString,
    pub value: SharedString,
    pub sub: Option<SharedString>,
    pub help: Option<SharedString>,
    pub primary: bool,
    pub icon: Option<LucideIcon>,
}

impl MetricItem {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            sub: None,
            help: None,
            primary: false,
            icon: None,
        }
    }

    pub fn icon(mut self, icon: LucideIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn subtitle(mut self, sub: impl Into<SharedString>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    pub fn help(mut self, tip: impl Into<SharedString>) -> Self {
        self.help = Some(tip.into());
        self
    }

    pub fn maybe_help(mut self, tip: Option<SharedString>) -> Self {
        self.help = tip;
        self
    }

    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }
}

/// Responsive horizontal KPI strip with tabular-nums and optional primary-tile hierarchy.
pub struct MetricStrip;

impl MetricStrip {
    pub fn render(items: impl IntoIterator<Item = MetricItem>, cx: &App) -> Div {
        let t = ThemeTokens::of(cx);
        let items = items.into_iter();
        let pairs = items.size_hint() == (4, Some(4));
        let tiles = items.enumerate().map(|(ix, item)| {
            let label = h_row(6.)
                .text_color(t.muted_fg)
                .when_some(item.icon, |r, icon| r.child(BrandMark::icon(icon, 13.)))
                .child(UiSurface::quiet(item.label.clone(), cx).font_medium())
                .when_some(item.help.clone(), |r, tip| {
                    r.child(UiSurface::help_tip(
                        format!("metric-help-{ix}-{}", item.label),
                        tip,
                        cx,
                    ))
                });
            let value = div()
                .wrap_safe()
                .text_size(rems(if item.primary { 1.4 } else { 1.12 }))
                .line_height(relative(1.2))
                .font_semibold()
                .font_features(ThemeTokens::tabular_nums())
                .text_color(t.fg)
                .child(item.value);
            let card = v_flex()
                .id(format!("metric-card-{ix}-{}", item.label))
                .flex_grow_min(if pairs { 134. } else { 156. })
                .p_3()
                .gap_1()
                .card_chrome(ThemeTokens::RADIUS_CARD, t.card_surface, t.border_subtle)
                .when(item.primary, |d| d.shadow_sm())
                .child(label)
                .child(value)
                .children(item.sub.map(|s| UiSurface::quiet(s, cx).mt_auto()));
            match item.help {
                Some(tip) => card.tooltip(UiSurface::hint(tip)),
                None => card,
            }
        });
        let strip = UiSurface::bar().items_stretch();
        if !pairs {
            return strip.children(tiles);
        }
        // Four equal metrics should wrap to two balanced rows, never three and one.
        let mut tiles = tiles;
        strip.children((0..2).map(|_| {
            UiSurface::bar()
                .items_stretch()
                .flex_grow_min(276.)
                .children(tiles.by_ref().take(2))
        }))
    }

    pub fn tuples<L: Into<SharedString>, V: Into<SharedString>, S: Into<SharedString>>(
        rows: impl IntoIterator<Item = (L, V, S)>,
        cx: &App,
    ) -> Div {
        Self::render(
            rows.into_iter()
                .map(|(l, v, s)| MetricItem::new(l, v).subtitle(s)),
            cx,
        )
    }
}

/// Compact telemetry card (linear spend/VRAM meter or 24-bin mini activity histogram).
pub struct MeterCard;

impl MeterCard {
    fn shell(
        id: impl Into<ElementId>,
        title: (SharedString, bool),
        head_right: Option<AnyElement>,
        visual: Div,
        foot: (SharedString, Option<SharedString>),
        cx: &App,
    ) -> Stateful<Div> {
        let head_left = trunc(title.0).flex_1().font_semibold().when_else(
            title.1,
            |d| d.text_size(px(11.)).text_color(cx.theme().muted_foreground),
            |d| d.text_xs(),
        );
        let top = h_between(8.)
            .child(head_left)
            .children(head_right.map(shrink0));
        let bottom = h_between(6.)
            .flex_wrap()
            .child(tab_quiet(foot.0, cx))
            .children(foot.1.map(|right| tab_quiet(right, cx)));
        UiSurface::rounded(id, cx)
            .p_2p5()
            .gap(px(6.))
            .child(top)
            .child(visual)
            .child(bottom)
    }

    pub fn bar(pct: u64, tone: NoticeTone, cx: &App) -> Div {
        Self::spend_bar(pct, 0, tone, cx)
    }

    pub fn spend_bar(spent_pct: u64, held_pct: u64, tone: NoticeTone, cx: &App) -> Div {
        let spent = spent_pct.min(100);
        let held = held_pct.min(100u64.saturating_sub(spent));
        let hold_col: Hsla = NoticeTone::SecurityOrange.border_color(cx).into();
        let segments: [(u64, Hsla); 2] = [
            (spent, tone.border_color(cx).into()),
            (held, hold_col.opacity(0.65)),
        ];
        h_flex()
            .w_full()
            .h(px(4.))
            .rounded_full()
            .bg(cx.theme().border)
            .overflow_hidden()
            .children(
                segments
                    .into_iter()
                    .filter(|(p, _)| *p > 0)
                    .map(|(p, bg)| div().h_full().w(relative(p as f32 / 100.0)).bg(bg)),
            )
    }

    pub fn linear(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        pct: u64,
        summary_left: impl Into<SharedString>,
        summary_right: Option<SharedString>,
        tone: NoticeTone,
        cx: &App,
    ) -> Stateful<Div> {
        let pct = pct.min(100);
        let right = Some(tab_quiet(format!("{pct}%"), cx).into_any_element());
        let foot = (summary_left.into(), summary_right);
        Self::shell(
            id,
            (title.into(), false),
            right,
            Self::bar(pct, tone, cx),
            foot,
            cx,
        )
    }

    pub fn histogram(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        bins: &[u32],
        status: Option<(&str, NoticeTone)>,
        footer_left: impl Into<SharedString>,
        footer_right: Option<SharedString>,
        cx: &App,
    ) -> Stateful<Div> {
        let id = id.into();
        let visual = Self::activity_dots(id.clone(), bins, cx);
        let badge = status.map(|(lbl, tone)| StatusPill::label(lbl, tone, cx).into_any_element());
        let foot = (footer_left.into(), footer_right);
        Self::shell(id, (title.into(), true), badge, visual, foot, cx)
    }

    /// Oldest to newest. A faint baseline represents zero, and the last interval is accented.
    pub fn activity_dots(id: impl Into<ElementId>, bins: &[u32], cx: &App) -> Div {
        let bins = &bins[bins.len().saturating_sub(24)..];
        let peak = bins.iter().copied().max().unwrap_or(0);
        let levels: Vec<_> = bins
            .iter()
            .map(|n| (6. * *n as f32 / peak.max(1) as f32).ceil() as usize)
            .collect();
        let t = ThemeTokens::of(cx);
        let draw = move |plot: Div, progress: f32| {
            let reveal = 1. - (1. - progress).powi(3);
            let highlight = (2. * progress - 1.).max(0.);
            plot.h(px(30. * reveal))
                .children(levels.iter().enumerate().map(|(i, &height)| {
                    let color = if height == 0 {
                        t.fg.opacity(0.11)
                    } else if i + 1 == levels.len() {
                        t.fg.blend(t.accent.opacity(highlight))
                            .opacity(0.38 + 0.62 * highlight)
                    } else {
                        t.fg.opacity(0.38)
                    };
                    v_flex().flex_1().items_center().gap(px(2.)).children(
                        (0..height.max(1)).map(|_| div().size(px(3.)).rounded_full().bg(color)),
                    )
                }))
        };
        let plot = h_flex().w_full().items_end().overflow_hidden();
        let frame = h_flex().w_full().h(px(30.)).items_end();
        if cx.reduce_motion() || peak == 0 {
            frame.child(draw(plot, 1.))
        } else {
            frame.child(plot.with_animation(
                id,
                Animation::new(std::time::Duration::from_millis(320)),
                draw,
            ))
        }
    }
}

/// Framed virtualized list container and standard/selectable row builders.
pub struct VirtualList;

// gpui creates a fresh scroll handle whenever an untracked list redraws.
// Keep it with the list's window unless its caller already owns one.
#[derive(IntoElement)]
struct WindowList(SharedString, gpui_kit::component::VirtualList);

impl RenderOnce for WindowList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window.use_keyed_state(self.0, cx, |_, _| VirtualListScrollHandle::new());
        self.1.track_scroll(handle.read(cx))
    }
}

impl VirtualList {
    fn build_row(
        id: impl Into<ElementId>,
        border: Hsla,
        title: SharedString,
        title_sm: bool,
        lines: [Option<SharedString>; 2],
        right: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        let a11y = title.clone();
        let tip = UiSurface::hint(title.clone());
        let title_el =
            trunc(title)
                .font_medium()
                .when_else(title_sm, |d| d.text_sm(), |d| d.text_xs());
        let text_col = v_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_0p5()
            .child(title_el)
            .children(
                lines
                    .into_iter()
                    .flatten()
                    .map(|l| UiSurface::quiet_trunc(l, cx)),
            );
        h_between(8.)
            .id(id)
            .role(Role::ListItem)
            .aria_label(a11y)
            .px_3()
            .overflow_hidden()
            .border_b_1()
            .border_color(border)
            .tooltip(tip)
            .child(text_col)
            .child(right)
    }

    pub fn fixed(
        id: impl Into<ElementId>,
        height_px: f32,
        list: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_box(id, cx)
            .h(px(safe_px(height_px, 240.0)))
            .child(list)
    }

    pub fn flex(
        id: impl Into<ElementId>,
        min_h_px: f32,
        list: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_box(id, cx)
            .flex_1()
            .min_h(px(safe_px(min_h_px, 120.0)))
            .child(list)
    }

    pub fn row(
        id: impl Into<ElementId>,
        height_px: f32,
        border_col: Hsla,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        right: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        let r = h_flex()
            .flex_shrink_0()
            .gap_1p5()
            .items_center()
            .child(right);
        Self::build_row(id, border_col, title.into(), false, [subtitle, None], r, cx)
            .h(px(safe_px(height_px, 44.0)))
    }

    pub fn selectable_row(
        id: impl Into<ElementId>,
        height_px: f32,
        selected: bool,
        text: (SharedString, Option<SharedString>, Option<SharedString>),
        right: impl IntoElement,
        on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let t = ThemeTokens::of(cx);
        let border = if selected { t.accent } else { t.border_subtle };
        let r = v_flex().flex_shrink_0().items_end().gap_1().child(right);
        Self::build_row(id, border, text.0, true, [text.1, text.2], r, cx)
            .aria_selected(selected)
            .h(rems(safe_px(height_px, 56.0) / 16.0))
            .py_2()
            .items_start()
            .when(selected, |row| row.bg(t.nav_active_bg))
            .cursor_pointer()
            .on_click(on_select)
    }

    pub fn or_empty<C: std::ops::Deref<Target = App>, E: IntoElement>(
        empty: bool,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        cx: &mut C,
        build_list: impl FnOnce(&mut C) -> E,
    ) -> AnyElement {
        if empty {
            PostureBanner::note(NoticeTone::Neutral, title, body, cx).into_any_element()
        } else {
            build_list(cx).into_any_element()
        }
    }

    pub fn uniform<V: Render + 'static>(
        id: impl Into<SharedString>,
        view: Entity<V>,
        dims: (usize, f32, f32),
        scroll_handle: Option<&VirtualListScrollHandle>,
        render_row: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) -> AnyElement + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let (count, row_height_px, max_height_px) = dims;
        let row_h = safe_px(row_height_px, 48.0);
        let max_h = safe_px(max_height_px, 420.0).max(row_h);
        let frame_h = (count as f32 * row_h + 4.0).min(max_h).max(row_h);
        let sizes = Rc::new(vec![size(px(0.), px(row_h)); count]);
        let list_id: SharedString = format!("{id}-list").into();
        let list = v_virtual_list(view, list_id, sizes, move |v, range, w, cx| {
            range
                .map(|ix| {
                    div()
                        .w_full()
                        .min_w_0()
                        .h(px(row_h))
                        .overflow_hidden()
                        .child(render_row(v, ix, w, cx))
                })
                .collect()
        })
        .size_full();
        let content = match scroll_handle {
            Some(handle) => list.track_scroll(handle).into_any_element(),
            None => WindowList(format!("{id}-scroll").into(), list).into_any_element(),
        };
        Self::fixed(format!("{id}-frame"), frame_h, content, cx).flex_shrink_0()
    }

    pub fn uniform_or_empty<V: Render + 'static>(
        id: impl Into<SharedString>,
        view: Entity<V>,
        dims: (usize, f32, f32),
        scroll_handle: Option<&VirtualListScrollHandle>,
        empty: EmptyState,
        render_row: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) -> AnyElement + 'static,
        cx: &App,
    ) -> AnyElement {
        if dims.0 == 0 {
            empty.render(cx).into_any_element()
        } else {
            Self::uniform(id, view, dims, scroll_handle, render_row, cx).into_any_element()
        }
    }
}

/// Inline status and privacy indicators. Reserve color for live signals and warnings.
pub struct StatusPill;

impl StatusPill {
    pub fn count(text: impl Into<SharedString>, cx: &App) -> Div {
        let t = ThemeTokens::of(cx);
        div()
            .flex_shrink_0()
            .px(px(5.))
            .py(px(1.))
            .card_chrome(5., t.card_surface, t.border_subtle)
            .font_features(ThemeTokens::tabular_nums())
            .font_medium()
            .text_xs()
            .text_color(t.muted_fg)
            .child(text.into())
    }

    pub fn dot(tone: NoticeTone, size_px: f32, cx: &App) -> Div {
        div()
            .size(px(safe_px(size_px, 6.0)))
            .flex_shrink_0()
            .rounded_full()
            .bg(if tone == NoticeTone::LiveGreen {
                cx.theme().success
            } else {
                tone.border_color(cx).into()
            })
    }

    pub fn label(label: impl Into<SharedString>, tone: NoticeTone, cx: &App) -> Div {
        let t = cx.theme();
        let ink = match tone {
            NoticeTone::Neutral => t.muted_foreground,
            NoticeTone::LiveGreen => t.success,
            NoticeTone::InfoBlue => t.link.blend(t.foreground.opacity(0.28)),
            NoticeTone::SecurityOrange => t.warning,
            NoticeTone::ErrorRed => t.danger,
        };
        h_flex()
            .wrap_safe()
            .items_center()
            .gap(px(5.))
            .text_xs()
            .text_color(ink)
            .when(tone != NoticeTone::Neutral, |r| {
                r.px(px(6.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .bg(ink.opacity(0.09))
            })
            .when(tone == NoticeTone::LiveGreen, |r| {
                r.child(BrandMark::icon(LucideIcon::Check, 13.))
            })
            .when(
                !matches!(tone, NoticeTone::Neutral | NoticeTone::LiveGreen),
                |r| r.font_medium().child(Self::dot(tone, 6.0, cx)),
            )
            .child(div().min_w_0().child(label.into()))
    }

    pub fn privacy(label: impl Into<SharedString>, tone: PrivacyBadgeTone, cx: &App) -> Div {
        let label: SharedString = label.into();
        let ink = if tone == PrivacyBadgeTone::Caution {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        h_flex()
            .min_w_0()
            .gap_1()
            .items_center()
            .text_xs()
            .text_color(ink)
            .when_some(
                match tone {
                    PrivacyBadgeTone::LocalOnly => Some(LucideIcon::Lock),
                    PrivacyBadgeTone::AnonymousTor => Some(LucideIcon::Shield),
                    PrivacyBadgeTone::PrivateCloud => Some(LucideIcon::Cloud),
                    PrivacyBadgeTone::Caution => Some(LucideIcon::TriangleAlert),
                    PrivacyBadgeTone::Neutral if label.starts_with("Offline") => {
                        Some(LucideIcon::WifiOff)
                    }
                    PrivacyBadgeTone::Neutral => None,
                },
                |r, icon| r.child(BrandMark::icon(icon, 13.)),
            )
            .child(div().min_w_0().child(label))
    }
}

builder_struct! {
    /// Disciplined notice / posture / BreakUI preview banner and stack.
    pub struct PostureBanner(
        tone: NoticeTone => tone: NoticeTone = tone,
        title: impl Into<SharedString> => title: SharedString = title.into(),
    ) {
        opt_into body, maybe_body: SharedString;
        priv privacy_badge: Option<(SharedString, PrivacyBadgeTone)> = None;
        opt_el action, maybe_action;
    }
}

impl PostureBanner {
    pub fn privacy_badge(mut self, label: impl Into<SharedString>, tone: PrivacyBadgeTone) -> Self {
        self.privacy_badge = Some((label.into(), tone));
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let has_footer = self.privacy_badge.is_some() || self.action.is_some();
        let foot = UiSurface::bar()
            .justify_between()
            .when_some(self.privacy_badge, |r, (l, t)| {
                r.child(StatusPill::privacy(l, t, cx))
            })
            .when_some(self.action, |r, act| r.child(act));
        let icon = match self.tone {
            NoticeTone::InfoBlue => Some(LucideIcon::Info),
            NoticeTone::ErrorRed => Some(LucideIcon::CircleX),
            NoticeTone::SecurityOrange => Some(LucideIcon::TriangleAlert),
            NoticeTone::LiveGreen => Some(LucideIcon::CircleCheck),
            NoticeTone::Neutral => None,
        };
        let title = h_flex()
            .items_center()
            .gap_1p5()
            .when_some(icon, |r, icon| {
                r.child(BrandMark::icon(icon, 14.).text_color(self.tone.border_color(cx)))
            })
            .child(UiSurface::heading_sm(self.title).min_w_0());
        UiSurface::labeled_stack(title, self.body, cx)
            .w_full()
            .min_w_0()
            .px_3()
            .py_2p5()
            .gap_1()
            .toned_card(ThemeTokens::RADIUS_CARD, self.tone, cx)
            .when(has_footer, |el| el.child(foot))
    }

    pub fn note(
        tone: NoticeTone,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        cx: &App,
    ) -> Div {
        Self::new(tone, title).body(body).render(cx)
    }

    pub fn padded(self, cx: &App) -> AnyElement {
        UiSurface::padded(self.render(cx)).into_any_element()
    }

    pub fn stack(
        preview: Option<(BreakUiMode, &'static str)>,
        error: Option<SharedString>,
        status: Option<SharedString>,
        cx: &App,
    ) -> Vec<AnyElement> {
        preview
            .filter(|(m, _)| *m != BreakUiMode::Normal)
            .map(|(m, d)| BreakUiHarness::preview_banner(m, d, cx).into_any_element())
            .into_iter()
            .chain(
                [
                    (NoticeTone::ErrorRed, error),
                    (NoticeTone::InfoBlue, status),
                ]
                .into_iter()
                .filter_map(|(t, m)| m.map(|s| Self::new(t, s).render(cx).into_any_element())),
            )
            .collect()
    }
}

builder_struct! {
    /// Intentional empty / paused / no-results state card with optional icon and recovery CTA.
    pub struct EmptyState(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        title: impl Into<SharedString> => title: SharedString = title.into(),
        body: impl Into<SharedString> => body: SharedString = body.into(),
    ) {
        opt icon: LucideIcon;
        opt_el action, maybe_action;
        flag centered;
    }
}

impl EmptyState {
    pub fn render(self, cx: &App) -> Stateful<Div> {
        let title = UiSurface::heading_sm(self.title)
            .wrap_safe()
            .when(self.centered, |d| d.text_center());
        let body = UiSurface::quiet_wrap(self.body, cx)
            .when(self.centered, |d| d.text_center().max_w(px(340.)));
        UiSurface::card(self.id, cx)
            .p_4()
            .when(self.centered, |c| c.items_center().justify_center())
            .when_some(self.icon, |el, ic| {
                el.child(BrandMark::icon(ic, 20.0).text_color(cx.theme().muted_foreground))
            })
            .child(title)
            .child(body)
            .children(self.action)
    }

    pub fn quiet_group(
        id: impl Into<ElementId>,
        msg: impl Into<SharedString>,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_box(id, cx)
            .p_3()
            .child(UiSurface::quiet_wrap(msg, cx))
    }

    pub fn padded_quiet(msg: impl Into<SharedString>, cx: &App) -> AnyElement {
        div()
            .px_3()
            .py_2()
            .child(UiSurface::quiet_wrap(msg, cx))
            .into_any_element()
    }
}

/// Clamped modal / confirmation sheet and external-browser URL confirmation bar.
pub struct ConfirmSheet;

impl ConfirmSheet {
    pub fn dialog(dialog: Dialog, title: impl Into<SharedString>, width: f32) -> Dialog {
        dialog
            .entrance(DialogEntrance::None)
            .title(title.into())
            .centered()
            .w(px(safe_px(width, 460.0)))
    }

    pub fn view_dialog<V: 'static>(
        title: impl Into<SharedString>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<V>,
        build: impl Fn(Dialog, Entity<V>, &mut Window, &mut App) -> Dialog + 'static,
    ) -> Option<DialogId> {
        if window.has_active_dialog(cx) {
            return None;
        }
        let weak = cx.weak_entity();
        let title: SharedString = title.into();
        let w = safe_px(width, 460.0);
        Some(window.open_dialog(cx, move |dialog, window, cx| {
            let Some(view) = weak.upgrade() else {
                return dialog;
            };
            let dialog = Self::dialog(dialog, title.clone(), w)
                .width(px(w).min(window.viewport_size().width - px(32.)));
            build(dialog, view, window, cx)
        }))
    }

    pub fn modal(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        close_id: impl Into<ElementId>,
        on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let title: SharedString = title.into();
        let head = UiSurface::labeled_stack(UiSurface::heading_sm(title.clone()), subtitle, cx)
            .flex_1()
            .min_w_0();
        let close = shrink0(Btn::ghost(close_id, "Close", on_close));
        UiSurface::card(id, cx)
            .role(Role::Dialog)
            .aria_label(title)
            .rounded(px(ThemeTokens::RADIUS_MODAL))
            .bg(cx.theme().background)
            .child(h_between(8.).items_start().child(head).child(close))
    }

    pub fn clamped_scroll(id: impl Into<ElementId>, window: &Window) -> Stateful<Div> {
        let vh = window.viewport_size().height;
        let max_h = (vh * 0.66)
            .min(vh - px(136.) - window.rem_size() * 2.5)
            .max(px(80.));
        v_col(0.).id(id).max_h(max_h).overflow_y_scroll()
    }

    pub fn inline(
        id: impl Into<ElementId>,
        tone: NoticeTone,
        title: impl Into<SharedString>,
        detail: Option<SharedString>,
        cancel: (
            impl Into<ElementId>,
            impl Into<SharedString>,
            impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        ),
        confirm: (
            impl Into<ElementId>,
            impl Into<SharedString>,
            Btn,
            bool,
            impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        ),
        cx: &App,
    ) -> Stateful<Div> {
        let head =
            UiSurface::labeled_stack(UiSurface::heading_xs(title), detail, cx).flex_grow_min(140.);
        UiSurface::bar()
            .id(id)
            .px_3()
            .py_2()
            .gap_3()
            .justify_between()
            .toned_card(ThemeTokens::RADIUS_CARD, tone, cx)
            .child(head)
            .child(Btn::pair(
                Btn::ghost(cancel.0, cancel.1, cancel.2),
                Btn::of(confirm.0, confirm.1, confirm.2, confirm.3, confirm.4),
            ))
    }

    pub fn external_url(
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
        Self::inline(
            id,
            NoticeTone::SecurityOrange,
            headline,
            Some(url_display.into()),
            (cancel.0, "Cancel", cancel.1),
            (
                confirm.0,
                "Open in Browser",
                Btn::Primary,
                confirm.1,
                confirm.2,
            ),
            cx,
        )
    }

    pub fn clear_sign(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        close_id: impl Into<ElementId>,
        on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> ClearSignSheet {
        ClearSignSheet::new(id, title, close_id, on_close)
    }
}

type ClickCb = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

builder_struct! {
    /// Canonical clear-signing / `ApprovalBindingV3` confirmation card builder.
    pub struct ClearSignSheet(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        title: impl Into<SharedString> => title: SharedString = title.into(),
        close_id: impl Into<ElementId> => close_id: ElementId = close_id.into(),
        on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static => on_close: ClickCb = Rc::new(on_close),
    ) {
        opt_into subtitle, maybe_subtitle: SharedString;
        priv posture: Option<(SharedString, PrivacyBadgeTone)> = None;
        priv fields: Vec<(SharedString, SharedString)> = Vec::new();
        priv warning: Option<(NoticeTone, SharedString, Option<SharedString>)> = None;
        vec_el checks, check;
        vec_el extras, extra;
        opt_el actions, maybe_actions;
    }
}

impl ClearSignSheet {
    pub fn posture(mut self, label: impl Into<SharedString>, tone: PrivacyBadgeTone) -> Self {
        self.posture = Some((label.into(), tone));
        self
    }

    pub fn field(mut self, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.fields.push((label.into(), value.into()));
        self
    }

    pub fn fields<K: Into<SharedString>, V: Into<SharedString>>(
        mut self,
        rows: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        self.fields
            .extend(rows.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    pub fn warning(
        mut self,
        tone: NoticeTone,
        title: impl Into<SharedString>,
        body: Option<SharedString>,
    ) -> Self {
        self.warning = Some((tone, title.into(), body));
        self
    }

    pub fn action_bar(self, bar: ActionBar, cx: &App) -> Self {
        self.actions(bar.bordered_top(true).render(cx))
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let on_close = self.on_close;
        let fields_id: ElementId = format!("{}-fields", self.id).into();
        let fields_el = (!self.fields.is_empty()).then(|| {
            UiSurface::group_rows(
                fields_id,
                self.fields
                    .into_iter()
                    .map(|(k, v)| Row::kv(k, None, v, cx)),
                cx,
            )
        });
        let warn_el = self
            .warning
            .map(|(tone, title, body)| PostureBanner::new(tone, title).maybe_body(body).render(cx));
        ConfirmSheet::modal(
            self.id,
            self.title,
            self.subtitle,
            self.close_id,
            move |ev, w, cx| on_close(ev, w, cx),
            cx,
        )
        .when_some(self.posture, |el, (lbl, tone)| {
            el.child(h_flex().child(StatusPill::privacy(lbl, tone, cx)))
        })
        .children(warn_el)
        .children(fields_el)
        .when(!self.checks.is_empty(), |el| {
            el.child(v_col(6.).children(self.checks))
        })
        .children(self.extras)
        .children(self.actions)
    }
}

/// Pill search input with leading Lucide Search icon, optional `⌘K` keycap, and cleanable state.
pub struct SearchInput;

impl SearchInput {
    pub fn field(
        id: impl Into<ElementId>,
        state: &Entity<InputState>,
        shortcut_hint: Option<&'static str>,
        cx: &App,
    ) -> Div {
        Self::labeled(id, state, "Search", shortcut_hint, cx)
    }

    pub fn labeled(
        id: impl Into<ElementId>,
        state: &Entity<InputState>,
        label: &'static str,
        shortcut_hint: Option<&'static str>,
        cx: &App,
    ) -> Div {
        let tokens = ThemeTokens::of(cx);
        let input = a11y_input(id, state)
            .aria_label(label)
            .appearance(false)
            .cleanable(true)
            .small()
            .flex_1()
            .min_w_0();
        h_row(6.)
            .px(px(9.))
            .py(px(3.))
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(cx.theme().foreground.opacity(0.06))
            .border(px(0.5))
            .border_color(tokens.divider)
            .child(BrandMark::icon(LucideIcon::Search, 13.).text_color(tokens.muted_fg))
            .child(input)
            .when_some(shortcut_hint, |r, hint| {
                let chip = div()
                    .flex_shrink_0()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(cx.theme().background.opacity(0.75))
                    .border(px(0.5))
                    .border_color(tokens.border_subtle)
                    .text_size(px(10.))
                    .text_color(tokens.muted_fg)
                    .child(hint);
                r.child(chip)
            })
    }

    pub fn keyed(
        id: &'static str,
        placeholder: &'static str,
        generation: u64,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<InputState>, Div) {
        let state = window.use_keyed_state((id, generation), cx, |w, cx| {
            InputCap::capped_input(w, cx, placeholder, 120)
        });
        let field = Self::labeled(id, &state, placeholder, None, cx)
            .w(px(220.))
            .max_w_full();
        (state, field)
    }
}

/// Consistent copy button with accessible label, tooltip, and optional ephemeral secret handler.
pub struct CopySecretButton;

impl CopySecretButton {
    fn clip_cb(text: String) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
    }

    fn base(
        id: impl Into<ElementId>,
        disabled: bool,
        a11y: SharedString,
        tip: SharedString,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Btn::interactive(id, on_click)
            .ghost()
            .xsmall()
            .wrap_safe()
            .disabled(disabled)
            .accessibility_label(a11y)
            .tooltip(tip)
    }

    fn icon_label(icon: LucideIcon, sz: f32, text: SharedString) -> Div {
        h_flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(BrandMark::icon(icon, sz))
            .child(trunc(text).text_xs())
    }

    fn labeled_btn(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        disabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let l: SharedString = label.into();
        Self::base(id, disabled, l.clone(), l.clone(), on_click).child(Self::icon_label(
            LucideIcon::Copy,
            12.5,
            l,
        ))
    }

    pub fn plain(
        id: impl Into<ElementId>,
        a11y: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        text: String,
        disabled: bool,
    ) -> Button {
        Self::base(
            id,
            disabled,
            a11y.into(),
            tooltip.into(),
            Self::clip_cb(text),
        )
        .child(BrandMark::icon(LucideIcon::Copy, 13.))
    }

    pub fn labeled(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        text: String,
        disabled: bool,
    ) -> Button {
        Self::labeled_btn(id, label, disabled, Self::clip_cb(text))
    }

    pub fn view_plain<V: 'static>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        text: String,
        disabled: bool,
        on_copied: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &Context<V>,
    ) -> Button {
        let cb = cx.listener(move |v, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            on_copied(v, cx);
        });
        Self::labeled_btn(id, label, disabled, cb)
    }

    pub fn ephemeral(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        copied: bool,
        disabled: bool,
        on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let label: SharedString = label.into();
        let (icon, vis, tip) = if copied {
            (
                LucideIcon::Check,
                "Copied".into(),
                "Copied (auto-clears in 30s)".into(),
            )
        } else {
            (LucideIcon::Copy, label.clone(), label.clone())
        };
        Self::base(id, disabled, label, tip, on_copy).child(Self::icon_label(icon, 13., vis))
    }
}

builder_struct! {
    /// Unified responsive action bar with optional leading status, secondary/danger/primary buttons.
    pub struct ActionBar(id: impl Into<ElementId> => id: ElementId = id.into()) {
        opt_el leading, maybe_leading;
        vec_el secondaries, secondary;
        opt_el danger, maybe_danger;
        opt_el primary, maybe_primary;
        val compact: bool = false;
        val padded: bool = false;
        val bordered_top: bool = false;
    }
}

impl ActionBar {
    pub fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let actions_id: ElementId = format!("{}-actions", self.id).into();
        let buttons = h_flex()
            .id(actions_id)
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap_1p5()
            .when(self.compact, SectionTabs::horizontal_scroll)
            .when(!self.compact, |r| r.flex_wrap())
            .children(self.secondaries.into_iter().map(shrink0))
            .children(self.danger.map(shrink0))
            .children(self.primary.map(shrink0));
        let has_lead = self.leading.is_some();
        h_flex()
            .id(self.id)
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .flex_wrap()
            .when_else(has_lead, |r| r.justify_between(), |r| r.justify_end())
            .when(self.padded, |r| r.px_3().py_2())
            .when(self.bordered_top, |r| {
                r.pt_2p5().border_t_1().border_color(tokens.divider)
            })
            .when_some(self.leading, |r, el| {
                r.child(div().flex_1().min_w_0().child(el))
            })
            .child(buttons)
    }
}

/// Dispatch strategy rendered on a [`WaterfallTier`] header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierStrategy {
    Priority,
    WeightedRoundRobin,
    FailoverOnly,
}

impl TierStrategy {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Priority => "Priority",
            Self::WeightedRoundRobin => "Weighted RR",
            Self::FailoverOnly => "Failover",
        }
    }
}

/// Live provider health / cooldown status for provider cards, headers, and [`WaterfallTierList`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TierCooldown {
    #[default]
    Ready,
    Configured,
    Idle,
    Busy {
        remaining: SharedString,
        detail: Option<SharedString>,
    },
    FundingRequired {
        remaining: Option<SharedString>,
    },
    Unavailable {
        remaining: Option<SharedString>,
    },
    Cooldown {
        remaining: SharedString,
        reason: Option<SharedString>,
    },
    Degraded(SharedString),
    Disabled,
}

impl TierCooldown {
    pub fn pill(&self, cx: &App) -> Div {
        let with_opt = |base: &str, extra: Option<&SharedString>| match extra {
            Some(r) if !r.is_empty() => format!("{base} · {r}").into(),
            _ => SharedString::from(base.to_owned()),
        };
        let (text, tone): (SharedString, NoticeTone) = match self {
            Self::Ready => ("Ready".into(), NoticeTone::LiveGreen),
            Self::Configured => ("Configured".into(), NoticeTone::Neutral),
            Self::Idle => ("Idle".into(), NoticeTone::Neutral),
            Self::Busy { remaining, detail } => (
                match detail {
                    Some(d) if !d.is_empty() => format!("Busy · {remaining} ({d})"),
                    _ => format!("Busy · {remaining}"),
                }
                .into(),
                NoticeTone::SecurityOrange,
            ),
            Self::FundingRequired { remaining } => (
                with_opt("Funding required", remaining.as_ref()),
                NoticeTone::SecurityOrange,
            ),
            Self::Unavailable { remaining } => (
                with_opt("Temporarily unavailable", remaining.as_ref()),
                NoticeTone::ErrorRed,
            ),
            Self::Cooldown { remaining, reason } => (
                with_opt(&format!("Cooldown {remaining}"), reason.as_ref()),
                NoticeTone::SecurityOrange,
            ),
            Self::Degraded(msg) => (msg.clone(), NoticeTone::ErrorRed),
            Self::Disabled => ("Disabled".into(), NoticeTone::Neutral),
        };
        StatusPill::label(text, tone, cx)
    }
}

builder_struct! {
    /// One provider / route row inside a [`WaterfallTier`].
    pub struct WaterfallEntry(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        label: impl Into<SharedString> => label: SharedString = label.into(),
    ) {
        opt_into subtitle, maybe_subtitle: SharedString;
        opt_el mark, maybe_mark;
        opt weight_pct: u8;
        opt_into meta, maybe_meta: SharedString;
        val cooldown: TierCooldown = TierCooldown::Ready;
        val enabled: bool = true;
        opt_el trailing, maybe_trailing;
    }
}

fn waterfall_chip(label: impl Into<SharedString>, bold: bool, tokens: ThemeTokens) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py_0p5()
        .rounded(px(ThemeTokens::RADIUS_INPUT))
        .bg(tokens.nav_active_bg)
        .text_xs()
        .when_else(bold, |d| d.font_semibold(), |d| d.font_medium())
        .font_features(ThemeTokens::tabular_nums())
        .text_color(tokens.fg)
        .child(label.into())
}

impl WaterfallEntry {
    fn render_row(self, cx: &App) -> AnyElement {
        let tokens = ThemeTokens::of(cx);
        let weight_chip = self
            .weight_pct
            .map(|pct| waterfall_chip(format!("{}%", pct.min(100)), false, tokens));
        let left = h_row(8.)
            .flex_grow_min(140.)
            .children(self.mark.map(shrink0))
            .child(
                UiSurface::labeled_stack(
                    trunc(self.label).text_sm().font_medium(),
                    self.subtitle,
                    cx,
                )
                .flex_1()
                .min_w_0(),
            );
        let cooldown = if self.enabled {
            self.cooldown.pill(cx)
        } else {
            TierCooldown::Disabled.pill(cx)
        };
        let right = UiSurface::row_wrap()
            .flex_shrink_0()
            .gap_1p5()
            .children(weight_chip)
            .children(self.meta.map(|m| tab_trunc(m, 112., cx)))
            .child(cooldown)
            .children(self.trailing.map(shrink0));
        h_between(8.)
            .id(self.id)
            .px_3()
            .py_2()
            .flex_wrap()
            .child(left)
            .child(right)
            .into_any_element()
    }
}

builder_struct! {
    /// One tier card in a [`WaterfallTierList`] (Priority, Weighted RR, or Failover).
    pub struct WaterfallTier(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        tier_index: usize => tier_index: usize = tier_index,
        title: impl Into<SharedString> => title: SharedString = title.into(),
        strategy: TierStrategy => strategy: TierStrategy = strategy,
    ) {
        opt_into subtitle, maybe_subtitle: SharedString;
        priv posture: Option<(SharedString, PrivacyBadgeTone)> = None;
        opt_el header_action, maybe_header_action;
        priv entries: Vec<WaterfallEntry> = Vec::new();
    }
}

impl WaterfallTier {
    pub fn posture(mut self, label: impl Into<SharedString>, tone: PrivacyBadgeTone) -> Self {
        self.posture = Some((label.into(), tone));
        self
    }

    pub fn entry(mut self, entry: WaterfallEntry) -> Self {
        self.entries.push(entry);
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = WaterfallEntry>) -> Self {
        self.entries.extend(entries);
        self
    }

    fn render_card(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let rows_id: ElementId = format!("{}-rows", self.id).into();
        let tier_tag = waterfall_chip(format!("Tier {}", self.tier_index), true, tokens);
        let strategy_pill = StatusPill::label(self.strategy.label(), NoticeTone::InfoBlue, cx);
        let head_left = v_col(2.).flex_grow_min(140.).child(
            h_row(6.)
                .flex_wrap()
                .child(tier_tag)
                .child(UiSurface::heading_xs(self.title).wrap_safe())
                .child(strategy_pill)
                .when_some(self.posture, |r, (lbl, tone)| {
                    r.child(StatusPill::privacy(lbl, tone, cx))
                }),
        );
        let head_left = head_left.children(self.subtitle.map(|sub| UiSurface::quiet_wrap(sub, cx)));
        let header = h_between(8.)
            .flex_wrap()
            .px_3()
            .py_2()
            .child(head_left)
            .children(self.header_action.map(shrink0));
        let rows: Vec<AnyElement> = self.entries.into_iter().map(|e| e.render_row(cx)).collect();
        let body = if rows.is_empty() {
            EmptyState::padded_quiet("No routes configured in this tier.", cx)
        } else {
            UiSurface::group_rows(rows_id, rows, cx)
                .border_0()
                .rounded_none()
                .into_any_element()
        };
        UiSurface::group_box(self.id, cx)
            .child(header)
            .child(UiSurface::divider(cx))
            .child(body)
    }
}

builder_struct! {
    /// Multi-Tier Cloud Waterfall list with Priority / Weighted RR strategies and Cooldown badges.
    pub struct WaterfallTierList(id: impl Into<ElementId> => id: ElementId = id.into()) {
        priv tiers: Vec<WaterfallTier> = Vec::new();
        opt_into empty_message: SharedString;
        opt_el footer, maybe_footer;
    }
}

impl WaterfallTierList {
    pub fn tier(mut self, tier: WaterfallTier) -> Self {
        self.tiers.push(tier);
        self
    }

    pub fn tiers(mut self, tiers: impl IntoIterator<Item = WaterfallTier>) -> Self {
        self.tiers.extend(tiers);
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let empty_id: ElementId = format!("{}-empty", self.id).into();
        let mut stack = v_col(4.).id(self.id);
        if self.tiers.is_empty() {
            let msg = self
                .empty_message
                .unwrap_or_else(|| "No waterfall routing tiers configured.".into());
            stack = stack.child(EmptyState::quiet_group(empty_id, msg, cx));
        } else {
            for (idx, tier) in self.tiers.into_iter().enumerate() {
                if idx > 0 {
                    let connector = h_row(6.)
                        .px_3()
                        .py_0p5()
                        .child(
                            BrandMark::icon(LucideIcon::ArrowDown, 12.).text_color(tokens.muted_fg),
                        )
                        .child(UiSurface::quiet(
                            "Fallback if unavailable or cooling down",
                            cx,
                        ));
                    stack = stack.child(connector);
                }
                stack = stack.child(tier.render_card(cx));
            }
        }
        stack.children(self.footer)
    }
}

/// One step in an inline [`PageTour`] walkthrough.
#[derive(Debug, Clone, Copy)]
pub struct PageTourStep {
    pub tag: &'static str,
    pub title: &'static str,
    pub body: &'static str,
}

/// Reusable inline guided tour button and spotlight walkthrough strip.
pub struct PageTour;

impl PageTour {
    pub fn button(
        id: impl Into<ElementId>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Button {
        let label = if active { "Tour · On" } else { "Tour" };
        let inner = h_flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(shrink0(BrandMark::icon(LucideIcon::Compass, 13.0)))
            .child(trunc(label).text_xs().font_medium());
        let btn = Btn::interactive(id, on_click)
            .xsmall()
            .min_h(px(24.))
            .px(px(8.))
            .rounded(px(ThemeTokens::RADIUS_INPUT))
            .accessibility_label("Guided tour")
            .tooltip("Take a quick guided tour of this screen")
            .toggled(active)
            .child(inner);
        if active {
            SectionTabs::tab(btn, true, cx)
        } else {
            btn.outline()
        }
    }

    pub fn strip<V: 'static>(
        id: impl Into<ElementId>,
        steps: &[PageTourStep],
        step_idx: usize,
        set_step: fn(&mut V, usize, &mut Context<V>),
        close: fn(&mut V, &mut Context<V>),
        extra: Option<AnyElement>,
        cx: &Context<V>,
    ) -> Stateful<Div> {
        let el_id: ElementId = id.into();
        let id_str = format!("{el_id}");
        let total = steps.len().max(1);
        let ix = step_idx.min(total - 1);
        let cur = steps[ix];
        let is_last = ix + 1 >= total;
        let badge = StatusPill::label(
            format!("Tour {}/{} · {}", ix + 1, total, cur.tag),
            NoticeTone::InfoBlue,
            cx,
        )
        .font_features(ThemeTokens::tabular_nums());
        let step_bar =
            UiSurface::segmented_bar(cx).children(steps.iter().enumerate().map(|(i, s)| {
                Btn::segment(
                    format!("{id_str}-step-{i}"),
                    format!("{}. {}", i + 1, s.tag),
                    i == ix,
                    false,
                    cx.listener(move |v, _, _, cx| set_step(v, i, cx)),
                    cx,
                )
            }));
        let controls = UiSurface::row_wrap()
            .gap_1()
            .children(extra)
            .when(ix > 0, |row| {
                let prev = ix - 1;
                row.child(Btn::act(
                    format!("{id_str}-prev"),
                    "Back",
                    Btn::Ghost,
                    cx.listener(move |v, _, _, cx| set_step(v, prev, cx)),
                ))
            })
            .when(!is_last, |row| {
                let next = ix + 1;
                row.child(Btn::act(
                    format!("{id_str}-next"),
                    "Next",
                    Btn::Primary,
                    cx.listener(move |v, _, _, cx| set_step(v, next, cx)),
                ))
            })
            .child(Btn::act(
                format!("{id_str}-done"),
                if is_last { "Done" } else { "Close" },
                if is_last { Btn::Primary } else { Btn::Ghost },
                cx.listener(move |v, _, _, cx| close(v, cx)),
            ));
        UiSurface::zone_card(el_id, Some(NoticeTone::InfoBlue), true, cx)
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::row_wrap().gap_2().child(badge).child(step_bar))
                    .child(controls),
            )
            .child(UiSurface::divider(cx))
            .child(UiSurface::labeled_stack(
                UiSurface::heading_sm(cur.title),
                Some(cur.body.into()),
                cx,
            ))
    }
}
