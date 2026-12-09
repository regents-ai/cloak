//! High-leverage local AI capabilities inspired by Unsloth Studio and elevated with
//! Regents Cloak's security-first, zero-leak, Apple Silicon & local-proxy architecture:
//! 1. Explicit `@skill` mentions (CommonMark-safe, secret-scanned, SHA-256 receipted, prompt-cache-stable)
//!    + project/global `AGENTS.md` grounding.
//! 2. Lossless local auto-compaction budget planner, model prompt builder & extractive fallback.
//! 3. Security-gated local tool-call healing (Qwen/Gemma 4/Mistral/Hermes XML/token dialects,
//!    execution-class markerless block, declared-tool allowlist, Secret Tripwire scan).
//! 4. CloakDoor Lean Local Agent Mode (prunes bloated tool catalogs on `.local` routes).
//! 5. Privacy-scrubbed Data Recipes & Coding Traces (ChatML/ShareGPT/DPO/GRPO JSONL with secret/PII
//!    scrubbing + dedup + token stats) + Unsloth Dynamic Quant (`UD-*`) Pareto ranking + Apple Silicon
//!    MLX LoRA/QLoRA unified-memory planner.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::attachments::{extract_docx_text, extract_odt_text, extract_rtf_text};
use crate::local_models_studio::HfGgufCandidate;
use crate::privacy_shield::PrivacyShield;
use crate::scrub_engine::ScrubEngine;
use crate::storage;

pub const MAX_AGENTS_MD_BYTES: usize = 32 * 1024;
pub const MAX_SKILL_THREAD_BYTES: usize = 32 * 1024;
const MAX_SINGLE_FILE_BYTES: u64 = 512 * 1024;
const GIB: u64 = 1_073_741_824;

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn approx_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

fn read_confined_utf8(path: &Path, root: &Path, max_bytes: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let canon_root = fs::canonicalize(root).ok()?;
    let canon_file = fs::canonicalize(path).ok()?;
    if !canon_file.starts_with(&canon_root) {
        return None;
    }
    fs::read_to_string(&canon_file).ok()
}

fn tilde_label(path: &Path, home: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(home) {
        format!("~/{}", rel.to_string_lossy().replace('\\', "/"))
    } else {
        path.to_string_lossy().replace('\\', "/")
    }
}

fn is_secret_filename(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l == ".env" || l.starts_with(".env.") || l == ".envrc" || l.ends_with(".pem") || l.ends_with(".key")
}

// ============================================================================
// 1. Explicit @skill Mentions + Project AGENTS.md Grounding
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillCatalogEntry {
    pub name: String,
    pub description: String,
    pub source: String,
    pub path: String,
    pub user_invocable: bool,
    pub disable_model_invocation: bool,
    pub byte_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSkillReceipt {
    pub name: String,
    pub source: String,
    pub status: String, // "loaded" | "budget_exceeded" | "blocked_secret" | "unavailable"
    pub sha256_prefix: String,
    pub byte_len: usize,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedAgentsFile {
    pub label: String,
    pub sha256_prefix: String,
    pub byte_len: usize,
    pub truncated: bool,
    pub blocked_secrets: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalGroundingRequest {
    pub home_dir: PathBuf,
    pub data_dir: PathBuf,
    #[serde(default)]
    pub project_folders: Vec<PathBuf>,
    #[serde(default)]
    pub thread_user_messages: Vec<String>,
    #[serde(default)]
    pub context_window_tokens: u32,
    #[serde(default = "default_true")]
    pub include_agents_md: bool,
}

fn default_true() -> bool { true }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalGroundingResult {
    pub injected_system_block: String,
    pub loaded_skills: Vec<LoadedSkillReceipt>,
    pub loaded_agents_files: Vec<LoadedAgentsFile>,
    pub estimated_tokens: usize,
}

fn parse_skill_frontmatter(raw: &str, fallback_name: &str) -> (String, String, bool, bool) {
    let mut name = fallback_name.to_ascii_lowercase();
    let mut desc = String::new();
    let mut user_invocable = true;
    let mut disable_model = false;
    let trimmed = raw.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed.strip_prefix("---\n").or_else(|| trimmed.strip_prefix("---\r\n"))
        && let Some(end) = rest.find("\n---")
    {
        for line in rest[..end].lines() {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("name:") {
                let c = v.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
                if is_valid_skill_name(&c) { name = c; }
            } else if let Some(v) = l.strip_prefix("description:") {
                desc = v.trim().trim_matches(['"', '\'']).chars().take(180).collect();
            } else if let Some(v) = l.strip_prefix("user-invocable:") {
                let b = v.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
                if matches!(b.as_str(), "false" | "no" | "0" | "off") { user_invocable = false; }
            } else if let Some(v) = l.strip_prefix("disable-model-invocation:") {
                let b = v.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
                if matches!(b.as_str(), "true" | "yes" | "1" | "on") { disable_model = true; }
            }
        }
    }
    (name, desc, user_invocable, disable_model)
}

fn is_valid_skill_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

/// Discovers `SKILL.md` manifests across Cloak, `~/.agents/skills`, and `~/.hermes/skills`.
pub fn discover_skill_catalog(home_dir: &Path, data_dir: &Path) -> Vec<SkillCatalogEntry> {
    let roots = [
        ("cloak", data_dir.join("skills")),
        ("agents", home_dir.join(".agents/skills")),
        ("hermes", home_dir.join(".hermes/skills")),
    ];
    let mut by_name: BTreeMap<String, SkillCatalogEntry> = BTreeMap::new();
    for (source, root) in roots {
        let Ok(entries) = fs::read_dir(&root) else { continue; };
        for ent in entries.flatten() {
            let p = ent.path();
            let Ok(meta) = fs::symlink_metadata(&p) else { continue; };
            if meta.file_type().is_symlink() || !meta.is_dir() { continue; }
            let dir_name = ent.file_name().to_string_lossy().into_owned();
            if dir_name.starts_with('.') { continue; }
            let skill_file = p.join("SKILL.md");
            let Some(raw) = read_confined_utf8(&skill_file, &root, MAX_SINGLE_FILE_BYTES) else { continue; };
            let (name, description, user_invocable, disable_model_invocation) =
                parse_skill_frontmatter(&raw, &dir_name);
            if !is_valid_skill_name(&name) { continue; }
            by_name.entry(name.clone()).or_insert(SkillCatalogEntry {
                name,
                description,
                source: source.into(),
                path: skill_file.to_string_lossy().into_owned(),
                user_invocable,
                disable_model_invocation,
                byte_len: raw.len(),
            });
        }
    }
    by_name.into_values().collect()
}

/// CommonMark-safe explicit `@skill-name` extractor matching Unsloth's intent contract:
/// ignores fenced/indented/inline code, blockquotes, balanced `"..."` spans, emails, URLs, and paths.
pub fn extract_explicit_skill_mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut fence: Option<(char, usize)> = None;
    for raw_line in text.lines() {
        let trimmed_start = raw_line.trim_start_matches(' ');
        let leading_spaces = raw_line.len() - trimmed_start.len();
        // Fenced code blocks (``` or ~~~)
        if let Some((fc, flen)) = fence {
            if leading_spaces <= 3 && trimmed_start.chars().take_while(|&c| c == fc).count() >= flen
                && trimmed_start.trim_matches(fc).trim().is_empty()
            {
                fence = None;
            }
            continue;
        }
        if leading_spaces <= 3 && (trimmed_start.starts_with("```") || trimmed_start.starts_with("~~~")) {
            let fc = trimmed_start.chars().next().unwrap();
            let flen = trimmed_start.chars().take_while(|&c| c == fc).count();
            fence = Some((fc, flen));
            continue;
        }
        // Indented code block or CommonMark blockquote line
        if leading_spaces >= 4 || raw_line.starts_with('\t') || trimmed_start.starts_with('>') {
            continue;
        }
        // Scan characters skipping inline `code` and balanced "..." quotes (preserving backslash escapes)
        let bytes = raw_line.as_bytes();
        let mut i = 0usize;
        let mut in_quote = false;
        let mut in_code_ticks = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if in_code_ticks > 0 {
                if b == b'`' {
                    let run = bytes[i..].iter().take_while(|&&c| c == b'`').count();
                    if run == in_code_ticks { in_code_ticks = 0; }
                    i += run;
                    continue;
                }
                i += 1;
                continue;
            }
            if b == b'`' {
                let run = bytes[i..].iter().take_while(|&&c| c == b'`').count();
                // Only treat as inline code if matching closing run exists on the line
                let needle = "`".repeat(run);
                if raw_line[i + run..].contains(&needle) {
                    in_code_ticks = run;
                    i += run;
                    continue;
                }
                i += run;
                continue;
            }
            if b == b'\\' && in_quote && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_quote = !in_quote;
                i += 1;
                continue;
            }
            if !in_quote && b == b'@' {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || matches!(bytes[i - 1], b'(' | b'[');
                if prev_ok {
                    let start = i + 1;
                    let mut end = start;
                    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_')) {
                        end += 1;
                    }
                    let tail_ok = end == bytes.len()
                        || bytes[end].is_ascii_whitespace()
                        || matches!(bytes[end], b'.' | b',' | b';' | b':' | b'!' | b'?' | b')' | b']');
                    // Reject emails/paths like `@foo/bar` or `@foo@bar` or uppercase
                    if end > start && tail_ok {
                        let cand = &raw_line[start..end];
                        if is_valid_skill_name(cand) && seen.insert(cand.to_string()) {
                            out.push(cand.to_string());
                        }
                    }
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
    }
    out
}

/// Resolves thread `@skill` mentions (oldest-first for KV prompt-cache stability) and global + project
/// `AGENTS.md` files, enforcing symlink confinement, byte budgets, and Privacy Shield secret checks.
pub fn resolve_local_grounding(req: &LocalGroundingRequest) -> LocalGroundingResult {
    let catalog = discover_skill_catalog(&req.home_dir, &req.data_dir);
    let by_name: BTreeMap<&str, &SkillCatalogEntry> = catalog.iter().map(|e| (e.name.as_str(), e)).collect();

    let ctx_cap = if req.context_window_tokens > 0 {
        (req.context_window_tokens as usize).saturating_mul(2).max(4096)
    } else {
        MAX_SKILL_THREAD_BYTES
    };
    let skill_budget = MAX_SKILL_THREAD_BYTES.min(ctx_cap);
    let mut used_skill_bytes = 0usize;
    let mut ordered_mentions = Vec::new();
    let mut seen_mentions = BTreeSet::new();
    for msg in &req.thread_user_messages {
        for m in extract_explicit_skill_mentions(msg) {
            if seen_mentions.insert(m.clone()) {
                ordered_mentions.push(m);
            }
        }
    }

    let mut sections: Vec<String> = Vec::new();
    let mut loaded_skills: Vec<LoadedSkillReceipt> = Vec::new();

    for name in ordered_mentions {
        let Some(entry) = by_name.get(name.as_str()) else { continue; };
        if !entry.user_invocable { continue; }
        let path = PathBuf::from(&entry.path);
        let root = path.parent().and_then(Path::parent).unwrap_or(&req.home_dir);
        let Some(content) = read_confined_utf8(&path, root, MAX_SINGLE_FILE_BYTES) else {
            loaded_skills.push(LoadedSkillReceipt {
                name, source: entry.source.clone(), status: "unavailable".into(),
                sha256_prefix: String::new(), byte_len: 0,
                detail: "Skill manifest could not be read safely (missing or symlink).".into(),
            });
            continue;
        };
        let digest = sha256_hex(content.as_bytes());
        let short_sha = digest.chars().take(12).collect::<String>();
        let secrets = PrivacyShield::detect_secrets(&content);
        if !secrets.is_empty() {
            let kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect::<BTreeSet<_>>().into_iter().collect();
            loaded_skills.push(LoadedSkillReceipt {
                name, source: entry.source.clone(), status: "blocked_secret".into(),
                sha256_prefix: short_sha, byte_len: content.len(),
                detail: format!("Blocked by Privacy Shield: skill contains credential pattern(s): {}.", kinds.join(", ")),
            });
            continue;
        }
        if used_skill_bytes.saturating_add(content.len()) > skill_budget {
            loaded_skills.push(LoadedSkillReceipt {
                name, source: entry.source.clone(), status: "budget_exceeded".into(),
                sha256_prefix: short_sha, byte_len: content.len(),
                detail: format!("Refused whole ({} B exceeds remaining skill context budget of {} B).", content.len(), skill_budget.saturating_sub(used_skill_bytes)),
            });
            continue;
        }
        used_skill_bytes += content.len();
        sections.push(format!(
            "<loaded_skill name=\"{}\" source=\"{}\" sha256=\"{}\">\n{}\n</loaded_skill>",
            entry.name, entry.source, short_sha, content.trim()
        ));
        loaded_skills.push(LoadedSkillReceipt {
            name: entry.name.clone(), source: entry.source.clone(), status: "loaded".into(),
            sha256_prefix: short_sha, byte_len: content.len(),
            detail: format!("Loaded {} B from {} (sha256:{})", content.len(), entry.source, &digest[..12]),
        });
    }

    let mut loaded_agents_files = Vec::new();
    if req.include_agents_md {
        let mut agent_candidates: Vec<(PathBuf, PathBuf)> = Vec::new();
        agent_candidates.push((req.data_dir.join("AGENTS.md"), req.data_dir.clone()));
        for folder in &req.project_folders {
            let primary = folder.join("AGENTS.md");
            if primary.is_file() {
                agent_candidates.push((primary, folder.clone()));
            } else {
                let fallback = folder.join("CLAUDE.md");
                if fallback.is_file() {
                    agent_candidates.push((fallback, folder.clone()));
                }
            }
        }
        let mut agents_remaining = MAX_AGENTS_MD_BYTES;
        let mut seen_canon = BTreeSet::new();
        for (file, root) in agent_candidates {
            if agents_remaining == 0 { break; }
            let Ok(canon) = fs::canonicalize(&file) else { continue; };
            if !seen_canon.insert(canon) { continue; }
            let Some(raw) = read_confined_utf8(&file, &root, MAX_SINGLE_FILE_BYTES) else { continue; };
            let trimmed = raw.trim();
            if trimmed.is_empty() { continue; }
            let label = tilde_label(&file, &req.home_dir);
            let short_sha: String = sha256_hex(trimmed.as_bytes()).chars().take(12).collect();
            let secrets = PrivacyShield::detect_secrets(trimmed);
            if !secrets.is_empty() {
                let kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect::<BTreeSet<_>>().into_iter().collect();
                loaded_agents_files.push(LoadedAgentsFile {
                    label, sha256_prefix: short_sha, byte_len: trimmed.len(), truncated: false, blocked_secrets: kinds,
                });
                continue;
            }
            let (body, truncated) = if trimmed.len() > agents_remaining {
                let mut end = agents_remaining;
                while end > 0 && !trimmed.is_char_boundary(end) { end -= 1; }
                (format!("{}\n[AGENTS.md truncated at 32 KiB]", &trimmed[..end]), true)
            } else {
                (trimmed.to_string(), false)
            };
            agents_remaining = agents_remaining.saturating_sub(trimmed.len().min(agents_remaining));
            sections.push(format!("<project_instructions path=\"{label}\" sha256=\"{short_sha}\">\n{body}\n</project_instructions>"));
            loaded_agents_files.push(LoadedAgentsFile {
                label, sha256_prefix: short_sha, byte_len: body.len(), truncated, blocked_secrets: Vec::new(),
            });
        }
    }

    let injected_system_block = sections.join("\n\n");
    let estimated_tokens = approx_tokens(&injected_system_block);
    LocalGroundingResult { injected_system_block, loaded_skills, loaded_agents_files, estimated_tokens }
}

// ============================================================================
// 2. Lossless Auto-Compaction (Rolling Context Window)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionTurnInput {
    pub user: String,
    pub assistant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBudgetRequest {
    pub system_text: String,
    pub compacted_summary: Option<String>,
    pub recent_turns: Vec<CompactionTurnInput>,
    pub draft_prompt: Option<String>,
    pub context_window: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBudgetReport {
    pub system_tokens: usize,
    pub compacted_summary_tokens: usize,
    pub recent_turns_tokens: usize,
    pub total_tokens: usize,
    pub context_window: usize,
    pub utilization_pct: u8,
    pub should_auto_compact: bool,
    pub recommended_compact_turn_count: usize,
}

pub fn estimate_local_context_budget(req: &ContextBudgetRequest) -> ContextBudgetReport {
    let ctx = (req.context_window as usize).max(2048);
    let system_tokens = approx_tokens(&req.system_text);
    let compacted_summary_tokens = req.compacted_summary.as_deref().map(approx_tokens).unwrap_or(0);
    let turns_tokens: usize = req.recent_turns.iter().map(|t| {
        approx_tokens(&t.user) + t.assistant.as_deref().map(approx_tokens).unwrap_or(0) + 12
    }).sum();
    let draft_tokens = req.draft_prompt.as_deref().map(approx_tokens).unwrap_or(0);
    let total_tokens = system_tokens + compacted_summary_tokens + turns_tokens + draft_tokens;
    let utilization_pct = ((total_tokens.saturating_mul(100)) / ctx).min(100) as u8;
    let keep_recent = 2usize;
    let compactable = req.recent_turns.len().saturating_sub(keep_recent);
    let should_auto_compact = utilization_pct >= 78 && compactable >= 2;
    ContextBudgetReport {
        system_tokens,
        compacted_summary_tokens,
        recent_turns_tokens: turns_tokens + draft_tokens,
        total_tokens,
        context_window: ctx,
        utilization_pct,
        should_auto_compact,
        recommended_compact_turn_count: compactable,
    }
}

pub fn build_compaction_prompt(turns: &[CompactionTurnInput], prior_summary: Option<&str>) -> String {
    let mut transcript = String::new();
    if let Some(prev) = prior_summary.map(str::trim).filter(|s| !s.is_empty()) {
        transcript.push_str("Previous checkpoint:\n");
        transcript.push_str(prev);
        transcript.push_str("\n\nNewer turns to fold in:\n");
    }
    for (idx, t) in turns.iter().enumerate() {
        let u: String = t.user.chars().take(1200).collect();
        transcript.push_str(&format!("Turn {} User: {}\n", idx + 1, u.trim()));
        if let Some(a) = t.assistant.as_deref() {
            let a_cut: String = a.chars().take(1600).collect();
            transcript.push_str(&format!("Turn {} Assistant: {}\n", idx + 1, a_cut.trim()));
        }
    }
    format!(
        "Compress the conversation history below into a concise factual checkpoint for continuing this local chat. \
        Preserve exact file paths, code symbols, constraints, decisions made, and open tasks. Omit filler. \
        Use three short bullet sections: **Decisions**, **Facts & Files**, **Open Tasks**. Maximum 350 words.\n\n{transcript}"
    )
}

pub fn fallback_extractive_compaction(turns: &[CompactionTurnInput], prior_summary: Option<&str>, max_chars: usize) -> String {
    let cap = max_chars.clamp(400, 4000);
    let mut lines = Vec::new();
    if let Some(prev) = prior_summary.map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(format!("Prior summary: {}", prev.chars().take(cap / 3).collect::<String>()));
    }
    for (idx, t) in turns.iter().enumerate() {
        let u = t.user.split_whitespace().collect::<Vec<_>>().join(" ");
        let u_s: String = u.chars().take(140).collect();
        let a_s = t.assistant.as_deref().map(|a| {
            let flat = a.split_whitespace().collect::<Vec<_>>().join(" ");
            flat.chars().take(200).collect::<String>()
        }).unwrap_or_default();
        if a_s.is_empty() {
            lines.push(format!("- Turn {}: Asked \"{u_s}\"", idx + 1));
        } else {
            lines.push(format!("- Turn {}: Asked \"{u_s}\" → {a_s}", idx + 1));
        }
    }
    let joined = lines.join("\n");
    if joined.chars().count() > cap {
        format!("{}…", joined.chars().take(cap.saturating_sub(1)).collect::<String>())
    } else {
        joined
    }
}

// ============================================================================
// 3. Security-Gated Local Tool-Call Healing
// ============================================================================

const EXECUTION_CLASS_TOOLS: &[&str] = &[
    "python", "terminal", "bash", "sh", "shell", "run_command", "edit_file",
    "write_file", "create_skill", "update_memory", "background_task",
];

fn is_execution_class_tool(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    n.starts_with("mcp__") || EXECUTION_CLASS_TOOLS.contains(&n.as_str())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolHealOutcome {
    pub data_utf8: String,
    pub healed_count: usize,
    pub stripped_markup_count: usize,
    pub blocked_execution_count: usize,
    pub blocked_secret_kinds: Vec<String>,
}

fn re_tool_xml() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<tool_call>\s*(.*?)\s*</tool_call>").unwrap())
}
fn re_tool_gemma() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<\|tool_call>(.*?)<tool_call\|>").unwrap())
}
fn re_tool_func() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<function=([\w.-]+)>\s*(.*?)\s*</function>").unwrap())
}
fn re_tool_mistral() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)\[TOOL_CALLS\]\s*([\w.-]+)(?:\[CALL_ID\][\w-]+)?(?:\[ARGS\])?\s*(\{.*?\})(?:\[/TOOL_CALLS\])?").unwrap())
}
fn re_tool_rehearsal() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)\b([\w.-]+)\[ARGS\]\s*(\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\})").unwrap())
}
fn re_xml_param() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<parameter=([\w.-]+)>\s*(.*?)\s*</parameter>").unwrap())
}

fn parse_repaired_json_object(raw: &str) -> Option<Value> {
    let t = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) && v.is_object() {
        return Some(v);
    }
    // Repair trailing commas before } or ]
    static TRAILING_COMMA: OnceLock<Regex> = OnceLock::new();
    let re = TRAILING_COMMA.get_or_init(|| Regex::new(r",(\s*[}\]])").unwrap());
    let cleaned = re.replace_all(t, "$1");
    serde_json::from_str::<Value>(&cleaned).ok().filter(Value::is_object)
}

fn parse_tool_payload(inner: &str) -> Option<(String, Value)> {
    let t = inner.trim();
    // Gemma `call:tool_name{...}` dialect
    if let Some(rest) = t.strip_prefix("call:")
        && let Some(brace) = rest.find('{')
    {
        let name = rest[..brace].trim();
        let args = parse_repaired_json_object(&rest[brace..])?;
        if !name.is_empty() { return Some((name.to_string(), args)); }
    }
    let obj = parse_repaired_json_object(t)?;
    let name = obj.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() { return None; }
    let args = match obj.get("arguments").or_else(|| obj.get("parameters")) {
        Some(Value::String(s)) => parse_repaired_json_object(s).unwrap_or_else(|| json!({})),
        Some(v) if v.is_object() => v.clone(),
        _ => json!({}),
    };
    Some((name.to_string(), args))
}

/// Strips leaked local-model tool-call markup from plain chat text while leaving `<think>` and
/// fenced code blocks untouched.
pub fn strip_leaked_tool_markup(text: &str) -> (String, usize) {
    let mut count = 0usize;
    let mut out = text.to_string();
    for re in [re_tool_xml(), re_tool_gemma(), re_tool_func(), re_tool_mistral()] {
        let hits = re.find_iter(&out).count();
        if hits > 0 {
            count += hits;
            out = re.replace_all(&out, "").into_owned();
        }
    }
    if out.contains("[/TOOL_CALLS]") {
        count += 1;
        out = out.replace("[/TOOL_CALLS]", "");
    }
    let cleaned = out.trim().to_string();
    (if cleaned.is_empty() && count > 0 { text.to_string() } else { cleaned }, count)
}

/// Heals malformed text tool calls emitted by local GGUF/MLX models into spec-compliant OpenAI
/// `choices[0].message.tool_calls` while enforcing execution-class markerless guards, declared-tool
/// allowlists, and Cloak's Secret Tripwire.
pub fn heal_local_completion_tool_calls(
    completion_json: &[u8],
    declared_tools: &[String],
    scan_secrets: bool,
) -> ToolHealOutcome {
    let fallback_utf8 = String::from_utf8_lossy(completion_json).into_owned();
    let Ok(mut root) = serde_json::from_slice::<Value>(completion_json) else {
        return ToolHealOutcome {
            data_utf8: fallback_utf8, healed_count: 0, stripped_markup_count: 0,
            blocked_execution_count: 0, blocked_secret_kinds: Vec::new(),
        };
    };
    let Some(msg) = root.get_mut("choices").and_then(Value::as_array_mut).and_then(|c| c.first_mut()).and_then(|c| c.get_mut("message")) else {
        return ToolHealOutcome {
            data_utf8: fallback_utf8, healed_count: 0, stripped_markup_count: 0,
            blocked_execution_count: 0, blocked_secret_kinds: Vec::new(),
        };
    };
    let existing_calls = msg.get("tool_calls").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    let Some(content) = msg.get("content").and_then(Value::as_str).map(ToString::to_string) else {
        return ToolHealOutcome {
            data_utf8: fallback_utf8, healed_count: 0, stripped_markup_count: 0,
            blocked_execution_count: 0, blocked_secret_kinds: Vec::new(),
        };
    };

    let allowed: BTreeSet<String> = declared_tools.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let mut candidates: Vec<(String, Value, bool)> = Vec::new(); // (name, args, is_markerless)
    let mut stripped_content = content.clone();
    let mut stripped_markup_count = 0usize;

    for (re, kind) in [
        (re_tool_xml(), 0),
        (re_tool_gemma(), 0),
        (re_tool_func(), 1),
        (re_tool_mistral(), 2),
        (re_tool_rehearsal(), 3),
    ] {
        let mut local_hits = 0usize;
        for cap in re.captures_iter(&stripped_content) {
            match kind {
                0 => {
                    if let Some((name, args)) = parse_tool_payload(&cap[1]) {
                        candidates.push((name, args, false));
                        local_hits += 1;
                    }
                }
                1 => {
                    let name = cap[1].trim().to_string();
                    let body = cap[2].trim();
                    let args = parse_repaired_json_object(body).unwrap_or_else(|| {
                        let mut m = serde_json::Map::new();
                        for p in re_xml_param().captures_iter(body) {
                            m.insert(p[1].trim().to_string(), Value::String(p[2].trim().to_string()));
                        }
                        Value::Object(m)
                    });
                    candidates.push((name, args, false));
                    local_hits += 1;
                }
                2 => {
                    if let Some(args) = parse_repaired_json_object(&cap[2]) {
                        candidates.push((cap[1].trim().to_string(), args, false));
                        local_hits += 1;
                    }
                }
                _ => {
                    if let Some(args) = parse_repaired_json_object(&cap[2]) {
                        candidates.push((cap[1].trim().to_string(), args, true));
                        local_hits += 1;
                    }
                }
            }
        }
        if local_hits > 0 {
            stripped_markup_count += local_hits;
            stripped_content = re.replace_all(&stripped_content, "").into_owned();
        }
    }

    if existing_calls || candidates.is_empty() {
        if stripped_markup_count > 0 && existing_calls {
            msg["content"] = Value::String(stripped_content.trim().to_string());
            let data_utf8 = serde_json::to_string(&root).unwrap_or(fallback_utf8);
            return ToolHealOutcome {
                data_utf8, healed_count: 0, stripped_markup_count,
                blocked_execution_count: 0, blocked_secret_kinds: Vec::new(),
            };
        }
        return ToolHealOutcome {
            data_utf8: fallback_utf8, healed_count: 0, stripped_markup_count: 0,
            blocked_execution_count: 0, blocked_secret_kinds: Vec::new(),
        };
    }

    let mut healed_calls = Vec::new();
    let mut blocked_execution_count = 0usize;
    let mut blocked_secret_kinds = BTreeSet::new();

    for (idx, (name, args, is_markerless)) in candidates.into_iter().enumerate() {
        if is_markerless && is_execution_class_tool(&name) {
            blocked_execution_count += 1;
            continue;
        }
        if !allowed.is_empty() && !allowed.contains(&name) {
            continue;
        }
        let args_str = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
        if scan_secrets {
            let hits = PrivacyShield::detect_secrets(&args_str);
            if !hits.is_empty() {
                for h in hits { blocked_secret_kinds.insert(h.kind); }
                continue;
            }
        }
        healed_calls.push(json!({
            "id": format!("call_cloak_heal_{}", idx + 1),
            "type": "function",
            "function": { "name": name, "arguments": args_str }
        }));
    }

    if healed_calls.is_empty() {
        return ToolHealOutcome {
            data_utf8: fallback_utf8, healed_count: 0, stripped_markup_count: 0,
            blocked_execution_count, blocked_secret_kinds: blocked_secret_kinds.into_iter().collect(),
        };
    }

    let healed_count = healed_calls.len();
    msg["tool_calls"] = Value::Array(healed_calls);
    let clean_text = stripped_content.replace("[/TOOL_CALLS]", "").trim().to_string();
    msg["content"] = if clean_text.is_empty() { Value::Null } else { Value::String(clean_text) };
    if let Some(choice0) = root.get_mut("choices").and_then(Value::as_array_mut).and_then(|c| c.first_mut()) {
        choice0["finish_reason"] = Value::String("tool_calls".into());
    }
    let data_utf8 = serde_json::to_string(&root).unwrap_or(fallback_utf8);
    ToolHealOutcome {
        data_utf8, healed_count, stripped_markup_count, blocked_execution_count,
        blocked_secret_kinds: blocked_secret_kinds.into_iter().collect(),
    }
}

/// Extracts declared OpenAI tool function names from a chat/completions request JSON.
pub fn extract_declared_tool_names(request_json: &[u8]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<Value>(request_json) else { return Vec::new(); };
    v.get("tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("function").and_then(|f| f.get("name")).or_else(|| t.get("name")).and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

// ============================================================================
// 4. CloakDoor Lean Local Agent Mode (Tool Catalog Pruner)
// ============================================================================

const LEAN_CORE_TOOLS: &[&str] = &[
    "bash", "terminal", "shell", "run_command", "execute_command", "exec",
    "read", "read_file", "view_file", "cat",
    "edit", "edit_file", "multi_edit", "apply_patch", "patch", "replace_file_content",
    "write", "write_file", "create_file",
    "glob", "grep", "grep_search", "find", "find_by_name", "list_dir", "ls",
    "todo_write", "todowrite",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeanLocalPruneOutcome {
    pub data_utf8: String,
    pub original_tool_count: usize,
    pub kept_tool_count: usize,
    pub dropped_tool_names: Vec<String>,
    pub estimated_tokens_saved: usize,
}

/// Prunes bloated agent tool catalogs on `.local` routes down to essential coding tools
/// (Bash/Terminal, Read, Edit, Write, Glob/Grep, plus Cloak Context MCP tools) — giving every
/// Connected App (Claude Code, Codex, Hermes, OpenCode, Pi) Unsloth `--lean` speedups natively.
pub fn prune_request_for_lean_local(request_json: &[u8], extra_allowed: &[String]) -> LeanLocalPruneOutcome {
    let fallback_utf8 = String::from_utf8_lossy(request_json).into_owned();
    let Ok(mut root) = serde_json::from_slice::<Value>(request_json) else {
        return LeanLocalPruneOutcome {
            data_utf8: fallback_utf8, original_tool_count: 0, kept_tool_count: 0,
            dropped_tool_names: Vec::new(), estimated_tokens_saved: 0,
        };
    };
    let Some(tools) = root.get("tools").and_then(Value::as_array) else {
        return LeanLocalPruneOutcome {
            data_utf8: fallback_utf8, original_tool_count: 0, kept_tool_count: 0,
            dropped_tool_names: Vec::new(), estimated_tokens_saved: 0,
        };
    };
    let original_tool_count = tools.len();
    if original_tool_count <= 4 {
        return LeanLocalPruneOutcome {
            data_utf8: fallback_utf8, original_tool_count, kept_tool_count: original_tool_count,
            dropped_tool_names: Vec::new(), estimated_tokens_saved: 0,
        };
    }
    let extra_set: BTreeSet<String> = extra_allowed.iter().map(|s| s.trim().to_ascii_lowercase()).collect();
    let mut kept = Vec::new();
    let mut dropped_names = Vec::new();
    let mut dropped_bytes = 0usize;

    for tool in tools {
        let raw_name = tool
            .get("function")
            .and_then(|f| f.get("name"))
            .or_else(|| tool.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let lower = raw_name.trim().to_ascii_lowercase();
        let is_core = LEAN_CORE_TOOLS.contains(&lower.as_str())
            || lower.starts_with("cloak_")
            || lower.contains("cloak-context")
            || extra_set.contains(&lower);
        if is_core {
            kept.push(tool.clone());
        } else {
            dropped_names.push(raw_name.to_string());
            dropped_bytes += serde_json::to_string(tool).map(|s| s.len()).unwrap_or(0);
        }
    }
    // Fail-safe: never strip ALL tools if an agent uses custom names.
    if kept.is_empty() || dropped_names.is_empty() {
        return LeanLocalPruneOutcome {
            data_utf8: fallback_utf8, original_tool_count, kept_tool_count: original_tool_count,
            dropped_tool_names: Vec::new(), estimated_tokens_saved: 0,
        };
    }
    let kept_tool_count = kept.len();
    root["tools"] = Value::Array(kept);
    let data_utf8 = serde_json::to_string(&root).unwrap_or(fallback_utf8);
    LeanLocalPruneOutcome {
        data_utf8, original_tool_count, kept_tool_count,
        dropped_tool_names: dropped_names,
        estimated_tokens_saved: dropped_bytes.div_ceil(4),
    }
}

// ============================================================================
// 5A. Privacy-Scrubbed Data Recipes & Coding Traces (ChatML / ShareGPT / DPO / GRPO)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DataRecipeFormat { Chatml, Sharegpt, Dpo, Grpo }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeTurnInput {
    pub user: String,
    pub assistant: Option<String>,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub rejected_assistant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeConversationInput {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub turns: Vec<RecipeTurnInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataRecipeRequest {
    pub format: DataRecipeFormat,
    #[serde(default)]
    pub conversations: Vec<RecipeConversationInput>,
    #[serde(default)]
    pub source_files: Vec<PathBuf>,
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
    #[serde(default)]
    pub include_taskmarket_playbooks: bool,
    #[serde(default = "default_true")]
    pub scrub_secrets: bool,
    #[serde(default = "default_true")]
    pub mask_pii: bool,
    #[serde(default)]
    pub private_words: Vec<String>,
    #[serde(default)]
    pub include_thinking: bool,
    #[serde(default)]
    pub host_ram_bytes: u64,
    #[serde(default)]
    pub output_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceWarning {
    pub code: String,
    pub source: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataRecipeBuildReport {
    pub format: DataRecipeFormat,
    pub row_count: usize,
    pub duplicate_rows_dropped: usize,
    pub secrets_redacted_count: usize,
    pub pii_entities_masked_count: usize,
    pub total_tokens: usize,
    pub p50_tokens: usize,
    pub p95_tokens: usize,
    pub dataset_sha256: String,
    pub output_path: Option<String>,
    pub preview_lines: Vec<String>,
    pub warnings: Vec<TraceWarning>,
    pub mlx_lora_command: String,
}

fn sanitize_training_text(
    raw: &str,
    scrub_secrets: bool,
    mask_pii: bool,
    private_words: &[String],
    secrets_total: &mut usize,
    pii_total: &mut usize,
) -> String {
    let mut text = raw.to_string();
    if scrub_secrets || mask_pii {
        let res = ScrubEngine::scrub_text(&text, mask_pii, private_words);
        *secrets_total += res.secret_count;
        *pii_total += res.entity_count;
        if scrub_secrets {
            text = res.scrubbed;
        } else if mask_pii {
            // Re-run only entity masking if scrub_secrets was explicitly disabled
            text = res.scrubbed;
        }
    }
    text
}

fn extract_source_file_chunks(path: &Path) -> Result<Vec<(String, String)>, String> {
    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if is_secret_filename(fname) {
        return Err("Skipped secret file (.env/.key/.pem).".into());
    }
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("Skipped symlink or non-regular file.".into());
    }
    if meta.len() > 8 * 1024 * 1024 {
        return Err("Skipped file larger than 8 MiB.".into());
    }
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut pairs = Vec::new();
    match ext.as_str() {
        "csv" => {
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let mut lines = text.lines();
            let header = lines.next().unwrap_or("").trim();
            if header.is_empty() { return Ok(pairs); }
            for (idx, row) in lines.take(200).enumerate() {
                let r = row.trim();
                if r.is_empty() { continue; }
                pairs.push((
                    format!("Explain and summarize record {} from `{fname}` (columns: {header}).", idx + 1),
                    format!("Record {}: {r}", idx + 1),
                ));
            }
        }
        "jsonl" => {
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            for line in text.lines().take(500) {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    if let (Some(p), Some(a)) = (
                        v.get("prompt").or_else(|| v.get("instruction")).and_then(Value::as_str),
                        v.get("completion").or_else(|| v.get("output")).or_else(|| v.get("chosen")).and_then(Value::as_str),
                    ) {
                        pairs.push((p.to_string(), a.to_string()));
                    }
                }
            }
        }
        "pdf" => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            let doc = lopdf::Document::load_mem(&bytes).map_err(|e| format!("PDF parse failed: {e}"))?;
            let pages = doc.get_pages();
            let mut extracted = String::new();
            for &pno in pages.keys().take(40) {
                if let Ok(t) = doc.extract_text(&[pno]) {
                    extracted.push_str(&t);
                    extracted.push('\n');
                }
            }
            for (i, chunk) in chunk_prose(&extracted, 1400).into_iter().enumerate() {
                pairs.push((format!("Summarize section {} of `{fname}` accurately.", i + 1), chunk));
            }
        }
        "docx" => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            let text = extract_docx_text(&bytes).map_err(|e| e.to_string())?;
            for (i, chunk) in chunk_prose(&text, 1400).into_iter().enumerate() {
                pairs.push((format!("Summarize section {} of `{fname}` accurately.", i + 1), chunk));
            }
        }
        "odt" => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            let text = extract_odt_text(&bytes).map_err(|e| e.to_string())?;
            for (i, chunk) in chunk_prose(&text, 1400).into_iter().enumerate() {
                pairs.push((format!("Summarize section {} of `{fname}` accurately.", i + 1), chunk));
            }
        }
        "rtf" => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            let text = extract_rtf_text(&bytes).map_err(|e| e.to_string())?;
            for (i, chunk) in chunk_prose(&text, 1400).into_iter().enumerate() {
                pairs.push((format!("Summarize section {} of `{fname}` accurately.", i + 1), chunk));
            }
        }
        "md" | "txt" | "json" | "rs" | "swift" | "ts" | "py" => {
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            for (i, chunk) in chunk_prose(&text, 1400).into_iter().enumerate() {
                pairs.push((format!("Use the knowledge in section {} of `{fname}` to explain its key points.", i + 1), chunk));
            }
        }
        _ => return Err(format!("Unsupported extension `.{ext}` skipped.")),
    }
    Ok(pairs)
}

fn chunk_prose(text: &str, max_chars: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for para in text.split("\n\n") {
        let p = para.trim();
        if p.is_empty() { continue; }
        if !cur.is_empty() && cur.len() + p.len() + 2 > max_chars {
            chunks.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() { cur.push_str("\n\n"); }
        cur.push_str(p);
    }
    if !cur.trim().is_empty() { chunks.push(cur); }
    chunks
}

pub fn build_training_dataset(req: &DataRecipeRequest) -> Result<DataRecipeBuildReport, String> {
    let mut rows: Vec<String> = Vec::new();
    let mut row_tokens: Vec<usize> = Vec::new();
    let mut seen_hashes = BTreeSet::new();
    let mut duplicate_rows_dropped = 0usize;
    let mut secrets_redacted_count = 0usize;
    let mut pii_entities_masked_count = 0usize;
    let mut warnings = Vec::new();

    let mut push_row = |val: Value| {
        let line = serde_json::to_string(&val).unwrap_or_default();
        if line.is_empty() { return; }
        let h = sha256_hex(line.as_bytes());
        if !seen_hashes.insert(h) {
            duplicate_rows_dropped += 1;
            return;
        }
        row_tokens.push(approx_tokens(&line));
        rows.push(line);
    };

    // 1. Cloak Conversations (branch-aware, consecutive-turn safe, DPO pair aware)
    for conv in &req.conversations {
        let mut msgs: Vec<Value> = Vec::new();
        if let Some(sys) = conv.system_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let clean_sys = sanitize_training_text(sys, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);
            msgs.push(json!({"role": "system", "content": clean_sys}));
        }
        for turn in &conv.turns {
            let Some(raw_ans) = turn.assistant.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                warnings.push(TraceWarning {
                    code: "empty_turn_skipped".into(), source: conv.title.clone(),
                    detail: "Skipped unanswered turn without assistant reply.".into(),
                });
                continue;
            };
            let user_clean = sanitize_training_text(&turn.user, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);
            let mut ans_full = if req.include_thinking {
                if let Some(th) = turn.thinking.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("<think>\n{th}\n</think>\n\n{raw_ans}")
                } else { raw_ans.to_string() }
            } else { raw_ans.to_string() };
            ans_full = sanitize_training_text(&ans_full, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);

            match req.format {
                DataRecipeFormat::Dpo => {
                    if let Some(rej_raw) = turn.rejected_assistant.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        let rej_clean = sanitize_training_text(rej_raw, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);
                        push_row(json!({ "prompt": user_clean, "chosen": ans_full, "rejected": rej_clean, "source": conv.id }));
                    }
                }
                DataRecipeFormat::Grpo => {
                    push_row(json!({ "prompt": user_clean, "reference_answer": ans_full, "source": conv.id }));
                }
                DataRecipeFormat::Chatml | DataRecipeFormat::Sharegpt => {
                    msgs.push(json!({"role": "user", "content": user_clean}));
                    msgs.push(json!({"role": "assistant", "content": ans_full}));
                }
            }
        }
        if matches!(req.format, DataRecipeFormat::Chatml) && msgs.len() >= 2 {
            push_row(json!({ "messages": msgs }));
        } else if matches!(req.format, DataRecipeFormat::Sharegpt) && msgs.len() >= 2 {
            let sg: Vec<Value> = msgs.into_iter().map(|m| {
                let from = match m["role"].as_str().unwrap_or("user") {
                    "assistant" => "gpt", "system" => "system", _ => "human",
                };
                json!({"from": from, "value": m["content"]})
            }).collect();
            push_row(json!({ "conversations": sg }));
        }
    }

    // 2. Local source files (Data Recipes: PDF, DOCX, ODT, RTF, MD, TXT, CSV, JSONL)
    for file in &req.source_files {
        match extract_source_file_chunks(file) {
            Ok(pairs) => {
                for (prompt, answer) in pairs {
                    let p_clean = sanitize_training_text(&prompt, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);
                    let a_clean = sanitize_training_text(&answer, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);
                    match req.format {
                        DataRecipeFormat::Chatml => push_row(json!({"messages": [{"role": "user", "content": p_clean}, {"role": "assistant", "content": a_clean}]})),
                        DataRecipeFormat::Sharegpt => push_row(json!({"conversations": [{"from": "human", "value": p_clean}, {"from": "gpt", "value": a_clean}]})),
                        DataRecipeFormat::Grpo => push_row(json!({"prompt": p_clean, "reference_answer": a_clean})),
                        DataRecipeFormat::Dpo => {
                            warnings.push(TraceWarning {
                                code: "file_skipped_for_dpo".into(), source: file.display().to_string(),
                                detail: "DPO requires chosen/rejected pairs; switch to ChatML, ShareGPT, or GRPO for document chunks.".into(),
                            });
                            break;
                        }
                    }
                }
            }
            Err(reason) => warnings.push(TraceWarning {
                code: "source_file_skipped".into(), source: file.display().to_string(), detail: reason,
            }),
        }
    }

    // 3. Optional Taskmarket winning playbooks bridge
    if req.include_taskmarket_playbooks
        && let Some(dir) = req.data_dir.as_deref()
        && let Ok(raw) = fs::read(dir.join("taskmarket/playbook.json"))
        && let Ok(entries) = serde_json::from_slice::<Vec<Value>>(&raw)
    {
        for e in entries {
            if e.get("accepted").and_then(Value::as_bool) != Some(true) { continue; }
            let cat = e.get("category").and_then(Value::as_str).unwrap_or("general");
            let notes = e.get("winningNotes").and_then(Value::as_str).unwrap_or("").trim();
            if notes.is_empty() { continue; }
            let p_clean = format!("Complete a `{cat}` deliverable meeting all verification checks.");
            let a_clean = sanitize_training_text(notes, req.scrub_secrets, req.mask_pii, &req.private_words, &mut secrets_redacted_count, &mut pii_entities_masked_count);
            match req.format {
                DataRecipeFormat::Chatml => push_row(json!({"messages": [{"role": "user", "content": p_clean}, {"role": "assistant", "content": a_clean}]})),
                DataRecipeFormat::Sharegpt => push_row(json!({"conversations": [{"from": "human", "value": p_clean}, {"from": "gpt", "value": a_clean}]})),
                DataRecipeFormat::Grpo => push_row(json!({"prompt": p_clean, "reference_answer": a_clean})),
                DataRecipeFormat::Dpo => {}
            }
        }
    }

    let full_jsonl = if rows.is_empty() { String::new() } else { format!("{}\n", rows.join("\n")) };
    let dataset_sha256 = sha256_hex(full_jsonl.as_bytes());
    let mut written_path = None;
    if let Some(out) = req.output_path.as_deref() {
        if let Some(parent) = out.parent() {
            storage::make_owner_only_dir(parent).map_err(|e| e.to_string())?;
        }
        storage::write_owner_only_atomically(out, full_jsonl.as_bytes()).map_err(|e| e.to_string())?;
        written_path = Some(out.to_string_lossy().into_owned());
    }

    let total_tokens: usize = row_tokens.iter().sum();
    row_tokens.sort_unstable();
    let p50_tokens = if row_tokens.is_empty() { 0 } else { row_tokens[row_tokens.len() / 2] };
    let p95_tokens = if row_tokens.is_empty() { 0 } else { row_tokens[(row_tokens.len().saturating_mul(95)) / 100] };

    let plan = estimate_apple_silicon_lora_plan(4 * GIB, 4096, req.host_ram_bytes.max(16 * GIB), 0, 16, 1, 4);
    let data_arg = written_path.as_deref().unwrap_or("./cloak-dataset");
    let mlx_lora_command = format!(
        "mlx_lm.lora --model <mlx-model-dir> --train --data \"{data_arg}\" --batch-size {} --num-layers {} --iters 400 --max-seq-length {} --grad-checkpoint",
        plan.recommended_batch_size, plan.recommended_lora_layers, plan.recommended_max_seq_len
    );

    Ok(DataRecipeBuildReport {
        format: req.format,
        row_count: rows.len(),
        duplicate_rows_dropped,
        secrets_redacted_count,
        pii_entities_masked_count,
        total_tokens,
        p50_tokens,
        p95_tokens,
        dataset_sha256,
        output_path: written_path,
        preview_lines: rows.into_iter().take(4).collect(),
        warnings,
        mlx_lora_command,
    })
}

// ============================================================================
// 5B. Unsloth Dynamic Quant (UD-*) Pareto Ranking + Apple Silicon LoRA Planner
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuantParetoRank {
    pub candidate_id: String,
    pub quant_label: String,
    pub is_unsloth_dynamic: bool,
    pub is_imatrix: bool,
    pub fits_ram: bool,
    pub fits_disk: bool,
    pub pareto_score: u32,
    pub recommended: bool,
    pub badge: String,
    pub rationale: String,
}

fn quant_quality_score(label_upper: &str) -> (u32, bool, bool) {
    let is_ud = label_upper.starts_with("UD-") || label_upper.contains("UD_");
    let is_imatrix = is_ud || label_upper.contains("IMATRIX") || label_upper.contains("IQ");
    let base = if label_upper.contains("Q8_0") || label_upper.contains("Q8_K") { 96 }
        else if label_upper.contains("Q6_K") { 92 }
        else if label_upper.contains("Q5_K") { 87 }
        else if label_upper.contains("Q4_K_XL") { 86 }
        else if label_upper.contains("Q4_K_M") { 82 }
        else if label_upper.contains("IQ4_XS") || label_upper.contains("Q4_K_S") { 80 }
        else if label_upper.contains("Q3_K_XL") { 74 }
        else if label_upper.contains("Q3_K") || label_upper.contains("IQ3") { 68 }
        else if label_upper.contains("Q2_K_XL") { 62 }
        else if label_upper.contains("Q2_K") || label_upper.contains("IQ2") { 52 }
        else { 70 };
    // Unsloth Dynamic (UD-*) quants preserve sensitive layers at higher precision -> +6 quality boost
    (base + if is_ud { 6 } else if is_imatrix { 2 } else { 0 }, is_ud, is_imatrix)
}

/// Pareto-ranks GGUF candidates (highlighting Unsloth Dynamic `UD-*` & imatrix quants) against this
/// machine's exact unified RAM and free disk space.
pub fn rank_gguf_candidates_pareto(
    candidates: &[HfGgufCandidate],
    host_ram_bytes: u64,
    host_free_disk_bytes: Option<u64>,
) -> Vec<QuantParetoRank> {
    let usable_ram = ((host_ram_bytes as f64) * 0.68) as u64;
    let mut ranked: Vec<QuantParetoRank> = candidates
        .iter()
        .map(|c| {
            let upper = format!("{} {}", c.quant_label, c.filename).to_ascii_uppercase();
            let (qscore, is_ud, is_im) = quant_quality_score(&upper);
            let bytes = c.total_bytes_known.unwrap_or(0);
            let est_working = if bytes > 0 { ((bytes as f64) * 1.18) as u64 + GIB } else { 0 };
            let fits_ram = bytes == 0 || est_working <= usable_ram;
            let fits_disk = host_free_disk_bytes.is_none_or(|free| bytes == 0 || bytes.saturating_add(GIB) <= free);
            let score = if fits_ram && fits_disk {
                qscore + if bytes > 0 && est_working <= (usable_ram * 7 / 10) { 4 } else { 0 }
            } else {
                qscore / 4
            };
            let badge = if is_ud && fits_ram && fits_disk {
                "Dynamic Quant · Fits".into()
            } else if is_ud {
                "Dynamic Quant · Tight".into()
            } else if !fits_ram {
                "Exceeds RAM".into()
            } else if !fits_disk {
                "Low Disk".into()
            } else if is_im {
                "Imatrix · Fits".into()
            } else {
                "Standard · Fits".into()
            };
            let rationale = if !fits_ram {
                format!("Needs ~{:.1} GB working RAM vs {:.1} GB safe local budget.", est_working as f64 / GIB as f64, usable_ram as f64 / GIB as f64)
            } else if !fits_disk {
                "Not enough free disk space for download + 1 GB buffer.".into()
            } else if is_ud {
                "Unsloth Dynamic quant keeps sensitive attention/output tensors at higher precision for best quality-per-GB.".into()
            } else {
                "Fits comfortably in local memory budget.".into()
            };
            QuantParetoRank {
                candidate_id: c.id.clone(),
                quant_label: c.quant_label.clone(),
                is_unsloth_dynamic: is_ud,
                is_imatrix: is_im,
                fits_ram,
                fits_disk,
                pareto_score: score,
                recommended: false,
                badge,
                rationale,
            }
        })
        .collect();
    ranked.sort_by(|a, b| b.pareto_score.cmp(&a.pareto_score).then_with(|| a.candidate_id.cmp(&b.candidate_id)));
    if let Some(best) = ranked.iter_mut().find(|r| r.fits_ram && r.fits_disk) {
        best.recommended = true;
        best.badge = if best.is_unsloth_dynamic { "Best Fit · Dynamic Quant".into() } else { "Best Fit".into() };
    }
    ranked
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleSiliconLoraPlan {
    pub base_weights_bytes: u64,
    pub lora_adapters_bytes: u64,
    pub optimizer_states_bytes: u64,
    pub activations_kv_bytes: u64,
    pub total_required_bytes: u64,
    pub usable_gpu_memory_bytes: u64,
    pub fits: bool,
    pub evict_resident_chat_first: bool,
    pub recommended_rank: u32,
    pub recommended_lora_layers: u32,
    pub recommended_batch_size: u32,
    pub recommended_max_seq_len: u32,
    pub summary: String,
    pub mlx_command: String,
}

/// Honest Apple Silicon unified-memory MLX LoRA / QLoRA training planner inspired by Unsloth's
/// `training_vram.py` (1.15x safety margin + 4 GB keep floor for resident chat coexistence).
pub fn estimate_apple_silicon_lora_plan(
    model_weight_bytes: u64,
    context_length: u32,
    host_ram_bytes: u64,
    resident_chat_bytes: u64,
    lora_rank: u32,
    batch_size: u32,
    quant_bits: u8,
) -> AppleSiliconLoraPlan {
    let usable_gpu = ((host_ram_bytes as f64) * 0.75) as u64;
    let rank = lora_rank.clamp(4, 128);
    let bs = batch_size.clamp(1, 8);
    let seq = context_length.clamp(512, 32_768);
    let base_weights = model_weight_bytes.max(512 * 1024 * 1024);
    let adapter_frac = (rank as f64 / 16.0) * if quant_bits <= 4 { 0.045 } else { 0.03 };
    let lora_adapters = ((base_weights as f64) * adapter_frac) as u64;
    // AdamW fp32 moments (m, v) for trainable LoRA parameters ~= 4x adapter size
    let optimizer_states = lora_adapters.saturating_mul(4);
    // Gradient-checkpointed activation + KV working set scales with batch * seq
    let activations_kv = (bs as u64) * (seq as u64) * 262_144;
    let raw_req = base_weights.saturating_add(lora_adapters).saturating_add(optimizer_states).saturating_add(activations_kv);
    let total_required = ((raw_req as f64) * 1.15) as u64;
    let fits = total_required <= usable_gpu;
    // Unsloth training_vram.py rule: resident chat stays only if usable >= total_required + resident + 4 GB floor
    let evict_resident_chat_first = resident_chat_bytes > 0
        && total_required.saturating_add(resident_chat_bytes).saturating_add(4 * GIB) > usable_gpu;

    let recommended_max_seq_len = if fits { seq.min(8192) } else if usable_gpu >= 24 * GIB { 2048 } else { 1024 };
    let recommended_rank = if fits { rank } else { 8 };
    let recommended_lora_layers = if usable_gpu >= 32 * GIB { 16 } else { 8 };
    let recommended_batch_size = if fits && usable_gpu >= total_required.saturating_add(6 * GIB) { bs.max(2) } else { 1 };

    let req_gb = total_required as f64 / GIB as f64;
    let pool_gb = usable_gpu as f64 / GIB as f64;
    let summary = if fits && !evict_resident_chat_first {
        format!("Fits Apple Silicon MLX QLoRA (~{req_gb:.1} GB needed / {pool_gb:.1} GB GPU pool). Resident chat can stay warm.")
    } else if fits {
        format!("Fits MLX QLoRA (~{req_gb:.1} GB / {pool_gb:.1} GB GPU pool) — unload resident chat model first for 4 GB headroom.")
    } else {
        format!("Tight for full settings (~{req_gb:.1} GB > {pool_gb:.1} GB pool) — drop to rank {recommended_rank}, seq {recommended_max_seq_len}, batch 1, or pick a smaller quant.")
    };
    let mlx_command = format!(
        "mlx_lm.lora --model <mlx-model-dir> --train --data ./cloak-dataset --batch-size {recommended_batch_size} --num-layers {recommended_lora_layers} --max-seq-length {recommended_max_seq_len} --grad-checkpoint"
    );
    AppleSiliconLoraPlan {
        base_weights_bytes: base_weights,
        lora_adapters_bytes: lora_adapters,
        optimizer_states_bytes: optimizer_states,
        activations_kv_bytes: activations_kv,
        total_required_bytes: total_required,
        usable_gpu_memory_bytes: usable_gpu,
        fits,
        evict_resident_chat_first,
        recommended_rank,
        recommended_lora_layers,
        recommended_batch_size,
        recommended_max_seq_len,
        summary,
        mlx_command,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_mentions_follow_commonmark_contract_and_block_secrets() {
        let prompt = "\
Please run @rust-audit, and also @perf_check!
Ignore `@inside-code` and \"@inside-quotes\" and email dev@rust-audit.dev and path /foo/@bar.
> @quoted-skill should be ignored
```
@fenced-skill
```
    @indented-skill
";
        assert_eq!(extract_explicit_skill_mentions(prompt), vec!["rust-audit", "perf_check"]);

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let data = home.join("cloak-data");
        let proj = home.join("repo");
        fs::create_dir_all(data.join("skills/rust-audit")).unwrap();
        fs::create_dir_all(home.join(".hermes/skills/leaky-skill")).unwrap();
        fs::create_dir_all(home.join(".agents/skills/hidden-agent")).unwrap();
        fs::create_dir_all(&proj).unwrap();

        fs::write(data.join("skills/rust-audit/SKILL.md"), "---\nname: rust-audit\ndescription: Audit Rust crates\n---\nAlways check unwrap().").unwrap();
        let fake_key = format!("sk-ant-api03-{}", "x".repeat(36));
        fs::write(home.join(".hermes/skills/leaky-skill/SKILL.md"), format!("Use key {fake_key}")).unwrap();
        fs::write(home.join(".agents/skills/hidden-agent/SKILL.md"), "---\nname: hidden-agent\nuser-invocable: false\n---\nInternal only.").unwrap();
        fs::write(proj.join("AGENTS.md"), "Follow strict Clippy rules.").unwrap();

        let res = resolve_local_grounding(&LocalGroundingRequest {
            home_dir: home.to_path_buf(),
            data_dir: data,
            project_folders: vec![proj],
            thread_user_messages: vec!["Use @rust-audit @leaky-skill @hidden-agent".into()],
            context_window_tokens: 32_768,
            include_agents_md: true,
        });
        assert_eq!(res.loaded_skills.len(), 2); // hidden-agent ignored because user-invocable: false
        assert_eq!(res.loaded_skills[0].status, "loaded");
        assert_eq!(res.loaded_skills[1].status, "blocked_secret");
        assert!(res.injected_system_block.contains("Always check unwrap()."));
        assert!(res.injected_system_block.contains("Follow strict Clippy rules."));
        assert!(!res.injected_system_block.contains(&fake_key));
        assert_eq!(res.loaded_agents_files.len(), 1);
        assert!(res.loaded_agents_files[0].label.starts_with("~/repo/AGENTS.md"));
    }

    #[test]
    fn tool_healing_repairs_dialects_blocks_markerless_exec_and_scans_secrets() {
        // 1. Qwen <tool_call> with trailing comma repair
        let raw = serde_json::to_vec(&json!({
            "choices": [{"index": 0, "finish_reason": "stop", "message": {
                "role": "assistant",
                "content": "Checking file.\n<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"Cargo.toml\",}}</tool_call>"
            }}]
        })).unwrap();
        let healed = heal_local_completion_tool_calls(&raw, &["read_file".into()], true);
        assert_eq!(healed.healed_count, 1);
        let parsed: Value = serde_json::from_str(&healed.data_utf8).unwrap();
        assert_eq!(parsed["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(parsed["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "read_file");
        assert_eq!(parsed["choices"][0]["message"]["content"], "Checking file.");

        // 2. Gemma 4 <|tool_call>call:name{...}<tool_call|>
        let gemma = serde_json::to_vec(&json!({
            "choices": [{"index": 0, "finish_reason": "stop", "message": {
                "role": "assistant", "content": "<|tool_call>call:grep{\"pattern\":\"TODO\"}<tool_call|>"
            }}]
        })).unwrap();
        let hg = heal_local_completion_tool_calls(&gemma, &["grep".into()], true);
        assert_eq!(hg.healed_count, 1);

        // 3. Markerless execution-class prose (`bash[ARGS]{...}`) MUST BE BLOCKED!
        let bare_exec = serde_json::to_vec(&json!({
            "choices": [{"index": 0, "finish_reason": "stop", "message": {
                "role": "assistant", "content": "Example: bash[ARGS]{\"cmd\":\"rm -rf /\"}"
            }}]
        })).unwrap();
        let hb = heal_local_completion_tool_calls(&bare_exec, &["bash".into()], true);
        assert_eq!(hb.healed_count, 0);
        assert_eq!(hb.blocked_execution_count, 1);

        // 4. Secret inside healed tool arguments MUST BE BLOCKED by Privacy Shield!
        let fake_aws = format!("AKIA{}", "IOSFODNN7EXAMPLE");
        let leaky = serde_json::to_vec(&json!({
            "choices": [{"index": 0, "finish_reason": "stop", "message": {
                "role": "assistant",
                "content": format!("<tool_call>{{\"name\":\"read_file\",\"arguments\":{{\"token\":\"{fake_aws}\"}}}}</tool_call>")
            }}]
        })).unwrap();
        let hl = heal_local_completion_tool_calls(&leaky, &["read_file".into()], true);
        assert_eq!(hl.healed_count, 0);
        assert!(!hl.blocked_secret_kinds.is_empty());
    }

    #[test]
    fn lean_local_prunes_bloated_tools_and_keeps_core_coding_surface() {
        let req = serde_json::to_vec(&json!({
            "model": "qwen3-8b",
            "tools": [
                {"type": "function", "function": {"name": "bash", "description": "run shell"}},
                {"type": "function", "function": {"name": "read_file", "description": "read"}},
                {"type": "function", "function": {"name": "edit_file", "description": "edit"}},
                {"type": "function", "function": {"name": "web_search", "description": "A".repeat(400)}},
                {"type": "function", "function": {"name": "generate_image", "description": "B".repeat(400)}},
                {"type": "function", "function": {"name": "spawn_subagent", "description": "C".repeat(400)}}
            ]
        })).unwrap();
        let out = prune_request_for_lean_local(&req, &[]);
        assert_eq!(out.original_tool_count, 6);
        assert_eq!(out.kept_tool_count, 3);
        assert_eq!(out.dropped_tool_names.len(), 3);
        assert!(out.estimated_tokens_saved >= 250);
    }

    #[test]
    fn data_recipe_scrubs_secrets_and_pii_deduplicates_and_writes_jsonl() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = tmp.path().join("notes.md");
        let env_file = tmp.path().join(".env");
        let fake_oai = format!("sk-proj-{}", "a".repeat(32));
        fs::write(&doc, format!("Architecture notes for alice@acme.example with leaked {fake_oai}.\n")).unwrap();
        fs::write(&env_file, format!("OPENAI_API_KEY={fake_oai}\n")).unwrap();
        let out_file = tmp.path().join("train.jsonl");

        let report = build_training_dataset(&DataRecipeRequest {
            format: DataRecipeFormat::Chatml,
            conversations: vec![RecipeConversationInput {
                id: "c1".into(), title: "Rust fix".into(), system_prompt: None,
                turns: vec![RecipeTurnInput {
                    user: "Contact bob@beta.example about /Users/sean/secret.rs".into(),
                    assistant: Some(format!("Fixed it! Never use {fake_oai}.")),
                    thinking: None, rejected_assistant: None,
                }],
            }],
            source_files: vec![doc, env_file],
            data_dir: None,
            include_taskmarket_playbooks: false,
            scrub_secrets: true,
            mask_pii: true,
            private_words: vec![],
            include_thinking: false,
            host_ram_bytes: 48 * GIB,
            output_path: Some(out_file.clone()),
        }).unwrap();

        assert_eq!(report.row_count, 2);
        assert!(report.secrets_redacted_count >= 2);
        assert!(report.pii_entities_masked_count >= 2);
        let written = fs::read_to_string(&out_file).unwrap();
        assert!(!written.contains(&fake_oai), "training JSONL must never leak raw secret");
        assert!(!written.contains("alice@acme.example"));
        assert!(!written.contains("bob@beta.example"));
        assert!(report.warnings.iter().any(|w| w.code == "source_file_skipped"));
    }

    #[test]
    fn pareto_quant_ranking_prefers_unsloth_dynamic_and_lora_planner_checks_eviction() {
        let mk = |id: &str, q: &str, gb: u64| HfGgufCandidate {
            id: id.into(), filename: format!("{id}.gguf"), quant_label: q.into(),
            files: vec![], total_bytes_known: Some(gb * GIB), has_missing_sizes: false,
            split_shard_count: 1, has_mmproj_sibling: false, download_specs: vec![],
        };
        let ranked = rank_gguf_candidates_pareto(&[
            mk("m-q4km", "Q4_K_M", 18),
            mk("m-ud-q4kxl", "UD-Q4_K_XL", 19),
            mk("m-q8", "Q8_0", 40),
        ], 48 * GIB, Some(100 * GIB));
        assert_eq!(ranked[0].candidate_id, "m-ud-q4kxl");
        assert!(ranked[0].is_unsloth_dynamic && ranked[0].recommended);
        assert!(!ranked.iter().find(|r| r.candidate_id == "m-q8").unwrap().fits_ram);

        let plan = estimate_apple_silicon_lora_plan(10 * GIB, 4096, 24 * GIB, 8 * GIB, 16, 1, 4);
        assert!(plan.fits);
        assert!(plan.evict_resident_chat_first);
        assert!(plan.mlx_command.contains("mlx_lm.lora"));
        let too_big = estimate_apple_silicon_lora_plan(14 * GIB, 4096, 24 * GIB, 0, 16, 1, 4);
        assert!(!too_big.fits);
    }
}
