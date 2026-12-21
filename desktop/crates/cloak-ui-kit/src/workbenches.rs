//! Layer 2: 5 Full-Page Workbench Templates covering ~85% of all 47 Cloak integrations:
//! `CatalogWorkbench`, `FormPageBuilder`, `LedgerWorkbench`, `VaultWorkbench`, `StreamWorkbench`,
//! plus responsive `GalleryGrid`.

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{h_flex, input::InputState, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::controls::{
    Btn, CraftLayoutExt as _, EmptyState, MeterCard, MetricItem, MetricStrip, PostureBanner,
    ProgressRow, Row, SearchInput, ToggleRow, UiSurface, h_row, v_col,
};
use crate::tokens::{Format, NoticeTone, ThemeTokens, safe_nonneg_px, safe_px};

fn split_shell(
    shell_id: ElementId,
    compact: bool,
    sidebar: Option<AnyElement>,
    main: impl IntoElement,
) -> Stateful<Div> {
    h_flex()
        .id(shell_id)
        .size_full()
        .min_w_0()
        .overflow_hidden()
        .when(!compact, |row| row.children(sidebar))
        .child(main)
}

fn compact_scroll(main_id: ElementId, compact: bool) -> Stateful<Div> {
    v_col(0.)
        .id(main_id)
        .flex_1()
        .min_h_0()
        .when_else(compact, |el| el.p_2().gap_2(), |el| el.p_4().gap_3())
        .overflow_y_scroll()
}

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
        let min = safe_px(self.min, 240.0);
        let max = safe_px(self.max, min).max(min);
        let gap = safe_nonneg_px(self.gap, 10.0);
        let columns = window.use_keyed_state(self.id, cx, |_, _| 0u16);
        let count = *columns.read(cx);
        let grid = div()
            .id(self.id)
            .w_full()
            .min_w_0()
            .gap(px(gap))
            .when_else(
                count == 0,
                |g| g.flex().flex_wrap(),
                |g| g.grid().grid_cols(count),
            )
            .children(self.cards.into_iter().map(|card| {
                card.min_w_0()
                    .max_w(px(max))
                    .when(count == 0, |tile| tile.w(px(min)).flex_grow(1.))
            }));
        div()
            .w_full()
            .min_w_0()
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(width) = bounds
                    .first()
                    .map(|b| f32::from(b.size.width))
                    .filter(|w| w.is_finite())
                else {
                    return;
                };
                let next = ((width + gap) / (min + gap)).clamp(1., 16.) as u16;
                if count != next {
                    columns.update(cx, |v, _| *v = next);
                    // GPUI ignores redraw requests made during prepaint.
                    window.on_next_frame(|w, _| w.refresh());
                }
            })
            .child(grid)
    }
}

type ExtraClearCb = Rc<dyn Fn(&mut Window, &mut App)>;

builder_struct! {
    /// `CatalogWorkbench`: searchable, filterable catalog / gallery template.
    #[derive(IntoElement)]
    pub struct CatalogWorkbench(
        ids: [&'static str; 4] => ids: [&'static str; 4] = ids,
        copy: [&'static str; 4] => copy: [&'static str; 4] = copy,
        generation: u64 => generation: u64 = generation,
        card_width: (f32, f32, f32) => card_width: (f32, f32, f32) = card_width,
        cards: Vec<(String, Stateful<Div>)> => cards: Vec<(String, Stateful<Div>)> = cards,
    ) {
        priv heading: Option<(String, Option<usize>)> = None;
        opt trailing: &'static str;
        priv extra: Option<(Stateful<Div>, bool, ExtraClearCb)> = None;
    }
}

impl CatalogWorkbench {
    pub fn heading(mut self, title: impl Into<String>, total: Option<usize>) -> Self {
        self.heading = Some((title.into(), total));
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
            .filter(|(hay, _)| query.is_empty() || hay.to_lowercase().contains(&query))
            .map(|(_, card)| card)
            .collect();
        let filtered = self.extra.as_ref().is_some_and(|e| e.1) || !query.is_empty();
        let top = match (self.heading, self.trailing) {
            (Some((h, total)), note) => {
                let shown = Format::thousands(cards.len() as u64);
                let title = match total {
                    Some(t) if filtered => {
                        format!("{h} · {shown} of {}", Format::thousands(t as u64))
                    }
                    Some(_) => format!("{h} · {shown}"),
                    None => h,
                };
                let head = UiSurface::heading_sm(title).font_features(ThemeTokens::tabular_nums());
                let left =
                    UiSurface::labeled_stack(head, note.map(Into::into), cx).flex_grow_min(120.);
                UiSurface::bar()
                    .justify_between()
                    .items_start()
                    .child(left)
                    .child(search)
            }
            (None, Some(note)) => UiSurface::bar()
                .justify_between()
                .child(search)
                .child(UiSurface::quiet_wrap(note, cx)),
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
        let extra_bar = self.extra.map(|(bar, _, cb)| {
            bar.when(filtered, |r| r.child(mk_clear(filter.clone(), Some(cb))))
        });
        let body: AnyElement = if cards.is_empty() {
            let clear = (filtered && extra_bar.is_none())
                .then(|| mk_clear(filter, None).into_any_element());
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
        v_col(10.)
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

builder_struct! {
    /// `FormPageBuilder`: declarative flat zero-nesting section & grouped-row builder.
    pub struct FormPageBuilder(id: impl Into<ElementId> => id: ElementId = id.into()) {
        val gap: f32 = 14.0;
        priv items: Vec<AnyElement> = Vec::new();
        priv cur: Option<OpenSection> = None;
    }
}

macro_rules! delegate_form_rows {
    (
        $( $fn:ident $(<$v:ident>)? ( $($arg:ident : $ty:ty),* ; $cx:ident : $cxty:ty ) => $row:ident; )*
    ) => {
        $(
            pub fn $fn $(<$v: 'static>)? (
                self,
                title: impl Into<SharedString>,
                sub: impl Into<SharedString>,
                $( $arg: $ty, )*
                $cx: $cxty,
            ) -> Self {
                self.row(Row::$row(title, sub, $( $arg, )* $cx))
            }
        )*
    };
}

impl FormPageBuilder {
    fn start_section(
        mut self,
        id: impl Into<ElementId>,
        title: Option<SharedString>,
        subtitle: Option<SharedString>,
        cx: &App,
    ) -> Self {
        self.flush(cx);
        let (id, active_badge, empty_msg, rows) = (id.into(), false, None, Vec::new());
        self.cur = Some(OpenSection {
            id,
            title,
            subtitle,
            active_badge,
            empty_msg,
            rows,
        });
        self
    }

    fn group_container(
        id: impl Into<ElementId>,
        rows: Vec<AnyElement>,
        empty_msg: Option<SharedString>,
        cx: &App,
    ) -> Stateful<Div> {
        match (rows.is_empty(), empty_msg) {
            (true, Some(msg)) => EmptyState::quiet_group(id, msg, cx),
            (true, None) => UiSurface::group_box(id, cx),
            (false, _) => UiSurface::group_rows(id, rows, cx),
        }
    }

    fn map_kv<K: Into<SharedString>, S: Into<SharedString>, V: Into<SharedString>>(
        rows: impl IntoIterator<Item = (K, S, V)>,
        cx: &App,
    ) -> Vec<AnyElement> {
        rows.into_iter()
            .map(|(k, s, v)| Row::kv_sub(k, s, v, cx))
            .collect()
    }

    pub fn section(
        self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        cx: &App,
    ) -> Self {
        self.start_section(id, Some(title.into()), None, cx)
    }

    pub fn section_sub(
        self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        cx: &App,
    ) -> Self {
        self.start_section(id, Some(title.into()), Some(sub.into()), cx)
    }

    pub fn bare_section(self, id: impl Into<ElementId>, cx: &App) -> Self {
        self.start_section(id, None, None, cx)
    }

    pub fn mark_active(mut self, active: bool) -> Self {
        if let Some(sec) = self.cur.as_mut() {
            sec.active_badge = active;
        }
        self
    }

    pub fn empty_fallback(mut self, msg: impl Into<SharedString>) -> Self {
        if let Some(sec) = self.cur.as_mut() {
            sec.empty_msg = Some(msg.into());
        }
        self
    }

    fn target(&mut self) -> &mut Vec<AnyElement> {
        self.cur.as_mut().map_or(&mut self.items, |s| &mut s.rows)
    }

    pub fn row(mut self, el: impl IntoElement) -> Self {
        self.target().push(el.into_any_element());
        self
    }

    pub fn rows(mut self, els: impl IntoIterator<Item = AnyElement>) -> Self {
        self.target().extend(els);
        self
    }

    delegate_form_rows! {
        kv(val: impl Into<SharedString>; cx: &App) => kv_sub;
        sub(right: impl IntoElement; cx: &App) => sub;
        action(action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
               on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static; cx: &App) => action;
        view_action<V>(action: (impl Into<ElementId>, impl Into<SharedString>, Btn, bool),
                       f: impl Fn(&mut V, &mut Context<V>) + 'static; cx: &mut Context<V>)
            => view_action;
        view_switch<V>(spec: (impl Into<ElementId>, bool, bool),
                       f: impl Fn(&mut V, bool, &mut Context<V>) + 'static; cx: &mut Context<V>)
            => view_switch;
    }

    pub fn toggle_row(self, row: ToggleRow, cx: &App) -> Self {
        self.row(row.render(cx))
    }

    pub fn progress_row(self, row: ProgressRow, cx: &App) -> Self {
        self.row(row.render(cx))
    }

    pub fn banner(
        self,
        tone: NoticeTone,
        title: impl Into<SharedString>,
        body: Option<SharedString>,
        cx: &App,
    ) -> Self {
        let el = PostureBanner::new(tone, title).maybe_body(body).render(cx);
        self.standalone(el, cx)
    }

    pub fn metrics(self, items: impl IntoIterator<Item = MetricItem>, cx: &App) -> Self {
        self.standalone(MetricStrip::render(items, cx), cx)
    }

    pub fn meter_linear(
        self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        pct: u64,
        summary: (impl Into<SharedString>, Option<SharedString>),
        tone: NoticeTone,
        cx: &App,
    ) -> Self {
        let el = MeterCard::linear(id, title, pct, summary.0, summary.1, tone, cx);
        self.standalone(el, cx)
    }

    pub fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }

    pub fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        if let Some(v) = opt { f(self, v) } else { self }
    }

    pub fn standalone(mut self, el: impl IntoElement, cx: &App) -> Self {
        self.flush(cx);
        self.items.push(el.into_any_element());
        self
    }

    pub fn rows_or_empty(
        id: impl Into<ElementId>,
        empty_msg: impl Into<SharedString>,
        rows: Vec<AnyElement>,
        cx: &App,
    ) -> Stateful<Div> {
        Self::group_container(id, rows, Some(empty_msg.into()), cx)
    }

    pub fn kv_group<K: Into<SharedString>, S: Into<SharedString>, V: Into<SharedString>>(
        id: impl Into<ElementId>,
        rows: impl IntoIterator<Item = (K, S, V)>,
        cx: &App,
    ) -> Stateful<Div> {
        UiSurface::group_rows(id, Self::map_kv(rows, cx), cx)
    }

    pub fn kv_section<K: Into<SharedString>, S: Into<SharedString>, V: Into<SharedString>>(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        rows: impl IntoIterator<Item = (K, S, V)>,
        cx: &App,
    ) -> Div {
        Self::group_section(id, title, subtitle, Self::map_kv(rows, cx), None, cx)
    }

    pub fn group_section(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        rows: impl IntoIterator<Item = AnyElement>,
        empty_msg: Option<SharedString>,
        cx: &App,
    ) -> Div {
        let rows: Vec<_> = rows.into_iter().collect();
        UiSurface::col()
            .child(UiSurface::section_header(title, subtitle, cx))
            .child(Self::group_container(id, rows, empty_msg, cx))
    }

    fn flush(&mut self, cx: &App) {
        let Some(sec) = self.cur.take() else { return };
        let grp = Self::group_container(sec.id, sec.rows, sec.empty_msg, cx);
        let body = match sec.title {
            None => grp.into_any_element(),
            Some(title) => {
                let head = h_row(6.)
                    .flex_wrap()
                    .text_size(px(13.))
                    .font_semibold()
                    .child(title)
                    .when(sec.active_badge, |el| {
                        el.child(UiSurface::quiet("— Active", cx))
                    });
                v_col(6.)
                    .flex_shrink_0()
                    .child(UiSurface::labeled_stack(head, sec.subtitle, cx).px(px(2.)))
                    .child(grp)
                    .into_any_element()
            }
        };
        self.items.push(body);
    }

    pub fn finish(mut self, cx: &App) -> Stateful<Div> {
        self.flush(cx);
        v_col(safe_nonneg_px(self.gap, 14.0))
            .id(self.id)
            .children(self.items)
    }

    pub fn finish_scroll(self, cx: &App) -> Stateful<Div> {
        self.finish(cx).size_full().p_4().overflow_y_scroll()
    }
}

builder_struct! {
    /// `LedgerWorkbench`: responsive sidebar/compact-tab ledger workbench.
    pub struct LedgerWorkbench(
        shell_id: impl Into<ElementId> => shell_id: ElementId = shell_id.into(),
        main_id: impl Into<ElementId> => main_id: ElementId = main_id.into(),
        compact: bool => compact: bool = compact,
    ) {
        opt_el sidebar;
        opt_el compact_bar;
        opt_el header;
        vec_el notices, notice;
        opt_el metrics;
        opt_el toolbar;
        vec_el children, child;
        opt_el footer;
    }
}

impl LedgerWorkbench {
    pub fn render(self) -> Stateful<Div> {
        let main = compact_scroll(self.main_id, self.compact)
            .h_full()
            .when_some(self.compact_bar.filter(|_| self.compact), |c, bar| {
                c.child(bar)
            })
            .when_some(self.header, |c, h| c.child(h))
            .children(self.notices)
            .when_some(self.metrics, |c, m| c.child(m))
            .when_some(self.toolbar, |c, t| c.child(t))
            .children(self.children)
            .when_some(self.footer, |c, f| c.child(f));
        split_shell(self.shell_id, self.compact, self.sidebar, main)
    }
}

builder_struct! {
    /// `VaultWorkbench`: self-custody & privacy-rail workbench.
    pub struct VaultWorkbench(
        shell_id: impl Into<ElementId> => shell_id: ElementId = shell_id.into(),
        main_id: impl Into<ElementId> => main_id: ElementId = main_id.into(),
        compact: bool => compact: bool = compact,
    ) {
        opt_el sidebar;
        opt_el top_toolbar;
        vec_el notices;
        vec_el children, child;
        opt_el modal;
    }
}

impl VaultWorkbench {
    pub fn render(self) -> Stateful<Div> {
        let pane = v_flex()
            .flex_fill()
            .when_some(self.top_toolbar, |c, bar| c.child(bar))
            .child(
                compact_scroll(self.main_id, self.compact)
                    .children(self.notices)
                    .when_some(self.modal, |c, m| c.child(m))
                    .children(self.children),
            );
        split_shell(self.shell_id, self.compact, self.sidebar, pane)
    }
}

builder_struct! {
    /// `StreamWorkbench`: 3-pane conversation / notebook Q&A workbench.
    pub struct StreamWorkbench(id: impl Into<ElementId> => id: ElementId = id.into()) {
        val left_sidebar: Option<AnyElement> = None;
        val right_drawer: Option<AnyElement> = None;
        opt_el header;
        vec_el notices;
        opt_el stream_body;
        opt_el composer;
    }
}

impl StreamWorkbench {
    pub fn render(self, cx: &App) -> Stateful<Div> {
        let center = v_flex()
            .flex_fill()
            .bg(ThemeTokens::of(cx).canvas)
            .when_some(self.header, |c, h| c.child(h))
            .children(self.notices)
            .when_some(self.stream_body, |c, body| {
                c.child(div().flex_1().min_h_0().w_full().min_w_0().child(body))
            })
            .when_some(self.composer, |c, comp| {
                c.child(div().w_full().min_w_0().flex_shrink_0().child(comp))
            });
        split_shell(self.id, false, self.left_sidebar, center)
            .when_some(self.right_drawer, |r, d| r.child(d))
    }
}
