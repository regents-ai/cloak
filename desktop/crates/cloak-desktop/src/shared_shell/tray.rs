//! Shared native tray state, app icon visibility control, and app-level tray action dispatch.

use cloak_platform::{
    NativeTrayHandle, PlatformCapabilities, TrayAction, TrayMenuState, TrayStatus,
};
use gpui_kit::{ActivationPolicy, App, BorrowAppContext as _, Global, Task};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AppIconVisibility {
    DockAndMenuBar,
    MenuBarOnly,
    DockOnly,
}

struct NativeTrayGlobal {
    icons: AppIconVisibility,
    handle: Option<Arc<NativeTrayHandle>>,
    status: TrayStatus,
    last_state: Option<TrayMenuState>,
    _task: Option<Task<()>>,
}

impl Global for NativeTrayGlobal {}

struct AppTrayDispatcherGlobal(fn(TrayAction, &mut App));

impl Global for AppTrayDispatcherGlobal {}

pub(crate) fn register_app_tray_dispatcher(handler: fn(TrayAction, &mut App), cx: &mut App) {
    cx.set_global(AppTrayDispatcherGlobal(handler));
}

pub(crate) fn dispatch_app_tray_action(action: TrayAction, cx: &mut App) {
    if let Some(handler) = cx.try_global::<AppTrayDispatcherGlobal>().map(|g| g.0) {
        handler(action, cx);
    }
}

pub(crate) fn has_native_tray(cx: &App) -> bool {
    cx.has_global::<NativeTrayGlobal>()
}

pub(crate) fn install_native_tray(
    handle: Arc<NativeTrayHandle>,
    status: TrayStatus,
    initial_state: TrayMenuState,
    task: Task<()>,
    cx: &mut App,
) {
    cx.set_global(NativeTrayGlobal {
        icons: AppIconVisibility::DockAndMenuBar,
        handle: Some(handle),
        status,
        last_state: Some(initial_state),
        _task: Some(task),
    });
}

pub(crate) fn voice_indicator(cx: &App) -> Option<Arc<NativeTrayHandle>> {
    let tray = cx.try_global::<NativeTrayGlobal>()?.handle.as_ref()?;
    if tray.voice_level(Some(0)) {
        Some(tray.clone())
    } else {
        tray.voice_level(None);
        None
    }
}

pub(crate) fn native_tray_status(cx: &App) -> Option<TrayStatus> {
    cx.try_global::<NativeTrayGlobal>()
        .map(|g| g.status.clone())
}

pub(crate) fn native_tray_profile_label(cx: &App) -> String {
    cx.try_global::<NativeTrayGlobal>()
        .and_then(|g| g.last_state.as_ref().map(|s| s.profile_label.clone()))
        .unwrap_or_default()
}

pub(crate) fn apply_native_tray_state(next: TrayMenuState, cx: &mut App) {
    let handle = cx.update_global::<NativeTrayGlobal, Option<Arc<NativeTrayHandle>>>(|g, _| {
        if g.last_state.as_ref() == Some(&next) {
            return None;
        }
        g.last_state = Some(next.clone());
        g.handle.clone()
    });
    if let Some(h) = handle {
        h.update(&next);
    }
}

pub(crate) fn apply_app_icons(icons: AppIconVisibility, cx: &mut App) {
    if !PlatformCapabilities::current().app_icon_visibility_control {
        return;
    }
    let Some(tray) = cx.try_global::<NativeTrayGlobal>() else {
        return;
    };
    if tray.icons == icons || !matches!(tray.status, TrayStatus::Attached { .. }) {
        return;
    }
    let Some(handle) = &tray.handle else { return };
    handle.set_visible(icons != AppIconVisibility::DockOnly);
    let was_accessory = tray.icons == AppIconVisibility::MenuBarOnly;
    cx.global_mut::<NativeTrayGlobal>().icons = icons;
    if icons == AppIconVisibility::MenuBarOnly {
        cx.set_activation_policy(ActivationPolicy::Accessory);
    } else if was_accessory {
        cx.set_activation_policy(ActivationPolicy::Regular);
        cx.activate(true);
    }
}

pub(crate) fn teardown_native_tray(cx: &mut App) {
    if cx.has_global::<NativeTrayGlobal>() {
        cx.update_global::<NativeTrayGlobal, _>(|g, _| {
            g._task = None;
            g.handle = None;
            g.last_state = None;
        });
    }
}
