//! Keep verification feedback local to the lock screen. Never show private session notices here.

use super::WorkspaceWindow;
use cloak_desktop_service::LifecycleEvent;
use cloak_ui_kit::{Btn, EmptyState, Format, LucideIcon, ThemeTokens};
use gpui_kit::component::Sizable as _;
use gpui_kit::*;

impl WorkspaceWindow {
    pub(crate) fn cancel_pending_presence_task(&mut self, cx: Option<&mut Context<Self>>) {
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        self.pending_presence_task = None;
        self.unlock_failed = false;
        if let Some(cx) = cx
            && let Ok(snap) = self.service.snapshot()
        {
            self.session.update(cx, |s, cx| {
                s.os_auth_in_progress = snap.os_auth_in_progress;
                cx.notify();
            });
        }
    }

    pub(crate) fn request_verified_unlock(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "fixture-pilot"))]
        if self.service.is_fixture_mode() {
            let _ = self
                .service
                .handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
            self.refresh_all_stores(cx);
            cx.notify();
            return;
        }
        if self.session.read(cx).os_auth_in_progress || self.pending_presence_task.is_some() {
            return;
        }
        let expected_gen = self.session.read(cx).service_generation;
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_gen = self.presence_request_gen;
        self.unlock_failed = false;
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            s.last_notice = Some("Confirm your identity to unlock Regents Cloak…".into());
            cx.notify();
        });
        cx.notify();
        let rx = self.service.request_owner_presence_async(
            "Confirm it is you to unlock Regents Cloak.",
            expected_gen,
        );
        self.pending_presence_task = Some(cx.spawn(async move |weak, cx| {
            let res = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                if this.presence_request_gen != my_gen {
                    return;
                }
                this.pending_presence_task = None;
                let msg = match res {
                    Ok(Ok(p)) => this
                        .service
                        .handle_lifecycle_event(LifecycleEvent::UnlockWithVerifiedPresence(p))
                        .map_or_else(|e| e.to_string(), |a| a.message),
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "Owner authentication did not complete.".into(),
                };
                this.session.update(cx, |s, cx| {
                    s.os_auth_in_progress = false;
                    s.last_notice = Some(msg);
                    cx.notify();
                });
                this.refresh_all_stores(cx);
                this.unlock_failed = this.session.read(cx).locked;
                cx.notify();
            });
        }));
    }

    pub(super) fn render_unlock(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.session.read(cx);
        let mut reason = s
            .lock_reason
            .clone()
            .unwrap_or_else(|| "Locked. Re-authenticate to continue.".into());
        if self.unlock_failed {
            // The general notice may contain private information. Only show unlock feedback.
            reason = if self.service.platform_capabilities().is_linux() {
                "Couldn’t verify your identity. Check that a Polkit authentication agent is running.".into()
            } else {
                "Identity verification didn’t finish. Try again.".into()
            };
        }
        if let Some(hint) = self.onboarding.pending_unlock_hint() {
            reason.push(' ');
            reason.push_str(hint);
        }
        let busy = s.os_auth_in_progress;
        let unlock = Btn::v_primary(
            "wallet-unlock-btn",
            Format::pick(busy, "Authenticating…", "Unlock Cloak"),
            busy,
            Self::request_verified_unlock,
            cx,
        )
        .small();
        EmptyState::new("workspace-lock-curtain", "Cloak is locked", reason)
            .icon(LucideIcon::Lock)
            .centered()
            .action(unlock)
            .render(cx)
            .size_full()
            .bg(ThemeTokens::of(cx).canvas)
            .border_0()
            .into_any_element()
    }
}
