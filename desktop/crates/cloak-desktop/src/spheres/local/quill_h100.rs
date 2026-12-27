use crate::workspace::WorkspaceWindow;
use cloak_core::predict::{
    Board,
    chains::h100_cutoff,
    desk::Action,
    h100::{self, Prices, usd},
};
use cloak_platform::chrome::{CloakDestination, QuillSubRoute};
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::{base::StyledExt as _, component::ActiveTheme as _, *};

impl WorkspaceWindow {
    pub(super) fn paper_h100(&self, b: &Board, disabled: bool, cx: &mut Context<Self>) -> Div {
        let now = chrono::Utc::now();
        let mut panel = UiSurface::col().gap_3();
        if now >= h100_cutoff() {
            return panel.child(UiSurface::quiet("This example has ended.", cx));
        }
        let paper = b.desk.paper.as_ref();
        let button = Self::prediction_read(
            "predict-paper-h100",
            if b.busy {
                "Checking…"
            } else if paper.is_some() {
                "Run again"
            } else {
                "Run on device"
            },
            Action::PaperH100,
            disabled,
            cx,
        );
        let link = |id: &'static str, text: &'static str, url: &str| {
            crate::spheres::shared_integration::external_url_btn(
                self.service.clone(),
                self.window_id.clone(),
                (id, text, Btn::Ghost, "predict-source"),
                url.to_owned(),
                disabled,
            )
        };
        let candidate = paper
            .filter(|r| r.current(now))
            .and_then(|r| r.candidate.as_deref());
        panel = panel.child(
            UiSurface::row_wrap()
                .child(button)
                .child(link("predict-ornn", "Ornn ↗", h100::PUBLISHER))
                .child(link(
                    "predict-event",
                    if candidate.is_some() {
                        "Review on Coinbase ↗"
                    } else {
                        "Coinbase event ↗"
                    },
                    candidate.unwrap_or(h100::EVENT),
                )),
        );
        if b.busy {
            return panel.child(UiSurface::quiet(
                "Checking public prices and market terms…",
                cx,
            ));
        }
        let Some(run) = paper else {
            return panel.child(UiSurface::quiet_wrap(
                "Your local AI compares confirmed Ornn prices. Cloak checks Coinbase and Kalshi separately. Paper only.",cx));
        };
        if !run.current(now) {
            return panel.child(UiSurface::quiet("Run again for current readings.", cx));
        }
        if let Some(p) = &run.prices {
            let mut card = UiSurface::card("predict-prices", cx);
            let title = if p.days == 31 {
                format!(
                    "March average  ·  {}/hr",
                    usd((p.march_sum_cents + 15) / 31)
                )
            } else if let Some(v) = &run.projection {
                format!("Paper {}  ·  {}/hr", v.side(), usd(v.cents))
            } else if run.model.is_some() {
                "Model chose to wait".to_string()
            } else {
                "Confirmed prices".to_string()
            };
            card = card.child(div().text_2xl().font_semibold().child(title));
            if let Some(model) = &run.model {
                let model = model
                    .trim_end_matches(" (Local import)")
                    .trim_end_matches(".gguf");
                let basis = if let Some(v) = &run.projection {
                    format!(
                        "Assumes the {}-day average holds for the rest of March.",
                        v.window
                    )
                } else {
                    "Paper scenarios if each average holds through March.".into()
                };
                card = card.child(UiSurface::quiet_wrap(
                    format!("On device · {model} · {basis}"),
                    cx,
                ));
            }
            let waiting = run.model.is_some() && run.projection.is_none();
            if waiting {
                card = card.child(UiSurface::heading_sm(p.scenarios()));
            }
            let date = p.through.format("%b %-d");
            let last = usd(p.last_cents);
            let caption = if waiting && p.days == 0 {
                let from = p.through - chrono::Days::new(29);
                format!(
                    "{} – {date}   ·   Latest  {last} / hr confirmed",
                    from.format("%b %-d")
                )
            } else {
                format!("{}   ·   {date}  {last} / hr confirmed", p.averages())
            };
            card = card
                .child(UiSurface::heading_sm(format!(
                    "{} of 31 March days confirmed",
                    p.days
                )))
                .child(history(p, cx))
                .child(UiSurface::quiet_wrap(caption, cx));
            if let Some(history) = p.comparison()
                && run.model.is_some()
            {
                card = card.child(UiSurface::quiet_wrap(history, cx));
            }
            panel = panel.child(card);
        }
        if let Some(reason) = &run.issue {
            let mut row = UiSurface::row_wrap().child(UiSurface::quiet_wrap(reason.clone(), cx));
            if run.prices.is_some() && !disabled {
                row = row.child(Self::quill_link(
                    "predict-model",
                    "Open Chat",
                    Btn::Secondary,
                    QuillSubRoute::Predict,
                    CloakDestination::Chat { item_id: None },
                    cx,
                ));
            }
            panel = panel.child(row);
        }
        panel.child(
            UiSurface::col()
                .gap_1()
                .child(UiSurface::heading_sm("Coinbase market check"))
                .child(UiSurface::quiet_wrap(run.account.clone(), cx))
                .child(UiSurface::quiet_wrap(
                    format!(
                        "Kalshi · March H100 · {}",
                        run.issuer
                            .as_deref()
                            .unwrap_or("Issuer status unavailable.")
                    ),
                    cx,
                )),
        )
    }
}

fn history(p: &Prices, cx: &App) -> impl IntoElement {
    let samples = p.daily_cents[p.daily_cents.len() - 30..].to_vec();
    let lo = samples.iter().min().copied().unwrap_or(260).min(260) as f32 - 5.;
    let hi = samples.iter().max().copied().unwrap_or(260).max(260) as f32 + 5.;
    let muted = cx.theme().muted_foreground;
    let accent = cx.theme().primary;
    let label = div()
        .absolute()
        .top(px(55. * (hi - 260.) / (hi - lo) - 8.))
        .text_xs()
        .line_height(px(16.))
        .text_color(muted)
        .child("$2.60");
    let line = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let pt = |i: usize, y: u32| {
                point(
                    bounds.left() + bounds.size.width * (i as f32 / 29.0),
                    bounds.top() + bounds.size.height * ((hi - y as f32) / (hi - lo)),
                )
            };
            let mut threshold = PathBuilder::stroke(px(1.0));
            threshold.move_to(pt(0, 260));
            threshold.line_to(pt(29, 260));
            if let Ok(path) = threshold.build() {
                window.paint_path(path, muted.opacity(0.5));
            }
            let mut trend = PathBuilder::stroke(px(2.));
            for (i, price) in samples.iter().enumerate() {
                if i == 0 {
                    trend.move_to(pt(i, *price));
                } else {
                    trend.line_to(pt(i, *price));
                }
            }
            if let Ok(path) = trend.build() {
                window.paint_path(path, accent);
            }
        },
    )
    .h(px(55.))
    .flex_1();
    div()
        .flex()
        .gap_2()
        .w_full()
        .child(line)
        .child(div().relative().w(px(39.)).child(label))
}
