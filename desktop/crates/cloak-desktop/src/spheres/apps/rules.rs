//! Connected Apps -> Apps & Rules sub-tab: Cloak Incognito hero, Quick Connect, 14 live
//! coding-agent wirers, Per-App Spending Caps, Hermes migration & Remote MCP leases,
//! Secret Firewall, and Neural PII.

mod spending;

use super::break_ui::preview_remote_leases;
use super::state::{
    AppsPostureStamp, AppsUiState, CancelHandle, CodingToolUiRow, LeaseResult, OneTimeLeaseBanner,
    Slot, ToolChange, check_remote_mcp_store_safe, door_status_label, download_neural_pii,
    execute_batch_cloud_connect, execute_tool_change, format_lease_scope_note,
    inspect_neural_pii_readonly, load_remote_leases_readonly, neural_pii_dir,
    patch_gateway_firewall, remove_neural_pii_blocking, stamp_from_session, store_notice,
    unscanned_tools,
};
use crate::integration_shell::{
    PostureRequirement, spawn_await_apply, spawn_bg_apply, spawn_bg_guarded,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::firewall_demo::run_secret_firewall_demo;
use cloak_core::hermes::{HermesWireOptions, audit_hermes_profile_for_cloud};
use cloak_core::neural_pii::TRACKED_LABELS;
use cloak_core::remote_mcp::{
    RemoteMcpLeaseOptions, RemoteMcpLeaseSummary, create_remote_mcp_lease, revoke_remote_mcp_lease,
};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::spend_guard::format_micro_usd;
use cloak_core::storage;
use cloak_desktop_service::domains::boundless_sessions::cloud_route_compatibility_for_app;
use cloak_desktop_service::domains::door_gateway::connected_apps::AppRuleEdit;
use cloak_desktop_service::{
    ALL_CLOUD_ROUTES, DesktopService, LifecycleEvent, TRAY_CYCLE_CLOUD_ROUTES,
    cloud_route_effective_for_tool, cloud_route_short_label, parse_usd_micros_checked,
};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, CopySecretButton, EmptyState, FormPageBuilder, Format, InputCap,
    NoticeTone, PageHeader, PostureBanner, Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::component::{Disableable as _, switch::Switch, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;
use uuid::Uuid;

const LEASE_TTL: &[(u32, &str)] = &[(15, "15m"), (60, "1h"), (240, "4h"), (480, "8h")];
const PRIORITY_AGENTS: &[(&str, &str, &str)] = &[
    ("claude-code", "Claude Code CLI", "~/.claude/settings.json"),
    ("claude-desktop", "Claude Desktop", "Code tab + Cloak MCP"),
    ("pi", "Pi", "~/.pi/agent/models.json"),
    ("omp", "Oh My Pi (omp)", "~/.omp/agent/models.yml"),
    ("t3-desktop", "T3 Desktop", "Claude/Codex drivers + env"),
    ("codex", "ChatGPT / Codex", "~/.codex/config.toml"),
    ("antigravity", "Antigravity", "MCP + env profile"),
];
const CAP_PRESETS: &[(Option<u64>, &str)] = &[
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
    let ok = service.quarantined_spend_ledger().is_some();
    let det = Format::pick(
        ok,
        "Cloak kept a copy of the unreadable ledger.",
        "No backup is available.",
    );
    let lbl = cloak_platform::PlatformCapabilities::current().file_manager_reveal_label();
    let act = (
        "apps-reveal-ledger-backup",
        lbl,
        Btn::Ghost,
        !enabled || !ok,
    );
    let cb = move |_: &ClickEvent, w: &mut Window, cx: &mut App| match service
        .quarantined_spend_ledger()
    {
        Some(p) => reveal(cx, &p),
        None => w.refresh(),
    };
    UiSurface::group_box("apps-ledger-backup", cx)
        .role(Role::Group)
        .aria_label("Spending ledger backup")
        .aria_description(det)
        .test_support()
        .child(Row::action("Spending ledger backup", det, act, cb, cx))
        .into_any_element()
}

fn kind_if(on: bool) -> Btn {
    if on { Btn::Primary } else { Btn::Ghost }
}

fn ui_sw(
    id: &'static str,
    a11y: &'static str,
    (on, dis): (bool, bool),
    f: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Switch {
    Switch::new(id)
        .accessibility_label(a11y)
        .checked(on)
        .disabled(dis)
        .on_click(f)
}

impl WorkspaceWindow {
    pub(super) fn run_apps_op<T: Send + 'static>(
        &self,
        slot: Slot,
        req: PostureRequirement,
        action: &str,
        work: impl FnOnce(&Path, &DesktopService, String, u16) -> T + Send + 'static,
        apply: impl FnOnce(&mut AppsUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((stmp, prof, port)) = self.guard_apps_mutation(req, action, cx) else {
            return;
        };
        let Some(seq) = self.apps_ui_mut(cx).slot_mut(slot).try_start() else {
            return;
        };
        cx.notify();
        let (dir, svc) = (self.service.data_dir(), self.service.clone());
        spawn_bg_apply(
            cx,
            move || work(&dir, &svc, prof, port),
            move |t, out, cx| {
                let cur = t.apps_session_current(stmp.service_generation, cx)
                    && !t.is_any_break_ui_active(cx);
                t.update_apps_ui(cx, |st| {
                    if st.slot_mut(slot).finish(seq) && cur {
                        apply(st, out);
                    }
                });
            },
        );
    }

    fn run_wire_op(
        &self,
        act: &str,
        wire_tool: Option<&'static str>,
        all: bool,
        work: impl FnOnce(DesktopService, u64, String, u16) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((stmp, prof, port)) =
            self.guard_apps_mutation(PostureRequirement::UnlockedLocal, act, cx)
        else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        let Some(seq) = st.slot_mut(Slot::Wire).try_start() else {
            return;
        };
        st.wire_tool = wire_tool;
        if wire_tool.is_some() {
            st.slot_mut(Slot::Scan).reset();
        }
        let (svc, g) = (self.service.clone(), stmp.service_generation);
        cx.notify();
        spawn_bg_apply(
            cx,
            move || work(svc, g, prof, port),
            move |t, res, cx| {
                let cur = t.apps_session_current(g, cx) && !t.is_any_break_ui_active(cx);
                t.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Wire).finish(seq) {
                        return;
                    }
                    st.wire_tool = None;
                    if cur {
                        let (tn, msg) = res.map_or_else(
                            |e| (NoticeTone::SecurityOrange, e),
                            |m| (NoticeTone::LiveGreen, m),
                        );
                        st.set_notice(tn, msg);
                    }
                });
                if all {
                    t.refresh_all_stores(cx);
                }
                if cur {
                    t.trigger_tool_scan_async(false, cx);
                }
                t.sync_native_tray_state(cx);
            },
        );
    }

    fn dispatch_tool_change(
        &self,
        tid: &'static str,
        ch: ToolChange,
        reg: Option<(Uuid, Uuid)>,
        cx: &mut Context<Self>,
    ) {
        let act = match &ch {
            ToolChange::Wire(true, _) | ToolChange::WireCloud { .. } => "wiring a coding tool",
            ToolChange::Wire(false, _) => "unwiring a coding tool",
            ToolChange::SwitchRoute { .. } => "switching coding tool cloud provider",
            ToolChange::ContextMcp(_) => "changing Context MCP config",
            ToolChange::Rule(_) => "updating per-app rules",
        };
        let work = move |s, g, p: String, port| execute_tool_change(&s, g, tid, ch, reg, &p, port);
        self.run_wire_op(act, Some(tid), false, work, cx);
    }

    fn trigger_hermes_audit(&mut self, cx: &mut Context<Self>) {
        let stmp = stamp_from_session(self.session.read(cx));
        if stmp.locked || !stmp.private_cloud_online() {
            return;
        }
        let st = self.apps_ui_mut(cx);
        let (seq, prof) = (
            st.slot_mut(Slot::Audit).next(),
            st.hermes_profile().to_owned(),
        );
        spawn_bg_guarded(
            cx,
            move || {
                storage::user_home_dir().map(|h| audit_hermes_profile_for_cloud(Some(&prof), &h))
            },
            move |t, cx| {
                let live = stamp_from_session(t.session.read(cx));
                live == stmp
                    && !live.locked
                    && live.private_cloud_online()
                    && t.apps_ui(cx)
                        .is_some_and(|st| st.slot(Slot::Audit).seq == seq)
            },
            move |t, rep, cx| {
                let live = stamp_from_session(t.session.read(cx));
                t.update_apps_ui(cx, |st| match rep {
                    Some(r) => st.hermes_cloud_audit = Some((live, r)),
                    None => st.set_notice(
                        NoticeTone::SecurityOrange,
                        "Could not determine home directory for Hermes migration audit.",
                    ),
                });
            },
        );
    }

    fn run_lease_change(
        &self,
        stmp: AppsPostureStamp,
        work: impl FnOnce(&Path) -> LeaseResult + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(seq) = self.apps_ui_mut(cx).slot_mut(Slot::Lease).try_start() else {
            return;
        };
        cx.notify();
        let dir = self.service.data_dir();
        spawn_bg_apply(
            cx,
            move || (work(&dir), load_remote_leases_readonly(&dir)),
            move |t, (res, (rows, err)), cx| {
                let live = stamp_from_session(t.session.read(cx));
                let stale = live.service_generation != stmp.service_generation
                    || live.locked
                    || t.is_any_break_ui_active(cx);
                let mut scrub = None;
                t.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Lease).finish(seq) || stale {
                        if let LeaseResult::Created(Ok(b)) = res {
                            b.wipe();
                        }
                        return;
                    }
                    scrub = st.apply_lease_result(res, rows, err, live.private_cloud_online());
                });
                if let Some(c) = scrub {
                    c.scrub(&t.service, cx);
                }
            },
        );
    }

    fn create_remote_lease(&mut self, cx: &mut Context<Self>) {
        let Some((stmp, _, port)) = self.guard_apps_mutation(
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
        let work = move |dir: &Path| {
            LeaseResult::Created(check_remote_mcp_store_safe(dir).and_then(|()| {
                create_remote_mcp_lease(dir, port, &opts, stmp.effective_profile, stmp.offline)
                    .map(OneTimeLeaseBanner::from_outcome)
                    .map_err(|e| format!("Could not create Remote MCP lease: {e}"))
            }))
        };
        self.run_lease_change(stmp, work, cx);
    }

    fn revoke_remote_lease(&self, id: String, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return self.update_apps_ui(cx, |st| {
                st.dismissed_preview_ids.insert(id);
            });
        }
        let Some((stmp, _, _)) = self.guard_apps_mutation(
            PostureRequirement::UnlockedLocal,
            "revoking a Remote MCP lease",
            cx,
        ) else {
            return;
        };
        self.run_lease_change(
            stmp,
            move |dir| {
                let r = check_remote_mcp_store_safe(dir).and_then(|()| {
                    revoke_remote_mcp_lease(dir, Some(&id))
                        .map_err(|e| format!("Could not revoke Remote MCP lease: {e}"))
                });
                LeaseResult::Revoked(id, r)
            },
            cx,
        );
    }

    fn trigger_firewall_patch(
        &self,
        p: (Option<bool>, Option<bool>, Option<bool>),
        cx: &mut Context<Self>,
    ) {
        self.run_apps_op(
            Slot::Firewall,
            PostureRequirement::UnlockedLocal,
            "changing firewall settings",
            move |dir, svc, _, _| patch_gateway_firewall(dir, svc, p),
            |st, res| match res {
                Ok((pol, n)) => {
                    st.firewall_policy_error = None;
                    st.apply_firewall_policy(Some(pol), n);
                }
                Err(e) => {
                    st.firewall_policy_error = Some(e.clone());
                    st.set_notice(NoticeTone::SecurityOrange, e);
                }
            },
            cx,
        );
    }

    fn trigger_neural_pii_download(&self, cx: &mut Context<Self>) {
        let Some((stmp, _, _)) = self.guard_apps_mutation(
            PostureRequirement::OnlinePrivateCloud,
            "downloading the Neural PII model",
            cx,
        ) else {
            return;
        };
        let st = self.apps_ui_mut(cx);
        let Some(seq) = st.slot_mut(Slot::NeuralPii).try_start() else {
            return;
        };
        st.set_notice(
            NoticeTone::InfoBlue,
            "Downloading and SHA-256 verifying NewmeanPII model…",
        );
        let (dir, (tx, rx)) = (self.service.data_dir(), smol::channel::bounded(1));
        let abort = self
            .service
            .runtime_bridge()
            .spawn(async move {
                let r = download_neural_pii(&neural_pii_dir(&dir)).await;
                let _ = tx.try_send((r, inspect_neural_pii_readonly(&dir).ok()));
            })
            .abort_handle();
        self.apps_ui_mut(cx).neural_pii_abort = Some(CancelHandle::new(move || abort.abort()));
        cx.notify();
        spawn_await_apply(
            cx,
            async move { rx.recv().await.ok() },
            move |t, out, cx| {
                let (live, brk) = (
                    stamp_from_session(t.session.read(cx)),
                    t.is_any_break_ui_active(cx),
                );
                let mut enable = false;
                t.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::NeuralPii).finish(seq) {
                        return;
                    }
                    st.neural_pii_abort = None;
                    if live.service_generation == stmp.service_generation && !live.locked && !brk {
                        enable = st.apply_neural_download_outcome(out, live.private_cloud_online());
                    }
                });
                if enable {
                    t.trigger_firewall_patch((None, None, Some(true)), cx);
                }
            },
        );
    }

    fn finish_cloud_op(
        &mut self,
        tone: NoticeTone,
        msg: String,
        all: bool,
        cx: &mut Context<Self>,
    ) {
        self.apps_note(tone, msg, cx);
        if all {
            self.refresh_all_stores(cx);
        }
        self.refresh_apps_disk_state(false, cx);
        self.sync_native_tray_state(cx);
    }

    fn apply_cloud_allowance(&mut self, cap: Option<u64>, close: bool, cx: &mut Context<Self>) {
        match self.service.cloud_routing_apply_allowance(cap) {
            Ok(n) => {
                let lbl = cap
                    .map(|m| format!("{}/day", format_micro_usd(m)))
                    .unwrap_or_else(|| "Standard Spend Guard".into());
                let msg = if n > 0 {
                    format!(
                        "Applied {lbl} cap to {}.",
                        Format::plural(n, "connected app", "connected apps")
                    )
                } else {
                    format!("New apps will use {lbl} limits.")
                };
                if close {
                    self.update_apps_ui(cx, |st| st.quick_connect_custom_cap_open = false);
                }
                self.finish_cloud_op(NoticeTone::LiveGreen, msg, false, cx);
            }
            Err(e) => self.finish_cloud_op(NoticeTone::SecurityOrange, e.to_string(), false, cx),
        }
    }

    fn toggle_cloud_master(&mut self, on: bool, route: DoorRoute, cx: &mut Context<Self>) {
        match self.service.cloud_routing_set_enabled(on, Some(route)) {
            Ok(n) => {
                let msg = if n.enabled {
                    format!(
                        "Cloud routing ON ({} · {}).",
                        n.route_label,
                        Format::pick(n.token_tor, "Tor", "Cloud Direct")
                    )
                } else {
                    "Cloud routing OFF — coding agents routed to Local.".into()
                };
                self.finish_cloud_op(NoticeTone::LiveGreen, msg, true, cx);
            }
            Err(e) => self.finish_cloud_op(NoticeTone::SecurityOrange, e.to_string(), true, cx),
        }
    }

    fn toggle_incognito(&mut self, on: bool, cx: &mut Context<Self>) {
        if self
            .guard_apps_mutation(
                PostureRequirement::UnlockedLocal,
                "toggling Cloak Incognito Conduit",
                cx,
            )
            .is_some()
        {
            if let Err(e) = self
                .service
                .handle_lifecycle_event(LifecycleEvent::DoorPaused(!on))
            {
                self.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx);
            }
            self.refresh_all_stores(cx);
        }
    }

    fn dismiss_one_time_lease(&mut self, cx: &mut Context<Self>) {
        let (b, clip) = {
            let st = self.apps_ui_mut(cx);
            (st.one_time_lease.take(), st.lease_clipboard.clone())
        };
        if let Some(b) = b {
            b.wipe();
        }
        clip.scrub(&self.service, cx);
        cx.notify();
    }

    pub(super) fn render_apps_rules_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        apps_paused: bool,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (mode, door) = (self.break_ui_mode(cx), self.service.door_gateway_snapshot());
        let normal = mode == BreakUiMode::Normal;
        let paused = if normal { door.paused } else { apps_paused };
        let (on, can_mut) = (!paused, !stamp.locked && normal);
        let fallback;
        let tools = if ui.scan_snap.tools.is_empty() {
            fallback = unscanned_tools();
            &fallback
        } else {
            &ui.scan_snap.tools
        };
        let wired_n = if mode == BreakUiMode::Empty {
            0
        } else {
            tools.iter().filter(|t| t.wired).count()
        };
        let leases = if normal {
            ui.remote_leases.clone()
        } else {
            preview_remote_leases(mode, &ui.dismissed_preview_ids)
        };
        let scan_busy = ui.slot(Slot::Scan).busy;
        let scan_lbl = Format::pick(
            scan_busy,
            "Scanning…",
            Format::pick(ui.tools_scanned, "Re-scan PATH", "Scan PATH (Read-Only)"),
        );
        let hero_sw = ui_sw(
            "apps-incognito-hero-switch",
            "Toggle Cloak Incognito Conduit",
            (on, !can_mut),
            cx.listener(|t, c: &bool, _, cx| t.toggle_incognito(*c, cx)),
        );
        let hero_sub = format!(
            "http://127.0.0.1:{port} · {} · {} wired",
            door_status_label(stamp, paused, &door),
            Format::plural(wired_n, "app", "apps")
        );
        let scan_btn = Btn::view(
            "apps-scan-tools-btn",
            scan_lbl,
            Btn::Ghost,
            scan_busy,
            |t, cx| t.trigger_tool_scan_async(true, cx),
            cx,
        );
        let wirer_hdr = PageHeader::new(format!(
            "Coding-Agent Wirers ({} supported · + WSL2)",
            tools.len()
        ))
        .compact()
        .subtitle("Reversible config & env-profile wiring with owner-only backups and Context MCP.")
        .right(scan_btn)
        .render(cx);
        let share_card = self.render_connected_apps_share_card(cx).into_any_element();
        let backup = ledger_backup_row(self.service.clone(), can_mut, App::reveal_path, cx);
        let boundless = self.boundless_rows(can_mut, cx);
        let mut page = FormPageBuilder::new("apps-rules-scroll")
            .gap(12.)
            .bare_section("apps-incognito-hero", cx)
            .sub("Cloak Incognito Conduit", hero_sub,
                Btn::pair(UiSurface::quiet(Format::pick(on, "On", "Paused"), cx), hero_sw).gap_2(), cx)
            .when(door.pause_save_pending, |b| {
                let act = ("apps-pause-retry", "Retry", Btn::Primary, !can_mut);
                b.view_action("Paused · Not saved", "Restarting Cloak may restore access.", act, |t, cx| {
                    if let Err(e) = t.service.retry_door_pause_save() {
                        t.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx);
                    }
                    t.refresh_all_stores(cx);
                }, cx)
            })
            .when(!on && !door.pause_save_pending, |b| {
                let body = format!("All localhost:{port} requests from coding tools are paused until resumed.");
                b.row(PostureBanner::new(NoticeTone::SecurityOrange, "Connected Apps paused").body(body).padded(cx))
            })
            .section_sub(
                "apps-quick-connect-cloud-card",
                "Quick Connect · Coding Agents",
                concat!(
                    "Connect Claude Code, Claude Desktop, Pi, Oh My Pi, T3 Desktop, ChatGPT/Codex, ",
                    "or Antigravity to Boundless or any cloud provider — toggleable from the top menu bar."
                ),
                cx,
            );
        page = self.add_quick_connect(page, ui, tools, (stamp, can_mut), window, cx)
            .standalone(backup, cx)
            .standalone(share_card, cx)
            .section_sub("apps-hermes-10x-card", "Hermes Agent · Migration & Remote MCP",
                "Comment-preserving config.yaml wiring, $0 local auxiliary split, and bounded persistent remote leases.", cx);
        page = self
            .add_hermes(
                page,
                ui,
                (stamp, paused, port, mode == BreakUiMode::WorstCase, can_mut),
                leases,
                cx,
            )
            .standalone(wirer_hdr, cx)
            .when(!boundless.is_empty(), |b| {
                b.bare_section("apps-boundless-task-sessions", cx)
                    .rows(boundless)
            })
            .when_some(
                store_notice(&ui.scan_snap.apps_error, normal, cx),
                |b, n| b.standalone(n, cx),
            )
            .bare_section("apps-14-wirers-group", cx)
            .empty_fallback("No coding tools detected on PATH yet.")
            .rows(self.wirer_rows(ui, tools, can_mut, paused, cx));
        page = self
            .add_per_app_spending(page, ui, tools, (stamp, can_mut), window, cx)
            .when_some(store_notice(&ui.firewall_policy_error, normal, cx), |b, n| {
                b.standalone(n, cx)
            })
            .section_sub("apps-firewall-neural-group", "Secret Firewall & Neural PII",
                "Automatic secret blocking and reversible local PII masking before requests leave this device.", cx);
        self.add_firewall(page, ui, stamp, can_mut, cx)
            .finish_scroll(cx)
    }

    fn boundless_rows(&self, can_mut: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !can_mut {
            return Vec::new();
        }
        let now = chrono::Utc::now().timestamp();
        self.service
            .boundless_task_sessions()
            .into_iter()
            .map(|s| {
                let (rem, id) = (((s.expires_at_unix - now).max(0) + 59) / 60, s.app_id);
                let sub = format!(
                    "{} / {} USDC spent · {} · ~{rem}m remaining",
                    cloak_core::format_micro_usd(s.spent_micro_usd),
                    cloak_core::format_micro_usd(s.cap_micro_usd),
                    Format::middle_truncate(&s.model, 32)
                );
                let act = (
                    format!("apps-stop-boundless-session-{id}"),
                    "Stop",
                    Btn::Danger,
                    false,
                );
                Row::view_action(
                    format!("{} · Active 1-hour Base budget", s.app_name),
                    sub,
                    act,
                    move |t, cx| {
                        t.service.revoke_boundless_task_session(id);
                        cx.notify();
                    },
                    cx,
                )
            })
            .collect()
    }

    fn one_time_lease_row(
        &self,
        b: &OneTimeLeaseBanner,
        tok: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = |json: bool, what: &'static str| {
            let b = b.clone();
            cx.listener(move |t, _, _, cx| {
                if !t.session.read(cx).locked
                    && b.copy_secret(
                        json,
                        &t.apps_ui_mut(cx).lease_clipboard.clone(),
                        &t.service,
                        cx,
                    )
                {
                    let msg = format!(
                        "Copied {what} to clipboard (auto-cleared in 30s or on dismiss/lock)."
                    );
                    t.apps_note(NoticeTone::InfoBlue, msg, cx);
                }
            })
        };
        let c_tok = CopySecretButton::ephemeral(
            "rmcp-copy-token-btn",
            "Copy Token",
            false,
            false,
            copy(false, "one-time token"),
        );
        let c_json = CopySecretButton::ephemeral(
            "rmcp-copy-json-btn",
            "Copy MCP JSON",
            false,
            false,
            copy(true, "MCP JSON snippet"),
        );
        let dismiss = Btn::view(
            "rmcp-dismiss-token-btn",
            "Dismiss & Wipe",
            Btn::Danger,
            false,
            Self::dismiss_one_time_lease,
            cx,
        );
        let bar = ActionBar::new("rmcp-one-time-actions")
            .primary(c_tok)
            .secondary(c_json)
            .danger(dismiss)
            .render(cx);
        let head = format!(
            "One-time bearer token for {} — shown once, never saved in plaintext",
            b.label
        );
        let body = format!(
            "{tok} · Expires: {} · Tunnel: {}",
            b.expires_at,
            Format::end_truncate(&b.ssh_tunnel_command, 84)
        );
        PostureBanner::new(NoticeTone::SecurityOrange, head)
            .body(body)
            .action(bar)
            .padded(cx)
    }

    fn add_hermes(
        &self,
        mut b: FormPageBuilder,
        ui: &AppsUiState,
        (stamp, paused, port, worst, can_mut): (AppsPostureStamp, bool, u16, bool, bool),
        leases: Vec<RemoteMcpLeaseSummary>,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let reg = ui
            .scan_snap
            .tools
            .iter()
            .find(|t| t.id == "hermes")
            .and_then(|t| t.registration);
        let (wired, routed) = (
            worst || ui.scan_snap.hermes_provider_wired,
            !worst && ui.scan_snap.hermes_active_model_routed,
        );
        let (pt, pc) = ui.hermes_status_pill(wired, routed, paused, stamp.offline);
        let (remote_ok, w_dis) = (
            stamp.private_cloud_online(),
            !can_mut || ui.slot(Slot::Wire).busy,
        );
        let opts = HermesWireOptions {
            profile_name: Some(ui.hermes_profile().to_owned()),
            switch_active_model: ui.scan_snap.hermes_active_model_routed,
            wire_context_mcp: ui.scan_snap.hermes_context_mcp,
            local_aux_enabled: ui.scan_snap.hermes_local_aux,
            install_plugin: true,
        };
        let (mut ow, or, wn, md) = (
            opts.clone(),
            opts.clone(),
            ui.scan_snap.hermes_provider_wired,
            ui.hermes_context_mcp_on_disk,
        );
        ow.switch_active_model = true;
        let sub = match (wired, routed) {
            (true, false) => {
                "Provider is wired, but Hermes active model bypasses Cloak — switch active model to route traffic."
            }
            (true, true) => {
                "Prompt cache affinity preserved · Context MCP & reversible backup active."
            }
            _ => "Not wired yet. Turn on to write Hermes config.yaml with reversible backup.",
        };
        let wire_sw = ui_sw(
            "hermes-wire-switch",
            "Toggle Hermes privacy wiring",
            (wired, worst || w_dis),
            cx.listener(move |t, c: &bool, _, cx| {
                t.dispatch_tool_change("hermes", ToolChange::Wire(*c, Some(ow.clone())), reg, cx)
            }),
        );
        let aux = UiSurface::row_wrap()
            .gap_2()
            .child(UiSurface::checkbox(
                "hermes-local-aux-check",
                "Local aux $0",
                ui.scan_snap.hermes_local_aux,
                w_dis,
                cx.listener(move |t, c: &bool, _, cx| {
                    if wn {
                        let mut n = opts.clone();
                        n.local_aux_enabled = *c;
                        t.dispatch_tool_change("hermes", ToolChange::Wire(true, Some(n)), reg, cx);
                    } else {
                        t.update_apps_ui(cx, |st| st.scan_snap.hermes_local_aux = *c);
                    }
                }),
            ))
            .child(UiSurface::checkbox(
                "hermes-ctx-mcp-check",
                "Context MCP",
                ui.scan_snap.hermes_context_mcp,
                w_dis,
                cx.listener(move |t, c: &bool, _, cx| {
                    if wn || md {
                        t.dispatch_tool_change("hermes", ToolChange::ContextMcp(*c), reg, cx);
                    } else {
                        t.update_apps_ui(cx, |st| st.scan_snap.hermes_context_mcp = *c);
                    }
                }),
            ))
            .child(Btn::view(
                "hermes-migration-audit-btn",
                "Run Cloud Migration Audit",
                Btn::Ghost,
                !remote_ok || !can_mut,
                Self::trigger_hermes_audit,
                cx,
            ));
        let (l_busy, l_dis) = (
            ui.slot(Slot::Lease).busy,
            !can_mut || !remote_ok || ui.slot(Slot::Lease).busy,
        );
        let ttl = SectionTabs::view_choices(
            "rmcp-ttl",
            LEASE_TTL,
            ui.lease_ttl(),
            |t, m, cx| t.update_apps_ui(cx, |st| st.lease_ttl_minutes = m),
            cx,
        );
        let mint = Btn::view(
            "hermes-mint-remote-lease-btn",
            Format::pick(l_busy, "Creating…", "Create Lease"),
            Btn::Ghost,
            l_dis,
            Self::create_remote_lease,
            cx,
        );
        let set_b = |f: fn(&mut AppsUiState, bool)| {
            cx.listener(move |t, v: &bool, _, cx| t.update_apps_ui(cx, |st| f(st, *v)))
        };
        let l_ctrl = UiSurface::row_wrap()
            .gap_1()
            .child(ttl)
            .child(UiSurface::checkbox(
                "rmcp-scope-memory",
                "Memory",
                ui.lease_allow_memory,
                l_dis,
                set_b(|s, v| s.lease_allow_memory = v),
            ))
            .child(UiSurface::checkbox(
                "rmcp-scope-drafts",
                "Drafts",
                ui.lease_allow_write_draft,
                l_dis,
                set_b(|s, v| s.lease_allow_write_draft = v),
            ))
            .child(mint);
        let l_sub = if remote_ok {
            format!(
                "Time-limited bearer leases targeting 127.0.0.1:{port} \
                 (context read on; domain allowlists default false; SHA-256 hash stored)."
            )
        } else {
            "Disabled outside Private cloud / while Strict Offline Session is active.".into()
        };
        let route_sw = (
            "hermes-active-model-routed-switch",
            routed,
            !wired || worst || w_dis,
        );
        b = b
            .sub(format!("Hermes ({} profile)", ui.hermes_profile()), sub,
                Btn::pair(StatusPill::label(pt, pc, cx).id("hermes-active-model-pill"), wire_sw).gap_2(), cx)
            .when(wired && !routed, |b| b.row(
                PostureBanner::new(NoticeTone::SecurityOrange, "Model not routed — Hermes active model bypasses Cloak")
                    .body(concat!(
                        "Your wired Hermes profile registers providers.cloak, but its active model ",
                        "points elsewhere. Switch active model to Cloak to enforce Privacy Shield."
                    ))
                    .padded(cx)))
            .view_switch("Route active Hermes model through Cloak", "Updates config.yaml model.provider to cloak (reversible from backup).",
                route_sw, move |t, c, cx| {
                    let mut n = or.clone(); n.switch_active_model = c;
                    t.dispatch_tool_change("hermes", ToolChange::Wire(true, Some(n)), reg, cx);
                }, cx)
            .sub("Keep background tasks on Local AI ($0) & Context MCP",
                "Routes compression/session search to cloak-local-only; exposes scoped localhost Context MCP.", aux, cx)
            .when_some(ui.hermes_cloud_audit.as_ref(), |b, (_, a)| {
                let txt = format!("Audit ({} · {}): {}, {} — {}", a.profile_name,
                    Format::plural(a.scanned_files, "file", "files"),
                    Format::plural(a.secret_finding_count, "secret", "secrets"),
                    Format::plural(a.pii_finding_count, "PII item", "PII items"), a.summary);
                b.row(EmptyState::padded_quiet(txt, cx))
            })
            .sub(format!("Remote MCP Bridge Leases ({})", Format::plural(leases.len(), "lease", "leases")), l_sub, l_ctrl, cx)
            .when_some(ui.remote_leases_error.as_ref().filter(|_| !self.is_any_break_ui_active(cx)), |b, e| {
                b.row(PostureBanner::new(NoticeTone::SecurityOrange, e.clone()).padded(cx))
            })
            .when_some(ui.one_time_lease.as_ref().filter(|x| !x.is_wiped()).and_then(|x| x.secret_snapshot(false).map(|t| (x, t))),
                |b, (x, tok)| b.row(self.one_time_lease_row(x, tok, cx)));
        if leases.is_empty() {
            return b.row(EmptyState::padded_quiet("No active Remote MCP leases.", cx));
        }
        let dis_r = !self.is_any_break_ui_active(cx) && (!can_mut || l_busy);
        for l in leases {
            let lid = l.id.clone();
            let suf = if remote_ok {
                format!("{} min left", l.remaining_minutes)
            } else {
                "Paused (requires Private cloud)".into()
            };
            let title = format!(
                "{} · {}…",
                Format::end_truncate(&l.label, 34),
                l.token_prefix.trim_end_matches('…')
            );
            let detail = format!(
                "{suf} · {}{} · {} · {} scrubbed",
                Format::plural(l.allowed_tools.len(), "allowed tool", "allowed tools"),
                format_lease_scope_note(&l),
                Format::plural(l.call_count as usize, "call", "calls"),
                Format::plural(l.secrets_redacted_count as usize, "secret", "secrets")
            );
            let act = (format!("revoke-lease-{lid}"), "Revoke", Btn::Danger, dis_r);
            b = b.view_action(
                title,
                detail,
                act,
                move |t, cx| t.revoke_remote_lease(lid.clone(), cx),
                cx,
            );
        }
        b
    }

    fn add_quick_connect(
        &self,
        mut b: FormPageBuilder,
        ui: &AppsUiState,
        tools: &[CodingToolUiRow],
        (stamp, can_mut): (AppsPostureStamp, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let cloud = self.service.cloud_routing_snapshot();
        let (route, r_lbl, w_busy) = (
            cloud.selected_route,
            cloud.route_label.clone(),
            ui.slot(Slot::Wire).busy,
        );
        let status = if stamp.offline {
            "Offline Session active — cloud routing disabled".to_owned()
        } else if cloud.enabled {
            let tr = Format::pick(
                cloud.token_tor,
                Format::pick(cloud.tor_available, "Tor", "Tor (starting)"),
                "Cloud Direct",
            );
            format!("On · {r_lbl} · {tr} · {}", cloud.allowance_label)
        } else {
            format!("Off · Local only (selected provider: {r_lbl})")
        };
        let master_sw = ui_sw(
            "qc-master-cloud-switch",
            "Toggle cloud routing for coding agents",
            (cloud.enabled, !can_mut || cloud.blocked),
            cx.listener(move |t, c: &bool, _, cx| t.toggle_cloud_master(*c, route, cx)),
        );
        let show_sw = !stamp.offline
            && stamp.effective_profile != SecurityProfile::PrivateCloud
            && !cloud.paranoid;
        let hdr_ctrl = UiSurface::row_wrap()
            .gap_2()
            .when(show_sw, |el| {
                el.child(Btn::view(
                    "qc-switch-cloud-mode-btn",
                    "Switch to Cloud Mode",
                    Btn::Ghost,
                    !can_mut,
                    |t, cx| {
                        let _ = t.service.handle_lifecycle_event(
                            LifecycleEvent::SecurityProfileChanged(SecurityProfile::PrivateCloud),
                        );
                        t.refresh_all_stores(cx);
                        t.sync_native_tray_state(cx);
                    },
                    cx,
                ))
            })
            .child(master_sw);
        let routes = if ui.quick_connect_show_all_providers {
            ALL_CLOUD_ROUTES
        } else {
            TRAY_CYCLE_CLOUD_ROUTES
        };
        let pills = UiSurface::row_wrap()
            .gap_1()
            .children(routes.iter().copied().map(|r| {
                Btn::view(
                    format!("qc-provider-{}", r.as_str()),
                    cloud_route_short_label(r),
                    kind_if(r == route),
                    !can_mut || stamp.offline,
                    move |t, cx| match t.service.cloud_routing_select_route(r) {
                        Ok(n) => t.finish_cloud_op(
                            NoticeTone::InfoBlue,
                            format!("Selected {} for coding agents.", n.route_label),
                            true,
                            cx,
                        ),
                        Err(e) => {
                            t.finish_cloud_op(NoticeTone::SecurityOrange, e.to_string(), true, cx)
                        }
                    },
                    cx,
                )
            }))
            .child(Btn::v_ghost(
                "qc-toggle-all-providers-btn",
                Format::pick(
                    ui.quick_connect_show_all_providers,
                    "Fewer",
                    "All 23 Providers…",
                ),
                |t, cx| {
                    t.update_apps_ui(cx, |st| {
                        st.quick_connect_show_all_providers = !st.quick_connect_show_all_providers
                    })
                },
                cx,
            ));
        let sub = CloudSubRoute::from_alias(route.as_str()).unwrap_or(CloudSubRoute::Boundless);
        let prov_lbl = Format::pick(
            route == DoorRoute::BoundlessKey,
            "API Key & 20% Off…",
            "Provider Settings…",
        );
        let next_tor = !cloud.token_tor;
        let allow_ctrl = UiSurface::row_wrap()
            .gap_1()
            .child(Btn::view(
                "qc-transport-toggle-btn",
                Format::pick(cloud.token_tor, "Mode: Tor", "Mode: Cloud Direct"),
                kind_if(cloud.token_tor),
                !can_mut || !cloud.can_toggle_tor,
                move |t, cx| {
                    if let Err(e) = t.service.cloud_routing_set_tor(next_tor) {
                        t.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx);
                    }
                    t.refresh_all_stores(cx);
                    t.sync_native_tray_state(cx);
                },
                cx,
            ))
            .children(CAP_PRESETS.iter().copied().map(|(c, l)| {
                Btn::view(
                    format!("qc-cap-{l}"),
                    l,
                    Btn::Ghost,
                    !can_mut,
                    move |t, cx| t.apply_cloud_allowance(c, false, cx),
                    cx,
                )
            }))
            .child(Btn::view(
                "qc-custom-cap-toggle-btn",
                "Custom…",
                kind_if(ui.quick_connect_custom_cap_open),
                !can_mut,
                |t, cx| {
                    t.update_apps_ui(cx, |st| {
                        st.quick_connect_custom_cap_open = !st.quick_connect_custom_cap_open
                    })
                },
                cx,
            ))
            .child(Btn::act(
                "qc-open-provider-settings-btn",
                prov_lbl,
                Btn::Ghost,
                cx.listener(move |t, _, w, cx| {
                    t.navigate_destination(CloakDestination::Cloud { sub }, w, cx);
                }),
            ));
        let prov_row = v_flex()
            .px_3()
            .py_2()
            .gap_1p5()
            .child(UiSurface::quiet(
                "Cloud provider (works across Boundless & every cloud rail in Cloak):",
                cx,
            ))
            .child(pills);
        let allow_sub = format!(
            "{} · Toggle Tor/Cloud or set per-app daily caps anytime.",
            cloud.allowance_label
        );
        b = b
            .sub(format!("Cloud Routing · {r_lbl}"), status, hdr_ctrl, cx)
            .when_some(spending::quick_connect_policy_banner(&cloud, cx), |b, n| {
                b.row(n)
            })
            .row(prov_row)
            .sub("Transport & Allowance", allow_sub, allow_ctrl, cx);
        if ui.quick_connect_custom_cap_open {
            let inp =
                window.use_keyed_state(("qc-custom-cap", stamp.service_generation), cx, |w, cx| {
                    InputCap::capped_input(w, cx, "e.g. 50.00", 32)
                });
            let cap_in = inp.clone();
            let btn = Btn::v_primary(
                "qc-custom-cap-apply-btn",
                "Apply Custom USD/day",
                !can_mut,
                move |t, cx| match parse_usd_micros_checked(&cap_in.read(cx).value()) {
                    Ok(m) => t.apply_cloud_allowance(Some(m), true, cx),
                    Err(e) => t.apps_note(NoticeTone::SecurityOrange, e, cx),
                },
                cx,
            );
            b = b.input_action(
                "Custom per-app daily cap (USD)",
                "Checked integer decimal parser (e.g. 50 or 125.50).",
                "qc-custom-cap-input",
                &inp,
                btn,
                cx,
            );
        }
        let mut unconn = Vec::new();
        for &(tid, name, hint) in PRIORITY_AGENTS {
            let row = tools.iter().find(|t| t.id == tid);
            let (det, wired, reg) = (
                row.is_some_and(|r| r.detected),
                row.is_some_and(|r| r.wired),
                row.and_then(|r| r.registration),
            );
            let compat = cloud_route_compatibility_for_app(tid, route);
            let alt = compat.suggested_alternatives.first().copied();
            let target = if compat.compatible {
                cloud_route_effective_for_tool(tid, route)
            } else {
                alt.unwrap_or(route)
            };
            let t_lbl = cloud_route_short_label(target);
            let matched = wired
                && compat.compatible
                && row.is_some_and(|r| {
                    !r.per_app_local_only && !r.per_app_paused && r.configured_route == Some(target)
                });
            if det && !wired && compat.compatible {
                unconn.push(tid);
            }
            let mut detail = row
                .filter(|r| r.detected)
                .map(|r| Format::middle_truncate(&r.path, 42))
                .unwrap_or_else(|| hint.to_owned());
            if let Some(reason) = compat.reason.as_deref() {
                detail.push_str(&format!(" · {reason}"));
            }
            if let Some(cap) = row.and_then(|r| r.daily_limit_micro_usd) {
                detail.push_str(&format!(" · {}/day cap", format_micro_usd(cap)));
            }
            let (pl, pt) = match (compat.compatible, matched, wired, det) {
                (false, ..) => ("Incompatible", NoticeTone::SecurityOrange),
                (true, true, ..) => (t_lbl, NoticeTone::LiveGreen),
                (true, _, true, _) => ("Wired", NoticeTone::InfoBlue),
                (true, _, _, true) => ("Detected", NoticeTone::Neutral),
                _ => ("Not installed", NoticeTone::Neutral),
            };
            let act: AnyElement = if matched {
                StatusPill::label("Connected", NoticeTone::LiveGreen, cx).into_any_element()
            } else {
                let (id, lbl, k, ch, chosen_route) = if wired {
                    (
                        format!("qc-switch-{tid}"),
                        format!("Use {t_lbl}"),
                        if compat.compatible {
                            Btn::Primary
                        } else {
                            Btn::Ghost
                        },
                        ToolChange::SwitchRoute { route: target },
                        target,
                    )
                } else {
                    let l = if !compat.compatible {
                        format!("Connect via {t_lbl}")
                    } else {
                        Format::pick(
                            ui.wire_tool == Some(tid),
                            "Connecting…",
                            Format::pick(det, "Connect", "Wire Config"),
                        )
                        .into()
                    };
                    (
                        format!("qc-connect-{tid}"),
                        l,
                        kind_if(det && compat.compatible),
                        ToolChange::WireCloud {
                            route: target,
                            daily_cap: None,
                        },
                        target,
                    )
                };
                Btn::view(
                    id,
                    lbl,
                    k,
                    !can_mut || w_busy || cloud.blocked || (!compat.compatible && alt.is_none()),
                    move |t, cx| {
                        if let Err(e) = t
                            .service
                            .cloud_routing_set_enabled(true, Some(chosen_route))
                        {
                            t.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx);
                        }
                        t.dispatch_tool_change(tid, ch.clone(), reg, cx);
                    },
                    cx,
                )
                .into_any_element()
            };
            b = b.sub(
                name,
                detail,
                Btn::pair(StatusPill::label(pl, pt, cx), act).gap_2(),
                cx,
            );
        }
        if !unconn.is_empty() {
            let act = (
                "qc-connect-all-btn",
                format!("Connect All {} Detected to {r_lbl}", unconn.len()),
                Btn::Primary,
                !can_mut || w_busy || cloud.blocked,
            );
            b = b.view_action("One-click batch setup",
                "Wires all detected coding agents with reversible backups and pins them to the menu bar.", act,
                move |t, cx| {
                    let ids = unconn.clone();
                    t.run_wire_op("connecting detected coding agents", None, true,
                        move |s, g, p, port| execute_batch_cloud_connect(&s, g, ids, route, &p, port), cx);
                }, cx);
        }
        b
    }

    fn wirer_rows(
        &self,
        ui: &AppsUiState,
        tools: &[CodingToolUiRow],
        can_mut: bool,
        paused: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mode = self.break_ui_mode(cx);
        let vis = match mode {
            BreakUiMode::Empty => &[][..],
            BreakUiMode::One => &tools[..tools.len().min(1)],
            _ => tools,
        };
        let (worst, w_busy) = (mode == BreakUiMode::WorstCase, ui.slot(Slot::Wire).busy);
        vis.iter()
            .enumerate()
            .map(|(i, tool)| {
                let (tid, reg) = (tool.id, tool.registration);
                let (dis_w, exp) = (
                    !can_mut || w_busy || tool.wsl,
                    ui.expanded_tool_preflight == Some(tid),
                );
                let w_lbl = Format::pick(
                    ui.wire_tool == Some(tid),
                    "Working…",
                    Format::pick(tool.wired, "Unwire", "Wire"),
                );
                let changes = [
                    ("wire", w_lbl, ToolChange::Wire(!tool.wired, None)),
                    (
                        "mcp-wire",
                        Format::pick(tool.context_mcp_wired, "MCP On", "MCP Off"),
                        ToolChange::ContextMcp(!tool.context_mcp_wired),
                    ),
                    (
                        "rule-local",
                        Format::pick(tool.per_app_local_only, "Use Global Rule", "Local Only"),
                        ToolChange::Rule(AppRuleEdit::LocalOnly(!tool.per_app_local_only)),
                    ),
                    (
                        "rule-pause",
                        Format::pick(tool.per_app_paused, "Resume", "Pause"),
                        ToolChange::Rule(AppRuleEdit::Pause(!tool.per_app_paused)),
                    ),
                ];
                let ctrl = UiSurface::row_wrap()
                    .gap_1()
                    .children(changes.into_iter().map(|(pfx, lbl, ch)| {
                        let needs =
                            matches!(ch, ToolChange::Rule(_)) && (reg.is_none() || tool.removed);
                        let pg = paused && matches!(ch, ToolChange::Rule(AppRuleEdit::Pause(_)));
                        Btn::view(
                            format!("{pfx}-btn-{tid}"),
                            lbl,
                            Btn::Ghost,
                            dis_w || needs || pg,
                            move |t, cx| t.dispatch_tool_change(tid, ch.clone(), reg, cx),
                            cx,
                        )
                        .when(pg, |b| {
                            b.tooltip("Resume Connected Apps above before changing per-app pause.")
                        })
                    }))
                    .when(tool.unsaved, |r| {
                        r.child(Btn::v_primary(
                            format!("app-save-retry-{tid}"),
                            "Retry",
                            dis_w,
                            move |t, cx| {
                                t.dispatch_tool_change(
                                    tid,
                                    ToolChange::Rule(AppRuleEdit::Retry),
                                    reg,
                                    cx,
                                )
                            },
                            cx,
                        ))
                    })
                    .child(Btn::v_ghost(
                        format!("tool-preflight-btn-{tid}"),
                        Format::pick(exp, "Hide Diff", "Diff"),
                        move |t, cx| {
                            t.update_apps_ui(cx, |st| {
                                st.expanded_tool_preflight =
                                    (st.expanded_tool_preflight != Some(tid)).then_some(tid)
                            })
                        },
                        cx,
                    ));
                v_flex()
                    .child(Row::sub(
                        format!("{}{}", tool.name, Format::pick(tool.wired, " · Wired", "")),
                        tool.subtitle(worst && i == 0),
                        ctrl,
                        cx,
                    ))
                    .when(exp, |el| {
                        let s = if tool.preflight_summary.is_empty() {
                            "Click Scan PATH (Read-Only) to inspect target config paths.".to_owned()
                        } else {
                            tool.preflight_summary.clone()
                        };
                        el.child(div().px_3().pb_2().child(UiSurface::quiet(s, cx)))
                    })
                    .into_any_element()
            })
            .collect()
    }

    fn add_firewall(
        &self,
        b: FormPageBuilder,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        can_mut: bool,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let (dl_ok, sz, n_busy, inst) = (
            stamp.private_cloud_online(),
            ui.neural_size_label(),
            ui.slot(Slot::NeuralPii).busy,
            ui.neural.is_installed_on_disk,
        );
        let ver = if ui.neural.model_version.is_empty() {
            String::new()
        } else {
            format!(" · v{}", ui.neural.model_version)
        };
        let n_btn = if n_busy && ui.neural_pii_abort.is_some() {
            Btn::view(
                "neural-pii-cancel-btn",
                "Cancel",
                Btn::Danger,
                false,
                |t, cx| {
                    t.update_apps_ui(cx, |st| {
                        if st.cancel_neural_pii_download() {
                            st.set_notice(NoticeTone::InfoBlue, "Cancelled Neural PII download.");
                        }
                    });
                },
                cx,
            )
        } else {
            let lbl = if inst {
                Format::pick(n_busy, "Removing…", "Remove Model").to_owned()
            } else {
                format!("Download {sz}")
            };
            Btn::view(
                "neural-pii-install-btn",
                lbl,
                Btn::Ghost,
                !can_mut || n_busy || (!inst && !dl_ok),
                move |t, cx| {
                    if inst {
                        t.run_apps_op(
                            Slot::NeuralPii,
                            PostureRequirement::UnlockedLocal,
                            "removing the Neural PII model",
                            |d, s, _, _| remove_neural_pii_blocking(d, s),
                            AppsUiState::apply_neural_remove_result,
                            cx,
                        );
                    } else {
                        t.trigger_neural_pii_download(cx);
                    }
                },
                cx,
            )
        };
        let fw_dis = !can_mut || ui.slot(Slot::Firewall).busy;
        let n_sw = ui_sw(
            "neural-pii-enable-switch",
            "Enable Neural PII",
            (ui.policy.neural_pii_enabled, fw_dis || !inst || n_busy),
            cx.listener(|t, c: &bool, _, cx| t.trigger_firewall_patch((None, None, Some(*c)), cx)),
        );
        let n_title = format!(
            "On-device Neural PII detector (NewmeanPII{ver} · {} categories)",
            TRACKED_LABELS.len()
        );
        b.view_switch("Automatic secret blocking",
                "Blocks API keys, private keys, and credentials before requests leave this computer (saved to door-gateway-policy.json).",
                ("fw-block-secrets-switch", ui.policy.block_secrets, fw_dis),
                |t, v, cx| t.trigger_firewall_patch((Some(v), None, None), cx), cx)
            .view_switch(
                "Rewrite & rehydrate personal details",
                concat!(
                    "Replaces emails, paths, wallet addresses, and Private words outbound; ",
                    "rehydrates locally in replies (never in tool arguments)."
                ),
                ("fw-mask-entities-switch", ui.policy.mask_entities, fw_dis),
                |t, v, cx| t.trigger_firewall_patch((None, Some(v), None), cx),
                cx,
            )
            .sub(n_title, ui.neural_pii_subtitle(stamp), Btn::pair(n_btn, n_sw), cx)
            .view_action("Interactive Secret Firewall Self-Test",
                "Runs live in memory with 0 bytes sent to verify secret blocking + PII round-trip.",
                ("apps-firewall-demo-run", "Run 0-Network Demo", Btn::Primary, false),
                |t, cx| t.update_apps_ui(cx, |st| st.firewall_demo = Some(run_secret_firewall_demo())), cx)
            .when_some(ui.firewall_demo.clone(), |b, d| {
                let lines = [
                    format!("Blocked kinds: {} · Bytes sent: {}", d.detected_secret_kinds.join(", "), d.bytes_sent),
                    format!("Masked outbound: {}", Format::end_truncate(&d.masked_pii_output, 110)),
                    format!("Restored locally (exact={}): {}", d.pii_roundtrip_exact, Format::end_truncate(&d.restored_pii_output, 110)),
                ];
                b.row(v_flex().id("apps-firewall-demo-result").px_3().py_2().gap_1()
                    .child(UiSurface::heading_xs(d.summary))
                    .children(lines.into_iter().map(|l| UiSurface::quiet(l, cx))))
            })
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
