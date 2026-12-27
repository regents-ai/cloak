//! Check a single public contract for paper matching. The link supplies an
//! event identifier, never a request URL, account quote or trading permission.
use super::{
    Market,
    chains::{label, time},
};
use crate::integration_kit::IntegrationHttp;
use chrono::{Local, Utc};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Serialize)]
pub struct Snapshot {
    pub rules: String,
    pub last_price_dollars: Option<String>,
    pub yes_ask_dollars: Option<String>,
    pub no_ask_dollars: Option<String>,
}

pub fn event_id(link: &str) -> Option<&str> {
    let path = link.trim().split(['?', '#']).next()?;
    let id = path
        .strip_prefix("https://www.coinbase.com/predictions/event/")
        .or_else(|| path.strip_prefix("https://coinbase.com/predictions/event/"))?
        .trim_end_matches('/');
    (id.starts_with("KX")
        && id.len() <= 80
        && id.contains('-')
        && id.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        }))
    .then_some(id)
}

pub(super) fn read(link: &str) -> Result<Market, String> {
    let id = event_id(link).ok_or("Paste a Coinbase event link with a public Kalshi event ID.")?;
    let url = format!("https://external-api-read.kalshi.com/trade-api/v2/events/{id}");
    let client = IntegrationHttp::pooled_direct(Duration::from_secs(12), None, None, None, None)
        .map_err(|_| "Couldn’t open the public market feed.")?;
    let data = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Couldn’t start the public market check.")?
        .block_on(get(&client, &url, "application/json"))
        .ok_or("Kalshi didn’t return this public event. Check the link or try again.")?;
    let json: Value =
        serde_json::from_slice(&data).map_err(|_| "Couldn’t read the Kalshi event.")?;
    contract(id, &json)
        .ok_or_else(|| "This link needs one active Yes or No contract with matching terms.".into())
}

fn contract(id: &str, data: &Value) -> Option<Market> {
    let event = &data["event"];
    let [m] = data["markets"].as_array()?.as_slice() else {
        return None;
    };
    let now = Utc::now();
    let close = time(&m["close_time"])?;
    if event["event_ticker"] != id
        || m["event_ticker"] != id
        || m["ticker"] != id
        || m["market_type"] != "binary"
        || m["status"] != "active"
        || time(&m["open_time"])? > now
        || close <= now
        || event["title"] != m["title"]
    {
        return None;
    }
    let mut market = Market::new(id, &label(&m["title"], 300)?, close.with_timezone(&Local));
    market.key.as_ref()?;
    let mut rules = label(&m["rules_primary"], 3000)?;
    if m["rules_secondary"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        rules.push(' ');
        rules.push_str(&label(&m["rules_secondary"], 3000)?);
    }
    let price = |key: &str| {
        let price = m[key].as_str()?;
        let digits = price.strip_prefix("0.")?;
        (digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()) && digits != "0000")
            .then(|| price.to_owned())
    };
    market.issuer = Some(Snapshot {
        rules,
        last_price_dollars: price("last_price_dollars"),
        yes_ask_dollars: price("yes_ask_dollars"),
        no_ask_dollars: price("no_ask_dollars"),
    });
    Some(market)
}

pub(super) async fn get(client: &reqwest::Client, url: &str, accept: &str) -> Option<Vec<u8>> {
    let mut r = client.get(url).header("Accept", accept).send().await.ok()?;
    if r.status() != 200 {
        return None;
    }
    IntegrationHttp::read_bounded(&mut r, 1_048_576).await.ok()
}
