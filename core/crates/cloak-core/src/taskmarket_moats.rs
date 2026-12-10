//! Wave 2 Requester & Privacy Moats:
//! - Pillar 2A: Clean-Room Abstraction Compiler (deterministic longest-match aliasing, safe comment
//!   stripping, vault-sealed local alias dictionary, inverse de-abstraction + drift-guarded
//!   `StagedWorkspaceSession` re-integration).
//! - Pillar 2B: Private Local Holdout Verifier (vault-sealed zero-shell local holdout DSL never
//!   uploaded to Taskmarket, auto-graded inside quarantined submission review).

use crate::local_models_workflows::{
    StagedDiffManifest, StagedWorkspaceSession, apply_staged_diff, build_staged_diff_manifest,
    create_staged_workspace,
};
use crate::private_inbox::is_refused_secret_file;
use crate::storage;
use crate::taskmarket::{
    ArtifactLeakScan, BriefSafetyReport, CheckStatus, TaskCheckSpec, TaskmarketError,
    UNTRUSTED_SUBMISSION_WARNING, collect_private_corpus_from_data_dir, run_narrow_checks,
    scan_for_disclosure, scan_submission_bytes_for_safety, sha256_hex_bytes,
};
use crate::taskmarket_tempo::{parse_csv_row, with_taskmarket_lock};
use chrono::{DateTime, Utc};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const CLEAN_ROOM_HONEST_BOUNDARY: &str = "Clean-Room Abstraction hides domain names, symbols, and comments on self-contained subtasks. It cannot hide inherently unique mathematical or algorithmic structure that identifies an invention on its own. Review carefully before posting publicly.";
pub const HOLDOUT_EXECUTION_BOUNDARY: &str = "Local in-process deterministic evaluator (zero shell execution, zero network egress; SandboxedCommand fails closed).";
const CLEAN_ROOM_AAD: &[u8] = b"cloak-taskmarket-clean-room-v1";
const HOLDOUT_SUITE_AAD: &[u8] = b"cloak-taskmarket-holdout-suite-v1";

fn default_true_moat() -> bool { true }
fn default_weight() -> u32 { 1 }
fn default_holdout_threshold() -> u8 { 100 }
fn default_holdout_timeout() -> u64 { 30 }

// ---- Pillar 2A: Clean-Room Abstraction Compiler ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomAliasEntry { pub original: String, pub alias: String, #[serde(default)] pub category: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomFileSlice { pub file_name: String, pub content: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomAbstractInput {
    pub brief: String,
    #[serde(default)] pub files: Vec<CleanRoomFileSlice>,
    #[serde(default)] pub custom_aliases: Vec<CleanRoomAliasEntry>,
    #[serde(default)] pub auto_terms: Vec<String>,
    #[serde(default = "default_true_moat")] pub strip_comments: bool,
    #[serde(default = "default_true_moat")] pub include_config_private_terms: bool,
    #[serde(default)] pub draft_id: Option<String>,
    #[serde(default)] pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomDictionary {
    pub clean_room_id: String,
    pub draft_id: Option<String>,
    pub task_id: Option<String>,
    pub entries: Vec<CleanRoomAliasEntry>,
    pub stripped_comment_count: usize,
    pub created_at: DateTime<Utc>,
}

/// Non-secret summary safe for UI snapshots (NEVER includes original secret terms).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomSummary {
    pub clean_room_id: String,
    pub draft_id: Option<String>,
    pub task_id: Option<String>,
    pub alias_count: usize,
    pub stripped_comment_count: usize,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomAbstractResult {
    pub clean_room_id: String,
    pub abstracted_brief: String,
    pub abstracted_files: Vec<CleanRoomFileSlice>,
    pub alias_count: usize,
    pub replacements_applied: usize,
    pub stripped_comment_count: usize,
    pub alias_preview: Vec<CleanRoomAliasEntry>,
    pub residual_disclosure_scan: ArtifactLeakScan,
    pub honest_boundary_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomDeabstractInput {
    pub clean_room_or_task_id: String,
    #[serde(default)] pub task_id: Option<String>,
    #[serde(default)] pub submission_id: Option<String>,
    #[serde(default)] pub files: Vec<CleanRoomFileSlice>,
    #[serde(default)] pub project_root: Option<String>,
    #[serde(default)] pub target_file_map: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomDeabstractFile {
    pub file_name: String,
    pub target_relative_path: String,
    pub deabstracted_content: String,
    pub replacements_restored: usize,
    pub safety: BriefSafetyReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanRoomDeabstractResult {
    pub clean_room_id: String,
    pub files: Vec<CleanRoomDeabstractFile>,
    pub total_restored: usize,
    pub safety_risk_level: String,
    pub safety_reasons: Vec<String>,
    pub staged_session_id: Option<String>,
    pub staged_diff_manifest: Option<StagedDiffManifest>,
    pub untrusted_data_warning: String,
}

fn is_ident_char(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' }

fn alpha_index(mut idx: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 { break; }
        idx = idx / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

fn generate_non_colliding_alias(prefix: &str, counter: &mut usize, corpus: &str, used_aliases: &BTreeSet<String>) -> String {
    loop {
        let cand = format!("{prefix}{}", alpha_index(*counter));
        *counter += 1;
        if !used_aliases.contains(&cand) && !corpus.contains(&cand) { return cand; }
    }
}

/// Deterministic longest-match-first boundary-aware substitution.
/// Only enforces identifier boundaries on sides where the matched needle starts/ends with an
/// ASCII identifier character, avoiding corruption of unrelated substrings while matching cleanly
/// inside code, paths, punctuation, and prose.
pub fn replace_with_boundaries(text: &str, pairs: &[(&str, &str)]) -> (String, usize) {
    if text.is_empty() || pairs.is_empty() { return (text.to_string(), 0); }
    let mut sorted: Vec<(&str, &str)> = pairs.iter().copied().filter(|(k, v)| !k.is_empty() && k != v).collect();
    sorted.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(b.0)));
    let (mut out, mut i, mut count) = (String::with_capacity(text.len()), 0usize, 0usize);
    while i < text.len() {
        let rest = &text[i..];
        let prev_char = text[..i].chars().next_back();
        let mut matched: Option<(&str, &str)> = None;
        for &(needle, repl) in &sorted {
            if !rest.starts_with(needle) { continue; }
            let starts_ident = needle.chars().next().is_some_and(is_ident_char);
            let ends_ident = needle.chars().next_back().is_some_and(is_ident_char);
            let left_ok = !starts_ident || prev_char.is_none_or(|c| !is_ident_char(c));
            let next_char = rest[needle.len()..].chars().next();
            let right_ok = !ends_ident || next_char.is_none_or(|c| !is_ident_char(c));
            if left_ok && right_ok { matched = Some((needle, repl)); break; }
        }
        if let Some((needle, repl)) = matched {
            out.push_str(repl);
            i += needle.len();
            count += 1;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else { break; }
    }
    (out, count)
}

/// Strips code comments safely without mangling URLs (`https://`) or quoted string literals.
/// Handles `//`, `/* ... */`, `# ...` (for code files, preserving `#!` shebangs), `"""..."""`
/// standalone Python docstrings, and `<!-- ... -->` in markdown/HTML.
pub fn strip_code_comments(text: &str, file_name: &str) -> (String, usize) {
    let ext = Path::new(file_name).extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let is_markdown_or_text = matches!(ext.as_str(), "md" | "markdown" | "txt" | "csv" | "json");
    let supports_hash_comment = matches!(ext.as_str(), "py" | "sh" | "bash" | "zsh" | "rb" | "yml" | "yaml" | "toml" | "r" | "pl");
    let bytes = text.as_bytes();
    let (mut out, mut i, mut stripped) = (String::with_capacity(text.len()), 0usize, 0usize);
    let mut in_quote: Option<u8> = None;
    let mut at_line_start = true;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(b as char);
                let next_ch = text[i + 1..].chars().next().unwrap_or(' ');
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if b == q { in_quote = None; }
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            if ch == '\n' { at_line_start = true; }
            i += ch.len_utf8();
            continue;
        }
        if is_markdown_or_text {
            if text[i..].starts_with("<!--") && let Some(rel) = text[i + 4..].find("-->") {
                stripped += 1; i += 4 + rel + 3; continue;
            }
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch); i += ch.len_utf8(); continue;
        }
        if matches!(b, b'"' | b'\'' | b'`') {
            if ext == "py" && at_line_start && (text[i..].starts_with("\"\"\"") || text[i..].starts_with("'''")) {
                let delim = &text[i..i + 3];
                if let Some(rel) = text[i + 3..].find(delim) {
                    stripped += 1; i += 3 + rel + 3; continue;
                }
            }
            in_quote = Some(b); at_line_start = false; out.push(b as char); i += 1; continue;
        }
        if text[i..].starts_with("/*") && let Some(rel) = text[i + 2..].find("*/") {
            stripped += 1; i += 2 + rel + 2; continue;
        }
        if text[i..].starts_with("//") {
            let prev = out.chars().next_back();
            if prev != Some(':') {
                stripped += 1;
                while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
                while out.ends_with(' ') || out.ends_with('\t') { out.pop(); }
                continue;
            }
        }
        if supports_hash_comment && b == b'#' && !(i == 0 && text[i..].starts_with("#!")) {
            stripped += 1;
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            while out.ends_with(' ') || out.ends_with('\t') { out.pop(); }
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        if ch == '\n' { at_line_start = true; } else if !ch.is_whitespace() { at_line_start = false; }
        out.push(ch); i += ch.len_utf8();
    }
    (out, stripped)
}

fn safe_id_segment(raw: &str) -> Result<String, TaskmarketError> {
    let clean: String = raw.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(64).collect();
    if clean.is_empty() { return Err(TaskmarketError::InvalidState("identifier is empty or invalid".into())); }
    Ok(clean)
}

fn clean_room_dir(tm_dir: &Path) -> PathBuf { tm_dir.join("clean-room") }
fn clean_room_index_path(tm_dir: &Path) -> PathBuf { clean_room_dir(tm_dir).join("index.json") }
fn clean_room_seal_path(tm_dir: &Path, id: &str) -> Result<PathBuf, TaskmarketError> {
    Ok(clean_room_dir(tm_dir).join(format!("{}.seal", safe_id_segment(id)?)))
}

pub fn list_clean_room_summaries(tm_dir: &Path) -> Vec<CleanRoomSummary> {
    let p = clean_room_index_path(tm_dir);
    std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_clean_room_dictionary(tm_dir: &Path, dict: &CleanRoomDictionary) -> Result<(), TaskmarketError> {
    let dir = clean_room_dir(tm_dir);
    storage::make_owner_only_dir(&dir).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("clean-room dir: {e}")))?;
    let pt = Zeroizing::new(serde_json::to_vec(dict).map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?);
    let ct = storage::SecretStore::new(tm_dir).protect(&pt, CLEAN_ROOM_AAD)
        .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("seal clean-room dict: {e}")))?;
    let seal_path = clean_room_seal_path(tm_dir, &dict.clean_room_id)?;
    let summary = CleanRoomSummary {
        clean_room_id: dict.clean_room_id.clone(), draft_id: dict.draft_id.clone(), task_id: dict.task_id.clone(),
        alias_count: dict.entries.len(), stripped_comment_count: dict.stripped_comment_count, created_at: dict.created_at,
    };
    with_taskmarket_lock(tm_dir, || {
        storage::write_owner_only_atomically(&seal_path, &ct)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write clean-room seal: {e}")))?;
        let mut idx = list_clean_room_summaries(tm_dir);
        idx.retain(|s| s.clean_room_id != summary.clean_room_id);
        idx.insert(0, summary);
        idx.truncate(100);
        let raw = serde_json::to_vec_pretty(&idx).map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?;
        storage::write_owner_only_atomically(&clean_room_index_path(tm_dir), &raw)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write clean-room index: {e}")))
    })
}

pub fn load_clean_room_dictionary(tm_dir: &Path, id_or_task: &str) -> Result<CleanRoomDictionary, TaskmarketError> {
    let needle = id_or_task.trim();
    if needle.is_empty() { return Err(TaskmarketError::InvalidState("cleanRoomId or taskId is required".into())); }
    let resolved_id = list_clean_room_summaries(tm_dir).into_iter()
        .find(|s| s.clean_room_id == needle || s.task_id.as_deref() == Some(needle) || s.draft_id.as_deref() == Some(needle))
        .map(|s| s.clean_room_id)
        .unwrap_or_else(|| needle.to_string());
    let seal_path = clean_room_seal_path(tm_dir, &resolved_id)?;
    if !seal_path.is_file() {
        return Err(TaskmarketError::InvalidState(format!("Clean-room dictionary '{needle}' not found in local vault.")));
    }
    let ct = std::fs::read(&seal_path).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("read clean-room seal: {e}")))?;
    let pt = Zeroizing::new(storage::SecretStore::new(tm_dir).unprotect(&ct, CLEAN_ROOM_AAD)
        .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("unseal clean-room dict: {e}")))?);
    serde_json::from_slice(&pt).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("parse clean-room dict: {e}")))
}

pub fn bind_clean_room_ids(tm_dir: &Path, clean_room_or_draft_id: &str, draft_id: Option<&str>, task_id: Option<&str>) -> Result<bool, TaskmarketError> {
    let Ok(mut dict) = load_clean_room_dictionary(tm_dir, clean_room_or_draft_id) else { return Ok(false); };
    let mut changed = false;
    if let Some(d) = draft_id.map(str::trim).filter(|s| !s.is_empty()) && dict.draft_id.as_deref() != Some(d) {
        dict.draft_id = Some(d.to_string()); changed = true;
    }
    if let Some(t) = task_id.map(str::trim).filter(|s| !s.is_empty()) && dict.task_id.as_deref() != Some(t) {
        dict.task_id = Some(t.to_string()); changed = true;
    }
    if changed { save_clean_room_dictionary(tm_dir, &dict)?; }
    Ok(true)
}

pub fn compile_clean_room_abstraction(
    tm_dir: &Path, input: CleanRoomAbstractInput, config_private_terms: &[String], data_dir: &Path, private_corpus: &[(String, String)],
) -> Result<CleanRoomAbstractResult, TaskmarketError> {
    if input.brief.trim().is_empty() && input.files.is_empty() {
        return Err(TaskmarketError::InvalidState("Provide a brief or at least one file slice to compile a clean-room abstraction.".into()));
    }
    let mut combined_source = input.brief.clone();
    for f in &input.files { combined_source.push('\n'); combined_source.push_str(&f.content); }
    let mut entries: Vec<CleanRoomAliasEntry> = Vec::new();
    let mut seen_originals: BTreeSet<String> = BTreeSet::new();
    let mut used_aliases: BTreeSet<String> = BTreeSet::new();
    for e in input.custom_aliases {
        let orig = e.original.trim().to_string();
        let alias = e.alias.trim().to_string();
        if orig.is_empty() || alias.is_empty() { continue; }
        if orig == alias { return Err(TaskmarketError::InvalidState(format!("Alias for '{orig}' must differ from the original term."))); }
        if !seen_originals.insert(orig.clone()) { continue; }
        if !used_aliases.insert(alias.clone()) {
            return Err(TaskmarketError::InvalidState(format!("Duplicate clean-room alias '{alias}' would make de-abstraction ambiguous.")));
        }
        entries.push(CleanRoomAliasEntry { original: orig, alias, category: if e.category.trim().is_empty() { "custom".into() } else { e.category.trim().into() } });
    }
    let mut counter = 0usize;
    let mut auto_list = input.auto_terms;
    if input.include_config_private_terms { auto_list.extend(config_private_terms.iter().cloned()); }
    for raw in auto_list {
        let term = raw.trim().to_string();
        if term.chars().count() < 2 || !seen_originals.insert(term.clone()) { continue; }
        let alias = generate_non_colliding_alias("Entity", &mut counter, &combined_source, &used_aliases);
        used_aliases.insert(alias.clone());
        entries.push(CleanRoomAliasEntry { original: term, alias, category: "auto".into() });
    }
    let pairs: Vec<(&str, &str)> = entries.iter().map(|e| (e.original.as_str(), e.alias.as_str())).collect();
    let mut stripped_total = 0usize;
    let mut replacements_total = 0usize;
    let (abstracted_brief, n_brief) = replace_with_boundaries(&input.brief, &pairs);
    replacements_total += n_brief;
    let mut abstracted_files = Vec::with_capacity(input.files.len());
    for f in &input.files {
        let content_after_comments = if input.strip_comments {
            let (s, c) = strip_code_comments(&f.content, &f.file_name);
            stripped_total += c; s
        } else { f.content.clone() };
        let (subbed, n) = replace_with_boundaries(&content_after_comments, &pairs);
        replacements_total += n;
        abstracted_files.push(CleanRoomFileSlice { file_name: f.file_name.clone(), content: subbed });
    }
    let mut residual_probe = abstracted_brief.clone();
    for f in &abstracted_files { residual_probe.push('\n'); residual_probe.push_str(&f.content); }
    let enriched = collect_private_corpus_from_data_dir(data_dir, &residual_probe, private_corpus);
    let mut all_private_terms: Vec<String> = config_private_terms.to_vec();
    for e in &entries {
        if !all_private_terms.iter().any(|t| t.eq_ignore_ascii_case(&e.original)) { all_private_terms.push(e.original.clone()); }
    }
    let residual_disclosure_scan = scan_for_disclosure(residual_probe.as_bytes(), &all_private_terms, &enriched);
    let clean_room_id = format!("cr-{}", &Uuid::new_v4().to_string()[..12]);
    let dict = CleanRoomDictionary {
        clean_room_id: clean_room_id.clone(), draft_id: input.draft_id, task_id: input.task_id,
        entries: entries.clone(), stripped_comment_count: stripped_total, created_at: Utc::now(),
    };
    save_clean_room_dictionary(tm_dir, &dict)?;
    Ok(CleanRoomAbstractResult {
        clean_room_id, abstracted_brief, abstracted_files, alias_count: entries.len(),
        replacements_applied: replacements_total, stripped_comment_count: stripped_total,
        alias_preview: entries, residual_disclosure_scan, honest_boundary_note: CLEAN_ROOM_HONEST_BOUNDARY.into(),
    })
}

pub fn invert_clean_room_text(text: &str, entries: &[CleanRoomAliasEntry]) -> (String, usize) {
    let inv: Vec<(&str, &str)> = entries.iter().map(|e| (e.alias.as_str(), e.original.as_str())).collect();
    replace_with_boundaries(text, &inv)
}

fn validate_reintegration_rel_path(raw: &str) -> Result<String, TaskmarketError> {
    let trimmed = raw.trim().replace('\\', "/");
    let p = Path::new(&trimmed);
    if trimmed.is_empty() || p.is_absolute() {
        return Err(TaskmarketError::InvalidState(format!("Unsafe target relative path '{raw}'")));
    }
    for comp in p.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(TaskmarketError::InvalidState(format!("Path traversal rejected in '{raw}'")));
        }
    }
    if is_refused_secret_file(p) {
        return Err(TaskmarketError::AuthorizationDenied(format!("Refusing to stage into sensitive credential path '{raw}'")));
    }
    Ok(trimmed)
}

fn reintegration_session_path(tm_dir: &Path, session_id: &str) -> Result<PathBuf, TaskmarketError> {
    Ok(tm_dir.join("reintegrate-sessions").join(format!("{}.json", safe_id_segment(session_id)?)))
}

pub fn deabstract_submission_in(
    tm_dir: &Path, input: CleanRoomDeabstractInput, is_remote: bool,
) -> Result<CleanRoomDeabstractResult, TaskmarketError> {
    if is_remote && input.project_root.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        return Err(TaskmarketError::AuthorizationDenied("remote_host_path_forbidden: Remote/cloud agents cannot stage or write into host project directories; request text-only de-abstraction preview instead.".into()));
    }
    let dict = load_clean_room_dictionary(tm_dir, &input.clean_room_or_task_id)?;
    let mut source_files = input.files;
    if source_files.is_empty() {
        let tid = input.task_id.as_deref().or(dict.task_id.as_deref())
            .ok_or_else(|| TaskmarketError::InvalidState("Provide inline files or taskId + submissionId to de-abstract.".into()))?;
        let sid = input.submission_id.as_deref()
            .ok_or_else(|| TaskmarketError::InvalidState("submissionId is required when reading quarantined submission files.".into()))?;
        let safe_tid: String = tid.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).take(48).collect();
        let safe_sid: String = sid.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).take(48).collect();
        let q_dir = tm_dir.join("quarantine").join(&safe_tid).join(&safe_sid);
        if !q_dir.is_dir() {
            return Err(TaskmarketError::InvalidState("Quarantined submission directory not found; run quarantined inspect first.".into()));
        }
        let mut entries: Vec<_> = std::fs::read_dir(&q_dir)
            .map_err(|e| TaskmarketError::InvalidState(format!("read quarantine dir: {e}")))?
            .filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for ent in entries.into_iter().take(16) {
            let p = ent.path();
            if !p.is_file() { continue; }
            let bytes = std::fs::read(&p).map_err(|e| TaskmarketError::InvalidState(format!("read quarantined file: {e}")))?;
            if let Ok(content) = String::from_utf8(bytes) {
                source_files.push(CleanRoomFileSlice { file_name: ent.file_name().to_string_lossy().into_owned(), content });
            }
        }
    }
    if source_files.is_empty() {
        return Err(TaskmarketError::InvalidState("No UTF-8 files available to de-abstract.".into()));
    }
    let mut out_files = Vec::with_capacity(source_files.len());
    let (mut total_restored, mut high, mut med, mut safety_reasons) = (0usize, false, false, Vec::new());
    for f in source_files {
        let target_raw = input.target_file_map.get(&f.file_name).cloned().unwrap_or_else(|| f.file_name.clone());
        let target_relative_path = validate_reintegration_rel_path(&target_raw)?;
        let (deabstracted_content, restored) = invert_clean_room_text(&f.content, &dict.entries);
        total_restored += restored;
        let safety = scan_submission_bytes_for_safety(deabstracted_content.as_bytes());
        if safety.risk_level == "high" { high = true; } else if safety.risk_level == "medium" { med = true; }
        for r in &safety.reasons { safety_reasons.push(format!("'{}': {r}", f.file_name)); }
        out_files.push(CleanRoomDeabstractFile { file_name: f.file_name, target_relative_path, deabstracted_content, replacements_restored: restored, safety });
    }
    let (mut staged_session_id, mut staged_diff_manifest) = (None, None);
    if let Some(raw_root) = input.project_root.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let root_path = Path::new(raw_root);
        let canonical_root = std::fs::canonicalize(root_path)
            .map_err(|e| TaskmarketError::InvalidState(format!("Invalid projectRoot '{raw_root}': {e}")))?;
        let mut existing_rel = Vec::new();
        for f in &out_files {
            if canonical_root.join(&f.target_relative_path).is_file() { existing_rel.push(f.target_relative_path.clone()); }
        }
        let session = create_staged_workspace(&canonical_root, &existing_rel, &tm_dir.join("reintegrate-staging"))
            .map_err(|e| TaskmarketError::InvalidState(format!("create staging workspace: {e}")))?;
        for f in &out_files {
            let dst = Path::new(&session.staging_dir).join(&f.target_relative_path);
            if let Some(parent) = dst.parent() {
                storage::make_owner_only_dir(parent).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("staging parent: {e}")))?;
            }
            storage::write_owner_only_atomically(&dst, f.deabstracted_content.as_bytes())
                .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write staged de-abstracted file: {e}")))?;
        }
        let manifest = build_staged_diff_manifest(&session)
            .map_err(|e| TaskmarketError::InvalidState(format!("build staged diff manifest: {e}")))?;
        let sess_dir = tm_dir.join("reintegrate-sessions");
        storage::make_owner_only_dir(&sess_dir).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("reintegrate-sessions dir: {e}")))?;
        let sess_path = reintegration_session_path(tm_dir, &session.session_id)?;
        let raw_sess = serde_json::to_vec_pretty(&session).map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?;
        storage::write_owner_only_atomically(&sess_path, &raw_sess)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("persist staging session: {e}")))?;
        staged_session_id = Some(session.session_id);
        staged_diff_manifest = Some(manifest);
    }
    let safety_risk_level = if high { "high" } else if med || !safety_reasons.is_empty() { "medium" } else { "low" }.into();
    Ok(CleanRoomDeabstractResult {
        clean_room_id: dict.clean_room_id, files: out_files, total_restored, safety_risk_level, safety_reasons,
        staged_session_id, staged_diff_manifest, untrusted_data_warning: UNTRUSTED_SUBMISSION_WARNING.into(),
    })
}

/// Owner-only drift-guarded apply of a de-abstracted Clean-Room staging session.
/// NEVER exposed to MCP agents — only invocable from explicit owner GUI/FFI/Tauri action.
pub fn apply_clean_room_reintegration(
    tm_dir: &Path, session_id: &str, approved_manifest_sha256: &str,
) -> Result<crate::local_models_workflows::StagedApplyOutcome, TaskmarketError> {
    let sess_path = reintegration_session_path(tm_dir, session_id)?;
    let raw = std::fs::read(&sess_path)
        .map_err(|_| TaskmarketError::InvalidState(format!("Clean-room re-integration session '{session_id}' not found.")))?;
    let session: StagedWorkspaceSession = serde_json::from_slice(&raw)
        .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("parse staging session: {e}")))?;
    apply_staged_diff(&session, approved_manifest_sha256)
        .map_err(|e| TaskmarketError::AuthorizationDenied(format!("Drift-guarded re-integration aborted: {e}")))
}

// ---- Pillar 2B: Private Local Holdout Verifier (Never Uploaded) ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HoldoutCheckSpec {
    JsonPointerEquals { pointer: String, expected: Value },
    JsonNumericRange { pointer: String, #[serde(default)] min: Option<f64>, #[serde(default)] max: Option<f64> },
    JsonArrayLength { pointer: String, #[serde(default)] min: Option<usize>, #[serde(default)] max: Option<usize> },
    CsvCellEquals { row: usize, column: String, expected: String },
    CsvNumericRange { row: usize, column: String, #[serde(default)] min: Option<f64>, #[serde(default)] max: Option<f64> },
    RegexMatch { pattern: String, #[serde(default = "default_true_moat")] must_match: bool },
    ContainsText { needle: String, #[serde(default)] case_sensitive: bool, #[serde(default = "default_true_moat")] must_contain: bool },
    ExactSha256 { expected_sha256: String },
    NarrowCheck { check: TaskCheckSpec },
    /// Always fails closed as Unsupported until a qualified OS/microVM execution sandbox is active.
    SandboxedCommand { command: String, #[serde(default = "default_holdout_timeout")] timeout_secs: u64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HoldoutCheckItem {
    pub id: String,
    pub label: String,
    #[serde(default = "default_weight")] pub weight: u32,
    #[serde(default)] pub file_glob: Option<String>,
    pub spec: HoldoutCheckSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrivateHoldoutSuite {
    pub suite_id: String,
    pub draft_id: Option<String>,
    pub task_id: Option<String>,
    #[serde(default = "default_holdout_threshold")] pub pass_threshold_pct: u8,
    pub checks: Vec<HoldoutCheckItem>,
    pub created_at: DateTime<Utc>,
}

/// Non-secret summary safe for UI snapshots (NEVER includes holdout check assertions or expected answers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HoldoutSuiteSummary {
    pub suite_id: String,
    pub draft_id: Option<String>,
    pub task_id: Option<String>,
    pub check_count: usize,
    pub pass_threshold_pct: u8,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HoldoutCheckResult {
    pub id: String,
    pub label: String,
    pub file_name: Option<String>,
    pub status: CheckStatus,
    pub weight: u32,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HoldoutEvalReport {
    pub suite_id: String,
    pub passed_count: usize,
    pub failed_count: usize,
    pub unsupported_count: usize,
    pub total_count: usize,
    pub earned_weight: u64,
    pub total_weight: u64,
    pub score_pct: u8,
    pub threshold_pct: u8,
    pub passed: bool,
    pub execution_boundary: String,
    pub results: Vec<HoldoutCheckResult>,
    pub evaluated_at: DateTime<Utc>,
}

fn holdouts_dir(tm_dir: &Path) -> PathBuf { tm_dir.join("holdouts") }
fn holdouts_index_path(tm_dir: &Path) -> PathBuf { holdouts_dir(tm_dir).join("index.json") }
fn holdout_seal_path(tm_dir: &Path, suite_id: &str) -> Result<PathBuf, TaskmarketError> {
    Ok(holdouts_dir(tm_dir).join(format!("{}.seal", safe_id_segment(suite_id)?)))
}

pub fn list_holdout_suite_summaries(tm_dir: &Path) -> Vec<HoldoutSuiteSummary> {
    let p = holdouts_index_path(tm_dir);
    std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_sealed_holdout_suite(tm_dir: &Path, mut suite: PrivateHoldoutSuite) -> Result<HoldoutSuiteSummary, TaskmarketError> {
    if suite.checks.is_empty() {
        return Err(TaskmarketError::InvalidState("Private holdout suite must include at least one check.".into()));
    }
    if suite.suite_id.trim().is_empty() { suite.suite_id = format!("hs-{}", &Uuid::new_v4().to_string()[..12]); }
    suite.pass_threshold_pct = suite.pass_threshold_pct.clamp(1, 100);
    for (idx, item) in suite.checks.iter_mut().enumerate() {
        if item.id.trim().is_empty() { item.id = format!("h{}", idx + 1); }
        if item.weight == 0 { item.weight = 1; }
    }
    let dir = holdouts_dir(tm_dir);
    storage::make_owner_only_dir(&dir).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("holdouts dir: {e}")))?;
    let pt = Zeroizing::new(serde_json::to_vec(&suite).map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?);
    let ct = storage::SecretStore::new(tm_dir).protect(&pt, HOLDOUT_SUITE_AAD)
        .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("seal holdout suite: {e}")))?;
    let seal_path = holdout_seal_path(tm_dir, &suite.suite_id)?;
    let summary = HoldoutSuiteSummary {
        suite_id: suite.suite_id.clone(), draft_id: suite.draft_id.clone(), task_id: suite.task_id.clone(),
        check_count: suite.checks.len(), pass_threshold_pct: suite.pass_threshold_pct, created_at: suite.created_at,
    };
    with_taskmarket_lock(tm_dir, || {
        storage::write_owner_only_atomically(&seal_path, &ct)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write holdout seal: {e}")))?;
        let mut idx = list_holdout_suite_summaries(tm_dir);
        idx.retain(|s| s.suite_id != summary.suite_id);
        idx.insert(0, summary.clone());
        idx.truncate(100);
        let raw = serde_json::to_vec_pretty(&idx).map_err(|e| TaskmarketError::JournalPersistenceFailed(e.to_string()))?;
        storage::write_owner_only_atomically(&holdouts_index_path(tm_dir), &raw)
            .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write holdout index: {e}")))
    })?;
    Ok(summary)
}

pub fn load_sealed_holdout_suite(tm_dir: &Path, task_draft_or_suite_id: &str) -> Result<Option<PrivateHoldoutSuite>, TaskmarketError> {
    let needle = task_draft_or_suite_id.trim();
    if needle.is_empty() { return Ok(None); }
    let Some(found) = list_holdout_suite_summaries(tm_dir).into_iter().find(|s| {
        s.suite_id == needle || s.task_id.as_deref() == Some(needle) || s.draft_id.as_deref() == Some(needle)
    }) else { return Ok(None); };
    let seal_path = holdout_seal_path(tm_dir, &found.suite_id)?;
    if !seal_path.is_file() { return Ok(None); }
    let ct = std::fs::read(&seal_path).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("read holdout seal: {e}")))?;
    let pt = Zeroizing::new(storage::SecretStore::new(tm_dir).unprotect(&ct, HOLDOUT_SUITE_AAD)
        .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("unseal holdout suite: {e}")))?);
    serde_json::from_slice(&pt).map(Some).map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("parse holdout suite: {e}")))
}

pub fn bind_holdout_suite_task_id(tm_dir: &Path, draft_id: &str, task_id: &str) -> Result<bool, TaskmarketError> {
    let Some(mut suite) = load_sealed_holdout_suite(tm_dir, draft_id)? else { return Ok(false); };
    if suite.task_id.as_deref() == Some(task_id) { return Ok(true); }
    suite.task_id = Some(task_id.to_string());
    save_sealed_holdout_suite(tm_dir, suite)?;
    Ok(true)
}

fn simple_glob_matches(pattern: &str, name: &str) -> bool {
    let pat = pattern.trim().to_ascii_lowercase();
    let cand = name.trim().to_ascii_lowercase();
    if pat.is_empty() || pat == "*" { return true; }
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 { return cand == pat; }
    let mut pos = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() { continue; }
        if idx == 0 {
            if !cand.starts_with(part) { return false; }
            pos = part.len();
        } else if idx == parts.len() - 1 {
            return cand[pos..].ends_with(part);
        } else if let Some(rel) = cand[pos..].find(part) {
            pos += rel + part.len();
        } else { return false; }
    }
    true
}

fn normalize_json_pointer(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || t == "/" { String::new() } else if t.starts_with('/') { t.to_string() } else { format!("/{t}") }
}

fn read_csv_cell(bytes: &[u8], row_1based: usize, column: &str) -> Result<String, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "File is not valid UTF-8 CSV".to_string())?;
    let rows: Vec<Vec<String>> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(parse_csv_row).collect();
    if rows.is_empty() { return Err("CSV file is empty".into()); }
    let header = &rows[0];
    let col_idx = header.iter().position(|h| h.trim().eq_ignore_ascii_case(column.trim()))
        .or_else(|| column.trim().parse::<usize>().ok().filter(|&i| i < header.len()))
        .ok_or_else(|| format!("Column '{column}' not found in CSV header"))?;
    let target = rows.get(row_1based).ok_or_else(|| format!("CSV data row {row_1based} out of bounds (have {} data rows)", rows.len().saturating_sub(1)))?;
    target.get(col_idx).map(|s| s.trim().to_string()).ok_or_else(|| format!("CSV row {row_1based} missing column index {col_idx}"))
}

fn evaluate_single_holdout(spec: &HoldoutCheckSpec, bytes: &[u8]) -> (CheckStatus, String) {
    match spec {
        HoldoutCheckSpec::SandboxedCommand { .. } => (
            CheckStatus::Unsupported,
            "SandboxedCommand holdout checks fail closed until a qualified OS/microVM execution sandbox is active (never falls back to host shell).".into(),
        ),
        HoldoutCheckSpec::JsonPointerEquals { pointer, expected } => {
            let ptr = normalize_json_pointer(pointer);
            match serde_json::from_slice::<Value>(bytes) {
                Ok(v) => match v.pointer(&ptr) {
                    Some(actual) if actual == expected => (CheckStatus::Passed, format!("JSON pointer '{ptr}' matched expected value.")),
                    Some(actual) => (CheckStatus::Failed, format!("JSON pointer '{ptr}' mismatch: got {actual}, expected {expected}.")),
                    None => (CheckStatus::Failed, format!("JSON pointer '{ptr}' not found.")),
                },
                Err(e) => (CheckStatus::Failed, format!("Invalid JSON: {e}")),
            }
        }
        HoldoutCheckSpec::JsonNumericRange { pointer, min, max } => {
            let ptr = normalize_json_pointer(pointer);
            match serde_json::from_slice::<Value>(bytes) {
                Ok(v) => match v.pointer(&ptr).and_then(Value::as_f64) {
                    Some(val) if min.is_none_or(|lo| val >= lo) && max.is_none_or(|hi| val <= hi) => {
                        (CheckStatus::Passed, format!("JSON pointer '{ptr}' = {val} within [{:?}, {:?}].", min, max))
                    }
                    Some(val) => (CheckStatus::Failed, format!("JSON pointer '{ptr}' = {val} outside [{:?}, {:?}].", min, max)),
                    None => (CheckStatus::Failed, format!("JSON pointer '{ptr}' missing or not numeric.")),
                },
                Err(e) => (CheckStatus::Failed, format!("Invalid JSON: {e}")),
            }
        }
        HoldoutCheckSpec::JsonArrayLength { pointer, min, max } => {
            let ptr = normalize_json_pointer(pointer);
            match serde_json::from_slice::<Value>(bytes) {
                Ok(v) => match v.pointer(&ptr).and_then(Value::as_array) {
                    Some(arr) if min.is_none_or(|lo| arr.len() >= lo) && max.is_none_or(|hi| arr.len() <= hi) => {
                        (CheckStatus::Passed, format!("JSON array '{ptr}' len {} within [{:?}, {:?}].", arr.len(), min, max))
                    }
                    Some(arr) => (CheckStatus::Failed, format!("JSON array '{ptr}' len {} outside [{:?}, {:?}].", arr.len(), min, max)),
                    None => (CheckStatus::Failed, format!("JSON pointer '{ptr}' missing or not an array.")),
                },
                Err(e) => (CheckStatus::Failed, format!("Invalid JSON: {e}")),
            }
        }
        HoldoutCheckSpec::CsvCellEquals { row, column, expected } => match read_csv_cell(bytes, *row, column) {
            Ok(val) if val == expected.trim() => (CheckStatus::Passed, format!("CSV row {row} col '{column}' matched.")),
            Ok(val) => (CheckStatus::Failed, format!("CSV row {row} col '{column}' = '{val}', expected '{}'.", expected.trim())),
            Err(e) => (CheckStatus::Failed, e),
        },
        HoldoutCheckSpec::CsvNumericRange { row, column, min, max } => match read_csv_cell(bytes, *row, column) {
            Ok(raw) => match raw.parse::<f64>() {
                Ok(val) if min.is_none_or(|lo| val >= lo) && max.is_none_or(|hi| val <= hi) => {
                    (CheckStatus::Passed, format!("CSV row {row} col '{column}' = {val} within [{:?}, {:?}].", min, max))
                }
                Ok(val) => (CheckStatus::Failed, format!("CSV row {row} col '{column}' = {val} outside [{:?}, {:?}].", min, max)),
                Err(_) => (CheckStatus::Failed, format!("CSV row {row} col '{column}' = '{raw}' is not numeric.")),
            },
            Err(e) => (CheckStatus::Failed, e),
        },
        HoldoutCheckSpec::RegexMatch { pattern, must_match } => {
            let Ok(text) = std::str::from_utf8(bytes) else { return (CheckStatus::Failed, "Non-UTF-8 file cannot be regex-checked.".into()); };
            match RegexBuilder::new(pattern).size_limit(256 * 1024).build() {
                Ok(re) => {
                    let matched = re.is_match(text);
                    if matched == *must_match {
                        (CheckStatus::Passed, if *must_match { "Regex matched.".into() } else { "Disallowed regex absent.".into() })
                    } else {
                        (CheckStatus::Failed, if *must_match { format!("Required regex '{pattern}' did not match.") } else { format!("Disallowed regex '{pattern}' matched.") })
                    }
                }
                Err(e) => (CheckStatus::Failed, format!("Invalid holdout regex: {e}")),
            }
        }
        HoldoutCheckSpec::ContainsText { needle, case_sensitive, must_contain } => {
            let Ok(text) = std::str::from_utf8(bytes) else { return (CheckStatus::Failed, "Non-UTF-8 file cannot be text-checked.".into()); };
            let found = if *case_sensitive { text.contains(needle.as_str()) } else { text.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()) };
            if found == *must_contain {
                (CheckStatus::Passed, if *must_contain { "Required holdout substring present.".into() } else { "Disallowed holdout substring absent.".into() })
            } else {
                (CheckStatus::Failed, if *must_contain { "Required holdout substring missing.".into() } else { "Disallowed holdout substring found.".into() })
            }
        }
        HoldoutCheckSpec::ExactSha256 { expected_sha256 } => {
            let actual = sha256_hex_bytes(bytes);
            let exp = expected_sha256.trim().trim_start_matches("0x").trim_start_matches("0X");
            if actual.eq_ignore_ascii_case(exp) { (CheckStatus::Passed, "Exact SHA-256 matched.".into()) }
            else { (CheckStatus::Failed, format!("SHA-256 mismatch: got {}…", &actual[..16])) }
        }
        HoldoutCheckSpec::NarrowCheck { check } => {
            let rep = run_narrow_checks(bytes, std::slice::from_ref(check));
            if let Some(r) = rep.results.into_iter().next() { (r.status, r.detail) }
            else { (CheckStatus::Failed, "Narrow check produced no result.".into()) }
        }
    }
}

pub fn evaluate_holdout_suite(suite: &PrivateHoldoutSuite, files: &[(String, Vec<u8>)]) -> HoldoutEvalReport {
    let mut results = Vec::with_capacity(suite.checks.len());
    let (mut passed_count, mut failed_count, mut unsupported_count) = (0usize, 0usize, 0usize);
    let (mut earned_weight, mut total_weight) = (0u64, 0u64);
    for item in &suite.checks {
        let weight = item.weight.max(1);
        total_weight += u64::from(weight);
        let matching: Vec<&(String, Vec<u8>)> = match item.file_glob.as_deref() {
            Some(glob) if !glob.trim().is_empty() => files.iter().filter(|(name, _)| simple_glob_matches(glob, name)).collect(),
            _ => files.iter().collect(),
        };
        let (file_name, status, detail) = if matches!(item.spec, HoldoutCheckSpec::SandboxedCommand { .. }) {
            let (st, d) = evaluate_single_holdout(&item.spec, &[]);
            (matching.first().map(|(n, _)| n.clone()), st, d)
        } else if matching.is_empty() {
            (None, CheckStatus::Failed, format!("No quarantined submission file matched glob '{}'.", item.file_glob.as_deref().unwrap_or("*")))
        } else {
            let mut best: Option<(String, CheckStatus, String)> = None;
            for (fname, bytes) in matching {
                let (st, d) = evaluate_single_holdout(&item.spec, bytes);
                if st == CheckStatus::Passed { best = Some((fname.clone(), st, d)); break; }
                if best.is_none() { best = Some((fname.clone(), st, d)); }
            }
            let (fname, st, d) = best.unwrap();
            (Some(fname), st, d)
        };
        match status {
            CheckStatus::Passed => { passed_count += 1; earned_weight += u64::from(weight); }
            CheckStatus::Failed => { failed_count += 1; }
            CheckStatus::Unsupported => { unsupported_count += 1; }
        }
        results.push(HoldoutCheckResult { id: item.id.clone(), label: item.label.clone(), file_name, status, weight, detail });
    }
    let score_pct = if total_weight == 0 { 0 } else { ((earned_weight * 100) / total_weight).min(100) as u8 };
    let threshold_pct = suite.pass_threshold_pct.clamp(1, 100);
    let passed = unsupported_count == 0 && total_weight > 0 && score_pct >= threshold_pct;
    HoldoutEvalReport {
        suite_id: suite.suite_id.clone(), passed_count, failed_count, unsupported_count, total_count: results.len(),
        earned_weight, total_weight, score_pct, threshold_pct, passed,
        execution_boundary: HOLDOUT_EXECUTION_BOUNDARY.into(), results, evaluated_at: Utc::now(),
    }
}
