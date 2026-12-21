use std::collections::{BTreeMap, HashSet}; use std::fs; use std::path::{Path, PathBuf}; use serde::{Deserialize, Serialize}; use serde_json::{Map, Value, json};
use thiserror::Error; use crate::local_models_studio::ConnectedAppModelSpec; use crate::provider_catalog::SignedCatalog;
use crate::security_profile::{DoorRoute, SecurityProfile}; use crate::state::CloakConfig; use crate::storage;
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DetectedCodingTool { pub id: String, pub name: String, pub path: String, pub wired: bool, pub wsl: bool }
#[derive(Debug, Clone, Copy)] pub struct ToolSpec { pub id: &'static str, pub name: &'static str, pub binaries: &'static [&'static str],
    pub mac_app_bundles: &'static [&'static str], pub windows_app_rel_paths: &'static [&'static str], pub linux_config_rel_paths: &'static [&'static str],
    pub config_rel_paths: &'static [&'static str], }
pub struct LocalToolDetector;
const fn cli_tool(id: &'static str, name: &'static str, binaries: &'static [&'static str]) -> ToolSpec {
    ToolSpec { id, name, binaries, mac_app_bundles: &[], windows_app_rel_paths: &[], linux_config_rel_paths: &[], config_rel_paths: &[] } }
impl LocalToolDetector {
    pub const KNOWN_SPECS: &'static [ToolSpec] = &[
        cli_tool("claude-code", "Claude Code", &["claude"]),
        ToolSpec {
            id: "claude-desktop",
            name: "Claude Desktop",
            binaries: &[],
            mac_app_bundles: &["/Applications/Claude.app"],
            windows_app_rel_paths: &[r"AppData\Local\AnthropicClaude\Claude.exe"],
            linux_config_rel_paths: &[".config/Claude"],
            config_rel_paths: &["Library/Application Support/Claude", ".config/Claude"],
        },
        ToolSpec {
            id: "antigravity",
            name: "Antigravity",
            binaries: &["agy", "antigravity"],
            mac_app_bundles: &[
                "/Applications/Antigravity.app",
                "/Applications/Antigravity IDE.app",
            ],
            windows_app_rel_paths: &[
                r"AppData\Local\Programs\Antigravity\Antigravity.exe",
                r"AppData\Local\Programs\Antigravity IDE\Antigravity IDE.exe",
            ],
            linux_config_rel_paths: &[".gemini/antigravity", ".config/Antigravity"],
            config_rel_paths: &[".gemini/antigravity"],
        },
        cli_tool("opencode", "OpenCode", &["opencode"]),
        ToolSpec {
            id: "goose",
            name: "Goose",
            binaries: &["goose"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[".config/goose"],
            config_rel_paths: &[],
        },
        ToolSpec {
            id: "grok-build",
            name: "Grok Build",
            binaries: &["grok", "grok-build", "cursor"],
            mac_app_bundles: &["/Applications/Grok Build.app", "/Applications/Cursor.app"],
            windows_app_rel_paths: &[
                r"AppData\Local\Programs\cursor\Cursor.exe",
                r"AppData\Local\Programs\Grok Build\Grok Build.exe",
            ],
            linux_config_rel_paths: &[".config/Cursor", ".config/Windsurf"],
            config_rel_paths: &[],
        },
        ToolSpec {
            id: "codex",
            name: "ChatGPT",
            binaries: &["codex"],
            mac_app_bundles: &["/Applications/ChatGPT.app", "/Applications/Codex.app"],
            windows_app_rel_paths: &[r"AppData\Local\Programs\Codex\Codex.exe"],
            linux_config_rel_paths: &[".codex"],
            config_rel_paths: &[".codex"],
        },
        ToolSpec {
            id: "pi",
            name: "Pi",
            binaries: &["pi"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[".pi/agent"],
            config_rel_paths: &[".pi/agent"],
        },
        ToolSpec {
            id: "omp",
            name: "Oh My Pi",
            binaries: &["omp"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[".omp/agent"],
            config_rel_paths: &[".omp/agent"],
        },
        ToolSpec {
            id: "t3-desktop",
            name: "T3 Desktop",
            binaries: &["t3", "t3code"],
            mac_app_bundles: &["/Applications/T3 Code.app", "/Applications/T3 Desktop.app"],
            windows_app_rel_paths: &[
                r"AppData\Local\Programs\T3 Code\T3 Code.exe",
                r"AppData\Local\Programs\T3 Desktop\T3 Desktop.exe",
            ],
            linux_config_rel_paths: &[".t3", ".config/T3 Code", ".config/t3-code"],
            config_rel_paths: &[".t3", "Library/Application Support/T3 Code"],
        },
        cli_tool("prime-agent", "Prime Agent", &["prime-agent"]),
        cli_tool("fx", "fx (Vercel Labs)", &["fx"]),
        ToolSpec {
            id: "hermes",
            name: "Hermes",
            binaries: &["hermes", "hermes-light"],
            mac_app_bundles: &[
                "/Applications/Hermes.app",
                "/Applications/Hermes Agent.app",
                "/Applications/Hermes Light.app",
            ],
            windows_app_rel_paths: &[
                r"AppData\Local\Programs\Hermes\Hermes.exe",
                r"AppData\Local\Programs\Hermes Agent\Hermes Agent.exe",
                r"AppData\Local\Programs\Hermes Light\Hermes Light.exe",
            ],
            linux_config_rel_paths: &[".hermes", ".config/Hermes"],
            config_rel_paths: &[".hermes"],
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
        ("vscode", ".config/Code"), ("cursor", ".config/Cursor"), ("windsurf", ".config/Windsurf"), ("zed", ".config/Zed"), ("zed", ".config/zed"), ("goose", ".config/goose"),];
    pub fn detect_linux_desktop_configs(home: &Path) -> Vec<(&'static str, PathBuf)> { Self::LINUX_DESKTOP_CONFIG_ROOTS.iter().filter_map(|&(id, rel)| { let p = home.join(rel);
                p.is_dir().then_some((id, p)) }).collect() }
    pub fn linux_search_directories(home: &Path) -> Vec<PathBuf> { let mut candidates = vec![home.join(".local/bin"), home.join(".cargo/bin"), home.join(".npm-global/bin"),
            home.join(".bun/bin"),]; if let Ok(entries) = fs::read_dir(home.join(".nvm/versions/node")) {
            let mut bins: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).filter(|p| p.is_dir()).collect(); bins.sort(); bins.reverse(); candidates.extend(bins); }
        candidates.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin"), PathBuf::from("/snap/bin"), home.join(".local/share/flatpak/exports/bin"),
            PathBuf::from("/var/lib/flatpak/exports/bin"),]); candidates }
    pub fn spec_by_id(id: &str) -> Option<&'static ToolSpec> { Self::KNOWN_SPECS.iter().find(|s| s.id == id) }
    pub fn default_search_directories(home: &Path) -> Vec<PathBuf> { let mut candidates = vec![home.join(".local/bin"), home.join(".npm-global/bin"), home.join(".bun/bin"),
            home.join(".cargo/bin"), home.join(".gemini/antigravity/bin"),];
        #[cfg(windows)] { if let Ok(appdata) = std::env::var("APPDATA") && !appdata.trim().is_empty() { candidates.push(PathBuf::from(appdata).join("npm")); }
            if let Ok(local) = std::env::var("LOCALAPPDATA") && !local.trim().is_empty() { candidates.push(PathBuf::from(&local).join("Programs"));
                candidates.push(PathBuf::from(&local).join("Microsoft/WinGet/Links")); } candidates.push(home.join("scoop/shims")); }
        #[cfg(target_os = "macos")] candidates.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
        #[cfg(target_os = "linux")] candidates.extend(Self::linux_search_directories(home));
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))] candidates.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]);
        if let Some(path_var) = std::env::var_os("PATH") { candidates.extend(std::env::split_paths(&path_var)); } let mut seen = HashSet::new(); candidates.into_iter()
            .filter(|dir| { let key = dir.to_string_lossy().to_string(); !key.is_empty() && seen.insert(key) }).collect() }
    pub fn detect_installed(home: &Path, base_url: &str, openai_base_url: &str, search_dirs: Option<&[PathBuf]>, check_app_bundles: bool,) -> Vec<DetectedCodingTool> { let owned;
        let dirs = match search_dirs { Some(d) => d, None => { owned = Self::default_search_directories(home); &owned } }; Self::KNOWN_SPECS.iter().filter_map(|spec| {
                let path = Self::first_match(spec, dirs, home, check_app_bundles)?; Some(DetectedCodingTool { id: spec.id.into(), name: spec.name.into(), path,
                    wired: AgentAutoWirer::is_wired(spec.id, base_url, openai_base_url, home), wsl: false, }) }).collect() }
    pub fn parse_wsl_probe_output(output: &str) -> Vec<DetectedCodingTool> { let mut seen = HashSet::new(); output.lines().filter_map(|line| {
                let (id, path) = line.trim().split_once('=')?; let path = path.trim(); if path.is_empty() || !seen.insert(id.to_string()) { return None; }
                let spec = Self::spec_by_id(id)?; Some(DetectedCodingTool { id: spec.id.into(), name: spec.name.into(), path: path.into(), wired: false, wsl: true, }) }).collect()
    }
    pub fn detect_wsl_tools() -> Vec<DetectedCodingTool> {
        #[cfg(windows)] { let mut script = String::new(); for spec in Self::KNOWN_SPECS { for bin in spec.binaries { script.push_str(&format!(
                        "p=$(command -v {bin} 2>/dev/null); if [ -n \"$p\" ]; then printf '{id}=%s\\n' \"$p\"; fi; ", id = spec.id)); } }
            let mut cmd = std::process::Command::new("wsl.exe"); cmd.args(["--", "sh", "-lc", &script]);
            { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
            if let Ok(out) = cmd.output() && out.status.success() { return Self::parse_wsl_probe_output(&String::from_utf8_lossy(&out.stdout)); } Vec::new() }
        #[cfg(not(windows))] Vec::new() }
    fn first_match(spec: &ToolSpec, dirs: &[PathBuf], home: &Path, check_app_bundles: bool) -> Option<String> { for dir in dirs { for bin in spec.binaries {
                if let Some(found) = find_executable_in_dir(dir, bin) { return Some(found.to_string_lossy().into_owned()); } } }
        if check_app_bundles {
            #[cfg(target_os = "macos")] for bundle in spec.mac_app_bundles { if Path::new(bundle).exists() { return Some((*bundle).to_string()); } }
            #[cfg(windows)] for rel in spec.windows_app_rel_paths { let candidate = home.join(rel); if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); }
            }
            #[cfg(target_os = "linux")] for rel in spec.linux_config_rel_paths { let candidate = home.join(rel);
                if candidate.exists() { return Some(candidate.to_string_lossy().into_owned()); } } for rel in spec.config_rel_paths { let candidate = home.join(rel);
                if candidate.is_dir() { return Some(candidate.to_string_lossy().into_owned()); } } let _ = home; } None } }
fn find_executable_in_dir(dir: &Path, bin: &str) -> Option<PathBuf> {
    #[cfg(windows)] { [".exe", ".cmd", ".bat", ".ps1", ""].iter().map(|ext| dir.join(format!("{bin}{ext}"))).find(|p| p.is_file()) }
    #[cfg(not(windows))] { use std::os::unix::fs::PermissionsExt; let candidate = dir.join(bin);
        fs::metadata(&candidate).ok().filter(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0).map(|_| candidate) } }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum WiringMode { NativeConfig, EnvProfile }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub enum TargetShell { Unix, Fish, Windows }
impl TargetShell {
    pub const fn current() -> Self {
        #[cfg(windows)] { Self::Windows }
        #[cfg(not(windows))] { Self::Unix } } }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct WireOutcome { pub tool_id: String, pub tool_name: String,
    pub mode: WiringMode, pub config_path: String, pub summary: String, pub launch_hint: Option<String>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextMcpWireOutcome {
    pub tool_id: String,
    pub tool_name: String,
    pub config_path: String,
    pub summary: String,
}

fn default_subagent_target_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentDelegationConfig {
    pub enabled: bool,
    pub max_concurrent_threads_per_session: Option<u32>,
    pub default_subagent_model: Option<String>,
    pub default_subagent_reasoning_effort: Option<String>,
    pub interrupt_message: bool,
    #[serde(default = "default_subagent_target_true")]
    pub apply_codex: bool,
    #[serde(default)]
    pub apply_claude_code: bool,
    #[serde(default)]
    pub apply_pi: bool,
}

impl Default for SubagentDelegationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_concurrent_threads_per_session: Some(4),
            default_subagent_model: Some("cloak-local".into()),
            default_subagent_reasoning_effort: Some("medium".into()),
            interrupt_message: true,
            apply_codex: true,
            apply_claude_code: false,
            apply_pi: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentDelegationStatus {
    pub codex_path: String,
    pub codex_configured: bool,
    pub codex_backup_exists: bool,
    pub claude_path: String,
    pub claude_configured: bool,
    pub claude_subagent_model: Option<String>,
    pub claude_backup_exists: bool,
    pub pi_path: String,
    pub pi_configured: bool,
    pub pi_cloak_wired: bool,
    pub pi_worker_model: Option<String>,
    pub pi_backup_exists: bool,
    pub config: SubagentDelegationConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentDelegationOutcome {
    pub updated_paths: Vec<String>,
    pub summary: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum HarnessLaunchMode { CliTerminal, GuiFolder, CustomCommand }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct HarnessLaunchPlan {
    pub tool_id: String, pub tool_name: String, pub mode: HarnessLaunchMode, pub command: String, pub args: Vec<String>,
    pub cwd: String, pub env: BTreeMap<String, String>, pub clipboard_prompt: Option<String>, pub shell_command: String,
}
/// Builds a safe, wallet-key-free launch plan handing an isolated Taskmarket workspace to ANY coding harness.
pub fn build_harness_launch_plan(
    tool: &DetectedCodingTool, workspace_path: &Path, prompt_seed: &str, task_id: &str, door_port: u16, custom_template: Option<&str>,
) -> HarnessLaunchPlan {
    let ws = workspace_path.to_string_lossy().into_owned();
    let door_url = format!("http://127.0.0.1:{door_port}");
    let mut env = BTreeMap::from([
        ("CLOAK_TASK_ID".into(), task_id.to_string()),
        ("CLOAK_DOOR_PORT".into(), door_port.to_string()),
        ("CLOAK_DOOR_URL".into(), door_url.clone()),
        ("CLOAK_WORKSPACE".into(), ws.clone()),
    ]);
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    if let Some(tpl) = custom_template.map(str::trim).filter(|s| !s.is_empty()) {
        let rendered = tpl.replace("{workspace}", &ws).replace("{brief}", &workspace_path.join("TASK_BRIEF.md").to_string_lossy())
            .replace("{task_id}", task_id).replace("{prompt}", prompt_seed);
        return HarnessLaunchPlan {
            tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: HarnessLaunchMode::CustomCommand,
            command: "sh".into(), args: vec!["-lc".into(), rendered.clone()], cwd: ws, env, clipboard_prompt: Some(prompt_seed.into()), shell_command: rendered,
        };
    }
    let bin = if tool.path.trim().is_empty() { tool.id.as_str() } else { tool.path.as_str() };
    let is_gui = bin.ends_with(".app")
        || bin.to_ascii_lowercase().ends_with(".exe")
            && matches!(
                tool.id.as_str(),
                "grok-build" | "antigravity" | "zed" | "claude-desktop" | "t3-desktop"
            );
    if is_gui {
        let cmd = if cfg!(target_os = "macos") { "open".into() } else { bin.to_string() };
        let args = if cfg!(target_os = "macos") { vec!["-a".into(), bin.to_string(), ws.clone()] } else { vec![ws.clone()] };
        let shell_command = if cfg!(target_os = "macos") { format!("open -a {} {}", quote(bin), quote(&ws)) } else { format!("{} {}", quote(bin), quote(&ws)) };
        return HarnessLaunchPlan {
            tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: HarnessLaunchMode::GuiFolder,
            command: cmd, args, cwd: ws, env, clipboard_prompt: Some(prompt_seed.into()), shell_command,
        };
    }
    let (cmd, args): (&str, Vec<String>) = match tool.id.as_str() {
        "claude-code" => (bin, vec!["--add-dir".into(), ws.clone(), prompt_seed.into()]),
        "codex" => (bin, vec!["-C".into(), ws.clone(), "-c".into(), "model_provider=cloak".into(), prompt_seed.into()]),
        "opencode" => (bin, vec![ws.clone()]),
        "goose" => (bin, vec!["session".into()]),
        "pi" => (bin, vec!["--provider".into(), "cloak".into(), "--model".into(), "cloak".into()]),
        "omp" => (bin, vec!["--provider".into(), "cloak".into(), "--model".into(), "cloak".into()]),
        "prime-agent" => (bin, vec!["--provider".into(), "cloak".into(), "--model".into(), "cloak".into()]),
        "fx" => (bin, vec!["--provider".into(), "cloak".into()]),
        "hermes" => (bin, vec!["chat".into(), "-q".into(), prompt_seed.into()]),
        "aider" => (bin, vec!["--model".into(), "openai/cloak".into(), "--message".into(), prompt_seed.into()]),
        "cline" => (bin, vec![ws.clone()]),
        "continue" => (bin, vec![ws.clone()]),
        _ => (bin, vec![ws.clone()]),
    };
    env.insert("CLOAK_ENV_PROFILE".into(), format!("~/.cloak/agents/{}.env", tool.id));
    let mut parts = vec![format!("cd {}", quote(&ws)), format!("CLOAK_TASK_ID={}", quote(task_id))];
    let mut cmd_parts = vec![quote(cmd)];
    cmd_parts.extend(args.iter().map(|a| quote(a)));
    parts.push(cmd_parts.join(" "));
    let shell_command = format!("{} && {} {}", parts[0], parts[1], parts[2]);
    HarnessLaunchPlan {
        tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: HarnessLaunchMode::CliTerminal,
        command: cmd.into(), args, cwd: ws, env, clipboard_prompt: Some(prompt_seed.into()), shell_command,
    }
}
#[derive(Debug, Error)] pub enum AgentError { #[error("Cloak couldn't change that app's settings file. Close the app, then try again.")] Io(#[from] std::io::Error),
    #[error("That app's settings file couldn't be read. Fix or remove it, then try again.")] Json(#[from] serde_json::Error), #[error("{0}")] Policy(String), }
#[derive(Debug, Serialize, Deserialize)] struct JsonBackup { existed: bool, previous_values: BTreeMap<String, Option<String>> }
#[derive(Debug, Serialize, Deserialize)] struct TextBackup { existed: bool, previous_content: Option<String> }
const GENERATED_HEADER: &str = "# Generated by Regents Cloak (127.0.0.1 local privacy gateway)"; const AGENT_EXTS: &[&str] = &["env", "fish", "ps1", "cmd"];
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
            DoorRoute::BoundlessKey => Some("boundless_key"),
            DoorRoute::Engy => Some("engy"), DoorRoute::DeepInfra => Some("deepinfra"),
            DoorRoute::AkashMl => Some("akashml"),
            DoorRoute::Malibu => Some("malibu"),
            DoorRoute::Gray => Some("gray"),
            DoorRoute::Antseed => Some("antseed"),
            DoorRoute::Chutes => Some("chutes"),
            DoorRoute::Blackthorn => Some("blackthorn"),
            _ => None,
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
impl AgentAutoWirer { const MANAGED_START: &'static str = "# >>> cloak-managed >>>"; const MANAGED_END: &'static str = "# <<< cloak-managed <<<";
    pub const CONTEXT_MCP_SERVER_NAME: &'static str = "cloak-context"; const MCP_MANAGED_START: &'static str = "# >>> cloak-context-mcp >>>";
    const MCP_MANAGED_END: &'static str = "# <<< cloak-context-mcp <<<";
    pub fn is_wired(tool_id: &str, base_url: &str, openai_base_url: &str, home: &Path) -> bool { match tool_id {
            "claude-code" => json_str_at(&home.join(".claude/settings.json"), &["env", "ANTHROPIC_BASE_URL"]).as_deref() == Some(base_url),
            "opencode" => json_str_at(&home.join(".config/opencode/opencode.json"), &["provider", "cloak", "options", "baseURL"]).as_deref() == Some(openai_base_url),
            "pi" => json_str_at(&home.join(".pi/agent/models.json"), &["providers", "cloak", "baseUrl"]).as_deref() == Some(openai_base_url),
            "omp" => fs::read_to_string(home.join(".omp/agent/models.yml"))
                .is_ok_and(|t| t.contains(Self::MANAGED_START) && t.contains(openai_base_url)),
            "claude-desktop" => {
                let matches_url = |t: &str| t.contains(openai_base_url) || t.contains(base_url);
                AGENT_EXTS.iter().any(|ext| {
                    fs::read_to_string(home.join(format!(".cloak/agents/claude-desktop.{ext}")))
                        .is_ok_and(|t| matches_url(&t))
                }) || Self::is_context_mcp_wired(
                    "claude-desktop",
                    &format!("{}/v1/context/mcp", base_url.trim_end_matches('/')),
                    home,
                )
            }
            "prime-agent" => json_str_at(&home.join(".prime/agent/models.json"), &["providers", "cloak", "baseUrl"]).as_deref() == Some(openai_base_url),
            "fx" => json_str_at(&home.join(".fx/settings.json"), &["providers", "cloak", "base_url"]).as_deref() == Some(openai_base_url),
            "goose" => fs::read_to_string(goose_config_path(home, TargetShell::current())).is_ok_and(|t| t.contains(Self::MANAGED_START) && t.contains(base_url)),
            "codex" => fs::read_to_string(home.join(".codex/config.toml")).is_ok_and(|t| t.contains(Self::MANAGED_START) && t.contains(openai_base_url)),
            "hermes" => crate::hermes::is_hermes_wired(base_url, openai_base_url, home), _ => { let matches_url = |t: &str| t.contains(openai_base_url) || t.contains(base_url);
                AGENT_EXTS.iter().any(|ext| { fs::read_to_string(home.join(format!(".cloak/agents/{tool_id}.{ext}"))).is_ok_and(|t| matches_url(&t))
                }) || fs::read_to_string(Self::fish_conf_path(home)).is_ok_and(|t| t.contains(&fish_block_start(tool_id)) && matches_url(&t)) } } }
    pub fn wired_api_key(tool_id: &str, home: &Path) -> Option<String> { let non_empty = |o: Option<String>| o.filter(|s| !s.is_empty()); match tool_id {
            "claude-code" => non_empty(json_str_at(&home.join(".claude/settings.json"), &["env", "ANTHROPIC_API_KEY"])),
            "opencode" => non_empty(json_str_at(&home.join(".config/opencode/opencode.json"), &["provider", "cloak", "options", "apiKey"])),
            "pi" => non_empty(json_str_at(&home.join(".pi/agent/models.json"), &["providers", "cloak", "apiKey"])),
            "omp" => extract_omp_api_key(&home.join(".omp/agent/models.yml")),
            "prime-agent" => non_empty(json_str_at(&home.join(".prime/agent/models.json"), &["providers", "cloak", "apiKey"])),
            "goose" => fs::read_to_string(goose_config_path(home, TargetShell::current())).ok()?.lines().find_map(|line| {
                let rest = line.trim().strip_prefix("OPENAI_API_KEY:")?.trim().trim_matches(['"', '\'']); (!rest.is_empty()).then(|| rest.to_string()) }),
            "hermes" => crate::hermes::wired_hermes_api_key(home).or_else(|| {
                AGENT_EXTS.iter().find_map(|ext| extract_api_key_from_env_text(&fs::read_to_string(home.join(format!(".cloak/agents/hermes.{ext}"))).ok()?)) }),
            _ => AGENT_EXTS.iter().find_map(|ext| { let text = fs::read_to_string(home.join(format!(".cloak/agents/{tool_id}.{ext}"))).ok()?; extract_api_key_from_env_text(&text)
            }), } }
    pub fn wire(tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path, backup_dir: Option<&Path>,) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, TargetShell::current(), None, None) }
    pub fn wire_with_shell(tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path, backup_dir: Option<&Path>, shell: TargetShell,
    ) -> Result<WireOutcome, AgentError> { Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, None, None) }
    #[allow(clippy::too_many_arguments)] pub fn wire_with_model_spec(tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path,
        backup_dir: Option<&Path>, shell: TargetShell, model_spec: Option<&ConnectedAppModelSpec>,) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, model_spec, None) }
    #[allow(clippy::too_many_arguments)] pub fn wire_with_options(tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path,
        backup_dir: Option<&Path>, shell: TargetShell, prime_model: Option<&PrimeModelProfile>,) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, None, prime_model) }
    #[allow(clippy::too_many_arguments)] pub fn wire_with_all_options(tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path,
        backup_dir: Option<&Path>, shell: TargetShell, model_spec: Option<&ConnectedAppModelSpec>, prime_model: Option<&PrimeModelProfile>,) -> Result<WireOutcome, AgentError> {
        let default_backups = home.join(".cloak/agent-backups"); let backups = backup_dir.unwrap_or(&default_backups); storage::make_owner_only_dir(backups)?;
        let native = |path: &Path, summary: String, hint: String| WireOutcome { tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: WiringMode::NativeConfig,
            config_path: path.to_string_lossy().into_owned(), summary, launch_hint: Some(hint), }; match tool.id.as_str() { "claude-code" => {
                let target = home.join(".claude/settings.json"); merge_claude_code_settings(&target, base_url, api_key, &backups.join("claude-code.json"))?; Ok(native(&target,
                    "Set ~/.claude/settings.json to send Claude Code through Cloak, with nonessential telemetry off.".into(),
                    "Run `claude` in any terminal. Requests now go through Cloak.".into(),)) } "opencode" => { let target = home.join(".config/opencode/opencode.json");
                merge_provider_entry(&target, "provider",
                    json!({ "npm": "@ai-sdk/openai-compatible", "name": "Cloak", "options": { "baseURL": openai_base_url, "apiKey": api_key } }), &backups.join("opencode.json"),)?;
                Ok(native(&target, "Added the `cloak` provider to ~/.config/opencode/opencode.json.".into(), "Open OpenCode and select the Cloak provider.".into(),)) } "goose" => {
                let target = goose_config_path(home, shell); let block = format!(
                    "{}\nGOOSE_PROVIDER: openai\nOPENAI_HOST: \"{base_url}\"\nOPENAI_BASE_PATH: \"v1/chat/completions\"\nOPENAI_API_KEY: \"{api_key}\"\n{}",
                    Self::MANAGED_START, Self::MANAGED_END); merge_managed_block(&target, &block, &backups.join("goose.json"))?; Ok(native(&target,
                    format!("Added Cloak's OpenAI settings to {}.", target.display()), "Run `goose session`. Requests now go through Cloak.".into(),)) } "codex" => {
                let target = home.join(".codex/config.toml"); let env_path = write_env_profiles(&tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("CLOAK_CODEX_API_KEY", api_key)], home, shell,)?; let block = format!(
                    "{}\n[model_providers.cloak]\nname = \"Cloak\"\nbase_url = \"{openai_base_url}\"\nenv_key = \"CLOAK_CODEX_API_KEY\"\nwire_api = \"responses\"\n{}",
                    Self::MANAGED_START, Self::MANAGED_END); merge_managed_block(&target, &block, &backups.join("codex.json"))?; let hint = match shell {
                    TargetShell::Unix => "Run `source ~/.cloak/agents/codex.env && codex -c model_provider=cloak`.",
                    TargetShell::Fish => "Open a new Fish shell (loads ~/.config/fish/conf.d/regents-cloak.fish) or run `source ~/.cloak/agents/codex.fish; and codex -c model_provider=cloak`.",
                    TargetShell::Windows => "Run `. \"$HOME\\.cloak\\agents\\codex.ps1\"; codex -c model_provider=cloak` in PowerShell.", }; Ok(native(&target,
                    format!(
                        "Added `[model_providers.cloak]` to {} and saved a Cloak profile to {}.",
                        target.display(),
                        env_path.display()
                    ),
                    hint.into(),
                ))
            }
            "pi" => {
                let target = home.join(".pi/agent/models.json");
                let model_entry = connected_app_model_json(model_spec);
                merge_provider_entry(
                    &target,
                    "providers",
                    json!({
                        "name": "Regents Cloak",
                        "baseUrl": openai_base_url,
                        "api": "openai-completions",
                        "apiKey": api_key,
                        "models": [model_entry],
                    }),
                    &backups.join("pi.json"),
                )?;
                Ok(native(
                    &target,
                    "Added the `cloak` provider to ~/.pi/agent/models.json (owner-only).".into(),
                    "Run `pi --provider cloak --model cloak` (or select Cloak in `/model`). Requests now go through Cloak.".into(),
                ))
            }
            "omp" => {
                let target = home.join(".omp/agent/models.yml");
                let model_id = model_spec.map(|s| s.model_id.as_str()).unwrap_or("cloak");
                let model_name = model_spec
                    .map(|s| format!("{} (Cloak)", s.display_name))
                    .unwrap_or_else(|| "Cloak (Active Rail)".into());
                let block = [
                    format!("  {}", Self::MANAGED_START),
                    "  cloak:".to_string(),
                    format!("    baseUrl: \"{}\"", yaml_escape_dq(openai_base_url)),
                    "    api: openai-completions".to_string(),
                    format!("    apiKey: \"{}\"", yaml_escape_dq(api_key)),
                    "    models:".to_string(),
                    format!("      - id: \"{}\"", yaml_escape_dq(model_id)),
                    format!("        name: \"{}\"", yaml_escape_dq(&model_name)),
                    format!("  {}", Self::MANAGED_END),
                ]
                .join("\n");
                upsert_yaml_mcp_mapping(
                    &target,
                    "providers",
                    "cloak",
                    Self::MANAGED_START,
                    Self::MANAGED_END,
                    &block,
                    &backups.join("omp.json"),
                )?;
                Ok(native(
                    &target,
                    "Added the `cloak` provider to ~/.omp/agent/models.yml (owner-only).".into(),
                    "Run `omp --provider cloak --model cloak` (or select Cloak in `/model`). Requests now go through Cloak.".into(),
                ))
            }
            "claude-desktop" => {
                let env_path = write_env_profiles(
                    "claude-desktop",
                    &[
                        ("ANTHROPIC_BASE_URL", base_url),
                        ("ANTHROPIC_API_KEY", api_key),
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                let mcp_url = format!("{}/v1/context/mcp", base_url.trim_end_matches('/'));
                let mcp_out = Self::wire_context_mcp(
                    "claude-desktop",
                    &tool.name,
                    &mcp_url,
                    api_key,
                    home,
                    Some(backups),
                )?;
                let code_target = home.join(".claude/settings.json");
                let mut code_note = String::new();
                if !Self::is_wired("claude-code", base_url, openai_base_url, home) {
                    merge_claude_code_settings(
                        &code_target,
                        base_url,
                        api_key,
                        &backups.join("claude-desktop-code.json"),
                    )?;
                    code_note = " and wired Claude Desktop's Code tab (~/.claude/settings.json)".into();
                }
                Ok(native(
                    Path::new(&mcp_out.config_path),
                    format!(
                        "Wired Claude Desktop MCP ({}){code_note}, with credentials in {}.",
                        mcp_out.config_path,
                        env_path.display()
                    ),
                    "Restart Claude Desktop. Its Code tab and Cloak MCP tools now route through Cloak.".into(),
                ))
            }
            "t3-desktop" => {
                let env_path = write_env_profiles(
                    "t3-desktop",
                    &[
                        ("ANTHROPIC_BASE_URL", base_url),
                        ("ANTHROPIC_AUTH_TOKEN", api_key),
                        ("ANTHROPIC_API_KEY", api_key),
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                        ("CLOAK_CODEX_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(),
                    summary: format!(
                        "Saved owner-only Cloak profile for T3 Desktop to {}.",
                        env_path.display()
                    ),
                    launch_hint: Some(format!(
                        "T3 Desktop uses Claude Code & Codex drivers (wire them too) or load {} in T3 Settings → Providers.",
                        env_path.display()
                    )),
                })
            }
            "prime-agent" => {
                let target = home.join(".prime/agent/models.json");
                let provider = if let Some(prof) = prime_model { prof.to_provider_json(openai_base_url, api_key) }
                    else if let Some(spec) = model_spec { json!({ "name": "Regents Cloak", "baseUrl": openai_base_url, "api": "openai-completions", "apiKey": api_key, "models": [connected_app_model_json(Some(spec))] }) }
                    else { PrimeModelProfile::conservative_fallback().to_provider_json(openai_base_url, api_key) };
                merge_provider_entry(&target, "providers", provider, &backups.join("prime-agent.json"))?; Ok(native(&target, "Added the `cloak` provider to ~/.prime/agent/models.json (owner-only).".into(),
                    "Run `prime-agent --provider cloak --model cloak`. Requests now go through Cloak.".into(),)) } "fx" => { let target = home.join(".fx/settings.json");
                let env_path = write_env_profiles(&tool.id, &[("CLOAK_FX_API_KEY", api_key), ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], home, shell,)?;
                let (ctx, max_out, tools) = model_spec.map(|s| (s.context_window, s.max_output_tokens, s.supports_tool_use)).unwrap_or((128_000, 8_192, true));
                merge_provider_entry(&target, "providers", json!({ "protocol": "openai-chat-completions", "base_url": openai_base_url,
                        "auth": { "type": "bearer", "env": "CLOAK_FX_API_KEY" }, "fetch_models": false,
                        "model_defaults": { "context_window": ctx, "max_output_tokens": max_out, "supports_tool_use": tools } }), &backups.join("fx.json"),)?; Ok(native(&target,
                    format!("Added the `cloak` provider to {} and saved a Cloak profile to {}.", target.display(), env_path.display()),
                    shell_source_cmd(shell, "fx", "fx --provider cloak"),)) } "zed" => { let env_path = write_env_profiles(&tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key)], home, shell,)?;
                Ok(WireOutcome { tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: WiringMode::EnvProfile, config_path: env_path.to_string_lossy().into_owned(),
                    summary: format!("Saved owner-only Cloak profile to {}.", env_path.display()),
                    launch_hint: Some(format!("In Zed Settings → Agent Panel → OpenAI Compatible, set api_url to {openai_base_url} (or load {}).", env_path.display())), }) }
            "antigravity" => { let env_path = write_env_profiles(&tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key)], home, shell,)?;
                let lower = tool.path.to_ascii_lowercase();
                let is_gui = tool.path.ends_with(".app") || lower.ends_with("antigravity.exe") || lower.ends_with("antigravity ide.exe") || tool.path.contains(".gemini/antigravity");
                let hint = if is_gui { format!("In Antigravity Settings → Custom Provider / MCP, use {openai_base_url} and your Cloak API key (or load {}).", env_path.display())
                } else { shell_source_cmd(shell, "antigravity", "agy") }; Ok(WireOutcome { tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(), summary: format!("Saved owner-only Cloak credentials to {}.", env_path.display()),
                    launch_hint: Some(hint), }) } "grok-build" => { let env_path = write_env_profiles(&tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("XAI_API_BASE", openai_base_url), ("XAI_API_KEY", api_key)], home, shell,)?;
                let lower = tool.path.to_ascii_lowercase(); let is_gui = tool.path.ends_with(".app") || lower.ends_with("cursor.exe") || lower.ends_with("grok build.exe")
                    || tool.path.contains(".config/Cursor") || tool.path.contains(".config/Windsurf"); let hint = if is_gui {
                    format!("In Grok Build Settings → Models → Override OpenAI Base URL, paste {openai_base_url} and your Cloak API key (or load {}).", env_path.display())
                } else { shell_source_cmd(shell, "grok-build", "grok") }; Ok(WireOutcome { tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(), summary: format!("Saved owner-only Cloak credentials to {}.", env_path.display()),
                    launch_hint: Some(hint), }) } "hermes" => { let mcp_url = format!("{}/v1/context/mcp", base_url.trim_end_matches('/')); let out = crate::hermes::wire_hermes(
                    &crate::hermes::HermesWireOptions::default(), base_url, openai_base_url, &mcp_url, api_key, home, Some(backups), shell, model_spec,)?; Ok(out.wire) } id => {
                let (vars, cmd, extra): (Vec<(&str, &str)>, &str, Option<String>) = match id {
                    "aider" => (vec![("OPENAI_API_BASE", openai_base_url), ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "aider --model openai/cloak", None),
                    "cline" => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key), ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key)], "cline", Some(format!("(or set OpenAI-Compatible Base URL to {openai_base_url})"))),
                    "continue" => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "cn", Some(format!("(or set apiBase: {openai_base_url} in ~/.continue/config.yaml)"))),
                    _ => (vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)], "", None), }; let env_path = write_env_profiles(&tool.id, &vars, home, shell)?;
                let base_hint = shell_source_cmd(shell, &tool.id, cmd); Ok(WireOutcome { tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().into_owned(), summary: format!("Saved owner-only Cloak profile to {}.", env_path.display()),
                    launch_hint: Some(match extra { Some(note) => format!("{base_hint} {note}"), None => base_hint, }), }) } } }
    pub fn sync_prime_agent_profile(openai_base_url: &str, profile: &PrimeModelProfile, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> {
        if !Self::is_wired("prime-agent", "", openai_base_url, home) { return Ok(false); }
        let Some(api_key) = Self::wired_api_key("prime-agent", home) else { return Ok(false); };
        let target = home.join(".prime/agent/models.json"); let next = profile.to_provider_json(openai_base_url, &api_key);
        if read_json_object(&target).and_then(|r| r.get("providers")?.get("cloak").cloned()).as_ref() == Some(&next) { return Ok(false); }
        let default_backups = home.join(".cloak/agent-backups"); let backups = backup_dir.unwrap_or(&default_backups); storage::make_owner_only_dir(backups)?;
        merge_provider_entry(&target, "providers", next, &backups.join("prime-agent.json"))?; Ok(true) }
    pub fn unwire(tool_id: &str, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> { let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups); let mut changed = match tool_id {
            "claude-code" => restore_claude_code_settings(&home.join(".claude/settings.json"), &backups.join("claude-code.json"))?,
            "opencode" => restore_provider_entry(&home.join(".config/opencode/opencode.json"), "provider", "cloak", &backups.join("opencode.json"))?,
            "goose" => remove_managed_block(&goose_config_path(home, TargetShell::current()), &backups.join("goose.json"))?,
            "codex" => remove_managed_block(&home.join(".codex/config.toml"), &backups.join("codex.json"))? | remove_env_profiles("codex", home),
            "pi" => restore_provider_entry(&home.join(".pi/agent/models.json"), "providers", "cloak", &backups.join("pi.json"))?,
            "omp" => remove_yaml_mcp_mapping(
                &home.join(".omp/agent/models.yml"),
                "providers",
                "cloak",
                Self::MANAGED_START,
                Self::MANAGED_END,
                &backups.join("omp.json"),
            )?,
            "claude-desktop" => {
                let code_backup = backups.join("claude-desktop-code.json");
                let mut did = remove_env_profiles("claude-desktop", home);
                if code_backup.exists() {
                    did |= restore_claude_code_settings(&home.join(".claude/settings.json"), &code_backup)?;
                    let _ = fs::remove_file(&code_backup);
                }
                did
            }
            "prime-agent" => restore_provider_entry(&home.join(".prime/agent/models.json"), "providers", "cloak", &backups.join("prime-agent.json"))?,
            "fx" => restore_provider_entry(&home.join(".fx/settings.json"), "providers", "cloak", &backups.join("fx.json"))? | remove_env_profiles("fx", home),
            "hermes" => crate::hermes::unwire_hermes(None, home, Some(backups))?, _ => remove_env_profiles(tool_id, home), };
        if Self::unwire_context_mcp(tool_id, home, Some(backups)).unwrap_or(false) { changed = true; } Ok(changed) }
    pub fn supports_native_context_mcp(tool_id: &str) -> bool {
        matches!(
            tool_id,
            "claude-code"
                | "claude-desktop"
                | "antigravity"
                | "opencode"
                | "codex"
                | "hermes"
                | "grok-build"
                | "goose"
                | "zed"
                | "cline"
                | "continue"
                | "pi"
                | "omp"
                | "prime-agent"
        )
    }
    pub fn is_context_mcp_wired(tool_id: &str, context_mcp_url: &str, home: &Path) -> bool {
        let srv = Self::CONTEXT_MCP_SERVER_NAME;
        match tool_id {
            "claude-code" => {
                json_str_at(&home.join(".claude.json"), &["mcpServers", srv, "url"]).as_deref()
                    == Some(context_mcp_url)
            }
            "claude-desktop" => read_json_object(&claude_desktop_config_path(home))
                .and_then(|r| r.get("mcpServers")?.get(srv)?.get("args")?.as_array().cloned())
                .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(context_mcp_url))),
            "omp" => {
                json_str_at(&home.join(".omp/agent/mcp.json"), &["mcpServers", srv, "url"]).as_deref()
                    == Some(context_mcp_url)
            }
            "antigravity" => json_str_at(&home.join(".gemini/config/mcp_config.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "opencode" => json_str_at(&home.join(".config/opencode/opencode.json"), &["mcp", srv, "url"]).as_deref() == Some(context_mcp_url),
            "codex" => fs::read_to_string(home.join(".codex/config.toml")).is_ok_and(|t| t.contains(Self::MCP_MANAGED_START) && t.contains(context_mcp_url)),
            "hermes" => crate::hermes::is_hermes_context_mcp_wired(context_mcp_url, home),
            "grok-build" => json_str_at(&home.join(".cursor/mcp.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "cline" => json_str_at(&home.join(".cline/mcp_settings.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "pi" => json_str_at(&home.join(".pi/agent/mcp.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "prime-agent" => json_str_at(&home.join(".prime/agent/mcp.json"), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url),
            "zed" => read_json_object(&home.join(".config/zed/settings.json")).and_then(|r| r.get("context_servers")?.get(srv)?.get("command")?.get("args")?.as_array().cloned()).is_some_and(|a| a.iter().any(|v| v.as_str() == Some(context_mcp_url))),
            "goose" => fs::read_to_string(goose_config_path(home, TargetShell::current())).is_ok_and(|t| t.contains(Self::MCP_MANAGED_START) && t.contains(context_mcp_url)),
            "continue" => fs::read_to_string(home.join(".continue/config.yaml")).is_ok_and(|t| t.contains(Self::MCP_MANAGED_START) && t.contains(context_mcp_url)),
            _ => json_str_at(&home.join(format!(".cloak/agents/{tool_id}-mcp.json")), &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url), } }
    pub fn wire_context_mcp(tool_id: &str, tool_name: &str, context_mcp_url: &str, api_key: &str, home: &Path, backup_dir: Option<&Path>,
    ) -> Result<ContextMcpWireOutcome, AgentError> { let default_backups = home.join(".cloak/agent-backups"); let backups = backup_dir.unwrap_or(&default_backups);
        storage::make_owner_only_dir(backups)?; let srv = Self::CONTEXT_MCP_SERVER_NAME; let bearer = format!("Bearer {api_key}");
        let make = |target: &Path, summary: String| ContextMcpWireOutcome { tool_id: tool_id.into(), tool_name: tool_name.into(),
            config_path: target.to_string_lossy().into_owned(), summary, };
        let http_entry = json!({"type": "http", "url": context_mcp_url, "headers": {"Authorization": bearer}});
        match tool_id {
            "claude-code" => { let target = home.join(".claude.json");
                merge_named_entry(&target, "mcpServers", srv, http_entry, &backups.join("claude-code-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.claude.json (0600)."))) }
            "claude-desktop" => {
                let target = claude_desktop_config_path(home);
                let cloak_cmd = cloak_bridge_executable();
                merge_named_entry(
                    &target,
                    "mcpServers",
                    srv,
                    json!({
                        "command": cloak_cmd,
                        "args": ["mcp-bridge", "--app", "claude-desktop", "--url", context_mcp_url]
                    }),
                    &backups.join("claude-desktop-mcp.json"),
                )?;
                Ok(make(
                    &target,
                    format!(
                        "Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to {}.",
                        target.display()
                    ),
                ))
            }
            "omp" => {
                let target = home.join(".omp/agent/mcp.json");
                merge_named_entry(&target, "mcpServers", srv, http_entry, &backups.join("omp-mcp.json"))?;
                Ok(make(
                    &target,
                    format!("Added `{srv}` Streamable HTTP MCP server to ~/.omp/agent/mcp.json (0600)."),
                ))
            }
            "antigravity" => { let target = home.join(".gemini/config/mcp_config.json");
                merge_named_entry(&target, "mcpServers", srv, json!({"url": context_mcp_url, "headers": {"Authorization": bearer}}), &backups.join("antigravity-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.gemini/config/mcp_config.json (0600)."))) }
            "opencode" => { let target = home.join(".config/opencode/opencode.json");
                merge_named_entry(&target, "mcp", srv, json!({"type": "remote", "url": context_mcp_url, "headers": {"Authorization": bearer}, "enabled": true}), &backups.join("opencode-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` remote MCP server to ~/.config/opencode/opencode.json (0600)."))) }
            "codex" => { let target = home.join(".codex/config.toml"); let block = format!(
                    "{}\n[mcp_servers.cloak_context]\nurl = \"{context_mcp_url}\"\nbearer_token_env_var = \"CLOAK_CODEX_API_KEY\"\n{}",
                    Self::MCP_MANAGED_START, Self::MCP_MANAGED_END);
                merge_managed_block_with_markers(&target, Self::MCP_MANAGED_START, Self::MCP_MANAGED_END, &block, &backups.join("codex-mcp.json"))?;
                Ok(make(&target, "Added `[mcp_servers.cloak_context]` to ~/.codex/config.toml (uses CLOAK_CODEX_API_KEY).".into())) }
            "hermes" => crate::hermes::wire_hermes_context_mcp(None, context_mcp_url, api_key, home, Some(backups)),
            "grok-build" => { let target = home.join(".cursor/mcp.json");
                merge_named_entry(&target, "mcpServers", srv, http_entry, &backups.join("grok-build-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.cursor/mcp.json (0600)."))) }
            "cline" => { let target = home.join(".cline/mcp_settings.json");
                merge_named_entry(&target, "mcpServers", srv, http_entry, &backups.join("cline-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.cline/mcp_settings.json (0600)."))) }
            "pi" => { let target = home.join(".pi/agent/mcp.json");
                merge_named_entry(&target, "mcpServers", srv, http_entry, &backups.join("pi-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.pi/agent/mcp.json (0600)."))) }
            "prime-agent" => { let target = home.join(".prime/agent/mcp.json");
                merge_named_entry(&target, "mcpServers", srv, http_entry, &backups.join("prime-agent-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` Streamable HTTP MCP server to ~/.prime/agent/mcp.json (0600)."))) }
            "zed" => {
                let target = home.join(".config/zed/settings.json");
                let cloak_cmd = cloak_bridge_executable();
                merge_named_entry(
                    &target,
                    "context_servers",
                    srv,
                    json!({
                        "command": {
                            "path": cloak_cmd,
                            "args": ["mcp-bridge", "--app", "zed", "--url", context_mcp_url]
                        }
                    }),
                    &backups.join("zed-mcp.json"),
                )?;
                Ok(make(&target, format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to ~/.config/zed/settings.json.")))
            }
            "goose" => {
                let target = goose_config_path(home, TargetShell::current());
                let cloak_cmd = yaml_escape_dq(&cloak_bridge_executable());
                let escaped_url = yaml_escape_dq(context_mcp_url);
                let indented_block = [
                    format!("  {}", Self::MCP_MANAGED_START),
                    format!("  {srv}:"),
                    "    name: Regents Cloak".to_string(),
                    "    type: stdio".to_string(),
                    format!("    cmd: \"{cloak_cmd}\""),
                    format!("    args: [\"mcp-bridge\", \"--app\", \"goose\", \"--url\", \"{escaped_url}\"]"),
                    "    enabled: true".to_string(),
                    format!("  {}", Self::MCP_MANAGED_END),
                ]
                .join("\n");
                upsert_yaml_mcp_mapping(
                    &target,
                    "extensions",
                    srv,
                    Self::MCP_MANAGED_START,
                    Self::MCP_MANAGED_END,
                    &indented_block,
                    &backups.join("goose-mcp.json"),
                )?;
                Ok(make(&target, format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to {}.", target.display())))
            }
            "continue" => {
                let target = home.join(".continue/config.yaml");
                let cloak_cmd = yaml_escape_dq(&cloak_bridge_executable());
                let escaped_url = yaml_escape_dq(context_mcp_url);
                let indented_block = [
                    format!("  {}", Self::MCP_MANAGED_START),
                    format!("  - name: {srv}"),
                    format!("    command: \"{cloak_cmd}\""),
                    format!("    args: [\"mcp-bridge\", \"--app\", \"continue\", \"--url\", \"{escaped_url}\"]"),
                    format!("  {}", Self::MCP_MANAGED_END),
                ]
                .join("\n");
                upsert_yaml_mcp_sequence(
                    &target,
                    "mcpServers",
                    Self::MCP_MANAGED_START,
                    Self::MCP_MANAGED_END,
                    &indented_block,
                    &backups.join("continue-mcp.json"),
                )?;
                Ok(make(&target, format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to ~/.continue/config.yaml.")))
            }
            _ => { let dir = home.join(".cloak/agents");
                storage::make_owner_only_dir(&dir)?; let target = dir.join(format!("{tool_id}-mcp.json")); let mut root = Map::new();
                root.insert("mcpServers".into(), json!({ srv: http_entry }));
                write_json_pretty(&target, &root)?; Ok(make(&target, format!("Saved owner-only Context MCP config to ~/.cloak/agents/{tool_id}-mcp.json (0600)."))) } } }
    pub fn unwire_context_mcp(tool_id: &str, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> { let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups); let srv = Self::CONTEXT_MCP_SERVER_NAME; match tool_id {
            "claude-code" => restore_provider_entry(&home.join(".claude.json"), "mcpServers", srv, &backups.join("claude-code-mcp.json")),
            "claude-desktop" => restore_provider_entry(
                &claude_desktop_config_path(home),
                "mcpServers",
                srv,
                &backups.join("claude-desktop-mcp.json"),
            ),
            "omp" => restore_provider_entry(
                &home.join(".omp/agent/mcp.json"),
                "mcpServers",
                srv,
                &backups.join("omp-mcp.json"),
            ),
            "antigravity" => restore_provider_entry(&home.join(".gemini/config/mcp_config.json"), "mcpServers", srv, &backups.join("antigravity-mcp.json")),
            "opencode" => restore_provider_entry(&home.join(".config/opencode/opencode.json"), "mcp", srv, &backups.join("opencode-mcp.json")),
            "codex" => remove_managed_block_with_markers(&home.join(".codex/config.toml"), Self::MCP_MANAGED_START, Self::MCP_MANAGED_END, &backups.join("codex-mcp.json")),
            "hermes" => crate::hermes::unwire_hermes_context_mcp(None, home, Some(backups)),
            "grok-build" => restore_provider_entry(&home.join(".cursor/mcp.json"), "mcpServers", srv, &backups.join("grok-build-mcp.json")),
            "cline" => restore_provider_entry(&home.join(".cline/mcp_settings.json"), "mcpServers", srv, &backups.join("cline-mcp.json")),
            "pi" => restore_provider_entry(&home.join(".pi/agent/mcp.json"), "mcpServers", srv, &backups.join("pi-mcp.json")),
            "prime-agent" => restore_provider_entry(&home.join(".prime/agent/mcp.json"), "mcpServers", srv, &backups.join("prime-agent-mcp.json")),
            "zed" => restore_provider_entry(&home.join(".config/zed/settings.json"), "context_servers", srv, &backups.join("zed-mcp.json")),
            "goose" => remove_yaml_mcp_mapping(
                &goose_config_path(home, TargetShell::current()),
                "extensions",
                srv,
                Self::MCP_MANAGED_START,
                Self::MCP_MANAGED_END,
                &backups.join("goose-mcp.json"),
            ),
            "continue" => remove_yaml_mcp_sequence(
                &home.join(".continue/config.yaml"),
                "mcpServers",
                Self::MCP_MANAGED_START,
                Self::MCP_MANAGED_END,
                &backups.join("continue-mcp.json"),
            ),
            _ => { let target = home.join(format!(".cloak/agents/{tool_id}-mcp.json"));
                if !target.exists() { return Ok(false); } fs::remove_file(&target)?; Ok(true) } } }
    pub fn fish_conf_path(home: &Path) -> PathBuf { home.join(".config/fish/conf.d/regents-cloak.fish") }
    pub fn wire_fish_conf(tool_id: &str, vars: &[(&str, &str)], home: &Path) -> Result<PathBuf, AgentError> { let target = Self::fish_conf_path(home);
        let existing = fs::read_to_string(&target).unwrap_or_default(); let cleaned = strip_marked_block(&existing, &fish_block_start(tool_id), &fish_block_end(tool_id), "\n\n");
        let mut block = format!("{}\n", fish_block_start(tool_id)); for (k, v) in vars { block.push_str(&format!("set -gx {k} \"{}\"\n", escape_fish_double_quoted(v))); }
        block.push_str(&fish_block_end(tool_id)); let updated = if cleaned.trim().is_empty() { format!("{GENERATED_HEADER}\n{block}\n") } else {
            format!("{}\n\n{block}\n", cleaned.trim_end()) }; storage::write_owner_only_atomically(&target, updated.as_bytes())?; Ok(target) }
    pub fn unwire_fish_conf(tool_id: &str, home: &Path) -> Result<bool, AgentError> { let target = Self::fish_conf_path(home); if !target.exists() { return Ok(false); }
        let existing = fs::read_to_string(&target)?; let start = fish_block_start(tool_id); if !existing.contains(&start) { return Ok(false); }
        let cleaned = strip_marked_block(&existing, &start, &fish_block_end(tool_id), "\n\n");
        let has_content = cleaned.lines().map(str::trim).any(|l| !l.is_empty() && l != GENERATED_HEADER); if !has_content { let _ = fs::remove_file(&target); } else {
            storage::write_owner_only_atomically(&target, format!("{}\n", cleaned.trim_end()).as_bytes())?; } Ok(true) }

    pub fn read_subagent_delegation(home: &Path, backup_dir: Option<&Path>) -> SubagentDelegationStatus {
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        let codex_path = home.join(".codex/config.toml");
        let claude_path = home.join(".claude/settings.json");
        let pi_path = home.join(".pi/agent/models.json");

        let codex_raw = fs::read_to_string(&codex_path).unwrap_or_default();
        let codex_map = parse_toml_agents_section(&codex_raw);
        let codex_configured = CODEX_AGENT_KEYS.iter().any(|k| codex_map.contains_key(*k));

        let claude_model = read_json_object(&claude_path)
            .and_then(|root| root.get("env")?.get(CLAUDE_SUBAGENT_MODEL_KEY)?.as_str().map(str::to_string))
            .filter(|s| !s.trim().is_empty());
        let claude_configured = claude_model.is_some();

        let pi_root = read_json_object(&pi_path);
        let pi_cloak = pi_root
            .as_ref()
            .and_then(|root| root.get("providers")?.get("cloak")?.as_object());
        let pi_cloak_wired = pi_cloak.is_some();
        let pi_worker_model = pi_cloak
            .and_then(|obj| obj.get("models")?.as_array())
            .and_then(|models| {
                models.iter().find_map(|m| {
                    let obj = m.as_object()?;
                    let is_marked = obj.get("cloakSubagent").and_then(Value::as_bool) == Some(true);
                    let id = obj.get("id").and_then(Value::as_str)?;
                    if is_marked || id == "cloak-local" {
                        Some(id.to_string())
                    } else {
                        None
                    }
                })
            });
        let pi_configured = pi_worker_model.is_some();

        let mut config = SubagentDelegationConfig::default();
        if codex_configured {
            if let Some(val) = codex_map.get("enabled").and_then(|v| parse_toml_bool(v)) {
                config.enabled = val;
            }
            config.max_concurrent_threads_per_session = codex_map
                .get("max_concurrent_threads_per_session")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .filter(|n| *n >= 1);
            config.default_subagent_model = codex_map
                .get("default_subagent_model")
                .and_then(|v| parse_toml_string(v))
                .filter(|s| !s.is_empty());
            config.default_subagent_reasoning_effort = codex_map
                .get("default_subagent_reasoning_effort")
                .and_then(|v| parse_toml_string(v))
                .filter(|s| !s.is_empty());
            if let Some(val) = codex_map.get("interrupt_message").and_then(|v| parse_toml_bool(v)) {
                config.interrupt_message = val;
            }
        } else if let Some(ref model) = claude_model {
            config.default_subagent_model = Some(model.clone());
        } else if let Some(ref model) = pi_worker_model {
            config.default_subagent_model = Some(model.clone());
        }

        let codex_present = codex_path.exists() || home.join(".codex").is_dir();
        let claude_present = claude_path.exists() || home.join(".claude").is_dir();
        config.apply_codex = codex_configured || codex_present || (!claude_present && !pi_cloak_wired);
        config.apply_claude_code = claude_configured || claude_present;
        config.apply_pi = pi_configured || pi_cloak_wired;

        SubagentDelegationStatus {
            codex_path: codex_path.to_string_lossy().into_owned(),
            codex_configured,
            codex_backup_exists: backups.join("codex-subagents.json").exists(),
            claude_path: claude_path.to_string_lossy().into_owned(),
            claude_configured,
            claude_subagent_model: claude_model,
            claude_backup_exists: backups.join("claude-subagents.json").exists(),
            pi_path: pi_path.to_string_lossy().into_owned(),
            pi_configured,
            pi_cloak_wired,
            pi_worker_model,
            pi_backup_exists: backups.join("pi-subagents.json").exists(),
            config,
        }
    }

    pub fn write_subagent_delegation(
        config: &SubagentDelegationConfig,
        home: &Path,
        backup_dir: Option<&Path>,
    ) -> Result<SubagentDelegationOutcome, AgentError> {
        if !config.apply_codex && !config.apply_claude_code && !config.apply_pi {
            return Err(AgentError::Policy("Select at least one coding agent target.".into()));
        }
        if let Some(threads) = config.max_concurrent_threads_per_session
            && !(1..=64).contains(&threads)
        {
            return Err(AgentError::Policy(
                "Max concurrent threads per session must be between 1 and 64.".into(),
            ));
        }
        let model = match config.default_subagent_model.as_deref().map(str::trim) {
            Some("") | None => None,
            Some(m) => {
                if m.chars().any(char::is_control) {
                    return Err(AgentError::Policy("Worker model ID contains invalid characters.".into()));
                }
                Some(m.to_string())
            }
        };
        let effort = match config.default_subagent_reasoning_effort.as_deref().map(str::trim) {
            Some("") | None => None,
            Some(raw) => {
                let lower = raw.to_ascii_lowercase();
                if !matches!(lower.as_str(), "minimal" | "low" | "medium" | "high" | "xhigh") {
                    return Err(AgentError::Policy(format!(
                        "Unsupported reasoning effort '{raw}'. Use minimal, low, medium, high, or xhigh."
                    )));
                }
                Some(lower)
            }
        };

        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        storage::make_owner_only_dir(backups)?;

        let mut updated_paths = Vec::new();
        let mut labels = Vec::new();

        if config.apply_codex {
            let target = home.join(".codex/config.toml");
            let backup_file = backups.join("codex-subagents.json");
            let mut desired: BTreeMap<&'static str, Option<String>> = BTreeMap::new();
            desired.insert("enabled", Some(if config.enabled { "true" } else { "false" }.into()));
            desired.insert(
                "max_concurrent_threads_per_session",
                config.max_concurrent_threads_per_session.map(|n| n.to_string()),
            );
            desired.insert("default_subagent_model", model.as_deref().map(toml_quote));
            desired.insert("default_subagent_reasoning_effort", effort.as_deref().map(toml_quote));
            desired.insert(
                "interrupt_message",
                Some(if config.interrupt_message { "true" } else { "false" }.into()),
            );
            upsert_codex_agents_toml(&target, &desired, &backup_file)?;
            updated_paths.push(target.to_string_lossy().into_owned());
            labels.push("Codex");
        }

        if config.apply_claude_code {
            let target = home.join(".claude/settings.json");
            let backup_file = backups.join("claude-subagents.json");
            let next_model = if config.enabled { model.as_deref() } else { None };
            upsert_claude_subagent_model(&target, next_model, &backup_file)?;
            updated_paths.push(target.to_string_lossy().into_owned());
            labels.push("Claude Code");
        }

        if config.apply_pi {
            let target = home.join(".pi/agent/models.json");
            let backup_file = backups.join("pi-subagents.json");
            let next_model = if config.enabled { model.as_deref() } else { None };
            upsert_pi_subagent_model(&target, next_model, &backup_file)?;
            updated_paths.push(target.to_string_lossy().into_owned());
            labels.push("Pi");
        }

        let summary = format!(
            "Saved subagent delegation settings for {} (owner-only backups saved).",
            labels.join(", ")
        );
        Ok(SubagentDelegationOutcome { updated_paths, summary })
    }

    pub fn restore_subagent_delegation(
        home: &Path,
        backup_dir: Option<&Path>,
    ) -> Result<SubagentDelegationOutcome, AgentError> {
        let default_backups = home.join(".cloak/agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        let mut updated_paths = Vec::new();
        let mut labels = Vec::new();

        let codex_target = home.join(".codex/config.toml");
        let codex_backup = backups.join("codex-subagents.json");
        if restore_codex_agents_toml(&codex_target, &codex_backup)? {
            updated_paths.push(codex_target.to_string_lossy().into_owned());
            labels.push("Codex");
        }

        let claude_target = home.join(".claude/settings.json");
        let claude_backup = backups.join("claude-subagents.json");
        if restore_claude_subagent_model(&claude_target, &claude_backup)? {
            updated_paths.push(claude_target.to_string_lossy().into_owned());
            labels.push("Claude Code");
        }

        let pi_target = home.join(".pi/agent/models.json");
        let pi_backup = backups.join("pi-subagents.json");
        if restore_pi_subagent_model(&pi_target, &pi_backup)? {
            updated_paths.push(pi_target.to_string_lossy().into_owned());
            labels.push("Pi");
        }

        let summary = if labels.is_empty() {
            "No saved Cloak subagent delegation overrides were found to restore.".into()
        } else {
            format!("Restored previous subagent settings for {}.", labels.join(", "))
        };
        Ok(SubagentDelegationOutcome { updated_paths, summary })
    }
}
fn connected_app_model_json(spec: Option<&ConnectedAppModelSpec>) -> Value { let Some(s) = spec else { return json!({ "id": "cloak", "name": "Cloak (Active Rail)" }); }; json!({
        "id": s.model_id, "name": format!("{} (Cloak)", s.display_name), "contextWindow": s.context_window, "maxTokens": s.max_output_tokens, "input": s.input_modalities,
        "supportsToolUse": s.supports_tool_use, "supportsJsonSchema": s.supports_json_schema, "pinnedArtifactId": s.artifact_id, "sourceRevision": s.source_revision,
        "evidenceNote": s.evidence_note, }) }
fn goose_config_path(home: &Path, shell: TargetShell) -> PathBuf { match shell { TargetShell::Unix | TargetShell::Fish => home.join(".config/goose/config.yaml"),
        TargetShell::Windows => home.join("AppData/Roaming/Block/goose/config/config.yaml"), } }
fn shell_source_cmd(shell: TargetShell, tool_id: &str, cmd: &str) -> String { let (base, sep) = match shell {
        TargetShell::Unix => (format!("source ~/.cloak/agents/{tool_id}.env"), " && "), TargetShell::Fish => (format!("source ~/.cloak/agents/{tool_id}.fish"), "; and "),
        TargetShell::Windows => (format!(". \"$HOME\\.cloak\\agents\\{tool_id}.ps1\""), "; "), }; if cmd.is_empty() { base } else { format!("{base}{sep}{cmd}") } }
fn escape_fish_double_quoted(v: &str) -> String { v.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$") }
fn fish_block_start(tool_id: &str) -> String { format!("# >>> cloak-managed:{tool_id} >>>") }
fn fish_block_end(tool_id: &str) -> String { format!("# <<< cloak-managed:{tool_id} <<<") }
fn strip_marked_block(text: &str, start_marker: &str, end_marker: &str, join_sep: &str) -> String { let Some(start) = text.find(start_marker) else { return text.to_string() };
    let Some(end_rel) = text[start..].find(end_marker) else { return text.to_string() }; let mut end = start + end_rel + end_marker.len(); if text[end..].starts_with('\n') {
        end += 1; } let before = text[..start].trim_end_matches('\n'); let after = text[end..].trim_start_matches('\n'); match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(), (true, false) => after.to_string(), (false, true) => before.to_string(), (false, false) => format!("{before}{join_sep}{after}"), } }
fn write_fish_agent_file(dir: &Path, tool_id: &str, vars: &[(&str, &str)]) -> Result<PathBuf, AgentError> { let file = dir.join(format!("{tool_id}.fish"));
    let mut content = format!("{GENERATED_HEADER}\n"); for (k, v) in vars { content.push_str(&format!("set -gx {k} \"{}\"\n", escape_fish_double_quoted(v))); }
    storage::write_owner_only_atomically(&file, content.as_bytes())?; Ok(file) }
pub(crate) fn write_env_profiles_for_tool(tool_id: &str, vars: &[(&str, &str)], home: &Path, shell: TargetShell,) -> Result<PathBuf, AgentError> {
    write_env_profiles(tool_id, vars, home, shell) }
pub(crate) fn remove_env_profiles_for_tool(tool_id: &str, home: &Path) -> bool { remove_env_profiles(tool_id, home) }
fn write_env_profiles(tool_id: &str, vars: &[(&str, &str)], home: &Path, shell: TargetShell,) -> Result<PathBuf, AgentError> { let dir = home.join(".cloak/agents");
    storage::make_owner_only_dir(&dir)?; match shell { TargetShell::Unix => { let file = dir.join(format!("{tool_id}.env")); let mut content = format!("{GENERATED_HEADER}\n");
            for (k, v) in vars { content.push_str(&format!("export {k}=\"{v}\"\n")); } storage::write_owner_only_atomically(&file, content.as_bytes())?;
            if home.join(".config/fish").is_dir() { let _ = write_fish_agent_file(&dir, tool_id, vars); let _ = AgentAutoWirer::wire_fish_conf(tool_id, vars, home); } Ok(file) }
        TargetShell::Fish => { let fish_file = write_fish_agent_file(&dir, tool_id, vars)?; let _ = AgentAutoWirer::wire_fish_conf(tool_id, vars, home)?; Ok(fish_file) }
        TargetShell::Windows => { let ps1_file = dir.join(format!("{tool_id}.ps1")); let mut ps1 = format!("{GENERATED_HEADER}\r\n");
            let mut cmd = String::from("@echo off\r\nREM Generated by Regents Cloak (127.0.0.1 local privacy gateway)\r\n"); for (k, v) in vars {
                ps1.push_str(&format!("$env:{k} = \"{}\"\r\n", v.replace('"', "`\""))); cmd.push_str(&format!("set \"{k}={v}\"\r\n")); }
            storage::write_owner_only_atomically(&ps1_file, ps1.as_bytes())?; storage::write_owner_only_atomically(&dir.join(format!("{tool_id}.cmd")), cmd.as_bytes())?;
            Ok(ps1_file) } } }
fn remove_env_profiles(tool_id: &str, home: &Path) -> bool { let dir = home.join(".cloak/agents"); let mut removed = false; for ext in AGENT_EXTS {
        let p = dir.join(format!("{tool_id}.{ext}")); if p.exists() && fs::remove_file(&p).is_ok() { removed = true; } }
    removed | AgentAutoWirer::unwire_fish_conf(tool_id, home).unwrap_or(false) }
fn claude_desktop_config_path(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support/Claude/claude_desktop_config.json")
    }
    #[cfg(windows)]
    {
        home.join("AppData/Roaming/Claude/claude_desktop_config.json")
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        home.join(".config/Claude/claude_desktop_config.json")
    }
}
fn extract_omp_api_key(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let start = text.find(AgentAutoWirer::MANAGED_START)?;
    let end = text[start..].find(AgentAutoWirer::MANAGED_END)?;
    text[start..start + end].lines().find_map(|line| {
        let rest = line.trim().strip_prefix("apiKey:")?.trim().trim_matches(['"', '\'']);
        (!rest.is_empty()).then(|| rest.to_string())
    })
}
fn extract_api_key_from_env_text(text: &str) -> Option<String> {
    const KEYS: &[&str] = &[
        "CLOAK_CODEX_API_KEY",
        "CLOAK_FX_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
    ];
    for (fmt_prefix, fmt_suffix) in [("export ", "="), ("set -gx ", " "), ("$env:", " ="), ("set \"", "=")] {
        for key in KEYS {
            let prefix = format!("{fmt_prefix}{key}{fmt_suffix}");
            for line in text.lines() {
                if let Some(rest) = line.trim().strip_prefix(&prefix) {
                    let cleaned = rest.trim().trim_matches(['"', '\'']);
                    if !cleaned.is_empty() {
                        return Some(cleaned.to_string());
                    }
                }
            }
        }
    }
    None
}
/// Strips JSONC `//` line comments, `/* ... */` block comments, and trailing commas outside string literals.
fn strip_jsonc(raw: &str) -> String { let bytes = raw.as_bytes(); let mut no_comments = String::with_capacity(raw.len()); let (mut i, mut in_str, mut esc) = (0usize, false, false);
    while i < bytes.len() { let b = bytes[i]; if in_str { let ch = raw[i..].chars().next().unwrap(); no_comments.push(ch);
            if esc { esc = false; } else if b == b'\\' { esc = true; } else if b == b'"' { in_str = false; } i += ch.len_utf8(); continue; }
        if b == b'"' { in_str = true; no_comments.push('"'); i += 1; } else if b == b'/' && bytes.get(i + 1) == Some(&b'/') { i += 2;
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; } } else if b == b'/' && bytes.get(i + 1) == Some(&b'*') { i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') { if bytes[i] == b'\n' { no_comments.push('\n'); } i += 1; } i = (i + 2).min(bytes.len());
        } else { let ch = raw[i..].chars().next().unwrap(); no_comments.push(ch); i += ch.len_utf8(); } }
    // Strip trailing commas before `}` or `]` outside string literals.
    let nb = no_comments.as_bytes(); let mut out = String::with_capacity(no_comments.len()); let (mut i, mut in_str, mut esc) = (0usize, false, false); while i < nb.len() {
        let b = nb[i]; if in_str { let ch = no_comments[i..].chars().next().unwrap(); out.push(ch);
            if esc { esc = false; } else if b == b'\\' { esc = true; } else if b == b'"' { in_str = false; } i += ch.len_utf8(); continue; }
        if b == b'"' { in_str = true; out.push('"'); i += 1; } else if b == b',' { let mut look = i + 1; while look < nb.len() && nb[look].is_ascii_whitespace() { look += 1; }
            if matches!(nb.get(look), Some(b'}' | b']')) { i += 1; continue; } out.push(','); i += 1; } else { let ch = no_comments[i..].chars().next().unwrap(); out.push(ch);
            i += ch.len_utf8(); } } out }
fn parse_jsonc_object(raw: &str) -> Result<Map<String, Value>, AgentError> { let cleaned = strip_jsonc(raw.trim_start_matches('\u{feff}'));
    if cleaned.trim().is_empty() { return Ok(Map::new()); } match serde_json::from_str::<Value>(&cleaned)? { Value::Object(map) => Ok(map),
        _ => Err(AgentError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, "existing JSON settings file is not a JSON object",))), } }
fn read_json_object(path: &Path) -> Option<Map<String, Value>> { let raw = fs::read_to_string(path).ok()?; parse_jsonc_object(&raw).ok() }
fn read_json_object_strict(path: &Path) -> Result<Map<String, Value>, AgentError> { if !path.exists() { return Ok(Map::new()); } let raw = fs::read_to_string(path)?;
    parse_jsonc_object(&raw) }
fn json_str_at(path: &Path, keys: &[&str]) -> Option<String> { let mut cur = Value::Object(read_json_object(path)?); for key in keys { cur = cur.get(*key)?.clone(); }
    cur.as_str().map(str::to_string) }
fn write_json_pretty(path: &Path, obj: &Map<String, Value>) -> Result<(), AgentError> { let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj.clone()))?; bytes.push(b'\n');
    storage::write_owner_only_atomically(path, &bytes)?; Ok(()) }
fn save_text_backup_once(target: &Path, backup_file: &Path) -> Result<(), AgentError> { if !backup_file.exists() { let existed = target.exists();
        let backup = TextBackup { existed, previous_content: existed.then(|| fs::read_to_string(target).ok()).flatten() };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?; } Ok(()) }
fn merge_claude_code_settings(target: &Path, base_url: &str, api_key: &str, backup_file: &Path) -> Result<(), AgentError> { let existed = target.exists();
    let mut root = read_json_object_strict(target)?; let mut env = root.get("env").and_then(Value::as_object).cloned().unwrap_or_default(); if !backup_file.exists() {
        let previous_values = CLAUDE_ENV_KEYS.iter().map(|&k| (k.to_string(), env.get(k).and_then(Value::as_str).map(str::to_string))).collect();
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&JsonBackup { existed, previous_values })?)?; } for (k, v) in [("ANTHROPIC_BASE_URL", base_url),
        ("ANTHROPIC_API_KEY", api_key), ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),] { env.insert(k.into(), Value::String(v.into())); }
    root.insert("env".into(), Value::Object(env)); write_json_pretty(target, &root) }
fn restore_claude_code_settings(target: &Path, backup_file: &Path) -> Result<bool, AgentError> { let Some(mut root) = read_json_object(target) else { return Ok(false) };
    let Some(mut env) = root.get("env").and_then(Value::as_object).cloned() else { return Ok(false) };
    let backup: Option<JsonBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok()); let mut changed = false; for key in CLAUDE_ENV_KEYS {
        if let Some(Some(prev)) = backup.as_ref().and_then(|b| b.previous_values.get(*key)) { if env.get(*key).and_then(Value::as_str) != Some(prev.as_str()) {
                env.insert((*key).into(), Value::String(prev.clone())); changed = true; } } else if env.remove(*key).is_some() { changed = true; } }
    if !changed { return Ok(false); }
    if env.is_empty() { root.remove("env"); } else { root.insert("env".into(), Value::Object(env)); }
    if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) { let _ = fs::remove_file(target); } else { write_json_pretty(target, &root)?; } Ok(true) }
fn merge_named_entry(target: &Path, section_key: &str, entry_key: &str, value: Value, backup_file: &Path) -> Result<(), AgentError> {
    let mut root = read_json_object_strict(target)?; save_text_backup_once(target, backup_file)?;
    let mut section = root.get(section_key).and_then(Value::as_object).cloned().unwrap_or_default(); section.insert(entry_key.into(), value);
    root.insert(section_key.into(), Value::Object(section)); write_json_pretty(target, &root) }
fn merge_provider_entry(target: &Path, section_key: &str, value: Value, backup_file: &Path) -> Result<(), AgentError> {
    merge_named_entry(target, section_key, "cloak", value, backup_file) }
fn restore_provider_entry(target: &Path, section_key: &str, entry_key: &str, backup_file: &Path) -> Result<bool, AgentError> {
    let Some(mut root) = read_json_object(target) else { return Ok(false) };
    let Some(mut section) = root.get(section_key).and_then(Value::as_object).cloned() else { return Ok(false) }; if section.remove(entry_key).is_none() { return Ok(false); }
    let backup: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if section.is_empty() { root.remove(section_key); } else { root.insert(section_key.into(), Value::Object(section)); }
    if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) { let _ = fs::remove_file(target);
    } else if let Some(orig) = backup.as_ref().and_then(|b| b.previous_content.as_deref()) && parse_jsonc_object(orig).ok().as_ref() == Some(&root) {
        storage::write_owner_only_atomically(target, orig.as_bytes())?; } else { write_json_pretty(target, &root)?; } Ok(true) }
fn merge_managed_block(target: &Path, block: &str, backup_file: &Path) -> Result<(), AgentError> {
    merge_managed_block_with_markers(target, AgentAutoWirer::MANAGED_START, AgentAutoWirer::MANAGED_END, block, backup_file) }
fn merge_managed_block_with_markers(target: &Path, start: &str, end: &str, block: &str, backup_file: &Path) -> Result<(), AgentError> { save_text_backup_once(target, backup_file)?;
    let existing = fs::read_to_string(target).unwrap_or_default(); let cleaned = strip_marked_block(&existing, start, end, "\n").trim_matches('\n').to_string();
    let sep = if cleaned.is_empty() { "" } else { "\n\n" }; storage::write_owner_only_atomically(target, format!("{cleaned}{sep}{block}\n").as_bytes())?; Ok(()) }
fn remove_managed_block(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    remove_managed_block_with_markers(target, AgentAutoWirer::MANAGED_START, AgentAutoWirer::MANAGED_END, backup_file) }
fn remove_managed_block_with_markers(target: &Path, start: &str, end: &str, backup_file: &Path) -> Result<bool, AgentError> { if !target.exists() { return Ok(false); }
    let existing = fs::read_to_string(target)?; if !existing.contains(start) { return Ok(false); }
    let backup: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let cleaned = strip_marked_block(&existing, start, end, "\n").trim().to_string(); if cleaned.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target); } else { let content = if cleaned.is_empty() { String::new() } else { format!("{cleaned}\n") };
        storage::write_owner_only_atomically(target, content.as_bytes())?; } Ok(true) }

#[derive(Debug, Default, Serialize, Deserialize)]
struct YamlMcpBackup {
    config_existed: bool,
    created_section: bool,
    previous_entry: Option<String>,
}

fn cloak_bridge_executable() -> String {
    #[cfg(target_os = "macos")]
    {
        let bundled = Path::new("/Applications/Cloak.app/Contents/MacOS/cloak");
        if bundled.is_file() {
            return bundled.to_string_lossy().into_owned();
        }
    }
    "cloak".to_string()
}

fn yaml_escape_dq(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn strip_yaml_marker_lines(text: &str, start_marker: &str, end_marker: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == start_marker {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == end_marker {
                skipping = false;
            }
            continue;
        }
        out.push(line);
    }
    out.join("\n")
}

fn find_yaml_top_section(lines: &[&str], key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|line| {
        !line.starts_with(' ')
            && !line.starts_with('\t')
            && !line.starts_with('#')
            && line.strip_prefix(key).is_some_and(|rest| rest.starts_with(':'))
    })?;
    let mut end = start + 1;
    while end < lines.len() {
        let line = lines[end];
        if !line.is_empty()
            && !line.starts_with(' ')
            && !line.starts_with('\t')
            && !line.starts_with('#')
            && !line.starts_with('-')
            && line.contains(':')
        {
            break;
        }
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some((start, end))
}

fn load_yaml_mcp_backup(backup_file: &Path) -> Option<YamlMcpBackup> {
    fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

fn upsert_yaml_mcp_mapping(
    target: &Path,
    top_key: &str,
    entry_key: &str,
    start_marker: &str,
    end_marker: &str,
    indented_block: &str,
    backup_file: &Path,
) -> Result<(), AgentError> {
    let existing = fs::read_to_string(target).unwrap_or_default();
    let (updated, created_section, displaced) = crate::hermes::upsert_yaml_mapping_child(
        &existing,
        top_key,
        &[entry_key],
        start_marker,
        end_marker,
        indented_block,
    );
    if !backup_file.exists() {
        let backup = YamlMcpBackup {
            config_existed: target.exists(),
            created_section,
            previous_entry: displaced.get(entry_key).cloned(),
        };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    }
    storage::write_owner_only_atomically(target, updated.as_bytes())?;
    Ok(())
}

fn remove_yaml_mcp_mapping(
    target: &Path,
    top_key: &str,
    entry_key: &str,
    start_marker: &str,
    end_marker: &str,
    backup_file: &Path,
) -> Result<bool, AgentError> {
    if !target.exists() {
        return Ok(false);
    }
    let existing = fs::read_to_string(target)?;
    if !existing.contains(start_marker) {
        return Ok(false);
    }
    let backup = load_yaml_mcp_backup(backup_file).unwrap_or_else(|| {
        let legacy: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        YamlMcpBackup {
            config_existed: legacy.is_none_or(|b| b.existed),
            created_section: false,
            previous_entry: None,
        }
    });
    let mut restore = BTreeMap::new();
    if let Some(prev) = backup.previous_entry {
        restore.insert(entry_key.to_string(), prev);
    }
    let cleaned = crate::hermes::remove_yaml_mapping_child(
        &existing,
        top_key,
        start_marker,
        end_marker,
        &restore,
        backup.created_section,
    );
    if cleaned.trim().is_empty() && !backup.config_existed {
        let _ = fs::remove_file(target);
    } else {
        storage::write_owner_only_atomically(target, cleaned.as_bytes())?;
    }
    Ok(true)
}

fn detect_yaml_sequence_indent<'a>(section_lines: &[&'a str]) -> &'a str {
    for line in section_lines {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "-" || trimmed.starts_with("- ") {
            let ws_len = line.len() - trimmed.len();
            return &line[..ws_len];
        }
    }
    "  "
}

fn reindent_yaml_sequence_block(indented_block: &str, item_indent: &str) -> Vec<String> {
    indented_block
        .lines()
        .map(|line| {
            let base = line.strip_prefix("  ").unwrap_or(line);
            format!("{item_indent}{base}")
        })
        .collect()
}

fn upsert_yaml_mcp_sequence(
    target: &Path,
    top_key: &str,
    start_marker: &str,
    end_marker: &str,
    indented_block: &str,
    backup_file: &Path,
) -> Result<(), AgentError> {
    let existing = fs::read_to_string(target).unwrap_or_default();
    let stripped = strip_yaml_marker_lines(&existing, start_marker, end_marker);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (updated, created_section) =
        if let Some((start, end)) = find_yaml_top_section(&refs, top_key) {
            let item_indent = detect_yaml_sequence_indent(&refs[(start + 1)..end]);
            let block_lines = reindent_yaml_sequence_block(indented_block, item_indent);
            let trimmed = lines[start].trim();
            if trimmed == format!("{top_key}: []")
                || trimmed == format!("{top_key}: null")
                || trimmed == format!("{top_key}: ~")
            {
                lines[start] = format!("{top_key}:");
            }
            lines.splice((start + 1)..(start + 1), block_lines);
            let mut out = lines.join("\n").trim_end_matches('\n').to_string();
            out.push('\n');
            (out, false)
        } else {
            let mut out = stripped.trim_end_matches('\n').to_string();
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&format!("{top_key}:\n{indented_block}\n"));
            (out, true)
        };
    if !backup_file.exists() {
        let backup = YamlMcpBackup {
            config_existed: target.exists(),
            created_section,
            previous_entry: None,
        };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    }
    storage::write_owner_only_atomically(target, updated.as_bytes())?;
    Ok(())
}

fn remove_yaml_mcp_sequence(
    target: &Path,
    top_key: &str,
    start_marker: &str,
    end_marker: &str,
    backup_file: &Path,
) -> Result<bool, AgentError> {
    if !target.exists() {
        return Ok(false);
    }
    let existing = fs::read_to_string(target)?;
    if !existing.contains(start_marker) {
        return Ok(false);
    }
    let backup = load_yaml_mcp_backup(backup_file).unwrap_or_else(|| {
        let legacy: Option<TextBackup> = fs::read(backup_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        YamlMcpBackup {
            config_existed: legacy.is_none_or(|b| b.existed),
            created_section: false,
            previous_entry: None,
        }
    });
    let stripped = strip_yaml_marker_lines(&existing, start_marker, end_marker);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    if backup.created_section
        && let Some((start, end)) = find_yaml_top_section(&refs, top_key)
    {
        let has_remaining = lines[(start + 1)..end]
            .iter()
            .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
        if !has_remaining {
            lines.drain(start..end);
        }
    }
    let trimmed = lines.join("\n").trim_matches('\n').to_string();
    let cleaned = if trimmed.is_empty() { String::new() } else { format!("{trimmed}\n") };
    if cleaned.trim().is_empty() && !backup.config_existed {
        let _ = fs::remove_file(target);
    } else {
        storage::write_owner_only_atomically(target, cleaned.as_bytes())?;
    }
    Ok(true)
}

const CLAUDE_SUBAGENT_MODEL_KEY: &str = "CLAUDE_CODE_SUBAGENT_MODEL";
const CODEX_AGENT_KEYS: &[&str] = &[
    "enabled",
    "max_concurrent_threads_per_session",
    "default_subagent_model",
    "default_subagent_reasoning_effort",
    "interrupt_message",
];

#[derive(Debug, Serialize, Deserialize)]
struct CodexAgentsBackup {
    existed: bool,
    had_agents_section: bool,
    previous_values: BTreeMap<String, Option<String>>,
}

fn toml_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn strip_toml_inline_comment(raw: &str) -> &str {
    let mut in_dq = false;
    let mut in_sq = false;
    let mut esc = false;
    for (idx, ch) in raw.char_indices() {
        if in_dq {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_dq = false;
            }
            continue;
        }
        if in_sq {
            if ch == '\'' {
                in_sq = false;
            }
            continue;
        }
        match ch {
            '"' => in_dq = true,
            '\'' => in_sq = true,
            '#' => return raw[..idx].trim(),
            _ => {}
        }
    }
    raw.trim()
}

fn parse_toml_bool(raw: &str) -> Option<bool> {
    match strip_toml_inline_comment(raw) {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_toml_string(raw: &str) -> Option<String> {
    let s = strip_toml_inline_comment(raw);
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut esc = false;
        for ch in inner.chars() {
            if esc {
                match ch {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else {
                out.push(ch);
            }
        }
        return Some(out);
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return Some(s[1..s.len() - 1].to_string());
    }
    None
}

fn is_toml_section_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    let clean = strip_toml_inline_comment(trimmed);
    if clean.starts_with("[[") && clean.ends_with("]]") {
        return Some(clean[2..clean.len() - 2].trim());
    }
    if clean.ends_with(']') && !clean.starts_with("[[") {
        return Some(clean[1..clean.len() - 1].trim());
    }
    None
}

fn find_toml_agents_span(lines: &[String]) -> Option<(usize, usize)> {
    let start = lines
        .iter()
        .position(|line| is_toml_section_header(line) == Some("agents"))?;
    let mut end = start + 1;
    while end < lines.len() {
        if is_toml_section_header(&lines[end]).is_some() {
            break;
        }
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some((start, end))
}

fn parse_toml_kv(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
        return None;
    }
    let (k, v) = trimmed.split_once('=')?;
    let key = k.trim();
    if key.is_empty() {
        return None;
    }
    Some((key, strip_toml_inline_comment(v)))
}

fn parse_toml_agents_section(raw: &str) -> BTreeMap<String, String> {
    let lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    let Some((start, end)) = find_toml_agents_span(&lines) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for line in &lines[(start + 1)..end] {
        if let Some((k, v)) = parse_toml_kv(line) {
            out.insert(k.to_string(), v.to_string());
        }
    }
    out
}

fn apply_codex_agents_entries(
    existing: &str,
    desired: &BTreeMap<&'static str, Option<String>>,
    remove_empty_section: bool,
) -> String {
    let mut lines: Vec<String> = existing.lines().map(ToString::to_string).collect();
    if let Some((start, end)) = find_toml_agents_span(&lines) {
        let mut seen = HashSet::new();
        let mut updated_body: Vec<String> = Vec::new();
        for line in &lines[(start + 1)..end] {
            if let Some((key, _)) = parse_toml_kv(line)
                && let Some(target_val) = desired.get(key)
            {
                if seen.insert(key.to_string())
                    && let Some(val) = target_val
                {
                    updated_body.push(format!("{key} = {val}"));
                }
                continue;
            }
            updated_body.push(line.clone());
        }
        for key in CODEX_AGENT_KEYS {
            if !seen.contains(*key)
                && let Some(Some(val)) = desired.get(key)
            {
                updated_body.push(format!("{key} = {val}"));
            }
        }
        let has_remaining = updated_body
            .iter()
            .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
        if remove_empty_section && !has_remaining {
            let mut drain_end = end;
            while drain_end < lines.len() && lines[drain_end].trim().is_empty() {
                drain_end += 1;
            }
            lines.drain(start..drain_end);
        } else {
            lines.splice((start + 1)..end, updated_body);
        }
        let joined = lines.join("\n").trim_matches('\n').to_string();
        if joined.is_empty() {
            String::new()
        } else {
            format!("{joined}\n")
        }
    } else {
        let mut block = Vec::new();
        for key in CODEX_AGENT_KEYS {
            if let Some(Some(val)) = desired.get(key) {
                block.push(format!("{key} = {val}"));
            }
        }
        if block.is_empty() {
            let trimmed = existing.trim_matches('\n');
            return if trimmed.is_empty() {
                String::new()
            } else {
                format!("{trimmed}\n")
            };
        }
        let mut out = existing.trim_end_matches('\n').to_string();
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("[agents]\n");
        out.push_str(&block.join("\n"));
        out.push('\n');
        out
    }
}

fn upsert_codex_agents_toml(
    target: &Path,
    desired: &BTreeMap<&'static str, Option<String>>,
    backup_file: &Path,
) -> Result<(), AgentError> {
    let existed = target.exists();
    let existing = fs::read_to_string(target).unwrap_or_default();
    if !backup_file.exists() {
        let lines: Vec<String> = existing.lines().map(ToString::to_string).collect();
        let had_agents_section = find_toml_agents_span(&lines).is_some();
        let current = parse_toml_agents_section(&existing);
        let previous_values = CODEX_AGENT_KEYS
            .iter()
            .map(|&k| (k.to_string(), current.get(k).cloned()))
            .collect();
        let backup = CodexAgentsBackup {
            existed,
            had_agents_section,
            previous_values,
        };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    }
    let updated = apply_codex_agents_entries(&existing, desired, false);
    storage::write_owner_only_atomically(target, updated.as_bytes())?;
    Ok(())
}

fn restore_codex_agents_toml(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    let backup: Option<CodexAgentsBackup> = fs::read(backup_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if !target.exists() {
        if backup_file.exists() {
            let _ = fs::remove_file(backup_file);
        }
        return Ok(false);
    }
    let existing = fs::read_to_string(target)?;
    let current = parse_toml_agents_section(&existing);
    if backup.is_none() && !CODEX_AGENT_KEYS.iter().any(|k| current.contains_key(*k)) {
        return Ok(false);
    }
    let mut desired: BTreeMap<&'static str, Option<String>> = BTreeMap::new();
    for &key in CODEX_AGENT_KEYS {
        let prev = backup
            .as_ref()
            .and_then(|b| b.previous_values.get(key))
            .cloned()
            .flatten();
        desired.insert(key, prev);
    }
    let remove_empty = backup.as_ref().is_none_or(|b| !b.had_agents_section);
    let updated = apply_codex_agents_entries(&existing, &desired, remove_empty);
    let changed = updated != existing;
    if updated.trim().is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else if changed {
        storage::write_owner_only_atomically(target, updated.as_bytes())?;
    }
    if backup_file.exists() {
        let _ = fs::remove_file(backup_file);
    }
    Ok(changed)
}

fn upsert_claude_subagent_model(
    target: &Path,
    model: Option<&str>,
    backup_file: &Path,
) -> Result<(), AgentError> {
    let existed = target.exists();
    let mut root = read_json_object_strict(target)?;
    let mut env = root
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !backup_file.exists() {
        let mut previous_values = BTreeMap::new();
        previous_values.insert(
            CLAUDE_SUBAGENT_MODEL_KEY.to_string(),
            env.get(CLAUDE_SUBAGENT_MODEL_KEY).and_then(Value::as_str).map(str::to_string),
        );
        let backup = JsonBackup { existed, previous_values };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    }
    if let Some(m) = model {
        env.insert(CLAUDE_SUBAGENT_MODEL_KEY.into(), Value::String(m.into()));
    } else {
        env.remove(CLAUDE_SUBAGENT_MODEL_KEY);
    }
    if env.is_empty() {
        root.remove("env");
    } else {
        root.insert("env".into(), Value::Object(env));
    }
    write_json_pretty(target, &root)
}

fn restore_claude_subagent_model(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    let backup: Option<JsonBackup> = fs::read(backup_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let Some(mut root) = read_json_object(target) else {
        if backup_file.exists() {
            let _ = fs::remove_file(backup_file);
        }
        return Ok(false);
    };
    let mut env = root
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let prev = backup
        .as_ref()
        .and_then(|b| b.previous_values.get(CLAUDE_SUBAGENT_MODEL_KEY))
        .cloned()
        .flatten();
    let changed = match prev {
        Some(v) => {
            if env.get(CLAUDE_SUBAGENT_MODEL_KEY).and_then(Value::as_str) != Some(v.as_str()) {
                env.insert(CLAUDE_SUBAGENT_MODEL_KEY.into(), Value::String(v));
                true
            } else {
                false
            }
        }
        None => env.remove(CLAUDE_SUBAGENT_MODEL_KEY).is_some(),
    };
    if changed {
        if env.is_empty() {
            root.remove("env");
        } else {
            root.insert("env".into(), Value::Object(env));
        }
        if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
            let _ = fs::remove_file(target);
        } else {
            write_json_pretty(target, &root)?;
        }
    }
    if backup_file.exists() {
        let _ = fs::remove_file(backup_file);
    }
    Ok(changed)
}

fn upsert_pi_subagent_model(
    target: &Path,
    model: Option<&str>,
    backup_file: &Path,
) -> Result<(), AgentError> {
    let mut root = read_json_object_strict(target)?;
    let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut) else {
        return Err(AgentError::Policy(
            "Connect Pi to Cloak first before adding a Pi subagent worker model.".into(),
        ));
    };
    let Some(cloak) = providers.get_mut("cloak").and_then(Value::as_object_mut) else {
        return Err(AgentError::Policy(
            "Connect Pi to Cloak first before adding a Pi subagent worker model.".into(),
        ));
    };
    save_text_backup_once(target, backup_file)?;
    let mut models = cloak
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    models.retain(|m| m.get("cloakSubagent").and_then(Value::as_bool) != Some(true));
    if let Some(id) = model {
        let already_exists = models
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(id));
        if !already_exists {
            let label = if id == "cloak-local" {
                "Cloak Local Worker ($0)"
            } else if id == "cloak" {
                "Cloak Cloud Waterfall Worker"
            } else {
                "Cloak Subagent Worker"
            };
            models.push(json!({
                "id": id,
                "name": label,
                "cloakSubagent": true,
            }));
        }
    }
    cloak.insert("models".into(), Value::Array(models));
    write_json_pretty(target, &root)
}

fn restore_pi_subagent_model(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    let backup: Option<TextBackup> = fs::read(backup_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let Some(mut root) = read_json_object(target) else {
        if backup_file.exists() {
            let _ = fs::remove_file(backup_file);
        }
        return Ok(false);
    };
    let mut changed = false;
    if let Some(cloak) = root
        .get_mut("providers")
        .and_then(Value::as_object_mut)
        .and_then(|p| p.get_mut("cloak"))
        .and_then(Value::as_object_mut)
        && let Some(models) = cloak.get_mut("models").and_then(Value::as_array_mut)
    {
        let before = models.len();
        models.retain(|m| m.get("cloakSubagent").and_then(Value::as_bool) != Some(true));
        if models.len() != before {
            changed = true;
        }
    }
    if changed {
        if let Some(orig) = backup.as_ref().and_then(|b| b.previous_content.as_deref())
            && parse_jsonc_object(orig).ok().as_ref() == Some(&root)
        {
            storage::write_owner_only_atomically(target, orig.as_bytes())?;
        } else {
            write_json_pretty(target, &root)?;
        }
    }
    if backup_file.exists() {
        let _ = fs::remove_file(backup_file);
    }
    Ok(changed)
}
#[cfg(test)]
mod tests { use super::*;
    fn mk_tool(id: &str, name: &str, path: &str) -> DetectedCodingTool { DetectedCodingTool { id: id.into(), name: name.into(), path: path.into(), wired: false, wsl: false } }
    #[test]
    fn knows_all_fourteen_coding_tools() {
        let actual: Vec<&str> = LocalToolDetector::KNOWN_SPECS.iter().map(|s| s.id).collect();
        let unique: HashSet<&str> = actual.iter().copied().collect();
        assert_eq!(unique.len(), actual.len(), "duplicate tool spec ids");
        for required in [
            "claude-code",
            "claude-desktop",
            "antigravity",
            "opencode",
            "goose",
            "grok-build",
            "codex",
            "pi",
            "omp",
            "t3-desktop",
            "prime-agent",
            "fx",
            "hermes",
            "aider",
            "cline",
            "continue",
            "zed",
        ] {
            assert!(actual.contains(&required), "missing known tool {required}");
        }
        assert_eq!(LocalToolDetector::spec_by_id("codex").map(|s| s.name), Some("ChatGPT"));
        assert_eq!(LocalToolDetector::spec_by_id("antigravity").map(|s| s.name), Some("Antigravity"));
        assert_eq!(LocalToolDetector::spec_by_id("pi").map(|s| s.name), Some("Pi"));
    }
    #[test]
    fn wire_and_unwire_preserves_existing_user_settings_and_supports_windows_profiles() { let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "a".repeat(64)));
        let claude_path = home.join(".claude/settings.json"); storage::write_owner_only_atomically(&claude_path,
            br#"{"theme":"dark","env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com","CUSTOM_FLAG":"keep"}}"#,).unwrap();
        let claude = mk_tool("claude-code", "Claude Code", "/usr/local/bin/claude"); let out = AgentAutoWirer::wire(&claude, base_url, openai_url, &api_key, home, None).unwrap();
        assert_eq!(out.mode, WiringMode::NativeConfig); assert!(AgentAutoWirer::is_wired("claude-code", base_url, openai_url, home));
        assert_eq!(AgentAutoWirer::wired_api_key("claude-code", home).as_deref(), Some(api_key.as_str())); assert!(AgentAutoWirer::unwire("claude-code", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("claude-code", base_url, openai_url, home)); let restored = read_json_object(&claude_path).unwrap();
        assert_eq!((&restored["theme"], &restored["env"]["CUSTOM_FLAG"], &restored["env"]["ANTHROPIC_BASE_URL"]), (&json!("dark"), &json!("keep"), &json!("https://api.anthropic.com")));
        assert!(restored["env"].get("ANTHROPIC_API_KEY").is_none()); let codex = mk_tool("codex", "Codex", r"C:\Users\dev\AppData\Roaming\npm\codex.cmd");
        let codex_out = AgentAutoWirer::wire_with_shell(&codex, base_url, openai_url, &api_key, home, None, TargetShell::Windows).unwrap();
        assert!(codex_out.launch_hint.unwrap().contains(".ps1")); assert!(home.join(".cloak/agents/codex.ps1").exists() && home.join(".cloak/agents/codex.cmd").exists());
        assert!(AgentAutoWirer::is_wired("codex", base_url, openai_url, home)); assert_eq!(AgentAutoWirer::wired_api_key("codex", home).as_deref(), Some(api_key.as_str()));
        assert!(AgentAutoWirer::unwire("codex", home, None).unwrap()); assert!(!home.join(".cloak/agents/codex.ps1").exists() && !home.join(".cloak/agents/codex.cmd").exists());
        assert!(!AgentAutoWirer::is_wired("codex", base_url, openai_url, home));
        for spec in LocalToolDetector::KNOWN_SPECS {
            let bin = spec.binaries.first().copied().unwrap_or(spec.id);
            let tool = mk_tool(spec.id, spec.name, &format!("/usr/local/bin/{bin}"));
            AgentAutoWirer::wire(&tool, base_url, openai_url, &api_key, home, None).unwrap();
            assert!(AgentAutoWirer::is_wired(spec.id, base_url, openai_url, home), "{} wired", spec.id);
            assert!(AgentAutoWirer::unwire(spec.id, home, None).unwrap(), "{} unwire", spec.id);
            assert!(!AgentAutoWirer::is_wired(spec.id, base_url, openai_url, home), "{} unwired", spec.id); } let detect_home = tempfile::tempdir().unwrap();
        fs::create_dir_all(detect_home.path().join(".gemini/antigravity")).unwrap(); fs::create_dir_all(detect_home.path().join(".pi/agent")).unwrap();
        let detected = LocalToolDetector::detect_installed(detect_home.path(), base_url, openai_url, Some(&[]), true);
        assert!(detected.iter().any(|t| t.id == "antigravity" && t.name == "Antigravity")); assert!(detected.iter().any(|t| t.id == "pi" && t.name == "Pi")); }
    #[test]
    fn parses_wsl2_probe_output() {
        let found = LocalToolDetector::parse_wsl_probe_output("claude-code=/home/dev/.local/bin/claude\ncodex=/usr/local/bin/codex\nunknown=/bin/foo\n");
        assert_eq!(found.len(), 2); assert!(found[0].id == "claude-code" && found[0].wsl && found[1].id == "codex" && found[1].wsl); }
    #[test]
    fn linux_search_paths_and_desktop_config_discovery() { let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        for rel in [".nvm/versions/node/v22.14.0/bin", ".config/Code", ".config/Cursor", ".config/Windsurf", ".config/Zed", ".config/goose"] {
            fs::create_dir_all(home.join(rel)).unwrap(); } let dirs = LocalToolDetector::linux_search_directories(home); for expected in [
            home.join(".cargo/bin"), home.join(".npm-global/bin"), home.join(".local/bin"), home.join(".nvm/versions/node/v22.14.0/bin"), PathBuf::from("/snap/bin"),
            home.join(".local/share/flatpak/exports/bin"), PathBuf::from("/var/lib/flatpak/exports/bin"),] { assert!(dirs.contains(&expected)); }
        let ids: Vec<&str> = LocalToolDetector::detect_linux_desktop_configs(home).into_iter().map(|(id, _)| id).collect();
        for expected in ["vscode", "cursor", "windsurf", "zed", "goose"] { assert!(ids.contains(&expected)); } }
    #[test]
    fn fish_shell_profile_wire_and_unwire_is_idempotent_and_preserves_user_lines() { let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "b".repeat(64)));
        let fish_conf = AgentAutoWirer::fish_conf_path(home); storage::write_owner_only_atomically(&fish_conf, b"set -gx CUSTOM_USER_FLAG 1\n").unwrap();
        let aider = mk_tool("aider", "Aider", "/home/dev/.local/bin/aider"); let hermes = mk_tool("hermes", "Hermes", "/home/dev/.cargo/bin/hermes");
        let out1 = AgentAutoWirer::wire_with_shell(&aider, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap();
        assert!(out1.launch_hint.as_deref().unwrap().contains("aider.fish")); let first = fs::read_to_string(&fish_conf).unwrap();
        AgentAutoWirer::wire_with_shell(&aider, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap(); let second = fs::read_to_string(&fish_conf).unwrap();
        assert_eq!(first, second); assert_eq!(second.matches("# >>> cloak-managed:aider >>>").count(), 1); assert!(second.contains("set -gx CUSTOM_USER_FLAG 1"));
        assert!(AgentAutoWirer::is_wired("aider", base_url, openai_url, home)); assert_eq!(AgentAutoWirer::wired_api_key("aider", home).as_deref(), Some(api_key.as_str()));
        AgentAutoWirer::wire_with_shell(&hermes, base_url, openai_url, &api_key, home, None, TargetShell::Fish).unwrap(); let both = fs::read_to_string(&fish_conf).unwrap();
        assert!(both.contains("# >>> cloak-managed:aider >>>") && both.contains("# >>> cloak-managed:hermes >>>")); assert!(AgentAutoWirer::unwire("aider", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("aider", base_url, openai_url, home)); assert!(AgentAutoWirer::is_wired("hermes", base_url, openai_url, home));
        let after_aider = fs::read_to_string(&fish_conf).unwrap();
        assert!(!after_aider.contains("cloak-managed:aider") && after_aider.contains("# >>> cloak-managed:hermes >>>") && after_aider.contains("set -gx CUSTOM_USER_FLAG 1"));
        assert!(AgentAutoWirer::unwire("hermes", home, None).unwrap()); assert!(!AgentAutoWirer::unwire("hermes", home, None).unwrap());
        assert_eq!(fs::read_to_string(&fish_conf).unwrap().trim(), "set -gx CUSTOM_USER_FLAG 1"); let clean_home = tempfile::tempdir().unwrap();
        AgentAutoWirer::wire_with_shell(&aider, base_url, openai_url, &api_key, clean_home.path(), None, TargetShell::Fish).unwrap();
        let clean_fish = AgentAutoWirer::fish_conf_path(clean_home.path()); assert!(clean_fish.exists());
        assert!(AgentAutoWirer::unwire("aider", clean_home.path(), None).unwrap()); assert!(!clean_fish.exists()); }
    #[test]
    fn codex_uses_responses_wire_api_and_native_context_mcp_roundtrips() { let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "c".repeat(64)));
        let codex = mk_tool("codex", "ChatGPT", "/usr/local/bin/codex"); AgentAutoWirer::wire(&codex, base_url, openai_url, &api_key, home, None).unwrap();
        let cfg = fs::read_to_string(home.join(".codex/config.toml")).unwrap(); assert!(cfg.contains("wire_api = \"responses\"")); assert!(!cfg.contains("wire_api = \"chat\""));
        let mcp_url = "http://127.0.0.1:8742/v1/context/mcp";
        for id in ["antigravity", "claude-code", "opencode", "codex", "grok-build", "goose", "zed", "cline", "continue", "pi", "prime-agent"] {
            assert!(AgentAutoWirer::supports_native_context_mcp(id), "{id} native mcp");
            let out = AgentAutoWirer::wire_context_mcp(id, id, mcp_url, &api_key, home, None).unwrap(); assert!(!out.config_path.is_empty());
            assert!(AgentAutoWirer::is_context_mcp_wired(id, mcp_url, home), "{id} mcp wired");
            assert!(AgentAutoWirer::unwire_context_mcp(id, home, None).unwrap(), "{id} mcp unwire");
            assert!(!AgentAutoWirer::is_context_mcp_wired(id, mcp_url, home), "{id} mcp unwired");
        }
        let ws = home.join("ws/task-42");
        let claude = mk_tool("claude-code", "Claude Code", "/usr/local/bin/claude");
        let plan = build_harness_launch_plan(&claude, &ws, "Solve task 42", "task-42", 8742, None);
        assert_eq!(plan.mode, HarnessLaunchMode::CliTerminal);
        assert_eq!(plan.env.get("CLOAK_TASK_ID").map(String::as_str), Some("task-42"));
        assert!(plan.shell_command.contains("CLOAK_TASK_ID='task-42'"));
        let custom = build_harness_launch_plan(&claude, &ws, "Solve task 42", "task-42", 8742, Some("my-agent --cwd {workspace} --task {task_id}"));
        assert_eq!(custom.mode, HarnessLaunchMode::CustomCommand);
        assert!(custom.shell_command.contains("my-agent --cwd") && custom.shell_command.contains("--task task-42")); }
    #[test]
    fn prime_agent_pi_and_fx_export_accurate_pinned_model_limits_and_modalities() { let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "d".repeat(64))); let spec = ConnectedAppModelSpec {
            model_id: "cloak".into(), display_name: "Qwen3 8B Q4_K_M".into(), artifact_id: "hf-qwen-qwen3-8b-gguf-abc123".into(), source_revision: Some("abc123def456".into()),
            context_window: 32_768, max_output_tokens: 8_192, input_modalities: vec!["text".into(), "image".into()], supports_tool_use: false, supports_json_schema: true,
            verified_checks: vec!["basic_response".into(), "json_fixture".into()],
            evidence_note: "Declared context 32768 tokens; passed checks: basic_response, json_fixture.".into(), };
        let prime = mk_tool("prime-agent", "Prime Agent", "/usr/local/bin/prime-agent");
        AgentAutoWirer::wire_with_model_spec(&prime, base_url, openai_url, &api_key, home, None, TargetShell::Unix, Some(&spec)).unwrap();
        let prime_json: Value = serde_json::from_str(&fs::read_to_string(home.join(".prime/agent/models.json")).unwrap()).unwrap();
        let m = &prime_json["providers"]["cloak"]["models"][0]; assert_eq!(m["contextWindow"], 32_768); assert_eq!(m["maxTokens"], 8_192);
        assert_eq!(m["input"], json!(["text", "image"])); assert_eq!(m["supportsToolUse"], false); assert_eq!(m["supportsJsonSchema"], true);
        assert_eq!(m["pinnedArtifactId"], "hf-qwen-qwen3-8b-gguf-abc123"); let fx = mk_tool("fx", "fx", "/usr/local/bin/fx");
        AgentAutoWirer::wire_with_model_spec(&fx, base_url, openai_url, &api_key, home, None, TargetShell::Unix, Some(&spec)).unwrap();
        let fx_json: Value = serde_json::from_str(&fs::read_to_string(home.join(".fx/settings.json")).unwrap()).unwrap();
        assert_eq!(fx_json["providers"]["cloak"]["model_defaults"]["context_window"], 32_768);
        assert_eq!(fx_json["providers"]["cloak"]["model_defaults"]["supports_tool_use"], false); }
    #[test]
    fn jsonc_settings_preserved_malformed_fails_closed_and_backup_never_deleted() { let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        let (base_url, openai_url, api_key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "d".repeat(64)));
        let opencode_cfg = home.join(".config/opencode/opencode.json");
        let original_jsonc = "// User custom OpenCode JSONC\n{\n  /* Keep my theme & provider */\n  \"theme\": \"solarized\",\n  \"provider\": {\n    \"custom\": { \"name\": \"MyLocal\", },\n  },\n}\n";
        storage::write_owner_only_atomically(&opencode_cfg, original_jsonc.as_bytes()).unwrap(); let opencode = mk_tool("opencode", "OpenCode", "/usr/local/bin/opencode");
        AgentAutoWirer::wire(&opencode, base_url, openai_url, &api_key, home, None).unwrap(); let wired_obj = read_json_object(&opencode_cfg).unwrap();
        assert_eq!(wired_obj["theme"], json!("solarized")); assert_eq!(wired_obj["provider"]["custom"]["name"], json!("MyLocal"));
        assert!(wired_obj["provider"].get("cloak").is_some()); let backup_path = home.join(".cloak/agent-backups/opencode.json"); assert!(backup_path.exists());
        assert!(AgentAutoWirer::unwire("opencode", home, None).unwrap()); assert!(!AgentAutoWirer::unwire("opencode", home, None).unwrap());
        assert!(backup_path.exists(), "backup file must be preserved on disconnect"); assert_eq!(fs::read_to_string(&opencode_cfg).unwrap(), original_jsonc);
        // Malformed JSON must fail closed instead of wiping existing user settings.
        let broken_claude = home.join(".claude/settings.json"); storage::write_owner_only_atomically(&broken_claude, b"{ \"theme\": \"dark\", broken").unwrap();
        let claude = mk_tool("claude-code", "Claude Code", "/usr/local/bin/claude"); assert!(AgentAutoWirer::wire(&claude, base_url, openai_url, &api_key, home, None).is_err());
        assert_eq!(fs::read_to_string(&broken_claude).unwrap(), "{ \"theme\": \"dark\", broken"); }
    #[test]
    fn prime_agent_emits_active_route_metadata_syncs_idempotently_and_preserves_siblings() {
        let home_dir = tempfile::tempdir().unwrap(); let home = home_dir.path();
        let (base, openai, key) = ("http://127.0.0.1:8742", "http://127.0.0.1:8742/v1", format!("cloak-{}", "p".repeat(64)));
        let target = home.join(".prime/agent/models.json");
        storage::write_owner_only_atomically(&target, br#"{"providers":{"custom":{"baseUrl":"https://x.test/v1","apiKey":"keep"}}}"#).unwrap();
        let tool = mk_tool("prime-agent", "Prime Agent", "/usr/local/bin/prime-agent");
        let local_prof = PrimeModelProfile::from_route_and_model(DoorRoute::Local, Some("qwen35-4b-vmlx"), None);
        AgentAutoWirer::wire_with_options(&tool, base, openai, &key, home, None, TargetShell::Unix, Some(&local_prof)).unwrap();
        let doc = read_json_object(&target).unwrap(); assert_eq!(doc["providers"]["custom"]["apiKey"], "keep");
        let m = &doc["providers"]["cloak"]["models"][0];
        assert_eq!((m["id"].as_str(), m["contextWindow"].as_u64(), m["maxTokens"].as_u64(), m["reasoning"].as_bool()), (Some("cloak"), Some(32_768), Some(8_192), Some(true)));
        assert_eq!(m["input"], json!(["text", "image"]));
        assert_eq!((m["compat"]["supportsStore"].as_bool(), m["compat"]["sendSessionAffinityHeaders"].as_bool(), m["compat"]["supportsLongCacheRetention"].as_bool(), m["compat"]["maxTokensField"].as_str()), (Some(false), Some(false), Some(false), Some("max_tokens")));
        assert!(!AgentAutoWirer::sync_prime_agent_profile(openai, &local_prof, home, None).unwrap());
        let near_prof = PrimeModelProfile::from_route_and_model(DoorRoute::Near, Some("z-ai/glm-5.3-flash"), None);
        assert!(AgentAutoWirer::sync_prime_agent_profile(openai, &near_prof, home, None).unwrap());
        let doc2 = read_json_object(&target).unwrap(); assert_eq!(doc2["providers"]["cloak"]["apiKey"], key);
        assert_eq!(doc2["providers"]["cloak"]["models"][0]["contextWindow"], 1_048_576);
        assert_eq!(doc2["providers"]["cloak"]["models"][0]["compat"]["supportsReasoningEffort"], false);
        let unsafe_prof = PrimeModelProfile { name: "".into(), context_window: 0, max_tokens: 999_999, reasoning: false, input: vec![], compat: PrimeModelCompat { supports_store: true, send_session_affinity_headers: true, supports_long_cache_retention: true, max_tokens_field: "bogus".into(), ..PrimeModelCompat::cloak_default(false) } }.sanitized();
        assert_eq!((unsafe_prof.context_window, unsafe_prof.max_tokens, unsafe_prof.compat.supports_store, unsafe_prof.compat.send_session_affinity_headers, unsafe_prof.compat.max_tokens_field.as_str()), (4_096, 2_048, false, false, "max_tokens"));
        assert!(AgentAutoWirer::unwire("prime-agent", home, None).unwrap());
        assert_eq!(read_json_object(&target).unwrap()["providers"]["custom"]["apiKey"], "keep");
        assert!(!AgentAutoWirer::sync_prime_agent_profile(openai, &near_prof, home, None).unwrap()); }

    #[test]
    fn continue_yaml_mcp_sequence_matches_zero_indented_existing_entries() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let cfg_path = home.join(".continue/config.yaml");
        let original = "name: My Assistant\nmcpServers:\n- name: existing\n  command: /usr/bin/foo\nmodels:\n  - name: local\n";
        storage::write_owner_only_atomically(&cfg_path, original.as_bytes()).unwrap();

        let mcp_url = "http://127.0.0.1:8742/v1/context/mcp";
        let api_key = format!("cloak-{}", "e".repeat(64));
        AgentAutoWirer::wire_context_mcp("continue", "Continue", mcp_url, &api_key, home, None)
            .unwrap();
        let wired = fs::read_to_string(&cfg_path).unwrap();
        let expected_prefix = format!(
            "mcpServers:\n{}\n- name: {}\n  command:",
            AgentAutoWirer::MCP_MANAGED_START,
            AgentAutoWirer::CONTEXT_MCP_SERVER_NAME,
        );
        assert!(
            wired.contains(&expected_prefix),
            "expected 0-indented sequence entry to match sibling '- name: existing', got:\n{wired}"
        );
        assert!(wired.contains("\n- name: existing\n  command: /usr/bin/foo\n"));

        // Re-wiring stays idempotent with matching 0-space indent.
        AgentAutoWirer::wire_context_mcp("continue", "Continue", mcp_url, &api_key, home, None)
            .unwrap();
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), wired);

        // Unwiring restores the original file cleanly.
        assert!(AgentAutoWirer::unwire_context_mcp("continue", home, None).unwrap());
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), original);
    }
}
