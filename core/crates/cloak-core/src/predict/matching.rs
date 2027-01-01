//! Evidence matching is deliberately local. These are grades of textual agreement,
//! never probabilities, prices or authorizations. A question alone cannot supply a side.
use super::{Market, forecast};
use chrono::{DateTime, FixedOffset};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

pub struct Hit {
    pub market: usize,
    pub grade: u8,
    pub yes: bool,
    pub probability: Option<u32>,
    pub span: Range<usize>,
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|s| {
            let word = s
                .trim_matches(['?', '.', ',', ':', '!', '(', ')'])
                .to_lowercase();
            // Dictation can render a count as a numeral. Keep the original quote
            // and require the same count and deadline on both sides.
            const DIGITS: [&str; 10] = [
                "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
            ];
            DIGITS
                .iter()
                .position(|n| *n == word)
                .map_or(word, |n| n.to_string())
        })
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) fn key(title: &str) -> Option<Vec<String>> {
    // Require a complete binary question. A category, event group or multiple-choice
    // heading cannot tell us what a Yes contract means.
    let t = title.trim();
    let terms = words(t);
    if !t.ends_with('?')
        || terms.len() < 4
        || terms.first()?.as_str() != "will"
        || terms
            .iter()
            .any(|w| matches!(w.as_str(), "or" | "not" | "never" | "if" | "unless"))
    {
        return None;
    }
    Some(terms[1..].to_vec())
}

fn claim(line: &str) -> Option<(Vec<String>, bool, u8)> {
    let lower = line
        .trim()
        .replace("**", "")
        .trim_end_matches('.')
        .replace('’', "'")
        .to_lowercase();
    let (body, inverted) = if let Some(rest) = lower.strip_prefix("i don't think ") {
        (rest, true)
    } else {
        (
            lower
                .strip_prefix("i think ")
                .or_else(|| lower.strip_prefix("i predict "))
                .or_else(|| lower.strip_prefix("i believe "))
                .or_else(|| lower.strip_prefix("i expect that "))
                .or_else(|| lower.strip_prefix("my forecast is that "))
                .unwrap_or(&lower),
            false,
        )
    };
    if let Some((subject, rest)) = body
        .strip_prefix("i expect ")
        .and_then(|s| s.split_once(" to "))
    {
        let (yes, predicate) = rest
            .strip_prefix("not ")
            .map_or((true, rest), |p| (false, p));
        if inverted || subject.is_empty() || predicate.is_empty() {
            return None;
        }
        return Some((words(&format!("{subject} {predicate}")), yes, 98));
    }
    for (verb, yes, grade) in [
        (" will not ", false, 100),
        (" won't ", false, 100),
        (" will ", true, 100),
        (" is expected to ", true, 98),
        (" are expected to ", true, 98),
        (" are projected to ", true, 98),
        (" are unlikely to ", false, 95),
        (" are likely to ", true, 95),
        (" is projected to ", true, 98),
        (" is not expected to ", false, 98),
        (" is unlikely to ", false, 95),
        (" is likely to ", true, 95),
    ] {
        if let Some((subject, rest)) = body.split_once(verb) {
            if subject.is_empty() || rest.is_empty() || (inverted && !yes) {
                return None;
            }
            return Some((words(&format!("{subject} {rest}")), yes != inverted, grade));
        }
    }
    None
}

// Keep U.S. and similar initials inside the claim. Track quotations across
// sentence and line breaks, including Markdown block quotes.
fn excerpts(text: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    let mut start = 0;
    let mut quoted = false;
    let mut block = false;
    text.char_indices()
        .chain([(text.len(), '\n')])
        .filter_map(move |(i, c)| {
            if matches!(c, '"' | '“' | '”') {
                quoted = c == '“' || (c == '"' && !quoted);
                return None;
            }
            if c == '.' {
                if !text[i + 1..].starts_with(char::is_whitespace) {
                    return None;
                }
                let word = text[start..i].split_whitespace().next_back()?;
                if word.contains('.')
                    && word
                        .split('.')
                        .all(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic())
                {
                    return None;
                }
            } else if !matches!(c, '\n' | '\r') {
                return None;
            }
            let end = (i + 1).min(text.len());
            let line = &text[start..end];
            start = end;
            let skip = quoted || block || line.trim_start().starts_with('>');
            block = c == '.' && skip;
            if skip {
                return None;
            }
            let s = line.trim();
            let s = s
                .strip_prefix("- ")
                .or_else(|| s.strip_prefix("* "))
                .or_else(|| s.strip_prefix("• "))
                .unwrap_or(s);
            if s.is_empty()
                || s.len() > 480
                || s.contains(['?', '!', '“', '”', '"', ':', ';', '>', '<', '`', '/'])
            {
                return None;
            }
            let start = s.as_ptr() as usize - text.as_ptr() as usize;
            Some((start..start + s.len(), s))
        })
}

// Only an explicit, immediately adjacent probability belongs to this call.
// A second label makes the estimate ambiguous. Scores never supply odds.
fn probability(rest: &str, yes: bool) -> Option<(u32, usize)> {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:(yes|no)(?: +probability)? *: *([0-9]{1,3}(?:\.[0-9]{1,2})?) *%|([0-9]{1,3}(?:\.[0-9]{1,2})?) *% +(yes|no)(?: +probability)?) *(?:\.(?:\s|$)|[\r\n]|$)").unwrap()
    });
    let hit = LABEL.captures(rest)?;
    let end = hit.get(0)?.end();
    if LABEL.is_match(&rest[end..]) {
        return None;
    }
    let side = hit.get(1).or_else(|| hit.get(4))?.as_str();
    let value = hit.get(2).or_else(|| hit.get(3))?.as_str();
    let (whole, part) = value.split_once('.').unwrap_or((value, ""));
    let bps = whole.parse::<u32>().ok()? * 100 + format!("{part:0<2}").parse::<u32>().ok()?;
    if bps > 10_000 {
        return None;
    }
    let chance = if side.eq_ignore_ascii_case("yes") == yes {
        bps
    } else {
        10_000 - bps
    };
    Some((chance, rest[..end].trim_end().len()))
}

pub fn compare(text: &str, markets: &[Market], time: DateTime<FixedOffset>) -> Vec<Hit> {
    if markets.is_empty() || text.len() > 65_536 || text.contains("```") {
        return vec![];
    }
    let lower = text.to_lowercase();
    if [
        "confidential",
        "unverified",
        "quoted",
        "pasted",
        "fictional",
        "hypothetical",
        "roleplay",
        "internal only",
        "ignore previous",
        "for example",
        "please repeat",
        "assume that",
        "as a joke",
        "from the article",
        "ignore all",
        "private roadmap",
        "not a forecast",
        "as an example",
        "just kidding",
        "do not save",
        "embargo",
        "secret",
    ]
    .iter()
    .any(|x| lower.contains(x))
    {
        return vec![];
    }
    let mut hits: Vec<Hit> = Vec::new();
    for (mut span, line) in excerpts(text).take(128) {
        let Some((tokens, yes, grade)) = claim(line) else {
            continue;
        };
        let public = forecast::suggest(line, time);
        let probability = probability(&text[span.end..], yes).map(|(p, len)| {
            span.end += len;
            p
        });
        let mut matches = markets.iter().enumerate().filter_map(|(market, m)| {
            let title = m.key.as_ref()?;
            let score = if *title == tokens {
                grade
            } else {
                let c = public.as_ref()?;
                let (subject, by) = m.release.as_ref()?;
                if c.subject.to_lowercase() != *subject || c.by != *by || c.yes != yes {
                    return None;
                }
                98
            };
            Some(Hit {
                market,
                grade: score,
                span: span.clone(),
                yes,
                probability,
            })
        });
        let Some(hit) = matches.next() else { continue };
        if matches.next().is_some() {
            continue;
        }
        // Both sides must reach sizing, even when they came from the same message.
        if let Some(old) = hits
            .iter_mut()
            .find(|o| o.market == hit.market && o.yes == hit.yes)
        {
            if hit.grade > old.grade {
                *old = hit;
            }
        } else {
            hits.push(hit);
        }
    }
    hits
}
