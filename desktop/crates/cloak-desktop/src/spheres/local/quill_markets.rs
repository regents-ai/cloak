//! Today's read-only event list and paper budgets.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::daily::desk::Action;
use cloak_desktop_service::domains::quill::{
    QuillAction::{self, Markets},
    QuillView,
    daily::{BANKROLLS, Board, Change, Feed, Lane, Limit, Row},
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute, QuillSubRoute};
use cloak_ui_kit::{Btn, Format, UiSurface};
use gpui_kit::*;

mod sizing;

fn money(cents: u32) -> String {
    format!(
        "${}.{:02}",
        Format::thousands((cents / 100).into()),
        cents % 100
    )
}
impl WorkspaceWindow {
    pub(super) fn start_prediction_read(&self, action: Action, cx: &mut Context<Self>) -> bool {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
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
        let mut card = UiSurface::col().child(UiSurface::divider(cx));
        card = if online {
            card.child(Self::market_link(
                format!("open-market-{}", row.id),
                row.title.clone(),
                Action::Open(row.id.clone()),
                false,
                cx,
            ))
        } else {
            card.child(UiSurface::selectable_text(
                format!("event-{}", row.id),
                row.title.clone(),
                cx,
            ))
        };
        card = card.child(UiSurface::quiet(deadline, cx));
        let matched = !row.evidence.is_empty();
        if matched {
            card = card.child(UiSurface::heading_sm(status.clone()));
        } else if row.issuer.is_none() || single {
            card = card.child(UiSurface::quiet(status.clone(), cx));
        }
        if row.cents > 0 {
            let event = row.id.clone();
            let checked = row.issuer.as_ref().map(|s| s.checked);
            card = card.child(UiSurface::row_wrap().child(Btn::ghost(
                format!("copy-{}", row.id),
                "Copy paper summary",
                cx.listener(move |this, _, _, cx| {
                    if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                        let current = this.service.quill_view().is_some_and(|v| {
                            !v.paused
                                && v.board.rows.iter().any(|r| {
                                    r.id == event
                                        && r.cents > 0
                                        && r.issuer.as_ref().map(|s| s.checked) == checked
                                        && r.allocation() == status
                                })
                        });
                        if !current {
                            this.update_local_ui(cx, |ui| {
                                ui.quill_notice =
                                    Some("Estimate changed. Check the latest offer.".into())
                            });
                            return;
                        }
                        let source = checked.map_or_else(
                            || "Fictional sample".to_owned(),
                            |at| {
                                format!(
                                    "Kalshi · {} · Before fees",
                                    at.format("%Y-%m-%d %H:%M:%S %z")
                                )
                            },
                        );
                        let summary = format!("{event} · {status} · {source} · Simulation only");
                        cx.write_to_clipboard(ClipboardItem::new_string(summary));
                        this.update_local_ui(cx, |ui| {
                            ui.quill_notice = Some("Copied the paper summary.".into())
                        });
                    }
                }),
            )));
        }
        for (i, e) in row.evidence.iter().enumerate() {
            let id = format!("evidence-{}-{i}", row.id);
            let ignore = Markets(Change::Ignore(e.thread.clone(), e.message));
            card = card
                .child(UiSurface::heading_xs(e.label()))
                .child(UiSurface::quiet(e.attribution.clone(), cx).w_full())
                .child(UiSurface::selectable_text(
                    id.clone(),
                    format!("“{}”", e.quote),
                    cx,
                ))
                .child(
                    UiSurface::row_wrap()
                        .child(Self::quill_source(
                            format!("source-{id}"),
                            "Open chat",
                            e.thread.clone(),
                            cx,
                        ))
                        .child(Self::quill_control(
                            format!("ignore-{id}"),
                            "Ignore message",
                            Btn::Ghost,
                            ignore,
                            cx,
                        )),
                );
        }
        if let Some(snapshot) = &row.issuer {
            let price = |dollars: &Option<String>| {
                dollars.as_deref().map_or_else(
                    || "—".to_owned(),
                    |p| format!("${}", p.strip_suffix("00").unwrap_or(p)),
                )
            };
            let side = |amount: &Option<String>, quantity: Option<u32>| {
                let text = price(amount);
                match quantity {
                    Some(n) if amount.is_some() => format!("{text} × {n}"),
                    _ => text,
                }
            };
            card = card.child(UiSurface::quiet_wrap(
                format!(
                    "Checked {}  ·  Last {}  ·  Yes ask {}  ·  No ask {}",
                    snapshot.checked.format("%H:%M:%S"),
                    price(&snapshot.last_price_dollars),
                    side(&snapshot.yes_ask_dollars, snapshot.yes_quantity),
                    side(&snapshot.no_ask_dollars, snapshot.no_quantity)
                ),
                cx,
            ));
            if matched || single {
                card = card.child(UiSurface::quiet_wrap(snapshot.rules.clone(), cx));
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
        let mut controls = UiSurface::row_wrap().child(Btn::ghost(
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
        ));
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
        let mut panel = UiSurface::col()
            .child(controls)
            .child(UiSurface::divider(cx))
            .child(UiSurface::heading_sm("Match a chat to markets"));
        let mut sources = UiSurface::row_wrap();
        if v.eligible {
            let hint = format!(
                "{} · Match new messages until you lock or quit. Choose My words for Quill Voice.",
                v.chat
            );
            panel = panel.child(UiSurface::quiet_wrap(hint, cx));
            panel = panel.child(UiSurface::quiet_wrap(
                "In Normal Web, Predict loads public Kalshi markets automatically. Matching happens on this device.",
                cx,
            ));
        } else {
            panel = panel.child(UiSurface::quiet_wrap(
                "Choose a saved personal chat to match your forecasts or a model’s research.",
                cx,
            ));
            sources = sources.child(Self::quill_link(
                "quill-select-chat",
                "Open Chat",
                Btn::Secondary,
                QuillSubRoute::Predict,
                CloakDestination::Chat { item_id: None },
                cx,
            ));
        }
        for (id, label, on, action) in [
            (
                "quill-opt-in",
                "My words",
                v.discover,
                QuillAction::Discover(v.thread.clone(), !v.discover),
            ),
            (
                "quill-research",
                "Model replies",
                v.research,
                QuillAction::Research(v.thread.clone(), !v.research),
            ),
        ] {
            if v.eligible || on {
                sources = sources.child(Self::quill_control(
                    id,
                    format!("{label} · {}", if on { "On" } else { "Off" }),
                    Btn::active_kind(on),
                    action,
                    cx,
                ));
            }
        }
        if v.enabled_chats > 0 || b.loaded.is_some() || b.busy {
            sources = sources.child(Self::quill_control(
                "quill-pause",
                "Pause discovery",
                Btn::Ghost,
                QuillAction::Pause(true),
                cx,
            ));
        }
        panel = panel.child(sources).child(UiSurface::divider(cx));
        let mut options = UiSurface::row_wrap();
        for lane in [Lane::Conviction, Lane::Research] {
            let limit = b.limits[lane as usize];
            let active = selected == Some(lane);
            options = options.child(Btn::view(
                format!("size-{}", lane.name()),
                format!("{}  {}", limit.label(lane), if active { "−" } else { "+" }),
                Btn::Secondary,
                false,
                move |this: &mut Self, cx| {
                    this.update_local_ui(cx, |ui| ui.quill_sizing = (!active).then_some(lane));
                },
                cx,
            ));
        }
        panel = panel
            .child(UiSurface::heading_xs("Paper sizing"))
            .child(options);
        if let Some(lane) = selected {
            panel = panel.child(sizing::chart(b, lane, window, cx));
        }
        panel
            .child(UiSurface::divider(cx))
            .child(self.replay_controls(cx))
    }

    pub(super) fn quill_markets(
        &self,
        mut b: Board,
        filter: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = local_ui_entity(&self.window_id, cx);
        let mut panel = UiSurface::col();
        if b.stale {
            let hint = match b.feed {
                Feed::Public => "Refresh public markets to match today’s messages.",
                Feed::Link => "Refresh this public event to match today’s messages.",
                _ => "The previous list has expired. Refresh Coinbase or try sample markets.",
            };
            return panel.child(UiSurface::quiet(hint, cx));
        }
        if b.feed.public() && !filter.is_empty() {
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
                return panel.child(UiSurface::quiet_wrap(hint, cx));
            }
        }
        let Some(overview) = b.overview() else {
            return panel;
        };
        if b.rows.is_empty() {
            return panel.child(UiSurface::quiet(overview, cx));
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
        panel = panel.child(UiSurface::heading_sm(overview));
        if b.rows.iter().any(|r| !r.evidence.is_empty()) {
            let note = match b.feed {
                Feed::Samples => "Fictional budget",
                Feed::Coinbase => "Event list only",
                _ => "Whole contracts · Before fees",
            };
            let shown = if filter.is_empty() {
                ""
            } else {
                " for this filter"
            };
            panel = panel.child(UiSurface::quiet_wrap(
                format!(
                    "{} of ${} reserved on paper{shown} · {note}",
                    money(b.assigned_cents()),
                    Format::thousands(b.bankroll.into())
                ),
                cx,
            ));
        }
        let online = b.feed == Feed::Coinbase && !b.busy && b.blocked.is_none();
        let rows = b.rows;
        let count = rows.len();
        if count <= 5 {
            return panel.children(
                rows.iter()
                    .map(|row| Self::market_row(row, online, count == 1, cx)),
            );
        }

        // Use the same variable-height list as the journal. A full public feed
        // has hundreds of events, but only the visible rows need controls.
        let estimate = window.rem_size() * 9.;
        let scroll = state.update(cx, |ui, _| {
            ui.quill_markets_scroll
                .get_or_insert_with(|| ListState::new(0, ListAlignment::Top, estimate))
                .clone()
        });
        let row = cx.processor(move |_, index: usize, _, cx| {
            Self::market_row(&rows[index], online, false, cx).into_any_element()
        });
        panel.child(Self::quill_list(
            div()
                .id("quill-markets-list")
                .w_full()
                .h((window.viewport_size().height * 0.55).clamp(px(200.), px(720.))),
            scroll,
            count,
            estimate,
            row,
        ))
    }
}
