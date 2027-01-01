//! Paper predictions. The caller supplies local, consented evidence and the
//! current network policy. All matching against saved chat text happens locally.
pub mod assist;
pub mod chains;
pub mod daily;
pub mod desk;
pub mod forecast;
pub mod h100;
pub mod issuer;
pub mod matching;
mod paper;
pub mod products;
pub mod replay;

use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc};

pub const GRADES: [u8; 3] = [95, 98, 100];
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

#[derive(Clone, Copy, PartialEq, Eq)]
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
    pub issuer: Option<Arc<issuer::Snapshot>>,
    pub evidence: Vec<Evidence>,
    pub cents: u32,
    pub estimate: Option<String>,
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
    /// Explicit probability of the forecast side in hundredths of a percent.
    pub probability: Option<u32>,
}

impl Limit {
    pub const MAX_BPS: u32 = 500;
    pub const STEP_BPS: u32 = 25;

    pub fn share(bps: u32) -> String {
        if bps == 0 {
            "Watch".into()
        } else {
            format!("{}.{:02}%", bps / 100, bps % 100)
        }
    }

    pub fn label(self, lane: Lane) -> String {
        format!(
            "{}  ·  ≥ {}  ·  {}",
            lane.name(),
            self.grade,
            Self::share(self.bps)
        )
    }
}

impl Evidence {
    fn side(&self) -> &'static str {
        if self.yes { "Yes" } else { "No" }
    }

    pub fn label(&self) -> String {
        let chance = self
            .probability
            .map(|p| format!(" {}", paper::percent(p)))
            .unwrap_or_default();
        format!(
            "{}  ·  {}{chance}  ·  Wording match {}",
            self.lane.name(),
            self.side(),
            self.grade
        )
    }
}

impl Row {
    pub fn allocation(&self) -> String {
        match (self.evidence.first(), self.reason, &self.estimate) {
            (None, _, _) if self.binary => "No matching forecast".into(),
            (None, _, _) => "Browse only · no clear Yes or No question".into(),
            (_, Some(reason), _) => format!("{reason} · No allocation"),
            (_, _, Some(estimate)) => estimate.clone(),
            (Some(e), None, None) => format!(
                "Paper {}  ·  ${}.{:02}",
                e.side(),
                self.cents / 100,
                self.cents % 100
            ),
        }
    }

    pub fn deadline(&self) -> String {
        format!(
            "{}  ·  Closes {}",
            self.id,
            self.closes.format("%b %-d, %Y %H:%M\u{a0}%Z")
        )
    }
}

pub struct Market {
    pub id: String,
    pub title: String,
    pub closes: DateTime<Local>,
    issuer: Option<Arc<issuer::Snapshot>>,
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
            issuer: None,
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
    fn paper_row(
        &self,
        evidence: Vec<Evidence>,
        limits: &[Limit; 2],
        bankroll: u32,
        remaining: u32,
        feed: Feed,
        unavailable: Option<&'static str>,
    ) -> Row {
        let conflict = evidence.windows(2).any(|pair| pair[0].yes != pair[1].yes);
        let mut cents = 0;
        // One event, one budget. Agreement never doubles exposure.
        let mut qualified = false;
        let mut probability = Some(10_000);
        for e in &evidence {
            let limit = limits[e.lane as usize];
            if e.grade < limit.grade {
                continue;
            }
            qualified = true;
            if limit.bps > 0 {
                probability = probability.zip(e.probability).map(|(a, b)| a.min(b));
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
        } else if !qualified {
            Some("Below your match threshold")
        } else if cents == 0 {
            Some("Watch only")
        } else if unavailable.is_some() {
            unavailable
        } else if feed == Feed::Coinbase {
            Some("Check a public offer to estimate a position")
        } else if feed == Feed::Samples && cents > remaining {
            Some("Outside the remaining paper bankroll")
        } else {
            None
        };
        let mut estimate = None;
        if reason.is_some() {
            cents = 0;
        } else if feed.public() {
            let (reserved, summary) = paper::estimate(
                self.issuer.as_deref(),
                &evidence[0],
                probability,
                cents.min(remaining),
            );
            cents = reserved;
            estimate = Some(summary);
        }
        Row {
            id: self.id.clone(),
            title: self.title.clone(),
            closes: self.closes,
            binary: self.key.is_some(),
            issuer: self.issuer.clone(),
            evidence,
            cents,
            estimate,
            conflict,
            reason,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Feed {
    #[default]
    Coinbase,
    Public,
    Link,
    Samples,
}

impl Feed {
    pub fn public(self) -> bool {
        matches!(self, Self::Public | Self::Link)
    }
}

// The daily list belongs to Predict. It can refresh or be discarded without
// resetting the agent's watches. No conversation text is stored here.
#[derive(Default)]
pub struct EventList {
    pub limits: [Limit; 2],
    pub bankroll: Option<u32>,
    pub markets: Vec<Market>,
    attempt: Option<(NaiveDate, Feed)>,
    pub error: Option<String>,
    loaded: Option<DateTime<Local>>,
    feed: Feed,
}

#[derive(Default)]
pub struct Board {
    pub desk: desk::Desk,
    pub feed: Feed,
    pub limits: [Limit; 2],
    pub bankroll: u32,
    pub rows: Vec<Row>,
    pub loaded: Option<DateTime<Local>>,
    pub stale: bool,
    pub busy: bool,
    pub discovering: bool,
    pub refresh_due: Option<desk::Action>,
    pub blocked: Option<String>,
    pub error: Option<String>,
}

impl Board {
    pub fn overview(&self) -> Option<String> {
        let when = self.loaded?.format("%b %-d, %H:%M");
        let list = match self.feed {
            Feed::Public => "Kalshi · Public markets",
            Feed::Link => "Kalshi · Public snapshot",
            Feed::Samples => "Fictional samples",
            Feed::Coinbase => "Coinbase",
        };
        if self.rows.is_empty() {
            return Some(format!("{list} · {when} · No open events"));
        }
        let matched = self.rows.iter().filter(|r| !r.evidence.is_empty()).count();
        Some(format!(
            "{list}  ·  {when}  ·  {matched} of {} matched",
            self.rows.len()
        ))
    }

    pub fn assigned_cents(&self) -> u32 {
        self.rows.iter().map(|r| r.cents).sum()
    }
}

impl Market {
    pub fn samples() -> Vec<Self> {
        let closes = DateTime::parse_from_rfc3339("2030-02-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Local);
        [
            ("atlas4", "Will Atlas 4 be public by January 31, 2030?"),
            ("atlas5", "Will Atlas 5 be public by January 31, 2030?"),
            ("nova", "Will Nova ship 10,000 units by January 31, 2030?"),
        ]
        .map(|(id, name)| Market::new(id, name, closes))
        .into()
    }
}

impl EventList {
    pub fn install(&mut self, markets: Vec<Market>, feed: Feed) {
        self.loaded = Some(Local::now());
        self.feed = feed;
        self.error = None;
        self.markets = markets;
    }

    pub fn clear(&mut self) {
        self.markets.clear();
        self.loaded = None;
        self.attempt = None;
        self.error = None;
        self.feed = Feed::Coinbase;
    }

    pub fn contains_open(&self, id: &str) -> bool {
        self.feed == Feed::Coinbase
            && self
                .markets
                .iter()
                .any(|m| m.id == id && m.closes > Local::now())
    }

    /// Only ask the owner for eligible evidence when markets are in scope.
    pub fn board(
        &self,
        desk: &desk::Desk,
        mode: desk::Mode,
        busy: bool,
        paused: bool,
        blocked: Option<String>,
        evidence: impl Fn(usize, NaiveDate) -> Vec<Evidence>,
    ) -> Board {
        let mut view = Board {
            desk: desk.snapshot(mode, self.feed),
            busy,
            blocked,
            ..Board::default()
        };
        if !mode.markets() {
            view.blocked = view
                .blocked
                .map(|_| "Use Normal Web with Offline Session off to check Chainagent.".to_owned());
            return view;
        }

        let now = Local::now();
        let today = now.date_naive();
        view.limits = self.limits;
        view.bankroll = self.bankroll.unwrap_or(1000);
        if mode == desk::Mode::Coinbase && self.feed.public() {
            return view;
        }
        if self.feed != Feed::Coinbase || self.loaded.is_some() || mode == desk::Mode::Coinbase {
            view.error = self.error.clone();
        }
        view.feed = self.feed;
        view.loaded = self.loaded;
        view.stale =
            self.feed != Feed::Samples && self.loaded.is_some_and(|t| t.date_naive() != today);
        if !paused && !busy && desk.review.is_none() && view.blocked.is_none() {
            if mode == desk::Mode::Predict
                && !view.desk.browsing()
                && (self.loaded.is_none() || (view.stale && self.feed == Feed::Public))
                && self.attempt != Some((today, Feed::Public))
            {
                view.refresh_due = Some(desk::Action::Discover);
            } else if mode == desk::Mode::Coinbase
                && !desk.browsing()
                && view.stale
                && self.feed == Feed::Coinbase
                && self.attempt != Some((today, Feed::Coinbase))
            {
                view.refresh_due = Some(desk::Action::Catalogue);
            }
        }
        if view.stale {
            return view;
        }

        let mut remaining = view.bankroll * 100;
        let unavailable = if self.error.is_some() {
            Some("Refresh to resume sizing")
        } else if self.feed.public() && busy {
            Some("Checking markets")
        } else if self.feed.public() && view.blocked.is_some() {
            Some("Offline")
        } else {
            None
        };
        for (i, market) in self
            .markets
            .iter()
            .enumerate()
            .filter(|(_, m)| m.closes > now)
        {
            let row = market.paper_row(
                evidence(i, today),
                &self.limits,
                view.bankroll,
                remaining,
                self.feed,
                unavailable,
            );
            remaining -= row.cents;
            view.rows.push(row);
        }
        view.rows.sort_by_key(|r| r.evidence.is_empty());
        view
    }
}
