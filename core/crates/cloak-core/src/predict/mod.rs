//! Paper predictions. The caller supplies local, consented evidence and the
//! current network policy. No chat text is sent to the two external services.
pub mod chains;
pub mod desk;
pub mod forecast;
pub mod matching;
pub mod products;
pub mod replay;

use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;
use std::collections::BTreeSet;

pub const GRADES: [u8; 3] = [95, 98, 100];
pub const SIZES: [u32; 5] = [200, 100, 50, 25, 0];
pub const BANKROLLS: [u32; 3] = [100, 1000, 10000];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Conviction,
    Research,
}
impl Lane {
    pub fn name(self) -> &'static str {
        match self {
            Self::Conviction => "Conviction",
            Self::Research => "External Research",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Limit {
    pub grade: u8,
    pub bps: u32,
}
impl Default for Limit {
    fn default() -> Self {
        Self { grade: 98, bps: 0 }
    }
}

pub struct Row {
    pub id: String,
    pub title: String,
    pub closes: DateTime<Local>,
    pub binary: bool,
    pub evidence: Vec<Evidence>,
    pub cents: u32,
    pub conflict: bool,
    pub reason: Option<&'static str>,
}
pub struct Evidence {
    pub lane: Lane,
    pub thread: String,
    pub message: u64,
    pub attribution: String,
    pub quote: String,
    pub grade: u8,
    pub yes: bool,
}

pub struct Market {
    pub id: String,
    pub title: String,
    pub closes: DateTime<Local>,
    key: Option<Vec<String>>,
    release: Option<(String, NaiveDate)>,
}

impl Market {
    pub fn new(id: &str, title: &str, closes: DateTime<Local>) -> Self {
        let release = title
            .strip_prefix("Will ")
            .and_then(|s| s.strip_suffix('?'))
            .and_then(|s| s.split_once(" be "))
            .and_then(|(name, pred)| {
                forecast::suggest(
                    &format!("{name} will be {pred}."),
                    Local::now().fixed_offset(),
                )
            })
            .map(|f| (f.subject.to_lowercase(), f.by));
        Self {
            id: id.into(),
            title: title.into(),
            closes,
            key: matching::key(title),
            release,
        }
    }

    fn parse(v: &Value) -> Option<Self> {
        if !v.get("status")?.as_str()?.eq_ignore_ascii_case("open") {
            return None;
        }
        let id = v.get("event")?.as_str()?;
        let title = v.get("name")?.as_str()?.trim();
        if !crate::coinbase_cli::prediction::market_id(id)
            || title.is_empty()
            || title.len() > 300
            || title.chars().any(char::is_control)
        {
            return None;
        }
        let closes = chains::time(v.get("closesAt")?)?.with_timezone(&Local);
        (closes > Local::now()).then(|| Self::new(id, title, closes))
    }
}

fn catalogue(json: Value) -> Result<Vec<Market>, String> {
    let events = json
        .get("events")
        .and_then(Value::as_array)
        .ok_or("Coinbase returned an unfamiliar market list.")?;
    let mut seen = BTreeSet::new();
    let mut markets: Vec<_> = events
        .iter()
        .take(100)
        .filter_map(Market::parse)
        .filter(|m| seen.insert(m.id.clone()))
        .collect();
    if markets.is_empty() && !events.is_empty() {
        return Err("No open events with a usable closing time.".into());
    }
    markets.sort_by_key(|m| m.closes);
    Ok(markets)
}

impl Market {
    pub fn paper_row(
        &self,
        evidence: Vec<Evidence>,
        limits: &[Limit; 2],
        bankroll: u32,
        remaining: u32,
        needs_refresh: bool,
    ) -> Row {
        let conflict = evidence.windows(2).any(|pair| pair[0].yes != pair[1].yes);
        let mut cents = 0;
        // One event, one budget. Agreement never doubles exposure.
        let mut qualified = false;
        for e in &evidence {
            let limit = limits[e.lane as usize];
            if e.grade < limit.grade {
                continue;
            }
            qualified = true;
            if limit.bps > 0 {
                let amount = bankroll * limit.bps / 100;
                cents = if cents == 0 {
                    amount
                } else {
                    amount.min(cents)
                };
            }
        }
        let reason = if conflict {
            Some("Forecasts disagree")
        } else if needs_refresh {
            Some("Refresh to resume sizing")
        } else if !qualified {
            Some("Below your match threshold")
        } else if cents == 0 {
            Some("Watch only")
        } else if cents > remaining {
            Some("Outside the remaining paper bankroll")
        } else {
            None
        };
        if reason.is_some() {
            cents = 0;
        }
        Row {
            id: self.id.clone(),
            title: self.title.clone(),
            closes: self.closes,
            binary: self.key.is_some(),
            evidence,
            cents,
            conflict,
            reason,
        }
    }
}
