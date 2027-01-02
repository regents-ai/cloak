//! Single reusable schema-driven `WorkWorkbenchShell` rendering all Local Work tabs,
//! compact single-line horizontal tab strip on narrow/short (`520x640`) viewports so row 0
//! stays above the fold, Action-Graph readiness strip, inline live search/filter, native
//! `v_virtual_list` (ZERO pagination footers), and `ApprovalBindingV3` proposal drawer.

#[path = "app_shell.rs"]
pub(super) mod app_shell;

use self::app_shell::action_banner;
use super::darkbloom::is_apple_silicon_host;
use super::schema::{
    ActionBlocker, BlockerSeverity, ReadinessActionKind, WORK_TAB_SPECS, WorkCategory, WorkItemRow,
    WorkProposalDrawer, WorkTabId, WorkTabSpec, platform_honesty_notice,
};
use super::state::{Cx, TaskDetailIntent, WorkWorkbenchView};
use crate::shared_shell::LayoutTier;
use crate::state::AppSession;
use cloak_ui_kit::{
    ActionBar, BrandLogo, BrandMark, BreakUiHarness, BreakUiMode, Btn, ConfirmSheet, EmptyState,
    Format, LedgerWorkbench, LucideIcon, NavRow, NoticeTone, PostureBanner, Row, SectionTabs,
    SidebarShell, StatusPill, UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

fn work_tab_brand_logo(tab: WorkTabId) -> Option<BrandLogo> {
    match tab {
        WorkTabId::Overview => None,
        WorkTabId::Visa => Some(BrandLogo::Visa),
        WorkTabId::Darkbloom => Some(BrandLogo::Darkbloom),
        WorkTabId::Antseed => Some(BrandLogo::Antseed),
        WorkTabId::Malibu => Some(BrandLogo::Malibu),
        WorkTabId::Taskmarket => Some(BrandLogo::Taskmarket),
        WorkTabId::Poidh => Some(BrandLogo::Poidh),
        WorkTabId::Arkhai => Some(BrandLogo::Arkhai),
        WorkTabId::Yukon => Some(BrandLogo::Yukon),
        WorkTabId::Bio => Some(BrandLogo::Bio),
        WorkTabId::Imd => Some(BrandLogo::Imd),
    }
}

pub(super) fn work_tab_mark(tab: WorkTabId, size_px: f32, cx: &App) -> AnyElement {
    match work_tab_brand_logo(tab) {
        Some(logo) => BrandMark::logo(logo, size_px, cx.theme().is_dark()),
        None => BrandMark::icon(LucideIcon::LayoutGrid, size_px).into_any_element(),
    }
}

fn work_tab_ax_label(label: &str, is_live: bool) -> String {
    if is_live {
        format!("{label} (Running)")
    } else {
        label.to_owned()
    }
}

impl Render for WorkWorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.sync_session_posture(&sess, cx);
        self.sync_deep_link(cx);
        self.refresh_live_daemon_dots(&sess, false, false, cx);
        if self.active_tab == WorkTabId::Overview {
            self.refresh_overview_heatmap_async(&sess, false, cx);
        } else if self.active_tab == WorkTabId::Antseed {
            self.refresh_antseed_cockpit_async(&sess, false, cx);
        }
        self.ensure_mounted(window, cx);
        let break_mode = self.break_ui_mode(cx);
        let spec = self.active_tab.spec();
        let blockers = self.active_blockers(&sess, cx);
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
                | WorkTabId::Antseed
                | WorkTabId::Arkhai
                | WorkTabId::Bio
                | WorkTabId::Poidh
                | WorkTabId::Imd
                | WorkTabId::Malibu
        );
        let live = break_mode == BreakUiMode::Normal;
        let pack_on = match self.active_tab {
            WorkTabId::Darkbloom | WorkTabId::Antseed => cfg!(feature = "pack-p2p-serving"),
            WorkTabId::Taskmarket
            | WorkTabId::Poidh
            | WorkTabId::Arkhai
            | WorkTabId::Yukon
            | WorkTabId::Imd
            | WorkTabId::Visa => cfg!(feature = "pack-work-markets"),
            WorkTabId::Bio => cfg!(feature = "pack-science-notebooks"),
            WorkTabId::Overview | WorkTabId::Malibu => true,
        };
        let is_db = self.active_tab == WorkTabId::Darkbloom;
        let db_non_host = is_db && live && !is_apple_silicon_host(&caps);
        let busy = self.refresh_busy || (is_db && self.darkbloom.probe.busy);
        let db_dis = is_db && (sess.locked || !is_apple_silicon_host(&caps) || !live);
        let dis = busy
            || db_dis
            || (spec.requires_private_cloud_online
                && !is_local_refresh
                && !self.is_network_allowed(&sess));

        // Full panels own their search, refresh and empty states.
        let visa = self.active_tab == WorkTabId::Visa && live;
        let yukon = self.active_tab == WorkTabId::Yukon && live;
        let full_panel =
            visa || yukon || self.active_tab == WorkTabId::Imd || db_non_host || (live && !pack_on);
        let filtered = if full_panel {
            Vec::new()
        } else {
            self.filtered_rows(cx)
        };
        let shown = filtered.len();
        let has_row_list =
            !live || !matches!(self.active_tab, WorkTabId::Overview | WorkTabId::Antseed);
        let has_filter = !self.filter_query.trim().is_empty() || self.active_facet != "All";
        #[cfg(feature = "pack-p2p-serving")]
        let antseed_net = self.active_tab == WorkTabId::Antseed
            && self.antseed_nav().active_sub_tab == super::state::AntseedSubTab::Network;
        #[cfg(not(feature = "pack-p2p-serving"))]
        let antseed_net = false;
        let show_search = !full_panel
            && (!live
                || match self.active_tab {
                    WorkTabId::Overview | WorkTabId::Taskmarket | WorkTabId::Poidh => true,
                    WorkTabId::Antseed => antseed_net,
                    _ => total > 0 || has_filter,
                });
        let show_facets = has_row_list
            && (!live
                || total > 0
                || self.active_facet != "All"
                || self.active_tab == WorkTabId::Taskmarket);
        let show_empty_list = !live
            || self.active_tab == WorkTabId::Taskmarket
            || (has_row_list && total > 0 && has_filter);
        let r_tip = if busy {
            "Refreshing status…"
        } else if dis {
            "Unavailable while locked or offline"
        } else {
            "Refresh status"
        };
        let r_btn = Btn::view(
            "work-refresh-btn",
            Format::pick(busy, "Refreshing...", "Refresh"),
            Btn::Ghost,
            dis,
            Self::trigger_refresh,
            cx,
        )
        .tooltip(r_tip);
        let agent = if live
            && pack_on
            && !sess.locked
            && !spec.mcp_tools_csv.is_empty()
            && self.shell.show_agent_tooltips(cx)
        {
            cloak_ui_kit::AgentDetailsSpec::context_badge(
                "work-tools",
                spec.mcp_domain,
                format!(
                    "Work · {}\nMCP tools: {}\nCheck app permissions before use.",
                    spec.label, spec.mcp_tools_csv
                ),
                true,
                cx,
            )
        } else {
            None
        };
        let hdr_acts = h_flex()
            .id("work-header-actions")
            .min_w_0()
            .max_w_full()
            .gap_1()
            .items_center()
            .when(compact, SectionTabs::horizontal_scroll)
            .when(!compact, |r| r.flex_wrap())
            .children(agent)
            .when(!full_panel, |r| r.child(div().flex_shrink_0().child(r_btn)))
            .when(
                !matches!(spec.id, WorkTabId::Bio | WorkTabId::Imd) || !pack_on,
                |row| {
                    row.children(spec.id.value_card().map(|card| {
                        if compact {
                            card.info_button()
                        } else {
                            card.guide(cx)
                        }
                    }))
                },
            )
            .into_any_element();

        let body = if full_panel {
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .children(self.detail_children(&sess, cx))
                .into_any_element()
        } else {
            self.render_split_body(filtered, compact, rem_scale, show_empty_list, &sess, cx)
        };
        let mut notices: Vec<AnyElement> = Vec::new();
        if break_mode != BreakUiMode::Normal {
            let bn = if short {
                PostureBanner::new(
                    NoticeTone::InfoBlue,
                    format!("BreakUI Preview ({})", break_mode.label()),
                )
                .render(cx)
            } else {
                BreakUiHarness::preview_banner(
                    break_mode,
                    "Showing synthetic preview rows — switch to Live for real workspace state.",
                    cx,
                )
            };
            notices.push(bn.into_any_element());
        }
        if let Some((t, b)) = honesty {
            notices.push(
                PostureBanner::new(NoticeTone::Neutral, t)
                    .maybe_body((!short).then(|| b.into()))
                    .render(cx)
                    .into_any_element(),
            );
        }
        if let Some(p) = blockers.first() {
            let rem = blockers.len().saturating_sub(1);
            notices.push(
                self.render_action_graph_strip(p, rem, short, &sess, cx)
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
            .compact_bar(self.render_compact_tab_bar(&sess, window, cx))
            .header(self.render_work_header(
                spec,
                (!short).then(|| spec.subtitle.into()),
                hdr_acts,
                &sess,
                cx,
            ))
            .notices(notices)
            .child(body);
        if show_search {
            wb = wb.toolbar(self.render_filter_bar(shown, total, compact, show_facets, &sess, cx));
        }
        wb.render()
    }
}

const WORK_LIST_ROW_H: f32 = 88.0;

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
        show_empty_list: bool,
        sess: &AppSession,
        cx: &mut Cx,
    ) -> AnyElement {
        if compact && (!rows.is_empty() || show_empty_list) {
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
        let mut col = v_flex().id("work-split-body").w_full().min_w_0().gap_3();
        if let Some(d) = self.proposal_drawer.clone() {
            col = col.child(self.render_proposal_drawer(&d, sess, cx));
        }
        if rows.is_empty() {
            if let Some(r) = self.selected_row(cx) {
                col = col.child(self.render_selected_row_detail(&r, cx));
            }
            if !show_empty_list {
                return col
                    .child(self.render_domain_panel(sess, cx))
                    .into_any_element();
            }
            let empty = self.render_virtualized_list(Vec::new(), false, 0.0, rem_scale, cx);
            let panel = self.render_domain_panel(sess, cx);
            return if self.active_tab == WorkTabId::Taskmarket {
                col.child(empty).child(panel)
            } else {
                col.child(panel).child(empty)
            }
            .into_any_element();
        }
        let list_h =
            ((rows.len().min(4) as f32) * WORK_LIST_ROW_H * rem_scale + 4.0).min(308.0 * rem_scale);
        col = col.child(self.render_virtualized_list(rows, false, list_h, rem_scale, cx));
        if let Some(r) = self.selected_row(cx) {
            col = col.child(self.render_selected_row_detail(&r, cx));
        }
        col.child(self.render_domain_panel(sess, cx))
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
            row.child(
                StatusPill::dot(NoticeTone::LiveGreen, 7.0, cx)
                    .id(format!("work-header-live-{}", spec.slug)),
            )
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().success)
                    .child("Running"),
            )
        });
        let left = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(title_row)
            .when_some(subtitle, |el, s| el.child(UiSurface::quiet(s, cx)));
        UiSurface::bar()
            .id("work-active-header")
            .gap_3()
            .items_start()
            .justify_between()
            .child(left)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(right_slot),
            )
    }

    fn render_compact_tab_bar(
        &self,
        sess: &AppSession,
        window: &mut Window,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let show_active_name = window.viewport_size().width >= window.rem_size() * 36.;
        let weak = cx.weak_entity();
        let mut menu_items = Vec::with_capacity(WORK_TAB_SPECS.len());
        let tabs = WORK_TAB_SPECS.iter().enumerate().map(|(ix, spec)| {
            let tab = spec.id;
            let selected = self.active_tab == tab;
            let is_live = self.is_work_tab_live_running(tab, sess, cx);
            let label = SharedString::from(work_tab_ax_label(spec.label, is_live));
            menu_items.push((tab, label.clone(), selected));
            let inner = h_flex()
                .items_center()
                .gap_1p5()
                .child(work_tab_mark(tab, 15.0, cx))
                .when(show_active_name && selected, |r| {
                    r.child(div().text_xs().font_medium().child(spec.label))
                })
                .when(is_live, |r| {
                    r.child(
                        StatusPill::dot(NoticeTone::LiveGreen, 7.0, cx)
                            .id(format!("work-clive-dot-{}", spec.slug)),
                    )
                });
            let b = Btn::interactive(
                format!("work-ctab-{ix}"),
                cx.listener(move |this, _, w, cx| this.select_tab(tab, w, cx)),
            );
            let b = SectionTabs::tab(b, selected, cx)
                .px(px(7.))
                .accessibility_label(label.clone())
                .tooltip(label)
                .child(inner);
            h_flex()
                .flex_shrink_0()
                .items_center()
                .child(b)
                .children(self.render_notify_dot(spec, "work-compact", cx))
        });
        let strip = SectionTabs::track(cx)
            .id("work-compact-tabs")
            .flex_wrap()
            .children(tabs);
        let overflow = div()
            .flex_shrink_0()
            .pl_1()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("work-compact-tabs-more")
                    .ghost()
                    .xsmall()
                    .accessibility_id("work-compact-tabs-more")
                    .accessibility_label("All Work tabs")
                    .tooltip("Show all Work tabs")
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(div().text_xs().font_medium().child("More"))
                            .child(BrandMark::icon(LucideIcon::ChevronDown, 12.0)),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        menu_items.iter().fold(menu, |menu, (tab, label, active)| {
                            let tab = *tab;
                            let weak = weak.clone();
                            menu.item(PopupMenuItem::new(label.clone()).checked(*active).on_click(
                                move |_, w, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.select_tab(tab, w, cx);
                                    });
                                },
                            ))
                        })
                    }),
            );
        strip.flex_shrink_0().child(overflow)
    }

    fn render_tab_rail(&self, sess: &AppSession, cx: &Cx) -> impl IntoElement {
        let pins = self.shell.pinned_sphere_apps(cx);
        let pinned: Vec<_> = WORK_TAB_SPECS
            .iter()
            .filter(|spec| {
                spec.id != WorkTabId::Overview
                    && (pins.contains(&format!("work.{}", spec.slug))
                        || (spec.id == WorkTabId::Arkhai && pins.contains("work.arkhai scm")))
            })
            .collect();
        let rail_tab = |spec: &WorkTabSpec, prefix: &str| {
            let tab = spec.id;
            let is_live = self.is_work_tab_live_running(tab, sess, cx);
            let mut row = NavRow::new(
                format!("{prefix}-tab-{}", spec.slug),
                spec.label,
                cx.listener(move |this, _, w, cx| this.select_tab(tab, w, cx)),
            )
            .icon(work_tab_mark(tab, 16.0, cx))
            .selected(self.active_tab == tab)
            .a11y(work_tab_ax_label(spec.label, is_live));
            if is_live {
                row = row.live_dot_id(
                    format!("{prefix}-live-dot-{}", spec.slug),
                    NoticeTone::LiveGreen,
                );
            }
            if let Some(dot) = self.render_notify_dot(spec, prefix, cx) {
                row = row.trailing(dot);
            }
            row.render(cx).into_any_element()
        };
        let mut shell = SidebarShell::new("work-tab-rail").width(196.0);
        for (ix, &cat) in WorkCategory::ALL.iter().enumerate() {
            let tabs = WORK_TAB_SPECS
                .iter()
                .filter(|spec| spec.category == cat)
                .map(|spec| rail_tab(spec, "work"));
            shell = shell.section(Some(cat.label()), tabs, cx);
            if ix == 0 && !pinned.is_empty() {
                shell = shell.section(
                    Some("Pinned"),
                    pinned.iter().map(|s| rail_tab(s, "work-pinned")),
                    cx,
                );
            }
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
                .child(StatusPill::dot(NoticeTone::InfoBlue, 7.0, cx))
        })
    }

    fn open_first_pending(&mut self, tab: WorkTabId, w: &mut Window, cx: &mut Cx) {
        self.select_tab(tab, w, cx);
        // Arkhai counts the current snapshot, which can change before its rows refresh.
        if tab == WorkTabId::Arkhai {
            self.sync_tab_rows(tab, cx);
        }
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
        let pfx = Format::pick(
            b.severity == BlockerSeverity::Blocking,
            "Action needed",
            "Readiness",
        );
        let paused = b.code == "WORK_NETWORK_PAUSED";
        let mut title = if paused {
            b.title.clone()
        } else {
            format!("{pfx} · {}", b.title)
        };
        if rem > 0 {
            title.push_str(&format!(" (+{rem} more)"));
        }
        let kind = b.cta_kind;
        let dis = matches!(
            kind,
            ReadinessActionKind::OpenVisa | ReadinessActionKind::ReconcileAll
        ) && sess.locked;
        let cta = b.cta_label.map(|lbl| {
            let id = format!("work-readiness-cta-{}", b.code);
            let cb = cx.listener(move |this, _, w, cx| match kind {
                ReadinessActionKind::OpenSettings(anchor) => {
                    this.open_global_settings(anchor, w, cx)
                }
                ReadinessActionKind::ReconcileAll => this.batch_reconcile_active_tab(cx),
                ReadinessActionKind::OpenVisa => this.select_tab(WorkTabId::Visa, w, cx),
                ReadinessActionKind::None => {}
            });
            Btn::primary(id, lbl, dis, cb).into_any_element()
        });
        action_banner(
            "work-action-graph-strip",
            b.tone,
            title,
            (!short || paused).then(|| b.detail.clone().into()),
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
        show_facets: bool,
        sess: &AppSession,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let spec = self.active_tab.spec();
        let is_tm = self.active_tab == WorkTabId::Taskmarket;
        let online = self.is_network_allowed(sess);
        UiSurface::bar()
            .id("work-filter-bar")
            .gap_1p5()
            .when_some(self.search_input.as_ref(), |el, inp| {
                el.child(
                    Input::new(inp)
                        .id("work-inline-search")
                        .aria_label(format!("Search {}", spec.label))
                        .cleanable(true)
                        .flex_1()
                        .min_w(px(100.))
                        .max_w(px(260.)),
                )
            })
            .when(is_tm, |row| {
                #[cfg(feature = "pack-work-markets")]
                let has_lookup =
                    super::taskmarket::extract_task_lookup(&self.filter_query).is_some();
                #[cfg(not(feature = "pack-work-markets"))]
                let has_lookup = false;
                let sl = Format::pick(
                    self.refresh_busy,
                    "Loading…",
                    Format::pick(has_lookup, "Open Task", "Search"),
                );
                let sb = Btn::v_primary(
                    "tm-search-submit-btn",
                    sl,
                    self.refresh_busy || (!has_lookup && (!online || sess.locked)),
                    Self::submit_taskmarket_search,
                    cx,
                );
                let tb = Btn::v_toggle(
                    "tm-link-tor-toggle",
                    "Use Tor",
                    self.taskmarket_via_tor,
                    |t, cx| {
                        t.taskmarket_via_tor = !t.taskmarket_via_tor;
                        t.invalidate_in_flight();
                        cx.notify();
                    },
                    cx,
                );
                row.child(sb).child(tb)
            })
            .when(show_facets, |row| {
                let plur = Format::plural(total, spec.item_nouns.0, spec.item_nouns.1);
                let count = super::pick(shown == total, plur.clone(), format!("{shown} of {plur}"));
                let facets = SectionTabs::track(cx)
                    .id("work-facet-strip")
                    .flex_wrap()
                    .when(compact, |r| r.w_full())
                    .children(spec.facets_pipe.split('|').map(|f| {
                        let owned = f.to_owned();
                        let active = self.active_facet == f;
                        let cb = cx.listener(move |this, _, _, cx| {
                            if !active {
                                this.active_facet = owned.clone();
                                this.reset_scroll();
                                cx.notify();
                            }
                        });
                        SectionTabs::tab(
                            Btn::choice(format!("work-facet-{}-{f}", spec.slug), f, active, cb),
                            active,
                            cx,
                        )
                    }));
                row.child(facets)
                    .child(div().flex_shrink_0().child(UiSurface::quiet(count, cx)))
            })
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
                    #[cfg(feature = "pack-p2p-serving")]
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
                Btn::ghost("work-clear-filters", "Clear filters", cb).into_any_element()
            });
            return EmptyState::new("work-empty-list", t, b)
                .maybe_action(act)
                .render(cx)
                .flex_1()
                .into_any_element();
        }

        let row_h = WORK_LIST_ROW_H * rem_scale;
        let sizes = Rc::new(vec![size(px(0.), px(row_h)); rows.len()]);
        let rows_rc = Rc::new(rows);
        let sel_id = self.selected_item_id.clone();
        let (tcap, scap, icap) = super::pick(compact, (32, 38, 18), (72, 84, 32));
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
                    let mut btns = h_flex().gap_1().child(Btn::ghost(
                        format!("work-select-{ix}-{}", row.id),
                        Format::pick(sel, "Selected", "Inspect"),
                        on_sel,
                    ));
                    if row.proposal_operation_id.is_some() {
                        let cb = cx.listener(move |t, _, _, cx| {
                            t.select_row_id(r3.id.clone(), cx);
                            t.open_proposal_for_row(&r3, cx);
                        });
                        btns = btns.child(Btn::ghost(
                            format!("work-review-{ix}-{}", row.id),
                            "Review…",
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

        VirtualList::fixed("work-virtual-list-shell", fixed_h, vlist, cx).into_any_element()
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
            bar = bar.child(Btn::primary(
                "detail-isolated-draft",
                "Open Isolated Local Chat",
                false,
                cb,
            ));
        }
        if retry {
            let cb = cx.listener(|t, _, w, cx| t.retry_pending_taskmarket_detail(w, cx));
            bar = bar.child(Btn::primary("detail-tm-retry-btn", "Retry", false, cb));
        }
        if row.proposal_operation_id.is_some() {
            let cb = cx.listener(move |t, _, _, cx| t.open_proposal_for_row(&rr, cx));
            bar = bar.child(Btn::ghost("detail-open-proposal", "Review Action", cb));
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
        let block_reason = self.proposal_block_reason(d, sess);
        let ok = block_reason.is_none();
        let summary = if d.operation_id.starts_with("arkhai.erc7730_") {
            d.summary.clone()
        } else {
            Format::end_truncate(&d.summary, 80)
        };
        let mut proof_rows = vec![UiSurface::disclosure_row(
            "work-proposal-proof-toggle",
            "Cryptographic proof",
            Some(
                format!(
                    "Proposal {} · Epoch {} · Verified binding",
                    Format::middle_truncate(&d.proposal_id, 22),
                    d.posture.policy_epoch,
                )
                .into(),
            ),
            d.show_proof,
            cx.listener(|t, _, _, cx| {
                if let Some(dr) = t.proposal_drawer.as_mut() {
                    dr.show_proof = !dr.show_proof;
                    cx.notify();
                }
            }),
            cx,
        )];
        if d.show_proof {
            let op_l = format!(
                "Op: {} · Epoch {} · Gen {} · Rev {} · Effect {}",
                d.operation_id,
                d.posture.policy_epoch,
                d.posture.service_generation,
                d.bound_revision,
                Format::middle_truncate(&d.effect_digest_sha256, 24)
            );
            let pos_l = format!("Posture: {}", Format::middle_truncate(&d.posture_hash, 36));
            proof_rows.push(
                UiSurface::padded(
                    UiSurface::col()
                        .child(UiSurface::quiet(op_l, cx))
                        .child(UiSurface::quiet(pos_l, cx)),
                )
                .into_any_element(),
            );
        }
        let app_lbl = match d.operation_id.as_str() {
            "poidh.review_prepared_tx.v3" if self.break_ui_mode(cx) == BreakUiMode::Normal => {
                "Approve & Sign"
            }
            "arkhai.erc7730_lock.v3" => "Confirm & Lock",
            "arkhai.erc7730_reclaim.v3" => "Confirm & Reclaim",
            "arkhai.erc7730_arbitrate.v3" => "Confirm & Release",
            "arkhai.approve_agent_proposal.v3" => "Approve & Stage",
            _ => "Confirm & Stage",
        };
        let approve_btn = Btn::with_disabled_reason(
            Btn::v_primary(
                "work-proposal-approve",
                app_lbl,
                !ok,
                Self::approve_staged_proposal,
                cx,
            ),
            !ok,
            block_reason,
        );
        let mut sheet = ConfirmSheet::clear_sign(
            "work-proposal-drawer",
            d.title.clone(),
            "work-proposal-close",
            cx.listener(|t, _, _, cx| {
                t.proposal_drawer = None;
                cx.notify();
            }),
        )
        .subtitle(summary)
        .fields(
            d.clear_sign_lines
                .iter()
                .map(|(k, v)| (k.clone(), Format::end_truncate(v, 44))),
        )
        .extra(UiSurface::group_rows("work-proposal-proof", proof_rows, cx))
        .check(
            Checkbox::new("work-proposal-ack")
                .checked(d.ack_checked)
                .label(d.required_ack_text.clone())
                .on_click(cx.listener(|t, ck: &bool, _, cx| {
                    if let Some(dr) = t.proposal_drawer.as_mut() {
                        dr.ack_checked = *ck;
                        cx.notify();
                    }
                })),
        )
        .action_bar(
            ActionBar::new("work-proposal-actions")
                .secondary(Btn::v_ghost(
                    "work-proposal-decline",
                    "Decline",
                    Self::decline_staged_proposal,
                    cx,
                ))
                .primary(approve_btn),
            cx,
        );
        if let Some(r) = d.stale_reason.clone() {
            sheet = sheet.warning(NoticeTone::SecurityOrange, r, None);
        }
        if let Some(o) = d.outcome_status.clone() {
            sheet = sheet.extra(PostureBanner::new(NoticeTone::InfoBlue, o).render(cx));
        }
        sheet
            .render(cx)
            .border_color(NoticeTone::InfoBlue.subtle_border(cx))
    }
}
