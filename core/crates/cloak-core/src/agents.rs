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
const fn tool_spec(
    id: &'static str, name: &'static str, binaries: &'static [&'static str], mac_app_bundles: &'static [&'static str],
    windows_app_rel_paths: &'static [&'static str], linux_config_rel_paths: &'static [&'static str],
    config_rel_paths: &'static [&'static str],
) -> ToolSpec {
    ToolSpec { id, name, binaries, mac_app_bundles, windows_app_rel_paths, linux_config_rel_paths, config_rel_paths }
}
impl LocalToolDetector {
    pub const KNOWN_SPECS: &'static [ToolSpec] = &[
        cli_tool("claude-code", "Claude Code", &["claude"]),
        tool_spec("claude-desktop", "Claude Desktop", &[], &["/Applications/Claude.app"],
            &[r"AppData\Local\AnthropicClaude\Claude.exe"], &[".config/Claude"],
            &["Library/Application Support/Claude", ".config/Claude"]),
        tool_spec("antigravity", "Antigravity", &["agy", "antigravity"],
            &["/Applications/Antigravity.app", "/Applications/Antigravity IDE.app"],
            &[r"AppData\Local\Programs\Antigravity\Antigravity.exe", r"AppData\Local\Programs\Antigravity IDE\Antigravity IDE.exe"],
            &[".gemini/antigravity", ".config/Antigravity"], &[".gemini/antigravity"]),
        cli_tool("droid", "Factory Droid", &["droid"]),
        cli_tool("gemini-cli", "Gemini CLI", &["gemini"]),
        tool_spec("vscode", "VS Code", &["code"], &["/Applications/Visual Studio Code.app"],
            &[r"AppData\Local\Programs\Microsoft VS Code\Code.exe"], &[], &[]),
        tool_spec("opencode", "OpenCode", &["opencode"], &["/Applications/OpenCode.app"],
            &[r"AppData\Local\Programs\OpenCode\OpenCode.exe"], &[], &[]),
        tool_spec("goose", "Goose", &["goose"], &["/Applications/Goose.app"], &[], &[".config/goose"], &[]),
        tool_spec("grok-build", "Grok Build", &["grok", "grok-build"],
            &["/Applications/Grok Build.app"], &[r"AppData\Local\Programs\Grok Build\Grok Build.exe"],
            &[".grok"], &[]),
        tool_spec("cursor", "Cursor", &["cursor", "cursor-agent"], &["/Applications/Cursor.app"],
            &[r"AppData\Local\Programs\cursor\Cursor.exe"], &[".config/Cursor"], &[]),
        tool_spec("codex", "ChatGPT", &["codex"], &["/Applications/ChatGPT.app", "/Applications/Codex.app"],
            &[r"AppData\Local\Programs\Codex\Codex.exe"], &[".codex"], &[".codex"]),
        tool_spec("pi", "Pi", &["pi"], &[], &[], &[".pi/agent"], &[".pi/agent"]),
        tool_spec("omp", "Oh My Pi", &["omp"], &[], &[], &[".omp/agent"], &[".omp/agent"]),
        tool_spec("t3-desktop", "T3 Desktop", &["t3", "t3code"],
            &["/Applications/T3 Code.app", "/Applications/T3 Desktop.app"],
            &[r"AppData\Local\Programs\T3 Code\T3 Code.exe", r"AppData\Local\Programs\T3 Desktop\T3 Desktop.exe"],
            &[".t3", ".config/T3 Code", ".config/t3-code"], &[".t3", "Library/Application Support/T3 Code"]),
        cli_tool("prime-agent", "Prime Agent", &["prime-agent"]),
        cli_tool("fx", "fx (Vercel Labs)", &["fx"]),
        tool_spec("hermes", "Hermes", &["hermes", "hermes-light"],
            &["/Applications/Hermes.app", "/Applications/Hermes Agent.app", "/Applications/Hermes Light.app"],
            &[r"AppData\Local\Programs\Hermes\Hermes.exe", r"AppData\Local\Programs\Hermes Agent\Hermes Agent.exe",
              r"AppData\Local\Programs\Hermes Light\Hermes Light.exe"],
            &[".hermes", ".config/Hermes"], &[".hermes"]),
        cli_tool("aider", "Aider", &["aider"]),
        tool_spec("cline", "Cline", &["cline"], &[], &[],
            &[".config/Code/User/globalStorage/saoudrizwan.claude-dev",
              ".config/Cursor/User/globalStorage/saoudrizwan.claude-dev",
              ".config/Windsurf/User/globalStorage/saoudrizwan.claude-dev"], &[]),
        cli_tool("continue", "Continue", &["cn", "continue"]),
        tool_spec("zed", "Zed", &["zed"], &["/Applications/Zed.app"],
            &[r"AppData\Local\Programs\Zed\Zed.exe"], &[".config/zed", ".config/Zed"], &[]),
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
            home.join(".cargo/bin"), home.join(".gemini/antigravity/bin"), home.join(".opencode/bin"),];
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
    fn first_match(
        spec: &ToolSpec,
        dirs: &[PathBuf],
        home: &Path,
        check_app_bundles: bool,
    ) -> Option<String> {
        for dir in dirs {
            for bin in spec.binaries {
                if let Some(found) = find_executable_in_dir(dir, bin) {
                    return Some(found.to_string_lossy().into_owned());
                }
            }
        }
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
            default_subagent_model: Some(DEFAULT_CODEX_LOCAL_MODEL.into()),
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
    #[serde(skip)]
    pub codex_missing_profile: Option<&'static str>,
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
    tool: &DetectedCodingTool, workspace_path: &Path, prompt_seed: &str,
    task_id: &str, door_port: u16, custom_template: Option<&str>,
) -> HarnessLaunchPlan {
    let ws = workspace_path.to_string_lossy().into_owned();
    let mut env = BTreeMap::from([
        ("CLOAK_TASK_ID".into(), task_id.to_string()), ("CLOAK_DOOR_PORT".into(), door_port.to_string()),
        ("CLOAK_DOOR_URL".into(), format!("http://127.0.0.1:{door_port}")), ("CLOAK_WORKSPACE".into(), ws.clone()),
    ]);
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mk = |mode, command: String, args, env, shell_command| HarnessLaunchPlan {
        tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode, command, args,
        cwd: ws.clone(), env, clipboard_prompt: Some(prompt_seed.into()), shell_command,
    };
    if let Some(tpl) = custom_template.map(str::trim).filter(|s| !s.is_empty()) {
        let rendered = tpl.replace("{workspace}", &ws)
            .replace("{brief}", &workspace_path.join("TASK_BRIEF.md").to_string_lossy())
            .replace("{task_id}", task_id).replace("{prompt}", prompt_seed);
        return mk(HarnessLaunchMode::CustomCommand, "sh".into(), vec!["-lc".into(), rendered.clone()], env, rendered);
    }
    let bin = if tool.path.trim().is_empty() { tool.id.as_str() } else { tool.path.as_str() };
    let is_gui = bin.ends_with(".app") || (bin.to_ascii_lowercase().ends_with(".exe")
        && matches!(tool.id.as_str(), "grok-build" | "cursor" | "antigravity" | "zed" | "claude-desktop" | "t3-desktop"));
    if is_gui {
        let (cmd, args, shell) = if cfg!(target_os = "macos") {
            ("open".into(), vec!["-a".into(), bin.into(), ws.clone()], format!("open -a {} {}", quote(bin), quote(&ws)))
        } else {
            (bin.into(), vec![ws.clone()], format!("{} {}", quote(bin), quote(&ws)))
        };
        return mk(HarnessLaunchMode::GuiFolder, cmd, args, env, shell);
    }
    let args: Vec<String> = match tool.id.as_str() {
        "claude-code" => vec!["--add-dir".into(), ws.clone(), prompt_seed.into()],
        "codex" => vec!["-C".into(), ws.clone(), "-c".into(), "model_provider=cloak".into(), prompt_seed.into()],
        "goose" => vec!["session".into()],
        "pi" | "omp" | "prime-agent" => vec!["--provider".into(), "cloak".into(), "--model".into(), "cloak".into()],
        "fx" => vec!["--provider".into(), "cloak".into()],
        "hermes" => vec!["chat".into(), "-q".into(), prompt_seed.into()],
        "aider" => vec!["--model".into(), "openai/cloak".into(), "--message".into(), prompt_seed.into()],
        _ => vec![ws.clone()],
    };
    env.insert("CLOAK_ENV_PROFILE".into(), format!("~/.cloak/agents/{}.env", tool.id));
    let cmd_line = std::iter::once(quote(bin)).chain(args.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ");
    let shell_cmd = format!("cd {} && CLOAK_TASK_ID={} {cmd_line}", quote(&ws), quote(task_id));
    mk(HarnessLaunchMode::CliTerminal, bin.into(), args, env, shell_cmd)
}
#[derive(Debug, Error)] pub enum AgentError { #[error("Cloak couldn't change that app's settings file. Close the app, then try again.")] Io(#[from] std::io::Error),
    #[error("That app's settings file couldn't be read. Fix or remove it, then try again.")] Json(#[from] serde_json::Error), #[error("{0}")] Policy(String), }
#[derive(Debug, Serialize, Deserialize)]
struct JsonBackup {
    existed: bool,
    previous_values: BTreeMap<String, Option<String>>,
    #[serde(default)]
    written_digest: Option<String>,
    #[serde(default)]
    consumed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct TextBackup {
    existed: bool,
    previous_content: Option<String>,
    #[serde(default)]
    written_digest: Option<String>,
    #[serde(default)]
    consumed: bool,
}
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
            DoorRoute::Dolphin => Some("dolphin"),
            DoorRoute::Fireworks => Some("fireworks"),
            DoorRoute::Lutheos => Some("lutheos"),
            DoorRoute::Morph => Some("morph"),
            DoorRoute::Fluence => Some("fluence"),
            DoorRoute::OffRouter => Some("offrouter"),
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
struct JsonProviderWiring {
    id: &'static str, rel_path: &'static str, section: &'static str,
    url_keys: &'static [&'static str], key_keys: &'static [&'static str],
}
const fn jpw(
    id: &'static str, rel_path: &'static str, section: &'static str,
    url_keys: &'static [&'static str], key_keys: &'static [&'static str],
) -> JsonProviderWiring {
    JsonProviderWiring { id, rel_path, section, url_keys, key_keys }
}
const JSON_PROVIDER_WIRINGS: &[JsonProviderWiring] = &[
    jpw("opencode", ".config/opencode/opencode.json", "provider",
        &["provider", "cloak", "options", "baseURL"], &["provider", "cloak", "options", "apiKey"]),
    jpw("pi", ".pi/agent/models.json", "providers", &["providers", "cloak", "baseUrl"], &["providers", "cloak", "apiKey"]),
    jpw("prime-agent", ".prime/agent/models.json", "providers", &["providers", "cloak", "baseUrl"], &["providers", "cloak", "apiKey"]),
    jpw("fx", ".fx/settings.json", "providers", &["providers", "cloak", "base_url"], &[]),
];

#[derive(Clone, Copy)]
enum JsonMcpKind {
    HttpTyped,
    Antigravity,
    GeminiCli,
    Droid,
    Cline,
    OpenCodeRemote,
    StdioClaudeDesktop,
    StdioZed,
    LocalBridge,
}
struct JsonMcpSpec { id: &'static str, rel_path: &'static str, section: &'static str, kind: JsonMcpKind }
const fn jmcp(id: &'static str, rel_path: &'static str, section: &'static str, kind: JsonMcpKind) -> JsonMcpSpec {
    JsonMcpSpec { id, rel_path, section, kind }
}
const JSON_MCP_SPECS: &[JsonMcpSpec] = &[
    jmcp("claude-code", ".claude.json", "mcpServers", JsonMcpKind::HttpTyped),
    jmcp("claude-desktop", "", "mcpServers", JsonMcpKind::StdioClaudeDesktop),
    jmcp("omp", ".omp/agent/mcp.json", "mcpServers", JsonMcpKind::HttpTyped),
    jmcp("antigravity", ".gemini/config/mcp_config.json", "mcpServers", JsonMcpKind::Antigravity),
    jmcp("gemini-cli", ".gemini/settings.json", "mcpServers", JsonMcpKind::GeminiCli),
    jmcp("droid", ".factory/mcp.json", "mcpServers", JsonMcpKind::Droid),
    jmcp("vscode", "", "servers", JsonMcpKind::LocalBridge),
    jmcp("opencode", ".config/opencode/opencode.json", "mcp", JsonMcpKind::OpenCodeRemote),
    jmcp("cursor", ".cursor/mcp.json", "mcpServers", JsonMcpKind::HttpTyped),
    jmcp("cline", ".cline/data/settings/cline_mcp_settings.json", "mcpServers", JsonMcpKind::Cline),
    jmcp("t3-desktop", ".t3/userdata/settings.json", "mcpServers", JsonMcpKind::LocalBridge),
    jmcp("pi", ".pi/agent/mcp.json", "mcpServers", JsonMcpKind::HttpTyped),
    jmcp("prime-agent", ".prime/agent/mcp.json", "mcpServers", JsonMcpKind::HttpTyped),
    jmcp("zed", ".config/zed/settings.json", "context_servers", JsonMcpKind::StdioZed),
];

fn editor_data_dir(home: &Path) -> PathBuf {
    let dir = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else if cfg!(windows) {
        "AppData/Roaming"
    } else {
        ".config"
    };
    home.join(dir)
}

impl JsonMcpSpec {
    fn find(id: &str) -> Option<&'static Self> { JSON_MCP_SPECS.iter().find(|s| s.id == id) }
    fn target_path(&self, home: &Path) -> PathBuf {
        match self.id {
            "claude-desktop" => claude_desktop_config_path(home),
            "vscode" => editor_data_dir(home).join("Code/User/mcp.json"),
            "cline" => {
                let cli = home.join(self.rel_path);
                if cli.is_file() { return cli; }
                ["Code", "Cursor", "Windsurf"].iter()
                    .map(|app| editor_data_dir(home).join(app).join("User/globalStorage/saoudrizwan.claude-dev"))
                    .find(|p| p.is_dir())
                    .map(|p| p.join("settings/cline_mcp_settings.json"))
                    .unwrap_or(cli)
            }
            _ => home.join(self.rel_path),
        }
    }
}

fn resolve_backups(home: &Path, backup_dir: Option<&Path>) -> PathBuf {
    backup_dir.map(Path::to_path_buf).unwrap_or_else(|| home.join(".cloak/agent-backups"))
}
fn file_has_marked_url(path: &Path, marker: &str, url: &str) -> bool {
    fs::read_to_string(path).is_ok_and(|t| t.contains(marker) && t.contains(url))
}
fn has_env_profile_url(tool_id: &str, base_url: &str, openai_base_url: &str, home: &Path) -> bool {
    AGENT_EXTS.iter().any(|ext| {
        fs::read_to_string(home.join(format!(".cloak/agents/{tool_id}.{ext}")))
            .is_ok_and(|t| t.contains(openai_base_url) || t.contains(base_url))
    })
}
fn is_gui_tool_path(path: &str, exe_suffixes: &[&str], substrs: &[&str]) -> bool {
    let low = path.to_ascii_lowercase();
    path.ends_with(".app") || exe_suffixes.iter().any(|s| low.ends_with(s)) || substrs.iter().any(|s| path.contains(s))
}

pub struct AgentAutoWirer;
impl AgentAutoWirer {
    const MANAGED_START: &'static str = "# >>> cloak-managed >>>";
    const MANAGED_END: &'static str = "# <<< cloak-managed <<<";
    pub const CONTEXT_MCP_SERVER_NAME: &'static str = "cloak-context";
    const MCP_MANAGED_START: &'static str = "# >>> cloak-context-mcp >>>";
    const MCP_MANAGED_END: &'static str = "# <<< cloak-context-mcp <<<";

    pub fn is_wired(tool_id: &str, base_url: &str, openai_base_url: &str, home: &Path) -> bool {
        if let Some(spec) = JSON_PROVIDER_WIRINGS.iter().find(|s| s.id == tool_id) {
            return json_str_at(&home.join(spec.rel_path), spec.url_keys).as_deref() == Some(openai_base_url);
        }
        match tool_id {
            "claude-code" => json_str_at(&home.join(".claude/settings.json"), &["env", "ANTHROPIC_BASE_URL"]).as_deref() == Some(base_url),
            "omp" => file_has_marked_url(&home.join(".omp/agent/models.yml"), Self::MANAGED_START, openai_base_url),
            "claude-desktop" => has_env_profile_url("claude-desktop", base_url, openai_base_url, home),
            "goose" => file_has_marked_url(&goose_config_path(home, TargetShell::current()), Self::MANAGED_START, base_url),
            "codex" => codex_block_has_url(
                &home.join(".codex/config.toml"),
                Self::MANAGED_START,
                Self::MANAGED_END,
                openai_base_url,
            ),
            "hermes" => crate::hermes::is_hermes_wired(base_url, openai_base_url, home),
            _ => has_env_profile_url(tool_id, base_url, openai_base_url, home)
                || fs::read_to_string(Self::fish_conf_path(home))
                    .is_ok_and(|t| t.contains(&fish_block_start(tool_id)) && (t.contains(openai_base_url) || t.contains(base_url))),
        }
    }

    pub fn wired_api_key(tool_id: &str, home: &Path) -> Option<String> {
        let non_empty = |o: Option<String>| o.filter(|s| !s.is_empty());
        let env_key = |id: &str| AGENT_EXTS.iter().find_map(|ext| {
            extract_api_key_from_env_text(&fs::read_to_string(home.join(format!(".cloak/agents/{id}.{ext}"))).ok()?)
        });
        if let Some(spec) = JSON_PROVIDER_WIRINGS.iter().find(|s| s.id == tool_id && !s.key_keys.is_empty()) {
            return non_empty(json_str_at(&home.join(spec.rel_path), spec.key_keys));
        }
        match tool_id {
            "claude-code" => non_empty(json_str_at(&home.join(".claude/settings.json"), &["env", "ANTHROPIC_API_KEY"])),
            "omp" => extract_omp_api_key(&home.join(".omp/agent/models.yml")),
            "goose" => fs::read_to_string(goose_config_path(home, TargetShell::current())).ok()?.lines().find_map(|l| {
                let r = l.trim().strip_prefix("OPENAI_API_KEY:")?.trim().trim_matches(['"', '\'']);
                (!r.is_empty()).then(|| r.to_string())
            }),
            "codex" => {
                let target = home.join(".codex/config.toml");
                extract_codex_api_key(&target)
                    .or_else(|| env_key("codex"))
                    .or_else(|| Self::context_mcp_key(tool_id, home))
            }
            "t3-desktop-mcp" => Self::context_mcp_key("t3-desktop", home),
            "vscode-mcp" => Self::context_mcp_key("vscode", home),
            "grok-build" => env_key(tool_id).or_else(|| Self::context_mcp_key(tool_id, home)),
            "hermes" => crate::hermes::wired_hermes_api_key(home).or_else(|| env_key("hermes")),
            _ => env_key(tool_id),
        }
    }

    pub fn wire(
        tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path, backup_dir: Option<&Path>,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, TargetShell::current(), None, None)
    }
    pub fn wire_with_shell(
        tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str,
        home: &Path, backup_dir: Option<&Path>, shell: TargetShell,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, None, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn wire_with_model_spec(
        tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str,
        home: &Path, backup_dir: Option<&Path>, shell: TargetShell, model_spec: Option<&ConnectedAppModelSpec>,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, model_spec, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn wire_with_options(
        tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str,
        home: &Path, backup_dir: Option<&Path>, shell: TargetShell, prime_model: Option<&PrimeModelProfile>,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_all_options(tool, base_url, openai_base_url, api_key, home, backup_dir, shell, None, prime_model)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn wire_with_all_options(
        tool: &DetectedCodingTool, base_url: &str, openai_base_url: &str, api_key: &str, home: &Path,
        backup_dir: Option<&Path>, shell: TargetShell, model_spec: Option<&ConnectedAppModelSpec>,
        prime_model: Option<&PrimeModelProfile>,
    ) -> Result<WireOutcome, AgentError> {
        let backups = resolve_backups(home, backup_dir);
        storage::make_owner_only_dir(&backups)?;
        let mk_out = |mode, path: &Path, summary: String, hint: String| WireOutcome {
            tool_id: tool.id.clone(), tool_name: tool.name.clone(), mode,
            config_path: path.to_string_lossy().into_owned(), summary, launch_hint: Some(hint),
        };
        let native = |path: &Path, summary: String, hint: String| mk_out(WiringMode::NativeConfig, path, summary, hint);
        let openai_anthropic = [
            ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key),
            ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_API_KEY", api_key),
        ];
        match tool.id.as_str() {
            "claude-code" => {
                let target = home.join(".claude/settings.json");
                merge_claude_code_settings(&target, base_url, api_key, &backups.join("claude-code.json"))?;
                Ok(native(&target,
                    "Set ~/.claude/settings.json to send Claude Code through Cloak, with nonessential telemetry off.".into(),
                    "Run `claude` in any terminal.".into()))
            }
            "opencode" => {
                let target = home.join(".config/opencode/opencode.json");
                let v = json!({
                    "npm": "@ai-sdk/openai-compatible", "name": "Cloak",
                    "options": { "baseURL": openai_base_url, "apiKey": api_key }
                });
                merge_named_entry(&target, "provider", "cloak", v, &backups.join("opencode.json"))?;
                Ok(native(&target, "Added the `cloak` provider to ~/.config/opencode/opencode.json.".into(),
                    "Open OpenCode and select the Cloak provider.".into()))
            }
            "goose" => {
                let target = goose_config_path(home, shell);
                let block = format!(
                    "{}\nGOOSE_PROVIDER: openai\nOPENAI_HOST: \"{base_url}\"\nOPENAI_BASE_PATH: \"v1/chat/completions\"\n\
                     OPENAI_API_KEY: \"{api_key}\"\n{}",
                    Self::MANAGED_START, Self::MANAGED_END
                );
                let bk = backups.join("goose.json");
                merge_managed_block_with_markers(&target, Self::MANAGED_START, Self::MANAGED_END, &block, &bk)?;
                Ok(native(&target, format!("Added Cloak's OpenAI settings to {}.", target.display()),
                    "Run `goose session`.".into()))
            }
            "codex" => {
                let target = home.join(".codex/config.toml");
                storage::reject_symlink_path(&target)?;
                let vars = [
                    ("OPENAI_BASE_URL", openai_base_url),
                    ("OPENAI_API_KEY", api_key),
                    ("CLOAK_CODEX_API_KEY", api_key),
                ];
                let env_path = write_env_profiles(&tool.id, &vars, home, shell)?;
                let block = format!(
                    "{}\n[model_providers.cloak]\nname = \"Cloak\"\nbase_url = {}\n\
                     experimental_bearer_token = {}\nwire_api = \"responses\"\n{}",
                    Self::MANAGED_START,
                    toml_quote(openai_base_url),
                    toml_quote(api_key),
                    Self::MANAGED_END,
                );
                let bk = backups.join("codex.json");
                merge_managed_block_with_markers(&target, Self::MANAGED_START, Self::MANAGED_END, &block, &bk)?;
                let hint = "Run `codex -c model_provider=cloak -m cloak` to use Cloak.";
                let summary = format!(
                    "Saved the Cloak provider in {} and the CLI profile in {}.",
                    target.display(),
                    env_path.display(),
                );
                Ok(native(&target, summary, hint.into()))
            }
            "pi" => {
                let target = home.join(".pi/agent/models.json");
                let v = json!({"name":"Regents Cloak","baseUrl":openai_base_url,"api":"openai-completions","apiKey":api_key,
                    "models":[connected_app_model_json(model_spec)]});
                merge_named_entry(&target, "providers", "cloak", v, &backups.join("pi.json"))?;
                Ok(native(&target, "Cloak provider saved for Pi.".into(),
                    "Run `pi --provider cloak --model cloak` (or select Cloak in `/model`).".into()))
            }
            "omp" => {
                let target = home.join(".omp/agent/models.yml");
                let model_id = model_spec.map(|s| s.model_id.as_str()).unwrap_or("cloak");
                let model_name = model_spec
                    .map(|s| format!("{} (Cloak)", s.display_name))
                    .unwrap_or_else(|| "Cloak (Active Rail)".into());
                let block = format!(
                    "  {}\n  cloak:\n    baseUrl: \"{}\"\n    api: openai-completions\n    apiKey: \"{}\"\n\
                     \x20   models:\n      - id: \"{}\"\n        name: \"{}\"\n  {}",
                    Self::MANAGED_START, yaml_escape_dq(openai_base_url), yaml_escape_dq(api_key),
                    yaml_escape_dq(model_id), yaml_escape_dq(&model_name), Self::MANAGED_END
                );
                upsert_yaml_mcp_mapping(
                    &target, "providers", "cloak", Self::MANAGED_START, Self::MANAGED_END, &block, &backups.join("omp.json"),
                )?;
                Ok(native(&target, "Added the `cloak` provider to ~/.omp/agent/models.yml (owner-only).".into(),
                    "Run `omp --provider cloak --model cloak` (or select Cloak in `/model`).".into()))
            }
            "claude-desktop" => {
                let env_path = write_env_profiles("claude-desktop", &openai_anthropic, home, shell)?;
                let mcp_url = format!("{}/v1/context/mcp", base_url.trim_end_matches('/'));
                let mcp_out = Self::wire_context_mcp("claude-desktop", &tool.name, &mcp_url, api_key, home, Some(&backups))?;
                let mut code_note = "";
                if !Self::is_wired("claude-code", base_url, openai_base_url, home) {
                    let bk = backups.join("claude-desktop-code.json");
                    merge_claude_code_settings(&home.join(".claude/settings.json"), base_url, api_key, &bk)?;
                    code_note = " and wired Claude Desktop's Code tab (~/.claude/settings.json)";
                }
                let summary = format!(
                    "Wired Claude Desktop MCP ({}){code_note}, with credentials in {}.",
                    mcp_out.config_path, env_path.display()
                );
                Ok(native(Path::new(&mcp_out.config_path), summary,
                    "Restart Claude Desktop to load the new settings.".into()))
            }
            "prime-agent" => {
                let target = home.join(".prime/agent/models.json");
                let provider = if let Some(prof) = prime_model {
                    prof.to_provider_json(openai_base_url, api_key)
                } else if let Some(spec) = model_spec {
                    json!({"name":"Regents Cloak","baseUrl":openai_base_url,"api":"openai-completions","apiKey":api_key,
                        "models":[connected_app_model_json(Some(spec))]})
                } else {
                    PrimeModelProfile::conservative_fallback().to_provider_json(openai_base_url, api_key)
                };
                merge_named_entry(&target, "providers", "cloak", provider, &backups.join("prime-agent.json"))?;
                Ok(native(&target, "Added the `cloak` provider to ~/.prime/agent/models.json (owner-only).".into(),
                    "Run `prime-agent --provider cloak --model cloak`.".into()))
            }
            "fx" => {
                let target = home.join(".fx/settings.json");
                let vars = [("CLOAK_FX_API_KEY", api_key), ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)];
                let env_path = write_env_profiles(&tool.id, &vars, home, shell)?;
                let (ctx, max_out, tools) = model_spec.map(|s| (s.context_window, s.max_output_tokens, s.supports_tool_use)).unwrap_or((128_000, 8_192, true));
                let v = json!({
                    "protocol": "openai-chat-completions", "base_url": openai_base_url,
                    "auth": { "type": "bearer", "env": "CLOAK_FX_API_KEY" }, "fetch_models": false,
                    "model_defaults": { "context_window": ctx, "max_output_tokens": max_out, "supports_tool_use": tools }
                });
                merge_named_entry(&target, "providers", "cloak", v, &backups.join("fx.json"))?;
                Ok(native(&target,
                    format!("Added the `cloak` provider to {} and saved a Cloak profile to {}.", target.display(), env_path.display()),
                    shell_source_cmd(shell, "fx", "fx --provider cloak")))
            }
            "hermes" => {
                let mcp_url = format!("{}/v1/context/mcp", base_url.trim_end_matches('/'));
                Ok(crate::hermes::wire_hermes(&crate::hermes::HermesWireOptions::default(),
                    base_url, openai_base_url, &mcp_url, api_key, home, Some(&backups), shell, model_spec)?.wire)
            }
            id => {
                let vars: Vec<(&str, &str)> = match id {
                    "t3-desktop" => vec![("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_AUTH_TOKEN", api_key),
                        ("ANTHROPIC_API_KEY", api_key), ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key), ("CLOAK_CODEX_API_KEY", api_key)],
                    "zed" | "antigravity" | "cline" => openai_anthropic.to_vec(),
                    "grok-build" => vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key),
                        ("XAI_API_BASE", openai_base_url), ("XAI_API_KEY", api_key)],
                    "aider" => vec![
                        ("OPENAI_API_BASE", openai_base_url), ("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key),
                    ],
                    _ => vec![("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)],
                };
                let env_path = write_env_profiles(&tool.id, &vars, home, shell)?;
                let disp = env_path.display();
                let (summary, hint) = match id {
                    "t3-desktop" => (
                        format!("Saved owner-only Cloak profile for T3 Desktop to {disp}."),
                        format!(
                            "T3 Desktop uses Claude Code & Codex drivers (wire them too) or load {disp} in T3 Settings → Providers."
                        ),
                    ),
                    "zed" => (
                        format!("Saved owner-only Cloak profile to {disp}."),
                        format!(
                            "In Zed Settings → Agent Panel → OpenAI Compatible, set api_url to {openai_base_url} (or load {disp})."
                        ),
                    ),
                    "antigravity" => (
                        format!("Saved owner-only Cloak credentials to {disp}."),
                        if is_gui_tool_path(&tool.path, &["antigravity.exe", "antigravity ide.exe"], &[".gemini/antigravity"]) {
                            format!(concat!(
                                "In Antigravity Settings → Custom Provider / MCP, use {} and your Cloak API key (or load {})."
                            ), openai_base_url, disp)
                        } else {
                            shell_source_cmd(shell, "antigravity", "agy")
                        },
                    ),
                    "cursor" => (
                        format!("Saved owner-only Cloak credentials to {disp}."),
                        format!("In Cursor Settings → Models, use {openai_base_url} and your Cloak API key."),
                    ),
                    "grok-build" => (
                        format!("Saved owner-only Cloak credentials to {disp}."),
                        if is_gui_tool_path(&tool.path, &["grok build.exe"], &[".grok"]) {
                            format!(concat!(
                                "In Grok Build Settings → Models → Override OpenAI Base URL, ",
                                "paste {} and your Cloak API key (or load {})."
                            ), openai_base_url, disp)
                        } else {
                            shell_source_cmd(shell, "grok-build", "grok")
                        },
                    ),
                    "aider" => (
                        format!("Saved owner-only Cloak profile to {disp}."),
                        shell_source_cmd(shell, "aider", "aider --model openai/cloak"),
                    ),
                    "cline" => (
                        format!("Saved owner-only Cloak profile to {disp}."),
                        format!(
                            "{} (or set OpenAI-Compatible Base URL to {openai_base_url})",
                            shell_source_cmd(shell, "cline", "cline")
                        ),
                    ),
                    "continue" => (
                        format!("Saved owner-only Cloak profile to {disp}."),
                        format!(
                            "{} (or set apiBase: {openai_base_url} in ~/.continue/config.yaml)",
                            shell_source_cmd(shell, "continue", "cn")
                        ),
                    ),
                    _ => (format!("Saved owner-only Cloak profile to {disp}."), shell_source_cmd(shell, &tool.id, "")),
                };
                Ok(mk_out(WiringMode::EnvProfile, &env_path, summary, hint))
            }
        }
    }

    pub fn sync_prime_agent_profile(
        openai_base_url: &str, profile: &PrimeModelProfile, home: &Path, backup_dir: Option<&Path>,
    ) -> Result<bool, AgentError> {
        if !Self::is_wired("prime-agent", "", openai_base_url, home) { return Ok(false); }
        let Some(api_key) = Self::wired_api_key("prime-agent", home) else { return Ok(false) };
        let target = home.join(".prime/agent/models.json");
        let next = profile.to_provider_json(openai_base_url, &api_key);
        if read_json_object(&target).and_then(|r| r.get("providers")?.get("cloak").cloned()).as_ref() == Some(&next) {
            return Ok(false);
        }
        let backups = resolve_backups(home, backup_dir);
        storage::make_owner_only_dir(&backups)?;
        merge_named_entry(&target, "providers", "cloak", next, &backups.join("prime-agent.json"))?;
        Ok(true)
    }

    pub fn unwire(tool_id: &str, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> {
        let backups = resolve_backups(home, backup_dir);
        let mut changed = if let Some(spec) = JSON_PROVIDER_WIRINGS.iter().find(|s| s.id == tool_id) {
            let bk = backups.join(format!("{}.json", spec.id));
            let did = restore_provider_entry(&home.join(spec.rel_path), spec.section, "cloak", &bk)?;
            if tool_id == "fx" { did | remove_env_profiles("fx", home) } else { did }
        } else {
            let (ms, me) = (Self::MANAGED_START, Self::MANAGED_END);
            match tool_id {
                "claude-code" => {
                    let bk = backups.join("claude-code.json");
                    restore_json_env_keys(&home.join(".claude/settings.json"), CLAUDE_ENV_KEYS, &bk, false)?
                }
                "goose" => {
                    let target = goose_config_path(home, TargetShell::current());
                    remove_managed_block_with_markers(&target, ms, me, &backups.join("goose.json"))?
                }
                "codex" => {
                    let target = home.join(".codex/config.toml");
                    storage::reject_symlink_path(&target)?;
                    remove_managed_block_with_markers(&target, ms, me, &backups.join("codex.json"))?
                        | remove_env_profiles("codex", home)
                }
                "omp" => remove_yaml_mcp_mapping(
                    &home.join(".omp/agent/models.yml"), "providers", "cloak", ms, me, &backups.join("omp.json"),
                )?,
                "claude-desktop" => {
                    let code_backup = backups.join("claude-desktop-code.json");
                    let mut did = remove_env_profiles("claude-desktop", home);
                    if code_backup.exists() {
                        did |= restore_json_env_keys(&home.join(".claude/settings.json"), CLAUDE_ENV_KEYS, &code_backup, false)?;
                        let _ = fs::remove_file(&code_backup);
                    }
                    did
                }
                "hermes" => crate::hermes::unwire_hermes(None, home, Some(&backups))?,
                _ => remove_env_profiles(tool_id, home),
            }
        };
        if Self::unwire_context_mcp(tool_id, home, Some(&backups)).unwrap_or(false) { changed = true; }
        Ok(changed)
    }

    // Synced settings must only identify the local bridge. Keep its key on this device.
    fn bridge_key_path(home: &Path, spec: &JsonMcpSpec) -> PathBuf {
        home.join(".cloak/agents").join(format!("{}-mcp.key", spec.id))
    }

    /// Desktop setup offers tools only. Explicit CLI shell profiles still work independently.
    pub fn mcp_only(id: &str) -> bool {
        matches!(id, "droid" | "gemini-cli" | "vscode")
    }

    /// Read the key for the MCP entry independently of the agent's model provider.
    pub fn context_mcp_key(id: &str, home: &Path) -> Option<String> {
        let path = Self::context_mcp_path(id, home)?;
        if let Some(spec) = JsonMcpSpec::find(id).filter(|s| matches!(s.kind, JsonMcpKind::LocalBridge)) {
            let key = Self::bridge_key_path(home, spec);
            storage::reject_symlink_path(&key).ok()?;
            return fs::read_to_string(key).ok().filter(|s| !s.is_empty());
        }
        storage::reject_symlink_path(&path).ok()?;
        match id {
            "codex" | "grok-build" => toml_mcp_api_key(&fs::read_to_string(path).ok()?, id),
            "claude-desktop" => json_str_at(&path, &["mcpServers", Self::CONTEXT_MCP_SERVER_NAME, "env", "CLOAK_CONTEXT_MCP_KEY"]),
            "zed" => json_str_at(&path, &["context_servers", Self::CONTEXT_MCP_SERVER_NAME, "command", "env", "CLOAK_CONTEXT_MCP_KEY"]),
            "continue" | "goose" => {
                let raw = fs::read_to_string(path).ok()?;
                let body = raw.split_once(Self::MCP_MANAGED_START)?.1.split_once(Self::MCP_MANAGED_END)?.0;
                body.lines().find_map(|line| line.trim().strip_prefix("CLOAK_CONTEXT_MCP_KEY:")?.trim().parse::<Value>()
                    .ok()?.as_str().map(str::to_owned))
            }
            _ => None,
        }
    }

    pub fn context_mcp_path(tool_id: &str, home: &Path) -> Option<PathBuf> {
        match tool_id {
            "codex" => Some(home.join(".codex/config.toml")),
            "grok-build" => Some(home.join(".grok/config.toml")),
            "goose" => Some(goose_config_path(home, TargetShell::current())),
            "continue" => Some(home.join(".continue/config.yaml")),
            "hermes" => Some(crate::hermes::hermes_home_for_profile(home, None).join("config.yaml")),
            _ => Some(JsonMcpSpec::find(tool_id)?.target_path(home)),
        }
    }

    // Older versions called the Cursor slot "grok-build". Its restore data belongs to Cursor.
    pub fn context_mcp_backup_name(tool_id: &str) -> String {
        match tool_id {
            "cursor" => "grok-build-mcp.json".into(),
            "grok-build" => "grok-cli-mcp.json".into(),
            _ => format!("{tool_id}-mcp.json"),
        }
    }

    /// A disabled entry or one belonging to another profile is not a vacant slot.
    pub fn has_context_mcp_entry(tool_id: &str, target: &Path) -> bool {
        if let Some(spec) = JsonMcpSpec::find(tool_id) {
            return read_json_object(target)
                .is_some_and(|doc| doc.get(spec.section).is_some_and(|s| s.get(Self::CONTEXT_MCP_SERVER_NAME).is_some()));
        }
        fs::read_to_string(target).is_ok_and(|text| {
            text.contains(Self::MCP_MANAGED_START) || text.lines().any(|line| {
                let t = line.trim();
                t.starts_with("[mcp_servers.cloak_context") || t.starts_with("[mcp_servers.cloak-context")
                    || t.starts_with("cloak-context:") || t.starts_with("- name: cloak-context")
            })
        })
    }

    pub fn supports_native_context_mcp(tool_id: &str) -> bool {
        JsonMcpSpec::find(tool_id).is_some() || matches!(tool_id, "codex" | "grok-build" | "hermes" | "goose" | "continue")
    }

    pub fn is_context_mcp_wired(tool_id: &str, context_mcp_url: &str, home: &Path) -> bool {
        let srv = Self::CONTEXT_MCP_SERVER_NAME;
        if let Some(spec) = JsonMcpSpec::find(tool_id) {
            let target = spec.target_path(home);
            return match spec.kind {
                JsonMcpKind::StdioClaudeDesktop | JsonMcpKind::LocalBridge => read_json_object(&target)
                    .is_some_and(|doc| {
                        let Some(entry) = doc.get(spec.section).and_then(|s| s.get(srv)) else { return false };
                        entry["disabled"] != true && entry["enabled"] != false
                            && entry["args"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(context_mcp_url)))
                            && Self::context_mcp_key(tool_id, home).is_some()
                    }),
                JsonMcpKind::StdioZed => read_json_object(&target)
                    .and_then(|r| r.get(spec.section)?.get(srv)?.get("command")?.get("args")?.as_array().cloned())
                    .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(context_mcp_url))),
                _ => read_json_object(&target).is_some_and(|doc| {
                    let Some(entry) = doc.get(spec.section).and_then(|servers| servers.get(srv)) else { return false };
                    let url = entry.get("serverUrl").or_else(|| entry.get("httpUrl")).or_else(|| entry.get("url"));
                    url.and_then(Value::as_str) == Some(context_mcp_url)
                        && entry["disabled"] != true && entry["enabled"] != false
                        && entry["headers"]["Authorization"].as_str().is_some_and(|v| v.starts_with("Bearer ") && v.len() > 7)
                }),
            };
        }
        match tool_id {
            "codex" | "grok-build" => {
                let Some(target) = Self::context_mcp_path(tool_id, home) else { return false };
                let (table, _) = toml_mcp_fields(tool_id);
                storage::reject_symlink_path(&target).is_ok() && fs::read_to_string(&target).is_ok_and(|text| {
                    let section = parse_toml_section(&text, table);
                    section.get("url").and_then(|s| parse_toml_string(s)).as_deref() == Some(context_mcp_url)
                        && section.get("enabled").is_none_or(|s| s != "false")
                        && toml_mcp_api_key(&text, tool_id).is_some()
                })
            }
            "hermes" => crate::hermes::is_hermes_context_mcp_wired(context_mcp_url, home),
            "goose" => file_has_marked_url(&goose_config_path(home, TargetShell::current()), Self::MCP_MANAGED_START, context_mcp_url),
            "continue" => file_has_marked_url(&home.join(".continue/config.yaml"), Self::MCP_MANAGED_START, context_mcp_url),
            _ => {
                let p = home.join(format!(".cloak/agents/{tool_id}-mcp.json"));
                json_str_at(&p, &["mcpServers", srv, "url"]).as_deref() == Some(context_mcp_url)
            }
        }
    }

    pub fn wire_context_mcp(
        tool_id: &str, tool_name: &str, context_mcp_url: &str, api_key: &str, home: &Path, backup_dir: Option<&Path>,
    ) -> Result<ContextMcpWireOutcome, AgentError> {
        let backups = resolve_backups(home, backup_dir);
        storage::make_owner_only_dir(&backups)?;
        let (srv, bearer) = (Self::CONTEXT_MCP_SERVER_NAME, format!("Bearer {api_key}"));
        let (ms, me) = (Self::MCP_MANAGED_START, Self::MCP_MANAGED_END);
        let make = |target: &Path, summary: String| ContextMcpWireOutcome {
            tool_id: tool_id.into(), tool_name: tool_name.into(), config_path: target.to_string_lossy().into_owned(), summary,
        };
        let http_entry = json!({"type": "http", "url": context_mcp_url, "headers": {"Authorization": bearer}});
        if let Some(spec) = JsonMcpSpec::find(tool_id) {
            let (target, disp) = (spec.target_path(home), format!("~/{}", spec.rel_path));
            let bridge = cloak_bridge_executable();
            let (entry, summary) = match spec.kind {
                JsonMcpKind::HttpTyped => (http_entry, format!("Added `{srv}` Streamable HTTP MCP server to {disp} (0600).")),
                JsonMcpKind::GeminiCli => (
                    json!({"httpUrl": context_mcp_url, "headers": {"Authorization": bearer}}),
                    format!("Added `{srv}` to {disp}."),
                ),
                JsonMcpKind::Droid => (
                    json!({"type":"http","url":context_mcp_url,"headers":{"Authorization":bearer},"oauth":false,"disabled":false}),
                    format!("Added `{srv}` to {disp}."),
                ),
                JsonMcpKind::Cline => (
                    json!({"type":"streamableHttp","url":context_mcp_url,"headers":{"Authorization":bearer}}),
                    format!("Added `{srv}` to {}.", target.display()),
                ),
                JsonMcpKind::Antigravity => (
                    json!({"serverUrl": context_mcp_url, "headers": {"Authorization": bearer}, "disabled": false}),
                    format!("Added `{srv}` Streamable HTTP MCP server to {disp} (0600)."),
                ),
                JsonMcpKind::OpenCodeRemote => (
                    json!({"type": "remote", "url": context_mcp_url, "headers": {"Authorization": bearer}, "enabled": true}),
                    format!("Added `{srv}` remote MCP server to {disp} (0600)."),
                ),
                JsonMcpKind::LocalBridge => {
                    let mut entry = json!({
                        "command": bridge,
                        "args": ["mcp-bridge", "--app", format!("{tool_id}-mcp"), "--url", context_mcp_url]
                    });
                    if tool_id == "vscode" { entry["type"] = json!("stdio"); }
                    (entry, format!("Added `{srv}` to {}.", target.display()))
                }
                JsonMcpKind::StdioClaudeDesktop => (
                    json!({
                        "command": bridge, "args": ["mcp-bridge", "--api-key-env", "CLOAK_CONTEXT_MCP_KEY", "--url", context_mcp_url],
                        "env": { "CLOAK_CONTEXT_MCP_KEY": api_key }
                    }),
                    format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to {}.", target.display()),
                ),
                JsonMcpKind::StdioZed => (
                    json!({ "command": {
                        "path": bridge, "args": ["mcp-bridge", "--api-key-env", "CLOAK_CONTEXT_MCP_KEY", "--url", context_mcp_url],
                        "env": { "CLOAK_CONTEXT_MCP_KEY": api_key }
                    }}),
                    format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to {disp}."),
                ),
            };
            let backup = backups.join(Self::context_mcp_backup_name(spec.id));
            if matches!(spec.kind, JsonMcpKind::LocalBridge) {
                use std::io::Write;
                let path = Self::bridge_key_path(home, spec);
                storage::reject_symlink_path(&path)?;
                storage::make_owner_only_dir(&home.join(".cloak/agents"))?;
                let mut file = storage::create_new_owner_only_file(&path)?;
                let result = file.write_all(api_key.as_bytes()).and_then(|_| file.sync_all());
                drop(file);
                if let Err(err) = result.map_err(AgentError::from)
                    .and_then(|_| merge_named_entry(&target, spec.section, srv, entry, &backup))
                {
                    let _ = fs::remove_file(&path);
                    return Err(err);
                }
            } else {
                merge_named_entry(&target, spec.section, srv, entry, &backup)?;
            }
            return Ok(make(&target, summary));
        }
        match tool_id {
            "codex" | "grok-build" => {
                let target = Self::context_mcp_path(tool_id, home).expect("known TOML target");
                storage::reject_symlink_path(&target)?;
                let (table, headers) = toml_mcp_fields(tool_id);
                let existing = if target.try_exists()? { fs::read_to_string(&target)? } else { String::new() };
                let outside = strip_marked_block(&existing, ms, me, "\n");
                if outside.lines().any(|line| line.trim().starts_with(&format!("[{table}]"))) {
                    return Err(AgentError::Policy(format!("Review the existing {tool_name} MCP entry first.")));
                }
                let block = format!(
                    "{ms}\n[{table}]\nurl = {}\n{headers} = {{ \"Authorization\" = {} }}\n{me}",
                    toml_quote(context_mcp_url),
                    toml_quote(&bearer),
                );
                merge_managed_block_with_markers(&target, ms, me, &block, &backups.join(Self::context_mcp_backup_name(tool_id)))?;
                Ok(make(&target, format!("Added Cloak to {tool_name}.")))
            }
            "hermes" => crate::hermes::wire_hermes_context_mcp(None, context_mcp_url, api_key, home, Some(&backups)),
            "goose" => {
                let target = goose_config_path(home, TargetShell::current());
                let (cmd, url) = (yaml_escape_dq(&cloak_bridge_executable()), yaml_escape_dq(context_mcp_url));
                let block = format!(
                    "  {ms}\n  {srv}:\n    name: Regents Cloak\n    type: stdio\n    cmd: \"{cmd}\"\n\
                     \x20   args: [\"mcp-bridge\", \"--api-key-env\", \"CLOAK_CONTEXT_MCP_KEY\", \"--url\", \"{url}\"]\n\
                     \x20   envs:\n      CLOAK_CONTEXT_MCP_KEY: \"{}\"\n    enabled: true\n  {me}",
                    yaml_escape_dq(api_key)
                );
                upsert_yaml_mcp_mapping(&target, "extensions", srv, ms, me, &block, &backups.join("goose-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to {}.", target.display())))
            }
            "continue" => {
                let target = home.join(".continue/config.yaml");
                let (cmd, url) = (yaml_escape_dq(&cloak_bridge_executable()), yaml_escape_dq(context_mcp_url));
                let block = format!(
                    "  {ms}\n  - name: {srv}\n    command: \"{cmd}\"\n\
                     \x20   args: [\"mcp-bridge\", \"--api-key-env\", \"CLOAK_CONTEXT_MCP_KEY\", \"--url\", \"{url}\"]\n\
                     \x20   env:\n      CLOAK_CONTEXT_MCP_KEY: \"{}\"\n  {me}",
                    yaml_escape_dq(api_key)
                );
                upsert_yaml_mcp_sequence(&target, "mcpServers", ms, me, &block, &backups.join("continue-mcp.json"))?;
                Ok(make(&target, format!("Added `{srv}` stdio MCP bridge (`cloak mcp-bridge`) to ~/.continue/config.yaml.")))
            }
            _ => {
                let dir = home.join(".cloak/agents");
                storage::make_owner_only_dir(&dir)?;
                let target = dir.join(format!("{tool_id}-mcp.json"));
                let mut root = Map::new();
                root.insert("mcpServers".into(), json!({ srv: http_entry }));
                write_json_pretty(&target, &root)?;
                Ok(make(&target, format!("Saved owner-only Context MCP config to ~/.cloak/agents/{tool_id}-mcp.json (0600).")))
            }
        }
    }

    pub fn unwire_context_mcp(tool_id: &str, home: &Path, backup_dir: Option<&Path>) -> Result<bool, AgentError> {
        let backups = resolve_backups(home, backup_dir);
        let (srv, ms, me) = (Self::CONTEXT_MCP_SERVER_NAME, Self::MCP_MANAGED_START, Self::MCP_MANAGED_END);
        if let Some(spec) = JsonMcpSpec::find(tool_id) {
            let backup = backups.join(Self::context_mcp_backup_name(spec.id));
            let restored = restore_provider_entry(&spec.target_path(home), spec.section, srv, &backup)?;
            if restored && matches!(spec.kind, JsonMcpKind::LocalBridge) {
                let path = Self::bridge_key_path(home, spec);
                storage::reject_symlink_path(&path)?;
                if path.try_exists()? { fs::remove_file(path)?; }
            }
            return Ok(restored);
        }
        match tool_id {
            "codex" | "grok-build" => {
                let target = Self::context_mcp_path(tool_id, home).expect("known TOML target");
                storage::reject_symlink_path(&target)?;
                remove_managed_block_with_markers(&target, ms, me, &backups.join(Self::context_mcp_backup_name(tool_id)))
            }
            "hermes" => crate::hermes::unwire_hermes_context_mcp(None, home, Some(&backups)),
            "goose" => {
                let target = goose_config_path(home, TargetShell::current());
                remove_yaml_mcp_mapping(&target, "extensions", srv, ms, me, &backups.join("goose-mcp.json"))
            }
            "continue" => {
                remove_yaml_mcp_sequence(&home.join(".continue/config.yaml"), "mcpServers", ms, me, &backups.join("continue-mcp.json"))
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
        for (k, v) in vars { block.push_str(&format!("set -gx {k} \"{}\"\n", escape_fish_double_quoted(v))); }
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
        let (existing, start) = (fs::read_to_string(&target)?, fish_block_start(tool_id));
        if !existing.contains(&start) { return Ok(false); }
        let cleaned = strip_marked_block(&existing, &start, &fish_block_end(tool_id), "\n\n");
        if cleaned.lines().map(str::trim).any(|l| !l.is_empty() && l != GENERATED_HEADER) {
            storage::write_owner_only_atomically(&target, format!("{}\n", cleaned.trim_end()).as_bytes())?;
        } else {
            let _ = fs::remove_file(&target);
        }
        Ok(true)
    }

    pub fn read_subagent_delegation(home: &Path, backup_dir: Option<&Path>) -> SubagentDelegationStatus {
        let backups = resolve_backups(home, backup_dir);
        let codex_local_path = home.join(CODEX_LOCAL_PROFILE_REL);
        let codex_cloud_path = home.join(CODEX_CLOUD_PROFILE_REL);
        let codex_config_path = home.join(".codex/config.toml");
        let claude_path = home.join(".claude/settings.json");
        let pi_path = home.join(".pi/agent/models.json");

        let local_prof = read_codex_split_profile(&codex_local_path, "cloak_local");
        let cloud_prof = read_codex_split_profile(&codex_cloud_path, "cloak");
        let codex_configured = local_prof.is_some() && cloud_prof.is_some();
        let codex_missing_profile = match (&local_prof, &cloud_prof) {
            (None, Some(_)) => Some("cloak_local"),
            (Some(_), None) => Some("cloak_cloud"),
            _ => None,
        };

        let claude_model = storage::reject_symlink_path(&claude_path)
            .ok()
            .and_then(|()| json_str_at(&claude_path, &["env", CLAUDE_SUBAGENT_MODEL_KEY]))
            .filter(|s| !s.trim().is_empty());
        let claude_configured = claude_model.is_some();
        let pi_root = storage::reject_symlink_path(&pi_path)
            .ok()
            .and_then(|()| read_json_object(&pi_path));
        let pi_cloak = pi_root.as_ref().and_then(|r| r.get("providers")?.get("cloak")?.as_object());
        let pi_cloak_wired = pi_cloak.is_some();
        let pi_worker_model = pi_cloak.and_then(|o| o.get("models")?.as_array()).and_then(|models| {
            models.iter().find_map(|m| {
                let obj = m.as_object()?;
                let id = obj.get("id").and_then(Value::as_str)?;
                let is_subagent = obj.get("cloakSubagent").and_then(Value::as_bool) == Some(true)
                    || matches!(id, "cloak-local" | "cloak-local-only");
                is_subagent.then(|| id.to_string())
            })
        });
        let pi_configured = pi_worker_model.is_some();

        let mut config = SubagentDelegationConfig::default();
        if codex_configured || codex_missing_profile.is_some() {
            config.enabled = true;
            config.default_subagent_model = local_prof
                .as_ref()
                .and_then(|p| p.model.clone())
                .or_else(|| Some(DEFAULT_CODEX_LOCAL_MODEL.into()));
            config.default_subagent_reasoning_effort = local_prof
                .as_ref()
                .and_then(|p| p.effort.clone())
                .or_else(|| cloud_prof.as_ref().and_then(|p| p.effort.clone()));
        } else if let Some(model) = claude_model.as_ref().or(pi_worker_model.as_ref()) {
            config.default_subagent_model = Some(model.clone());
        }
        let codex_present = codex_local_path.exists()
            || codex_cloud_path.exists()
            || codex_config_path.exists()
            || home.join(".codex").is_dir();
        let claude_present = claude_path.exists() || home.join(".claude").is_dir();
        config.apply_codex = codex_configured || codex_present || (!claude_present && !pi_cloak_wired);
        config.apply_claude_code = claude_configured || claude_present;
        config.apply_pi = pi_configured || pi_cloak_wired;
        SubagentDelegationStatus {
            codex_path: codex_local_path.to_string_lossy().into_owned(),
            codex_configured,
            codex_missing_profile,
            codex_backup_exists: has_active_codex_subagent_backup(&backups.join("codex-subagents.json")),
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
        Self::write_subagent_delegation_for_port(config, home, backup_dir, crate::state::DEFAULT_DOOR_PORT)
    }

    pub fn write_subagent_delegation_for_port(
        config: &SubagentDelegationConfig,
        home: &Path,
        backup_dir: Option<&Path>,
        fallback_port: u16,
    ) -> Result<SubagentDelegationOutcome, AgentError> {
        if !config.apply_codex && !config.apply_claude_code && !config.apply_pi {
            return Err(AgentError::Policy("Select at least one coding agent target.".into()));
        }
        if config.max_concurrent_threads_per_session.is_some_and(|t| !(1..=64).contains(&t)) {
            return Err(AgentError::Policy("Max concurrent threads per session must be between 1 and 64.".into()));
        }
        let model = match config.default_subagent_model.as_deref().map(str::trim) {
            Some("") | None => None,
            Some(m) if m.chars().any(char::is_control) => {
                return Err(AgentError::Policy("Worker model ID contains invalid characters.".into()));
            }
            Some(m) => Some(m.to_string()),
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
        let backups = resolve_backups(home, backup_dir);
        storage::make_owner_only_dir(&backups)?;
        let (mut updated_paths, mut labels) = (Vec::new(), Vec::new());
        let next_model = config.enabled.then_some(model.as_deref()).flatten();
        if config.apply_codex {
            let paths = apply_codex_split_profiles(
                home,
                config.enabled,
                model.as_deref(),
                effort.as_deref(),
                &backups.join("codex-subagents.json"),
                fallback_port,
            )?;
            updated_paths.extend(paths.into_iter().map(|p| p.to_string_lossy().into_owned()));
            labels.push("Codex");
        }
        if config.apply_claude_code {
            let target = home.join(".claude/settings.json");
            let bk = backups.join("claude-subagents.json");
            merge_json_env_keys(&target, &[CLAUDE_SUBAGENT_MODEL_KEY], &[(CLAUDE_SUBAGENT_MODEL_KEY, next_model)], &bk)?;
            updated_paths.push(target.to_string_lossy().into_owned());
            labels.push("Claude Code");
        }
        if config.apply_pi {
            let target = home.join(".pi/agent/models.json");
            upsert_pi_subagent_model(&target, next_model, &backups.join("pi-subagents.json"))?;
            updated_paths.push(target.to_string_lossy().into_owned());
            labels.push("Pi");
        }
        let summary = if labels.as_slice() == ["Codex"] {
            if config.enabled {
                "Saved Codex split profiles (~/.codex/cloak_local.config.toml, \
                 ~/.codex/cloak_cloud.config.toml). Run `codex exec -p cloak_local` or `-p cloak_cloud`."
                    .into()
            } else {
                "Disabled Codex split profiles and removed Cloak-managed profile files (backups kept).".into()
            }
        } else {
            format!("Saved subagent delegation settings for {} (owner-only backups saved).", labels.join(", "))
        };
        Ok(SubagentDelegationOutcome { updated_paths, summary })
    }

    pub fn restore_subagent_delegation(home: &Path, backup_dir: Option<&Path>) -> Result<SubagentDelegationOutcome, AgentError> {
        let backups = resolve_backups(home, backup_dir);
        let (mut updated_paths, mut labels) = (Vec::new(), Vec::new());
        for (id, label) in [("codex", "Codex"), ("claude-code", "Claude Code"), ("pi", "Pi")] {
            if let Some(path) = Self::restore_tool_subagents(id, home, &backups)? {
                updated_paths.push(path.to_string_lossy().into_owned());
                labels.push(label);
            }
        }
        let summary = if labels.is_empty() {
            "No saved Cloak subagent delegation overrides were found to restore.".into()
        } else {
            format!("Restored previous subagent settings for {}.", labels.join(", "))
        };
        Ok(SubagentDelegationOutcome { updated_paths, summary })
    }

    /// Unwind just the selected tool, including when other tools share the backup directory.
    pub fn restore_tool_subagents(id: &str, home: &Path, backups: &Path) -> Result<Option<PathBuf>, AgentError> {
        if id == "codex" {
            return restore_codex_split_profiles(home, &backups.join("codex-subagents.json"));
        }
        let (file, name) = match id {
            "claude-code" => (".claude/settings.json", "claude-subagents.json"),
            "pi" => (".pi/agent/models.json", "pi-subagents.json"),
            _ => return Err(AgentError::Policy("Choose a supported coding tool.".into())),
        };
        let target = home.join(file);
        let backup = backups.join(name);
        if !backup.try_exists()? || !target.try_exists()? {
            return Ok(None);
        }
        let changed = match id {
            "claude-code" => restore_json_env_keys(&target, &[CLAUDE_SUBAGENT_MODEL_KEY], &backup, true)?,
            _ => restore_pi_subagent_model(&target, &backup)?,
        };
        Ok(changed.then_some(target))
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
    { home.join("Library/Application Support/Claude/claude_desktop_config.json") }
    #[cfg(windows)]
    { home.join("AppData/Roaming/Claude/claude_desktop_config.json") }
    #[cfg(not(any(target_os = "macos", windows)))]
    { home.join(".config/Claude/claude_desktop_config.json") }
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
fn extract_env_keys_from_text(text: &str, keys: &[&str]) -> Option<String> {
    for (p, s) in [("export ", "="), ("set -gx ", " "), ("$env:", " ="), ("set \"", "=")] {
        for key in keys {
            let prefix = format!("{p}{key}{s}");
            if let Some(found) = text.lines().find_map(|l| {
                let c = l.trim().strip_prefix(&prefix)?.trim().trim_matches(['"', '\'']);
                (!c.is_empty()).then(|| c.to_string())
            }) {
                return Some(found);
            }
        }
    }
    None
}
fn extract_api_key_from_env_text(text: &str) -> Option<String> {
    const KEYS: &[&str] = &[
        "CLOAK_CODEX_API_KEY",
        "CLOAK_FX_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
    ];
    extract_env_keys_from_text(text, KEYS)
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
fn read_json_object_strict(path: &Path) -> Result<Map<String, Value>, AgentError> {
    if !path.try_exists()? { return Ok(Map::new()); }
    let raw = fs::read_to_string(path)?;
    parse_jsonc_object(&raw) }
fn json_str_at(path: &Path, keys: &[&str]) -> Option<String> { let mut cur = Value::Object(read_json_object(path)?); for key in keys { cur = cur.get(*key)?.clone(); }
    cur.as_str().map(str::to_string) }
fn write_json_pretty(path: &Path, obj: &Map<String, Value>) -> Result<(), AgentError> { let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj.clone()))?; bytes.push(b'\n');
    storage::write_private_file_at_user_path(path, &bytes)?; Ok(()) }
fn load_backup<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
}
fn write_backup_once<T: Serialize>(path: &Path, build: impl FnOnce() -> T) -> Result<(), AgentError> {
    if !path.try_exists()? { storage::write_owner_only_atomically(path, &serde_json::to_vec(&build())?)?; }
    Ok(())
}
fn read_backup<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, AgentError> {
    storage::reject_symlink_path(path)?;
    if !path.try_exists()? { return Ok(None); }
    Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
}

fn save_backup(path: &Path, backup: &impl Serialize) -> Result<(), AgentError> {
    storage::write_owner_only_atomically(path, &serde_json::to_vec(backup)?)?;
    Ok(())
}

fn text_backup(target: &Path) -> Result<TextBackup, AgentError> {
    let existed = target.try_exists()?;
    let previous_content = existed.then(|| fs::read_to_string(target)).transpose()?;
    Ok(TextBackup { existed, previous_content, written_digest: None, consumed: false })
}

fn save_text_backup_once(target: &Path, file: &Path) -> Result<(), AgentError> {
    if read_backup::<TextBackup>(file)?.is_none_or(|b| b.consumed) {
        save_backup(file, &text_backup(target)?)?;
    }
    Ok(())
}

// Compare only the fields we wrote. Never copy a new access key into a backup to identify a later edit.
fn config_digest(value: &impl Serialize) -> Result<String, AgentError> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn config_changed() -> AgentError {
    AgentError::Policy("Settings changed outside Cloak. Your changes and backup were kept.".into())
}

fn object_section(root: &Map<String, Value>, key: &str) -> Result<Map<String, Value>, AgentError> {
    match root.get(key) {
        None => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        _ => Err(AgentError::Policy(format!("Expected an object in {key}. No changes made."))),
    }
}

fn write_or_remove_if_empty(target: &Path, content: &str, config_existed: bool) -> Result<(), AgentError> {
    if content.trim().is_empty() && !config_existed { fs::remove_file(target)?; }
    else { storage::write_private_file_at_user_path(target, content.as_bytes())?; }
    Ok(())
}

fn tracked_values(env: &Map<String, Value>, keys: &[&str]) -> Result<BTreeMap<String, Option<String>>, AgentError> {
    keys.iter().map(|&key| {
        let value = env.get(key).map(|v| v.as_str().map(str::to_owned).ok_or_else(config_changed)).transpose()?;
        Ok((key.to_owned(), value))
    }).collect()
}

fn merge_json_env_keys(
    target: &Path, tracked_keys: &[&str], updates: &[(&str, Option<&str>)], backup_file: &Path,
) -> Result<(), AgentError> {
    let mut root = read_json_object_strict(target)?;
    let mut env = object_section(&root, "env")?;
    let original = tracked_values(&env, tracked_keys)?;
    let mut backup = match read_backup::<JsonBackup>(backup_file)? {
        Some(b) if !b.consumed => {
            let digest = config_digest(&original)?;
            if b.written_digest.as_ref().is_some_and(|d| d != &digest) && original != b.previous_values {
                return Err(config_changed());
            }
            b
        }
        _ => JsonBackup {
            existed: target.try_exists()?, previous_values: original, written_digest: None, consumed: false,
        },
    };
    for &(k, val) in updates {
        match val { Some(v) => { env.insert(k.into(), Value::String(v.into())); } None => { env.remove(k); } }
    }
    backup.written_digest = Some(config_digest(&tracked_values(&env, tracked_keys)?)?);
    save_backup(backup_file, &backup)?;
    if env.is_empty() { root.remove("env"); } else { root.insert("env".into(), Value::Object(env)); }
    write_json_pretty(target, &root)
}

fn restore_json_env_keys(target: &Path, tracked_keys: &[&str], backup_file: &Path, remove_backup: bool) -> Result<bool, AgentError> {
    let Some(mut backup) = read_backup::<JsonBackup>(backup_file)? else { return Ok(false) };
    if backup.consumed || !target.try_exists()? { return Ok(false); }
    let mut root = read_json_object_strict(target)?;
    let mut env = object_section(&root, "env")?;
    let current = tracked_values(&env, tracked_keys)?;
    let digest = config_digest(&current)?;
    let changed = current != backup.previous_values;
    if changed {
        if backup.written_digest.as_ref().is_some_and(|d| d != &digest) {
            return Err(config_changed());
        }
        for &key in tracked_keys {
            match backup.previous_values.get(key) {
                Some(Some(prev)) => { env.insert(key.into(), Value::String(prev.clone())); }
                Some(None) => { env.remove(key); }
                None => return Err(config_changed()),
            }
        }
        if env.is_empty() { root.remove("env"); } else { root.insert("env".into(), Value::Object(env)); }
        if root.is_empty() && !backup.existed { fs::remove_file(target)?; }
        else { write_json_pretty(target, &root)?; }
    }
    if remove_backup { fs::remove_file(backup_file)?; }
    else {
        backup.consumed = true;
        save_backup(backup_file, &backup)?;
    }
    Ok(changed)
}

fn merge_claude_code_settings(target: &Path, base_url: &str, api_key: &str, backup_file: &Path) -> Result<(), AgentError> {
    merge_json_env_keys(target, CLAUDE_ENV_KEYS, &[
        ("ANTHROPIC_BASE_URL", Some(base_url)), ("ANTHROPIC_API_KEY", Some(api_key)),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", Some("1")),
    ], backup_file)
}

fn entry_digest(value: &Value) -> Result<String, AgentError> {
    // Pi can add its own worker models to a provider while it is connected.
    let mut value = value.clone();
    if let Some(models) = value.get_mut("models").and_then(Value::as_array_mut) {
        models.retain(|item| item.get("cloakSubagent") != Some(&Value::Bool(true)));
    }
    config_digest(&value)
}

fn merge_named_entry(target: &Path, section_key: &str, entry_key: &str, value: Value, backup_file: &Path) -> Result<(), AgentError> {
    let mut root = read_json_object_strict(target)?;
    let mut section = object_section(&root, section_key)?;
    let mut backup = match read_backup::<TextBackup>(backup_file)? {
        Some(b) if !b.consumed && section.contains_key(entry_key) => {
            if let Some(written) = &b.written_digest && entry_digest(&section[entry_key])? != *written {
                return Err(config_changed());
            }
            b
        }
        _ => text_backup(target)?,
    };
    backup.written_digest = Some(entry_digest(&value)?);
    save_backup(backup_file, &backup)?;
    section.insert(entry_key.into(), value);
    root.insert(section_key.into(), Value::Object(section));
    write_json_pretty(target, &root)
}

fn restore_json_or_original(target: &Path, root: &Map<String, Value>, backup: Option<&TextBackup>) -> Result<(), AgentError> {
    if let Some(orig) = backup.and_then(|b| b.previous_content.as_deref()) && parse_jsonc_object(orig).ok().as_ref() == Some(root) {
        storage::write_private_file_at_user_path(target, orig.as_bytes())?;
    } else {
        write_json_pretty(target, root)?;
    }
    Ok(())
}

fn restore_provider_entry(target: &Path, section_key: &str, entry_key: &str, backup_file: &Path) -> Result<bool, AgentError> {
    let Some(mut backup) = read_backup::<TextBackup>(backup_file)? else { return Ok(false) };
    if backup.consumed || !target.try_exists()? { return Ok(false); }
    let mut root = read_json_object_strict(target)?;
    let mut section = object_section(&root, section_key)?;
    let Some(live) = section.remove(entry_key) else { return Ok(false) };
    if let Some(digest) = &backup.written_digest && entry_digest(&live)? != *digest {
        return Err(config_changed());
    }
    let previous = match backup.previous_content.as_deref() {
        Some(raw) => parse_jsonc_object(raw)?,
        None if backup.existed => return Err(config_changed()),
        None => Map::new(),
    };
    if let Some(old) = previous.get(section_key).and_then(|v| v.get(entry_key)) {
        section.insert(entry_key.into(), old.clone());
    }
    if section.is_empty() && !previous.contains_key(section_key) { root.remove(section_key); }
    else { root.insert(section_key.into(), Value::Object(section)); }
    if root.is_empty() && !backup.existed { fs::remove_file(target)?; }
    else { restore_json_or_original(target, &root, Some(&backup))?; }
    backup.consumed = true;
    save_backup(backup_file, &backup)?;
    Ok(true)
}

fn managed_block<'a>(text: &'a str, start: &str, end: &str) -> Result<Option<&'a str>, AgentError> {
    let Some((_, rest)) = text.split_once(start) else {
        return if text.contains(end) { Err(config_changed()) } else { Ok(None) };
    };
    let (body, after) = rest.split_once(end).ok_or_else(config_changed)?;
    if body.contains(start) || after.contains(start) || after.contains(end) {
        return Err(config_changed());
    }
    Ok(Some(body))
}

fn merge_managed_block_with_markers(target: &Path, start: &str, end: &str, block: &str, backup_file: &Path) -> Result<(), AgentError> {
    let existing = if target.try_exists()? { fs::read_to_string(target)? } else { String::new() };
    let current = managed_block(&existing, start, end)?;
    let mut backup = match read_backup::<TextBackup>(backup_file)? {
        Some(b) if !b.consumed && current.is_some() => {
            if let Some(digest) = &b.written_digest && config_digest(&current)? != *digest {
                return Err(config_changed());
            }
            b
        }
        _ => text_backup(target)?,
    };
    let cleaned = strip_marked_block(&existing, start, end, "\n").trim_matches('\n').to_string();
    let sep = if cleaned.is_empty() { "" } else { "\n\n" };
    backup.written_digest = Some(config_digest(&managed_block(block, start, end)?)?);
    save_backup(backup_file, &backup)?;
    storage::write_private_file_at_user_path(target, format!("{cleaned}{sep}{block}\n").as_bytes())?;
    Ok(())
}

fn remove_managed_block_with_markers(target: &Path, start: &str, end: &str, backup_file: &Path) -> Result<bool, AgentError> {
    if !target.try_exists()? { return Ok(false); }
    let existing = fs::read_to_string(target)?;
    let Some(current) = managed_block(&existing, start, end)? else { return Ok(false) };
    let mut backup = read_backup::<TextBackup>(backup_file)?;
    if let Some(b) = &backup {
        if b.consumed { return Ok(false); }
        if let Some(digest) = &b.written_digest && config_digest(&current)? != *digest { return Err(config_changed()); }
    }
    let cleaned = strip_marked_block(&existing, start, end, "\n");
    let content = match backup.as_ref().and_then(|b| b.previous_content.as_deref()) {
        Some(orig) if orig.trim_matches('\n') == cleaned => orig.to_owned(),
        _ if cleaned.is_empty() => String::new(),
        _ => format!("{cleaned}\n"),
    };
    write_or_remove_if_empty(target, &content, backup.as_ref().is_none_or(|b| b.existed))?;
    if let Some(b) = &mut backup {
        b.consumed = true;
        save_backup(backup_file, b)?;
    }
    Ok(true)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct YamlMcpBackup { config_existed: bool, created_section: bool, previous_entry: Option<String> }

fn cloak_bridge_executable() -> String {
    // A connected tool starts outside Cloak and does not inherit the bundle's PATH.
    if let Ok(exe) = std::env::current_exe()
        && exe.file_stem().is_some_and(|name| name == "cloak-desktop")
    {
        let bridge = exe.with_file_name(if cfg!(windows) { "binaries/cloak.exe" } else { "cloak" });
        return if bridge.is_file() { bridge.to_string_lossy().into_owned() } else { "cloak".to_owned() };
    }
    #[cfg(target_os = "macos")]
    {
        let bundled = Path::new("/Applications/Cloak.app/Contents/MacOS/cloak");
        if bundled.is_file() { return bundled.to_string_lossy().into_owned(); }
    }
    "cloak".to_string()
}

fn yaml_escape_dq(value: &str) -> String { value.replace('\\', "\\\\").replace('"', "\\\"") }

fn strip_yaml_marker_lines(text: &str, start_marker: &str, end_marker: &str) -> String {
    let (mut out, mut skipping) = (Vec::new(), false);
    for line in text.lines() {
        let t = line.trim();
        if t == start_marker { skipping = true; }
        else if skipping { if t == end_marker { skipping = false; } }
        else { out.push(line); }
    }
    out.join("\n")
}

fn find_yaml_top_section(lines: &[&str], key: &str) -> Option<(usize, usize)> {
    let start = lines.iter()
        .position(|l| !l.starts_with([' ', '\t', '#']) && l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let mut end = start + 1;
    while end < lines.len() {
        let l = lines[end];
        if !l.is_empty() && !l.starts_with([' ', '\t', '#', '-']) && l.contains(':') { break; }
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() { end -= 1; }
    Some((start, end))
}

fn load_yaml_mcp_backup_or_legacy(backup_file: &Path) -> YamlMcpBackup {
    load_backup::<YamlMcpBackup>(backup_file).unwrap_or_else(|| YamlMcpBackup {
        config_existed: load_backup::<TextBackup>(backup_file).is_none_or(|b| b.existed),
        created_section: false, previous_entry: None,
    })
}

fn upsert_yaml_mcp_mapping(
    target: &Path, top_key: &str, entry_key: &str, start_marker: &str, end_marker: &str, indented_block: &str, backup_file: &Path,
) -> Result<(), AgentError> {
    let existing = fs::read_to_string(target).unwrap_or_default();
    let (updated, created_section, displaced) = crate::hermes::upsert_yaml_mapping_child(
        &existing, top_key, &[entry_key], start_marker, end_marker, indented_block,
    );
    write_backup_once(backup_file, || YamlMcpBackup {
        config_existed: target.exists(), created_section, previous_entry: displaced.get(entry_key).cloned(),
    })?;
    storage::write_private_file_at_user_path(target, updated.as_bytes())?;
    Ok(())
}

fn remove_yaml_mcp_mapping(
    target: &Path, top_key: &str, entry_key: &str, start_marker: &str, end_marker: &str, backup_file: &Path,
) -> Result<bool, AgentError> {
    if !target.exists() { return Ok(false); }
    let existing = fs::read_to_string(target)?;
    if !existing.contains(start_marker) { return Ok(false); }
    let backup = load_yaml_mcp_backup_or_legacy(backup_file);
    let restore: BTreeMap<String, String> = backup.previous_entry.into_iter().map(|p| (entry_key.to_string(), p)).collect();
    let cleaned = crate::hermes::remove_yaml_mapping_child(
        &existing, top_key, start_marker, end_marker, &restore, backup.created_section,
    );
    write_or_remove_if_empty(target, &cleaned, backup.config_existed)?;
    Ok(true)
}

fn upsert_yaml_mcp_sequence(
    target: &Path, top_key: &str, start_marker: &str, end_marker: &str, indented_block: &str, backup_file: &Path,
) -> Result<(), AgentError> {
    let existing = fs::read_to_string(target).unwrap_or_default();
    let stripped = strip_yaml_marker_lines(&existing, start_marker, end_marker);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (updated, created_section) = if let Some((start, end)) = find_yaml_top_section(&refs, top_key) {
        let indent = refs[(start + 1)..end].iter().find_map(|l| {
            let t = l.trim_start();
            (t == "-" || t.starts_with("- ")).then(|| &l[..l.len() - t.len()])
        }).unwrap_or("  ");
        let block_lines: Vec<String> = indented_block
            .lines().map(|l| format!("{indent}{}", l.strip_prefix("  ").unwrap_or(l))).collect();
        if ["[]", "null", "~"].iter().any(|empty| lines[start].trim() == format!("{top_key}: {empty}")) {
            lines[start] = format!("{top_key}:");
        }
        lines.splice((start + 1)..(start + 1), block_lines);
        (format!("{}\n", lines.join("\n").trim_end_matches('\n')), false)
    } else {
        let mut out = stripped.trim_end_matches('\n').to_string();
        if !out.is_empty() { out.push_str("\n\n"); }
        out.push_str(&format!("{top_key}:\n{indented_block}\n"));
        (out, true)
    };
    write_backup_once(backup_file, || YamlMcpBackup { config_existed: target.exists(), created_section, previous_entry: None })?;
    storage::write_private_file_at_user_path(target, updated.as_bytes())?;
    Ok(())
}

fn remove_yaml_mcp_sequence(
    target: &Path, top_key: &str, start_marker: &str, end_marker: &str, backup_file: &Path,
) -> Result<bool, AgentError> {
    if !target.exists() { return Ok(false); }
    let existing = fs::read_to_string(target)?;
    if !existing.contains(start_marker) { return Ok(false); }
    let backup = load_yaml_mcp_backup_or_legacy(backup_file);
    let stripped = strip_yaml_marker_lines(&existing, start_marker, end_marker);
    let mut lines: Vec<String> = stripped.lines().map(ToString::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    if backup.created_section && let Some((start, end)) = find_yaml_top_section(&refs, top_key)
        && !lines[(start + 1)..end].iter().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
    {
        lines.drain(start..end);
    }
    let trimmed = lines.join("\n").trim_matches('\n').to_string();
    let cleaned = if trimmed.is_empty() { String::new() } else { format!("{trimmed}\n") };
    write_or_remove_if_empty(target, &cleaned, backup.config_existed)?;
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
const CODEX_LOCAL_PROFILE_REL: &str = ".codex/cloak_local.config.toml";
const CODEX_CLOUD_PROFILE_REL: &str = ".codex/cloak_cloud.config.toml";
const CODEX_PROFILE_START: &str = "# >>> cloak-managed-profile >>>";
const CODEX_PROFILE_END: &str = "# <<< cloak-managed-profile <<<";
const DEFAULT_CODEX_LOCAL_MODEL: &str = "cloak-local-only";

#[derive(Debug, Default, Serialize, Deserialize)]
struct ProfileFileBackup {
    existed: bool,
    previous_content: Option<String>,
    #[serde(default)]
    written_digest: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CodexAgentsBackup {
    #[serde(default)]
    existed: bool,
    #[serde(default)]
    had_agents_section: bool,
    #[serde(default)]
    previous_values: BTreeMap<String, Option<String>>,
    #[serde(default)]
    written_digest: Option<String>,
    #[serde(default)]
    local_profile: Option<ProfileFileBackup>,
    #[serde(default)]
    cloud_profile: Option<ProfileFileBackup>,
    #[serde(default)]
    legacy_cleaned: bool,
    #[serde(default)]
    consumed: bool,
}

struct ParsedCodexProfile {
    model: Option<String>,
    effort: Option<String>,
}

fn codex_block_has_url(path: &Path, start: &str, end: &str, url: &str) -> bool {
    storage::reject_symlink_path(path).is_ok()
        && fs::read_to_string(path)
            .ok()
            .and_then(|t| managed_block(&t, start, end).ok().flatten().map(str::to_owned))
            .is_some_and(|block| block.contains(url))
}

fn extract_codex_provider_field(path: &Path, key: &str) -> Option<String> {
    storage::reject_symlink_path(path).ok()?;
    let text = fs::read_to_string(path).ok()?;
    let managed = managed_block(&text, AgentAutoWirer::MANAGED_START, AgentAutoWirer::MANAGED_END)
        .ok()
        .flatten();
    for source in [managed, Some(text.as_str())].into_iter().flatten() {
        let map = parse_toml_section(source, "model_providers.cloak");
        if let Some(raw) = map.get(key)
            && let Some(val) = parse_toml_string(raw)
            && !val.trim().is_empty()
        {
            return Some(val);
        }
    }
    None
}

fn extract_codex_api_key(path: &Path) -> Option<String> {
    extract_codex_provider_field(path, "experimental_bearer_token")
}

fn extract_toml_inline_table_value(raw: &str, target_key: &str) -> Option<String> {
    let inner = strip_toml_inline_comment(raw).strip_prefix('{')?.strip_suffix('}')?;
    for pair in inner.split(',') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        let key = parse_toml_string(k.trim()).unwrap_or_else(|| k.trim().to_string());
        if key.eq_ignore_ascii_case(target_key) {
            return parse_toml_string(v.trim());
        }
    }
    None
}

fn toml_mcp_fields(tool_id: &str) -> (&'static str, &'static str) {
    if tool_id == "grok-build" {
        ("mcp_servers.cloak-context", "headers")
    } else {
        ("mcp_servers.cloak_context", "http_headers")
    }
}

fn toml_mcp_api_key(text: &str, tool_id: &str) -> Option<String> {
    let (table, headers) = toml_mcp_fields(tool_id);
    let map = parse_toml_section(text, table);
    let auth = map.get(headers).and_then(|raw| extract_toml_inline_table_value(raw, "Authorization"))
        .or_else(|| parse_toml_string(parse_toml_section(text, &format!("{table}.{headers}")).get("Authorization")?))?;
    let token = auth.trim().strip_prefix("Bearer ").or_else(|| auth.trim().strip_prefix("bearer "))?.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

fn extract_env_var_from_tool(tool_id: &str, key: &str, home: &Path) -> Option<String> {
    AGENT_EXTS.iter().find_map(|ext| {
        let text = fs::read_to_string(home.join(format!(".cloak/agents/{tool_id}.{ext}"))).ok()?;
        extract_env_keys_from_text(&text, &[key])
    })
}

fn extract_codex_base_url(home: &Path, fallback_port: u16) -> String {
    let config_path = home.join(".codex/config.toml");
    extract_codex_provider_field(&config_path, "base_url")
        .or_else(|| extract_env_var_from_tool("codex", "OPENAI_BASE_URL", home))
        .filter(|u| !u.trim().is_empty() && !u.chars().any(char::is_control))
        .unwrap_or_else(|| format!("http://127.0.0.1:{fallback_port}/v1"))
}

fn is_cloak_virtual_model(model: &str) -> bool {
    matches!(
        model.trim().to_ascii_lowercase().as_str(),
        "" | "cloak"
            | "cloak-local"
            | "cloak-local-only"
            | "cloak/cloak-local-only"
            | "cloak-auto"
            | "cloak-auto-economy"
            | "cloak-local-model"
    )
}

fn resolve_codex_local_model(requested: Option<&str>) -> String {
    match requested.map(str::trim) {
        Some(m) if !m.is_empty() && !is_cloak_virtual_model(m) => m.to_string(),
        _ => DEFAULT_CODEX_LOCAL_MODEL.to_string(),
    }
}

fn parse_toml_top_level(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in raw.lines() {
        if is_toml_section_header(line).is_some() {
            break;
        }
        if let Some((k, v)) = parse_toml_kv(line) {
            out.insert(k.to_string(), v.to_string());
        }
    }
    out
}

fn read_codex_split_profile(path: &Path, expected_provider: &str) -> Option<ParsedCodexProfile> {
    storage::reject_symlink_path(path).ok()?;
    let raw = fs::read_to_string(path).ok()?;
    let top = parse_toml_top_level(&raw);
    let provider = top.get("model_provider").and_then(|v| parse_toml_string(v));
    let provider_section = parse_toml_section(&raw, &format!("model_providers.{expected_provider}"));
    if provider.as_deref() != Some(expected_provider) || provider_section.is_empty() {
        return None;
    }
    let model = top.get("model").and_then(|v| parse_toml_string(v)).filter(|s| !s.is_empty());
    let effort = top
        .get("model_reasoning_effort")
        .and_then(|v| parse_toml_string(v))
        .filter(|s| !s.is_empty());
    Some(ParsedCodexProfile { model, effort })
}

fn has_active_codex_subagent_backup(path: &Path) -> bool {
    read_backup::<CodexAgentsBackup>(path).ok().flatten().is_some_and(|b| !b.consumed)
}

fn render_codex_profile(
    provider: &str,
    model: &str,
    display_name: &str,
    effort: Option<&str>,
    base_url: &str,
    api_key: Option<&str>,
    extra_header: Option<(&str, &str)>,
) -> String {
    let mut out = format!(
        "{CODEX_PROFILE_START}\n{GENERATED_HEADER}\n\
         model_provider = {}\n\
         model = {}\n",
        toml_quote(provider),
        toml_quote(model),
    );
    if let Some(eff) = effort {
        out.push_str(&format!("model_reasoning_effort = {}\n", toml_quote(eff)));
    }
    out.push_str(&format!(
        "\n[model_providers.{provider}]\n\
         name = {}\n\
         base_url = {}\n\
         wire_api = \"responses\"\n",
        toml_quote(display_name),
        toml_quote(base_url),
    ));
    if let Some(key) = api_key {
        out.push_str(&format!("experimental_bearer_token = {}\n", toml_quote(key)));
    } else {
        out.push_str("env_key = \"CLOAK_CODEX_API_KEY\"\n");
    }
    if let Some((hk, hv)) = extra_header {
        out.push_str(&format!("http_headers = {{ {} = {} }}\n", toml_quote(hk), toml_quote(hv)));
    }
    out.push_str(&format!("{CODEX_PROFILE_END}\n"));
    out
}

fn codex_managed_values(raw: &str) -> BTreeMap<String, Option<String>> {
    let current = parse_toml_agents_section(raw);
    CODEX_AGENT_KEYS.iter().map(|&key| (key.to_owned(), current.get(key).cloned())).collect()
}

fn toml_quote(value: &str) -> String { format!("\"{}\"", yaml_escape_dq(value)) }

fn strip_toml_inline_comment(raw: &str) -> &str {
    let (mut in_dq, mut in_sq, mut esc) = (false, false, false);
    for (idx, ch) in raw.char_indices() {
        if in_dq { if esc { esc = false } else if ch == '\\' { esc = true } else if ch == '"' { in_dq = false } }
        else if in_sq { if ch == '\'' { in_sq = false } }
        else if ch == '"' { in_dq = true; }
        else if ch == '\'' { in_sq = true; }
        else if ch == '#' { return raw[..idx].trim(); }
    }
    raw.trim()
}

fn parse_toml_string(raw: &str) -> Option<String> {
    let s = strip_toml_inline_comment(raw);
    if let Some(inner) = s.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        let (mut out, mut esc) = (String::with_capacity(inner.len()), false);
        for ch in inner.chars() {
            if esc { if !matches!(ch, '\\' | '"') { out.push('\\'); } out.push(ch); esc = false; }
            else if ch == '\\' { esc = true; }
            else { out.push(ch); }
        }
        return Some(out);
    }
    s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')).map(str::to_string)
}

fn is_toml_section_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') { return None; }
    let clean = strip_toml_inline_comment(trimmed);
    if let Some(inner) = clean.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) { Some(inner.trim()) }
    else if !clean.starts_with("[[") { clean.strip_prefix('[').and_then(|s| s.strip_suffix(']')).map(str::trim) }
    else { None }
}

fn find_toml_section_span(lines: &[String], section: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|line| is_toml_section_header(line) == Some(section))?;
    let mut end = lines[(start + 1)..]
        .iter()
        .position(|l| is_toml_section_header(l).is_some())
        .map_or(lines.len(), |off| start + 1 + off);
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some((start, end))
}

fn find_toml_agents_span(lines: &[String]) -> Option<(usize, usize)> {
    find_toml_section_span(lines, "agents")
}

fn parse_toml_kv(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(['#', '[']) { return None; }
    let (k, v) = trimmed.split_once('=')?;
    let key = k.trim();
    (!key.is_empty()).then(|| (key, strip_toml_inline_comment(v)))
}

fn parse_toml_section(raw: &str, section: &str) -> BTreeMap<String, String> {
    let lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    let Some((start, end)) = find_toml_section_span(&lines, section) else {
        return BTreeMap::new();
    };
    lines[(start + 1)..end]
        .iter()
        .filter_map(|l| parse_toml_kv(l).map(|(k, v)| (k.to_string(), v.to_string())))
        .collect()
}

fn parse_toml_agents_section(raw: &str) -> BTreeMap<String, String> {
    parse_toml_section(raw, "agents")
}

fn apply_codex_agents_entries(existing: &str, desired: &BTreeMap<&'static str, Option<String>>, remove_empty_section: bool) -> String {
    let mut lines: Vec<String> = existing.lines().map(ToString::to_string).collect();
    let fmt_trailing = |s: &str| if s.is_empty() { String::new() } else { format!("{s}\n") };
    if let Some((start, end)) = find_toml_agents_span(&lines) {
        let (mut seen, mut updated_body) = (HashSet::new(), Vec::new());
        for line in &lines[(start + 1)..end] {
            if let Some((key, _)) = parse_toml_kv(line) && let Some(target_val) = desired.get(key) {
                if seen.insert(key.to_string()) && let Some(val) = target_val { updated_body.push(format!("{key} = {val}")); }
                continue;
            }
            updated_body.push(line.clone());
        }
        for key in CODEX_AGENT_KEYS {
            if !seen.contains(*key) && let Some(Some(val)) = desired.get(key) { updated_body.push(format!("{key} = {val}")); }
        }
        let has_remaining = updated_body.iter().any(|l| !l.trim().is_empty());
        if remove_empty_section && !has_remaining {
            let mut drain_end = end;
            while drain_end < lines.len() && lines[drain_end].trim().is_empty() { drain_end += 1; }
            lines.drain(start..drain_end);
        } else {
            lines.splice((start + 1)..end, updated_body);
        }
        fmt_trailing(lines.join("\n").trim_matches('\n'))
    } else {
        let block: Vec<String> = CODEX_AGENT_KEYS.iter()
            .filter_map(|k| desired.get(k).and_then(|v| v.as_ref()).map(|val| format!("{k} = {val}"))).collect();
        if block.is_empty() { return fmt_trailing(existing.trim_matches('\n')); }
        let mut out = existing.trim_end_matches('\n').to_string();
        if !out.is_empty() { out.push_str("\n\n"); }
        format!("{out}[agents]\n{}\n", block.join("\n"))
    }
}

fn legacy_agents_desired(backup: &CodexAgentsBackup) -> BTreeMap<&'static str, Option<String>> {
    CODEX_AGENT_KEYS
        .iter()
        .filter_map(|&k| backup.previous_values.get(k).map(|v| (k, v.clone())))
        .collect()
}

fn clean_legacy_codex_agents_toml(config_path: &Path, backup: &mut CodexAgentsBackup) -> Result<bool, AgentError> {
    storage::reject_symlink_path(config_path)?;
    if !config_path.try_exists()? {
        backup.legacy_cleaned = true;
        return Ok(false);
    }
    let existing = fs::read_to_string(config_path)?;
    let has_legacy_backup = !backup.legacy_cleaned && !backup.previous_values.is_empty();
    if has_legacy_backup {
        let current = codex_managed_values(&existing);
        let digest_ok = backup
            .written_digest
            .as_ref()
            .is_none_or(|d| config_digest(&current).ok().as_deref() == Some(d.as_str()));
        if digest_ok && current != backup.previous_values {
            let mut desired = legacy_agents_desired(backup);
            if desired
                .get("default_subagent_model")
                .and_then(|v| v.as_deref())
                .and_then(parse_toml_string)
                .is_some_and(|m| is_cloak_virtual_model(&m))
            {
                desired.insert("default_subagent_model", None);
            }
            let updated = apply_codex_agents_entries(&existing, &desired, !backup.had_agents_section);
            let changed = updated != existing;
            if changed {
                write_or_remove_if_empty(config_path, &updated, backup.existed)?;
            }
            backup.legacy_cleaned = true;
            return Ok(changed);
        }
    }
    // Even without a matching legacy backup, strip only a Cloak virtual `default_subagent_model`
    // without touching any unrelated user `[agents]` settings.
    let current_section = parse_toml_agents_section(&existing);
    let has_virtual_model = current_section
        .get("default_subagent_model")
        .and_then(|v| parse_toml_string(v))
        .is_some_and(|m| is_cloak_virtual_model(&m));
    if !has_virtual_model {
        backup.legacy_cleaned = true;
        return Ok(false);
    }
    let desired = BTreeMap::from([("default_subagent_model", None)]);
    let updated = apply_codex_agents_entries(&existing, &desired, true);
    let changed = updated != existing;
    if changed {
        write_or_remove_if_empty(config_path, &updated, true)?;
    }
    backup.legacy_cleaned = true;
    Ok(changed)
}

fn prepare_profile_backup(
    path: &Path,
    existing_backup: Option<ProfileFileBackup>,
    active_backup: bool,
) -> Result<ProfileFileBackup, AgentError> {
    storage::reject_symlink_path(path)?;
    let existed_now = path.try_exists()?;
    let current = existed_now.then(|| fs::read_to_string(path)).transpose()?;
    if active_backup && let Some(prev) = existing_backup {
        if let Some(curr) = current.as_deref()
            && let Some(digest) = prev.written_digest.as_deref()
            && config_digest(&curr)? != digest
            && prev.previous_content.as_deref() != Some(curr)
        {
            return Err(config_changed());
        }
        return Ok(prev);
    }
    Ok(ProfileFileBackup {
        existed: existed_now,
        previous_content: current,
        written_digest: None,
    })
}

fn check_profile_removable(path: &Path, backup: Option<&ProfileFileBackup>) -> Result<bool, AgentError> {
    storage::reject_symlink_path(path)?;
    if !path.try_exists()? {
        return Ok(backup.is_some_and(|b| b.existed && b.previous_content.is_some()));
    }
    let current = fs::read_to_string(path)?;
    if let Some(prev) = backup {
        if let Some(digest) = prev.written_digest.as_deref()
            && config_digest(&current)? != digest
            && prev.previous_content.as_deref() != Some(current.as_str())
        {
            return Err(config_changed());
        }
        return Ok(true);
    }
    Ok(current.contains(CODEX_PROFILE_START))
}

fn restore_or_remove_profile(path: &Path, backup: Option<&ProfileFileBackup>) -> Result<bool, AgentError> {
    storage::reject_symlink_path(path)?;
    let exists = path.try_exists()?;
    if let Some(prev) = backup {
        if prev.existed {
            let Some(orig) = prev.previous_content.as_deref() else {
                return Err(config_changed());
            };
            let changed = !exists || fs::read_to_string(path).ok().as_deref() != Some(orig);
            if changed {
                storage::write_owner_only_atomically(path, orig.as_bytes())?;
            }
            return Ok(changed);
        }
        if exists {
            fs::remove_file(path)?;
            return Ok(true);
        }
        return Ok(false);
    }
    if exists && fs::read_to_string(path)?.contains(CODEX_PROFILE_START) {
        fs::remove_file(path)?;
        return Ok(true);
    }
    Ok(false)
}

fn apply_codex_split_profiles(
    home: &Path,
    enabled: bool,
    requested_model: Option<&str>,
    effort: Option<&str>,
    backup_file: &Path,
    fallback_port: u16,
) -> Result<Vec<PathBuf>, AgentError> {
    let config_path = home.join(".codex/config.toml");
    let local_path = home.join(CODEX_LOCAL_PROFILE_REL);
    let cloud_path = home.join(CODEX_CLOUD_PROFILE_REL);
    storage::reject_symlink_path(&config_path)?;
    storage::reject_symlink_path(&local_path)?;
    storage::reject_symlink_path(&cloud_path)?;

    let loaded = read_backup::<CodexAgentsBackup>(backup_file)?;
    let active = loaded.as_ref().is_some_and(|b| !b.consumed);
    let mut backup = loaded.unwrap_or_default();

    if !enabled {
        let can_local = check_profile_removable(&local_path, active.then_some(backup.local_profile.as_ref()).flatten())?;
        let can_cloud = check_profile_removable(&cloud_path, active.then_some(backup.cloud_profile.as_ref()).flatten())?;
        let mut updated = Vec::new();
        if clean_legacy_codex_agents_toml(&config_path, &mut backup)? {
            updated.push(config_path);
        }
        let local_bk = active.then_some(backup.local_profile.as_ref()).flatten();
        let cloud_bk = active.then_some(backup.cloud_profile.as_ref()).flatten();
        if can_local && restore_or_remove_profile(&local_path, local_bk)? {
            updated.push(local_path);
        }
        if can_cloud && restore_or_remove_profile(&cloud_path, cloud_bk)? {
            updated.push(cloud_path);
        }
        if backup_file.try_exists()? || !updated.is_empty() {
            if let Some(p) = &mut backup.local_profile {
                p.written_digest = None;
            }
            if let Some(p) = &mut backup.cloud_profile {
                p.written_digest = None;
            }
            backup.consumed = true;
            save_backup(backup_file, &backup)?;
        }
        return Ok(updated);
    }

    let mut local_bk = prepare_profile_backup(&local_path, backup.local_profile.take(), active)?;
    let mut cloud_bk = prepare_profile_backup(&cloud_path, backup.cloud_profile.take(), active)?;

    let local_model = resolve_codex_local_model(requested_model);
    let base_url = extract_codex_base_url(home, fallback_port);
    let api_key = AgentAutoWirer::wired_api_key("codex", home);
    let local_content = render_codex_profile(
        "cloak_local",
        &local_model,
        "Cloak Local ($0)",
        effort,
        &base_url,
        api_key.as_deref(),
        Some(("X-Cloak-Route", "local")),
    );
    let cloud_content = render_codex_profile(
        "cloak",
        "cloak",
        "Cloak Cloud Waterfall",
        effort,
        &base_url,
        api_key.as_deref(),
        None,
    );

    local_bk.written_digest = Some(config_digest(&local_content)?);
    cloud_bk.written_digest = Some(config_digest(&cloud_content)?);
    backup.local_profile = Some(local_bk);
    backup.cloud_profile = Some(cloud_bk);
    backup.consumed = false;

    let mut updated = Vec::new();
    if clean_legacy_codex_agents_toml(&config_path, &mut backup)? {
        updated.push(config_path);
    }
    save_backup(backup_file, &backup)?;
    storage::write_owner_only_atomically(&local_path, local_content.as_bytes())?;
    storage::write_owner_only_atomically(&cloud_path, cloud_content.as_bytes())?;
    updated.push(local_path);
    updated.push(cloud_path);
    Ok(updated)
}

fn restore_codex_split_profiles(home: &Path, backup_file: &Path) -> Result<Option<PathBuf>, AgentError> {
    let config_path = home.join(".codex/config.toml");
    let local_path = home.join(CODEX_LOCAL_PROFILE_REL);
    let cloud_path = home.join(CODEX_CLOUD_PROFILE_REL);
    storage::reject_symlink_path(&config_path)?;
    storage::reject_symlink_path(&local_path)?;
    storage::reject_symlink_path(&cloud_path)?;

    let Some(mut backup) = read_backup::<CodexAgentsBackup>(backup_file)? else {
        return Ok(None);
    };
    if backup.consumed {
        return Ok(None);
    }
    let can_local = check_profile_removable(&local_path, backup.local_profile.as_ref())?;
    let can_cloud = check_profile_removable(&cloud_path, backup.cloud_profile.as_ref())?;

    // Check legacy `[agents]` backup integrity before mutating anything.
    let legacy_restore = if !backup.legacy_cleaned && !backup.previous_values.is_empty() && config_path.try_exists()? {
        let existing = fs::read_to_string(&config_path)?;
        let current = codex_managed_values(&existing);
        if current != backup.previous_values {
            if let Some(digest) = &backup.written_digest
                && config_digest(&current)? != *digest
            {
                return Err(config_changed());
            }
            let desired = legacy_agents_desired(&backup);
            let updated = apply_codex_agents_entries(&existing, &desired, !backup.had_agents_section);
            (updated != existing).then_some(updated)
        } else {
            None
        }
    } else {
        None
    };

    let mut restored_path = None;
    if can_local && restore_or_remove_profile(&local_path, backup.local_profile.as_ref())? {
        restored_path = Some(local_path);
    }
    if can_cloud && restore_or_remove_profile(&cloud_path, backup.cloud_profile.as_ref())? && restored_path.is_none() {
        restored_path = Some(cloud_path);
    }
    if let Some(updated_cfg) = legacy_restore {
        write_or_remove_if_empty(&config_path, &updated_cfg, backup.existed)?;
        if restored_path.is_none() {
            restored_path = Some(config_path);
        }
    }

    backup.legacy_cleaned = true;
    backup.consumed = true;
    if let Some(p) = &mut backup.local_profile {
        p.written_digest = None;
    }
    if let Some(p) = &mut backup.cloud_profile {
        p.written_digest = None;
    }
    save_backup(backup_file, &backup)?;
    Ok(restored_path)
}

fn upsert_pi_subagent_model(target: &Path, model: Option<&str>, backup_file: &Path) -> Result<(), AgentError> {
    let mut root = read_json_object_strict(target)?;
    let Some(cloak) = root.get_mut("providers").and_then(Value::as_object_mut)
        .and_then(|p| p.get_mut("cloak")).and_then(Value::as_object_mut)
    else {
        return Err(AgentError::Policy("Connect Pi to Cloak first before adding a Pi subagent worker model.".into()));
    };
    save_text_backup_once(target, backup_file)?;
    let mut models = cloak.get("models").and_then(Value::as_array).cloned().unwrap_or_default();
    models.retain(|m| m.get("cloakSubagent").and_then(Value::as_bool) != Some(true));
    if let Some(id) = model && !models.iter().any(|m| m.get("id").and_then(Value::as_str) == Some(id)) {
        let label = match id {
            "cloak-local" | "cloak-local-only" => "Cloak Local Worker ($0)",
            "cloak" => "Cloak Cloud Waterfall Worker",
            _ => "Cloak Subagent Worker",
        };
        models.push(json!({ "id": id, "name": label, "cloakSubagent": true }));
    }
    cloak.insert("models".into(), Value::Array(models));
    write_json_pretty(target, &root)
}

fn restore_pi_subagent_model(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    let backup: TextBackup = serde_json::from_slice(&fs::read(backup_file)?)?;
    let mut root = read_json_object_strict(target)?;
    let mut changed = false;
    if let Some(models) = root.get_mut("providers").and_then(Value::as_object_mut)
        .and_then(|p| p.get_mut("cloak")).and_then(Value::as_object_mut)
        .and_then(|c| c.get_mut("models")).and_then(Value::as_array_mut)
    {
        let before = models.len();
        models.retain(|m| m.get("cloakSubagent").and_then(Value::as_bool) != Some(true));
        changed = models.len() != before;
    }
    if changed { restore_json_or_original(target, &root, Some(&backup))?; }
    fs::remove_file(backup_file)?;
    Ok(changed)
}
#[cfg(test)]
mod tests { use super::*;
    fn mk_tool(id: &str, name: &str, path: &str) -> DetectedCodingTool { DetectedCodingTool { id: id.into(), name: name.into(), path: path.into(), wired: false, wsl: false } }
    #[test]
    fn knows_all_fourteen_coding_tools() {
        let actual: Vec<&str> = LocalToolDetector::KNOWN_SPECS.iter().map(|s| s.id).collect();
        let unique: std::collections::HashSet<&str> = actual.iter().copied().collect();
        assert_eq!(actual.len(), unique.len(), "duplicate tool spec ids");
        for expected in ["claude-code", "claude-desktop", "antigravity", "opencode", "goose", "grok-build", "codex", "pi", "omp", "t3-desktop", "prime-agent", "fx", "hermes", "aider", "cline", "continue", "zed"] {
            assert!(actual.contains(&expected), "missing tool spec {expected}");
        }
        assert_eq!(LocalToolDetector::spec_by_id("codex").map(|s| s.name), Some("ChatGPT"));
        assert_eq!(LocalToolDetector::spec_by_id("antigravity").map(|s| s.name), Some("Antigravity")); assert_eq!(LocalToolDetector::spec_by_id("pi").map(|s| s.name), Some("Pi"));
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
        assert!(codex_out.summary.contains(".ps1") && codex_out.launch_hint.as_deref().is_some_and(|h| h.contains("codex"))); assert!(home.join(".cloak/agents/codex.ps1").exists() && home.join(".cloak/agents/codex.cmd").exists());
        assert!(AgentAutoWirer::is_wired("codex", base_url, openai_url, home)); assert_eq!(AgentAutoWirer::wired_api_key("codex", home).as_deref(), Some(api_key.as_str()));
        assert!(AgentAutoWirer::unwire("codex", home, None).unwrap()); assert!(!home.join(".cloak/agents/codex.ps1").exists() && !home.join(".cloak/agents/codex.cmd").exists());
        assert!(!AgentAutoWirer::is_wired("codex", base_url, openai_url, home)); for spec in LocalToolDetector::KNOWN_SPECS {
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
