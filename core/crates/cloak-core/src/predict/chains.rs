//! Paper watches. The hosted agent owns polling. A manual sync reads the
//! paired person's watches, never their journal, chats, wallet or market sizes.
use super::products::Contract;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const H100_ID: &str = "8b611c48-c5f8-46ff-bef5-6107cd166610";
pub const H100_QUESTION: &str =
    "Will the March 2027 Ornn H100 rental index average more than $2.60 per hour?";
/// Midnight in New York, following April 7.
pub fn h100_cutoff() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 4, 8, 4, 0, 0)
        .single()
        .expect("Ornn cutoff")
}

const UNPAIRED: &str =
    "Install the Regents CLI and pair your agent with Chainagent to sync private watches.";
const SYNC_ERROR: &str =
    "Couldn’t confirm the result. Check your Chainagent pairing and sync again.";
const BAD: &str = "Chainagent returned an unfamiliar watch. Refresh to check again.";

#[derive(Clone)]
pub struct Watch {
    pub id: Uuid,
    pub contract: Option<Contract>,
    pub title: String,
    pub claim: String,
    pub revision: u64,
    pub until: NaiveDate,
    pub cutoff: Option<DateTime<Utc>>,
    pub looking_for: Option<String>,
    pub status: &'static str,
    pub checked: Option<DateTime<Utc>>,
    pub next: Option<DateTime<Utc>>,
    pub note: Option<String>,
    pub estimate: Option<u8>,
    pub prior: Option<u8>,
    pub observation: Option<String>,
    pub feeds: String,
    pub index: Option<String>,
}

#[derive(Clone)]
pub struct Plan {
    pub title: String,
    pub question: String,
    pub until: NaiveDate,
    pub(super) operation: Uuid,
    pub contract: Option<Contract>,
}

impl Plan {
    pub(super) fn within_horizon(until: NaiveDate) -> bool {
        (0..=366).contains(&(until - Utc::now().date_naive()).num_days())
    }

    pub(super) fn default_until() -> NaiveDate {
        Utc::now().date_naive() + chrono::Duration::days(30)
    }

    pub(super) fn new(
        question: String,
        until: NaiveDate,
        contract: Option<Contract>,
    ) -> Result<Self, String> {
        let question = question.trim();
        if !(1..=300).contains(&question.chars().count())
            || question.chars().any(char::is_control)
            || !crate::PrivacyShield::detect_secrets(question).is_empty()
        {
            return Err(
                "Use a single public question, up to 300 characters. Remove sensitive information."
                    .into(),
            );
        }
        if !Self::within_horizon(until) {
            return Err("Choose a date from today through the next year, in UTC.".into());
        }
        let title = match &contract {
            Some(c) => format!("Coinbase · {}", c.symbol),
            None => question.chars().take(180).collect(),
        };
        Ok(Self {
            title,
            question: question.into(),
            until,
            contract,
            operation: Uuid::new_v4(),
        })
    }
}

pub(super) fn label(value: &Value, limit: usize) -> Option<String> {
    let text = crate::PrivacyShield::strip_invisible_smuggling_chars(value.as_str()?);
    let s = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty() && s.chars().count() <= limit).then_some(s)
}

pub(super) fn time(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str().filter(|s| s.contains('T')) {
        return DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.with_timezone(&Utc));
    }
    let n = v.as_i64().or_else(|| v.as_str()?.parse().ok())?;
    if n > 10_000_000_000 {
        DateTime::from_timestamp_millis(n)
    } else {
        DateTime::from_timestamp_secs(n)
    }
}

fn probability(v: &Value) -> Option<u8> {
    v.as_u64().filter(|n| (1..100).contains(n)).map(|n| n as u8)
}

fn index(m: &Value) -> Option<String> {
    let cents = m["cents"].as_u64()?;
    let days = m["final_days"].as_u64().filter(|d| *d <= 31)?;
    let date = m["date"].as_str()?.parse::<NaiveDate>().ok()?;
    let mean = m["march_average_cents"]
        .as_u64()
        .map(|n| format!(" · March so far ${}.{:02}/hr", n / 100, n % 100))
        .unwrap_or_default();
    Some(format!(
        "Ornn · Final ${}.{:02}/hr on {date} · {days}/31 March days final{mean}",
        cents / 100,
        cents % 100
    ))
}

impl Watch {
    pub fn details(&self) -> Vec<String> {
        let mut lines: Vec<_> = [
            self.index.as_ref(),
            self.note.as_ref(),
            self.observation.as_ref(),
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
        if let Some(focus) = &self.looking_for {
            lines.push(format!("Looking for · {focus}"));
        }
        if !self.feeds.is_empty() {
            lines.push(self.feeds.clone());
        }
        lines.push(self.schedule_label());
        lines
    }

    pub fn status_label(&self) -> String {
        let estimate = self
            .estimate
            .map(|n| match self.prior {
                Some(old) => format!(" · Paper Yes {old}% → {n}%"),
                None => format!(" · Paper Yes {n}%"),
            })
            .unwrap_or_default();
        format!("{}{estimate}", self.status)
    }

    pub fn schedule_label(&self) -> String {
        let mut times = Vec::new();
        if let Some(t) = self.checked {
            times.push(format!("Checked {} UTC", t.format("%b %-d, %H:%M")));
        }
        if let Some(t) = self.next {
            times.push(format!("Next {} UTC", t.format("%b %-d, %H:%M")));
        }
        if let Some(end) = self.cutoff {
            times.push(format!("Ends {} UTC", end.format("%b %-d, %Y %H:%M")));
        } else {
            times.push(format!("Through {}", self.until));
        }
        times.join(" · ")
    }

    // Even an unchanged, open desktop window must stop presenting old
    // evidence as current when a check or the market deadline passes.
    pub(super) fn age(&mut self, now: DateTime<Utc>) {
        let status = if now.date_naive() > self.until || self.cutoff.is_some_and(|t| now >= t) {
            self.next = None;
            "Ended"
        } else if self
            .next
            .is_some_and(|n| n < now - chrono::Duration::minutes(15))
        {
            "Overdue"
        } else {
            return;
        };
        self.estimate = None;
        self.prior = None;
        self.looking_for = None;
        self.status = status;
        self.note = Some(
            if status == "Ended" {
                "Monitoring has ended. Showing the last readings."
            } else {
                "Sync watches to check for newer evidence."
            }
            .to_owned(),
        );
    }

    fn parse(item: &Value) -> Option<Self> {
        let w = &item["evidence_watch"];
        let id = item["id"].as_str()?.parse().ok()?;
        let claim = label(&item["claim"], 300)?;
        let until = w["until"].as_str()?.parse().ok()?;
        let next = time(&w["next_check_at"]);
        let checked = time(&w["checked_at"]);
        let now = Utc::now();
        let status = match w["status"].as_str()? {
            _ if now.date_naive() > until => "Ended",
            "ended" => "Ended",
            _ if next.is_none_or(|n| n < now - chrono::Duration::minutes(15)) => "Overdue",
            "pending" => "Finding feeds",
            "current" if checked.is_some() => "Up to date",
            "partial" => "Some feeds delayed",
            "stale" => "Stale",
            "uncovered" => "Looking for evidence",
            _ => return None,
        };
        let fresh = status == "Up to date"
            && checked.is_some_and(|c| c <= now + chrono::Duration::minutes(2));
        // An earlier hosted H100 watch could include an unconstrained percentage.
        // Its public reading remains useful, but that probability does not.
        let h100 = claim == H100_QUESTION && w["coinbase_contract"].is_null();
        let legacy = h100
            && w["measurement"].is_object()
            && w["measurement"].get("week_sum_cents").is_none();
        let estimate = (fresh && !h100)
            .then(|| probability(&w["estimate"]["yes"]))
            .flatten();
        let prior = estimate.and_then(|_| probability(&w["history"][1]["yes"]));
        let feeds = w["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .take(4)
            .filter_map(|s| {
                Some(format!(
                    "{}{}",
                    label(&s["publisher"], 120)?,
                    if s["ok"] == true { "" } else { " (delayed)" }
                ))
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let report = w["observations"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["url"] == w["estimate"]["url"])
            .unwrap_or(&w["observations"][0]);
        let observation = label(&report["title"], 300).and_then(|t| {
            Some(format!(
                "{} · {t}",
                report["date"].as_str()?.parse::<NaiveDate>().ok()?
            ))
        });
        Some(Self {
            id,
            contract: serde_json::from_value::<Contract>(w["coinbase_contract"].clone())
                .ok()
                .filter(|c| c.valid() && c.expires_at.date_naive() == until),
            title: label(&item["title"], 200)?,
            claim,
            revision: item["revision"].as_u64()?,
            until,
            cutoff: time(&w["cutoff"]),
            looking_for: label(&w["looking_for"], 100).filter(|_| !legacy),
            status,
            checked,
            next,
            note: if legacy && fresh {
                Some("Run on device for a forecast from confirmed prices.".into())
            } else {
                label(&w["note"], 300)
            },
            estimate,
            prior,
            observation: observation.filter(|_| !w["measurement"].is_object()),
            feeds,
            index: index(&w["measurement"]),
        })
    }
}

pub(super) fn public_h100(data: &Value) -> Result<Watch, String> {
    let item = data["chains"]
        .as_array()
        .ok_or(BAD)?
        .iter()
        .find(|c| c["id"] == H100_ID && c["claim"] == H100_QUESTION && c["visibility"] == "public")
        .ok_or(
            "The public March H100 question is unavailable. Open the original chain to check.",
        )?;
    Watch::parse(item).ok_or_else(|| {
        "The H100 chain is available. Its automated readings aren’t published yet.".into()
    })
}

pub(super) fn mine() -> Result<Vec<Watch>, String> {
    let data = call("chains_mine", json!({}))?;
    data["chains"]
        .as_array()
        .ok_or(BAD)?
        .iter()
        .take(50)
        .filter(|item| item["evidence_watch"].is_object() && item["id"] != H100_ID)
        .map(|item| Watch::parse(item).ok_or_else(|| BAD.to_owned()))
        .collect()
}

pub(super) fn get(id: Uuid) -> Result<Option<Watch>, String> {
    let data = call("chains_get", json!({"chain":id}))?;
    let item = &data["chain"];
    if item["id"] != id.to_string() {
        return Err(BAD.into());
    }
    if item["evidence_watch"].is_null() {
        return Ok(None);
    }
    Watch::parse(item).map(Some).ok_or_else(|| BAD.into())
}

pub(super) fn start(plan: &Plan) -> Result<Watch, String> {
    let mut body = json!({"title":plan.title, "claim":plan.question,
        "watch_until":plan.until,"mode":"prediction", "operation_id":plan.operation});
    if let Some(contract) = &plan.contract {
        body["coinbase_contract"] = json!(contract);
    }
    let reply = call("chains_create", body)?;
    let id = reply["chain_id"]
        .as_str()
        .and_then(|s| s.parse::<Uuid>().ok())
        .ok_or(SYNC_ERROR)?;
    if !matches!(reply["outcome"].as_str(), Some("accepted" | "duplicate")) {
        return Err(SYNC_ERROR.into());
    }
    get(id)?
        .filter(|w| {
            w.claim == plan.question && w.until == plan.until && w.contract == plan.contract
        })
        .ok_or_else(|| "Chain created. Sync watches to check collection before retrying.".into())
}

pub(super) fn stop(w: &Watch) -> Result<(), String> {
    let reply = call(
        "chains_edit",
        json!({"chain":w.id,"watch_action":"stop",
        "expected_revision":w.revision,"operation_id":Uuid::new_v4()}),
    )?;
    if reply["outcome"] == "accepted" && reply["chain_id"] == w.id.to_string() {
        Ok(())
    } else {
        Err(SYNC_ERROR.into())
    }
}

fn binary() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "regents.exe"
    } else {
        "regents"
    };
    let home = crate::user_home_dir()?;
    [
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]
    .into_iter()
    .map(|path| path.join(exe))
    .find(|path| path.is_file())
}

// Fixed site and tool names, JSON on stdin, bounded output. Never use --send.
fn call(tool: &str, input: Value) -> Result<Value, String> {
    let bin = binary().ok_or(UNPAIRED)?;
    let mut child = Command::new(bin)
        .args([
            "call",
            tool,
            "--scope",
            "chainagent",
            "--base-url",
            "https://chainagent.ai",
            "--timeout-ms",
            "15000",
            "--json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| UNPAIRED)?;
    let output = child.stdout.take().ok_or(SYNC_ERROR)?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.take(2 * 1024 * 1024).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut s| s.write_all(input.to_string().as_bytes()).is_ok());
    loop {
        match child.try_wait() {
            Ok(Some(code)) if code.success() && sent => break,
            Ok(None) if sent && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SYNC_ERROR.into());
            }
        }
    }
    let bytes = reader.join().ok().and_then(Result::ok).ok_or(SYNC_ERROR)?;
    serde_json::from_slice(&bytes).map_err(|_| BAD.into())
}
