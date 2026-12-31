//! Paper forecasting state, shared across entry points. Hold message references and
//! match spans only. Ask the host for eligible text at the point of use.
use super::{
    BANKROLLS, Board, EventList, Evidence, Feed, GRADES, Lane, Limit, Market,
    desk::{self, Action},
    matching,
};
use chrono::{DateTime, FixedOffset, Local};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Source {
    pub thread: String,
    pub message: u64,
    pub digest: [u8; 32],
    pub sent: DateTime<FixedOffset>,
    pub queued: bool,
}

#[derive(Clone)]
pub enum Change {
    Limit(Lane, Limit),
    Bankroll(u32),
    Ignore(String, u64),
    Samples,
    Clear,
    Prepare(desk::Prepare),
    Back,
}

struct Observation {
    source: Source,
    saved: Option<Uuid>,
    model: Option<String>,
    hits: Vec<matching::Hit>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    id: Uuid,
    source: desk::Mode,
    discovering: bool,
}

#[derive(Default)]
pub struct Daily {
    desk: desk::Desk,
    pub research: BTreeSet<String>,
    observations: Vec<Observation>,
    list: EventList,
    request: Option<Ticket>,
}

impl Daily {
    pub fn observe(&mut self, source: Source, model: Option<String>, text: &str) {
        if text.len() > 65536 || text.is_empty() {
            return;
        }
        let today = Local::now().date_naive();
        self.observations
            .retain(|o| o.source.sent.date_naive() == today);
        let hits = matching::compare(text, &self.list.markets, source.sent);
        self.observations.push(Observation {
            source,
            saved: None,
            model,
            hits,
        });
    }

    pub fn link_saved(&mut self, source: &Source, id: Uuid) {
        for o in &mut self.observations {
            if o.source.thread == source.thread && o.source.message == source.message {
                o.saved = Some(id);
            }
        }
    }

    pub fn has_saved(&self) -> bool {
        self.observations.iter().any(|o| o.saved.is_some())
    }

    pub fn retain_saved(&mut self, live: &BTreeSet<Uuid>) {
        self.observations
            .retain(|o| o.saved.is_none_or(|id| live.contains(&id)));
    }

    pub fn revoke(&mut self, id: &str, research: Option<bool>, no_chats: bool) {
        self.observations
            .retain(|o| o.source.thread != id || research.is_some_and(|r| r != o.model.is_some()));
        if no_chats && self.research.is_empty() && self.request.is_some_and(|t| t.discovering) {
            self.request = None;
            self.list.attempt = None;
        }
    }
    pub fn ignore(&mut self, thread: &str, message: u64) {
        self.observations
            .retain(|o| o.source.thread != thread || o.source.message != message);
    }

    fn clear_markets(&mut self) {
        self.desk.clear_markets();
        if self.request.take_if(|t| t.source.markets()).is_some() {
            self.list.attempt = None;
        }
    }

    pub fn pause(&mut self) {
        self.observations.clear();
        self.clear_markets();
    }

    fn install<'a>(
        &mut self,
        markets: Vec<Market>,
        feed: Feed,
        lookup: impl Fn(&Source, &str) -> Option<&'a str>,
    ) {
        self.list.install(markets, feed);
        let today = Local::now().date_naive();
        self.observations.retain_mut(|o| {
            if o.source.sent.date_naive() != today {
                return false;
            }
            let role = if o.model.is_some() {
                "assistant"
            } else {
                "user"
            };
            let Some(m) = lookup(&o.source, role) else {
                return false;
            };
            o.hits = matching::compare(m, &self.list.markets, o.source.sent);
            true
        });
    }

    pub fn change<'a>(
        &mut self,
        change: Change,
        paused: bool,
        lookup: impl Fn(&Source, &str) -> Option<&'a str>,
    ) -> Result<(), String> {
        match change {
            Change::Limit(lane, l)
                if GRADES.contains(&l.grade)
                    && l.bps <= Limit::MAX_BPS
                    && l.bps.is_multiple_of(Limit::STEP_BPS) =>
            {
                self.list.limits[lane as usize] = l
            }
            Change::Bankroll(n) if BANKROLLS.contains(&n) => self.list.bankroll = Some(n),
            Change::Ignore(thread, message) => self.ignore(&thread, message),
            Change::Prepare(what)
                if self.request.is_none()
                    && !(paused && matches!(what, desk::Prepare::Contract(_))) =>
            {
                self.desk.prepare(what)?
            }
            Change::Samples => {
                self.clear_markets();
                self.install(Market::samples(), Feed::Samples, lookup);
            }
            Change::Clear => {
                self.observations.clear();
                self.clear_markets();
                self.list.clear();
                // Clearing the board must not immediately trigger a fresh download.
                self.list.attempt = Some((Local::now().date_naive(), Feed::Public));
            }
            Change::Back if self.request.is_none() => {
                self.desk.notice = None;
                if self.desk.quote.take().is_none() && self.desk.listing.take().is_none() {
                    self.desk.results = None;
                }
            }
            _ => return Err("Choose a value on the paper sizing chart.".into()),
        }
        Ok(())
    }

    pub fn view<'a>(
        &self,
        mode: desk::Mode,
        paused: bool,
        blocked: Option<String>,
        journal_verified: bool,
        lookup: impl Fn(&Source, &str) -> Option<&'a str>,
    ) -> Board {
        let mut board = self.list.board(
            &self.desk,
            mode,
            self.request.is_some(),
            paused,
            blocked,
            |i, today| {
                let mut evidence: Vec<Evidence> = Vec::new();
                for (o, h) in self.observations.iter().rev().flat_map(|o| {
                    o.hits
                        .iter()
                        .filter(|h| h.market == i)
                        .map(move |hit| (o, hit))
                }) {
                    let src = &o.source;
                    if src.sent.date_naive() != today || (!journal_verified && o.saved.is_some()) {
                        continue;
                    }
                    let (lane, role, author) = match &o.model {
                        Some(name) => (Lane::Research, "assistant", name.as_str()),
                        None => (Lane::Conviction, "user", "You"),
                    };
                    let Some(quote) = lookup(src, role).and_then(|m| m.get(h.span.clone())) else {
                        continue;
                    };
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
                        probability: h.probability,
                        grade: h.grade,
                        attribution: format!("{author} · {}", src.sent.format("%H:%M")),
                    });
                }
                evidence
            },
        );
        board.discovering = self.request.is_some_and(|t| t.discovering);
        if !journal_verified {
            for row in &mut board.rows {
                row.cents = 0;
                row.estimate = None;
                row.reason = Some("Waiting for the forecast journal");
            }
        }
        board
    }

    pub fn disconnect(&mut self) {
        self.clear_markets();
        self.list.clear();
    }

    pub fn begin(&mut self, action: &Action, paused: bool) -> Option<Ticket> {
        let source = self.desk.source(action);
        if self.request.is_some() || (paused && source.markets()) {
            return None;
        }
        let ticket = Ticket {
            id: Uuid::new_v4(),
            source,
            discovering: matches!(action, Action::Discover),
        };
        if matches!(action, Action::Catalogue | Action::Discover) {
            let feed = if ticket.discovering {
                Feed::Public
            } else {
                Feed::Coinbase
            };
            self.list.attempt = Some((Local::now().date_naive(), feed));
        }
        self.request = Some(ticket);
        self.desk.notice = None;
        Some(ticket)
    }

    pub fn current(&self, ticket: Ticket) -> bool {
        self.request == Some(ticket)
    }

    pub fn snapshot(&self, action: &Action) -> (desk::Desk, bool) {
        let known = matches!(action,Action::Open(id) if self.list.contains_open(id));
        (self.desk.clone(), known)
    }

    pub fn complete<'a>(
        &mut self,
        ticket: Ticket,
        action: &Action,
        mut desk: desk::Desk,
        allowed: Result<(), String>,
        result: Result<Option<Vec<Market>>, String>,
        lookup: impl Fn(&Source, &str) -> Option<&'a str>,
    ) {
        if !self.current(ticket) {
            return;
        }
        self.request = None;
        if let Err(message) = allowed {
            self.desk = desk::Desk::default();
            self.list.error = Some(message);
            return;
        }
        // A watch read may outlive a market clear or sign-out. Never restore old account data.
        if !ticket.source.markets()
            && (desk.connection_changed(&self.desk)
                || (desk.paper.is_some() && self.desk.paper.is_none()))
        {
            desk.clear_markets();
        } else if !self.list.feed.public() && self.desk.connection_changed(&desk) {
            self.list.clear();
        }
        self.desk = desk;
        match result {
            Ok(Some(list)) => {
                let feed = match action {
                    Action::Discover => Feed::Public,
                    Action::PublicEvent(_) => Feed::Link,
                    _ => Feed::Coinbase,
                };
                self.install(list, feed, lookup)
            }
            Ok(None) => {}
            Err(message) if matches!(action, Action::PublicEvent(_)) => {
                self.list.clear();
                self.list.attempt = Some((Local::now().date_naive(), Feed::Public));
                self.desk.notice = Some(message);
            }
            Err(message) if matches!(action, Action::Discover) => {
                self.list.attempt = Some((Local::now().date_naive(), Feed::Public));
                if self.list.loaded.is_none() {
                    self.list.feed = Feed::Public;
                }
                if self.list.feed == Feed::Coinbase {
                    self.desk.notice = Some(message);
                } else {
                    self.list.error = Some(message);
                }
            }
            Err(message) if matches!(action, Action::Catalogue) && self.list.feed.public() => {
                self.desk.notice = Some(message);
            }
            Err(message) if matches!(action, Action::Catalogue) => self.list.error = Some(message),
            Err(message) => self.desk.notice = Some(message),
        }
    }
}
