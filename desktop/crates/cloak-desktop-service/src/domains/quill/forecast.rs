//! Conservative, offline discovery. A match is only a suggestion until the person confirms it.
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Forecast {
    pub subject: String,
    pub by: NaiveDate,
    pub yes: bool,
    pub sentence: usize,
}

fn deadline(text: &str, sent: DateTime<FixedOffset>) -> Option<NaiveDate> {
    let today = sent.date_naive();
    if let Ok(d) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return (d > today).then_some(d);
    }
    let text = text.replace(',', "");
    for fmt in ["%B %e %Y", "%b %e %Y"] {
        if let Ok(day) = NaiveDate::parse_from_str(&text, fmt) {
            return (day > today).then_some(day);
        }
        // A yearless "by January 31" in December refers to the next occurrence.
        for year in [sent.year(), sent.year() + 1] {
            if let Ok(day) = NaiveDate::parse_from_str(&format!("{text} {year}"), fmt) {
                if day == today {
                    return None;
                }
                if day > today {
                    return Some(day);
                }
            }
        }
    }
    None
}

fn parse(sentence: &str, sent: DateTime<FixedOffset>, index: usize) -> Option<Forecast> {
    let line = sentence.trim().trim_end_matches('.').replace('’', "'");
    let (head, by) = line.split_once(" by ")?;
    let (head, invert) = if let Some(h) = head.strip_prefix("I don't think ") {
        (h, true)
    } else {
        (
            head.strip_prefix("I think ")
                .or_else(|| head.strip_prefix("I predict "))
                .unwrap_or(head),
            false,
        )
    };
    for (verb, yes) in [(" will ", true), (" won't ", false), (" will not ", false)] {
        let Some((subject, condition)) = head.split_once(verb) else {
            continue;
        };
        if !matches!(
            condition,
            "be generally available"
                | "be publicly available"
                | "launch publicly"
                | "be public"
                | "be released publicly"
        ) {
            continue;
        }
        // Require a short, versioned product name. No entities from links, lists or pronouns.
        let stem = subject.split_whitespace().next()?;
        if subject.len() > 48
            || subject.split_whitespace().count() > 4
            || !stem.starts_with(|c: char| c.is_ascii_uppercase())
            || !subject.ends_with(|c: char| c.is_ascii_digit())
            || !subject
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '.'))
            || matches!(
                stem,
                "I" | "We"
                    | "He"
                    | "She"
                    | "My"
                    | "Your"
                    | "Our"
                    | "Their"
                    | "They"
                    | "It"
                    | "The"
                    | "If"
                    | "Maybe"
                    | "Suppose"
            )
            || (invert && !yes)
        {
            return None;
        }
        return Some(Forecast {
            subject: subject.to_owned(),
            by: deadline(by, sent)?,
            yes: yes != invert,
            sentence: index,
        });
    }
    None
}

pub(super) fn sentence(text: &str, n: usize) -> Option<&str> {
    text.split_inclusive(". ").nth(n).map(str::trim)
}

pub(super) fn suggest(text: &str, sent: DateTime<FixedOffset>) -> Option<Forecast> {
    if text.len() > 640 || text.contains(['?', '\n', '\r', '"', '“', '”', '`', '>', '<', '!', ';'])
    {
        return None;
    }
    let lower = format!(" {} ", text.to_lowercase());
    if [
        " if ",
        " unless ",
        "assuming",
        "confidential",
        "secret",
        "roadmap",
        "internal",
        "nda ",
        "private",
        "embargo",
        "pretend",
        "roleplay",
        "quote",
        "joke",
        "kidding",
        "example",
        "rumor",
        "might ",
        "maybe ",
        "probably ",
        "hypothetical",
        "said ",
        "says ",
        "paste",
        "ignore ",
        "from:",
        "/",
        "%",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return None;
    }
    let mut calls = text
        .split_inclusive(". ")
        .enumerate()
        .filter_map(|(i, line)| parse(line, sent, i));
    let call = calls.next()?;
    calls.next().is_none().then_some(call)
}
