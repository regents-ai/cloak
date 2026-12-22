//! Coding tool discovery, configuration reviews and scoped changes.

use super::*;
use cloak_core::credentials::WalletSigningKey as ZeroizingSecret;
use cloak_desktop_service::domains::door_gateway::connected_apps::AppRuleEdit;
use cloak_platform::HostOs;

mod scan;
pub use scan::{ToolConfigRevision, scan_installed_tools_blocking};

struct WireEnv<'a> {
    base: &'a str,
    openai: &'a str,
    home: &'a Path,
    data_dir: &'a Path,
    shell: TargetShell,
}

fn tool_target_paths(
    id: &str,
    home: &Path,
    shell: TargetShell,
    profile: &str,
) -> (PathBuf, PathBuf) {
    let primary = match id {
        "hermes" => hermes_home_for_profile(home, Some(profile)).join("config.yaml"),
        "goose" if matches!(shell, TargetShell::Windows) => {
            home.join("AppData/Roaming/Block/goose/config/config.yaml")
        }
        "claude-code" => home.join(".claude/settings.json"),
        "opencode" => home.join(".config/opencode/opencode.json"),
        "goose" => home.join(".config/goose/config.yaml"),
        "codex" => home.join(".codex/config.toml"),
        "pi" => home.join(".pi/agent/models.json"),
        "omp" => home.join(".omp/agent/models.yml"),
        "prime-agent" => home.join(".prime/agent/models.json"),
        "fx" => home.join(".fx/settings.json"),
        _ => {
            let ext = match shell {
                TargetShell::Unix => "env",
                TargetShell::Fish => "fish",
                TargetShell::Windows => "ps1",
            };
            home.join(format!(".cloak/agents/{id}.{ext}"))
        }
    };
    let mcp = match id {
        "claude-desktop" => home.join(match shell {
            TargetShell::Windows => "AppData/Roaming/Claude/claude_desktop_config.json",
            _ if HostOs::current() == HostOs::MacOs => {
                "Library/Application Support/Claude/claude_desktop_config.json"
            }
            _ => ".config/Claude/claude_desktop_config.json",
        }),
        "opencode" | "goose" | "codex" | "hermes" => primary.clone(),
        "claude-code" => home.join(".claude.json"),
        "pi" => home.join(".pi/agent/mcp.json"),
        "omp" => home.join(".omp/agent/mcp.json"),
        "prime-agent" => home.join(".prime/agent/mcp.json"),
        "antigravity" => home.join(".gemini/config/mcp_config.json"),
        "grok-build" => home.join(".cursor/mcp.json"),
        "cline" => home.join(".cline/mcp_settings.json"),
        "zed" => home.join(".config/zed/settings.json"),
        "continue" => home.join(".continue/config.yaml"),
        _ => home.join(format!(".cloak/agents/{id}-mcp.json")),
    };
    (primary, mcp)
}

fn backup_file_name(id: &str, profile: &str, mcp: bool) -> String {
    if id == "hermes" {
        format!("hermes-{profile}.json")
    } else if mcp {
        format!("{id}-mcp.json")
    } else if id == "claude-desktop" {
        "claude-desktop-code.json".into()
    } else {
        format!("{id}.json")
    }
}

fn effective_backup_dir(data_dir: &Path, home: &Path, file: &str) -> PathBuf {
    let preferred = data_dir.join("agent-backups");
    let legacy = home.join(".cloak/agent-backups");
    if !host_fs_ops::is_regular_non_symlink(&preferred.join(file))
        && host_fs_ops::is_regular_non_symlink(&legacy.join(file))
    {
        legacy
    } else {
        preferred
    }
}

fn has_backup_record(data_dir: &Path, home: &Path, file: &str) -> bool {
    let path = effective_backup_dir(data_dir, home, file).join(file);
    if !host_fs_ops::is_regular_non_symlink(&path) || storage::reject_symlink_path(&path).is_err() {
        return false;
    }
    #[derive(serde::Deserialize)]
    struct BackupState {
        #[serde(default)]
        consumed: bool,
    }
    std::fs::File::open(path)
        .ok()
        .and_then(|f| serde_json::from_reader::<_, BackupState>(std::io::BufReader::new(f)).ok())
        .is_some_and(|state| !state.consumed)
}

fn reject_tool_write_symlinks(
    id: &str,
    env: &WireEnv<'_>,
    backup_dir: &Path,
    profile: &str,
) -> Result<(), String> {
    let (home, data_dir) = (env.home, env.data_dir);
    let (primary, mcp) = tool_target_paths(id, home, env.shell, profile);
    reject_store_and_lock_symlink(&data_dir.join("connected-apps.json"), "connected-apps.json")?;
    let mut paths = vec![
        data_dir.join("agent-backups"),
        backup_dir.to_path_buf(),
        backup_dir.join(backup_file_name(id, profile, false)),
        backup_dir.join(backup_file_name(id, profile, true)),
        primary,
        mcp,
    ];
    paths.extend(
        AGENT_ENV_EXTS
            .iter()
            .map(|ext| home.join(format!(".cloak/agents/{id}.{ext}"))),
    );
    if home.join(".config/fish").is_dir() {
        paths.push(AgentAutoWirer::fish_conf_path(home));
    }
    if id == "claude-desktop" {
        paths.extend([
            home.join(".claude/settings.json"),
            backup_dir.join("claude-desktop-code.json"),
        ]);
    }
    if id == "hermes" {
        let plugin_dir =
            hermes_home_for_profile(home, Some(profile)).join("plugins/model-providers/cloak");
        paths.extend([
            home.join(".hermes/active_profile"),
            plugin_dir.clone(),
            plugin_dir.join("plugin.yaml"),
            plugin_dir.join("__init__.py"),
        ]);
    }
    for path in paths {
        storage::reject_symlink_path(&path).map_err(|e| format!("Refused symlink path: {e}"))?;
    }
    Ok(())
}

fn wired_tool_key(id: &str, profile: &str, home: &Path, fallback: bool) -> Option<ZeroizingSecret> {
    if id == "hermes" {
        wired_hermes_api_key_for_profile(Some(profile), home)
            .or_else(|| fallback.then(|| wired_hermes_api_key(home)).flatten())
    } else {
        AgentAutoWirer::wired_api_key(id, home)
    }
    .map(ZeroizingSecret::new)
}

#[derive(Clone)]
pub enum ToolChange {
    Wire(bool, Option<HermesWireOptions>),
    WireCloud {
        route: DoorRoute,
        daily_cap: Option<u64>,
    },
    SwitchRoute {
        route: DoorRoute,
    },
    ContextMcp(bool),
    Subagents(Option<SubagentDelegationConfig>),
    Rule(AppRuleEdit),
}

fn extract_bearer(header: &str) -> Option<String> {
    let trimmed = header.trim().trim_matches(['"', '\'']);
    let token = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))?
        .trim();
    (!token.is_empty()).then(|| token.to_owned())
}

fn wired_mcp_api_key(id: &str, profile: &str, env: &WireEnv<'_>) -> Option<ZeroizingSecret> {
    if id == "hermes" {
        let cfg = hermes_home_for_profile(env.home, Some(profile)).join("config.yaml");
        let raw = storage::read_bounded_regular_file_if_present(
            &cfg,
            DEFAULT_JOURNAL_MAX_BYTES,
            "hermes",
        )
        .ok()??;
        let text = ZeroizingSecret::new(String::from_utf8(raw).ok()?);
        let start = text.find(HERMES_MCP_START)?;
        let end = text[start..].find(HERMES_MCP_END)?;
        return text[start..start + end]
            .lines()
            .find_map(|line| extract_bearer(line.trim().strip_prefix("Authorization:")?))
            .map(ZeroizingSecret::new);
    }
    let (_, mcp_path) = tool_target_paths(id, env.home, env.shell, profile);
    if mcp_path.extension().and_then(|ext| ext.to_str()) != Some("json") {
        return None;
    }
    let root = read_bounded_json::<Value>(&mcp_path, DEFAULT_JOURNAL_MAX_BYTES).ok()??;
    let auth = root
        .get(Format::pick(id == "opencode", "mcp", "mcpServers"))?
        .get(AgentAutoWirer::CONTEXT_MCP_SERVER_NAME)?
        .get("headers")?
        .get("Authorization")?
        .as_str()?;
    extract_bearer(auth).map(ZeroizingSecret::new)
}

fn with_hint(summary: String, hint: Option<String>) -> String {
    match hint {
        Some(text) if !text.trim().is_empty() => format!("{summary} {text}"),
        _ => summary,
    }
}

fn wire_standard_tool(
    spec: &ToolSpec,
    env: &WireEnv<'_>,
    key: &str,
    backup_dir: &Path,
    with_prime: bool,
) -> Result<String, String> {
    let detected = LocalToolDetector::detect_installed(env.home, env.base, env.openai, None, true)
        .into_iter()
        .find(|t| t.id == spec.id)
        .unwrap_or_else(|| DetectedCodingTool {
            id: spec.id.into(),
            name: spec.name.into(),
            path: spec.binaries.first().copied().unwrap_or(spec.id).into(),
            wired: false,
            wsl: false,
        });
    let prime = (with_prime && spec.id == "prime-agent").then(|| {
        let cfg = env.data_dir.join("config.json");
        read_bounded_json::<CloakConfig>(&cfg, DEFAULT_JOURNAL_MAX_BYTES)
            .ok()
            .flatten()
            .map_or_else(PrimeModelProfile::conservative_fallback, |c| {
                PrimeModelProfile::from_config(&c, None, false)
            })
    });
    let out = AgentAutoWirer::wire_with_all_options(
        &detected,
        env.base,
        env.openai,
        key,
        env.home,
        Some(backup_dir),
        env.shell,
        None,
        prime.as_ref(),
    )
    .map_err(|e| format!("Could not wire {}: {e}", spec.name))?;
    Ok(with_hint(out.summary, out.launch_hint))
}

pub fn wire_coding_tool_for_door(
    service: &DesktopService,
    generation: u64,
    tool_id: &'static str,
    wire: bool,
    door_port: u16,
) -> Result<String, String> {
    let spec = LocalToolDetector::spec_by_id(tool_id).ok_or("Unknown app.")?;
    let (apps, err) = service.connected_app_rules();
    if let Some(err) = err {
        return Err(err);
    }
    let reg = apps
        .iter()
        .find(|a| a.saved.name == spec.name)
        .map(|a| (a.saved.id, a.revision));
    execute_tool_change(
        service,
        generation,
        tool_id,
        ToolChange::Wire(wire, None),
        reg,
        "default",
        door_port,
    )
}

pub fn execute_tool_change(
    service: &DesktopService,
    generation: u64,
    tool_id: &'static str,
    change: ToolChange,
    registration: Option<(Uuid, Uuid)>,
    profile: &str,
    door_port: u16,
) -> Result<String, String> {
    let spec = LocalToolDetector::spec_by_id(tool_id)
        .ok_or_else(|| format!("Unknown coding tool '{tool_id}'."))?;
    let base = format!("http://127.0.0.1:{door_port}");
    let openai = format!("{base}/v1");
    let mcp_url = format!("{base}/v1/context/mcp");
    let shell = TargetShell::current();
    service.check_wiring_session(generation)?;
    let home_dir = storage::user_home_dir().ok_or("Home folder unavailable.")?;
    let data_dir_buf = service.data_dir();
    let (home, data_dir) = (home_dir.as_path(), data_dir_buf.as_path());
    let env = WireEnv {
        base: &base,
        openai: &openai,
        home,
        data_dir,
        shell,
    };
    let is_hermes = spec.id == "hermes";
    let backup_dir = |mcp: bool| -> Result<PathBuf, String> {
        let file = backup_file_name(spec.id, profile, mcp);
        let dir = effective_backup_dir(data_dir, home, &file);
        reject_tool_write_symlinks(spec.id, &env, &dir, profile)?;
        Ok(dir)
    };
    let unwire = |dir: &Path, mcp: bool| -> Result<bool, String> {
        match (is_hermes, mcp) {
            (true, false) => unwire_hermes(Some(profile), home, Some(dir))
                .map_err(|e| format!("Could not unwire Hermes: {e}")),
            (false, false) => AgentAutoWirer::unwire(spec.id, home, Some(dir))
                .map_err(|e| format!("Could not unwire {}: {e}", spec.name)),
            (true, true) => unwire_hermes_context_mcp(Some(profile), home, Some(dir))
                .map_err(|e| format!("Could not remove Hermes Context MCP: {e}")),
            (false, true) => AgentAutoWirer::unwire_context_mcp(spec.id, home, Some(dir))
                .map_err(|e| format!("Could not remove Context MCP for {}: {e}", spec.name)),
        }
    };
    let with_key = |dir: &Path, mcp: bool, write: &dyn Fn(&str) -> Result<String, String>| {
        let (apps, err) = service.connected_app_rules();
        if let Some(err) = err {
            return Err(err);
        }
        let existing = [
            wired_tool_key(spec.id, profile, home, true),
            wired_mcp_api_key(spec.id, profile, &env),
        ]
        .into_iter()
        .flatten()
        .find(|k| {
            apps.iter()
                .any(|a| a.effective.is_some() && a.saved.matches_key(k.as_str()))
        });
        let minted = existing.is_none();
        let key = existing.unwrap_or_else(|| ZeroizingSecret::new(generate_app_api_key()));
        let summary = write(key.as_str())?;
        if minted
            && let Err(err) = service.register_connected_app(generation, spec.name, key.as_str())
        {
            let _ = unwire(dir, mcp);
            let what = if mcp {
                "Context MCP change".into()
            } else {
                format!("{} config change", spec.name)
            };
            return Err(format!("{err} (reverted {what})."));
        }
        Ok((summary, key))
    };
    let route_cloud = |id, rev, route, daily_cap| {
        service.edit_connected_app(
            generation,
            id,
            rev,
            AppRuleEdit::RouteCloud { route, daily_cap },
        )
    };
    match change {
        ToolChange::Subagents(config) => {
            let codex = spec.id == "codex";
            let file = match spec.id {
                "codex" => "codex-subagents.json",
                "claude-code" => "claude-subagents.json",
                _ => return Err("Choose Codex or Claude Code.".into()),
            };
            let dir = effective_backup_dir(data_dir, home, file);
            reject_tool_write_symlinks(spec.id, &env, &dir, profile)?;
            storage::reject_symlink_path(&dir.join(file))
                .map_err(|_| "Linked backups are read-only.")?;
            service.check_wiring_session(generation)?;
            if let Some(mut cfg) = config {
                (cfg.apply_codex, cfg.apply_claude_code, cfg.apply_pi) = (codex, !codex, false);
                AgentAutoWirer::write_subagent_delegation(&cfg, home, Some(&dir))
                    .map_err(|e| e.to_string())?;
                Ok(format!("Updated {} subagents.", spec.name))
            } else {
                let changed = AgentAutoWirer::restore_tool_subagents(spec.id, home, &dir)
                    .map_err(|e| e.to_string())?;
                Ok(if changed.is_some() {
                    format!("Restored {} subagents.", spec.name)
                } else {
                    "Nothing to restore.".into()
                })
            }
        }
        ToolChange::Rule(edit) => {
            let (id, rev) = registration.ok_or("Re-scan this connection before changing it.")?;
            service.edit_connected_app(generation, id, rev, edit)?;
            Ok(format!("Updated {}.", spec.name))
        }
        ToolChange::SwitchRoute { route } => {
            let (id, rev) = registration.ok_or_else(|| {
                format!("Wire {} first before switching its cloud route.", spec.name)
            })?;
            let effective = cloud_route_effective_for_tool(spec.id, route);
            route_cloud(id, rev, effective, None)?;
            Ok(format!(
                "Routed {} to {}.",
                spec.name,
                cloud_route_short_label(effective)
            ))
        }
        ToolChange::WireCloud { route, daily_cap } => {
            let dir = backup_dir(false)?;
            let effective = cloud_route_effective_for_tool(spec.id, route);
            let (summary, key) = with_key(&dir, false, &|key| {
                wire_standard_tool(spec, &env, key, &dir, false)
            })?;
            let (apps, err) = service.connected_app_rules();
            if let Some(err) = err {
                return Err(err);
            }
            let app = apps
                .iter()
                .find(|a| a.effective.is_some() && a.saved.matches_key(key.as_str()))
                .ok_or("The connection changed. Rescan before choosing a provider.")?;
            route_cloud(app.saved.id, app.revision, effective, daily_cap)?;
            Ok(format!(
                "Configured {} for {}. {summary}",
                spec.name,
                cloud_route_short_label(effective)
            ))
        }
        ToolChange::Wire(false, _) => {
            let dir = backup_dir(false)?;
            let shared = is_hermes
                && wired_hermes_api_key_for_profile(Some(profile), home).is_some_and(|raw| {
                    let current = ZeroizingSecret::new(raw);
                    detect_hermes_installation(home, &openai, &mcp_url, None, false)
                        .profiles
                        .iter()
                        .filter(|p| p.name != profile)
                        .any(|p| {
                            wired_hermes_api_key_for_profile(Some(&p.name), home)
                                .map(ZeroizingSecret::new)
                                .is_some_and(|other| other.as_str() == current.as_str())
                        })
                });
            let removed = if !shared && let Some((id, rev)) = registration {
                service.edit_connected_app(generation, id, rev, AppRuleEdit::Unwire)?;
                true
            } else {
                false
            };
            let mut restored = false;
            if !is_hermes {
                let mcp_file = backup_file_name(spec.id, profile, true);
                let mcp_dir = effective_backup_dir(data_dir, home, &mcp_file);
                if mcp_dir != dir {
                    reject_tool_write_symlinks(spec.id, &env, &mcp_dir, profile)?;
                    restored |= unwire(&mcp_dir, true)?;
                }
            }
            restored |= unwire(&dir, false)?;
            Ok(if restored {
                format!("Disconnected {} and updated its configuration.", spec.name)
            } else if removed {
                format!("Disconnected {}. Files unchanged.", spec.name)
            } else {
                format!("{} was already disconnected.", spec.name)
            })
        }
        ToolChange::Wire(true, hermes_opts) => {
            let dir = backup_dir(false)?;
            with_key(&dir, false, &|key| {
                if !is_hermes {
                    return wire_standard_tool(spec, &env, key, &dir, true);
                }
                let opts = hermes_opts.clone().unwrap_or(HermesWireOptions {
                    profile_name: Some(profile.to_owned()),
                    ..Default::default()
                });
                let out = wire_hermes(
                    &opts,
                    &base,
                    &openai,
                    &mcp_url,
                    key,
                    home,
                    Some(&dir),
                    shell,
                    None,
                )
                .map_err(|e| format!("Could not wire Hermes: {e}"))?;
                Ok(with_hint(out.wire.summary, out.wire.launch_hint))
            })
            .map(|(summary, _)| summary)
        }
        ToolChange::ContextMcp(enable) => {
            let dir = backup_dir(true)?;
            if !enable {
                let native = AgentAutoWirer::supports_native_context_mcp(spec.id);
                let had_mcp_bk = native
                    && has_backup_record(data_dir, home, &backup_file_name(spec.id, profile, true));
                let msg = if !unwire(&dir, true)? {
                    "No Context MCP entry found"
                } else if !native {
                    "Removed Cloak-owned Context MCP file"
                } else if had_mcp_bk {
                    "Removed Context MCP entry using saved backup"
                } else {
                    "Removed Context MCP entry (no backup record found)"
                };
                return Ok(format!("{msg} for {}.", spec.name));
            }
            with_key(&dir, true, &|key| {
                if is_hermes {
                    wire_hermes_context_mcp(Some(profile), &mcp_url, key, home, Some(&dir))
                        .map(|o| o.summary)
                        .map_err(|e| format!("Could not wire Hermes Context MCP: {e}"))
                } else {
                    AgentAutoWirer::wire_context_mcp(
                        spec.id,
                        spec.name,
                        &mcp_url,
                        key,
                        home,
                        Some(&dir),
                    )
                    .map(|o| o.summary)
                    .map_err(|e| format!("Could not wire Context MCP for {}: {e}", spec.name))
                }
            })
            .map(|(summary, _)| summary)
        }
    }
}

pub fn execute_batch_cloud_connect(
    svc: &DesktopService,
    generation: u64,
    tool_ids: Vec<&'static str>,
    route: DoorRoute,
    profile: &str,
    port: u16,
) -> Result<String, String> {
    let (mut connected, mut errors) = (0usize, Vec::new());
    for tool_id in tool_ids {
        let change = ToolChange::WireCloud {
            route,
            daily_cap: None,
        };
        match execute_tool_change(svc, generation, tool_id, change, None, profile, port) {
            Ok(_) => connected += 1,
            Err(err) => errors.push(err),
        }
    }
    if errors.is_empty() {
        Ok(format!(
            "Connected {} to {}.",
            Format::plural(connected, "coding agent", "coding agents"),
            cloud_route_short_label(route)
        ))
    } else {
        Err(format!(
            "Connected {connected}; {} failed: {}",
            errors.len(),
            errors[0]
        ))
    }
}
