//! Keep verification feedback local to the unlock screen. Never show private session notices here.

use std::time::Duration;

use super::WorkspaceWindow;
use crate::spheres::settings::Presentation;
use crate::state::CloakSphere;
use cloak_desktop_service::LifecycleEvent;
use cloak_ui_kit::{Btn, EmptyState, Format, LucideIcon, ThemeTokens};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;

pub(crate) struct PrivateUnlockState {
    pub(crate) last_non_private: CloakSphere,
    until_unix: Option<i64>,
    task: Option<Task<()>>,
}

impl PrivateUnlockState {
    pub(crate) fn new(initial: CloakSphere) -> Self {
        Self {
            last_non_private: initial,
            until_unix: None,
            task: None,
        }
    }

    pub(crate) fn clear_timer(&mut self) {
        self.until_unix = None;
        self.task = None;
    }
}

impl WorkspaceWindow {
    pub(crate) fn sync_private_unlock_expiry_timer(
        &mut self,
        until_unix: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if self.private_unlock.until_unix == until_unix {
            return;
        }
        self.private_unlock.until_unix = until_unix;
        self.private_unlock.task = None;
        let Some(until) = until_unix else {
            return;
        };
        let now = chrono::Utc::now().timestamp();
        let wait_secs = until.saturating_sub(now).max(1) as u64;
        self.private_unlock.task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(wait_secs))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.private_unlock.until_unix != Some(until) {
                    return;
                }
                this.private_unlock.clear_timer();
                if this.service.expire_private_unlock_if_due() {
                    this.teardown_private_funds_on_leave(cx);
                }
                this.refresh_all_stores(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn on_window_activated_check_private_unlock(&mut self, cx: &mut Context<Self>) {
        if self.service.expire_private_unlock_if_due() {
            self.teardown_private_funds_on_leave(cx);
            self.refresh_all_stores(cx);
            cx.notify();
        }
    }

    pub(super) fn sync_locked_window_title(
        &mut self,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.last_locked_title_cleared == locked {
            return;
        }
        self.last_locked_title_cleared = locked;
        if locked {
            window.set_window_title("Cloak");
            window.close_all_dialogs(cx);
        } else {
            let title = cx
                .try_global::<crate::updater::AppBundleIdentity>()
                .map(|id| id.display_name.clone())
                .unwrap_or_else(|| "Cloak".into());
            window.set_window_title(&title);
            window.focus(&self.window_focus, cx);
            if matches!(self.settings_presentation, Presentation::AfterUnlock) {
                cx.defer_in(window, |ws, w, cx| {
                    ws.show_settings_window(w, cx);
                });
            }
            if self.onboarding.has_pending_after_unlock() {
                cx.defer_in(window, |ws, w, cx| {
                    ws.resume_onboarding_after_unlock(w, cx);
                });
            }
        }
    }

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

    pub(crate) fn skip_private_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pending_presence_task(Some(cx));
        self.unlock_failed = false;
        if self.return_link.as_ref().is_some_and(|(_, dest)| {
            crate::shared_shell::destination_sphere(dest) != Some(CloakSphere::PrivateFunds)
        }) && self.follow_return_link(window, cx)
        {
            return;
        }
        let last = self.private_unlock.last_non_private;
        let fallback = if last == CloakSphere::PrivateFunds || self.is_sphere_hidden(last, cx) {
            CloakSphere::Chat
        } else {
            last
        };
        self.select_sphere(fallback, window, cx);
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
        let unlock_target = if self.session.read(cx).locked {
            "Cloak and Private Money"
        } else {
            "Private Money"
        };
        self.presence_request_gen = self.presence_request_gen.saturating_add(1);
        let my_gen = self.presence_request_gen;
        self.unlock_failed = false;
        self.session.update(cx, |s, cx| {
            s.os_auth_in_progress = true;
            s.last_notice = Some(format!("Confirm your identity to unlock {unlock_target}…"));
            cx.notify();
        });
        cx.notify();
        let rx = self.service.request_owner_presence_async(
            format!("Confirm your identity to unlock {unlock_target}."),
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
                this.unlock_failed = this.session.read(cx).private_locked();
                cx.notify();
            });
        }));
    }

    fn unlock_failure_message(&self) -> String {
        if self.service.platform_capabilities().is_linux() {
            "Couldn’t verify your identity. Check that a Polkit authentication agent is running."
                .into()
        } else {
            "Identity verification didn’t finish. Try again.".into()
        }
    }

    pub(crate) fn render_private_unlock(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.session.read(cx);
        let reason = if self.unlock_failed {
            self.unlock_failure_message()
        } else {
            "Verify your identity to access Private Money. Stays unlocked for 60 minutes.".into()
        };
        let busy = s.os_auth_in_progress;
        let unlock = Btn::v_primary(
            "wallet-unlock-btn",
            Format::pick(busy, "Authenticating…", "Unlock Private"),
            busy,
            Self::request_verified_unlock,
            cx,
        )
        .small();
        let skip = Btn::v_win(
            "private-unlock-skip-btn",
            "Skip",
            Btn::Ghost,
            false,
            Self::skip_private_unlock,
            cx,
        )
        .small();
        EmptyState::new("private-lock-curtain", "Unlock Private", reason)
            .icon(LucideIcon::Lock)
            .centered()
            .action(Btn::pair(unlock, skip))
            .render(cx)
            .size_full()
            .bg(ThemeTokens::of(cx).canvas)
            .border_0()
            .into_any_element()
    }

    pub(super) fn render_unlock(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.session.read(cx);
        let mut reason = if self.unlock_failed {
            self.unlock_failure_message()
        } else {
            s.lock_reason
                .clone()
                .unwrap_or_else(|| "Locked. Verify your identity to continue.".into())
        };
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
