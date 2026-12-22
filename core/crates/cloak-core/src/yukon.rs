//! Public read-only Yukon discovery, history decoding, pinned guidance fetch,
//! canonical DTO projection, lossless signed decimal leaderboard & frontier
//! progression, 2D Pareto analysis, and offline `PrivacyShield` pre-flight scanning.
//!
//! Cloak never invokes the `yukon` CLI, never sends credentials or submissions,
//! and enforces fail-closed security profile, offline, Tor, redirect, byte-cap,
//! and `Retry-After` boundaries here.

use crate::{
    PrivacyShield, SecurityProfile,
    app_platform::{
        DEFAULT_GUARD_MAX_BYTES, DomainMcpCallContext, EgressTransport, OwnerOnlyJournal,
        evaluate_egress_policy, guard_untrusted_text, reject_symlink_path,
    },
    integration_kit::{
        BoundedHttpError, IntegrationHttp, McpArgs, McpErr, McpProp as P, McpToolSpec as S,
        build_mcp_tools, mcp_has_tor, mcp_to_json,
    },
    regents_work::validate_tor_socks_proxy,
    scrub_engine::ScrubEngine,
    taskmarket_tempo::TorSocksResolver,
    work_http::{self, InFlightRegistry},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};
use uuid::Uuid;

pub use crate::work_http::parse_retry_after_seconds;

pub const DEFAULT_API_BASE: &str = "https://api.yukon.org";
pub const DEFAULT_GUIDANCE_URL: &str = "https://regents.sh/keyfleet/skills/yukon/SKILL.md";
pub const CATALOG_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const HISTORY_MAX_BYTES: usize = 64 * 1024 * 1024;
pub const PREFLIGHT_MAX_BYTES: usize = 16 * 1024 * 1024;
pub const CHECKOUT_MAX_ENTRIES: usize = 4_096;
pub const LABINIUS_MANIFEST_SHA256: &str = "626ddcd8618c9b691a783655fd26c6a99abe8d63ea79d318229ad2627d7c900a";
pub const GUIDANCE_EXACT_BYTES: usize = 6_946;
pub const GUIDANCE_PINNED_SHA256: &str = "ef0eb3fd571e68ba283d62d56e251a02d8f699b1ebc5fe8d3f791dfd43415e64";
pub const LABINIUS_ARM_ID: &str = "7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6";
pub const LABINIUS_X86_ID: &str = "77b7cea5-4441-44a8-bb7b-eef3bdd108ea";
const INKLING_ID: &str = "070c4841-7475-4a61-8971-de8bbecc0d20";
const LABINIUS_REPO: &str = "https://github.com/Layr-Labs/labinius-fast-challenge";
const LABINIUS_REF: &str = "881029e44fd75cbee853cfa046421e2b795cab6b";
const MAX_PLOT_POINTS: usize = 200;
const MAX_PREFLIGHT_FINDINGS: usize = 128;

const CRYPTO_PAGES: &[(&str, &str)] = &[
    ("2aacb053-5a7f-4460-beba-97498945412f", "labinius"), ("540711e8-58e9-4586-a576-610569d8dcbb", "evmfast"),
    ("c5e142d4-b7f0-423e-ad0b-0a1ce51689f5", "evmfast"), ("779bd160-02ba-439c-a757-2aa37e5a7d3a", "shorecdlp"),
    ("6bea01b5-e96d-45ec-8768-97ec8312933b", "ecdsalean"), ("730fcce0-8a93-4b9a-9038-17ad0b931f3b", "dcp"),
    ("bd182ae6-43f3-48c5-81dd-7fdf76915f91", "circuitbreaker"), ("f1a40cdb-2170-4f70-9ca2-ef7e2fe4bb20", "qsb"),
    ("fbfcd2e7-7d2c-4b00-a042-8c0de4f15592", "precompile"), ("fc968480-5224-4183-a46b-3818e86ed515", "flock"),
    ("8806afb8-8dfa-4a9d-8f11-4735c5fde7c9", "flock"), ("c6931fd9-f783-4e1f-84df-c7ffe49c3426", "lighter"),
    ("83f52412-87a7-4d54-bd1d-23e56d572ac2", "curvesmash"), ("a1ceb737-789b-464c-9f2c-492810623d1c", "hashsmash"),
    ("24e42a9c-0c09-4876-93c9-f59a1038c0e9", "hashsmash"), ("649f56c4-2d5b-467f-ba06-e302fd6185c8", "shrincspl-us"),
    ("099ea3ab-7c63-4197-9bb6-b6fa3538ee71", "commit-golf"), ("08e2b6b9-ed04-4b85-b19e-4af5f3beebb8", "siggolf"),
];

static IN_FLIGHT: LazyLock<InFlightRegistry> = LazyLock::new(InFlightRegistry::new);

pub(crate) fn clean_field(raw: &str, max: usize) -> String {
    raw.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(max).collect()
}

pub(crate) fn now_rfc3339_secs() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum YukonRequest {
    Catalog { #[serde(default, alias = "request_id")] request_id: Option<String> },
    History {
        #[serde(alias = "track_id")] track_id: Uuid,
        #[serde(default)] eval_key: String,
        #[serde(default, alias = "request_id")] request_id: Option<String>,
    },
    Guidance { #[serde(default, alias = "request_id")] request_id: Option<String> },
    Cancel { #[serde(alias = "request_id")] request_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonObjective {
    pub name: String,
    pub direction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonDetailLine {
    pub text: String,
    pub mono: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonTrack {
    pub id: Uuid,
    pub name: String,
    pub status: String,
    #[serde(default)] pub challenge_id: Option<Uuid>,
    #[serde(default, skip_serializing)] pub active_evaluation_id: Option<Uuid>,
    #[serde(default, skip_serializing)] pub category: Option<String>,
    #[serde(default)] pub description: Option<String>,
    #[serde(default, skip_serializing)] pub hardware: Option<String>,
    #[serde(default, skip_serializing)] pub direction: Option<String>,
    #[serde(default, skip_serializing)] pub mode: Option<String>,
    #[serde(default)] pub editable_paths: Option<Vec<String>>,
    #[serde(default)] pub objectives: Option<Vec<YukonObjective>>,
    #[serde(default, skip_serializing)] pub current_best_score_exact: Option<String>,
    #[serde(default, skip_serializing, deserialize_with = "deserialize_opt_raw_number")] pub current_best_score: Option<String>,
    #[serde(default, skip_serializing)] pub source_ref: Option<String>,
    #[serde(default)] pub source_url: Option<String>,
    #[serde(default, skip_serializing)] pub root_dir: Option<String>,
    #[serde(default)] pub closes_at: Option<String>,
    #[serde(default, skip_serializing)] pub deleted_at: Option<String>,
    #[serde(default, skip_serializing)] pub hidden: Option<bool>,
    #[serde(default, skip_serializing)] pub dependency_declaration_required: Option<bool>,
    #[serde(default)] pub max_submission_bytes: Option<u64>,
    #[serde(default)] pub title: String,
    #[serde(default)] pub page: Option<String>,
    #[serde(default)] pub crypto: bool,
    #[serde(default)] pub pilot: Option<String>,
    #[serde(default)] pub linux_required: bool,
    #[serde(default)] pub requirements: String,
    #[serde(default)] pub measure: String,
    #[serde(default)] pub can_inspect: bool,
    #[serde(default)] pub eval_key: String,
    #[serde(default)] pub best_score_value: Option<f64>,
    #[serde(default)] pub higher_is_better: Option<bool>,
    #[serde(default)] pub summary_lines: Vec<String>,
    #[serde(default)] pub rule_lines: Vec<YukonDetailLine>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonReceipt {
    pub id: Uuid,
    pub benchmark_id: Uuid,
    #[serde(default)] pub solver_account_id: Option<Uuid>,
    #[serde(default, skip_serializing)] pub evaluation_id: Option<Uuid>,
    #[serde(default, skip_serializing)] pub solver_username: Option<String>,
    #[serde(default, skip_serializing)] pub status: Option<String>,
    #[serde(default)] pub created_at: Option<String>,
    #[serde(default, skip_serializing)] pub rejection_reason: Option<String>,
    #[serde(default)] pub promotion_status: Option<String>,
    #[serde(default, skip_serializing)] pub promotion_reason: Option<String>,
    #[serde(default, skip_serializing)] pub promoted_source_ref: Option<String>,
    #[serde(default, skip_serializing)] pub submission_commit_sha: Option<String>,
    #[serde(default, skip_serializing)] pub evaluated_commit_sha: Option<String>,
    #[serde(default, skip_serializing)] pub official_score_exact: Option<String>,
    #[serde(default, skip_serializing, deserialize_with = "deserialize_opt_raw_number")] pub official_score: Option<String>,
    #[serde(default, skip_serializing)] pub claimed_score_exact: Option<String>,
    #[serde(default, skip_serializing, deserialize_with = "deserialize_opt_raw_number")] pub claimed_score: Option<String>,
    #[serde(default, skip_serializing, alias = "officialObjectives")] pub objective_scores: Option<Value>,
    #[serde(default)] pub solver: String,
    #[serde(default)] pub decision: String,
    #[serde(default)] pub score: Option<String>,
    #[serde(default)] pub score_value: Option<f64>,
    #[serde(default)] pub claimed_score_text: Option<String>,
    #[serde(default)] pub objective_values: Vec<f64>,
    #[serde(default)] pub is_accepted: bool,
    #[serde(default)] pub submitted_rev: Option<String>,
    #[serde(default)] pub evaluated_rev: Option<String>,
    #[serde(default)] pub promoted_rev: Option<String>,
    #[serde(default)] pub details: Vec<YukonDetailLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonFrontierPoint {
    pub id: Uuid,
    pub solver: String,
    pub created_at: Option<String>,
    pub score_text: String,
    pub score_value: f64,
    pub is_record: bool,
    pub promoted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonParetoPoint {
    pub id: Uuid,
    pub solver: String,
    pub x: f64,
    pub y: f64,
    pub on_frontier: bool,
    pub promoted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonLeaderboard {
    pub leader_ids: Vec<Uuid>,
    pub unranked_reason: Option<String>,
    pub eval_key: String,
    #[serde(default)] pub frontier: Vec<YukonFrontierPoint>,
    #[serde(default)] pub pareto_points: Vec<YukonParetoPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum YukonReply {
    Catalog { tracks: Vec<YukonTrack>, fetched_at: String },
    History { track_id: Uuid, submissions: Vec<YukonReceipt>, leaderboard: YukonLeaderboard, fetched_at: String },
    Guidance { content: String },
    Cancelled,
    RateLimited { retry_after_secs: u64, message: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct YukonPreflightFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct YukonPreflightRequest {
    #[serde(default)] pub files: Vec<YukonPreflightFile>,
    #[serde(default)] pub notes: Option<String>,
    #[serde(default)] pub private_terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonPreflightFinding {
    pub path: String,
    pub line: usize,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonPreflightReply {
    pub findings: Vec<YukonPreflightFinding>,
    pub scrubbed_notes: Option<String>,
    pub scrubbed_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct YukonError {
    pub code: &'static str,
    pub message: String,
}

impl YukonError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self { Self { code, message: message.into() } }
    pub fn code(&self) -> &'static str { self.code }
}

pub fn cancel_request(id: &str) { IN_FLIGHT.cancel(id); }

fn bad_data(msg: &str) -> YukonError { YukonError::new("yukon_invalid_data", msg) }

fn deserialize_opt_raw_number<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let Some(token) = Option::<Box<RawValue>>::deserialize(deserializer)? else { return Ok(None) };
    let text = token.get().trim();
    if text == "null" { return Ok(None); }
    let first = text.as_bytes().first().copied().unwrap_or_default();
    if first == b'-' || first.is_ascii_digit() { return Ok(Some(text.to_owned())); }
    Err(serde::de::Error::custom("expected JSON number or null"))
}

fn single_line(s: &str) -> String { s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ") }

fn prefer(exact: Option<&str>, fallback: Option<&str>) -> Option<String> {
    exact.map(str::trim).filter(|s| !s.is_empty()).or(fallback).map(ToOwned::to_owned)
}

fn parse_finite_f64(raw: Option<&str>) -> Option<f64> { raw.and_then(|s| s.trim().parse::<f64>().ok()).filter(|v| v.is_finite()) }

fn extract_objective_values(val: Option<&Value>) -> Vec<f64> {
    match val {
        Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_f64).filter(|n| n.is_finite()).take(8).collect(),
        Some(Value::Object(map)) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            keys.into_iter().filter_map(|k| map.get(k).and_then(Value::as_f64)).filter(|n| n.is_finite()).take(8).collect()
        }
        _ => Vec::new(),
    }
}

fn detail_lines<const N: usize>(items: [(Option<String>, bool); N]) -> Vec<YukonDetailLine> {
    items.into_iter().filter_map(|(t, mono)| t.map(|text| YukonDetailLine { text, mono })).collect()
}

fn enrich_track(t: &mut YukonTrack) {
    let id = t.id.hyphenated().to_string();
    let pilot = match id.as_str() { LABINIUS_ARM_ID => Some("arm"), LABINIUS_X86_ID => Some("x86"), INKLING_ID => Some("inkling"), _ => None };
    let lab = matches!(pilot, Some("arm" | "x86"));
    t.pilot = pilot.map(ToOwned::to_owned);
    t.title = match pilot {
        Some("arm") => "labinius.fast · ARM".into(),
        Some("x86") => "labinius.fast · x86".into(),
        Some("inkling") => "MLX.fast · Inkling 2 Mini".into(),
        _ => {
            let s = single_line(&t.name);
            if s.is_empty() { "Untitled track".into() } else { s }
        }
    };
    let cid = t.challenge_id.unwrap_or(t.id).hyphenated().to_string();
    t.page = CRYPTO_PAGES.iter().find(|(k, _)| *k == cid).map(|(_, p)| (*p).into());
    t.crypto = t.page.is_some() || matches!(t.category.as_deref(), Some("cryptography" | "cryptanalysis"));
    t.linux_required = pilot == Some("x86")
        || matches!(cid.as_str(), "b398aa40-b968-49c8-821c-8db127539948" | "53838a52-da35-4cd9-833d-1e92d4097d4c");
    t.requirements = match pilot {
        Some("arm") => "Apple silicon development estimates only. Official timing uses Graviton4 on Ubuntu 24.04.".into(),
        Some("x86") => "Ubuntu 24.04 on x86 with AVX-512. ARM results are separate.".into(),
        Some("inkling") => "Apple silicon and Metal. Check the repository for memory and setup requirements.".into(),
        _ => t.hardware.as_deref().map(str::trim).filter(|s| !s.is_empty())
            .unwrap_or("Check the repository for hardware requirements.").into(),
    };
    t.higher_is_better = match t.direction.as_deref() {
        Some("+") => Some(true),
        Some("-") => Some(false),
        _ if lab => Some(false),
        _ => None,
    };
    t.measure = if lab {
        "Median of five trials · ms · lower wins".into()
    } else if t.mode.as_deref() == Some("pareto") {
        "Multiple objectives · Pareto".into()
    } else {
        match t.direction.as_deref() { Some("+") => "Higher wins", Some("-") => "Lower wins", _ => "Direction unknown" }.into()
    };
    let dir_part = if t.mode.as_deref() == Some("pareto") {
        t.objectives.as_deref().unwrap_or(&[]).iter().take(2)
            .map(|o| match o.direction.as_str() { "+" => '+', "-" => '-', _ => '?' }).collect()
    } else { t.direction.clone().unwrap_or_default() };
    t.eval_key = format!(
        "{}:{}:{}", t.active_evaluation_id.map(|u| u.hyphenated().to_string()).unwrap_or_default(),
        t.mode.as_deref().unwrap_or(""), dir_part,
    );
    let expected_dir = if pilot == Some("arm") { "solution-arm" } else { "solution" };
    t.can_inspect = lab && t.source_url.as_deref() == Some(LABINIUS_REPO) && t.source_ref.as_deref() == Some(LABINIUS_REF)
        && t.root_dir.is_none() && t.editable_paths.as_deref().is_some_and(|p| p == [expected_dir]);
    t.summary_lines.clear();
    let best = prefer(t.current_best_score_exact.as_deref(), t.current_best_score.as_deref());
    t.best_score_value = parse_finite_f64(best.as_deref());
    if let Some(best) = best { t.summary_lines.push(format!("Catalog best · {best}{}", if lab { " ms" } else { "" })); }
    for obj in t.objectives.as_deref().unwrap_or(&[]) {
        let dir = match obj.direction.as_str() { "-" => "Minimize", "+" => "Maximize", _ => "Unknown direction" };
        t.summary_lines.push(format!("{} · {dir}", if obj.name.is_empty() { "Objective" } else { &obj.name }));
    }
    if let Some(paths) = t.editable_paths.as_deref().filter(|p| !p.is_empty()) {
        t.summary_lines.push(format!("Allowed paths · {}", paths.join(", ")));
    }
    t.rule_lines = detail_lines([
        (Some(t.name.clone()), false),
        (Some(id), true),
        (t.source_ref.as_ref().map(|r| format!("Revision · {r}")), true),
        (t.max_submission_bytes.map(|n| {
            let s = n.to_string();
            let mut g = String::with_capacity(s.len() + s.len() / 3);
            for (i, ch) in s.chars().enumerate() {
                if i > 0 && (s.len() - i) % 3 == 0 { g.push(','); }
                g.push(ch);
            }
            format!("Upload limit · {g} {}", if n == 1 { "byte" } else { "bytes" })
        }), false),
        (t.dependency_declaration_required.filter(|&v| v).map(|_| "Declare reused work or explicitly declare none.".into()), false),
    ]);
}

fn enrich_receipt(r: &mut YukonReceipt) {
    r.solver = r.solver_username.as_deref().map(single_line).filter(|s| !s.is_empty())
        .or_else(|| r.solver_account_id.map(|u| u.hyphenated().to_string())).unwrap_or_else(|| "Unknown solver".into());
    r.is_accepted = r.status.as_deref() == Some("accepted");
    r.decision = match r.status.as_deref() {
        Some(s @ ("accepted" | "rejected" | "cancelled" | "failed" | "queued" | "running" | "pending" | "interrupted")) => {
            let mut chars = s.chars();
            chars.next().map(|f| f.to_uppercase().to_string() + chars.as_str()).unwrap_or_else(|| "Unknown".into())
        }
        None => "Unknown".into(),
        Some(other) => {
            let s = single_line(other);
            if s.is_empty() { "Unknown".into() } else { format!("Unknown · {s}") }
        }
    };
    r.score = prefer(r.official_score_exact.as_deref(), r.official_score.as_deref());
    r.score_value = parse_finite_f64(r.score.as_deref());
    r.claimed_score_text = prefer(r.claimed_score_exact.as_deref(), r.claimed_score.as_deref());
    r.objective_values = extract_objective_values(r.objective_scores.as_ref());
    r.submitted_rev = r.submission_commit_sha.clone();
    r.evaluated_rev = r.evaluated_commit_sha.clone();
    r.promoted_rev = r.promoted_source_ref.clone();
    r.details = detail_lines([
        (r.solver_account_id.map(|u| format!("Solver ID · {}", u.hyphenated())), true),
        (r.claimed_score_text.as_ref().map(|s| format!("Claimed · {s}")), false),
        (r.rejection_reason.clone(), false),
        (r.promotion_reason.clone(), false),
        (r.evaluation_id.map(|u| format!("Evaluation · {}", u.hyphenated())), true),
        (r.submission_commit_sha.as_ref().map(|s| format!("Submitted revision · {s}")), true),
        (r.evaluated_commit_sha.as_ref().map(|s| format!("Evaluated revision · {s}")), true),
        (r.promoted_source_ref.as_ref().map(|s| format!("Promoted revision · {s}")), true),
    ]);
}

pub fn decode_catalog_bytes(bytes: &[u8]) -> Result<Vec<YukonTrack>, YukonError> {
    #[derive(Deserialize)]
    struct Wire { benchmarks: Vec<YukonTrack> }
    let wire: Wire = serde_json::from_slice(bytes)
        .map_err(|_| bad_data("Yukon returned incomplete or mismatched data. Retry to update the saved view."))?;
    let (mut seen, mut tracks) = (HashSet::new(), Vec::with_capacity(wire.benchmarks.len()));
    for mut row in wire.benchmarks {
        if row.hidden != Some(false) || row.deleted_at.is_some() || row.status == "deleted" { continue; }
        if !seen.insert(row.id) { return Err(bad_data("Yukon returned duplicate tracks.")); }
        enrich_track(&mut row);
        tracks.push(row);
    }
    tracks.sort_by(|a, b| {
        matches!(b.pilot.as_deref(), Some("arm" | "x86"))
            .cmp(&matches!(a.pilot.as_deref(), Some("arm" | "x86")))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(tracks)
}

pub fn decode_history_bytes(bytes: &[u8], expected_track: Uuid) -> Result<Vec<YukonReceipt>, YukonError> {
    #[derive(Deserialize)]
    struct Wire { submissions: Vec<YukonReceipt> }
    let msg = "Yukon returned incomplete or mismatched data. Retry to update the saved view.";
    let wire: Wire = serde_json::from_slice(bytes).map_err(|_| bad_data(msg))?;
    let (mut seen, mut rows) = (HashSet::new(), Vec::with_capacity(wire.submissions.len()));
    for mut row in wire.submissions {
        if row.benchmark_id != expected_track || !seen.insert(row.id) { return Err(bad_data(msg)); }
        enrich_receipt(&mut row);
        rows.push(row);
    }
    rows.sort_by(|a, b| b.created_at.as_deref().unwrap_or("").cmp(a.created_at.as_deref().unwrap_or("")).then_with(|| a.id.cmp(&b.id)));
    Ok(rows)
}

pub fn verify_guidance_bytes(bytes: &[u8]) -> Result<String, YukonError> {
    let err = || YukonError::new("yukon_checksum_mismatch", "Guidance checksum or size did not match this Cloak build. Installation cancelled.");
    if bytes.len() != GUIDANCE_EXACT_BYTES || hex::encode(Sha256::digest(bytes)) != GUIDANCE_PINNED_SHA256 {
        return Err(err());
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| err())
}

fn parse_plain_decimal(raw: &str) -> Option<(bool, &str, &str)> {
    if raw.is_empty() || raw.len() > 1024 { return None; }
    let (neg, body) = match raw.strip_prefix('-') { Some(r) if !r.is_empty() => (true, r), Some(_) => return None, None => (false, raw) };
    let (i, f) = match body.split_once('.') { Some((i, f)) if !i.is_empty() && !f.is_empty() => (i, f), Some(_) => return None, None => (body, "") };
    if !i.bytes().all(|b| b.is_ascii_digit()) || !f.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let (ip, fp) = (i.trim_start_matches('0'), f.trim_end_matches('0'));
    Some((neg && !(ip.is_empty() && fp.is_empty()), ip, fp))
}

fn cmp_plain_decimal(a: (bool, &str, &str), b: (bool, &str, &str)) -> Ordering {
    match (a.0, b.0) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.1.len().cmp(&b.1.len()).then_with(|| a.1.cmp(b.1)).then_with(|| a.2.cmp(b.2)),
        (true, true) => b.1.len().cmp(&a.1.len()).then_with(|| b.1.cmp(a.1)).then_with(|| b.2.cmp(a.2)),
    }
}

fn is_promoted(status: Option<&str>) -> bool { status.is_some_and(|s| s.eq_ignore_ascii_case("promoted")) }

fn solver_label(r: &YukonReceipt) -> String {
    if r.solver.is_empty() { "Unknown solver".into() } else { r.solver.clone() }
}

fn build_pareto_points(track_id: Uuid, eval_id: Uuid, dirs: &str, submissions: &[YukonReceipt]) -> Vec<YukonParetoPoint> {
    let b = dirs.as_bytes();
    if b.len() < 2 || !matches!(b[0], b'+' | b'-') || !matches!(b[1], b'+' | b'-') { return Vec::new(); }
    let (max_x, max_y) = (b[0] == b'+', b[1] == b'+');
    let mut pts: Vec<YukonParetoPoint> = submissions.iter()
        .filter(|r| r.benchmark_id == track_id && r.evaluation_id == Some(eval_id) && r.status.as_deref() == Some("accepted"))
        .filter_map(|r| Some(YukonParetoPoint {
            id: r.id, solver: solver_label(r), x: *r.objective_values.first()?, y: *r.objective_values.get(1)?,
            on_frontier: false, promoted: is_promoted(r.promotion_status.as_deref()),
        })).collect();
    for i in 0..pts.len() {
        let (ix, iy) = (pts[i].x, pts[i].y);
        pts[i].on_frontier = !pts.iter().enumerate().any(|(j, o)| i != j
            && (if max_x { o.x >= ix } else { o.x <= ix }) && (if max_y { o.y >= iy } else { o.y <= iy })
            && ((if max_x { o.x > ix } else { o.x < ix }) || (if max_y { o.y > iy } else { o.y < iy })));
    }
    pts.sort_by(|a, b| b.on_frontier.cmp(&a.on_frontier).then_with(|| a.x.total_cmp(&b.x)).then_with(|| a.id.cmp(&b.id)));
    pts.truncate(MAX_PLOT_POINTS);
    pts
}

fn build_frontier_points(mut ordered: Vec<(&YukonReceipt, (bool, &str, &str), &str)>, higher_wins: bool) -> Vec<YukonFrontierPoint> {
    ordered.sort_by(|a, b| {
        a.0.created_at.as_deref().unwrap_or("")
            .cmp(b.0.created_at.as_deref().unwrap_or(""))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    let (mut best, mut all) = (None, Vec::with_capacity(ordered.len()));
    for (row, dec, raw_text) in ordered {
        let Some(score_value) = parse_finite_f64(Some(raw_text)) else { continue };
        let is_record = best.is_none_or(|prev| {
            let ord = cmp_plain_decimal(dec, prev);
            if higher_wins { ord == Ordering::Greater } else { ord == Ordering::Less }
        });
        if is_record { best = Some(dec); }
        all.push(YukonFrontierPoint {
            id: row.id, solver: solver_label(row), created_at: row.created_at.clone(),
            score_text: raw_text.to_owned(), score_value, is_record, promoted: is_promoted(row.promotion_status.as_deref()),
        });
    }
    if all.len() <= MAX_PLOT_POINTS { return all; }
    let (last_idx, stride) = (all.len() - 1, (all.len() / MAX_PLOT_POINTS).max(2));
    let sampled: Vec<_> = all.into_iter().enumerate()
        .filter(|(idx, pt)| pt.is_record || pt.promoted || *idx == 0 || *idx == last_idx || *idx % stride == 0)
        .map(|(_, pt)| pt).collect();
    if sampled.len() <= MAX_PLOT_POINTS { return sampled; }
    sampled.into_iter().filter(|p| p.is_record || p.promoted).take(MAX_PLOT_POINTS).collect()
}

/// Arbitrary-precision signed plain-decimal scalar leaderboard, frontier progression,
/// and 2D Pareto analysis; fails closed on exact/numeric score conflicts.
pub fn rank_leaderboard(track_id: Uuid, key: &str, submissions: &[YukonReceipt]) -> YukonLeaderboard {
    let mk = |ids, reason: Option<&str>, frontier, pareto_points| YukonLeaderboard {
        leader_ids: ids, unranked_reason: reason.map(Into::into), eval_key: key.to_owned(), frontier, pareto_points,
    };
    let mut parts = key.splitn(3, ':');
    let eval_id = parts.next().and_then(|s| Uuid::parse_str(s).ok());
    let (mode, direction) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let Some(eval_id) = eval_id else {
        return mk(vec![], Some("Current evaluation unknown. Public results remain unranked."), vec![], vec![]);
    };
    let pareto = if mode == "pareto" { build_pareto_points(track_id, eval_id, direction, submissions) } else { vec![] };
    let higher_wins = match (mode, direction) {
        ("scalar", "+") => true,
        ("scalar", "-") => false,
        _ => return mk(vec![], Some("No comparable scalar ranking for this track. Check Yukon for official standings."), vec![], pareto),
    };
    let (mut best, mut frontier_entries): (HashMap<Uuid, ((bool, &str, &str), Uuid)>, Vec<_>) = (HashMap::new(), Vec::new());
    for row in submissions {
        if row.benchmark_id != track_id || row.evaluation_id != Some(eval_id) || row.status.as_deref() != Some("accepted") { continue; }
        let Some(solver) = row.solver_account_id else { continue };
        let (exact, numeric) = (row.official_score_exact.as_deref(), row.official_score.as_deref());
        let (Some(primary), secondary) = (exact.or(numeric), exact.and(numeric)) else { continue };
        let Some(parsed) = parse_plain_decimal(primary) else {
            return mk(vec![], Some("Official scores use an unsupported format. Public history remains unranked."), vec![], vec![]);
        };
        if let Some(other) = secondary {
            let Some(other_p) = parse_plain_decimal(other) else {
                return mk(vec![], Some("Official scores use an unsupported format. Public history remains unranked."), vec![], vec![]);
            };
            if cmp_plain_decimal(parsed, other_p) != Ordering::Equal {
                return mk(vec![], Some("Official score fields disagreed. Public history remains unranked."), vec![], vec![]);
            }
        }
        frontier_entries.push((row, parsed, primary));
        let replace = match best.get(&solver) {
            None => true,
            Some((prev, prev_id)) => {
                let ord = cmp_plain_decimal(parsed, *prev);
                (if higher_wins { ord == Ordering::Greater } else { ord == Ordering::Less })
                    || (ord == Ordering::Equal && row.id < *prev_id)
            }
        };
        if replace { best.insert(solver, (parsed, row.id)); }
    }
    if best.is_empty() {
        return mk(vec![], Some("No comparable accepted scores. Check Yukon for official rankings and multi-objective results."), vec![], vec![]);
    }
    let frontier = build_frontier_points(frontier_entries, higher_wins);
    let mut ranked: Vec<_> = best.into_values().collect();
    ranked.sort_by(|(av, ai), (bv, bi)| {
        (if higher_wins { cmp_plain_decimal(*bv, *av) } else { cmp_plain_decimal(*av, *bv) }).then_with(|| ai.cmp(bi))
    });
    mk(ranked.into_iter().take(10).map(|(_, id)| id).collect(), None, frontier, vec![])
}

/// Pure offline Privacy Shield scan for editable scope files and submission/discussion drafts.
/// Never retains raw secret values and never performs network I/O.
pub fn preflight_scan(req: YukonPreflightRequest) -> Result<YukonPreflightReply, YukonError> {
    let total_bytes: usize = req.files.iter().map(|f| f.content.len()).sum::<usize>()
        .saturating_add(req.notes.as_ref().map_or(0, String::len));
    if total_bytes > PREFLIGHT_MAX_BYTES {
        return Err(YukonError::new("yukon_oversized", "Pre-flight scan input exceeded the 16 MiB safety limit."));
    }
    let mut findings = Vec::new();
    for file in &req.files {
        if findings.len() >= MAX_PREFLIGHT_FINDINGS { break; }
        let whole = PrivacyShield::detect_secrets(&file.content);
        if whole.is_empty() { continue; }
        let mut matched_kinds = HashSet::new();
        for (idx, line) in file.content.lines().enumerate() {
            for hit in PrivacyShield::detect_secrets(line) {
                matched_kinds.insert(hit.kind.clone());
                findings.push(YukonPreflightFinding { path: file.path.clone(), line: idx + 1, kind: hit.kind });
                if findings.len() >= MAX_PREFLIGHT_FINDINGS { break; }
            }
            if findings.len() >= MAX_PREFLIGHT_FINDINGS { break; }
        }
        for hit in whole {
            if findings.len() >= MAX_PREFLIGHT_FINDINGS { break; }
            if !matched_kinds.contains(&hit.kind) {
                let pem_line = file.content.lines().position(|l| l.contains("PRIVATE KEY")).map_or(1, |i| i + 1);
                findings.push(YukonPreflightFinding { path: file.path.clone(), line: pem_line, kind: hit.kind });
            }
        }
    }
    let (scrubbed_notes, scrubbed_count) = match req.notes {
        Some(notes) => {
            let res = ScrubEngine::scrub_text(&notes, true, &req.private_terms);
            (Some(res.scrubbed), res.secret_count + res.entity_count)
        }
        None => (None, 0),
    };
    Ok(YukonPreflightReply { findings, scrubbed_notes, scrubbed_count })
}

/// Strict allowlist for opening external Yukon, Regents guidance, or GitHub repository links in the user's browser.
pub fn valid_external_url(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 512 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) { return false; }
    let Ok(url) = reqwest::Url::parse(raw) else { return false };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some()
        || url.query().is_some() || url.fragment().is_some()
    {
        return false;
    }
    match url.host_str() {
        Some("www.yukon.org" | "yukon.org") => true,
        Some("regents.sh") => url.path().starts_with("/keyfleet/"),
        Some("github.com") => url.path_segments().is_some_and(|s| s.filter(|p| !p.is_empty()).count() >= 2),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonCheckoutEntry {
    pub id: String,
    pub digest: String,
    pub bytes: usize,
    pub binary: bool,
    pub executable: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct YukonCheckoutInspectRequest {
    pub root_dir: PathBuf,
    #[serde(default)] pub arm: Option<bool>,
    #[serde(default)] pub editable_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonCheckoutInspectReply {
    pub inspected_at: String,
    pub scope_label: String,
    pub manifest_sha256: Option<String>,
    pub manifest_verified: bool,
    pub total_bytes: usize,
    pub files: Vec<YukonCheckoutEntry>,
    pub preflight_findings: Vec<YukonPreflightFinding>,
}

fn is_reparse_or_symlink(meta: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    { meta.file_type().is_symlink() || (cap_std::fs::MetadataExt::file_attributes(meta) & 0x400 != 0) }
    #[cfg(not(windows))]
    { meta.file_type().is_symlink() }
}

fn read_regular_file_in_dir(dir: &cap_std::fs::Dir, name: &str, limit: usize) -> Result<(Vec<u8>, Option<bool>), YukonError> {
    let err = || YukonError::new("yukon_inspect_failed", "Checkout contains unsupported links, hidden metadata, or unreadable files.");
    let lmeta = dir.symlink_metadata(name).map_err(|_| err())?;
    if is_reparse_or_symlink(&lmeta) || !lmeta.is_file() { return Err(err()); }
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    { use cap_std::fs::OpenOptionsExt; opts.custom_flags(libc::O_NOFOLLOW); }
    #[cfg(windows)]
    { use cap_std::fs::OpenOptionsExt; opts.custom_flags(0x0020_0000); }
    let std_file = dir.open_with(name, &opts).map_err(|_| err())?.into_std();
    let meta = std_file.metadata().map_err(|_| err())?;
    if !meta.is_file() { return Err(err()); }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err(err()); }
    }
    if meta.len() > limit as u64 {
        return Err(YukonError::new("yukon_oversized", "Checkout exceeded the 16 MiB safety limit."));
    }
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.nlink() != 1 { return Err(err()); }
        Some(meta.permissions().mode() & 0o111 != 0)
    };
    #[cfg(not(unix))]
    let executable = None;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(limit));
    std_file.take((limit as u64).saturating_add(1)).read_to_end(&mut buf).map_err(|_| err())?;
    if buf.len() > limit { return Err(YukonError::new("yukon_oversized", "Checkout exceeded the 16 MiB safety limit.")); }
    Ok((buf, executable))
}

fn open_subdir_no_symlink(parent: &cap_std::fs::Dir, name: &str, not_found_msg: Option<&str>) -> Result<cap_std::fs::Dir, YukonError> {
    let err = || YukonError::new(
        "yukon_inspect_failed",
        not_found_msg.unwrap_or("Checkout contains symlinks, hidden metadata, or unsupported entries."),
    );
    let meta = parent.symlink_metadata(name).map_err(|_| err())?;
    if is_reparse_or_symlink(&meta) || !meta.is_dir() { return Err(err()); }
    parent.open_dir(name).map_err(|_| err())
}

fn validate_relative_scope_path(raw: &str) -> Result<PathBuf, YukonError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 240 || trimmed.chars().any(char::is_control) {
        return Err(YukonError::new("yukon_invalid_scope", "Editable path is empty or contains invalid characters."));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or_else(|| YukonError::new("yukon_invalid_scope", "Non-UTF-8 editable path."))?;
                let lower = s.to_ascii_lowercase();
                if lower.starts_with(".env") || lower == ".git" {
                    return Err(YukonError::new("yukon_invalid_scope", "Environment files and .git metadata are blocked."));
                }
                clean.push(seg);
            }
            _ => return Err(YukonError::new("yukon_invalid_scope", "Editable paths must stay strictly relative inside the checkout.")),
        }
    }
    if clean.as_os_str().is_empty() { return Err(YukonError::new("yukon_invalid_scope", "Editable path cannot be empty.")); }
    Ok(clean)
}

fn is_blocked_checkout_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".env") || matches!(lower.as_str(), ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube")
        || name.chars().any(char::is_control)
}

struct CheckoutWalk {
    remaining: usize,
    entries: usize,
    seen_ids: HashSet<String>,
    files: Vec<YukonCheckoutEntry>,
    scan_inputs: Vec<YukonPreflightFile>,
}

impl CheckoutWalk {
    fn visit(&mut self, parent: &cap_std::fs::Dir, rel_prefix: &str, name: &str) -> Result<(), YukonError> {
        let err = || YukonError::new("yukon_inspect_failed", "Checkout contains symlinks, hidden metadata, or unsupported entries.");
        if is_blocked_checkout_name(name) { return Err(err()); }
        let meta = parent.symlink_metadata(name).map_err(|_| err())?;
        if is_reparse_or_symlink(&meta) { return Err(err()); }
        self.entries += 1;
        if self.entries > CHECKOUT_MAX_ENTRIES {
            return Err(YukonError::new("yukon_oversized", "Checkout exceeded the 4,096-entry safety limit."));
        }
        let rel_id = if rel_prefix.is_empty() { name.to_owned() } else { format!("{rel_prefix}/{name}") };
        if meta.is_dir() {
            let sub = open_subdir_no_symlink(parent, name, None)?;
            let mut names = Vec::new();
            for item in sub.entries().map_err(|_| err())? {
                names.push(item.map_err(|_| err())?.file_name().into_string().map_err(|_| err())?);
            }
            names.sort();
            for cname in names { self.visit(&sub, &rel_id, &cname)?; }
            return Ok(());
        }
        if !meta.is_file() { return Err(err()); }
        if !self.seen_ids.insert(rel_id.clone()) { return Ok(()); }
        let (data, executable) = read_regular_file_in_dir(parent, name, self.remaining)?;
        self.remaining = self.remaining.saturating_sub(data.len());
        let binary = data.contains(&0) || std::str::from_utf8(&data).is_err();
        if !binary && let Ok(text) = std::str::from_utf8(&data) {
            self.scan_inputs.push(YukonPreflightFile { path: rel_id.clone(), content: text.to_owned() });
        }
        self.files.push(YukonCheckoutEntry {
            id: rel_id, digest: hex::encode(Sha256::digest(&data)), bytes: data.len(), binary, executable,
        });
        Ok(())
    }
}

/// Hardened read-only cross-platform checkout inspector + offline `PrivacyShield` leak scan.
pub fn inspect_checkout(req: YukonCheckoutInspectRequest) -> Result<YukonCheckoutInspectReply, YukonError> {
    reject_symlink_path(&req.root_dir)
        .map_err(|_| YukonError::new("yukon_inspect_failed", "Checkout directory path contains a symlink or parent traversal."))?;
    let root_meta = fs::symlink_metadata(&req.root_dir)
        .map_err(|_| YukonError::new("yukon_inspect_failed", "Checkout directory does not exist."))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(YukonError::new("yukon_inspect_failed", "Checkout path must be a real directory."));
    }
    let root_handle = cap_std::fs::Dir::open_ambient_dir(&req.root_dir, cap_std::ambient_authority())
        .map_err(|_| YukonError::new("yukon_inspect_failed", "Checkout directory could not be opened."))?;
    let mut walk = CheckoutWalk {
        remaining: PREFLIGHT_MAX_BYTES, entries: 0, seen_ids: HashSet::new(), files: Vec::new(), scan_inputs: Vec::new(),
    };
    let (scope_label, manifest_sha256, manifest_verified) = if req.editable_paths.is_empty() {
        let is_arm = req.arm.ok_or_else(|| YukonError::new(
            "yukon_invalid_scope", "Provide either arm=true/false for labinius.fast or explicit editablePaths.",
        ))?;
        let (manifest_bytes, _) = read_regular_file_in_dir(&root_handle, "benchmark.json", 65_536)?;
        let hash = hex::encode(Sha256::digest(&manifest_bytes));
        if hash != LABINIUS_MANIFEST_SHA256 {
            return Err(YukonError::new("yukon_manifest_mismatch", "benchmark.json did not match the pinned labinius.fast manifest."));
        }
        let folder = if is_arm { "solution-arm" } else { "solution" };
        let fm = root_handle.symlink_metadata(folder)
            .map_err(|_| YukonError::new("yukon_inspect_failed", format!("Pinned folder '{folder}' not found.")))?;
        if is_reparse_or_symlink(&fm) || !fm.is_dir() {
            return Err(YukonError::new("yukon_inspect_failed", format!("Pinned '{folder}' must be a real directory.")));
        }
        walk.visit(&root_handle, "", folder)?;
        (folder.to_owned(), Some(hash), true)
    } else {
        if req.editable_paths.len() > 16 {
            return Err(YukonError::new("yukon_invalid_scope", "Too many editable paths (max 16)."));
        }
        let mut labels = Vec::new();
        for raw in &req.editable_paths {
            let rel = validate_relative_scope_path(raw)?;
            let segs: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let (leaf, parents) = segs.split_last()
                .ok_or_else(|| YukonError::new("yukon_invalid_scope", "Editable path cannot be empty."))?;
            let mut cur_dir = root_handle.try_clone()
                .map_err(|_| YukonError::new("yukon_inspect_failed", "Could not access checkout directory."))?;
            let mut prefix_parts = Vec::new();
            for seg in parents {
                let not_found = format!("Editable path not found: {}", rel.display());
                cur_dir = open_subdir_no_symlink(&cur_dir, seg, Some(&not_found))?;
                prefix_parts.push(seg.as_str());
            }
            labels.push(rel.to_string_lossy().replace('\\', "/"));
            walk.visit(&cur_dir, &prefix_parts.join("/"), leaf)?;
        }
        (labels.join(", "), None, false)
    };
    if walk.files.is_empty() {
        return Err(YukonError::new("yukon_inspect_failed", "No regular files found inside the selected editable scope."));
    }
    walk.files.sort_by(|a, b| a.id.cmp(&b.id));
    let total_bytes: usize = walk.files.iter().map(|f| f.bytes).sum();
    let preflight_findings = preflight_scan(YukonPreflightRequest {
        files: walk.scan_inputs, notes: None, private_terms: Vec::new(),
    })?.findings;
    Ok(YukonCheckoutInspectReply {
        inspected_at: now_rfc3339_secs(), scope_label, manifest_sha256, manifest_verified,
        total_bytes, files: walk.files, preflight_findings,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonLedgerEntry {
    pub id: Uuid,
    pub track_id: String,
    pub created_at: String,
    pub lens: String,
    pub hypothesis: String,
    #[serde(default)] pub target_file: String,
    #[serde(default)] pub baseline_ms: Option<f64>,
    #[serde(default)] pub trials_ms: Vec<f64>,
    pub status: String,
    #[serde(default)] pub notes: String,
    #[serde(default)] pub recorded_by: Option<String>,
}

impl YukonLedgerEntry {
    pub fn median_ms(&self) -> Option<f64> {
        let mut valid: Vec<f64> = self.trials_ms.iter().copied().filter(|v| v.is_finite() && *v > 0.0).collect();
        if valid.is_empty() { return None; }
        valid.sort_by(f64::total_cmp);
        let mid = valid.len() / 2;
        Some(if valid.len().is_multiple_of(2) { (valid[mid - 1] + valid[mid]) / 2.0 } else { valid[mid] })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YukonMcpLedger {
    #[serde(default)] pub entries: Vec<YukonLedgerEntry>,
}

pub fn shared_ledger_journal(data_dir: &Path) -> OwnerOnlyJournal<YukonMcpLedger> {
    OwnerOnlyJournal::new(data_dir.join("yukon").join("ledger.json"))
}

pub fn list_shared_ledger(data_dir: &Path, track_id: Option<&str>) -> Result<Vec<YukonLedgerEntry>, YukonError> {
    let ledger = shared_ledger_journal(data_dir).load_read_only()
        .map_err(|e| YukonError::new("yukon_ledger_error", e.to_string()))?;
    let filter = track_id.map(str::trim).filter(|s| !s.is_empty());
    Ok(ledger.entries.into_iter().filter(|e| filter.is_none_or(|t| e.track_id.eq_ignore_ascii_case(t))).collect())
}

const VALID_LENSES: &[&str] = &["profiler", "transfer", "systems", "contrarian"];
const VALID_STATUSES: &[&str] = &["planned", "running", "deadEnd", "win", "promoted"];
fn valid_lens(s: &str) -> Option<&'static str> { VALID_LENSES.iter().copied().find(|&v| v == s) }
fn valid_ledger_status(s: &str) -> Option<&'static str> { VALID_STATUSES.iter().copied().find(|&v| v == s) }

pub fn upsert_shared_ledger(data_dir: &Path, mut e: YukonLedgerEntry) -> Result<YukonLedgerEntry, YukonError> {
    e.track_id = clean_field(&e.track_id, 128);
    e.hypothesis = clean_field(&e.hypothesis, 240);
    if e.track_id.is_empty() || e.hypothesis.is_empty() {
        return Err(YukonError::new("invalid_params", "trackId and hypothesis are required."));
    }
    e.lens = valid_lens(&e.lens).unwrap_or("profiler").into();
    e.status = valid_ledger_status(&e.status).unwrap_or("planned").into();
    e.target_file = clean_field(&e.target_file, 160);
    e.notes = clean_field(&e.notes, 600);
    e.baseline_ms = e.baseline_ms.filter(|v| v.is_finite() && *v > 0.0);
    e.trials_ms = e.trials_ms.into_iter().filter(|v| v.is_finite() && *v > 0.0).take(20).collect();
    if e.created_at.trim().is_empty() { e.created_at = now_rfc3339_secs(); }
    e.recorded_by = e.recorded_by.map(|s| clean_field(&s, 80)).filter(|s| !s.is_empty());
    shared_ledger_journal(data_dir).mutate(|ledger| {
        if let Some(pos) = ledger.entries.iter().position(|x| x.id == e.id) {
            ledger.entries[pos] = e.clone();
        } else {
            ledger.entries.insert(0, e.clone());
            ledger.entries.truncate(200);
        }
        Ok(e)
    }).map_err(|err| YukonError::new("yukon_ledger_error", err.to_string()))
}

pub fn delete_shared_ledger(data_dir: &Path, entry_id: Uuid) -> Result<bool, YukonError> {
    shared_ledger_journal(data_dir).mutate(|ledger| {
        let before = ledger.entries.len();
        ledger.entries.retain(|e| e.id != entry_id);
        Ok(ledger.entries.len() < before)
    }).map_err(|e| YukonError::new("yukon_ledger_error", e.to_string()))
}

pub fn clear_shared_ledger(data_dir: &Path) -> Result<(), YukonError> {
    if !data_dir.join("yukon").join("ledger.json").exists() { return Ok(()); }
    shared_ledger_journal(data_dir).mutate(|l| { l.entries.clear(); Ok(()) })
        .map_err(|e| YukonError::new("yukon_ledger_error", e.to_string()))
}

fn build_yukon_action_graph(data_dir: &Path, eff_profile: SecurityProfile, offline: bool) -> (Value, Value) {
    use crate::yukon_ops::YukonOpPhase as Ph;
    let now = Utc::now();
    let ops = crate::yukon_ops::ops_journal(data_dir).load_read_only().unwrap_or_default().ops;
    let ledger_count = shared_ledger_journal(data_dir).load_read_only().unwrap_or_default().entries.len();
    let cnt = |f: fn(&crate::yukon_ops::YukonSubmissionOp, chrono::DateTime<Utc>) -> bool| {
        ops.iter().filter(|o| f(o, now)).count()
    };
    let (staged, pending) = (cnt(|o, _| o.phase == Ph::Staged), cnt(|o, _| o.phase == Ph::PendingOwnerApproval));
    let (approved, expired) = (cnt(|o, n| o.phase == Ph::Approved && !o.is_approval_expired(n)), cnt(|o, n| o.is_approval_expired(n)));
    let (reconciling, attention) = (
        cnt(|o, _| matches!(o.phase, Ph::Dispatched | Ph::CheckingSubmission)),
        cnt(|o, _| o.phase == Ph::NeedsAttention),
    );
    let step = |a: &str, s: &str, b: Option<&str>, r: &str| json!({ "action": a, "status": s, "blockerCode": b, "remediation": r });
    let online_blocker = if offline {
        Some(("offline_session", "Turn off Offline Session in Settings → General to read Yukon data or approve submissions."))
    } else if eff_profile != SecurityProfile::PrivateCloud {
        Some(("security_profile_blocked", "Switch Security Profile to All modes (PrivateCloud) in Settings → General."))
    } else { None };
    let browse = match online_blocker {
        Some((c, m)) => step("browse_public_catalog", "blocked", Some(c), m),
        None => step("browse_public_catalog", "ready", None, "Public challenges and leaderboards are readable (no account or funds)."),
    };
    let propose = if staged > 0 || expired > 0 {
        step("propose_submission", "ready", None, "Call cloak_yukon_propose_submission with model, harness, and checked publicNote.")
    } else {
        step("propose_submission", "blocked", Some("no_staged_candidate"), "Freeze a clean checkout with cloak_yukon_stage_candidate.")
    };
    let owner_approval = match (online_blocker, expired > 0, pending > 0) {
        (Some((c, m)), _, _) => step("owner_approval", "blocked", Some(c), m),
        (None, true, _) => step("owner_approval", "needs_owner", Some("approval_expired"), "Re-open expired approval in Submissions."),
        (None, false, true) => step("owner_approval", "needs_owner", Some("owner_review_required"), "Owner must confirm in Submissions."),
        _ => step("owner_approval", "blocked", Some("no_pending_proposal"), "Call cloak_yukon_propose_submission before owner review."),
    };
    let reconcile = if attention > 0 {
        step("reconcile_submission", "needs_owner", Some("needs_attention"), "Owner must reconcile on Yukon history without re-sending.")
    } else if reconciling > 0 {
        step("reconcile_submission", "needs_owner", Some("checking_submission"), "Refresh public results and reconcile in Submissions.")
    } else {
        step("reconcile_submission", "ready", None, "No ambiguous or in-flight submissions need recovery.")
    };
    let graph = Value::Array(vec![
        browse,
        step("inspect_local_checkout", "ready", None, "Inspect a workspace checkout inside home (offline; no account needed)."),
        step("preflight_scan", "ready", None, "Detect secrets in candidate text files and scrub drafts offline."),
        step("research_ledger", "ready", None, "Read or log hypotheses, unverified 5-trial timings, and dead ends."),
        step("stage_candidate", "ready", None, "Freeze a secret-free workspace checkout within the upload byte budget."),
        propose,
        owner_approval,
        reconcile,
        step("managed_cli_submit", "unavailable", Some("cli_contract_unverified"), "Disabled until trace capture is verified off."),
    ]);
    let summary = json!({
        "staged": staged, "pendingOwnerApproval": pending, "approved": approved, "approvedExpired": expired,
        "reconciling": reconciling, "needsAttention": attention, "ledgerEntries": ledger_count
    });
    (summary, graph)
}

pub const YUKON_MCP_READ_TOOLS: &[&str] = &[
    "cloak_yukon_describe", "cloak_yukon_preflight_scan", "cloak_yukon_inspect_checkout",
];
pub const YUKON_MCP_PROPOSE_TOOLS: &[&str] = &[
    "cloak_yukon_ledger", "cloak_yukon_stage_candidate", "cloak_yukon_propose_submission",
];

pub fn yukon_mcp_tool_definitions() -> Vec<Value> {
    const ACTIONS: &[&str] = &["list", "add_hypothesis", "record_trial", "set_status"];
    let mut defs = build_mcp_tools(&[
        S::strict(
            "cloak_yukon_describe",
            "Describe Cloak Yukon research posture, egress rules, supported checkout inspection modes, \
             and explicit Unknown telemetry disclosures (read-only; never runs the yukon CLI).",
            &[], &[],
        ),
        S::strict(
            "cloak_yukon_inspect_checkout",
            "Read-only hardened local checkout inventory (SHA-256, byte budget, offline Privacy Shield leak scan) \
             for pinned labinius.fast or explicit safe editablePaths. Never executes code or returns raw file contents.",
            &[P::str_plain("rootDir"), P::bool_plain("arm"), P::str_array("editablePaths", None)],
            &["rootDir"],
        ),
        S::strict(
            "cloak_yukon_ledger",
            "Read or update Cloak's local owner-only Yukon Research Ledger (hypotheses, unverified local 5-trial p50 timings, \
             and falsified dead ends). Secrets and prompt injections are blocked.",
            &[
                P::enum_str("action", ACTIONS, None), P::str_plain("trackId"), P::str_plain("entryId"),
                P::enum_str("lens", VALID_LENSES, None), P::str_plain("hypothesis"), P::str_plain("targetFile"),
                P::num("baselineMs"), P::num("trialMs"), P::enum_str("status", VALID_STATUSES, None), P::str_plain("notes"),
            ],
            &["action"],
        ),
        S::strict(
            "cloak_yukon_stage_candidate",
            "Freeze a verified, secret-free local checkout inside a user workspace as a staged Yukon candidate \
             (SHA-256 JCS digest; never executes code or publishes).",
            &[
                P::str_plain("rootDir"), P::str_plain("trackId"), P::str_plain("trackName"), P::str_plain("trackTitle"),
                P::str_plain("evaluationId"), P::str_plain("closesAt"), P::str_plain("baseRev"),
                P::int_min("maxSubmissionBytes", 1, None), P::bool_plain("arm"), P::str_array("editablePaths", None),
            ],
            &["rootDir", "trackId", "trackName"],
        ),
        S::strict(
            "cloak_yukon_propose_submission",
            "Attach explicit model/harness attribution and a Privacy Shield-checked public note to a staged Yukon \
             candidate for explicit human review (never approves or submits).",
            &[
                P::str_plain("opId"), P::str_plain("model"), P::str_plain("harness"), P::str_plain("publicNote"),
                P::str_array("reusedSubmissionIds", None), P::str_array("coauthors", None), P::str_array("disclosures", None),
            ],
            &["opId", "model", "harness"],
        ),
    ]);
    defs.insert(1, crate::app_platform::mcp_tool_def(
        "cloak_yukon_preflight_scan",
        "Run offline Cloak Privacy Shield secret detection on candidate text files and scrub submission/discussion \
         drafts (zero network, zero raw secrets returned).",
        json!({
            "files": { "type": "array", "items": { "type": "object", "properties": {
                "path": { "type": "string" }, "content": { "type": "string" }
            }, "required": ["path", "content"] } },
            "notes": { "type": "string" },
            "privateTerms": { "type": "array", "items": { "type": "string" } }
        }),
        &[], true,
    ));
    defs
}

fn guard_ledger_text(
    data_dir: &Path, raw: &str, max_chars: usize, private_terms: &[String], private_corpus: &[(String, String)],
) -> Result<String, McpErr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return Ok(String::new()); }
    let terms = crate::yukon_ops::load_effective_private_terms(data_dir, private_terms);
    let enriched = crate::taskmarket::collect_private_corpus_from_data_dir(data_dir, trimmed, private_corpus);
    let verdict = guard_untrusted_text(trimmed, DEFAULT_GUARD_MAX_BYTES, &terms, &enriched);
    if !verdict.allowed || !verdict.leak_scan.corpus_overlap_hits.is_empty() {
        return Err((400, "disclosure_guard_blocked",
            verdict.findings.first().cloned().unwrap_or_else(|| "Input blocked by Cloak Privacy Shield.".into())));
    }
    Ok(trimmed.chars().take(max_chars).collect())
}

fn has_denied_prefix_ci(rel: &Path, denied: &[&[&str]]) -> bool {
    let segs: Vec<String> = rel.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
        _ => None,
    }).collect();
    if segs.iter().any(|s| matches!(s.as_str(), ".ssh" | ".gnupg" | ".aws" | ".kube" | ".git") || s.starts_with(".env")) {
        return true;
    }
    denied.iter().any(|p| segs.len() >= p.len() && p.iter().enumerate().all(|(i, v)| segs[i] == *v))
}

fn confine_mcp_checkout_root(root_dir: &Path, editable_paths: &[String], data_dir: &Path, home_dir: &Path) -> Result<PathBuf, McpErr> {
    const DENIED_HOME_PREFIXES: &[&[&str]] = &[
        &[".ssh"], &[".gnupg"], &[".aws"], &[".kube"], &[".docker"], &[".npm"], &[".password-store"], &[".cloak"],
        &[".config", "gh"], &[".config", "gcloud"], &[".config", "regents-cloak"], &[".config", "cloak"],
        &[".local", "share", "keyrings"], &["library", "keychains"], &["library", "application support"],
        &["library", "cookies"], &["library", "preferences"], &["appdata"],
    ];
    let deny = |msg: &str| (403, "yukon_path_forbidden", msg.to_owned());
    let raw = root_dir.to_string_lossy();
    if raw.trim().is_empty() || !root_dir.is_absolute() || raw.chars().any(char::is_control) {
        return Err(deny("Checkout rootDir must be an absolute path inside a user workspace directory."));
    }
    reject_symlink_path(root_dir).map_err(|_| deny("Checkout rootDir cannot contain symlinks or parent traversal."))?;
    let meta = fs::symlink_metadata(root_dir)
        .map_err(|_| deny("Checkout rootDir does not exist or is outside permitted user workspaces."))?;
    if meta.file_type().is_symlink() || !meta.is_dir() { return Err(deny("Checkout rootDir must be a real directory.")); }
    let canon_root = fs::canonicalize(root_dir).map_err(|_| deny("Could not resolve checkout rootDir."))?;
    let canon_home = fs::canonicalize(home_dir).map_err(|_| deny("Could not resolve user home directory."))?;
    if !canon_root.starts_with(&canon_home) || canon_root == canon_home {
        return Err(deny("Checkout rootDir must be a workspace subdirectory inside the user's home directory."));
    }
    let canon_data = fs::canonicalize(data_dir).ok().or_else(|| {
        let (mut cur, mut tail) = (data_dir, Vec::new());
        while let Some(parent) = cur.parent() {
            if let Some(name) = cur.file_name() { tail.push(name.to_os_string()); }
            if let Ok(mut base) = fs::canonicalize(parent) {
                for seg in tail.into_iter().rev() { base.push(seg); }
                return Some(base);
            }
            cur = parent;
        }
        None
    });
    if let Some(cd) = canon_data && (canon_root.starts_with(&cd) || cd.starts_with(&canon_root)) {
        return Err(deny("Cloak application data directory is blocked from checkout inspection."));
    }
    let rel_home = canon_root.strip_prefix(&canon_home).map_err(|_| deny("Checkout rootDir escaped user home."))?;
    if has_denied_prefix_ci(rel_home, DENIED_HOME_PREFIXES) {
        return Err(deny("Sensitive credential, keychain, and system directories are blocked from checkout inspection."));
    }
    for ep in editable_paths {
        let rel = validate_relative_scope_path(ep).map_err(|e| (400, e.code(), e.to_string()))?;
        if has_denied_prefix_ci(&rel_home.join(&rel), DENIED_HOME_PREFIXES) {
            return Err(deny("Editable path targets a sensitive credential or system directory."));
        }
    }
    Ok(canon_root)
}

pub fn dispatch_yukon_mcp_tool(
    data_dir: &Path, home_dir: &Path, name: &str, args: &Value, ctx: &DomainMcpCallContext,
) -> Result<Value, McpErr> {
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let has_tor = mcp_has_tor(ctx);
    let a = McpArgs(args);
    match name {
        "cloak_yukon_describe" => {
            let egress = evaluate_egress_policy(
                eff_profile, ctx.offline_session_enforced, false, has_tor, EgressTransport::DirectPrivateCloudOnly,
            );
            let (live_summary, action_graph) = build_yukon_action_graph(data_dir, eff_profile, ctx.offline_session_enforced);
            Ok(json!({
                "domain": "yukon", "postureSupport": "privateCloudOnly", "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced, "torAvailable": has_tor,
                "egress": egress, "apiBase": DEFAULT_API_BASE,
                "requirements": {
                    "yukonAccountRequiredForBrowseOrPreflight": false, "walletOrFundsRequiredForBrowseOrPreflight": false,
                    "localInferenceWorksOffline": true, "cliSetupUrl": "https://www.yukon.org/"
                },
                "liveSummary": live_summary, "actionGraph": action_graph,
                "disclosures": {
                    "traceCapture": "Unknown", "cliTelemetry": "Unknown", "actualSolverModel": "Unknown",
                    "cliInvocation": "Cloak never invokes the yukon CLI, never auto-executes coding agents, \
                                      never submits code, and never spends funds automatically.",
                    "localTimings": "All local timings are unverified development estimates separate from official Yukon evaluations."
                }
            }))
        }
        "cloak_yukon_preflight_scan" => {
            let req: YukonPreflightRequest = a.deserialize("preflight parameters")?;
            mcp_to_json(preflight_scan(req).map_err(|e| (400, e.code(), e.to_string()))?)
        }
        "cloak_yukon_inspect_checkout" => {
            let mut req: YukonCheckoutInspectRequest = a.deserialize("checkout inspect parameters")?;
            req.root_dir = confine_mcp_checkout_root(&req.root_dir, &req.editable_paths, data_dir, home_dir)?;
            mcp_to_json(inspect_checkout(req).map_err(|e| (400, e.code(), e.to_string()))?)
        }
        "cloak_yukon_stage_candidate" => {
            let track_id = a.req_uuid("trackId")?;
            let editable_paths = a.str_vec("editablePaths");
            let root = Path::new(a.opt_str_raw("rootDir").unwrap_or(""));
            let confined = confine_mcp_checkout_root(root, &editable_paths, data_dir, home_dir)?;
            let inspection = inspect_checkout(YukonCheckoutInspectRequest {
                root_dir: confined, arm: a.opt_bool("arm"), editable_paths,
            }).map_err(|e| (400, e.code(), e.to_string()))?;
            let op = crate::yukon_ops::stage_candidate(data_dir, crate::yukon_ops::YukonStageCandidateInput {
                track_id, track_name: a.opt_str_raw("trackName").unwrap_or("").to_owned(),
                track_title: a.opt_str_raw("trackTitle").map(ToOwned::to_owned),
                evaluation_id: a.opt_uuid("evaluationId"),
                closes_at: a.opt_str_raw("closesAt").map(ToOwned::to_owned),
                base_rev: a.opt_str_raw("baseRev").map(ToOwned::to_owned),
                max_submission_bytes: a.opt_u64("maxSubmissionBytes").map(|n| n as usize),
                inspection,
            }, ctx.caller_label.clone())
                .map_err(|e| (if e.code() == "secret_detected" { 403 } else { 400 }, e.code(), e.to_string()))?;
            Ok(json!({
                "opId": op.op_id, "phase": op.phase, "candidateSha256": op.candidate_sha256,
                "scopeLabel": op.scope_label, "fileCount": op.files.len(), "totalBytes": op.total_bytes,
                "manifestVerified": op.manifest_verified, "reviewRequired": true, "canPublishDirectly": false
            }))
        }
        "cloak_yukon_propose_submission" => {
            let input: crate::yukon_ops::YukonProposeSubmissionInput = a.deserialize("proposal parameters")?;
            let op = crate::yukon_ops::propose_submission(
                data_dir, input, &ctx.private_terms, &ctx.private_corpus, ctx.caller_label.clone(),
            )
                .map_err(|e| (if e.code() == "disclosure_guard_blocked" { 403 } else { 400 }, e.code(), e.to_string()))?;
            Ok(json!({
                "opId": op.op_id, "phase": op.phase, "candidateSha256": op.candidate_sha256,
                "model": op.model, "harness": op.harness, "reviewRequired": true, "canPublishDirectly": false
            }))
        }
        "cloak_yukon_ledger" => {
            let guard = |k: &str, max: usize| {
                guard_ledger_text(data_dir, a.opt_str_raw(k).unwrap_or(""), max, &ctx.private_terms, &ctx.private_corpus)
            };
            let journal = shared_ledger_journal(data_dir);
            let mutate_entry = |entry_id: Uuid, f: Box<dyn FnOnce(&mut YukonLedgerEntry)>| {
                journal.mutate(|ledger| {
                    let item = ledger.entries.iter_mut().find(|e| e.id == entry_id)
                        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Ledger entry not found."))?;
                    f(item);
                    Ok(item.clone())
                }).map_err(|e| (if e.kind() == std::io::ErrorKind::NotFound { 404 } else { 500 }, "yukon_ledger_error", e.to_string()))
            };
            match a.opt_str_raw("action").unwrap_or("") {
                "list" => {
                    let entries = list_shared_ledger(data_dir, a.opt_str_raw("trackId")).map_err(|e| (500, e.code(), e.to_string()))?;
                    let sf = a.opt_str("status");
                    let items: Vec<Value> = entries.iter().filter(|e| sf.is_none_or(|s| e.status == s)).map(|e| json!({
                        "id": e.id, "trackId": e.track_id, "createdAt": e.created_at, "lens": e.lens,
                        "hypothesis": e.hypothesis, "targetFile": e.target_file, "baselineMs": e.baseline_ms,
                        "trialsMs": e.trials_ms, "medianMs": e.median_ms(), "status": e.status,
                        "notes": e.notes, "recordedBy": e.recorded_by, "unverifiedLocalEstimate": true
                    })).collect();
                    Ok(json!({ "count": items.len(), "entries": items }))
                }
                "add_hypothesis" => {
                    let (track_id, hypothesis) = (guard("trackId", 128)?, guard("hypothesis", 240)?);
                    if track_id.is_empty() || hypothesis.is_empty() {
                        return Err((400, "invalid_params", "trackId and hypothesis are required.".into()));
                    }
                    let lens = valid_lens(a.opt_str_raw("lens").unwrap_or("profiler"))
                        .ok_or_else(|| (400, "invalid_params", "Unsupported lens.".into()))?.to_owned();
                    let (target_file, notes) = (guard("targetFile", 160)?, guard("notes", 600)?);
                    let entry = YukonLedgerEntry {
                        id: Uuid::new_v4(), track_id, created_at: now_rfc3339_secs(), lens, hypothesis, target_file,
                        baseline_ms: a.opt_f64_pos("baselineMs"), trials_ms: Vec::new(), status: "planned".into(),
                        notes, recorded_by: ctx.caller_label.clone(),
                    };
                    let created = upsert_shared_ledger(data_dir, entry).map_err(|e| (500, e.code(), e.to_string()))?;
                    Ok(json!({ "entry": created, "unverifiedLocalEstimate": true }))
                }
                "record_trial" => {
                    let entry_id = a.req_uuid("entryId")?;
                    let trial = a.opt_f64_pos("trialMs")
                        .ok_or_else(|| (400, "invalid_params", "Positive finite trialMs is required.".into()))?;
                    let updated = mutate_entry(entry_id, Box::new(move |item| {
                        if item.trials_ms.len() >= 20 { item.trials_ms.remove(0); }
                        item.trials_ms.push(trial);
                    }))?;
                    Ok(json!({ "entry": updated, "medianMs": updated.median_ms(), "unverifiedLocalEstimate": true }))
                }
                "set_status" => {
                    let entry_id = a.req_uuid("entryId")?;
                    let status = valid_ledger_status(a.opt_str_raw("status").unwrap_or(""))
                        .ok_or_else(|| (400, "invalid_params", "Valid status is required.".into()))?.to_owned();
                    let notes = a.opt_str_raw("notes").map(|_| guard("notes", 600)).transpose()?;
                    let updated = mutate_entry(entry_id, Box::new(move |item| {
                        item.status = status;
                        if let Some(n) = notes { item.notes = n; }
                    }))?;
                    Ok(json!({ "entry": updated }))
                }
                _ => Err((400, "invalid_params", "action must be one of list, add_hypothesis, record_trial, set_status.".into())),
            }
        }
        _ => Err((404, "unknown_tool", format!("Unknown Yukon MCP tool '{name}'."))),
    }
}

pub async fn run(
    profile: SecurityProfile, offline: bool, via_tor: bool, tor_socks_proxy: Option<&str>, request: YukonRequest,
) -> Result<YukonReply, YukonError> {
    run_with_base(DEFAULT_API_BASE, DEFAULT_GUIDANCE_URL, profile, offline, via_tor, tor_socks_proxy, request).await
}

pub async fn run_with_base(
    api_base: &str, guidance_url: &str, profile: SecurityProfile, offline: bool,
    via_tor: bool, tor_socks_proxy: Option<&str>, request: YukonRequest,
) -> Result<YukonReply, YukonError> {
    if let YukonRequest::Cancel { request_id } = request {
        cancel_request(&request_id);
        return Ok(YukonReply::Cancelled);
    }
    if offline { return Err(YukonError::new("yukon_policy_blocked", "Offline Session is on. Yukon reads are paused.")); }
    if profile != SecurityProfile::PrivateCloud {
        return Err(YukonError::new("yukon_policy_blocked", "Public Yukon reads require All modes in Settings → General → Connections."));
    }
    let base = api_base.trim_end_matches('/');
    let (request_id, url, accept, limit) = match &request {
        YukonRequest::Catalog { request_id } => (request_id.as_deref(), format!("{base}/api/benchmarks"), "application/json", CATALOG_MAX_BYTES),
        YukonRequest::History { track_id, request_id, .. } => (
            request_id.as_deref(), format!("{base}/api/benchmarks/{}/submissions", track_id.hyphenated()), "application/json", HISTORY_MAX_BYTES,
        ),
        YukonRequest::Guidance { request_id } => (request_id.as_deref(), guidance_url.to_owned(), "text/markdown", GUIDANCE_EXACT_BYTES),
        YukonRequest::Cancel { .. } => unreachable!(),
    };
    let (mut rx, _guard) = match IN_FLIGHT.register(request_id, "canceled", "in_progress") {
        Ok(pair) => pair,
        Err("canceled") => return Ok(YukonReply::Cancelled),
        Err(_) => return Err(YukonError::new("yukon_in_progress", "Request already in progress.")),
    };
    let tor_msg = "Start Tor to read public Yukon data, or turn off Tor for cloud connections.";
    validate_tor_socks_proxy(via_tor, tor_socks_proxy, tor_msg).map_err(|m| YukonError::new("yukon_needs_tor", m))?;
    let unreach = || YukonError::new("yukon_unreachable", "Couldn’t reach Yukon. Check your connection and retry.");
    let tor = TorSocksResolver::new(tor_socks_proxy.map(ToOwned::to_owned));
    let client = tor.build_http_client(
        via_tor, Duration::from_secs(60), None, tor_msg, |m| YukonError::new("yukon_needs_tor", m), |_| unreach(),
    )?;
    let fetch_fut = async {
        let mut resp = client.get(&url).header("Accept", accept).send().await.map_err(|_| unreach())?;
        let status = resp.status().as_u16();
        if status == 429 || (status == 503 && work_http::retry_after_seconds(resp.headers()).is_some()) {
            let secs = work_http::retry_after_seconds(resp.headers()).unwrap_or(60);
            return Ok(YukonReply::RateLimited {
                retry_after_secs: secs, message: work_http::rate_limit_message(resp.headers(), "retrying Yukon"),
            });
        }
        if status != 200 { return Err(YukonError::new("yukon_http_status", format!("Yukon returned HTTP {status}."))); }
        let bytes = IntegrationHttp::read_bounded(&mut resp, limit).await.map_err(|e| match e {
            BoundedHttpError::Oversized => YukonError::new(
                "yukon_oversized", "Yukon’s response exceeded Cloak’s safety size limit. Previous saved data is unchanged.",
            ),
            BoundedHttpError::Transport => unreach(),
        })?;
        let fetched_at = now_rfc3339_secs();
        match request {
            YukonRequest::Catalog { .. } => Ok(YukonReply::Catalog { tracks: decode_catalog_bytes(&bytes)?, fetched_at }),
            YukonRequest::History { track_id, eval_key, .. } => {
                let submissions = decode_history_bytes(&bytes, track_id)?;
                let leaderboard = rank_leaderboard(track_id, &eval_key, &submissions);
                Ok(YukonReply::History { track_id, submissions, leaderboard, fetched_at })
            }
            YukonRequest::Guidance { .. } => Ok(YukonReply::Guidance { content: verify_guidance_bytes(&bytes)? }),
            YukonRequest::Cancel { .. } => unreachable!(),
        }
    };
    tokio::select! {
        biased;
        _ = &mut rx => Ok(YukonReply::Cancelled),
        res = fetch_fut => res,
    }
}
