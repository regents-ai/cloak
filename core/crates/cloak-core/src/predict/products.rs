//! View models for the owner's market browser. A search match is only a
//! lead. Only the exact open event and product can become a watch.
use super::chains::{Watch, label, time};
use crate::coinbase_cli::prediction::market_id;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) const INVALID: &str =
    "Couldn’t verify this Coinbase market. Reload it to check its status.";

#[derive(Clone)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

#[derive(Clone)]
pub struct Listing {
    pub event: Choice,
    pub closes: DateTime<Utc>,
    pub kalshi_rules: Option<String>,
    pub contracts: Vec<Choice>,
    pub more: bool,
}

/// The public terms the owner reviewed. A price or an account identifier
/// must never become part of a hosted evidence watch.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub event: String,
    pub symbol: String,
    pub expires_at: DateTime<Utc>,
    pub outcome: String,
    pub rules: String,
}

impl Contract {
    pub(super) fn valid(&self) -> bool {
        market_id(&self.event)
            && market_id(&self.symbol)
            && (1..=40).contains(&self.outcome.chars().count())
            && (1..=8000).contains(&self.rules.chars().count())
    }
}

#[derive(Clone)]
pub struct Quote {
    pub symbol: String,
    pub name: String,
    pub expires: DateTime<Utc>,
    pub rules: Option<String>,
    pub price: Option<f64>,
    pub at: Option<DateTime<Utc>>,
    pub outcome: Option<String>,
    pub open: bool,
}

fn ident(v: &Value) -> Option<String> {
    v.as_str().filter(|s| market_id(s)).map(str::to_owned)
}

pub(super) fn results(v: &Value) -> Result<Vec<Choice>, String> {
    let groups = v["results"].as_array().ok_or(INVALID)?;
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for group in groups {
        let items = group["items"].as_array().ok_or(INVALID)?;
        for item in items.iter().take(10) {
            let Some(id) = ident(&item["event"]) else {
                continue;
            };
            if seen.insert(id.clone()) {
                let name = label(&item["title"], 300).unwrap_or_else(|| id.clone());
                found.push(Choice { id, name });
            }
        }
    }
    Ok(found)
}

pub(super) fn event(id: &str, v: &Value) -> Result<Listing, String> {
    let closes = time(&v["closesAt"]).ok_or(INVALID)?;
    if v["event"] != id
        || !v["status"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("open"))
        || closes <= Utc::now()
    {
        return Err("This event has closed or can’t be verified.".into());
    }
    // Coinbase sometimes publishes the terms on the event itself with an
    // empty products page. That is information, not a tradable symbol.
    let kalshi_rules = match v["derivatives"].as_array().map(Vec::as_slice) {
        Some([d])
            if d["issuer"] == "kalshi"
                && d["status"] == "active"
                && d["productType"] == "event"
                && d["payoff"] == "binary"
                && d["quote"] == "USD" =>
        {
            label(&d["rules"], 8000)
        }
        _ => None,
    };
    Ok(Listing {
        event: Choice {
            id: id.into(),
            name: label(&v["name"], 300).ok_or(INVALID)?,
        },
        closes,
        kalshi_rules,
        contracts: Vec::new(),
        more: false,
    })
}

pub(super) fn list(mut listing: Listing, v: &Value) -> Result<Listing, String> {
    let mut seen = BTreeSet::new();
    let rows = v["products"].as_array().ok_or(INVALID)?;
    listing.contracts = rows
        .iter()
        .take(100)
        .filter_map(|row| {
            let id = ident(&row["symbol"])?;
            let name = label(&row["name"], 300)?;
            seen.insert(id.clone()).then_some(Choice { id, name })
        })
        .collect();
    listing.more = v["nextPageToken"].as_str().is_some_and(|s| !s.is_empty());
    Ok(listing)
}

pub(super) fn contract(symbol: &str, v: &Value) -> Result<Quote, String> {
    if v["symbol"] != symbol {
        return Err(INVALID.into());
    }
    let name = label(&v["name"], 300).ok_or(INVALID)?;
    let expires = time(&v["expiresAt"]).ok_or(INVALID)?;
    let status = label(&v["status"], 50)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let open = expires > Utc::now()
        && matches!(
            status.as_str(),
            "open" | "active" | "online" | "trading" | "listed"
        );
    let field = &v["spec"]["rules"];
    let rules = if field.is_string() {
        label(field, 8000)
    } else if field.is_object() || field.is_array() {
        label(&Value::String(field.to_string()), 8000)
    } else {
        None
    };
    Ok(Quote {
        symbol: symbol.into(),
        name,
        expires,
        rules,
        price: None,
        at: None,
        outcome: label(&v["outcome"], 40),
        open,
    })
}

impl Quote {
    pub(super) fn apply_ticker(&mut self, ticker: Value) {
        if ticker["symbol"] != self.symbol {
            return;
        }
        let raw = &ticker["lastPrice"];
        let val = raw.get("value").unwrap_or(raw);
        let price = val.as_f64().or_else(|| val.as_str()?.parse().ok());
        if let (Some(n), Some(at)) = (price, time(&ticker["asOf"]))
            && (0.0..=1.0).contains(&n)
            && at <= Utc::now() + chrono::Duration::minutes(1)
        {
            self.price = Some(n);
            self.at = Some(at);
        }
    }

    pub fn fresh(&self) -> bool {
        let now = Utc::now();
        self.open
            && self.expires > now
            && self
                .at
                .is_some_and(|t| t >= now - chrono::Duration::minutes(15))
    }

    // A name alone is often just a threshold. Include the event in that case.
    pub fn question(&self, event: &str) -> String {
        if self.name == event || self.name.starts_with("Will ") && self.name.ends_with('?') {
            self.name.clone()
        } else {
            format!("{} · {}", event, self.name)
        }
    }

    pub(super) fn terms(&self, event: &Choice) -> Option<Contract> {
        Some(Contract {
            event: event.id.clone(),
            symbol: self.symbol.clone(),
            expires_at: self.expires,
            outcome: self
                .outcome
                .clone()
                .unwrap_or_else(|| "Event contract".to_owned()),
            rules: self.rules.clone()?,
        })
    }

    pub fn linked(&self, event: &Choice, watch: &Watch) -> bool {
        watch.contract.is_some()
            && watch.contract == self.terms(event)
            && watch.claim == self.question(&event.name)
            && watch.until == self.expires.date_naive()
    }

    pub fn description(&self) -> String {
        format!(
            "{} · {} · Expires {} UTC",
            self.symbol,
            self.outcome.as_deref().unwrap_or("Event contract"),
            self.expires.format("%b %-d, %Y %H:%M")
        )
    }

    pub fn price_label(&self) -> String {
        match (self.price, self.at) {
            (Some(n), Some(at)) => format!(
                "Last trade · {:.2}¢ · {} UTC{}",
                100. * n,
                at.format("%b %-d, %H:%M"),
                if self.fresh() { "" } else { " · Stale" }
            ),
            _ => "No verified last trade".to_string(),
        }
    }
}
