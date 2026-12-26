//! Evidence matching is deliberately local. These are grades of textual agreement,
//! never probabilities, prices or authorizations. A question alone cannot supply a side.
use super::{Market, forecast};
use chrono::{DateTime, FixedOffset};
use std::ops::Range;

pub struct Hit {
    pub market: usize,
    pub grade: u8,
    pub yes: bool,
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

fn excerpts(text: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    text.split(['\n', '\r'])
        .flat_map(|p| p.split_inclusive(". "))
        .filter_map(move |line| {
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
    for (span, line) in excerpts(text).take(128) {
        let Some((tokens, yes, grade)) = claim(line) else {
            continue;
        };
        let public = forecast::suggest(line, time);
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
