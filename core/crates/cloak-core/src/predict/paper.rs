//! Current paper estimates, never historical fills. For a one-dollar payout
//! an ask in ten-thousandths of a dollar compares directly with probability
//! in hundredths of a percent.
use super::{
    Evidence,
    issuer::{Snapshot, ticks},
};
use chrono::Local;

fn decimal(n: u32) -> String {
    let s = format!("{}.{:02}", n / 100, n % 100);
    s.trim_end_matches('0').trim_end_matches('.').into()
}

pub(super) fn percent(bps: u32) -> String {
    format!("{}%", decimal(bps))
}

pub(super) fn estimate(
    book: Option<&Snapshot>,
    call: &Evidence,
    probability: Option<u32>,
    budget: u32,
) -> (u32, String) {
    let Some(book) = book else {
        return (0, "No public offer".into());
    };
    let now = Local::now();
    if now < book.checked || now > book.expires() {
        return (0, "Offer expired · Refresh for a new price".into());
    }
    let Some(chance) = probability else {
        return (
            0,
            "Watch · Add a probability after the forecast, e.g. Yes: 70%.".into(),
        );
    };
    let yes = book.yes_ask_dollars.as_deref().and_then(ticks);
    let no = book.no_ask_dollars.as_deref().and_then(ticks);
    if matches!((yes, no), (Some(y), Some(n)) if y + n < 10_000) {
        return (0, "Inconsistent prices · Refresh the offer".into());
    }
    let (price, depth) = if call.yes {
        (yes, book.yes_quantity)
    } else {
        (no, book.no_quantity)
    };
    let side = call.side();
    let Some(ask) = price else {
        return (0, format!("Missing price for {side}"));
    };
    let cost = decimal(ask);
    if chance <= ask {
        return (
            0,
            format!("Pass · {} {side} vs {cost}¢ ask", percent(chance)),
        );
    }
    let Some(available) = depth else {
        return (0, "No verified quantity at this price".into());
    };
    if available == 0 {
        return (0, "No whole contracts available".into());
    }
    let contracts = available.min(budget * 100 / ask);
    if contracts == 0 {
        return (0, "One contract exceeds the paper budget".into());
    }
    // Reserve up to the next cent per event so the sum stays within the
    // shared bankroll. Keep the exact sub-cent cost visible on the row.
    let total = ask * contracts;
    let amount = if total.is_multiple_of(100) {
        format!("{}.{:02}", total / 10_000, total / 100 % 100)
    } else {
        format!("{}.{:04}", total / 10_000, total % 10_000)
    };
    (
        total.div_ceil(100),
        format!("Paper {side} · {contracts} × {cost}¢ · ${amount}"),
    )
}
