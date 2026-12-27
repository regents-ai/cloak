//! Today's read-only event list and paper budgets.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::daily::desk::Action;
use cloak_desktop_service::domains::quill::{
    QuillAction::{self, Markets},
    QuillView,
    daily::{BANKROLLS, Board, Change, GRADES, Lane, Limit, Row, SIZES},
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute, QuillSubRoute};
use cloak_ui_kit::{Btn, Format, UiSurface};
use gpui_kit::*;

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
        let Some(req) = service.quill_begin_read(action) else {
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
                UiSurface::heading_xs(Limit::share(bps))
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

    fn market_row(row: Row, online: bool, cx: &mut Context<Self>) -> Div {
        let status = row.allocation();
        let deadline = row.deadline();
        let mut card = UiSurface::col()
            .child(UiSurface::divider(cx))
            .child(UiSurface::selectable_text(
                format!("event-{}", row.id),
                row.title,
                cx,
            ))
            .child(UiSurface::quiet(deadline, cx));
        if online {
            card = card.child(UiSurface::row_wrap().child(Self::prediction_read(
                format!("open-market-{}", row.id),
                "View contracts",
                Action::Open(row.id.clone()),
                false,
                cx,
            )));
        }
        if row.evidence.is_empty() {
            return card.child(UiSurface::quiet(status, cx));
        }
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
            card = card
                .child(UiSurface::heading_xs(e.label()))
                .child(UiSurface::quiet(e.attribution, cx).w_full())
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
                            e.thread,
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
        card
    }

    pub(super) fn prediction_options(&self, v: &QuillView, cx: &mut Context<Self>) -> Div {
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
        if !b.busy && (!b.samples || b.error.is_some()) {
            let label = if b.samples {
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
                "{} · Match new messages on this device until you lock or quit. Choose My words for Quill Voice.",
                v.chat
            );
            panel = panel.child(UiSurface::quiet_wrap(hint, cx));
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
            .child(UiSurface::heading_xs(
                "Paper sizing  ·  Minimum match score and share of bankroll",
            ))
            .child(options);
        if let Some(lane) = selected {
            panel = panel.child(Self::sizing_chart(b, lane, cx));
        }
        panel
            .child(UiSurface::divider(cx))
            .child(self.replay_controls(cx))
    }

    pub(super) fn quill_markets(&self, b: Board, cx: &mut Context<Self>) -> Div {
        let all = local_ui_entity(&self.window_id, cx).read(cx).quill_show_all;
        let mut panel = UiSurface::col();
        let Some(overview) = b.overview() else {
            return panel;
        };
        if b.stale {
            let hint = if b.issuer.is_some() {
                "Refresh this public event to match today’s messages."
            } else {
                "The previous list has expired. Refresh Coinbase or try sample markets."
            };
            return panel.child(UiSurface::quiet(hint, cx));
        }
        if b.rows.is_empty() {
            return panel.child(UiSurface::quiet(overview, cx));
        }
        panel = panel
            .child(UiSurface::heading_sm(overview))
            .child(UiSurface::quiet(
                format!(
                    "{} of ${} assigned on paper · No price or fill assumed.",
                    money(b.assigned_cents()),
                    Format::thousands(b.bankroll.into())
                ),
                cx,
            ));
        let count = b.rows.len();
        let visible = if all { count } else { count.min(5) };
        for row in b.rows.into_iter().take(visible) {
            panel = panel.child(Self::market_row(
                row,
                b.issuer.is_none() && !b.samples && !b.busy && b.blocked.is_none(),
                cx,
            ));
        }
        if let Some(snapshot) = b.issuer {
            let price = |dollars: Option<String>| {
                dollars.map_or_else(
                    || "—".to_owned(),
                    |p| format!("${}", p.strip_suffix("00").unwrap_or(&p)),
                )
            };
            panel = panel
                .child(UiSurface::divider(cx))
                .child(UiSurface::heading_xs(format!(
                    "Kalshi  ·  Last trade {}  ·  Yes ask {}  ·  No ask {}",
                    price(snapshot.last_price_dollars),
                    price(snapshot.yes_ask_dollars),
                    price(snapshot.no_ask_dollars)
                )))
                .child(UiSurface::quiet_wrap(snapshot.rules, cx));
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
