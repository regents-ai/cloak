//! The account search and the related issuer listing are independent reads.
//! A public result never supplies an account quote or opens a position.
use super::super::{chains::h100_cutoff, products};
use crate::coinbase_cli::{
    CoinbasePosture,
    prediction::{self, Read},
};
use serde_json::Value;
use std::path::Path;

const RELATED: &str = "KXH100MS-27MAR";

pub(super) fn issuer(bytes: &[u8]) -> Option<String> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    if data["event"]["event_ticker"] != RELATED {
        return None;
    }
    let rows = data["markets"].as_array()?;
    if rows.is_empty() || rows.iter().any(|m| m["event_ticker"] != RELATED) {
        return None;
    }
    let closed = rows.iter().all(|m| {
        matches!(
            m["status"].as_str(),
            Some("closed" | "finalized" | "settled")
        )
    });
    let hourly = rows.iter().all(|m| {
        m["rules_secondary"]
            .as_str()
            .is_some_and(|r| r.contains("arithmetic mean of hourly values reported by Ornn"))
    });
    let strike = rows
        .iter()
        .all(|m| m["floor_strike"].as_f64().is_some_and(|v| v != 2.60));
    let mut summary = vec![if closed {
        format!("All {} contracts closed", rows.len())
    } else {
        format!("{} contracts", rows.len())
    }];
    if hourly {
        summary.push("hourly average".into());
    }
    if strike {
        summary.push("no $2.60 threshold".into());
    }
    Some(summary.join(" · "))
}

// A discovery result never confirms trading eligibility. Only surface an open
// product for human review when its own rules describe the same daily series.
fn daily_candidate(q: &products::Quote) -> bool {
    let Some(rules) = &q.rules else {
        return false;
    };
    let rules = rules.to_ascii_lowercase();
    let name = q.name.to_ascii_lowercase();
    let month_end = h100_cutoff() - chrono::Duration::days(7);
    let threshold = regex::Regex::new(
        r"(?:^|\b(?:is|be|was|averages?) )(?:above|greater than|more than) +\$2\.60(?:[^0-9]|$)",
    )
    .expect("strict threshold");
    let month =
        regex::Regex::new(r"\b(?:in|for|during|of) (?:the (?:full )?month of )?march 2027\b")
            .expect("observation month");
    let units = regex::Regex::new(r"\bper (?:gpu[- ])?hour\b|/gpu-hour\b").expect("hourly units");
    let index = regex::Regex::new(r"\bocpi-h100(?:[^a-z0-9_-]|$)").expect("daily index");
    q.open
        && q.expires >= month_end
        && q.expires <= h100_cutoff()
        && threshold.is_match(&name)
        && threshold.is_match(&rules)
        && month.is_match(&rules)
        && units.is_match(&rules)
        && index.is_match(&rules)
        && q.outcome
            .as_deref()
            .is_none_or(|s| s.eq_ignore_ascii_case("yes"))
        && [
            "ornn",
            "arithmetic mean",
            "finalized daily",
            "nearest cent",
            "yes",
        ]
        .iter()
        .all(|s| rules.contains(s))
        && (rules.contains("following day is published") || rules.contains("next day is published"))
        && ![
            "hourly",
            "at least",
            "or above",
            "or equal",
            "below ",
            "not above",
            "first week",
            "last week",
            "resolves to no",
            "result is no",
        ]
        .iter()
        .any(|s| rules.contains(s) || name.contains(s))
}

fn compare(
    read: impl Fn(Read<'_>) -> Result<Value, String>,
) -> Result<(String, Option<String>), String> {
    let search = read(Read::Search("H100 GPU rental March 2027"))?;
    let candidates = products::results(&search)?;
    if candidates.is_empty() {
        return Ok(("No results for March H100 rentals.".into(), None));
    }
    let candidates = candidates.iter().filter(|item| {
        let title = item.name.to_ascii_lowercase();
        item.id == RELATED
            || (title.contains("h100") && title.contains("mar") && title.contains("2027"))
    });
    let mut inspected = 0;
    for item in candidates.take(3) {
        let data = read(Read::Event(&item.id))?;
        if data["event"] == item.id
            && matches!(
                data["status"].as_str(),
                Some("closed" | "settled" | "finalized" | "expired")
            )
        {
            continue;
        }
        let event = products::event(&item.id, &data)?;
        let list = products::list(event, &read(Read::Products(&item.id))?)?;
        for product in list.contracts.iter().filter(|c| c.name.contains("2.60")) {
            if inspected >= 3 {
                return Ok((
                    "More contracts to review. No exact match verified.".into(),
                    None,
                ));
            }
            inspected += 1;
            let raw = read(Read::Contract(&product.id))?;
            let q = products::contract(&product.id, &raw)?;
            if raw["tradable"] == true
                && raw.get("event").is_none_or(|event| event == &item.id)
                && daily_candidate(&q)
            {
                return Ok((
                    format!(
                        "Possible daily match · {}. Review the terms on Coinbase.",
                        q.symbol
                    ),
                    Some(format!(
                        "https://www.coinbase.com/predictions/event/{}",
                        item.id
                    )),
                ));
            }
        }
    }
    Ok((
        "No matching open contract verified in these results.".into(),
        None,
    ))
}

pub(super) fn check(
    dir: &Path,
    permit: impl Fn() -> Result<CoinbasePosture, String>,
) -> Result<(String, Option<String>), String> {
    let account = prediction::connection(dir, permit()?)?;
    let started = std::time::Instant::now();
    let result = compare(|what| {
        if started.elapsed() >= std::time::Duration::from_secs(18) {
            return Err("Coinbase took too long. Check markets separately.".into());
        }
        account.read(dir, permit()?, what)
    })?;
    if account != prediction::connection(dir, permit()?)? {
        return Err("Coinbase changed during the check. Run again.".into());
    }
    Ok(result)
}
