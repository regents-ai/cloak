//! Intraday, in-memory matching. Only explicit journal saves outlive the session.
use super::{
    DesktopService, ServiceInner, Source, available, broadcast_workspace_update, matching,
};
use crate::domains::coinbase::{CoinbaseScope, check_posture};
use chrono::{DateTime, Local, NaiveDate};
use cloak_core::predict::Market;
pub use cloak_core::predict::{BANKROLLS, Evidence, GRADES, Lane, Limit, Row, SIZES, desk};
use desk::Action;
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone)]
pub enum Change {
    Limit(Lane, Limit),
    Bankroll(u32),
    Ignore(String, u64),
    Samples,
    Clear,
    Prepare(desk::Prepare),
}

pub struct Board {
    pub desk: desk::Desk,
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
struct Observation {
    source: Source,
    model: Option<String>,
    hits: Vec<matching::Hit>,
}

#[derive(Default)]
pub(super) struct Daily {
    desk: desk::Desk,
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
            model,
            hits,
        });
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
        self.desk = desk::Desk::default();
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
            Change::Prepare(what) if q.request.is_none() && !g.skycloak.quill.paused => {
                q.desk.prepare(what)?
            }
            Change::Samples => {
                q.desk = desk::Desk::default();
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

    pub(super) fn view(&self, g: &ServiceInner) -> Board {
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
            for (o, h) in self.observations.iter().rev().flat_map(|o| {
                o.hits
                    .iter()
                    .filter(|h| h.market == i)
                    .map(move |hit| (o, hit))
            }) {
                let src = &o.source;
                if src.sent.date_naive() != today {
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
            let row = m.paper_row(
                evidence,
                &self.limits,
                bankroll,
                remaining,
                self.error.is_some(),
            );
            remaining -= row.cents;
            rows.push(row);
        }
        rows.sort_by_key(|r| r.evidence.is_empty());
        let blocked = check_posture(&g.meta, None, true)
            .err()
            .map(|e| e.to_string());
        Board {
            desk: self.desk.snapshot(),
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
                && self.desk.review.is_none()
                && self.attempt != Some(today)
                && self.request.is_none(),
        }
    }
}

pub struct Request {
    ticket: Uuid,
    scope: CoinbaseScope,
    action: desk::Action,
}

impl DesktopService {
    pub fn quill_begin_refresh(&self) -> Option<Request> {
        self.quill_begin_read(Action::Catalogue)
    }

    pub fn quill_begin_read(&self, action: Action) -> Option<Request> {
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
        if matches!(action, Action::Catalogue) {
            daily.attempt = Some(Local::now().date_naive())
        }
        daily.request = Some(ticket);
        daily.desk.notice = None;
        let req = Request {
            ticket,
            scope,
            action,
        };
        broadcast_workspace_update(&mut g, None);
        Some(req)
    }

    pub fn quill_refresh_markets(&self, req: Request) {
        let check = |g: &ServiceInner| {
            if !available(g)
                || g.skycloak.quill.paused
                || g.skycloak.quill.daily.request != Some(req.ticket)
            {
                return Err("Market refresh cancelled.".to_owned());
            }
            check_posture(&g.meta, Some(req.scope), true).map_err(|e| e.to_string())
        };
        let (mut desk, known) = {
            let g = self.lock_inner();
            let daily = &g.skycloak.quill.daily;
            let known = match &req.action {
                Action::Open(id) => {
                    !daily.samples
                        && daily
                            .markets
                            .iter()
                            .any(|m| &m.id == id && m.closes > Local::now())
                }
                _ => false,
            };
            (daily.desk.clone(), known)
        };
        let result = desk.read(&self.data_dir(), &req.action, known, || {
            check(&self.lock_inner())
        });
        let mut g = self.lock_inner();
        if g.skycloak.quill.daily.request != Some(req.ticket) {
            return;
        }
        let allowed = check(&g);
        let daily = &mut g.skycloak.quill.daily;
        daily.request = None;
        if let Err(message) = allowed {
            daily.desk = desk::Desk::default();
            daily.error = Some(message);
        } else {
            if daily.desk.connection_changed(&desk) {
                daily.markets.clear();
                daily.loaded = None;
                daily.attempt = None;
                daily.samples = false;
            }
            daily.desk = desk;
            match result {
                Ok(Some(list)) => Daily::install(&mut g, list, false),
                Ok(None) => {}
                Err(message) if matches!(req.action, Action::Catalogue) => {
                    daily.error = Some(message)
                }
                Err(message) => daily.desk.notice = Some(message),
            }
        }
        broadcast_workspace_update(&mut g, None);
    }

    pub(crate) fn forget_prediction_connection(&self) {
        let mut g = self.lock_inner();
        let daily = &mut g.skycloak.quill.daily;
        daily.request = None;
        daily.desk = desk::Desk::default();
        daily.markets.clear();
        daily.loaded = None;
        daily.attempt = None;
        daily.error = None;
        daily.samples = false;
        broadcast_workspace_update(&mut g, None);
    }
}
