//! Layer 2: 5 Full-Page Workbench Templates covering ~85% of all 47 Cloak integrations:
//! `CatalogWorkbench`, `FormPageBuilder`, `LedgerWorkbench`, `VaultWorkbench`, `StreamWorkbench`,
//! plus responsive `GalleryGrid`.

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, input::InputState, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::controls::{
    Btn, EmptyState, MeterCard, MetricItem, MetricStrip, PostureBanner, ProgressRow, Row,
    SearchInput, ToggleRow, UiSurface,
};
use crate::tokens::NoticeTone;
use crate::tokens::ThemeTokens;

/// Responsive auto-column card grid (fits whole columns; partial final row keeps equal tracks).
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

type ExtraClearCb = Rc<dyn Fn(&mut Window, &mut App)>;

/// `CatalogWorkbench`: searchable, filterable catalog / gallery template (`Local Models`,
/// `Cloud Providers`, `MCP Hub`, `Regents Apps`, `Recipes`, `Websites`).
#[derive(IntoElement)]
pub struct CatalogWorkbench {
    ids: [&'static str; 4],
    copy: [&'static str; 4],
    generation: u64,
    heading: Option<(String, Option<usize>)>,
    trailing_note: Option<&'static str>,
    extra: Option<(Stateful<Div>, bool, ExtraClearCb)>,
    card_width: (f32, f32, f32),
    cards: Vec<(String, Stateful<Div>)>,
}

impl CatalogWorkbench {
    /// `ids`: `[filter_id, grid_id, empty_id, clear_id]`,
    /// `copy`: `[placeholder, clear_label, empty_title, empty_detail]`.
    pub fn new(
        ids: [&'static str; 4],
        copy: [&'static str; 4],
        generation: u64,
        card_width: (f32, f32, f32),
        cards: Vec<(String, Stateful<Div>)>,
    ) -> Self {
        Self {
            ids,
            copy,
            generation,
            heading: None,
            trailing_note: None,
            extra: None,
            card_width,
            cards,
        }
    }

    pub fn heading(mut self, title: impl Into<String>, total: Option<usize>) -> Self {
        self.heading = Some((title.into(), total));
        self
    }

    pub fn trailing(mut self, note: &'static str) -> Self {
        self.trailing_note = Some(note);
        self
    }

    pub fn filter_bar(
        mut self,
        bar: Stateful<Div>,
        active: bool,
        on_clear: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.extra = Some((bar, active, Rc::new(on_clear)));
        self
    }
}

impl RenderOnce for CatalogWorkbench {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let [filter_id, grid_id, empty_id, clear_id] = self.ids;
        let [placeholder, clear_label, empty_title, empty_detail] = self.copy;
        let (filter, search) =
            SearchInput::keyed(filter_id, placeholder, self.generation, window, cx);
        let query = filter.read(cx).value().trim().to_lowercase();
        let cards: Vec<_> = self
            .cards
            .into_iter()
            .filter_map(|(haystack, card)| {
                (query.is_empty() || haystack.to_lowercase().contains(&query)).then_some(card)
            })
            .collect();
        let filtered = self.extra.as_ref().is_some_and(|e| e.1) || !query.is_empty();
        let top = match (self.heading, self.trailing_note) {
            (Some((h, total)), note) => {
                let title = match total {
                    Some(t) if filtered => format!("{h} · {} of {t}", cards.len()),
                    Some(_) => format!("{h} · {}", cards.len()),
                    None => h,
                };
                let left = v_flex()
                    .flex_1()
                    .min_w(px(120.))
                    .max_w_full()
                    .gap_0p5()
                    .child(UiSurface::heading_sm(title))
                    .when_some(note, |col, n| {
                        col.child(UiSurface::quiet(n, cx).min_w_0().max_w_full())
                    });
                UiSurface::bar()
                    .justify_between()
                    .items_start()
                    .child(left)
                    .child(search)
            }
            (None, Some(note)) => UiSurface::bar()
                .justify_between()
                .child(search)
                .child(UiSurface::quiet(note, cx).min_w_0().max_w_full()),
            (None, None) => UiSurface::bar().justify_end().child(search),
        };
        let mk_clear = |f: Entity<InputState>, cb: Option<ExtraClearCb>| {
            Btn::ghost(clear_id, clear_label, move |_, w, cx| {
                f.update(cx, |s, cx| s.set_value("", w, cx));
                if let Some(cb) = cb.as_ref() {
                    cb(w, cx);
                }
            })
        };
        let has_extra = self.extra.is_some();
        let (extra_bar, extra_cb) = match self.extra {
            Some((bar, _, cb)) => (
                Some(bar.when(filtered, |r| {
                    r.child(mk_clear(filter.clone(), Some(cb.clone())))
                })),
                Some(cb),
            ),
            None => (None, None),
        };
        let body: AnyElement = if cards.is_empty() {
            let clear =
                (filtered && !has_extra).then(|| mk_clear(filter, extra_cb).into_any_element());
            EmptyState::new(empty_id, empty_title, empty_detail)
                .maybe_action(clear)
                .render(cx)
                .into_any_element()
        } else {
            let (min, max, gap) = self.card_width;
            GalleryGrid {
                id: grid_id,
                min,
                max,
                gap,
                cards,
            }
            .into_any_element()
        };
        UiSurface::col()
            .gap(px(10.))
            .child(top)
            .when_some(extra_bar, |el, b| el.child(b))
            .child(body)
    }
}

struct OpenSection {
    id: ElementId,
    title: Option<SharedString>,
    subtitle: Option<SharedString>,
    active_badge: bool,
    empty_msg: Option<SharedString>,
    rows: Vec<AnyElement>,
}

/// `FormPageBuilder`: declarative flat zero-nesting section & grouped-row builder promoted from
/// Settings (`Settings`, `Local`, `Apps Rules`, `Cloud Provider Config`, `Private Policy`).
pub struct FormPageBuilder {
    id: ElementId,
    gap_px: f32,
    items: Vec<AnyElement>,
    cur: Option<OpenSection>,
}

impl FormPageBuilder {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            gap_px: 14.0,
            items: Vec::new(),
            cur: None,
        }
    }

    pub fn gap(mut self, gap_px: f32) -> Self {
        self.gap_px = gap_px;
        self
    }

    /// Starts a titled grouped section (automatically flushes any prior open section).
    pub fn section(
        mut self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        cx: &App,
    ) -> Self {
        self.flush(cx);
        self.cur = Some(OpenSection {
            id: id.into(),
            title: Some(title.into()),
            subtitle: None,
            active_badge: false,
            empty_msg: None,
            rows: Vec::new(),
        });
        self
    }

    /// Starts a titled grouped section with subtitle.
    pub fn section_sub(
        mut self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        cx: &App,
    ) -> Self {
        self.flush(cx);
        self.cur = Some(OpenSection {
            id: id.into(),
            title: Some(title.into()),
            subtitle: Some(sub.into()),
            active_badge: false,
            empty_msg: None,
            rows: Vec::new(),
        });
        self
    }

    /// Starts a headerless grouped container.
    pub fn bare_section(mut self, id: impl Into<ElementId>, cx: &App) -> Self {
        self.flush(cx);
        self.cur = Some(OpenSection {
            id: id.into(),
            title: None,
            subtitle: None,
            active_badge: false,
            empty_msg: None,
            rows: Vec::new(),
        });
        self
    }

    /// Marks the active section with a quiet `"— Active"` suffix.
    pub fn mark_active(mut self, active: bool) -> Self {
        if let Some(sec) = self.cur.as_mut() {
            sec.active_badge = active;
        }
        self
    }

    /// Fallback quiet message rendered inside the section group when 0 rows were pushed.
    pub fn empty_fallback(mut self, msg: impl Into<SharedString>) -> Self {
        if let Some(sec) = self.cur.as_mut() {
            sec.empty_msg = Some(msg.into());
        }
        self
    }

    pub fn row(mut self, el: impl IntoElement) -> Self {
        if let Some(sec) = self.cur.as_mut() {
            sec.rows.push(el.into_any_element());
        } else {
            self.items.push(el.into_any_element());
        }
        self
    }

    pub fn rows(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        if let Some(sec) = self.cur.as_mut() {
            sec.rows.extend(els);
        } else {
            self.items.extend(els);
        }
        self
    }

    /// Appends a key-value row into the current section.
    pub fn kv(
        self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        val: impl Into<SharedString>,
        cx: &App,
    ) -> Self {
        self.row(Row::kv_sub(title, sub, val, cx))
    }

    /// Appends a labeled row with custom trailing element into the current section.
    pub fn sub(
        self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        right: impl IntoElement,
        cx: &App,
    ) -> Self {
        self.row(Row::sub(title, sub, right, cx))
    }

    /// Appends an action-button row into the current section.
    pub fn action(
        self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self {
        self.row(Row::action(title, sub, action, on_click, cx))
    }

    /// Appends a view-bound action-button row into the current section.
    pub fn view_action<V: 'static>(
        self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Self {
        self.row(Row::view_action(title, sub, action, f, cx))
    }

    /// Appends a view-bound switch row into the current section.
    pub fn view_switch<V: 'static>(
        self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        spec: (impl Into<ElementId>, bool, bool),
        f: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Self {
        self.row(Row::view_switch(title, sub, spec, f, cx))
    }

    /// Appends a compact icon+switch [`ToggleRow`] into the current section.
    pub fn toggle_row(self, row: ToggleRow, cx: &App) -> Self {
        self.row(row.render(cx))
    }

    /// Appends a circular-ring [`ProgressRow`] into the current section.
    pub fn progress_row(self, row: ProgressRow, cx: &App) -> Self {
        self.row(row.render(cx))
    }

    /// Flushes any open section and appends a [`PostureBanner`].
    pub fn banner(
        self,
        tone: NoticeTone,
        title: impl Into<SharedString>,
        body: Option<SharedString>,
        cx: &App,
    ) -> Self {
        let b = PostureBanner::new(tone, title).maybe_body(body).render(cx);
        self.standalone(b, cx)
    }

    /// Flushes any open section and appends a [`MetricStrip`] of [`MetricItem`]s.
    pub fn metrics(self, items: impl IntoIterator<Item = MetricItem>, cx: &App) -> Self {
        let strip = MetricStrip::render(items, cx);
        self.standalone(strip, cx)
    }

    /// Flushes any open section and appends a linear [`MeterCard`].
    pub fn meter_linear(
        self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        pct: u64,
        summary: (impl Into<SharedString>, Option<SharedString>),
        tone: NoticeTone,
        cx: &App,
    ) -> Self {
        let card = MeterCard::linear(id, title, pct, summary.0, summary.1, tone, cx);
        self.standalone(card, cx)
    }

    /// Conditional builder helper so form pages never break out of the flat chain.
    pub fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }

    /// Optional builder helper so form pages never break out of the flat chain.
    pub fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }

    /// Flushes any open section and appends a standalone element (banner, metric strip, etc.).
    pub fn standalone(mut self, el: impl IntoElement, cx: &App) -> Self {
        self.flush(cx);
        self.items.push(el.into_any_element());
        self
    }

    /// Convenience helper for a headerless group with an empty fallback.
    pub fn rows_or_empty(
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

    /// Convenience helper for a key-value grouped container (`(title, subtitle, value)` tuples).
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
        UiSurface::group_rows(
            id,
            rows.into_iter().map(|(k, s, v)| Row::kv_sub(k, s, v, cx)),
            cx,
        )
    }

    /// Convenience helper for a titled key-value section.
    pub fn kv_section<K, S, V>(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        rows: impl IntoIterator<Item = (K, S, V)>,
        cx: &App,
    ) -> Div
    where
        K: Into<SharedString>,
        S: Into<SharedString>,
        V: Into<SharedString>,
    {
        Self::group_section(
            id,
            title,
            subtitle,
            rows.into_iter().map(|(k, s, v)| Row::kv_sub(k, s, v, cx)),
            None,
            cx,
        )
    }

    /// Convenience helper for one-shot titled section group (`action_group` / `section_kv`).
    pub fn group_section(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        rows: impl IntoIterator<Item = AnyElement>,
        empty_msg: Option<SharedString>,
        cx: &App,
    ) -> Div {
        let rows: Vec<AnyElement> = rows.into_iter().collect();
        let grp = if rows.is_empty() {
            if let Some(msg) = empty_msg {
                EmptyState::quiet_group(id, msg, cx)
            } else {
                UiSurface::group_box(id, cx)
            }
        } else {
            UiSurface::group_rows(id, rows, cx)
        };
        UiSurface::col()
            .child(UiSurface::section_header(title, subtitle, cx))
            .child(grp)
    }

    fn flush(&mut self, cx: &App) {
        let Some(sec) = self.cur.take() else { return };
        let grp = if sec.rows.is_empty() {
            if let Some(msg) = sec.empty_msg {
                EmptyState::quiet_group(sec.id, msg, cx)
            } else {
                UiSurface::group_box(sec.id, cx)
            }
        } else {
            UiSurface::group_rows(sec.id, sec.rows, cx)
        };
        let body: AnyElement = match sec.title {
            None => grp.into_any_element(),
            Some(title) => {
                let head = h_flex()
                    .gap(px(6.))
                    .px(px(2.))
                    .text_size(px(13.))
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(title)
                    .when(sec.active_badge, |el| {
                        el.child(UiSurface::quiet("— Active", cx))
                    });
                v_flex()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .child(head)
                    .when_some(sec.subtitle, |el, sub| {
                        el.child(UiSurface::quiet(sub, cx).px(px(2.)))
                    })
                    .child(grp)
                    .into_any_element()
            }
        };
        self.items.push(body);
    }

    pub fn finish(mut self, cx: &App) -> Stateful<Div> {
        self.flush(cx);
        v_flex()
            .id(self.id)
            .w_full()
            .min_w_0()
            .gap(px(self.gap_px))
            .children(self.items)
    }

    pub fn finish_scroll(mut self, cx: &App) -> Stateful<Div> {
        self.flush(cx);
        UiSurface::scroll_pane(self.id)
            .gap(px(self.gap_px))
            .children(self.items)
    }
}

/// `LedgerWorkbench`: responsive sidebar/compact-tab ledger workbench (`Work`, `Regents`,
/// `Apps Live Activity / Agent Home`, `Cloud Activity`).
pub struct LedgerWorkbench {
    shell_id: ElementId,
    main_id: ElementId,
    compact: bool,
    sidebar: Option<AnyElement>,
    compact_bar: Option<AnyElement>,
    header: Option<AnyElement>,
    notices: Vec<AnyElement>,
    metrics: Option<AnyElement>,
    toolbar: Option<AnyElement>,
    body: Vec<AnyElement>,
    footer: Option<AnyElement>,
}

impl LedgerWorkbench {
    pub fn new(
        shell_id: impl Into<ElementId>,
        main_id: impl Into<ElementId>,
        compact: bool,
    ) -> Self {
        Self {
            shell_id: shell_id.into(),
            main_id: main_id.into(),
            compact,
            sidebar: None,
            compact_bar: None,
            header: None,
            notices: Vec::new(),
            metrics: None,
            toolbar: None,
            body: Vec::new(),
            footer: None,
        }
    }

    pub fn sidebar(mut self, sidebar: impl IntoElement) -> Self {
        self.sidebar = Some(sidebar.into_any_element());
        self
    }

    pub fn compact_bar(mut self, bar: impl IntoElement) -> Self {
        self.compact_bar = Some(bar.into_any_element());
        self
    }

    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    pub fn notice(mut self, el: impl IntoElement) -> Self {
        self.notices.push(el.into_any_element());
        self
    }

    pub fn notices(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.notices.extend(els);
        self
    }

    pub fn metrics(mut self, strip: impl IntoElement) -> Self {
        self.metrics = Some(strip.into_any_element());
        self
    }

    pub fn toolbar(mut self, bar: impl IntoElement) -> Self {
        self.toolbar = Some(bar.into_any_element());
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

    pub fn footer(mut self, el: impl IntoElement) -> Self {
        self.footer = Some(el.into_any_element());
        self
    }

    pub fn render(self) -> Stateful<Div> {
        let main = v_flex()
            .id(self.main_id)
            .flex_1()
            .min_w_0()
            .h_full()
            .when_else(self.compact, |el| el.p_2().gap_2(), |el| el.p_4().gap_3())
            .overflow_y_scroll()
            .when(self.compact, |c| {
                c.when_some(self.compact_bar, |c, bar| c.child(bar))
            })
            .when_some(self.header, |c, h| c.child(h))
            .children(self.notices)
            .when_some(self.metrics, |c, m| c.child(m))
            .when_some(self.toolbar, |c, t| c.child(t))
            .children(self.body)
            .when_some(self.footer, |c, f| c.child(f));

        h_flex()
            .id(self.shell_id)
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when(!self.compact, |row| row.children(self.sidebar))
            .child(main)
    }
}

/// `VaultWorkbench`: self-custody & privacy-rail workbench with persistent toolbar/posture
/// header, optional left rail sidebar, balance/asset sections, and modal clear-sign slot.
pub struct VaultWorkbench {
    shell_id: ElementId,
    main_id: ElementId,
    compact: bool,
    sidebar: Option<AnyElement>,
    top_toolbar: Option<AnyElement>,
    notices: Vec<AnyElement>,
    body: Vec<AnyElement>,
    modal: Option<AnyElement>,
}

impl VaultWorkbench {
    pub fn new(
        shell_id: impl Into<ElementId>,
        main_id: impl Into<ElementId>,
        compact: bool,
    ) -> Self {
        Self {
            shell_id: shell_id.into(),
            main_id: main_id.into(),
            compact,
            sidebar: None,
            top_toolbar: None,
            notices: Vec::new(),
            body: Vec::new(),
            modal: None,
        }
    }

    pub fn sidebar(mut self, sidebar: impl IntoElement) -> Self {
        self.sidebar = Some(sidebar.into_any_element());
        self
    }

    pub fn top_toolbar(mut self, bar: impl IntoElement) -> Self {
        self.top_toolbar = Some(bar.into_any_element());
        self
    }

    pub fn notices(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.notices.extend(els);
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

    pub fn modal(mut self, el: impl IntoElement) -> Self {
        self.modal = Some(el.into_any_element());
        self
    }

    pub fn render(self) -> Stateful<Div> {
        let pane = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when_some(self.top_toolbar, |c, bar| c.child(bar))
            .child(
                v_flex()
                    .id(self.main_id)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .min_w_0()
                    .when_else(self.compact, |el| el.p_2().gap_2(), |el| el.p_4().gap_3())
                    .overflow_y_scroll()
                    .children(self.notices)
                    .when_some(self.modal, |c, m| c.child(m))
                    .children(self.body),
            );
        h_flex()
            .id(self.shell_id)
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when(!self.compact, |row| row.children(self.sidebar))
            .child(pane)
    }
}

/// `StreamWorkbench`: 3-pane conversation / notebook Q&A workbench with optional collapsible
/// left `SidebarShell`, main stream header + body + sticky composer, and optional right
/// `InspectorDrawer`.
pub struct StreamWorkbench {
    id: ElementId,
    left_sidebar: Option<AnyElement>,
    right_drawer: Option<AnyElement>,
    header: Option<AnyElement>,
    notices: Vec<AnyElement>,
    stream_body: Option<AnyElement>,
    composer: Option<AnyElement>,
}

impl StreamWorkbench {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            left_sidebar: None,
            right_drawer: None,
            header: None,
            notices: Vec::new(),
            stream_body: None,
            composer: None,
        }
    }

    pub fn left_sidebar(mut self, el: Option<AnyElement>) -> Self {
        self.left_sidebar = el;
        self
    }

    pub fn right_drawer(mut self, el: Option<AnyElement>) -> Self {
        self.right_drawer = el;
        self
    }

    pub fn header(mut self, el: impl IntoElement) -> Self {
        self.header = Some(el.into_any_element());
        self
    }

    pub fn notices(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.notices.extend(els);
        self
    }

    pub fn stream_body(mut self, el: impl IntoElement) -> Self {
        self.stream_body = Some(el.into_any_element());
        self
    }

    pub fn composer(mut self, el: impl IntoElement) -> Self {
        self.composer = Some(el.into_any_element());
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tokens = ThemeTokens::of(cx);
        let center = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(tokens.canvas)
            .when_some(self.header, |c, h| c.child(h))
            .children(self.notices)
            .when_some(self.stream_body, |c, body| {
                c.child(div().flex_1().min_h_0().w_full().min_w_0().child(body))
            })
            .when_some(self.composer, |c, comp| {
                c.child(div().w_full().min_w_0().flex_shrink_0().child(comp))
            });

        h_flex()
            .id(self.id)
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when_some(self.left_sidebar, |r, s| r.child(s))
            .child(center)
            .when_some(self.right_drawer, |r, d| r.child(d))
    }
}
