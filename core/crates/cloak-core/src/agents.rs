use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::storage;

/// Detected local coding agent CLI/app (matching `docs/windows-plan.md` Section 3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedCodingTool {
    pub id: String,
    pub name: String,
    pub path: String,
    pub wired: bool,
    pub wsl: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub binaries: &'static [&'static str],
    pub mac_app_bundles: &'static [&'static str],
    pub windows_app_rel_paths: &'static [&'static str],
    pub linux_config_rel_paths: &'static [&'static str],
}

/// Read-only local detector for all 12 coding agent CLIs & apps supported by Regents Cloak.
/// Matches `LocalToolDetector.swift` 1:1 plus Windows executable extensions, Linux desktop/Snap/Flatpak paths, and WSL2 helper.
pub struct LocalToolDetector;

impl LocalToolDetector {
    pub const KNOWN_SPECS: &'static [ToolSpec] = &[
        ToolSpec {
            id: "claude-code",
            name: "Claude Code",
            binaries: &["claude"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "opencode",
            name: "OpenCode",
            binaries: &["opencode"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "goose",
            name: "Goose",
            binaries: &["goose"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[".config/goose"],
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
        },
        ToolSpec {
            id: "codex",
            name: "Codex",
            binaries: &["codex"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "prime-agent",
            name: "Prime Agent",
            binaries: &["prime-agent"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "fx",
            name: "fx (Vercel Labs)",
            binaries: &["fx"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "hermes",
            name: "Hermes",
            binaries: &["hermes"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "aider",
            name: "Aider",
            binaries: &["aider"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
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
        },
        ToolSpec {
            id: "continue",
            name: "Continue",
            binaries: &["cn", "continue"],
            mac_app_bundles: &[],
            windows_app_rel_paths: &[],
            linux_config_rel_paths: &[],
        },
        ToolSpec {
            id: "zed",
            name: "Zed",
            binaries: &["zed"],
            mac_app_bundles: &["/Applications/Zed.app"],
            windows_app_rel_paths: &[r"AppData\Local\Programs\Zed\Zed.exe"],
            linux_config_rel_paths: &[".config/zed", ".config/Zed"],
        },
    ];

    /// Known Linux desktop editor & agent configuration roots under `$HOME/.config`.
    pub const LINUX_DESKTOP_CONFIG_ROOTS: &'static [(&'static str, &'static str)] = &[
        ("vscode", ".config/Code"),
        ("cursor", ".config/Cursor"),
        ("windsurf", ".config/Windsurf"),
        ("zed", ".config/Zed"),
        ("zed", ".config/zed"),
        ("goose", ".config/goose"),
    ];

    /// Discovers existing Linux desktop editor/agent config directories under `home`
    /// (`~/.config/{Code,Cursor,Windsurf,Zed,zed,goose}`).
    pub fn detect_linux_desktop_configs(home: &Path) -> Vec<(&'static str, PathBuf)> {
        let mut found = Vec::new();
        for &(id, rel) in Self::LINUX_DESKTOP_CONFIG_ROOTS {
            let candidate = home.join(rel);
            if candidate.is_dir() {
                found.push((id, candidate));
            }
        }
        found
    }

    /// Standard Linux CLI binary search paths (user bins, Cargo, npm-global, nvm, Snap, Flatpak).
    pub fn linux_search_directories(home: &Path) -> Vec<PathBuf> {
        let mut candidates = vec![
            home.join(".local").join("bin"),
            home.join(".cargo").join("bin"),
            home.join(".npm-global").join("bin"),
            home.join(".bun").join("bin"),
        ];

        let nvm_versions = home.join(".nvm").join("versions").join("node");
        if let Ok(entries) = fs::read_dir(&nvm_versions) {
            let mut bins: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin"))
                .filter(|p| p.is_dir())
                .collect();
            bins.sort();
            bins.reverse();
            candidates.extend(bins);
        }

        candidates.extend([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/snap/bin"),
            home.join(".local")
                .join("share")
                .join("flatpak")
                .join("exports")
                .join("bin"),
            PathBuf::from("/var/lib/flatpak/exports/bin"),
        ]);
        candidates
    }

    pub fn spec_by_id(id: &str) -> Option<&'static ToolSpec> {
        Self::KNOWN_SPECS.iter().find(|s| s.id == id)
    }

    /// Standard CLI binary directories plus process `PATH` (cross-platform Windows + Unix).
    pub fn default_search_directories(home: &Path) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let mut dirs = Vec::new();

        let mut candidates = vec![
            home.join(".local").join("bin"),
            home.join(".npm-global").join("bin"),
            home.join(".bun").join("bin"),
            home.join(".cargo").join("bin"),
        ];

        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA")
                && !appdata.trim().is_empty()
            {
                candidates.push(PathBuf::from(appdata).join("npm"));
            }
            if let Ok(local_appdata) = std::env::var("LOCALAPPDATA")
                && !local_appdata.trim().is_empty()
            {
                candidates.push(PathBuf::from(&local_appdata).join("Programs"));
                candidates.push(PathBuf::from(&local_appdata).join("Microsoft").join("WinGet").join("Links"));
            }
            candidates.push(home.join("scoop").join("shims"));
        }
        #[cfg(target_os = "macos")]
        {
            candidates.push(PathBuf::from("/opt/homebrew/bin"));
            candidates.push(PathBuf::from("/usr/local/bin"));
        }
        #[cfg(target_os = "linux")]
        {
            candidates.extend(Self::linux_search_directories(home));
        }
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
        {
            candidates.push(PathBuf::from("/usr/local/bin"));
            candidates.push(PathBuf::from("/usr/bin"));
        }

        if let Some(path_var) = std::env::var_os("PATH") {
            candidates.extend(std::env::split_paths(&path_var));
        }

        for dir in candidates {
            let key = dir.to_string_lossy().to_string();
            if !key.is_empty() && seen.insert(key) {
                dirs.push(dir);
            }
        }
        dirs
    }

    /// Detects installed tools across `search_dirs` (and OS app locations), annotating each
    /// with whether it is currently wired to `base_url` / `openai_base_url`.
    pub fn detect_installed(
        home: &Path,
        base_url: &str,
        openai_base_url: &str,
        search_dirs: Option<&[PathBuf]>,
        check_app_bundles: bool,
    ) -> Vec<DetectedCodingTool> {
        let owned_dirs;
        let dirs = match search_dirs {
            Some(d) => d,
            None => {
                owned_dirs = Self::default_search_directories(home);
                &owned_dirs
            }
        };

        let mut found = Vec::new();
        for spec in Self::KNOWN_SPECS {
            if let Some(match_path) =
                Self::first_match(spec, dirs, home, check_app_bundles)
            {
                let wired = AgentAutoWirer::is_wired(spec.id, base_url, openai_base_url, home);
                found.push(DetectedCodingTool {
                    id: spec.id.to_string(),
                    name: spec.name.to_string(),
                    path: match_path,
                    wired,
                    wsl: false,
                });
            }
        }
        found
    }

    /// Parses output lines of the form `<tool_id>=<unix_path>` emitted by a WSL2 probe script.
    pub fn parse_wsl_probe_output(output: &str) -> Vec<DetectedCodingTool> {
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        for raw_line in output.lines() {
            let line = raw_line.trim();
            let Some((id, path)) = line.split_once('=') else {
                continue;
            };
            let path = path.trim();
            if path.is_empty() || !seen.insert(id.to_string()) {
                continue;
            }
            if let Some(spec) = Self::spec_by_id(id) {
                found.push(DetectedCodingTool {
                    id: spec.id.to_string(),
                    name: spec.name.to_string(),
                    path: path.to_string(),
                    wired: false,
                    wsl: true,
                });
            }
        }
        found
    }

    /// On Windows, probes the default WSL2 distribution for Linux coding CLIs (zero network).
    /// Returns empty cleanly when WSL2 is unavailable or on non-Windows hosts.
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
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let output = cmd.output();
            if let Ok(out) = output
                && out.status.success()
            {
                return Self::parse_wsl_probe_output(&String::from_utf8_lossy(&out.stdout));
            }
            Vec::new()
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    }

    fn first_match(
        spec: &ToolSpec,
        dirs: &[PathBuf],
        home: &Path,
        check_app_bundles: bool,
    ) -> Option<String> {
        for dir in dirs {
            for bin in spec.binaries {
                if let Some(found) = find_executable_in_dir(dir, bin) {
                    return Some(found.to_string_lossy().to_string());
                }
            }
        }
        if check_app_bundles {
            #[cfg(target_os = "macos")]
            {
                for bundle in spec.mac_app_bundles {
                    if Path::new(bundle).exists() {
                        return Some((*bundle).to_string());
                    }
                }
            }
            #[cfg(windows)]
            {
                for rel in spec.windows_app_rel_paths {
                    let candidate = home.join(rel);
                    if candidate.exists() {
                        return Some(candidate.to_string_lossy().to_string());
                    }
                }
            }
            #[cfg(target_os = "linux")]
            {
                for rel in spec.linux_config_rel_paths {
                    let candidate = home.join(rel);
                    if candidate.exists() {
                        return Some(candidate.to_string_lossy().to_string());
                    }
                }
            }
            let _ = home;
        }
        None
    }
}

fn find_executable_in_dir(dir: &Path, bin: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for ext in [".exe", ".cmd", ".bat", ".ps1", ""] {
            let candidate = dir.join(format!("{bin}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let candidate = dir.join(bin);
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
            && (meta.permissions().mode() & 0o111) != 0
        {
            return Some(candidate);
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WiringMode {
    NativeConfig,
    EnvProfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetShell {
    Unix,
    Fish,
    Windows,
}

impl TargetShell {
    pub const fn current() -> Self {
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(not(windows))]
        {
            Self::Unix
        }
    }

    /// Detects the active user shell from environment (`SHELL` ending in `/fish` on Unix).
    pub fn detect_for_env() -> Self {
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(not(windows))]
        {
            if let Ok(shell) = std::env::var("SHELL")
                && Path::new(&shell)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("fish"))
            {
                return Self::Fish;
            }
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

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("Cloak couldn't change that app's settings file. Close the app, then try again.")]
    Io(#[from] std::io::Error),
    #[error("That app's settings file couldn't be read. Fix or remove it, then try again.")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Serialize, Deserialize)]
struct JsonBackup {
    existed: bool,
    previous_values: std::collections::BTreeMap<String, Option<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct TextBackup {
    existed: bool,
    previous_content: Option<String>,
}

/// Safe, reversible 1-click config wirer for all 12 coding agents.
/// Matches `AgentAutoWirer.swift` 1:1 plus Windows PowerShell `.ps1` + `.cmd` env profiles.
pub struct AgentAutoWirer;

impl AgentAutoWirer {
    const MANAGED_START: &'static str = "# >>> cloak-managed >>>";
    const MANAGED_END: &'static str = "# <<< cloak-managed <<<";

    pub fn is_wired(tool_id: &str, base_url: &str, openai_base_url: &str, home: &Path) -> bool {
        match tool_id {
            "claude-code" => {
                let path = home.join(".claude").join("settings.json");
                read_json_object(&path)
                    .and_then(|root| root.get("env")?.get("ANTHROPIC_BASE_URL")?.as_str().map(str::to_string))
                    .is_some_and(|v| v == base_url)
            }
            "opencode" => {
                let path = home.join(".config").join("opencode").join("opencode.json");
                read_json_object(&path)
                    .and_then(|root| {
                        root.get("provider")?
                            .get("cloak")?
                            .get("options")?
                            .get("baseURL")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .is_some_and(|v| v == openai_base_url)
            }
            "goose" => {
                let path = goose_config_path(home, TargetShell::current());
                fs::read_to_string(path)
                    .is_ok_and(|text| text.contains(Self::MANAGED_START) && text.contains(base_url))
            }
            "codex" => {
                let path = home.join(".codex").join("config.toml");
                fs::read_to_string(path).is_ok_and(|text| {
                    text.contains(Self::MANAGED_START) && text.contains(openai_base_url)
                })
            }
            "prime-agent" => {
                let path = home.join(".prime").join("agent").join("models.json");
                read_json_object(&path)
                    .and_then(|root| {
                        root.get("providers")?
                            .get("cloak")?
                            .get("baseUrl")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .is_some_and(|v| v == openai_base_url)
            }
            "fx" => {
                let path = home.join(".fx").join("settings.json");
                read_json_object(&path)
                    .and_then(|root| {
                        root.get("providers")?
                            .get("cloak")?
                            .get("base_url")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .is_some_and(|v| v == openai_base_url)
            }
            _ => {
                for ext in ["env", "fish", "ps1", "cmd"] {
                    let path = home.join(".cloak").join("agents").join(format!("{tool_id}.{ext}"));
                    if let Ok(text) = fs::read_to_string(path)
                        && (text.contains(openai_base_url) || text.contains(base_url))
                    {
                        return true;
                    }
                }
                let fish_conf = Self::fish_conf_path(home);
                if let Ok(text) = fs::read_to_string(fish_conf)
                    && text.contains(&fish_block_start(tool_id))
                    && (text.contains(openai_base_url) || text.contains(base_url))
                {
                    return true;
                }
                false
            }
        }
    }

    pub fn wired_api_key(tool_id: &str, home: &Path) -> Option<String> {
        match tool_id {
            "claude-code" => {
                let path = home.join(".claude").join("settings.json");
                read_json_object(&path)
                    .and_then(|root| root.get("env")?.get("ANTHROPIC_API_KEY")?.as_str().map(str::to_string))
                    .filter(|s| !s.is_empty())
            }
            "opencode" => {
                let path = home.join(".config").join("opencode").join("opencode.json");
                read_json_object(&path)
                    .and_then(|root| {
                        root.get("provider")?
                            .get("cloak")?
                            .get("options")?
                            .get("apiKey")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .filter(|s| !s.is_empty())
            }
            "goose" => {
                let path = goose_config_path(home, TargetShell::current());
                let text = fs::read_to_string(path).ok()?;
                for line in text.lines() {
                    let trimmed = line.trim();
                    if let Some(rest) = trimmed.strip_prefix("OPENAI_API_KEY:") {
                        let cleaned = rest.trim().trim_matches(['"', '\'']);
                        if !cleaned.is_empty() {
                            return Some(cleaned.to_string());
                        }
                    }
                }
                None
            }
            "prime-agent" => {
                let path = home.join(".prime").join("agent").join("models.json");
                read_json_object(&path)
                    .and_then(|root| {
                        root.get("providers")?
                            .get("cloak")?
                            .get("apiKey")?
                            .as_str()
                            .map(str::to_string)
                    })
                    .filter(|s| !s.is_empty())
            }
            _ => {
                for ext in ["env", "fish", "ps1", "cmd"] {
                    let path = home.join(".cloak").join("agents").join(format!("{tool_id}.{ext}"));
                    if let Ok(text) = fs::read_to_string(path)
                        && let Some(key) = extract_api_key_from_env_text(&text)
                    {
                        return Some(key);
                    }
                }
                None
            }
        }
    }

    /// Safely wires `tool` using the current host's native shell format.
    pub fn wire(
        tool: &DetectedCodingTool,
        base_url: &str,
        openai_base_url: &str,
        api_key: &str,
        home: &Path,
        backup_dir: Option<&Path>,
    ) -> Result<WireOutcome, AgentError> {
        Self::wire_with_shell(
            tool,
            base_url,
            openai_base_url,
            api_key,
            home,
            backup_dir,
            TargetShell::current(),
        )
    }

    /// Safely wires `tool` targeting a specific shell (`Unix` `.env` or `Windows` `.ps1` + `.cmd`).
    pub fn wire_with_shell(
        tool: &DetectedCodingTool,
        base_url: &str,
        openai_base_url: &str,
        api_key: &str,
        home: &Path,
        backup_dir: Option<&Path>,
        shell: TargetShell,
    ) -> Result<WireOutcome, AgentError> {
        let default_backups = home.join(".cloak").join("agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        storage::make_owner_only_dir(backups)?;

        match tool.id.as_str() {
            "claude-code" => {
                let target = home.join(".claude").join("settings.json");
                merge_claude_code_settings(
                    &target,
                    base_url,
                    api_key,
                    &backups.join("claude-code.json"),
                )?;
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::NativeConfig,
                    config_path: target.to_string_lossy().to_string(),
                    summary: "Set ~/.claude/settings.json to send Claude Code through Cloak, with nonessential telemetry off.".to_string(),
                    launch_hint: Some("Run `claude` in any terminal. Requests now go through Cloak.".to_string()),
                })
            }
            "opencode" => {
                let target = home.join(".config").join("opencode").join("opencode.json");
                merge_opencode_settings(
                    &target,
                    openai_base_url,
                    api_key,
                    &backups.join("opencode.json"),
                )?;
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::NativeConfig,
                    config_path: target.to_string_lossy().to_string(),
                    summary: "Added the `cloak` provider to ~/.config/opencode/opencode.json."
                        .to_string(),
                    launch_hint: Some("Open OpenCode and select the Cloak provider.".to_string()),
                })
            }
            "goose" => {
                let target = goose_config_path(home, shell);
                let block = format!(
                    "{start}\nGOOSE_PROVIDER: openai\nOPENAI_HOST: \"{base_url}\"\nOPENAI_BASE_PATH: \"v1/chat/completions\"\nOPENAI_API_KEY: \"{api_key}\"\n{end}",
                    start = Self::MANAGED_START,
                    end = Self::MANAGED_END
                );
                merge_managed_block(&target, &block, &backups.join("goose.json"))?;
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::NativeConfig,
                    config_path: target.to_string_lossy().to_string(),
                    summary: format!(
                        "Added Cloak's OpenAI settings to {}.",
                        target.display()
                    ),
                    launch_hint: Some("Run `goose session`. Requests now go through Cloak.".to_string()),
                })
            }
            "codex" => {
                let target = home.join(".codex").join("config.toml");
                let env_path = write_env_profiles(
                    &tool.id,
                    &[
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                        ("CLOAK_CODEX_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                let block = format!(
                    "{start}\n[model_providers.cloak]\nname = \"Cloak\"\nbase_url = \"{openai_base_url}\"\nenv_key = \"CLOAK_CODEX_API_KEY\"\nwire_api = \"chat\"\n{end}",
                    start = Self::MANAGED_START,
                    end = Self::MANAGED_END
                );
                merge_managed_block(&target, &block, &backups.join("codex.json"))?;
                let hint = match shell {
                    TargetShell::Unix => {
                        "Run `source ~/.cloak/agents/codex.env && codex -c model_provider=cloak`."
                            .to_string()
                    }
                    TargetShell::Fish => {
                        "Open a new Fish shell (loads ~/.config/fish/conf.d/regents-cloak.fish) or run `source ~/.cloak/agents/codex.fish; and codex -c model_provider=cloak`."
                            .to_string()
                    }
                    TargetShell::Windows => {
                        "Run `. \"$HOME\\.cloak\\agents\\codex.ps1\"; codex -c model_provider=cloak` in PowerShell."
                            .to_string()
                    }
                };
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::NativeConfig,
                    config_path: target.to_string_lossy().to_string(),
                    summary: format!(
                        "Added `[model_providers.cloak]` to {} and saved a Cloak profile to {}.",
                        target.display(),
                        env_path.display()
                    ),
                    launch_hint: Some(hint),
                })
            }
            "prime-agent" => {
                let target = home.join(".prime").join("agent").join("models.json");
                merge_prime_agent_models(
                    &target,
                    openai_base_url,
                    api_key,
                    &backups.join("prime-agent.json"),
                )?;
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::NativeConfig,
                    config_path: target.to_string_lossy().to_string(),
                    summary: "Added the `cloak` provider to ~/.prime/agent/models.json (owner-only).".to_string(),
                    launch_hint: Some("Run `prime-agent --provider cloak --model cloak`. Requests now go through Cloak.".to_string()),
                })
            }
            "fx" => {
                let target = home.join(".fx").join("settings.json");
                let env_path = write_env_profiles(
                    &tool.id,
                    &[
                        ("CLOAK_FX_API_KEY", api_key),
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                merge_fx_settings(&target, openai_base_url, &backups.join("fx.json"))?;
                let hint = match shell {
                    TargetShell::Unix => "source ~/.cloak/agents/fx.env && fx --provider cloak".to_string(),
                    TargetShell::Fish => "source ~/.cloak/agents/fx.fish; and fx --provider cloak".to_string(),
                    TargetShell::Windows => ". \"$HOME\\.cloak\\agents\\fx.ps1\"; fx --provider cloak".to_string(),
                };
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::NativeConfig,
                    config_path: target.to_string_lossy().to_string(),
                    summary: format!(
                        "Added the `cloak` provider to {} and saved a Cloak profile to {}.",
                        target.display(),
                        env_path.display()
                    ),
                    launch_hint: Some(hint),
                })
            }
            "hermes" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)],
                    home,
                    shell,
                )?;
                Ok(env_outcome(tool, env_path, shell, "hermes", None))
            }
            "aider" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[
                        ("OPENAI_API_BASE", openai_base_url),
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                Ok(env_outcome(
                    tool,
                    env_path,
                    shell,
                    "aider --model openai/cloak",
                    None,
                ))
            }
            "cline" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                        ("ANTHROPIC_BASE_URL", base_url),
                        ("ANTHROPIC_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                Ok(env_outcome(
                    tool,
                    env_path,
                    shell,
                    "cline",
                    Some(format!(
                        "(or set OpenAI-Compatible Base URL to {openai_base_url})"
                    )),
                ))
            }
            "continue" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)],
                    home,
                    shell,
                )?;
                Ok(env_outcome(
                    tool,
                    env_path,
                    shell,
                    "cn",
                    Some(format!(
                        "(or set apiBase: {openai_base_url} in ~/.continue/config.yaml)"
                    )),
                ))
            }
            "zed" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                        ("ANTHROPIC_BASE_URL", base_url),
                        ("ANTHROPIC_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                let hint = format!(
                    "In Zed Settings → Agent Panel → OpenAI Compatible, set api_url to {openai_base_url} (or load {}).",
                    env_path.display()
                );
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().to_string(),
                    summary: format!("Saved owner-only Cloak profile to {}.", env_path.display()),
                    launch_hint: Some(hint),
                })
            }
            "grok-build" => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[
                        ("OPENAI_BASE_URL", openai_base_url),
                        ("OPENAI_API_KEY", api_key),
                        ("XAI_API_BASE", openai_base_url),
                        ("XAI_API_KEY", api_key),
                    ],
                    home,
                    shell,
                )?;
                let is_gui = tool.path.ends_with(".app")
                    || tool.path.to_ascii_lowercase().ends_with("cursor.exe")
                    || tool.path.to_ascii_lowercase().ends_with("grok build.exe")
                    || tool.path.contains(".config/Cursor")
                    || tool.path.contains(".config/Windsurf");
                let hint = if is_gui {
                    format!(
                        "In Grok Build Settings → Models → Override OpenAI Base URL, paste {openai_base_url} and your Cloak API key (or load {}).",
                        env_path.display()
                    )
                } else {
                    match shell {
                        TargetShell::Unix => "source ~/.cloak/agents/grok-build.env && grok".to_string(),
                        TargetShell::Fish => "source ~/.cloak/agents/grok-build.fish; and grok".to_string(),
                        TargetShell::Windows => ". \"$HOME\\.cloak\\agents\\grok-build.ps1\"; grok".to_string(),
                    }
                };
                Ok(WireOutcome {
                    tool_id: tool.id.clone(),
                    tool_name: tool.name.clone(),
                    mode: WiringMode::EnvProfile,
                    config_path: env_path.to_string_lossy().to_string(),
                    summary: format!(
                        "Saved owner-only Cloak credentials to {}.",
                        env_path.display()
                    ),
                    launch_hint: Some(hint),
                })
            }
            _ => {
                let env_path = write_env_profiles(
                    &tool.id,
                    &[("OPENAI_BASE_URL", openai_base_url), ("OPENAI_API_KEY", api_key)],
                    home,
                    shell,
                )?;
                Ok(env_outcome(tool, env_path, shell, "", None))
            }
        }
    }

    /// Reverses Cloak's wiring for `tool_id`, restoring any backed-up config values cleanly.
    pub fn unwire(
        tool_id: &str,
        home: &Path,
        backup_dir: Option<&Path>,
    ) -> Result<bool, AgentError> {
        let default_backups = home.join(".cloak").join("agent-backups");
        let backups = backup_dir.unwrap_or(&default_backups);
        let changed = match tool_id {
            "claude-code" => {
                let target = home.join(".claude").join("settings.json");
                restore_claude_code_settings(&target, &backups.join("claude-code.json"))?
            }
            "opencode" => {
                let target = home.join(".config").join("opencode").join("opencode.json");
                restore_provider_entry(
                    &target,
                    "provider",
                    "cloak",
                    &backups.join("opencode.json"),
                )?
            }
            "goose" => {
                let target = goose_config_path(home, TargetShell::current());
                remove_managed_block(&target, &backups.join("goose.json"))?
            }
            "codex" => {
                let target = home.join(".codex").join("config.toml");
                let mut c = remove_managed_block(&target, &backups.join("codex.json"))?;
                c |= remove_env_profiles("codex", home);
                c
            }
            "prime-agent" => {
                let target = home.join(".prime").join("agent").join("models.json");
                restore_provider_entry(
                    &target,
                    "providers",
                    "cloak",
                    &backups.join("prime-agent.json"),
                )?
            }
            "fx" => {
                let target = home.join(".fx").join("settings.json");
                let mut c = restore_provider_entry(
                    &target,
                    "providers",
                    "cloak",
                    &backups.join("fx.json"),
                )?;
                c |= remove_env_profiles("fx", home);
                c
            }
            _ => remove_env_profiles(tool_id, home),
        };
        Ok(changed)
    }

    /// Path to Cloak's Fish shell autoload profile (`~/.config/fish/conf.d/regents-cloak.fish`).
    pub fn fish_conf_path(home: &Path) -> PathBuf {
        home.join(".config")
            .join("fish")
            .join("conf.d")
            .join("regents-cloak.fish")
    }

    /// Idempotently writes a tool-scoped `set -gx` block into `~/.config/fish/conf.d/regents-cloak.fish`
    /// with owner-only (`0o600`) permissions, preserving unrelated blocks and user lines.
    pub fn wire_fish_conf(
        tool_id: &str,
        vars: &[(&str, &str)],
        home: &Path,
    ) -> Result<PathBuf, AgentError> {
        let target = Self::fish_conf_path(home);
        let existing = fs::read_to_string(&target).unwrap_or_default();
        let cleaned = strip_tool_managed_block(&existing, tool_id);
        let block = render_fish_managed_block(tool_id, vars);
        let updated = if cleaned.trim().is_empty() {
            format!(
                "# Generated by Regents Cloak (127.0.0.1 local privacy gateway)\n{block}\n"
            )
        } else {
            format!("{}\n\n{block}\n", cleaned.trim_end())
        };
        storage::write_owner_only_atomically(&target, updated.as_bytes())?;
        Ok(target)
    }

    /// Idempotently removes `tool_id`'s managed block from `~/.config/fish/conf.d/regents-cloak.fish`,
    /// removing the file cleanly if no custom lines or other tool blocks remain.
    pub fn unwire_fish_conf(tool_id: &str, home: &Path) -> Result<bool, AgentError> {
        let target = Self::fish_conf_path(home);
        if !target.exists() {
            return Ok(false);
        }
        let existing = fs::read_to_string(&target)?;
        let start_marker = fish_block_start(tool_id);
        if !existing.contains(&start_marker) {
            return Ok(false);
        }
        let cleaned = strip_tool_managed_block(&existing, tool_id);
        let has_remaining_content = cleaned.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty()
                && trimmed != "# Generated by Regents Cloak (127.0.0.1 local privacy gateway)"
        });
        if !has_remaining_content {
            let _ = fs::remove_file(&target);
        } else {
            let content = format!("{}\n", cleaned.trim_end());
            storage::write_owner_only_atomically(&target, content.as_bytes())?;
        }
        Ok(true)
    }
}

/// Goose's config file: `%APPDATA%\Block\goose\config\config.yaml` on
/// Windows, `~/.config/goose/config.yaml` elsewhere.
fn goose_config_path(home: &Path, shell: TargetShell) -> PathBuf {
    match shell {
        TargetShell::Unix | TargetShell::Fish => {
            home.join(".config").join("goose").join("config.yaml")
        }
        TargetShell::Windows => home
            .join("AppData")
            .join("Roaming")
            .join("Block")
            .join("goose")
            .join("config")
            .join("config.yaml"),
    }
}

fn env_outcome(
    tool: &DetectedCodingTool,
    env_path: PathBuf,
    shell: TargetShell,
    cmd: &str,
    extra: Option<String>,
) -> WireOutcome {
    let base_hint = match shell {
        TargetShell::Unix => {
            if cmd.is_empty() {
                format!("source ~/.cloak/agents/{}.env", tool.id)
            } else {
                format!("source ~/.cloak/agents/{}.env && {cmd}", tool.id)
            }
        }
        TargetShell::Fish => {
            if cmd.is_empty() {
                format!("source ~/.cloak/agents/{}.fish", tool.id)
            } else {
                format!("source ~/.cloak/agents/{}.fish; and {cmd}", tool.id)
            }
        }
        TargetShell::Windows => {
            if cmd.is_empty() {
                format!(". \"$HOME\\.cloak\\agents\\{}.ps1\"", tool.id)
            } else {
                format!(". \"$HOME\\.cloak\\agents\\{}.ps1\"; {cmd}", tool.id)
            }
        }
    };
    let launch_hint = match extra {
        Some(note) => format!("{base_hint} {note}"),
        None => base_hint,
    };
    WireOutcome {
        tool_id: tool.id.clone(),
        tool_name: tool.name.clone(),
        mode: WiringMode::EnvProfile,
        config_path: env_path.to_string_lossy().to_string(),
        summary: format!("Saved owner-only Cloak profile to {}.", env_path.display()),
        launch_hint: Some(launch_hint),
    }
}

fn escape_fish_double_quoted(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
}

fn fish_block_start(tool_id: &str) -> String {
    format!("# >>> cloak-managed:{tool_id} >>>")
}

fn fish_block_end(tool_id: &str) -> String {
    format!("# <<< cloak-managed:{tool_id} <<<")
}

fn render_fish_managed_block(tool_id: &str, vars: &[(&str, &str)]) -> String {
    let mut block = format!("{}\n", fish_block_start(tool_id));
    for (k, v) in vars {
        let escaped = escape_fish_double_quoted(v);
        block.push_str(&format!("set -gx {k} \"{escaped}\"\n"));
    }
    block.push_str(&fish_block_end(tool_id));
    block
}

fn strip_tool_managed_block(text: &str, tool_id: &str) -> String {
    let start_marker = fish_block_start(tool_id);
    let end_marker = fish_block_end(tool_id);
    let Some(start) = text.find(&start_marker) else {
        return text.to_string();
    };
    let Some(end_rel) = text[start..].find(&end_marker) else {
        return text.to_string();
    };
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
        (false, false) => format!("{before}\n\n{after}"),
    }
}

fn write_fish_agent_file(
    dir: &Path,
    tool_id: &str,
    vars: &[(&str, &str)],
) -> Result<PathBuf, AgentError> {
    let file = dir.join(format!("{tool_id}.fish"));
    let mut content =
        String::from("# Generated by Regents Cloak (127.0.0.1 local privacy gateway)\n");
    for (k, v) in vars {
        let escaped = escape_fish_double_quoted(v);
        content.push_str(&format!("set -gx {k} \"{escaped}\"\n"));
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
    let dir = home.join(".cloak").join("agents");
    storage::make_owner_only_dir(&dir)?;

    match shell {
        TargetShell::Unix => {
            let file = dir.join(format!("{tool_id}.env"));
            let mut content =
                String::from("# Generated by Regents Cloak (127.0.0.1 local privacy gateway)\n");
            for (k, v) in vars {
                content.push_str(&format!("export {k}=\"{v}\"\n"));
            }
            storage::write_owner_only_atomically(&file, content.as_bytes())?;
            if home.join(".config").join("fish").is_dir() {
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
            let mut ps1 =
                String::from("# Generated by Regents Cloak (127.0.0.1 local privacy gateway)\r\n");
            for (k, v) in vars {
                let escaped = v.replace('"', "`\"");
                ps1.push_str(&format!("$env:{k} = \"{escaped}\"\r\n"));
            }
            storage::write_owner_only_atomically(&ps1_file, ps1.as_bytes())?;

            let cmd_file = dir.join(format!("{tool_id}.cmd"));
            let mut cmd =
                String::from("@echo off\r\nREM Generated by Regents Cloak (127.0.0.1 local privacy gateway)\r\n");
            for (k, v) in vars {
                cmd.push_str(&format!("set \"{k}={v}\"\r\n"));
            }
            storage::write_owner_only_atomically(&cmd_file, cmd.as_bytes())?;
            Ok(ps1_file)
        }
    }
}

fn remove_env_profiles(tool_id: &str, home: &Path) -> bool {
    let dir = home.join(".cloak").join("agents");
    let mut removed = false;
    for ext in ["env", "fish", "ps1", "cmd"] {
        let path = dir.join(format!("{tool_id}.{ext}"));
        if path.exists() && fs::remove_file(&path).is_ok() {
            removed = true;
        }
    }
    if AgentAutoWirer::unwire_fish_conf(tool_id, home).unwrap_or(false) {
        removed = true;
    }
    removed
}

fn extract_api_key_from_env_text(text: &str) -> Option<String> {
    let prefixes = [
        "export CLOAK_CODEX_API_KEY=",
        "export CLOAK_FX_API_KEY=",
        "export OPENAI_API_KEY=",
        "set -gx CLOAK_CODEX_API_KEY ",
        "set -gx CLOAK_FX_API_KEY ",
        "set -gx OPENAI_API_KEY ",
        "$env:CLOAK_CODEX_API_KEY =",
        "$env:CLOAK_FX_API_KEY =",
        "$env:OPENAI_API_KEY =",
        "set \"CLOAK_CODEX_API_KEY=",
        "set \"CLOAK_FX_API_KEY=",
        "set \"OPENAI_API_KEY=",
    ];
    for prefix in prefixes {
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let cleaned = rest.trim().trim_matches(['"', '\'']);
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    None
}

fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    let bytes = fs::read(path).ok()?;
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn write_json_pretty(path: &Path, obj: &Map<String, Value>) -> Result<(), AgentError> {
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj.clone()))?;
    bytes.push(b'\n');
    storage::write_owner_only_atomically(path, &bytes)?;
    Ok(())
}

fn merge_claude_code_settings(
    target: &Path,
    base_url: &str,
    api_key: &str,
    backup_file: &Path,
) -> Result<(), AgentError> {
    let existed = target.exists();
    let mut root = read_json_object(target).unwrap_or_default();
    let mut env = root
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if !backup_file.exists() {
        let mut previous_values = std::collections::BTreeMap::new();
        for key in [
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
        ] {
            previous_values.insert(
                key.to_string(),
                env.get(key).and_then(Value::as_str).map(str::to_string),
            );
        }
        let backup = JsonBackup {
            existed,
            previous_values,
        };
        storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    }

    env.insert(
        "ANTHROPIC_BASE_URL".to_string(),
        Value::String(base_url.to_string()),
    );
    env.insert(
        "ANTHROPIC_API_KEY".to_string(),
        Value::String(api_key.to_string()),
    );
    env.insert(
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_string(),
        Value::String("1".to_string()),
    );
    root.insert("env".to_string(), Value::Object(env));
    write_json_pretty(target, &root)
}

fn restore_claude_code_settings(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    let Some(mut root) = read_json_object(target) else {
        return Ok(false);
    };
    let Some(mut env) = root.get("env").and_then(Value::as_object).cloned() else {
        return Ok(false);
    };

    let backup: Option<JsonBackup> = fs::read(backup_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());

    for key in [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    ] {
        if let Some(Some(prev)) = backup.as_ref().and_then(|b| b.previous_values.get(key)) {
            env.insert(key.to_string(), Value::String(prev.clone()));
        } else {
            env.remove(key);
        }
    }

    if env.is_empty() {
        root.remove("env");
    } else {
        root.insert("env".to_string(), Value::Object(env));
    }

    if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else {
        write_json_pretty(target, &root)?;
    }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}

fn save_text_backup_once(target: &Path, backup_file: &Path) -> Result<(), AgentError> {
    if backup_file.exists() {
        return Ok(());
    }
    let existed = target.exists();
    let previous_content = if existed {
        fs::read_to_string(target).ok()
    } else {
        None
    };
    let backup = TextBackup {
        existed,
        previous_content,
    };
    storage::write_owner_only_atomically(backup_file, &serde_json::to_vec(&backup)?)?;
    Ok(())
}

fn merge_opencode_settings(
    target: &Path,
    openai_base_url: &str,
    api_key: &str,
    backup_file: &Path,
) -> Result<(), AgentError> {
    save_text_backup_once(target, backup_file)?;
    let mut root = read_json_object(target).unwrap_or_default();
    let mut providers = root
        .get("provider")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    providers.insert(
        "cloak".to_string(),
        json!({
            "npm": "@ai-sdk/openai-compatible",
            "name": "Cloak",
            "options": {
                "baseURL": openai_base_url,
                "apiKey": api_key,
            }
        }),
    );
    root.insert("provider".to_string(), Value::Object(providers));
    write_json_pretty(target, &root)
}

fn merge_prime_agent_models(
    target: &Path,
    openai_base_url: &str,
    api_key: &str,
    backup_file: &Path,
) -> Result<(), AgentError> {
    save_text_backup_once(target, backup_file)?;
    let mut root = read_json_object(target).unwrap_or_default();
    let mut providers = root
        .get("providers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    providers.insert(
        "cloak".to_string(),
        json!({
            "name": "Regents Cloak",
            "baseUrl": openai_base_url,
            "api": "openai-completions",
            "apiKey": api_key,
            "models": [{
                "id": "cloak",
                "name": "Cloak (Active Rail)"
            }]
        }),
    );
    root.insert("providers".to_string(), Value::Object(providers));
    write_json_pretty(target, &root)
}

fn merge_fx_settings(
    target: &Path,
    openai_base_url: &str,
    backup_file: &Path,
) -> Result<(), AgentError> {
    save_text_backup_once(target, backup_file)?;
    let mut root = read_json_object(target).unwrap_or_default();
    let mut providers = root
        .get("providers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    providers.insert(
        "cloak".to_string(),
        json!({
            "protocol": "openai-chat-completions",
            "base_url": openai_base_url,
            "auth": {
                "type": "bearer",
                "env": "CLOAK_FX_API_KEY"
            },
            "fetch_models": false,
            "model_defaults": {
                "context_window": 128_000,
                "max_output_tokens": 8_192,
                "supports_tool_use": true
            }
        }),
    );
    root.insert("providers".to_string(), Value::Object(providers));
    write_json_pretty(target, &root)
}

fn restore_provider_entry(
    target: &Path,
    section_key: &str,
    entry_key: &str,
    backup_file: &Path,
) -> Result<bool, AgentError> {
    let Some(mut root) = read_json_object(target) else {
        return Ok(false);
    };
    let Some(mut section) = root.get(section_key).and_then(Value::as_object).cloned() else {
        return Ok(false);
    };
    let backup: Option<TextBackup> = fs::read(backup_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());

    section.remove(entry_key);
    if section.is_empty() {
        root.remove(section_key);
    } else {
        root.insert(section_key.to_string(), Value::Object(section));
    }

    if root.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else {
        write_json_pretty(target, &root)?;
    }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}

fn merge_managed_block(target: &Path, block: &str, backup_file: &Path) -> Result<(), AgentError> {
    save_text_backup_once(target, backup_file)?;
    let existing = fs::read_to_string(target).unwrap_or_default();
    let cleaned = strip_managed_block(&existing);
    let separator = if cleaned.is_empty() {
        ""
    } else if cleaned.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let updated = format!("{cleaned}{separator}{block}\n");
    storage::write_owner_only_atomically(target, updated.as_bytes())?;
    Ok(())
}

fn remove_managed_block(target: &Path, backup_file: &Path) -> Result<bool, AgentError> {
    if !target.exists() {
        return Ok(false);
    }
    let existing = fs::read_to_string(target)?;
    if !existing.contains(AgentAutoWirer::MANAGED_START) {
        return Ok(false);
    }
    let backup: Option<TextBackup> = fs::read(backup_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let cleaned = strip_managed_block(&existing).trim().to_string();
    if cleaned.is_empty() && backup.as_ref().is_some_and(|b| !b.existed) {
        let _ = fs::remove_file(target);
    } else {
        let content = if cleaned.is_empty() {
            String::new()
        } else {
            format!("{cleaned}\n")
        };
        storage::write_owner_only_atomically(target, content.as_bytes())?;
    }
    let _ = fs::remove_file(backup_file);
    Ok(true)
}

fn strip_managed_block(text: &str) -> String {
    let Some(start) = text.find(AgentAutoWirer::MANAGED_START) else {
        return text.to_string();
    };
    let Some(end_rel) = text[start..].find(AgentAutoWirer::MANAGED_END) else {
        return text.to_string();
    };
    let mut end = start + end_rel + AgentAutoWirer::MANAGED_END.len();
    if text[end..].starts_with('\n') {
        end += 1;
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[end..]);
    out.trim_matches('\n').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_all_twelve_coding_tools() {
        assert_eq!(LocalToolDetector::KNOWN_SPECS.len(), 12);
        let expected = [
            "claude-code",
            "opencode",
            "goose",
            "grok-build",
            "codex",
            "prime-agent",
            "fx",
            "hermes",
            "aider",
            "cline",
            "continue",
            "zed",
        ];
        let actual: Vec<&str> = LocalToolDetector::KNOWN_SPECS.iter().map(|s| s.id).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn wire_and_unwire_preserves_existing_user_settings_and_supports_windows_profiles() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let base_url = "http://127.0.0.1:8742";
        let openai_url = "http://127.0.0.1:8742/v1";
        let api_key = format!("cloak-{}", "a".repeat(64));

        // 1. Pre-populate Claude Code settings with unrelated user key + previous URL
        let claude_path = home.join(".claude").join("settings.json");
        storage::write_owner_only_atomically(
            &claude_path,
            br#"{"theme":"dark","env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com","CUSTOM_FLAG":"keep"}}"#,
        )
        .unwrap();

        let claude_tool = DetectedCodingTool {
            id: "claude-code".to_string(),
            name: "Claude Code".to_string(),
            path: "/usr/local/bin/claude".to_string(),
            wired: false,
            wsl: false,
        };
        let out = AgentAutoWirer::wire(&claude_tool, base_url, openai_url, &api_key, home, None)
            .unwrap();
        assert_eq!(out.mode, WiringMode::NativeConfig);
        assert!(AgentAutoWirer::is_wired(
            "claude-code",
            base_url,
            openai_url,
            home
        ));
        assert_eq!(
            AgentAutoWirer::wired_api_key("claude-code", home).as_deref(),
            Some(api_key.as_str())
        );

        // Unwire restores previous ANTHROPIC_BASE_URL and preserves unrelated keys
        assert!(AgentAutoWirer::unwire("claude-code", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired(
            "claude-code",
            base_url,
            openai_url,
            home
        ));
        let restored = read_json_object(&claude_path).unwrap();
        assert_eq!(restored["theme"], "dark");
        assert_eq!(restored["env"]["CUSTOM_FLAG"], "keep");
        assert_eq!(
            restored["env"]["ANTHROPIC_BASE_URL"],
            "https://api.anthropic.com"
        );
        assert!(restored["env"].get("ANTHROPIC_API_KEY").is_none());

        // 2. Wire Codex targeting Windows shell (.ps1 + .cmd + config.toml managed block)
        let codex_tool = DetectedCodingTool {
            id: "codex".to_string(),
            name: "Codex".to_string(),
            path: r"C:\Users\dev\AppData\Roaming\npm\codex.cmd".to_string(),
            wired: false,
            wsl: false,
        };
        let codex_out = AgentAutoWirer::wire_with_shell(
            &codex_tool,
            base_url,
            openai_url,
            &api_key,
            home,
            None,
            TargetShell::Windows,
        )
        .unwrap();
        assert!(codex_out.launch_hint.unwrap().contains(".ps1"));
        assert!(home.join(".cloak/agents/codex.ps1").exists());
        assert!(home.join(".cloak/agents/codex.cmd").exists());
        assert!(AgentAutoWirer::is_wired("codex", base_url, openai_url, home));
        assert_eq!(
            AgentAutoWirer::wired_api_key("codex", home).as_deref(),
            Some(api_key.as_str())
        );

        assert!(AgentAutoWirer::unwire("codex", home, None).unwrap());
        assert!(!home.join(".cloak/agents/codex.ps1").exists());
        assert!(!home.join(".cloak/agents/codex.cmd").exists());
        assert!(!AgentAutoWirer::is_wired("codex", base_url, openai_url, home));

        // 3. Wire & unwire every remaining tool cleanly
        for spec in LocalToolDetector::KNOWN_SPECS {
            let tool = DetectedCodingTool {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                path: format!("/usr/local/bin/{}", spec.binaries[0]),
                wired: false,
                wsl: false,
            };
            AgentAutoWirer::wire(&tool, base_url, openai_url, &api_key, home, None).unwrap();
            assert!(
                AgentAutoWirer::is_wired(spec.id, base_url, openai_url, home),
                "{} should report wired",
                spec.id
            );
            assert!(
                AgentAutoWirer::unwire(spec.id, home, None).unwrap(),
                "{} should unwire cleanly",
                spec.id
            );
            assert!(
                !AgentAutoWirer::is_wired(spec.id, base_url, openai_url, home),
                "{} should report unwired after unwire()",
                spec.id
            );
        }
    }

    #[test]
    fn parses_wsl2_probe_output() {
        let sample = "claude-code=/home/dev/.local/bin/claude\ncodex=/usr/local/bin/codex\nunknown=/bin/foo\n";
        let found = LocalToolDetector::parse_wsl_probe_output(sample);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "claude-code");
        assert!(found[0].wsl);
        assert_eq!(found[1].id, "codex");
        assert!(found[1].wsl);
    }

    #[test]
    fn linux_search_paths_and_desktop_config_discovery() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        fs::create_dir_all(home.join(".nvm/versions/node/v22.14.0/bin")).unwrap();
        fs::create_dir_all(home.join(".config/Code")).unwrap();
        fs::create_dir_all(home.join(".config/Cursor")).unwrap();
        fs::create_dir_all(home.join(".config/Windsurf")).unwrap();
        fs::create_dir_all(home.join(".config/Zed")).unwrap();
        fs::create_dir_all(home.join(".config/goose")).unwrap();

        let dirs = LocalToolDetector::linux_search_directories(home);
        assert!(dirs.contains(&home.join(".cargo/bin")));
        assert!(dirs.contains(&home.join(".npm-global/bin")));
        assert!(dirs.contains(&home.join(".local/bin")));
        assert!(dirs.contains(&home.join(".nvm/versions/node/v22.14.0/bin")));
        assert!(dirs.contains(&PathBuf::from("/snap/bin")));
        assert!(dirs.contains(&home.join(".local/share/flatpak/exports/bin")));
        assert!(dirs.contains(&PathBuf::from("/var/lib/flatpak/exports/bin")));

        let configs = LocalToolDetector::detect_linux_desktop_configs(home);
        let ids: Vec<&str> = configs.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&"vscode"));
        assert!(ids.contains(&"cursor"));
        assert!(ids.contains(&"windsurf"));
        assert!(ids.contains(&"zed"));
        assert!(ids.contains(&"goose"));
    }

    #[test]
    fn fish_shell_profile_wire_and_unwire_is_idempotent_and_preserves_user_lines() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path();
        let base_url = "http://127.0.0.1:8742";
        let openai_url = "http://127.0.0.1:8742/v1";
        let api_key = format!("cloak-{}", "b".repeat(64));

        // Seed a custom user line in ~/.config/fish/conf.d/regents-cloak.fish.
        let fish_conf = AgentAutoWirer::fish_conf_path(home);
        storage::write_owner_only_atomically(&fish_conf, b"set -gx CUSTOM_USER_FLAG 1\n").unwrap();

        let aider = DetectedCodingTool {
            id: "aider".to_string(),
            name: "Aider".to_string(),
            path: "/home/dev/.local/bin/aider".to_string(),
            wired: false,
            wsl: false,
        };
        let hermes = DetectedCodingTool {
            id: "hermes".to_string(),
            name: "Hermes".to_string(),
            path: "/home/dev/.cargo/bin/hermes".to_string(),
            wired: false,
            wsl: false,
        };

        // Wire aider twice to confirm strict idempotency.
        let out1 = AgentAutoWirer::wire_with_shell(
            &aider,
            base_url,
            openai_url,
            &api_key,
            home,
            None,
            TargetShell::Fish,
        )
        .unwrap();
        assert!(out1.launch_hint.as_deref().unwrap().contains("aider.fish"));
        let after_first = fs::read_to_string(&fish_conf).unwrap();

        AgentAutoWirer::wire_with_shell(
            &aider,
            base_url,
            openai_url,
            &api_key,
            home,
            None,
            TargetShell::Fish,
        )
        .unwrap();
        let after_second = fs::read_to_string(&fish_conf).unwrap();
        assert_eq!(after_first, after_second);
        assert_eq!(after_second.matches("# >>> cloak-managed:aider >>>").count(), 1);
        assert!(after_second.contains("set -gx CUSTOM_USER_FLAG 1"));
        assert!(AgentAutoWirer::is_wired("aider", base_url, openai_url, home));
        assert_eq!(
            AgentAutoWirer::wired_api_key("aider", home).as_deref(),
            Some(api_key.as_str())
        );

        // Coexist with a second tool (hermes).
        AgentAutoWirer::wire_with_shell(
            &hermes,
            base_url,
            openai_url,
            &api_key,
            home,
            None,
            TargetShell::Fish,
        )
        .unwrap();
        let with_both = fs::read_to_string(&fish_conf).unwrap();
        assert!(with_both.contains("# >>> cloak-managed:aider >>>"));
        assert!(with_both.contains("# >>> cloak-managed:hermes >>>"));

        // Unwire aider -> hermes and custom user line remain intact.
        assert!(AgentAutoWirer::unwire("aider", home, None).unwrap());
        assert!(!AgentAutoWirer::is_wired("aider", base_url, openai_url, home));
        assert!(AgentAutoWirer::is_wired("hermes", base_url, openai_url, home));
        let after_aider_unwire = fs::read_to_string(&fish_conf).unwrap();
        assert!(!after_aider_unwire.contains("cloak-managed:aider"));
        assert!(after_aider_unwire.contains("# >>> cloak-managed:hermes >>>"));
        assert!(after_aider_unwire.contains("set -gx CUSTOM_USER_FLAG 1"));

        // Unwire hermes -> custom user line preserved; second unwire is idempotent no-op.
        assert!(AgentAutoWirer::unwire("hermes", home, None).unwrap());
        assert!(!AgentAutoWirer::unwire("hermes", home, None).unwrap());
        let final_content = fs::read_to_string(&fish_conf).unwrap();
        assert_eq!(final_content.trim(), "set -gx CUSTOM_USER_FLAG 1");

        // Fresh home without custom lines removes regents-cloak.fish completely on unwire.
        let clean_home = tempfile::tempdir().unwrap();
        AgentAutoWirer::wire_with_shell(
            &aider,
            base_url,
            openai_url,
            &api_key,
            clean_home.path(),
            None,
            TargetShell::Fish,
        )
        .unwrap();
        let clean_fish = AgentAutoWirer::fish_conf_path(clean_home.path());
        assert!(clean_fish.exists());
        assert!(AgentAutoWirer::unwire("aider", clean_home.path(), None).unwrap());
        assert!(!clean_fish.exists());
    }
}
