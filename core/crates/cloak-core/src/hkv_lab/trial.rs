use super::Issue;
use crate::jcs::{MAX_JS_SAFE_INTEGER, parse_strict_json_no_dups};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::LazyLock;

static CONTRACT: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../tests/hkv/contracts/hkv-trial-v1.schema.json"
    ))
    .expect("checked-in HKV trial contract")
});

#[derive(Deserialize)]
pub(super) struct Trial {
    pub source: String,
    pub group_id: String,
    pub trial_index: u32,
    pub arm: String,
    pub status: String,
    pub reason: Option<String>,
    pub case: Case,
    pub identity: Option<Identity>,
    pub tuning: Tuning,
    pub metrics: BTreeMap<String, Option<u64>>,
    pub quality: Option<Quality>,
    pub cleanup: String,
}

#[derive(Deserialize, Eq, PartialEq)]
pub(super) struct Case {
    pub workload: String,
    pub start: String,
    pub case_id: u32,
    pub seed: u32,
    pub target_total_tokens: u32,
    pub prefix_tokens: u32,
    pub suffix_tokens: u32,
    pub output_budget: u32,
    pub sessions: u32,
    pub active_decoders: u32,
    pub fixture_sha256: String,
}

#[derive(Deserialize, PartialEq, Eq)]
pub(super) struct Identity {
    pub hkv_commit: Option<String>,
    pub input_ids_sha256: String,
    #[serde(flatten)]
    pub setup: Setup,
}

#[derive(Deserialize, PartialEq, Eq, Ord, PartialOrd)]
pub(super) struct Setup {
    pub cloak_commit: String,
    pub host_os: String,
    pub arch: String,
    pub chip: String,
    pub os_version: String,
    pub memory_bytes: u64,
    pub engine: String,
    pub engine_version: String,
    pub model_sha256: String,
    pub tokenizer_sha256: String,
    pub template_sha256: String,
    pub environment_sha256: String,
    pub model_limit: u32,
    pub weight_format: String,
}

#[derive(Deserialize, PartialEq, Eq, Ord, PartialOrd)]
pub(super) struct Tuning {
    pub prefill_chunk: u32,
    pub kv_format: String,
    pub hot_tokens: u32,
    pub refresh_every: u32,
    pub speculation: String,
    pub decode: String,
    pub profile_sha256: String,
}

#[derive(Deserialize)]
pub(super) struct Quality {
    pub passed: u8,
    pub critical_errors: u8,
    pub continuation_match: Option<bool>,
}

fn hex_id(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn version(s: &str) -> bool {
    s.split('.').count() <= 4
        && s.split('.').enumerate().all(|(i, n)| {
            !n.is_empty()
                && n.len() <= if i == 0 { 5 } else { 6 }
                && n.bytes().all(|v| v.is_ascii_digit())
        })
}

fn chip(s: &str) -> bool {
    if matches!(s, "fixture" | "other") {
        return true;
    }
    let (family, suffix) = s.split_once('-').map_or((s, None), |(f, v)| (f, Some(v)));
    family.strip_prefix('M').is_some_and(|n| {
        (1..=2).contains(&n.len()) && !n.starts_with('0') && n.bytes().all(|v| v.is_ascii_digit())
    }) && matches!(suffix, None | Some("Max" | "Ultra" | "Pro"))
}

// All v1 properties, including the nullable ones, must be present. Read field lists and
// vocabularies from the contract. Never let an unrecognized key or value enter a diagnostic.
fn closed_object(value: &Value, spec: &Value) -> bool {
    let (Some(object), Some(fields)) = (value.as_object(), spec["properties"].as_object()) else {
        return false;
    };
    object.len() == fields.len()
        && fields.iter().all(|(key, field)| {
            object.get(key).is_some_and(|v| {
                field.get("const").is_none_or(|expected| expected == v)
                    && field["enum"]
                        .as_array()
                        .is_none_or(|choices| choices.contains(v))
                    && field["minimum"]
                        .as_u64()
                        .is_none_or(|min| v.as_u64().is_some_and(|n| n >= min))
                    && field["maximum"]
                        .as_u64()
                        .is_none_or(|max| v.as_u64().is_some_and(|n| n <= max))
            })
        })
}

impl Trial {
    pub fn parse(bytes: &[u8], row: usize) -> Result<Self, Issue> {
        let schema = |field| Issue::new("schema_reject", field, row);
        let value = parse_strict_json_no_dups(bytes).map_err(|_| schema("json"))?;
        let props = &CONTRACT["properties"];
        if !closed_object(&value, &CONTRACT) {
            return Err(schema("trial"));
        }
        for field in ["case", "tuning", "metrics"] {
            if !closed_object(&value[field], &props[field]) {
                return Err(schema(field));
            }
        }
        for field in ["identity", "quality"] {
            if !value[field].is_null() && !closed_object(&value[field], &props[field]["anyOf"][0]) {
                return Err(schema(field));
            }
        }
        let trial: Self = serde_json::from_value(value).map_err(|_| schema("type"))?;
        trial.check_schema().map_err(schema)?;
        trial
            .check_meaning()
            .map_err(|field| Issue::new("semantic_reject", field, row))?;
        Ok(trial)
    }

    pub fn metric(&self, field: &str) -> Option<u64> {
        self.metrics.get(field).copied().flatten()
    }

    pub fn rate(&self) -> Option<f64> {
        let tokens = self.metric("generated_tokens")?;
        let span = self.metric("decode_span_us")?;
        (tokens > 1 && span > 0).then(|| (tokens - 1) as f64 * 1e6 / span as f64)
    }

    pub fn hkv(&self) -> bool {
        self.arm.starts_with("hkv_")
    }

    fn check_schema(&self) -> Result<(), &'static str> {
        if !hex_id(&self.group_id, 32)
            || !hex_id(&self.case.fixture_sha256, 64)
            || !hex_id(&self.tuning.profile_sha256, 64)
        {
            return Err("digest");
        }
        if self
            .metrics
            .values()
            .flatten()
            .any(|&v| v > MAX_JS_SAFE_INTEGER as u64)
        {
            return Err("metrics");
        }
        if let Some(i) = &self.identity {
            if !hex_id(&i.setup.cloak_commit, 40)
                || i.hkv_commit.as_ref().is_some_and(|v| !hex_id(v, 40))
                || ![
                    &i.setup.model_sha256,
                    &i.setup.tokenizer_sha256,
                    &i.setup.template_sha256,
                    &i.setup.environment_sha256,
                    &i.input_ids_sha256,
                ]
                .iter()
                .all(|v| hex_id(v, 64))
                || !version(&i.setup.os_version)
                || !version(&i.setup.engine_version)
                || !chip(&i.setup.chip)
                || [
                    &i.setup.host_os,
                    &i.setup.arch,
                    &i.setup.chip,
                    &i.setup.engine,
                    &i.setup.weight_format,
                ]
                .iter()
                .any(|s| (*s == "fixture") != (self.source == "fixture"))
            {
                return Err("identity");
            }
        }
        if self.status != "ok" {
            if self.reason.is_none()
                || (self.status == "cancelled"
                    && !matches!(
                        self.reason.as_deref(),
                        Some("cancelled" | "offline" | "locked" | "policy" | "cleanup_failed")
                    ))
            {
                return Err("reason");
            }
            return Ok(());
        }
        if self.reason.is_some() || self.cleanup != "clean" {
            return Err("status");
        }
        let i = self.identity.as_ref().ok_or("identity")?;
        if self.hkv()
            && (i.hkv_commit.is_none()
                || self.tuning.hot_tokens == 0
                || self.tuning.refresh_every == 0)
        {
            return Err("hkv_commit");
        }
        if self.case.workload == "sustained" {
            if !matches!(self.metric("generated_tokens"), Some(2..=8192)) {
                return Err("generated_tokens");
            }
            for name in [
                "decode_span_us",
                "worker_peak_bytes",
                "worker_tree_peak_bytes",
            ] {
                if self.metric(name).unwrap_or(0) == 0 {
                    return Err(name);
                }
            }
            for name in [
                "first_generated_us",
                "first_visible_us",
                "end_to_end_visible_us",
                "gap_p95_us",
                "gap_max_us",
            ] {
                self.metric(name).ok_or(name)?;
            }
        }
        if matches!(
            self.case.workload.as_str(),
            "retrieval" | "tools" | "revision" | "project" | "resume"
        ) && self.quality.is_none()
        {
            return Err("quality");
        }
        if matches!(self.case.start.as_str(), "reopen" | "restart")
            && (self.metric("open_us").is_none()
                || self.metric("reused_prefix_tokens").unwrap_or(0) == 0
                || self.metric("evaluated_prefix_tokens") != Some(0)
                || self
                    .quality
                    .as_ref()
                    .and_then(|q| q.continuation_match)
                    .is_none())
        {
            return Err("resume");
        }
        Ok(())
    }

    fn check_meaning(&self) -> Result<(), &'static str> {
        let c = &self.case;
        if c.active_decoders > c.sessions {
            return Err("active_decoders");
        }
        if c.prefix_tokens + c.suffix_tokens + c.output_budget != c.target_total_tokens
            || self
                .identity
                .as_ref()
                .is_some_and(|i| c.target_total_tokens > i.setup.model_limit)
        {
            return Err("target_total_tokens");
        }
        if self
            .metric("generated_tokens")
            .is_some_and(|n| n > u64::from(c.output_budget))
        {
            return Err("generated_tokens");
        }
        for (first, last) in [
            ("first_generated_us", "first_visible_us"),
            ("first_visible_us", "end_to_end_visible_us"),
            ("gap_p95_us", "gap_max_us"),
            ("worker_peak_bytes", "worker_tree_peak_bytes"),
        ] {
            if let (Some(a), Some(b)) = (self.metric(first), self.metric(last))
                && a > b
            {
                return Err(last);
            }
        }
        if self.identity.is_none()
            && (self.cleanup != "not_started" || self.metrics.values().any(Option::is_some))
        {
            return Err("identity");
        }
        if self.status != "ok" {
            return Ok(());
        }
        if !self.hkv()
            && self
                .identity
                .as_ref()
                .is_some_and(|i| i.hkv_commit.is_some())
        {
            return Err("hkv_commit");
        }
        if c.workload == "sustained" {
            if self.metric("generated_tokens") != Some(u64::from(c.output_budget)) {
                return Err("generated_tokens");
            }
            if self.hkv() && self.metric("refresh_count").unwrap_or(0) < 2 {
                return Err("refresh_count");
            }
        }
        if matches!(c.start.as_str(), "reopen" | "restart")
            && (c.workload != "resume"
                || c.suffix_tokens == 0
                || self.metric("reused_prefix_tokens") != Some(u64::from(c.prefix_tokens)))
        {
            return Err("reused_prefix_tokens");
        }
        Ok(())
    }
}
