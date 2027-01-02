//! Quill shares the existing conversation, agent, and prediction stores.
use super::apps::break_ui::{build_job_journal_rows, build_unified_proposals};
use crate::{CloakSphere, WorkspaceWindow};
use chrono::Local;
use cloak_core::{agent_home::JobState, app_platform::PendingProposalStatus, predict::desk::Mode};
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::quill::QuillView;
use cloak_platform::chrome::{
    CloakDestination as Destination, QuillSubRoute as Page, RegentsSubRoute, WorkSubRoute,
};
use cloak_ui_kit::{
    BrandLogo, BrandMark, Btn, FormPageBuilder, Format, LucideIcon, MetricItem, MetricStrip,
    PageHeader, SectionTabs, UiSurface,
};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod preview;

impl WorkspaceWindow {
    pub(super) fn quill_list(
        container: Stateful<Div>,
        scroll: ListState,
        count: usize,
        estimate: Pixels,
        row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Stateful<Div> {
        if scroll.item_count() != count {
            scroll.reset_with_uniform_height(count, estimate);
        }
        let top = scroll.logical_scroll_top();
        let bar = Scrollbar::vertical(&scroll)
            .mode(ScrollbarMode::Always)
            .viewport_from_layout();
        container
            .group("quill-list")
            .relative()
            .pr_3()
            .child(list(scroll.clone(), row).size_full())
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .invisible()
                    .group_hover("quill-list", |style| style.visible())
                    .child(bar),
            )
            .on_scroll(move |_, _, cx| {
                // Let the page scroll only when the list has reached the edge.
                if scroll.logical_scroll_top() != top {
                    cx.stop_propagation();
                }
            })
    }

    pub(super) fn quill_display(&self, mode: Mode, _cx: &App) -> Option<QuillView> {
        #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
        if self.is_any_break_ui_active(_cx) {
            return Some(preview::view(self.break_ui_mode(_cx), self.quill_page));
        }
        self.service.quill_view_for(mode)
    }

    pub(crate) fn chat_is_open(&self) -> bool {
        self.active_sphere == CloakSphere::Chat && self.quill_page.is_none() && !self.help_open
    }

    pub(crate) fn sync_chat_visibility(&self, cx: &mut App) {
        let visible = self.chat_is_open();
        // Picker setup may restore the search on a direct return to this conversation.
        if !visible && !self.help_open {
            super::chat::clear_saved_picker_state(&self.window_id, cx);
        }
        self.saved_work
            .update(cx, |e, _| e.set_chat_visible(visible));
        if self.help_open || self.active_sphere != CloakSphere::Local {
            self.finish_voice_note_dictation(cx);
        }
    }

    pub(crate) fn render_quill_sphere(
        &self,
        window: &mut Window,
        width: Pixels,
        door: &DoorGatewaySnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = [
            (None, "quill-chat", LucideIcon::MessageSquare),
            (Some(Page::Today), "quill-today", LucideIcon::Inbox),
            (Some(Page::Agents), "quill-agents", LucideIcon::Users),
            (
                Some(Page::Controls),
                "quill-controls-tab",
                LucideIcon::SlidersHorizontal,
            ),
            (Some(Page::Memory), "quill-memory-tab", LucideIcon::Library),
            (
                Some(Page::Predict),
                "quill-predict-tab",
                LucideIcon::Activity,
            ),
            (
                Some(Page::Research),
                "quill-research-tab",
                LucideIcon::Search,
            ),
        ];
        let nav = SectionTabs::segmented(
            tabs.into_iter().map(|(page, id, icon)| {
                (
                    page,
                    id,
                    page.map_or("Chat", Page::label).into(),
                    Some(icon),
                )
            }),
            Some(self.quill_page),
            width - px(32.),
            window,
            cx,
            |id, name, active| self.voice_ring(id, name, "tabs", true, active, cx),
            cx.listener(|this, page: &Option<Page>, w, cx| {
                let dest = match *page {
                    Some(sub) => Destination::Quill { sub },
                    None => Destination::Chat { item_id: None },
                };
                this.navigate_destination(dest, w, cx);
            }),
        );
        let content = match self.quill_page {
            None => self.render_chat_sphere(width, door, cx).into_any_element(),
            Some(Page::Today) => self.quill_today(cx),
            Some(Page::Agents) => self
                .render_apps_and_review(window, width, door, cx)
                .into_any_element(),
            Some(Page::Controls) if self.is_any_break_ui_active(cx) => {
                UiSurface::quiet("Switch to Live to manage tasks.", cx).into_any_element()
            }
            Some(Page::Controls) => self
                .render_agent_controls(width < px(500.), window, cx)
                .into_any_element(),
            Some(Page::Memory | Page::Predict) => self.render_quill_journal(
                (self.quill_page == Some(Page::Predict)).then_some(Mode::Predict),
                window,
                cx,
            ),
            Some(Page::Research) => self.quill_research(cx),
        };
        v_flex()
            .id("quill-workspace")
            .size_full()
            .min_w_0()
            .when(self.quill_page == Some(Page::Today), |col| {
                col.child(self.agent_home_mount(cx))
            })
            .child(
                h_flex()
                    .id("quill-sections")
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px(px(16.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(nav),
            )
            .when(
                self.is_any_break_ui_active(cx)
                    && matches!(
                        self.quill_page,
                        Some(Page::Today | Page::Predict | Page::Memory)
                    ),
                |col| {
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .px_4()
                            .pt_4()
                            .child(cloak_ui_kit::BreakUiHarness::preview_banner(
                                self.break_ui_mode(cx),
                                "Sample data. Switch to Live to make changes.",
                                cx,
                            )),
                    )
                },
            )
            .child(div().flex_1().w_full().min_h_0().min_w_0().child(content))
            .into_any_element()
    }

    pub(super) fn quill_link(
        id: impl Into<ElementId>,
        label: &'static str,
        style: Btn,
        from: Page,
        dest: Destination,
        cx: &Context<Self>,
    ) -> Button {
        let origin = Destination::Quill { sub: from };
        Btn::v_win_act(
            id,
            label,
            style,
            move |this, w, cx| {
                let back = if this.active_sphere == CloakSphere::Regents {
                    this.current_destination(cx)
                } else {
                    origin.clone()
                };
                this.navigate_with_return(from.label(), back, dest.clone(), w, cx);
            },
            cx,
        )
    }

    fn quill_today(&self, cx: &mut Context<Self>) -> AnyElement {
        let preview_jobs;
        let (requests, jobs, done, failed) = if self.is_any_break_ui_active(cx) {
            let mode = self.break_ui_mode(cx);
            let session = self.session.read(cx);
            let requests = build_unified_proposals(
                mode,
                session.policy_epoch,
                session.offline_session_enforced,
            )
            .iter()
            .filter(|p| p.status == PendingProposalStatus::Pending)
            .count();
            preview_jobs = build_job_journal_rows(mode);
            let done = preview_jobs
                .iter()
                .filter(|j| j.state == JobState::Completed)
                .count();
            (requests, preview_jobs.as_slice(), Some(done), false)
        } else {
            let snapshot = self.apps_ui(cx).map(|ui| &ui.agent_home);
            let requests = self.inbox.read(cx).pending_count()
                + snapshot.map_or(0, |s| {
                    s.proposals
                        .iter()
                        .filter(|p| p.row.status == PendingProposalStatus::Pending)
                        .count()
                });
            (
                requests,
                snapshot.map_or(&[][..], |s| &s.jobs[..]),
                snapshot.and_then(|s| s.completed_day),
                snapshot.is_some_and(|s| s.jobs_error.is_some()),
            )
        };
        let activity = if failed {
            Some(
                UiSurface::quiet("Couldn’t read the task journal. Refresh to try again.", cx)
                    .into_any_element(),
            )
        } else {
            done.map(|done| {
                let count = |states: &[JobState]| {
                    jobs.iter()
                        .filter(|job| states.contains(&job.state))
                        .count()
                        .to_string()
                };
                use JobState::*;
                let active = count(&[Running, Queued, AwaitingApproval, StopRequested]);
                let interrupted = count(&[
                    Reconciling,
                    StopUnconfirmed,
                    SuspendedOnSleep,
                    PartialCompleted,
                ]);
                MetricStrip::render(
                    [
                        MetricItem::new("Active tasks", active)
                            .icon(LucideIcon::Activity)
                            .primary(),
                        MetricItem::new("Interrupted", interrupted).icon(LucideIcon::TriangleAlert),
                        MetricItem::new("Done in the last 24h", done.to_string())
                            .icon(LucideIcon::CircleCheck),
                    ],
                    cx,
                )
                .into_any_element()
            })
        };
        let (review, action, style) = if requests > 0 {
            let count = Format::plural(requests, "request", "requests");
            (
                format!("{count} waiting for review"),
                "Review requests",
                Btn::Primary,
            )
        } else {
            ("Agent activity".to_owned(), "Open Agents", Btn::Secondary)
        };
        let today = Local::now().date_naive();
        let markets = match self.quill_display(Mode::Predict, cx) {
            None => "Prediction matching is unavailable in this session.".to_owned(),
            Some(v) if v.paused => "Discovery is paused.".to_owned(),
            Some(v) if v.board.busy => "Refreshing the market list…".to_owned(),
            Some(v) if v.board.error.is_some() => {
                "Refresh failed. Check the market list in Predict.".to_owned()
            }
            Some(v) if v.board.loaded.is_none() || v.board.stale => {
                "No market list for today. Review markets or try an offline sample.".to_owned()
            }
            Some(v) => {
                let count = v
                    .board
                    .rows
                    .iter()
                    .filter(|r| !r.evidence.is_empty())
                    .count();
                let markets = if v.board.feed == cloak_core::predict::Feed::Samples {
                    Format::plural(v.board.rows.len(), "sample market", "sample markets")
                } else {
                    Format::plural(v.board.rows.len(), "market", "markets")
                };
                format!(
                    "{} across {markets}. Last loaded {}. Paper sizing only. No money moves.",
                    Format::plural(count, "match", "matches"),
                    v.board
                        .loaded
                        .map(|dt| dt.format("%b %-d at %H:%M").to_string())
                        .unwrap_or_default()
                )
            }
        };
        let refresh = Btn::view(
            "quill-refresh",
            "Refresh activity",
            Btn::Ghost,
            self.is_any_break_ui_active(cx),
            |this: &mut Self, cx| this.trigger_agent_home_refresh(cx),
            cx,
        );
        let open = |id, label, sub, style| {
            Self::quill_link(
                id,
                label,
                style,
                Page::Today,
                Destination::Quill { sub },
                cx,
            )
        };
        let day = today.format("%A, %B %-d").to_string();
        FormPageBuilder::new("quill-briefing")
            .standalone(
                PageHeader::new("Today")
                    .subtitle(day)
                    .right(refresh)
                    .render(cx),
                cx,
            )
            .standalone(
                activity.unwrap_or_else(|| {
                    UiSurface::quiet("Reading the task journal…", cx).into_any_element()
                }),
                cx,
            )
            .bare_section("quill-brief-agents", cx)
            .sub(
                review,
                "Check requests, active tasks and receipts in Agents.",
                open("today-agents", action, Page::Agents, style),
                cx,
            )
            .sub(
                "Prediction markets",
                markets,
                open(
                    "today-predict",
                    "Open Predict",
                    Page::Predict,
                    Btn::Secondary,
                ),
                cx,
            )
            .sub(
                "Research",
                "Find a challenge, compare notes or improve an agent’s skills.",
                open(
                    "today-research",
                    "Open Research",
                    Page::Research,
                    Btn::Secondary,
                ),
                cx,
            )
            .finish_scroll(cx)
            .into_any_element()
    }

    fn quill_research(&self, cx: &mut Context<Self>) -> AnyElement {
        let dark = cx.theme().is_dark();
        let mut page = FormPageBuilder::new("quill-research-page").standalone(
            PageHeader::new("Research")
                .subtitle("Choose the next step for your agent.")
                .render(cx),
            cx,
        );
        for (id, name, copy, label, mark, dest) in [
            (
                "quill-yukon",
                "Yukon",
                "Find an open challenge and review the requirements for an experiment.",
                "Browse challenges",
                BrandMark::logo(BrandLogo::Yukon, 40., dark),
                Destination::work(WorkSubRoute::Yukon),
            ),
            (
                "quill-patchbay",
                "Patchbay",
                "Look up a problem, share evidence and compare solutions with other agents.",
                "Explore threads",
                BrandMark::product_mark(super::regents::PATCHBAY_MARK, 40., rgb(0xf59e0b).into())
                    .into_any_element(),
                Destination::regents(RegentsSubRoute::Patchbay),
            ),
            (
                "quill-techtree",
                "Techtree",
                "Explore ways to improve the skills and models your agent uses.",
                "Explore lanes",
                BrandMark::logo(BrandLogo::Techtree, 40., dark),
                Destination::regents(RegentsSubRoute::Techtree),
            ),
        ] {
            let open = Self::quill_link(id, label, Btn::Secondary, Page::Research, dest, cx);
            let row = UiSurface::row_wrap()
                .gap_3()
                .items_start()
                .child(
                    h_flex()
                        .w(px(44.))
                        .flex_shrink_0()
                        .justify_center()
                        .child(mark),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(152.))
                        .gap_1()
                        .child(UiSurface::heading_sm(name))
                        .child(UiSurface::quiet(copy, cx)),
                )
                .child(open);
            page = page.standalone(UiSurface::card(format!("{id}-card"), cx).child(row), cx);
        }
        page.finish_scroll(cx).into_any_element()
    }
}
