use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use crate::{security_profile::DoorRoute, state::CloakConfig, storage};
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
        ToolSpec {
            id: "hermes",
            name: "Hermes",
            binaries: &["hermes"],
            mac_app_bundles: &["/Applications/Hermes Agent.app", "/Applications/Hermes.app"],
            windows_app_rel_paths: &[r"AppData\Local\Programs\Hermes Agent\Hermes Agent.exe"],
            linux_config_rel_paths: &[".hermes/config.yaml"],
            config_rel_paths: &[".hermes/config.yaml"],
        },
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
            {
                for rel in spec.windows_app_rel_paths {
                    let candidate = home.join(rel);
                    if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); }
                }
                if spec.id == "hermes" && let Ok(entries) = fs::read_dir(home.join(r"AppData\Local\Packages")) {
                    if let Some(p) = entries.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("HermesBundled"))) {
                        return Some(p.to_string_lossy().into_owned());
                    }
                }
            }
            #[cfg(target_os = "linux")]
            for rel in spec.linux_config_rel_paths {
                let candidate = home.join(rel);
                if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); }
            }
            for rel in spec.config_rel_paths {
                let candidate = home.join(rel);
                if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); }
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HermesModelProfile {
    #[serde(default = "default_hermes_model")] pub default_model: String,
    #[serde(default = "default_hermes_ctx")] pub context_length: u32,
    #[serde(default = "default_hermes_max_tokens")] pub max_tokens: u32,
    #[serde(default)] pub supports_vision: bool,
    #[serde(default = "default_true_flag")] pub supports_tools: bool,
    #[serde(default)] pub supports_reasoning: bool,
    #[serde(default = "default_true_flag")] pub include_cloak_mcp: bool,
}
fn default_hermes_model() -> String { "cloak".into() }
fn default_hermes_ctx() -> u32 { 128_000 }
fn default_hermes_max_tokens() -> u32 { 8_192 }
fn default_true_flag() -> bool { true }
impl Default for HermesModelProfile {
    fn default() -> Self {
        Self { default_model: default_hermes_model(), context_length: 128_000, max_tokens: 8_192, supports_vision: false, supports_tools: true, supports_reasoning: false, include_cloak_mcp: true }
    }
}
impl HermesModelProfile {
    pub fn for_route(route: DoorRoute, model: Option<&str>) -> Self {
        let m = model.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("cloak");
        let low = m.to_ascii_lowercase();
        let ctx = if route == DoorRoute::Local { 32_768 } else if ["claude", "gemini", "deepseek-v4"].iter().any(|k| low.contains(k)) { 200_000 } else { 128_000 };
        Self {
            default_model: m.into(), context_length: ctx, max_tokens: 8_192,
            supports_vision: ["vl", "vision", "4o", "sonnet", "opus", "gemini", "gemma-4", "qwen3.5", "pixtral"].iter().any(|k| low.contains(k)),
            supports_tools: true,
            supports_reasoning: ["r1", "o1", "o3", "o4", "reason", "think", "qwen3", "deepseek", "opus", "sonnet"].iter().any(|k| low.contains(k)),
            include_cloak_mcp: true,
        }
    }
    pub fn from_config(cfg: &CloakConfig) -> Self {
        let model = cfg.chat_models.get(&cfg.default_route).map(String::as_str)
            .or_else(|| (!cfg.door_model.trim().is_empty()).then_some(cfg.door_model.as_str()))
            .or_else(|| (cfg.default_route == DoorRoute::Local && !cfg.default_model.trim().is_empty()).then_some(cfg.default_model.as_str()));
        Self::for_route(cfg.default_route, model)
    }
}
#[derive(Debug, Serialize, Deserialize)]
struct HermesBackup { existed: bool, model_provider: Option<String>, model_default: Option<String>, model_base_url: Option<String>, cache_ttl: Option<String>, vision_provider: Option<String> }
#[derive(Debug, Serialize, Deserialize)]
struct JsonBackup { existed: bool, previous_values: BTreeMap<String, Option<String>> }
#[derive(Debug, Serialize, Deserialize)]
struct TextBackup { existed: bool, previous_content: Option<String> }
const GENERATED_HEADER: &str = "# Generated by Regents Cloak (127.0.0.1 local privacy gateway)";
const AGENT_EXTS: &[&str] = &["env", "fish", "ps1", "cmd"];
const CLAUDE_ENV_KEYS: &[&str] = &["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"];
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
            "hermes" => fs::read_to_string(home.join(".hermes/config.yaml"))
                .is_ok_and(|t| yaml_get_nested_scalar(&t, &["providers", "cloak", "base_url"]).as_deref() == Some(openai_base_url))
                && read_env_value(&home.join(".hermes/.env"), "CLOAK_API_KEY").is_some(),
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
            "hermes" => read_env_value(&home.join(".hermes/.env"), "CLOAK_API_KEY").or_else(|| AGENT_EXTS.iter().find_map(|ext| {
                extract_api_key_from_env_text(&fs::read_to_string(home.join(format!(".cloak/agents/hermes.{ext}"))).ok()?)
            })),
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
        Self::wire_with_shell(tool, base_url, openai_base_url, api_key, home, backup_dir, TargetShell::current())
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
        hermes_profile: Option<&HermesModelProfile>,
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
                merge_provider_entry(
                    &target,
                    "providers",
                    json!({
                        "name": "Regents Cloak", "baseUrl": openai_base_url, "api": "openai-completions",
                        "apiKey": api_key, "models": [{ "id": "cloak", "name": "Cloak (Active Rail)" }]
                    }),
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
            "hermes" => {
                let profile = hermes_profile.cloned().unwrap_or_default();
                let target = wire_hermes_native(base_url, openai_base_url, api_key, &profile, home, backups)?;
                Ok(native(
                    &target,
                    "Configured native `cloak` provider in ~/.hermes/config.yaml and saved CLOAK_API_KEY to ~/.hermes/.env (0600).".into(),
                    "Run `hermes` (or open Hermes Agent). Requests now route natively through Cloak.".into(),
                ))
            }
            id => {
                let (vars, cmd, extra): (Vec<(&str, &str)>, &str, Option<String>) = match id {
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
            "hermes" => unwire_hermes_native(home, backups)? | remove_env_profiles("hermes", home),
            _ => remove_env_profiles(tool_id, home),
        };
        if Self::unwire_context_mcp(tool_id, home, Some(backups)).unwrap_or(false) { changed = true; }
        Ok(changed)
    }
    /// Refreshes any Cloak-wired `~/.hermes/config.yaml` and `~/.hermes/profiles/*/config.yaml`
    /// when Cloak's active route/model/port changes, without touching `CLOAK_API_KEY` or sibling providers.
    pub fn sync_hermes_profile(base_url: &str, openai_base_url: &str, profile: &HermesModelProfile, home: &Path) -> Result<usize, AgentError> {
        let mut paths = vec![home.join(".hermes/config.yaml")];
        if let Ok(entries) = fs::read_dir(home.join(".hermes/profiles")) {
            let mut extra: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("config.yaml")).filter(|p| p.is_file()).collect();
            extra.sort();
            paths.extend(extra);
        }
        let mut updated = 0;
        for path in paths {
            let Ok(raw) = fs::read_to_string(&path) else { continue };
            if yaml_get_nested_scalar(&raw, &["providers", "cloak", "key_env"]).as_deref() != Some("CLOAK_API_KEY") { continue; }
            let next = apply_hermes_config_yaml(&raw, base_url, openai_base_url, profile, true);
            if next != raw { storage::write_owner_only_atomically(&path, next.as_bytes())?; updated += 1; }
        }
        Ok(updated)
    }
    pub fn supports_native_context_mcp(tool_id: &str) -> bool {
        matches!(tool_id, "claude-code" | "antigravity" | "opencode" | "codex" | "hermes")
    }
    pub fn is_context_mcp_wired(tool_id: &str, context_mcp_url: &str, home: &Path) -> bool {
        let srv = Self::CONTEXT_MCP_SERVER_NAME;
        match tool_id {
            "claude-code" => json_str_at(&home.join(".claude.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "antigravity" => json_str_at(&home.join(".gemini/config/mcp_config.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "opencode" => json_str_at(&home.join(".config/opencode/opencode.json"), &["mcp", srv, "url"]).as_deref() == Some(context_mcp_url),
            "codex" => fs::read_to_string(home.join(".codex/config.toml"))
                .is_ok_and(|t| t.contains(Self::MCP_MANAGED_START) && t.contains(context_mcp_url)),
            "hermes" => fs::read_to_string(home.join(".hermes/config.yaml"))
                .is_ok_and(|t| yaml_get_nested_scalar(&t, &["mcp_servers", "cloak", "url"]).as_deref() == Some(context_mcp_url)),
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
            "hermes" => {
                let target = home.join(".hermes/config.yaml");
                save_text_backup_once(&target, &backups.join("hermes-mcp.json"))?;
                if read_env_value(&home.join(".hermes/.env"), "CLOAK_API_KEY").is_none() && !api_key.is_empty() {
                    upsert_env_value(&home.join(".hermes/.env"), "CLOAK_API_KEY", api_key, &backups.join("hermes-env.json"))?;
                }
                let raw = fs::read_to_string(&target).unwrap_or_default();
                let updated = upsert_hermes_mcp_block(&raw, context_mcp_url);
                storage::write_owner_only_atomically(&target, updated.as_bytes())?;
                Ok(make(&target, "Added `mcp_servers.cloak` to ~/.hermes/config.yaml (uses ${CLOAK_API_KEY}).".into()))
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
            "hermes" => {
                let target = home.join(".hermes/config.yaml");
                let mut changed = false;
                if let Ok(raw) = fs::read_to_string(&target) {
                    let (cleaned, removed) = yaml_remove_child_block(&raw, "mcp_servers", "cloak");
                    if removed {
                        changed = true;
                        let backup: Option<TextBackup> = fs::read(backups.join("hermes-mcp.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
                        if cleaned.trim().is_empty() && backup.as_ref().is_some_and(|b| !b.existed) { let _ = fs::remove_file(&target); }
                        else { storage::write_owner_only_atomically(&target, cleaned.as_bytes())?; }
                        let _ = fs::remove_file(backups.join("hermes-mcp.json"));
                    }
                }
                let legacy = home.join(".cloak/agents/hermes-mcp.json");
                if legacy.exists() && fs::remove_file(&legacy).is_ok() { changed = true; }
                Ok(changed)
            }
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
fn yaml_quote(s: &str) -> String { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) }
fn read_env_value(path: &Path, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    fs::read_to_string(path).ok()?.lines().find_map(|l| {
        let rest = l.trim().strip_prefix(&prefix)?;
        let v = rest.trim().trim_matches(['"', '\'']);
        (!v.is_empty()).then(|| v.to_string())
    })
}
fn upsert_env_value(path: &Path, key: &str, value: &str, backup_file: &Path) -> Result<(), AgentError> {
    save_text_backup_once(path, backup_file)?;
    let prefix = format!("{key}=");
    let existing = fs::read_to_string(path).unwrap_or_default();
    let (mut lines, mut replaced) = (Vec::new(), false);
    for l in existing.lines() {
        if l.trim_start().starts_with(&prefix) {
            if !replaced { lines.push(format!("{key}={value}")); replaced = true; }
        } else { lines.push(l.to_string()); }
    }
    if !replaced { lines.push(format!("{key}={value}")); }
    let mut out = lines.join("\n");
    if !out.ends_with('\n') { out.push('\n'); }
    storage::write_owner_only_atomically(path, out.as_bytes())?;
    Ok(())
}
fn remove_env_value(path: &Path, key: &str, backup_file: &Path) -> Result<bool, AgentError> {
    let Ok(existing) = fs::read_to_string(path) else { return Ok(false) };
    let prefix = format!("{key}=");
    let kept: Vec<&str> = existing.lines().filter(|l| !l.trim_start().starts_with(&prefix)).collect();
    if kept.len() == existing.lines().count() { return Ok(false); }
    let backup: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let has_content = kept.iter().any(|l| !l.trim().is_empty());
    if !has_content && backup.as_ref().is_some_and(|b| !b.existed) { let _ = fs::remove_file(path); }
    else {
        let out = if has_content { format!("{}\n", kept.join("\n")) } else { String::new() };
        storage::write_owner_only_atomically(path, out.as_bytes())?;
    }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}
fn line_indent(line: &str) -> usize { line.bytes().take_while(|&b| b == b' ').count() }
fn yaml_split_kv(trimmed: &str) -> Option<(&str, &str)> {
    let (k, rest) = trimmed.split_once(':')?;
    let k = k.trim();
    if k.is_empty() || k.starts_with('#') || k.starts_with('-') { return None; }
    let mut val = rest.trim();
    if !val.starts_with(['"', '\'']) && let Some(pos) = val.find(" #") { val = val[..pos].trim_end(); }
    Some((k, val))
}
fn yaml_get_nested_scalar(text: &str, path: &[&str]) -> Option<String> {
    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') { continue; }
        let indent = line_indent(line);
        while stack.last().is_some_and(|(ind, _)| *ind >= indent) { stack.pop(); }
        let Some((k, val)) = yaml_split_kv(t) else { continue };
        stack.push((indent, k.to_string()));
        if stack.len() == path.len() && stack.iter().zip(path).all(|((_, sk), pk)| sk == pk) {
            let clean = val.trim_matches(['"', '\'']);
            return (!clean.is_empty() && clean != "{}").then(|| clean.to_string());
        }
    }
    None
}
fn find_section_bounds(lines: &[String], start_idx: usize, end_idx: usize, indent: usize, key: &str) -> Option<(usize, usize)> {
    let prefix = format!("{key}:");
    for i in start_idx..end_idx {
        let t = lines[i].trim();
        if t.is_empty() || t.starts_with('#') || line_indent(&lines[i]) != indent { continue; }
        if let Some(rest) = t.strip_prefix(&prefix) && (rest.is_empty() || rest.starts_with([' ', '#', '{'])) {
            let mut end = i + 1;
            while end < end_idx {
                let lt = lines[end].trim();
                if lt.is_empty() || lt.starts_with('#') || line_indent(&lines[end]) > indent { end += 1; } else { break; }
            }
            while end > i + 1 && lines[end - 1].trim().is_empty() { end -= 1; }
            return Some((i, end));
        }
    }
    None
}
fn yaml_finalize(lines: Vec<String>) -> String {
    let mut trimmed = lines;
    while trimmed.last().is_some_and(|l| l.trim().is_empty()) { trimmed.pop(); }
    if trimmed.is_empty() { String::new() } else { format!("{}\n", trimmed.join("\n")) }
}
fn yaml_upsert_child_block(text: &str, parent: &str, child: &str, body: &[String]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some((ps, pe)) = find_section_bounds(&lines, 0, lines.len(), 0, parent) {
        if lines[ps].trim().ends_with("{}") { lines[ps] = format!("{parent}:"); }
        let c_ind = (ps + 1..pe).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(2);
        let pad = " ".repeat(c_ind);
        let mut block = Vec::with_capacity(body.len() + 1);
        block.push(format!("{pad}{child}:"));
        for b in body { block.push(format!("{pad}  {b}")); }
        if let Some((cs, ce)) = find_section_bounds(&lines, ps + 1, pe, c_ind, child) { lines.splice(cs..ce, block); }
        else { lines.splice(pe..pe, block); }
    } else {
        if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() { lines.push(String::new()); }
        lines.push(format!("{parent}:"));
        lines.push(format!("  {child}:"));
        for b in body { lines.push(format!("    {b}")); }
    }
    yaml_finalize(lines)
}
fn yaml_remove_child_block(text: &str, parent: &str, child: &str) -> (String, bool) {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some((ps, pe)) = find_section_bounds(&lines, 0, lines.len(), 0, parent) else { return (text.to_string(), false) };
    let c_ind = (ps + 1..pe).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(2);
    let Some((cs, ce)) = find_section_bounds(&lines, ps + 1, pe, c_ind, child) else { return (text.to_string(), false) };
    lines.drain(cs..ce);
    let new_pe = pe - (ce - cs);
    if !(ps + 1..new_pe).any(|i| { let t = lines[i].trim(); !t.is_empty() && !t.starts_with('#') }) { lines.drain(ps..new_pe); }
    (yaml_finalize(lines), true)
}
fn yaml_upsert_kv(text: &str, section: &str, key: &str, raw_val: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some((ps, pe)) = find_section_bounds(&lines, 0, lines.len(), 0, section) {
        if lines[ps].trim().ends_with("{}") { lines[ps] = format!("{section}:"); }
        let c_ind = (ps + 1..pe).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(2);
        let entry = format!("{}{key}: {raw_val}", " ".repeat(c_ind));
        if let Some((cs, ce)) = find_section_bounds(&lines, ps + 1, pe, c_ind, key) { lines.splice(cs..ce, [entry]); }
        else { lines.insert(pe, entry); }
    } else {
        if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() { lines.push(String::new()); }
        lines.push(format!("{section}:"));
        lines.push(format!("  {key}: {raw_val}"));
    }
    yaml_finalize(lines)
}
fn yaml_remove_kv(text: &str, section: &str, key: &str) -> String {
    yaml_remove_child_block(text, section, key).0
}
fn yaml_upsert_nested_kv(text: &str, parent: &str, child: &str, key: &str, raw_val: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some((ps, pe)) = find_section_bounds(&lines, 0, lines.len(), 0, parent) {
        if lines[ps].trim().ends_with("{}") { lines[ps] = format!("{parent}:"); }
        let c_ind = (ps + 1..pe).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(2);
        if let Some((cs, ce)) = find_section_bounds(&lines, ps + 1, pe, c_ind, child) {
            let g_ind = (cs + 1..ce).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(c_ind + 2);
            let entry = format!("{}{key}: {raw_val}", " ".repeat(g_ind));
            if let Some((ks, ke)) = find_section_bounds(&lines, cs + 1, ce, g_ind, key) { lines.splice(ks..ke, [entry]); }
            else { lines.insert(ce, entry); }
            return yaml_finalize(lines);
        }
    }
    yaml_upsert_child_block(text, parent, child, &[format!("{key}: {raw_val}")])
}
fn yaml_remove_nested_kv(text: &str, parent: &str, child: &str, key: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some((ps, pe)) = find_section_bounds(&lines, 0, lines.len(), 0, parent) else { return text.to_string() };
    let c_ind = (ps + 1..pe).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(2);
    let Some((cs, ce)) = find_section_bounds(&lines, ps + 1, pe, c_ind, child) else { return text.to_string() };
    let g_ind = (cs + 1..ce).find_map(|i| { let t = lines[i].trim(); (!t.is_empty() && !t.starts_with('#')).then(|| line_indent(&lines[i])) }).unwrap_or(c_ind + 2);
    let Some((ks, ke)) = find_section_bounds(&lines, cs + 1, ce, g_ind, key) else { return text.to_string() };
    lines.drain(ks..ke);
    let new_ce = ce - (ke - ks);
    if !(cs + 1..new_ce).any(|i| { let t = lines[i].trim(); !t.is_empty() && !t.starts_with('#') }) { lines.drain(cs..new_ce); }
    let after = yaml_finalize(lines);
    let lines2: Vec<String> = after.lines().map(str::to_string).collect();
    if let Some((ps2, pe2)) = find_section_bounds(&lines2, 0, lines2.len(), 0, parent)
        && !(ps2 + 1..pe2).any(|i| { let t = lines2[i].trim(); !t.is_empty() && !t.starts_with('#') })
    {
        let mut l2 = lines2; l2.drain(ps2..pe2); return yaml_finalize(l2);
    }
    after
}
fn upsert_hermes_mcp_block(raw: &str, context_mcp_url: &str) -> String {
    yaml_upsert_child_block(raw, "mcp_servers", "cloak", &[
        format!("url: {}", yaml_quote(context_mcp_url)),
        "headers:".into(),
        "  Authorization: \"Bearer ${CLOAK_API_KEY}\"".into(),
    ])
}
fn apply_hermes_config_yaml(raw: &str, base_url: &str, openai_base_url: &str, profile: &HermesModelProfile, sync_only: bool) -> String {
    let model = if profile.default_model.trim().is_empty() { "cloak" } else { profile.default_model.trim() };
    let provider_body = vec![
        format!("base_url: {}", yaml_quote(openai_base_url)),
        "key_env: \"CLOAK_API_KEY\"".into(),
        "api_mode: \"chat_completions\"".into(),
        format!("default_model: {}", yaml_quote(model)),
        format!("context_length: {}", profile.context_length),
        format!("max_tokens: {}", profile.max_tokens),
        "discover_models: true".into(),
        "session_affinity_header: \"\"".into(),
        "request_timeout_seconds: 300".into(),
        "stale_timeout_seconds: 600".into(),
        "capabilities:".into(),
        format!("  vision: {}", profile.supports_vision),
        format!("  tools: {}", profile.supports_tools),
        format!("  reasoning: {}", profile.supports_reasoning),
    ];
    let mut cfg = yaml_upsert_child_block(raw, "providers", "cloak", &provider_body);
    if !sync_only || yaml_get_nested_scalar(&cfg, &["model", "provider"]).as_deref() == Some("cloak") {
        cfg = yaml_upsert_kv(&cfg, "model", "provider", "\"cloak\"");
        cfg = yaml_upsert_kv(&cfg, "model", "default", &yaml_quote(model));
        cfg = yaml_upsert_kv(&cfg, "model", "base_url", &yaml_quote(openai_base_url));
    }
    cfg = yaml_upsert_kv(&cfg, "prompt_caching", "cache_ttl", "\"off\"");
    if profile.supports_vision {
        cfg = yaml_upsert_nested_kv(&cfg, "auxiliary", "vision", "provider", "\"cloak\"");
    } else if yaml_get_nested_scalar(&cfg, &["auxiliary", "vision", "provider"]).as_deref() == Some("cloak") {
        cfg = yaml_remove_nested_kv(&cfg, "auxiliary", "vision", "provider");
    }
    if !sync_only && profile.include_cloak_mcp {
        cfg = upsert_hermes_mcp_block(&cfg, &format!("{}/v1/context/mcp", base_url.trim_end_matches('/')));
    } else if sync_only && yaml_get_nested_scalar(&cfg, &["mcp_servers", "cloak", "url"]).is_some() {
        cfg = upsert_hermes_mcp_block(&cfg, &format!("{}/v1/context/mcp", base_url.trim_end_matches('/')));
    }
    cfg
}
fn wire_hermes_native(base_url: &str, openai_base_url: &str, api_key: &str, profile: &HermesModelProfile, home: &Path, backups: &Path) -> Result<PathBuf, AgentError> {
    let target = home.join(".hermes/config.yaml");
    let backup_file = backups.join("hermes.json");
    let existing = fs::read_to_string(&target).unwrap_or_default();
    if !backup_file.exists() {
        let b = HermesBackup {
            existed: target.exists(),
            model_provider: yaml_get_nested_scalar(&existing, &["model", "provider"]),
            model_default: yaml_get_nested_scalar(&existing, &["model", "default"]),
            model_base_url: yaml_get_nested_scalar(&existing, &["model", "base_url"]),
            cache_ttl: yaml_get_nested_scalar(&existing, &["prompt_caching", "cache_ttl"]),
            vision_provider: yaml_get_nested_scalar(&existing, &["auxiliary", "vision", "provider"]),
        };
        storage::write_owner_only_atomically(&backup_file, &serde_json::to_vec(&b)?)?;
    }
    upsert_env_value(&home.join(".hermes/.env"), "CLOAK_API_KEY", api_key, &backups.join("hermes-env.json"))?;
    let updated = apply_hermes_config_yaml(&existing, base_url, openai_base_url, profile, false);
    storage::write_owner_only_atomically(&target, updated.as_bytes())?;
    Ok(target)
}
fn unwire_hermes_native(home: &Path, backups: &Path) -> Result<bool, AgentError> {
    let target = home.join(".hermes/config.yaml");
    let backup_file = backups.join("hermes.json");
    let mut changed = remove_env_value(&home.join(".hermes/.env"), "CLOAK_API_KEY", &backups.join("hermes-env.json"))?;
    if let Ok(raw) = fs::read_to_string(&target) {
        let backup: Option<HermesBackup> = fs::read(&backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let (mut cfg, removed_prov) = yaml_remove_child_block(&raw, "providers", "cloak");
        let (c2, removed_mcp) = yaml_remove_child_block(&cfg, "mcp_servers", "cloak");
        cfg = c2;
        if removed_prov || removed_mcp {
            changed = true;
            let restore = |c: String, sec: &str, k: &str, prev: Option<&String>| match prev {
                Some(v) => yaml_upsert_kv(&c, sec, k, &yaml_quote(v)),
                None => yaml_remove_kv(&c, sec, k),
            };
            cfg = restore(cfg, "model", "provider", backup.as_ref().and_then(|b| b.model_provider.as_ref()));
            cfg = restore(cfg, "model", "default", backup.as_ref().and_then(|b| b.model_default.as_ref()));
            cfg = restore(cfg, "model", "base_url", backup.as_ref().and_then(|b| b.model_base_url.as_ref()));
            cfg = restore(cfg, "prompt_caching", "cache_ttl", backup.as_ref().and_then(|b| b.cache_ttl.as_ref()));
            cfg = match backup.as_ref().and_then(|b| b.vision_provider.as_ref()) {
                Some(v) => yaml_upsert_nested_kv(&cfg, "auxiliary", "vision", "provider", &yaml_quote(v)),
                None => yaml_remove_nested_kv(&cfg, "auxiliary", "vision", "provider"),
            };
            if cfg.trim().is_empty() && backup.as_ref().is_some_and(|b| !b.existed) { let _ = fs::remove_file(&target); }
            else { storage::write_owner_only_atomically(&target, cfg.as_bytes())?; }
        }
        let _ = fs::remove_file(&backup_file);
    }
    Ok(changed)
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
        let cline = mk_tool("cline", "Cline", "/home/dev/.cargo/bin/cline");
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
        AgentAutoWirer::wire_with_shell(&cline, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap();
        let both = fs::read_to_string(&fish_conf).unwrap();
        assert!(both.contains("# >>> cloak-managed:aider >>>") && both.contains("# >>> cloak-managed:cline >>>"));
        assert!(AgentAutoWirer::unwire("aider", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("aider", base_url, openai_url, home));
        assert!(AgentAutoWirer::is_wired("cline", base_url, openai_url, home));
        let after_aider = fs::read_to_string(&fish_conf).unwrap();
        assert!(!after_aider.contains("cloak-managed:aider") && after_aider.contains("# >>> cloak-managed:cline >>>") && after_aider.contains("set -gx CUSTOM_USER_FLAG 1"));
        assert!(AgentAutoWirer::unwire("cline", home, None).unwrap());
        assert!(!AgentAutoWirer::unwire("cline", home, None).unwrap());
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
        for id in ["antigravity", "claude-code", "opencode", "codex", "hermes"] {
            assert!(AgentAutoWirer::supports_native_context_mcp(id));
            let out = AgentAutoWirer::wire_context_mcp(id, id, mcp_url, &api_key, home, None).unwrap();
            assert!(!out.config_path.is_empty());
            assert!(AgentAutoWirer::is_context_mcp_wired(id, mcp_url, home), "{id} mcp wired");
            assert!(AgentAutoWirer::unwire_context_mcp(id, home, None).unwrap(), "{id} mcp unwire");
            assert!(!AgentAutoWirer::is_context_mcp_wired(id, mcp_url, home), "{id} mcp unwired");
        }
    }
    #[test]
    fn hermes_native_yaml_wire_sync_profiles_and_reversible_unwire() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "h".repeat(64)));
        let cfg_path = home.join(".hermes/config.yaml");
        let env_path = home.join(".hermes/.env");
        storage::write_owner_only_atomically(&cfg_path, b"# user comment\nmodel:\n  provider: openrouter\n  default: anthropic/claude-sonnet-4\nproviders:\n  openrouter:\n    base_url: \"https://openrouter.ai/api/v1\"\n").unwrap();
        storage::write_owner_only_atomically(&env_path, b"EXISTING_KEY=keep-me\n").unwrap();
        let detected = LocalToolDetector::detect_installed(home, base_url, openai_url, Some(&[]), true);
        assert!(detected.iter().any(|t| t.id == "hermes"));
        let hermes = mk_tool("hermes", "Hermes", &cfg_path.to_string_lossy());
        let prof = HermesModelProfile::for_route(DoorRoute::Near, Some("Qwen/Qwen3.5-VL-32B"));
        assert!(prof.supports_vision && prof.supports_reasoning);
        let out = AgentAutoWirer::wire_with_options(&hermes, base_url, openai_url, &api_key, home, None, TargetShell::Unix, Some(&prof)).unwrap();
        assert_eq!(out.mode, WiringMode::NativeConfig);
        assert!(AgentAutoWirer::is_wired("hermes", base_url, openai_url, home));
        assert!(AgentAutoWirer::is_context_mcp_wired("hermes", "http://127.0.0.1:8742/v1/context/mcp", home));
        assert_eq!(AgentAutoWirer::wired_api_key("hermes", home).as_deref(), Some(api_key.as_str()));
        let wired_yaml = fs::read_to_string(&cfg_path).unwrap();
        assert!(wired_yaml.contains("# user comment") && wired_yaml.contains("openrouter:") && wired_yaml.contains("cache_ttl: \"off\"") && wired_yaml.contains("session_affinity_header: \"\""));
        assert_eq!(yaml_get_nested_scalar(&wired_yaml, &["auxiliary", "vision", "provider"]).as_deref(), Some("cloak"));
        let work_cfg = home.join(".hermes/profiles/work/config.yaml");
        storage::write_owner_only_atomically(&work_cfg, wired_yaml.as_bytes()).unwrap();
        let next_prof = HermesModelProfile::for_route(DoorRoute::Local, Some("gemma-3-4b"));
        assert_eq!(AgentAutoWirer::sync_hermes_profile("http://127.0.0.1:9001", "http://127.0.0.1:9001/v1", &next_prof, home).unwrap(), 2);
        let synced = fs::read_to_string(&work_cfg).unwrap();
        assert_eq!(yaml_get_nested_scalar(&synced, &["providers", "cloak", "default_model"]).as_deref(), Some("gemma-3-4b"));
        assert!(yaml_get_nested_scalar(&synced, &["auxiliary", "vision", "provider"]).is_none());
        assert_eq!(read_env_value(&env_path, "EXISTING_KEY").as_deref(), Some("keep-me"));
        assert!(AgentAutoWirer::unwire("hermes", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("hermes", "http://127.0.0.1:9001", "http://127.0.0.1:9001/v1", home));
        let restored = fs::read_to_string(&cfg_path).unwrap();
        assert!(restored.contains("openrouter:") && !restored.contains("key_env: \"CLOAK_API_KEY\""));
        assert_eq!(yaml_get_nested_scalar(&restored, &["model", "provider"]).as_deref(), Some("openrouter"));
        assert_eq!(read_env_value(&env_path, "EXISTING_KEY").as_deref(), Some("keep-me"));
        assert!(read_env_value(&env_path, "CLOAK_API_KEY").is_none());
    }
}
