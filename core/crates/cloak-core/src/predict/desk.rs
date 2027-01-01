//! The owner reviews exactly what a paired agent will monitor. Account reads,
//! public evidence, and explicit private-watch changes have separate paths.
use super::{
    Market, catalogue,
    chains::{self, Plan, Watch},
    products::{self, Choice, Contract, Listing, Quote},
};
use crate::coinbase_cli::{
    CoinbasePosture,
    prediction::{self, Connection, Read},
};
use chrono::{NaiveDate, Utc};
use std::path::Path;
use uuid::Uuid;

/// The two prediction tabs and Chainagent's separate watch manager.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    Coinbase,
    Chainagent,
    #[default]
    Predict,
}

impl Mode {
    pub fn markets(self) -> bool {
        self != Self::Chainagent
    }

    pub fn watches(self) -> bool {
        self != Self::Coinbase
    }
}

#[derive(Default, Clone)]
pub struct Desk {
    pub account: Option<String>,
    pub results: Option<Vec<Choice>>,
    pub listing: Option<Listing>,
    pub quote: Option<Quote>,
    pub contract_hint: Option<&'static str>,
    pub h100: Option<Watch>,
    pub paper: Option<super::h100::Run>,
    pub watches: Option<Vec<Watch>>,
    pub review: Option<Review>,
    pub notice: Option<String>,
    notice_for: Mode,
    browser_for: Option<Mode>,
    connection: Option<Connection>,
}

#[derive(Clone)]
pub enum Review {
    Start(Plan),
    Stop(Watch),
}

#[derive(Clone)]
pub enum Action {
    Catalogue,
    Discover,
    PublicEvent(String),
    Search(String),
    Open(String),
    Price(String),
    Reprice(Uuid),
    H100,
    PaperH100,
    Sync,
    Confirm(Uuid),
}

impl Action {
    fn browses(&self) -> bool {
        matches!(
            self,
            Self::Search(_) | Self::Open(_) | Self::Price(_) | Self::Reprice(_)
        )
    }
}

#[derive(Clone)]
pub enum Prepare {
    Question(String, String),
    H100,
    Contract(String),
    Stop(Uuid),
    Cancel,
}

impl Desk {
    pub fn prepare(&mut self, what: Prepare) -> Result<(), String> {
        let review = match what {
            Prepare::H100 => Review::Start(Plan::new(
                chains::H100_QUESTION.into(),
                chains::h100_cutoff().date_naive(),
                None,
            )?),
            Prepare::Question(text, through) => {
                let until = match through.trim() {
                    "" => Plan::default_until(),
                    date => date
                        .parse::<NaiveDate>()
                        .map_err(|_| "Enter the last day to check as YYYY-MM-DD.")?,
                };
                Review::Start(Plan::new(text, until, None)?)
            }
            Prepare::Contract(symbol) => {
                let quote = self
                    .quote
                    .as_ref()
                    .filter(|q| q.symbol == symbol && q.open && q.expires > Utc::now())
                    .ok_or("Reopen the contract to check its terms.")?;
                let event = &self.listing.as_ref().ok_or(products::INVALID)?.event;
                let terms = quote
                    .terms(event)
                    .ok_or("This contract has no usable rules. Watch a public question instead.")?;
                Review::Start(Plan::new(
                    quote.question(&event.name),
                    quote.expires.date_naive(),
                    Some(terms),
                )?)
            }
            Prepare::Stop(id) => {
                let watch = self
                    .watches
                    .iter()
                    .flatten()
                    .find(|w| w.id == id && w.id.to_string() != chains::H100_ID)
                    .ok_or("Refresh your watches to check this question.")?;
                Review::Stop(watch.clone())
            }
            Prepare::Cancel => {
                self.review = None;
                self.notice = None;
                return Ok(());
            }
        };
        if let Review::Start(plan) = &review
            && self
                .watches
                .iter()
                .flatten()
                .any(|w| w.title == plan.title && w.claim == plan.question && w.until == plan.until)
        {
            return Err("This question is already in your watches.".into());
        }
        self.review = Some(review);
        self.notice = None;
        Ok(())
    }
}

impl Review {
    /// The same public inputs that the owner is about to send or stop.
    pub fn summary(&self) -> (&'static str, &str, String, &'static str) {
        match self {
            Self::Start(p) if p.question == chains::H100_QUESTION && p.contract.is_none() => (
                "Watch H100 on paper",
                &p.question,
                "Chainagent checks Ornn’s final prices through April 7, 2027 in New York, \
                 even while Cloak is closed. Web search and the research model see this question.".into(),
                "Start paper watch",
            ),
            Self::Start(p) => {
                let mut details = format!(
                    "Chainagent checks public sources through {} UTC, even with Cloak closed. \
                     Web search sees your question. The research model sees the question and any contract terms.",
                    p.until
                );
                if let Some(c) = &p.contract {
                    details.push_str(&format!(
                        "\n\nCoinbase · {} · {} · {}\nExpires {} UTC · {}",
                        c.event,
                        c.symbol,
                        c.outcome,
                        c.expires_at.format("%Y-%m-%d %H:%M"),
                        c.rules
                    ));
                }
                ("Review paper watch", &p.question, details, "Start paper watch")
            }
            Self::Stop(w) => (
                "Stop monitoring?",
                &w.claim,
                "This clears the agent’s readings and ends scheduled checks. Your chain stays in Chainagent.".into(),
                "Stop and clear",
            ),
        }
    }

    pub fn token(&self) -> Uuid {
        match self {
            Self::Start(p) => p.operation,
            Self::Stop(w) => w.id,
        }
    }
}

enum Update {
    Events(Vec<Market>),
    Results(Vec<Choice>),
    Listing(Listing),
    Quote(Quote),
    Repriced(Listing, Quote),
    H100(Watch),
    Watches(Vec<Watch>),
    Started(Watch),
    Stopped(Uuid),
}

impl Desk {
    pub fn browsing(&self) -> bool {
        self.results.is_some() || self.listing.is_some() || self.quote.is_some()
    }

    /// Keep a search and its Back history with the tab that opened them.
    pub fn browse_from(&mut self, tab: Mode, action: &Action) {
        if action.browses() && self.browser_for != Some(tab) {
            self.results = None;
            self.listing = None;
            self.quote = None;
            self.browser_for = Some(tab);
        }
    }

    pub fn public_question(&self, quote: &Quote) -> String {
        match &self.listing {
            Some(listing) => quote.question(&listing.event.name),
            None => quote.name.clone(),
        }
    }

    pub fn can_try_h100(&self) -> bool {
        !self
            .watches
            .iter()
            .flatten()
            .any(|w| w.claim == chains::H100_QUESTION && w.contract.is_none())
    }

    pub(super) fn snapshot(&self, mode: Mode, feed: super::Feed) -> Self {
        let mut result = self.clone();
        if !mode.markets() {
            // Only the explicit review can carry terms into the watch manager.
            result.disconnect();
            result.review.clone_from(&self.review);
        } else if self.browser_for.is_some_and(|tab| tab != mode) {
            result.results = None;
            result.listing = None;
            result.quote = None;
            result.account = None;
        }
        if mode != Mode::Chainagent {
            result.review = None;
        }
        if let Some(quote) = &result.quote {
            result.contract_hint = if self.selected_watch().is_some() {
                Some("Already watching in Chainagent.")
            } else if !Plan::within_horizon(quote.expires.date_naive()) {
                Some("Chainagent can watch contracts that expire within a year.")
            } else {
                None
            };
        }
        if !mode.watches() {
            result.h100 = None;
            result.watches = None;
        }
        let relevant = match mode {
            Mode::Predict => {
                self.notice_for != Mode::Coinbase || (!feed.public() && self.browser_for.is_none())
            }
            _ => mode == self.notice_for,
        };
        if !relevant && result.review.is_none() {
            result.notice = None;
        }
        let now = Utc::now();
        for watch in result
            .h100
            .iter_mut()
            .chain(result.watches.iter_mut().flatten())
        {
            watch.age(now);
        }
        result
    }

    pub fn selected_watch(&self) -> Option<&Watch> {
        let event = &self.listing.as_ref()?.event;
        let quote = self.quote.as_ref()?;
        self.watches
            .iter()
            .flatten()
            .find(|w| quote.linked(event, w))
    }

    pub fn connection_changed(&self, next: &Self) -> bool {
        self.connection.is_some() && self.connection != next.connection
    }

    pub fn source(&self, action: &Action) -> Mode {
        match action {
            Action::Confirm(_) if matches!(&self.review, Some(Review::Start(plan)) if plan.contract.is_some()) => {
                Mode::Predict
            }
            Action::H100 | Action::Sync | Action::Confirm(_) => Mode::Chainagent,
            Action::Reprice(_) | Action::Discover | Action::PublicEvent(_) => Mode::Predict,
            _ => Mode::Coinbase,
        }
    }

    pub fn clear_markets(&mut self) {
        self.browser_for = None;
        if self.notice_for != Mode::Chainagent {
            self.notice = None;
        }
        self.disconnect();
    }

    fn disconnect(&mut self) {
        self.paper = None;
        self.connection = None;
        self.account = None;
        self.listing = None;
        self.results = None;
        self.quote = None;
        if matches!(&self.review, Some(Review::Start(plan)) if plan.contract.is_some()) {
            self.review = None;
        }
    }

    fn coinbase(&mut self, dir: &Path, posture: CoinbasePosture) -> Result<Connection, String> {
        let current = prediction::connection(dir, posture);
        if self.connection.as_ref() != current.as_ref().ok() {
            self.disconnect();
        }
        self.connection = current.as_ref().ok().cloned();
        current
    }

    pub fn read(
        &mut self,
        dir: &Path,
        action: &Action,
        in_catalogue: bool,
        check: impl Fn() -> Result<CoinbasePosture, String>,
    ) -> Result<Option<Vec<Market>>, String> {
        // Contract reviews finish in Chainagent even when the request depends on Coinbase.
        self.notice_for = match action {
            Action::Confirm(_) => Mode::Chainagent,
            _ if action.browses() => self.browser_for.unwrap_or_else(|| self.source(action)),
            _ => self.source(action),
        };
        if matches!(action, Action::Discover | Action::PublicEvent(_)) {
            // Public reads leave the Coinbase tab’s search and Back history intact.
            if self.browser_for != Some(Mode::Coinbase) {
                self.disconnect();
            }
            let link = match action {
                Action::PublicEvent(link) => Some(link.as_str()),
                _ => None,
            };
            return super::issuer::read(link, check).map(Some);
        }
        if matches!(action, Action::PaperH100) {
            self.paper = None;
            self.paper = Some(super::h100::Run::check(dir, check)?);
            return Ok(None);
        }
        let result = self.request(dir, action, in_catalogue, check);
        match result {
            Ok(Update::Events(list)) => {
                self.browser_for = None;
                self.listing = None;
                self.quote = None;
                self.results = None;
                return Ok(Some(list));
            }
            Ok(Update::Results(items)) => {
                self.results = Some(items);
                self.listing = None;
                self.quote = None;
            }
            Ok(Update::Listing(list)) => {
                self.listing = Some(list);
                self.quote = None;
            }
            Ok(Update::Quote(q)) => self.quote = Some(q),
            Ok(Update::Repriced(list, quote)) => {
                self.listing = Some(list);
                self.quote = Some(quote);
                self.results = None;
            }
            Ok(Update::H100(w)) => self.h100 = Some(w),
            Ok(Update::Watches(list)) => {
                self.watches = Some(list);
                self.review = None;
            }
            Ok(Update::Started(w)) => {
                let rows = self.watches.get_or_insert_with(Vec::new);
                rows.retain(|row| row.id != w.id);
                rows.insert(0, w);
                self.review = None;
                self.notice = Some(
                    "Chainagent is finding feeds. Sync watches to read the latest evidence.".into(),
                );
            }
            Ok(Update::Stopped(id)) => {
                if let Some(rows) = &mut self.watches {
                    rows.retain(|row| row.id != id);
                }
                self.review = None;
                self.notice =
                    Some("Monitoring stopped. Your original chain remains in Chainagent.".into());
            }
            Err(message) => {
                match action {
                    Action::Catalogue | Action::Discover | Action::PublicEvent(_) => {
                        self.disconnect()
                    }
                    Action::Search(_) => {
                        self.results = None;
                        self.listing = None;
                        self.quote = None;
                    }
                    Action::Open(_) | Action::Reprice(_) => {
                        self.listing = None;
                        self.quote = None;
                    }
                    Action::Price(_) => self.quote = None,
                    Action::Sync => self.watches = None,
                    Action::H100 => self.h100 = None,
                    Action::Confirm(_) | Action::PaperH100 => {}
                }
                return Err(message);
            }
        }
        Ok(None)
    }

    fn request(
        &mut self,
        dir: &Path,
        action: &Action,
        in_catalogue: bool,
        check: impl Fn() -> Result<CoinbasePosture, String>,
    ) -> Result<Update, String> {
        let posture = check()?;
        let original = self.connection.clone();
        match action {
            Action::H100 => {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "Couldn’t open the public chain.")?;
                let data = runtime.block_on(crate::regents_work::public_prediction_chains(
                    posture.profile,
                    posture.offline_session_enforced,
                ))?;
                return chains::public_h100(&data).map(Update::H100);
            }
            Action::Sync => return chains::mine().map(Update::Watches),
            Action::Confirm(token) => {
                let review = self
                    .review
                    .clone()
                    .filter(|r| r.token() == *token)
                    .ok_or("Review the exact question first.")?;
                check()?;
                return match review {
                    Review::Start(plan) => {
                        if let Some(contract) = &plan.contract {
                            let c = self.coinbase(dir, check()?)?;
                            if Some(&c) != original.as_ref() {
                                return Err("Coinbase changed. Reopen this contract.".into());
                            }
                            recheck(contract, &plan.question, |what| c.read(dir, check()?, what))?;
                            if self.coinbase(dir, check()?)? != c {
                                return Err("Coinbase changed. Reopen this contract.".into());
                            }
                        }
                        check()?;
                        chains::start(&plan).map(Update::Started)
                    }
                    Review::Stop(w) => chains::stop(&w).map(|()| Update::Stopped(w.id)),
                };
            }
            _ => {}
        }
        let known = match action {
            Action::Open(id) => {
                in_catalogue || self.results.iter().flatten().any(|item| item.id == *id)
            }
            Action::Price(symbol) => self
                .listing
                .as_ref()
                .is_some_and(|list| list.contracts.iter().any(|item| item.id == *symbol)),
            _ => true,
        };
        if !known {
            return Err(products::INVALID.into());
        }
        let c = self.coinbase(dir, check()?)?;
        if !matches!(
            *action,
            Action::Search(_) | Action::Catalogue | Action::Reprice(_)
        ) && original.as_ref() != Some(&c)
        {
            return Err("Coinbase changed. Reload markets first.".into());
        }
        let read = |what: Read<'_>| c.read(dir, check()?, what);
        let result = match action {
            Action::Reprice(id) => {
                let watches = self.watches.as_mut().ok_or(products::INVALID)?;
                let row = watches
                    .iter()
                    .position(|w| w.id == *id)
                    .ok_or(products::INVALID)?;
                // Pair the current evidence and quote in one owner-requested read.
                // An old screen must not revive a stopped or rewritten watch.
                let Some(current) = chains::get(*id)? else {
                    watches.remove(row);
                    return Err("This watch has stopped on Chainagent.".into());
                };
                let saved = std::mem::replace(&mut watches[row], current);
                let watch = &watches[row];
                if watch.claim != saved.claim || watch.contract != saved.contract {
                    return Err("The watch changed. Review the updated question.".into());
                }
                let contract = watch.contract.as_ref().ok_or(products::INVALID)?;
                let (list, mut quote) = recheck(contract, &watch.claim, read)?;
                if let Ok(ticker) = read(Read::Ticker(&contract.symbol)) {
                    quote.apply_ticker(ticker);
                }
                Update::Repriced(list, quote)
            }
            Action::Catalogue => Update::Events(catalogue(read(Read::Events)?)?),
            Action::Search(text) => {
                if !crate::PrivacyShield::detect_secrets(text).is_empty() {
                    return Err("Remove sensitive information before searching.".into());
                }
                Update::Results(products::results(&read(Read::Search(text))?)?)
            }
            Action::Open(id) => {
                let event = products::event(id, &read(Read::Event(id))?)?;
                Update::Listing(products::list(event, &read(Read::Products(id))?)?)
            }
            Action::Price(symbol) => {
                let mut quote = products::contract(symbol, &read(Read::Contract(symbol))?)?;
                if let Ok(ticker) = read(Read::Ticker(symbol)) {
                    quote.apply_ticker(ticker);
                }
                Update::Quote(quote)
            }
            _ => unreachable!(),
        };
        if matches!(
            *action,
            Action::Catalogue | Action::Search(_) | Action::Reprice(_)
        ) {
            let controls = read(Read::Controls).ok();
            let pause = match controls.as_ref().and_then(|v| v["pause_status"].as_str()) {
                Some("yes") => "Agent paused",
                Some("no") => "Agent active",
                _ => "Agent status unknown",
            };
            let status = format!("Coinbase · {} · {} · {pause} · Read only", c.env, c.login);
            self.account = Some(status);
        }
        if self.coinbase(dir, check()?)? != c {
            self.disconnect();
            return Err("Coinbase changed during refresh. Reload markets.".into());
        }
        Ok(result)
    }
}

// Rebuild the event → product relationship using the connected account.
// The saved symbol alone cannot establish that the settlement terms match.
fn recheck(
    contract: &Contract,
    question: &str,
    read: impl Fn(Read<'_>) -> Result<serde_json::Value, String>,
) -> Result<(Listing, Quote), String> {
    let event = products::event(&contract.event, &read(Read::Event(&contract.event))?)?;
    let list = products::list(event, &read(Read::Products(&contract.event))?)?;
    if !list.contracts.iter().any(|c| c.id == contract.symbol) {
        return Err(products::INVALID.into());
    }
    let q = products::contract(&contract.symbol, &read(Read::Contract(&contract.symbol))?)?;
    if !q.open
        || q.question(&list.event.name) != question
        || q.terms(&list.event).as_ref() != Some(contract)
    {
        return Err("The contract changed. Reopen it to review the new terms.".into());
    }
    Ok((list, q))
}
