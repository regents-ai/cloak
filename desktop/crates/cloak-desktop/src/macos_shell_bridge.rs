//! Cross-OS shell bridge for macOS Services (`Ask Cloak Privately`, `Scrub Secrets with Cloak`,
//! `Rewrite Privately with Cloak`) and two-way Widget / Control Center synchronization.
//!
//! Uses only unconditional cross-OS functions from `cloak-platform` so Windows and Linux compile
//! cleanly with zero raw `#[cfg(target_os = ...)]` branches in `cloak-desktop`.

use crate::workspace::WorkspaceWindow;
use cloak_core::CoverLiveState;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::workspace_agent::runtime::chat_route_uses_tor;
use cloak_desktop_service::service::{DesktopService, DoorGatewayConfig, DoorGatewaySnapshot};
use cloak_platform::chrome::ShellCommand;
use cloak_platform::{
    DispatchedWidgetCommand, OsTextServiceRequest, WidgetCommandKind, WidgetSnapshotPayload,
    claim_widget_command_id, ensure_widget_url_token, parse_authenticated_widget_action_url,
    register_os_text_services, register_widget_command_observer, reload_os_widgets_and_controls,
    shutdown_os_text_services, shutdown_widget_command_observer, take_pending_widget_command,
    write_widget_snapshot,
};
use gpui_kit::{Context, Window};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REWRITE_SERVICE_PROMPT: &str = "Fix any issues and rewrite clearly:";
const WIDGET_TELEMETRY_DEBOUNCE: Duration = Duration::from_millis(500);

static LAST_PUBLISHED_WIDGET: Mutex<Option<(WidgetSnapshotPayload, Instant)>> = Mutex::new(None);

fn commit_widget_snapshot(is_dev: bool, payload: WidgetSnapshotPayload, urgent: bool) {
    if is_dev {
        return;
    }
    let now = Instant::now();
    let mut slot = LAST_PUBLISHED_WIDGET
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some((prev, at)) = slot.as_ref() {
        if *prev == payload {
            return;
        }
        let posture_changed = prev.phase_raw != payload.phase_raw
            || prev.phase_title != payload.phase_title
            || prev.active_mode != payload.active_mode
            || prev.cover_enabled != payload.cover_enabled
            || prev.local_ready != payload.local_ready
            || prev.serving_active != payload.serving_active;
        if !urgent
            && !posture_changed
            && now.saturating_duration_since(*at) < WIDGET_TELEMETRY_DEBOUNCE
        {
            return;
        }
    }
    *slot = Some((payload.clone(), now));
    drop(slot);
    write_widget_snapshot(is_dev, &payload);
    reload_os_widgets_and_controls(is_dev);
}

fn build_widget_snapshot_from_door(
    door: &DoorGatewaySnapshot,
    locked: bool,
    offline: bool,
    route: &str,
    local_ready: bool,
    via_tor: bool,
) -> WidgetSnapshotPayload {
    let offline = offline || door.offline_session_enforced;
    let active_mode = match route {
        _ if locked => "local",
        "near" => "near",
        "zkapi" => "v",
        "local" | "external_local" => "local",
        _ => "token",
    };
    let inactive = if locked {
        Some(("paused", "Locked"))
    } else if offline {
        Some(("paused", "Offline"))
    } else if !door.security_profile.allows_any_cloud() {
        Some(("paused", "Local only"))
    } else if door.paused || door.suspended || !door.enabled {
        Some(("paused", "Paused"))
    } else if door.last_error.is_some() || door.policy_error.is_some() {
        Some(("needsAttention", "Needs attention"))
    } else if !door.running {
        Some(("preparing", "Starting…"))
    } else {
        None
    };
    let cover = &door.cover_traffic;
    // The shared widget treats "running" as a Tor claim. Its other active
    // state keeps Pause available while the listener is on without Tor.
    let (phase_raw, phase_title) = inactive.unwrap_or(match (via_tor, cover.tor_available) {
        (true, true) => ("running", "Running"),
        (true, false) => ("needsAttention", "Tor disconnected"),
        (false, _) if route == "external_local" => ("preparing", "Local server"),
        (false, true) if active_mode == "local" => ("running", "Local"),
        (false, false) if active_mode == "local" => ("preparing", "Local"),
        (false, _) => ("preparing", "Direct connection"),
    });
    WidgetSnapshotPayload {
        phase_raw: phase_raw.to_owned(),
        phase_title: phase_title.to_owned(),
        start_step_title: None,
        cover_enabled: inactive.is_none()
            && cover.tor_available
            && cover.effective_enabled
            && cover.live_state == CoverLiveState::Active,
        active_mode: active_mode.to_owned(),
        local_ready: !locked && route == "local" && local_ready,
        anon_v_expiry_days: None,
        serving_active: None,
        serving_model: None,
        serving_tps: None,
        serving_requests: None,
    }
}

/// Publishes the live operational status snapshot to the shared macOS widget App Group and
/// requests a WidgetKit timeline refresh (no-op for dev builds and non-macOS hosts).
pub fn publish_widget_snapshot(service: &DesktopService, is_dev: bool) {
    publish_snapshot_for_window(service, is_dev, None);
}

pub(crate) fn publish_snapshot_for_window(
    service: &DesktopService,
    is_dev: bool,
    window: Option<&Context<WorkspaceWindow>>,
) {
    let snap = service.snapshot().ok();
    let locked = snap.as_ref().is_none_or(|s| s.locked);
    if locked {
        cloak_platform::macos_services::clear_pending_os_text_service_requests();
    }
    if is_dev {
        return;
    }
    let door = service.door_gateway_snapshot();
    let offline = snap.as_ref().is_some_and(|s| s.offline_session_enforced);
    let (route, local_ready) = service.workspace_chat_route_status();
    let ready = !locked && (local_ready || service.cached_apple_foundation_ready());
    let via_tor = !locked
        && chat_route_uses_tor(
            &route,
            door.security_profile,
            &service.door_route_settings(),
        );
    let mut payload =
        build_widget_snapshot_from_door(&door, locked, offline, &route, ready, via_tor);
    #[cfg(feature = "pack-p2p-serving")]
    if !locked && !offline && !door.suspended && !door.offline_session_enforced {
        payload.serving_active =
            window.and_then(|cx| crate::spheres::work::darkbloom_serving(cx.entity_id(), cx));
    }
    #[cfg(not(feature = "pack-p2p-serving"))]
    let _ = window;
    if !locked {
        let now = chrono::Utc::now().timestamp().max(0) as u64;
        payload.anon_v_expiry_days = service
            .zkapi_deposit_snapshot()
            .deposit_expires
            .map(|expiry| (expiry.saturating_sub(now) / 86_400) as i64);
    }
    commit_widget_snapshot(is_dev, payload, locked);
}

/// Lightweight variant used when only the door snapshot and lock state are in scope.
pub fn publish_widget_snapshot_after_lock(
    door: &DoorGatewaySnapshot,
    locked: bool,
    offline: bool,
    is_dev: bool,
) {
    if locked {
        cloak_platform::macos_services::clear_pending_os_text_service_requests();
    }
    // Unlocked callers publish the full snapshot, including the current chat route.
    if is_dev || !locked {
        return;
    }
    let payload = build_widget_snapshot_from_door(door, locked, offline, "local", false, false);
    commit_widget_snapshot(is_dev, payload, true);
}

/// Applies a background widget/Control Center operational command against `DesktopService`.
/// Returns true for controls, including refusals. The caller then publishes the latest
/// snapshot once, with the active window's status when available.
pub fn apply_widget_control_command(service: &DesktopService, cmd: WidgetCommandKind) -> bool {
    if !cmd.requires_url_confirmation() {
        return false;
    }
    let Ok(snap) = service.snapshot() else {
        return true;
    };
    if snap.locked {
        return true;
    }
    let allows_cloud = !snap.offline_session_enforced
        && !matches!(snap.security_profile, SecurityProfile::LocalOnly);
    let door = service.door_gateway_snapshot();
    let running_or_starting =
        allows_cloud && !door.paused && !door.suspended && (door.running || door.enabled);

    match cmd {
        WidgetCommandKind::Start => {
            if allows_cloud {
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    enabled: Some(true),
                    paused: Some(false),
                    ..Default::default()
                });
            }
        }
        WidgetCommandKind::Pause => {
            let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                paused: Some(true),
                ..Default::default()
            });
        }
        WidgetCommandKind::ToggleTor => {
            if running_or_starting {
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    paused: Some(true),
                    ..Default::default()
                });
            } else if allows_cloud {
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    enabled: Some(true),
                    paused: Some(false),
                    ..Default::default()
                });
            }
        }
        WidgetCommandKind::EnableCover => {
            if allows_cloud {
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    cover_traffic: Some(true),
                    ..Default::default()
                });
            }
        }
        WidgetCommandKind::DisableCover => {
            if !door.cover_traffic.required_by_policy {
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    cover_traffic: Some(false),
                    ..Default::default()
                });
            }
        }
        WidgetCommandKind::ToggleCover => {
            if allows_cloud && !door.cover_traffic.required_by_policy {
                let next = !door.cover_traffic.configured_enabled;
                let _ = service.door_gateway_apply_config(DoorGatewayConfig {
                    cover_traffic: Some(next),
                    ..Default::default()
                });
            }
        }
        _ => return false,
    }
    true
}

fn is_ui_blocked_for_external_dispatch(
    service: &DesktopService,
    view: &WorkspaceWindow,
    cx: &Context<WorkspaceWindow>,
) -> bool {
    view.session.read(cx).locked
        || !service.snapshot().is_ok_and(|s| !s.locked)
        || view.onboarding.modal_open
        || view.is_any_break_ui_active(cx)
}

/// Routes a foreground widget/Control Center navigation command onto an open `WorkspaceWindow`.
pub fn route_widget_navigation_command(
    cmd: WidgetCommandKind,
    service: &DesktopService,
    view: &mut WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> bool {
    if is_ui_blocked_for_external_dispatch(service, view, cx) {
        cx.activate(true);
        window.activate_window();
        return false;
    }
    let Ok(snap) = service.snapshot() else {
        return false;
    };
    cx.activate(true);
    window.activate_window();
    let allows_cloud = !snap.offline_session_enforced
        && !matches!(snap.security_profile, SecurityProfile::LocalOnly);

    match cmd {
        WidgetCommandKind::NewChat | WidgetCommandKind::NewLocalChat => {
            view.dispatch_shell_command(ShellCommand::NewLocalChat, window, cx)
        }
        WidgetCommandKind::NewNearChat
        | WidgetCommandKind::NewTokenChat
        | WidgetCommandKind::NewAnonChat => {
            let route_id = match cmd {
                WidgetCommandKind::NewNearChat => "near",
                WidgetCommandKind::NewTokenChat => "tempo",
                WidgetCommandKind::NewAnonChat => "zkapi",
                _ => "local",
            };
            let catalog = service.workspace_route_catalog();
            let allowed = catalog
                .iter()
                .find(|r| r.route_id == route_id)
                .filter(|r| r.is_allowed(snap.security_profile, snap.offline_session_enforced));
            let Some(route) = allowed else {
                view.push_session_notice(
                    "That chat mode is unavailable under your current privacy settings.".into(),
                    cx,
                );
                return false;
            };
            if !view.dispatch_shell_command(ShellCommand::NewLocalChat, window, cx) {
                return false;
            }
            if let Some(model) = route.models.first() {
                let _ = service.workspace_request_route_change_with_id(
                    route_id,
                    Some(model.id),
                    model.display_name,
                    true,
                );
                view.refresh_all_stores(cx);
            }
            true
        }
        WidgetCommandKind::OpenFunds => {
            let link = if allows_cloud {
                "cloak://cloud/wallets"
            } else {
                "cloak://settings/general"
            };
            view.apply_deep_link(link, window, cx)
        }
        WidgetCommandKind::OpenTour => {
            if !view.is_onboarding_open() {
                view.replay_onboarding_and_tour(window, cx);
            }
            true
        }
        WidgetCommandKind::OpenSettings => view.present_settings(window, cx),
        WidgetCommandKind::OpenServing => {
            view.apply_deep_link("cloak://work/darkbloom", window, cx)
        }
        _ => false,
    }
}

/// Intercepts `cloak://action/<cmd>?t=<token>&id=<uuid>` URLs from `CloakWidgets.appex`.
/// Returns `None` if `raw_url` is not a widget action URL so normal deep-link routing continues.
pub fn handle_authenticated_widget_url(
    raw_url: &str,
    is_dev: bool,
    service: &DesktopService,
    view: &mut WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Option<bool> {
    let (dispatched, token_valid) = parse_authenticated_widget_action_url(raw_url, is_dev)?;
    if !token_valid {
        view.push_session_notice(
            "Blocked an unauthenticated external Cloak action link.".into(),
            cx,
        );
        return Some(false);
    }
    if !claim_widget_command_id(dispatched.id.as_deref()) {
        return Some(true);
    }
    if apply_widget_control_command(service, dispatched.command) {
        sync_after_widget_control(view, cx);
        return Some(true);
    }
    let ok = route_widget_navigation_command(dispatched.command, service, view, window, cx);
    publish_snapshot_for_window(service, is_dev, Some(cx));
    Some(ok)
}

/// Handles a macOS Services text-selection request (`Ask Cloak Privately` or
/// `Rewrite Privately with Cloak`) by opening Quick Bar with the selection attached.
/// Scoped strictly to an unlocked, non-onboarding session; discards stale selections when
/// locked or restricted instead of applying them behind onboarding or across a lock.
pub fn handle_text_service_request(
    request: OsTextServiceRequest,
    service: &DesktopService,
    view: &mut WorkspaceWindow,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    cx.activate(true);
    window.activate_window();
    if is_ui_blocked_for_external_dispatch(service, view, cx) {
        cloak_platform::macos_services::clear_pending_os_text_service_requests();
        if !view.session.read(cx).locked
            && service.snapshot().is_ok_and(|s| !s.locked)
            && view.onboarding.modal_open
        {
            view.push_session_notice(
                "Finish Cloak setup before sending selected text to Quick Bar.".into(),
                cx,
            );
        }
        return;
    }
    match request {
        OsTextServiceRequest::AskPrivately { selected_text } => {
            view.open_quick_bar_with_selection(selected_text, None, window, cx);
        }
        OsTextServiceRequest::RewritePrivately { selected_text } => {
            view.open_quick_bar_with_selection(
                selected_text,
                Some(REWRITE_SERVICE_PROMPT),
                window,
                cx,
            );
        }
    }
}

/// Registers OS text Services, ensures the widget App Group token, registers the Darwin widget
/// command observer, and drains any pending widget command queued while Cloak was closed.
pub fn init_os_bridges_and_drain_startup_widget(
    service: &DesktopService,
    is_dev: bool,
) -> Option<DispatchedWidgetCommand> {
    let svc_for_scrub = service.clone();
    let svc_for_ready = service.clone();
    register_os_text_services(
        Arc::new(move |text| {
            if !svc_for_scrub.snapshot().is_ok_and(|s| !s.locked) {
                return Err("Unlock Cloak before scrubbing secrets with Cloak.");
            }
            Ok(cloak_core::PrivacyShield::scrub_secrets(text))
        }),
        Arc::new(move || {
            if !svc_for_ready.snapshot().is_ok_and(|s| !s.locked) {
                return Err("Unlock Cloak before sending text to Cloak.");
            }
            Ok(())
        }),
    );
    ensure_widget_url_token(is_dev);
    register_widget_command_observer(is_dev);

    // Drain any command written by a widget or Control Center toggle before Cloak opened.
    let mut deferred_nav = None;
    if let Some(dispatched) = take_pending_widget_command(is_dev, 300.0)
        && claim_widget_command_id(dispatched.id.as_deref())
        && !apply_widget_control_command(service, dispatched.command)
    {
        deferred_nav = Some(dispatched);
    }
    publish_widget_snapshot(service, is_dev);
    deferred_nav
}

/// Refreshes workspace stores, native tray, and widget snapshot on an open main window
/// after a background widget or Control Center control command completes.
pub fn sync_after_widget_control(view: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>) {
    view.refresh_all_stores(cx);
    cx.notify();
}

/// Tears down OS text Services and Darwin widget observers cleanly on quit.
pub fn shutdown_os_bridges() {
    shutdown_os_text_services();
    shutdown_widget_command_observer();
}
