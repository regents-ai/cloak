//! Local AI Wave 2 (#6–#11):
//! - #6: Thinking Budget Control, Mid-Stream Cut-Thought & Repetition-Loop Circuit Breaker
//! - #7: Zero-Copy Local Weight Adoption & Cross-Agent Scrubbed Session Importer
//! - #8: Encrypted Per-Chat KV-State Swapping & Prompt-Cache Prefix Boundary Inspector
//! - #9: Supervised Apple Silicon MLX LoRA Trainer Controller (QoS + Step-1 ETA + Early Stop)
//! - #10: Scheduled Private Local Routines & Policy-Gated Local AI MCP Dispatcher
//! - #11: Self-Qualifying Speculative Decoding (Tokenizer-Exact Pairing + A/B tok/s Gate)
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use crate::encrypted_kv_cache::{DEFAULT_KV_CACHE_MAX_BYTES, EncryptedKvCache, KvCacheKeyMode};
use crate::gguf::parse_gguf_header_path;
use crate::local_ai_power::{ RecipeConversationInput, RecipeTurnInput, estimate_apple_silicon_lora_plan, is_secret_filename, render_mlx_lora_config_yaml, };
use crate::local_models_studio::{ ArtifactFormat, ArtifactProvenance, EndpointHealthState, ExecutionProfile, ModelArtifact, PinnedArtifactStore, build_loopback_http_client,
    execute_streaming_chat_probe, has_gguf_magic, inspect_local_gguf_file, inspect_local_mlx_dir,
    is_apple_silicon_host, is_runnable_gguf_weight_path, is_strict_loopback_endpoint,
    is_verified_ollama_gguf_blob, probe_loopback_health, resolve_cache_entry_file,
};
use crate::memory_governor::physical_usable_budget_bytes;
use crate::model_matrix::{ModelMatrixStore, detect_host_machine_spec, resolve_machine_model_matrix};
use crate::models::detect_system_memory_gib;
use crate::privacy_shield::PrivacyShield;
use crate::scrub_engine::ScrubEngine;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use crate::trust_bundle::sha256_hex;
// #6: Reasoning Budget, Mid-Stream Cut-Thought & Repetition-Loop Circuit Breaker
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RepetitionGuardResult {
    pub loop_detected: bool, pub cleaned_text: String, pub trimmed_tokens: usize, pub reason: Option<String>,
    pub suggested_presence_penalty: Option<f32>, }
/// Applies a per-app or per-request thinking token budget onto OpenAI or Anthropic local payloads.
pub fn apply_thinking_budget_to_request(request_json: &[u8], budget_tokens: Option<u32>) -> (Vec<u8>, bool) {
    let Some(budget) = budget_tokens else { return (request_json.to_vec(), false); };
    let Ok(mut root) = serde_json::from_slice::<Value>(request_json) else { return (request_json.to_vec(), false); };
    let Some(obj) = root.as_object_mut() else { return (request_json.to_vec(), false); };
    let is_anthropic = obj.contains_key("anthropic_version") || obj.contains_key("thinking");
    if budget == 0 { obj.insert("reasoning_effort".into(), json!("none"));
        let kwargs = obj.entry("chat_template_kwargs").or_insert_with(|| json!({}));
        if let Some(m) = kwargs.as_object_mut() { m.insert("enable_thinking".into(), json!(false)); }
        if is_anthropic { obj.insert("thinking".into(), json!({"type": "disabled"})); } } else {
        obj.insert("reasoning_max_tokens".into(), json!(budget));
        let kwargs = obj.entry("chat_template_kwargs").or_insert_with(|| json!({}));
        if let Some(m) = kwargs.as_object_mut() { m.insert("enable_thinking".into(), json!(true));
            m.insert("thinking_budget".into(), json!(budget)); }
        if is_anthropic { obj.insert("thinking".into(), json!({"type": "enabled", "budget_tokens": budget.max(1024)})); } }
    serde_json::to_vec(&root).map(|b| (b, true)).unwrap_or_else(|_| (request_json.to_vec(), false)) }
/// Closes an active `<think>` / `<|thought|>` block so local inference can jump straight to the answer.
pub fn build_cut_thought_continuation(partial: &str) -> String { let trimmed = partial.trim_end();
    if trimmed.contains("<think>") && !trimmed.contains("</think>") { format!("{trimmed}\n</think>\n\n")
    } else if trimmed.contains("<|thought|>") && !trimmed.contains("<|/thought|>") { format!("{trimmed}\n<|/thought|>\n\n")
    } else if trimmed.is_empty() { "<think>\n</think>\n\n".into() } else { format!("<think>\n{trimmed}\n</think>\n\n") } }
/// Detects degenerate n-gram or repeated-line echo loops and cleanly trims runaway output.
pub fn detect_and_trim_repetition_loop(text: &str) -> RepetitionGuardResult { let clean = |cleaned: String, reason: String| {
        let trimmed_chars = text.len().saturating_sub(cleaned.len()); RepetitionGuardResult {
            loop_detected: true, cleaned_text: cleaned.trim_end().to_string(),
            trimmed_tokens: trimmed_chars.div_ceil(4), reason: Some(reason), suggested_presence_penalty: Some(0.6), }
    };
    // 1. Check repeated non-trivial lines (>= 24 chars appearing >= 3 times).
    let mut line_counts: HashMap<String, usize> = HashMap::new(); let mut kept_lines = Vec::new();
    for line in text.lines() { let norm = line.trim().to_ascii_lowercase();
        if norm.len() >= 24 { let c = line_counts.entry(norm).or_insert(0); *c += 1;
            if *c >= 3 { return clean(kept_lines.join("\n"), "repeated line echo (>=3x)".into()); } }
        kept_lines.push(line); }
    // 2. Check consecutive repeated word n-grams (window 4..=12, >= 4 consecutive repeats).
    let words: Vec<(usize, &str)> = text.split_whitespace().map(|w| (w.as_ptr() as usize - text.as_ptr() as usize, w)).collect();
    if words.len() >= 20 { for win in 4..=12usize { if words.len() < win * 4 { continue; }
            for start in 0..=(words.len() - win * 4) { let mut reps = 1usize;
                while start + (reps + 1) * win <= words.len() {
                    let same = (0..win).all(|k| words[start + k].1.eq_ignore_ascii_case(words[start + reps * win + k].1));
                    if !same { break; }
                    reps += 1; }
                if reps >= 4 { let cut_byte = words[start + win].0;
                    return clean(text[..cut_byte].to_string(), format!("{win}-word phrase echoed {reps}x")); } } } }
    RepetitionGuardResult { loop_detected: false, cleaned_text: text.to_string(), trimmed_tokens: 0,
        reason: None, suggested_presence_penalty: None, } }
/// Applies repetition-loop trimming on OpenAI / Anthropic non-streaming local JSON completions.
pub fn guard_completion_json_loops(response_json: &[u8]) -> (Vec<u8>, usize) {
    let Ok(mut root) = serde_json::from_slice::<Value>(response_json) else { return (response_json.to_vec(), 0); }; let mut saved = 0usize;
    if let Some(choices) = root.get_mut("choices").and_then(Value::as_array_mut) { for ch in choices {
            if let Some(msg) = ch.get_mut("message").and_then(Value::as_object_mut)
                && let Some(content) = msg.get("content").and_then(Value::as_str).map(ToString::to_string)
            { let res = detect_and_trim_repetition_loop(&content);
                if res.loop_detected { saved = saved.saturating_add(res.trimmed_tokens);
                    msg.insert("content".into(), Value::String(res.cleaned_text)); } } }
    } else if let Some(blocks) = root.get_mut("content").and_then(Value::as_array_mut) { for b in blocks {
            if b.get("type").and_then(Value::as_str) == Some("text")
                && let Some(txt) = b.get("text").and_then(Value::as_str).map(ToString::to_string)
            { let res = detect_and_trim_repetition_loop(&txt);
                if res.loop_detected { saved = saved.saturating_add(res.trimmed_tokens); b["text"] = Value::String(res.cleaned_text); } } }
    }
    if saved == 0 { return (response_json.to_vec(), 0); }
    serde_json::to_vec(&root).map(|b| (b, saved)).unwrap_or_else(|_| (response_json.to_vec(), 0)) }
// #7: Zero-Copy Local Weight Adoption & Cross-Agent Scrubbed Session Importer
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct AdoptableWeightCandidate {
    pub id: String, pub source: String, pub display_name: String, pub format: String,
    pub path: String, pub size_bytes: u64, pub already_pinned: bool, pub fits_ram: bool, }
fn dir_size_capped(dir: &Path, limit: usize, allowed_symlink_root: Option<&Path>) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    let mut counted: HashSet<PathBuf> = HashSet::new();
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > limit { return total; }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() && !ft.is_symlink() {
                stack.push(p);
            } else if let Some((resolved, meta)) = resolve_cache_entry_file(&p, allowed_symlink_root) {
                let key = fs::canonicalize(&resolved).unwrap_or(resolved);
                if counted.insert(key) { total = total.saturating_add(meta.len()); }
            }
        }
    }
    total
}
const MAX_OLLAMA_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_AGENT_SESSION_FILE_BYTES: u64 = 8 * 1024 * 1024;

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Option<String> {
    use std::io::Read as _;
    let mut buf = Vec::new();
    let f = fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > max_bytes { return None; }
    f.take(max_bytes.saturating_add(1)).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes { return None; }
    String::from_utf8(buf).ok()
}

/// Scans Ollama manifests+blobs, LM Studio, Hugging Face cache, and Jan for zero-copy adoptable weights.
pub fn scan_adoptable_local_weights(home_dir: &Path, data_dir: &Path, host_ram_bytes: u64,) -> Vec<AdoptableWeightCandidate> {
    let canon_or_raw = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (mut pinned_files, mut pinned_dirs): (HashSet<PathBuf>, HashSet<PathBuf>) = (HashSet::new(), HashSet::new());
    for a in PinnedArtifactStore::open(data_dir).data.artifacts {
        if a.format == ArtifactFormat::Gguf {
            if let ArtifactProvenance::LocalFile { ref path } = a.provenance { pinned_files.insert(canon_or_raw(Path::new(path))); }
            if let Some(ref dir) = a.local_dir {
                for f in &a.files {
                    if matches!(f.role.as_str(), "weights" | "shard") { pinned_files.insert(canon_or_raw(&Path::new(dir).join(&f.path))); }
                }
            }
        } else {
            if let Some(ref dir) = a.local_dir { pinned_dirs.insert(canon_or_raw(Path::new(dir))); }
            if let ArtifactProvenance::LocalFile { ref path } = a.provenance { pinned_dirs.insert(canon_or_raw(Path::new(path))); }
        }
    }
    let max_fit_bytes = ((host_ram_bytes as f64) * 0.72) as u64;
    let mut found: Vec<AdoptableWeightCandidate> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut push_cand = |source: &str, name: String, format: &str, path: PathBuf, size: u64| {
        if size < 50 * 1024 * 1024 { return; }
        let ps = path.to_string_lossy().into_owned();
        if !seen_paths.insert(ps.clone()) { return; }
        let canon = canon_or_raw(&path);
        let already = if format == "gguf" { pinned_files.contains(&canon) } else { pinned_dirs.contains(&canon) };
        let id = format!("{source}:{}", &sha256_hex(format!("{source}\0{}", canon.to_string_lossy()).as_bytes())[..16]);
        found.push(AdoptableWeightCandidate {
            id, source: source.into(), display_name: name, format: format.into(),
            path: ps, size_bytes: size, already_pinned: already, fits_ram: size <= max_fit_bytes,
        });
    };
    // 1. Ollama manifests -> sha256 blobs (exact zero-copy GGUF reference!)
    let ollama_manifests = home_dir.join(".ollama/models/manifests"); let ollama_blobs = home_dir.join(".ollama/models/blobs");
    if ollama_manifests.is_dir() { let mut stack = vec![ollama_manifests.clone()]; let mut visits = 0usize;
        while let Some(d) = stack.pop() { let Ok(rd) = fs::read_dir(&d) else { continue };
            for e in rd.flatten() { visits += 1; if visits > 500 { break; }
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() { continue; }
                let p = e.path();
                if ft.is_dir() { stack.push(p); continue; }
                if let Ok(raw) = read_bounded_utf8(&p, MAX_OLLAMA_MANIFEST_BYTES).ok_or(())
                    && let Ok(v) = serde_json::from_str::<Value>(&raw)
                    && let Some(layers) = v.get("layers").and_then(Value::as_array)
                    && let Some(model_layer) = layers.iter().find(|l| l.get("mediaType").and_then(Value::as_str).is_some_and(|m| m.contains("ollama.image.model")))
                    && let Some(digest) = model_layer.get("digest").and_then(Value::as_str)
                    && let Some(hex_part) = digest.strip_prefix("sha256:")
                    && hex_part.len() >= 32
                    && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    let blob = ollama_blobs.join(format!("sha256-{hex_part}"));
                    if let Ok(meta) = fs::symlink_metadata(&blob) && meta.is_file() && !meta.file_type().is_symlink() && has_gguf_magic(&blob) {
                        let rel = p.strip_prefix(&ollama_manifests).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                        let label = rel.rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(":");
                        push_cand("ollama", label, "gguf", blob, meta.len());
                    }
                } } } }
    // 2. LM Studio, Hugging Face Hub cache, Jan, and llama.cpp caches
    let scan_roots = [("lmstudio", home_dir.join(".lmstudio/models")), ("huggingface", home_dir.join(".cache/huggingface/hub")),
        ("jan", home_dir.join("jan/models")), ("llamacpp", home_dir.join("Library/Caches/llama.cpp")),];
    for (src, root) in scan_roots {
        if !root.is_dir() { continue; }
        let allowed_symlink_root = (src == "huggingface").then(|| fs::canonicalize(&root).ok()).flatten();
        let mut stack = vec![root.clone()];
        let mut visits = 0usize;
        while let Some(d) = stack.pop() {
            let Ok(rd) = fs::read_dir(&d) else { continue };
            let mut entries = Vec::new();
            for e in rd.flatten() { visits += 1; if visits > 1_500 { break; } entries.push(e); }
            let has_cfg = entries.iter().any(|e| e.file_name() == "config.json" && resolve_cache_entry_file(&e.path(), allowed_symlink_root.as_deref()).is_some());
            let has_st = entries.iter().any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".safetensors") && resolve_cache_entry_file(&e.path(), allowed_symlink_root.as_deref()).is_some());
            if has_cfg && has_st {
                let sz = dir_size_capped(&d, 200, allowed_symlink_root.as_deref());
                let name = d.file_name().and_then(|s| s.to_str()).unwrap_or("mlx-snapshot").to_string();
                push_cand(src, name, "mlx", d.clone(), sz);
                continue;
            }
            for e in entries {
                let Ok(ft) = e.file_type() else { continue };
                let p = e.path();
                if ft.is_dir() && !ft.is_symlink() {
                    if !(src == "huggingface" && matches!(e.file_name().to_str(), Some("blobs" | ".no_exist"))) { stack.push(p); }
                    continue;
                }
                let Some((_, meta)) = resolve_cache_entry_file(&p, allowed_symlink_root.as_deref()) else { continue };
                let fname = e.file_name().to_string_lossy().to_string();
                let rel_path = p
                    .strip_prefix(&root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                if is_runnable_gguf_weight_path(&rel_path) {
                    push_cand(src, fname, "gguf", p, meta.len());
                }
            }
        }
    }
    found.sort_by(|a, b| b.fits_ram.cmp(&a.fits_ram).then_with(|| a.already_pinned.cmp(&b.already_pinned)).then_with(|| b.size_bytes.cmp(&a.size_bytes)));
    found }
/// Zero-copy pins an existing GGUF file or MLX snapshot directory into Cloak's `PinnedArtifactStore`.
pub fn adopt_local_weight_zero_copy(source_path: &Path, data_dir: &Path, host_ram_bytes: u64, free_disk_bytes: Option<u64>,
) -> Result<ModelArtifact, String> { let artifact = if source_path.is_dir() {
        inspect_local_mlx_dir(source_path, is_apple_silicon_host(), host_ram_bytes, free_disk_bytes).map_err(|e| e.to_string())? } else {
        inspect_local_gguf_file(source_path, host_ram_bytes, free_disk_bytes).map_err(|e| e.to_string())?
    }; let mut store = PinnedArtifactStore::open(data_dir);
    let profile = ExecutionProfile::default_for_artifact(&artifact, "adopted", crate::model_matrix::backend_wire_name(crate::models::detect_gpu_backend()));
    store.pin_side_by_side(artifact.clone(), profile).map_err(|e| e.to_string())?; Ok(artifact) }
#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct AgentSessionImportReport {
    pub conversations: Vec<RecipeConversationInput>, pub sources_scanned: Vec<String>, pub files_scanned: usize,
    pub secrets_redacted: usize, pub pii_masked: usize, }
fn scrub_imported_text(text: &str, scrub_secrets: bool, mask_pii: bool, private_words: &[String]) -> (String, usize, usize) {
    let r = ScrubEngine::scrub_text_with_options(text, scrub_secrets, mask_pii, private_words);
    let (mut out, mut sec) = (r.scrubbed, r.secret_count);
    if scrub_secrets {
        let ps = PrivacyShield::detect_secrets(&out);
        if !ps.is_empty() { sec += ps.len(); out = "[REDACTED_CREDENTIAL]".into(); }
    }
    (out, sec, r.entity_count)
}
fn extract_json_text(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() { return Some(s.to_string()); }
    if let Some(arr) = val.as_array() {
        let joined: Vec<&str> = arr.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect();
        if !joined.is_empty() { return Some(joined.join("\n")); }
    }
    None
}
fn parse_agent_jsonl_turns(raw: &str) -> Vec<RecipeTurnInput> {
    let lines: Vec<Value> = raw.lines().take(2_000).filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect();
    let has_codex_items = lines.iter().any(|v| {
        v.get("type").and_then(Value::as_str) == Some("response_item")
            && v.pointer("/payload/type").and_then(Value::as_str) == Some("message")
    });
    let mut turns = Vec::new();
    let mut pending_user: Option<String> = None;
    for v in &lines {
        let rec_type = v.get("type").and_then(Value::as_str);
        let (role, content) = match rec_type {
            Some("response_item") => {
                if v.pointer("/payload/type").and_then(Value::as_str) != Some("message") { continue; }
                (v.pointer("/payload/role").and_then(Value::as_str).unwrap_or(""), v.pointer("/payload/content").and_then(extract_json_text))
            }
            Some("event_msg") => {
                if has_codex_items { continue; }
                match v.pointer("/payload/type").and_then(Value::as_str) {
                    Some("user_message") => ("user", v.pointer("/payload/message").and_then(extract_json_text)),
                    Some("agent_message") => ("assistant", v.pointer("/payload/message").and_then(extract_json_text)),
                    _ => continue,
                }
            }
            Some("session_meta" | "turn_context") => continue,
            _ => (
                v.get("role").and_then(Value::as_str).or_else(|| v.pointer("/message/role").and_then(Value::as_str)).or(rec_type).unwrap_or(""),
                v.get("content").and_then(extract_json_text).or_else(|| v.pointer("/message/content").and_then(extract_json_text))
                    .or_else(|| v.pointer("/payload/content").and_then(extract_json_text)),
            ),
        };
        let Some(text) = content.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else { continue };
        if matches!(role, "user" | "human") { pending_user = Some(text); }
        else if matches!(role, "assistant" | "model") && let Some(u) = pending_user.take() {
            turns.push(RecipeTurnInput { user: u, assistant: Some(text), thinking: None, rejected_assistant: None });
        }
    }
    turns
}
/// Imports and Privacy-Shield-scrubs coding traces from Claude Code, Codex, Hermes, OpenCode, Pi, Cursor.
pub fn import_external_agent_sessions(
    home_dir: &Path, sources: &[String], scrub_secrets: bool, mask_pii: bool, private_words: &[String], max_sessions: usize,
) -> AgentSessionImportReport { let want: HashSet<String> = sources.iter().map(|s| s.to_ascii_lowercase()).collect(); let roots = [
        ("claude-code", home_dir.join(".claude/projects")), ("codex", home_dir.join(".codex/sessions")),
        ("hermes", home_dir.join(".hermes/sessions")), ("opencode", home_dir.join(".local/share/opencode/storage")),
        ("pi", home_dir.join(".pi/agent/sessions")),]; let (mut conversations, mut sources_scanned) = (Vec::new(), Vec::new());
    let (mut files_scanned, mut secrets_redacted, mut pii_masked) = (0usize, 0usize, 0usize); let cap = max_sessions.clamp(1, 50);
    for (src, root) in roots { if !want.is_empty() && !want.contains(src) { continue; }
        if !root.is_dir() { continue; }
        sources_scanned.push(src.into()); let mut stack = vec![root]; let mut visits = 0usize;
        while let Some(d) = stack.pop() { if conversations.len() >= cap { break; }
            let Ok(rd) = fs::read_dir(&d) else { continue };
            for e in rd.flatten() { visits += 1; if visits > 600 || conversations.len() >= cap { break; }
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() { continue; }
                let p = e.path();
                if ft.is_dir() { stack.push(p); continue; }
                let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
                if ext != "jsonl" && ext != "json" { continue; }
                let Some(raw) = read_bounded_utf8(&p, MAX_AGENT_SESSION_FILE_BYTES) else { continue }; files_scanned += 1; let parsed = parse_agent_jsonl_turns(&raw);
                if parsed.is_empty() { continue; }
                let mut scrubbed_turns = Vec::with_capacity(parsed.len());
                for t in parsed { let (u, s1, p1) = scrub_imported_text(&t.user, scrub_secrets, mask_pii, private_words);
                    let (a, s2, p2) = scrub_imported_text(t.assistant.as_deref().unwrap_or(""), scrub_secrets, mask_pii, private_words);
                    secrets_redacted += s1 + s2; pii_masked += p1 + p2;
                    scrubbed_turns.push(RecipeTurnInput { user: u, assistant: Some(a), thinking: None, rejected_assistant: None }); }
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("session"); conversations.push(RecipeConversationInput {
                    id: format!("{src}:{stem}"), title: format!("[{src}] {stem}"), system_prompt: None, turns: scrubbed_turns, }); } } }
    AgentSessionImportReport { conversations, sources_scanned, files_scanned, secrets_redacted, pii_masked } }
// #8: Encrypted Per-Chat KV-State Swapping & Prompt-Cache Prefix Boundary Inspector
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct PrefixCacheDiagnostic {
    pub prompt_tokens: Option<u64>, pub cached_tokens: Option<u64>, pub hit_rate_pct: Option<u8>, pub stable_prefix_messages: usize,
    pub cache_busters: Vec<String>, }
fn re_volatile_timestamp() -> &'static Regex { static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(?::\d{2})?").unwrap()) }
/// Diagnoses backend-reported KV cache hit rate and pinpoints prompt mutations breaking prefix caching.
pub fn analyze_prefix_boundary(prev_req: Option<&Value>, curr_req: &Value, usage: Option<&Value>) -> PrefixCacheDiagnostic {
    let prompt_tokens = usage.and_then(|u| u.get("prompt_tokens").or_else(|| u.get("input_tokens")).and_then(Value::as_u64));
    let cached_tokens = usage.and_then(|u| { u.pointer("/prompt_tokens_details/cached_tokens").or_else(|| u.get("cache_read_input_tokens"))
            .or_else(|| u.get("cached_tokens")).and_then(Value::as_u64) }); let hit_rate_pct = match (prompt_tokens, cached_tokens) {
        (Some(p), Some(c)) if p > 0 => Some(((c.min(p) * 100) / p) as u8), _ => None, }; let mut busters = Vec::new();
    let mut stable = 0usize; let curr_msgs = curr_req.get("messages").and_then(Value::as_array);
    if let Some(sys) = curr_msgs.and_then(|m| m.first()).filter(|m| m.get("role").and_then(Value::as_str) == Some("system"))
        && let Some(txt) = sys.get("content").and_then(Value::as_str)
        && re_volatile_timestamp().is_match(txt)
    { busters.push("System prompt embeds a live timestamp (invalidates prefix cache every minute).".into()); }
    if let (Some(prev), Some(cm)) = (prev_req, curr_msgs) { if let Some(pm) = prev.get("messages").and_then(Value::as_array) {
            for (a, b) in pm.iter().zip(cm.iter()) { if a == b { stable += 1; } else {
                    if stable == 0 && a.get("role").and_then(Value::as_str) == Some("system") {
                        busters.push("System prompt changed since previous turn (full KV re-prefill).".into()); } else {
                        busters.push(format!("Message #{stable} mutated mid-thread (prefix cache invalidated from turn {stable}).")); }
                    break; } } }
        if prev.get("tools") != curr_req.get("tools") { busters.push("Tool schema list changed or reordered between turns.".into()); } }
    PrefixCacheDiagnostic { prompt_tokens, cached_tokens, hit_rate_pct, stable_prefix_messages: stable, cache_busters: busters } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct EncryptedKvSlotReceipt {
    pub conversation_id: String, pub model_id: String, pub slot_hash: String, pub encrypted_bytes: u64, }
fn open_sealed_kv_cache(data_dir: &Path) -> Result<EncryptedKvCache, String> { let kv_dir = EncryptedKvCache::default_dir(data_dir);
    make_owner_only_dir(&kv_dir).map_err(|e| e.to_string())?; let key_path = kv_dir.join(".slot-key");
    let key = if let Ok(bytes) = fs::read(&key_path) && bytes.len() == 32 { let mut k = [0u8; 32]; k.copy_from_slice(&bytes); k } else {
        let mut k = [0u8; 32]; rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut k);
        write_owner_only_atomically(&key_path, &k).map_err(|e| e.to_string())?; k
    }; EncryptedKvCache::open(kv_dir, DEFAULT_KV_CACHE_MAX_BYTES, KvCacheKeyMode::Sealed(key)).map_err(|e| e.to_string()) }
pub fn save_encrypted_kv_slot(data_dir: &Path, conversation_id: &str, model_id: &str, slot_bytes: &[u8]) -> Result<EncryptedKvSlotReceipt, String> {
    let cache = open_sealed_kv_cache(data_dir)?;
    let slot_hash = cache.put(model_id, conversation_id.as_bytes(), slot_bytes).map_err(|e| e.to_string())?; Ok(EncryptedKvSlotReceipt {
        conversation_id: conversation_id.into(), model_id: model_id.into(), slot_hash, encrypted_bytes: slot_bytes.len() as u64 + 44, }) }
pub fn restore_encrypted_kv_slot(data_dir: &Path, conversation_id: &str, model_id: &str) -> Result<Option<Vec<u8>>, String> {
    open_sealed_kv_cache(data_dir)?.get(model_id, conversation_id.as_bytes()).map_err(|e| e.to_string()) }
// #9: Supervised Apple Silicon MLX LoRA Trainer Controller
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct LoraTrainingJobSpec {
    pub model_repo_or_path: String, pub dataset_dir: String, pub adapter_out_dir: String,
    #[serde(default = "def_iters")] pub iters: u32, #[serde(default = "def_rank")] pub lora_rank: u32, #[serde(default = "def_batch")] pub batch_size: u32,
    #[serde(default = "def_lr")] pub learning_rate: f64, #[serde(default = "def_seq")] pub max_seq_length: u32,
    #[serde(default)] pub resume_adapter_file: Option<String>, #[serde(default = "def_patience")] pub early_stop_patience: u32, }
fn def_iters() -> u32 { 200 }
fn def_rank() -> u32 { 16 }
fn def_batch() -> u32 { 1 }
fn def_lr() -> f64 { 1e-4 }
fn def_seq() -> u32 { 2048 }
fn def_patience() -> u32 { 3 }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct LoraMetricsPoint { pub iter: u32, pub train_loss: Option<f64>, pub val_loss: Option<f64>, pub tokens_per_sec: Option<f64>, pub eta_seconds: Option<u64>, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct LoraTrainingJob {
    pub job_id: String, pub status: String, pub created_at: String, pub updated_at: String, pub spec: LoraTrainingJobSpec, pub metrics: Vec<LoraMetricsPoint>,
    pub best_val_loss: Option<f64>, pub stalled_evals: u32, pub should_early_stop: bool, pub qos_pause_reason: Option<String>, pub argv: Vec<String>, }
pub fn lora_job_config_path(spec: &LoraTrainingJobSpec) -> PathBuf {
    Path::new(&spec.adapter_out_dir).join("lora_config.yaml")
}
pub fn build_mlx_lora_argv(spec: &LoraTrainingJobSpec) -> Vec<String> {
    let cfg_path = lora_job_config_path(spec).to_string_lossy().into_owned();
    let mut args = vec!["-m".into(), "mlx_lm.lora".into(), "--model".into(), spec.model_repo_or_path.clone(), "--train".into(), "--data".into(), spec.dataset_dir.clone(), "-c".into(), cfg_path, "--adapter-path".into(), spec.adapter_out_dir.clone(), "--iters".into(), spec.iters.to_string(), "--batch-size".into(), spec.batch_size.max(1).to_string(), "--learning-rate".into(), format!("{:.1e}", spec.learning_rate), "--max-seq-length".into(), spec.max_seq_length.max(256).to_string(), "--grad-checkpoint".into()];
    if let Some(ref ckpt) = spec.resume_adapter_file && !ckpt.trim().is_empty() { args.push("--resume-adapter-file".into()); args.push(ckpt.clone()); }
    args
}
pub fn parse_mlx_lora_metric_line(line: &str, total_iters: u32, step1_started_ms: Option<u64>, now_ms: u64) -> Option<LoraMetricsPoint> {
    static RE_ITER: OnceLock<Regex> = OnceLock::new();
    let iter = RE_ITER.get_or_init(|| Regex::new(r"Iter\s+(\d+):").unwrap()).captures(line)?.get(1)?.as_str().parse::<u32>().ok()?;
    let grab = |pat: &str| -> Option<f64> { Regex::new(pat).ok()?.captures(line)?.get(1)?.as_str().parse::<f64>().ok() };
    let (train_loss, val_loss, tokens_per_sec) = (grab(r"Train loss\s+([0-9.]+)"), grab(r"Val loss\s+([0-9.]+)"), grab(r"Tokens/sec\s+([0-9.]+)"));
    let eta_seconds = if iter > 1 && total_iters > iter && let Some(t1) = step1_started_ms && now_ms > t1 { Some(((total_iters - iter) as f64 * ((now_ms - t1) as f64 / (iter - 1) as f64) / 1000.0).round() as u64) } else { None };
    Some(LoraMetricsPoint { iter, train_loss, val_loss, tokens_per_sec, eta_seconds })
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct LoraPromotionDecision { pub promote_recommended: bool, pub quality_delta_pct: f64, pub speed_ratio: f64, pub summary: String, }
pub fn evaluate_lora_promotion(base_pass_pct: f64, adapter_pass_pct: f64, base_tps: f64, adapter_tps: f64) -> LoraPromotionDecision {
    let (quality_delta_pct, speed_ratio) = (adapter_pass_pct - base_pass_pct, if base_tps > 0.0 { adapter_tps / base_tps } else { 1.0 });
    let promote = quality_delta_pct >= 0.0 && speed_ratio >= 0.85;
    let summary = if promote { format!("Adapter improved or matched eval ({quality_delta_pct:+.1}%) at {speed_ratio:.2}x speed — safe to mount.") } else { format!("Adapter regressed ({quality_delta_pct:+.1}%, {speed_ratio:.2}x speed) — keep baseline pinned.") };
    LoraPromotionDecision { promote_recommended: promote, quality_delta_pct, speed_ratio, summary }
}
fn read_saved_list<T: serde::de::DeserializeOwned>(path: &Path, label: &str) -> Result<Vec<T>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| format!("The saved {label} list is invalid. Restore a valid copy and try again.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => Ok(Vec::new()),
        Err(_) => Err(format!("Cloak couldn't read the saved {label} list. Check file access and try again.")),
    }
}
fn validate_lora_path_arg(field: &str, raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    let path = Path::new(clean);
    if clean.is_empty() || clean.starts_with('-') || clean.contains(['\0', '\n', '\r'])
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || path.file_name().and_then(|n| n.to_str()).is_some_and(is_secret_filename)
        || fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(format!("{field} is invalid or contains disallowed flag, traversal, symlink, or secret characters."));
    }
    Ok(clean.to_string())
}
fn canonicalize_existing_prefix(path: &Path) -> Result<PathBuf, String> {
    let (mut tail, mut cur) = (Vec::new(), path);
    loop {
        if fs::symlink_metadata(cur).is_ok_and(|m| m.file_type().is_symlink()) { return Err("Path cannot traverse symlinks.".into()); }
        if cur.exists() { break; }
        tail.push(cur.file_name().ok_or("Invalid path.")?.to_os_string());
        cur = cur.parent().ok_or("Invalid path.")?;
    }
    let mut base = fs::canonicalize(cur).map_err(|e| e.to_string())?;
    for seg in tail.into_iter().rev() { base.push(seg); }
    Ok(base)
}
pub struct LoraJobStore { path: PathBuf }
impl LoraJobStore {
    pub fn new(data_dir: &Path) -> Self { Self { path: data_dir.join("lora-jobs.json") } }
    pub fn load(&self) -> Result<Vec<LoraTrainingJob>, String> { read_saved_list(&self.path, "training job") }
    pub fn save(&self, jobs: &[LoraTrainingJob]) -> Result<(), String> { if let Some(p) = self.path.parent() { make_owner_only_dir(p).map_err(|e| e.to_string())?; } write_owner_only_atomically(&self.path, &serde_json::to_vec_pretty(jobs).map_err(|e| e.to_string())?).map_err(|e| e.to_string()) }
    pub fn propose_job(&self, mut spec: LoraTrainingJobSpec) -> Result<LoraTrainingJob, String> {
        let data_dir = self.path.parent().ok_or("Invalid LoRA job store path.")?;
        spec.model_repo_or_path = validate_lora_path_arg("modelRepoOrPath", &spec.model_repo_or_path)?;
        spec.dataset_dir = validate_lora_path_arg("datasetDir", &spec.dataset_dir)?;
        let out_raw = validate_lora_path_arg("adapterOutDir", &spec.adapter_out_dir)?;
        make_owner_only_dir(data_dir).map_err(|e| e.to_string())?;
        let canon_root = fs::canonicalize(data_dir).map_err(|e| e.to_string())?;
        let out_path = if Path::new(&out_raw).is_relative() { data_dir.join(&out_raw) } else { PathBuf::from(&out_raw) };
        let resolved_out = canonicalize_existing_prefix(&out_path)?;
        if !resolved_out.starts_with(&canon_root) || resolved_out == canon_root {
            return Err("adapterOutDir must stay inside Cloak's local data directory.".into());
        }
        spec.adapter_out_dir = resolved_out.to_string_lossy().into_owned();
        spec.resume_adapter_file = spec.resume_adapter_file.take().filter(|s| !s.trim().is_empty()).map(|s| validate_lora_path_arg("resumeAdapterFile", &s)).transpose()?;
        if spec.iters == 0 || !spec.learning_rate.is_finite() || spec.learning_rate <= 0.0 {
            return Err("Training iterations and learning rate must be positive finite values.".into());
        }
        make_owner_only_dir(&resolved_out).map_err(|e| e.to_string())?;
        let cfg_yaml = render_mlx_lora_config_yaml(spec.lora_rank, None);
        write_owner_only_atomically(&lora_job_config_path(&spec), cfg_yaml.as_bytes()).map_err(|e| e.to_string())?;
        let now = Utc::now().to_rfc3339();
        let job = LoraTrainingJob { job_id: Uuid::new_v4().to_string(), status: "awaiting_approval".into(), created_at: now.clone(), updated_at: now, argv: build_mlx_lora_argv(&spec), spec, metrics: Vec::new(), best_val_loss: None, stalled_evals: 0, should_early_stop: false, qos_pause_reason: None };
        let mut jobs = self.load()?;
        jobs.insert(0, job.clone());
        while jobs.len() > 32 {
            let Some(idx) = jobs.iter().rposition(|j| !matches!(j.status.as_str(), "running" | "paused")) else { break };
            jobs.remove(idx);
        }
        self.save(&jobs)?;
        Ok(job)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct LocalRoutineSpec { pub id: String, pub title: String, pub schedule_cron: String, pub prompt: String, pub allow_web_research: bool, pub enabled: bool, #[serde(default)] pub last_run_at: Option<String>, #[serde(default)] pub last_summary: Option<String>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RoutineExecutionPlan { pub routine_id: String, pub network_mode: String, pub web_search_allowed: bool, pub route_via_tor: bool, pub redacted_query: String, pub redacted_entities: usize, pub note: String, }
pub fn plan_routine_execution(routine: &LocalRoutineSpec, profile: SecurityProfile, private_words: &[String]) -> RoutineExecutionPlan {
    let web_allowed = routine.allow_web_research && profile != SecurityProfile::LocalOnly;
    let route_via_tor = web_allowed && profile == SecurityProfile::AnonCloud;
    let (redacted_query, sec, pii) = scrub_imported_text(&routine.prompt, true, web_allowed, private_words);
    let network_mode = if !web_allowed { "local_only" } else if route_via_tor { "tor_redacted_web" } else { "clearnet_redacted_web" };
    let note = if routine.allow_web_research && !web_allowed { "Web research blocked by LocalOnly profile; running offline over local Library only." } else if route_via_tor { "Query scrubbed via Privacy Shield and routed over Tor (AnonCloud)." } else if web_allowed { "Query scrubbed via Privacy Shield before web search." } else { "Offline-only local routine ($0, zero egress)." };
    RoutineExecutionPlan { routine_id: routine.id.clone(), network_mode: network_mode.into(), web_search_allowed: web_allowed, route_via_tor, redacted_query, redacted_entities: sec + pii, note: note.into() }
}
pub const MAX_ROUTINE_TITLE_CHARS: usize = 120;
pub const MAX_ROUTINE_PROMPT_CHARS: usize = 8_000;
pub const MAX_ROUTINE_COUNT: usize = 200;
pub fn is_valid_cron_5field(raw: &str) -> bool {
    let mut fields = raw.split_whitespace();
    let bounds = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)];
    bounds.into_iter().all(|(min, max)| {
        let Some(field) = fields.next() else { return false };
        field.split(',').all(|item| {
            let (base, step) = item.split_once('/').unwrap_or((item, "1"));
            if item.contains('+') || !matches!(step.parse::<u32>(), Ok(1..)) { return false; }
            if base == "*" { return true; }
            let (start, end) = base.split_once('-').unwrap_or((base, base));
            matches!((start.parse::<u8>(), end.parse::<u8>()), (Ok(a), Ok(b)) if min <= a && a <= b && b <= max)
        })
    }) && fields.next().is_none()
}
pub struct LocalRoutineStore { path: PathBuf }
impl LocalRoutineStore {
    pub fn new(data_dir: &Path) -> Self { Self { path: data_dir.join("local-routines.json") } }
    pub fn load(&self) -> Result<Vec<LocalRoutineSpec>, String> { read_saved_list(&self.path, "routine") }
    pub fn save(&self, items: &[LocalRoutineSpec]) -> Result<(), String> { if let Some(p) = self.path.parent() { make_owner_only_dir(p).map_err(|e| e.to_string())?; } write_owner_only_atomically(&self.path, &serde_json::to_vec_pretty(items).map_err(|e| e.to_string())?).map_err(|e| e.to_string()) }
    pub fn upsert(&self, mut spec: LocalRoutineSpec) -> Result<LocalRoutineSpec, String> {
        spec.title = spec.title.trim().to_string(); spec.schedule_cron = spec.schedule_cron.trim().to_string(); spec.prompt = spec.prompt.trim().to_string();
        if spec.title.is_empty() || spec.title.chars().count() > MAX_ROUTINE_TITLE_CHARS { return Err(format!("Routine title must be 1..={MAX_ROUTINE_TITLE_CHARS} characters.")); }
        if !is_valid_cron_5field(&spec.schedule_cron) { return Err("Routine schedule must be a valid 5-field cron expression (e.g. '0 8 * * *').".into()); }
        if spec.prompt.is_empty() || spec.prompt.chars().count() > MAX_ROUTINE_PROMPT_CHARS { return Err(format!("Routine prompt must be 1..={MAX_ROUTINE_PROMPT_CHARS} characters.")); }
        if spec.id.trim().is_empty() { spec.id = Uuid::new_v4().to_string(); }
        let mut items = self.load()?;
        if let Some(e) = items.iter_mut().find(|r| r.id == spec.id) { *e = spec.clone(); }
        else if items.len() >= MAX_ROUTINE_COUNT { return Err(format!("Maximum of {MAX_ROUTINE_COUNT} routines reached.")); }
        else { items.push(spec.clone()); }
        self.save(&items)?; Ok(spec)
    }
    pub fn remove(&self, id: &str) -> Result<bool, String> { let mut items = self.load()?; let before = items.len(); items.retain(|r| r.id != id); if items.len() != before { self.save(&items)?; return Ok(true); } Ok(false) }
}
// #11: Self-Qualifying Speculative Decoding (Tokenizer-Exact + Adaptive-K N-Gram + Auto-Rollback)
pub const CANONICAL_VOCAB_PROBE_V1: &str =
    "The quick brown fox jumps over 123 lazy dogs.\n{\"k\": [true, null]}";
pub const PREFIX_SCHEDULER_MAX_K: usize = 4;
pub const SPEC_LAUNCH_CACHE_FILE: &str = "spec-launch-cache.json";
const MAX_SPEC_LAUNCH_CACHE_BYTES: u64 = 256 * 1024;
const MAX_SPEC_LAUNCH_CACHE_ENTRIES: usize = 64;

/// Deterministic 64-bit FNV-1a vocabulary fingerprint shared across Cloak's cross-platform Rust
/// engines and loopback workers. Rejects cross-tokenizer speculative drafting and KV slot reuse.
pub fn compute_vocab_fingerprint(
    vocab_size: u32,
    eos_token_id: i32,
    probe_token_ids: &[i32],
) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    };
    mix(b"cloak-vocab-fp-v1\0");
    mix(&vocab_size.to_le_bytes());
    mix(&eos_token_id.to_le_bytes());
    mix(&(probe_token_ids.len() as u32).to_le_bytes());
    for &tok in probe_token_ids {
        mix(&tok.to_le_bytes());
    }
    hash
}

/// Validates that two engines/models share an exact canonical vocabulary fingerprint.
pub fn validate_speculative_vocab_fingerprints(
    target_fp: u64,
    draft_fp: u64,
) -> Result<(), String> {
    if target_fp == 0 || draft_fp == 0 {
        return Err("Missing canonical vocab fingerprint; cannot verify tokenizer identity.".into());
    }
    if target_fp != draft_fp {
        return Err(format!(
            "Canonical vocab fingerprint mismatch: target=0x{target_fp:016x} vs \
             draft=0x{draft_fp:016x}."
        ));
    }
    Ok(())
}

/// Zero-RAM adaptive-`K` speculative prefix scheduler (`K in 0..=4`) inspired by NeuralSplice's
/// `PrefixScheduler`. Tracks EWMA acceptance confidence and step rate, and drops to `K = 0`
/// whenever expected throughput gain falls below break-even or repetition veto fires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefixScheduler {
    pub confidence: f64,
    pub ewma_steps_per_sec: f64,
    pub rounds: u64,
    pub offered: u64,
    pub accepted: u64,
    pub max_k: usize,
    pub enabled: bool,
}

impl Default for PrefixScheduler {
    fn default() -> Self {
        Self::new(PREFIX_SCHEDULER_MAX_K)
    }
}

impl PrefixScheduler {
    const CONF_ALPHA: f64 = 0.15;
    const SPS_ALPHA: f64 = 0.20;
    const TAIL_COST: f64 = 0.12;

    pub fn new(max_k: usize) -> Self {
        let clamped = max_k.min(PREFIX_SCHEDULER_MAX_K);
        Self {
            confidence: 0.5,
            ewma_steps_per_sec: 0.0,
            rounds: 0,
            offered: 0,
            accepted: 0,
            max_k: clamped,
            enabled: clamped > 0,
        }
    }

    pub fn choose_k(&self, suffix_match_len: usize, repetition_veto: bool) -> usize {
        if !self.enabled || self.max_k == 0 || repetition_veto || suffix_match_len == 0 {
            return 0;
        }
        let limit = self.max_k.min(suffix_match_len);
        let p = self.confidence.clamp(0.0, 1.0);
        let mut best_k = 0usize;
        let mut best_gain = 1.02_f64;
        for k in 1..=limit {
            let kf = k as f64;
            let expected_tokens = 1.0 + kf * p;
            let step_cost = 1.0 + kf * Self::TAIL_COST;
            let gain = expected_tokens / step_cost;
            if gain > best_gain {
                best_gain = gain;
                best_k = k;
            }
        }
        best_k
    }

    pub fn observe(&mut self, offered: usize, accepted: usize, step_seconds: f64) {
        if offered == 0 {
            return;
        }
        let acc = accepted.min(offered);
        self.rounds = self.rounds.saturating_add(1);
        self.offered = self.offered.saturating_add(offered as u64);
        self.accepted = self.accepted.saturating_add(acc as u64);
        let sample_p = (acc as f64) / (offered as f64);
        if sample_p.is_finite() {
            self.confidence = (Self::CONF_ALPHA * sample_p
                + (1.0 - Self::CONF_ALPHA) * self.confidence)
                .clamp(0.0, 1.0);
        }
        if step_seconds.is_finite() && step_seconds > 1e-6 {
            let sps = ((acc + 1) as f64) / step_seconds;
            if sps.is_finite() {
                self.ewma_steps_per_sec = if self.ewma_steps_per_sec <= 0.0 {
                    sps
                } else {
                    Self::SPS_ALPHA * sps + (1.0 - Self::SPS_ALPHA) * self.ewma_steps_per_sec
                };
            }
        }
    }

    pub fn acceptance_rate(&self) -> f64 {
        if self.offered == 0 {
            0.0
        } else {
            (self.accepted as f64) / (self.offered as f64)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecLaunchCacheKey {
    pub model_sha256: String,
    pub engine_build: String,
    pub hardware_id: String,
    pub vocab_fingerprint: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecLaunchCacheEntry {
    pub key: SpecLaunchCacheKey,
    pub enabled: bool,
    pub max_k: u8,
    #[serde(default)]
    pub baseline_tps: Option<f64>,
    #[serde(default)]
    pub active_tps: Option<f64>,
    #[serde(default)]
    pub rolled_back: bool,
    #[serde(default)]
    pub rollback_reason: Option<String>,
    pub updated_at: String,
}

/// Persistent per-`(model_sha256, engine_build, hardware_id, vocab_fingerprint)` launch cache
/// storing adaptive speculative eligibility and automatic rollback verdicts (`0600` atomic).
pub struct SpeculativeLaunchCache;

impl SpeculativeLaunchCache {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SPEC_LAUNCH_CACHE_FILE)
    }

    /// Strictly side-effect-free read of saved launch cache entries.
    pub fn load_readonly(data_dir: &Path) -> Result<Vec<SpecLaunchCacheEntry>, String> {
        let path = Self::path(data_dir);
        reject_symlink_path(&path).map_err(|e| format!("Refused symlink launch cache: {e}"))?;
        let Some(raw) = read_bounded_regular_file_if_present(
            &path,
            MAX_SPEC_LAUNCH_CACHE_BYTES,
            SPEC_LAUNCH_CACHE_FILE,
        )
        .map_err(|e| format!("Could not read {SPEC_LAUNCH_CACHE_FILE}: {e}"))?
        else {
            return Ok(Vec::new());
        };
        serde_json::from_slice(&raw)
            .map_err(|e| format!("Could not parse {SPEC_LAUNCH_CACHE_FILE}: {e}"))
    }

    /// Evaluates greedy drift or `> 10%` tok/s regression and clamps `max_k = 0` when tripped.
    pub fn apply_rollback_guard(
        entry: &mut SpecLaunchCacheEntry,
        greedy_token_drift: bool,
        measured_tps: Option<f64>,
    ) -> bool {
        if let Some(tps) = measured_tps.filter(|v| v.is_finite() && *v > 0.0) {
            entry.active_tps = Some(tps);
        }
        if greedy_token_drift {
            entry.enabled = false;
            entry.max_k = 0;
            entry.rolled_back = true;
            entry.rollback_reason = Some(
                "Auto-rolled back: greedy token mismatch against serial reference decode.".into(),
            );
            entry.updated_at = Utc::now().to_rfc3339();
            return true;
        }
        if let (Some(base), Some(cur)) = (entry.baseline_tps, entry.active_tps)
            && base.is_finite()
            && base > 0.0
            && cur < base * 0.90
        {
            entry.enabled = false;
            entry.max_k = 0;
            entry.rolled_back = true;
            entry.rollback_reason = Some(format!(
                "Auto-rolled back: throughput dropped >10% ({cur:.1} vs {base:.1} tok/s)."
            ));
            entry.updated_at = Utc::now().to_rfc3339();
            return true;
        }
        false
    }

    pub fn record_outcome(
        data_dir: &Path,
        entry: SpecLaunchCacheEntry,
    ) -> Result<Vec<SpecLaunchCacheEntry>, String> {
        let path = Self::path(data_dir);
        reject_symlink_path(&path).map_err(|e| format!("Refused symlink launch cache: {e}"))?;
        let mut entries = Self::load_readonly(data_dir).unwrap_or_default();
        if let Some(existing) = entries.iter_mut().find(|e| e.key == entry.key) {
            *existing = entry;
        } else {
            entries.insert(0, entry);
        }
        entries.truncate(MAX_SPEC_LAUNCH_CACHE_ENTRIES);
        make_owner_only_dir(data_dir).map_err(|e| e.to_string())?;
        let mut bytes = serde_json::to_vec_pretty(&entries).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_owner_only_atomically(&path, &bytes).map_err(|e| e.to_string())?;
        Ok(entries)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SpeculativeValidation {
    pub compatible: bool, pub target_arch: Option<String>, pub draft_arch: Option<String>, pub combined_ram_bytes: u64, pub fits_ram: bool,
    pub reason: String, }
pub fn validate_speculative_pair(target_path: &Path, draft_path: &Path, host_ram_bytes: u64) -> SpeculativeValidation {
    let (Ok(tm), Ok(dm)) = (parse_gguf_header_path(target_path), parse_gguf_header_path(draft_path)) else {
        return SpeculativeValidation { compatible: false, target_arch: None, draft_arch: None, combined_ram_bytes: 0, fits_ram: false, reason: "Could not parse GGUF headers for target and draft models.".into() };
    };
    let (t_sz, d_sz) = (fs::metadata(target_path).map(|m| m.len()).unwrap_or(0), fs::metadata(draft_path).map(|m| m.len()).unwrap_or(0));
    let combined = ((t_sz.saturating_add(d_sz)) as f64 * 1.18) as u64;
    let usable_ram = physical_usable_budget_bytes(host_ram_bytes, None);
    let fits_ram = usable_ram > 0 && combined <= usable_ram;
    let arch_match = match (tm.architecture.as_deref(), dm.architecture.as_deref()) {
        (Some(ta), Some(da)) if !ta.trim().is_empty() && !da.trim().is_empty() => ta.eq_ignore_ascii_case(da),
        _ => false,
    };
    let tokenizer_model_mismatch = match (tm.tokenizer_model.as_deref(), dm.tokenizer_model.as_deref()) {
        (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
        _ => false,
    };
    let vocab_mismatch = match (tm.vocab_size, dm.vocab_size) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    };
    let tokenizer_verified = tm.tokenizer_model.is_some() && dm.tokenizer_model.is_some() && tm.vocab_size.is_some() && dm.vocab_size.is_some();
    let smaller_draft = d_sz > 0 && d_sz < t_sz;
    let compatible = arch_match && !tokenizer_model_mismatch && !vocab_mismatch && smaller_draft && fits_ram;
    let reason = if !arch_match {
        format!("Architecture missing or mismatched: target={:?} vs draft={:?}.", tm.architecture, dm.architecture)
    } else if tokenizer_model_mismatch {
        format!("Tokenizer model mismatch: target={:?} vs draft={:?}.", tm.tokenizer_model, dm.tokenizer_model)
    } else if vocab_mismatch {
        format!("Tokenizer vocab size mismatch: target={:?} vs draft={:?}.", tm.vocab_size, dm.vocab_size)
    } else if !smaller_draft {
        "Draft model must be non-empty and strictly smaller than target model.".into()
    } else if !fits_ram {
        "Combined target + draft working memory exceeds physical RAM budget (reserving >= max(4 GiB, 15%) for OS).".into()
    } else if tokenizer_verified {
        "Architecture, tokenizer model, and vocab size match; combined footprint fits RAM — ready for A/B speed check.".into()
    } else {
        "Architecture matches and fits RAM (tokenizer metadata unverified in GGUF header) — verify with A/B check.".into()
    };
    SpeculativeValidation { compatible, target_arch: tm.architecture, draft_arch: dm.architecture, combined_ram_bytes: combined, fits_ram, reason }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SpeculativeQualificationReport { pub keep_enabled: bool, pub baseline_tok_per_sec: f64, pub draft_tok_per_sec: f64, pub speedup_ratio: f64, pub summary: String, }
pub fn evaluate_speculative_benchmark(baseline_tps: f64, draft_tps: f64) -> SpeculativeQualificationReport {
    let ratio = if baseline_tps > 0.0 { draft_tps / baseline_tps } else { 0.0 };
    let keep = ratio >= 1.05 && draft_tps > 0.0;
    let summary = if keep {
        format!("Recommendation: speculative draft measured faster ({draft_tps:.1} vs {baseline_tps:.1} tok/s, {ratio:.2}x). Runtime config was not changed automatically.")
    } else {
        format!("Not recommended: draft did not beat baseline by >= 1.05x ({draft_tps:.1} vs {baseline_tps:.1} tok/s, {ratio:.2}x). Runtime config was not changed.")
    };
    SpeculativeQualificationReport { keep_enabled: keep, baseline_tok_per_sec: baseline_tps, draft_tok_per_sec: draft_tps, speedup_ratio: ratio, summary }
}
pub async fn qualify_speculative_loopback(base_url: &str, target_model: &str, draft_model: &str) -> Result<SpeculativeQualificationReport, String> {
    if !is_strict_loopback_endpoint(base_url) { return Err("Speculative qualification only runs against strict loopback endpoints.".into()); }
    let client = build_loopback_http_client(std::time::Duration::from_secs(45)).map_err(|e| e.to_string())?;
    let base = base_url.trim_end_matches('/');
    if let EndpointHealthState::Warming(msg) = probe_loopback_health(&client, base).await {
        return Err(msg);
    }
    let measure = |extra_draft: Option<&str>| {
        let (client, base, target_model, draft) = (client.clone(), base.to_string(), target_model.to_string(), extra_draft.map(ToString::to_string));
        async move {
            let mut body = json!({"model": target_model, "messages": [{"role": "user", "content": "Write a 40-word summary of local AI privacy."}], "max_tokens": 64, "temperature": 0.0});
            if let Some(d) = draft { body["speculative_draft_model"] = json!(d); }
            let probe = execute_streaming_chat_probe(&client, &base, body).await.map_err(|(_, msg)| msg)?;
            if let Some(tps) = probe.decode_tok_per_sec {
                return Ok::<f64, String>(tps);
            }
            if let Some(toks) = probe.completion_tokens
                && toks > 0
                && probe.wall_ms > 0
            {
                return Ok((toks as f64) / ((probe.wall_ms as f64) / 1000.0));
            }
            Err("Endpoint did not report real streaming token timestamps or usage.completion_tokens.".into())
        }
    };
    Ok(evaluate_speculative_benchmark(measure(None).await?, measure(Some(draft_model)).await?))
}
// Agent-Drivable Local AI MCP Tool Definitions & Dispatcher (#6–#11 + 2-Matrix)
pub fn local_ai_mcp_tool_definitions() -> Vec<Value> { let mut tools = vec![
        json!({"name": "cloak_models_matrix", "description": "Query Cloak's Recommended (subset) and Allowed model matrices right-sized for a machine's OS, RAM, VRAM, GPU backend, chip tier, and free disk space.", "inputSchema": {"type": "object", "properties": {"platform": {"type": "string"}, "ramGib": {"type": "integer"}, "vramGib": {"type": "integer"}, "backend": {"type": "string"}, "chipTier": {"type": "integer"}, "freeDiskGib": {"type": "integer"}}}}),
        json!({"name": "cloak_models_adopt_scan", "description": "Scan Ollama, LM Studio, Hugging Face cache, and Jan for zero-copy adoptable local weights (no duplicate bytes).", "inputSchema": {"type": "object", "properties": {"adoptPath": {"type": "string"}}}}),
        json!({"name": "cloak_sessions_import_scrub", "description": "Import and Privacy-Shield-scrub local coding sessions from Claude Code, Codex, Hermes, OpenCode, and Pi.", "inputSchema": {"type": "object", "properties": {"sources": {"type": "array", "items": {"type": "string"}}, "maxSessions": {"type": "integer"}}}}),
        json!({"name": "cloak_kv_cache_inspect", "description": "Inspect Cloak's encrypted KV cache status and optionally diagnose prompt-cache prefix breaks.", "inputSchema": {"type": "object", "properties": {"prevRequest": {"type": "object"}, "currRequest": {"type": "object"}, "usage": {"type": "object"}}}}),
        json!({"name": "cloak_lora_plan_or_propose", "description": "Compute Apple Silicon MLX QLoRA memory fit, list supervised LoRA jobs, or propose a new LoRA training job awaiting user approval.", "inputSchema": {"type": "object", "properties": {"action": {"type": "string", "enum": ["list", "plan", "propose"]}, "modelWeightBytes": {"type": "integer"}, "contextLength": {"type": "integer"}, "spec": {"type": "object"}}}}),
        json!({"name": "cloak_speculative_check", "description": "Validate tokenizer/RAM compatibility of a target+draft GGUF pair or evaluate an A/B tok/s benchmark.", "inputSchema": {"type": "object", "properties": {"targetPath": {"type": "string"}, "draftPath": {"type": "string"}, "baselineTps": {"type": "number"}, "draftTps": {"type": "number"}}}}),
        json!({"name": "cloak_routines_manage", "description": "List, upsert, delete, or dry-run-plan scheduled local routines under Cloak's SecurityProfile and Privacy Shield.", "inputSchema": {"type": "object", "properties": {"action": {"type": "string", "enum": ["list", "upsert", "remove", "plan"]}, "routine": {"type": "object"}, "id": {"type": "string"}}}}),
    ];
    tools.extend(crate::regents_work::tools());
    tools
}
fn confine_local_model_path(raw: &str, data_dir: &Path, home_dir: &Path, require_file: bool) -> Result<PathBuf, String> {
    let clean = raw.trim();
    let path = Path::new(clean);
    if clean.is_empty() || clean.starts_with('-') || clean.contains(['\0', '\n', '\r'])
        || path.components().any(|c| matches!(c, Component::ParentDir))
        || path.file_name().and_then(|n| n.to_str()).is_some_and(is_secret_filename)
    {
        return Err("Model path is invalid or contains disallowed characters.".into());
    }
    let sym = fs::symlink_metadata(path).map_err(|_| "Model path not found.".to_string())?;
    let is_symlink = sym.file_type().is_symlink();
    let hf_root = fs::canonicalize(home_dir.join(".cache/huggingface/hub")).ok();
    let target_meta = if is_symlink {
        let parent_in_hf = hf_root.as_deref().is_some_and(|r| path.parent().and_then(|p| fs::canonicalize(p).ok()).is_some_and(|p| p.starts_with(r)));
        if !parent_in_hf { return Err("Model path cannot be a symlink outside Hugging Face cache.".into()); }
        resolve_cache_entry_file(path, hf_root.as_deref()).ok_or("Model symlink escaped Hugging Face cache root.")?.1
    } else {
        sym
    };
    if require_file && !target_meta.is_file() { return Err("Model path must be a regular model file.".into()); }
    let canon = fs::canonicalize(path).map_err(|_| "Could not resolve model path.".to_string())?;
    let roots = [data_dir.join("models"), home_dir.join(".ollama/models"), home_dir.join(".lmstudio/models"), home_dir.join(".cache/huggingface/hub"), home_dir.join("jan/models"), home_dir.join("Library/Caches/llama.cpp")];
    if !roots.iter().filter_map(|r| fs::canonicalize(r).ok()).any(|root| canon.starts_with(&root)) {
        return Err("Model path must stay inside a supported local model directory.".into());
    }
    let logical_gguf = path.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.to_ascii_lowercase().ends_with(".gguf"));
    if target_meta.is_file() {
        let canon_gguf = canon.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.to_ascii_lowercase().ends_with(".gguf"));
        if !logical_gguf && !canon_gguf && !is_verified_ollama_gguf_blob(&canon) {
            return Err("Model file must be a .gguf weight or verified Ollama GGUF blob.".into());
        }
    }
    Ok(if is_symlink && logical_gguf { path.to_path_buf() } else { canon })
}
pub fn dispatch_local_ai_mcp_tool(data_dir: &Path, home_dir: &Path, name: &str, args: &Value, profile: SecurityProfile) -> Result<Value, String> {
    let ram_bytes = detect_system_memory_gib().unwrap_or(16).saturating_mul(1_073_741_824);
    match name {
        "cloak_regents_describe" | "cloak_regents_prepare" | "cloak_regents_skill_check" => {
            crate::regents_work::preview(name, args)
        }
        "cloak_models_matrix" => {
            let (allowed, recommended) = ModelMatrixStore::new(data_dir).load_verified();
            let mut q = detect_host_machine_spec(None, 0);
            if let Some(p) = args.get("platform").and_then(Value::as_str) { q.platform = p.to_string(); }
            if let Some(r) = args.get("ramGib").and_then(Value::as_u64) { q.ram_gib = r as u32; }
            if let Some(v) = args.get("vramGib").and_then(Value::as_u64) { q.vram_gib = Some(v as u32); }
            if let Some(b) = args.get("backend").and_then(Value::as_str) { q.backend = Some(b.to_string()); }
            if let Some(c) = args.get("chipTier").and_then(Value::as_u64) { q.chip_tier = c as u8; }
            if let Some(d) = args.get("freeDiskGib").and_then(Value::as_u64) { q.free_disk_gib = Some(d as u32); }
            serde_json::to_value(resolve_machine_model_matrix(&allowed, &recommended, &q)).map_err(|e| e.to_string())
        }
        "cloak_models_adopt_scan" => {
            if let Some(p) = args.get("adoptPath").and_then(Value::as_str) {
                let confined = confine_local_model_path(p, data_dir, home_dir, false)?;
                return serde_json::to_value(adopt_local_weight_zero_copy(&confined, data_dir, ram_bytes, None)?).map_err(|e| e.to_string());
            }
            serde_json::to_value(scan_adoptable_local_weights(home_dir, data_dir, ram_bytes)).map_err(|e| e.to_string())
        }
        "cloak_sessions_import_scrub" => {
            let sources: Vec<String> = args.get("sources").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(ToString::to_string).collect()).unwrap_or_default();
            serde_json::to_value(import_external_agent_sessions(home_dir, &sources, true, true, &[], args.get("maxSessions").and_then(Value::as_u64).unwrap_or(12) as usize)).map_err(|e| e.to_string())
        }
        "cloak_kv_cache_inspect" => {
            let launch_cache_entries = SpeculativeLaunchCache::load_readonly(data_dir)
                .map(|v| v.len())
                .unwrap_or(0);
            let prefix_diag = args
                .get("currRequest")
                .map(|curr| analyze_prefix_boundary(args.get("prevRequest"), curr, args.get("usage")));
            Ok(json!({
                "kvCache": open_sealed_kv_cache(data_dir)?.status(),
                "prefixDiagnostic": prefix_diag,
                "launchCacheEntries": launch_cache_entries,
            }))
        }
        "cloak_lora_plan_or_propose" => {
            let store = LoraJobStore::new(data_dir);
            match args.get("action").and_then(Value::as_str).unwrap_or("list") {
                "plan" => serde_json::to_value(estimate_apple_silicon_lora_plan(args.get("modelWeightBytes").and_then(Value::as_u64).unwrap_or(4 * 1_073_741_824), args.get("contextLength").and_then(Value::as_u64).unwrap_or(4096) as u32, ram_bytes, 4 * 1_073_741_824, 16, 1, 4)).map_err(|e| e.to_string()),
                "propose" => serde_json::to_value(store.propose_job(serde_json::from_value::<LoraTrainingJobSpec>(args.get("spec").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?)?).map_err(|e| e.to_string()),
                _ => serde_json::to_value(store.load()?).map_err(|e| e.to_string()),
            }
        }
        "cloak_speculative_check" => {
            if args.get("action").and_then(Value::as_str) == Some("launchCache") {
                let entries = SpeculativeLaunchCache::load_readonly(data_dir)?;
                return serde_json::to_value(entries).map_err(|e| e.to_string());
            }
            if let (Some(tfp), Some(dfp)) = (
                args.get("targetVocabFingerprint").and_then(Value::as_u64),
                args.get("draftVocabFingerprint").and_then(Value::as_u64),
            ) {
                validate_speculative_vocab_fingerprints(tfp, dfp)?;
            }
            if let (Some(bt), Some(dt)) = (args.get("baselineTps").and_then(Value::as_f64), args.get("draftTps").and_then(Value::as_f64)) { return serde_json::to_value(evaluate_speculative_benchmark(bt, dt)).map_err(|e| e.to_string()); }
            let (tp, dp) = (args.get("targetPath").and_then(Value::as_str).ok_or("targetPath required")?, args.get("draftPath").and_then(Value::as_str).ok_or("draftPath required")?);
            let target = confine_local_model_path(tp, data_dir, home_dir, true)?;
            let draft = confine_local_model_path(dp, data_dir, home_dir, true)?;
            serde_json::to_value(validate_speculative_pair(&target, &draft, ram_bytes)).map_err(|e| e.to_string())
        }
        "cloak_routines_manage" => {
            let store = LocalRoutineStore::new(data_dir);
            match args.get("action").and_then(Value::as_str).unwrap_or("list") {
                "upsert" => serde_json::to_value(store.upsert(serde_json::from_value::<LocalRoutineSpec>(args.get("routine").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?)?).map_err(|e| e.to_string()),
                "remove" => Ok(json!({"removed": store.remove(args.get("id").and_then(Value::as_str).ok_or("id required")?)?})),
                "plan" => { let id = args.get("id").and_then(Value::as_str).ok_or("id required")?; let r = store.load()?.into_iter().find(|x| x.id == id).ok_or("routine not found")?; serde_json::to_value(plan_routine_execution(&r, profile, &[])).map_err(|e| e.to_string()) }
                _ => serde_json::to_value(store.load()?).map_err(|e| e.to_string()),
            }
        }
        _ => Err(format!("unknown local_ai MCP tool '{name}'")),
    }
}
#[cfg(test)]
mod tests { use super::*;
    #[test] fn wave2_features_6_to_11_end_to_end() {
        // #6: thinking budget, cut-thought, repetition loop guard
        let (patched, changed) = apply_thinking_budget_to_request(br#"{"model":"qwen3","messages":[]}"#, Some(512)); assert!(changed);
        let pv: Value = serde_json::from_slice(&patched).unwrap(); assert_eq!(pv["reasoning_max_tokens"], 512);
        assert!(build_cut_thought_continuation("<think>checking options").contains("</think>"));
        let looped = "We should verify the checksum now. ".repeat(6); let lg = detect_and_trim_repetition_loop(&looped);
        assert!(lg.loop_detected && lg.trimmed_tokens > 0 && lg.suggested_presence_penalty == Some(0.6));
        // #7: zero-copy adopt scan + scrubbed agent session import
        let tmp = tempfile::tempdir().unwrap(); let home = tmp.path().join("home"); let data = tmp.path().join("data");
        let claude_dir = home.join(".claude/projects/demo"); fs::create_dir_all(&claude_dir).unwrap();
        fs::write(claude_dir.join("sess1.jsonl"), concat!(
            "{\"role\":\"user\",\"content\":\"Fix auth with key sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}\n",
            "{\"role\":\"assistant\",\"content\":\"Done, contact alice@example.com\"}\n"
        )).unwrap(); let imp = import_external_agent_sessions(&home, &[], true, true, &[], 10); assert_eq!(imp.conversations.len(), 1);
        assert!(imp.secrets_redacted >= 1 && imp.pii_masked >= 1); assert!(!imp.conversations[0].turns[0].user.contains("sk-ant-api03"));
        // #8: encrypted KV slot save/restore + prefix boundary diagnostic
        let rcpt = save_encrypted_kv_slot(&data, "conv-1", "qwen35", b"binary-kv-state").unwrap(); assert!(!rcpt.slot_hash.is_empty());
        assert_eq!(restore_encrypted_kv_slot(&data, "conv-1", "qwen35").unwrap().as_deref(), Some(b"binary-kv-state".as_slice()));
        let diag = analyze_prefix_boundary(
            Some(&json!({"messages":[{"role":"system","content":"Time: 2026-12-09 14:00"}],"tools":[{"name":"a"}]})),
            &json!({"messages":[{"role":"system","content":"Time: 2026-12-09 14:01"}],"tools":[{"name":"b"}]}),
            Some(&json!({"prompt_tokens":1000,"prompt_tokens_details":{"cached_tokens":200}})),); assert_eq!(diag.hit_rate_pct, Some(20));
        assert!(diag.cache_busters.len() >= 2);
        // #9: MLX LoRA progress parser & step-1 ETA + promotion gate
        let pt = parse_mlx_lora_metric_line("Iter 11: Train loss 1.245, Val loss 1.310, It/sec 1.2, Tokens/sec 850.5", 101, Some(10_000), 20_000).unwrap();
        assert_eq!((pt.iter, pt.eta_seconds), (11, Some(90))); assert!(evaluate_lora_promotion(80.0, 90.0, 60.0, 58.0).promote_recommended);
        assert!(!evaluate_lora_promotion(80.0, 72.0, 60.0, 60.0).promote_recommended);
        // #10: profile-gated scheduled routine + Local AI MCP dispatcher
        let r_res = dispatch_local_ai_mcp_tool(&data, &home, "cloak_routines_manage", &json!({ "action": "upsert",
            "routine": {"id":"r1","title":"Nightly Digest","scheduleCron":"0 2 * * *","prompt":"Summarize alice@example.com notes","allowWebResearch":true,"enabled":true}
        }), SecurityProfile::LocalOnly).unwrap(); assert_eq!(r_res["id"], "r1");
        let plan_local = dispatch_local_ai_mcp_tool(&data, &home, "cloak_routines_manage", &json!({"action":"plan","id":"r1"}), SecurityProfile::LocalOnly).unwrap();
        assert_eq!(plan_local["webSearchAllowed"], false);
        let plan_anon = dispatch_local_ai_mcp_tool(&data, &home, "cloak_routines_manage", &json!({"action":"plan","id":"r1"}), SecurityProfile::AnonCloud).unwrap();
        assert_eq!(plan_anon["routeViaTor"], true);
        assert!(!plan_anon["redactedQuery"].as_str().unwrap().contains("alice@example.com"));
        // #19 schema bounds: oversized title & invalid cron rejected
        assert!(LocalRoutineStore::new(&data).upsert(LocalRoutineSpec { id: "bad1".into(), title: "a".repeat(121), schedule_cron: "0 8 * * *".into(), prompt: "ok".into(), allow_web_research: false, enabled: true, last_run_at: None, last_summary: None }).is_err());
        assert!(LocalRoutineStore::new(&data).upsert(LocalRoutineSpec { id: "bad2".into(), title: "Ok".into(), schedule_cron: "every tuesday".into(), prompt: "ok".into(), allow_web_research: false, enabled: true, last_run_at: None, last_summary: None }).is_err());
        // #11: speculative A/B gate
        assert!(evaluate_speculative_benchmark(40.0, 55.0).keep_enabled); assert!(!evaluate_speculative_benchmark(40.0, 39.0).keep_enabled);
    } }
