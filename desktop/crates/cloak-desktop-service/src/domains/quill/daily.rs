//! Intraday, in-memory matching. Only explicit journal saves outlive the session.
use super::{
    DesktopService, ServiceInner, Source, available, broadcast_workspace_update, matching,
};
use crate::domains::coinbase::{CoinbaseScope, check_posture};
use chrono::Local;
pub use cloak_core::predict::{BANKROLLS, Board, Evidence, GRADES, Lane, Limit, Row, SIZES, desk};
use cloak_core::predict::{EventList, Market};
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

struct Observation {
    source: Source,
    model: Option<String>,
    hits: Vec<matching::Hit>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Ticket {
    id: Uuid,
    source: desk::Mode,
}

#[derive(Default)]
pub(super) struct Daily {
    desk: desk::Desk,
    pub(super) research: BTreeSet<String>,
    observations: Vec<Observation>,
    list: EventList,
    request: Option<Ticket>,
}

impl Daily {
    pub(super) fn observe(&mut self, source: Source, model: Option<String>, text: &str) {
        if text.len() > 65536 || text.is_empty() {
            return;
        }
        let today = Local::now().date_naive();
        self.observations
            .retain(|o| o.source.sent.date_naive() == today);
        let hits = matching::compare(text, &self.list.markets, source.sent);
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

    fn clear_markets(&mut self) {
        self.desk.clear_markets();
        if self.request.take_if(|t| t.source.markets()).is_some() {
            self.list.attempt = None;
        }
    }

    pub(super) fn pause(&mut self) {
        self.observations.clear();
        self.clear_markets();
    }

    fn install(g: &mut ServiceInner, markets: Vec<Market>, samples: bool) {
        let q = &mut g.skycloak.quill.daily;
        q.list.install(markets, samples);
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
            o.hits = matching::compare(
                &m.content,
                &g.skycloak.quill.daily.list.markets,
                o.source.sent,
            );
            true
        });
        g.skycloak.quill.daily.observations = obs;
    }

    pub(super) fn change(g: &mut ServiceInner, change: Change) -> Result<(), String> {
        let q = &mut g.skycloak.quill.daily;
        match change {
            Change::Limit(lane, l) if GRADES.contains(&l.grade) && SIZES.contains(&l.bps) => {
                q.list.limits[lane as usize] = l
            }
            Change::Bankroll(n) if BANKROLLS.contains(&n) => q.list.bankroll = Some(n),
            Change::Ignore(thread, message) => q.ignore(&thread, message),
            Change::Prepare(what)
                if q.request.is_none()
                    && !(g.skycloak.quill.paused && matches!(what, desk::Prepare::Contract(_))) =>
            {
                q.desk.prepare(what)?
            }
            Change::Samples => {
                q.clear_markets();
                Self::install(g, Market::samples(), true);
            }
            Change::Clear => {
                q.observations.clear();
                q.clear_markets();
                q.list.clear();
                // Keep a pending personal journal suggestion independent of the cleared list.
                for turn in g.skycloak.quill.pending.values_mut() {
                    turn.match_markets = false;
                }
            }
            _ => return Err("Choose a value on the paper sizing chart.".into()),
        }
        Ok(())
    }

    pub(super) fn view(&self, g: &ServiceInner, mode: desk::Mode) -> Board {
        let blocked = check_posture(&g.meta, None, true)
            .err()
            .map(|e| e.to_string());
        self.list.board(
            &self.desk,
            mode,
            self.request.is_some(),
            g.skycloak.quill.paused,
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
                evidence
            },
        )
    }
}

pub struct Request {
    ticket: Ticket,
    scope: CoinbaseScope,
    action: desk::Action,
}

impl DesktopService {
    pub fn quill_begin_refresh(&self) -> Option<Request> {
        self.quill_begin_read(Action::Catalogue)
    }

    pub fn quill_begin_read(&self, action: Action) -> Option<Request> {
        let mut g = self.lock_inner();
        let q = &g.skycloak.quill;
        // Pausing local chat discovery still permits an explicit Chainagent action.
        let source = q.daily.desk.source(&action);
        if !available(&g) || (q.paused && source.markets()) {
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
        let ticket = Ticket {
            id: Uuid::new_v4(),
            source,
        };
        if matches!(action, Action::Catalogue) {
            daily.list.attempt = Some(Local::now().date_naive())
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
            if !available(g) || g.skycloak.quill.daily.request != Some(req.ticket) {
                return Err("Market refresh cancelled.".to_owned());
            }
            check_posture(&g.meta, Some(req.scope), true).map_err(|e| e.to_string())
        };
        let (mut desk, known) = {
            let g = self.lock_inner();
            let daily = &g.skycloak.quill.daily;
            let known = match &req.action {
                Action::Open(id) => daily.list.contains_open(id),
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
            daily.list.error = Some(message);
        } else {
            // A watch read can outlive a market clear or Coinbase sign-out.
            // Drop the worker's old account snapshot before installing its evidence.
            if !req.ticket.source.markets() && desk.connection_changed(&daily.desk) {
                desk.clear_markets();
            } else if daily.desk.connection_changed(&desk) {
                daily.list.clear();
            }
            daily.desk = desk;
            match result {
                Ok(Some(list)) => Daily::install(&mut g, list, false),
                Ok(None) => {}
                Err(message) if matches!(req.action, Action::Catalogue) => {
                    daily.list.error = Some(message)
                }
                Err(message) => daily.desk.notice = Some(message),
            }
        }
        broadcast_workspace_update(&mut g, None);
    }

    pub(crate) fn forget_prediction_connection(&self) {
        let mut g = self.lock_inner();
        let daily = &mut g.skycloak.quill.daily;
        daily.clear_markets();
        daily.list.clear();
        broadcast_workspace_update(&mut g, None);
    }
}
