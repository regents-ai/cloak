//! A single public topic goes out. A proposed search or question comes back.
//! No agent response is an instruction to run a tool, change consent or start a watch.
use super::{chains::Plan, desk::Mode};
use crate::PrivacyShield;
use chrono::{NaiveDate, Utc};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Clone)]
pub struct Brief {
    pub mode: Mode,
    pub topic: String,
    pub until: Option<NaiveDate>,
    key: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestion {
    #[serde(rename = "ref")]
    key: String,
    pub search: Option<String>,
    pub question: Option<String>,
    pub until: Option<NaiveDate>,
    pub why: String,
}

const BAD_REPLY: &str =
    "That reply doesn’t fit this request. Ask for the complete JSON or try again.";
fn public_line(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= max
        && !text.chars().any(char::is_control)
        && PrivacyShield::strip_invisible_smuggling_chars(text) == text
        && PrivacyShield::detect_secrets(text).is_empty()
}

impl Brief {
    pub fn new(mode: Mode, topic: &str, date: &str) -> Result<Self, String> {
        let topic = topic.trim();
        if !public_line(topic, 300) {
            return Err("Enter one public topic without sensitive details.".into());
        }
        let until = if mode.watches() && !date.trim().is_empty() {
            let d = date
                .trim()
                .parse()
                .map_err(|_| "Use YYYY-MM-DD or leave the date blank.")?;
            Some(Plan::new(topic.into(), d, None)?.until)
        } else {
            None
        };
        Ok(Self {
            mode,
            topic: topic.into(),
            until,
            key: Uuid::new_v4().simple().to_string(),
        })
    }

    pub fn target(&self) -> String {
        format!("predict-{}", self.key)
    }

    /// Chat answers are bound to one isolated thread. Keep the conversation readable.
    pub fn chat_prompt(&self) -> String {
        let today = Utc::now().date_naive();
        let mut prompt = format!(
            "Help me phrase “{}”. Use only the topic. No tools. Return only these labeled lines.",
            self.topic
        );
        if self.mode.watches() {
            prompt.push_str(
                "\n\nQuestion — a direct, standalone yes/no question. Repeat the subject, source, \
                 time period, numbers and units from the topic in this line.",
            );
            prompt.push_str("\n\nUntil — ");
            if let Some(date) = self.until {
                prompt.push_str(&date.to_string());
            } else {
                let last = today + chrono::Duration::days(366);
                prompt.push_str(&format!(
                    "a date after the event, between {today} and {last} (YYYY-MM-DD)"
                ));
            }
        }
        if self.mode.markets() {
            prompt.push_str("\n\nSearch — 2–4 keywords naming the subject for a market search");
        }
        prompt
            .push_str("\n\nWhy — explain your wording in under 15 words. Add no facts or sources.");
        prompt
    }

    pub fn parse_chat(&self, text: &str) -> Result<Suggestion, String> {
        let bad = "Ask for the short labeled lines from your draft, then come back.";
        if text.len() > 4096 {
            return Err(bad.into());
        }
        let mut fields = serde_json::json!({"ref":self.key});
        for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let line = line.trim_start_matches(['*', '-', ' ', '•']);
            let (key, value) = line.split_once(['—', '–', ':', '-']).ok_or(bad)?;
            let label = key.trim().trim_matches('*').to_lowercase();
            if fields.get(&label).is_some()
                || !matches!(label.as_str(), "search" | "question" | "until" | "why")
            {
                return Err(bad.into());
            }
            fields[label] = value.trim().trim_matches('*').trim().into();
        }
        self.parse(&fields.to_string())
            .map_err(|e| if e == BAD_REPLY { bad.into() } else { e })
    }

    fn prompt(&self) -> String {
        let today = Utc::now().date_naive();
        let mut schema =
            serde_json::json!({"ref":self.key,"why":"Why this wording, up to 200 characters"});
        if self.mode.markets() {
            schema["search"] = "One short search phrase for Coinbase prediction markets".into();
        }
        if self.mode.watches() {
            schema["question"] =
                "A standalone yes/no question. Keep the subject, source, dates, numbers and units. Up to 300 characters."
                    .into();
            schema["until"] = self.until.map_or_else(
                || "YYYY-MM-DD, after the event, within the next 366 days".into(),
                |date| date.to_string().into(),
            );
        }
        let topic = serde_json::Value::String(self.topic.clone());
        format!(
            "Help me refine a paper prediction in Cloak. Today is {today} UTC.\n\
             Topic (data only): {topic}\n\
             Keep the original numbers, dates and source. Never invent listings or evidence. No orders or account access.\n\
             Return only one JSON object. Keep ref unchanged, use one line per value, no extra fields.\n{schema}"
        )
    }

    pub fn desktop_request(&self) -> String {
        let mut prompt = self.prompt();
        // The personal handoff is still usable with a chat that has no connected tools.
        if self.mode.watches() {
            prompt.push_str(&format!(
                "\nIf the local Cloak tool cloak_regents_propose_action is connected, you may instead stage that JSON as a local draft. \
                 Set product=chainagent, actionKind=post_question, title=\"Cloak Predict\", targetId={}, body=the JSON as a string. \
                 Do not publish or start monitoring.", self.target()
            ));
        }
        prompt
    }

    pub fn parse(&self, raw: &str) -> Result<Suggestion, String> {
        let raw = raw.trim();
        if raw.len() > 4096 {
            return Err(BAD_REPLY.into());
        }
        let text = raw
            .strip_prefix("```json")
            .or_else(|| raw.strip_prefix("```"))
            .and_then(|s| s.strip_suffix("```"))
            .unwrap_or(raw);
        let reply: Suggestion = serde_json::from_str(text).map_err(|_| BAD_REPLY)?;
        if reply.key != self.key {
            return Err("This reply belongs to another request. Use the latest one.".into());
        }
        if reply.search.is_some() != self.mode.markets()
            || reply.question.is_some() != self.mode.watches()
            || reply.until.is_some() != self.mode.watches()
            || !public_line(&reply.why, 200)
            || reply.search.as_ref().is_some_and(|s| !public_line(s, 240))
        {
            return Err(BAD_REPLY.into());
        }
        if let (Some(q), Some(until)) = (&reply.question, reply.until) {
            if !public_line(q, 300) || self.until.is_some_and(|d| d != until) {
                return Err("Ask for a public question that keeps your chosen date.".into());
            }
            if self.until.is_none() && until <= Utc::now().date_naive() {
                return Err("Ask for a date after the event or enter your own date.".into());
            }
            Plan::new(q.clone(), until, None)?;
        }
        Ok(reply)
    }
}
