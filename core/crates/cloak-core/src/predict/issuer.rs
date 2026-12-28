//! Read public Kalshi contracts for paper matching. Discovery requests depend
//! only on Kalshi's catalogue, never a chat, match, model or Coinbase session.
use super::{
    Market,
    chains::{label, time},
    matching,
};
use crate::{coinbase_cli::CoinbasePosture, integration_kit::IntegrationHttp};
use chrono::{Local, Utc};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

const EVENTS: &str = "https://external-api-read.kalshi.com/trade-api/v2/events";
const UNAVAILABLE: &str = "Couldn’t load public markets from Kalshi. Try again.";
const INVALID: &str = "Kalshi returned an incomplete list. Refresh public markets.";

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
    valid_id(id).then_some(id)
}

fn valid_id(id: &str) -> bool {
    id.starts_with("KX")
        && id.len() <= 80
        && id.contains('-')
        && id.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

pub(super) fn read(
    link: Option<&str>,
    check: impl Fn() -> Result<CoinbasePosture, String>,
) -> Result<Vec<Market>, String> {
    let client = IntegrationHttp::pooled_direct(Duration::from_secs(12), None, None, None, None)
        .map_err(|_| "Couldn’t open the public market feed.")?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Couldn’t start the public market check.")?
        .block_on(async {
            // A public index page costs half a second of the issuer's read budget.
            let mut pace = tokio::time::interval(Duration::from_millis(525));
            pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut fetch = async |url: String| {
                for attempt in 0..=2 {
                    pace.tick().await;
                    if !check()?.network_allowed() {
                        return Err("Go online in Normal Web to check public markets.".to_owned());
                    }
                    let mut response = client
                        .get(&url)
                        .header("Accept", "application/json")
                        .send()
                        .await
                        .map_err(
                            |_| "Couldn’t connect to Kalshi. Check your connection and retry.",
                        )?;
                    let status = response.status();
                    if status == 200 {
                        let data = IntegrationHttp::read_bounded(&mut response, 1_048_576)
                            .await
                            .map_err(|_| INVALID)?;
                        return serde_json::from_slice::<Value>(&data)
                            .map_err(|_| INVALID.to_owned());
                    }
                    if status != 429 && !status.is_server_error() {
                        return Err(format!(
                            "Kalshi couldn’t serve this request ({}).",
                            status.as_u16()
                        ));
                    }
                    if attempt == 2 {
                        break;
                    }
                    let wait = response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                        .unwrap_or(1 << attempt);
                    if wait > 8 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
                Err(UNAVAILABLE.to_owned())
            };
            if let Some(link) = link {
                let id = event_id(link)
                    .ok_or("Paste a Coinbase event link with a public Kalshi event ID.")?;
                let data = fetch(format!("{EVENTS}/{id}")).await?;
                let market = contract(id, &data["event"], &data["markets"])
                    .ok_or("This link needs one active Yes or No contract with matching terms.")?;
                return Ok(vec![market]);
            }
            tokio::time::timeout(Duration::from_secs(120), discover(fetch))
                .await
                .map_err(|_| "Kalshi took too long. Refresh public markets.")?
        })
}

async fn discover(
    mut fetch: impl AsyncFnMut(String) -> Result<Value, String>,
) -> Result<Vec<Market>, String> {
    // Read the lightweight index first. A single page of nested events can
    // contain thousands of outcomes, most unrelated to Yes/No forecasts.
    let mut titles = BTreeMap::new();
    let mut cursors = BTreeSet::new();
    let mut url = format!("{EVENTS}?status=open&limit=200");
    loop {
        let page = fetch(url).await?;
        for event in page["events"].as_array().ok_or(INVALID)? {
            if let Some(id) = event["event_ticker"].as_str().filter(|id| valid_id(id))
                && let Some(title) = label(&event["title"], 300)
                && matching::key(&title).is_some()
            {
                titles.insert(id.to_owned(), title);
            }
        }
        let cursor = page["cursor"].as_str().ok_or(INVALID)?;
        if cursor.is_empty() {
            break;
        }
        if cursor.len() > 512 || !cursors.insert(cursor.to_owned()) {
            return Err(INVALID.into());
        }
        url = reqwest::Url::parse_with_params(
            EVENTS,
            &[("status", "open"), ("limit", "200"), ("cursor", cursor)],
        )
        .map_err(|_| INVALID)?
        .into();
    }
    // Check all qualifying titles in public batches. Never request an event
    // because it matched a particular conversation.
    let ids: Vec<_> = titles.keys().cloned().collect();
    let mut markets = Vec::new();
    for batch in ids.chunks(50) {
        let query = batch.join(",");
        let page = fetch(format!("{EVENTS}?with_nested_markets=true&tickers={query}")).await?;
        if page["cursor"] != "" {
            return Err(INVALID.into());
        }
        for event in page["events"].as_array().ok_or(INVALID)? {
            let id = event["event_ticker"].as_str().ok_or(INVALID)?;
            if let Ok(i) = batch.binary_search_by(|s| s.as_str().cmp(id))
                && let Some(title) = titles.remove(&batch[i])
                && let Some(market) = contract(id, event, &event["markets"])
                && market.title == title
            {
                markets.push(market);
            }
        }
    }
    markets.sort_by_key(|m| m.closes);
    if markets.is_empty() {
        return Err("No active Yes or No questions found. Check again later.".into());
    }
    Ok(markets)
}

fn contract(id: &str, event: &Value, contracts: &Value) -> Option<Market> {
    let [m] = contracts.as_array()?.as_slice() else {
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
    market.issuer = Some(
        Snapshot {
            rules,
            last_price_dollars: price("last_price_dollars"),
            yes_ask_dollars: price("yes_ask_dollars"),
            no_ask_dollars: price("no_ask_dollars"),
        }
        .into(),
    );
    Some(market)
}

pub(super) async fn get(client: &reqwest::Client, url: &str, accept: &str) -> Option<Vec<u8>> {
    let mut r = client.get(url).header("Accept", accept).send().await.ok()?;
    if r.status() != 200 {
        return None;
    }
    IntegrationHttp::read_bounded(&mut r, 1_048_576).await.ok()
}
