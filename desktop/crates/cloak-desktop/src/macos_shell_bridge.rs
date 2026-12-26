//! macOS Services use the same Quick Bar and lock state as the desktop.
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::service::DesktopService;
use cloak_platform::{OsTextServiceRequest, register_os_text_services};
use gpui_kit::{Context, Window};
use std::sync::Arc;

const REWRITE_SERVICE_PROMPT: &str = "Fix any issues and rewrite clearly:";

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

pub fn register_services(service: &DesktopService) {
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
}
