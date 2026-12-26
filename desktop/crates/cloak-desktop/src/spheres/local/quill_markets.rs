//! Today's read-only event list and paper budgets.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::{
    QuillAction::Markets,
    daily::{BANKROLLS, Board, Change, GRADES, Lane, Limit, Row, SIZES},
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute};
use cloak_ui_kit::{Btn, Format, UiSurface};
use gpui_kit::*;

fn money(cents: u32) -> String {
    format!(
        "${}.{:02}",
        Format::thousands((cents / 100).into()),
        cents % 100
    )
}
fn size(bps: u32) -> String {
    if bps == 0 {
        "Watch".into()
    } else {
        format!("{}.{:02}%", bps / 100, bps % 100)
    }
}

impl WorkspaceWindow {
    fn refresh_quill(&self, cx: &mut Context<Self>) -> bool {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return false;
        }
        let service = self.service.clone();
        let Some(req) = service.quill_begin_refresh() else {
            return false;
        };
        cx.background_executor()
            .spawn(async move { service.quill_refresh_markets(req) })
            .detach();
        true
    }

    fn sizing_chart(board: &Board, lane: Lane, cx: &mut Context<Self>) -> Div {
        let selected = board.limits[lane as usize];
        let mut bank = UiSurface::row_wrap();
        for n in BANKROLLS {
            bank = bank.child(Self::quill_control(
                format!("paper-{n}"),
                format!("${}", Format::thousands(n.into())),
                Btn::active_kind(n == board.bankroll),
                Markets(Change::Bankroll(n)),
                cx,
            ));
        }
        let mut chart = UiSurface::col()
            .child(
                UiSurface::row_wrap()
                    .child(UiSurface::heading_xs("Shared paper bankroll"))
                    .child(bank),
            )
            .child(UiSurface::heading_sm(format!(
                "{}  ·  {} per event",
                lane.name(),
                money(board.bankroll * selected.bps / 100)
            )))
            .child(UiSurface::quiet(
                "↑ Share per event    → Minimum match score",
                cx,
            ));
        for bps in SIZES {
            let mut line = UiSurface::row_wrap().child(
                UiSurface::heading_xs(size(bps))
                    .w(rems(3.5))
                    .flex_shrink_0()
                    .whitespace_nowrap(),
            );
            for grade in GRADES {
                let sel = selected.grade == grade && selected.bps == bps;
                let point = Limit { grade, bps };
                line = line.child(Self::quill_control(
                    format!("match-{grade}-{bps}"),
                    format!("{grade}"),
                    if sel { Btn::Primary } else { Btn::Secondary },
                    Markets(Change::Limit(lane, point)),
                    cx,
                ));
            }
            chart = chart.child(line);
        }
        chart.child(UiSurface::quiet(concat!(
            "95 includes “likely”. 98 accepts projections and equivalent release wording. ",
            "100 needs a direct forecast with matching terms. Scores measure wording, never the chance of winning."
        ),cx))
    }

    fn market_row(row: Row, cx: &mut Context<Self>) -> Div {
        let mut card = UiSurface::col()
            .child(UiSurface::divider(cx))
            .child(UiSurface::selectable_text(
                format!("event-{}", row.id),
                row.title,
                cx,
            ))
            .child(UiSurface::quiet(
                format!(
                    "{}  ·  Closes {}",
                    row.id,
                    row.closes.format("%b %-d, %Y %H:%M\u{a0}%Z")
                ),
                cx,
            ));
        if row.evidence.is_empty() {
            return card.child(UiSurface::quiet(
                if row.binary {
                    "No matching forecast"
                } else {
                    "Browse only · no clear Yes or No question"
                },
                cx,
            ));
        }
        let status = if let Some(reason) = row.reason {
            format!("{reason} · No allocation")
        } else {
            format!(
                "Paper {}  ·  {}",
                if row.evidence[0].yes { "Yes" } else { "No" },
                money(row.cents)
            )
        };
        card = card.child(UiSurface::heading_sm(status.clone()));
        if row.cents > 0 {
            let summary = format!("{} · {status} · Simulation only", row.id);
            card = card.child(UiSurface::row_wrap().child(Btn::ghost(
                format!("copy-{}", row.id),
                "Copy paper summary",
                cx.listener(move |this, _, _, cx| {
                    if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                        cx.write_to_clipboard(ClipboardItem::new_string(summary.clone()));
                        this.update_local_ui(cx, |ui| {
                            ui.quill_notice =
                                Some("Copied the event ID, side and paper amount.".into())
                        });
                    }
                }),
            )));
        }
        for (i, e) in row.evidence.into_iter().enumerate() {
            let id = format!("evidence-{}-{i}", row.id);
            let ignore = Markets(Change::Ignore(e.thread.clone(), e.message));
            let thread = e.thread;
            card = card
                .child(UiSurface::heading_xs(format!(
                    "{}  ·  {}  ·  Match {}",
                    e.lane.name(),
                    if e.yes { "Yes" } else { "No" },
                    e.grade
                )))
                .child(UiSurface::quiet(e.attribution, cx).w_full())
                .child(UiSurface::selectable_text(
                    id.clone(),
                    format!("“{}”", e.quote),
                    cx,
                ))
                .child(
                    UiSurface::row_wrap()
                        .child(Btn::ghost(
                            format!("source-{id}"),
                            "Open chat",
                            cx.listener(move |this, _, w, cx| {
                                if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx)
                                {
                                    this.navigate_destination(
                                        CloakDestination::Chat {
                                            item_id: Some(thread.clone()),
                                        },
                                        w,
                                        cx,
                                    );
                                }
                            }),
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
        card
    }

    pub(super) fn quill_markets(&self, b: Board, paused: bool, cx: &mut Context<Self>) -> Div {
        let state = local_ui_entity(&self.window_id, cx);
        let selected = state.read(cx).quill_sizing;
        let all = state.read(cx).quill_show_all;
        let mut panel = UiSurface::col()
            .child(UiSurface::divider(cx))
            .child(UiSurface::heading_sm("Today’s markets"));
        if paused {
            return panel.child(UiSurface::quiet(
                "Discovery and daily refresh are paused.",
                cx,
            ));
        }
        let blocked = b.blocked.as_deref();
        let started = b.refresh_due && blocked.is_none() && self.refresh_quill(cx);
        let mut controls = UiSurface::row_wrap();
        if b.busy || started {
            controls = controls.child(UiSurface::quiet("Loading Coinbase events…", cx));
        } else {
            controls = controls.child(Btn::view(
                "load-markets",
                if b.loaded.is_some() && !b.samples {
                    "Refresh Coinbase"
                } else {
                    "Load Coinbase markets"
                },
                Btn::Secondary,
                blocked.is_some(),
                |this: &mut Self, cx| {
                    this.refresh_quill(cx);
                    cx.notify();
                },
                cx,
            ));
            if !b.samples || b.error.is_some() {
                controls = controls.child(Self::quill_control(
                    "sample-list",
                    if b.samples {
                        "Resume sample markets"
                    } else {
                        "Try sample markets"
                    },
                    Btn::Ghost,
                    Markets(Change::Samples),
                    cx,
                ));
            }
        }
        if b.loaded.is_some() || b.busy || started || b.error.is_some() {
            controls = controls.child(Self::quill_control(
                "stop-list",
                "Clear list and matches",
                Btn::Ghost,
                Markets(Change::Clear),
                cx,
            ));
        }
        panel = panel.child(controls);
        if let Some(reason) = blocked {
            let reason = reason
                .strip_prefix("operation cannot execute: ")
                .unwrap_or(reason);
            panel = panel.child(UiSurface::quiet(reason.to_owned(), cx));
        } else {
            panel = panel.child(UiSurface::quiet(
                concat!(
                    "Once loaded, Coinbase markets refresh when you visit Predict on a new day. ",
                    "No chat text or search terms are sent."
                ),
                cx,
            ));
        }
        if let Some(err) = &b.error {
            let detail = err
                .strip_prefix("operation cannot execute: ")
                .unwrap_or(err);
            let message = if b.loaded.is_some() {
                format!("Paper amounts paused. {detail}")
            } else {
                detail.to_owned()
            };
            panel = panel.child(UiSurface::quiet(message, cx));
        }
        let mut options = UiSurface::row_wrap();
        for lane in [Lane::Conviction, Lane::Research] {
            let limit = b.limits[lane as usize];
            let active = selected == Some(lane);
            options = options.child(Btn::view(
                format!("size-{}", lane.name()),
                format!(
                    "{}  ·  ≥ {}  ·  {}  {}",
                    lane.name(),
                    limit.grade,
                    size(limit.bps),
                    if active { "−" } else { "+" }
                ),
                Btn::Secondary,
                false,
                move |this: &mut Self, cx| {
                    this.update_local_ui(cx, |ui| ui.quill_sizing = (!active).then_some(lane));
                },
                cx,
            ));
        }
        panel = panel
            .child(UiSurface::heading_xs(
                "Paper sizing  ·  Minimum match score and share of bankroll",
            ))
            .child(options);
        if let Some(lane) = selected {
            panel = panel.child(Self::sizing_chart(&b, lane, cx));
        }
        let Some(loaded) = b.loaded else {
            return panel;
        };
        if b.stale {
            return panel.child(UiSurface::quiet(
                "The previous list has expired. Refresh Coinbase or try sample markets.",
                cx,
            ));
        }
        let list = if b.samples {
            "Fictional samples"
        } else {
            "Coinbase"
        };
        let when = loaded.format("%b %-d, %H:%M");
        if b.rows.is_empty() {
            return panel.child(UiSurface::quiet(
                format!("{list} · {when} · No open events"),
                cx,
            ));
        }
        let matched = b.rows.iter().filter(|r| !r.evidence.is_empty()).count();
        let total = b.rows.iter().map(|r| r.cents).sum::<u32>();
        panel = panel
            .child(UiSurface::heading_sm(format!(
                "{list}  ·  {when}  ·  {matched} of {} matched",
                b.rows.len()
            )))
            .child(UiSurface::quiet(
                format!(
                    "{} of ${} assigned on paper · No price or fill assumed.",
                    money(total),
                    Format::thousands(b.bankroll.into())
                ),
                cx,
            ));
        if !b.samples && matched > 0 {
            panel = panel
                .child(UiSurface::row_wrap().child(Btn::ghost(
                    "quill-coinbase",
                    "Open Coinbase",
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
                )))
                .child(
                    UiSurface::quiet(
                        "No order is sent. Review rules, prices and fees on Coinbase.",
                        cx,
                    )
                    .w_full(),
                );
        }
        let count = b.rows.len();
        let visible = if all { count } else { count.min(5) };
        for row in b.rows.into_iter().take(visible) {
            panel = panel.child(Self::market_row(row, cx));
        }
        if count > 5 {
            panel = panel.child(Btn::view(
                "all-markets",
                if all {
                    "Show fewer".to_owned()
                } else {
                    format!("Show all {count} events")
                },
                Btn::Ghost,
                false,
                move |this: &mut Self, cx| this.update_local_ui(cx, |ui| ui.quill_show_all = !all),
                cx,
            ));
        }
        panel
    }
}
