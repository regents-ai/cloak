//! Owner-only controls for Coinbase reads and Chainagent paper watches.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::{
    QuillAction::Markets,
    chains::{H100_ID, H100_QUESTION, Watch, h100_cutoff},
    daily::{
        Board, Change,
        desk::{Action, Desk, Prepare, Review},
    },
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute};
use cloak_ui_kit::{Btn, InputCap, UiSurface};
use gpui_kit::component::{
    Sizable as _,
    button::Button,
    input::{Input, InputEvent},
};
use gpui_kit::*;

impl WorkspaceWindow {
    pub(super) fn prediction_read(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        action: Action,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        Btn::view(
            id,
            text,
            if matches!(action, Action::Catalogue | Action::Confirm(_)) {
                Btn::Primary
            } else {
                Btn::Secondary
            },
            disabled,
            move |this: &mut Self, cx| {
                if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                    return;
                }
                let svc = this.service.clone();
                if let Some(req) = svc.quill_begin_read(action.clone()) {
                    this.update_local_ui(cx, |ui| ui.quill_notice = None);
                    cx.background_executor()
                        .spawn(async move { svc.quill_refresh_markets(req) })
                        .detach();
                    cx.notify();
                }
            },
            cx,
        )
    }

    fn open_chain(&self, id: String, disabled: bool) -> Button {
        crate::spheres::shared_integration::external_url_btn(
            self.service.clone(),
            self.window_id.clone(),
            (
                format!("chain-{id}"),
                "Open chain ↗",
                Btn::Ghost,
                "predict-chain",
            ),
            format!("https://chainagent.ai/chains/{id}"),
            disabled,
        )
    }

    pub(super) fn prediction_desk(
        &self,
        b: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let desk = &b.desk;
        let blocked = b.blocked.is_some();
        let disabled = b.busy || blocked;
        let mut panel = UiSurface::col();
        if let Some(reason) = b.blocked.as_deref() {
            panel = panel.child(UiSurface::quiet_wrap(
                reason
                    .trim_start_matches("operation cannot execute: ")
                    .to_owned(),
                cx,
            ));
        }
        if let Some(notice) = &desk.notice {
            panel = panel.child(UiSurface::quiet_wrap(notice.clone(), cx));
        }
        if let Some(review) = &desk.review {
            return panel.child(Self::watch_review(review, disabled, b.busy, cx));
        }
        panel = panel.child(
            UiSurface::row_wrap()
                .child(UiSurface::heading_sm("Coinbase Prediction Markets"))
                .child(Self::prediction_read(
                    "load-markets",
                    if b.loaded.is_some() && !b.samples {
                        "Refresh markets"
                    } else {
                        "Load markets"
                    },
                    Action::Catalogue,
                    disabled,
                    cx,
                ))
                .child(Self::prediction_read(
                    "predict-sync",
                    "Sync my watches",
                    Action::Sync,
                    disabled,
                    cx,
                ))
                .child(Btn::ghost(
                    "quill-coinbase",
                    "Coinbase account",
                    cx.listener(|this, _, w, cx| {
                        if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                            this.navigate_with_return(
                                "Predict",
                                this.current_destination(cx),
                                CloakDestination::PrivateFunds {
                                    sub: PrivateFundsSubRoute::Coinbase,
                                },
                                w,
                                cx,
                            );
                        }
                    }),
                )),
        );
        if let Some(account) = &desk.account {
            panel = panel.child(UiSurface::quiet_wrap(account.clone(), cx));
        }
        if b.busy {
            panel = panel.child(UiSurface::quiet("Checking the latest data…", cx));
        } else if let Some(error) = &b.error {
            panel = panel.child(UiSurface::quiet_wrap(
                error
                    .trim_start_matches("operation cannot execute: ")
                    .to_owned(),
                cx,
            ));
        }
        let state = local_ui_entity(&self.window_id, cx);
        let (query, date) = state.read(cx).quill_question.clone().unwrap_or_else(|| {
            let query = cx.new(|cx| {
                InputCap::capped_input(window, cx, "Search Coinbase or ask a public question", 300)
            });
            let date = cx.new(|cx| InputCap::capped_input(window, cx, "YYYY-MM-DD", 10));
            for field in [&query, &date] {
                cx.subscribe(field, |_, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
            }
            state.update(cx, |ui, _| {
                ui.quill_question = Some((query.clone(), date.clone()))
            });
            (query, date)
        });
        let text = query.read(cx).value().trim().to_owned();
        let through = date.read(cx).value().trim().to_owned();
        panel = panel
            .child(
                Input::new(&query)
                    .id("predict-topic")
                    .aria_label("Public question or Coinbase search")
                    .cleanable(true)
                    .w_full(),
            )
            .child(
                UiSurface::row_wrap()
                    .child(Self::prediction_read(
                        "predict-search",
                        "Search Coinbase",
                        Action::Search(text.clone()),
                        disabled || text.is_empty() || text.chars().count() > 240,
                        cx,
                    ))
                    .child(UiSurface::quiet_wrap("Search sends this field to Coinbase. Add a date to watch a question on Chainagent.", cx)),
            );
        if !text.is_empty() {
            panel = panel.child(
                UiSurface::row_wrap()
                    .child(UiSurface::heading_xs("Watch through · UTC"))
                    .child(
                        div().w(rems(10.)).child(
                            Input::new(&date)
                                .id("predict-date")
                                .aria_label("Last day to watch in UTC")
                                .small(),
                        ),
                    )
                    .child(Btn::view(
                        "predict-plan",
                        "Review question",
                        Btn::Secondary,
                        disabled || through.is_empty(),
                        move |this: &mut Self, cx| {
                            let change = Prepare::Question(text.clone(), through.clone());
                            if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                                let result =
                                    this.service.quill_action(Markets(Change::Prepare(change)));
                                this.update_local_ui(cx, |ui| ui.quill_notice = result.err());
                            }
                        },
                        cx,
                    )),
            );
        }
        if let Some(items) = &desk.results {
            if items.is_empty() {
                panel = panel.child(UiSurface::quiet_wrap(
                    "No Coinbase prediction events found. You can still track evidence.",
                    cx,
                ));
            } else {
                for item in items
                    .iter()
                    .filter(|item| desk.listing.as_ref().is_none_or(|l| l.event.id != item.id))
                {
                    panel = panel.child(
                        UiSurface::row_wrap()
                            .child(Self::prediction_read(
                                format!("found-{}", item.id),
                                "Contracts",
                                Action::Open(item.id.clone()),
                                disabled,
                                cx,
                            ))
                            .child(UiSurface::quiet_wrap(item.name.clone(), cx)),
                    );
                }
            }
        }
        if let Some(list) = &desk.listing {
            panel = panel.child(UiSurface::divider(cx));
            if desk
                .quote
                .as_ref()
                .is_none_or(|q| q.name != list.event.name)
            {
                panel = panel.child(UiSurface::heading_sm(list.event.name.clone()));
            }
            if list.contracts.is_empty() {
                panel = panel.child(UiSurface::quiet("No listed contracts.", cx));
            }
            if let Some(quote) = &desk.quote {
                panel = panel.child(self.contract_detail(desk, quote, disabled, cx));
            }
            for item in list
                .contracts
                .iter()
                .filter(|item| desk.quote.as_ref().is_none_or(|q| q.symbol != item.id))
            {
                panel = panel.child(
                    UiSurface::row_wrap()
                        .child(Self::prediction_read(
                            format!("price-{}", item.id),
                            "Rules & price",
                            Action::Price(item.id.clone()),
                            disabled,
                            cx,
                        ))
                        .child(UiSurface::quiet_wrap(
                            format!("{} · {}", item.name, item.id),
                            cx,
                        )),
                );
            }
            if list.more {
                panel = panel.child(UiSurface::quiet("Showing the first 100 contracts.", cx))
            }
        }
        let selected = desk.selected_watch().map(|w| w.id);
        if let Some(watches) = &desk.watches {
            let others = watches.iter().filter(|w| Some(w.id) != selected);
            if selected.is_none() || watches.len() > 1 {
                panel = panel
                    .child(UiSurface::divider(cx))
                    .child(UiSurface::heading_sm("My Chainagent watches"));
            }
            if watches.is_empty() {
                panel = panel.child(UiSurface::quiet("No watches in your latest chains.", cx));
            }
            for w in others {
                panel = panel
                    .child(UiSurface::heading_sm(w.claim.clone()))
                    .child(Self::watch_details(w, cx))
                    .child(self.watch_actions(w, false, disabled, cx));
            }
        }
        let own = desk
            .watches
            .iter()
            .flatten()
            .any(|w| w.claim == H100_QUESTION && w.contract.is_none());
        if own {
            return panel;
        }

        let mut actions = UiSurface::row_wrap()
            .child(UiSurface::heading_sm("H100 · Paper example"))
            .child(Self::prediction_read(
                "predict-h100",
                "Check evidence",
                Action::H100,
                disabled,
                cx,
            ));
        if !disabled && chrono::Utc::now() < h100_cutoff() {
            actions = actions.child(Self::quill_control(
                "track-h100",
                "Watch H100",
                Btn::Secondary,
                Markets(Change::Prepare(Prepare::H100)),
                cx,
            ));
        }
        panel = panel.child(UiSurface::divider(cx)).child(actions
            .child(Self::search_h100(H100_ID, disabled, cx))
            .child(self.open_chain(H100_ID.into(),disabled)))
            .child(UiSurface::quiet_wrap(H100_QUESTION,cx))
            .child(UiSurface::quiet_wrap(concat!("Ornn’s final daily prices decide the March average. ",
                "This example follows Polymarket rules. Search Coinbase separately for a listing."),cx));
        if let Some(w) = &desk.h100 {
            panel = panel.child(Self::watch_details(w, cx));
        }
        panel
    }

    fn search_h100(id: &str, disabled: bool, cx: &mut Context<Self>) -> Button {
        Self::prediction_read(
            format!("predict-h100-search-{id}"),
            "Find H100 on Coinbase",
            Action::Search("H100 GPU rental".into()),
            disabled,
            cx,
        )
    }

    fn watch_actions(
        &self,
        w: &Watch,
        selected: bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut actions = UiSurface::row_wrap();
        if w.claim == H100_QUESTION && w.contract.is_none() {
            actions = actions.child(Self::search_h100(&w.id.to_string(), disabled, cx));
        }
        if let Some(c) = &w.contract
            && c.expires_at > chrono::Utc::now()
        {
            actions = actions.child(Self::prediction_read(
                format!("reprice-{}", w.id),
                if selected {
                    "Refresh price & evidence".into()
                } else {
                    format!("Check Coinbase · {}", c.symbol)
                },
                Action::Reprice(w.id),
                disabled,
                cx,
            ));
        }
        actions = actions.child(self.open_chain(w.id.to_string(), disabled));
        if !disabled {
            actions = actions.child(Self::quill_control(
                format!("prepare-stop-{}", w.id),
                "Stop watch",
                Btn::Ghost,
                Markets(Change::Prepare(Prepare::Stop(w.id))),
                cx,
            ));
        }
        actions
    }

    fn watch_review(review: &Review, disabled: bool, busy: bool, cx: &mut Context<Self>) -> Div {
        let (name, text, detail, action) = match review {
            Review::Start(plan) if plan.question == H100_QUESTION && plan.contract.is_none() => (
                "Watch H100 on paper", plan.question.clone(),
                concat!("Chainagent checks Ornn’s final daily prices through April 7, 2027 in New York. ",
                    "The research model and web search see this question. ",
                    "Your private watch runs while Cloak is closed. It is independent of Coinbase.").into(),
                "Start paper watch",
            ),
            Review::Start(plan) => (
                "Review paper watch",
                plan.question.clone(),
                format!(concat!("Chainagent will check public sources through {} UTC, even with Cloak closed. ",
                    "The model receives the question and terms below. Web search uses the question. ",
                    "Your chats, Coinbase account and paper amounts stay here."), plan.until),
                "Start paper watch",
            ),
            Review::Stop(w) => (
                "Stop monitoring?", w.claim.clone(),
                "This clears the agent’s readings and ends scheduled checks. Your chain stays in Chainagent.".into(), "Stop and clear",
            ),
        };
        let mut buttons = UiSurface::row_wrap().child(Self::prediction_read(
            "predict-confirm",
            action,
            Action::Confirm(review.token()),
            disabled,
            cx,
        ));
        if !busy {
            buttons = buttons.child(Self::quill_control(
                "predict-cancel",
                "Cancel",
                Btn::Ghost,
                Markets(Change::Prepare(Prepare::Cancel)),
                cx,
            ));
        }
        let mut panel = UiSurface::col()
            .child(UiSurface::heading_sm(name))
            .child(UiSurface::selectable_text("predict-disclosure", text, cx))
            .child(UiSurface::quiet_wrap(detail, cx));
        if let Review::Start(plan) = review
            && let Some(c) = &plan.contract
        {
            panel = panel
                .child(UiSurface::heading_xs(format!(
                    "Coinbase · {} · {} · {}",
                    c.event, c.symbol, c.outcome
                )))
                .child(UiSurface::quiet_wrap(
                    format!(
                        "Expires {} UTC · {}",
                        c.expires_at.format("%Y-%m-%d %H:%M"),
                        c.rules
                    ),
                    cx,
                ));
        }
        panel.child(buttons)
    }

    fn contract_detail(
        &self,
        d: &Desk,
        q: &cloak_desktop_service::domains::quill::products::Quote,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let stamp = q.price_label();
        let mut card = UiSurface::col()
            .child(UiSurface::heading_sm(q.name.clone()))
            .child(UiSurface::quiet_wrap(
                format!(
                    "{} · {} · Expires {} UTC",
                    q.symbol,
                    q.outcome.as_deref().unwrap_or("Event contract"),
                    q.expires.format("%b %-d, %Y %H:%M")
                ),
                cx,
            ))
            .child(UiSurface::heading_xs(stamp))
            .child(UiSurface::quiet_wrap(
                q.rules.clone().unwrap_or_else(|| {
                    "No settlement rules returned. Track a separate public question instead.".into()
                }),
                cx,
            ));
        if let Some(w) = d.selected_watch() {
            return card
                .child(Self::watch_details(w, cx))
                .child(self.watch_actions(w, true, disabled, cx));
        } else if q.open && q.rules.is_some() && q.expires > chrono::Utc::now() && !disabled {
            card = card.child(UiSurface::row_wrap().child(Self::quill_control(
                "predict-review-contract",
                "Review paper watch",
                Btn::Secondary,
                Markets(Change::Prepare(Prepare::Contract(q.symbol.clone()))),
                cx,
            )));
        } else if !q.open {
            card = card.child(UiSurface::quiet_wrap(
                "Contract closed or status unavailable.",
                cx,
            ));
        }
        card.child(UiSurface::row_wrap().child(Self::prediction_read(
            "refresh-contract",
            "Refresh quote",
            Action::Price(q.symbol.clone()),
            disabled,
            cx,
        )))
    }

    fn watch_details(w: &Watch, cx: &App) -> Div {
        let estimate = w
            .estimate
            .map(|n| match w.prior {
                Some(old) => format!(" · Paper Yes {old}% → {n}%"),
                None => format!(" · Paper Yes {n}%"),
            })
            .unwrap_or_default();
        let mut card =
            UiSurface::col().child(UiSurface::heading_xs(format!("{}{estimate}", w.status)));
        for line in [&w.index, &w.note, &w.observation].into_iter().flatten() {
            card = card.child(UiSurface::quiet_wrap(line.clone(), cx));
        }
        if let Some(focus) = &w.looking_for {
            card = card.child(UiSurface::quiet_wrap(format!("Looking for · {focus}"), cx));
        }
        if !w.feeds.is_empty() {
            card = card.child(UiSurface::quiet_wrap(w.feeds.clone(), cx));
        }
        let mut times = Vec::new();
        if let Some(t) = w.checked {
            times.push(format!("Checked {} UTC", t.format("%b %-d, %H:%M")));
        }
        if let Some(t) = w.next {
            times.push(format!("Next {} UTC", t.format("%b %-d, %H:%M")));
        }
        if let Some(end) = w.cutoff {
            times.push(format!("Ends {} UTC", end.format("%b %-d, %Y %H:%M")));
        } else {
            times.push(format!("Through {}", w.until));
        }
        card.child(UiSurface::quiet_wrap(times.join(" · "), cx))
    }
}
