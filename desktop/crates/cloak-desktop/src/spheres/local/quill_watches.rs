//! Owner-only controls for Coinbase reads and Chainagent paper watches.
use super::{quill_assist::Page, state::local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::predict::{Feed, issuer};
use cloak_desktop_service::domains::quill::{
    QuillAction::Markets,
    chains::{H100_ID, H100_QUESTION, Watch, h100_cutoff},
    daily::{
        Board, Change,
        desk::{Action, Desk, Mode, Prepare, Review},
    },
};

use cloak_platform::chrome::{CloakDestination, RegentsSubRoute};
use cloak_ui_kit::{BrandMark, Btn, InputCap, UiSurface as Ui};
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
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
    fn prepare_watch(plan: Prepare, mode: Mode, cx: &mut Context<Self>) -> Button {
        let (id, text, style) = match &plan {
            Prepare::Question(..) => ("predict-plan".into(), "Review question", Btn::Secondary),
            Prepare::H100 => ("track-h100".into(), "Watch H100", Btn::Secondary),
            Prepare::Contract(_) => (
                "predict-review-contract".into(),
                "Review in Chainagent",
                Btn::Secondary,
            ),
            Prepare::Stop(id) => (format!("prepare-stop-{id}"), "Stop watch", Btn::Ghost),
            Prepare::Cancel => ("predict-cancel".into(), "Cancel", Btn::Ghost),
        };
        let label = match (&plan, mode) {
            (Prepare::H100 | Prepare::Question(..), Mode::Predict) => "Review in Chainagent",
            _ => text,
        };
        Self::quill_control(id, label, style, Markets(Change::Prepare(plan)), cx)
    }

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
        let read = cx.listener(move |this, _, _, cx| this.run_prediction_read(action.clone(), cx));
        Btn::of(id, text, style, disabled, read)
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
            return Ui::quiet("Unavailable while locked or in Paranoid Mode.", cx)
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
        let query = self.predict_query(mode, cx);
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
        let padding = if first {
            window.viewport_size().height * 0.17
        } else {
            px(28.)
        };
        let mut body = Ui::col()
            .w_full()
            .max_w(rems(42.))
            .gap_4()
            .flex_shrink_0()
            .pt(padding);
        let notice = state.read(cx).quill_notice.clone();
        let notices = [&notice, &b.blocked, &d.notice, &b.error];
        for text in notices.into_iter().flatten() {
            let message = text.trim_start_matches("operation cannot execute: ");
            body = body.child(Ui::quiet_wrap(message.to_owned(), cx));
        }
        let failed = b.error.is_some() || d.notice.is_some();
        if mode == Mode::Coinbase && failed && b.blocked.is_none() {
            let hint =
                "Open Cloak {Predict} to discover public Kalshi markets without a Coinbase login.";
            body = body.child(Ui::quiet_wrap(hint, cx));
        }
        let subhead = |title: &'static str, cx: &mut Context<Self>| {
            let back = Page::Home.button("predict-done", "Done", mode, cx);
            Ui::bar()
                .justify_between()
                .child(Ui::heading_sm(title))
                .child(back)
        };
        if let Some(review) = &d.review {
            body = body.child(Self::watch_review(review, disabled, b.busy, cx));
        } else if mode.markets() && v.paused {
            let resume = Self::pause_discovery(false, cx);
            body = body
                .child(Ui::heading_sm("Local discovery is paused"))
                .child(Ui::quiet_wrap("Your Chainagent watches keep running.", cx))
                .child(Ui::row_wrap().child(resume));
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
                body = body.child(Ui::quiet_wrap(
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
                        let coinbase = "Check event rules and prices on Coinbase.";
                        let watch =
                            "Your agent follows public sources, even while Cloak is closed.";
                        let predict = "Match your words or model replies to public markets on this device. Choose a chat in Options.";
                        let (heading, hint, color) = match mode {
                            Mode::Coinbase => ("Find a market", coinbase, 0x0A84FF),
                            Mode::Chainagent => ("What should I watch?", watch, 0x16B28A),
                            Mode::Predict => ("Match your forecasts", predict, 0x7775EE),
                        };
                        let header = Ui::col()
                            .items_center()
                            .gap_2()
                            .child(BrandMark::crown(48., rgb(color).into()))
                            .child(div().text_2xl().font_semibold().child(heading))
                            .child(Ui::quiet_wrap(hint, cx).text_center());
                        body = body.child(header);
                    }
                    body =
                        body.child(self.prediction_input(b, mode, disabled || started, window, cx));
                    if (b.busy || started) && !discovering {
                        body = body.child(Ui::quiet("Checking for updates…", cx));
                    } else if let Some(account) = &d.account {
                        body = body.child(Ui::quiet_wrap(account.clone(), cx));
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
        Ui::v_scroll((scroll_id, mode as usize))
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
        if let Some(fields) = state.read(cx).quill_question[mode as usize].clone() {
            return fields;
        }
        let query = cx.new(|cx| InputCap::capped_input(window, cx, prompt, 300));
        let date = cx.new(|cx| InputCap::capped_input(window, cx, "30 days", 10));
        for field in [&query, &date] {
            let search = mode == Mode::Coinbase && field == &query;
            cx.subscribe(field, move |this, field, ev: &InputEvent, cx| match ev {
                InputEvent::Change => this.update_local_ui(cx, |ui| {
                    ui.quill_notice = None;
                    if mode == Mode::Predict {
                        ui.quill_markets_scroll = None;
                    }
                }),
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } if search
                    && this.quill_display(mode, cx).is_some_and(|v| {
                        !v.paused && !v.board.busy && v.board.blocked.is_none()
                    }) =>
                {
                    this.search_coinbase(&field.read(cx).value(), cx);
                }
                _ => {}
            })
            .detach();
        }
        let fields = (query, date);
        state.update(cx, |ui, _| {
            ui.quill_question[mode as usize] = Some(fields.clone())
        });
        fields
    }

    fn predict_query(&self, mode: Mode, cx: &mut App) -> String {
        local_ui_entity(&self.window_id, cx).read(cx).quill_question[mode as usize]
            .as_ref()
            .map(|(q, _)| q.read(cx).value().trim().to_owned())
            .unwrap_or_default()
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
        let mut panel = Ui::col().gap_3().child(
            Input::new(&query)
                .id("predict-topic")
                .aria_label(prompt)
                .cleanable(true)
                .large()
                .w_full(),
        );
        if mode == Mode::Predict && link_input(&text) {
            let options = Page::Options.button("predict-options", "Options", mode, cx);
            let Some(id) = issuer::event_id(&text) else {
                let hint =
                    "Paste a Coinbase event link with a Kalshi ID, or clear the field to search.";
                return panel
                    .child(Ui::quiet_wrap(hint, cx))
                    .child(Ui::row_wrap().child(options));
            };
            let (label, hint) = if b.feed == Feed::Link && b.rows.iter().any(|r| r.id == id) {
                (
                    "Refresh public event",
                    "Only the event ID goes to Kalshi. Chat matching stays on this device.",
                )
            } else {
                (
                    "Match public event",
                    "Send only the event ID to Kalshi. This replaces today’s list with one public contract.",
                )
            };
            let event = Action::PublicEvent(text);
            let read = Self::prediction_read("predict-public", label, event, disabled, cx);
            return panel
                .child(Ui::quiet_wrap(hint, cx))
                .child(Ui::row_wrap().child(read).child(options));
        }
        let mut main = Ui::row_wrap();
        if mode == Mode::Predict {
            let label = match b.feed {
                Feed::Public => "Refresh public markets",
                _ => "Discover markets",
            };
            let discover =
                Self::prediction_read("discover-markets", label, Action::Discover, disabled, cx);
            main = main.child(discover);
        } else if mode == Mode::Coinbase {
            let too_long = text.chars().count() > 240;
            if too_long {
                let hint = "Use 240 characters or fewer to search Coinbase.";
                panel = panel.child(Ui::quiet_wrap(hint, cx));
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
                let search = move |this: &mut Self, cx: &mut Context<Self>| {
                    let term = field.read(cx).value();
                    this.search_coinbase(&term, cx);
                };
                let blocked = disabled || too_long;
                Btn::v_primary("predict-search", "Search Coinbase", blocked, search, cx)
            };
            main = main.child(search.small().h_8());
        }
        if !text.is_empty() {
            let deadline = date.clone();
            let style = if mode.markets() {
                Btn::Secondary
            } else {
                Btn::Primary
            };
            let ask = cx.listener(move |this, _, _, cx| {
                let topic = query.read(cx).value();
                let until = deadline.read(cx).value();
                this.open_ai_draft(mode, &topic, &until, cx);
            });
            main = main.child(Btn::act("predict-ask", "Ask AI", style, ask).small().h_8());
        }
        let mut more = Ui::row_wrap();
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
            let mut watch = Ui::row_wrap()
                .child(Ui::quiet("Watch through", cx))
                .child(div().w(rems(9.)).child(field));
            if !disabled {
                let plan = Prepare::Question(text, through);
                watch = watch.child(Self::prepare_watch(plan, mode, cx));
            }
            panel = panel.child(watch);
        }
        panel.child(Ui::row_wrap().justify_between().child(main).child(more))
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
        let open = cx.listener(move |this, _, _, cx| this.run_prediction_read(action.clone(), cx));
        let text = div().flex_1().min_w_0().truncate().child(title.clone());
        let row = h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(text)
            .child(Ui::quiet("›", cx));
        Btn::interactive(key, open)
            .ghost()
            .disabled(disabled)
            .accessibility_label(label)
            .tooltip(title)
            .w_full()
            .h_9()
            .child(row)
    }

    fn prediction_results(&self, board: &Board, mode: Mode, cx: &mut Context<Self>) -> Div {
        let desk = &board.desk;
        let disabled = board.busy || board.blocked.is_some();
        let mut panel = Ui::col();
        if desk.browsing() && !board.busy {
            let action = Markets(Change::Back);
            let back = Self::quill_control("predict-back", "← Back", Btn::Ghost, action, cx);
            panel = panel.child(Ui::row_wrap().child(back));
        }
        if let Some(quote) = &desk.quote {
            panel = panel.child(self.contract_detail(desk, quote, mode, disabled, cx));
        } else if desk.browsing() {
            let listing = desk.listing.as_ref();
            let items = if let Some(list) = listing {
                panel = panel.child(Ui::heading_sm(list.event.name.clone()));
                &list.contracts[..]
            } else {
                desk.results.as_deref().unwrap_or_default()
            };
            if items.is_empty()
                && let Some(list) = listing
                && let Some(rules) = &list.kalshi_rules
            {
                let id = &list.event.id;
                let closes = list.closes.with_timezone(&chrono::Local);
                let caption = format!("{id} · Closes {}", closes.format("%b %-d, %Y %H:%M %Z"));
                let note = "Coinbase returned event rules without a separate price.";
                let key = format!("predict-event-rules-{id}");
                panel = panel
                    .child(Ui::quiet_wrap(caption, cx))
                    .child(Ui::selectable_text(key, rules.clone(), cx))
                    .child(Ui::quiet_wrap(note, cx));
                let link = format!("https://www.coinbase.com/predictions/event/{id}");
                if issuer::event_id(&link).is_some() && list.closes > chrono::Utc::now() {
                    let draft = self.predict_query(Mode::Predict, cx);
                    let keep = !draft.is_empty() && issuer::event_id(&draft) != Some(id.as_str());
                    let label = if keep {
                        "Copy event link"
                    } else {
                        "Open in Cloak {Predict}"
                    };
                    let open = cx.listener(move |this, _, w, cx| {
                        if !this.quill_editable(cx) {
                            return;
                        }
                        if keep {
                            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                            let hint = "Link copied. Your Predict draft is unchanged.";
                            this.update_local_ui(cx, |ui| ui.quill_notice = Some(hint.into()));
                            return;
                        }
                        let (topic, _) =
                            this.prediction_fields(Mode::Predict, PREDICT_PROMPT, w, cx);
                        topic.update(cx, |s, cx| s.set_value(link.clone(), w, cx));
                        this.show_predict_page(Mode::Predict, Page::Home, cx);
                        let predict =
                            CloakDestination::regents_item(RegentsSubRoute::Predict, "cloak");
                        this.navigate_destination(predict, w, cx);
                    });
                    let button = Btn::act("predict-open-public", label, Btn::Secondary, open);
                    panel = panel.child(Ui::row_wrap().child(button));
                }
            } else if items.is_empty() {
                let empty = if listing.is_some() {
                    "Coinbase returned no separate contracts for this event."
                } else {
                    "No Coinbase prediction events found."
                };
                panel = panel.child(Ui::quiet(empty, cx));
            } else {
                panel = panel.child(Ui::heading_xs(if listing.is_some() {
                    "Select an outcome for rules and pricing"
                } else {
                    "Coinbase markets"
                }));
            }
            for item in items {
                let id = item.id.clone();
                let (key, title, action) = if listing.is_some() {
                    let title = format!("{} · {id}", item.name);
                    (format!("price-{id}"), title, Action::Price(id))
                } else {
                    (format!("found-{id}"), item.name.clone(), Action::Open(id))
                };
                let row = Self::market_link(key, title, action, disabled, cx);
                panel = panel.child(row);
            }
            if listing.is_some_and(|l| l.more) {
                panel = panel.child(Ui::quiet("Showing the first 100 contracts.", cx));
            }
        }
        if let Some(watches) = &desk.watches {
            if watches.is_empty() && !desk.browsing() {
                panel = panel.child(Ui::quiet("You have no active watches.", cx));
            }
            let selected = desk.selected_watch().map(|w| w.id);
            for w in watches.iter().filter(|w| Some(w.id) != selected) {
                panel = panel
                    .child(Ui::divider(cx))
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
        let mut panel = Ui::col()
            .gap_3()
            .child(div().text_xl().font_semibold().child(H100_QUESTION));
        if mode.markets() {
            panel = panel.child(self.paper_h100(board, disabled, cx));
        }
        if mode.watches() {
            let label = "Check Chainagent";
            let check = Self::prediction_read("predict-h100", label, Action::H100, disabled, cx);
            let mut actions = Ui::row_wrap().child(check);
            if desk.can_try_h100() && !disabled && chrono::Utc::now() < h100_cutoff() {
                actions = actions.child(Self::prepare_watch(Prepare::H100, mode, cx));
            }
            panel = panel.child(actions.child(Self::open_chain(H100_ID, disabled, cx)));
            if let Some(w) = &desk.h100 {
                panel = panel.child(Self::watch_details(w, cx));
            }
        }
        panel
    }

    fn watch_actions(
        &self,
        w: &Watch,
        mode: Mode,
        selected: bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut actions = Ui::row_wrap();
        if mode.markets() && w.claim == H100_QUESTION && w.contract.is_none() {
            let id = format!("predict-h100-search-{}", w.id);
            let search = Action::Search("H100 GPU rental".into());
            let find = Self::prediction_read(id, "Find H100 on Coinbase", search, disabled, cx);
            actions = actions.child(find);
        }
        if mode.markets()
            && let Some(c) = &w.contract
            && c.expires_at > chrono::Utc::now()
        {
            let id = format!("reprice-{}", w.id);
            let label = if selected {
                "Refresh price & evidence".into()
            } else {
                format!("Check Coinbase · {}", c.symbol)
            };
            let refresh = Action::Reprice(w.id);
            actions = actions.child(Self::prediction_read(id, label, refresh, disabled, cx));
        }
        let id = format!("refine-{}", w.id);
        let ask = Self::refine_prediction(id, mode, w.claim.clone(), w.until.to_string(), cx);
        actions = actions
            .child(ask)
            .child(Self::open_chain(&w.id.to_string(), disabled, cx));
        if !disabled && mode == Mode::Chainagent {
            actions = actions.child(Self::prepare_watch(Prepare::Stop(w.id), mode, cx));
        }
        actions
    }

    fn watch_review(review: &Review, disabled: bool, busy: bool, cx: &mut Context<Self>) -> Div {
        let (name, text, detail, action) = review.summary();
        let confirm = Action::Confirm(review.token());
        let button = Self::prediction_read("predict-confirm", action, confirm, disabled, cx);
        let mut buttons = Ui::row_wrap().child(button);
        if !busy {
            buttons = buttons.child(Self::prepare_watch(Prepare::Cancel, Mode::Chainagent, cx));
        }
        Ui::col()
            .gap_3()
            .child(div().text_xl().font_semibold().child(name))
            .child(Ui::selectable_text(
                "predict-disclosure",
                text.to_owned(),
                cx,
            ))
            .child(Ui::quiet_wrap(detail, cx))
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
        let question = d.public_question(q);
        let mut card = Ui::col()
            .child(div().text_lg().font_semibold().child(question.clone()))
            .child(Ui::quiet_wrap(q.description(), cx))
            .child(Ui::heading_sm(q.price_label()))
            .child(Ui::quiet_wrap(rules.to_owned(), cx));
        if let Some(w) = d.selected_watch() {
            return card
                .child(Self::watch_details(w, cx))
                .child(self.watch_actions(w, mode, true, disabled, cx));
        } else if !q.open || q.expires <= chrono::Utc::now() {
            card = card.child(Ui::quiet_wrap("Contract closed or status unavailable.", cx));
        } else if let Some(hint) = d.contract_hint {
            card = card.child(Ui::quiet_wrap(hint, cx));
        } else if q.rules.is_some() && !disabled {
            let review = Self::prepare_watch(Prepare::Contract(q.symbol.clone()), mode, cx);
            card = card.child(Ui::row_wrap().child(review));
        }
        let id = "predict-refine-market";
        let ask = Self::refine_prediction(id, mode, question, String::new(), cx);
        let price = Action::Price(q.symbol.clone());
        let refresh =
            Self::prediction_read("refresh-contract", "Refresh quote", price, disabled, cx);
        card.child(Ui::row_wrap().child(ask).child(refresh))
    }

    fn watch_details(w: &Watch, cx: &App) -> Div {
        Ui::col()
            .child(Ui::heading_sm(w.status_label()))
            .children(w.details().into_iter().map(|line| Ui::quiet_wrap(line, cx)))
    }
}
