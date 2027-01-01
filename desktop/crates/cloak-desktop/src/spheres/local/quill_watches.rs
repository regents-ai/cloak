//! Owner-only controls for Coinbase reads and Chainagent paper watches.
use super::{quill_assist::Page, state::local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::predict::{Feed, issuer};
use cloak_desktop_service::domains::quill::{
    QuillAction::{self, Markets},
    chains::{H100_ID, H100_QUESTION, Watch, h100_cutoff},
    daily::{
        Board, Change,
        desk::{Action, Desk, Mode, Prepare, Review},
    },
};

use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
use cloak_ui_kit::{BrandMark, Btn, InputCap, UiSurface};
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{base::StyledExt as _, *};

const PREDICT_PROMPT: &str = "Filter or paste a Coinbase link";

fn link_input(text: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    text.contains("://")
        || text.starts_with("https:")
        || text.starts_with("http:")
        || text.starts_with("www.")
        || text.starts_with("coinbase.com/")
}

impl WorkspaceWindow {
    pub(super) fn prediction_read(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        action: Action,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let style = if matches!(action, Action::Confirm(_) | Action::PaperH100) {
            Btn::Primary
        } else {
            Btn::Secondary
        };
        Btn::view(
            id,
            text,
            style,
            disabled,
            move |this: &mut Self, cx| this.run_prediction_read(action.clone(), cx),
            cx,
        )
    }

    fn run_prediction_read(&self, action: Action, cx: &mut Context<Self>) {
        let home = matches!(action, Action::Confirm(_) | Action::Search(_));
        let started = self.start_prediction_read(action, cx);
        self.update_local_ui(cx, |ui| {
            if !started {
                ui.quill_notice = Some("Couldn’t start the request. Try again in a moment.".into());
                return;
            }
            ui.quill_notice = None;
            if home && let Some(mode) = ui.quill_mode {
                ui.predict_page[mode as usize] = Page::Home;
            }
        });
    }

    fn open_chain(id: &str, disabled: bool, cx: &Context<Self>) -> Button {
        Self::external_url_btn(
            (format!("chain-{id}"), "Open chain", "predict-chain"),
            format!("https://chainagent.ai/chains/{id}"),
            disabled,
            cx,
        )
    }

    pub(super) fn predict_page(
        &self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(v) = self.quill_display(mode, cx) else {
            return UiSurface::quiet("Unavailable while locked or in Paranoid Mode.", cx)
                .into_any_element();
        };
        let state = local_ui_entity(&self.window_id, cx);
        let page = state.read(cx).predict_page[mode as usize].clone();
        let scroll_id = match &page {
            Page::Home => "quill-predict",
            Page::Assist(..) => "predict-assist",
            Page::Options => "predict-settings",
            Page::Example => "predict-sample",
        };
        let query = state.read(cx).quill_question[mode as usize]
            .as_ref()
            .map(|(q, _)| q.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let link = mode == Mode::Predict && link_input(&query);
        let b = &v.board;
        let d = &b.desk;
        let disabled = b.busy || b.blocked.is_some();
        let first = !b.busy
            && b.loaded.is_none()
            && !d.browsing()
            && d.watches.is_none()
            && d.review.is_none()
            && matches!(page, Page::Home);
        let mut body = UiSurface::col()
            .w_full()
            .max_w(rems(42.))
            .gap_4()
            .flex_shrink_0()
            .pt(if first {
                window.viewport_size().height * 0.17
            } else {
                px(28.)
            });
        let notice = state.read(cx).quill_notice.clone();
        for message in [&notice, &b.blocked, &d.notice, &b.error]
            .into_iter()
            .flatten()
        {
            body = body.child(UiSurface::quiet_wrap(
                message
                    .trim_start_matches("operation cannot execute: ")
                    .to_owned(),
                cx,
            ));
        }
        if mode == Mode::Coinbase
            && (b.error.is_some() || d.notice.is_some())
            && b.blocked.is_none()
        {
            body = body.child(UiSurface::quiet_wrap(
                "Open Cloak {Predict} to discover public Kalshi markets without a Coinbase login.",
                cx,
            ));
        }
        let subhead = |title: &'static str, cx: &mut Context<Self>| {
            let back = Page::Home.button("predict-done", "Done", mode, cx);
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::heading_sm(title))
                .child(back)
        };
        if let Some(review) = &d.review {
            body = body.child(Self::watch_review(review, disabled, b.busy, cx));
        } else if mode.markets() && v.paused {
            body = body
                .child(UiSurface::heading_sm("Local discovery is paused"))
                .child(UiSurface::quiet_wrap(
                    "Your Chainagent watches keep running.",
                    cx,
                ))
                .child(UiSurface::row_wrap().child(Self::quill_control(
                    "quill-pause",
                    "Resume discovery",
                    Btn::Primary,
                    QuillAction::Pause(false),
                    cx,
                )));
        } else {
            let started = b.refresh_due.as_ref().is_some_and(|action| {
                let due = if matches!(action, Action::Discover) {
                    v.enabled_chats > 0 && matches!(page, Page::Home | Page::Options)
                } else {
                    matches!(page, Page::Home)
                };
                !link && due && self.start_prediction_read(action.clone(), cx)
            });
            let discovering = mode == Mode::Predict
                && (b.discovering || (started && matches!(b.refresh_due, Some(Action::Discover))));
            if discovering {
                body = body.child(UiSurface::quiet_wrap(
                    "Checking public Kalshi markets. This takes about a minute. You can keep chatting.",
                    cx,
                ));
            }
            match page {
                Page::Assist(brief, reply) => {
                    body = body.child(self.predict_assist(brief, reply, cx))
                }
                Page::Options => {
                    body = body
                        .child(subhead("Prediction options", cx))
                        .child(self.prediction_options(&v, window, cx))
                }
                Page::Example => {
                    body = body
                        .child(subhead("H100 rental prices", cx))
                        .child(self.h100_example(b, mode, disabled, cx))
                }
                Page::Home => {
                    if first {
                        let (heading, hint, color) = match mode {
                            Mode::Coinbase => (
                                "Find a market",
                                "Check event rules and prices on Coinbase.",
                                0x0A84FF,
                            ),
                            Mode::Chainagent => (
                                "What should I watch?",
                                "Your agent follows public sources, even while Cloak is closed.",
                                0x16B28A,
                            ),
                            Mode::Predict => (
                                "Match your forecasts",
                                "Match your words or model replies to public markets on this device. Choose a chat in Options.",
                                0x7775EE,
                            ),
                        };
                        body = body.child(
                            UiSurface::col()
                                .items_center()
                                .gap_2()
                                .child(BrandMark::crown(48., rgb(color).into()))
                                .child(div().text_2xl().font_semibold().child(heading))
                                .child(UiSurface::quiet_wrap(hint, cx).text_center()),
                        );
                    }
                    body =
                        body.child(self.prediction_input(b, mode, disabled || started, window, cx));
                    if (b.busy || started) && !discovering {
                        body = body.child(UiSurface::quiet("Checking for updates…", cx));
                    } else if let Some(account) = &d.account {
                        body = body.child(UiSurface::quiet_wrap(account.clone(), cx));
                    }
                    if !link {
                        body = body.child(self.prediction_results(b, mode, cx));
                    }
                    let same_link = b.feed == Feed::Link
                        && issuer::event_id(&query)
                            .is_some_and(|id| b.rows.iter().any(|row| row.id == id));
                    if mode.markets()
                        && b.loaded.is_some()
                        && (same_link || (!link && !d.browsing()))
                    {
                        let filter = if mode == Mode::Predict && !link {
                            &query[..]
                        } else {
                            ""
                        };
                        body = body.child(self.quill_markets(v.board, filter, window, cx));
                    }
                }
            }
        }
        UiSurface::v_scroll((scroll_id, mode as usize))
            .items_center()
            .p_5()
            .child(body)
            .into_any_element()
    }

    fn search_coinbase(&self, term: &str, cx: &mut Context<Self>) {
        let term = term.trim();
        if !term.is_empty() && term.chars().count() <= 240 {
            self.run_prediction_read(Action::Search(term.to_owned()), cx);
        }
    }

    fn prediction_fields(
        &self,
        mode: Mode,
        prompt: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Entity<InputState>) {
        let state = local_ui_entity(&self.window_id, cx);
        state.read(cx).quill_question[mode as usize]
            .clone()
            .unwrap_or_else(|| {
                let query = cx.new(|cx| InputCap::capped_input(window, cx, prompt, 300));
                let date = cx.new(|cx| InputCap::capped_input(window, cx, "30 days", 10));
                if mode == Mode::Coinbase {
                    cx.subscribe(&query, move |this, field, event: &InputEvent, cx| {
                        if matches!(
                            event,
                            InputEvent::PressEnter {
                                secondary: false,
                                shift: false
                            }
                        ) && this.quill_display(mode, cx).is_some_and(|view| {
                            !view.paused && !view.board.busy && view.board.blocked.is_none()
                        }) {
                            let term = field.read(cx).value();
                            this.search_coinbase(&term, cx);
                        }
                    })
                    .detach();
                }
                for field in [&query, &date] {
                    cx.subscribe(field, move |this, _, ev: &InputEvent, cx| {
                        if matches!(ev, InputEvent::Change) {
                            this.update_local_ui(cx, |ui| {
                                ui.quill_notice = None;
                                if mode == Mode::Predict {
                                    ui.quill_markets_scroll = None;
                                }
                            });
                        }
                    })
                    .detach();
                }
                state.update(cx, |ui, _| {
                    ui.quill_question[mode as usize] = Some((query.clone(), date.clone()))
                });
                (query, date)
            })
    }

    fn prediction_input(
        &self,
        b: &Board,
        mode: Mode,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let prompt = match mode {
            Mode::Coinbase => "Search Coinbase markets",
            Mode::Chainagent => "Enter a public question",
            Mode::Predict => PREDICT_PROMPT,
        };
        let (query, date) = self.prediction_fields(mode, prompt, window, cx);
        let text = query.read(cx).value().trim().to_owned();
        let through = date.read(cx).value().trim().to_owned();
        let mut panel = UiSurface::col().gap_3().child(
            Input::new(&query)
                .id("predict-topic")
                .aria_label(prompt)
                .cleanable(true)
                .large()
                .w_full(),
        );
        if mode == Mode::Predict && link_input(&text) {
            let Some(id) = issuer::event_id(&text) else {
                let hint =
                    "Paste a Coinbase event link with a Kalshi ID, or clear the field to search.";
                let options = Page::Options.button("predict-options", "Options", mode, cx);
                return panel
                    .child(UiSurface::quiet_wrap(hint, cx))
                    .child(UiSurface::row_wrap().child(options));
            };
            let refresh = b.feed == Feed::Link && b.rows.iter().any(|row| row.id == id);
            let label = if refresh {
                "Refresh public event"
            } else {
                "Match public event"
            };
            let hint = if refresh {
                "Only the event ID goes to Kalshi. Chat matching stays on this device."
            } else {
                "Send only the event ID to Kalshi. This replaces today’s list with one public contract."
            };
            return panel.child(UiSurface::quiet_wrap(hint, cx)).child(
                UiSurface::row_wrap()
                    .child(Self::prediction_read(
                        "predict-public",
                        label,
                        Action::PublicEvent(text),
                        disabled,
                        cx,
                    ))
                    .child(Page::Options.button("predict-options", "Options", mode, cx)),
            );
        }
        let mut main = UiSurface::row_wrap();
        if mode == Mode::Predict {
            let label = if b.feed == Feed::Public {
                "Refresh public markets"
            } else {
                "Discover markets"
            };
            main = main.child(Self::prediction_read(
                "discover-markets",
                label,
                Action::Discover,
                disabled,
                cx,
            ));
        } else if mode == Mode::Coinbase {
            let too_long = text.chars().count() > 240;
            if too_long {
                panel = panel.child(UiSurface::quiet_wrap(
                    "Use 240 characters or fewer to search Coinbase.",
                    cx,
                ));
            }
            let search = if text.is_empty() {
                let label = if b.loaded.is_some() && b.feed == Feed::Coinbase {
                    "Refresh markets"
                } else {
                    "Browse Coinbase"
                };
                Self::prediction_read("load-markets", label, Action::Catalogue, disabled, cx)
            } else {
                let field = query.clone();
                Btn::v_primary(
                    "predict-search",
                    "Search Coinbase",
                    disabled || too_long,
                    move |this: &mut Self, cx| {
                        let term = field.read(cx).value();
                        this.search_coinbase(&term, cx);
                    },
                    cx,
                )
            };
            main = main.child(search.small().h_8());
        }
        if !text.is_empty() {
            let deadline = date.clone();
            main = main.child(
                Btn::v_win_act(
                    "predict-ask",
                    "Ask AI",
                    if mode.markets() {
                        Btn::Secondary
                    } else {
                        Btn::Primary
                    },
                    move |this: &mut Self, _, cx| {
                        let topic = query.read(cx).value();
                        let until = deadline.read(cx).value();
                        this.open_ai_draft(mode, &topic, &until, cx);
                    },
                    cx,
                )
                .small()
                .h_8(),
            );
        }
        let mut more = UiSurface::row_wrap();
        if mode.watches() {
            let label = if mode == Mode::Predict {
                "Load Chainagent evidence"
            } else {
                "My watches"
            };
            let sync = Self::prediction_read("predict-sync", label, Action::Sync, disabled, cx);
            more = more.child(sync);
        }
        if (mode.markets() || b.desk.can_try_h100())
            && !b.desk.browsing()
            && (text.is_empty() || text.to_ascii_lowercase().contains("h100"))
        {
            let example = Page::Example.button("predict-example", "Try H100", mode, cx);
            more = more.child(example);
        }
        if mode.markets() {
            more = more.child(Page::Options.button("predict-options", "Options", mode, cx));
        }
        if mode.watches() && !text.is_empty() {
            let field = Input::new(&date)
                .id("predict-date")
                .aria_label("Last day to watch in UTC, YYYY-MM-DD")
                .small();
            let mut watch = UiSurface::row_wrap()
                .child(UiSurface::quiet("Watch through", cx))
                .child(div().w(rems(9.)).child(field));
            if !disabled {
                let plan = Markets(Change::Prepare(Prepare::Question(text, through)));
                watch = watch.child(Self::quill_control(
                    "predict-plan",
                    if mode == Mode::Predict {
                        "Review in Chainagent"
                    } else {
                        "Review question"
                    },
                    Btn::Secondary,
                    plan,
                    cx,
                ));
            }
            panel = panel.child(watch);
        }
        panel.child(
            UiSurface::row_wrap()
                .justify_between()
                .child(main)
                .child(more),
        )
    }

    pub(super) fn market_link(
        key: String,
        title: String,
        action: Action,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let label = if matches!(action, Action::Price(_)) {
            format!("Rules and price for {title}")
        } else {
            format!("View outcomes for {title}")
        };
        Btn::interactive(
            key,
            cx.listener(move |this, _, _, cx| {
                this.run_prediction_read(action.clone(), cx);
            }),
        )
        .ghost()
        .disabled(disabled)
        .accessibility_label(label)
        .tooltip(title.clone())
        .w_full()
        .h_9()
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(UiSurface::quiet("›", cx)),
        )
    }

    fn prediction_results(&self, board: &Board, mode: Mode, cx: &mut Context<Self>) -> Div {
        let desk = &board.desk;
        let disabled = board.busy || board.blocked.is_some();
        let mut panel = UiSurface::col();
        if desk.browsing() && !board.busy {
            panel = panel.child(UiSurface::row_wrap().child(Self::quill_control(
                "predict-back",
                "← Back",
                Btn::Ghost,
                Markets(Change::Back),
                cx,
            )));
        }
        if let Some(quote) = &desk.quote {
            panel = panel.child(self.contract_detail(desk, quote, mode, disabled, cx));
        } else if desk.browsing() {
            let listing = desk.listing.as_ref();
            let items = if let Some(list) = listing {
                panel = panel.child(UiSurface::heading_sm(list.event.name.clone()));
                &list.contracts[..]
            } else {
                desk.results.as_deref().unwrap_or_default()
            };
            if items.is_empty()
                && let Some(list) = listing
                && let Some(rules) = &list.kalshi_rules
            {
                let closes = list
                    .closes
                    .with_timezone(&chrono::Local)
                    .format("%b %-d, %Y %H:%M %Z")
                    .to_string();
                panel = panel
                    .child(UiSurface::quiet_wrap(
                        format!("{} · Closes {closes}", list.event.id),
                        cx,
                    ))
                    .child(UiSurface::selectable_text(
                        format!("predict-event-rules-{}", list.event.id),
                        rules.clone(),
                        cx,
                    ))
                    .child(UiSurface::quiet_wrap(
                        "Coinbase returned event rules without a separate price.",
                        cx,
                    ));
                let link = format!(
                    "https://www.coinbase.com/predictions/event/{}",
                    list.event.id
                );
                if issuer::event_id(&link).is_some() && list.closes > chrono::Utc::now() {
                    let has_draft = local_ui_entity(&self.window_id, cx).read(cx).quill_question
                        [Mode::Predict as usize]
                        .as_ref()
                        .is_some_and(|(q, _)| {
                            let text = q.read(cx).value();
                            !text.trim().is_empty()
                                && issuer::event_id(&text) != Some(list.event.id.as_str())
                        });
                    panel = panel.child(UiSurface::row_wrap().child(Btn::act(
                        "predict-open-public",
                        if has_draft {
                            "Copy event link"
                        } else {
                            "Open in Cloak {Predict}"
                        },
                        Btn::Secondary,
                        cx.listener(move |this, _, w, cx| {
                            if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                                return;
                            }
                            if has_draft {
                                cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                                this.update_local_ui(cx, |ui| {
                                    ui.quill_notice =
                                        Some("Link copied. Your Predict draft is unchanged.".into())
                                });
                                return;
                            }
                            let (query, _) =
                                this.prediction_fields(Mode::Predict, PREDICT_PROMPT, w, cx);
                            query.update(cx, |s, cx| s.set_value(link.clone(), w, cx));
                            this.update_local_ui(cx, |ui| {
                                ui.predict_page[Mode::Predict as usize] = Page::Home
                            });
                            this.navigate_destination(
                                CloakDestination::regents_item(RegentsSubRoute::Predict, "cloak"),
                                w,
                                cx,
                            );
                        }),
                    )));
                }
            } else if items.is_empty() {
                let empty = if listing.is_some() {
                    "Coinbase returned no separate contracts for this event."
                } else {
                    "No Coinbase prediction events found."
                };
                panel = panel.child(UiSurface::quiet(empty, cx));
            } else {
                panel = panel.child(UiSurface::heading_xs(if listing.is_some() {
                    "Select an outcome for rules and pricing"
                } else {
                    "Coinbase markets"
                }));
            }
            for item in items {
                let id = item.id.clone();
                let (key, title, action) = if listing.is_some() {
                    (
                        format!("price-{id}"),
                        format!("{} · {id}", item.name),
                        Action::Price(id),
                    )
                } else {
                    (format!("found-{id}"), item.name.clone(), Action::Open(id))
                };
                let row = Self::market_link(key, title, action, disabled, cx);
                panel = panel.child(row);
            }
            if listing.is_some_and(|l| l.more) {
                panel = panel.child(UiSurface::quiet("Showing the first 100 contracts.", cx));
            }
        }
        if let Some(watches) = &desk.watches {
            if watches.is_empty() && !desk.browsing() {
                panel = panel.child(UiSurface::quiet("You have no active watches.", cx));
            }
            let selected = desk.selected_watch().map(|w| w.id);
            for w in watches.iter().filter(|w| Some(w.id) != selected) {
                panel = panel
                    .child(UiSurface::divider(cx))
                    .child(div().text_lg().font_semibold().child(w.claim.clone()))
                    .child(Self::watch_details(w, cx))
                    .child(self.watch_actions(w, mode, false, disabled, cx));
            }
        }
        panel
    }

    fn h100_example(
        &self,
        board: &Board,
        mode: Mode,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let desk = &board.desk;
        let mut panel = UiSurface::col()
            .gap_3()
            .child(div().text_xl().font_semibold().child(H100_QUESTION));
        if mode.markets() {
            panel = panel.child(self.paper_h100(board, disabled, cx));
        }
        if mode.watches() {
            let mut actions = UiSurface::row_wrap().child(Self::prediction_read(
                "predict-h100",
                "Check Chainagent",
                Action::H100,
                disabled,
                cx,
            ));
            if desk.can_try_h100() && !disabled && chrono::Utc::now() < h100_cutoff() {
                actions = actions.child(Self::quill_control(
                    "track-h100",
                    if mode == Mode::Predict {
                        "Review in Chainagent"
                    } else {
                        "Watch H100"
                    },
                    Btn::Secondary,
                    Markets(Change::Prepare(Prepare::H100)),
                    cx,
                ));
            }
            panel = panel.child(actions.child(Self::open_chain(H100_ID, disabled, cx)));
            if let Some(w) = &desk.h100 {
                panel = panel.child(Self::watch_details(w, cx));
            }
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
        mode: Mode,
        selected: bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut actions = UiSurface::row_wrap();
        if mode.markets() && w.claim == H100_QUESTION && w.contract.is_none() {
            actions = actions.child(Self::search_h100(&w.id.to_string(), disabled, cx));
        }
        if mode.markets()
            && let Some(c) = &w.contract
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
        actions = actions
            .child(Self::ask_predict(
                format!("refine-{}", w.id),
                "Refine with AI",
                mode,
                w.claim.clone(),
                w.until.to_string(),
                cx,
            ))
            .child(Self::open_chain(&w.id.to_string(), disabled, cx));
        if !disabled && mode == Mode::Chainagent {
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
        let (name, text, detail, action) = review.summary();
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
        UiSurface::col()
            .gap_3()
            .child(div().text_xl().font_semibold().child(name))
            .child(UiSurface::selectable_text(
                "predict-disclosure",
                text.to_owned(),
                cx,
            ))
            .child(UiSurface::quiet_wrap(detail, cx))
            .child(buttons)
    }

    fn contract_detail(
        &self,
        d: &Desk,
        q: &cloak_desktop_service::domains::quill::products::Quote,
        mode: Mode,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let rules = q
            .rules
            .as_deref()
            .unwrap_or("No settlement rules returned.");
        let mut card = UiSurface::col()
            .child(div().text_lg().font_semibold().child(d.public_question(q)))
            .child(UiSurface::quiet_wrap(q.description(), cx))
            .child(UiSurface::heading_sm(q.price_label()))
            .child(UiSurface::quiet_wrap(rules.to_owned(), cx));
        if let Some(w) = d.selected_watch() {
            return card
                .child(Self::watch_details(w, cx))
                .child(self.watch_actions(w, mode, true, disabled, cx));
        } else if !q.open || q.expires <= chrono::Utc::now() {
            card = card.child(UiSurface::quiet_wrap(
                "Contract closed or status unavailable.",
                cx,
            ));
        } else if let Some(hint) = d.contract_hint {
            card = card.child(UiSurface::quiet_wrap(hint, cx));
        } else if q.rules.is_some() && !disabled {
            card = card.child(UiSurface::row_wrap().child(Self::quill_control(
                "predict-review-contract",
                "Review in Chainagent",
                Btn::Secondary,
                Markets(Change::Prepare(Prepare::Contract(q.symbol.clone()))),
                cx,
            )));
        }
        let ask = Self::ask_predict(
            "predict-refine-market",
            "Refine with AI",
            mode,
            d.public_question(q),
            String::new(),
            cx,
        );
        card.child(
            UiSurface::row_wrap()
                .child(ask)
                .child(Self::prediction_read(
                    "refresh-contract",
                    "Refresh quote",
                    Action::Price(q.symbol.clone()),
                    disabled,
                    cx,
                )),
        )
    }

    fn watch_details(w: &Watch, cx: &App) -> Div {
        UiSurface::col()
            .child(UiSurface::heading_sm(w.status_label()))
            .children(
                w.details()
                    .into_iter()
                    .map(|line| UiSurface::quiet_wrap(line, cx)),
            )
    }
}
