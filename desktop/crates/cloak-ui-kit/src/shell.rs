//! Layer 1: Shell & Navigation — 6 deep composable primitives:
//! `SidebarShell`, `NavRow`, `NavTreeRow`, `PageHeader`, `SectionTabs`, `InspectorDrawer`.

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::{BrandLogo, BrandMark, LucideIcon};
use crate::controls::{
    Btn, CraftLayoutExt as _, StatusPill, UiSurface, h_between, h_row, shrink0, tab_trunc, trunc,
    v_col,
};
use crate::tokens::{Format, NoticeTone, PrivacyBadgeTone, ThemeTokens, safe_nonneg_px, safe_px};

type ClickCb = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn side_pane(
    id: ElementId,
    width: (f32, f32, bool),
    left_border: bool,
    bg: Hsla,
    border: Hsla,
) -> Stateful<Div> {
    let w = safe_px(width.0, width.1);
    v_flex()
        .id(id)
        .when_else(
            width.2,
            |d| d.flex_1().min_w_0(),
            |d| {
                d.w(px(w)).flex_shrink_0().when_else(
                    left_border,
                    |d| d.border_l_1(),
                    |d| d.border_r_1(),
                )
            },
        )
        .h_full()
        .border_color(border)
        .bg(bg)
}

fn scroll_col(id: ElementId, gap_px: f32, children: Vec<AnyElement>) -> Stateful<Div> {
    v_col(gap_px)
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .children(children)
}

fn sidebar_title(title: impl Into<SharedString>) -> Div {
    trunc(title).flex_1().text_sm().font_semibold()
}

fn nav_btn(
    id: ElementId,
    dims: (f32, f32, f32),
    meta: (bool, SharedString),
    cb: ClickCb,
    inner: Div,
    tokens: ThemeTokens,
) -> Button {
    let (selected, a11y) = meta;
    let btn = Btn::interactive(id, move |ev, w, cx| cb(ev, w, cx))
        .ghost()
        .h(px(dims.0))
        .px(px(dims.1))
        .rounded(px(dims.2))
        .selected(selected)
        .aria_selected(selected)
        .accessibility_label(a11y)
        .child(inner);
    if selected {
        btn.bg(tokens.nav_active_bg)
            .text_color(tokens.nav_active_fg)
    } else {
        btn.text_color(tokens.nav_muted_fg)
    }
}

builder_struct! {
    /// Calm, collapsible, stackable secondary sidebar shell.
    pub struct SidebarShell(id: impl Into<ElementId> => id: ElementId = id.into()) {
        val width: f32 = 232.0;
        opt top_padding: f32;
        val full_width: bool = false;
        priv back_link: Option<AnyElement> = None;
        priv header_left: Option<AnyElement> = None;
        opt_el header_action;
        opt_el search;
        opt_el sub_header;
        priv scroll_id: Option<ElementId> = None;
        priv scroll_handle: Option<ScrollHandle> = None;
        vec_el items, item;
        opt_el footer;
    }
}

impl SidebarShell {
    pub fn scroll_handle(mut self, id: impl Into<ElementId>, handle: ScrollHandle) -> Self {
        self.scroll_id = Some(id.into());
        self.scroll_handle = Some(handle);
        self
    }

    pub fn back_link(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self {
        let label: SharedString = label.into();
        let row = h_row(6.)
            .text_color(cx.theme().muted_foreground)
            .child(BrandMark::icon(LucideIcon::ChevronLeft, 13.0))
            .child(trunc(label.clone()).text_xs().font_medium());
        self.back_link = Some(
            Btn::interactive(id, on_click)
                .ghost()
                .xsmall()
                .w_full()
                .justify_start()
                .accessibility_label(format!("Back to {label}"))
                .child(row)
                .into_any_element(),
        );
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.header_left = Some(sidebar_title(title).into_any_element());
        self
    }

    pub fn header_with_mark(
        mut self,
        mark: impl IntoElement,
        title: impl Into<SharedString>,
    ) -> Self {
        let row = h_row(8.).flex_1().child(mark).child(sidebar_title(title));
        self.header_left = Some(row.into_any_element());
        self
    }

    pub fn section(
        self,
        heading: Option<&str>,
        items: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Self {
        self.section_with_action(heading, None::<AnyElement>, items, cx)
    }

    pub fn section_with_action(
        mut self,
        heading: Option<&str>,
        action: Option<impl IntoElement>,
        items: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Self {
        let mut group = v_col(2.).flex_shrink_0();
        if let Some(title) = heading {
            let head = UiSurface::quiet_trunc(title.to_owned(), cx)
                .text_xs()
                .font_medium();
            let bar = h_between(4.)
                .px(px(8.))
                .pt(px(8.))
                .pb(px(3.))
                .child(head)
                .when_some(action, |r, a| r.child(shrink0(a)));
            group = group.child(bar);
        }
        self.items.push(group.children(items).into_any_element());
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let has_header = self.header_left.is_some() || self.header_action.is_some();
        let scroll_id = self
            .scroll_id
            .unwrap_or_else(|| format!("{}-scroll", self.id).into());
        let nav_list = scroll_col(scroll_id, 3.0, self.items)
            .when_some(self.scroll_handle, |el, h| {
                el.track_scroll(&h).vertical_scrollbar(&h)
            });
        let (bg, border) = (tokens.sidebar_surface, tokens.border_subtle);
        side_pane(
            self.id,
            (self.width, 232.0, self.full_width),
            false,
            bg,
            border,
        )
        .role(Role::Navigation)
        .p(px(10.))
        .when_some(self.top_padding, |d, t| d.pt(px(safe_nonneg_px(t, 10.0))))
        .gap(px(8.))
        .children(self.back_link)
        .when(has_header, |el| {
            el.child(
                h_between(6.)
                    .px(px(4.))
                    .children(self.header_left)
                    .children(self.header_action.map(shrink0)),
            )
        })
        .children(self.search)
        .children(self.sub_header)
        .child(nav_list)
        .when_some(self.footer, |el, foot| {
            el.child(
                v_col(6.)
                    .flex_shrink_0()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(tokens.divider)
                    .child(foot),
            )
        })
    }
}

builder_struct! {
    /// Borderless sidebar navigation row with calm neutral active pill and tabular count.
    pub struct NavRow(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        label: impl Into<SharedString> => label: SharedString = label.into(),
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static => on_click: ClickCb = Rc::new(on_click),
    ) {
        opt_el icon;
        val selected: bool = false;
        opt_into meta: SharedString;
        priv live_dot: Option<(Option<ElementId>, NoticeTone)> = None;
        val pinned: bool = false;
        val disabled: bool = false;
        opt_el trailing;
        opt_into tooltip: SharedString;
        opt_into a11y: SharedString;
    }
}

impl NavRow {
    pub fn lucide(self, icon: LucideIcon) -> Self {
        self.icon(BrandMark::icon(icon, 15.0))
    }

    pub fn logo(self, logo: BrandLogo, dark: bool) -> Self {
        self.icon(BrandMark::logo(logo, 15.0, dark))
    }

    pub fn count(mut self, count: usize) -> Self {
        if count > 0 {
            self.meta = Some(if count > 99_999 {
                "99k+".into()
            } else {
                Format::thousands(count as u64).into()
            });
        }
        self
    }

    pub fn live_dot(mut self, tone: NoticeTone) -> Self {
        self.live_dot = Some((None, tone));
        self
    }

    pub fn live_dot_id(mut self, id: impl Into<ElementId>, tone: NoticeTone) -> Self {
        self.live_dot = Some((Some(id.into()), tone));
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let tokens = ThemeTokens::of(cx);
        let a11y = self.a11y.unwrap_or_else(|| self.label.clone());
        let inner = h_row(8.)
            .children(self.icon.map(|icon| {
                h_flex()
                    .w(px(20.))
                    .flex_shrink_0()
                    .justify_center()
                    .child(icon)
            }))
            .child(trunc(self.label).flex_1().text_size(px(12.5)).when_else(
                self.selected,
                |d| d.font_semibold(),
                |d| d.font_medium(),
            ))
            .when_some(self.live_dot, |r, (dot_id, tone)| {
                let dot = StatusPill::dot(tone, 6.5, cx);
                r.child(match dot_id {
                    Some(id) => dot.id(id).into_any_element(),
                    None => dot.into_any_element(),
                })
            })
            .when(self.pinned, |r| {
                r.child(BrandMark::icon(LucideIcon::Pin, 11.0).text_color(tokens.muted_fg))
            })
            .children(
                self.meta
                    .map(|meta| tab_trunc(meta, 88., cx).text_size(px(11.))),
            );

        let dims = (30., 8., ThemeTokens::RADIUS_ROW);
        let btn = nav_btn(
            self.id,
            dims,
            (self.selected, a11y),
            self.on_click,
            inner,
            tokens,
        )
        .disabled(self.disabled)
        .flex_1()
        .min_w_0()
        .when_some(self.tooltip, |b, tip| {
            b.tooltip(tip)
                .tooltip_placement(gpui_kit::component::Placement::Right)
        });
        h_row(2.).child(btn).children(self.trailing)
    }
}

builder_struct! {
    /// Hierarchical tree row with subtle vertical guide rails (`depth * 14px`).
    pub struct NavTreeRow(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        label: impl Into<SharedString> => label: SharedString = label.into(),
        depth: usize => depth: usize = depth,
    ) {
        priv is_dir: bool = false;
        priv expanded: bool = false;
        val selected: bool = false;
        opt_into meta: SharedString;
        priv on_click: Option<ClickCb> = None;
    }
}

impl NavTreeRow {
    pub fn directory(mut self, is_dir: bool, expanded: bool) -> Self {
        self.is_dir = is_dir;
        self.expanded = expanded;
        self
    }

    pub fn on_click(mut self, cb: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(cb));
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let tokens = ThemeTokens::of(cx);
        let icon = match (self.is_dir, self.expanded) {
            (true, true) => LucideIcon::FolderOpen,
            (true, false) => LucideIcon::Folder,
            (false, _) => LucideIcon::FileText,
        };
        let depth = self.depth.min(6);
        let guides = (0..depth).map(|i| {
            div()
                .w(px(10.))
                .h(px(26.))
                .flex_shrink_0()
                .pl(px(5.))
                .child(div().h_full().border_l_1().border_color(tokens.divider))
                .when(i + 1 == depth, |g| {
                    g.child(
                        div()
                            .absolute()
                            .left(px(5.))
                            .top_0()
                            .w(px(9.))
                            .h(px(14.))
                            .rounded_bl(px(7.))
                            .border_l_1()
                            .border_b_1()
                            .border_color(tokens.divider),
                    )
                })
        });
        let inner = h_row(5.)
            .children(guides)
            .child(BrandMark::icon(icon, 13.0).text_color(tokens.muted_fg))
            .child(
                trunc(self.label.clone())
                    .flex_1()
                    .text_xs()
                    .when(self.selected, |d| d.font_semibold()),
            )
            .children(self.meta.map(|m| tab_trunc(m, 88., cx).text_size(px(10.5))));

        let Some(cb) = self.on_click else {
            return h_row(0.)
                .id(self.id)
                .h(px(26.))
                .px(px(6.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .aria_selected(self.selected)
                .aria_label(self.label)
                .when(self.selected, |d| d.bg(tokens.nav_active_bg))
                .child(inner)
                .into_any_element();
        };
        let dims = (26., 6., ThemeTokens::RADIUS_INPUT);
        nav_btn(
            self.id,
            dims,
            (self.selected, self.label),
            cb,
            inner,
            tokens,
        )
        .w_full()
        .when(self.is_dir, |b| b.aria_expanded(self.expanded))
        .into_any_element()
    }
}

builder_struct! {
    /// Calm sphere/workbench page header with title, optional subtitle, mark/posture, and actions.
    pub struct PageHeader(title: impl Into<SharedString> => title: SharedString = title.into()) {
        opt_into subtitle, maybe_subtitle: SharedString;
        opt_el mark;
        priv posture: Option<(SharedString, PrivacyBadgeTone)> = None;
        opt_el right, maybe_right;
        flag compact;
    }
}

impl PageHeader {
    pub fn posture(mut self, label: impl Into<SharedString>, tone: PrivacyBadgeTone) -> Self {
        self.posture = Some((label.into(), tone));
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let heading = div()
            .wrap_safe()
            .when_else(self.compact, |d| d.text_sm(), |d| d.text_lg())
            .font_semibold()
            .child(self.title);
        let title_row = h_row(8.)
            .flex_wrap()
            .child(heading)
            .children(self.posture.map(|(l, t)| StatusPill::privacy(l, t, cx)));
        let left = h_flex()
            .flex_grow_min(if self.subtitle.is_some() { 224. } else { 144. })
            .when_else(
                self.subtitle.is_some(),
                |r| r.items_start(),
                |r| r.items_center(),
            )
            .gap_2()
            .children(self.mark.map(|mark| shrink0(mark).pt(px(1.))))
            .child(UiSurface::labeled_stack(title_row, self.subtitle, cx).flex_grow_min(120.));
        h_between(12.)
            .items_start()
            .flex_wrap()
            .child(left)
            .children(self.right.map(|r| UiSurface::row_wrap().gap_2().child(r)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabBarStyle {
    Segmented,
    Underline,
}

/// Unified adaptive section tabs (segmented -> compact -> dropdown menu) and horizontal scroll strip.
pub struct SectionTabs;

impl SectionTabs {
    /// A shared track for standard sections and tabs with their own menus.
    pub fn track(cx: &App) -> Div {
        let t = ThemeTokens::of(cx);
        h_flex()
            .max_w_full()
            .min_w_0()
            .p(px(3.))
            .gap(px(2.))
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(t.fg.opacity(if t.dark { 0.055 } else { 0.038 }))
    }

    pub fn tab(button: Button, active: bool, cx: &App) -> Button {
        let t = ThemeTokens::of(cx);
        button
            .ghost()
            .xsmall()
            .rounded(px(ThemeTokens::RADIUS_INPUT))
            .min_h(px(26.))
            .px(px(9.))
            .min_w_0()
            .aria_selected(active)
            .text_color(if active { t.fg } else { t.nav_muted_fg })
            .when(active, |b| {
                b.bg(if t.dark {
                    white().opacity(0.14)
                } else {
                    t.canvas
                })
                .border(px(0.5))
                .border_color(t.fg.opacity(if t.dark { 0.18 } else { 0.10 }))
                .shadow_sm()
            })
    }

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

    fn choice_buttons<T: Copy + PartialEq + 'static>(
        prefix: &'static str,
        items: &[(T, &'static str)],
        active: T,
        on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> impl Iterator<Item = Button> {
        let cb = Rc::new(on_select);
        items
            .iter()
            .copied()
            .enumerate()
            .map(move |(ix, (val, label))| {
                let cb = cb.clone();
                let id = format!("{prefix}-{ix}");
                Btn::choice(id, label, active == val, move |_, w, cx| cb(val, w, cx))
            })
    }

    pub fn segmented<T: Copy + Eq + 'static>(
        tabs: impl IntoIterator<Item = (T, impl Into<SharedString>, SharedString, Option<LucideIcon>)>,
        selected: Option<T>,
        width: Pixels,
        window: &Window,
        cx: &App,
        marker: impl Fn(&str, &str, bool) -> Option<AnyElement>,
        select: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        Self::render_adaptive(
            TabBarStyle::Segmented,
            tabs,
            selected,
            width,
            (window, cx),
            marker,
            select,
        )
    }

    /// Quiet level-2 underline tab strip (distinct visual rank below `SectionTabs::segmented`).
    pub fn underline<T: Copy + Eq + 'static>(
        tabs: impl IntoIterator<Item = (T, impl Into<SharedString>, SharedString, Option<LucideIcon>)>,
        selected: Option<T>,
        width: Pixels,
        window: &Window,
        cx: &App,
        marker: impl Fn(&str, &str, bool) -> Option<AnyElement>,
        select: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        Self::render_adaptive(
            TabBarStyle::Underline,
            tabs,
            selected,
            width,
            (window, cx),
            marker,
            select,
        )
    }

    fn render_adaptive<T: Copy + Eq + 'static>(
        bar_style: TabBarStyle,
        tabs: impl IntoIterator<Item = (T, impl Into<SharedString>, SharedString, Option<LucideIcon>)>,
        selected: Option<T>,
        width: Pixels,
        (window, cx): (&Window, &App),
        marker: impl Fn(&str, &str, bool) -> Option<AnyElement>,
        select: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let tabs: Vec<_> = tabs
            .into_iter()
            .map(|(tab, id, label, icon)| (tab, id.into(), label, icon))
            .collect();
        if tabs.is_empty() {
            return div().into_any_element();
        }
        // Button labels clip overflow. Keep the marker on the full control, outside that clip.
        let marked = |button: AnyElement, cue: Option<AnyElement>| match cue {
            Some(ring) => div()
                .relative()
                .min_w_0()
                .child(button)
                .child(ring)
                .into_any_element(),
            None => button,
        };
        let select = Rc::new(select);
        let on_tab = move |tab: T, active: bool| {
            let select = select.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                if !active {
                    select(&tab, w, cx);
                }
            }
        };
        let size = window.rem_size() * (12. / 14.);
        let mut style = window.text_style();
        style.font_weight = FontWeight::MEDIUM;
        let labels = tabs.iter().fold(px(8.), |tot, (_, _, t, _)| {
            let run = [style.to_run(t.len())];
            let line = window.text_system().shape_line(t.clone(), size, &run, None);
            tot + line.width.ceil() + px(2.)
        });
        let safe_w = px(safe_nonneg_px(f32::from(width), 0.0));
        // Keep complete names at every width. Drop the symbols before collapsing to a menu.
        let symbols = tabs.iter().filter(|t| t.3.is_some()).count() as f32;
        let icon_size = f32::from(size).clamp(12., 18.);
        let Some((show_icons, padding)) = [(true, 10.), (true, 6.), (false, 8.), (false, 6.)]
            .into_iter()
            .find(|&(icons, pad)| {
                let extra = if icons {
                    symbols * (icon_size + 6.)
                } else {
                    0.
                };
                labels + px(2. * pad * tabs.len() as f32 + extra) <= safe_w
            })
        else {
            let (id, label) = tabs.iter().find(|(tab, ..)| Some(*tab) == selected).map_or(
                ("section-menu".into(), "Sections".into()),
                |(_, id, l, _)| (id.clone(), l.clone()),
            );
            let cue = marker(&id, "Sections menu", false);
            let menu = Button::new(id.clone())
                .active(|s| s.opacity(0.88))
                .small()
                .wrap_safe()
                .accessibility_id(id)
                .accessibility_label(label.clone())
                .label(label)
                .child(BrandMark::icon(LucideIcon::ChevronsUpDown, 12.))
                .dropdown_menu(move |menu, _, _| {
                    tabs.iter().fold(menu, |menu, (tab, _, label, icon)| {
                        let active = Some(*tab) == selected;
                        menu.item(
                            PopupMenuItem::new(label.clone())
                                .when_some(icon.filter(|_| !active), |item, ic| {
                                    item.icon(BrandMark::icon(ic, 14.))
                                })
                                .checked(active)
                                .on_click(on_tab(*tab, active)),
                        )
                    })
                })
                .into_any_element();
            return marked(menu, cue);
        };
        let t = ThemeTokens::of(cx);
        let container = match bar_style {
            TabBarStyle::Segmented => Self::track(cx),
            TabBarStyle::Underline => h_flex().max_w_full().min_w_0().gap(px(4.)),
        };
        container
            .children(tabs.into_iter().map(|(tab, id, label, icon)| {
                let active = Some(tab) == selected;
                let cue = marker(&id, &label, active);
                let base = Btn::interactive(id.clone(), on_tab(tab, active));
                let button = match bar_style {
                    TabBarStyle::Segmented => Self::tab(base, active, cx).h(size + px(14.)),
                    TabBarStyle::Underline => base
                        .ghost()
                        .xsmall()
                        .h(size + px(16.))
                        .rounded_none()
                        .min_w_0()
                        .aria_selected(active)
                        .border_b_2()
                        .border_color(if active {
                            t.accent
                        } else {
                            transparent_black()
                        })
                        .text_color(if active { t.fg } else { t.nav_muted_fg }),
                };
                let button = button
                    .px(px(padding))
                    .accessibility_id(id)
                    .accessibility_label(label.clone())
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_size(size)
                            .whitespace_nowrap()
                            .when_else(
                                bar_style == TabBarStyle::Underline && active,
                                |r| r.font_semibold(),
                                |r| r.font_medium(),
                            )
                            .when_some(icon.filter(|_| show_icons), |row, icon| {
                                row.child(BrandMark::icon(icon, icon_size))
                            })
                            .child(label),
                    )
                    .into_any_element();
                marked(button, cue)
            }))
            .into_any_element()
    }

    pub fn tab_position(
        id: &'static str,
        index: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> ScrollHandle {
        let nav = window.use_keyed_state(format!("{id}-position"), cx, |_, _| {
            (ScrollHandle::new(), std::cell::Cell::new(None))
        });
        let (tabs, last) = nav.read(cx);
        let position = Some((index, window.viewport_size(), window.rem_size()));
        if last.replace(position) != position {
            tabs.scroll_to_item(index);
        }
        tabs.clone()
    }

    pub fn compact<T: Copy + PartialEq + 'static>(
        id: &'static str,
        prefix: &'static str,
        items: &[(T, &'static str)],
        active: T,
        on_select: impl Fn(T, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let index = items
            .iter()
            .position(|(item, _)| *item == active)
            .unwrap_or_default();
        Self::horizontal_scroll(
            h_row(4.)
                .id(id)
                .track_scroll(&Self::tab_position(id, index, window, cx))
                .min_h(rems(2.1))
                .py_1()
                .flex_shrink_0()
                .children(Self::choice_buttons(prefix, items, active, on_select).map(shrink0)),
        )
    }

    pub fn choices<T: Copy + PartialEq + 'static>(
        prefix: &'static str,
        items: &[(T, &'static str)],
        active: T,
        on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> Div {
        UiSurface::row_wrap()
            .gap_1()
            .children(Self::choice_buttons(prefix, items, active, on_select))
    }

    pub fn view_choices<V: 'static, T: Copy + PartialEq + 'static>(
        prefix: &'static str,
        items: &[(T, &'static str)],
        active: T,
        f: impl Fn(&mut V, T, &mut Context<V>) + 'static,
        cx: &Context<V>,
    ) -> Div {
        let weak = cx.weak_entity();
        let buttons = Self::choice_buttons(prefix, items, active, move |val, _, cx| {
            let _ = weak.update(cx, |v, cx| f(v, val, cx));
        });
        Self::track(cx).flex_wrap().children(
            buttons
                .zip(items)
                .map(|(button, (value, _))| Self::tab(button, *value == active, cx)),
        )
    }
}

builder_struct! {
    /// Collapsible right-side inspector drawer (Chat Project Rail, Details & Evidence, Review Drawer).
    pub struct InspectorDrawer(
        id: impl Into<ElementId> => id: ElementId = id.into(),
        title: impl Into<SharedString> => title: SharedString = title.into(),
    ) {
        val width: f32 = 280.0;
        val full_width: bool = false;
        priv close_action: Option<(ElementId, ClickCb)> = None;
        opt_el sub_bar;
        vec_el children, child;
    }
}

impl InspectorDrawer {
    pub fn on_close(
        mut self,
        id: impl Into<ElementId>,
        cb: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.close_action = Some((id.into(), Rc::new(cb)));
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let scroll_id: ElementId = format!("{}-scroll", self.id).into();
        let a11y_title = self.title.clone();
        let (bg, border) = (tokens.card_surface, tokens.border_subtle);
        side_pane(
            self.id,
            (self.width, 280.0, self.full_width),
            true,
            bg,
            border,
        )
        .role(Role::Complementary)
        .aria_label(a11y_title)
        .p_3()
        .gap_2()
        .child(
            h_between(4.)
                .child(UiSurface::heading_xs(self.title).min_w_0().truncate())
                .when_some(self.close_action, |r, (cid, cb)| {
                    let btn = Btn::ghost(cid, "Close", move |ev, w, cx| cb(ev, w, cx));
                    r.child(shrink0(btn))
                }),
        )
        .children(self.sub_bar)
        .child(scroll_col(scroll_id, 8.0, self.children))
    }
}
