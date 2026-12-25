//! Read-only tool discovery and the file revisions shown in the connection preview.

use super::*;

struct TargetInfo {
    display: String,
    symlink_blocked: bool,
    action: &'static str,
}

fn primary_managed_fields(id: &str) -> Option<&'static str> {
    Some(match id {
        "claude-code" => {
            "env.ANTHROPIC_BASE_URL, env.ANTHROPIC_API_KEY, \
             env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"
        }
        "opencode" => "provider.cloak",
        "goose" => "GOOSE_PROVIDER, OPENAI_HOST, OPENAI_BASE_PATH, OPENAI_API_KEY block",
        "codex" => "[model_providers.cloak] block + Cloak env profile",
        "pi" | "prime-agent" => "providers.cloak",
        "omp" => "providers.cloak block",
        "fx" => "providers.cloak + Cloak env profile",
        "hermes" => "providers.cloak, model, auxiliary.{compression,session_search}, plugin",
        _ => return None,
    })
}

fn mcp_managed_field(id: &str) -> &'static str {
    match id {
        "opencode" => "mcp.cloak-context",
        "zed" => "context_servers.cloak-context",
        "vscode" => "servers.cloak-context",
        "codex" => "[mcp_servers.cloak_context] block",
        "grok-build" => "[mcp_servers.cloak-context] block",
        "hermes" => "mcp_servers.cloak-context block",
        "goose" => "extensions.cloak-context block",
        "continue" => "mcpServers cloak-context block",
        _ => "mcpServers.cloak-context",
    }
}

/// Only opaque revisions leave the background scan, never the file contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolConfigRevision([Option<[u8; 32]>; 2]);

impl ToolConfigRevision {
    fn read(primary: &Path, mcp: &Path) -> Option<Self> {
        let first = host_fs_ops::tool_config_digest(primary).ok()?;
        Some(Self([
            first,
            if primary == mcp {
                first
            } else {
                host_fs_ops::tool_config_digest(mcp).ok()?
            },
        ]))
    }

    pub fn check(self, id: &str, profile: &str) -> Result<(), String> {
        let home = storage::user_home_dir().ok_or("Home folder unavailable.")?;
        let (primary, mcp) = tool_target_paths(id, &home, TargetShell::current(), profile);
        if Self::read(&primary, &mcp) != Some(self) {
            return Err("Settings changed. Review the new scan before applying.".into());
        }
        Ok(())
    }
}

fn display_tilde(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |rel| format!("~/{}", rel.display()),
    )
}

fn inspect_target(path: &Path, home: &Path) -> TargetInfo {
    TargetInfo {
        display: display_tilde(path, home),
        symlink_blocked: storage::reject_symlink_path(path).is_err(),
        action: Format::pick(
            host_fs_ops::is_regular_non_symlink(path),
            "update",
            "create",
        ),
    }
}

fn describe_preflight(
    id: &str,
    primary: &TargetInfo,
    mcp: &TargetInfo,
    wired: bool,
    mcp_wired: bool,
    (primary_bk, mcp_bk): (bool, bool),
    base: &str,
) -> String {
    let describe = |target: &TargetInfo, active: bool, backup: bool, field: Option<&str>| {
        let name = &target.display;
        if target.symlink_blocked {
            return format!("{name} · Linked file, read-only");
        }
        let action = match (active, backup, field) {
            (true, true, _) => "Backup available",
            (true, false, Some(_)) => "No saved backup",
            (true, false, None) => "Remove on disconnect",
            (false, true, _) => "Keep existing backup",
            (false, false, Some(_)) => "Back up before editing",
            (false, false, None) => target.action,
        };
        format!("{name} · {action}")
    };
    let primary_field = primary_managed_fields(id);
    let mcp_field = AgentAutoWirer::supports_native_context_mcp(id).then(|| mcp_managed_field(id));
    let main = describe(primary, wired, primary_bk, primary_field);
    let context = describe(mcp, mcp_wired, mcp_bk, mcp_field);
    if AgentAutoWirer::mcp_only(id) {
        return format!("MCP · {context}\n{base}/v1/context/mcp");
    }
    let mut lines = vec![format!("Model · {main}")];
    if id == "claude-desktop" {
        lines.push("Code tab · ~/.claude/settings.json".to_owned());
    } else if let Some(field) = primary_field {
        lines.push(field.to_string());
    }
    lines.push(format!("Context · {context}"));
    if let Some(field) = mcp_field {
        lines.push(field.to_owned());
    }
    lines.push(format!("{base}/v1"));
    lines.join("\n")
}

pub fn scan_installed_tools_blocking(
    service: &DesktopService,
    home: &Path,
    data_dir: &Path,
    door_port: u16,
    req_profile: Option<&str>,
) -> ToolScanSnapshot {
    let base = format!("http://127.0.0.1:{door_port}");
    let openai = format!("{base}/v1");
    let mcp_url = format!("{base}/v1/context/mcp");
    let shell = TargetShell::current();
    let env = WireEnv {
        base: &base,
        openai: &openai,
        home,
        data_dir,
        shell,
    };
    let (apps, apps_error) = service.connected_app_rules();
    let mut found = LocalToolDetector::detect_installed(home, &base, &openai, None, true);
    found.extend(LocalToolDetector::detect_wsl_tools());
    let hinfo = detect_hermes_installation(home, &openai, &mcp_url, None, true);
    let profile = req_profile
        .filter(|n| {
            (hinfo.profiles.is_empty() && *n == "default")
                || hinfo.profiles.iter().any(|p| p.name == *n)
        })
        .unwrap_or(&hinfo.active_profile);
    let chosen = hinfo.profiles.iter().find(|p| p.name == profile);
    let delegation = std::cell::OnceCell::new();
    let rows: Vec<_> = LocalToolDetector::KNOWN_SPECS
        .iter()
        .map(|spec| {
            let (detected, path, wsl) = match found.iter().find(|d| d.id == spec.id) {
                Some(d) => (true, d.path.clone(), d.wsl),
                None if spec.id == "hermes" && hinfo.detected => {
                    let p = hinfo
                        .desktop_app_path
                        .clone()
                        .or_else(|| hinfo.cli_path.clone())
                        .unwrap_or_else(|| {
                            display_tilde(&hermes_home_for_profile(home, Some(profile)), home)
                        });
                    (true, p, false)
                }
                None => (false, "Not detected on PATH".into(), false),
            };
            // A preferences folder can outlive an uninstall. Keep it out of bulk setup.
            let profile_only = detected
                && !wsl
                && (path.starts_with("~/")
                    || spec
                        .config_rel_paths
                        .iter()
                        .chain(spec.linux_config_rel_paths)
                        .any(|dir| Path::new(&path).ends_with(dir)));
            let (pp, mp) = tool_target_paths(spec.id, home, shell, profile);
            let (primary, mcp) = (inspect_target(&pp, home), inspect_target(&mp, home));
            let hermes = chosen.filter(|_| spec.id == "hermes");
            let can_read = !wsl && !primary.symlink_blocked;
            let config_revision = (!wsl).then(|| ToolConfigRevision::read(&pp, &mp)).flatten();
            let delegation = (matches!(spec.id, "codex" | "claude-code")
                && config_revision.is_some())
            .then(|| {
                let status = delegation.get_or_init(|| {
                    let mut s = AgentAutoWirer::read_subagent_delegation(
                        home,
                        Some(&data_dir.join("agent-backups")),
                    );
                    s.codex_backup_exists =
                        has_backup_record(data_dir, home, "codex-subagents.json");
                    s.claude_backup_exists =
                        has_backup_record(data_dir, home, "claude-subagents.json");
                    s
                });
                Box::new(status.clone())
            });
            let wired = can_read
                && hermes.map_or_else(
                    || AgentAutoWirer::is_wired(spec.id, &base, &openai, home),
                    |p| p.provider_wired,
                );
            let context_mcp_wired = config_revision.is_some()
                && !mcp.symlink_blocked
                && hermes.map_or_else(
                    || AgentAutoWirer::is_context_mcp_wired(spec.id, &mcp_url, home),
                    |p| p.context_mcp_wired,
                );
            let primary_backup = (primary_managed_fields(spec.id).is_some()
                || spec.id == "claude-desktop")
                && has_backup_record(data_dir, home, &backup_file_name(spec.id, profile, false));
            let mcp_backup = AgentAutoWirer::supports_native_context_mcp(spec.id)
                && has_backup_record(data_dir, home, &backup_file_name(spec.id, profile, true));
            let mcp_entry_present = config_revision.is_some()
                && !mcp.symlink_blocked
                && AgentAutoWirer::has_context_mcp_entry(spec.id, &mp);
            let matched = [
                can_read
                    .then(|| wired_tool_key(spec.id, profile, home, false))
                    .flatten(),
                context_mcp_wired
                    .then(|| wired_mcp_api_key(spec.id, profile, &env))
                    .flatten(),
            ]
            .into_iter()
            .flatten()
            .find_map(|k| apps.iter().find(|a| a.saved.matches_key(k.as_str())))
            .or_else(|| apps.iter().find(|a| a.saved.name == spec.name));
            let pol = matched.and_then(|a| a.effective.as_ref());
            let preflight_summary = describe_preflight(
                spec.id,
                &primary,
                &mcp,
                wired,
                context_mcp_wired,
                (primary_backup, mcp_backup),
                &base,
            );
            CodingToolUiRow {
                id: spec.id,
                name: if spec.id == "codex" {
                    "Codex"
                } else {
                    spec.name
                },
                detected,
                profile_only,
                path,
                wired,
                context_mcp_wired,
                mcp_entry_present,
                wsl,
                per_app_local_only: pol.is_some_and(|p| p.local_only),
                per_app_paused: pol.is_some_and(|p| p.is_paused),
                configured_route: pol.and_then(|p| p.route),
                daily_limit_micro_usd: pol.and_then(|p| p.daily_limit_micro_usd),
                registration: matched.map(|a| (a.saved.id, a.revision)),
                unsaved: matched.is_some_and(|a| pol != Some(&a.saved.policy)),
                removed: matched.is_some_and(|a| a.effective.is_none()),
                primary_config_path: primary.display,
                primary_symlink_blocked: primary.symlink_blocked,
                mcp_symlink_blocked: mcp.symlink_blocked,
                preflight_summary,
                config_revision,
                delegation,
            }
        })
        .collect();
    ToolScanSnapshot {
        detected_count: rows
            .iter()
            .filter(|r| r.detected && !r.profile_only)
            .count(),
        hermes_profile: profile.to_owned(),
        hermes_provider_wired: chosen.map_or_else(
            || rows.iter().any(|r| r.id == "hermes" && r.wired),
            |p| p.provider_wired,
        ),
        hermes_active_model_routed: chosen.is_some_and(|p| p.active_model_routed),
        hermes_local_aux: chosen.is_some_and(|p| p.local_aux_enabled),
        hermes_context_mcp: chosen.is_some_and(|p| p.context_mcp_wired),
        tools: rows,
        apps_error,
    }
}
