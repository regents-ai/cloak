//! Layer 1: Shell & Navigation — 6 deep composable primitives:
//! `SidebarShell`, `NavRow`, `NavTreeRow`, `PageHeader`, `SectionTabs`, `InspectorDrawer`.

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::{BrandLogo, BrandMark, LucideIcon};
use crate::controls::{Btn, StatusPill, UiSurface};
use crate::tokens::{NoticeTone, PrivacyBadgeTone, ThemeTokens};

type ClickCb = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Calm, collapsible, stackable secondary sidebar shell.
///
/// Supports optional `← Back` breadcrumb (for pushed app-specific sidebars without 3-column
/// squeeze), branded header + right action slot, scoped `SearchInput` slot, categorized scrollable
/// sections, and a pinned hairline-separated footer for telemetry/posture widgets.
pub struct SidebarShell {
    id: ElementId,
    width_px: f32,
    top_pad_px: Option<f32>,
    full_width: bool,
    back_link: Option<AnyElement>,
    header_left: Option<AnyElement>,
    header_right: Option<AnyElement>,
    search: Option<AnyElement>,
    sub_header: Option<AnyElement>,
    scroll_id: Option<ElementId>,
    scroll_handle: Option<ScrollHandle>,
    sections: Vec<AnyElement>,
    footer: Option<AnyElement>,
}

impl SidebarShell {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            width_px: 232.0,
            top_pad_px: None,
            full_width: false,
            back_link: None,
            header_left: None,
            header_right: None,
            search: None,
            sub_header: None,
            scroll_id: None,
            scroll_handle: None,
            sections: Vec::new(),
            footer: None,
        }
    }

    pub fn width(mut self, width_px: f32) -> Self {
        self.width_px = width_px;
        self
    }

    /// Overrides top inset padding (e.g. macOS detached-window traffic-light clearance).
    pub fn top_padding(mut self, top_px: f32) -> Self {
        self.top_pad_px = Some(top_px);
        self
    }

    /// Attaches an external `ScrollHandle` (and optional custom scroll container ID) to the nav list.
    pub fn scroll_handle(mut self, id: impl Into<ElementId>, handle: ScrollHandle) -> Self {
        self.scroll_id = Some(id.into());
        self.scroll_handle = Some(handle);
        self
    }

    /// Places a custom compact banner/switcher widget directly below the search input.
    pub fn sub_header(mut self, el: impl IntoElement) -> Self {
        self.sub_header = Some(el.into_any_element());
        self
    }

    /// Expands to fill its parent (used on compact `<640px` full-screen sidebar drawers).
    pub fn full_width(mut self, full: bool) -> Self {
        self.full_width = full;
        self
    }

    /// Adds a sleek `← Back` breadcrumb at the top when a deep app pushes onto the sidebar slot.
    pub fn back_link(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self {
        let label: SharedString = label.into();
        let el = Button::new(id)
            .ghost()
            .xsmall()
            .w_full()
            .justify_start()
            .accessibility_label(format!("Back to {label}"))
            .on_click(on_click)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .text_color(cx.theme().muted_foreground)
                    .child(BrandMark::icon(LucideIcon::ChevronLeft, 13.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_medium()
                            .child(label),
                    ),
            )
            .into_any_element();
        self.back_link = Some(el);
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.header_left = Some(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .font_semibold()
                .truncate()
                .child(title.into())
                .into_any_element(),
        );
        self
    }

    pub fn header_with_mark(
        mut self,
        mark: impl IntoElement,
        title: impl Into<SharedString>,
    ) -> Self {
        self.header_left = Some(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(mark)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .child(title.into()),
                )
                .into_any_element(),
        );
        self
    }

    pub fn header_action(mut self, action: impl IntoElement) -> Self {
        self.header_right = Some(action.into_any_element());
        self
    }

    pub fn search(mut self, search: impl IntoElement) -> Self {
        self.search = Some(search.into_any_element());
        self
    }

    /// Appends a categorized group with a quiet muted label (`11px`) and tight row rhythm.
    pub fn section(
        self,
        heading: Option<&str>,
        items: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Self {
        self.section_with_action(heading, None::<AnyElement>, items, cx)
    }

    /// Appends a categorized group with an optional right-aligned utility action (e.g. `+` or filter).
    pub fn section_with_action(
        mut self,
        heading: Option<&str>,
        action: Option<impl IntoElement>,
        items: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Self {
        let mut group = v_flex().w_full().flex_shrink_0().gap(px(2.));
        if let Some(title) = heading {
            group = group.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(3.))
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(title.to_owned()),
                    )
                    .when_some(action, |row, act| {
                        row.child(div().flex_shrink_0().child(act))
                    }),
            );
        }
        for item in items {
            group = group.child(item);
        }
        self.sections.push(group.into_any_element());
        self
    }

    pub fn item(mut self, el: impl IntoElement) -> Self {
        self.sections.push(el.into_any_element());
        self
    }

    pub fn items(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.sections.extend(els);
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let has_header = self.header_left.is_some() || self.header_right.is_some();
        let scroll_id = self
            .scroll_id
            .unwrap_or_else(|| format!("{}-scroll", self.id).into());
        let mut nav_list = v_flex()
            .id(scroll_id)
            .flex_1()
            .min_h_0()
            .w_full()
            .gap(px(3.))
            .overflow_y_scroll()
            .children(self.sections);
        if let Some(handle) = self.scroll_handle {
            nav_list = nav_list.track_scroll(&handle);
        }
        v_flex()
            .id(self.id)
            .when_else(
                self.full_width,
                |d| d.flex_1().min_w_0(),
                |d| d.w(px(self.width_px)).flex_shrink_0().border_r_1(),
            )
            .h_full()
            .p(px(10.))
            .when_some(self.top_pad_px, |d, top| d.pt(px(top)))
            .gap(px(8.))
            .border_color(tokens.border_subtle)
            .bg(tokens.sidebar_surface)
            .when_some(self.back_link, |el, back| el.child(back))
            .when(has_header, |el| {
                el.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .px(px(4.))
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .when_some(self.header_left, |r, left| r.child(left))
                        .when_some(self.header_right, |r, right| {
                            r.child(div().flex_shrink_0().child(right))
                        }),
                )
            })
            .when_some(self.search, |el, s| el.child(s))
            .when_some(self.sub_header, |el, sub| el.child(sub))
            .child(nav_list)
            .when_some(self.footer, |el, foot| {
                el.child(
                    v_flex()
                        .w_full()
                        .flex_shrink_0()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(tokens.divider)
                        .gap(px(6.))
                        .child(foot),
                )
            })
    }
}

/// Borderless sidebar navigation row with calm neutral active pill, right-aligned tabular count,
/// live status dot, pin indicator, and guaranteed flex truncation.
pub struct NavRow {
    id: ElementId,
    label: SharedString,
    icon: Option<AnyElement>,
    selected: bool,
    count: Option<SharedString>,
    live_dot: Option<(Option<ElementId>, NoticeTone)>,
    pinned: bool,
    trailing: Option<AnyElement>,
    tooltip: Option<SharedString>,
    a11y: Option<SharedString>,
    on_click: ClickCb,
}

impl NavRow {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            selected: false,
            count: None,
            live_dot: None,
            pinned: false,
            trailing: None,
            tooltip: None,
            a11y: None,
            on_click: Rc::new(on_click),
        }
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    pub fn lucide(mut self, icon: LucideIcon) -> Self {
        self.icon = Some(BrandMark::icon(icon, 15.0).into_any_element());
        self
    }

    pub fn logo(mut self, logo: BrandLogo, dark: bool) -> Self {
        self.icon = Some(BrandMark::logo(logo, 15.0, dark));
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        if count > 0 {
            let formatted = if count > 99_999 {
                "99k+".to_owned()
            } else {
                crate::tokens::Format::thousands(count as u64)
            };
            self.count = Some(formatted.into());
        }
        self
    }

    pub fn meta(mut self, text: impl Into<SharedString>) -> Self {
        self.count = Some(text.into());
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

    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }

    pub fn tooltip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tip.into());
        self
    }

    pub fn a11y(mut self, label: impl Into<SharedString>) -> Self {
        self.a11y = Some(label.into());
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let tokens = ThemeTokens::of(cx);
        let a11y = self.a11y.unwrap_or_else(|| self.label.clone());
        let cb = self.on_click;
        let inner = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .when_some(self.icon, |r, ic| r.child(div().flex_shrink_0().child(ic)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .truncate()
                    .when(self.selected, |d| d.font_semibold())
                    .when(!self.selected, |d| d.font_medium())
                    .child(self.label),
            )
            .when_some(self.live_dot, |r, (dot_id, tone)| {
                let dot = StatusPill::dot(tone, 6.5, cx);
                match dot_id {
                    Some(id) => r.child(dot.id(id)),
                    None => r.child(dot),
                }
            })
            .when(self.pinned, |r| {
                r.child(BrandMark::icon(LucideIcon::Pin, 11.0).text_color(tokens.muted_fg))
            })
            .when_some(self.count, |r, meta| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(88.))
                        .truncate()
                        .text_size(px(11.))
                        .font_features(ThemeTokens::tabular_nums())
                        .text_color(tokens.muted_fg)
                        .child(meta),
                )
            });

        let mut btn = Button::new(self.id)
            .ghost()
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .px(px(8.))
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .aria_selected(self.selected)
            .accessibility_label(a11y)
            .on_click(move |ev, w, cx| cb(ev, w, cx))
            .child(inner);
        if let Some(tip) = self.tooltip {
            btn = btn.tooltip(tip);
        }
        btn = if self.selected {
            btn.bg(tokens.nav_active_bg)
                .text_color(tokens.nav_active_fg)
        } else {
            btn.text_color(tokens.nav_muted_fg)
        };

        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .child(btn)
            .when_some(self.trailing, |r, t| r.child(t))
    }
}

/// Hierarchical tree row with subtle vertical guide rails (`depth * 14px`) for folders,
/// notebooks, and nested sidebar items.
pub struct NavTreeRow {
    id: ElementId,
    label: SharedString,
    depth: usize,
    is_dir: bool,
    expanded: bool,
    selected: bool,
    meta: Option<SharedString>,
    on_click: Option<ClickCb>,
}

impl NavTreeRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, depth: usize) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            depth,
            is_dir: false,
            expanded: false,
            selected: false,
            meta: None,
            on_click: None,
        }
    }

    pub fn directory(mut self, is_dir: bool, expanded: bool) -> Self {
        self.is_dir = is_dir;
        self.expanded = expanded;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn meta(mut self, text: impl Into<SharedString>) -> Self {
        self.meta = Some(text.into());
        self
    }

    pub fn on_click(mut self, cb: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(cb));
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let tokens = ThemeTokens::of(cx);
        let icon = if self.is_dir {
            if self.expanded {
                LucideIcon::FolderOpen
            } else {
                LucideIcon::Folder
            }
        } else {
            LucideIcon::FileText
        };
        let guides = (0..self.depth.min(6)).map(|_| {
            div()
                .w(px(14.))
                .h(px(24.))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .child(div().w(px(1.)).h_full().bg(tokens.divider))
        });

        let inner = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(5.))
            .children(guides)
            .child(BrandMark::icon(icon, 13.0).text_color(tokens.muted_fg))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .truncate()
                    .when(self.selected, |d| d.font_semibold())
                    .child(self.label.clone()),
            )
            .when_some(self.meta, |r, m| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .font_features(ThemeTokens::tabular_nums())
                        .text_color(tokens.muted_fg)
                        .child(m),
                )
            });

        if let Some(cb) = self.on_click {
            let btn = Button::new(self.id)
                .ghost()
                .w_full()
                .h(px(26.))
                .px(px(6.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .aria_selected(self.selected)
                .accessibility_label(self.label)
                .on_click(move |ev, w, cx| cb(ev, w, cx))
                .child(inner);
            if self.selected {
                btn.bg(tokens.nav_active_bg)
                    .text_color(tokens.nav_active_fg)
                    .into_any_element()
            } else {
                btn.text_color(tokens.nav_muted_fg).into_any_element()
            }
        } else {
            h_flex()
                .id(self.id)
                .w_full()
                .min_w_0()
                .h(px(24.))
                .px(px(6.))
                .rounded(px(ThemeTokens::RADIUS_INPUT))
                .when(self.selected, |d| d.bg(tokens.nav_active_bg))
                .child(inner)
                .into_any_element()
        }
    }
}

/// Calm sphere/workbench page header with title, optional subtitle, optional leading mark or
/// privacy posture badge, and wrapping right-side action bar.
pub struct PageHeader {
    title: SharedString,
    subtitle: Option<SharedString>,
    mark: Option<AnyElement>,
    posture: Option<(SharedString, PrivacyBadgeTone)>,
    right: Option<AnyElement>,
    compact: bool,
}

impl PageHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            mark: None,
            posture: None,
            right: None,
            compact: false,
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

    pub fn mark(mut self, mark: impl IntoElement) -> Self {
        self.mark = Some(mark.into_any_element());
        self
    }

    pub fn posture(mut self, label: impl Into<SharedString>, tone: PrivacyBadgeTone) -> Self {
        self.posture = Some((label.into(), tone));
        self
    }

    pub fn right(mut self, el: impl IntoElement) -> Self {
        self.right = Some(el.into_any_element());
        self
    }

    pub fn maybe_right(mut self, el: Option<AnyElement>) -> Self {
        self.right = el;
        self
    }

    /// Compact section-level scale (`14px` title) instead of full-page (`18px`) scale.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn render(self, cx: &App) -> Div {
        let heading = if self.compact {
            div()
                .min_w_0()
                .max_w_full()
                .text_sm()
                .font_semibold()
                .child(self.title)
        } else {
            div()
                .min_w_0()
                .max_w_full()
                .text_lg()
                .font_semibold()
                .child(self.title)
        };
        let title_row = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(heading.text_color(cx.theme().foreground))
            .when_some(self.posture, |r, (lbl, tone)| {
                r.child(StatusPill::privacy(lbl, tone, cx))
            });
        let text_col = v_flex()
            .flex_1()
            .min_w(px(120.))
            .max_w_full()
            .gap_0p5()
            .child(title_row)
            .when_some(self.subtitle, |c, sub| c.child(UiSurface::quiet(sub, cx)));
        let left = h_flex()
            .flex_1()
            .min_w(px(120.))
            .max_w_full()
            .items_start()
            .gap_2p5()
            .when_some(self.mark, |r, m| r.child(div().flex_shrink_0().child(m)))
            .child(text_col);

        h_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .items_start()
            .justify_between()
            .flex_wrap()
            .child(left)
            .when_some(self.right, |el, right| {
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
}

/// Unified adaptive section tabs (segmented -> compact -> dropdown menu) and horizontal scroll strip.
pub struct SectionTabs;

impl SectionTabs {
    /// Keep trackpad swipes in a horizontal strip from also scrolling the enclosing page.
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

    /// Adaptive segmented control: wide segments -> tighter segments -> compact dropdown menu.
    pub fn segmented<T: Copy + Eq + 'static>(
        tabs: impl IntoIterator<Item = (T, &'static str, SharedString, Option<LucideIcon>)>,
        selected: Option<T>,
        width: Pixels,
        window: &Window,
        cx: &App,
        select: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let select = Rc::new(select);
        let tabs: Vec<_> = tabs.into_iter().collect();
        let size = window.rem_size() * (12. / 14.);
        let mut style = window.text_style();
        style.font_weight = FontWeight::SEMIBOLD;
        let labels = tabs.iter().fold(px(8.), |total, (_, _, text, _)| {
            let line = window.text_system().shape_line(
                text.clone(),
                size,
                &[style.to_run(text.len())],
                None,
            );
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
                .label(label)
                .child(BrandMark::icon(LucideIcon::ChevronsUpDown, 12.))
                .dropdown_menu(move |menu, _, _| {
                    tabs.iter().fold(menu, |menu, (tab, _, label, icon)| {
                        let tab = *tab;
                        let select = select.clone();
                        menu.item(
                            PopupMenuItem::new(label.clone())
                                .when_some(icon.filter(|_| Some(tab) != selected), |item, icon| {
                                    item.icon(BrandMark::icon(icon, 14.))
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
            .rounded(px(ThemeTokens::RADIUS_ROW))
            .bg(fg.opacity(0.055))
            .border(px(0.5))
            .border_color(fg.opacity(0.08))
            .children(tabs.into_iter().map(|(tab, id, label, _)| {
                let active = Some(tab) == selected;
                let select = select.clone();
                Button::new(id)
                    .ghost()
                    .rounded(px(ThemeTokens::RADIUS_INPUT))
                    .h(size + px(12.))
                    .px(px(padding))
                    .min_w_0()
                    .aria_selected(active)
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

    /// Single-line horizontal scrollable tab strip for narrow/compact viewports.
    pub fn compact<T: Copy + PartialEq + 'static>(
        id: &'static str,
        prefix: &'static str,
        items: &[(T, &'static str)],
        active: T,
        on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let cb = Rc::new(on_select);
        Self::horizontal_scroll(
            h_flex()
                .id(id)
                .w_full()
                .min_w_0()
                .min_h(rems(2.1))
                .py_1()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .children(items.iter().enumerate().map(move |(ix, &(val, label))| {
                    let cb_c = cb.clone();
                    div().flex_shrink_0().child(Btn::choice(
                        format!("{prefix}-{ix}"),
                        label,
                        active == val,
                        move |_, w, cx| cb_c(val, w, cx),
                    ))
                })),
        )
    }

    /// Inline wrapping choice pill strip (for filters, facets, and view modes).
    pub fn choices<T: Copy + PartialEq + 'static>(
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
                Btn::choice(
                    format!("{prefix}-{ix}"),
                    label,
                    active == val,
                    move |_, w, cx| cb_c(val, w, cx),
                )
            }))
    }

    /// View-bound wrapping choice pill strip.
    pub fn view_choices<V: 'static, T: Copy + PartialEq + 'static>(
        prefix: &'static str,
        items: &[(T, &'static str)],
        active: T,
        f: impl Fn(&mut V, T, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Div {
        let weak = cx.weak_entity();
        let f = Rc::new(f);
        Self::choices(prefix, items, active, move |val, _, cx| {
            let f = f.clone();
            let _ = weak.update(cx, |v, cx| f(v, val, cx));
        })
    }
}

/// Collapsible right-side inspector drawer (Chat Project Rail, Details & Evidence, Review Drawer).
pub struct InspectorDrawer {
    id: ElementId,
    title: SharedString,
    width_px: f32,
    full_width: bool,
    close_action: Option<(ElementId, ClickCb)>,
    header_bar: Option<AnyElement>,
    body: Vec<AnyElement>,
}

impl InspectorDrawer {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            width_px: 280.0,
            full_width: false,
            close_action: None,
            header_bar: None,
            body: Vec::new(),
        }
    }

    pub fn width(mut self, width_px: f32) -> Self {
        self.width_px = width_px;
        self
    }

    pub fn full_width(mut self, full: bool) -> Self {
        self.full_width = full;
        self
    }

    pub fn on_close(
        mut self,
        id: impl Into<ElementId>,
        cb: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.close_action = Some((id.into(), Rc::new(cb)));
        self
    }

    pub fn sub_bar(mut self, el: impl IntoElement) -> Self {
        self.header_bar = Some(el.into_any_element());
        self
    }

    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.body.push(el.into_any_element());
        self
    }

    pub fn children(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.body.extend(els);
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let scroll_id = format!("{}-scroll", self.id);
        v_flex()
            .id(self.id)
            .when_else(
                self.full_width,
                |d| d.flex_1().min_w_0(),
                |d| d.w(px(self.width_px)).flex_shrink_0().border_l_1(),
            )
            .h_full()
            .p_3()
            .gap_2()
            .border_color(tokens.border_subtle)
            .bg(tokens.card_surface)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(UiSurface::heading_xs(self.title))
                    .when_some(self.close_action, |r, (cid, cb)| {
                        r.child(Btn::ghost(cid, "Close", move |ev, w, cx| cb(ev, w, cx)))
                    }),
            )
            .when_some(self.header_bar, |el, bar| el.child(bar))
            .child(
                v_flex()
                    .id(scroll_id)
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .overflow_y_scroll()
                    .children(self.body),
            )
    }
}
