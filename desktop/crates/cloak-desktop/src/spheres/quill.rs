//! Quill shares the existing conversation, agent, and prediction stores.
use crate::{CloakSphere, WorkspaceWindow};
use chrono::Local;
use cloak_core::{agent_home::JobState, app_platform::PendingProposalStatus};
use cloak_platform::chrome::{
    CloakDestination as Destination, QuillSubRoute as Page, RegentsSubRoute, WorkSubRoute,
};
use cloak_ui_kit::{
    BrandLogo, BrandMark, Btn, FormPageBuilder, Format, MetricItem, MetricStrip, PageHeader,
    SectionTabs, UiSurface,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

impl WorkspaceWindow {
    pub(crate) fn chat_is_open(&self) -> bool {
        self.active_sphere == CloakSphere::Chat && self.quill_page.is_none()
    }

    pub(crate) fn render_quill_sphere(
        &self,
        window: &mut Window,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = [
            (None, "quill-chat"),
            (Some(Page::Today), "quill-today"),
            (Some(Page::Agents), "quill-agents"),
            (Some(Page::Memory), "quill-memory-tab"),
            (Some(Page::Predict), "quill-predict-tab"),
            (Some(Page::Research), "quill-research-tab"),
        ];
        let nav = SectionTabs::segmented(
            tabs.into_iter()
                .map(|(page, id)| (page, id, page.map_or("Chat", Page::label).into(), None)),
            Some(match self.quill_page {
                Some(Page::Controls) if self.return_link.is_some() => Some(Page::Agents),
                page => page,
            }),
            width - px(32.),
            window,
            cx,
            cx.listener(|this, page: &Option<Page>, w, cx| {
                let dest = match *page {
                    Some(sub) => Destination::Quill { sub },
                    None => Destination::Chat { item_id: None },
                };
                this.navigate_destination(dest, w, cx);
            }),
        );
        let content = match self.quill_page {
            None => self.render_chat_sphere(cx).into_any_element(),
            Some(Page::Today) => self.quill_today(cx),
            Some(Page::Agents) => self
                .render_apps_and_review(window, width, cx)
                .into_any_element(),
            Some(Page::Controls) => self
                .render_agent_controls(width < px(500.), window, cx)
                .into_any_element(),
            Some(Page::Memory | Page::Predict) => {
                self.render_quill_journal(self.quill_page == Some(Page::Memory), window, cx)
            }
            Some(Page::Research) => self.quill_research(cx),
        };
        v_flex()
            .id("quill-workspace")
            .size_full()
            .min_w_0()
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
            .child(div().flex_1().w_full().min_h_0().min_w_0().child(content))
            .into_any_element()
    }

    fn quill_today(&self, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.inbox.read(cx).pending_count();
        let snapshot = self.apps_ui(cx).map(|ui| &ui.agent_home);
        let requests = pending
            + snapshot.map_or(0, |s| {
                s.proposals
                    .iter()
                    .filter(|p| p.row.status == PendingProposalStatus::Pending)
                    .count()
            });
        let activity = snapshot.and_then(|s| {
            if s.jobs_error.is_some() {
                return Some(
                    UiSurface::quiet("Couldn’t read the task journal. Refresh to try again.", cx)
                        .into_any_element(),
                );
            }
            let done = s.completed_day?;
            let count = |states: &[JobState]| {
                s.jobs
                    .iter()
                    .filter(|job| states.contains(&job.state))
                    .count()
                    .to_string()
            };
            use JobState::*;
            let active = count(&[Running, Queued, StopRequested]);
            let interrupted = count(&[
                Reconciling,
                StopUnconfirmed,
                SuspendedOnSleep,
                PartialCompleted,
            ]);
            Some(
                MetricStrip::render(
                    [
                        MetricItem::new("Active tasks", active),
                        MetricItem::new("Interrupted", interrupted),
                        MetricItem::new("Done in the last 24h", done.to_string()),
                    ],
                    cx,
                )
                .into_any_element(),
            )
        });
        let review = if requests > 0 {
            format!(
                "{} waiting for review",
                Format::plural(requests, "request", "requests")
            )
        } else {
            "Agent activity".to_owned()
        };
        let today = Local::now().date_naive();
        let markets = match self.service.quill_view() {
            None => "Prediction matching is unavailable in this session.".to_owned(),
            Some(v) if v.paused => "Discovery is paused.".to_owned(),
            Some(v) if v.board.busy => "Refreshing the market list…".to_owned(),
            Some(v) if v.board.error.is_some() => {
                "Refresh failed. Check the market list in Predict.".to_owned()
            }
            Some(v) if v.board.loaded.is_none_or(|at| at.date_naive() != today) => {
                "No market list for today. Review markets or try an offline sample.".to_owned()
            }
            Some(v) => {
                let count = v
                    .board
                    .rows
                    .iter()
                    .filter(|r| !r.evidence.is_empty())
                    .count();
                let markets = if v.board.samples {
                    Format::plural(v.board.rows.len(), "sample market", "sample markets")
                } else {
                    Format::plural(v.board.rows.len(), "market", "markets")
                };
                format!(
                    "{} across {markets}. Last loaded {}. Paper bets only.",
                    Format::plural(count, "match", "matches"),
                    v.board
                        .loaded
                        .map(|dt| dt.format("%b %-d at %H:%M").to_string())
                        .unwrap_or_default()
                )
            }
        };
        let open = |id, label, sub, style, cx: &Context<Self>| {
            Btn::v_win_act(
                id,
                label,
                style,
                move |this, w, cx| {
                    this.navigate_with_return(
                        "Today",
                        Destination::Quill { sub: Page::Today },
                        Destination::Quill { sub },
                        w,
                        cx,
                    );
                },
                cx,
            )
        };
        let day = today.format("%A, %B %-d").to_string();
        FormPageBuilder::new("quill-briefing")
            .standalone(
                PageHeader::new("Today")
                    .subtitle(day)
                    .right(Btn::v_ghost(
                        "quill-refresh",
                        "Refresh activity",
                        |this, cx| this.trigger_agent_home_refresh(cx),
                        cx,
                    ))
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
                open(
                    "today-agents",
                    if requests > 0 {
                        "Review requests"
                    } else {
                        "Open Agents"
                    },
                    Page::Agents,
                    if requests > 0 {
                        Btn::Primary
                    } else {
                        Btn::Secondary
                    },
                    cx,
                ),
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
                    cx,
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
                    cx,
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
            let open = Btn::v_win_act(
                id,
                label,
                Btn::Secondary,
                move |this, w, cx| {
                    this.navigate_with_return(
                        "Research",
                        Destination::Quill {
                            sub: Page::Research,
                        },
                        dest.clone(),
                        w,
                        cx,
                    );
                },
                cx,
            );
            let row = UiSurface::row_wrap()
                .gap_3()
                .items_center()
                .child(h_flex().w(px(44.)).justify_center().child(mark))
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
