//! Entry point for the Cloak GPUI Kit (`~1.1`, locked `1.1.0`, GPUI Fast `0.1.24`) desktop shell.
//!
//! - Normal launch uses the stable OS user data directory (`cloak_core::storage::default_data_dir`)
//!   so `SingleInstanceLock` genuinely arbitrates single-instance ownership across launches.
//! - `--fixture-pilot` stays strictly isolated inside a temp directory (or explicit `--db-dir`).
//! - Second-instance activation handoff checks errors and exits non-zero on failure.
//! - `--perf-bench-json` separates pre-draw `inputAcceptedMs` from `postDrawPresentMs` (`null`
//!   when unmeasured) and yields real frames between transitions in the 20-cycle stability loop.

extern crate gpui_kit as gpui;

use cloak_core::sidecar_integrity::{
    locate_bundled_manifest, resolve_sidecar_path, verify_sidecar_before_spawn,
};
use cloak_core::storage::default_data_dir;
use cloak_desktop::updater::{AppBundleIdentity, cancel_active_update};
use cloak_desktop::window_frame::{
    MAIN_WINDOW_FRAME, attach_window_frame_debounced_quit, default_window_bounds,
    load_clamped_window_bounds,
};
use cloak_desktop::workspace::{
    has_live_workspace_window, set_closed_window_tray_handler, set_pending_tray_action,
    sync_native_tray_after_lock, take_pending_tray_action, teardown_native_tray,
};
use cloak_desktop::{CloakSphere, WorkspaceWindow, install_window_actions, request_quit};
use cloak_desktop_service::domains::wallet_review::custody_bridge::CustodySidecarKind;
use cloak_desktop_service::{
    DesktopService, HostReadOnlyError, LifecycleEvent, SingleInstanceLock, current_process_rss_mib,
    sample_process_memory_mib,
};
use cloak_platform::{TrayAction, split_cloak_url_scheme};
use cloak_ui_kit::{CloakAssets, Format};
use gpui_kit::*;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct HeldInstanceLock(Arc<SingleInstanceLock>);

struct TempDirCleanup(Option<PathBuf>);

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            cloak_desktop_service::domains::host_fs_ops::remove_path_best_effort(&dir, true);
        }
    }
}

impl Global for HeldInstanceLock {}

#[derive(Clone)]
struct MainWindowConfig {
    service: DesktopService,
    instance_lock: Arc<SingleInstanceLock>,
    window_title: String,
    fixture_pilot: bool,
    persist_window_frame: bool,
    frame_data_dir: PathBuf,
    allow_reopen: bool,
}

enum PendingWindowAction {
    Url(String),
    WidgetNav(cloak_platform::WidgetCommandKind),
    TextService(cloak_platform::OsTextServiceRequest),
}

struct MainWindowRegistry {
    config: MainWindowConfig,
    active: Option<(AnyWindowHandle, WeakEntity<WorkspaceWindow>)>,
    opening: bool,
    opening_waiters: Vec<smol::channel::Sender<()>>,
    quitting: bool,
    quit_flush_reopen_requested: bool,
    pending_actions: Vec<PendingWindowAction>,
    _close_sub: Subscription,
}

fn wake_opening_waiters(registry: &mut MainWindowRegistry) {
    for tx in registry.opening_waiters.drain(..) {
        let _ = tx.try_send(());
    }
}

fn apply_pending_window_action(
    action: PendingWindowAction,
    service: &DesktopService,
    view: &mut WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    match action {
        PendingWindowAction::Url(url) => {
            let _ = view.apply_deep_link(&url, window, cx);
        }
        PendingWindowAction::WidgetNav(cmd) => {
            let _ = cloak_desktop::macos_shell_bridge::route_widget_navigation_command(
                cmd, service, view, window, cx,
            );
        }
        PendingWindowAction::TextService(request) => {
            cloak_desktop::macos_shell_bridge::handle_text_service_request(
                request, service, view, window, cx,
            );
        }
    }
}

impl Global for MainWindowRegistry {}

type MainWindow = (AnyWindowHandle, Entity<WorkspaceWindow>);

fn open_main_window(
    cfg: MainWindowConfig,
    first_frame_probe: Option<(Instant, Arc<Mutex<Option<f64>>>)>,
    cx: &mut App,
) -> Task<Result<MainWindow>> {
    let (initial_display_id, initial_bounds) = if cfg.persist_window_frame {
        load_clamped_window_bounds(&cfg.frame_data_dir, MAIN_WINDOW_FRAME, cx)
    } else {
        default_window_bounds(MAIN_WINDOW_FRAME, cx)
    };
    gpui_kit::open_window(
        WindowOptions {
            display_id: initial_display_id,
            window_bounds: Some(initial_bounds),
            window_min_size: Some(MAIN_WINDOW_FRAME.min_size()),
            titlebar: Some(TitlebarOptions {
                title: Some(cfg.window_title.into()),
                appears_transparent: cloak_platform::PlatformCapabilities::current()
                    .transparent_titlebar,
                ..Default::default()
            }),
            ..Default::default()
        },
        cx,
        move |window, cx| {
            let entity = cx.new(|cx| {
                WorkspaceWindow::new_with_first_frame_probe(
                    cfg.service,
                    Format::pick(cfg.fixture_pilot, "main-pilot-window", "main-cloak-window"),
                    first_frame_probe,
                    Some(cfg.instance_lock),
                    window,
                    cx,
                )
            });
            entity.update(cx, |ws, _| ws.enable_settings_window());
            if cfg.persist_window_frame {
                entity.update(cx, |ws, cx| {
                    let subs = attach_window_frame_debounced_quit(
                        cfg.frame_data_dir,
                        MAIN_WINDOW_FRAME,
                        window,
                        cx,
                    );
                    ws.retain_subscriptions(subs);
                });
            }
            entity
        },
    )
}

fn activate_window(window: &mut Window, cx: &mut App) {
    cx.activate(true);
    window.activate_window();
}

fn finish_open_main_window(
    opened: Result<MainWindow>,
    initial_url: Option<String>,
    reopen: bool,
    cx: &mut App,
) -> Option<MainWindow> {
    let (win_handle, view_entity) = match opened {
        Ok(pair) => pair,
        Err(err) => {
            let verb = Format::pick(reopen, "reopen", "open");
            eprintln!("cloak-desktop: failed to {verb} native window: {err:#}");
            if cx.has_global::<MainWindowRegistry>() {
                let registry = cx.global_mut::<MainWindowRegistry>();
                registry.opening = false;
                wake_opening_waiters(registry);
                registry.pending_actions.clear();
            }
            if reopen {
                set_pending_tray_action(None, cx);
            } else {
                set_closed_window_tray_handler(None, cx);
                cx.quit();
            }
            return None;
        }
    };
    if cx
        .try_global::<MainWindowRegistry>()
        .is_none_or(|g| g.quitting)
    {
        let _ = cx.update_window(win_handle, |_, window, _| window.remove_window());
        if !reopen {
            set_closed_window_tray_handler(None, cx);
        }
        return None;
    }
    let registry = cx.global_mut::<MainWindowRegistry>();
    registry.opening = false;
    wake_opening_waiters(registry);
    registry.quit_flush_reopen_requested = false;
    registry.active = Some((win_handle, view_entity.downgrade()));
    let service = registry.config.service.clone();
    let pending = std::mem::take(&mut registry.pending_actions);
    let pending_action = take_pending_tray_action(cx);
    if reopen || initial_url.is_some() || !pending.is_empty() || pending_action.is_some() {
        let _ = cx.update_window(win_handle, |_, window, cx| {
            if reopen {
                activate_window(window, cx);
            }
            for action in initial_url
                .into_iter()
                .map(PendingWindowAction::Url)
                .chain(pending)
            {
                view_entity.update(cx, |view, cx| {
                    apply_pending_window_action(action, &service, view, window, cx);
                });
            }
            if let Some(action) = pending_action {
                view_entity.update(cx, |view, cx| {
                    view.dispatch_native_tray_action(action, window, cx);
                });
            }
        });
    }
    Some((win_handle, view_entity))
}

fn reopen_main_window(mut action: Option<PendingWindowAction>, cx: &mut App) {
    let Some(registry) = cx.try_global::<MainWindowRegistry>() else {
        return;
    };
    if action.is_some() && registry.quitting {
        return;
    }
    if matches!(action, Some(PendingWindowAction::TextService(_)))
        && !registry.config.service.snapshot().is_ok_and(|s| !s.locked)
    {
        cloak_platform::macos_services::clear_pending_os_text_service_requests();
        return;
    }
    if let Some((handle, view)) = registry.active.clone() {
        let service = registry.config.service.clone();
        if cx
            .update_window(handle, |_, window, cx| {
                activate_window(window, cx);
                if action.is_none() {
                    return true;
                }
                view.update(cx, |view, cx| {
                    if let Some(act) = action.take() {
                        apply_pending_window_action(act, &service, view, window, cx);
                    }
                })
                .is_ok()
            })
            .unwrap_or(false)
        {
            return;
        }
    }
    let registry = cx.global_mut::<MainWindowRegistry>();
    if action.is_some() {
        registry.active = None;
    }
    if registry.quitting || !registry.config.allow_reopen {
        return;
    }
    if let Some(act) = action {
        if matches!(act, PendingWindowAction::TextService(_)) {
            registry
                .pending_actions
                .retain(|a| !matches!(a, PendingWindowAction::TextService(_)));
        }
        if registry.pending_actions.len() < 32 {
            registry.pending_actions.push(act);
        }
    }
    if registry.opening {
        return;
    }
    registry.active = None;
    registry.opening = true;
    let cfg = registry.config.clone();
    cx.activate(true);
    let open_task = open_main_window(cfg, None, cx);
    cx.spawn(async move |cx| {
        let opened = open_task.await;
        let _ = cx.update(|cx| finish_open_main_window(opened, None, true, cx));
    })
    .detach();
}

fn has_live_main_window(cx: &mut App) -> bool {
    cx.try_global::<MainWindowRegistry>()
        .and_then(|g| g.active.as_ref().map(|(h, _)| *h))
        .is_some_and(|h| cx.update_window(h, |_, _, _| ()).is_ok())
}

fn handle_tray_action_if_closed(action: TrayAction, cx: &mut App) {
    let Some(registry) = cx.try_global::<MainWindowRegistry>() else {
        return;
    };
    if registry.quitting {
        return;
    }
    let allow_reopen = registry.config.allow_reopen;
    let service = registry.config.service.clone();
    if has_live_main_window(cx) || has_live_workspace_window(cx) {
        cx.global_mut::<MainWindowRegistry>()
            .quit_flush_reopen_requested = false;
        return;
    }
    if action == TrayAction::Quit {
        if !allow_reopen {
            set_pending_tray_action(None, cx);
            cx.quit();
            return;
        }
        // A second quit callback after the save attempt needs a window for recovery.
        if !cx
            .global::<MainWindowRegistry>()
            .quit_flush_reopen_requested
        {
            if cx.windows().is_empty() {
                cx.global_mut::<MainWindowRegistry>()
                    .quit_flush_reopen_requested = true;
            }
            request_quit(service, cx);
            return;
        }
    }
    if action == TrayAction::LockNow {
        cx.global_mut::<MainWindowRegistry>()
            .quit_flush_reopen_requested = false;
        set_pending_tray_action(None, cx);
        cancel_active_update(None, cx);
        let svc_for_flush = service.clone();
        cx.spawn(async move |cx| {
            let (door, snap) = cx
                .background_executor()
                .spawn(async move {
                    let _ = service.handle_lifecycle_event(LifecycleEvent::SessionLock);
                    service.voice_cancel_dictation();
                    let door = service.door_gateway_snapshot();
                    let snap = service.snapshot().ok();
                    (door, snap)
                })
                .await;
            let locked = snap.as_ref().is_none_or(|s| s.locked);
            let offline = snap.as_ref().is_some_and(|s| s.offline_session_enforced);
            let profile = snap.map_or(
                cloak_core::security_profile::SecurityProfile::LocalOnly,
                |s| s.security_profile,
            );
            cx.update(|cx| {
                let quitting = cx
                    .try_global::<MainWindowRegistry>()
                    .is_none_or(|g| g.quitting);
                if locked {
                    cloak_desktop::spheres::chat::close_all_popouts_for_lock(cx);
                    cloak_desktop::spheres::chat::flush_all_locked_windows(svc_for_flush, cx);
                }
                if !quitting && !has_live_workspace_window(cx) {
                    sync_native_tray_after_lock(&door, locked, offline, profile, cx);
                }
            });
        })
        .detach();
        return;
    }
    if allow_reopen {
        cx.global_mut::<MainWindowRegistry>()
            .quit_flush_reopen_requested = false;
        set_pending_tray_action(Some(action), cx);
        reopen_main_window(None, cx);
    }
}

#[cfg(target_os = "macos")]
mod macos_automation {
    use super::*;
    use cloak_desktop_service::service::DoorGatewayConfig;
    use cloak_platform::PlatformAutomationAction as Action;
    use cloak_platform::chrome::{ShellCommand, ShellSecurityProfile};
    use cloak_platform::macos::automation::{self, Reply};

    const LOCKED: &str = "Unlock Cloak and try again.";
    const UNAVAILABLE: &str = "Cloak is unavailable. Try again.";

    pub(super) fn register(service: DesktopService, cx: &mut App) {
        cx.spawn(async move |cx| {
            while let Some((ticket, action)) = automation::next().await {
                let result = dispatch(ticket, action, &service, cx).await;
                automation::finish(ticket, result.unwrap_or_else(Reply::Refused));
            }
        })
        .detach();
    }

    async fn dispatch(
        ticket: u64,
        action: Action,
        service: &DesktopService,
        cx: &mut AsyncApp,
    ) -> Result<Reply, &'static str> {
        use cloak_platform::PlatformAutomationAction::*;
        if !automation::pending(ticket) {
            return Err(UNAVAILABLE);
        }
        match action {
            StartCloak
            | PauseCloak
            | ToggleCoverTraffic
            | QueryStatus
            | QueryIsRunning
            | ScrubText { .. }
            | UnloadLocalModels => {
                let sync_tray = matches!(action, StartCloak | PauseCloak | ToggleCoverTraffic);
                let service = service.clone();
                let (reply, status) = cx
                    .background_executor()
                    .spawn(async move {
                        if !automation::pending(ticket) {
                            return (Err(UNAVAILABLE), None);
                        }
                        let reply = control(&service, action);
                        let status = sync_tray
                            .then(|| (service.door_gateway_snapshot(), service.snapshot()));
                        (reply, status)
                    })
                    .await;
                if let Some((door, Ok(session))) = status {
                    cx.update(|cx| {
                        sync_native_tray_after_lock(
                            &door,
                            session.locked,
                            session.offline_session_enforced,
                            session.security_profile,
                            cx,
                        );
                        cx.refresh_windows();
                    });
                }
                return reply;
            }
            ScrubClipboardSecrets => return Err("Provide text to scrub."),
            _ => {}
        }
        let focused_chat = cx.update(|cx| {
            // Keep the frontmost chat editor, even after its parent window closes.
            if action == ShowChat
                && let Some(front) = cx
                    .window_stack()
                    .and_then(|windows| windows.first().copied())
                && cloak_desktop::spheres::chat::is_chat_popout(front, cx)
                && service.snapshot().is_ok_and(|s| !s.locked)
                && cx
                    .update_window(front, |_, window, cx| {
                        activate_window(window, cx);
                    })
                    .is_ok()
            {
                return true;
            }
            if cx.global::<MainWindowRegistry>().active.is_none() {
                reopen_main_window(None, cx);
            }
            false
        });
        if focused_chat {
            return Ok(Reply::Done);
        }
        while automation::pending(ticket) {
            let waiter = cx.update(|cx| {
                let registry = cx.global_mut::<MainWindowRegistry>();
                if !registry.opening || registry.quitting {
                    return None;
                }
                let (tx, rx) = smol::channel::bounded::<()>(1);
                registry.opening_waiters.push(tx);
                Some(rx)
            });
            let Some(rx) = waiter else { break };
            let _ = smol::future::or(
                async move {
                    let _ = rx.recv().await;
                },
                async {
                    smol::Timer::after(Duration::from_millis(100)).await;
                },
            )
            .await;
        }
        if !automation::pending(ticket) {
            return Err(UNAVAILABLE);
        }
        let (handle, view) = cx
            .update(|cx| cx.global::<MainWindowRegistry>().active.clone())
            .ok_or(UNAVAILABLE)?;
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| route(service, action, view, window, cx))
        })
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?
    }

    fn control(service: &DesktopService, action: Action) -> Result<Reply, &'static str> {
        if let Action::ScrubText { text } = action {
            return Ok(Reply::Text(
                cloak_core::PrivacyShield::scrub_secrets(&text).0,
            ));
        }
        let door = service.door_gateway_snapshot();
        let locked = service.snapshot().map_err(|_| UNAVAILABLE)?.locked;
        let running = !locked
            && !door.suspended
            && !door.offline_session_enforced
            && door.running
            && !door.paused;
        match action {
            Action::QueryIsRunning => Ok(Reply::Bool(running)),
            Action::QueryStatus => {
                let status = if locked {
                    "Locked"
                } else if door.offline_session_enforced {
                    "Offline"
                } else if door.pause_save_pending {
                    "Paused but not saved. Retry saving in Connected Apps."
                } else if running {
                    "Running"
                } else if door.paused {
                    "Paused"
                } else if door.last_error.is_some() || door.policy_error.is_some() {
                    "Needs attention"
                } else if door.enabled && !door.suspended {
                    "Starting"
                } else {
                    "Stopped"
                };
                let cover = if door.cover_traffic.effective_enabled {
                    "on"
                } else {
                    "off"
                };
                Ok(Reply::Text(format!("{status}\nCover traffic {cover}.")))
            }
            _ if locked => Err(LOCKED),
            Action::StartCloak | Action::PauseCloak => {
                let pause = action == Action::PauseCloak;
                if !pause && door.offline_session_enforced {
                    return Err("Turn off Offline Session before starting Cloak.");
                }
                let after = service.door_gateway_apply_config(DoorGatewayConfig {
                    enabled: (!pause).then_some(true),
                    paused: Some(pause),
                    ..Default::default()
                });
                if after.paused != pause || (!pause && (!after.enabled || after.suspended)) {
                    return Err("Check Connected Apps in Cloak and try again.");
                }
                if after.pause_save_pending {
                    return Err(
                        "Apps are paused. Retry saving in Connected Apps before restarting.",
                    );
                }
                if !pause && !after.running {
                    if after.last_error.is_some() || after.policy_error.is_some() {
                        return Err("Cloak needs attention. Check Connected Apps.");
                    }
                    return Ok(Reply::Text("Cloak is starting for connected apps.".into()));
                }
                Ok(Reply::Done)
            }
            Action::ToggleCoverTraffic => {
                if door.cover_traffic.required_by_policy {
                    return Err("Your current privacy mode requires cover traffic.");
                }
                let enabled = !door.cover_traffic.configured_enabled;
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    cover_traffic: Some(enabled),
                    ..Default::default()
                });
                let after = service.door_gateway_snapshot();
                if after.policy_error.is_some() || after.cover_traffic.configured_enabled != enabled
                {
                    return Err("Cloak could not change cover traffic.");
                }
                let setting = if enabled { "on" } else { "off" };
                let state = after.cover_traffic.status_label;
                Ok(Reply::Text(format!(
                    "Cover traffic set to {setting}. Current status is {state}."
                )))
            }
            Action::UnloadLocalModels => {
                let unloaded = service.unload_local_models();
                if service.voice_in_process_engine_resident()
                    || service.door_gateway_snapshot().rewrite.worker_running
                    || service.running_model_worker().is_some()
                {
                    return Err("A local model is still running. Stop it in Cloak and try again.");
                }
                let status = if unloaded {
                    "Local models unloaded."
                } else {
                    "No local models were loaded."
                };
                Ok(Reply::Text(status.into()))
            }
            _ => Err(UNAVAILABLE),
        }
    }

    fn route(
        service: &DesktopService,
        action: Action,
        view: &mut WorkspaceWindow,
        window: &mut Window,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Result<Reply, &'static str> {
        let snapshot = service.snapshot().map_err(|_| UNAVAILABLE)?;
        if snapshot.locked {
            return Err(LOCKED);
        }
        if let Action::SwitchSecurityProfile { profile_wire } = &action {
            let profile =
                ShellSecurityProfile::from_wire(profile_wire).ok_or("Unknown security profile.")?;
            return view
                .dispatch_shell_command(ShellCommand::SetSecurityProfile(profile), window, cx)
                .then_some(Reply::Done)
                .ok_or("Cloak could not switch security profiles.");
        }
        activate_window(window, cx);
        let destination = match action {
            Action::ShowChat => {
                view.select_sphere(CloakSphere::Chat, window, cx);
                return Ok(Reply::Done);
            }
            Action::OpenNewChat { mode_hint } => {
                let route_id = match mode_hint.as_deref() {
                    None | Some("local") => "local",
                    Some("near") => "near",
                    Some("token") => "tempo",
                    Some("anonV") => "zkapi",
                    _ => return Err("Unknown chat mode."),
                };
                let catalog = service.workspace_route_catalog();
                let route = catalog
                    .iter()
                    .find(|r| r.route_id == route_id)
                    .filter(|r| {
                        r.is_allowed(snapshot.security_profile, snapshot.offline_session_enforced)
                    })
                    .ok_or("This chat mode is unavailable under your current privacy settings.")?;
                // NewLocalChat syncs the old draft and binds only a successful workspace_new_thread.
                if !view.dispatch_shell_command(ShellCommand::NewLocalChat, window, cx) {
                    return Err(LOCKED);
                }
                if let Some(model) = route.models.first() {
                    let _ = service.workspace_request_route_change_with_id(
                        route_id,
                        Some(model.id),
                        model.display_name,
                        true,
                    );
                    if !service
                        .workspace_agent_snapshot()
                        .active_thread
                        .is_some_and(|t| t.selected_route_id == route_id)
                    {
                        return Err("Cloak could not select this chat mode.");
                    }
                }
                return Ok(Reply::Done);
            }
            Action::OpenQuickBar => {
                return view
                    .dispatch_shell_command(ShellCommand::ToggleQuickBar, window, cx)
                    .then_some(Reply::Done)
                    .ok_or(UNAVAILABLE);
            }
            Action::OpenWelcomeTour => {
                if !view.is_onboarding_open() {
                    view.replay_onboarding_and_tour(window, cx);
                }
                return view
                    .is_onboarding_open()
                    .then_some(Reply::Done)
                    .ok_or(UNAVAILABLE);
            }
            Action::OpenFunds => "cloak://cloud/wallets",
            Action::OpenSettings => {
                let shown = view.present_settings(window, cx);
                return shown.then_some(Reply::Done).ok_or(UNAVAILABLE);
            }
            Action::OpenVoiceNotes => "cloak://local/voice",
            Action::ShowAgents => "cloak://apps",
            Action::ShowDarkbloom => "cloak://work/darkbloom",
            Action::ShowDetails => "cloak://settings/status-proofs",
            _ => return Err(UNAVAILABLE),
        };
        view.apply_deep_link(destination, window, cx)
            .then_some(Reply::Done)
            .ok_or(UNAVAILABLE)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeWindowSmokeReport {
    platform: &'static str,
    arch: &'static str,
    gpui_kit_version: &'static str,
    fixture_pilot: bool,
    single_instance_owner_pid: u32,
    first_render_entry_observed: bool,
    first_render_entry_ms: Option<f64>,
    phys_footprint_mib: Option<f64>,
    rss_mib: Option<f64>,
    inbox_rows: usize,
    chat_chunks_emitted: u64,
    clean_close: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativePerfBenchReport {
    platform: &'static str,
    arch: &'static str,
    gpui_kit_version: &'static str,
    focus_withheld_control: bool,
    window_was_active: bool,
    first_render_entry_ms: Option<f64>,
    usable_composer_char_observed: bool,
    input_accepted_ms: Option<f64>,
    post_draw_present_ms: Option<f64>,
    usable_composer_ready_ms: Option<f64>,
    sphere_switches_ms: BTreeMap<String, Option<f64>>,
    sphere_switches_post_draw_ms: BTreeMap<String, Option<f64>>,
    chat_stream_40steps_avg_ms: f64,
    chat_stream_40steps_max_ms: f64,
    review_open_p1_ms: f64,
    review_mutate_rev8_ms: f64,
    cycles_executed: u32,
    cycles_frames_rendered: u32,
    phys_footprint_initial_mib: Option<f64>,
    phys_footprint_after_cycles_mib: Option<f64>,
    phys_footprint_delta_mib: Option<f64>,
    rss_initial_mib: Option<f64>,
    rss_after_cycles_mib: Option<f64>,
    rss_delta_mib: Option<f64>,
    clean_close: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SecondLaunchActivationReport {
    single_instance_owner_pid: u32,
    second_launch_handled: bool,
    active_sphere: String,
    local_sub_tab: String,
    last_deep_link: Option<String>,
    clean_close: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BundledHelperStatus {
    name: &'static str,
    discoverable: bool,
    path: Option<String>,
    manifest_verified: bool,
    verify_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BundleProbeReport {
    platform: &'static str,
    arch: &'static str,
    release_build: bool,
    channel: &'static str,
    update_channel: String,
    url_scheme: String,
    key_namespace: String,
    dev_letter: Option<char>,
    executable: Option<String>,
    executable_sha256: Option<String>,
    build_identity: serde_json::Value,
    bundle_id: Option<String>,
    display_name: Option<String>,
    default_data_dir: String,
    app_icon_exists: bool,
    app_icon_path: Option<String>,
    manifest_path: Option<String>,
    helpers: Vec<BundledHelperStatus>,
}

#[derive(Default)]
struct BundleContext {
    bundle_id: Option<String>,
    display_name: Option<String>,
    short_version: Option<String>,
    build_version: Option<String>,
    bundle_dir_name: Option<String>,
    manifest: serde_json::Value,
    exe_dir_is_dev: bool,
    helpers_dir: Option<PathBuf>,
    app_icon_path: Option<PathBuf>,
}

struct ResolvedLaunchIdentity {
    app: AppBundleIdentity,
    url_scheme: String,
    key_namespace: String,
    update_channel: String,
    default_data_dir: PathBuf,
}

fn plist_string_value(xml: &str, key: &str) -> Option<String> {
    let tag = format!("<key>{key}</key>");
    let after_key = xml.split_once(&tag)?.1;
    let trimmed = after_key.trim_start();
    let rest = trimmed.strip_prefix("<string>")?;
    let val = rest.split_once("</string>")?.0.trim();
    (!val.is_empty()).then(|| val.to_owned())
}

fn is_cloak_url(arg: &str) -> bool {
    split_cloak_url_scheme(arg).is_some()
}

fn parse_single_dev_letter(raw: &str) -> Option<char> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    (bytes.len() == 1 && bytes[0].is_ascii_alphabetic())
        .then(|| (bytes[0] as char).to_ascii_uppercase())
}

fn paths_refer_to_same_dir(a: &Path, b: &Path) -> bool {
    cloak_desktop_service::domains::host_fs_ops::paths_refer_to_same_dir(a, b)
}

fn detect_bundle_context(exe: Option<&Path>) -> BundleContext {
    use cloak_desktop_service::domains::host_fs_ops::{
        read_file_bytes_optional, read_text_file_optional,
    };
    let mut bundle = BundleContext {
        manifest: locate_bundled_manifest(exe)
            .and_then(|path| read_file_bytes_optional(&path))
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default(),
        ..Default::default()
    };
    let Some(exe_dir) = exe.and_then(Path::parent) else {
        return bundle;
    };
    let dir_name = exe_dir.file_name().and_then(|n| n.to_str());
    bundle.exe_dir_is_dev = dir_name.is_some_and(|n| n.to_ascii_lowercase().contains("cloak dev"));
    if cloak_platform::PlatformCapabilities::current().is_macos()
        && dir_name == Some("MacOS")
        && let Some(contents) = exe_dir.parent()
    {
        bundle.bundle_dir_name = contents
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .map(str::to_owned);
        let plist_path = contents.join("Info.plist");
        if plist_path.is_file() {
            let xml = read_text_file_optional(&plist_path).unwrap_or_default();
            let value = |key| plist_string_value(&xml, key);
            bundle.bundle_id = value("CFBundleIdentifier");
            bundle.display_name = value("CFBundleDisplayName").or_else(|| value("CFBundleName"));
            bundle.short_version = value("CFBundleShortVersionString");
            bundle.build_version = value("CFBundleVersion");
            let helpers = contents.join("Helpers");
            let icon = contents.join("Resources").join("AppIcon.icns");
            bundle.helpers_dir = helpers.is_dir().then_some(helpers);
            bundle.app_icon_path = icon.is_file().then_some(icon);
        }
    } else {
        bundle.helpers_dir = ["binaries", "helpers", "../lib/regents-cloak"]
            .into_iter()
            .map(|rel| exe_dir.join(rel))
            .find(|dir| dir.is_dir());
    }
    bundle
}

// Search in install order. The wallet supplies its own platform-specific paths.
fn bundle_helper_dirs(
    host_os: cloak_platform::HostOs,
) -> &'static [(&'static str, &'static [&'static str])] {
    const MAC_HELPERS: &[&str] = &["../Helpers", "."];
    const MAC_DIRS: &[(&str, &[&str])] = &[
        (
            "cloak-agent",
            &["../Helpers", "Helpers", "agent-worker", "binaries", "."],
        ),
        (
            "llama-server",
            &[
                "../Helpers",
                "../Helpers/llama-runtime",
                "llama-runtime",
                ".",
            ],
        ),
        ("cloak-share-worker", MAC_HELPERS),
        ("cloak-dictate", MAC_HELPERS),
        ("cloak-apple-fm", MAC_HELPERS),
        ("cloak-near", MAC_HELPERS),
        ("cloak-sender", MAC_HELPERS),
        ("cloak-handoff", &[".", "../Helpers", "Helpers", "binaries"]),
        (
            "cloak-web",
            &[
                "../Resources/web-tools",
                "../Helpers/web-tools",
                "../Helpers",
                "web-tools",
                ".",
            ],
        ),
    ];
    const WIN_HELPERS: &[&str] = &["binaries", ".", "helpers"];
    const WIN_DIRS: &[(&str, &[&str])] = &[
        ("cloak-agent", &["binaries", "Helpers", "agent-worker", "."]),
        ("llama-server", &["llama-runtime", "binaries", "."]),
        ("cloak-share-worker", WIN_HELPERS),
        ("cloak-dictate", &["binaries", "helpers", "."]),
        ("cloak-near", WIN_HELPERS),
        ("cloak-sender", WIN_HELPERS),
        ("cloak-handoff", WIN_HELPERS),
        ("cloak-web", &["web-tools", "binaries", "helpers", "."]),
    ];
    const LINUX_HELPERS: &[&str] = &[
        "../lib/regents-cloak",
        "../lib/Regents Cloak",
        "helpers",
        ".",
    ];
    const LINUX_DIRS: &[(&str, &[&str])] = &[
        ("cloak-agent", LINUX_HELPERS),
        (
            "llama-server",
            &[
                "../lib/regents-cloak/llama-runtime",
                "../lib/Regents Cloak/llama-runtime",
                "../lib/regents-cloak",
                "llama-runtime",
                ".",
            ],
        ),
        ("cloak-share-worker", &[".", "helpers"]),
        ("cloak-dictate", &["../lib/regents-cloak", "helpers", "."]),
        ("cloak-near", LINUX_HELPERS),
        ("cloak-sender", LINUX_HELPERS),
        ("cloak-handoff", LINUX_HELPERS),
        (
            "cloak-web",
            &[
                "../lib/regents-cloak/web-tools",
                "../lib/Regents Cloak/web-tools",
                "../lib/regents-cloak",
                "web-tools",
                "helpers",
                ".",
            ],
        ),
    ];
    match host_os {
        cloak_platform::HostOs::MacOs => MAC_DIRS,
        cloak_platform::HostOs::Windows => WIN_DIRS,
        cloak_platform::HostOs::Linux | cloak_platform::HostOs::Other => LINUX_DIRS,
    }
}

impl BundleContext {
    fn bundled_helper(&self, unix_name: &str) -> Option<PathBuf> {
        let dir = self.helpers_dir.as_ref()?;
        let path = dir.join(format!("{unix_name}{}", std::env::consts::EXE_SUFFIX));
        path.is_file().then_some(path)
    }

    fn dev_letter_from_bundle_name(&self) -> Option<char> {
        let raw = self.bundle_dir_name.as_deref()?;
        let stripped = raw.strip_suffix(".app").unwrap_or(raw);
        parse_single_dev_letter(stripped.strip_prefix("Cloak Dev ")?)
    }

    fn is_dev_channel(&self, env_channel: Option<&str>) -> bool {
        self.exe_dir_is_dev
            || self.bundle_id.as_deref().is_some_and(|id| {
                id == "sh.regents.cloak.dev" || id.starts_with("sh.regents.cloak.dev.")
            })
            || self
                .bundle_dir_name
                .as_deref()
                .is_some_and(|n| n.starts_with("Cloak Dev"))
            || self.manifest["channel"]
                .as_str()
                .is_some_and(|ch| ch.trim().eq_ignore_ascii_case("dev"))
            || env_channel.is_some_and(|ch| ch.trim().eq_ignore_ascii_case("dev"))
    }

    fn dev_letter(&self, env_dev_label: Option<&str>) -> Option<char> {
        self.bundle_id
            .as_deref()
            .and_then(|id| id.strip_prefix("sh.regents.cloak.dev."))
            .and_then(parse_single_dev_letter)
            .or_else(|| self.dev_letter_from_bundle_name())
            .or_else(|| {
                self.manifest["devLabel"]
                    .as_str()
                    .and_then(parse_single_dev_letter)
            })
            .or_else(|| env_dev_label.and_then(parse_single_dev_letter))
    }

    /// Resolves channel, dev label, bundle ID, display name, URL scheme, key namespace,
    /// update channel, and default data directory in a single step before any storage access.
    fn resolve_launch_identity(
        &self,
        is_debug_build: bool,
        env_channel: Option<&str>,
        env_dev_label: Option<&str>,
        prod_data_dir: &Path,
        target_os: &str,
    ) -> ResolvedLaunchIdentity {
        let is_dev = is_debug_build || self.is_dev_channel(env_channel);
        let dev_letter = if is_dev {
            self.dev_letter(env_dev_label)
        } else {
            None
        };
        let (default_id, default_name, url_scheme, update_channel) = if let Some(ch) = dev_letter {
            let lower = ch.to_ascii_lowercase();
            (
                format!("sh.regents.cloak.dev.{lower}"),
                format!("Cloak Dev {ch}"),
                format!("cloak-dev-{lower}"),
                format!("dev-{lower}"),
            )
        } else {
            (
                Format::pick(is_dev, "sh.regents.cloak.dev", "sh.regents.cloak").to_owned(),
                Format::pick(is_dev, "Cloak Dev", "Regents Cloak").to_owned(),
                Format::pick(is_dev, "cloak-dev", "cloak").to_owned(),
                Format::pick(is_dev, "dev", "prod").to_owned(),
            )
        };
        let bundle_id = self.bundle_id.clone().unwrap_or(default_id);
        let key_namespace = bundle_id.clone();
        let short_version = self.short_version.clone().unwrap_or_else(|| {
            option_env!("CLOAK_APP_VERSION")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(env!("CARGO_PKG_VERSION"))
                .to_owned()
        });
        let build_version = self
            .build_version
            .clone()
            .unwrap_or_else(|| short_version.clone());
        let default_data_dir = if !is_dev {
            prod_data_dir.to_path_buf()
        } else {
            let dev_folder = match (target_os, dev_letter) {
                ("macos", Some(ch)) => format!("Regents Cloak GPUI Dev {ch}"),
                ("macos", None) => "Regents Cloak GPUI Dev".to_owned(),
                ("windows", Some(ch)) => format!("CloakDev-{ch}"),
                ("windows", None) => "CloakDev".to_owned(),
                (_, Some(ch)) => format!("regents-cloak-dev-{}", ch.to_ascii_lowercase()),
                (_, None) => "regents-cloak-dev".to_owned(),
            };
            prod_data_dir
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.join(&dev_folder))
                .filter(|candidate| candidate != prod_data_dir)
                .unwrap_or_else(|| prod_data_dir.join(dev_folder))
        };
        ResolvedLaunchIdentity {
            app: AppBundleIdentity {
                bundle_id,
                display_name: self.display_name.clone().unwrap_or(default_name),
                dev_letter,
                is_dev,
                short_version,
                build_version,
            },
            url_scheme,
            key_namespace,
            update_channel,
            default_data_dir,
        }
    }

    fn window_title(&self, fixture_pilot: bool) -> String {
        if fixture_pilot {
            "Cloak GPUI Desktop (Offline Fixture)".to_owned()
        } else {
            self.display_name
                .clone()
                .unwrap_or_else(|| "Regents Cloak".to_owned())
        }
    }

    fn propagate_bundled_helper_env(&self, launch: &ResolvedLaunchIdentity) {
        let set_if_unset = |var: &str, path: &Path| {
            if std::env::var_os(var).is_none() {
                // SAFETY: called once at process startup before spawning any threads or runtimes.
                unsafe { std::env::set_var(var, path) };
            }
        };
        if launch.app.is_dev {
            set_if_unset(
                "CLOAK_VISA_CLI_PREFIX",
                &launch.default_data_dir.join("visa-cli"),
            );
        }
        if cfg!(debug_assertions) {
            if let Some(dictate) = self.bundled_helper("cloak-dictate")
                && verify_sidecar_before_spawn(&dictate).is_ok()
            {
                set_if_unset("CLOAK_DICTATION_BIN", &dictate);
            }
            if let Some(agent) = self.bundled_helper("cloak-agent") {
                set_if_unset("CLOAK_AGENT_WORKER_BIN", &agent);
            }
            if let Some(share) = self.bundled_helper("cloak-share-worker") {
                set_if_unset("CLOAK_SHARE_WORKER_BIN", &share);
            }
        }
    }

    fn build_probe_report(
        &self,
        exe: Option<&Path>,
        launch: &ResolvedLaunchIdentity,
    ) -> BundleProbeReport {
        let probe_one = |(name, install_dirs): (&'static str, &[&str])| {
            let binary = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            let resolved = resolve_sidecar_path(
                exe,
                None,
                None,
                None,
                &[&binary],
                install_dirs,
                &[],
                false,
                !cfg!(debug_assertions),
            );
            let verify_error = resolved
                .as_ref()
                .and_then(|path| verify_sidecar_before_spawn(path).err())
                .map(|err| err.to_string());
            BundledHelperStatus {
                name,
                discoverable: resolved.is_some(),
                manifest_verified: resolved.is_some() && verify_error.is_none(),
                path: resolved.map(|path| path.display().to_string()),
                verify_error,
            }
        };
        let wallet = CustodySidecarKind::CloakWallet;
        let manifest_path = locate_bundled_manifest(exe).map(|p| p.display().to_string());
        BundleProbeReport {
            platform: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            release_build: !cfg!(debug_assertions),
            channel: Format::pick(launch.app.is_dev, "dev", "prod"),
            update_channel: launch.update_channel.clone(),
            url_scheme: launch.url_scheme.clone(),
            key_namespace: launch.key_namespace.clone(),
            dev_letter: launch.app.dev_letter,
            executable: exe.map(|p| p.display().to_string()),
            executable_sha256: exe.and_then(|path| cloak_core::sha256_file_hex(path).ok()),
            build_identity: self.manifest["buildIdentity"].clone(),
            bundle_id: self.bundle_id.clone(),
            display_name: self.display_name.clone(),
            default_data_dir: launch.default_data_dir.display().to_string(),
            app_icon_exists: self.app_icon_path.is_some(),
            app_icon_path: self.app_icon_path.as_ref().map(|p| p.display().to_string()),
            manifest_path,
            helpers: bundle_helper_dirs(cloak_platform::PlatformCapabilities::current().host_os)
                .iter()
                .copied()
                .chain([(wallet.binary_stem(), wallet.install_rel_dirs())])
                .map(probe_one)
                .collect(),
        }
    }
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn write_json_output(target: &Path, report: &impl Serialize, label: &str) -> bool {
    let json = match serde_json::to_string_pretty(report) {
        Ok(json) => json,
        Err(err) => {
            eprintln!("cloak-desktop: failed serializing {label} JSON: {err}");
            return false;
        }
    };
    if target == Path::new("-") {
        println!("{json}");
        true
    } else if let Err(err) =
        cloak_desktop_service::domains::host_fs_ops::write_file_bytes(target, json.as_bytes())
    {
        eprintln!("cloak-desktop: failed writing {label} JSON: {err}");
        false
    } else {
        true
    }
}

fn finish_probe(
    handle: AnyWindowHandle,
    path: &Path,
    report: &impl Serialize,
    label: &str,
    cx: &mut AsyncApp,
) {
    let _ = cx.update_window(handle, |_, window, _| window.remove_window());
    write_json_output(path, report, label);
    cx.update(|cx| cx.quit());
}

/// Awaits one real painted frame callback on `win_handle`. Returns `true` if a frame fired.
async fn await_one_frame(win_handle: AnyWindowHandle, cx: &mut AsyncApp) -> bool {
    let (tx, rx) = smol::channel::bounded::<()>(1);
    let ok = cx.update_window(win_handle, |_, window, _| {
        window.on_next_frame(move |_, _| {
            let _ = tx.try_send(());
        });
        window.refresh();
    });
    if ok.is_err() {
        return false;
    }
    smol::future::or(async move { rx.recv().await.is_ok() }, async move {
        smol::Timer::after(Duration::from_millis(400)).await;
        false
    })
    .await
}

/// Measures pre-draw frame entry (`input_accepted_ms`) AND chains a second `on_next_frame` after
/// draw completes (`post_draw_present_ms`), returning `None` for any phase that did not fire.
async fn measure_input_and_post_draw(
    win_handle: AnyWindowHandle,
    cx: &mut AsyncApp,
    origin: Instant,
) -> (Option<f64>, Option<f64>) {
    let (pre_tx, pre_rx) = smol::channel::bounded::<f64>(1);
    let (post_tx, post_rx) = smol::channel::bounded::<f64>(1);
    let _ = cx.update_window(win_handle, |_, window, _| {
        window.on_next_frame(move |window, _| {
            let _ = pre_tx.try_send(origin.elapsed().as_secs_f64() * 1000.0);
            window.on_next_frame(move |_, _| {
                let _ = post_tx.try_send(origin.elapsed().as_secs_f64() * 1000.0);
            });
            window.refresh();
        });
        window.refresh();
    });
    let deadline = Instant::now() + Duration::from_millis(500);
    let receive = async |rx: &smol::channel::Receiver<f64>| {
        smol::future::or(async { rx.recv().await.ok().map(round2) }, async {
            smol::Timer::after(deadline.saturating_duration_since(Instant::now())).await;
            None
        })
        .await
    };
    (receive(&pre_rx).await, receive(&post_rx).await)
}

fn bench_step(
    (handle, view): &MainWindow,
    cx: &mut AsyncApp,
    step: impl FnOnce(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>),
) {
    let _ = cx.update_window(*handle, |_, window, cx| {
        view.update(cx, |view, cx| step(view, window, cx));
    });
}

async fn wait_for_probe(
    attempts: usize,
    interval_ms: u64,
    mut ready: impl FnMut() -> bool,
) -> bool {
    if ready() {
        return true;
    }
    for _ in 0..attempts {
        smol::Timer::after(Duration::from_millis(interval_ms)).await;
        if ready() {
            return true;
        }
    }
    false
}

fn main() {
    let process_start = Instant::now();
    let current_exe = std::env::current_exe().ok();
    let bundle = detect_bundle_context(current_exe.as_deref());
    let env_channel = std::env::var("CLOAK_CHANNEL").ok();
    let env_dev_label = std::env::var("CLOAK_DEV_LABEL").ok();
    let launch = bundle.resolve_launch_identity(
        cfg!(debug_assertions),
        env_channel.as_deref(),
        env_dev_label.as_deref(),
        &default_data_dir(),
        std::env::consts::OS,
    );
    bundle.propagate_bundled_helper_env(&launch);

    let args: Vec<String> = std::env::args().collect();
    let has_flag = |flag: &str| args.iter().any(|a| a == flag);
    let value = |flag: &str| args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone());
    let path = |flag: &str| value(flag).map(PathBuf::from);
    if let Some(target) = path("--bundle-probe-json") {
        let report = bundle.build_probe_report(current_exe.as_deref(), &launch);
        let written = write_json_output(&target, &report, "bundle probe");
        std::process::exit(if written { 0 } else { 1 });
    }

    let fixture_pilot = has_flag("--fixture-pilot");
    let explicit_db_dir = path("--db-dir").or_else(|| path("--data-dir"));
    let readonly_host_dir = path("--readonly-host-dir");
    let open_url =
        value("--open-url").or_else(|| args.iter().skip(1).find(|a| is_cloak_url(a)).cloned());
    let smoke_path = path("--smoke-window-json");
    let bench_path = path("--perf-bench-json");
    let activation_path = path("--wait-for-activation-json");
    let bench_withhold_focus = has_flag("--bench-withhold-focus");
    let allow_reopen = smoke_path.is_none() && bench_path.is_none() && activation_path.is_none();

    let should_prompt_move_app =
        !fixture_pilot && allow_reopen && explicit_db_dir.is_none() && readonly_host_dir.is_none();
    let ephemeral_kind = match explicit_db_dir {
        Some(_) => None,
        None if fixture_pilot => Some("pilot"),
        None if bench_path.is_some() => Some("bench"),
        None if smoke_path.is_some() => Some("smoke"),
        None if readonly_host_dir.is_some() => Some("inspect"),
        None => None,
    };
    let db_dir = explicit_db_dir.unwrap_or_else(|| {
        if let Some(kind) = ephemeral_kind {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            std::env::temp_dir().join(format!("cloak-gpui-{kind}-{}-{nonce}", std::process::id()))
        } else {
            launch.default_data_dir.clone()
        }
    });
    if let Some(ref ro) = readonly_host_dir
        && paths_refer_to_same_dir(&db_dir, ro)
    {
        eprintln!(
            "cloak-desktop: refusing to open --readonly-host-dir ({}) as writable --db-dir.",
            ro.display()
        );
        std::process::exit(2);
    }
    let ephemeral_db_dir = ephemeral_kind.map(|_| db_dir.clone());
    let _temp_dir_cleanup = TempDirCleanup(ephemeral_db_dir.clone());

    let instance_lock = match SingleInstanceLock::acquire(&db_dir) {
        Ok(lock) => Arc::new(lock),
        Err(HostReadOnlyError::AlreadyRunning { owner_pid }) => {
            let path = db_dir.display();
            if let Err(err) = SingleInstanceLock::post_activation_signal(&db_dir, open_url, None) {
                eprintln!(
                    "cloak-desktop: active instance owns {path} (pid {owner_pid:?}), but activation handoff failed: {err}"
                );
                std::process::exit(1);
            }
            eprintln!(
                "cloak-desktop: active instance already owns {path} (pid {owner_pid:?}); activation signal queued."
            );
            std::process::exit(0);
        }
        Err(err) => {
            eprintln!("cloak-desktop: failed to acquire single-instance lock: {err}");
            std::process::exit(1);
        }
    };

    let first_frame_ms = Arc::new(Mutex::new(None::<f64>));
    let window_title = bundle.window_title(fixture_pilot);
    let (open_url_tx, open_url_rx) = smol::channel::unbounded::<String>();
    let app = gpui_kit::application()
        .with_quit_mode(gpui_kit::QuitMode::Explicit)
        .with_assets(CloakAssets);
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = open_url_tx.try_send(url);
        }
    });
    app.on_reopen(|cx| reopen_main_window(None, cx));

    let launch_is_dev = launch.app.is_dev;
    app.run(move |cx| {
        cx.set_global(launch.app);
        cx.set_global(HeldInstanceLock(Arc::clone(&instance_lock)));
        gpui_kit::init(cx);
        if should_prompt_move_app
            && cloak_platform::prompt_move_to_applications_if_needed(launch_is_dev)
        {
            cx.quit();
            return;
        }
        let service = if fixture_pilot {
            DesktopService::open_fixture_pilot(&db_dir)
        } else {
            let host_dir = readonly_host_dir.as_deref().unwrap_or(&db_dir);
            DesktopService::open_production(&db_dir, Some(host_dir))
        }
        .unwrap_or_else(|err| {
            if fixture_pilot && matches!(err, cloak_desktop_service::ServiceError::FixtureDisabled) {
                eprintln!(
                    "cloak-desktop: --fixture-pilot is disabled in this build (compile with --features fixture-pilot)."
                );
                std::process::exit(2);
            }
            if fixture_pilot {
                eprintln!("cloak-desktop: failed to open isolated fixture service: {err}");
            } else {
                eprintln!(
                    "cloak-desktop: failed to open desktop service in {}: {err}",
                    db_dir.display()
                );
            }
            std::process::exit(1);
        });
        if fixture_pilot
            && let Some(ref host_dir) = readonly_host_dir
            && let Err(err) = service.attach_readonly_host_dir(host_dir)
        {
            eprintln!("cloak-desktop: read-only host inspection warning: {err}");
        }
        if let Err(err) = service.attach_instance_lock(Arc::clone(&instance_lock)) {
            eprintln!("cloak-desktop: failed to start owner-only activation IPC listener: {err}");
        }

        cx.on_app_quit({
            let cleanup_dir = ephemeral_db_dir.clone();
            let quit_service = service.clone();
            move |cx| {
                #[cfg(target_os = "macos")]
                cloak_platform::macos::automation::shutdown();
                cloak_desktop::macos_shell_bridge::shutdown_os_bridges();
                if cx.has_global::<MainWindowRegistry>() {
                    cx.update_global::<MainWindowRegistry, _>(|g, _| {
                        g.quitting = true;
                        g.opening = false;
                        wake_opening_waiters(g);
                        g.quit_flush_reopen_requested = false;
                        g.pending_actions.clear();
                    });
                }
                let imports = cloak_desktop::updater::stop_workspace_imports(cx);
                let _ = quit_service.handle_lifecycle_event(LifecycleEvent::PreparingForExit);
                quit_service.door_gateway_shutdown();
                set_pending_tray_action(None, cx);
                set_closed_window_tray_handler(None, cx);
                cancel_active_update(None, cx);
                teardown_native_tray(cx);
                if let Some(dir) = cleanup_dir.as_ref() {
                    cloak_desktop_service::domains::host_fs_ops::remove_path_best_effort(dir, true);
                }
                imports
            }
        })
        .detach();
        let owner_pid = cx.global::<HeldInstanceLock>().0.owner_pid();
        install_window_actions(service.clone(), cx);
        let win_cfg = MainWindowConfig {
            service: service.clone(),
            instance_lock: Arc::clone(&instance_lock),
            window_title,
            fixture_pilot,
            persist_window_frame: !fixture_pilot && allow_reopen,
            frame_data_dir: db_dir,
            allow_reopen,
        };
        let close_sub = cx.on_window_closed(|cx, closed_id| {
            if !cx.has_global::<MainWindowRegistry>() {
                return;
            }
            let registry = cx.global_mut::<MainWindowRegistry>();
            if registry
                .active
                .as_ref()
                .is_some_and(|(h, _)| h.window_id() == closed_id)
            {
                registry.active = None;
            }
            let maybe_quit_if_empty = move |cx: &mut App| {
                let Some(reg) = cx.try_global::<MainWindowRegistry>() else {
                    return;
                };
                if !cloak_platform::PlatformCapabilities::current()
                    .supports_dock_reopen_without_windows
                    && reg.config.allow_reopen
                    && !reg.quitting
                    && !reg.opening
                    && !cloak_desktop::spheres::chat::has_pending_dock_for_window(closed_id, cx)
                    && cx.windows().is_empty()
                {
                    handle_tray_action_if_closed(TrayAction::Quit, cx);
                }
            };
            if !cloak_platform::PlatformCapabilities::current().supports_dock_reopen_without_windows
            {
                maybe_quit_if_empty(cx);
                // Detached panels (such as Settings) close via `cx.defer` after the main window
                // closes; re-check once those deferred removals settle so no headless process
                // remains stranded on Windows or Linux.
                cx.defer(move |cx| maybe_quit_if_empty(cx));
            }
        });
        cx.set_global(MainWindowRegistry {
            config: win_cfg.clone(),
            active: None,
            opening: true,
            opening_waiters: Vec::new(),
            quitting: false,
            quit_flush_reopen_requested: false,
            pending_actions: Vec::new(),
            _close_sub: close_sub,
        });

        set_closed_window_tray_handler(Some(Arc::new(handle_tray_action_if_closed)), cx);
        let probe = (process_start, Arc::clone(&first_frame_ms));
        // AppKit may dispatch a Services request as soon as launch returns.
        if allow_reopen
            && let Some(dispatched) =
                cloak_desktop::macos_shell_bridge::init_os_bridges_and_drain_startup_widget(
                    &service,
                    launch_is_dev,
                )
        {
            cx.global_mut::<MainWindowRegistry>()
                .pending_actions
                .push(PendingWindowAction::WidgetNav(dispatched.command));
        }
        let open_task = open_main_window(win_cfg, Some(probe), cx);
        cx.spawn(async move |cx| {
            let opened = open_task.await;
            let Some(main_window) =
                cx.update(|cx| finish_open_main_window(opened, open_url, false, cx))
            else {
                return;
            };
            #[cfg(target_os = "macos")]
            cx.update(|cx| macos_automation::register(service.clone(), cx));
            if allow_reopen {
                let svc_for_widgets = service.clone();
                cx.spawn(async move |cx| {
                    while cloak_platform::next_widget_command_wakeup().await {
                        let Some(dispatched) =
                            cloak_platform::take_pending_widget_command(launch_is_dev, 30.0)
                        else {
                            continue;
                        };
                        if !cloak_platform::claim_widget_command_id(dispatched.id.as_deref()) {
                            continue;
                        }
                        if dispatched.command.requires_url_confirmation() {
                            let svc = svc_for_widgets.clone();
                            let cmd = dispatched.command;
                            let (door, snap) = cx
                                .background_executor()
                                .spawn(async move {
                                    cloak_desktop::macos_shell_bridge::apply_widget_control_command(&svc, cmd);
                                    (svc.door_gateway_snapshot(), svc.snapshot().ok())
                                })
                                .await;
                            let svc_for_pub = svc_for_widgets.clone();
                            cx.update(|cx| {
                                if let Some(s) = snap {
                                    if s.locked {
                                        cx.global_mut::<MainWindowRegistry>()
                                            .pending_actions
                                            .retain(|a| {
                                                !matches!(a, PendingWindowAction::TextService(_))
                                            });
                                    }
                                    sync_native_tray_after_lock(
                                        &door,
                                        s.locked,
                                        s.offline_session_enforced,
                                        s.security_profile,
                                        cx,
                                    );
                                }
                                if let Some((handle, view)) =
                                    cx.global::<MainWindowRegistry>().active.clone()
                                {
                                    let _ = cx.update_window(handle, |_, _, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            cloak_desktop::macos_shell_bridge::sync_after_widget_control(
                                                view,
                                                cx,
                                            );
                                        });
                                    });
                                } else {
                                    cloak_desktop::macos_shell_bridge::publish_widget_snapshot(
                                        &svc_for_pub,
                                        launch_is_dev,
                                    );
                                }
                            });
                        } else {
                            let cmd = dispatched.command;
                            cx.update(|cx| {
                                reopen_main_window(Some(PendingWindowAction::WidgetNav(cmd)), cx);
                            });
                        }
                    }
                })
                .detach();
                cx.spawn(async move |cx| {
                    while let Some(request) = cloak_platform::next_os_text_service_request().await {
                        cx.update(|cx| {
                            reopen_main_window(Some(PendingWindowAction::TextService(request)), cx);
                        });
                    }
                })
                .detach();
            }
            cx.spawn(async move |cx| {
                while let Ok(url) = open_url_rx.recv().await {
                    cx.update(|cx| reopen_main_window(Some(PendingWindowAction::Url(url)), cx));
                }
            })
            .detach();
            if allow_reopen {
                let sub = service.subscribe(64);
                let rx = sub.lock().expect("subscriber lock").wakeup_receiver();
                cx.spawn(async move |cx| {
                    while rx.recv().await.is_ok() {
                        let drained = service.drain_subscriber(&sub);
                        let has_events = !matches!(&drained, Ok(evs) if evs.is_empty());
                        if has_events
                            && !launch_is_dev
                            && cx.update(|cx| {
                                let registry = cx.global::<MainWindowRegistry>();
                                !registry.quitting && !registry.opening && registry.active.is_none()
                            })
                        {
                            cloak_desktop::macos_shell_bridge::publish_widget_snapshot(
                                &service,
                                launch_is_dev,
                            );
                        }
                        if instance_lock.has_pending_activation_signals() {
                            cx.update(|cx| {
                                if !has_live_main_window(cx) {
                                    reopen_main_window(None, cx);
                                }
                            });
                        }
                    }
                })
                .detach();
            }

            let (win_handle, ref view_entity) = main_window;
            let first_frame = || first_frame_ms.lock().ok().and_then(|g| *g);
            if !allow_reopen {
                wait_for_probe(80, 25, || first_frame().is_some()).await;
            }

            if let Some(out_path) = activation_path {
                let ready_path = out_path.with_extension("ready");
                let _ = cloak_desktop_service::domains::host_fs_ops::write_file_bytes(
                    &ready_path,
                    format!("{owner_pid}\n").as_bytes(),
                );
                let handled = wait_for_probe(160, 50, || {
                    cx.update(|cx| {
                        let host = view_entity.read(cx).host_readonly_state(cx);
                        host.last_deep_link.is_some()
                    })
                })
                .await;
                let report = cx.update(|cx| {
                    let view = view_entity.read(cx);
                    let host = view.host_readonly_state(cx);
                    SecondLaunchActivationReport {
                        single_instance_owner_pid: owner_pid,
                        second_launch_handled: handled,
                        active_sphere: view.active_sphere().id().to_owned(),
                        local_sub_tab: format!("{:?}", host.local_sub_tab),
                        last_deep_link: host.last_deep_link,
                        clean_close: true,
                    }
                });
                finish_probe(win_handle, &out_path, &report, "activation", cx);
                return;
            }

            if let Some(out_path) = bench_path {
                cx.update(|cx| cx.activate(true));
                let mut window_was_active = false;
                let _ = cx.update_window(win_handle, |_, window, cx| {
                    window.activate_window();
                    window_was_active = window.is_window_active();
                    view_entity.update(cx, |view, cx| {
                        view.select_sphere(CloakSphere::Chat, window, cx);
                        if !bench_withhold_focus {
                            let inp = view.chat_input_entity();
                            let fh = inp.focus_handle(cx);
                            window.focus(&fh, cx);
                        }
                    });
                    window.refresh();
                });
                let _ = await_one_frame(win_handle, cx).await;

                let before = cx.update(|cx| view_entity.read(cx).chat_input_value(cx));
                let before_k = before.matches('k').count();
                let _ = cx.update_window(win_handle, |_, window, cx| {
                    if let Ok(ks) = Keystroke::parse("k") {
                        let _ = window.dispatch_keystroke(ks, cx);
                    }
                });
                let (raw_input_ms, raw_post_draw_ms) =
                    measure_input_and_post_draw(win_handle, cx, process_start).await;
                let after = cx.update(|cx| view_entity.read(cx).chat_input_value(cx));
                let char_observed = after != before
                    && after.len() == before.len() + 1
                    && after.matches('k').count() == before_k + 1;
                let input_accepted_ms = raw_input_ms.filter(|_| char_observed);
                let post_draw_present_ms = raw_post_draw_ms.filter(|_| char_observed);
                if after != before {
                    let _ = cx.update_window(win_handle, |_, window, cx| {
                        let inp = view_entity.read(cx).chat_input_entity();
                        inp.update(cx, |st, cx| st.set_value(before.clone(), window, cx));
                    });
                }

                let mem_initial = sample_process_memory_mib();
                let mut sphere_switches = BTreeMap::new();
                let mut sphere_switches_post_draw = BTreeMap::new();
                for sphere in CloakSphere::ALL {
                    let t0 = Instant::now();
                    bench_step(&main_window, cx, |view, window, cx| {
                        view.select_sphere(*sphere, window, cx)
                    });
                    let (pre_ms, post_ms) = measure_input_and_post_draw(win_handle, cx, t0).await;
                    sphere_switches.insert(sphere.id().to_owned(), pre_ms);
                    sphere_switches_post_draw.insert(sphere.id().to_owned(), post_ms);
                }

                let mut total_stream_ms = 0.0_f64;
                let mut max_stream_ms = 0.0_f64;
                bench_step(&main_window, cx, |view, window, cx| {
                    view.select_sphere(CloakSphere::Chat, window, cx)
                });
                for _ in 0..40 {
                    let t0 = Instant::now();
                    bench_step(&main_window, cx, |view, _, cx| {
                        view.poll_service_and_chat(cx)
                    });
                    let dt = t0.elapsed().as_secs_f64() * 1000.0;
                    total_stream_ms += dt;
                    max_stream_ms = max_stream_ms.max(dt);
                }

                let t_open = Instant::now();
                bench_step(&main_window, cx, |view, window, cx| {
                    view.open_proposal_review("p1", window, cx)
                });
                let review_open_ms = round2(t_open.elapsed().as_secs_f64() * 1000.0);

                let t_mut = Instant::now();
                bench_step(&main_window, cx, |view, _, cx| {
                    view.trigger_p1_mutation_amount(cx)
                });
                let review_mut_ms = round2(t_mut.elapsed().as_secs_f64() * 1000.0);

                // 20 open/switch/close stability cycles yielding a real frame per transition.
                type Step = fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>);
                let transitions: [Step; 5] = [
                    |v, w, cx| v.select_sphere(CloakSphere::Local, w, cx),
                    |v, w, cx| v.select_sphere(CloakSphere::Apps, w, cx),
                    |v, w, cx| v.open_proposal_review("p3", w, cx),
                    WorkspaceWindow::close_review,
                    |v, w, cx| v.select_sphere(CloakSphere::Chat, w, cx),
                ];
                let cycles = 20u32;
                let mut cycles_frames_rendered = 0u32;
                for _ in 0..cycles {
                    for step in transitions {
                        bench_step(&main_window, cx, step);
                        if await_one_frame(win_handle, cx).await {
                            cycles_frames_rendered += 1;
                        }
                    }
                }
                smol::Timer::after(Duration::from_millis(50)).await;
                let mem_after = sample_process_memory_mib();
                let delta = |before: Option<f64>, after: Option<f64>| {
                    before.zip(after).map(|(a, b)| round2(b - a))
                };
                let elapsed = first_frame();
                let report = NativePerfBenchReport {
                    platform: std::env::consts::OS,
                    arch: std::env::consts::ARCH,
                    gpui_kit_version: "1.1.0",
                    focus_withheld_control: bench_withhold_focus,
                    window_was_active,
                    first_render_entry_ms: elapsed.map(round2),
                    usable_composer_char_observed: char_observed,
                    input_accepted_ms,
                    post_draw_present_ms,
                    usable_composer_ready_ms: post_draw_present_ms,
                    sphere_switches_ms: sphere_switches,
                    sphere_switches_post_draw_ms: sphere_switches_post_draw,
                    chat_stream_40steps_avg_ms: round2(total_stream_ms / 40.0),
                    chat_stream_40steps_max_ms: round2(max_stream_ms),
                    review_open_p1_ms: review_open_ms,
                    review_mutate_rev8_ms: review_mut_ms,
                    cycles_executed: cycles,
                    cycles_frames_rendered,
                    phys_footprint_initial_mib: mem_initial.phys_footprint_mib,
                    phys_footprint_after_cycles_mib: mem_after.phys_footprint_mib,
                    phys_footprint_delta_mib: delta(
                        mem_initial.phys_footprint_mib,
                        mem_after.phys_footprint_mib,
                    ),
                    rss_initial_mib: mem_initial.rss_mib,
                    rss_after_cycles_mib: mem_after.rss_mib,
                    rss_delta_mib: delta(mem_initial.rss_mib, mem_after.rss_mib),
                    clean_close: true,
                };
                finish_probe(win_handle, &out_path, &report, "perf bench", cx);
                return;
            }

            if let Some(out_path) = smoke_path {
                let (inbox_rows, chat_chunks) = cx.update(|cx| {
                    let v = view_entity.read(cx);
                    (v.inbox_count(cx), v.chat_chunks(cx))
                });
                let elapsed = first_frame();
                let mem = sample_process_memory_mib();
                let rss_mib = mem.rss_mib.or_else(current_process_rss_mib);
                let report = NativeWindowSmokeReport {
                    platform: std::env::consts::OS,
                    arch: std::env::consts::ARCH,
                    gpui_kit_version: "1.1.0",
                    fixture_pilot,
                    single_instance_owner_pid: owner_pid,
                    first_render_entry_observed: elapsed.is_some(),
                    first_render_entry_ms: elapsed.map(round2),
                    phys_footprint_mib: mem.phys_footprint_mib,
                    rss_mib,
                    inbox_rows,
                    chat_chunks_emitted: chat_chunks,
                    clean_close: true,
                };
                finish_probe(win_handle, &out_path, &report, "smoke window", cx);
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod launch_identity_tests {
    use super::*;

    fn empty_bundle() -> BundleContext {
        BundleContext {
            bundle_id: None,
            display_name: None,
            short_version: None,
            build_version: None,
            bundle_dir_name: None,
            manifest: serde_json::Value::Null,
            exe_dir_is_dev: false,
            helpers_dir: None,
            app_icon_path: None,
        }
    }

    #[core::prelude::v1::test]
    fn bare_debug_never_opens_production_root_and_letters_isolate_all_os() {
        let mac_prod = Path::new("/tmp/home/Library/Application Support/Regents Cloak");
        let debug_id = empty_bundle().resolve_launch_identity(true, None, None, mac_prod, "macos");
        assert!(debug_id.app.is_dev);
        assert_ne!(debug_id.default_data_dir, mac_prod);
        assert_eq!(debug_id.url_scheme, "cloak-dev");
        assert_eq!(debug_id.key_namespace, "sh.regents.cloak.dev");
        assert_eq!(debug_id.update_channel, "dev");

        let rel_id = empty_bundle().resolve_launch_identity(false, None, None, mac_prod, "macos");
        assert!(!rel_id.app.is_dev);
        assert_eq!(rel_id.default_data_dir, mac_prod);
        assert_eq!(rel_id.url_scheme, "cloak");
        assert_eq!(rel_id.update_channel, "prod");

        let mut labeled = empty_bundle();
        labeled.bundle_id = Some("sh.regents.cloak.dev.s".into());
        let mac_s = labeled.resolve_launch_identity(false, None, None, mac_prod, "macos");
        assert_eq!(
            mac_s.default_data_dir,
            Path::new("/tmp/home/Library/Application Support/Regents Cloak GPUI Dev S")
        );
        assert_eq!(mac_s.url_scheme, "cloak-dev-s");
        assert_eq!(mac_s.key_namespace, "sh.regents.cloak.dev.s");
        assert_eq!(mac_s.update_channel, "dev-s");

        let win_prod = Path::new("/tmp/localappdata/Regents/Cloak");
        let win_v = empty_bundle().resolve_launch_identity(
            false,
            Some("dev"),
            Some("v"),
            win_prod,
            "windows",
        );
        assert_eq!(
            win_v.default_data_dir,
            Path::new("/tmp/localappdata/Regents/CloakDev-V")
        );
        assert_eq!(win_v.url_scheme, "cloak-dev-v");

        let lin_prod = Path::new("/tmp/home/.local/share/regents-cloak");
        let lin_w = empty_bundle().resolve_launch_identity(
            false,
            Some("dev"),
            Some("W"),
            lin_prod,
            "linux",
        );
        assert_eq!(
            lin_w.default_data_dir,
            Path::new("/tmp/home/.local/share/regents-cloak-dev-w")
        );
        assert_eq!(lin_w.url_scheme, "cloak-dev-w");

        assert!(paths_refer_to_same_dir(mac_prod, mac_prod));
        assert!(!paths_refer_to_same_dir(
            mac_prod,
            &debug_id.default_data_dir
        ));
    }

    #[core::prelude::v1::test]
    fn url_scheme_helper_accepts_per_letter_dev_schemes_only() {
        assert_eq!(
            split_cloak_url_scheme("cloak://chat"),
            Some(("cloak", "chat"))
        );
        assert_eq!(
            split_cloak_url_scheme("cloak-dev://settings/general"),
            Some(("cloak-dev", "settings/general"))
        );
        assert_eq!(
            split_cloak_url_scheme("cloak-dev-s://oauth/orbio/callback"),
            Some(("cloak-dev-s", "oauth/orbio/callback"))
        );
        assert_eq!(
            split_cloak_url_scheme("CLOAK-DEV-V://chat"),
            Some(("CLOAK-DEV-V", "chat"))
        );
        assert!(split_cloak_url_scheme("https://example.com").is_none());
        assert!(split_cloak_url_scheme("cloak-dev-://chat").is_none());
        assert!(split_cloak_url_scheme("cloak-dev-ab://chat").is_none());
        assert!(split_cloak_url_scheme("cloak-dev-1://chat").is_none());
        assert!(is_cloak_url("cloak-dev-v://chat"));
        assert!(!is_cloak_url("cloak-other://chat"));

        #[cfg(target_os = "macos")]
        {
            use cloak_platform::macos::MacOsKeychainVault;
            let prod_v = MacOsKeychainVault::default();
            assert_eq!(
                prod_v.service_name("sh.regents.cloak.keys"),
                "sh.regents.cloak.keys"
            );
            let dev_unlabeled = MacOsKeychainVault {
                is_dev: true,
                dev_label: None,
                ..MacOsKeychainVault::default()
            };
            assert_eq!(
                dev_unlabeled.service_name("sh.regents.cloak.keys"),
                "sh.regents.cloak.keys.dev"
            );
            let dev_v = MacOsKeychainVault {
                is_dev: true,
                dev_label: Some('V'),
                ..MacOsKeychainVault::default()
            };
            assert_eq!(
                dev_v.service_name("sh.regents.cloak.keys"),
                "sh.regents.cloak.keys.dev.v"
            );
        }
    }
}
