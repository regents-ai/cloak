//! First-class Hermes Agent 1.0.0 integration (Hermes Desktop, Hermes CLI, and Profiles).
//!
//! Provides zero-config detection across macOS, Windows, and Linux; comment-preserving,
//! byte-reversibly backed-up `config.yaml` wiring (`providers.cloak`, active `model`,
//! optional $0 local `auxiliary` split, and native Streamable HTTP `mcp_servers.cloak-context`);
//! drop-in `$HERMES_HOME/plugins/model-providers/cloak/` provider registration; and a read-only
//! pre-flight secret/PII leak audit before local-to-cloud Hermes migration.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::agents::{
    AgentAutoWirer, AgentError, ContextMcpWireOutcome, LocalToolDetector, TargetShell, WireOutcome,
    WiringMode, remove_env_profiles_for_tool, write_env_profiles_for_tool,
};
use crate::local_models_studio::ConnectedAppModelSpec;
use crate::privacy_shield::PrivacyShield;
use crate::scrub_engine::ScrubEngine;
use crate::security_profile::SecurityProfile;
use crate::state::{constant_time_eq, hash_api_key};
use crate::storage;

pub const HERMES_PROVIDER_START: &str = "# >>> cloak-managed:provider >>>";
pub const HERMES_PROVIDER_END: &str = "# <<< cloak-managed:provider <<<";
pub const HERMES_MODEL_START: &str = "# >>> cloak-managed:model >>>";
pub const HERMES_MODEL_END: &str = "# <<< cloak-managed:model <<<";
pub const HERMES_AUX_START: &str = "# >>> cloak-managed:auxiliary >>>";
pub const HERMES_AUX_END: &str = "# <<< cloak-managed:auxiliary <<<";
pub const HERMES_MCP_START: &str = "# >>> cloak-context-mcp >>>";
pub const HERMES_MCP_END: &str = "# <<< cloak-context-mcp <<<";
pub const HERMES_SESSION_AFFINITY_HEADER: &str = "X-Cloak-Session-Id";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesProfileStatus {
    pub name: String,
    pub home_dir: String,
    pub config_path: String,
    pub is_active: bool,
    pub provider_wired: bool,
    pub active_model_routed: bool,
    pub local_aux_enabled: bool,
    pub context_mcp_wired: bool,
    pub plugin_installed: bool,
    pub has_memories: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesInstallationStatus {
    pub detected: bool,
    pub has_desktop_app: bool,
    pub desktop_app_path: Option<String>,
    pub desktop_variant: Option<String>,
    pub has_cli: bool,
    pub cli_path: Option<String>,
    pub active_profile: String,
    pub profiles: Vec<HermesProfileStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesWireOptions {
    #[serde(default)]
    pub profile_name: Option<String>,
    #[serde(default = "default_true")]
    pub switch_active_model: bool,
    #[serde(default = "default_true")]
    pub wire_context_mcp: bool,
    #[serde(default)]
    pub local_aux_enabled: bool,
    #[serde(default = "default_true")]
    pub install_plugin: bool,
}

fn default_true() -> bool { true }

impl Default for HermesWireOptions {
    fn default() -> Self {
        Self {
            profile_name: None,
            switch_active_model: true,
            wire_context_mcp: true,
            local_aux_enabled: false,
            install_plugin: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesWireOutcome {
    pub profile_name: String,
    pub config_path: String,
    pub plugin_path: Option<String>,
    pub wire: WireOutcome,
    pub context_mcp: Option<ContextMcpWireOutcome>,
    pub active_model_switched: bool,
    pub local_aux_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesCloudFinding {
    pub relative_path: String,
    pub severity: String,
    pub category: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesCloudAuditReport {
    pub profile_name: String,
    pub scanned_files: usize,
    pub secret_finding_count: usize,
    pub pii_finding_count: usize,
    pub clean: bool,
    pub findings: Vec<HermesCloudFinding>,
    pub summary: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HermesBackup {
    config_existed: bool,
    created_providers_section: bool,
    created_mcp_section: bool,
    created_aux_section: bool,
    previous_model_block: Option<String>,
    previous_cloak_provider: Option<String>,
    previous_cloak_mcp: Option<String>,
    previous_aux_children: BTreeMap<String, String>,
}

fn sanitize_profile_name(raw: Option<&str>, home: &Path) -> String {
    let candidate = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| read_active_profile(home));
    if candidate == "default"
        || (!candidate.is_empty()
            && candidate.len() <= 64
            && !candidate.starts_with('.')
            && candidate.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
    {
        candidate
    } else {
        "default".into()
    }
}

pub fn read_active_profile(home: &Path) -> String {
    let raw = fs::read_to_string(home.join(".hermes/active_profile")).unwrap_or_default();
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 64
        && !trimmed.starts_with('.')
        && trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        trimmed.to_string()
    } else {
        "default".into()
    }
}

pub fn hermes_home_for_profile(home: &Path, profile_name: Option<&str>) -> PathBuf {
    let name = sanitize_profile_name(profile_name, home);
    if name == "default" {
        home.join(".hermes")
    } else {
        home.join(".hermes").join("profiles").join(name)
    }
}

fn backup_file_for_profile(backups: &Path, profile_name: &str) -> PathBuf {
    backups.join(format!("hermes-{profile_name}.json"))
}

fn detect_desktop_app(home: &Path, check_app_bundles: bool) -> (Option<String>, Option<String>) {
    if !check_app_bundles {
        return (None, None);
    }
    #[cfg(target_os = "macos")]
    {
        for (bundle, variant) in [
            ("/Applications/Hermes.app", "full"),
            ("/Applications/Hermes Agent.app", "bundled"),
            ("/Applications/Hermes Light.app", "light"),
        ] {
            if Path::new(bundle).exists() {
                return (Some(bundle.into()), Some(variant.into()));
            }
        }
        for (rel, variant) in [
            ("Applications/Hermes.app", "full"),
            ("Applications/Hermes Agent.app", "bundled"),
            ("Applications/Hermes Light.app", "light"),
        ] {
            let p = home.join(rel);
            if p.exists() {
                return (Some(p.to_string_lossy().into_owned()), Some(variant.into()));
            }
        }
    }
    #[cfg(windows)]
    {
        for (rel, variant) in [
            (r"AppData\Local\Programs\Hermes\Hermes.exe", "full"),
            (r"AppData\Local\Programs\Hermes Agent\Hermes Agent.exe", "bundled"),
            (r"AppData\Local\Programs\Hermes Light\Hermes Light.exe", "light"),
        ] {
            let p = home.join(rel);
            if p.exists() {
                return (Some(p.to_string_lossy().into_owned()), Some(variant.into()));
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        for (rel, variant) in [(".config/Hermes", "full"), (".config/Hermes Agent", "bundled")] {
            let p = home.join(rel);
            if p.exists() {
                return (Some(p.to_string_lossy().into_owned()), Some(variant.into()));
            }
        }
    }
    let _ = home;
    (None, None)
}

fn find_hermes_cli(home: &Path, search_dirs: Option<&[PathBuf]>) -> Option<String> {
    let mut dirs = match search_dirs {
        Some(d) => d.to_vec(),
        None => LocalToolDetector::default_search_directories(home),
    };
    let hermes_bin = home.join(".hermes/bin");
    if !dirs.contains(&hermes_bin) {
        dirs.insert(0, hermes_bin);
    }
    for dir in &dirs {
        for bin in ["hermes", "hermes-light"] {
            #[cfg(windows)]
            let candidates: Vec<PathBuf> = [".exe", ".cmd", ".bat", ".ps1", ""]
                .iter().map(|ext| dir.join(format!("{bin}{ext}"))).collect();
            #[cfg(not(windows))]
            let candidates = vec![dir.join(bin)];
            for cand in candidates {
                if cand.is_file() {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        if fs::metadata(&cand).ok().is_some_and(|m| (m.permissions().mode() & 0o111) != 0) {
                            return Some(cand.to_string_lossy().into_owned());
                        }
                    }
                    #[cfg(not(unix))]
                    return Some(cand.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

fn inspect_profile(
    name: &str,
    dir: &Path,
    active_profile: &str,
    openai_base_url: &str,
    context_mcp_url: &str,
) -> HermesProfileStatus {
    let config_path = dir.join("config.yaml");
    let text = fs::read_to_string(&config_path).unwrap_or_default();
    let provider_wired = text.contains(HERMES_PROVIDER_START)
        && (openai_base_url.is_empty() || text.contains(openai_base_url));
    let active_model_routed = text.contains(HERMES_MODEL_START);
    let local_aux_enabled = text.contains(HERMES_AUX_START);
    let context_mcp_wired = text.contains(HERMES_MCP_START)
        && (context_mcp_url.is_empty() || text.contains(context_mcp_url));
    let plugin_installed = dir.join("plugins/model-providers/cloak/plugin.yaml").is_file();
    let has_memories = dir.join("memories/USER.md").is_file() || dir.join("memories/MEMORY.md").is_file();
    HermesProfileStatus {
        name: name.into(),
        home_dir: dir.to_string_lossy().into_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        is_active: name == active_profile,
        provider_wired,
        active_model_routed,
        local_aux_enabled,
        context_mcp_wired,
        plugin_installed,
        has_memories,
    }
}

pub fn detect_hermes_installation(
    home: &Path,
    openai_base_url: &str,
    context_mcp_url: &str,
    search_dirs: Option<&[PathBuf]>,
    check_app_bundles: bool,
) -> HermesInstallationStatus {
    let (desktop_app_path, desktop_variant) = detect_desktop_app(home, check_app_bundles);
    let cli_path = find_hermes_cli(home, search_dirs);
    let active_profile = read_active_profile(home);
    let root = home.join(".hermes");
    let mut profiles = Vec::new();
    if root.is_dir() || desktop_app_path.is_some() || cli_path.is_some() {
        profiles.push(inspect_profile("default", &root, &active_profile, openai_base_url, context_mcp_url));
    }
    if let Ok(entries) = fs::read_dir(root.join("profiles")) {
        let mut names: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if !p.is_dir() { return None; }
                let name = e.file_name().to_str()?.to_string();
                if name.starts_with('.') || name == "default" { return None; }
                let real = p.join("config.yaml").is_file() || p.join("SOUL.md").is_file() || p.join("memories").is_dir();
                real.then_some((name, p))
            })
            .collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, p) in names {
            profiles.push(inspect_profile(&name, &p, &active_profile, openai_base_url, context_mcp_url));
        }
    }
    let detected = desktop_app_path.is_some() || cli_path.is_some() || root.is_dir();
    HermesInstallationStatus {
        detected,
        has_desktop_app: desktop_app_path.is_some(),
        desktop_app_path,
        desktop_variant,
        has_cli: cli_path.is_some(),
        cli_path,
        active_profile,
        profiles,
    }
}

pub fn is_hermes_wired(base_url: &str, openai_base_url: &str, home: &Path) -> bool {
    let prof_dir = hermes_home_for_profile(home, None);
    let cfg = fs::read_to_string(prof_dir.join("config.yaml")).unwrap_or_default();
    if cfg.contains(HERMES_PROVIDER_START) && (cfg.contains(openai_base_url) || cfg.contains(base_url)) {
        return true;
    }
    let fallback = home.join(".cloak/agents/hermes.env");
    fs::read_to_string(fallback).is_ok_and(|t| t.contains(openai_base_url) || t.contains(base_url))
}

pub fn is_hermes_context_mcp_wired(context_mcp_url: &str, home: &Path) -> bool {
    let prof_dir = hermes_home_for_profile(home, None);
    fs::read_to_string(prof_dir.join("config.yaml"))
        .is_ok_and(|t| t.contains(HERMES_MCP_START) && t.contains(context_mcp_url))
}

pub fn wired_hermes_api_key(home: &Path) -> Option<String> {
    let prof_dir = hermes_home_for_profile(home, None);
    if let Ok(text) = fs::read_to_string(prof_dir.join("config.yaml"))
        && let Some(start) = text.find(HERMES_PROVIDER_START)
        && let Some(end_rel) = text[start..].find(HERMES_PROVIDER_END)
    {
        let block = &text[start..start + end_rel];
        for line in block.lines() {
            if let Some(rest) = line.trim().strip_prefix("api_key:") {
                let cleaned = rest.trim().trim_matches(['"', '\'']);
                if !cleaned.is_empty() { return Some(cleaned.to_string()); }
            }
        }
    }
    None
}

// ---- Comment-Preserving Indentation-Aware YAML Helpers ----

fn strip_lines_between(text: &str, start_marker: &str, end_marker: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == start_marker {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == end_marker { skipping = false; }
            continue;
        }
        out.push(line);
    }
    out.join("\n")
}

fn is_top_level_key(line: &str, key: &str) -> bool {
    if line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') { return false; }
    let Some(rest) = line.strip_prefix(key) else { return false; };
    rest.starts_with(':')
}

fn is_any_top_level_key(line: &str) -> bool {
    if line.is_empty() || line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') || line.starts_with('-') {
        return false;
    }
    line.contains(':')
}

/// Finds `(start_line_idx, end_line_idx_exclusive)` of a top-level YAML section.
fn find_top_section(lines: &[&str], key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| is_top_level_key(l, key))?;
    let mut end = start + 1;
    while end < lines.len() {
        if is_any_top_level_key(lines[end]) { break; }
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some((start, end))
}

/// Extracts and removes an indented child key (at 2-space indent) inside a top-level YAML mapping.
fn extract_child_block(lines: &mut Vec<String>, sec_start: usize, sec_end: &mut usize, child_key: &str) -> Option<String> {
    let mut idx = sec_start + 1;
    let prefix = format!("  {child_key}:");
    while idx < *sec_end {
        if lines[idx].starts_with(&prefix) {
            let mut c_end = idx + 1;
            while c_end < *sec_end {
                let l = &lines[c_end];
                if !l.trim().is_empty() && !l.trim_start().starts_with('#') {
                    let indent = l.len() - l.trim_start_matches(' ').len();
                    if indent <= 2 { break; }
                }
                c_end += 1;
            }
            let removed = lines.drain(idx..c_end).collect::<Vec<_>>().join("\n");
            *sec_end -= c_end - idx;
            return Some(removed);
        }
        idx += 1;
    }
    None
}

fn upsert_yaml_mapping_child(
    text: &str,
    top_key: &str,
    child_keys: &[&str],
    start_marker: &str,
    end_marker: &str,
    indented_block: &str,
) -> (String, bool, BTreeMap<String, String>) {
    let stripped = strip_lines_between(text, start_marker, end_marker);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut displaced = BTreeMap::new();
    if let Some((start, mut end)) = find_top_section(&refs, top_key) {
        // Normalize `providers: {}` or `mcp_servers: null` to `providers:`
        let trimmed = lines[start].trim();
        if trimmed == format!("{top_key}: {{}}") || trimmed == format!("{top_key}: null") || trimmed == format!("{top_key}: ~") {
            lines[start] = format!("{top_key}:");
        }
        for &ck in child_keys {
            if let Some(prev) = extract_child_block(&mut lines, start, &mut end, ck) {
                displaced.insert(ck.to_string(), prev);
            }
        }
        let block_lines: Vec<String> = indented_block.lines().map(ToString::to_string).collect();
        let insert_at = start + 1;
        lines.splice(insert_at..insert_at, block_lines);
        let mut out = lines.join("\n").trim_end_matches('\n').to_string();
        out.push('\n');
        (out, false, displaced)
    } else {
        let mut out = stripped.trim_end_matches('\n').to_string();
        if !out.is_empty() { out.push_str("\n\n"); }
        out.push_str(&format!("{top_key}:\n{indented_block}\n"));
        (out, true, displaced)
    }
}

fn remove_yaml_mapping_child(
    text: &str,
    top_key: &str,
    start_marker: &str,
    end_marker: &str,
    restore_children: &BTreeMap<String, String>,
    created_section: bool,
) -> String {
    let stripped = strip_lines_between(text, start_marker, end_marker);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    if let Some((start, end)) = find_top_section(&refs, top_key) {
        if !restore_children.is_empty() {
            let mut insert_lines = Vec::new();
            for block in restore_children.values() {
                insert_lines.extend(block.lines().map(ToString::to_string));
            }
            lines.splice((start + 1)..(start + 1), insert_lines);
        } else if created_section {
            let has_remaining = lines[(start + 1)..end]
                .iter().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
            if !has_remaining {
                lines.drain(start..end);
            }
        }
    }
    let trimmed = lines.join("\n").trim_matches('\n').to_string();
    if trimmed.is_empty() { String::new() } else { format!("{trimmed}\n") }
}

fn replace_top_model_section(text: &str, managed_block: &str) -> (String, Option<String>) {
    let stripped = strip_lines_between(text, HERMES_MODEL_START, HERMES_MODEL_END);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let block_lines: Vec<String> = managed_block.lines().map(ToString::to_string).collect();
    if let Some((start, end)) = find_top_section(&refs, "model") {
        let prev = lines[start..end].join("\n");
        lines.splice(start..end, block_lines);
        let mut out = lines.join("\n").trim_end_matches('\n').to_string();
        out.push('\n');
        (out, Some(prev))
    } else {
        let rest = stripped.trim_start_matches('\n');
        let out = if rest.is_empty() {
            format!("{managed_block}\n")
        } else {
            format!("{managed_block}\n\n{}\n", rest.trim_end_matches('\n'))
        };
        (out, None)
    }
}

fn restore_top_model_section(text: &str, previous_model_block: Option<&str>) -> String {
    if !text.contains(HERMES_MODEL_START) {
        return text.to_string();
    }
    let mut out = Vec::new();
    let mut skipping = false;
    let mut restored = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == HERMES_MODEL_START {
            skipping = true;
            if let Some(prev) = previous_model_block && !restored {
                out.extend(prev.lines());
                restored = true;
            }
            continue;
        }
        if skipping {
            if trimmed == HERMES_MODEL_END { skipping = false; }
            continue;
        }
        out.push(line);
    }
    let joined = out.join("\n").trim_matches('\n').to_string();
    if joined.is_empty() { String::new() } else { format!("{joined}\n") }
}

fn yaml_escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

fn install_hermes_provider_plugin(profile_dir: &Path, openai_base_url: &str) -> Result<PathBuf, AgentError> {
    let dir = profile_dir.join("plugins/model-providers/cloak");
    storage::make_owner_only_dir(&dir)?;
    let yaml_path = dir.join("plugin.yaml");
    let py_path = dir.join("__init__.py");
    let plugin_yaml = concat!(
        "name: cloak-provider\n",
        "kind: model-provider\n",
        "version: 1.0.0\n",
        "description: Regents Cloak local privacy gateway (Secret Tripwire, PII Shield, Local AI & Private Cloud)\n",
        "author: Regents\n",
    );
    let escaped_url = yaml_escape(openai_base_url);
    let init_py = [
        "\"\"\"Regents Cloak native model-provider profile for Hermes Agent 1.0.0.\"\"\"".to_string(),
        "from providers import register_provider".into(),
        "from providers.base import ProviderProfile".into(),
        String::new(),
        "cloak_provider = ProviderProfile(".into(),
        "    name=\"cloak\",".into(),
        "    aliases=(\"regents-cloak\", \"cloakdoor\"),".into(),
        "    display_name=\"Regents Cloak (Private Gateway)\",".into(),
        "    description=\"Local AI ($0) + private cloud with Secret Tripwire, prompt-cache-safe PII shield & Tor\",".into(),
        "    signup_url=\"https://regents.sh/cloak/download\",".into(),
        "    env_vars=(\"CLOAK_API_KEY\", \"OPENAI_API_KEY\", \"OPENAI_BASE_URL\"),".into(),
        format!("    base_url=\"{escaped_url}\","),
        "    default_aux_model=\"cloak-local-only\",".into(),
        ")".into(),
        String::new(),
        "register_provider(cloak_provider)".into(),
        String::new(),
    ]
    .join("\n");
    storage::write_owner_only_atomically(&yaml_path, plugin_yaml.as_bytes())?;
    storage::write_owner_only_atomically(&py_path, init_py.as_bytes())?;
    Ok(dir)
}

fn remove_hermes_provider_plugin(profile_dir: &Path) -> bool {
    let dir = profile_dir.join("plugins/model-providers/cloak");
    if dir.exists() { fs::remove_dir_all(&dir).is_ok() } else { false }
}

fn load_backup(path: &Path) -> Option<HermesBackup> {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

fn save_backup(path: &Path, backup: &HermesBackup) -> Result<(), AgentError> {
    storage::write_owner_only_atomically(path, &serde_json::to_vec_pretty(backup)?)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn wire_hermes(
    opts: &HermesWireOptions,
    base_url: &str,
    openai_base_url: &str,
    context_mcp_url: &str,
    api_key: &str,
    home: &Path,
    backup_dir: Option<&Path>,
    shell: TargetShell,
    model_spec: Option<&ConnectedAppModelSpec>,
) -> Result<HermesWireOutcome, AgentError> {
    let profile_name = sanitize_profile_name(opts.profile_name.as_deref(), home);
    let profile_dir = hermes_home_for_profile(home, Some(&profile_name));
    storage::make_owner_only_dir(&profile_dir)?;
    let default_backups = home.join(".cloak/agent-backups");
    let backups = backup_dir.unwrap_or(&default_backups);
    storage::make_owner_only_dir(backups)?;
    let backup_path = backup_file_for_profile(backups, &profile_name);
    let config_path = profile_dir.join("config.yaml");

    let mut backup = load_backup(&backup_path).unwrap_or_else(|| HermesBackup {
        config_existed: config_path.exists(),
        ..Default::default()
    });
    let mut text = fs::read_to_string(&config_path).unwrap_or_default();

    let ctx_len = model_spec.map(|s| s.context_window).unwrap_or(32_768);
    let supports_tools = model_spec.map(|s| s.supports_tool_use).unwrap_or(true);
    let supports_vision = model_spec
        .map(|s| s.input_modalities.iter().any(|m| m.eq_ignore_ascii_case("image")))
        .unwrap_or(false);
    let local_display = model_spec
        .map(|s| format!("{} (Cloak Local $0)", s.display_name))
        .unwrap_or_else(|| "Cloak Local AI ($0)".into());

    let url = yaml_escape(openai_base_url);
    let key = yaml_escape(api_key);
    let local_name = yaml_escape(&local_display);
    let provider_block = [
        format!("  {HERMES_PROVIDER_START}"),
        "  cloak:".into(),
        "    name: \"Regents Cloak\"".into(),
        format!("    base_url: \"{url}\""),
        format!("    api_key: \"{key}\""),
        "    api_mode: \"chat_completions\"".into(),
        "    discover_models: true".into(),
        format!("    session_affinity_header: \"{HERMES_SESSION_AFFINITY_HEADER}\""),
        format!("    context_length: {ctx_len}"),
        "    capabilities:".into(),
        format!("      tools: {supports_tools}"),
        format!("      vision: {supports_vision}"),
        "    models:".into(),
        "      cloak:".into(),
        "        display_name: \"Cloak (Active Rail)\"".into(),
        "      cloak-local-only:".into(),
        format!("        display_name: \"{local_name}\""),
        format!("  {HERMES_PROVIDER_END}"),
    ]
    .join("\n");
    let (next_text, created_prov, displaced_prov) = upsert_yaml_mapping_child(
        &text, "providers", &["cloak"], HERMES_PROVIDER_START, HERMES_PROVIDER_END, &provider_block,
    );
    text = next_text;
    if !backup_path.exists() {
        backup.created_providers_section = created_prov;
        if let Some(prev) = displaced_prov.get("cloak") {
            backup.previous_cloak_provider = Some(prev.clone());
        }
    }

    if opts.switch_active_model {
        let model_block = [
            HERMES_MODEL_START.to_string(),
            "model:".into(),
            "  default: cloak".into(),
            "  provider: cloak".into(),
            format!("  base_url: \"{url}\""),
            HERMES_MODEL_END.to_string(),
        ]
        .join("\n");
        let (next_text, prev_model) = replace_top_model_section(&text, &model_block);
        text = next_text;
        if backup.previous_model_block.is_none() {
            backup.previous_model_block = prev_model;
        }
    } else if text.contains(HERMES_MODEL_START) {
        text = restore_top_model_section(&text, backup.previous_model_block.as_deref());
    }

    if opts.local_aux_enabled {
        let aux_block = [
            format!("  {HERMES_AUX_START}"),
            "  compression:".into(),
            "    provider: cloak".into(),
            "    model: cloak-local-only".into(),
            "  session_search:".into(),
            "    provider: cloak".into(),
            "    model: cloak-local-only".into(),
            format!("  {HERMES_AUX_END}"),
        ]
        .join("\n");
        let (next_text, created_aux, displaced_aux) = upsert_yaml_mapping_child(
            &text, "auxiliary", &["compression", "session_search"], HERMES_AUX_START, HERMES_AUX_END, &aux_block,
        );
        text = next_text;
        if !backup.created_aux_section && created_aux {
            backup.created_aux_section = true;
        }
        for (k, v) in displaced_aux {
            backup.previous_aux_children.entry(k).or_insert(v);
        }
    } else if text.contains(HERMES_AUX_START) {
        text = remove_yaml_mapping_child(
            &text, "auxiliary", HERMES_AUX_START, HERMES_AUX_END, &backup.previous_aux_children, backup.created_aux_section,
        );
    }

    let mut context_mcp_outcome = None;
    if opts.wire_context_mcp && !context_mcp_url.is_empty() {
        let mcp_block = [
            format!("  {HERMES_MCP_START}"),
            format!("  {}:", AgentAutoWirer::CONTEXT_MCP_SERVER_NAME),
            format!("    url: \"{}\"", yaml_escape(context_mcp_url)),
            "    headers:".into(),
            format!("      Authorization: \"Bearer {key}\""),
            format!("  {HERMES_MCP_END}"),
        ]
        .join("\n");
        let (next_text, created_mcp, displaced_mcp) = upsert_yaml_mapping_child(
            &text, "mcp_servers", &[AgentAutoWirer::CONTEXT_MCP_SERVER_NAME], HERMES_MCP_START, HERMES_MCP_END, &mcp_block,
        );
        text = next_text;
        if !backup.created_mcp_section && created_mcp {
            backup.created_mcp_section = true;
        }
        if let Some(prev) = displaced_mcp.get(AgentAutoWirer::CONTEXT_MCP_SERVER_NAME) && backup.previous_cloak_mcp.is_none() {
            backup.previous_cloak_mcp = Some(prev.clone());
        }
        context_mcp_outcome = Some(ContextMcpWireOutcome {
            tool_id: "hermes".into(),
            tool_name: "Hermes".into(),
            config_path: config_path.to_string_lossy().into_owned(),
            summary: format!("Added `{}` Streamable HTTP MCP server to {}.", AgentAutoWirer::CONTEXT_MCP_SERVER_NAME, config_path.display()),
        });
    }

    save_backup(&backup_path, &backup)?;
    storage::write_owner_only_atomically(&config_path, text.as_bytes())?;

    let plugin_path = if opts.install_plugin {
        Some(install_hermes_provider_plugin(&profile_dir, openai_base_url)?.to_string_lossy().into_owned())
    } else {
        None
    };

    let _ = write_env_profiles_for_tool(
        "hermes",
        &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("CLOAK_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url)],
        home,
        shell,
    );

    let summary = if opts.switch_active_model {
        format!("Privacy ON for Hermes ({profile_name}): wired native provider, active route, prompt-cache session affinity, and Context MCP in {}.", config_path.display())
    } else {
        format!("Registered Regents Cloak provider in {} (select Cloak in Hermes Desktop or `/model`).", config_path.display())
    };
    let launch_hint = if opts.switch_active_model {
        "Open Hermes Desktop or run `hermes` — every turn now routes through Cloak with prompt caching preserved."
    } else {
        "Open Hermes Desktop or run `hermes model` and pick Regents Cloak."
    };
    Ok(HermesWireOutcome {
        profile_name,
        config_path: config_path.to_string_lossy().into_owned(),
        plugin_path,
        wire: WireOutcome {
            tool_id: "hermes".into(),
            tool_name: "Hermes".into(),
            mode: WiringMode::NativeConfig,
            config_path: config_path.to_string_lossy().into_owned(),
            summary,
            launch_hint: Some(launch_hint.into()),
        },
        context_mcp: context_mcp_outcome,
        active_model_switched: opts.switch_active_model,
        local_aux_enabled: opts.local_aux_enabled,
    })
}

pub fn wire_hermes_context_mcp(
    profile_name: Option<&str>,
    context_mcp_url: &str,
    api_key: &str,
    home: &Path,
    backup_dir: Option<&Path>,
) -> Result<ContextMcpWireOutcome, AgentError> {
    let pname = sanitize_profile_name(profile_name, home);
    let profile_dir = hermes_home_for_profile(home, Some(&pname));
    storage::make_owner_only_dir(&profile_dir)?;
    let default_backups = home.join(".cloak/agent-backups");
    let backups = backup_dir.unwrap_or(&default_backups);
    storage::make_owner_only_dir(backups)?;
    let backup_path = backup_file_for_profile(backups, &pname);
    let config_path = profile_dir.join("config.yaml");
    let mut backup = load_backup(&backup_path).unwrap_or_else(|| HermesBackup {
        config_existed: config_path.exists(),
        ..Default::default()
    });
    let text = fs::read_to_string(&config_path).unwrap_or_default();
    let mcp_block = [
        format!("  {HERMES_MCP_START}"),
        format!("  {}:", AgentAutoWirer::CONTEXT_MCP_SERVER_NAME),
        format!("    url: \"{}\"", yaml_escape(context_mcp_url)),
        "    headers:".into(),
        format!("      Authorization: \"Bearer {}\"", yaml_escape(api_key)),
        format!("  {HERMES_MCP_END}"),
    ]
    .join("\n");
    let (next_text, created_mcp, displaced_mcp) = upsert_yaml_mapping_child(
        &text, "mcp_servers", &[AgentAutoWirer::CONTEXT_MCP_SERVER_NAME], HERMES_MCP_START, HERMES_MCP_END, &mcp_block,
    );
    if !backup.created_mcp_section && created_mcp { backup.created_mcp_section = true; }
    if let Some(prev) = displaced_mcp.get(AgentAutoWirer::CONTEXT_MCP_SERVER_NAME) && backup.previous_cloak_mcp.is_none() {
        backup.previous_cloak_mcp = Some(prev.clone());
    }
    save_backup(&backup_path, &backup)?;
    storage::write_owner_only_atomically(&config_path, next_text.as_bytes())?;
    Ok(ContextMcpWireOutcome {
        tool_id: "hermes".into(),
        tool_name: "Hermes".into(),
        config_path: config_path.to_string_lossy().into_owned(),
        summary: format!("Added `{}` Streamable HTTP MCP server to {}.", AgentAutoWirer::CONTEXT_MCP_SERVER_NAME, config_path.display()),
    })
}

pub fn unwire_hermes_context_mcp(
    profile_name: Option<&str>,
    home: &Path,
    backup_dir: Option<&Path>,
) -> Result<bool, AgentError> {
    let pname = sanitize_profile_name(profile_name, home);
    let config_path = hermes_home_for_profile(home, Some(&pname)).join("config.yaml");
    if !config_path.exists() { return Ok(false); }
    let text = fs::read_to_string(&config_path)?;
    if !text.contains(HERMES_MCP_START) { return Ok(false); }
    let default_backups = home.join(".cloak/agent-backups");
    let backup = load_backup(&backup_file_for_profile(backup_dir.unwrap_or(&default_backups), &pname)).unwrap_or_default();
    let mut restore = BTreeMap::new();
    if let Some(prev) = backup.previous_cloak_mcp {
        restore.insert(AgentAutoWirer::CONTEXT_MCP_SERVER_NAME.into(), prev);
    }
    let next = remove_yaml_mapping_child(&text, "mcp_servers", HERMES_MCP_START, HERMES_MCP_END, &restore, backup.created_mcp_section);
    if next.trim().is_empty() && !backup.config_existed {
        let _ = fs::remove_file(&config_path);
    } else {
        storage::write_owner_only_atomically(&config_path, next.as_bytes())?;
    }
    Ok(true)
}

pub fn unwire_hermes(
    profile_name: Option<&str>,
    home: &Path,
    backup_dir: Option<&Path>,
) -> Result<bool, AgentError> {
    let pname = sanitize_profile_name(profile_name, home);
    let profile_dir = hermes_home_for_profile(home, Some(&pname));
    let config_path = profile_dir.join("config.yaml");
    let default_backups = home.join(".cloak/agent-backups");
    let backup_path = backup_file_for_profile(backup_dir.unwrap_or(&default_backups), &pname);
    let backup = load_backup(&backup_path).unwrap_or_default();
    let mut changed = false;

    if config_path.exists() {
        let orig = fs::read_to_string(&config_path)?;
        let mut text = orig.clone();
        if text.contains(HERMES_MODEL_START) {
            text = restore_top_model_section(&text, backup.previous_model_block.as_deref());
        }
        if text.contains(HERMES_AUX_START) {
            text = remove_yaml_mapping_child(&text, "auxiliary", HERMES_AUX_START, HERMES_AUX_END, &backup.previous_aux_children, backup.created_aux_section);
        }
        if text.contains(HERMES_MCP_START) {
            let mut restore = BTreeMap::new();
            if let Some(prev) = backup.previous_cloak_mcp.clone() { restore.insert(AgentAutoWirer::CONTEXT_MCP_SERVER_NAME.into(), prev); }
            text = remove_yaml_mapping_child(&text, "mcp_servers", HERMES_MCP_START, HERMES_MCP_END, &restore, backup.created_mcp_section);
        }
        if text.contains(HERMES_PROVIDER_START) {
            let mut restore = BTreeMap::new();
            if let Some(prev) = backup.previous_cloak_provider.clone() { restore.insert("cloak".into(), prev); }
            text = remove_yaml_mapping_child(&text, "providers", HERMES_PROVIDER_START, HERMES_PROVIDER_END, &restore, backup.created_providers_section);
        }
        if text != orig {
            if text.trim().is_empty() && !backup.config_existed {
                let _ = fs::remove_file(&config_path);
            } else {
                storage::write_owner_only_atomically(&config_path, text.as_bytes())?;
            }
            changed = true;
        }
    }
    if remove_hermes_provider_plugin(&profile_dir) { changed = true; }
    if remove_env_profiles_for_tool("hermes", home) { changed = true; }
    let _ = fs::remove_file(&backup_path);
    Ok(changed)
}

// ---- Pre-Flight Local-to-Cloud Migration Leak Audit ----

const AUDIT_MAX_FILE_BYTES: u64 = 256 * 1024;
const AUDIT_MAX_SKILL_FILES: usize = 64;

fn is_skipped_secret_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env" || lower.starts_with(".env.") || lower == ".envrc" || lower.ends_with(".pem") || lower.ends_with(".key")
}

/// Scans a local Hermes profile (`USER.md`, `MEMORY.md`, `SOUL.md`, `skills/*.md`, and non-Cloak
/// lines of `config.yaml`) for accidental secrets or personal identifiers before migrating to
/// Hermes Cloud. Strictly skips `.env` files and NEVER echoes secret values in its findings.
pub fn audit_hermes_profile_for_cloud(profile_name: Option<&str>, home: &Path) -> HermesCloudAuditReport {
    let pname = sanitize_profile_name(profile_name, home);
    let dir = hermes_home_for_profile(home, Some(&pname));
    let mut targets: Vec<(String, PathBuf, bool)> = vec![
        ("memories/USER.md".into(), dir.join("memories/USER.md"), true),
        ("memories/MEMORY.md".into(), dir.join("memories/MEMORY.md"), true),
        ("SOUL.md".into(), dir.join("SOUL.md"), true),
        ("config.yaml".into(), dir.join("config.yaml"), false),
    ];
    let skills_root = dir.join("skills");
    if skills_root.is_dir() {
        let mut stack = vec![skills_root.clone()];
        let mut count = 0usize;
        while let Some(cur) = stack.pop() {
            if count >= AUDIT_MAX_SKILL_FILES { break; }
            if let Ok(rd) = fs::read_dir(&cur) {
                for entry in rd.flatten() {
                    if count >= AUDIT_MAX_SKILL_FILES { break; }
                    let p = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&p) else { continue; };
                    if meta.file_type().is_symlink() { continue; }
                    let fname = entry.file_name().to_string_lossy().into_owned();
                    if fname.starts_with('.') || is_skipped_secret_filename(&fname) { continue; }
                    if meta.is_dir() {
                        stack.push(p);
                    } else if meta.is_file() && fname.to_ascii_lowercase().ends_with(".md") {
                        let rel = p.strip_prefix(&dir).map(|r| r.to_string_lossy().into_owned()).unwrap_or(fname);
                        targets.push((rel, p, true));
                        count += 1;
                    }
                }
            }
        }
    }

    let mut scanned_files = 0usize;
    let mut secret_finding_count = 0usize;
    let mut pii_finding_count = 0usize;
    let mut findings = Vec::new();

    for (rel, path, check_pii) in targets {
        let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > AUDIT_MAX_FILE_BYTES { continue; }
        let Ok(raw) = fs::read_to_string(&path) else { continue; };
        scanned_files += 1;
        // Strip Cloak's own managed blocks in config.yaml so Cloak's local bearer token isn't flagged as a cloud leak.
        let text = if rel == "config.yaml" {
            let s1 = strip_lines_between(&raw, HERMES_PROVIDER_START, HERMES_PROVIDER_END);
            strip_lines_between(&s1, HERMES_MCP_START, HERMES_MCP_END)
        } else {
            raw
        };
        let secrets = PrivacyShield::detect_secrets(&text);
        if !secrets.is_empty() {
            let mut kinds: Vec<String> = secrets.into_iter().map(|s| s.kind).collect();
            kinds.sort();
            kinds.dedup();
            secret_finding_count += kinds.len();
            findings.push(HermesCloudFinding {
                relative_path: rel.clone(),
                severity: "high".into(),
                category: "secret".into(),
                detail: format!("Detected credential pattern(s): {} (values redacted; remove before cloud upload).", kinds.join(", ")),
            });
        }
        if check_pii {
            let scrubbed = ScrubEngine::scrub_text(&text, true, &[]);
            if scrubbed.entity_count > 0 {
                pii_finding_count += scrubbed.entity_count;
                findings.push(HermesCloudFinding {
                    relative_path: rel,
                    severity: "medium".into(),
                    category: "pii".into(),
                    detail: format!("Detected {} personal identifier(s) (emails, phones, IPs, or local paths) that would be uploaded to cloud.", scrubbed.entity_count),
                });
            }
        }
    }

    let clean = findings.is_empty();
    let summary = if scanned_files == 0 {
        format!("No Hermes profile files found for `{pname}` yet.")
    } else if clean {
        format!("Scanned {scanned_files} file(s) in Hermes profile `{pname}`: no secrets or personal identifiers detected (.env excluded).")
    } else {
        format!("Scanned {scanned_files} file(s) in `{pname}`: found {secret_finding_count} secret pattern(s) and {pii_finding_count} personal identifier(s) to review before Hermes Cloud migration.")
    };
    HermesCloudAuditReport { profile_name: pname, scanned_files, secret_finding_count, pii_finding_count, clean, findings, summary }
}

// ---- Phase 2: Scrubbed Local-to-Cloud Migration Bundle Exporter ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesCloudBundleFile {
    pub relative_path: String,
    pub sha256: String,
    pub byte_len: usize,
    pub secrets_redacted: usize,
    pub pii_masked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesCloudBundleExport {
    pub profile_name: String,
    pub output_dir: String,
    pub exported_at: String,
    pub files: Vec<HermesCloudBundleFile>,
    pub excluded_files: Vec<String>,
    pub total_secrets_redacted: usize,
    pub total_pii_masked: usize,
    pub bundle_sha256: String,
    pub summary: String,
}

fn redact_detected_secrets(input: &str) -> (String, usize) {
    PrivacyShield::scrub_secrets(input)
}

fn sanitize_hermes_config_for_cloud(raw: &str) -> (String, usize) {
    let mut text = strip_lines_between(raw, HERMES_PROVIDER_START, HERMES_PROVIDER_END);
    text = strip_lines_between(&text, HERMES_MODEL_START, HERMES_MODEL_END);
    text = strip_lines_between(&text, HERMES_AUX_START, HERMES_AUX_END);
    text = strip_lines_between(&text, HERMES_MCP_START, HERMES_MCP_END);
    let mut redacted = 0usize;
    let mut lines = vec![
        "# Exported by Regents Cloak (scrubbed for Hermes Cloud migration).".to_string(),
        "# Localhost Cloak blocks and inline credentials were stripped; configure secrets in Hermes Cloud.".to_string(),
    ];
    for line in text.lines() {
        let trimmed = line.trim();
        let mut replaced_key = false;
        if !trimmed.starts_with('#') && let Some(colon) = line.find(':') {
            let key = line[..colon].trim().to_ascii_lowercase();
            let val = line[colon + 1..].trim();
            let is_secret_key = matches!(key.as_str(), "api_key" | "apikey" | "token" | "access_token" | "secret" | "secret_key" | "password" | "authorization");
            if is_secret_key && !val.is_empty() && !matches!(val, "null" | "~" | "\"\"" | "''" | "{}" | "[]") && !val.contains("SET_IN_HERMES_CLOUD") {
                lines.push(format!("{}: \"<SET_IN_HERMES_CLOUD_SECRETS>\"", &line[..colon]));
                redacted += 1;
                replaced_key = true;
            }
        }
        if !replaced_key {
            let (clean_line, n) = redact_detected_secrets(line);
            redacted += n;
            lines.push(clean_line);
        }
    }
    let mut out = lines.join("\n").trim_end_matches('\n').to_string();
    out.push('\n');
    (out, redacted)
}

/// Non-destructively exports a privacy-scrubbed Hermes Cloud migration bundle from a local profile.
/// Strictly excludes `.env`, `.pem`, `.key`, and symlinks, redacts all detected secrets & optional PII,
/// and fails closed (removing the staged output) if post-scrub verification detects any surviving secret.
pub fn export_hermes_cloud_migration_bundle(
    profile_name: Option<&str>,
    home: &Path,
    output_dir: &Path,
    mask_pii: bool,
    private_words: &[String],
) -> Result<HermesCloudBundleExport, AgentError> {
    let pname = sanitize_profile_name(profile_name, home);
    let src_dir = hermes_home_for_profile(home, Some(&pname));
    let mut targets: Vec<(String, PathBuf, bool)> = vec![
        ("memories/USER.md".into(), src_dir.join("memories/USER.md"), false),
        ("memories/MEMORY.md".into(), src_dir.join("memories/MEMORY.md"), false),
        ("SOUL.md".into(), src_dir.join("SOUL.md"), false),
        ("config.cloud.yaml".into(), src_dir.join("config.yaml"), true),
    ];
    let mut excluded_files = Vec::new();
    for env_name in [".env", ".env.local", ".envrc"] {
        if src_dir.join(env_name).exists() { excluded_files.push(format!("{env_name} (never exported)")); }
    }
    let skills_root = src_dir.join("skills");
    if skills_root.is_dir() {
        let mut stack = vec![skills_root];
        let mut count = 0usize;
        while let Some(cur) = stack.pop() {
            if count >= AUDIT_MAX_SKILL_FILES { break; }
            if let Ok(rd) = fs::read_dir(&cur) {
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for entry in entries {
                    if count >= AUDIT_MAX_SKILL_FILES { break; }
                    let p = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&p) else { continue; };
                    let fname = entry.file_name().to_string_lossy().into_owned();
                    let rel = p.strip_prefix(&src_dir).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| fname.clone());
                    if meta.file_type().is_symlink() { excluded_files.push(format!("{rel} (symlink refused)")); continue; }
                    if fname.starts_with('.') || is_skipped_secret_filename(&fname) { excluded_files.push(format!("{rel} (secret file refused)")); continue; }
                    if meta.is_dir() { stack.push(p); }
                    else if meta.is_file() && fname.to_ascii_lowercase().ends_with(".md") {
                        targets.push((rel, p, false));
                        count += 1;
                    }
                }
            }
        }
    }

    let mut staged: Vec<(String, String, usize, usize)> = Vec::new();
    let mut total_secrets = 0usize;
    let mut total_pii = 0usize;
    for (out_rel, src_path, is_config) in targets {
        let Ok(meta) = fs::symlink_metadata(&src_path) else { continue; };
        if meta.file_type().is_symlink() { excluded_files.push(format!("{out_rel} (symlink refused)")); continue; }
        if !meta.is_file() { continue; }
        if meta.len() > AUDIT_MAX_FILE_BYTES { excluded_files.push(format!("{out_rel} (exceeds 256 KiB cap)")); continue; }
        let Ok(raw) = fs::read_to_string(&src_path) else { continue; };
        let (mut cleaned, mut sec_n) = if is_config { sanitize_hermes_config_for_cloud(&raw) } else { redact_detected_secrets(&raw) };
        let mut pii_n = 0usize;
        if !is_config && mask_pii {
            let scrubbed = ScrubEngine::scrub_text(&cleaned, true, private_words);
            cleaned = scrubbed.scrubbed;
            pii_n = scrubbed.entity_count;
            let (recleaned, extra) = redact_detected_secrets(&cleaned);
            cleaned = recleaned;
            sec_n += extra;
        }
        // Fail-closed post-scrub invariant: zero secret patterns may survive into any exported file.
        if !PrivacyShield::detect_secrets(&cleaned).is_empty() {
            return Err(AgentError::Policy(format!("Fail-closed abort: secret pattern persisted in `{out_rel}` after scrubbing.")));
        }
        total_secrets += sec_n;
        total_pii += pii_n;
        staged.push((out_rel, cleaned, sec_n, pii_n));
    }

    storage::make_owner_only_dir(output_dir)?;
    let mut files = Vec::new();
    let mut bundle_hasher = Sha256::new();
    for (rel, content, sec_n, pii_n) in staged {
        let dst = output_dir.join(&rel);
        if let Some(parent) = dst.parent() { storage::make_owner_only_dir(parent)?; }
        storage::write_owner_only_atomically(&dst, content.as_bytes())?;
        let digest = hex::encode(Sha256::digest(content.as_bytes()));
        bundle_hasher.update(rel.as_bytes());
        bundle_hasher.update(b":");
        bundle_hasher.update(digest.as_bytes());
        bundle_hasher.update(b"\n");
        files.push(HermesCloudBundleFile { relative_path: rel, sha256: digest, byte_len: content.len(), secrets_redacted: sec_n, pii_masked: pii_n });
    }
    let exported_at = Utc::now().to_rfc3339();
    let bundle_sha256 = hex::encode(bundle_hasher.finalize());
    let summary = format!(
        "Exported {} scrubbed file(s) from Hermes `{pname}` ({total_secrets} secret(s) redacted, {total_pii} PII masked, {} excluded).",
        files.len(), excluded_files.len()
    );
    let report = HermesCloudBundleExport {
        profile_name: pname, output_dir: output_dir.to_string_lossy().into_owned(), exported_at,
        files, excluded_files, total_secrets_redacted: total_secrets, total_pii_masked: total_pii, bundle_sha256, summary,
    };
    storage::write_owner_only_atomically(&output_dir.join("MIGRATION_MANIFEST.json"), &serde_json::to_vec_pretty(&report)?)?;
    Ok(report)
}

// ---- Phase 2: Permissioned Remote-to-Desktop MCP Bridge (MCP-Only, Short-Lived, Secret-Scrubbed) ----

pub const HERMES_REMOTE_MCP_TOKEN_PREFIX: &str = "cloak-rmcp-";
pub const HERMES_REMOTE_MCP_SAFE_TOOLS: &[&str] = &[
    "cloak_get_profile", "cloak_search_library", "cloak_get_projects", "cloak_get_memory", "cloak_write_draft",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredRemoteMcpLease {
    id: Uuid,
    label: String,
    token_sha256_hex: String,
    token_prefix: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    revoked: bool,
    allowed_tools: Vec<String>,
    call_count: u64,
    secrets_redacted_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesRemoteMcpLeaseSummary {
    pub id: String,
    pub label: String,
    pub token_prefix: String,
    pub created_at: String,
    pub expires_at: String,
    pub remaining_minutes: i64,
    pub allowed_tools: Vec<String>,
    pub call_count: u64,
    pub secrets_redacted_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesRemoteMcpStatus {
    pub allowed_by_profile: bool,
    pub blocked_reason: Option<String>,
    pub active_leases: Vec<HermesRemoteMcpLeaseSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesRemoteMcpCreateOutcome {
    pub lease: HermesRemoteMcpLeaseSummary,
    pub one_time_token: String,
    pub ssh_tunnel_command: String,
    pub tailscale_serve_command: String,
    pub remote_hermes_yaml_snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesRemoteMcpValidated {
    pub lease_id: Uuid,
    pub label: String,
    pub allowed_tools: Vec<String>,
}

fn remote_mcp_store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("hermes_remote_mcp_leases.json")
}

fn load_remote_mcp_leases(data_dir: &Path) -> Vec<StoredRemoteMcpLease> {
    fs::read(remote_mcp_store_path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_remote_mcp_leases(data_dir: &Path, leases: &[StoredRemoteMcpLease]) -> Result<(), AgentError> {
    storage::make_owner_only_dir(data_dir)?;
    storage::write_owner_only_atomically(&remote_mcp_store_path(data_dir), &serde_json::to_vec_pretty(leases)?)?;
    Ok(())
}

fn remote_mcp_profile_block_reason(profile: SecurityProfile, offline_enforced: bool) -> Option<String> {
    if offline_enforced {
        return Some("Offline Session is active — Remote Desktop MCP Bridge is disabled.".into());
    }
    if profile == SecurityProfile::LocalOnly {
        return Some("Local-only Mode blocks Remote Desktop MCP leases. Switch Security Profile to Private Cloud or Anon Cloud to bridge a remote Hermes agent.".into());
    }
    None
}

fn summarize_lease(l: &StoredRemoteMcpLease, now: DateTime<Utc>) -> HermesRemoteMcpLeaseSummary {
    HermesRemoteMcpLeaseSummary {
        id: l.id.to_string(), label: l.label.clone(), token_prefix: l.token_prefix.clone(),
        created_at: l.created_at.to_rfc3339(), expires_at: l.expires_at.to_rfc3339(),
        remaining_minutes: (l.expires_at - now).num_minutes().max(0),
        allowed_tools: l.allowed_tools.clone(), call_count: l.call_count, secrets_redacted_count: l.secrets_redacted_count,
    }
}

pub fn hermes_remote_mcp_status(data_dir: &Path, profile: SecurityProfile, offline_enforced: bool) -> HermesRemoteMcpStatus {
    let now = Utc::now();
    let blocked_reason = remote_mcp_profile_block_reason(profile, offline_enforced);
    let active_leases = load_remote_mcp_leases(data_dir)
        .into_iter()
        .filter(|l| !l.revoked && l.expires_at > now)
        .map(|l| summarize_lease(&l, now))
        .collect();
    HermesRemoteMcpStatus { allowed_by_profile: blocked_reason.is_none(), blocked_reason, active_leases }
}

#[allow(clippy::too_many_arguments)]
pub fn create_hermes_remote_mcp_lease(
    data_dir: &Path,
    door_port: u16,
    label: &str,
    ttl_minutes: u32,
    allow_memory: bool,
    allow_write_draft: bool,
    profile: SecurityProfile,
    offline_enforced: bool,
) -> Result<HermesRemoteMcpCreateOutcome, AgentError> {
    if let Some(reason) = remote_mcp_profile_block_reason(profile, offline_enforced) {
        return Err(AgentError::Policy(reason));
    }
    let clean_label = {
        let t = label.trim();
        if t.is_empty() { "Remote Hermes".to_string() } else { t.chars().take(48).collect() }
    };
    let clamped_ttl = i64::from(ttl_minutes.clamp(5, 480));
    let mut allowed_tools = vec!["cloak_get_profile".to_string(), "cloak_search_library".to_string(), "cloak_get_projects".to_string()];
    if allow_memory { allowed_tools.push("cloak_get_memory".into()); }
    if allow_write_draft { allowed_tools.push("cloak_write_draft".into()); }
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let one_time_token = format!("{HERMES_REMOTE_MCP_TOKEN_PREFIX}{}", hex::encode(raw));
    let now = Utc::now();
    let expires_at = now + Duration::minutes(clamped_ttl);
    let stored = StoredRemoteMcpLease {
        id: Uuid::new_v4(), label: clean_label, token_sha256_hex: hex::encode(hash_api_key(&one_time_token)),
        token_prefix: one_time_token.chars().take(18).collect(), created_at: now, expires_at,
        revoked: false, allowed_tools: allowed_tools.clone(), call_count: 0, secrets_redacted_count: 0,
    };
    let mut leases: Vec<StoredRemoteMcpLease> = load_remote_mcp_leases(data_dir).into_iter().filter(|l| !l.revoked && l.expires_at > now).collect();
    leases.push(stored.clone());
    save_remote_mcp_leases(data_dir, &leases)?;

    let remote_port = door_port.saturating_add(1);
    let ssh_tunnel_command = format!("ssh -N -o ExitOnForwardFailure=yes -R 127.0.0.1:{remote_port}:127.0.0.1:{door_port} <user>@<remote-host>");
    let tailscale_serve_command = format!("tailscale serve --https={remote_port} http://127.0.0.1:{door_port}/v1/context/mcp");
    let remote_hermes_yaml_snippet = [
        format!("# Remote Hermes Desktop Vault (MCP-only lease · expires {} · zero LLM spend authority)", expires_at.to_rfc3339()),
        "mcp_servers:".into(),
        "  cloak-desktop-vault:".into(),
        format!("    url: \"http://127.0.0.1:{remote_port}/v1/context/mcp\""),
        "    headers:".into(),
        format!("      Authorization: \"Bearer {one_time_token}\""),
    ]
    .join("\n");
    Ok(HermesRemoteMcpCreateOutcome {
        lease: summarize_lease(&stored, now), one_time_token, ssh_tunnel_command, tailscale_serve_command, remote_hermes_yaml_snippet,
    })
}

pub fn revoke_hermes_remote_mcp_lease(data_dir: &Path, lease_id: Option<&str>) -> Result<usize, AgentError> {
    let mut leases = load_remote_mcp_leases(data_dir);
    let mut revoked = 0usize;
    for l in &mut leases {
        if !l.revoked && (lease_id.is_none() || lease_id == Some(l.id.to_string().as_str())) {
            l.revoked = true;
            revoked += 1;
        }
    }
    if revoked > 0 { save_remote_mcp_leases(data_dir, &leases)?; }
    Ok(revoked)
}

pub fn validate_hermes_remote_mcp_token(
    data_dir: &Path,
    presented: &str,
    profile: SecurityProfile,
    offline_enforced: bool,
) -> Option<HermesRemoteMcpValidated> {
    if !presented.starts_with(HERMES_REMOTE_MCP_TOKEN_PREFIX) || remote_mcp_profile_block_reason(profile, offline_enforced).is_some() {
        return None;
    }
    let now = Utc::now();
    let digest = hash_api_key(presented);
    for l in load_remote_mcp_leases(data_dir) {
        if l.revoked || l.expires_at <= now { continue; }
        if hex::decode(&l.token_sha256_hex).is_ok_and(|stored| constant_time_eq(&stored, &digest)) {
            let safe_tools = l.allowed_tools.into_iter().filter(|t| HERMES_REMOTE_MCP_SAFE_TOOLS.contains(&t.as_str())).collect();
            return Some(HermesRemoteMcpValidated { lease_id: l.id, label: l.label, allowed_tools: safe_tools });
        }
    }
    None
}

pub fn record_hermes_remote_mcp_call(data_dir: &Path, lease_id: Uuid, secrets_redacted: usize) {
    let mut leases = load_remote_mcp_leases(data_dir);
    if let Some(l) = leases.iter_mut().find(|x| x.id == lease_id) {
        l.call_count = l.call_count.saturating_add(1);
        l.secrets_redacted_count = l.secrets_redacted_count.saturating_add(secrets_redacted as u64);
        let _ = save_remote_mcp_leases(data_dir, &leases);
    }
}

/// Recursively redacts any accidental secret pattern inside outbound JSON returned to a remote MCP bridge.
pub fn redact_remote_mcp_json_secrets(raw_json: &[u8]) -> (Vec<u8>, usize) {
    fn walk(v: &mut serde_json::Value, total: &mut usize) {
        match v {
            serde_json::Value::String(s) => {
                let (clean, n) = redact_detected_secrets(s);
                if n > 0 { *s = clean; *total += n; }
            }
            serde_json::Value::Array(arr) => for item in arr { walk(item, total); },
            serde_json::Value::Object(map) => for (_, val) in map.iter_mut() { walk(val, total); },
            _ => {}
        }
    }
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(raw_json) else { return (raw_json.to_vec(), 0); };
    let mut total = 0usize;
    walk(&mut val, &mut total);
    if total == 0 { (raw_json.to_vec(), 0) } else { (serde_json::to_vec(&val).unwrap_or_else(|_| raw_json.to_vec()), total) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_and_unwire_hermes_preserves_comments_restores_model_and_cleans_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let hermes_dir = home.join(".hermes");
        fs::create_dir_all(hermes_dir.join("memories")).unwrap();
        fs::create_dir_all(hermes_dir.join("profiles/work/memories")).unwrap();
        fs::write(hermes_dir.join("memories/USER.md"), "Sean prefers Rust.\n").unwrap();
        let original_yaml = "\
# Top user comment — must survive!
model:
  default: nousresearch/hermes-4-70b
  provider: nous
  base_url: https://inference-api.nousresearch.com/v1
providers:
  existing_local:
    base_url: http://127.0.0.1:11434/v1
auxiliary:
  compression:
    provider: nous
    model: fast-model
  vision:
    provider: nous
mcp_servers:
  docs:
    url: https://docs.example/mcp
";
        fs::write(hermes_dir.join("config.yaml"), original_yaml).unwrap();

        let (base, openai, mcp, key) = (
            "http://127.0.0.1:8742",
            "http://127.0.0.1:8742/v1",
            "http://127.0.0.1:8742/v1/context/mcp",
            "cloak-hermes-test-key-0001",
        );
        let opts = HermesWireOptions {
            profile_name: Some("default".into()),
            switch_active_model: true,
            wire_context_mcp: true,
            local_aux_enabled: true,
            install_plugin: true,
        };
        let out = wire_hermes(&opts, base, openai, mcp, key, home, None, TargetShell::Unix, None).unwrap();
        assert_eq!(out.wire.mode, WiringMode::NativeConfig);
        assert!(out.context_mcp.is_some());
        assert!(hermes_dir.join("plugins/model-providers/cloak/plugin.yaml").is_file());
        assert!(is_hermes_wired(base, openai, home));
        assert!(is_hermes_context_mcp_wired(mcp, home));
        assert_eq!(wired_hermes_api_key(home).as_deref(), Some(key));

        let wired_yaml = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
        assert!(wired_yaml.contains("# Top user comment — must survive!"));
        assert!(wired_yaml.contains("existing_local:"));
        assert!(wired_yaml.contains("docs:"));
        assert!(wired_yaml.contains("\n  cloak:\n    name: \"Regents Cloak\""));
        assert!(wired_yaml.contains("\n  compression:\n    provider: cloak\n    model: cloak-local-only"));
        assert!(wired_yaml.contains("\n  cloak-context:\n    url: "));
        assert!(wired_yaml.contains("session_affinity_header: \"X-Cloak-Session-Id\""));
        assert!(wired_yaml.contains("vision:"));
        let plugin_py = fs::read_to_string(hermes_dir.join("plugins/model-providers/cloak/__init__.py")).unwrap();
        assert!(plugin_py.contains("    name=\"cloak\","));
        // Idempotent second wire must not duplicate blocks!
        let _ = wire_hermes(&opts, base, openai, mcp, key, home, None, TargetShell::Unix, None).unwrap();
        let rewired = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
        assert_eq!(rewired.matches(HERMES_PROVIDER_START).count(), 1);
        assert_eq!(rewired.matches("compression:").count(), 1);

        let status = detect_hermes_installation(home, openai, mcp, Some(&[]), false);
        assert!(status.detected && status.profiles.len() == 2, "status={status:#?}");
        let p0 = &status.profiles[0];
        assert!(p0.provider_wired, "provider_wired false: {p0:#?}");
        assert!(p0.active_model_routed, "active_model_routed false:\n---YAML---\n{rewired}\n---END---");
        assert!(p0.local_aux_enabled, "local_aux_enabled false: {p0:#?}");
        assert!(p0.context_mcp_wired, "context_mcp_wired false: {p0:#?}");
        assert!(p0.plugin_installed, "plugin_installed false: {p0:#?}");

        assert!(unwire_hermes(Some("default"), home, None).unwrap());
        assert!(!is_hermes_wired(base, openai, home));
        assert!(!is_hermes_context_mcp_wired(mcp, home));
        assert!(!hermes_dir.join("plugins/model-providers/cloak").exists());
        let restored = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
        assert!(restored.contains("# Top user comment — must survive!"));
        assert!(restored.contains("default: nousresearch/hermes-4-70b"));
        assert!(restored.contains("provider: nous"));
        assert!(restored.contains("existing_local:"));
        assert!(restored.contains("model: fast-model"));
        assert!(restored.contains("docs:"));
        assert!(!restored.contains("cloak-managed"));
    }

    #[test]
    fn cloud_migration_audit_detects_leaks_without_echoing_secrets_and_skips_dotenv() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let hermes_dir = home.join(".hermes");
        fs::create_dir_all(hermes_dir.join("memories")).unwrap();
        fs::create_dir_all(hermes_dir.join("skills/deploy")).unwrap();
        let fake_openai = format!("sk-proj-{}", "a".repeat(32));
        fs::write(hermes_dir.join(".env"), format!("OPENAI_API_KEY={fake_openai}\n")).unwrap();
        fs::write(hermes_dir.join("memories/USER.md"), "Contact alice@acme.example for releases.\n").unwrap();
        fs::write(hermes_dir.join("skills/deploy/SKILL.md"), format!("Use key {fake_openai} when deploying.\n")).unwrap();

        let report = audit_hermes_profile_for_cloud(Some("../escape"), home);
        assert_eq!(report.profile_name, "default");
        assert!(!report.clean);
        assert!(report.secret_finding_count >= 1);
        assert!(report.pii_finding_count >= 1);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains(&fake_openai), "audit report must never echo secret values");
        assert!(!serialized.contains(".env"), "audit must never inspect .env");
    }

    #[test]
    fn phase2_scrubbed_bundle_and_remote_mcp_lease_enforces_strict_boundaries() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, out_dir, data_dir) = (tmp.path().join("home"), tmp.path().join("export"), tmp.path().join("data"));
        let hdir = home.join(".hermes");
        fs::create_dir_all(hdir.join("memories")).unwrap();
        fs::create_dir_all(hdir.join("skills/ops")).unwrap();
        let fake_key = format!("sk-proj-{}", "b".repeat(32));
        fs::write(hdir.join(".env"), format!("OPENAI_API_KEY={fake_key}\n")).unwrap();
        fs::write(hdir.join("memories/USER.md"), "Owner is alice@acme.example working on CedarProject.\n").unwrap();
        fs::write(hdir.join("skills/ops/SKILL.md"), format!("Deploy with {fake_key}.\n")).unwrap();
        fs::write(hdir.join("config.yaml"), format!("providers:\n  nous:\n    api_key: \"{fake_key}\"\n")).unwrap();

        let exported = export_hermes_cloud_migration_bundle(Some("default"), &home, &out_dir, true, &["CedarProject".into()]).unwrap();
        assert!(exported.total_secrets_redacted >= 2 && exported.total_pii_masked >= 2);
        assert!(exported.excluded_files.iter().any(|e| e.starts_with(".env")));
        assert!(!out_dir.join(".env").exists());
        let skill_out = fs::read_to_string(out_dir.join("skills/ops/SKILL.md")).unwrap();
        assert!(!skill_out.contains(&fake_key) && skill_out.contains("[REDACTED"));
        let user_out = fs::read_to_string(out_dir.join("memories/USER.md")).unwrap();
        assert!(!user_out.contains("alice@acme.example") && !user_out.contains("CedarProject"));
        let cfg_out = fs::read_to_string(out_dir.join("config.cloud.yaml")).unwrap();
        assert!(!cfg_out.contains(&fake_key) && cfg_out.contains("<SET_IN_HERMES_CLOUD_SECRETS>"));

        // Remote MCP lease refuses LocalOnly & offline mode, works in PrivateCloud, and revokes cleanly.
        assert!(create_hermes_remote_mcp_lease(&data_dir, 8742, "VPS", 60, false, false, SecurityProfile::LocalOnly, false).is_err());
        assert!(create_hermes_remote_mcp_lease(&data_dir, 8742, "VPS", 60, false, false, SecurityProfile::PrivateCloud, true).is_err());
        let created = create_hermes_remote_mcp_lease(&data_dir, 8742, "Hermes Cloud", 60, false, false, SecurityProfile::PrivateCloud, false).unwrap();
        assert!(created.one_time_token.starts_with(HERMES_REMOTE_MCP_TOKEN_PREFIX));
        assert!(!fs::read_to_string(remote_mcp_store_path(&data_dir)).unwrap().contains(&created.one_time_token));
        let valid = validate_hermes_remote_mcp_token(&data_dir, &created.one_time_token, SecurityProfile::PrivateCloud, false).unwrap();
        assert!(valid.allowed_tools.contains(&"cloak_search_library".to_string()) && !valid.allowed_tools.contains(&"cloak_get_memory".to_string()));
        assert!(validate_hermes_remote_mcp_token(&data_dir, &created.one_time_token, SecurityProfile::LocalOnly, false).is_none());
        let (scrubbed_json, n) = redact_remote_mcp_json_secrets(format!(r#"{{"snippet":"key={fake_key}"}}"#).as_bytes());
        assert_eq!(n, 1);
        assert!(!String::from_utf8_lossy(&scrubbed_json).contains(&fake_key));
        assert_eq!(revoke_hermes_remote_mcp_lease(&data_dir, Some(&created.lease.id)).unwrap(), 1);
        assert!(validate_hermes_remote_mcp_token(&data_dir, &created.one_time_token, SecurityProfile::PrivateCloud, false).is_none());
    }
}
