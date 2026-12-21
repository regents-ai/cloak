//! Connected Apps -> Apps & Rules sub-tab: Cloak Incognito hero, 14 live coding-agent wirers,
//! Hermes Agent migration & persistent Remote MCP bearer leases, Secret Firewall (field-scoped
//! atomic `door-gateway-policy.json`), 0-network demo, and verified on-device Neural PII.

use super::break_ui::preview_remote_leases;
use super::state::{
    AppsPostureStamp, AppsUiState, CancelHandle, DOOR_GATEWAY_POLICY_FILE, DoorGatewayPolicy,
    NeuralPiiDiskSnapshot, OneTimeLeaseBanner, Slot, ZeroizingString, check_remote_mcp_store_safe,
    effective_backup_dir, effective_door_port, format_lease_scope_note,
    inspect_neural_pii_readonly, load_remote_leases_readonly, neural_pii_dir,
    reject_neural_pii_symlinks, reject_store_and_lock_symlink, reject_tool_write_symlinks,
    scan_installed_tools_blocking, stamp_from_session, store_notice, tool_target_paths,
    unscanned_tools,
};
use crate::integration_shell::{
    PostureRequirement, check_posture, spawn_await_apply, spawn_bg_apply, spawn_bg_guarded,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::agents::{
    AgentAutoWirer, DetectedCodingTool, LocalToolDetector, PrimeModelProfile, TargetShell,
};
use cloak_core::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
use cloak_core::firewall_demo::run_secret_firewall_demo;
use cloak_core::hermes::{
    HERMES_MCP_END, HERMES_MCP_START, HermesWireOptions, audit_hermes_profile_for_cloud,
    detect_hermes_installation, hermes_home_for_profile, unwire_hermes, unwire_hermes_context_mcp,
    wire_hermes, wire_hermes_context_mcp, wired_hermes_api_key, wired_hermes_api_key_for_profile,
};
use cloak_core::neural_pii::{NeuralPiiManager, NeuralPiiStatus, TRACKED_LABELS};
use cloak_core::remote_mcp::{
    RemoteMcpLeaseOptions, RemoteMcpLeaseSummary, create_remote_mcp_lease, revoke_remote_mcp_lease,
};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::spend_guard::format_micro_usd;
use cloak_core::state::{CloakConfig, ConnectedAppRecord, generate_app_api_key};
use cloak_core::storage;
use cloak_desktop_service::domains::door_gateway::connected_apps::AppRuleEdit;
use cloak_desktop_service::domains::types::DoorGatewayConfig;
use cloak_desktop_service::{
    ALL_CLOUD_ROUTES, DesktopService, LifecycleEvent, TRAY_CYCLE_CLOUD_ROUTES,
    cloud_route_effective_for_tool, cloud_route_short_label, parse_usd_micros_checked,
};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, action_row, btn, btn_pair, end_truncate, grouped_rows,
    header_bar, human_plural, labeled_checkbox, maybe_group_rows, middle_truncate, padded_notice,
    padded_quiet, pick, quiet_value, row_divider, row_sub, row_wrap, section_heading_xs,
    section_sub, settings_group, status_pill, switch_row, v_btn, v_choice_strip, v_scroll,
    v_switch_row,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, h_flex,
    input::{Input, InputState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;
use uuid::Uuid;

const LEASE_TTL_CHOICES: &[(u32, &str)] = &[(15, "15m"), (60, "1h"), (240, "4h"), (480, "8h")];

const PRIORITY_CODING_AGENTS: &[(&str, &str, &str)] = &[
    ("claude-code", "Claude Code CLI", "~/.claude/settings.json"),
    ("claude-desktop", "Claude Desktop", "Code tab + Cloak MCP"),
    ("pi", "Pi", "~/.pi/agent/models.json"),
    ("omp", "Oh My Pi (omp)", "~/.omp/agent/models.yml"),
    ("t3-desktop", "T3 Desktop", "Claude/Codex drivers + env"),
    ("codex", "ChatGPT / Codex", "~/.codex/config.toml"),
    ("antigravity", "Antigravity", "MCP + env profile"),
];

const QUICK_ALLOWANCE_PRESETS: &[(Option<u64>, &str)] = &[
    (None, "Std"),
    (Some(1_000_000), "$1"),
    (Some(5_000_000), "$5"),
    (Some(10_000_000), "$10"),
    (Some(25_000_000), "$25"),
];

pub fn ledger_backup_row(
    service: DesktopService,
    enabled: bool,
    reveal: impl Fn(&App, &Path) + 'static,
    cx: &App,
) -> AnyElement {
    let available = service.quarantined_spend_ledger().is_some();
    let detail = pick(
        available,
        "Cloak kept a copy of the unreadable ledger.",
        "No backup is available.",
    );
    let label = cloak_platform::PlatformCapabilities::current().file_manager_reveal_label();
    settings_group("apps-ledger-backup", cx)
        .role(Role::Group)
        .aria_label("Spending ledger backup")
        .aria_description(detail)
        .test_support()
        .child(action_row(
            "Spending ledger backup",
            detail,
            (
                "apps-reveal-ledger-backup",
                label,
                Btn::Ghost,
                !enabled || !available,
            ),
            move |_, window, cx| match service.quarantined_spend_ledger() {
                Some(path) => reveal(cx, &path),
                None => window.refresh(),
            },
            cx,
        ))
        .into_any_element()
}

async fn download_neural_pii(dir: &Path) -> Result<NeuralPiiDiskSnapshot, String> {
    let mgr = NeuralPiiManager::new(dir);
    reject_neural_pii_symlinks(dir, &mgr)?;
    let model_dir = mgr.model_directory();
    for file in mgr.pinned_files() {
        storage::reject_symlink_path(&model_dir.join(file.path))
            .map_err(|e| format!("Refused symlink Neural PII file: {e}"))?;
    }
    let snap = mgr.download_and_load().await?;
    if !snap.is_installed_on_disk || !matches!(snap.status, NeuralPiiStatus::Ready) {
        return Err(format!(
            "Neural PII model did not pass verification ({}).",
            snap.status.summary()
        ));
    }
    Ok(NeuralPiiDiskSnapshot {
        is_installed_on_disk: true,
        formatted_size: snap.formatted_size,
        model_version: snap.model_version,
    })
}

fn patch_gateway_firewall(
    dir: &Path,
    svc: &DesktopService,
    block_secrets: Option<bool>,
    mask_entities: Option<bool>,
    neural_pii_enabled: Option<bool>,
) -> Result<DoorGatewayPolicy, String> {
    reject_store_and_lock_symlink(
        &dir.join(DOOR_GATEWAY_POLICY_FILE),
        DOOR_GATEWAY_POLICY_FILE,
    )?;
    let gw = svc.door_gateway_apply_config(DoorGatewayConfig {
        block_secrets,
        mask_entities,
        neural_pii_enabled,
        ..Default::default()
    });
    if let Some(err) = gw.policy_error {
        return Err(err);
    }
    let p = gw.active_policy;
    if block_secrets.is_some_and(|v| p.block_secrets != v)
        || mask_entities.is_some_and(|v| p.mask_entities != v)
        || neural_pii_enabled.is_some_and(|v| p.neural_pii_enabled != v)
    {
        return Err(gw
            .last_error
            .unwrap_or_else(|| "CloakDoor rejected the updated firewall policy.".into()));
    }
    Ok(p)
}

#[derive(Clone)]
enum ToolChange {
    Wire(bool, Option<HermesWireOptions>),
    WireCloud {
        route: DoorRoute,
        daily_cap: Option<u64>,
    },
    SwitchRoute {
        route: DoorRoute,
    },
    ContextMcp(bool),
    Rule(AppRuleEdit),
}

enum LeaseResult {
    Created(Result<OneTimeLeaseBanner, String>),
    Revoked(String, Result<usize, String>),
}

fn extract_bearer_token(header: &str) -> Option<String> {
    let s = header.trim().trim_matches(['"', '\'']);
    let tok = s
        .strip_prefix("Bearer ")
        .or_else(|| s.strip_prefix("bearer "))?
        .trim();
    (!tok.is_empty()).then(|| tok.to_owned())
}

fn wired_mcp_api_key(tool_id: &str, hermes_profile: &str, home: &Path) -> Option<String> {
    if tool_id == "hermes" {
        let cfg = hermes_home_for_profile(home, Some(hermes_profile)).join("config.yaml");
        let bytes = storage::read_bounded_regular_file_if_present(
            &cfg,
            DEFAULT_JOURNAL_MAX_BYTES,
            "hermes",
        )
        .ok()??;
        let text = String::from_utf8(bytes).ok()?;
        let start = text.find(HERMES_MCP_START)?;
        let end = text[start..].find(HERMES_MCP_END)?;
        return text[start..start + end]
            .lines()
            .find_map(|l| extract_bearer_token(l.trim().strip_prefix("Authorization:")?));
    }
    let (_, mcp_path) = tool_target_paths(tool_id, home, TargetShell::current(), hermes_profile);
    if mcp_path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    let root =
        read_bounded_json::<serde_json::Value>(&mcp_path, DEFAULT_JOURNAL_MAX_BYTES).ok()??;
    let auth = root
        .get(pick(tool_id == "opencode", "mcp", "mcpServers"))?
        .get(AgentAutoWirer::CONTEXT_MCP_SERVER_NAME)?
        .get("headers")?
        .get("Authorization")?
        .as_str()?;
    extract_bearer_token(auth)
}

fn wired_tool_key(tool_id: &str, profile: &str, home: &Path) -> Option<ZeroizingString> {
    if tool_id == "hermes" {
        wired_hermes_api_key_for_profile(Some(profile), home).or_else(|| wired_hermes_api_key(home))
    } else {
        AgentAutoWirer::wired_api_key(tool_id, home)
    }
    .map(ZeroizingString)
}

struct ToolCtx<'a> {
    service: &'a DesktopService,
    generation: u64,
    id: &'a str,
    name: &'a str,
    profile: &'a str,
    home: &'a Path,
    data_dir: &'a Path,
}

impl<'a> ToolCtx<'a> {
    fn is_hermes(&self) -> bool {
        self.id == "hermes"
    }

    fn backup_dir(&self, shell: TargetShell, mcp: bool) -> Result<std::path::PathBuf, String> {
        let bdir = effective_backup_dir(self.data_dir, self.home, self.id, self.profile, mcp);
        reject_tool_write_symlinks(
            self.id,
            self.home,
            self.data_dir,
            &bdir,
            shell,
            self.profile,
        )?;
        Ok(bdir)
    }

    fn unwire(&self, bdir: &Path, mcp: bool) -> Result<bool, String> {
        match (self.is_hermes(), mcp) {
            (true, false) => unwire_hermes(Some(self.profile), self.home, Some(bdir))
                .map_err(|e| format!("Could not unwire Hermes: {e}")),
            (false, false) => AgentAutoWirer::unwire(self.id, self.home, Some(bdir))
                .map_err(|e| format!("Could not unwire {}: {e}", self.name)),
            (true, true) => unwire_hermes_context_mcp(Some(self.profile), self.home, Some(bdir))
                .map_err(|e| format!("Could not remove Hermes Context MCP: {e}")),
            (false, true) => AgentAutoWirer::unwire_context_mcp(self.id, self.home, Some(bdir))
                .map_err(|e| format!("Could not remove Context MCP for {}: {e}", self.name)),
        }
    }

    fn with_api_key(
        &self,
        bdir: &Path,
        mcp: bool,
        write: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<String, String> {
        let (apps, error) = self.service.connected_app_rules();
        if let Some(error) = error {
            return Err(error);
        }
        let existing = [
            wired_tool_key(self.id, self.profile, self.home),
            wired_mcp_api_key(self.id, self.profile, self.home).map(ZeroizingString),
        ]
        .into_iter()
        .flatten()
        .find(|k| {
            apps.iter()
                .any(|a| a.effective.is_some() && a.saved.matches_key(k))
        });
        let minted_new = existing.is_none();
        let api_key = existing.unwrap_or_else(|| ZeroizingString(generate_app_api_key()));
        let summary = write(&api_key)?;
        if minted_new
            && let Err(err) =
                self.service
                    .register_connected_app(self.generation, self.name, &api_key)
        {
            let _ = self.unwire(bdir, mcp);
            let what = if mcp {
                "Context MCP change".into()
            } else {
                format!("{} config change", self.name)
            };
            return Err(format!("{err} (reverted {what})."));
        }
        Ok(summary)
    }
}

fn execute_tool_change(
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
    let (shell, base) = (
        TargetShell::current(),
        format!("http://127.0.0.1:{door_port}"),
    );
    let (openai, mcp) = (format!("{base}/v1"), format!("{base}/v1/context/mcp"));
    service.check_wiring_session(generation)?;
    let home_dir = storage::user_home_dir().ok_or("Home folder unavailable.")?;
    let home = home_dir.as_path();
    let dir = service.data_dir();
    let data_dir = dir.as_path();
    let ctx = ToolCtx {
        service,
        generation,
        id: spec.id,
        name: spec.name,
        profile,
        home,
        data_dir,
    };
    let is_hermes = ctx.is_hermes();

    match change {
        ToolChange::Rule(edit) => {
            let (id, revision) =
                registration.ok_or("Re-scan this connection before changing it.")?;
            service.edit_connected_app(generation, id, revision, edit)?;
            Ok(format!("Updated {}.", spec.name))
        }
        ToolChange::SwitchRoute { route } => {
            let key = wired_tool_key(spec.id, profile, home);
            let target = cloud_route_effective_for_tool(spec.id, route);
            mutate_connected_apps(data_dir, |existing| {
                let not_wired = || {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("Wire {} first before switching its cloud route.", spec.name),
                    )
                };
                let mut apps = existing.ok_or_else(not_wired)?;
                let idx = key
                    .as_deref()
                    .and_then(|k| apps.iter().position(|r| r.matches_key(k)))
                    .or_else(|| apps.iter().position(|r| r.name == spec.name))
                    .ok_or_else(not_wired)?;
                let p = &mut apps[idx].policy;
                p.route = Some(target);
                p.local_only = false;
                p.is_paused = false;
                p.pinned_to_menu_bar = true;
                Ok((
                    Some(apps),
                    format!(
                        "Routed {} to {}.",
                        spec.name,
                        cloud_route_short_label(target)
                    ),
                ))
            })
        }
        ToolChange::WireCloud { route, daily_cap } => {
            let bdir = ctx.backup_dir(shell, false)?;
            let target = cloud_route_effective_for_tool(spec.id, route);
            let summary = ctx.with_api_key(&bdir, false, |key| {
                let det = LocalToolDetector::detect_installed(home, &base, &openai, None, true)
                    .into_iter()
                    .find(|t| t.id == spec.id)
                    .unwrap_or_else(|| DetectedCodingTool {
                        id: spec.id.into(),
                        name: spec.name.into(),
                        path: spec.binaries.first().copied().unwrap_or(spec.id).into(),
                        wired: false,
                        wsl: false,
                    });
                let out = AgentAutoWirer::wire_with_all_options(
                    &det,
                    &base,
                    &openai,
                    key,
                    home,
                    Some(&bdir),
                    shell,
                    None,
                    None,
                )
                .map_err(|e| format!("Could not wire {}: {e}", spec.name))?;
                Ok(match out.launch_hint {
                    Some(h) if !h.trim().is_empty() => format!("{} {h}", out.summary),
                    _ => out.summary,
                })
            })?;
            let key = wired_tool_key(spec.id, profile, home);
            let _ = mutate_connected_apps(data_dir, |existing| {
                let Some(mut apps) = existing else {
                    return Ok((None, ()));
                };
                if let Some(idx) = key
                    .as_deref()
                    .and_then(|k| apps.iter().position(|r| r.matches_key(k)))
                    .or_else(|| apps.iter().position(|r| r.name == spec.name))
                {
                    let p = &mut apps[idx].policy;
                    p.route = Some(target);
                    p.local_only = false;
                    p.is_paused = false;
                    p.pinned_to_menu_bar = true;
                    if let Some(cap) = daily_cap {
                        p.daily_limit_micro_usd = Some(cap);
                    }
                    return Ok((Some(apps), ()));
                }
                Ok((None, ()))
            });
            Ok(format!(
                "Connected {} to {}. {summary}",
                spec.name,
                cloud_route_short_label(target)
            ))
        }
        ToolChange::Wire(false, _) => {
            let bdir = ctx.backup_dir(shell, false)?;
            // Revoke before restoring the config. Another Hermes profile may still use this same registration.
            let shared = is_hermes
                && wired_hermes_api_key_for_profile(Some(profile), home).is_some_and(|key| {
                    let key = ZeroizingString(key);
                    detect_hermes_installation(home, &openai, &mcp, None, false)
                        .profiles
                        .iter()
                        .filter(|p| p.name != profile)
                        .any(|p| {
                            wired_hermes_api_key_for_profile(Some(&p.name), home)
                                .map(ZeroizingString)
                                .is_some_and(|other| *other == *key)
                        })
                });
            let removed = if !shared && let Some((id, revision)) = registration {
                service.edit_connected_app(generation, id, revision, AppRuleEdit::Unwire)?;
                true
            } else {
                false
            };
            let mut restored = false;
            if !is_hermes {
                let mbdir = effective_backup_dir(data_dir, home, spec.id, profile, true);
                if mbdir != bdir {
                    reject_tool_write_symlinks(spec.id, home, data_dir, &mbdir, shell, profile)?;
                    restored |= ctx.unwire(&mbdir, true)?;
                }
            }
            restored |= ctx.unwire(&bdir, false)?;
            Ok(if restored || removed {
                format!(
                    "Unwired {} and restored previous configuration from backup.",
                    spec.name
                )
            } else {
                format!("No active Cloak wiring found for {}.", spec.name)
            })
        }
        ToolChange::Wire(true, hermes_opts) => {
            let bdir = ctx.backup_dir(shell, false)?;
            ctx.with_api_key(&bdir, false, |key| {
                let (summary, hint) = if is_hermes {
                    let opts = hermes_opts.unwrap_or(HermesWireOptions {
                        profile_name: Some(profile.to_owned()),
                        ..Default::default()
                    });
                    wire_hermes(
                        &opts,
                        &base,
                        &openai,
                        &mcp,
                        key,
                        home,
                        Some(&bdir),
                        shell,
                        None,
                    )
                    .map(|o| (o.wire.summary, o.wire.launch_hint))
                    .map_err(|e| format!("Could not wire Hermes: {e}"))?
                } else {
                    let det = LocalToolDetector::detect_installed(home, &base, &openai, None, true)
                        .into_iter()
                        .find(|t| t.id == spec.id)
                        .unwrap_or_else(|| DetectedCodingTool {
                            id: spec.id.into(),
                            name: spec.name.into(),
                            path: spec.binaries.first().copied().unwrap_or(spec.id).into(),
                            wired: false,
                            wsl: false,
                        });
                    let prime = (spec.id == "prime-agent").then(|| {
                        read_bounded_json::<CloakConfig>(
                            &data_dir.join("config.json"),
                            DEFAULT_JOURNAL_MAX_BYTES,
                        )
                        .ok()
                        .flatten()
                        .map_or_else(PrimeModelProfile::conservative_fallback, |c| {
                            PrimeModelProfile::from_config(&c, None, false)
                        })
                    });
                    AgentAutoWirer::wire_with_all_options(
                        &det,
                        &base,
                        &openai,
                        key,
                        home,
                        Some(&bdir),
                        shell,
                        None,
                        prime.as_ref(),
                    )
                    .map(|o| (o.summary, o.launch_hint))
                    .map_err(|e| format!("Could not wire {}: {e}", spec.name))?
                };
                Ok(match hint {
                    Some(h) if !h.trim().is_empty() => format!("{summary} {h}"),
                    _ => summary,
                })
            })
        }
        ToolChange::ContextMcp(enable) => {
            let bdir = ctx.backup_dir(shell, true)?;
            if !enable {
                let changed = ctx.unwire(&bdir, true)?;
                return Ok(format!(
                    "{} for {}.",
                    pick(
                        changed,
                        "Removed Context MCP entry",
                        "No Context MCP entry found"
                    ),
                    spec.name
                ));
            }
            ctx.with_api_key(&bdir, true, |key| {
                if is_hermes {
                    wire_hermes_context_mcp(Some(profile), &mcp, key, home, Some(&bdir))
                        .map(|o| o.summary)
                        .map_err(|e| format!("Could not wire Hermes Context MCP: {e}"))
                } else {
                    AgentAutoWirer::wire_context_mcp(
                        spec.id,
                        spec.name,
                        &mcp,
                        key,
                        home,
                        Some(&bdir),
                    )
                    .map(|o| o.summary)
                    .map_err(|e| format!("Could not wire Context MCP for {}: {e}", spec.name))
                }
            })
        }
    }
}

impl WorkspaceWindow {
    pub(crate) fn wire_coding_tool_for_door(
        service: &DesktopService,
        generation: u64,
        tool_id: &'static str,
        wire: bool,
        door_port: u16,
    ) -> Result<String, String> {
        let spec = LocalToolDetector::spec_by_id(tool_id).ok_or("Unknown app.")?;
        let (apps, error) = service.connected_app_rules();
        if let Some(error) = error {
            return Err(error);
        }
        let registration = apps
            .iter()
            .find(|a| a.saved.name == spec.name)
            .map(|a| (a.saved.id, a.revision));
        execute_tool_change(
            service,
            generation,
            tool_id,
            ToolChange::Wire(wire, None),
            registration,
            "default",
            door_port,
        )
    }

    pub(super) fn guard_apps_mutation(
        &self,
        req: PostureRequirement,
        action: &str,
        cx: &mut Context<Self>,
    ) -> Option<(AppsPostureStamp, String, u16)> {
        let sess = self.session.read(cx);
        if let Err(msg) = check_posture(sess, req, action) {
            self.update_apps_ui(cx, |st| st.set_notice(NoticeTone::SecurityOrange, msg));
            return None;
        }
        let stamp = stamp_from_session(sess);
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            self.update_apps_ui(cx, |st| {
                st.set_notice(
                    NoticeTone::InfoBlue,
                    format!("Switch to Normal mode (exit preview) before {action}."),
                );
            });
            return None;
        }
        let profile = self.apps_ui_mut(cx).hermes_profile().to_owned();
        let port = effective_door_port(self.host_readonly.read(cx).host.door_port);
        Some((stamp, profile, port))
    }

    /// Unified posture-checked, slot-fenced background mutation runner shared across Apps tabs.
    pub(super) fn run_apps_op<T: Send + 'static>(
        &self,
        slot: Slot,
        req: PostureRequirement,
        action: &str,
        work: impl FnOnce(&Path, &DesktopService, String, u16) -> T + Send + 'static,
        apply: impl FnOnce(&mut AppsUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((stamp, profile, port)) = self.guard_apps_mutation(req, action, cx) else {
            return;
        };
        let Some(my_seq) = self.apps_ui_mut(cx).slot_mut(slot).try_start() else {
            return;
        };
        cx.notify();
        let (dir, svc) = (self.service.data_dir(), self.service.clone());
        spawn_bg_apply(
            cx,
            move || work(&dir, &svc, profile, port),
            move |this, out, cx| {
                let current = this.apps_session_current(stamp.service_generation, cx)
                    && !this.is_any_break_ui_active(cx);
                this.update_apps_ui(cx, |st| {
                    if st.slot_mut(slot).finish(my_seq) && current {
                        apply(st, out);
                    }
                });
            },
        );
    }

    pub(crate) fn trigger_tool_scan_async(&self, show_notice: bool, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let (port, dir) = (
            effective_door_port(self.host_readonly.read(cx).host.door_port),
            self.service.data_dir(),
        );
        let st = self.apps_ui_mut(cx);
        if st.slot(Slot::Wire).busy {
            return;
        }
        if !show_notice {
            st.slot_mut(Slot::Scan).reset();
        }
        let Some(my_seq) = st.slot_mut(Slot::Scan).try_start() else {
            return;
        };
        let profile = st.hermes_profile().to_owned();
        let service = self.service.clone();
        cx.notify();
        spawn_bg_apply(
            cx,
            move || {
                storage::user_home_dir().map(|home| {
                    scan_installed_tools_blocking(&service, &home, &dir, port, Some(&profile))
                })
            },
            move |this, res, cx| {
                let current = this.apps_session_current(start_gen, cx);
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Scan).finish(my_seq) || !current {
                        return;
                    }
                    match res {
                        Some(scan) => st.apply_tool_scan(scan, show_notice),
                        None => st.set_notice(
                            NoticeTone::SecurityOrange,
                            "Could not determine home directory for tool scan.",
                        ),
                    }
                });
            },
        );
    }

    fn dispatch_tool_change(
        &self,
        tool_id: &'static str,
        change: ToolChange,
        registration: Option<(Uuid, Uuid)>,
        cx: &mut Context<Self>,
    ) {
        let action = match &change {
            ToolChange::Wire(true, _) | ToolChange::WireCloud { .. } => "wiring a coding tool",
            ToolChange::Wire(false, _) => "unwiring a coding tool",
            ToolChange::SwitchRoute { .. } => "switching coding tool cloud provider",
            ToolChange::ContextMcp(_) => "changing Context MCP config",
            ToolChange::Rule(_) => "updating per-app rules",
        };
        let Some((stamp, profile, port)) =
            self.guard_apps_mutation(PostureRequirement::UnlockedLocal, action, cx)
        else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        let Some(my_seq) = st.slot_mut(Slot::Wire).try_start() else {
            return;
        };
        st.wire_tool = Some(tool_id);
        st.slot_mut(Slot::Scan).reset();
        let service = self.service.clone();
        cx.notify();
        spawn_bg_apply(
            cx,
            move || {
                execute_tool_change(
                    &service,
                    stamp.service_generation,
                    tool_id,
                    change,
                    registration,
                    &profile,
                    port,
                )
            },
            move |this, res, cx| {
                let current = this.apps_session_current(stamp.service_generation, cx)
                    && !this.is_any_break_ui_active(cx);
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Wire).finish(my_seq) {
                        return;
                    }
                    st.wire_tool = None;
                    if current {
                        match res {
                            Ok(msg) => st.set_notice(NoticeTone::LiveGreen, msg),
                            Err(err) => st.set_notice(NoticeTone::SecurityOrange, err),
                        }
                    }
                });
                if current {
                    this.trigger_tool_scan_async(false, cx);
                }
                this.sync_native_tray_state(cx);
            },
        );
    }

    fn dispatch_batch_connect_for_cloud(
        &self,
        tool_ids: Vec<&'static str>,
        route: DoorRoute,
        cx: &mut Context<Self>,
    ) {
        if tool_ids.is_empty() {
            return;
        }
        let Some((stamp, profile, port)) = self.guard_apps_mutation(
            PostureRequirement::UnlockedLocal,
            "connecting detected coding agents",
            cx,
        ) else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        let Some(my_seq) = st.slot_mut(Slot::Wire).try_start() else {
            return;
        };
        let svc = self.service.clone();
        let generation = stamp.service_generation;
        cx.notify();
        spawn_bg_apply(
            cx,
            move || {
                let _ = svc.cloud_routing_set_enabled(true, Some(route));
                let mut wired_n = 0usize;
                let mut errs = Vec::new();
                for tid in tool_ids {
                    match execute_tool_change(
                        &svc,
                        generation,
                        tid,
                        ToolChange::WireCloud {
                            route,
                            daily_cap: None,
                        },
                        None,
                        &profile,
                        port,
                    ) {
                        Ok(_) => wired_n += 1,
                        Err(e) => errs.push(e),
                    }
                }
                if errs.is_empty() {
                    Ok(format!(
                        "Connected {} to {}.",
                        Format::plural(wired_n, "coding agent", "coding agents"),
                        cloud_route_short_label(route)
                    ))
                } else {
                    Err(format!(
                        "Connected {wired_n}; {} failed: {}",
                        errs.len(),
                        errs[0]
                    ))
                }
            },
            move |this, res, cx| {
                let current = this.apps_session_current(stamp.service_generation, cx)
                    && !this.is_any_break_ui_active(cx);
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Wire).finish(my_seq) {
                        return;
                    }
                    if current {
                        match res {
                            Ok(m) => st.set_notice(NoticeTone::LiveGreen, m),
                            Err(e) => st.set_notice(NoticeTone::SecurityOrange, e),
                        }
                    }
                });
                this.refresh_all_stores(cx);
                if current {
                    this.trigger_tool_scan_async(false, cx);
                }
                this.sync_native_tray_state(cx);
            },
        );
    }

    fn trigger_hermes_audit(&self, cx: &mut Context<Self>) {
        let stamp = stamp_from_session(self.session.read(cx));
        if stamp.locked || !stamp.private_cloud_online() {
            return;
        }
        let st = self.apps_ui_mut(cx);
        let (my_seq, profile) = (
            st.slot_mut(Slot::Audit).next(),
            st.hermes_profile().to_owned(),
        );
        spawn_bg_guarded(
            cx,
            move || {
                storage::user_home_dir().map(|h| audit_hermes_profile_for_cloud(Some(&profile), &h))
            },
            move |this, cx| {
                let live = stamp_from_session(this.session.read(cx));
                live == stamp
                    && !live.locked
                    && live.private_cloud_online()
                    && this
                        .apps_ui(cx)
                        .is_some_and(|st| st.slot(Slot::Audit).seq == my_seq)
            },
            move |this, rep, cx| {
                let live = stamp_from_session(this.session.read(cx));
                this.update_apps_ui(cx, |st| match rep {
                    Some(r) => st.hermes_cloud_audit = Some((live, r)),
                    None => st.set_notice(
                        NoticeTone::SecurityOrange,
                        "Could not determine home directory for Hermes migration audit.",
                    ),
                });
            },
        );
    }

    fn trigger_create_remote_lease(&self, cx: &mut Context<Self>) {
        let Some((stamp, _, port)) = self.guard_apps_mutation(
            PostureRequirement::OnlinePrivateCloud,
            "creating a Remote MCP lease",
            cx,
        ) else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        let opts = RemoteMcpLeaseOptions {
            label: "Remote Agent".into(),
            ttl_minutes: st.lease_ttl(),
            allow_context_read: true,
            allow_memory: st.lease_allow_memory,
            allow_write_draft: st.lease_allow_write_draft,
            ..Default::default()
        };
        self.run_lease_change(
            stamp,
            move |dir| {
                LeaseResult::Created(check_remote_mcp_store_safe(dir).and_then(|()| {
                    create_remote_mcp_lease(
                        dir,
                        port,
                        &opts,
                        stamp.effective_profile,
                        stamp.offline,
                    )
                    .map(OneTimeLeaseBanner::from_outcome)
                    .map_err(|e| format!("Could not create Remote MCP lease: {e}"))
                }))
            },
            cx,
        );
    }

    fn trigger_revoke_remote_lease(&self, lease_id: String, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return self.update_apps_ui(cx, |st| {
                st.dismissed_preview_ids.insert(lease_id);
            });
        }
        let Some((stamp, _, _)) = self.guard_apps_mutation(
            PostureRequirement::UnlockedLocal,
            "revoking a Remote MCP lease",
            cx,
        ) else {
            return;
        };
        self.run_lease_change(
            stamp,
            move |dir| {
                let res = check_remote_mcp_store_safe(dir).and_then(|()| {
                    revoke_remote_mcp_lease(dir, Some(&lease_id))
                        .map_err(|e| format!("Could not revoke Remote MCP lease: {e}"))
                });
                LeaseResult::Revoked(lease_id, res)
            },
            cx,
        );
    }

    fn run_lease_change(
        &self,
        stamp: AppsPostureStamp,
        work: impl FnOnce(&Path) -> LeaseResult + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(my_seq) = self.apps_ui_mut(cx).slot_mut(Slot::Lease).try_start() else {
            return;
        };
        cx.notify();
        let dir = self.service.data_dir();
        spawn_bg_apply(
            cx,
            move || (work(&dir), load_remote_leases_readonly(&dir)),
            move |this, (result, (rows, store_err)), cx| {
                let live = stamp_from_session(this.session.read(cx));
                let stale = live.service_generation != stamp.service_generation
                    || live.locked
                    || this.is_any_break_ui_active(cx);
                let mut scrub = None;
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Lease).finish(my_seq) || stale {
                        if let LeaseResult::Created(Ok(b)) = result {
                            b.wipe();
                        }
                        return;
                    }
                    st.remote_leases = rows;
                    st.remote_leases_error = store_err;
                    match result {
                        LeaseResult::Created(Ok(banner)) if live.private_cloud_online() => {
                            scrub = Some(st.lease_clipboard.clone());
                            if let Some(prev) = st.one_time_lease.replace(banner) {
                                prev.wipe();
                            }
                            st.set_notice(
                                NoticeTone::LiveGreen,
                                "Created Remote MCP lease. Copy the one-time token now; \
                                 only its SHA-256 hash is stored on disk.",
                            );
                        }
                        LeaseResult::Created(Ok(banner)) => {
                            banner.wipe();
                            st.set_notice(
                                NoticeTone::SecurityOrange,
                                "Security posture changed while creating lease; one-time token was wiped.",
                            );
                        }
                        LeaseResult::Revoked(id, Ok(count)) => {
                            if st.one_time_lease.as_ref().is_some_and(|b| b.lease_id == id) {
                                scrub = Some(st.lease_clipboard.clone());
                                if let Some(b) = st.one_time_lease.take() {
                                    b.wipe();
                                }
                            }
                            st.set_notice(
                                NoticeTone::InfoBlue,
                                pick(
                                    count > 0,
                                    "Revoked Remote MCP lease on disk.",
                                    "Lease was already revoked or expired.",
                                ),
                            );
                        }
                        LeaseResult::Created(Err(err)) | LeaseResult::Revoked(_, Err(err)) => {
                            st.set_notice(NoticeTone::SecurityOrange, err);
                        }
                    }
                });
                if let Some(clip) = scrub {
                    clip.scrub(&this.service, cx);
                }
            },
        );
    }

    fn dismiss_one_time_lease(&self, cx: &mut Context<Self>) {
        let (banner, clip) = {
            let st = self.apps_ui_mut(cx);
            (st.one_time_lease.take(), st.lease_clipboard.clone())
        };
        if let Some(b) = banner {
            b.wipe();
        }
        clip.scrub(&self.service, cx);
        cx.notify();
    }

    fn trigger_firewall_policy_patch(
        &self,
        block_secrets: Option<bool>,
        mask_entities: Option<bool>,
        neural_pii_enabled: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.run_apps_op(
            Slot::Firewall,
            PostureRequirement::UnlockedLocal,
            "changing firewall settings",
            move |dir, svc, _, _| {
                let neural = if neural_pii_enabled == Some(true) {
                    let snap = inspect_neural_pii_readonly(dir)?;
                    if !snap.is_installed_on_disk {
                        return Err("Download the Neural PII model before enabling it.".into());
                    }
                    Some(snap)
                } else {
                    None
                };
                let policy = patch_gateway_firewall(
                    dir,
                    svc,
                    block_secrets,
                    mask_entities,
                    neural_pii_enabled,
                )?;
                Ok::<_, String>((policy, neural))
            },
            |st, res| match res {
                Ok((policy, neural)) => {
                    st.firewall_policy_error = None;
                    st.apply_firewall_policy(Some(policy), neural);
                }
                Err(err) => {
                    st.firewall_policy_error = Some(err.clone());
                    st.set_notice(NoticeTone::SecurityOrange, err);
                }
            },
            cx,
        );
    }

    fn trigger_neural_pii_download(&self, cx: &mut Context<Self>) {
        let Some((stamp, _, _)) = self.guard_apps_mutation(
            PostureRequirement::OnlinePrivateCloud,
            "downloading the Neural PII model",
            cx,
        ) else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        let Some(my_seq) = st.slot_mut(Slot::NeuralPii).try_start() else {
            return;
        };
        st.set_notice(
            NoticeTone::InfoBlue,
            "Downloading and SHA-256 verifying NewmeanPII model…",
        );
        let data_dir = self.service.data_dir();
        let (tx, rx) = smol::channel::bounded(1);
        let abort = self
            .service
            .runtime_bridge()
            .spawn(async move {
                let res = download_neural_pii(&neural_pii_dir(&data_dir)).await;
                let _ = tx.try_send((res, inspect_neural_pii_readonly(&data_dir).ok()));
            })
            .abort_handle();
        self.apps_ui_mut(cx).neural_pii_abort = Some(CancelHandle::new(move || abort.abort()));
        cx.notify();
        spawn_await_apply(
            cx,
            async move { rx.recv().await.ok() },
            move |this, outcome, cx| {
                let live = stamp_from_session(this.session.read(cx));
                let in_break = this.is_any_break_ui_active(cx);
                let mut should_enable = false;
                this.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::NeuralPii).finish(my_seq) {
                        return;
                    }
                    st.neural_pii_abort = None;
                    if live.service_generation != stamp.service_generation
                        || live.locked
                        || in_break
                    {
                        return;
                    }
                    let Some((res, refreshed)) = outcome else {
                        return st.set_notice(
                            NoticeTone::SecurityOrange,
                            "Neural PII download stopped unexpectedly before completing.",
                        );
                    };
                    match res {
                        Ok(snap) => {
                            let size = snap.formatted_size.clone();
                            st.apply_firewall_policy(None, Some(snap));
                            let eligible = live.private_cloud_online();
                            let deferred = eligible && st.slot(Slot::Firewall).busy;
                            should_enable = eligible && !deferred;
                            st.set_notice(
                                if deferred {
                                    NoticeTone::InfoBlue
                                } else {
                                    NoticeTone::LiveGreen
                                },
                                if deferred {
                                    format!(
                                        "Downloaded and verified NewmeanPII ({size}). Another \
                                         firewall update is running — toggle the switch to enable \
                                         it once finished."
                                    )
                                } else {
                                    format!("Downloaded and verified NewmeanPII ({size}).")
                                },
                            );
                        }
                        Err(err) => {
                            if let Some(r) = refreshed {
                                st.apply_firewall_policy(None, Some(r));
                            } else {
                                st.neural.is_installed_on_disk = false;
                                st.policy.neural_pii_enabled = false;
                            }
                            st.set_notice(
                                NoticeTone::SecurityOrange,
                                format!("Neural PII download failed: {err}"),
                            );
                        }
                    }
                });
                if should_enable {
                    this.trigger_firewall_policy_patch(None, None, Some(true), cx);
                }
            },
        );
    }

    fn trigger_neural_pii_remove(&self, cx: &mut Context<Self>) {
        self.run_apps_op(
            Slot::NeuralPii,
            PostureRequirement::UnlockedLocal,
            "removing the Neural PII model",
            move |dir, svc, _, _| {
                let pii_dir = neural_pii_dir(dir);
                let mgr = NeuralPiiManager::new(&pii_dir);
                reject_neural_pii_symlinks(&pii_dir, &mgr)?;
                if let NeuralPiiStatus::Failed { message } = mgr.remove_model() {
                    return Err(message);
                }
                let disk = inspect_neural_pii_readonly(dir)?;
                if disk.is_installed_on_disk {
                    return Err("Model files could not be removed from disk.".into());
                }
                let policy_res = patch_gateway_firewall(dir, svc, None, None, Some(false));
                Ok::<_, String>((disk, policy_res))
            },
            |st, res| match res {
                Ok((disk, Ok(policy))) => {
                    st.firewall_policy_error = None;
                    st.apply_firewall_policy(Some(policy), Some(disk));
                    st.set_notice(
                        NoticeTone::InfoBlue,
                        "Removed NewmeanPII model from disk and disabled smart masking.",
                    );
                }
                Ok((disk, Err(err))) => {
                    st.apply_firewall_policy(None, Some(disk));
                    st.firewall_policy_error = Some(err.clone());
                    st.set_notice(
                        NoticeTone::SecurityOrange,
                        format!("Removed NewmeanPII files from disk, but could not update firewall policy: {err}"),
                    );
                }
                Err(err) => st.set_notice(
                    NoticeTone::SecurityOrange,
                    format!("Could not remove Neural PII model: {err}"),
                ),
            },
            cx,
        );
    }

    pub(super) fn render_apps_rules_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        apps_paused: bool,
        door_port: u16,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let break_mode = self.break_ui_mode(cx);
        let door_snap = self.service.door_gateway_snapshot();
        let apps_paused = if break_mode == BreakUiMode::Normal {
            door_snap.paused
        } else {
            apps_paused
        };
        let (offline, incognito_on) = (stamp.offline, !apps_paused);
        let conduit_status = if stamp.locked || door_snap.suspended {
            "Locked — suspended until unlock"
        } else if offline {
            "Offline — all network requests blocked"
        } else if apps_paused {
            "Paused — all app requests blocked"
        } else if door_snap.running {
            "Listening on loopback"
        } else {
            "Stopped"
        };
        let can_mutate = !stamp.locked && break_mode == BreakUiMode::Normal;
        let leases = if break_mode == BreakUiMode::Normal {
            ui.remote_leases.clone()
        } else {
            preview_remote_leases(break_mode, &ui.dismissed_preview_ids)
        };
        let tools_fallback;
        let tools = if ui.scan_snap.tools.is_empty() {
            tools_fallback = unscanned_tools();
            &tools_fallback
        } else {
            &ui.scan_snap.tools
        };
        let wired_count = if break_mode == BreakUiMode::Empty {
            0
        } else {
            tools.iter().filter(|t| t.wired).count()
        };
        let toggle = Switch::new("apps-incognito-hero-switch")
            .accessibility_label("Toggle Cloak Incognito Conduit")
            .checked(incognito_on)
            .disabled(!can_mutate)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                if this
                    .guard_apps_mutation(
                        PostureRequirement::UnlockedLocal,
                        "toggling Cloak Incognito Conduit",
                        cx,
                    )
                    .is_some()
                {
                    if let Err(err) = this
                        .service
                        .handle_lifecycle_event(LifecycleEvent::DoorPaused(!*checked))
                    {
                        this.update_apps_ui(cx, |st| {
                            st.set_notice(NoticeTone::SecurityOrange, err.to_string())
                        });
                    }
                    this.refresh_all_stores(cx);
                    cx.notify();
                }
            }));
        let hero = settings_group("apps-incognito-hero", cx)
            .child(row_sub(
                "Cloak Incognito Conduit",
                format!(
                    "http://127.0.0.1:{door_port} · {conduit_status} · {} wired",
                    human_plural(wired_count, "app", "apps")
                ),
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(quiet_value(pick(incognito_on, "On", "Paused"), cx))
                    .child(toggle),
                cx,
            ))
            .when(door_snap.pause_save_pending, |el| {
                el.child(row_divider(cx)).child(row_sub(
                    "Paused · Not saved",
                    "Restarting Cloak may restore access.",
                    v_btn(
                        "apps-pause-retry", "Retry", Btn::Primary, !can_mutate,
                        |this, cx| {
                            if let Err(err) = this.service.retry_door_pause_save() {
                                this.update_apps_ui(cx, |st| st.set_notice(NoticeTone::SecurityOrange, err.to_string()));
                            }
                            this.refresh_all_stores(cx);
                            cx.notify();
                        },
                        cx,
                    ),
                    cx,
                ))
            })
            .when(!incognito_on && !door_snap.pause_save_pending, |el| {
                el.child(row_divider(cx)).child(padded_notice(
                    NoticeTone::SecurityOrange,
                    "Connected Apps paused",
                    Some(
                        format!(
                            "All localhost:{door_port} requests from coding tools are paused until resumed."
                        )
                        .into(),
                    ),
                    cx,
                ))
            });
        let (normal, scan_busy) = (break_mode == BreakUiMode::Normal, ui.slot(Slot::Scan).busy);
        let quick_connect_rows = self.cloud_quick_connect_rows(ui, tools, stamp, can_mutate, cx);
        v_scroll("apps-rules-scroll")
            .child(hero)
            .child(section_sub(
                "Quick Connect · Coding Agents",
                "Connect Claude Code, Claude Desktop, Pi, Oh My Pi, T3 Desktop, ChatGPT/Codex, \
                 or Antigravity to Boundless or any cloud provider — toggleable from the top menu bar.",
                cx,
            ))
            .child(grouped_rows("apps-quick-connect-cloud-card", quick_connect_rows, cx))
            .child(ledger_backup_row(self.service.clone(), can_mutate, App::reveal_path, cx))
            .child(self.render_connected_apps_share_card(cx))
            .child(section_sub(
                "Hermes Agent · Migration & Remote MCP",
                "Comment-preserving config.yaml wiring, $0 local auxiliary split, and bounded \
                 persistent remote leases.",
                cx,
            ))
            .child(self.render_hermes_card(
                ui, stamp, apps_paused, door_port, break_mode == BreakUiMode::WorstCase, can_mutate, leases, cx,
            ))
            .child(header_bar(
                format!("Coding-Agent Wirers ({} supported · + WSL2)", tools.len()),
                Some("Reversible config & env-profile wiring with owner-only backups and Context MCP.".into()),
                Some(
                    v_btn(
                        "apps-scan-tools-btn",
                        pick(scan_busy, "Scanning…", pick(ui.tools_scanned, "Re-scan PATH", "Scan PATH (Read-Only)")),
                        Btn::Ghost,
                        scan_busy,
                        |this, cx| this.trigger_tool_scan_async(true, cx),
                        cx,
                    )
                    .into_any_element(),
                ),
                cx,
            ))
            .child(self.render_boundless_task_sessions_card(can_mutate, cx))
            .children(store_notice(&ui.scan_snap.apps_error, normal, cx))
            .child(self.render_coding_agent_wirers_group(ui, tools, can_mutate, apps_paused, cx))
            .child(section_sub(
                "Secret Firewall & Neural PII",
                "Automatic secret blocking and reversible local PII masking before requests leave this device.",
                cx,
            ))
            .children(store_notice(&ui.firewall_policy_error, normal, cx))
            .child(self.render_firewall_and_neural_pii_group(ui, stamp, can_mutate, cx))
    }

    fn render_one_time_lease_banner(
        &self,
        banner: &OneTimeLeaseBanner,
        token: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = |json: bool, what: &'static str| {
            let b = banner.clone();
            cx.listener(move |this, _, _, cx| {
                if !this.session.read(cx).locked {
                    let clip = this.apps_ui_mut(cx).lease_clipboard.clone();
                    if b.copy_secret(json, &clip, &this.service, cx) {
                        this.update_apps_ui(cx, |st| {
                            st.set_notice(
                                NoticeTone::InfoBlue,
                                format!("Copied {what} to clipboard (auto-cleared in 30s or on dismiss/lock)."),
                            );
                        });
                    }
                }
            })
        };
        v_flex()
            .id("rmcp-one-time-token-banner")
            .mx_3()
            .my_2()
            .p_2p5()
            .gap_1p5()
            .rounded(px(8.))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().warning)
            .child(section_heading_xs(format!(
                "One-time bearer token for {} — shown once, never saved in plaintext",
                banner.label
            )))
            .child(
                div()
                    .id("rmcp-one-time-token-value")
                    .text_xs()
                    .font_medium()
                    .child(token),
            )
            .child(quiet_value(
                format!(
                    "Expires: {} · Tunnel: {}",
                    banner.expires_at,
                    end_truncate(&banner.ssh_tunnel_command, 84)
                ),
                cx,
            ))
            .child(
                row_wrap()
                    .gap_1()
                    .child(act_btn(
                        "rmcp-copy-token-btn",
                        "Copy Token",
                        Btn::Primary,
                        copy(false, "one-time token"),
                    ))
                    .child(act_btn(
                        "rmcp-copy-json-btn",
                        "Copy MCP JSON",
                        Btn::Ghost,
                        copy(true, "MCP JSON snippet"),
                    ))
                    .child(v_btn(
                        "rmcp-dismiss-token-btn",
                        "Dismiss & Wipe",
                        Btn::Danger,
                        false,
                        |this, cx| this.dismiss_one_time_lease(cx),
                        cx,
                    )),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hermes_card(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        apps_paused: bool,
        door_port: u16,
        worst_case: bool,
        can_mutate: bool,
        leases: Vec<RemoteMcpLeaseSummary>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let registration = ui
            .scan_snap
            .tools
            .iter()
            .find(|t| t.id == "hermes")
            .and_then(|t| t.registration);
        let wired = worst_case || ui.scan_snap.hermes_provider_wired;
        let active_routed = !worst_case && ui.scan_snap.hermes_active_model_routed;
        let (pill_text, pill_tone) =
            ui.hermes_status_pill(wired, active_routed, apps_paused, stamp.offline);
        let (remote_allowed, wire_disabled) = (
            stamp.private_cloud_online(),
            !can_mutate || ui.slot(Slot::Wire).busy,
        );
        let opts = HermesWireOptions {
            profile_name: Some(ui.hermes_profile().to_owned()),
            switch_active_model: ui.scan_snap.hermes_active_model_routed,
            wire_context_mcp: ui.scan_snap.hermes_context_mcp,
            local_aux_enabled: ui.scan_snap.hermes_local_aux,
            install_plugin: true,
        };
        let mut rows: Vec<AnyElement> = vec![row_sub(
            format!("Hermes ({} profile)", ui.hermes_profile()),
            if wired && !active_routed {
                "Provider is wired, but Hermes active model bypasses Cloak — switch active model to route traffic."
            } else if wired {
                "Prompt cache affinity preserved · Context MCP & reversible backup active."
            } else {
                "Not wired yet. Turn on to write Hermes config.yaml with reversible backup."
            },
            btn_pair(
                status_pill(pill_text, pill_tone, cx).id("hermes-active-model-pill"),
                Switch::new("hermes-wire-switch")
                    .accessibility_label("Toggle Hermes privacy wiring")
                    .checked(wired)
                    .disabled(worst_case || wire_disabled)
                    .on_click({
                        let mut o = opts.clone();
                        o.switch_active_model = true;
                        cx.listener(move |this, c: &bool, _, cx| {
                            this.dispatch_tool_change(
                                "hermes",
                                ToolChange::Wire(*c, Some(o.clone())),
                                registration,
                                cx,
                            );
                        })
                    }),
            )
            .gap_2(),
            cx,
        )];
        if wired && !active_routed {
            rows.push(padded_notice(
                NoticeTone::SecurityOrange,
                "Model not routed — Hermes active model bypasses Cloak",
                Some(
                    "Your wired Hermes profile registers providers.cloak, but its active model \
                     points elsewhere. Switch active model to Cloak to enforce Privacy Shield."
                        .into(),
                ),
                cx,
            ));
        }
        rows.push(switch_row(
            "Route active Hermes model through Cloak",
            "Updates config.yaml model.provider to cloak (reversible from backup).",
            (
                "hermes-active-model-routed-switch",
                active_routed,
                !wired || worst_case || wire_disabled,
            ),
            {
                let o = opts.clone();
                cx.listener(move |this, c: &bool, _, cx| {
                    let mut next = o.clone();
                    next.switch_active_model = *c;
                    this.dispatch_tool_change(
                        "hermes",
                        ToolChange::Wire(true, Some(next)),
                        registration,
                        cx,
                    );
                })
            },
            cx,
        ));
        let (wired_now, mcp_on_disk) = (
            ui.scan_snap.hermes_provider_wired,
            ui.hermes_context_mcp_on_disk,
        );
        rows.push(row_sub(
            "Keep background tasks on Local AI ($0) & Context MCP",
            "Routes compression/session search to cloak-local-only; exposes scoped localhost Context MCP.",
            row_wrap()
                .gap_2()
                .child(labeled_checkbox(
                    "hermes-local-aux-check",
                    "Local aux $0",
                    ui.scan_snap.hermes_local_aux,
                    wire_disabled,
                    cx.listener(move |this, c: &bool, _, cx| {
                        if wired_now {
                            let mut next = opts.clone();
                            next.local_aux_enabled = *c;
                            this.dispatch_tool_change("hermes", ToolChange::Wire(true, Some(next)), registration, cx);
                        } else {
                            this.update_apps_ui(cx, |st| st.scan_snap.hermes_local_aux = *c);
                        }
                    }),
                ))
                .child(labeled_checkbox(
                    "hermes-ctx-mcp-check",
                    "Context MCP",
                    ui.scan_snap.hermes_context_mcp,
                    wire_disabled,
                    cx.listener(move |this, c: &bool, _, cx| {
                        if wired_now || mcp_on_disk {
                            this.dispatch_tool_change("hermes", ToolChange::ContextMcp(*c), registration, cx);
                        } else {
                            this.update_apps_ui(cx, |st| st.scan_snap.hermes_context_mcp = *c);
                        }
                    }),
                ))
                .child(v_btn(
                    "hermes-migration-audit-btn",
                    "Run Cloud Migration Audit",
                    Btn::Ghost,
                    !remote_allowed || !can_mutate,
                    |this, cx| this.trigger_hermes_audit(cx),
                    cx,
                )),
            cx,
        ));
        if let Some((_, a)) = ui.hermes_cloud_audit.as_ref() {
            rows.push(padded_quiet(
                format!(
                    "Audit ({} · {}): {}, {} — {}",
                    a.profile_name,
                    human_plural(a.scanned_files, "file", "files"),
                    human_plural(a.secret_finding_count, "secret", "secrets"),
                    human_plural(a.pii_finding_count, "PII item", "PII items"),
                    a.summary
                ),
                cx,
            ));
        }
        let lease_busy = ui.slot(Slot::Lease).busy;
        let lease_disabled = !can_mutate || !remote_allowed || lease_busy;
        let ttl_strip = v_choice_strip(
            "rmcp-ttl",
            LEASE_TTL_CHOICES,
            ui.lease_ttl(),
            |this, mins, cx| this.update_apps_ui(cx, |st| st.lease_ttl_minutes = mins),
            cx,
        );
        let set_scope = |set: fn(&mut AppsUiState, bool)| {
            cx.listener(move |this, v: &bool, _, cx| this.update_apps_ui(cx, |st| set(st, *v)))
        };
        rows.push(row_sub(
            format!(
                "Remote MCP Bridge Leases ({})",
                human_plural(leases.len(), "lease", "leases")
            ),
            if remote_allowed {
                format!(
                    "Time-limited bearer leases targeting 127.0.0.1:{door_port} (context read on; \
                     domain allowlists default false; SHA-256 hash stored)."
                )
            } else {
                "Disabled outside Private cloud / while Strict Offline Session is active.".into()
            },
            row_wrap()
                .gap_1()
                .child(ttl_strip)
                .child(labeled_checkbox(
                    "rmcp-scope-memory",
                    "Memory",
                    ui.lease_allow_memory,
                    lease_disabled,
                    set_scope(|st, v| st.lease_allow_memory = v),
                ))
                .child(labeled_checkbox(
                    "rmcp-scope-drafts",
                    "Drafts",
                    ui.lease_allow_write_draft,
                    lease_disabled,
                    set_scope(|st, v| st.lease_allow_write_draft = v),
                ))
                .child(v_btn(
                    "hermes-mint-remote-lease-btn",
                    pick(lease_busy, "Creating…", "Create Lease"),
                    Btn::Ghost,
                    lease_disabled,
                    |this, cx| this.trigger_create_remote_lease(cx),
                    cx,
                )),
            cx,
        ));
        if !self.is_any_break_ui_active(cx)
            && let Some(err) = ui.remote_leases_error.as_ref()
        {
            rows.push(padded_notice(
                NoticeTone::SecurityOrange,
                err.clone(),
                None,
                cx,
            ));
        }
        if let Some(banner) = ui.one_time_lease.as_ref().filter(|b| !b.is_wiped())
            && let Some(token) = banner.secret_snapshot(false)
        {
            rows.push(self.render_one_time_lease_banner(banner, token, cx));
        }
        if leases.is_empty() {
            rows.push(padded_quiet("No active Remote MCP leases.", cx));
        } else {
            let disable_revoke = !self.is_any_break_ui_active(cx) && (!can_mutate || lease_busy);
            for lease in leases {
                let lid = lease.id.clone();
                let suffix = if remote_allowed {
                    format!("{} min left", lease.remaining_minutes)
                } else {
                    "Paused (requires Private cloud)".into()
                };
                rows.push(action_row(
                    format!(
                        "{} · {}…",
                        end_truncate(&lease.label, 34),
                        lease.token_prefix.trim_end_matches('…')
                    ),
                    format!(
                        "{suffix} · {}{} · {} · {} scrubbed",
                        human_plural(lease.allowed_tools.len(), "allowed tool", "allowed tools"),
                        format_lease_scope_note(&lease),
                        human_plural(lease.call_count as usize, "call", "calls"),
                        human_plural(lease.secrets_redacted_count as usize, "secret", "secrets"),
                    ),
                    (
                        format!("revoke-lease-{lid}"),
                        "Revoke",
                        Btn::Danger,
                        disable_revoke,
                    ),
                    cx.listener(move |this, _, _, cx| {
                        this.trigger_revoke_remote_lease(lid.clone(), cx)
                    }),
                    cx,
                ));
            }
        }
        grouped_rows("apps-hermes-10x-card", rows, cx)
    }

    fn render_boundless_task_sessions_card(
        &self,
        can_mutate: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !can_mutate {
            return div().into_any_element();
        }
        let sessions = self.service.boundless_task_sessions();
        if sessions.is_empty() {
            return div().into_any_element();
        }
        let now = chrono::Utc::now().timestamp();
        let rows = sessions.into_iter().map(|s| {
            let rem_min = ((s.expires_at_unix - now).max(0) + 59) / 60;
            let spent = cloak_core::format_micro_usd(s.spent_micro_usd);
            let cap = cloak_core::format_micro_usd(s.cap_micro_usd);
            let app_id = s.app_id;
            action_row(
                format!("{} · Active 1-hour Base budget", s.app_name),
                format!(
                    "{spent} / {cap} USDC spent · {} · ~{rem_min}m remaining",
                    middle_truncate(&s.model, 32)
                ),
                (
                    format!("apps-stop-boundless-session-{app_id}"),
                    "Stop",
                    Btn::Danger,
                    false,
                ),
                cx.listener(move |this, _, _, cx| {
                    this.service.revoke_boundless_task_session(app_id);
                    cx.notify();
                }),
                cx,
            )
        });
        grouped_rows("apps-boundless-task-sessions", rows, cx).into_any_element()
    }

    fn cloud_quick_connect_rows(
        &self,
        ui: &AppsUiState,
        tools: &[super::state::CodingToolUiRow],
        stamp: AppsPostureStamp,
        can_mutate: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let cloud = self.service.cloud_routing_snapshot();
        let selected_route = cloud.selected_route;
        let route_label = cloud.route_label.clone();
        let wire_busy = ui.slot(Slot::Wire).busy;
        let mut rows: Vec<AnyElement> = Vec::new();
        let status_text = if stamp.offline {
            "Offline Session active — cloud routing disabled".to_owned()
        } else if cloud.enabled {
            format!(
                "On · {route_label} · {} · {}",
                Format::pick(
                    cloud.token_tor,
                    Format::pick(cloud.tor_available, "Tor", "Tor (starting)"),
                    "Cloud Direct"
                ),
                cloud.allowance_label
            )
        } else {
            format!("Off · Local only (selected provider: {route_label})")
        };
        let header_controls = UiSurface::row_wrap()
            .gap_2()
            .when(
                !stamp.offline
                    && stamp.effective_profile != SecurityProfile::PrivateCloud
                    && !cloud.paranoid,
                |el| {
                    el.child(Btn::view(
                        "qc-switch-cloud-mode-btn",
                        "Switch to Cloud Mode",
                        Btn::Ghost,
                        !can_mutate,
                        |this, cx| {
                            let _ = this.service.handle_lifecycle_event(
                                LifecycleEvent::SecurityProfileChanged(
                                    SecurityProfile::PrivateCloud,
                                ),
                            );
                            this.refresh_all_stores(cx);
                            this.sync_native_tray_state(cx);
                            cx.notify();
                        },
                        cx,
                    ))
                },
            )
            .child(
                Switch::new("qc-master-cloud-switch")
                    .accessibility_label("Toggle cloud routing for coding agents")
                    .checked(cloud.enabled)
                    .disabled(!can_mutate || cloud.blocked)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        match this
                            .service
                            .cloud_routing_set_enabled(*checked, Some(selected_route))
                        {
                            Ok(next) => {
                                this.update_apps_ui(cx, |st| {
                                    st.set_notice(
                                        NoticeTone::LiveGreen,
                                        if next.enabled {
                                            format!(
                                                "Cloud routing ON ({} · {}).",
                                                next.route_label,
                                                Format::pick(next.token_tor, "Tor", "Cloud Direct")
                                            )
                                        } else {
                                            "Cloud routing OFF — coding agents routed to Local."
                                                .into()
                                        },
                                    );
                                });
                            }
                            Err(err) => {
                                this.update_apps_ui(cx, |st| {
                                    st.set_notice(NoticeTone::SecurityOrange, err.to_string());
                                });
                            }
                        }
                        this.refresh_all_stores(cx);
                        this.refresh_apps_disk_state(false, cx);
                        this.sync_native_tray_state(cx);
                        cx.notify();
                    })),
            );
        rows.push(Row::sub(
            format!("Cloud Routing · {route_label}"),
            status_text,
            header_controls,
            cx,
        ));

        // Extensible provider pills (all flagship + expandable all 23 cloud routes)
        let visible_routes: &[DoorRoute] = if ui.quick_connect_show_all_providers {
            ALL_CLOUD_ROUTES
        } else {
            TRAY_CYCLE_CLOUD_ROUTES
        };
        let provider_pills = UiSurface::row_wrap()
            .gap_1()
            .children(visible_routes.iter().copied().map(|r| {
                let active = r == selected_route;
                let lbl = cloud_route_short_label(r);
                Btn::view(
                    format!("qc-provider-{}", r.as_str()),
                    lbl,
                    if active { Btn::Primary } else { Btn::Ghost },
                    !can_mutate || stamp.offline,
                    move |this, cx| {
                        match this.service.cloud_routing_select_route(r) {
                            Ok(next) => {
                                this.update_apps_ui(cx, |st| {
                                    st.set_notice(
                                        NoticeTone::InfoBlue,
                                        format!("Selected {} for coding agents.", next.route_label),
                                    );
                                });
                            }
                            Err(err) => {
                                this.update_apps_ui(cx, |st| {
                                    st.set_notice(NoticeTone::SecurityOrange, err.to_string());
                                });
                            }
                        }
                        this.refresh_all_stores(cx);
                        this.refresh_apps_disk_state(false, cx);
                        this.sync_native_tray_state(cx);
                        cx.notify();
                    },
                    cx,
                )
            }))
            .child(Btn::view(
                "qc-toggle-all-providers-btn",
                Format::pick(
                    ui.quick_connect_show_all_providers,
                    "Fewer",
                    "All 23 Providers…",
                ),
                Btn::Ghost,
                false,
                |this, cx| {
                    this.update_apps_ui(cx, |st| {
                        st.quick_connect_show_all_providers = !st.quick_connect_show_all_providers;
                    });
                },
                cx,
            ));
        rows.push(
            v_flex()
                .px_3()
                .py_2()
                .gap_1p5()
                .child(UiSurface::quiet(
                    "Cloud provider (works across Boundless & every cloud rail in Cloak):",
                    cx,
                ))
                .child(provider_pills)
                .into_any_element(),
        );

        // Transport (Tor vs Cloud Direct) + Allowance presets + Custom USD cap + Provider settings
        let tor_btn = Btn::view(
            "qc-transport-toggle-btn",
            Format::pick(cloud.token_tor, "Mode: Tor", "Mode: Cloud Direct"),
            if cloud.token_tor {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            !can_mutate || !cloud.can_toggle_tor,
            move |this, cx| {
                let _ = this.service.cloud_routing_set_tor(!cloud.token_tor);
                this.refresh_all_stores(cx);
                this.sync_native_tray_state(cx);
                cx.notify();
            },
            cx,
        );
        let target_sub =
            CloudSubRoute::from_alias(selected_route.as_str()).unwrap_or(CloudSubRoute::Boundless);
        let settings_lbl = if selected_route == DoorRoute::BoundlessKey {
            "API Key & 20% Off…"
        } else {
            "Provider Settings…"
        };
        let allowance_controls = UiSurface::row_wrap()
            .gap_1()
            .child(tor_btn)
            .children(QUICK_ALLOWANCE_PRESETS.iter().copied().map(|(cap, lbl)| {
                Btn::view(
                    format!("qc-cap-{lbl}"),
                    lbl,
                    Btn::Ghost,
                    !can_mutate,
                    move |this, cx| {
                        match this.service.cloud_routing_apply_allowance(cap) {
                            Ok(n) => {
                                let label = cap
                                    .map(|m| format!("{}/day", format_micro_usd(m)))
                                    .unwrap_or_else(|| "Standard Spend Guard".into());
                                this.update_apps_ui(cx, |st| {
                                    st.set_notice(
                                        NoticeTone::LiveGreen,
                                        if n > 0 {
                                            format!(
                                                "Applied {label} cap to {}.",
                                                Format::plural(
                                                    n,
                                                    "connected app",
                                                    "connected apps"
                                                )
                                            )
                                        } else {
                                            format!("New apps will use {label} limits.")
                                        },
                                    );
                                });
                            }
                            Err(err) => {
                                this.update_apps_ui(cx, |st| {
                                    st.set_notice(NoticeTone::SecurityOrange, err.to_string());
                                });
                            }
                        }
                        this.refresh_apps_disk_state(false, cx);
                        this.sync_native_tray_state(cx);
                    },
                    cx,
                )
            }))
            .child(Btn::of(
                "qc-custom-cap-toggle-btn",
                "Custom…",
                if ui.quick_connect_custom_cap_open {
                    Btn::Primary
                } else {
                    Btn::Ghost
                },
                !can_mutate,
                cx.listener(|this, _, window, cx| {
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 50.00"));
                    this.update_apps_ui(cx, |st| {
                        st.quick_connect_custom_cap_open = !st.quick_connect_custom_cap_open;
                        if st.quick_connect_custom_cap_open
                            && st.quick_connect_custom_cap_input.is_none()
                        {
                            st.quick_connect_custom_cap_input = Some(input);
                        }
                    });
                }),
            ))
            .child(Btn::of(
                "qc-open-provider-settings-btn",
                settings_lbl,
                Btn::Ghost,
                false,
                cx.listener(move |this, _, window, cx| {
                    this.navigate_destination(
                        CloakDestination::Cloud { sub: target_sub },
                        window,
                        cx,
                    );
                }),
            ));
        rows.push(Row::sub(
            "Transport & Allowance",
            format!(
                "{} · Toggle Tor/Cloud or set per-app daily caps anytime.",
                cloud.allowance_label
            ),
            allowance_controls,
            cx,
        ));

        if ui.quick_connect_custom_cap_open {
            let input_ent = ui.quick_connect_custom_cap_input.clone();
            let custom_row = UiSurface::row_wrap()
                .gap_2()
                .when_some(input_ent.clone(), |el, ent| {
                    el.child(div().w(px(140.)).child(Input::new(&ent)))
                })
                .child(Btn::view(
                    "qc-custom-cap-apply-btn",
                    "Apply Custom USD/day",
                    Btn::Primary,
                    !can_mutate,
                    move |this, cx| {
                        let raw = this
                            .apps_ui(cx)
                            .and_then(|st| st.quick_connect_custom_cap_input.as_ref())
                            .map(|e| e.read(cx).value().to_string())
                            .unwrap_or_default();
                        match parse_usd_micros_checked(&raw) {
                            Ok(micros) => {
                                match this.service.cloud_routing_apply_allowance(Some(micros)) {
                                    Ok(n) => {
                                        let usd = format_micro_usd(micros);
                                        this.update_apps_ui(cx, |st| {
                                            st.quick_connect_custom_cap_open = false;
                                            st.set_notice(
                                                NoticeTone::LiveGreen,
                                                format!(
                                                    "Applied {usd}/day cap to {}.",
                                                    Format::plural(
                                                        n,
                                                        "connected app",
                                                        "connected apps"
                                                    )
                                                ),
                                            );
                                        });
                                        this.refresh_apps_disk_state(false, cx);
                                        this.sync_native_tray_state(cx);
                                    }
                                    Err(err) => this.update_apps_ui(cx, |st| {
                                        st.set_notice(NoticeTone::SecurityOrange, err.to_string());
                                    }),
                                }
                            }
                            Err(err) => this.update_apps_ui(cx, |st| {
                                st.set_notice(NoticeTone::SecurityOrange, err);
                            }),
                        }
                    },
                    cx,
                ));
            rows.push(Row::sub(
                "Custom per-app daily cap (USD)",
                "Checked integer decimal parser (e.g. 50 or 125.50).",
                custom_row,
                cx,
            ));
        }

        // Priority 7 coding agents with 1-click Connect / Switch
        let mut unconnected_detected: Vec<&'static str> = Vec::new();
        for &(tid, display_name, fallback_hint) in PRIORITY_CODING_AGENTS {
            let row = tools.iter().find(|t| t.id == tid);
            let detected = row.is_some_and(|r| r.detected);
            let wired = row.is_some_and(|r| r.wired);
            let registration = row.and_then(|r| r.registration);
            let target = cloud_route_effective_for_tool(tid, selected_route);
            let target_lbl = cloud_route_short_label(target);
            let routed_match = wired
                && row.is_some_and(|r| {
                    !r.per_app_local_only && !r.per_app_paused && r.configured_route == Some(target)
                });
            if detected && !wired {
                unconnected_detected.push(tid);
            }
            let mut detail = row
                .filter(|r| r.detected)
                .map(|r| Format::middle_truncate(&r.path, 42))
                .unwrap_or_else(|| fallback_hint.to_owned());
            if let Some(cap) = row.and_then(|r| r.daily_limit_micro_usd) {
                detail.push_str(&format!(" · {}/day cap", format_micro_usd(cap)));
            }
            let (pill_lbl, pill_tone) = if routed_match {
                (target_lbl, NoticeTone::LiveGreen)
            } else if wired {
                ("Wired", NoticeTone::InfoBlue)
            } else if detected {
                ("Detected", NoticeTone::Neutral)
            } else {
                ("Not installed", NoticeTone::Neutral)
            };
            let action_btn = if routed_match {
                StatusPill::label("Connected", NoticeTone::LiveGreen, cx).into_any_element()
            } else if wired {
                Btn::view(
                    format!("qc-switch-{tid}"),
                    format!("Use {target_lbl}"),
                    Btn::Primary,
                    !can_mutate || wire_busy || cloud.blocked,
                    move |this, cx| {
                        let _ = this
                            .service
                            .cloud_routing_set_enabled(true, Some(selected_route));
                        this.dispatch_tool_change(
                            tid,
                            ToolChange::SwitchRoute { route: target },
                            registration,
                            cx,
                        );
                    },
                    cx,
                )
                .into_any_element()
            } else {
                Btn::view(
                    format!("qc-connect-{tid}"),
                    Format::pick(
                        ui.wire_tool == Some(tid),
                        "Connecting…",
                        Format::pick(detected, "Connect", "Wire Config"),
                    ),
                    if detected { Btn::Primary } else { Btn::Ghost },
                    !can_mutate || wire_busy || cloud.blocked,
                    move |this, cx| {
                        let _ = this
                            .service
                            .cloud_routing_set_enabled(true, Some(selected_route));
                        this.dispatch_tool_change(
                            tid,
                            ToolChange::WireCloud {
                                route: target,
                                daily_cap: None,
                            },
                            registration,
                            cx,
                        );
                    },
                    cx,
                )
                .into_any_element()
            };
            rows.push(Row::sub(
                display_name,
                detail,
                Btn::pair(StatusPill::label(pill_lbl, pill_tone, cx), action_btn).gap_2(),
                cx,
            ));
        }

        if !unconnected_detected.is_empty() {
            let batch_ids = unconnected_detected.clone();
            let batch_count = batch_ids.len();
            rows.push(Row::sub(
                "One-click batch setup",
                "Wires all detected coding agents with reversible backups and pins them to the menu bar.",
                Btn::view(
                    "qc-connect-all-btn",
                    format!("Connect All {batch_count} Detected to {route_label}"),
                    Btn::Primary,
                    !can_mutate || wire_busy || cloud.blocked,
                    move |this, cx| {
                        this.dispatch_batch_connect_for_cloud(
                            batch_ids.clone(),
                            selected_route,
                            cx,
                        );
                    },
                    cx,
                ),
                cx,
            ));
        }
        rows
    }

    fn render_coding_agent_wirers_group(
        &self,
        ui: &AppsUiState,
        tools: &[super::state::CodingToolUiRow],
        can_mutate: bool,
        apps_paused: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let break_mode = self.break_ui_mode(cx);
        let visible = match break_mode {
            BreakUiMode::Empty => &[][..],
            BreakUiMode::One => &tools[..tools.len().min(1)],
            _ => tools,
        };
        let (worst_case, wire_busy) = (
            break_mode == BreakUiMode::WorstCase,
            ui.slot(Slot::Wire).busy,
        );
        let rows: Vec<AnyElement> = visible
            .iter()
            .enumerate()
            .map(|(idx, tool)| {
                let tid = tool.id;
                let registration = tool.registration;
                let path = if worst_case && idx == 0 {
                    "/Users/alex.mercer/Engineering/monorepo-workspace-with-very-long-\
                     unbreakable-path/.local/share/claude-code-canary/bin/claude"
                } else {
                    tool.path.as_str()
                };
                let mut parts = vec![if tool.detected || (worst_case && idx == 0) {
                    middle_truncate(path, 36)
                } else {
                    tool.path.clone()
                }];
                for (flag, tag) in [
                    (tool.wsl, "WSL2 (wire inside Linux)"),
                    (tool.primary_symlink_blocked, "Symlink refused"),
                    (tool.per_app_paused, "Paused"),
                    (tool.removed, "Access removed"),
                    (tool.unsaved, "Unsaved · Restart may restore access"),
                    (tool.per_app_local_only, "Local-only rule"),
                ] {
                    if flag {
                        parts.push(tag.into());
                    }
                }
                if !tool.primary_config_path.is_empty() {
                    parts.push(middle_truncate(&tool.primary_config_path, 30));
                }
                parts.push(human_plural(
                    tool.request_count as usize,
                    "request",
                    "requests",
                ));
                let (disable_write, expanded) = (
                    !can_mutate || wire_busy || tool.wsl,
                    ui.expanded_tool_preflight == Some(tid),
                );
                let wire_lbl = pick(
                    ui.wire_tool == Some(tid),
                    "Working…",
                    pick(tool.wired, "Unwire", "Wire"),
                );
                let changes = [
                    ("wire", wire_lbl, ToolChange::Wire(!tool.wired, None)),
                    (
                        "mcp-wire",
                        pick(tool.context_mcp_wired, "MCP On", "MCP Off"),
                        ToolChange::ContextMcp(!tool.context_mcp_wired),
                    ),
                    (
                        "rule-local",
                        pick(tool.per_app_local_only, "Use Global Rule", "Local Only"),
                        ToolChange::Rule(AppRuleEdit::LocalOnly(!tool.per_app_local_only)),
                    ),
                    (
                        "rule-pause",
                        pick(tool.per_app_paused, "Resume", "Pause"),
                        ToolChange::Rule(AppRuleEdit::Pause(!tool.per_app_paused)),
                    ),
                ];
                let buttons = changes.into_iter().map(|(prefix, label, chg)| {
                    let needs_app = matches!(chg, ToolChange::Rule(_))
                        && (tool.registration.is_none() || tool.removed);
                    let paused_globally =
                        apps_paused && matches!(chg, ToolChange::Rule(AppRuleEdit::Pause(_)));
                    let b = btn(
                        format!("{prefix}-btn-{tid}"),
                        label,
                        Btn::Ghost,
                        disable_write || needs_app || paused_globally,
                        cx.listener(move |this, _, _, cx| {
                            this.dispatch_tool_change(tid, chg.clone(), registration, cx)
                        }),
                    );
                    if paused_globally {
                        b.tooltip("Resume Connected Apps above before changing per-app pause.")
                    } else {
                        b
                    }
                });
                let controls = row_wrap()
                    .gap_1()
                    .children(buttons)
                    .when(tool.unsaved, |row| {
                        row.child(v_btn(
                            format!("app-save-retry-{tid}"),
                            "Retry",
                            Btn::Primary,
                            disable_write,
                            move |this, cx| {
                                this.dispatch_tool_change(
                                    tid,
                                    ToolChange::Rule(AppRuleEdit::Retry),
                                    registration,
                                    cx,
                                )
                            },
                            cx,
                        ))
                    })
                    .child(v_btn(
                        format!("tool-preflight-btn-{tid}"),
                        pick(expanded, "Hide Diff", "Diff"),
                        Btn::Ghost,
                        false,
                        move |this, cx| {
                            this.update_apps_ui(cx, |st| {
                                st.expanded_tool_preflight =
                                    (st.expanded_tool_preflight != Some(tid)).then_some(tid);
                            });
                        },
                        cx,
                    ));
                v_flex()
                    .child(row_sub(
                        format!("{}{}", tool.name, pick(tool.wired, " · Wired", "")),
                        parts.join(" · "),
                        controls,
                        cx,
                    ))
                    .when(expanded, |el| {
                        let summary = if tool.preflight_summary.is_empty() {
                            "Click Scan PATH (Read-Only) to inspect target config paths.".to_owned()
                        } else {
                            tool.preflight_summary.clone()
                        };
                        el.child(div().px_3().pb_2().child(quiet_value(summary, cx)))
                    })
                    .into_any_element()
            })
            .collect();
        maybe_group_rows(
            "apps-14-wirers-group",
            "No coding tools detected on PATH yet.",
            rows,
            cx,
        )
    }

    fn render_firewall_and_neural_pii_group(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        can_mutate: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (download_allowed, size) = (stamp.private_cloud_online(), ui.neural_size_label());
        let (n_busy, installed) = (
            ui.slot(Slot::NeuralPii).busy,
            ui.neural.is_installed_on_disk,
        );
        let ver = if ui.neural.model_version.is_empty() {
            String::new()
        } else {
            format!(" · v{}", ui.neural.model_version)
        };
        let neural_sub = if n_busy {
            format!("Working on {size} NewmeanPII model (SHA-256 + size verified)…")
        } else if installed {
            format!(
                "Installed on disk ({size} Apache-2.0 transformer; strictly separate from credential rules)."
            )
        } else if stamp.offline {
            format!(
                "Unavailable while Offline Session is active — download the {size} local model in Private cloud when online first."
            )
        } else if !download_allowed {
            format!(
                "Download requires Private cloud (All modes) — fetches the {size} model directly over HTTPS with SHA-256 verification."
            )
        } else {
            format!(
                "Optional {size} on-device NER transformer for names, organizations, phone numbers, and street addresses."
            )
        };
        let neural_btn = if n_busy && ui.neural_pii_abort.is_some() {
            v_btn(
                "neural-pii-cancel-btn",
                "Cancel",
                Btn::Danger,
                false,
                |this, cx| {
                    this.update_apps_ui(cx, |st| {
                        if st.cancel_neural_pii_download() {
                            st.set_notice(NoticeTone::InfoBlue, "Cancelled Neural PII download.");
                        }
                    });
                },
                cx,
            )
        } else {
            let label = if installed {
                pick(n_busy, "Removing…", "Remove Model").to_owned()
            } else {
                format!("Download {size}")
            };
            v_btn(
                "neural-pii-install-btn",
                label,
                Btn::Ghost,
                !can_mutate || n_busy || (!installed && !download_allowed),
                move |this, cx| {
                    if installed {
                        this.trigger_neural_pii_remove(cx);
                    } else {
                        this.trigger_neural_pii_download(cx);
                    }
                },
                cx,
            )
        };
        let fw_disabled = !can_mutate || ui.slot(Slot::Firewall).busy;
        let mut rows: Vec<AnyElement> = vec![
            v_switch_row(
                "Automatic secret blocking",
                "Blocks API keys, private keys, and credentials before requests leave this \
                 computer (saved to door-gateway-policy.json).",
                (
                    "fw-block-secrets-switch",
                    ui.policy.block_secrets,
                    fw_disabled,
                ),
                |this, val, cx| this.trigger_firewall_policy_patch(Some(val), None, None, cx),
                cx,
            ),
            v_switch_row(
                "Rewrite & rehydrate personal details",
                "Replaces emails, paths, wallet addresses, and Private words outbound; \
                 rehydrates locally in replies (never in tool arguments).",
                (
                    "fw-mask-entities-switch",
                    ui.policy.mask_entities,
                    fw_disabled,
                ),
                |this, val, cx| this.trigger_firewall_policy_patch(None, Some(val), None, cx),
                cx,
            ),
            row_sub(
                format!(
                    "On-device Neural PII detector (NewmeanPII{ver} · {} categories)",
                    TRACKED_LABELS.len()
                ),
                neural_sub,
                btn_pair(
                    neural_btn,
                    Switch::new("neural-pii-enable-switch")
                        .checked(ui.policy.neural_pii_enabled)
                        .disabled(fw_disabled || !installed || n_busy)
                        .on_click(cx.listener(|this, c: &bool, _, cx| {
                            this.trigger_firewall_policy_patch(None, None, Some(*c), cx);
                        })),
                ),
                cx,
            ),
            action_row(
                "Interactive Secret Firewall Self-Test",
                "Runs live in memory with 0 bytes sent to verify secret blocking + PII round-trip.",
                (
                    "apps-firewall-demo-run",
                    "Run 0-Network Demo",
                    Btn::Primary,
                    false,
                ),
                cx.listener(|this, _, _, cx| {
                    this.update_apps_ui(cx, |st| {
                        st.firewall_demo = Some(run_secret_firewall_demo())
                    });
                }),
                cx,
            ),
        ];
        if let Some(demo) = ui.firewall_demo.clone() {
            let details = [
                format!(
                    "Blocked kinds: {} · Bytes sent: {}",
                    demo.detected_secret_kinds.join(", "),
                    demo.bytes_sent
                ),
                format!(
                    "Masked outbound: {}",
                    end_truncate(&demo.masked_pii_output, 110)
                ),
                format!(
                    "Restored locally (exact={}): {}",
                    demo.pii_roundtrip_exact,
                    end_truncate(&demo.restored_pii_output, 110)
                ),
            ];
            rows.push(
                v_flex()
                    .id("apps-firewall-demo-result")
                    .px_3()
                    .py_2()
                    .gap_1()
                    .child(section_heading_xs(demo.summary))
                    .children(details.into_iter().map(|line| quiet_value(line, cx)))
                    .into_any_element(),
            );
        }
        grouped_rows("apps-firewall-neural-group", rows, cx)
    }
}

#[cfg(test)]
mod rules_regression_tests {
    use super::super::state::{OneTimeLeaseBanner, Slot, stamp_from_session};
    use super::LeaseResult;
    use crate::integration_shell::PostureRequirement;
    use crate::workspace::WorkspaceWindow;
    use cloak_core::remote_mcp::{RemoteMcpCreateOutcome, RemoteMcpLeaseSummary};
    use cloak_core::security_profile::SecurityProfile;
    use cloak_desktop_service::DesktopService;
    use cloak_ui_kit::NoticeTone;
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};

    fn fake_banner() -> OneTimeLeaseBanner {
        OneTimeLeaseBanner::from_outcome(RemoteMcpCreateOutcome {
            lease: RemoteMcpLeaseSummary {
                id: "lease-stale".into(),
                label: "Stale Remote".into(),
                token_prefix: "cloak-rmcp-stale".into(),
                created_at: String::new(),
                expires_at: String::new(),
                remaining_minutes: 60,
                allowed_tools: vec![],
                call_count: 0,
                secrets_redacted_count: 0,
            },
            one_time_token: "cloak-rmcp-secret-token-stale".into(),
            remote_mcp_json_snippet: "{\"token\":\"cloak-rmcp-secret-token-stale\"}".into(),
            remote_hermes_yaml_snippet: String::new(),
            ssh_tunnel_command: String::new(),
            tailscale_serve_command: String::new(),
        })
    }

    #[gpui_kit::test]
    fn lease_and_apps_op_suppress_stale_generation_and_lock_without_wedging_slots(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::TempDir::new().unwrap();
        let svc = DesktopService::open_production(dir.path(), None).unwrap();
        let mut holder = None;
        let win = cx.add_window(|window, cx| {
            let v = cx.new(|cx| WorkspaceWindow::new(svc.clone(), "apps-test-win", window, cx));
            holder = Some(v.clone());
            Root::new(v, window, cx)
        });
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let view = holder.expect("view mounted");

        // 1. Stale service_generation during run_lease_change MUST wipe token, emit zero
        //    notices, leave remote_leases untouched, and clear Slot::Lease.busy.
        let banner = fake_banner();
        let banner_probe = banner.clone();
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        vcx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.session.update(cx, |s, _| {
                    s.locked = false;
                    s.service_generation = 10;
                    s.security_profile = SecurityProfile::PrivateCloud;
                });
                let stamp = stamp_from_session(this.session.read(cx));
                this.run_lease_change(
                    stamp,
                    move |_| {
                        let _ = gate_rx.recv();
                        LeaseResult::Created(Ok(banner))
                    },
                    cx,
                );
                // Advance service_generation before background task completes (simulating
                // lock/unlock or session reset before reconcile runs).
                this.session.update(cx, |s, _| {
                    s.service_generation = 11;
                });
            });
        });
        gate_tx.send(()).unwrap();
        vcx.run_until_parked();
        vcx.read(|cx| {
            let st = view.read(cx).apps_ui(cx).expect("apps_ui exists");
            assert!(
                !st.slot(Slot::Lease).busy,
                "Slot::Lease must not wedge busy"
            );
            assert!(st.one_time_lease.is_none(), "stale lease banner leaked");
            assert!(
                st.notice.is_none(),
                "stale lease notice leaked: {:?}",
                st.notice
            );
            assert!(banner_probe.is_wiped(), "stale lease token was not wiped");
        });

        // 2. Session lock during run_apps_op MUST suppress apply & notices AND clear Slot::Firewall.busy.
        let (fw_tx, fw_rx) = std::sync::mpsc::channel::<()>();
        vcx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.run_apps_op(
                    Slot::Firewall,
                    PostureRequirement::UnlockedLocal,
                    "testing firewall op",
                    move |_, _, _, _| {
                        let _ = fw_rx.recv();
                        "should-not-apply"
                    },
                    |st, msg| st.set_notice(NoticeTone::LiveGreen, msg),
                    cx,
                );
                this.session.update(cx, |s, _| s.locked = true);
            });
        });
        fw_tx.send(()).unwrap();
        vcx.run_until_parked();
        vcx.read(|cx| {
            let st = view.read(cx).apps_ui(cx).expect("apps_ui exists");
            assert!(
                !st.slot(Slot::Firewall).busy,
                "Slot::Firewall must release busy even when locked"
            );
            assert!(
                st.notice.is_none(),
                "locked run_apps_op leaked notice: {:?}",
                st.notice
            );
        });
    }
}
