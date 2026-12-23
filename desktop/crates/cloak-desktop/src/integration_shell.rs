//! Shared Integration / App Shell primitives reused across Work, Cloud, Private Funds,
//! Regents, Local, and Connected Apps:
//! - Posture gate evaluation (`PostureRequirement` + `check_posture`)
//! - Unified status/error notices (`UiNotices`)
//! - Shared operation lifecycle badges (`ActionPhase`: Prepared / Submitted / Confirmed / Failed)
//! - Guarded async runners (`spawn_blocking_guarded`, `spawn_bg_guarded`, `spawn_future_guarded`,
//!   `spawn_bg_apply`, `spawn_future_apply`, `spawn_await_apply`, `spawn_delay`)
//! - Single-source salted-digest 30s auto-scrubbing clipboard helper (`copy_secret_auto_scrub` +
//!   `ZeroizingClipboardDigest`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering, compiler_fence};
use std::time::Duration;

use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    OWNED_CLIPBOARD_MARKER, random_clipboard_salt, salted_clipboard_digest,
};
use cloak_ui_kit::{BreakUiMode, NoticeTone, PostureBanner, StatusPill};
use gpui_kit::{AnyElement, App, ClipboardItem, Context, Div, Task};

use crate::state::{AbortSlot, AppSession, CancelTask, GuardToken, spawn_guarded};

/// Shared status/error notice pair for any workbench or sphere panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiNotices {
    pub status: Option<String>,
    pub error: Option<String>,
}

impl UiNotices {
    pub fn succeed(&mut self, msg: impl Into<String>) {
        self.status = Some(msg.into());
        self.error = None;
    }

    pub fn fail(&mut self, msg: impl Into<String>) {
        self.status = None;
        self.error = Some(msg.into());
    }

    pub fn clear(&mut self) {
        self.status = None;
        self.error = None;
    }

    pub fn render(
        &self,
        preview: Option<(BreakUiMode, &'static str)>,
        cx: &App,
    ) -> Vec<AnyElement> {
        PostureBanner::stack(
            preview,
            self.error.clone().map(Into::into),
            self.status.clone().map(Into::into),
            cx,
        )
    }
}

/// Unified prepared -> submitted -> confirmed operation lifecycle across integrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActionPhase {
    #[default]
    Idle,
    Prepared,
    Running,
    Submitted,
    Confirmed,
    Failed,
    Cancelled,
}

impl ActionPhase {
    pub const fn badge(self) -> (&'static str, NoticeTone) {
        match self {
            Self::Idle => ("Idle", NoticeTone::Neutral),
            Self::Prepared => ("Prepared", NoticeTone::InfoBlue),
            Self::Running => ("Running", NoticeTone::InfoBlue),
            Self::Submitted => ("Submitted", NoticeTone::SecurityOrange),
            Self::Confirmed => ("Confirmed", NoticeTone::LiveGreen),
            Self::Failed => ("Failed", NoticeTone::ErrorRed),
            Self::Cancelled => ("Cancelled", NoticeTone::Neutral),
        }
    }

    pub fn pill(self, cx: &App) -> Div {
        let (label, tone) = self.badge();
        StatusPill::label(label, tone, cx)
    }
}

/// Common posture requirements checked before running an integration action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostureRequirement {
    UnlockedLocal,
    OnlineAnyCloud,
    OnlinePrivateCloud,
    OnlinePrivateCloudTor,
}

/// Evaluates `req` against `sess`, returning `Ok(())` or a plain-English refusal message.
pub fn check_posture(
    sess: &AppSession,
    req: PostureRequirement,
    action_label: &str,
) -> Result<(), String> {
    if sess.locked {
        return Err(format!("Unlock Cloak before {action_label}."));
    }
    if req == PostureRequirement::UnlockedLocal {
        return Ok(());
    }
    if sess.offline_session_enforced {
        return Err(format!("Turn off Offline Session before {action_label}."));
    }
    match req {
        PostureRequirement::UnlockedLocal => Ok(()),
        PostureRequirement::OnlineAnyCloud => {
            if sess.security_profile == SecurityProfile::LocalOnly {
                Err(format!(
                    "Switch Connections from Local only before {action_label}."
                ))
            } else {
                Ok(())
            }
        }
        PostureRequirement::OnlinePrivateCloud => {
            if sess.security_profile != SecurityProfile::PrivateCloud {
                Err(format!(
                    "Switch Connections to Normal Web before {action_label}."
                ))
            } else {
                Ok(())
            }
        }
        PostureRequirement::OnlinePrivateCloudTor => {
            if sess.security_profile != SecurityProfile::PrivateCloud {
                Err(format!(
                    "Switch Connections to Normal Web before {action_label}."
                ))
            } else if !sess.tor_available {
                Err(format!(
                    "Tor proxy is unavailable — stopped instead of falling back before {action_label}."
                ))
            } else {
                Ok(())
            }
        }
    }
}

/// Runs a blocking closure on the service Tokio pool under `spawn_guarded` with an atomic cancel flag.
pub(crate) fn spawn_cancellable_blocking<V: 'static, T: Send + 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot: &AbortSlot,
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    work: impl FnOnce(Arc<AtomicBool>) -> T + Send + 'static,
    apply: impl FnOnce(&mut V, Option<T>, &mut Context<V>) + 'static,
) -> bool {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let handle = service.runtime_bridge().handle();
    let abort: CancelTask = Box::new(move || cancel.store(true, Ordering::Release));
    spawn_guarded(
        view,
        cx,
        service,
        (slot, Some(abort)),
        current,
        async move { handle.spawn_blocking(move || work(flag)).await.ok() },
        apply,
    )
}

/// Runs a blocking closure on the service's Tokio blocking pool under [`spawn_guarded`],
/// automatically fencing generation, policy epoch, lock state, and slot cancellation.
pub fn spawn_blocking_guarded<V: 'static, T: Send + 'static>(
    view: &V,
    cx: &mut Context<V>,
    service: &DesktopService,
    slot_cancel: (&AbortSlot, Option<CancelTask>),
    current: impl Fn(&V, &App) -> Option<GuardToken> + 'static,
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> bool {
    let handle = service.runtime_bridge().handle();
    spawn_guarded(
        view,
        cx,
        service,
        slot_cancel,
        current,
        async move { handle.spawn_blocking(work).await },
        move |view, res, cx| {
            if let Ok(out) = res {
                apply(view, out, cx);
            }
        },
    )
}

/// Runs a background closure on GPUI's background executor and applies the result only when
/// `is_current(view, cx)` still holds (generation token + posture/lock guard).
pub fn spawn_bg_guarded<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl FnOnce() -> T + Send + 'static,
    is_current: impl Fn(&V, &App) -> bool + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    spawn_bg_apply(cx, work, move |view, out, cx| {
        if is_current(view, cx) {
            apply(view, out, cx);
        }
    });
}

/// Runs a background closure on GPUI's background executor and invokes `apply` on the UI thread
/// (for callers that check their entity generation/lock state inside `apply`).
pub fn spawn_bg_apply<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |weak, cx| {
        let out = cx.background_executor().spawn(async move { work() }).await;
        let _ = weak.update(cx, |view, cx| apply(view, out, cx));
    })
    .detach();
}

/// Runs a background async future on GPUI's background executor and applies the result only when
/// `is_current(view, cx)` still holds.
pub fn spawn_future_guarded<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl std::future::Future<Output = T> + Send + 'static,
    is_current: impl Fn(&V, &App) -> bool + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    spawn_future_apply(cx, work, move |view, out, cx| {
        if is_current(view, cx) {
            apply(view, out, cx);
        }
    });
}

/// Runs a background async future on GPUI's background executor and invokes `apply` on the UI thread.
pub fn spawn_future_apply<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl std::future::Future<Output = T> + Send + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |weak, cx| {
        let out = cx.background_executor().spawn(work).await;
        let _ = weak.update(cx, |view, cx| apply(view, out, cx));
    })
    .detach();
}

/// Awaits an already-spawned future/task/channel on GPUI's foreground executor and invokes `apply`.
pub fn spawn_await_apply<V: 'static, T: 'static>(
    cx: &mut Context<V>,
    fut: impl std::future::Future<Output = T> + 'static,
    apply: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |weak, cx| {
        let out = fut.await;
        let _ = weak.update(cx, |view, cx| apply(view, out, cx));
    })
    .detach();
}

/// Waits `delay` on the background timer then runs `apply` on the UI thread.
pub fn spawn_delay<V: 'static>(
    cx: &mut Context<V>,
    delay: Duration,
    apply: impl FnOnce(&mut V, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(delay).await;
        let _ = weak.update(cx, apply);
    })
    .detach();
}

/// Volatile zeroization of a byte iterator (secret buffers & salted clipboard digests).
pub fn wipe_bytes<'a>(bytes: impl IntoIterator<Item = &'a mut u8>) {
    for byte in bytes {
        // SAFETY: each byte belongs to an exclusively borrowed buffer.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Volatile zeroization of a `String` holding sensitive text.
pub fn wipe_secret_string(secret: &mut String) {
    // SAFETY: zero bytes are valid UTF-8 before clearing the length to zero.
    wipe_bytes(unsafe { secret.as_bytes_mut() });
    secret.clear();
}

/// Volatile zeroization of an `Option<String>` secret.
pub fn wipe_opt_secret(opt: &mut Option<String>) {
    if let Some(mut s) = opt.take() {
        wipe_secret_string(&mut s);
    }
}

/// Volatile zeroization of a salted clipboard digest `(salt, sha256)`.
pub fn wipe_clipboard_digest((salt, digest): &mut ([u8; 16], [u8; 32])) {
    wipe_bytes(salt.iter_mut().chain(digest));
}

/// Owned salted clipboard digest `(salt, sha256)` that always volatile-zeroizes its bytes on drop
/// (even if a caller discards the return value or cancels an armed auto-scrub timer early).
pub struct ZeroizingClipboardDigest(([u8; 16], [u8; 32]));

impl ZeroizingClipboardDigest {
    pub fn new(salt: [u8; 16], digest: [u8; 32]) -> Self {
        Self((salt, digest))
    }

    pub fn raw(&self) -> ([u8; 16], [u8; 32]) {
        self.0
    }
}

impl Drop for ZeroizingClipboardDigest {
    fn drop(&mut self) {
        wipe_clipboard_digest(&mut self.0);
    }
}

/// Clears the OS clipboard iff its text matches `target`, then wipes `target` in place.
pub fn scrub_clipboard_if_digest_matches(cx: &mut App, mut target: ([u8; 16], [u8; 32])) -> bool {
    let mut cleared = false;
    if let Some(mut cur) = cx.read_from_clipboard().and_then(|item| item.text()) {
        let mut actual = salted_clipboard_digest(&target.0, &cur);
        let matches = cloak_core::state::constant_time_eq(&actual, &target.1);
        wipe_bytes(&mut actual);
        wipe_secret_string(&mut cur);
        if matches {
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            cleared = true;
        }
    }
    wipe_clipboard_digest(&mut target);
    cleared
}

/// Copies a secret string to the OS clipboard with an opaque service marker and schedules a
/// 30-second salted-digest auto-scrub task. Returns the armed timer `Task<()>` and a
/// drop-zeroizing digest guard.
pub fn copy_secret_auto_scrub<V: 'static>(
    secret: &str,
    service: &DesktopService,
    cx: &mut Context<V>,
) -> (Task<()>, ZeroizingClipboardDigest) {
    let salt = random_clipboard_salt();
    let digest = salted_clipboard_digest(&salt, secret);
    let returned = ZeroizingClipboardDigest::new(salt, digest);
    let task_guard = ZeroizingClipboardDigest::new(salt, digest);
    cx.write_to_clipboard(ClipboardItem::new_string(secret.to_owned()));
    let _ = service.set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
    let svc = service.clone();
    let task = cx.spawn(async move |_, cx| {
        cx.background_executor()
            .timer(Duration::from_secs(30))
            .await;
        cx.update(|cx| {
            if scrub_clipboard_if_digest_matches(cx, task_guard.raw()) {
                let _ = svc.set_owned_clipboard_secret(None);
            }
        });
        drop(task_guard);
    });
    (task, returned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wallet_clear_sign_core::DisplayLocale;

    fn sample_session(
        locked: bool,
        offline: bool,
        profile: SecurityProfile,
        tor_available: bool,
    ) -> AppSession {
        AppSession {
            cursor_seq: 1,
            service_generation: 1,
            policy_epoch: 1,
            accounting_revision: 1,
            security_profile: profile,
            apps_paused: false,
            offline_session_enforced: offline,
            tor_available,
            locked,
            private_unlocked: false,
            private_unlocked_until_unix: None,
            lock_reason: None,
            os_auth_in_progress: false,
            display_locale: DisplayLocale::EnUs,
            last_announcement: String::new(),
            last_notice: None,
        }
    }

    #[test]
    fn ui_notices_transitions_and_clear() {
        let mut notices = UiNotices::default();
        notices.succeed("Saved");
        assert_eq!(notices.status.as_deref(), Some("Saved"));
        assert_eq!(notices.error, None);
        notices.fail("Denied");
        assert_eq!(notices.status, None);
        assert_eq!(notices.error.as_deref(), Some("Denied"));
        notices.clear();
        assert_eq!(notices, UiNotices::default());
    }

    #[test]
    fn action_phase_badges_cover_lifecycle() {
        assert_eq!(ActionPhase::default(), ActionPhase::Idle);
        assert_eq!(
            ActionPhase::Prepared.badge(),
            ("Prepared", NoticeTone::InfoBlue)
        );
        assert_eq!(
            ActionPhase::Submitted.badge(),
            ("Submitted", NoticeTone::SecurityOrange)
        );
        assert_eq!(
            ActionPhase::Confirmed.badge(),
            ("Confirmed", NoticeTone::LiveGreen)
        );
        assert_eq!(
            ActionPhase::Failed.badge(),
            ("Failed", NoticeTone::ErrorRed)
        );
        assert_eq!(
            ActionPhase::Cancelled.badge(),
            ("Cancelled", NoticeTone::Neutral)
        );
    }

    #[test]
    fn check_posture_enforces_lock_offline_profile_and_tor() {
        let locked = sample_session(true, false, SecurityProfile::PrivateCloud, true);
        assert!(check_posture(&locked, PostureRequirement::UnlockedLocal, "saving").is_err());

        let offline = sample_session(false, true, SecurityProfile::PrivateCloud, true);
        assert!(check_posture(&offline, PostureRequirement::UnlockedLocal, "saving").is_ok());
        assert!(check_posture(&offline, PostureRequirement::OnlineAnyCloud, "syncing").is_err());

        let local_only = sample_session(false, false, SecurityProfile::LocalOnly, true);
        assert!(check_posture(&local_only, PostureRequirement::OnlineAnyCloud, "syncing").is_err());

        let anon = sample_session(false, false, SecurityProfile::AnonCloud, true);
        assert!(check_posture(&anon, PostureRequirement::OnlineAnyCloud, "syncing").is_ok());
        assert!(check_posture(&anon, PostureRequirement::OnlinePrivateCloud, "signing").is_err());

        let priv_no_tor = sample_session(false, false, SecurityProfile::PrivateCloud, false);
        assert!(
            check_posture(
                &priv_no_tor,
                PostureRequirement::OnlinePrivateCloud,
                "signing"
            )
            .is_ok()
        );
        assert!(
            check_posture(
                &priv_no_tor,
                PostureRequirement::OnlinePrivateCloudTor,
                "sending"
            )
            .is_err()
        );

        let priv_tor = sample_session(false, false, SecurityProfile::PrivateCloud, true);
        assert!(
            check_posture(
                &priv_tor,
                PostureRequirement::OnlinePrivateCloudTor,
                "sending"
            )
            .is_ok()
        );
    }

    #[test]
    fn secret_wipe_helpers_clear_strings_and_digests() {
        let mut secret = String::from("sk-top-secret-token");
        wipe_secret_string(&mut secret);
        assert!(secret.is_empty());

        let mut opt = Some(String::from("mnemonic seed"));
        wipe_opt_secret(&mut opt);
        assert!(opt.is_none());

        let mut digest = ([0xAAu8; 16], [0x55u8; 32]);
        wipe_clipboard_digest(&mut digest);
        assert_eq!(digest, ([0u8; 16], [0u8; 32]));

        let guard = ZeroizingClipboardDigest::new([0xBBu8; 16], [0xCCu8; 32]);
        assert_eq!(guard.raw(), ([0xBBu8; 16], [0xCCu8; 32]));
        drop(guard);
    }

    #[gpui_kit::test]
    fn guarded_spawns_enforce_generation_fencing_and_clipboard_scrub(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::AppContext as _;

        #[derive(Default)]
        struct ProbeView {
            epoch: u64,
            applied: Vec<u64>,
            delayed: bool,
        }

        let dir = tempfile::TempDir::new().unwrap();
        let service = DesktopService::open_production(dir.path(), None).unwrap();
        let entity = cx.new(|_| ProbeView::default());

        // 1. Stale generation must suppress apply; current generation must apply.
        entity.update(cx, |v, cx| {
            v.epoch = 1;
            let stale_epoch = v.epoch;
            spawn_bg_guarded(
                cx,
                || 11u64,
                move |view, _| view.epoch == stale_epoch,
                |view, out, _| view.applied.push(out),
            );
            v.epoch = 2;
            let live_epoch = v.epoch;
            spawn_bg_guarded(
                cx,
                || 22u64,
                move |view, _| view.epoch == live_epoch,
                |view, out, _| view.applied.push(out),
            );
            spawn_future_guarded(
                cx,
                async { 33u64 },
                move |view, _| view.epoch == live_epoch,
                |view, out, _| view.applied.push(out),
            );
            spawn_delay(cx, Duration::from_millis(1), |view, _| {
                view.delayed = true;
            });
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(5));
        cx.run_until_parked();

        entity.read_with(cx, |v, _| {
            assert!(!v.applied.contains(&11), "stale spawn_bg_guarded applied");
            assert!(v.applied.contains(&22), "current spawn_bg_guarded missed");
            assert!(
                v.applied.contains(&33),
                "current spawn_future_guarded missed"
            );
            assert!(v.delayed, "spawn_delay did not fire");
        });

        // 2. `copy_secret_auto_scrub` scrubs matching secret and preserves unrelated user clipboard.
        let (timer, guard) = entity.update(cx, |_, cx| {
            copy_secret_auto_scrub("sk-secret-alpha", &service, cx)
        });
        let raw = guard.raw();
        let initial_clip = cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()));
        assert_eq!(initial_clip.as_deref(), Some("sk-secret-alpha"));

        // Unrelated user copy must NOT be scrubbed by our digest.
        cx.update(|cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("user-unrelated-text".into()));
            assert!(!scrub_clipboard_if_digest_matches(cx, raw));
            assert_eq!(
                cx.read_from_clipboard().and_then(|i| i.text()).as_deref(),
                Some("user-unrelated-text")
            );
            // Restoring exact secret matches digest and clears clipboard cleanly.
            cx.write_to_clipboard(ClipboardItem::new_string("sk-secret-alpha".into()));
            assert!(scrub_clipboard_if_digest_matches(cx, raw));
            let cleared = cx.read_from_clipboard().and_then(|i| i.text());
            assert!(
                cleared.as_deref().unwrap_or_default().is_empty(),
                "expected empty clipboard after scrub, got {cleared:?}"
            );
        });
        drop(timer);
        drop(guard);

        // 3. Armed 30s auto-scrub timer clears matching clipboard automatically.
        let (auto_timer, auto_guard) = entity.update(cx, |_, cx| {
            copy_secret_auto_scrub("sk-secret-beta", &service, cx)
        });
        cx.executor().advance_clock(Duration::from_secs(31));
        cx.run_until_parked();
        let after_timer = cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()));
        assert!(
            after_timer.as_deref().unwrap_or_default().is_empty(),
            "30s auto-scrub timer did not clear secret: {after_timer:?}"
        );
        drop(auto_timer);
        drop(auto_guard);
    }
}
