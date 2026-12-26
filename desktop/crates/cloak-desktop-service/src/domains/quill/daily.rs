//! Intraday, in-memory matching. Only explicit journal saves outlive the session.
use super::{
    DesktopService, ServiceInner, Source, available, broadcast_workspace_update, forecast, matching,
};
use crate::domains::coinbase::{CoinbaseScope, check_posture};
use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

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

#[derive(Clone)]
pub enum Change {
    Limit(Lane, Limit),
    Bankroll(u32),
    Ignore(String, u64),
    Samples,
    Clear,
}

pub struct Board {
    pub limits: [Limit; 2],
    pub bankroll: u32,
    pub rows: Vec<Row>,
    pub loaded: Option<DateTime<Local>>,
    pub stale: bool,
    pub samples: bool,
    pub busy: bool,
    pub refresh_due: bool,
    pub blocked: Option<String>,
    pub error: Option<String>,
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

pub(super) struct Market {
    id: String,
    title: String,
    closes: DateTime<Local>,
    pub(super) key: Option<Vec<String>>,
    pub(super) release: Option<(String, NaiveDate)>,
}

impl Market {
    fn new(id: &str, title: &str, closes: DateTime<Local>) -> Self {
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
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            || title.is_empty()
            || title.len() > 300
            || title.chars().any(char::is_control)
        {
            return None;
        }
        let raw = v.get("closesAt")?;
        let closes = if let Some(s) = raw.as_str().filter(|s| s.contains('T')) {
            DateTime::parse_from_rfc3339(s).ok()?.with_timezone(&Local)
        } else {
            let n = raw.as_i64().or_else(|| raw.as_str()?.parse().ok())?;
            if n > 10_000_000_000 {
                DateTime::from_timestamp_millis(n)?
            } else {
                DateTime::from_timestamp_secs(n)?
            }
            .with_timezone(&Local)
        };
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

struct Observation {
    source: Source,
    saved: Option<Uuid>,
    model: Option<String>,
    hits: Vec<matching::Hit>,
}

#[derive(Default)]
pub(super) struct Daily {
    pub(super) research: BTreeSet<String>,
    observations: Vec<Observation>,
    limits: [Limit; 2],
    bankroll: Option<u32>,
    markets: Vec<Market>,
    loaded: Option<DateTime<Local>>,
    samples: bool,
    request: Option<Uuid>,
    attempt: Option<NaiveDate>,
    error: Option<String>,
}

impl Daily {
    pub(super) fn observe(&mut self, source: Source, model: Option<String>, text: &str) {
        if text.len() > 65536 || text.is_empty() {
            return;
        }
        let today = Local::now().date_naive();
        self.observations
            .retain(|o| o.source.sent.date_naive() == today);
        let hits = matching::compare(text, &self.markets, source.sent);
        self.observations.push(Observation {
            source,
            saved: None,
            model,
            hits,
        });
    }

    pub(super) fn link_saved(&mut self, source: &Source, id: Uuid) {
        for o in &mut self.observations {
            if o.source.thread == source.thread && o.source.message == source.message {
                o.saved = Some(id);
            }
        }
    }

    pub(super) fn has_saved(&self) -> bool {
        self.observations.iter().any(|o| o.saved.is_some())
    }

    pub(super) fn retain_saved(&mut self, live: &BTreeSet<Uuid>) {
        self.observations
            .retain(|o| o.saved.is_none_or(|id| live.contains(&id)));
    }

    pub(super) fn revoke(&mut self, id: &str, research: Option<bool>) {
        self.observations
            .retain(|o| o.source.thread != id || research.is_some_and(|r| r != o.model.is_some()));
    }
    pub(super) fn ignore(&mut self, thread: &str, message: u64) {
        self.observations
            .retain(|o| o.source.thread != thread || o.source.message != message);
    }

    pub(super) fn pause(&mut self) {
        self.observations.clear();
        if self.request.take().is_some() {
            self.attempt = None;
        }
    }

    fn install(g: &mut ServiceInner, markets: Vec<Market>, samples: bool) {
        let q = &mut g.skycloak.quill.daily;
        q.loaded = Some(Local::now());
        q.samples = samples;
        q.error = None;
        q.request = None;
        q.markets = markets;
        let mut obs = std::mem::take(&mut q.observations);
        let today = Local::now().date_naive();
        obs.retain_mut(|o| {
            if o.source.sent.date_naive() != today {
                return false;
            }
            let role = if o.model.is_some() {
                "assistant"
            } else {
                "user"
            };
            let Some(m) = o.source.message_for_role(g, role) else {
                return false;
            };
            o.hits = matching::compare(&m.content, &g.skycloak.quill.daily.markets, o.source.sent);
            true
        });
        g.skycloak.quill.daily.observations = obs;
    }

    pub(super) fn change(g: &mut ServiceInner, change: Change) -> Result<(), String> {
        let q = &mut g.skycloak.quill.daily;
        match change {
            Change::Limit(lane, l) if GRADES.contains(&l.grade) && SIZES.contains(&l.bps) => {
                q.limits[lane as usize] = l
            }
            Change::Bankroll(n) if BANKROLLS.contains(&n) => q.bankroll = Some(n),
            Change::Ignore(thread, message) => q.ignore(&thread, message),
            Change::Samples => {
                let closes = DateTime::parse_from_rfc3339("2030-02-01T00:00:00Z")
                    .unwrap()
                    .with_timezone(&Local);
                let list = [
                    ("atlas4", "Will Atlas 4 be public by January 31, 2030?"),
                    ("atlas5", "Will Atlas 5 be public by January 31, 2030?"),
                    ("nova", "Will Nova ship 10,000 units by January 31, 2030?"),
                ]
                .map(|(id, name)| Market::new(id, name, closes));
                Self::install(g, list.into(), true);
            }
            Change::Clear => {
                q.pause();
                q.loaded = None;
                q.samples = false;
                q.markets.clear();
                q.error = None;
                q.attempt = None;
                // Keep a pending personal journal suggestion independent of the cleared list.
                for turn in g.skycloak.quill.pending.values_mut() {
                    turn.match_markets = false;
                }
            }
            _ => return Err("Choose a value on the paper sizing chart.".into()),
        }
        Ok(())
    }

    pub(super) fn view(&self, g: &ServiceInner, verified: bool) -> Board {
        let now = Local::now();
        let today = now.date_naive();
        let stale = !self.samples && self.loaded.is_some_and(|t| t.date_naive() != today);
        let bankroll = self.bankroll.unwrap_or(1000);
        let mut remaining = bankroll * 100;
        let mut rows = Vec::new();
        for (i, m) in self
            .markets
            .iter()
            .enumerate()
            .filter(|(_, m)| !stale && m.closes > now)
        {
            let mut evidence: Vec<Evidence> = Vec::new();
            let mut conflict = false;
            let mut side = None;
            let mut cents = 0;
            for (o, h) in self.observations.iter().rev().flat_map(|o| {
                o.hits
                    .iter()
                    .filter(|h| h.market == i)
                    .map(move |hit| (o, hit))
            }) {
                let src = &o.source;
                if src.sent.date_naive() != today || (!verified && o.saved.is_some()) {
                    continue;
                }
                let (lane, role, author) = match &o.model {
                    Some(name) => (Lane::Research, "assistant", name.as_str()),
                    None => (Lane::Conviction, "user", "You"),
                };
                let Some(quote) = src
                    .message_for_role(g, role)
                    .and_then(|m| m.content.get(h.span.clone()))
                else {
                    continue;
                };
                if side.replace(h.yes).is_some_and(|s| s != h.yes) {
                    conflict = true;
                }
                // Keep the evidence that actually qualifies for a budget. Prefer the latest on ties.
                if let Some(index) = evidence
                    .iter()
                    .position(|e| e.lane == lane && e.yes == h.yes)
                {
                    if evidence[index].grade >= h.grade {
                        continue;
                    }
                    evidence.remove(index);
                }
                evidence.push(Evidence {
                    lane,
                    thread: src.thread.clone(),
                    message: src.message,
                    quote: quote.to_string(),
                    yes: h.yes,
                    grade: h.grade,
                    attribution: format!("{author} · {}", src.sent.format("%H:%M")),
                });
            }
            // One event, one budget. Agreement never doubles exposure.
            let mut qualified = false;
            for e in &evidence {
                let limit = self.limits[e.lane as usize];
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
            let reason = if !verified {
                Some("Waiting for the forecast journal")
            } else if conflict {
                Some("Forecasts disagree")
            } else if self.error.is_some() {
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
            remaining -= cents;
            rows.push(Row {
                id: m.id.clone(),
                title: m.title.clone(),
                closes: m.closes,
                binary: m.key.is_some(),
                evidence,
                cents,
                conflict,
                reason,
            });
        }
        rows.sort_by_key(|r| r.evidence.is_empty());
        let blocked = check_posture(&g.meta, None, true)
            .err()
            .map(|e| e.to_string());
        Board {
            blocked,
            bankroll,
            rows,
            limits: self.limits,
            loaded: self.loaded,
            stale,
            samples: self.samples,
            busy: self.request.is_some(),
            error: self.error.clone(),
            refresh_due: !g.skycloak.quill.paused
                && stale
                && self.attempt != Some(today)
                && self.request.is_none(),
        }
    }
}

pub struct Request {
    ticket: Uuid,
    scope: CoinbaseScope,
}
impl DesktopService {
    pub fn quill_begin_refresh(&self) -> Option<Request> {
        let mut g = self.lock_inner();
        if !available(&g) || g.skycloak.quill.paused {
            return None;
        }
        let scope = CoinbaseScope {
            expected_generation: g.meta.service_generation,
            expected_policy_epoch: g.meta.policy_epoch,
        };
        let daily = &mut g.skycloak.quill.daily;
        if daily.request.is_some() {
            return None;
        }
        let ticket = Uuid::new_v4();
        daily.request = Some(ticket);
        daily.attempt = Some(Local::now().date_naive());
        broadcast_workspace_update(&mut g, None);
        Some(Request { ticket, scope })
    }

    pub fn quill_refresh_markets(&self, req: Request) {
        let check = |g: &ServiceInner| {
            if !available(g) || g.skycloak.quill.daily.request != Some(req.ticket) {
                return Err("Market refresh cancelled.".to_owned());
            }
            check_posture(&g.meta, Some(req.scope), true).map_err(|e| e.to_string())
        };
        let posture = check(&self.lock_inner());
        let result = posture
            .and_then(|posture| {
                cloak_core::coinbase_cli::open_prediction_events(&self.data_dir(), posture)
            })
            .and_then(catalogue);
        let mut g = self.lock_inner();
        if g.skycloak.quill.daily.request != Some(req.ticket) {
            return;
        }
        match check(&g).and(result) {
            Ok(list) => Daily::install(&mut g, list, false),
            Err(error) => {
                let daily = &mut g.skycloak.quill.daily;
                daily.request = None;
                daily.error = Some(error);
            }
        }
        broadcast_workspace_update(&mut g, None);
    }
}
