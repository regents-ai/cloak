//! Single reusable schema-driven `WorkWorkbenchShell` rendering all 12 Local Work tabs,
//! compact single-line horizontal tab strip on narrow/short (`520x640`) viewports so row 0
//! stays above the fold, Action-Graph readiness strip, inline live search/filter, native
//! `v_virtual_list` (ZERO pagination footers), and `ApprovalBindingV3` proposal drawer.

#[path = "app_shell.rs"]
pub(super) mod app_shell;

use self::app_shell::action_banner;
use super::darkbloom::is_apple_silicon_host;
use super::pick;
use super::schema::{
    ActionBlocker, BlockerSeverity, ReadinessActionKind, WORK_TAB_SPECS, WorkCategory, WorkItemRow,
    WorkProposalDrawer, WorkTabId, WorkTabSpec, platform_honesty_notice,
};
use super::state::{Cx, TaskDetailIntent, WorkWorkbenchView};
use crate::state::AppSession;
use crate::workspace::LayoutTier;
use cloak_ui_kit::{
    BrandLogo, BrandMark, BreakUiHarness, BreakUiMode, Btn, ConfirmSheet, EmptyState, Format,
    LedgerWorkbench, LucideIcon, NavRow, NoticeTone, PostureBanner, Row, SectionTabs, SidebarShell,
    StatusPill, UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::Input,
    v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

fn work_tab_brand_logo(tab: WorkTabId) -> Option<BrandLogo> {
    match tab {
        WorkTabId::Overview | WorkTabId::Visa => None,
        WorkTabId::Darkbloom => Some(BrandLogo::Darkbloom),
        WorkTabId::Antseed => Some(BrandLogo::Antseed),
        WorkTabId::Malibu => Some(BrandLogo::Malibu),
        WorkTabId::Taskmarket => Some(BrandLogo::Taskmarket),
        WorkTabId::Poidh => Some(BrandLogo::Poidh),
        WorkTabId::Arkhai => Some(BrandLogo::Arkhai),
        WorkTabId::Yukon => Some(BrandLogo::Yukon),
        WorkTabId::Bio => Some(BrandLogo::Bio),
        WorkTabId::Pearl => Some(BrandLogo::Pearl),
        WorkTabId::Imd => Some(BrandLogo::Imd),
    }
}

pub(super) fn work_tab_mark(tab: WorkTabId, size_px: f32, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    match work_tab_brand_logo(tab) {
        Some(logo) => BrandMark::logo(logo, size_px, is_dark),
        None => {
            let icon = match tab {
                WorkTabId::Visa => LucideIcon::Terminal,
                _ => LucideIcon::LayoutGrid,
            };
            BrandMark::icon(icon, size_px).into_any_element()
        }
    }
}

fn work_tab_ax_label(label: &str, is_live: bool) -> String {
    if is_live {
        format!("{label} (Running)")
    } else {
        label.to_owned()
    }
}

fn work_live_dot(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    StatusPill::dot(NoticeTone::LiveGreen, 7.0, cx).id(id)
}

impl Render for WorkWorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.sync_session_posture(&sess, cx);
        self.refresh_live_daemon_dots(&sess, false, false, cx);
        if self.active_tab == WorkTabId::Overview {
            self.refresh_overview_heatmap_async(&sess, false, cx);
        } else if self.active_tab == WorkTabId::Antseed {
            self.refresh_antseed_cockpit_async(&sess, false, cx);
        }
        self.ensure_mounted(window, cx);
        self.sync_deep_link(cx);
        let break_mode = self.break_ui_mode(cx);
        let spec = self.active_tab.spec();
        let blockers = self.active_blockers(&sess, cx);
        let filtered = self.filtered_rows(cx);
        let shown = filtered.len();
        let total = self.total_tab_row_count();
        let caps = self.service.platform_capabilities();
        let honesty = platform_honesty_notice(self.active_tab, &caps);
        let vp = window.viewport_size();
        let compact = LayoutTier::from_viewport(vp.width, window.rem_size()).is_narrow();
        let short = vp.height < px(700.);
        let rem_scale = (f32::from(window.rem_size()) / 16.0).max(1.0);

        let is_local_refresh = matches!(
            self.active_tab,
            WorkTabId::Darkbloom
                | WorkTabId::Arkhai
                | WorkTabId::Bio
                | WorkTabId::Pearl
                | WorkTabId::Poidh
                | WorkTabId::Imd
                | WorkTabId::Malibu
        );
        let is_db = self.active_tab == WorkTabId::Darkbloom;
        let busy = self.refresh_busy || (is_db && self.darkbloom.probe.busy);
        let db_dis = is_db
            && (sess.locked || !is_apple_silicon_host(&caps) || break_mode != BreakUiMode::Normal);
        let dis = busy
            || db_dis
            || (spec.requires_private_cloud_online
                && !is_local_refresh
                && !self.is_network_allowed(&sess));

        // Visa owns its search results, refresh and empty states.
        let visa = self.active_tab == WorkTabId::Visa && break_mode == BreakUiMode::Normal;
        let r_btn = Btn::of(
            "work-refresh-btn",
            pick(busy, "Refreshing...", "Refresh"),
            Btn::Ghost,
            dis,
            cx.listener(|this, _, _, cx| this.trigger_refresh(cx)),
        );
        let hdr_acts = h_flex()
            .id("work-header-actions")
            .min_w_0()
            .max_w_full()
            .gap_1()
            .items_center()
            .when(compact, cloak_ui_kit::SectionTabs::horizontal_scroll)
            .when(!compact, |r| r.flex_wrap())
            .when(!visa, |r| r.child(div().flex_shrink_0().child(r_btn)))
            .into_any_element();

        let body = if visa {
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .children(self.detail_children(&sess, cx))
                .into_any_element()
        } else {
            self.render_split_body(filtered, compact, rem_scale, &sess, cx)
        };
        let tools = pick(
            spec.mcp_tools_csv.is_empty(),
            "overview read-only",
            spec.mcp_tools_csv,
        );
        let foot = format!("MCP domain: {} · Tools: {tools}", spec.mcp_domain);
        let b_msg = "Showing synthetic preview rows — switch to Live for real workspace state.";
        let sub = (!short).then(|| spec.subtitle.into());
        let mut notices: Vec<AnyElement> = Vec::new();
        if break_mode != BreakUiMode::Normal {
            let bn = if short {
                let t = format!("BreakUI Preview ({})", break_mode.label());
                PostureBanner::new(NoticeTone::InfoBlue, t).render(cx)
            } else {
                BreakUiHarness::preview_banner(break_mode, b_msg, cx)
            };
            notices.push(bn.into_any_element());
        }
        if let Some((t, b)) = honesty {
            let d = (!short).then(|| b.into());
            notices.push(
                PostureBanner::new(NoticeTone::Neutral, t)
                    .maybe_body(d)
                    .render(cx)
                    .into_any_element(),
            );
        }
        if let Some(mut p) = blockers.first().cloned() {
            if visa && p.cta_kind == ReadinessActionKind::ClearCollision {
                p.cta_label = None;
                p.detail = "Check existing Visa submissions in Activity. Their tasks remain reserved in Taskmarket.".into();
            }
            let rem = blockers.len().saturating_sub(1);
            notices.push(
                self.render_action_graph_strip(&p, rem, short, &sess, cx)
                    .into_any_element(),
            );
        }
        notices.extend(
            self.notices
                .banners(cx)
                .into_iter()
                .map(IntoElement::into_any_element),
        );

        let mut wb = LedgerWorkbench::new("work-workbench-shell", "work-main-pane", compact)
            .sidebar(self.render_tab_rail(&sess, cx))
            .compact_bar(self.render_compact_tab_bar(&sess, cx))
            .header(self.render_work_header(spec, sub, hdr_acts, &sess, cx))
            .notices(notices)
            .child(body)
            .footer(UiSurface::quiet(foot, cx));
        if !visa {
            wb = wb.toolbar(self.render_filter_bar(shown, total, compact, &sess, cx));
        }
        wb.render()
    }
}

impl WorkWorkbenchView {
    fn detail_children(&self, sess: &AppSession, cx: &mut Cx) -> Vec<AnyElement> {
        let mut out = Vec::with_capacity(3);
        if let Some(d) = self.proposal_drawer.clone() {
            out.push(self.render_proposal_drawer(&d, sess, cx).into_any_element());
        }
        if let Some(r) = self.selected_row(cx) {
            out.push(self.render_selected_row_detail(&r, cx).into_any_element());
        }
        out.push(self.render_domain_panel(sess, cx));
        out
    }

    fn render_split_body(
        &self,
        rows: Vec<WorkItemRow>,
        compact: bool,
        rem_scale: f32,
        sess: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        if compact && !(self.active_tab == WorkTabId::Overview && rows.is_empty()) {
            let list = self.render_virtualized_list(rows, true, 260.0 * rem_scale, rem_scale, cx);
            return v_flex()
                .id("work-split-body-stacked")
                .w_full()
                .min_w_0()
                .gap_2p5()
                .child(list)
                .children(self.detail_children(sess, cx))
                .into_any_element();
        }
        if rows.is_empty() {
            let empty = self.render_virtualized_list(Vec::new(), false, 0.0, rem_scale, cx);
            let panel = self.render_domain_panel(sess, cx);
            let mut col = v_flex().id("work-split-body").w_full().min_w_0().gap_3();
            if let Some(d) = self.proposal_drawer.clone() {
                col = col.child(self.render_proposal_drawer(&d, sess, cx));
            }
            if let Some(r) = self.selected_row(cx) {
                col = col.child(self.render_selected_row_detail(&r, cx));
            }
            return if self.active_tab == WorkTabId::Taskmarket {
                col.child(empty).child(panel)
            } else {
                col.child(panel).child(empty)
            }
            .into_any_element();
        }
        let list = self.render_virtualized_list(rows, false, 0.0, rem_scale, cx);
        let detail = v_flex()
            .id("work-detail-column")
            .flex_1()
            .min_w(px(340.))
            .max_w(px(520.))
            .h_full()
            .gap_3()
            .overflow_y_scroll()
            .children(self.detail_children(sess, cx));
        h_flex()
            .id("work-split-body")
            .flex_1()
            .min_h(px(320.))
            .min_w_0()
            .gap_3()
            .overflow_hidden()
            .child(list)
            .child(detail)
            .into_any_element()
    }

    fn render_work_header(
        &self,
        spec: &WorkTabSpec,
        subtitle: Option<SharedString>,
        right_slot: AnyElement,
        sess: &AppSession,
        cx: &App,
    ) -> Stateful<Div> {
        let is_dark = cx.theme().is_dark();
        let is_live = self.is_work_tab_live_running(spec.id, sess, cx);
        let title_row = match spec.id {
            WorkTabId::Darkbloom => h_flex()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(BrandMark::logo(BrandLogo::Darkbloom, 22.0, is_dark))
                .child(BrandMark::logo_sized(
                    BrandLogo::DarkbloomWordmark,
                    136.0,
                    20.0,
                    is_dark,
                )),
            WorkTabId::Bio => h_flex()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(BrandMark::logo(BrandLogo::Bio, 20.0, is_dark))
                .child(BrandMark::logo(BrandLogo::Molecule, 18.0, is_dark))
                .child(div().text_lg().font_semibold().child(spec.label)),
            _ => h_flex()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(work_tab_mark(spec.id, 20.0, cx))
                .child(div().text_lg().font_semibold().child(spec.label)),
        }
        .when(is_live, |row| {
            row.child(work_live_dot(format!("work-header-live-{}", spec.slug), cx))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(rgb(NoticeTone::LiveGreen.border_hex(is_dark)))
                        .child("Running"),
                )
        });
        let left = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(title_row)
            .when_some(subtitle, |el, s| el.child(UiSurface::quiet(s, cx)));
        h_flex()
            .id("work-active-header")
            .w_full()
            .min_w_0()
            .gap_3()
            .items_start()
            .justify_between()
            .flex_wrap()
            .child(left)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(right_slot),
            )
    }

    fn render_tab_item(
        &self,
        spec: &WorkTabSpec,
        (btn_id, dot_id): (String, String),
        notify_prefix: &str,
        compact: bool,
        sess: &AppSession,
        cx: &Cx,
    ) -> Div {
        let tab = spec.id;
        let selected = self.active_tab == tab;
        let is_live = self.is_work_tab_live_running(tab, sess, cx);
        if !compact {
            let mut row = NavRow::new(
                btn_id,
                spec.label,
                cx.listener(move |this, _, w, cx| this.select_tab(tab, w, cx)),
            )
            .icon(work_tab_mark(tab, 15.0, cx))
            .selected(selected)
            .a11y(work_tab_ax_label(spec.label, is_live));
            if is_live {
                row = row.live_dot_id(dot_id, NoticeTone::LiveGreen);
            }
            if let Some(notify) = self.render_notify_dot(spec, notify_prefix, cx) {
                row = row.trailing(notify);
            }
            return row.render(cx);
        }
        let inner = h_flex()
            .items_center()
            .gap_1p5()
            .child(work_tab_mark(tab, 15.0, cx))
            .child(div().text_xs().font_medium().child(spec.label))
            .when(is_live, |r| r.child(work_live_dot(dot_id, cx)));
        let b = Button::new(btn_id)
            .xsmall()
            .ghost()
            .aria_selected(selected)
            .accessibility_label(work_tab_ax_label(spec.label, is_live))
            .on_click(cx.listener(move |this, _, w, cx| this.select_tab(tab, w, cx)))
            .child(inner)
            .when(selected, |b| b.bg(cx.theme().accent));
        h_flex()
            .items_center()
            .flex_shrink_0()
            .child(b)
            .children(self.render_notify_dot(spec, notify_prefix, cx))
    }

    fn render_compact_tab_bar(&self, sess: &AppSession, cx: &mut Cx) -> impl IntoElement {
        let tabs = WORK_TAB_SPECS.iter().enumerate().map(|(ix, spec)| {
            self.render_tab_item(
                spec,
                (
                    format!("work-ctab-{ix}"),
                    format!("work-clive-dot-{}", spec.slug),
                ),
                "work-compact",
                true,
                sess,
                cx,
            )
        });
        h_flex()
            .id("work-compact-tabs")
            .w_full()
            .min_w_0()
            .h(px(34.))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .map(SectionTabs::horizontal_scroll)
            .children(tabs)
    }

    fn render_tab_rail(&self, sess: &AppSession, cx: &Cx) -> impl IntoElement {
        let pins = self
            .workspace
            .read_with(cx, |ws, cx| ws.command_wheel_state(cx).pinned_sphere_apps)
            .unwrap_or_default();
        let pinned_specs: Vec<&WorkTabSpec> = WORK_TAB_SPECS
            .iter()
            .filter(|spec| {
                spec.id != WorkTabId::Overview
                    && (pins.contains(&format!("work.{}", spec.slug))
                        || (spec.id == WorkTabId::Arkhai && pins.contains("work.arkhai scm")))
            })
            .collect();
        let rail_tab = |spec: &WorkTabSpec, prefix: &str| {
            self.render_tab_item(
                spec,
                (
                    format!("{prefix}-tab-{}", spec.slug),
                    format!("{prefix}-live-dot-{}", spec.slug),
                ),
                prefix,
                false,
                sess,
                cx,
            )
            .into_any_element()
        };
        let mut shell = SidebarShell::new("work-tab-rail").width(204.0);
        let mut cats = WorkCategory::ALL.iter();
        if let Some(&first_cat) = cats.next() {
            let items: Vec<AnyElement> = WORK_TAB_SPECS
                .iter()
                .filter(|s| s.category == first_cat)
                .map(|s| rail_tab(s, "work"))
                .collect();
            shell = shell.section(Some(first_cat.label()), items, cx);
        }
        if !pinned_specs.is_empty() {
            let items: Vec<AnyElement> = pinned_specs
                .into_iter()
                .map(|s| rail_tab(s, "work-pinned"))
                .collect();
            shell = shell.section(Some("Pinned"), items, cx);
        }
        for &cat in cats {
            let items: Vec<AnyElement> = WORK_TAB_SPECS
                .iter()
                .filter(|s| s.category == cat)
                .map(|s| rail_tab(s, "work"))
                .collect();
            shell = shell.section(Some(cat.label()), items, cx);
        }
        shell.render(cx)
    }

    fn render_notify_dot(&self, spec: &WorkTabSpec, prefix: &str, cx: &Cx) -> Option<Button> {
        let tab = spec.id;
        let p = self.pending_reconcile_count(tab, cx);
        (p > 0).then(|| {
            let label = format!("Open first pending notification for {} ({p})", spec.label);
            Button::new(format!("{prefix}-notify-dot-{}", spec.slug))
                .ghost()
                .xsmall()
                .size(px(18.))
                .p_0()
                .rounded_full()
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(cx.listener(move |this, _, w, cx| this.open_first_pending(tab, w, cx)))
                .child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .bg(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark()))),
                )
        })
    }

    fn open_first_pending(&mut self, tab: WorkTabId, w: &mut Window, cx: &mut Cx) {
        self.select_tab(tab, w, cx);
        // Arkhai counts the current snapshot, which can change before its rows refresh.
        if tab == WorkTabId::Arkhai {
            self.sync_tab_rows(tab, cx);
        }
        // Prefer a reviewable proposal, then a pending record to inspect.
        let Some((index, row)) = self
            .rows_by_tab
            .get(&tab)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, row)| row.needs_reconcile)
            .min_by_key(|(_, row)| (row.flagged_untrusted, row.proposal_operation_id.is_none()))
        else {
            return;
        };
        let row = row.clone();
        let index = if self.active_facet == "All" && self.filter_query.is_empty() {
            index
        } else if let Some(visible) = self.filtered_rows(cx).iter().position(|r| r.id == row.id) {
            visible
        } else {
            self.active_facet = "All".into();
            self.filter_query.clear();
            self.pending_sync_search = Some(String::new());
            index
        };
        self.select_row_id(row.id.clone(), cx);
        self.scroll_handle
            .scroll_to_item(index, ScrollStrategy::Top);
        self.proposal_drawer = None;
        if row.proposal_operation_id.is_some()
            && !row.flagged_untrusted
            && !self.session.read(cx).locked
        {
            self.open_proposal_for_row(&row, cx);
        }
    }

    fn render_action_graph_strip(
        &self,
        b: &ActionBlocker,
        rem: usize,
        short: bool,
        sess: &AppSession,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let pfx = pick(
            b.severity == BlockerSeverity::Blocking,
            "Action needed",
            "Readiness",
        );
        let title = if rem > 0 {
            format!("{pfx} · {} (+{rem} more)", b.title)
        } else {
            format!("{pfx} · {}", b.title)
        };
        let kind = b.cta_kind;
        let dis = matches!(
            kind,
            ReadinessActionKind::ClearCollision | ReadinessActionKind::ReconcileAll
        ) && sess.locked;
        let cta = b.cta_label.map(|lbl| {
            let id = format!("work-readiness-cta-{}", b.code);
            let cb = cx.listener(move |this, _, w, cx| match kind {
                ReadinessActionKind::OpenSettings(anchor) => this.open_global_settings(anchor, w, cx),
                ReadinessActionKind::ReconcileAll => this.batch_reconcile_active_tab(cx),
                ReadinessActionKind::ClearCollision => {
                    if !this.session.read(cx).locked {
                        this.fail("Reconcile active Tempo (4217) Visa submissions before clearing this guard.", cx);
                    }
                }
                ReadinessActionKind::ReviewProposal => {
                    if this.proposal_drawer.is_none()
                        && let Some(row) = this.selected_row(cx)
                    {
                        this.open_proposal_for_row(&row, cx);
                    } else {
                        this.succeed("ApprovalBindingV3 proposal drawer is ready for review.", cx);
                    }
                }
                ReadinessActionKind::None => {}
            });
            Btn::of(id, lbl, Btn::Primary, dis, cb).into_any_element()
        });
        action_banner(
            "work-action-graph-strip",
            b.tone,
            title,
            (!short).then(|| b.detail.clone().into()),
            cta,
            cx,
        )
        .py_1p5()
    }

    fn render_filter_bar(
        &self,
        shown: usize,
        total: usize,
        compact: bool,
        sess: &AppSession,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let spec = self.active_tab.spec();
        let is_tm = self.active_tab == WorkTabId::Taskmarket;
        let online = self.is_network_allowed(sess);
        let plur = Format::plural(total, spec.item_nouns.0, spec.item_nouns.1);
        let count = pick(shown == total, plur.clone(), format!("{shown} of {plur}"));
        let facets = h_flex()
            .id("work-facet-strip")
            .min_w_0()
            .gap_1()
            .when(compact, |r| {
                cloak_ui_kit::SectionTabs::horizontal_scroll(r.w_full())
            })
            .when(!compact, |r| r.flex_wrap())
            .children(spec.facets_pipe.split('|').map(|f| {
                let owned = f.to_owned();
                let id = format!("work-facet-{}-{f}", spec.slug);
                let cb = cx.listener(move |this, _, _, cx| {
                    this.active_facet = owned.clone();
                    this.reset_scroll();
                    cx.notify();
                });
                div()
                    .flex_shrink_0()
                    .child(Btn::choice(id, f, self.active_facet == f, cb))
            }));
        UiSurface::bar()
            .id("work-filter-bar")
            .gap_1p5()
            .when_some(self.search_input.as_ref(), |el, inp| {
                el.child(
                    Input::new(inp)
                        .id("work-inline-search")
                        .cleanable(self.active_tab == WorkTabId::Overview || is_tm)
                        .flex_1()
                        .min_w(px(100.))
                        .max_w(px(260.)),
                )
            })
            .when(is_tm, |row| {
                let has_lookup =
                    super::taskmarket::extract_task_lookup(&self.filter_query).is_some();
                let action = pick(has_lookup, "Open Task", "Search");
                let sl = pick(self.refresh_busy, "Loading…", action);
                let sb = Btn::of(
                    "tm-search-submit-btn",
                    sl,
                    Btn::Primary,
                    self.refresh_busy || (!has_lookup && (!online || sess.locked)),
                    cx.listener(|t, _, _, cx| t.submit_taskmarket_search(cx)),
                );
                let tl = pick(self.taskmarket_via_tor, "Tor: On", "Tor: Direct");
                let tb = Btn::toggle(
                    "tm-link-tor-toggle",
                    tl,
                    self.taskmarket_via_tor,
                    cx.listener(|t, _, _, cx| {
                        t.taskmarket_via_tor = !t.taskmarket_via_tor;
                        t.invalidate_in_flight();
                        cx.notify();
                    }),
                );
                row.child(sb).child(tb)
            })
            .child(facets)
            .child(div().flex_shrink_0().child(UiSurface::quiet(count, cx)))
    }

    fn render_virtualized_list(
        &self,
        rows: Vec<WorkItemRow>,
        compact: bool,
        fixed_h: f32,
        rem_scale: f32,
        cx: &mut Cx,
    ) -> AnyElement {
        if rows.is_empty() {
            let filt = !self.filter_query.trim().is_empty() || self.active_facet != "All";
            let (t, b) = if self.active_tab == WorkTabId::Overview && filt {
                (
                    "No matching activity",
                    "Try another search or clear the filters to see all activity.".into(),
                )
            } else {
                self.active_tab_empty_copy(filt)
            };
            let act = filt.then(|| {
                let cb = cx.listener(|this, _, w, cx| {
                    this.filter_query.clear();
                    this.submitted_query.clear();
                    if this.active_tab == WorkTabId::Antseed {
                        this.antseed_nav_mut().network_query.clear();
                    }
                    this.active_facet = "All".into();
                    this.reset_scroll();
                    if let Some(inp) = &this.search_input {
                        inp.update(cx, |s, cx| s.set_value(String::new(), w, cx));
                    }
                    cx.notify();
                });
                Btn::act("work-clear-filters", "Clear filters", Btn::Ghost, cb).into_any_element()
            });
            return EmptyState::new("work-empty-list", t, b)
                .maybe_action(act)
                .render(cx)
                .flex_1()
                .into_any_element();
        }

        let row_h = 88.0 * rem_scale;
        let sizes = Rc::new(vec![size(px(0.), px(row_h)); rows.len()]);
        let rows_rc = Rc::new(rows);
        let sel_id = self.selected_item_id.clone();
        let (tcap, scap, icap) = pick(compact, (32, 38, 18), (72, 84, 32));
        let vid = format!("work-vlist-{}", self.active_tab.slug());
        let vlist = v_virtual_list(cx.entity(), vid, sizes, move |_this, range, _, cx| {
            range
                .filter_map(|ix| {
                    let row = rows_rc.get(ix)?.clone();
                    let sel = sel_id.as_deref() == Some(row.id.as_str());
                    let (r1, r2, r3) = (row.clone(), row.clone(), row.clone());
                    let on_sel = cx.listener(move |t, _, w, cx| {
                        t.open_taskmarket_row(r2.clone(), TaskDetailIntent::Inspect, w, cx);
                    });
                    let mut btns = h_flex().gap_1().child(Btn::act(
                        format!("work-select-{ix}-{}", row.id),
                        pick(sel, "Selected", "Inspect"),
                        Btn::Ghost,
                        on_sel,
                    ));
                    if row.proposal_operation_id.is_some() {
                        let cb = cx.listener(move |t, _, _, cx| {
                            t.select_row_id(r3.id.clone(), cx);
                            t.open_proposal_for_row(&r3, cx);
                        });
                        btns = btns.child(Btn::act(
                            format!("work-review-{ix}-{}", row.id),
                            "Review…",
                            Btn::Ghost,
                            cb,
                        ));
                    }
                    let right = v_flex()
                        .items_end()
                        .gap_1()
                        .when_some(row.formatted_value(), |c, v| {
                            c.child(div().text_xs().font_semibold().child(v))
                        })
                        .child(btns);
                    let meta = format!(
                        "{} · {}",
                        Format::middle_truncate(&row.identifier, icap),
                        row.status_label
                    );
                    let texts = (
                        Format::end_truncate(&row.title, tcap).into(),
                        (!row.subtitle.is_empty())
                            .then(|| Format::end_truncate(&row.subtitle, scap).into()),
                        Some(meta.into()),
                    );
                    let on_row = cx.listener(move |t, _, w, cx| {
                        t.open_taskmarket_row(r1.clone(), TaskDetailIntent::Inspect, w, cx);
                    });
                    Some(VirtualList::selectable_row(
                        format!("work-row-{ix}-{}", row.id),
                        84.0,
                        sel,
                        texts,
                        right,
                        on_row,
                        cx,
                    ))
                })
                .collect()
        })
        .track_scroll(&self.scroll_handle)
        .size_full();

        let id = "work-virtual-list-shell";
        if fixed_h > 0.0 {
            VirtualList::fixed(id, fixed_h, vlist, cx).into_any_element()
        } else {
            VirtualList::flex(id, 240.0, vlist, cx)
                .h_full()
                .into_any_element()
        }
    }

    fn render_selected_row_detail(&self, row: &WorkItemRow, cx: &mut Cx) -> impl IntoElement {
        let (rd, rr) = (row.clone(), row.clone());
        let retry = self
            .tm
            .pending_detail_retry
            .as_ref()
            .is_some_and(|r| r.row.id == row.id);
        let mut bar = UiSurface::bar().px_3().py_2();
        if row.supports_isolated_draft && !row.flagged_untrusted {
            let cb = cx.listener(move |t, _, w, cx| t.launch_isolated_taskmarket_draft(&rd, w, cx));
            bar = bar.child(Btn::act(
                "detail-isolated-draft",
                "Open Isolated Local Chat",
                Btn::Primary,
                cb,
            ));
        }
        if retry {
            let cb = cx.listener(|t, _, w, cx| t.retry_pending_taskmarket_detail(w, cx));
            bar = bar.child(Btn::act("detail-tm-retry-btn", "Retry", Btn::Primary, cb));
        }
        if row.proposal_operation_id.is_some() {
            let cb = cx.listener(move |t, _, _, cx| t.open_proposal_for_row(&rr, cx));
            bar = bar.child(Btn::act(
                "detail-open-proposal",
                "Open ApprovalBindingV3 Review",
                Btn::Ghost,
                cb,
            ));
        }
        let mut items = vec![
            Row::kv(
                row.title.clone(),
                Some(row.identifier.clone().into()),
                row.status_label.clone(),
                cx,
            ),
            bar.into_any_element(),
        ];
        items.extend(
            row.detail_notes
                .iter()
                .map(|(k, v)| Row::kv(k.clone(), None, Format::end_truncate(v, 52), cx)),
        );
        UiSurface::group_rows("work-selected-detail", items, cx).flex_shrink_0()
    }

    fn render_proposal_drawer(
        &self,
        d: &WorkProposalDrawer,
        sess: &AppSession,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let ok = self.proposal_block_reason(d, sess).is_none();
        let sub = format!(
            "Proposal {} · {}",
            Format::middle_truncate(&d.proposal_id, 28),
            Format::end_truncate(&d.summary, 64)
        );
        let op_l = format!(
            "Op: {} · Epoch {} · Gen {} · Rev {} · Effect {}",
            d.operation_id,
            d.posture.policy_epoch,
            d.posture.service_generation,
            d.bound_revision,
            Format::middle_truncate(&d.effect_digest_sha256, 24)
        );
        let pos_l = format!("Posture: {}", Format::middle_truncate(&d.posture_hash, 36));
        let on_x = cx.listener(|t, _, _, cx| {
            t.proposal_drawer = None;
            cx.notify();
        });
        let on_ack = cx.listener(|t, ck: &bool, _, cx| {
            if let Some(dr) = t.proposal_drawer.as_mut() {
                dr.ack_checked = *ck;
                cx.notify();
            }
        });
        let on_dec = cx.listener(|t, _, _, cx| t.decline_staged_proposal(cx));
        let on_ok = cx.listener(|t, _, _, cx| t.approve_staged_proposal(cx));
        let dec = Btn::act("work-proposal-decline", "Decline", Btn::Ghost, on_dec);
        let app = Btn::of(
            "work-proposal-approve",
            "Stage Preview (V3)",
            Btn::Primary,
            !ok,
            on_ok,
        );
        let bc = rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark()));
        ConfirmSheet::modal(
            "work-proposal-drawer",
            d.title.clone(),
            Some(sub.into()),
            "work-proposal-close",
            on_x,
            cx,
        )
        .border_color(bc)
        .when_some(d.stale_reason.clone(), |el, r| {
            el.child(
                PostureBanner::new(NoticeTone::SecurityOrange, r)
                    .maybe_body(None)
                    .render(cx),
            )
        })
        .when_some(d.outcome_status.clone(), |el, o| {
            el.child(
                PostureBanner::new(NoticeTone::InfoBlue, o)
                    .maybe_body(None)
                    .render(cx),
            )
        })
        .child(UiSurface::quiet(op_l, cx))
        .child(UiSurface::quiet(pos_l, cx))
        .children(d.clear_sign_lines.iter().map(|(k, v)| {
            Row::custom(
                k.clone(),
                None,
                UiSurface::quiet(Format::end_truncate(v, 44), cx),
                cx,
            )
        }))
        .child(
            Checkbox::new("work-proposal-ack")
                .checked(d.ack_checked)
                .label(d.required_ack_text.clone())
                .on_click(on_ack),
        )
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .justify_end()
                .child(dec)
                .child(app),
        )
    }
}
