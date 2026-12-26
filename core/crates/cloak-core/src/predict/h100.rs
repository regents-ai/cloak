//! A read-only, on-demand H100 paper run. Prices are computed here. Only a
//! choice of horizon goes back from a managed, on-device model.
mod market;
mod ornn;

use super::chains::{H100_QUESTION, h100_cutoff};
use crate::{coinbase_cli::CoinbasePosture, integration_kit::IntegrationHttp};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use std::{path::Path, time::Duration};

pub const PUBLISHER: &str = "https://data.ornn.com/markets/h100-sxm";
pub const EVENT: &str = "https://www.coinbase.com/predictions/event/KXH100MS-27MAR";
pub const ISSUER: &str = "https://api.elections.kalshi.com/trade-api/v2/events/KXH100MS-27MAR";

#[derive(Clone, Serialize)]
pub struct Run {
    pub checked: DateTime<Utc>,
    pub prices: Option<Prices>,
    pub issuer: Option<String>,
    pub account: String,
    pub candidate: Option<String>,
    pub model: Option<String>,
    pub projection: Option<Projection>,
    pub issue: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct Prices {
    pub through: NaiveDate,
    pub last_cents: u32,
    pub daily_cents: Vec<u32>,
    pub week_sum_cents: u32,
    pub month_sum_cents: u32,
    pub march_sum_cents: u32,
    pub days: u32,
}

#[derive(Clone, Serialize)]
pub struct Projection {
    pub cents: u32,
    pub window: u32,
}

pub fn usd(cents: u32) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

impl Projection {
    pub fn side(&self) -> &'static str {
        if self.cents > 260 { "Yes" } else { "No" }
    }
}

impl Prices {
    pub fn averages(&self) -> String {
        format!(
            "7 days  {}   ·   30 days  {}",
            usd((self.week_sum_cents + 3) / 7),
            usd((self.month_sum_cents + 15) / 30)
        )
    }

    // Use one historical month. The two candidate baselines only see earlier days.
    pub fn comparison(&self) -> Option<String> {
        let d = self.daily_cents.get(..61)?;
        let mean = |prices: &[u32]| {
            usd((prices.iter().sum::<u32>() + prices.len() as u32 / 2) / prices.len() as u32)
        };
        Some(format!(
            "Last 31 days averaged {}. Before that period, the 7-day mean was {} and the 30-day mean was {}.",
            mean(&d[30..]),
            mean(&d[23..30]),
            mean(&d[..30])
        ))
    }

    pub fn decision_prompt(&self) -> String {
        format!(
            "Pick a baseline for a paper scenario. {H100_QUESTION} \
             Ornn OCPI-H100 in USD per GPU-hour. Confirmed daily prices through {}. \
             Last day {}. Current 7-day mean ${:.4}, 30-day mean ${:.4}. \
             Confirmed March days: {}/31. Sum of those confirmed prices: {}. \
             {} This single historical comparison cannot prove future accuracy. \
             Choose WEEK for recent conditions, MONTH for a smoother estimate, \
             or WAIT if neither is defensible. The program applies your chosen mean \
             to unobserved March days and rounds the final average to cents. \
             Return just WEEK, MONTH or WAIT.",
            self.through,
            usd(self.last_cents),
            f64::from(self.week_sum_cents) / 700.,
            f64::from(self.month_sum_cents) / 3000.,
            self.days,
            usd(self.march_sum_cents),
            self.comparison().unwrap_or_default()
        )
    }

    pub fn scenarios(&self) -> String {
        let show = |v: Projection| format!("{} days → {} ({})", v.window, usd(v.cents), v.side());
        format!(
            "{}    ·    {}",
            show(self.project(7, self.week_sum_cents)),
            show(self.project(30, self.month_sum_cents))
        )
    }

    // Retain full precision until the monthly result, including days already fixed.
    fn project(&self, window: u32, sum: u32) -> Projection {
        let total = self.march_sum_cents * window + (31 - self.days) * sum;
        let count = 31 * window;
        Projection {
            cents: (total + count / 2) / count,
            window,
        }
    }
}

impl Run {
    pub fn current(&self, now: DateTime<Utc>) -> bool {
        now < h100_cutoff()
            && now >= self.checked
            && now.signed_duration_since(self.checked) < chrono::Duration::hours(24)
            && self
                .prices
                .as_ref()
                .is_none_or(|p| now < ornn::midnight(p.through + chrono::Days::new(3)))
    }

    pub fn decide(&mut self, result: Result<(String, String), String>) {
        let Some(p) = &self.prices else { return };
        self.projection = None;
        self.model = None;
        match result {
            Ok((model, answer)) => {
                let projection = match answer.trim() {
                    "WEEK" => Some(p.project(7, p.week_sum_cents)),
                    "MONTH" => Some(p.project(30, p.month_sum_cents)),
                    "WAIT" => None,
                    _ => {
                        self.issue =
                            Some("No clear choice from the local model. Run again.".into());
                        return;
                    }
                };
                self.model = Some(model);
                self.projection = projection;
                self.issue = None;
            }
            Err(reason) => self.issue = Some(reason),
        }
    }

    pub(super) fn check(
        dir: &Path,
        permit: impl Fn() -> Result<CoinbasePosture, String>,
    ) -> Result<Self, String> {
        let allowed = || {
            if !permit()?.network_allowed() {
                return Err("Go online in Normal Web to check H100.".to_owned());
            }
            Ok(())
        };
        allowed()?;
        let checked = Utc::now();
        if checked >= h100_cutoff() {
            return Err("This March 2027 paper exercise has ended.".into());
        }
        let client =
            IntegrationHttp::pooled_direct(Duration::from_secs(12), None, None, None, None)
                .map_err(|_| "Couldn’t open the public feeds.")?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Couldn’t start the H100 check.")?;
        let (reading, issuer) = runtime.block_on(async {
            tokio::join!(
                ornn::read(&client, dir, &allowed),
                get(&client, ISSUER, "application/json")
            )
        });
        allowed()?;
        let (account, candidate) =
            market::check(dir, &permit).unwrap_or_else(|reason| (reason, None));
        let (prices, issue) = match reading {
            Ok(p) => (Some(p), None),
            Err(reason) => (None, Some(reason)),
        };
        Ok(Self {
            checked,
            prices,
            issuer: issuer.and_then(|data| market::issuer(&data)),
            account,
            candidate,
            model: None,
            projection: None,
            issue,
        })
    }
}

async fn get(client: &reqwest::Client, url: &str, accept: &str) -> Option<Vec<u8>> {
    let mut r = client.get(url).header("Accept", accept).send().await.ok()?;
    if r.status() != 200 {
        return None;
    }
    IntegrationHttp::read_bounded(&mut r, 1_048_576).await.ok()
}
