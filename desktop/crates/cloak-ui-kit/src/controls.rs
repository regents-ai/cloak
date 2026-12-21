//! Layer 3: Composable Rows, Meters & Controls — 12 deep primitives plus unified `Btn` & `UiSurface`:
//! `Row`, `ToggleRow`, `ProgressRow`, `MetricStrip`/`MetricItem`, `MeterCard`, `VirtualList`,
//! `StatusPill`, `PostureBanner`, `EmptyState`, `ConfirmSheet`, `SearchInput`, `CopySecretButton`.

use std::rc::Rc;

use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::{Dialog, DialogEntrance},
    h_flex,
    input::{Input, InputState},
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::{BrandMark, LucideIcon};
use crate::tokens::{
    BreakUiHarness, BreakUiMode, InputCap, NoticeTone, PrivacyBadgeTone, ThemeTokens,
};

/// Unified button hierarchy & factory constructors (Primary / Ghost / Danger / Choice / Toggle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Ghost,
    Danger,
}

impl Btn {
    pub fn of(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Self,
        disabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let b = Button::new(id)
            .xsmall()
            .max_w_full()
            .min_w_0()
            .label(label)
            .disabled(disabled)
            .on_click(on_click);
        match kind {
            Self::Primary => b.primary(),
            Self::Ghost => b.ghost(),
            Self::Danger => b.danger(),
        }
    }

    pub fn act(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::of(id, label, kind, false, on_click)
    }

    pub fn primary(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        disabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::of(id, label, Self::Primary, disabled, on_click)
    }

    pub fn ghost(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::of(id, label, Self::Ghost, false, on_click)
    }

    pub fn view<V: 'static>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Self,
        dis: bool,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Button {
        Self::of(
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
        Self::view(id, label, Self::Ghost, false, f, cx)
    }

    pub fn v_primary<V: 'static>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        dis: bool,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Button {
        Self::view(id, label, Self::Primary, dis, f, cx)
    }

    /// Single-choice pill button (`aria_selected`, ignores clicks when already active).
    pub fn choice(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::act(
            id,
            label,
            if active { Self::Primary } else { Self::Ghost },
            move |ev, window, cx| {
                if !active {
                    on_click(ev, window, cx);
                }
            },
        )
        .aria_selected(active)
    }

    pub fn v_choice<V: 'static>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Button {
        Self::choice(id, label, active, cx.listener(move |v, _, _, cx| f(v, cx)))
    }

    /// Reversible toggle pill button (`toggled`, always clickable while active).
    pub fn toggle(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        Self::act(
            id,
            label,
            if active { Self::Primary } else { Self::Ghost },
            on_click,
        )
        .toggled(active)
    }

    pub fn v_toggle<V: 'static>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Button {
        Self::toggle(id, label, active, cx.listener(move |v, _, _, cx| f(v, cx)))
    }

    /// Segmented pill button with a leading Lucide icon.
    pub fn icon_choice(
        id: impl Into<ElementId>,
        icon: LucideIcon,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let label: SharedString = label.into();
        let b = Button::new(id)
            .xsmall()
            .accessibility_label(label.clone())
            .aria_selected(active)
            .on_click(on_click)
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().flex_shrink_0().child(BrandMark::icon(icon, 13.0)))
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

    pub fn pair(a: impl IntoElement, b: impl IntoElement) -> Div {
        UiSurface::row_wrap().child(a).child(b)
    }
}

/// Calm neutral surfaces, grouped containers, typography helpers, and scroll stacks.
pub struct UiSurface;

impl UiSurface {
    pub fn rounded(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        v_flex()
            .id(id)
            .w_full()
            .min_w_0()
            .rounded(px(ThemeTokens::RADIUS_CARD))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().border)
    }

    pub fn card(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::rounded(id, cx).p_3().gap_2()
    }

    pub fn outlined_card(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        v_flex()
            .id(id)
            .w_full()
            .min_w_0()
            .p_3()
            .gap_2()
            .rounded(px(ThemeTokens::RADIUS_CARD))
            .border_1()
            .border_color(cx.theme().border)
    }

    pub fn titled_card(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        right: Option<AnyElement>,
        cx: &App,
    ) -> Stateful<Div> {
        Self::card(id, cx).child(
            Self::bar()
                .justify_between()
                .child(
                    Self::labeled_stack(Self::heading_xs(title), subtitle, cx)
                        .flex_1()
                        .min_w(px(140.)),
                )
                .when_some(right, |bar, el| bar.child(el)),
        )
    }

    pub fn group_box(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        Self::rounded(id, cx).flex_shrink_0().overflow_hidden()
    }

    pub fn group_rows(
        id: impl Into<ElementId>,
        rows: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Stateful<Div> {
        let mut grp = Self::group_box(id, cx);
        for (idx, row) in rows.into_iter().enumerate() {
            if idx > 0 {
                grp = grp.child(Self::divider(cx));
            }
            grp = grp.child(row);
        }
        grp
    }

    pub fn sub(cx: &App) -> Div {
        v_flex()
            .w_full()
            .min_w_0()
            .p_2()
            .gap_1()
            .rounded(px(ThemeTokens::RADIUS_INPUT))
            .bg(cx.theme().secondary)
    }

    pub fn inset_text(text: impl Into<SharedString>, muted: bool, cx: &App) -> Div {
        let fg = if muted {
            cx.theme().muted_foreground
        } else {
            cx.theme().foreground
        };
        div()
            .w_full()
            .p_2()
            .rounded(px(ThemeTokens::RADIUS_INPUT))
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(fg)
            .child(text.into())
    }

    pub fn divider(cx: &App) -> Div {
        div().w_full().h(px(1.)).bg(cx.theme().border)
    }

    pub fn col() -> Div {
        v_flex().w_full().min_w_0().gap_2()
    }

    pub fn bar() -> Div {
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .items_center()
            .flex_wrap()
    }

    pub fn row_wrap() -> Div {
        h_flex()
            .max_w_full()
            .min_w_0()
            .gap_1p5()
            .items_center()
            .flex_wrap()
    }

    pub fn v_scroll(id: impl Into<ElementId>) -> Stateful<Div> {
        v_flex()
            .id(id)
            .size_full()
            .min_w_0()
            .gap_3()
            .overflow_y_scroll()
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
        Self::labeled_stack(
            div().text_sm().font_semibold().child(title.into()),
            subtitle,
            cx,
        )
        .w_full()
        .min_w_0()
    }

    pub fn quiet(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    pub(crate) fn labeled_stack(title: Div, subtitle: Option<SharedString>, cx: &App) -> Div {
        v_flex()
            .gap_0p5()
            .child(title.text_color(cx.theme().foreground))
            .when_some(subtitle, |col, sub| col.child(Self::quiet(sub, cx)))
    }

    pub fn selectable_text(id: impl Into<SharedString>, text: impl Into<String>, cx: &App) -> Div {
        div()
            .w_full()
            .min_w_0()
            .text_sm()
            .line_height(rems(1.38))
            .text_color(cx.theme().foreground)
            .child(SelectableText::new(id.into(), text.into()))
    }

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

    pub fn input_bar(
        id: impl Into<ElementId>,
        input: Option<&Entity<InputState>>,
        action: impl IntoElement,
    ) -> Div {
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .items_center()
            .flex_wrap()
            .when_some(input, |el, inp| {
                el.child(
                    div()
                        .flex_1()
                        .min_w(px(120.))
                        .max_w_full()
                        .child(Input::new(inp).id(id).w_full()),
                )
            })
            .child(div().flex_shrink_0().child(action))
    }
}

/// Unified declarative Row builder replacing 14 narrow row helpers (`kv_row`, `kv_sub`,
/// `adaptive_row`, `row_sub`, `settings_row`, `action_row`, `switch_row`, `check_row`,
/// `v_row_btn`, `v_switch_row`, `selectable_row`, `kv_badge_row`).
pub struct Row {
    title: SharedString,
    subtitle: Option<SharedString>,
    selectable_body: Option<(SharedString, String, bool)>,
    trailing: Option<AnyElement>,
    stacked: bool,
}

impl Row {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            selectable_body: None,
            trailing: None,
            stacked: false,
        }
    }

    pub fn subtitle(mut self, sub: impl Into<SharedString>) -> Self {
        self.subtitle = Some(sub.into());
        self
    }

    pub fn maybe_subtitle(mut self, sub: Option<SharedString>) -> Self {
        self.subtitle = sub;
        self
    }

    /// Forces vertical stacking of label above trailing control on narrow (`320px`) panes.
    pub fn stacked(mut self, stacked: bool) -> Self {
        self.stacked = stacked;
        self
    }

    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }

    pub fn value(mut self, val: impl Into<SharedString>, cx: &App) -> Self {
        self.trailing = Some(
            UiSurface::quiet(val, cx)
                .font_features(ThemeTokens::tabular_nums())
                .into_any_element(),
        );
        self
    }

    pub fn status(mut self, label: impl Into<SharedString>, tone: NoticeTone, cx: &App) -> Self {
        self.trailing = Some(StatusPill::label(label, tone, cx).into_any_element());
        self
    }

    pub fn privacy(
        mut self,
        label: impl Into<SharedString>,
        tone: PrivacyBadgeTone,
        cx: &App,
    ) -> Self {
        self.trailing = Some(StatusPill::privacy(label, tone, cx).into_any_element());
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let title_el = div()
            .min_w_0()
            .max_w_full()
            .text_sm()
            .font_medium()
            .text_color(cx.theme().foreground)
            .child(self.title);
        let left = match self.selectable_body {
            Some((sid, detail, mono)) => {
                let body = if mono {
                    UiSurface::selectable_mono(sid, detail, cx)
                } else {
                    UiSurface::selectable_text(sid, detail, cx)
                };
                v_flex()
                    .flex_1()
                    .min_w(px(120.))
                    .max_w_full()
                    .gap_0p5()
                    .child(title_el)
                    .child(body)
            }
            None => UiSurface::labeled_stack(title_el, self.subtitle, cx)
                .flex_1()
                .min_w(px(120.))
                .max_w_full(),
        };
        if self.stacked {
            return v_flex()
                .w_full()
                .min_w_0()
                .px_3()
                .py_2p5()
                .gap_2()
                .child(left)
                .when_some(self.trailing, |col, right| {
                    col.child(UiSurface::row_wrap().w_full().child(right))
                });
        }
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
            .when_some(self.trailing, |row, right| {
                row.child(
                    UiSurface::row_wrap()
                        .flex_shrink_0()
                        .max_w_full()
                        .child(right),
                )
            })
    }

    /// Concise key-value row with optional subtitle.
    pub fn kv(
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        value: impl Into<SharedString>,
        cx: &App,
    ) -> AnyElement {
        Self::new(title)
            .maybe_subtitle(subtitle)
            .value(value, cx)
            .render(cx)
            .into_any_element()
    }

    /// Concise key-value row with subtitle.
    pub fn kv_sub(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        value: impl Into<SharedString>,
        cx: &App,
    ) -> AnyElement {
        Self::kv(title, Some(subtitle.into()), value, cx)
    }

    /// Concise labeled row with custom trailing element.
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

    /// Concise labeled row with subtitle and custom trailing element.
    pub fn sub(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        right: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        Self::custom(title, Some(subtitle.into()), right, cx).into_any_element()
    }

    /// Row with a trailing action button.
    pub fn action(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        Self::sub(
            title,
            subtitle,
            Btn::of(action.0, action.1, action.2, action.3, on_click),
            cx,
        )
    }

    /// View-bound action button row.
    pub fn view_action<V: 'static>(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let b = Btn::view(action.0, action.1, action.2, action.3, f, cx);
        Self::sub(title, subtitle, b, cx)
    }

    /// Row with a trailing `Switch`.
    pub fn switch(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        spec: (impl Into<ElementId>, bool, bool),
        on_click: impl Fn(&bool, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let sw = Switch::new(spec.0)
            .checked(spec.1)
            .disabled(spec.2)
            .on_click(on_click);
        Self::sub(title, subtitle, sw, cx)
    }

    /// View-bound `Switch` row.
    pub fn view_switch<V: 'static>(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        spec: (impl Into<ElementId>, bool, bool),
        f: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> AnyElement {
        Self::switch(
            title,
            subtitle,
            spec,
            cx.listener(move |v, checked: &bool, _, cx| f(v, *checked, cx)),
            cx,
        )
    }

    /// Row with a trailing `Checkbox`.
    pub fn check(
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        spec: (impl Into<ElementId>, impl Into<SharedString>, bool, bool),
        on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        Self::sub(
            title,
            subtitle,
            UiSurface::checkbox(spec.0, spec.1, spec.2, spec.3, on_change),
            cx,
        )
    }

    /// Row whose detail body is natively selectable (plain or monospace).
    pub fn selectable(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        detail: impl Into<String>,
        mono: bool,
        right: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        let mut row = Self::new(title).trailing(right);
        row.selectable_body = Some((id.into(), detail.into(), mono));
        row.render(cx).into_any_element()
    }
}

type ToggleCb = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// Compact sidebar/list toggle row (leading icon/brand mark + label + optional sublabel + Switch).
pub struct ToggleRow {
    id: ElementId,
    label: SharedString,
    sublabel: Option<SharedString>,
    icon: Option<AnyElement>,
    checked: bool,
    disabled: bool,
    on_toggle: ToggleCb,
}

impl ToggleRow {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        checked: bool,
        on_toggle: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            sublabel: None,
            icon: None,
            checked,
            disabled: false,
            on_toggle: Rc::new(on_toggle),
        }
    }

    pub fn icon(mut self, el: impl IntoElement) -> Self {
        self.icon = Some(el.into_any_element());
        self
    }

    pub fn sublabel(mut self, text: impl Into<SharedString>) -> Self {
        self.sublabel = Some(text.into());
        self
    }

    pub fn disabled(mut self, dis: bool) -> Self {
        self.disabled = dis;
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let cb = self.on_toggle;
        h_flex()
            .w_full()
            .min_w_0()
            .px(px(8.))
            .py(px(5.))
            .gap(px(8.))
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .when_some(self.icon, |r, ic| r.child(div().flex_shrink_0().child(ic)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .truncate()
                                    .text_color(cx.theme().foreground)
                                    .child(self.label),
                            )
                            .when_some(self.sublabel, |c, sub| {
                                c.child(UiSurface::quiet(sub, cx).truncate())
                            }),
                    ),
            )
            .child(
                Switch::new(self.id)
                    .checked(self.checked)
                    .disabled(self.disabled)
                    .on_click(move |checked, w, cx| cb(checked, w, cx)),
            )
    }
}

/// Live progress / benchmark score row with GPU-painted circular ring and tabular score/percent.
pub struct ProgressRow {
    title: SharedString,
    subtitle: Option<SharedString>,
    progress: f32,
    trailing: SharedString,
    tone: NoticeTone,
}

impl ProgressRow {
    pub fn new(
        title: impl Into<SharedString>,
        progress_0_to_1: f32,
        trailing: impl Into<SharedString>,
    ) -> Self {
        let safe_progress = if progress_0_to_1.is_finite() {
            progress_0_to_1.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            title: title.into(),
            subtitle: None,
            progress: safe_progress,
            trailing: trailing.into(),
            tone: NoticeTone::InfoBlue,
        }
    }

    pub fn subtitle(mut self, sub: impl Into<SharedString>) -> Self {
        self.subtitle = Some(sub.into());
        self
    }

    pub fn tone(mut self, tone: NoticeTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let progress = self.progress;
        let track_color = cx.theme().border;
        let arc_color: Hsla = rgb(self.tone.border_hex(cx.theme().is_dark())).into();
        let ring = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                let side = f32::from(bounds.size.width.min(bounds.size.height));
                let cx_pt = f32::from(bounds.origin.x) + side * 0.5;
                let cy_pt = f32::from(bounds.origin.y) + side * 0.5;
                let r_out = side * 0.46;
                let r_in = side * 0.31;
                let paint_arc = |window: &mut Window, frac: f32, color: Hsla| {
                    let steps = ((frac * 28.0).ceil() as usize).max(2);
                    let start = -std::f32::consts::FRAC_PI_2;
                    let sweep = frac * std::f32::consts::TAU;
                    let mut pts = Vec::with_capacity((steps + 1) * 2);
                    for i in 0..=steps {
                        let a = start + sweep * (i as f32 / steps as f32);
                        pts.push(point(
                            px(cx_pt + r_out * a.cos()),
                            px(cy_pt + r_out * a.sin()),
                        ));
                    }
                    for i in (0..=steps).rev() {
                        let a = start + sweep * (i as f32 / steps as f32);
                        pts.push(point(
                            px(cx_pt + r_in * a.cos()),
                            px(cy_pt + r_in * a.sin()),
                        ));
                    }
                    let mut pb = PathBuilder::fill();
                    pb.add_polygon(&pts, true);
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, color);
                    }
                };
                paint_arc(window, 1.0, track_color);
                if progress > 0.01 {
                    paint_arc(window, progress, arc_color);
                }
            },
        )
        .w(px(18.))
        .h(px(18.))
        .flex_shrink_0();

        h_flex()
            .w_full()
            .min_w_0()
            .px(px(8.))
            .py(px(5.))
            .gap(px(9.))
            .items_center()
            .justify_between()
            .child(ring)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_medium()
                            .truncate()
                            .text_color(cx.theme().foreground)
                            .child(self.title),
                    )
                    .when_some(self.subtitle, |c, sub| {
                        c.child(UiSurface::quiet(sub, cx).truncate())
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .font_medium()
                    .font_features(ThemeTokens::tabular_nums())
                    .text_color(cx.theme().muted_foreground)
                    .child(self.trailing),
            )
    }
}

/// One metric entry for [`MetricStrip`].
pub struct MetricItem {
    pub label: SharedString,
    pub value: SharedString,
    pub sub: Option<SharedString>,
    pub primary: bool,
}

impl MetricItem {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            sub: None,
            primary: false,
        }
    }

    pub fn subtitle(mut self, sub: impl Into<SharedString>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    /// Subtle surface tint differentiating the primary KPI tile from neutral peers.
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }
}

/// Responsive horizontal KPI strip with tabular-nums and optional primary-tile hierarchy.
pub struct MetricStrip;

impl MetricStrip {
    pub fn render(items: impl IntoIterator<Item = MetricItem>, cx: &App) -> Div {
        let tokens = ThemeTokens::of(cx);
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .children(items.into_iter().map(|item| {
                let bg = if item.primary {
                    tokens.nav_active_bg
                } else {
                    tokens.card_surface
                };
                v_flex()
                    .flex_1()
                    .min_w(px(130.))
                    .max_w_full()
                    .p_3()
                    .gap_0p5()
                    .rounded(px(ThemeTokens::RADIUS_CARD))
                    .bg(bg)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .child(UiSurface::quiet(item.label, cx))
                    .child(
                        div()
                            .min_w_0()
                            .text_base()
                            .font_semibold()
                            .font_features(ThemeTokens::tabular_nums())
                            .text_color(tokens.fg)
                            .child(item.value),
                    )
                    .when_some(item.sub, |t, s| t.child(UiSurface::quiet(s, cx)))
            }))
    }

    /// Shorthand for `(label, value, subtitle)` tuples.
    pub fn tuples<L, V, S>(rows: impl IntoIterator<Item = (L, V, S)>, cx: &App) -> Div
    where
        L: Into<SharedString>,
        V: Into<SharedString>,
        S: Into<SharedString>,
    {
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
    /// Standalone horizontal progress bar (`4px` rounded track).
    pub fn bar(pct: u64, tone: NoticeTone, cx: &App) -> Div {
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

    /// Compact linear meter card (e.g. Monthly Spend Guard or Unified Memory / VRAM usage).
    pub fn linear(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        pct: u64,
        summary_left: impl Into<SharedString>,
        summary_right: Option<SharedString>,
        tone: NoticeTone,
        cx: &App,
    ) -> Stateful<Div> {
        let pct_clamped = pct.min(100);
        UiSurface::card(id, cx)
            .p_2p5()
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(UiSurface::heading_xs(title))
                    .child(
                        div()
                            .text_xs()
                            .font_features(ThemeTokens::tabular_nums())
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{pct_clamped}%")),
                    ),
            )
            .child(Self::bar(pct_clamped, tone, cx))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        UiSurface::quiet(summary_left, cx)
                            .font_features(ThemeTokens::tabular_nums())
                            .truncate(),
                    )
                    .when_some(summary_right, |r, right| {
                        r.child(
                            UiSurface::quiet(right, cx)
                                .font_features(ThemeTokens::tabular_nums())
                                .flex_shrink_0(),
                        )
                    }),
            )
    }

    /// Compact 24-bin mini activity histogram card (`00..23` or rolling bins) with status pill.
    pub fn histogram(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        bins: &[u32],
        status: Option<(&str, NoticeTone)>,
        footer_left: impl Into<SharedString>,
        footer_right: Option<SharedString>,
        cx: &App,
    ) -> Stateful<Div> {
        let fallback = [0u32; 24];
        let slice = if bins.is_empty() { &fallback[..] } else { bins };
        let max_v = slice.iter().copied().max().unwrap_or(1).max(1) as f32;
        let dark = cx.theme().is_dark();
        let active_bar = rgb(NoticeTone::LiveGreen.border_hex(dark));
        let empty_bar = cx.theme().border;
        let bars = slice.iter().take(24).map(|&v| {
            let h_px = if v == 0 {
                3.0
            } else {
                (4.0 + (v as f32 / max_v) * 24.0).round()
            };
            div().flex_1().h(px(h_px)).rounded(px(2.)).bg(if v == 0 {
                empty_bar
            } else {
                active_bar.into()
            })
        });
        UiSurface::card(id, cx)
            .p_2p5()
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(title.into()),
                    )
                    .when_some(status, |r, (lbl, tone)| {
                        r.child(StatusPill::label(lbl, tone, cx))
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(30.))
                    .items_end()
                    .gap(px(2.))
                    .children(bars),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        UiSurface::quiet(footer_left, cx)
                            .min_w_0()
                            .truncate()
                            .font_features(ThemeTokens::tabular_nums()),
                    )
                    .when_some(footer_right, |r, right| {
                        r.child(
                            UiSurface::quiet(right, cx)
                                .flex_shrink_0()
                                .font_features(ThemeTokens::tabular_nums()),
                        )
                    }),
            )
    }
}

/// Framed virtualized list container and standard/selectable row builders.
pub struct VirtualList;

impl VirtualList {
    pub fn fixed(
        id: impl Into<ElementId>,
        height_px: f32,
        list: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_box(id, cx).h(px(height_px)).child(list)
    }

    pub fn flex(
        id: impl Into<ElementId>,
        min_h_px: f32,
        list: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_box(id, cx)
            .flex_1()
            .min_h(px(min_h_px))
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
                        c.child(UiSurface::quiet(s, cx).min_w_0().truncate())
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

    pub fn selectable_row(
        id: impl Into<ElementId>,
        height_px: f32,
        selected: bool,
        text: (SharedString, Option<SharedString>, Option<SharedString>),
        right: impl IntoElement,
        on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let border = if selected {
            tokens.accent
        } else {
            tokens.border_subtle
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
            .when(selected, |row| row.bg(tokens.nav_active_bg))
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
                    .when_some(sub, |c, s| {
                        c.child(UiSurface::quiet(s, cx).min_w_0().truncate())
                    })
                    .when_some(meta, |c, m| {
                        c.child(UiSurface::quiet(m, cx).min_w_0().truncate())
                    }),
            )
            .child(v_flex().flex_shrink_0().items_end().gap_1().child(right))
    }

    pub fn or_empty<C, E>(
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
            PostureBanner::new(NoticeTone::Neutral, title)
                .body(body)
                .render(cx)
                .into_any_element()
        } else {
            build_list(cx).into_any_element()
        }
    }
}

/// Calm inline status indicator, dot, and Okabe-Ito privacy posture pill.
pub struct StatusPill;

impl StatusPill {
    pub fn dot(tone: NoticeTone, size_px: f32, cx: &App) -> Div {
        div()
            .size(px(size_px))
            .flex_shrink_0()
            .rounded_full()
            .bg(rgb(tone.border_hex(cx.theme().is_dark())))
    }

    pub fn label(label: impl Into<SharedString>, tone: NoticeTone, cx: &App) -> Div {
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
                row.font_medium().child(Self::dot(tone, 6.0, cx))
            })
            .child(div().min_w_0().truncate().child(label.into()))
    }

    pub fn privacy(label: impl Into<SharedString>, tone: PrivacyBadgeTone, cx: &App) -> Div {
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
}

/// Disciplined notice / posture / BreakUI preview banner and stack.
pub struct PostureBanner {
    tone: NoticeTone,
    title: SharedString,
    body: Option<SharedString>,
    privacy_badge: Option<(SharedString, PrivacyBadgeTone)>,
    action: Option<AnyElement>,
}

impl PostureBanner {
    pub fn new(tone: NoticeTone, title: impl Into<SharedString>) -> Self {
        Self {
            tone,
            title: title.into(),
            body: None,
            privacy_badge: None,
            action: None,
        }
    }

    pub fn body(mut self, body: impl Into<SharedString>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub fn maybe_body(mut self, body: Option<SharedString>) -> Self {
        self.body = body;
        self
    }

    pub fn privacy_badge(mut self, label: impl Into<SharedString>, tone: PrivacyBadgeTone) -> Self {
        self.privacy_badge = Some((label.into(), tone));
        self
    }

    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.action = Some(el.into_any_element());
        self
    }

    pub fn maybe_action(mut self, el: Option<AnyElement>) -> Self {
        self.action = el;
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let mut box_el = UiSurface::labeled_stack(
            div().text_xs().font_semibold().child(self.title),
            self.body,
            cx,
        )
        .w_full()
        .min_w_0()
        .px_3()
        .py_2p5()
        .gap_1()
        .rounded(px(ThemeTokens::RADIUS_CARD))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(rgb(self.tone.border_hex(cx.theme().is_dark())));
        if self.privacy_badge.is_some() || self.action.is_some() {
            box_el = box_el.child(
                UiSurface::bar()
                    .justify_between()
                    .when_some(self.privacy_badge, |r, (lbl, tone)| {
                        r.child(StatusPill::privacy(lbl, tone, cx))
                    })
                    .when_some(self.action, |r, act| r.child(act)),
            );
        }
        box_el
    }

    pub fn padded(self, cx: &App) -> AnyElement {
        div()
            .px_3()
            .py_2()
            .child(self.render(cx))
            .into_any_element()
    }

    pub fn stack(
        preview: Option<(BreakUiMode, &'static str)>,
        error: Option<SharedString>,
        status: Option<SharedString>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some((mode, detail)) = preview
            && mode != BreakUiMode::Normal
        {
            out.push(BreakUiHarness::preview_banner(mode, detail, cx).into_any_element());
        }
        if let Some(err) = error {
            out.push(
                Self::new(NoticeTone::ErrorRed, err)
                    .render(cx)
                    .into_any_element(),
            );
        }
        if let Some(info) = status {
            out.push(
                Self::new(NoticeTone::InfoBlue, info)
                    .render(cx)
                    .into_any_element(),
            );
        }
        out
    }
}

/// Intentional empty / paused / no-results state card with optional icon and recovery CTA.
pub struct EmptyState {
    id: ElementId,
    title: SharedString,
    body: SharedString,
    icon: Option<LucideIcon>,
    action: Option<AnyElement>,
    centered: bool,
}

impl EmptyState {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            body: body.into(),
            icon: None,
            action: None,
            centered: false,
        }
    }

    pub fn icon(mut self, icon: LucideIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.action = Some(el.into_any_element());
        self
    }

    pub fn maybe_action(mut self, el: Option<AnyElement>) -> Self {
        self.action = el;
        self
    }

    pub fn centered(mut self) -> Self {
        self.centered = true;
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let mut card = UiSurface::card(self.id, cx).p_4();
        if self.centered {
            card = card.items_center().justify_center();
        }
        card.when_some(self.icon, |el, ic| {
            el.child(BrandMark::icon(ic, 20.0).text_color(cx.theme().muted_foreground))
        })
        .child(UiSurface::heading_sm(self.title))
        .child(
            UiSurface::quiet(self.body, cx)
                .when(self.centered, |d| d.text_center().max_w(px(340.))),
        )
        .when_some(self.action, |el, act| el.child(act))
    }

    /// Quiet single-line empty group container (when a grouped section has 0 rows).
    pub fn quiet_group(
        id: impl Into<ElementId>,
        msg: impl Into<SharedString>,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_box(id, cx)
            .p_3()
            .child(UiSurface::quiet(msg, cx))
    }

    /// Quiet padded message row.
    pub fn padded_quiet(msg: impl Into<SharedString>, cx: &App) -> AnyElement {
        div()
            .px_3()
            .py_2()
            .child(UiSurface::quiet(msg, cx))
            .into_any_element()
    }
}

/// Clamped modal / confirmation sheet and external-browser URL confirmation bar.
pub struct ConfirmSheet;

impl ConfirmSheet {
    /// Standard centered, zero-jank GPUI `Dialog` frame shared across Settings, Funds, and Apps.
    pub fn dialog(dialog: Dialog, title: impl Into<SharedString>, width: f32) -> Dialog {
        dialog
            .entrance(DialogEntrance::None)
            .title(title.into())
            .centered()
            .w(px(width))
    }

    pub fn modal(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        close_id: impl Into<ElementId>,
        on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let head = UiSurface::labeled_stack(UiSurface::heading_sm(title), subtitle, cx)
            .flex_1()
            .min_w_0();
        UiSurface::card(id, cx)
            .rounded(px(ThemeTokens::RADIUS_MODAL))
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .justify_between()
                    .gap_2()
                    .child(head)
                    .child(Btn::ghost(close_id, "Close", on_close)),
            )
    }

    /// Clamps modal/sheet vertical scroll height against live viewport and font zoom.
    pub fn clamped_scroll(id: impl Into<ElementId>, window: &Window) -> Stateful<Div> {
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

    /// External-browser confirmation bar with Cancel / Open in Browser actions.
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
        UiSurface::bar()
            .id(id)
            .px_3()
            .py_2()
            .gap_3()
            .justify_between()
            .rounded(px(ThemeTokens::RADIUS_CARD))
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
                    .child(UiSurface::heading_xs(headline))
                    .child(UiSurface::quiet(url_display, cx)),
            )
            .child(Btn::pair(
                Btn::ghost(cancel.0, "Cancel", cancel.1),
                Btn::primary(confirm.0, "Open in Browser", confirm.1, confirm.2),
            ))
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
        let tokens = ThemeTokens::of(cx);
        h_flex()
            .w_full()
            .min_w_0()
            .px(px(9.))
            .py(px(3.))
            .gap(px(6.))
            .items_center()
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(cx.theme().foreground.opacity(0.06))
            .border(px(0.5))
            .border_color(tokens.divider)
            .child(BrandMark::icon(LucideIcon::Search, 13.).text_color(tokens.muted_fg))
            .child(
                Input::new(state)
                    .id(id)
                    .appearance(false)
                    .cleanable(true)
                    .small()
                    .flex_1()
                    .min_w_0(),
            )
            .when_some(shortcut_hint, |r, hint| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(cx.theme().background.opacity(0.75))
                        .border(px(0.5))
                        .border_color(tokens.border_subtle)
                        .text_size(px(10.))
                        .text_color(tokens.muted_fg)
                        .child(hint),
                )
            })
    }

    /// Window-keyed search field scoped to a mounted gallery/catalog in one window.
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
        let field = Self::field(id, &state, None, cx).w(px(220.)).max_w_full();
        (state, field)
    }
}

/// Consistent copy button with accessible label, tooltip, and optional ephemeral secret handler.
pub struct CopySecretButton;

impl CopySecretButton {
    /// Copies non-secret public text (hashes, command lines, public addresses) to the clipboard.
    pub fn plain(
        id: impl Into<ElementId>,
        a11y: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        text: String,
        disabled: bool,
    ) -> Button {
        Button::new(id)
            .ghost()
            .xsmall()
            .disabled(disabled)
            .accessibility_label(a11y)
            .tooltip(tooltip)
            .child(BrandMark::icon(LucideIcon::Copy, 13.))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            })
    }

    /// Compact labeled copy button for non-secret text (commands, hashes, URLs) with icon.
    pub fn labeled(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        text: String,
        disabled: bool,
    ) -> Button {
        let label: SharedString = label.into();
        Button::new(id)
            .ghost()
            .xsmall()
            .disabled(disabled)
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            })
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(BrandMark::icon(LucideIcon::Copy, 12.5))
                    .child(div().text_xs().child(label)),
            )
    }

    /// View-bound non-secret copy button that writes to clipboard and fires an optional toast hook.
    pub fn view_plain<V: 'static>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        text: String,
        disabled: bool,
        on_copied: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &Context<V>,
    ) -> Button {
        let label: SharedString = label.into();
        Button::new(id)
            .ghost()
            .xsmall()
            .disabled(disabled)
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .on_click(cx.listener(move |v, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                on_copied(v, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(BrandMark::icon(LucideIcon::Copy, 12.5))
                    .child(div().text_xs().child(label)),
            )
    }

    /// Copies sensitive material via caller-supplied ephemeral auto-scrub callback (keeps
    /// `cloak-ui-kit` zero-service while standardizing button chrome & icon feedback).
    pub fn ephemeral(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        copied: bool,
        disabled: bool,
        on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        let label: SharedString = label.into();
        let icon = if copied {
            LucideIcon::Check
        } else {
            LucideIcon::Copy
        };
        Button::new(id)
            .ghost()
            .xsmall()
            .disabled(disabled)
            .accessibility_label(label.clone())
            .tooltip(if copied {
                SharedString::from("Copied (auto-clears in 30s)")
            } else {
                label.clone()
            })
            .on_click(on_copy)
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(BrandMark::icon(icon, 13.))
                    .child(div().text_xs().child(if copied {
                        SharedString::from("Copied")
                    } else {
                        label
                    })),
            )
    }
}
