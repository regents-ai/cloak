//! Only the official H100 SXM series can supply the daily settlements.
use super::{PUBLISHER, Prices, get};
use crate::storage::{SecretStore, StorageError, with_file_lock};
use chrono::{DateTime, Datelike, Days, NaiveDate, Utc, Weekday};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

const UNAVAILABLE: &str = "Ornn’s daily history is unavailable. Check again later.";
const INVALID: &str = "Couldn’t verify the H100 daily prices. No projection.";
const DELAYED: &str = "Ornn hasn’t published enough consecutive daily readings. Check again later.";
const CACHE: &str = "Couldn’t verify the March readings saved on this device.";
const PURPOSE: &[u8] = b"regents-cloak/predict/ocpi-h100/2027-03";
type DaysInMarch = BTreeMap<NaiveDate, u32>;

#[derive(Deserialize)]
struct History {
    success: bool,
    gpu_type: String,
    data: Vec<Price>,
}

#[derive(Deserialize)]
struct Price {
    timestamp: DateTime<Utc>,
    index_value: serde_json::Number,
}

pub(super) async fn read(
    client: &reqwest::Client,
    dir: &Path,
    allowed: impl Fn() -> Result<(), String>,
) -> Result<Prices, String> {
    let page = get(client, PUBLISHER, "text/html")
        .await
        .ok_or(UNAVAILABLE)?;
    // Discover the advertised link again on every read. Never follow an arbitrary link.
    let link = regex::Regex::new(r#"(?i)<a\s[^>]*?\bhref=["'](https://data\.ornn\.com/api/public-index/gpu/H100(?:%20| )SXM/index-history)["']"#)
        .expect("publisher link");
    let page = std::str::from_utf8(&page).map_err(|_| UNAVAILABLE)?;
    let url = link
        .captures(page)
        .and_then(|c| c.get(1))
        .ok_or(UNAVAILABLE)?
        .as_str();
    allowed()?;
    let raw = get(client, url, "application/json")
        .await
        .ok_or(UNAVAILABLE)?;
    allowed()?;
    let stored = dir.join("ocpi-h100-2027-03.sealed");
    with_file_lock(&stored, || -> Result<_, StorageError> {
        let store = SecretStore::new(dir);
        let mut locked: DaysInMarch = store
            .load_sealed_json(&stored, PURPOSE)?
            .unwrap_or_default();
        let count = locked.len();
        let result = calculate(&raw, Utc::now(), &mut locked);
        // Freeze only observed March finals, even when one of the other days is late.
        if count != locked.len() {
            if let Err(reason) = allowed() {
                return Ok(Err(reason));
            }
            store.save_sealed_json(&stored, &locked, PURPOSE)?;
        }
        Ok(result.map_err(String::from))
    })
    .map_err(|_| CACHE)?
}

fn cents(value: &serde_json::Number) -> Option<u32> {
    let s = value.to_string();
    let (dollars, fraction) = s.split_once('.').unwrap_or((&s, ""));
    if fraction.len() > 2 {
        return None;
    }
    format!("{dollars}{fraction:0<2}")
        .parse()
        .ok()
        .filter(|v| (1..=1_000_000).contains(v))
}

// Each timestamp represents New York midnight. The clock changes later
// on the second Sunday in March and the first Sunday in November.
pub(super) fn midnight(day: NaiveDate) -> DateTime<Utc> {
    let sunday = |month, n| {
        NaiveDate::from_weekday_of_month_opt(day.year(), month, Weekday::Sun, n).unwrap()
    };
    let hour = if day > sunday(3, 2) && day <= sunday(11, 1) {
        4
    } else {
        5
    };
    day.and_hms_opt(hour, 0, 0).unwrap().and_utc()
}

fn calculate(
    raw: &[u8],
    now: DateTime<Utc>,
    locked: &mut DaysInMarch,
) -> Result<Prices, &'static str> {
    let march = NaiveDate::from_ymd_opt(2027, 3, 1).unwrap();
    let in_month = |day: &NaiveDate| day.year() == 2027 && day.month() == 3;
    let history: History = serde_json::from_slice(raw).map_err(|_| INVALID)?;
    if !history.success
        || history.gpu_type != "H100 SXM"
        || locked
            .iter()
            .any(|(d, v)| !in_month(d) || !(1..=1_000_000).contains(v))
    {
        return Err(INVALID);
    }
    let mut days = BTreeMap::new();
    for p in history.data {
        let day = p.timestamp.date_naive();
        if p.timestamp > now
            || p.timestamp != midnight(day)
            || days
                .insert(day, cents(&p.index_value).ok_or(INVALID)?)
                .is_some()
        {
            return Err(INVALID);
        }
    }
    let last = *days.keys().next_back().ok_or(DELAYED)?;
    for (&day, &value) in &days {
        if in_month(&day) && days.contains_key(&(day + Days::new(1))) {
            locked.entry(day).or_insert(value);
        }
    }
    let count = locked.len() as u32;
    if locked.keys().any(|day| *day >= last)
        || count < (last - march).num_days().clamp(0, 31) as u32
        || now >= midnight(last + Days::new(2))
    {
        return Err(DELAYED);
    }
    // The newest (unconfirmed) row supplies existence only, never a value.
    let mut daily_cents: Vec<_> = (1..=61)
        .map_while(|i| {
            let d = last - Days::new(i);
            locked.get(&d).or_else(|| days.get(&d)).copied()
        })
        .collect();
    if daily_cents.len() < 30 {
        return Err(DELAYED);
    }
    daily_cents.reverse();
    let recent = &daily_cents[daily_cents.len() - 30..];
    Ok(Prices {
        through: last - Days::new(1),
        last_cents: recent[29],
        week_sum_cents: recent[23..].iter().sum(),
        month_sum_cents: recent.iter().sum(),
        daily_cents,
        days: count,
        march_sum_cents: locked.values().sum(),
    })
}
