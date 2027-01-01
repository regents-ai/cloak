//! Today's read-only event list and paper budgets.
use super::{quill::Rows, state::local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::daily::desk::Action;
use cloak_desktop_service::domains::quill::{
    QuillAction::{self, Markets},
    QuillView,
    daily::{BANKROLLS, Board, Change, Feed, Lane, Limit, Row},
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute};
use cloak_ui_kit::{Btn, Format, UiSurface as Ui};
use gpui_kit::{component::button::Button, *};

mod sizing;

fn money(cents: u32) -> String {
    let dollars = Format::thousands((cents / 100).into());
    format!("${dollars}.{:02}", cents % 100)
}

impl WorkspaceWindow {
    pub(super) fn pause_discovery(pause: bool, cx: &mut Context<Self>) -> Button {
        let (text, style) = if pause {
            ("Pause discovery", Btn::Ghost)
        } else {
            ("Resume discovery", Btn::Primary)
        };
        Self::quill_control("quill-pause", text, style, QuillAction::Pause(pause), cx)
    }

    pub(super) fn start_prediction_read(&self, action: Action, cx: &mut Context<Self>) -> bool {
        if !self.quill_editable(cx) {
            return false;
        }
        let service = self.service.clone();
        let Some(mut req) = service.quill_begin_read(action) else {
            return false;
        };
        req.tab = local_ui_entity(&self.window_id, cx).read(cx).quill_mode;
        cx.background_executor()
            .spawn(async move { service.quill_refresh_markets(req) })
            .detach();
        true
    }

    fn market_row(row: &Row, online: bool, single: bool, cx: &mut Context<Self>) -> Div {
        let status = row.allocation();
        let deadline = row.deadline();
        let id = &row.id;
        let title = row.title.clone();
        let mut card = Ui::col().child(Ui::divider(cx));
        card = if online {
            let action = Action::Open(id.clone());
            let key = format!("open-market-{id}");
            card.child(Self::market_link(key, title, action, false, cx))
        } else {
            card.child(Ui::selectable_text(format!("event-{id}"), title, cx))
        };
        card = card.child(Ui::quiet(deadline, cx));
        let matched = !row.evidence.is_empty();
        if matched {
            card = card.child(Ui::heading_sm(status.clone()));
        } else if row.issuer.is_none() || single {
            card = card.child(Ui::quiet(status.clone(), cx));
        }
        if row.cents > 0 {
            let event = id.clone();
            let checked = row.issuer.as_ref().map(|s| s.checked);
            let copy = move |this: &mut Self, cx: &mut Context<Self>| {
                if !this.quill_editable(cx) {
                    return;
                }
                let same_quote = |r: &Row| {
                    r.id == event
                        && r.cents > 0
                        && r.issuer.as_ref().map(|s| s.checked) == checked
                        && r.allocation() == status
                };
                let current = this
                    .service
                    .quill_view()
                    .is_some_and(|v| !v.paused && v.board.rows.iter().any(same_quote));
                let notice = if current {
                    let source = match checked {
                        None => "Fictional sample".to_owned(),
                        Some(at) => format!(
                            "Kalshi · {} · Before fees",
                            at.format("%Y-%m-%d %H:%M:%S %z")
                        ),
                    };
                    let summary = format!("{event} · {status} · {source} · Simulation only");
                    cx.write_to_clipboard(ClipboardItem::new_string(summary));
                    "Copied the paper summary."
                } else {
                    "Estimate changed. Check the latest offer."
                };
                this.update_local_ui(cx, |ui| ui.quill_notice = Some(notice.into()));
            };
            let button = Btn::v_ghost(format!("copy-{id}"), "Copy paper summary", copy, cx);
            card = card.child(Ui::row_wrap().child(button));
        }
        for (i, e) in row.evidence.iter().enumerate() {
            let key = format!("evidence-{id}-{i}");
            let source =
                Self::quill_source(format!("source-{key}"), "Open chat", e.thread.clone(), cx);
            let ignore = Markets(Change::Ignore(e.thread.clone(), e.message));
            let omit_id = format!("ignore-{key}");
            let omit = Self::quill_control(omit_id, "Ignore message", Btn::Ghost, ignore, cx);
            card = card
                .child(Ui::heading_xs(e.label()))
                .child(Ui::quiet(e.attribution.clone(), cx).w_full())
                .child(Ui::selectable_text(key, format!("“{}”", e.quote), cx))
                .child(Ui::row_wrap().child(source).child(omit));
        }
        if let Some(snapshot) = &row.issuer {
            let price = |amount: &Option<String>, quantity: Option<u32>| {
                let Some(p) = amount else {
                    return "—".to_owned();
                };
                let p = p.strip_suffix("00").unwrap_or(p);
                match quantity {
                    Some(n) => format!("${p} × {n}"),
                    None => format!("${p}"),
                }
            };
            let time = snapshot.checked.format("%H:%M:%S");
            let last = price(&snapshot.last_price_dollars, None);
            let yes = price(&snapshot.yes_ask_dollars, snapshot.yes_quantity);
            let no = price(&snapshot.no_ask_dollars, snapshot.no_quantity);
            let quote = format!("Checked {time}  ·  Last {last}  ·  Yes ask {yes}  ·  No ask {no}");
            card = card.child(Ui::quiet_wrap(quote, cx));
            if matched || single {
                card = card.child(Ui::quiet_wrap(snapshot.rules.clone(), cx));
            }
        }
        card
    }

    pub(super) fn prediction_options(
        &self,
        v: &QuillView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let b = &v.board;
        let selected = local_ui_entity(&self.window_id, cx).read(cx).quill_sizing;
        let open = cx.listener(|this, _, w, cx| {
            if this.quill_editable(cx) {
                let account = CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Coinbase,
                };
                this.navigate_with_return("Predict", this.current_destination(cx), account, w, cx);
            }
        });
        let account = Btn::ghost("quill-coinbase", "Coinbase account", open);
        let mut controls = Ui::row_wrap().child(account);
        let option = |id: &'static str, label: &'static str, change, cx: &mut Context<Self>| {
            Self::quill_control(id, label, Btn::Ghost, Markets(change), cx)
        };
        if !b.busy && (b.feed != Feed::Samples || b.error.is_some()) {
            let label = if b.feed == Feed::Samples {
                "Resume sample markets"
            } else {
                "Try sample markets"
            };
            controls = controls.child(option("sample-list", label, Change::Samples, cx));
        }
        if b.loaded.is_some() || b.busy || b.error.is_some() || b.desk.account.is_some() {
            let clear = option("stop-list", "Clear list and matches", Change::Clear, cx);
            controls = controls.child(clear);
        }
        let mut panel = Ui::col()
            .child(controls)
            .child(Ui::divider(cx))
            .child(Ui::heading_sm("Match a chat to markets"));
        let mut sources = Ui::row_wrap();
        if v.eligible {
            let hint =
                "Match new messages until you lock or quit. Choose My words for Quill Voice.";
            let policy = "In Normal Web, Predict loads public Kalshi markets automatically. Matching happens on this device.";
            panel = panel
                .child(Ui::quiet_wrap(format!("{} · {hint}", v.chat), cx))
                .child(Ui::quiet_wrap(policy, cx));
        } else {
            let choose =
                "Choose a saved personal chat to match your forecasts or a model’s research.";
            panel = panel.child(Ui::quiet_wrap(choose, cx));
            sources = sources.child(Self::predict_open_chat("quill-select-chat", cx));
        }
        let personal = QuillAction::Discover(v.thread.clone(), !v.discover);
        let research = QuillAction::Research(v.thread.clone(), !v.research);
        for (id, label, on, action) in [
            ("quill-opt-in", "My words", v.discover, personal),
            ("quill-research", "Model replies", v.research, research),
        ] {
            if v.eligible || on {
                let label = format!("{label} · {}", if on { "On" } else { "Off" });
                let style = Btn::active_kind(on);
                sources = sources.child(Self::quill_control(id, label, style, action, cx));
            }
        }
        if v.enabled_chats > 0 || b.loaded.is_some() || b.busy {
            sources = sources.child(Self::pause_discovery(true, cx));
        }
        panel = panel.child(sources).child(Ui::divider(cx));
        let mut options = Ui::row_wrap();
        for lane in [Lane::Conviction, Lane::Research] {
            let limit = b.limits[lane as usize];
            let active = selected == Some(lane);
            let id = format!("size-{}", lane.name());
            let label = format!("{}  {}", limit.label(lane), if active { "−" } else { "+" });
            let show = cx.listener(move |this, _, _, cx| {
                this.update_local_ui(cx, |ui| ui.quill_sizing = (!active).then_some(lane));
            });
            options = options.child(Btn::act(id, label, Btn::Secondary, show));
        }
        panel = panel.child(Ui::heading_xs("Paper sizing")).child(options);
        if let Some(lane) = selected {
            panel = panel.child(sizing::chart(b, lane, window, cx));
        }
        panel.child(Ui::divider(cx)).child(self.replay_controls(cx))
    }

    pub(super) fn quill_markets(
        &self,
        mut b: Board,
        filter: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = local_ui_entity(&self.window_id, cx);
        let mut panel = Ui::col();
        if b.stale {
            let hint = match b.feed {
                Feed::Public => "Refresh public markets to match today’s messages.",
                Feed::Link => "Refresh this public event to match today’s messages.",
                _ => "The previous list has expired. Refresh Coinbase or try sample markets.",
            };
            return panel.child(Ui::quiet(hint, cx));
        }
        if !filter.is_empty() {
            let query = filter.to_lowercase();
            b.rows.retain(|row| {
                let title = format!("{} {}", row.id, row.title).to_lowercase();
                query.split_whitespace().all(|word| title.contains(word))
            });
            if b.rows.is_empty() {
                let hint = if b.feed == Feed::Link {
                    "This filter doesn’t match the loaded event. Choose Discover markets to search the full list."
                } else {
                    "No questions match this filter. Try fewer words or clear the field."
                };
                return panel.child(Ui::quiet_wrap(hint, cx));
            }
        }
        let Some(overview) = b.overview() else {
            return panel;
        };
        if b.rows.is_empty() {
            return panel.child(Ui::quiet(overview, cx));
        }
        // Expire visible estimates even if no other app event redraws the page.
        // This wakes the local view once, without fetching another quote.
        let now = chrono::Local::now();
        let next = b
            .rows
            .iter()
            .filter_map(|r| {
                let expiry = r.issuer.as_ref()?.expires().min(r.closes);
                (r.estimate.is_some() && expiry > now).then_some(expiry)
            })
            .min();
        if state.read(cx).quill_expiry.as_ref().map(|(t, _)| *t) != next {
            let task = next.map(|at| {
                let delay = (at - now).to_std().unwrap_or_default();
                (
                    at,
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }),
                )
            });
            state.update(cx, |ui, _| ui.quill_expiry = task);
        }
        panel = panel.child(Ui::heading_sm(overview));
        if b.rows.iter().any(|r| !r.evidence.is_empty()) {
            let note = match b.feed {
                Feed::Samples => "Fictional budget",
                Feed::Coinbase => "Event list only",
                _ => "Whole contracts · Before fees",
            };
            let assigned = money(b.assigned_cents());
            let bankroll = Format::thousands(b.bankroll.into());
            let shown = if filter.is_empty() {
                ""
            } else {
                " for this filter"
            };
            let total = format!("{assigned} of ${bankroll} reserved on paper{shown} · {note}");
            panel = panel.child(Ui::quiet_wrap(total, cx));
        }
        let online = b.feed == Feed::Coinbase && !b.busy && b.blocked.is_none();
        let single = b.rows.len() == 1;
        let row = move |r: &Row, cx: &mut Context<Self>| Self::market_row(r, online, single, cx);
        panel.children(self.quill_rows(Rows::Markets, b.rows, row, window, cx))
    }
}
