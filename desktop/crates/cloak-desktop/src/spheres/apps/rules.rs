//! Connected Apps -> Apps & Rules sub-tab: Cloak Incognito, Quick Connect, coding agent
//! setup, per-app spending caps, Hermes migration and remote MCP leases,
//! Secret Firewall, and Neural PII.

mod coding_agents;
mod delegation;
mod firewall;
mod local_apps;
mod providers;
mod spending;

use super::break_ui::preview_remote_leases;
use super::state::{
    AppsPostureStamp, AppsUiState, CancelHandle, CodingToolUiRow, KeyTarget, LeaseResult,
    OneTimeLeaseBanner, Slot, ToolChange, add_mcp_to_agents, check_remote_mcp_store_safe,
    download_neural_pii, execute_batch_cloud_connect, execute_tool_change, format_lease_scope_note,
    inspect_neural_pii_readonly, load_remote_leases_readonly, patch_gateway_firewall,
    remove_neural_pii_blocking, stamp_from_session, store_notice, unscanned_tools,
};
use crate::integration_shell::{
    PostureRequirement, spawn_await_apply, spawn_bg_apply, spawn_bg_guarded,
};
use crate::spheres::settings::SettingsAnchor;
use crate::workspace::WorkspaceWindow;
use cloak_core::hermes::{HermesWireOptions, audit_hermes_profile_for_cloud};
use cloak_core::neural_pii::TRACKED_LABELS;
use cloak_core::remote_mcp::{
    RemoteMcpLeaseOptions, RemoteMcpLeaseSummary, create_remote_mcp_lease, revoke_remote_mcp_lease,
};
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::spend_guard::format_micro_usd;
use cloak_core::storage;
use cloak_desktop_service::domains::boundless_sessions::{
    CloudAgentRoutingSnapshot, cloud_route_compatibility_for_app,
};
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_desktop_service::domains::door_gateway::connected_apps::{AppRuleEdit, FileAppState};
use cloak_desktop_service::{
    ALL_CLOUD_ROUTES, DesktopService, LifecycleEvent, TRAY_CYCLE_CLOUD_ROUTES,
    cloud_route_effective_for_tool, cloud_route_short_label, parse_usd_micros_checked,
};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, CopySecretButton, EmptyState, FormPageBuilder, Format, InputCap,
    LucideIcon, NoticeTone, PageHeader, PostureBanner, Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::component::{
    Disableable as _, scroll::ScrollableElement as _, switch::Switch, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;
use uuid::Uuid;

const LEASE_TTL: &[(u32, &str)] = &[(15, "15m"), (60, "1h"), (240, "4h"), (480, "8h")];
const CAP_PRESETS: &[u32] = &[1, 5, 10, 25];

fn transport_label(cloud: &CloudAgentRoutingSnapshot) -> &'static str {
    match (cloud.token_tor, cloud.enabled, cloud.tor_available) {
        (true, false, _) if cloud.selected_route == DoorRoute::Zkapi => "Tor required",
        (true, false, _) => "Tor saved",
        (true, true, false) => "Tor unavailable",
        (true, true, true) => "Tor",
        (false, false, _) => "Direct HTTPS selected",
        (false, true, _) => "Direct HTTPS",
    }
}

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

fn ui_sw(
    id: &'static str,
    a11y: &'static str,
    (on, dis): (bool, bool),
    f: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Switch {
    Switch::new(id)
        .accessibility_id(id)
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
                if slot == Slot::Firewall && cur {
                    t.sync_native_tray_state(cx);
                }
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
            ToolChange::Subagents(_) => "changing subagent settings",
        };
        let file_change = !matches!(ch, ToolChange::Rule(_) | ToolChange::SwitchRoute { .. });
        let revision = self.apps_ui(cx).and_then(|ui| {
            ui.scan_snap
                .tools
                .iter()
                .find(|t| t.id == tid)?
                .config_revision
        });
        let work = move |s, g, p: String, port| {
            if file_change {
                revision
                    .ok_or("Scan the tool before changing its configuration.")?
                    .check(tid, &p)?;
            }
            execute_tool_change(&s, g, tid, ch, reg, &p, port)
        };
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

    pub(crate) fn trigger_firewall_patch(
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
        let (dir, svc, (tx, rx)) = (
            self.service.data_dir(),
            self.service.clone(),
            smol::channel::bounded(1),
        );
        let abort = self
            .service
            .runtime_bridge()
            .spawn(async move {
                let r = download_neural_pii(&svc).await;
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
        ok_tone: NoticeTone,
        res: Result<String, impl std::fmt::Display>,
        all: bool,
        cx: &mut Context<Self>,
    ) {
        let (tone, msg) = match res {
            Ok(msg) => (ok_tone, msg),
            Err(e) => (NoticeTone::SecurityOrange, e.to_string()),
        };
        self.apps_note(tone, msg, cx);
        if all {
            self.refresh_all_stores(cx);
        }
        self.refresh_apps_disk_state(false, cx);
        self.sync_native_tray_state(cx);
    }

    pub(crate) fn review_daily_cap(
        &mut self,
        amount: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dest = CloakDestination::Apps {
            sub: cloak_platform::chrome::AppsSubRoute::AppsAndRules,
        };
        if self.navigate_destination(dest, window, cx) {
            self.update_apps_ui(cx, |st| {
                st.quick_connect_custom_cap_open = true;
                st.quick_connect_cap_draft = amount;
            });
        }
    }

    fn apply_cloud_allowance(&self, cap: Option<u64>, cx: &mut Context<Self>) {
        let Some((stmp, _, _)) = self.guard_apps_mutation(
            PostureRequirement::UnlockedLocal,
            "updating per-app daily caps",
            cx,
        ) else {
            return;
        };
        let Some(seq) = self.apps_ui_mut(cx).slot_mut(Slot::Wire).try_start() else {
            return;
        };
        let (svc, gen_id) = (self.service.clone(), stmp.service_generation);
        cx.notify();
        spawn_bg_apply(
            cx,
            move || svc.cloud_routing_apply_allowance(gen_id, cap),
            move |t, res, cx| {
                let cur = t.apps_session_current(gen_id, cx) && !t.is_any_break_ui_active(cx);
                let mut refresh = false;
                t.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::Wire).finish(seq) || !cur {
                        return;
                    }
                    match res {
                        Ok(out) => {
                            refresh = out.updated > 0;
                            st.quick_connect_custom_cap_open = out.eligible == 0;
                            let (tone, msg) = if out.eligible == 0 {
                                (
                                    NoticeTone::InfoBlue,
                                    "No active cloud apps to update.".into(),
                                )
                            } else if !refresh {
                                (
                                    NoticeTone::InfoBlue,
                                    "All active cloud apps already match.".into(),
                                )
                            } else {
                                let apps = Format::plural(out.updated, "app", "apps");
                                let action = cap.map_or_else(
                                    || format!("Removed the daily cap for {apps}."),
                                    |m| format!("Set {}/day for {apps}.", format_micro_usd(m)),
                                );
                                (NoticeTone::LiveGreen, action)
                            };
                            st.set_notice(tone, msg);
                        }
                        Err(err) => {
                            refresh = true;
                            st.set_notice(NoticeTone::SecurityOrange, err.to_string());
                        }
                    }
                });
                if cur && refresh {
                    t.refresh_all_stores(cx);
                    t.trigger_tool_scan_async(false, cx);
                }
                t.sync_native_tray_state(cx);
            },
        );
    }

    fn toggle_cloud_master(&mut self, on: bool, route: DoorRoute, cx: &mut Context<Self>) {
        let res = self
            .service
            .cloud_routing_set_enabled(on, Some(route))
            .map(|n| {
                if n.enabled {
                    format!("{} · {}", n.route_label, transport_label(&n))
                } else {
                    "Cloud routing off.".into()
                }
            });
        self.finish_cloud_op(NoticeTone::LiveGreen, res, true, cx);
    }

    pub(crate) fn set_app_requests(&mut self, on: bool, cx: &mut Context<Self>) {
        if self
            .guard_apps_mutation(
                PostureRequirement::UnlockedLocal,
                "changing app requests",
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

    fn dismiss_one_time_lease(&self, cx: &mut Context<Self>) {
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
        door: &DoorGatewaySnapshot,
        (stamp, apps_paused, port): (AppsPostureStamp, bool, u16),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mode = self.break_ui_mode(cx);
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
            tools
                .iter()
                .filter(|t| t.wired || t.context_mcp_wired)
                .count()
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
            Format::pick(ui.tools_scanned, "Rescan", "Find Apps"),
        );
        let hero_sw = ui_sw(
            "apps-incognito-hero-switch",
            "Allow connected apps",
            (on, !can_mut),
            cx.listener(|t, c: &bool, _, cx| t.set_app_requests(*c, cx)),
        );
        let mut hero_sub = format!(
            "{} · localhost:{port}",
            self.session.read(cx).door_status_label(paused, door)
        );
        if wired_n > 0 {
            hero_sub += &format!(
                " · {} configured",
                Format::plural(wired_n, "coding tool", "coding tools")
            );
        }
        let registrations = if can_mut {
            self.service.connected_app_snapshot()
        } else {
            Default::default()
        };
        let can_add = can_mut
            && door.running
            && on
            && registrations.1.is_none()
            && !self.service.has_external_readonly_host();
        let add = Btn::symbol(
            "apps-local-add",
            Format::pick(
                ui.add_local_app_open,
                "Close local app setup",
                "Add local app",
            ),
            if ui.add_local_app_open {
                LucideIcon::X
            } else {
                LucideIcon::Plus
            },
            cx.listener(|t, _, _, cx| {
                t.update_apps_ui(cx, |s| s.add_local_app_open = !s.add_local_app_open)
            }),
        )
        .aria_expanded(ui.add_local_app_open)
        .disabled(!can_add || ui.slot(Slot::Lease).busy || ui.one_time_lease.is_some());
        let scan_btn = if !ui.tools_scanned || scan_busy {
            Btn::view(
                "apps-scan-tools-btn",
                scan_lbl,
                Btn::Ghost,
                scan_busy,
                |t, cx| t.trigger_tool_scan_async(true, cx),
                cx,
            )
        } else {
            Btn::symbol(
                "apps-scan-tools-btn",
                "Rescan coding agents",
                LucideIcon::RefreshCw,
                cx.listener(|t, _, _, cx| t.trigger_tool_scan_async(true, cx)),
            )
        };
        let wirer_hdr = PageHeader::new("Coding Agents")
            .compact()
            .right(scan_btn)
            .render(cx);
        let cloud = self.service.cloud_routing_snapshot();
        let share_card = self.render_connected_apps_share_card(cx).into_any_element();
        let backup = ledger_backup_row(self.service.clone(), can_mut, App::reveal_path, cx);
        let boundless = if can_mut {
            self.render_boundless_task_session_rows(
                "apps-stop-boundless-session",
                "Active 1-hour Base budget",
                "remaining",
                32,
                cx,
            )
        } else {
            Vec::new()
        };
        let (unconn, agent_rows) =
            self.coding_agent_rows(ui, tools, &cloud, (can_mut, paused, door), window, cx);
        let batch_route = cloud.selected_route;
        let batch_lbl = cloud.route_label.clone();
        let batch_dis = !can_mut || ui.slot(Slot::Wire).busy;
        let available: Vec<_> = tools.iter().filter(|t| t.can_add_mcp()).collect();
        let mut page = FormPageBuilder::new("apps-rules-scroll")
            .gap(12.)
            .bare_section("apps-incognito-hero", cx)
            .sub("Connected Apps", hero_sub, Btn::pair(add, hero_sw), cx)
            .when(
                normal && ui.tools_scanned && !stamp.locked && !available.is_empty(),
                |b| {
                    let names = available
                        .iter()
                        .map(|t| t.name)
                        .collect::<Vec<_>>()
                        .join(", ");
                    let selected: Vec<_> = available
                        .iter()
                        .filter_map(|t| Some((t.id, t.config_revision?)))
                        .collect();
                    let label = if selected.len() == 1 {
                        "Add MCP".to_owned()
                    } else {
                        format!("Add to all {}", selected.len())
                    };
                    let disabled = !can_add
                        || door.suspended
                        || door.offline_session_enforced
                        || scan_busy
                        || ui.slot(Slot::Wire).busy
                        || ui.scan_snap.apps_error.is_some();
                    b.view_action(
                        "Add Cloak tools · MCP",
                        if paused {
                            "Resume Connected Apps to add tools.".into()
                        } else if door.offline_session_enforced {
                            "Unavailable during an offline session.".into()
                        } else {
                            names
                        },
                        ("apps-add-agent-tools", label, Btn::Primary, disabled),
                        move |t, cx| {
                            let selected = selected.clone();
                            t.run_wire_op(
                                "adding Cloak tools",
                                None,
                                true,
                                move |svc, g, p, port| {
                                    add_mcp_to_agents(&svc, g, selected, &p, port)
                                },
                                cx,
                            );
                        },
                        cx,
                    )
                },
            )
            .when(normal && !stamp.locked, |b| {
                let rows = if ui.tools_scanned && registrations.1.is_none() {
                    registrations.0.as_slice()
                } else {
                    &[]
                };
                self.add_local_setup(b, ui, rows, can_add, window, cx)
            })
            .when(door.pause_save_pending, |b| {
                let act = ("apps-pause-retry", "Retry", Btn::Primary, !can_mut);
                b.view_action(
                    "Paused · Not saved",
                    "Restarting Cloak may restore access.",
                    act,
                    |t, cx| {
                        if let Err(e) = t.service.retry_door_pause_save() {
                            t.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx);
                        }
                        t.refresh_all_stores(cx);
                    },
                    cx,
                )
            })
            .when(normal && !stamp.locked && !door.running && on, |b| {
                b.when_some(door.last_error.as_deref(), |b, e| {
                    b.row(
                        PostureBanner::new(
                            NoticeTone::SecurityOrange,
                            "Couldn’t start Connected Apps",
                        )
                        .body(e.to_owned())
                        .action(Btn::pair(
                            Btn::view(
                                "apps-retry-server", "Retry", Btn::Secondary,
                                self.service.has_external_readonly_host() || door.suspended || !door.enabled,
                                |t, cx| t.apply_door_config_from_ui(
                                    cloak_desktop_service::domains::door_gateway::DoorGatewayConfig {
                                        restart: true,
                                        ..Default::default()
                                    }, None, cx
                                ),
                                cx,
                            ),
                            Btn::v_win_act("apps-change-port", "Change port…", Btn::Ghost,
                                |t, w, cx| { t.open_settings_at(SettingsAnchor::Server, w, cx); }, cx),
                        ))
                        .padded(cx),
                    )
                })
            })
            .bare_section("apps-quick-connect-cloud-card", cx);
        page = self
            .add_quick_connect(page, ui, &cloud, (stamp, can_mut), window, cx)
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
            .when(
                cloud.enabled && !cloud.blocked && door.running && !unconn.is_empty(),
                |b| {
                    let act = (
                        "qc-connect-all-btn",
                        format!("Connect to {batch_lbl}"),
                        Btn::Primary,
                        batch_dis,
                    );
                    b.view_action(
                        Format::plural(unconn.len(), "compatible app", "compatible apps"),
                        "Cloak backs up each configuration before connecting.",
                        act,
                        move |t, cx| {
                            let ids = unconn.clone();
                            t.run_wire_op(
                                "connecting detected coding agents",
                                None,
                                true,
                                move |s, g, p, port| {
                                    execute_batch_cloud_connect(&s, g, ids, batch_route, &p, port)
                                },
                                cx,
                            );
                        },
                        cx,
                    )
                },
            )
            .rows(agent_rows);
        page = self
            .add_per_app_spending(
                page,
                ui,
                registrations,
                (stamp, can_mut, door.paused),
                window,
                cx,
            )
            .standalone(backup, cx)
            .standalone(share_card, cx)
            .section_sub(
                "apps-hermes-10x-card",
                "Hermes Agent · Migration & Remote MCP",
                "Comment-preserving config.yaml wiring, $0 local auxiliary split, and bounded persistent remote leases.",
                cx,
            );
        page = self
            .add_hermes(
                page,
                ui,
                (stamp, paused, port, mode == BreakUiMode::WorstCase, can_mut),
                leases,
                cx,
            )
            .when_some(
                store_notice(&ui.firewall_policy_error, normal, cx),
                |b, n| b.standalone(n, cx),
            )
            .section_sub(
                "apps-firewall-neural-group",
                "Secret Firewall & Neural PII",
                "Choose what to block or mask before a connected app sends a request.",
                cx,
            );
        let scroll = window.use_keyed_state("apps-rules-viewport", cx, |_, _| ScrollHandle::new());
        self.add_firewall(page, ui, door, (stamp, can_mut), window, cx)
            .finish_scroll(cx)
            .track_scroll(scroll.read(cx))
            .vertical_scrollbar(scroll.read(cx))
    }

    fn one_time_lease_row(&self, b: &OneTimeLeaseBanner, cx: &mut Context<Self>) -> AnyElement {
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
                    if let Some(KeyTarget::Local { copy_note, .. }) = t
                        .apps_ui_mut(cx)
                        .one_time_lease
                        .as_mut()
                        .map(|lease| &mut lease.target)
                    {
                        *copy_note = if json {
                            "MCP settings copied. Clipboard clears in 30s or on Done."
                        } else {
                            "API key copied. Clipboard clears in 30s or on Done."
                        };
                        cx.notify();
                    } else {
                        t.apps_note(
                            NoticeTone::InfoBlue,
                            format!("Copied {what}. Clipboard clears in 30s or on Done."),
                            cx,
                        );
                    }
                }
            })
        };
        let c_tok = CopySecretButton::ephemeral(
            "rmcp-copy-token-btn",
            Format::pick(
                matches!(b.target, KeyTarget::Local { .. }),
                "Copy API Key",
                "Copy Token",
            ),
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
            "Done",
            Btn::Ghost,
            false,
            |t, cx| t.dismiss_one_time_lease(cx),
            cx,
        );
        let bar = ActionBar::new("rmcp-one-time-actions")
            .primary(c_tok)
            .secondary(c_json)
            .danger(dismiss)
            .render(cx);
        let (head, body) = match &b.target {
            KeyTarget::Local { copy_note, .. } => {
                (format!("{} · Local only", b.label), (*copy_note).to_owned())
            }
            KeyTarget::Remote {
                expires_at, tunnel, ..
            } => (
                format!("One-time token for {}", b.label),
                format!(
                    "{} · Expires: {expires_at} · Tunnel: {}",
                    b.secret_snapshot(false).unwrap_or_default(),
                    Format::end_truncate(tunnel, 84)
                ),
            ),
        };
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
            l_dis || ui.one_time_lease.is_some(),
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
            .when_some(ui.one_time_lease.as_ref().filter(|x| matches!(x.target, KeyTarget::Remote { .. }) && !x.is_wiped()),
                |b, x| b.row(self.one_time_lease_row(x, cx)));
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
        cloud: &CloudAgentRoutingSnapshot,
        (stamp, can_mut): (AppsPostureStamp, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        let settings = if cloud.offline {
            SettingsAnchor::OfflineSession
        } else {
            SettingsAnchor::Connections
        };
        let connection_settings = Btn::v_win(
            "qc-switch-cloud-mode-btn",
            "Connection Settings…",
            Btn::Ghost,
            !can_mut,
            move |t, w, cx| {
                t.open_settings_at(settings, w, cx);
            },
            cx,
        );
        if cloud.security_profile == SecurityProfile::LocalOnly {
            let status = Format::pick(cloud.offline, "Off · Offline Session", "Off · Local only");
            return b.sub("Cloud Inference Routing", status, connection_settings, cx);
        }
        let route = cloud.selected_route;
        let transport = transport_label(cloud);
        let status = if cloud.security_profile.route_refusal(route).is_some() {
            "Unavailable in this mode"
        } else if cloud.blocked {
            "Apps paused"
        } else if cloud.enabled {
            "On"
        } else {
            "Off"
        };
        let master_sw = ui_sw(
            "qc-master-cloud-switch",
            "Toggle Cloud Inference Routing for coding agents",
            (cloud.enabled, !can_mut || cloud.blocked),
            cx.listener(move |t, c: &bool, _, cx| t.toggle_cloud_master(*c, route, cx)),
        );
        let hdr_ctrl = UiSurface::row_wrap()
            .gap_2()
            .when(
                cloud.security_profile != SecurityProfile::PrivateCloud && !cloud.paranoid,
                |el| el.child(connection_settings),
            )
            .child(master_sw);
        let prov_row = self.quick_provider_gallery(ui, route, stamp, can_mut, window, cx);
        let apps = cloud.routed_agent_count;
        let allow_dis = apps == 0
            || !can_mut
            || ui.slot(Slot::Wire).busy
            || self.service.has_external_readonly_host();
        let next_tor = !cloud.token_tor;
        let inp =
            window.use_keyed_state(("qc-custom-cap", stamp.service_generation), cx, |w, cx| {
                InputCap::capped_input(w, cx, "e.g. 50.00", 32)
            });
        if let Some(amount) = self.apps_ui_mut(cx).quick_connect_cap_draft.take() {
            inp.update(cx, |i, cx| i.set_value(amount.to_string(), window, cx));
        }
        let transport_ctrl = UiSurface::row_wrap()
            .gap_1()
            .when(cloud.can_toggle_tor, |row| {
                row.child(
                    Btn::view(
                        "qc-transport-toggle-btn",
                        Format::pick(next_tor, "Use Tor", "Use Direct HTTPS"),
                        Btn::Ghost,
                        !can_mut,
                        move |t, cx| {
                            if let Err(e) = t.service.cloud_routing_set_tor(next_tor) {
                                t.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx);
                            }
                            t.refresh_all_stores(cx);
                            t.sync_native_tray_state(cx);
                        },
                        cx,
                    )
                    .when(!next_tor, |b| {
                        b.tooltip("Shares your network address with the provider")
                    }),
                )
            });
        let allow_ctrl = UiSurface::row_wrap()
            .gap_1()
            .children(CAP_PRESETS.iter().copied().map(|amount| {
                let field = inp.clone();
                Btn::v_win(
                    format!("qc-cap-{amount}"),
                    format!("${amount}"),
                    Btn::Ghost,
                    allow_dis,
                    move |t, w, cx| {
                        field.update(cx, |i, cx| i.set_value(amount.to_string(), w, cx));
                        t.update_apps_ui(cx, |st| st.quick_connect_custom_cap_open = true);
                    },
                    cx,
                )
            }))
            .child(
                Btn::v_toggle(
                    "qc-custom-cap-toggle-btn",
                    "Custom…",
                    ui.quick_connect_custom_cap_open,
                    |t, cx| {
                        t.update_apps_ui(cx, |st| {
                            st.quick_connect_custom_cap_open = !st.quick_connect_custom_cap_open
                        })
                    },
                    cx,
                )
                .disabled(allow_dis),
            );
        let link = format!("{transport} · {}", cloud.allowance_label);
        let cap_summary = if apps == 0 {
            cloud.daily_cap_label.clone()
        } else {
            format!(
                "{} · Applies to {}",
                cloud.daily_cap_label,
                Format::plural(apps, "active cloud app", "active cloud apps")
            )
        };
        b = b
            .sub("Cloud Inference Routing", status, hdr_ctrl, cx)
            .when_some(spending::quick_connect_policy_banner(cloud, cx), |b, n| {
                b.row(n)
            })
            .row(prov_row)
            .sub("Connection & spending", link, transport_ctrl, cx)
            .sub("Daily cap per app", cap_summary, allow_ctrl, cx);
        if ui.quick_connect_custom_cap_open {
            let cap_in = inp.clone();
            let btn = Btn::v_primary(
                "qc-custom-cap-apply-btn",
                "Apply to all",
                allow_dis,
                move |t, cx| match parse_usd_micros_checked(&cap_in.read(cx).value()) {
                    Ok(m) => t.apply_cloud_allowance(Some(m), cx),
                    Err(e) => t.apps_note(NoticeTone::SecurityOrange, e, cx),
                },
                cx,
            );
            b = b.input_action(
                "Daily cap per app (USD)",
                "Applies to all active cloud apps. Paused and local apps keep their limits.",
                "qc-custom-cap-input",
                &inp,
                UiSurface::row_wrap()
                    .gap_1()
                    .child(Btn::view(
                        "qc-clear-caps",
                        "Remove daily caps",
                        Btn::Ghost,
                        allow_dis,
                        |t, cx| t.apply_cloud_allowance(None, cx),
                        cx,
                    ))
                    .child(btn),
                cx,
            );
        }
        b
    }

    fn add_firewall(
        &self,
        b: FormPageBuilder,
        ui: &AppsUiState,
        door: &DoorGatewaySnapshot,
        (stamp, can_mut): (AppsPostureStamp, bool),
        window: &mut Window,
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
        let b = b
            .view_switch(
                "Automatic secret blocking",
                "Stop requests when Cloak detects a key or other credential.",
                ("fw-block-secrets-switch", ui.policy.block_secrets, fw_dis),
                |t, v, cx| t.trigger_firewall_patch((Some(v), None, None), cx),
                cx,
            )
            .view_switch(
                "Mask personal details",
                "Hide email addresses, paths and wallet addresses. Restore them in replies only, never in tool arguments.",
                ("fw-mask-entities-switch", ui.policy.mask_entities, fw_dis),
                |t, v, cx| t.trigger_firewall_patch((None, Some(v), None), cx),
                cx,
            )
            .sub(n_title, ui.neural_pii_subtitle(stamp), Btn::pair(n_btn, n_sw), cx);
        self.add_firewall_preview(b, ui, door, (stamp, can_mut), window, cx)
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
