use crate::workspace::WorkspaceWindow;
use cloak_core::predict::{
    Board,
    chains::h100_cutoff,
    desk::Action,
    h100::{self, Prices, usd},
};
use cloak_ui_kit::UiSurface as Ui;
use gpui_kit::{base::StyledExt as _, component::ActiveTheme as _, *};

impl WorkspaceWindow {
    pub(super) fn paper_h100(&self, b: &Board, disabled: bool, cx: &mut Context<Self>) -> Div {
        let now = chrono::Utc::now();
        let mut panel = Ui::col().gap_3();
        if now >= h100_cutoff() {
            return panel.child(Ui::quiet("This example has ended.", cx));
        }
        let paper = b.desk.paper.as_ref();
        let label = match (b.busy, paper) {
            (true, _) => "Checking…",
            (_, Some(_)) => "Run again",
            _ => "Run on device",
        };
        let action = Action::PaperH100;
        let run = Self::prediction_read("predict-paper-h100", label, action, disabled, cx);
        let (title, url) = match paper
            .filter(|p| p.current(now))
            .and_then(|p| p.candidate.as_deref())
        {
            Some(link) => ("Review on Coinbase", link),
            None => ("Coinbase event", h100::EVENT),
        };
        let source = Self::external_link("predict-ornn", "Ornn", h100::PUBLISHER, disabled, cx);
        let event = Self::external_link("predict-event", title, url, disabled, cx);
        panel = panel.child(Ui::row_wrap().child(run).child(source).child(event));
        if b.busy {
            let hint = "Checking public prices and market terms…";
            return panel.child(Ui::quiet(hint, cx));
        }
        let Some(run) = paper else {
            let hint = "Your local AI compares confirmed Ornn prices. Cloak checks Coinbase and Kalshi separately. Paper only.";
            return panel.child(Ui::quiet_wrap(hint, cx));
        };
        if !run.current(now) {
            return panel.child(Ui::quiet("Run again for current readings.", cx));
        }
        if let Some(p) = &run.prices {
            let average = usd((p.march_sum_cents + 15) / 31);
            let title = match (&run.projection, &run.model) {
                _ if p.days == 31 => format!("March average  ·  {average}/hr"),
                (Some(v), _) => format!("Paper {}  ·  {}/hr", v.side(), usd(v.cents)),
                (_, Some(_)) => "Model chose to wait".into(),
                _ => "Confirmed prices".into(),
            };
            let mut card =
                Ui::card("predict-prices", cx).child(div().text_2xl().font_semibold().child(title));
            let waiting = run.model.is_some() && run.projection.is_none();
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
                let caption = format!("On device · {model} · {basis}");
                card = card.child(Ui::quiet_wrap(caption, cx));
                if waiting {
                    card = card.child(Ui::heading_sm(p.scenarios()));
                }
            }
            let date = p.through.format("%b %-d");
            let last = usd(p.last_cents);
            let period = if waiting && p.days == 0 {
                let from = p.through - chrono::Days::new(29);
                format!("{} – {date}   ·   Latest ", from.format("%b %-d"))
            } else {
                format!("{}   ·   {date} ", p.averages())
            };
            let caption = format!("{period} {last} / hr confirmed");
            let confirmed = format!("{} of 31 March days confirmed", p.days);
            card = card
                .child(Ui::heading_sm(confirmed))
                .child(history(p, cx))
                .child(Ui::quiet_wrap(caption, cx));
            if let Some(history) = p.comparison()
                && run.model.is_some()
            {
                card = card.child(Ui::quiet_wrap(history, cx));
            }
            panel = panel.child(card);
        }
        if let Some(reason) = &run.issue {
            let mut row = Ui::row_wrap().child(Ui::quiet_wrap(reason.clone(), cx));
            if run.prices.is_some() && !disabled {
                row = row.child(Self::predict_open_chat("predict-model", cx));
            }
            panel = panel.child(row);
        }
        let issuer = run
            .issuer
            .as_deref()
            .unwrap_or("Issuer status unavailable.");
        let check = format!("Kalshi · March H100 · {issuer}");
        let market = Ui::col()
            .gap_1()
            .child(Ui::heading_sm("Coinbase market check"))
            .child(Ui::quiet_wrap(run.account.clone(), cx))
            .child(Ui::quiet_wrap(check, cx));
        panel.child(market)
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
            let mut draw = |path: PathBuilder, color| {
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            let mut threshold = PathBuilder::stroke(px(1.));
            threshold.move_to(pt(0, 260));
            threshold.line_to(pt(29, 260));
            draw(threshold, muted.opacity(0.5));
            let mut trend = PathBuilder::stroke(px(2.));
            trend.move_to(pt(0, samples[0]));
            for (i, price) in samples.iter().enumerate().skip(1) {
                trend.line_to(pt(i, *price));
            }
            draw(trend, accent);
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
