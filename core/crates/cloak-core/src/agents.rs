use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use crate::provider_catalog::SignedCatalog;
use crate::security_profile::{DoorRoute, SecurityProfile};
use crate::state::CloakConfig;
use crate::storage;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedCodingTool { pub id: String, pub name: String, pub path: String, pub wired: bool, pub wsl: bool }

#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub binaries: &'static [&'static str],
    pub mac_app_bundles: &'static [&'static str],
    pub windows_app_rel_paths: &'static [&'static str],
    pub linux_config_rel_paths: &'static [&'static str],
    pub config_rel_paths: &'static [&'static str],
}

pub struct LocalToolDetector;

const fn cli_tool(id: &'static str, name: &'static str, binaries: &'static [&'static str]) -> ToolSpec {
    ToolSpec { id, name, binaries, mac_app_bundles: &[], windows_app_rel_paths: &[], linux_config_rel_paths: &[], config_rel_paths: &[] }
}

impl LocalToolDetector {
    pub const KNOWN_SPECS: &'static [ToolSpec] = &[
        cli_tool("claude-code", "Claude Code", &["claude"]),
        ToolSpec {
            id: "antigravity",
            name: "Antigravity",
            binaries: &["agy", "antigravity"],
            mac_app_bundles: &["/Applications/Antigravity.app", "/Applications/Antigravity IDE.app"],
            windows_app_rel_paths: &[r"AppData\Local\Programs\Antigravity\Antigravity.exe", r"AppData\Local\Programs\Antigravity IDE\Antigravity IDE.exe"],
            linux_config_rel_paths: &[".gemini/antigravity", ".config/Antigravity"],
            config_rel_paths: &[".gemini/antigravity"],
        },
        cli_tool("opencode", "OpenCode", &["opencode"]),
        ToolSpec { id: "goose", name: "Goose", binaries: &["goose"], mac_app_bundles: &[], windows_app_rel_paths: &[], linux_config_rel_paths: &[".config/goose"], config_rel_paths: &[] },
        ToolSpec {
            id: "grok-build",
            name: "Grok Build",
            binaries: &["grok", "grok-build", "cursor"],
            mac_app_bundles: &["/Applications/Grok Build.app", "/Applications/Cursor.app"],
            windows_app_rel_paths: &[r"AppData\Local\Programs\cursor\Cursor.exe", r"AppData\Local\Programs\Grok Build\Grok Build.exe"],
            linux_config_rel_paths: &[".config/Cursor", ".config/Windsurf"],
            config_rel_paths: &[],
        },
        ToolSpec { id: "codex", name: "ChatGPT", binaries: &["codex"], mac_app_bundles: &["/Applications/ChatGPT.app"], windows_app_rel_paths: &[], linux_config_rel_paths: &[], config_rel_paths: &[] },
        ToolSpec { id: "pi", name: "Pi", binaries: &["pi"], mac_app_bundles: &[], windows_app_rel_paths: &[], linux_config_rel_paths: &[".pi/agent"], config_rel_paths: &[".pi/agent"] },
        cli_tool("prime-agent", "Prime Agent", &["prime-agent"]),
        cli_tool("fx", "fx (Vercel Labs)", &["fx"]),
        cli_tool("hermes", "Hermes", &["hermes"]),
        cli_tool("aider", "Aider", &["aider"]),
        ToolSpec {
            id: "cline",
            name: "Cline",
            binaries: &["cline"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[
                ".config/Code/User/globalStorage/saoudrizwan.claude-dev",
                ".config/Cursor/User/globalStorage/saoudrizwan.claude-dev",
                ".config/Windsurf/User/globalStorage/saoudrizwan.claude-dev",
            ],
            config_rel_paths: &[],
        },
        cli_tool("continue", "Continue", &["cn", "continue"]),
        ToolSpec {
            id: "zed",
            name: "Zed",
            binaries: &["zed"],
            mac_app_bundles: &["/Applications/Zed.app"],
            windows_app_rel_paths: &[r"AppData\Local\Programs\Zed\Zed.exe"],
            linux_config_rel_paths: &[".config/zed", ".config/Zed"],
            config_rel_paths: &[],
        },
    ];
    pub const LINUX_DESKTOP_CONFIG_ROOTS: &'static [(&'static str, &'static str)] = &[
        ("vscode", ".config/Code"),
        ("cursor", ".config/Cursor"),
        ("windsurf", ".config/Windsurf"),
        ("zed", ".config/Zed"),
        ("zed", ".config/zed"),
        ("goose", ".config/goose"),
    ];
    pub fn detect_linux_desktop_configs(home: &Path) -> Vec<(&'static str, PathBuf)> {
        Self::LINUX_DESKTOP_CONFIG_ROOTS.iter()
            .filter_map(|&(id, rel)| {
                let p = home.join(rel);
                p.is_dir().then_some((id, p))
            }).collect()
    }
    pub fn linux_search_directories(home: &Path) -> Vec<PathBuf> {
        let mut candidates = vec![
            home.join(".local/bin"),
            home.join(".cargo/bin"),
            home.join(".npm-global/bin"),
            home.join(".bun/bin"),
        ];
        if let Ok(entries) = fs::read_dir(home.join(".nvm/versions/node")) {
            let mut bins: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).filter(|p| p.is_dir()).collect();
            bins.sort();
            bins.reverse();
            candidates.extend(bins);
        }
        candidates.extend([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/snap/bin"),
            home.join(".local/share/flatpak/exports/bin"),
            PathBuf::from("/var/lib/flatpak/exports/bin"),
        ]);
        candidates
    }
    pub fn spec_by_id(id: &str) -> Option<&'static ToolSpec> { Self::KNOWN_SPECS.iter().find(|s| s.id == id) }
    pub fn default_search_directories(home: &Path) -> Vec<PathBuf> {
        let mut candidates = vec![
            home.join(".local/bin"),
            home.join(".npm-global/bin"),
            home.join(".bun/bin"),
            home.join(".cargo/bin"),
            home.join(".gemini/antigravity/bin"),
        ];
        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA") && !appdata.trim().is_empty() {
                candidates.push(PathBuf::from(appdata).join("npm"));
            }
            if let Ok(local) = std::env::var("LOCALAPPDATA") && !local.trim().is_empty() {
                candidates.push(PathBuf::from(&local).join("Programs"));
                candidates.push(PathBuf::from(&local).join("Microsoft/WinGet/Links"));
            }
            candidates.push(home.join("scoop/shims"));
        }
        #[cfg(target_os = "macos")]
        candidates.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
        #[cfg(target_os = "linux")]
        candidates.extend(Self::linux_search_directories(home));
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
        candidates.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]);
        if let Some(path_var) = std::env::var_os("PATH") { candidates.extend(std::env::split_paths(&path_var)); }
        let mut seen = HashSet::new();
        candidates.into_iter()
            .filter(|dir| {
                let key = dir.to_string_lossy().to_string();
                !key.is_empty() && seen.insert(key)
            }).collect()
    }
    pub fn detect_installed(
        home: &Path,
        base_url: &str,
        openai_base_url: &str,
        search_dirs: Option<&[PathBuf]>,
        check_app_bundles: bool,
    ) -> Vec<DetectedCodingTool> {
        let owned;
        let dirs = match search_dirs {
            Some(d) => d,
            None => { owned = Self::default_search_directories(home); &owned }
        };
        Self::KNOWN_SPECS.iter()
            .filter_map(|spec| {
                let path = Self::first_match(spec, dirs, home, check_app_bundles)?;
                Some(DetectedCodingTool {
                    id: spec.id.into(),
                    name: spec.name.into(),
                    path,
                    wired: AgentAutoWirer::is_wired(spec.id, base_url, openai_base_url, home),
                    wsl: false,
                })
            }).collect()
    }
    pub fn parse_wsl_probe_output(output: &str) -> Vec<DetectedCodingTool> {
        let mut seen = HashSet::new();
        output.lines()
            .filter_map(|line| {
                let (id, path) = line.trim().split_once('=')?;
                let path = path.trim();
                if path.is_empty() || !seen.insert(id.to_string()) { return None; }
                let spec = Self::spec_by_id(id)?;
                Some(DetectedCodingTool {
                    id: spec.id.into(),
                    name: spec.name.into(),
                    path: path.into(),
                    wired: false,
                    wsl: true,
                })
            }).collect()
    }
    pub fn detect_wsl_tools() -> Vec<DetectedCodingTool> {
        #[cfg(windows)]
        {
            let mut script = String::new();
            for spec in Self::KNOWN_SPECS {
                for bin in spec.binaries {
                    script.push_str(&format!(
                        "p=$(command -v {bin} 2>/dev/null); if [ -n \"$p\" ]; then printf '{id}=%s\\n' \"$p\"; fi; ",
                        id = spec.id
                    ));
                }
            }
            let mut cmd = std::process::Command::new("wsl.exe");
            cmd.args(["--", "sh", "-lc", &script]);
            { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
            if let Ok(out) = cmd.output() && out.status.success() {
                return Self::parse_wsl_probe_output(&String::from_utf8_lossy(&out.stdout));
            }
            Vec::new()
        }
        #[cfg(not(windows))]
        Vec::new()
    }
    fn first_match(spec: &ToolSpec, dirs: &[PathBuf], home: &Path, check_app_bundles: bool) -> Option<String> {
        for dir in dirs {
            for bin in spec.binaries {
                if let Some(found) = find_executable_in_dir(dir, bin) { return Some(found.to_string_lossy().into_owned()); }
            }
        }
        if check_app_bundles {
            #[cfg(target_os = "macos")]
            for bundle in spec.mac_app_bundles {
                if Path::new(bundle).exists() { return Some((*bundle).to_string()); }
            }
            #[cfg(windows)]
            for rel in spec.windows_app_rel_paths {
                let candidate = home.join(rel);
                if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); }
            }
            #[cfg(target_os = "linux")]
            for rel in spec.linux_config_rel_paths {
                let candidate = home.join(rel);
                if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); }
            }
            for rel in spec.config_rel_paths {
                let candidate = home.join(rel);
                if candidate.is_dir() { return Some(candidate.to_string_lossy().into_owned()); }
            }
            let _ = home;
        }
        None
    }
}

fn find_executable_in_dir(dir: &Path, bin: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        [".exe", ".cmd", ".bat", ".ps1", ""].iter()
            .map(|ext| dir.join(format!("{bin}{ext}"))).find(|p| p.is_file())
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let candidate = dir.join(bin);
        fs::metadata(&candidate).ok().filter(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0).map(|_| candidate)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WiringMode { NativeConfig, EnvProfile }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TargetShell { Unix, Fish, Windows }

impl TargetShell {
    pub const fn current() -> Self {
        #[cfg(windows)]
        { Self::Windows }
        #[cfg(not(windows))]
        { Self::Unix }
    }
    pub fn detect_for_env() -> Self {
        #[cfg(windows)]
        { Self::Windows }
        #[cfg(not(windows))]
        {
            if let Ok(shell) = std::env::var("SHELL")
                && Path::new(&shell).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("fish"))
            { return Self::Fish; }
            Self::Unix
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireOutcome {
    pub tool_id: String,
    pub tool_name: String,
    pub mode: WiringMode,
    pub config_path: String,
    pub summary: String,
    pub launch_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMcpWireOutcome { pub tool_id: String, pub tool_name: String, pub config_path: String, pub summary: String }

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("Cloak couldn't change that app's settings file. Close the app, then try again.")]
    Io(#[from] std::io::Error),
    #[error("That app's settings file couldn't be read. Fix or remove it, then try again.")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Serialize, Deserialize)]
struct JsonBackup { existed: bool, previous_values: BTreeMap<String, Option<String>> }

#[derive(Debug, Serialize, Deserialize)]
struct TextBackup { existed: bool, previous_content: Option<String> }

const GENERATED_HEADER: &str = "# Generated by Regents Cloak (127.0.0.1 local privacy gateway)";
const AGENT_EXTS: &[&str] = &["env", "fish", "ps1", "cmd"];
const CLAUDE_ENV_KEYS: &[&str] = &["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrimeModelCompat {
    pub supports_store: bool, pub supports_developer_role: bool, pub supports_reasoning_effort: bool,
    pub supports_usage_in_streaming: bool, pub max_tokens_field: String, pub supports_strict_mode: bool,
    pub send_session_affinity_headers: bool, pub supports_long_cache_retention: bool,
}
impl PrimeModelCompat {
    pub fn cloak_default(supports_reasoning_effort: bool) -> Self {
        Self { supports_store: false, supports_developer_role: false, supports_reasoning_effort, supports_usage_in_streaming: false, max_tokens_field: "max_tokens".into(), supports_strict_mode: false, send_session_affinity_headers: false, supports_long_cache_retention: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PrimeModelProfile {
    pub name: String, pub context_window: u64, pub max_tokens: u64, pub reasoning: bool,
    pub input: Vec<String>, pub compat: PrimeModelCompat,
}
impl PrimeModelProfile {
    pub fn conservative_fallback() -> Self {
        Self { name: "Cloak (Active Rail)".into(), context_window: 32_768, max_tokens: 4_096, reasoning: false, input: vec!["text".into()], compat: PrimeModelCompat::cloak_default(false) }
    }
    pub fn sanitized(&self) -> Self {
        let context_window = self.context_window.max(4_096);
        let max_tokens = self.max_tokens.clamp(256, (context_window / 2).max(256));
        let mut input = vec!["text".to_string()];
        if self.input.iter().any(|m| m.eq_ignore_ascii_case("image")) { input.push("image".into()); }
        let mut compat = self.compat.clone();
        compat.supports_store = false; compat.send_session_affinity_headers = false; compat.supports_long_cache_retention = false;
        if !matches!(compat.max_tokens_field.as_str(), "max_tokens" | "max_completion_tokens") { compat.max_tokens_field = "max_tokens".into(); }
        let name = if self.name.trim().is_empty() { "Cloak (Active Rail)".into() } else { self.name.trim().to_string() };
        Self { name, context_window, max_tokens, reasoning: self.reasoning, input, compat }
    }
    pub fn from_route_and_model(route: DoorRoute, model_id: Option<&str>, catalog: Option<&SignedCatalog>) -> Self {
        let raw_id = model_id.map(str::trim).filter(|s| !s.is_empty());
        let pkey = match route {
            DoorRoute::PrimeInference => Some("prime_inference"), DoorRoute::OpenRouter => Some("openrouter"),
            DoorRoute::Engy => Some("engy"), DoorRoute::DeepInfra => Some("deepinfra"),
            DoorRoute::AkashMl => Some("akashml"), DoorRoute::Chutes => Some("chutes"), _ => None,
        };
        let lower = raw_id.map(str::to_ascii_lowercase).unwrap_or_default();
        let (ctx, out, reasoning, vision): (u64, u64, bool, bool) = if let Some(e) = pkey.zip(raw_id).and_then(|(p, m)| catalog?.model_for(p, m)) {
            let c = if e.context_window > 0 { e.context_window } else { 32_768 };
            let o = if e.max_output > 0 { e.max_output } else { (c / 4).clamp(4_096, 16_384) };
            (c, o, e.reasoning, e.modalities.iter().any(|m| m.eq_ignore_ascii_case("image") || m.eq_ignore_ascii_case("vision")))
        } else if route == DoorRoute::Local {
            if lower.contains("inkling") { (19_456, 4_096, true, false) }
            else if lower.contains("qwen35-4b") || lower.contains("qwen3.5-4b") { (32_768, 8_192, true, true) }
            else if lower.contains("qwen38-27b") || lower.contains("qwen3.8-27b") || lower.contains("qwen38-flash") || lower.contains("qwen3.8-flash") { (65_536, 8_192, true, true) }
            else if lower.contains("small-lead") || lower.contains("standin") { (16_384, 4_096, false, false) }
            else { (32_768, 4_096, false, false) }
        } else if route == DoorRoute::Near {
            if lower.contains("glm-5.3-flash") || lower.contains("deepseek-v4.1-flash") { (1_048_576, 16_384, true, true) }
            else if lower.contains("qwen3.8-27b") { (262_144, 16_384, true, true) }
            else if lower.contains("qwen3.6-35b") { (262_144, 16_384, true, false) }
            else { (128_000, 16_384, true, false) }
        } else { (65_536, 8_192, false, false) };
        let name = raw_id.map(|m| format!("Cloak ({} · {m})", route.short_title())).unwrap_or_else(|| format!("Cloak ({})", route.short_title()));
        let input = if vision { vec!["text".into(), "image".into()] } else { vec!["text".into()] };
        Self { name, context_window: ctx, max_tokens: out, reasoning, input, compat: PrimeModelCompat::cloak_default(reasoning && route != DoorRoute::Near) }.sanitized()
    }
    pub fn from_config(cfg: &CloakConfig, per_app_route: Option<DoorRoute>, per_app_local_only: bool) -> Self {
        let p = cfg.security_profile();
        let cand = if per_app_local_only || p == SecurityProfile::LocalOnly { DoorRoute::Local } else { per_app_route.unwrap_or(cfg.default_route) };
        let route = if p.route_refusal(cand).is_some() { DoorRoute::Local } else { cand };
        let model = cfg.chat_models.get(&route).map(String::as_str)
            .or_else(|| (!cfg.door_model.trim().is_empty()).then_some(cfg.door_model.as_str()))
            .or_else(|| (route == DoorRoute::Local && !cfg.default_model.trim().is_empty()).then_some(cfg.default_model.as_str()));
        Self::from_route_and_model(route, model, Some(&SignedCatalog::bundled()))
    }
    pub fn to_provider_json(&self, openai_base_url: &str, api_key: &str) -> Value {
        let s = self.sanitized();
        json!({ "name": "Regents Cloak", "baseUrl": openai_base_url, "api": "openai-completions", "apiKey": api_key,
                "models": [{ "id": "cloak", "name": s.name, "contextWindow": s.context_window, "maxTokens": s.max_tokens, "reasoning": s.reasoning, "input": s.input, "compat": s.compat }] })
    }
}

pub struct AgentAutoWirer;

impl AgentAutoWirer {
    const MANAGED_START: &'static str = "# >>> cloak-managed >>>";
    const MANAGED_END: &'static str = "# <<< cloak-managed <<<";
    pub const CONTEXT_MCP_SERVER_NAME: &'static str = "cloak-context";
    const MCP_MANAGED_START: &'static str = "# >>> cloak-context-mcp >>>";
    const MCP_MANAGED_END: &'static str = "# <<< cloak-context-mcp <<<";
    pub fn is_wired(tool_id: &str, base_url: &str, openai_base_url: &str, home: &Path) -> bool {
        match tool_id {
            "claude-code" => json_str_at(&home.join(".claude/settings.json"), &["env", "ANTHROPIC_BASE_URL"]).as_deref() == Some(base_url),
            "opencode" => json_str_at(&home.join(".config/opencode/opencode.json"), &["provider", "cloak", "options", "baseURL"]).as_deref() == Some(openai_base_url),
            "pi" => json_str_at(&home.join(".pi/agent/models.json"), &["providers", "cloak", "baseUrl"]).as_deref() == Some(openai_base_url),
            "prime-agent" => json_str_at(&home.join(".prime/agent/models.json"), &["providers", "cloak", "baseUrl"]).as_deref() == Some(openai_base_url),
            "fx" => json_str_at(&home.join(".fx/settings.json"), &["providers", "cloak", "base_url"]).as_deref() == Some(openai_base_url),
            "goose" => fs::read_to_string(goose_config_path(home, TargetShell::current()))
                .is_ok_and(|t| t.contains(Self::MANAGED_START) && t.contains(base_url)),
            "codex" => fs::read_to_string(home.join(".codex/config.toml"))
                .is_ok_and(|t| t.contains(Self::MANAGED_START) && t.contains(openai_base_url)),
            _ => {
                let matches_url = |t: &str| t.contains(openai_base_url) || t.contains(base_url);
                AGENT_EXTS.iter().any(|ext| {
                    fs::read_to_string(home.join(format!(".cloak/agents/{tool_id}.{ext}"))).is_ok_and(|t| matches_url(&t))
                }) || fs::read_to_string(Self::fish_conf_path(home))
                    .is_ok_and(|t| t.contains(&fish_block_start(tool_id)) && matches_url(&t))
            }
        }
    }
    pub fn wired_api_key(tool_id: &str, home: &Path) -> Option<String> {
        let non_empty = |o: Option<String>| o.filter(|s| !s.is_empty());
        match tool_id {
            "claude-code" => non_empty(json_str_at(&home.join(".claude/settings.json"), &["env", "ANTHROPIC_API_KEY"])),
            "opencode" => non_empty(json_str_at(&home.join(".config/opencode/opencode.json"), &["provider", "cloak", "options", "apiKey"])),
            "pi" => non_empty(json_str_at(&home.join(".pi/agent/models.json"), &["providers", "cloak", "apiKey"])),
            "prime-agent" => non_empty(json_str_at(&home.join(".prime/agent/models.json"), &["providers", "cloak", "apiKey"])),
            "goose" => fs::read_to_string(goose_config_path(home, TargetShell::current())).ok()?.lines().find_map(|line| {
                let rest = line.trim().strip_prefix("OPENAI_API_KEY:")?.trim().trim_matches(['"', '\'']);
                (!rest.is_empty()).then(|| rest.to_string())
            }),
            _ => AGENT_EXTS.iter().find_map(|ext| {
                let text = fs::read_to_string(home.join(format!(".cloak/agents/{tool_id}.{ext}"))).ok()?;
                extract_api_key_from_env_text(&text)
            }),
        }
    }
    pub fn wire(
        tool: &DetectedCodingTool,
        base_url: &str,
        openai_base_url: &str,
        api_key: &str,
        home: &Path,
        backup_dir: Option<&Path>,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_options(tool, base_url, openai_base_url, api_key, home, backup_dir, TargetShell::current(), None)
    }
    pub fn wire_with_shell(
        tool: &DetectedCodingTool,
        base_url: &str,
        openai_base_url: &str,
        api_key: &str,
        home: &Path,
        backup_dir: Option<&Path>,
        shell: TargetShell,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn wire_with_options(
        tool: &DetectedCodingTool,
        base_url: &str,
        openai_base_url: &str,
        api_key: &str,
        home: &Path,
        backup_dir: Option<&Path>,
        shell: TargetShell,
        prime_model: Option<&PrimeModelProfile>,
    ) -> Result<WireOutcome, AgentError> {
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        storage::make_owner_only_dir(backups)?;
        let native = |path: &Path, summary: String, hint: String| WireOutcome {
            tool_id: tool.id.clone(),
            tool_name: tool.name.clone(),
            mode: WiringMode::NativeConfig,
            config_path: path.to_string_lossy().into_owned(),
            summary,
            launch_hint: Some(hint),
        };
        match tool.id.as_str() {
            "claude-code" => {
                let target = home.join(".claude/settings.json");
                merge_claude_code_settings(&target, base_url, api_key, &backups.join("claude-code.json"))?;
                Ok(native(
                    &target,
                    "Set ~/.claude/settings.json to send Claude Code through Cloak, with nonessential telemetry off.".into(),
                    "Run `claude` in any terminal. Requests now go through Cloak.".into(),
                ))
            }
            "opencode" => {
                let target = home.join(".config/opencode/opencode.json");
                merge_provider_entry(
                    &target,
                    "provider",
                    json!({ "npm": "@ai-sdk/openai-compatible", "name": "Cloak", "options": { "baseURL": openai_base_url, "apiKey": api_key } }),
                    &backups.join("opencode.json"),
                )?;
                Ok(native(
                    &target,
                    "Added the `cloak` provider to ~/.config/opencode/opencode.json.".into(),
                    "Open OpenCode and select the Cloak provider.".into(),
                ))
            }
            "goose" => {
                let target = goose_config_path(home, shell);
                let block = format!(
                    "{}\nGOOSE_PROVIDER: openai\nOPENAI_HOST: \"{base_url}\"\nOPENAI_BASE_PATH: \"v1/chat/completions\"\nOPENAI_API_KEY: \"{api_key}\"\n{}",
                    Self::MANAGED_START, Self::MANAGED_END
                );
                merge_managed_block(&target, &block, &backups.join("goose.json"))?;
                Ok(native(
                    &target,
                    format!("Added Cloak's OpenAI settings to {}.", target.display()),
                    "Run `goose session`. Requests now go through Cloak.".into(),
                ))
            }
            "codex" => {
                let target = home.join(".codex/config.toml");
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("CLOAK_CODEX_API_KEY", api_key)],
                    home, shell,
                )?;
                let block = format!(
                    "{}\n[model_providers.cloak]\nname = \"Cloak\"\nbase_url = \"{openai_base_url}\"\nenv_key = \"CLOAK_CODEX_API_KEY\"\nwire_api = \"responses\"\n{}",
                    Self::MANAGED_START, Self::MANAGED_END
                );
                merge_managed_block(&target, &block, &backups.join("codex.json"))?;
                let hint = match shell {
                    TargetShell::Unix => "Run `source ~/.cloak/agents/codex.env && codex -c model_provider=cloak`.",
                    TargetShell::Fish => "Open a new Fish shell (loads ~/.config/fish/conf.d/regents-cloak.fish) or run `source ~/.cloak/agents/codex.fish; and codex -c model_provider=cloak`.",
                    TargetShell::Windows => "Run `. \"$HOME\\.cloak\\agents\\codex.ps1\"; codex -c model_provider=cloak` in PowerShell.",
                };
                Ok(native(
                    &target,
                    format!("Added `[model_providers.cloak]` to {} and saved a Cloak profile to {}.", target.display(), env_path.display()),
                    hint.into(),
                ))
            }
            "pi" => {
                let target = home.join(".pi/agent/models.json");
                merge_provider_entry(
                    &target,
                    "providers",
                    json!({
                        "name": "Regents Cloak", "baseUrl": openai_base_url, "api": "openai-completions",
                        "apiKey": api_key, "models": [{ "id": "cloak", "name": "Cloak (Active Rail)" }],
                    }),
                    &backups.join("pi.json"),
                )?;
                Ok(native(
                    &target,
                    "Added the `cloak` provider to ~/.pi/agent/models.json (owner-only).".into(),
                    "Run `pi --provider cloak --model cloak` (or select Cloak in `/model`). Requests now go through Cloak.".into(),
                ))
            }
            "prime-agent" => {
                let target = home.join(".prime/agent/models.json");
                let profile = prime_model.cloned().unwrap_or_else(PrimeModelProfile::conservative_fallback);
                merge_provider_entry(
                    &target,
                    "providers",
                    profile.to_provider_json(openai_base_url, api_key),
                    &backups.join("prime-agent.json"),
                )?;
                Ok(native(
                    &target,
                    "Added the `cloak` provider to ~/.prime/agent/models.json (owner-only).".into(),
                    "Run `prime-agent --provider cloak --model cloak`. Requests now go through Cloak.".into(),
                ))
            }
            "fx" => {
                let target = home.join(".fx/settings.json");
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("CLOAK_FX_API_KEY", api_key), ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)],
                    home, shell,
                )?;
                merge_provider_entry(
                    &target,
                    "providers",
                    json!({
                        "protocol": "openai-chat-completions", "base_url": openai_base_url,
                        "auth": { "type": "bearer", "env": "CLOAK_FX_API_KEY" }, "fetch_models": false,
                        "model_defaults": { "context_window": 128_000, "max_output_tokens": 8_192, "supports_tool_use": true }
                    }),
                    &backups.join("fx.json"),
                )?;
                Ok(native(
                    &target,
                    format!("Added the `cloak` provider to {} and saved a Cloak profile to {}.", target.display(), env_path.display()),
                    shell_source_cmd(shell, "fx", "fx --provider cloak"),
                ))
            }
            "zed" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key)],
                    home, shell,
                )?;
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(),
                    summary: format!("Saved owner-only Cloak profile to {}.", env_path.display()),
                    launch_hint: Some(format!("In Zed Settings → Agent Panel → OpenAI Compatible, set api_url to {openai_base_url} (or load {}).", env_path.display())),
                })
            }
            "antigravity" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key)],
                    home, shell,
                )?;
                let lower = tool.path.to_ascii_lowercase();
                let is_gui = tool.path.ends_with(".app") || lower.ends_with("antigravity.exe") || lower.ends_with("antigravity ide.exe") || tool.path.contains(".gemini/antigravity");
                let hint = if is_gui {
                    format!("In Antigravity Settings → Custom Provider / MCP, use {openai_base_url} and your Cloak API key (or load {}).", env_path.display())
                } else { shell_source_cmd(shell, "antigravity", "agy") };
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(),
                    summary: format!("Saved owner-only Cloak credentials to {}.", env_path.display()),
                    launch_hint: Some(hint),
                })
            }
            "grok-build" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("XAI_API_BASE", openai_base_url), ("XAI_API_KEY", api_key)],
                    home, shell,
                )?;
                let lower = tool.path.to_ascii_lowercase();
                let is_gui = tool.path.ends_with(".app") || lower.ends_with("cursor.exe") || lower.ends_with("grok build.exe")
                    || tool.path.contains(".config/Cursor")
                    || tool.path.contains(".config/Windsurf");
                let hint = if is_gui {
                    format!("In Grok Build Settings → Models → Override OpenAI Base URL, paste {openai_base_url} and your Cloak API key (or load {}).", env_path.display())
                } else { shell_source_cmd(shell, "grok-build", "grok") };
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(),
                    summary: format!("Saved owner-only Cloak credentials to {}.", env_path.display()),
                    launch_hint: Some(hint),
                })
            }
            id => {
                let (vars, cmd, extra): (Vec<(&str, &str)>, &str, Option<String>) = match id {
                    "hermes" => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "hermes", None),
                    "aider" => (vec![("OPENAI_API_BASE", openai_base_url), ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "aider --model openai/cloak", None),
                    "cline" => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key)], "cline", Some(format!("(or set OpenAI-Compatible Base URL to {openai_base_url})"))),
                    "continue" => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "cn", Some(format!("(or set apiBase: {openai_base_url} in ~/.continue/config.yaml)"))),
                    _ => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "", None),
                };
                let env_path = write_env_profiles(&tool.id, &vars, home, shell)?;
                let base_hint = shell_source_cmd(shell, &tool.id, cmd);
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(),
                    summary: format!("Saved owner-only Cloak profile to {}.", env_path.display()),
                    launch_hint: Some(match extra {
                        Some(note) => format!("{base_hint} {note}"),
                        None => base_hint,
                    }),
                })
            }
        }
    }
    pub fn sync_prime_agent_profile(openai_base_url: &str, profile: &PrimeModelProfile, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> {
        if !Self::is_wired("prime-agent", "", openai_base_url, home) { return Ok(false); }
        let Some(api_key) = Self::wired_api_key("prime-agent", home) else { return Ok(false); };
        let target = home.join(".prime/agent/models.json");
        let next = profile.to_provider_json(openai_base_url, &api_key);
        if read_json_object(&target).and_then(|r| r.get("providers")?.get("cloak").cloned()).as_ref() == Some(&next) { return Ok(false); }
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        storage::make_owner_only_dir(backups)?;
        merge_provider_entry(&target, "providers", next, &backups.join("prime-agent.json"))?;
        Ok(true)
    }
    pub fn unwire(tool_id: &str, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> {
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        let mut changed = match tool_id {
            "claude-code" => restore_claude_code_settings(&home.join(".claude/settings.json"), &backups.join("claude-code.json"))?,
            "opencode" => restore_provider_entry(&home.join(".config/opencode/opencode.json"), "provider", "cloak", &backups.join("opencode.json"))?,
            "goose" => remove_managed_block(&goose_config_path(home, TargetShell::current()), &backups.join("goose.json"))?,
            "codex" => remove_managed_block(&home.join(".codex/config.toml"), &backups.join("codex.json"))? | remove_env_profiles("codex", home),
            "pi" => restore_provider_entry(&home.join(".pi/agent/models.json"), "providers", "cloak", &backups.join("pi.json"))?,
            "prime-agent" => restore_provider_entry(&home.join(".prime/agent/models.json"), "providers", "cloak", &backups.join("prime-agent.json"))?,
            "fx" => restore_provider_entry(&home.join(".fx/settings.json"), "providers", "cloak", &backups.join("fx.json"))? | remove_env_profiles("fx", home),
            _ => remove_env_profiles(tool_id, home),
        };
        if Self::unwire_context_mcp(tool_id, home, Some(backups)).unwrap_or(false) { changed = true; }
        Ok(changed)
    }
    pub fn supports_native_context_mcp(tool_id: &str) -> bool {
        matches!(tool_id, "claude-code" | "antigravity" | "opencode" | "codex")
    }
    pub fn is_context_mcp_wired(tool_id: &str, context_mcp_url: &str, home: &Path) -> bool {
        let srv = Self::CONTEXT_MCP_SERVER_NAME;
        match tool_id {
            "claude-code" => json_str_at(&home.join(".claude.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "antigravity" => json_str_at(&home.join(".gemini/config/mcp_config.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "opencode" => json_str_at(&home.join(".config/opencode/opencode.json"), &["mcp", srv, "url"]).as_deref() == Some(context_mcp_url),
            "codex" => fs::read_to_string(home.join(".codex/config.toml"))
                .is_ok_and(|t| t.contains(Self::MCP_MANAGED_START) && t.contains(context_mcp_url)),
            _ => json_str_at(&home.join(format!(".cloak/agents/{tool_id}-mcp.json")), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
        }
    }
    pub fn wire_context_mcp(
        tool_id: &str,
        tool_name: &str,
        context_mcp_url: &str,
        api_key: &str,
        home: &Path,
        backup_dir: Option<&Path>,
    ) -> Result<ContextMcpWireOutcome, AgentError> {
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        storage::make_owner_only_dir(backups)?;
        let srv = Self::CONTEXT_MCP_SERVER_NAME;
        let bearer = format!("Bearer {api_key}");
        let make = |target: &Path, summary: String| ContextMcpWireOutcome {
            tool_id: tool_id.into(),
            tool_name: tool_name.into(),
            config_path: target.to_string_lossy().into_owned(),
            summary,
        };
        match tool_id {
            "claude-code" => {
                let target = home.join(".claude.json");
                merge_named_entry(&target, "mcpServers", srv, json!({"type": "http", "url": context_mcp_url, "headers": {"Authorization": bearer}}), &backups.join("claude-code-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.claude.json (0600).")))
            }
            "antigravity" => {
                let target = home.join(".gemini/config/mcp_config.json");
                merge_named_entry(&target, "mcpServers", srv, json!({"url": context_mcp_url, "headers": {"Authorization": bearer}}), &backups.join("antigravity-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.gemini/config/mcp_config.json (0600).")))
            }
            "opencode" => {
                let target = home.join(".config/opencode/opencode.json");
                merge_named_entry(&target, "mcp", srv, json!({"type": "remote", "url": context_mcp_url, "headers": {"Authorization": bearer}, "enabled": true}), &backups.join("opencode-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` remote MCP server to ~/.config/opencode/opencode.json (0600).")))
            }
            "codex" => {
                let target = home.join(".codex/config.toml");
                let block = format!(
                    "{}\n[mcp_servers.cloak_context]\nurl = \"{context_mcp_url}\"\nbearer_token_env_var = \"CLOAK_CODEX_API_KEY\"\n{}",
                    Self::MCP_MANAGED_START, Self::MCP_MANAGED_END
                );
                merge_managed_block_with_markers(&target, Self::MCP_MANAGED_START, Self::MCP_MANAGED_END, &block, &backups.join("codex-mcp.json"))?;
                Ok(make(&target, "Added `[mcp_servers.cloak_context]` to ~/.codex/config.toml (uses CLOAK_CODEX_API_KEY).".into()))
            }
            _ => {
                let dir = home.join(".cloak/agents");
                storage::make_owner_only_dir(&dir)?;
                let target = dir.join(format!("{tool_id}-mcp.json"));
                let mut root = Map::new();
                root.insert("mcpServers".into(), json!({ srv: { "type": "http", "url": context_mcp_url, "headers": { "Authorization": bearer } } }));
                write_json_pretty(&target, &root)?;
                Ok(make(&target, format!("Saved owner-only Context MCP config to ~/.cloak/agents/{tool_id}-mcp.json (0600).")))
            }
        }
    }
    pub fn unwire_context_mcp(tool_id: &str, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> {
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        let srv = Self::CONTEXT_MCP_SERVER_NAME;
        match tool_id {
            "claude-code" => restore_provider_entry(&home.join(".claude.json"), "mcpServers", srv, &backups.join("claude-code-mcp.json")),
            "antigravity" => restore_provider_entry(&home.join(".gemini/config/mcp_config.json"), "mcpServers", srv, &backups.join("antigravity-mcp.json")),
            "opencode" => restore_provider_entry(&home.join(".config/opencode/opencode.json"), "mcp", srv, &backups.join("opencode-mcp.json")),
            "codex" => remove_managed_block_with_markers(&home.join(".codex/config.toml"), Self::MCP_MANAGED_START, Self::MCP_MANAGED_END, &backups.join("codex-mcp.json")),
            _ => {
                let target = home.join(format!(".cloak/agents/{tool_id}-mcp.json"));
                if !target.exists() { return Ok(false); }
                fs::remove_file(&target)?;
                Ok(true)
            }
        }
    }
    pub fn fish_conf_path(home: &Path) -> PathBuf { home.join(".config/fish/conf.d/regents-cloak.fish") }
    pub fn wire_fish_conf(tool_id: &str, vars: &[(&str, &str)], home: &Path) -> Result<PathBuf, AgentError> {
        let target = Self::fish_conf_path(home);
        let existing = fs::read_to_string(&target).unwrap_or_default();
        let cleaned = strip_marked_block(&existing, &fish_block_start(tool_id), &fish_block_end(tool_id), "\n\n");
        let mut block = format!("{}\n", fish_block_start(tool_id));
        for (k, v) in vars {
            block.push_str(&format!("set -gx {k} \"{}\"\n", escape_fish_double_quoted(v)));
        }
        block.push_str(&fish_block_end(tool_id));
        let updated = if cleaned.trim().is_empty() {
            format!("{GENERATED_HEADER}\n{block}\n")
        } else {
            format!("{}\n\n{block}\n", cleaned.trim_end())
        };
        storage::write_owner_only_atomically(&target, updated.as_bytes())?;
        Ok(target)
    }
    pub fn unwire_fish_conf(tool_id: &str, home: &Path) -> Result<bool, AgentError> {
        let target = Self::fish_conf_path(home);
        if !target.exists() { return Ok(false); }
        let existing = fs::read_to_string(&target)?;
        let start = fish_block_start(tool_id);
        if !existing.contains(&start) { return Ok(false); }
        let cleaned = strip_marked_block(&existing, &start, &fish_block_end(tool_id), "\n\n");
        let has_content = cleaned.lines().map(str::trim).any(|l| !l.is_empty() && l != GENERATED_HEADER);
        if !has_content {
            let _ = fs::remove_file(&target);
        } else {
            storage::write_owner_only_atomically(&target, format!("{}\n", cleaned.trim_end()).as_bytes())?;
        }
        Ok(true)
    }
}

fn goose_config_path(home: &Path, shell: TargetShell) -> PathBuf {
    match shell {
        TargetShell::Unix | TargetShell::Fish => home.join(".config/goose/config.yaml"),
        TargetShell::Windows => home.join("AppData/Roaming/Block/goose/config/config.yaml"),
    }
}

fn shell_source_cmd(shell: TargetShell, tool_id: &str, cmd: &str) -> String {
    let (base, sep) = match shell {
        TargetShell::Unix => (format!("source ~/.cloak/agents/{tool_id}.env"), " && "),
        TargetShell::Fish => (format!("source ~/.cloak/agents/{tool_id}.fish"), "; and "),
        TargetShell::Windows => (format!(". \"$HOME\\.cloak\\agents\\{tool_id}.ps1\""), "; "),
    };
    if cmd.is_empty() { base } else { format!("{base}{sep}{cmd}") }
}

fn escape_fish_double_quoted(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$")
}
fn fish_block_start(tool_id: &str) -> String { format!("# >>> cloak-managed:{tool_id} >>>") }
fn fish_block_end(tool_id: &str) -> String { format!("# <<< cloak-managed:{tool_id} <<<") }

fn strip_marked_block(text: &str, start_marker: &str, end_marker: &str, join_sep: &str) -> String {
    let Some(start) = text.find(start_marker) else { return text.to_string() };
    let Some(end_rel) = text[start..].find(end_marker) else { return text.to_string() };
    let mut end = start + end_rel + end_marker.len();
    if text[end..].starts_with('\n') {
        end += 1;
    }
    let before = text[..start].trim_end_matches('\n');
    let after = text[end..].trim_start_matches('\n');
    match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => after.to_string(),
        (false, true) => before.to_string(),
        (false, false) => format!("{before}{join_sep}{after}"),
    }
}

fn write_fish_agent_file(dir: &Path, tool_id: &str, vars: &[(&str, &str)]) -> Result<PathBuf, AgentError> {
    let file = dir.join(format!("{tool_id}.fish"));
    let mut content = format!("{GENERATED_HEADER}\n");
    for (k, v) in vars {
        content.push_str(&format!("set -gx {k} \"{}\"\n", escape_fish_double_quoted(v)));
    }
    storage::write_owner_only_atomically(&file, content.as_bytes())?;
    Ok(file)
}

fn write_env_profiles(
    tool_id: &str,
    vars: &[(&str, &str)],
    home: &Path,
    shell: TargetShell,
) -> Result<PathBuf, AgentError> {
    let dir = home.join(".cloak/agents");
    storage::make_owner_only_dir(&dir)?;
    match shell {
        TargetShell::Unix => {
            let file = dir.join(format!("{tool_id}.env"));
            let mut content = format!("{GENERATED_HEADER}\n");
            for (k, v) in vars { content.push_str(&format!("export {k}=\"{v}\"\n")); }
            storage::write_owner_only_atomically(&file, content.as_bytes())?;
            if home.join(".config/fish").is_dir() {
                let _ = write_fish_agent_file(&dir, tool_id, vars);
                let _ = AgentAutoWirer::wire_fish_conf(tool_id, vars, home);
            }
            Ok(file)
        }
        TargetShell::Fish => {
            let fish_file = write_fish_agent_file(&dir, tool_id, vars)?;
            let _ = AgentAutoWirer::wire_fish_conf(tool_id, vars, home)?;
            Ok(fish_file)
        }
        TargetShell::Windows => {
            let ps1_file = dir.join(format!("{tool_id}.ps1"));
            let mut ps1 = format!("{GENERATED_HEADER}\r\n");
            let mut cmd = String::from("@echo off\r\nREM Generated by Regents Cloak (127.0.0.1 local privacy gateway)\r\n");
            for (k, v) in vars {
                ps1.push_str(&format!("$env:{k} = \"{}\"\r\n", v.replace('"', "`\"")));
                cmd.push_str(&format!("set \"{k}={v}\"\r\n"));
            }
            storage::write_owner_only_atomically(&ps1_file, ps1.as_bytes())?;
            storage::write_owner_only_atomically(&dir.join(format!("{tool_id}.cmd")), cmd.as_bytes())?;
            Ok(ps1_file)
        }
    }
}

fn remove_env_profiles(tool_id: &str, home: &Path) -> bool {
    let dir = home.join(".cloak/agents");
    let mut removed = false;
    for ext in AGENT_EXTS {
        let p = dir.join(format!("{tool_id}.{ext}"));
        if p.exists() && fs::remove_file(&p).is_ok() { removed = true; }
    }
    removed | AgentAutoWirer::unwire_fish_conf(tool_id, home).unwrap_or(false)
}

fn extract_api_key_from_env_text(text: &str) -> Option<String> {
    const KEYS: &[&str] = &["CLOAK_CODEX_API_KEY", "CLOAK_FX_API_KEY", "OPENAI_API_KEY"];
    for (fmt_prefix, fmt_suffix) in [("export ", "="), ("set -gx ", " "), ("$env:", " ="), ("set \"", "=")] {
        for key in KEYS {
            let prefix = format!("{fmt_prefix}{key}{fmt_suffix}");
            for line in text.lines() {
                if let Some(rest) = line.trim().strip_prefix(&prefix) {
                    let cleaned = rest.trim().trim_matches(['"', '\'']);
                    if !cleaned.is_empty() { return Some(cleaned.to_string()); }
                }
            }
        }
    }
    None
}

fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    match serde_json::from_slice::<Value>(&fs::read(path).ok()?).ok()? { Value::Object(map) => Some(map), _ => None }
}

fn json_str_at(path: &Path, keys: &[&str]) -> Option<String> {
    let mut cur = Value::Object(read_json_object(path)?);
    for key in keys { cur = cur.get(*key)?.clone(); }
    cur.as_str().map(str::to_string)
}

fn write_json_pretty(path: &Path, obj: &Map<String, Value>) -> Result<(), AgentError> {
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj.clone()))?;
    bytes.push(b'\n');
    storage::write_owner_only_atomically(path, &bytes)?;
    Ok(())
}

fn save_text_backup_once(target: &Path, backup_file: &Path) -> Result<(), AgentError> {
    if !backup_file.exists() {
        let existed = target.exists();
        let backup = TextBackup { existed, previous_content: existed.then(|| fs::read_to_string(target).ok()).flatten() };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    }
    Ok(())
}

fn merge_claude_code_settings(target: &Path, base_url: &str, api_key: &str, backup_file: &Path) -> Result<(), AgentError> {
    let existed = target.exists();
    let mut root = read_json_object(target).unwrap_or_default();
    let mut env = root.get("env").and_then(Value::as_object).cloned().unwrap_or_default();
    if !backup_file.exists() {
        let previous_values = CLAUDE_ENV_KEYS
            .iter().map(|&k| (k.to_string(), env.get(k).and_then(Value::as_str).map(str::to_string))).collect();
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&JsonBackup { existed, previous_values })?)?;
    }
    for (k, v) in [
        ("ANTHROPIC_BASE_URL", base_url),
        ("ANTHROPIC_API_KEY", api_key),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ] { env.insert(k.into(), Value::String(v.into())); }
    root.insert("env".into(), Value::Object(env));
    write_json_pretty(target, &root)
}

fn restore_claude_code_settings(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    let Some(mut root) = read_json_object(target) else { return Ok(false) };
    let Some(mut env) = root.get("env").and_then(Value::as_object).cloned() else { return Ok(false) };
    let backup: Option<JsonBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    for key in CLAUDE_ENV_KEYS {
        if let Some(Some(prev)) = backup.as_ref().and_then(|b| b.previous_values.get(*key)) {
            env.insert((*key).into(), Value::String(prev.clone()));
        } else { env.remove(*key); }
    }
    if env.is_empty() { root.remove("env"); } else { root.insert("env".into(), Value::Object(env)); }
    if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else { write_json_pretty(target, &root)?; }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}

fn merge_named_entry(target: &Path, section_key: &str, entry_key: &str, value: Value, backup_file: &Path) -> Result<(), AgentError> {
    save_text_backup_once(target, backup_file)?;
    let mut root = read_json_object(target).unwrap_or_default();
    let mut section = root.get(section_key).and_then(Value::as_object).cloned().unwrap_or_default();
    section.insert(entry_key.into(), value);
    root.insert(section_key.into(), Value::Object(section));
    write_json_pretty(target, &root)
}

fn merge_provider_entry(target: &Path, section_key: &str, value: Value, backup_file: &Path) -> Result<(), AgentError> {
    merge_named_entry(target, section_key, "cloak", value, backup_file)
}

fn restore_provider_entry(target: &Path, section_key: &str, entry_key: &str, backup_file: &Path) -> Result<bool, AgentError> {
    let Some(mut root) = read_json_object(target) else { return Ok(false) };
    let Some(mut section) = root.get(section_key).and_then(Value::as_object).cloned() else { return Ok(false) };
    let backup: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    section.remove(entry_key);
    if section.is_empty() { root.remove(section_key); } else { root.insert(section_key.into(), Value::Object(section)); }
    if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else { write_json_pretty(target, &root)?; }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}

fn merge_managed_block(target: &Path, block: &str, backup_file: &Path) -> Result<(), AgentError> {
    merge_managed_block_with_markers(target, AgentAutoWirer::MANAGED_START, AgentAutoWirer::MANAGED_END, block, backup_file)
}

fn merge_managed_block_with_markers(target: &Path, start: &str, end: &str, block: &str, backup_file: &Path) -> Result<(), AgentError> {
    save_text_backup_once(target, backup_file)?;
    let existing = fs::read_to_string(target).unwrap_or_default();
    let cleaned = strip_marked_block(&existing, start, end, "\n").trim_matches('\n').to_string();
    let sep = if cleaned.is_empty() { "" } else { "\n\n" };
    storage::write_owner_only_atomically(target, format!("{cleaned}{sep}{block}\n").as_bytes())?;
    Ok(())
}

fn remove_managed_block(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    remove_managed_block_with_markers(target, AgentAutoWirer::MANAGED_START, AgentAutoWirer::MANAGED_END, backup_file)
}

fn remove_managed_block_with_markers(target: &Path, start: &str, end: &str, backup_file: &Path) -> Result<bool, AgentError> {
    if !target.exists() { return Ok(false); }
    let existing = fs::read_to_string(target)?;
    if !existing.contains(start) { return Ok(false); }
    let backup: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let cleaned = strip_marked_block(&existing, start, end, "\n").trim().to_string();
    if cleaned.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else {
        let content = if cleaned.is_empty() { String::new() } else { format!("{cleaned}\n") };
        storage::write_owner_only_atomically(target, content.as_bytes())?;
    }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mk_tool(id: &str, name: &str, path: &str) -> DetectedCodingTool {
        DetectedCodingTool { id: id.into(), name: name.into(), path: path.into(), wired: false, wsl: false }
    }
    #[test]
    fn knows_all_fourteen_coding_tools() {
        assert_eq!(LocalToolDetector::KNOWN_SPECS.len(), 14);
        let actual: Vec<&str> = LocalToolDetector::KNOWN_SPECS.iter().map(|s| s.id).collect();
        assert_eq!(actual, ["claude-code", "antigravity", "opencode", "goose", "grok-build", "codex", "pi", "prime-agent", "fx", "hermes", "aider", "cline", "continue", "zed"]);
        assert_eq!(LocalToolDetector::spec_by_id("codex").map(|s| s.name), Some("ChatGPT"));
        assert_eq!(LocalToolDetector::spec_by_id("antigravity").map(|s| s.name), Some("Antigravity"));
        assert_eq!(LocalToolDetector::spec_by_id("pi").map(|s| s.name), Some("Pi"));
    }
    #[test]
    fn wire_and_unwire_preserves_existing_user_settings_and_supports_windows_profiles() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "a".repeat(64)));
        let claude_path = home.join(".claude/settings.json");
        storage::write_owner_only_atomically(
            &claude_path,
            br#"{"theme":"dark","env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com","CUSTOM_FLAG":"keep"}}"#,
        ).unwrap();
        let claude = mk_tool("claude-code", "Claude Code", "/usr/local/bin/claude");
        let out = AgentAutoWirer::wire(&claude, base_url, openai_url, &api_key, home, None).unwrap();
        assert_eq!(out.mode, WiringMode::NativeConfig);
        assert!(AgentAutoWirer::is_wired("claude-code", base_url, openai_url, home));
        assert_eq!(AgentAutoWirer::wired_api_key("claude-code", home).as_deref(), Some(api_key.as_str()));
        assert!(AgentAutoWirer::unwire("claude-code", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("claude-code", base_url, openai_url, home));
        let restored = read_json_object(&claude_path).unwrap();
        assert_eq!((&restored["theme"], &restored["env"]["CUSTOM_FLAG"], &restored["env"]["ANTHROPIC_BASE_URL"]), (&json!("dark"), &json!("keep"), &json!("https://api.anthropic.com")));
        assert!(restored["env"].get("ANTHROPIC_API_KEY").is_none());
        let codex = mk_tool("codex", "Codex", r"C:\Users\dev\AppData\Roaming\npm\codex.cmd");
        let codex_out = AgentAutoWirer::wire_with_shell(&codex, base_url, openai_url, &api_key, home, None, TargetShell::Windows).unwrap();
        assert!(codex_out.launch_hint.unwrap().contains(".ps1"));
        assert!(home.join(".cloak/agents/codex.ps1").exists() && home.join(".cloak/agents/codex.cmd").exists());
        assert!(AgentAutoWirer::is_wired("codex", base_url, openai_url, home));
        assert_eq!(AgentAutoWirer::wired_api_key("codex", home).as_deref(), Some(api_key.as_str()));
        assert!(AgentAutoWirer::unwire("codex", home, None).unwrap());
        assert!(!home.join(".cloak/agents/codex.ps1").exists() && !home.join(".cloak/agents/codex.cmd").exists());
        assert!(!AgentAutoWirer::is_wired("codex", base_url, openai_url, home));
        for spec in LocalToolDetector::KNOWN_SPECS {
            let tool = mk_tool(spec.id, spec.name, &format!("/usr/local/bin/{}", spec.binaries[0]));
            AgentAutoWirer::wire(&tool, base_url, openai_url, &api_key, home, None).unwrap();
            assert!(AgentAutoWirer::is_wired(spec.id, base_url, openai_url, home), "{} wired", spec.id);
            assert!(AgentAutoWirer::unwire(spec.id, home, None).unwrap(), "{} unwire", spec.id);
            assert!(!AgentAutoWirer::is_wired(spec.id, base_url, openai_url, home), "{} unwired", spec.id);
        }
        let detect_home = tempfile::tempdir().unwrap();
        fs::create_dir_all(detect_home.path().join(".gemini/antigravity")).unwrap();
        fs::create_dir_all(detect_home.path().join(".pi/agent")).unwrap();
        let detected = LocalToolDetector::detect_installed(detect_home.path(), base_url, openai_url, Some(&[]), true);
        assert!(detected.iter().any(|t| t.id == "antigravity" && t.name == "Antigravity"));
        assert!(detected.iter().any(|t| t.id == "pi" && t.name == "Pi"));
    }
    #[test]
    fn parses_wsl2_probe_output() {
        let found = LocalToolDetector::parse_wsl_probe_output("claude-code=/home/dev/.local/bin/claude\ncodex=/usr/local/bin/codex\nunknown=/bin/foo\n");
        assert_eq!(found.len(), 2);
        assert!(found[0].id == "claude-code" && found[0].wsl && found[1].id == "codex" && found[1].wsl);
    }
    #[test]
    fn linux_search_paths_and_desktop_config_discovery() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        for rel in [".nvm/versions/node/v22.14.0/bin", ".config/Code", ".config/Cursor", ".config/Windsurf", ".config/Zed", ".config/goose"] {
            fs::create_dir_all(home.join(rel)).unwrap();
        }
        let dirs = LocalToolDetector::linux_search_directories(home);
        for expected in [
            home.join(".cargo/bin"), home.join(".npm-global/bin"), home.join(".local/bin"),
            home.join(".nvm/versions/node/v22.14.0/bin"), PathBuf::from("/snap/bin"),
            home.join(".local/share/flatpak/exports/bin"), PathBuf::from("/var/lib/flatpak/exports/bin"),
        ] { assert!(dirs.contains(&expected)); }
        let ids: Vec<&str> = LocalToolDetector::detect_linux_desktop_configs(home).into_iter().map(|(id, _)| id).collect();
        for expected in ["vscode", "cursor", "windsurf", "zed", "goose"] {
            assert!(ids.contains(&expected));
        }
    }
    #[test]
    fn fish_shell_profile_wire_and_unwire_is_idempotent_and_preserves_user_lines() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "b".repeat(64)));
        let fish_conf = AgentAutoWirer::fish_conf_path(home);
        storage::write_owner_only_atomically(&fish_conf, b"set -gx CUSTOM_USER_FLAG 1\n").unwrap();
        let aider = mk_tool("aider", "Aider", "/home/dev/.local/bin/aider");
        let hermes = mk_tool("hermes", "Hermes", "/home/dev/.cargo/bin/hermes");
        let out1 = AgentAutoWirer::wire_with_shell(&aider, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap();
        assert!(out1.launch_hint.as_deref().unwrap().contains("aider.fish"));
        let first = fs::read_to_string(&fish_conf).unwrap();
        AgentAutoWirer::wire_with_shell(&aider, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap();
        let second = fs::read_to_string(&fish_conf).unwrap();
        assert_eq!(first, second);
        assert_eq!(second.matches("# >>> cloak-managed:aider >>>").count(), 1);
        assert!(second.contains("set -gx CUSTOM_USER_FLAG 1"));
        assert!(AgentAutoWirer::is_wired("aider", base_url, openai_url, home));
        assert_eq!(AgentAutoWirer::wired_api_key("aider", home).as_deref(), Some(api_key.as_str()));
        AgentAutoWirer::wire_with_shell(&hermes, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap();
        let both = fs::read_to_string(&fish_conf).unwrap();
        assert!(both.contains("# >>> cloak-managed:aider >>>") && both.contains("# >>> cloak-managed:hermes >>>"));
        assert!(AgentAutoWirer::unwire("aider", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("aider", base_url, openai_url, home));
        assert!(AgentAutoWirer::is_wired("hermes", base_url, openai_url, home));
        let after_aider = fs::read_to_string(&fish_conf).unwrap();
        assert!(!after_aider.contains("cloak-managed:aider") && after_aider.contains("# >>> cloak-managed:hermes >>>") && after_aider.contains("set -gx CUSTOM_USER_FLAG 1"));
        assert!(AgentAutoWirer::unwire("hermes", home, None).unwrap());
        assert!(!AgentAutoWirer::unwire("hermes", home, None).unwrap());
        assert_eq!(fs::read_to_string(&fish_conf).unwrap().trim(), "set -gx CUSTOM_USER_FLAG 1");
        let clean_home = tempfile::tempdir().unwrap();
        AgentAutoWirer::wire_with_shell(&aider, base_url, openai_url, &api_key, clean_home.path(), None, TargetShell::Fish).unwrap();
        let clean_fish = AgentAutoWirer::fish_conf_path(clean_home.path());
        assert!(clean_fish.exists());
        assert!(AgentAutoWirer::unwire("aider", clean_home.path(), None).unwrap());
        assert!(!clean_fish.exists());
    }
    #[test]
    fn codex_uses_responses_wire_api_and_native_context_mcp_roundtrips() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "c".repeat(64)));
        let codex = mk_tool("codex", "ChatGPT", "/usr/local/bin/codex");
        AgentAutoWirer::wire(&codex, base_url, openai_url, &api_key, home, None).unwrap();
        let cfg = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        assert!(cfg.contains("wire_api = \"responses\""));
        assert!(!cfg.contains("wire_api = \"chat\""));
        let mcp_url = "http://127.0.0.1:8742/mcp";
        for id in ["antigravity", "claude-code", "opencode", "codex"] {
            assert!(AgentAutoWirer::supports_native_context_mcp(id));
            let out = AgentAutoWirer::wire_context_mcp(id, id, mcp_url, &api_key, home, None).unwrap();
            assert!(!out.config_path.is_empty());
            assert!(AgentAutoWirer::is_context_mcp_wired(id, mcp_url, home), "{id} mcp wired");
            assert!(AgentAutoWirer::unwire_context_mcp(id, home, None).unwrap(), "{id} mcp unwire");
            assert!(!AgentAutoWirer::is_context_mcp_wired(id, mcp_url, home), "{id} mcp unwired");
        }
    }
    #[test]
    fn prime_agent_emits_active_route_metadata_syncs_idempotently_and_preserves_siblings() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let (base, openai, key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "p".repeat(64)));
        let target = home.join(".prime/agent/models.json");
        storage::write_owner_only_atomically(&target, br#"{"providers":{"custom":{"baseUrl":"https://x.test/v1","apiKey":"keep"}}}"#).unwrap();
        let tool = mk_tool("prime-agent", "Prime Agent", "/usr/local/bin/prime-agent");
        let local_prof = PrimeModelProfile::from_route_and_model(DoorRoute::Local, Some("qwen35-4b-vmlx"), None);
        AgentAutoWirer::wire_with_options(&tool, base, openai, &key, home, None, TargetShell::Unix, Some(&local_prof)).unwrap();
        let doc = read_json_object(&target).unwrap();
        assert_eq!(doc["providers"]["custom"]["apiKey"], "keep");
        let m = &doc["providers"]["cloak"]["models"][0];
        assert_eq!((m["id"].as_str(), m["contextWindow"].as_u64(), m["maxTokens"].as_u64(), m["reasoning"].as_bool()), (Some("cloak"), Some(32_768), Some(8_192), Some(true)));
        assert_eq!(m["input"], json!(["text", "image"]));
        assert_eq!((m["compat"]["supportsStore"].as_bool(), m["compat"]["sendSessionAffinityHeaders"].as_bool(), m["compat"]["supportsLongCacheRetention"].as_bool(), m["compat"]["maxTokensField"].as_str()), (Some(false), Some(false), Some(false), Some("max_tokens")));
        // Idempotent no-op when unchanged, updates cleanly when route changes while keeping API key.
        assert!(!AgentAutoWirer::sync_prime_agent_profile(openai, &local_prof, home, None).unwrap());
        let near_prof = PrimeModelProfile::from_route_and_model(DoorRoute::Near, Some("z-ai/glm-5.3-flash"), None);
        assert!(AgentAutoWirer::sync_prime_agent_profile(openai, &near_prof, home, None).unwrap());
        let doc2 = read_json_object(&target).unwrap();
        assert_eq!(doc2["providers"]["cloak"]["apiKey"], key);
        assert_eq!(doc2["providers"]["cloak"]["models"][0]["contextWindow"], 1_048_576);
        assert_eq!(doc2["providers"]["cloak"]["models"][0]["compat"]["supportsReasoningEffort"], false);
        // Zero/unsafe overrides clamp safely and preserve privacy flags.
        let unsafe_prof = PrimeModelProfile { name: "".into(), context_window: 0, max_tokens: 999_999, reasoning: false, input: vec![], compat: PrimeModelCompat { supports_store: true, send_session_affinity_headers: true, supports_long_cache_retention: true, max_tokens_field: "bogus".into(), ..PrimeModelCompat::cloak_default(false) } }.sanitized();
        assert_eq!((unsafe_prof.context_window, unsafe_prof.max_tokens, unsafe_prof.compat.supports_store, unsafe_prof.compat.send_session_affinity_headers, unsafe_prof.compat.max_tokens_field.as_str()), (4_096, 2_048, false, false, "max_tokens"));
        assert!(AgentAutoWirer::unwire("prime-agent", home, None).unwrap());
        assert_eq!(read_json_object(&target).unwrap()["providers"]["custom"]["apiKey"], "keep");
        assert!(!AgentAutoWirer::sync_prime_agent_profile(openai, &near_prof, home, None).unwrap());
    }
}
