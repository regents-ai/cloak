//! Pure GPUI state, generation-fenced lifecycle observer, and window hooks for the signed
//! auto-updater. All HTTP, signature verification, disk staging, and OS installer execution
//! live in `cloak_desktop_service::domains::updater`.

use crate::shared_shell::is_headless_cli_probe;
use crate::workspace::WorkspaceWindow;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_desktop_service::domains::updater::{
    InstallAction, download_and_verify_release, fetch_and_compare_updates, format_display_version,
    launch_verified_installer, validate_staged_update_path,
};
#[cfg(test)]
use cloak_desktop_service::domains::updater::{
    LinuxUpdateArtifact, classify_linux_update_artifact,
};
pub use cloak_desktop_service::domains::updater::{
    MACOS_BETA_APPCAST_URL, MACOS_STABLE_APPCAST_URL, PINNED_MACOS_SPARKLE_PUBKEY,
    RELEASES_PAGE_URL, SignatureKind, UpdateChannel, UpdateEvent, UpdateRelease, UpdaterSnapshot,
    UpdaterState, VerifiedUpdate, WINDOWS_BETA_FEED_URL, WINDOWS_STABLE_FEED_URL, is_newer_release,
    parse_appcast_xml, parse_tauri_update_json, validate_https_url,
    verify_sparkle_ed25519_with_key,
};
use cloak_platform::{PlatformCapabilities, evaluate_signed_updater_gate};
use cloak_ui_kit::Format;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Launch-time bundle identity published by `main.rs` as a GPUI `Global`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppBundleIdentity {
    pub bundle_id: String,
    pub display_name: String,
    pub dev_letter: Option<char>,
    pub is_dev: bool,
    pub short_version: String,
    pub build_version: String,
}

impl Global for AppBundleIdentity {}

impl AppBundleIdentity {
    pub fn display_version(&self) -> String {
        format_display_version(&self.short_version, Some(&self.build_version))
    }

    pub fn fallback_from_env() -> Self {
        let is_dev = cfg!(debug_assertions)
            || std::env::var("CLOAK_CHANNEL")
                .ok()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("dev"));
        let version = option_env!("CLOAK_APP_VERSION")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(env!("CARGO_PKG_VERSION"));
        Self {
            bundle_id: Format::pick(is_dev, "sh.regents.cloak.dev", "sh.regents.cloak").into(),
            display_name: Format::pick(is_dev, "Cloak Dev", "Regents Cloak").into(),
            dev_letter: None,
            is_dev,
            short_version: version.into(),
            build_version: version.into(),
        }
    }
}

pub fn current_bundle_identity(cx: &App) -> AppBundleIdentity {
    cx.try_global::<AppBundleIdentity>()
        .cloned()
        .unwrap_or_else(AppBundleIdentity::fallback_from_env)
}

pub fn default_update_channel_for(identity: &AppBundleIdentity) -> UpdateChannel {
    PlatformCapabilities::current().default_update_channel(identity.is_dev, &identity.short_version)
}

struct UpdaterGlobal {
    channel: UpdateChannel,
    verified_channel: Option<UpdateChannel>,
    state: UpdaterState,
    op_gen: u64,
    active_cancel: Option<Arc<AtomicBool>>,
    active_abort: Option<Box<dyn FnOnce()>>,
    install_pending: bool,
    status_notice: Option<String>,
    last_notified_version: Option<String>,
    last_check: Option<chrono::DateTime<chrono::Local>>,
}

impl Global for UpdaterGlobal {}

impl UpdaterGlobal {
    fn ensure(cx: &mut App) {
        if !cx.has_global::<Self>() {
            let ident = current_bundle_identity(cx);
            cx.set_global(Self {
                channel: default_update_channel_for(&ident),
                verified_channel: None,
                state: UpdaterState::Idle,
                op_gen: 1,
                active_cancel: None,
                active_abort: None,
                install_pending: false,
                status_notice: None,
                last_notified_version: None,
                last_check: None,
            });
        }
    }

    fn set_error(&mut self, message: String) {
        self.verified_channel = None;
        self.state = UpdaterState::Error(message.clone());
        self.status_notice = Some(message);
    }

    fn finish_transfer(&mut self, outcome: Result<UpdaterState, String>) -> bool {
        self.active_cancel = None;
        self.active_abort = None;
        let next = match outcome {
            Ok(state) => state,
            Err(err) => {
                let message = redact_diagnostic_text(&err);
                if let UpdaterState::Downloading { release, .. }
                | UpdaterState::Verifying { release } = &self.state
                {
                    self.state = UpdaterState::UpdateAvailable(release.clone());
                    self.status_notice = Some(message);
                } else {
                    self.set_error(message);
                }
                return false;
            }
        };
        let mut notify = false;
        self.status_notice = None;
        match &next {
            UpdaterState::UpdateAvailable(release) => {
                let version = release.display_version();
                if self.last_notified_version.as_ref() != Some(&version) {
                    self.last_notified_version = Some(version);
                    notify = true;
                }
            }
            UpdaterState::Verified(_) => self.verified_channel = Some(self.channel),
            UpdaterState::UpToDate { .. } => {
                self.status_notice = self
                    .last_check
                    .map(|t| format!("Last checked at {}", t.format("%H:%M")));
            }
            _ => {}
        }
        self.state = next;
        notify
    }

    fn is_current(cx: &App, op_gen: u64) -> bool {
        cx.try_global::<Self>().is_some_and(|g| g.op_gen == op_gen)
    }

    fn transfer_active(&self) -> bool {
        self.state.is_busy() || self.active_cancel.is_some() || self.active_abort.is_some()
    }

    fn cancel_active_locked(&mut self, notice: Option<String>) -> bool {
        let was_busy = self.transfer_active() || self.install_pending;
        self.install_pending = false;
        self.op_gen = self.op_gen.saturating_add(1);
        if let Some(flag) = self.active_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(abort) = self.active_abort.take() {
            abort();
        }
        match &self.state {
            UpdaterState::Downloading { release, .. } | UpdaterState::Verifying { release } => {
                self.state = UpdaterState::UpdateAvailable(release.clone());
            }
            UpdaterState::Checking => self.state = UpdaterState::Idle,
            _ => {}
        }
        if was_busy || notice.is_some() {
            self.status_notice = notice;
        }
        was_busy
    }
}

pub fn updater_snapshot(cx: &App) -> UpdaterSnapshot {
    if let Some(g) = cx.try_global::<UpdaterGlobal>() {
        UpdaterSnapshot {
            install_pending: g.install_pending,
            channel: g.channel,
            state: g.state.clone(),
            status_notice: g.status_notice.clone(),
        }
    } else {
        let ident = current_bundle_identity(cx);
        UpdaterSnapshot {
            install_pending: false,
            channel: default_update_channel_for(&ident),
            state: UpdaterState::Idle,
            status_notice: None,
        }
    }
}

pub fn updater_available_version(cx: &App) -> Option<String> {
    cx.try_global::<UpdaterGlobal>()
        .and_then(|g| g.state.available_version())
}

pub fn cancel_active_update(reason: Option<String>, cx: &mut App) -> bool {
    if !cx.has_global::<UpdaterGlobal>() {
        return false;
    }
    cx.update_global::<UpdaterGlobal, bool>(|g, _| g.cancel_active_locked(reason))
}

pub fn cancel_active_update_if_busy(
    reason: String,
    fence_pending_install: bool,
    cx: &mut App,
) -> bool {
    if !cx.has_global::<UpdaterGlobal>() {
        return false;
    }
    cx.update_global::<UpdaterGlobal, bool>(|g, _| {
        if g.transfer_active() || (fence_pending_install && g.install_pending) {
            g.cancel_active_locked(Some(reason))
        } else {
            if fence_pending_install {
                g.op_gen = g.op_gen.saturating_add(1);
            }
            false
        }
    })
}

pub fn stop_workspace_imports(cx: &mut App) -> impl Future<Output = ()> + use<> {
    crate::runtime_packs::RuntimePacksGlobal::stop_downloads(cx);
    let imports = crate::spheres::local::stop_imports(cx);
    async move {
        for finished in imports {
            let _ = finished.recv().await;
        }
    }
}

impl WorkspaceWindow {
    // Use the persisted choice on every launch. Only an explicit channel change
    // requests an immediate check, independent of the automatic check preference.
    pub(crate) fn sync_update_preferences(&self, cx: &mut Context<Self>) {
        let (preferred, auto) = self.settings_updates(cx);
        let channel =
            preferred.unwrap_or_else(|| default_update_channel_for(&current_bundle_identity(cx)));
        let initialized = cx.has_global::<UpdaterGlobal>();
        UpdaterGlobal::ensure(cx);
        let g = cx.global_mut::<UpdaterGlobal>();
        let changed = channel != g.channel;
        if changed {
            g.cancel_active_locked(None);
            g.channel = channel;
            g.verified_channel = None;
            g.state = UpdaterState::Idle;
            g.last_check = None;
            g.last_notified_version = None;
            g.status_notice = None;
        }
        // Match the 0.11 foreground refresh interval and never interrupt an offer.
        let due = auto
            && g.state.release().is_none()
            && g.last_check
                .is_none_or(|t| chrono::Local::now() - t >= chrono::Duration::minutes(30));
        if (due || (initialized && changed))
            && !self.service.has_external_readonly_host()
            && !self
                .service
                .platform_capabilities()
                .updater_requires_manual_install_current()
            && self.updater_policy_block_reason(cx).is_none()
        {
            self.start_update_transfer(None, cx);
        }
    }

    pub(crate) fn dismiss_verified_update(&self, cx: &mut Context<Self>) {
        let g = cx.global_mut::<UpdaterGlobal>();
        if matches!(g.state, UpdaterState::Verified(_)) && !g.install_pending {
            g.cancel_active_locked(None);
            g.verified_channel = None;
            g.state = UpdaterState::Idle;
            g.status_notice = None;
            self.sync_native_tray_state(cx);
            cx.refresh_windows();
        }
    }

    fn updater_policy_block_reason(&self, cx: &mut App) -> Option<String> {
        if cfg!(test) || self.service.is_fixture_mode() || is_headless_cli_probe() {
            return Some("Signed updates are disabled in fixture and probe sessions.".into());
        }
        if self.is_any_break_ui_active(cx) {
            return Some("Signed updates are blocked while BreakUI preview is active.".into());
        }
        let Ok(sess) = self.service.snapshot() else {
            return Some("Updates are paused until Cloak can check your privacy settings.".into());
        };
        if sess.locked {
            return Some("Unlock Regents Cloak before checking or installing updates.".into());
        }
        let gate = evaluate_signed_updater_gate(
            sess.security_profile.as_str(),
            sess.offline_session_enforced,
            false,
        );
        if !gate.check_allowed {
            return Some(gate.paused_reason.unwrap_or_else(|| {
                "Signed updates are paused by the active privacy profile.".into()
            }));
        }
        None
    }

    pub(crate) fn sync_updater_posture(&self, cx: &mut Context<Self>) {
        if !cx.has_global::<UpdaterGlobal>() {
            return;
        }
        let (reason, fence_install) = match self.service.snapshot() {
            Err(_) => (
                "Update cancelled because Cloak could not check your privacy settings.".into(),
                true,
            ),
            Ok(sess) if sess.locked => ("Update cancelled because Cloak locked.".into(), true),
            Ok(sess) => {
                let gate = evaluate_signed_updater_gate(
                    sess.security_profile.as_str(),
                    sess.offline_session_enforced,
                    false,
                );
                if gate.check_allowed {
                    return;
                }
                (
                    gate.paused_reason.unwrap_or_else(|| {
                        "Update cancelled after a privacy profile change.".into()
                    }),
                    false,
                )
            }
        };
        if cancel_active_update_if_busy(reason, fence_install, cx) {
            self.sync_native_tray_state(cx);
            cx.notify();
        }
    }

    pub(crate) fn trigger_live_update_check(&mut self, cx: &mut Context<Self>) {
        self.start_update_transfer(None, cx);
    }

    pub(crate) fn trigger_update_download_and_verify(
        &mut self,
        release: UpdateRelease,
        cx: &mut Context<Self>,
    ) {
        self.start_update_transfer(Some(release), cx);
    }

    fn start_update_transfer(&self, release: Option<UpdateRelease>, cx: &mut Context<Self>) {
        UpdaterGlobal::ensure(cx);
        if let Some(reason) = self.updater_policy_block_reason(cx) {
            cx.global_mut::<UpdaterGlobal>().status_notice = Some(reason);
            cx.notify();
            return;
        }
        let g = cx.global::<UpdaterGlobal>();
        if let Some(requested) = &release
            && !matches!(&g.state, UpdaterState::UpdateAvailable(current) if current == requested)
        {
            return;
        }
        if g.transfer_active() || g.install_pending {
            return;
        }
        let channel = g.channel;
        let checking = release.is_none();
        let previous = match &g.state {
            UpdaterState::Verified(update) if g.verified_channel == Some(channel) => {
                Some(update.clone())
            }
            _ => None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = smol::channel::bounded(if checking { 1 } else { 16 });
        let runtime = self.service.runtime_bridge();
        let join = if let Some(release) = release.clone() {
            let data_dir = self.service.data_dir();
            let bridge = runtime.clone();
            runtime.spawn(async move {
                let result =
                    download_and_verify_release(&release, &data_dir, &worker_cancel, &tx, &bridge)
                        .await
                        .map(UpdaterState::Verified);
                let _ = tx.send(UpdateEvent::Finished(result)).await;
            })
        } else {
            let identity = current_bundle_identity(cx);
            let display_ver = identity.display_version();
            runtime.spawn(async move {
                let result = fetch_and_compare_updates(
                    channel,
                    &identity.short_version,
                    &identity.build_version,
                    &display_ver,
                    &worker_cancel,
                )
                .await;
                // A manual recheck must not force a second download of the same signed file.
                let result = match (previous, result) {
                    (Some(prior), Ok(UpdaterState::UpdateAvailable(latest)))
                        if prior.release == latest =>
                    {
                        Ok(UpdaterState::Verified(prior))
                    }
                    (_, result) => result,
                };
                let _ = tx.send(UpdateEvent::Finished(result)).await;
            })
        };
        let g = cx.global_mut::<UpdaterGlobal>();
        g.cancel_active_locked(None);
        g.verified_channel = None;
        if let Some(release) = release {
            g.status_notice = None;
            g.state = UpdaterState::Downloading {
                total_bytes: release.expected_bytes.unwrap_or(0),
                bytes_done: 0,
                release,
            };
        } else {
            g.state = UpdaterState::Checking;
            g.last_check = Some(chrono::Local::now());
            g.status_notice = None;
        }
        g.active_cancel = Some(cancel);
        g.active_abort = Some(Box::new(move || join.abort()));
        let op_gen = g.op_gen;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            loop {
                let event = match rx.recv().await {
                    Ok(event) => Some(event),
                    Err(_) if checking => Some(UpdateEvent::Finished(Err(
                        "Update check stopped before completing.".into(),
                    ))),
                    Err(_) => None,
                };
                let done = cx.update(|cx| {
                    if !UpdaterGlobal::is_current(cx, op_gen) {
                        return true;
                    }
                    let host = weak
                        .upgrade()
                        .or_else(|| crate::workspace::any_workspace_entity(cx));
                    let stop = |reason, host: Option<Entity<Self>>, cx: &mut App| {
                        cancel_active_update(Some(reason), cx);
                        if let Some(host) = host {
                            host.update(cx, |this, cx| this.sync_native_tray_state(cx));
                        }
                        cx.refresh_windows();
                        true
                    };
                    let Some(event) = event else {
                        return stop("Update download stopped unexpectedly.".into(), host, cx);
                    };
                    let Some(host) = host else {
                        cancel_active_update(None, cx);
                        return true;
                    };
                    if let Some(reason) =
                        host.update(cx, |this, cx| this.updater_policy_block_reason(cx))
                    {
                        return stop(reason, Some(host), cx);
                    }
                    let g = cx.global_mut::<UpdaterGlobal>();
                    let finished = matches!(event, UpdateEvent::Finished(_));
                    match event {
                        UpdateEvent::Progress {
                            bytes_done,
                            total_bytes,
                        } => {
                            if let UpdaterState::Downloading {
                                bytes_done: done,
                                total_bytes: total,
                                ..
                            } = &mut g.state
                            {
                                *done = bytes_done;
                                *total = total_bytes;
                            }
                        }
                        UpdateEvent::Verifying(release) => {
                            g.state = UpdaterState::Verifying { release };
                            g.status_notice = None;
                        }
                        UpdateEvent::Finished(result) => {
                            let notify = g.finish_transfer(result);
                            host.update(cx, |this, cx| {
                                if notify {
                                    this.post_redacted_os_notification(
                                        "sh.regents.cloak.update",
                                        "updates",
                                        "Cloak",
                                        "Update available",
                                        false,
                                        cx,
                                    );
                                }
                                this.sync_native_tray_state(cx);
                            });
                        }
                    }
                    cx.refresh_windows();
                    finished
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn installer_blocked(&self, cx: &App) -> bool {
        cfg!(test)
            || self.service.is_fixture_mode()
            || is_headless_cli_probe()
            || self.is_any_break_ui_active(cx)
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn current_download(&self, cx: &mut Context<Self>) -> Option<VerifiedUpdate> {
        if self.installer_blocked(cx) {
            return None;
        }
        let g = cx.try_global::<UpdaterGlobal>()?;
        let UpdaterState::Verified(update) = &g.state else {
            return None;
        };
        if g.install_pending || g.verified_channel != Some(g.channel) {
            return None;
        }
        if let Err(err) = validate_staged_update_path(&self.service.data_dir(), &update.path) {
            cx.global_mut::<UpdaterGlobal>().set_error(err);
            self.sync_native_tray_state(cx);
            cx.notify();
            return None;
        }
        Some(update.clone())
    }

    /// A second Download saves a local copy, without fetching the installer again.
    pub(crate) fn save_update_copy(&self, cx: &mut Context<Self>) {
        let Some(update) = self.current_download(cx) else {
            return;
        };
        let op = cx.global::<UpdaterGlobal>().op_gen;
        let dir = cloak_core::storage::user_home_dir().unwrap_or_else(|| self.service.data_dir());
        let picker = cx.prompt_for_new_path(
            &dir.join("Downloads"),
            update.path.file_name().and_then(|n| n.to_str()),
        );
        cx.spawn(async move |weak, cx| {
            let result = match picker.await {
                Ok(Ok(Some(dest))) => {
                    if !cx.update(|cx| {
                        UpdaterGlobal::is_current(cx, op)
                            && weak
                                .upgrade()
                                .is_some_and(|w| !w.read(cx).installer_blocked(cx))
                    }) {
                        return;
                    }
                    cx.background_executor()
                        .spawn(async move {
                            update
                                .copy_verified(&dest)
                                .map(|_| "Saved a verified copy.".to_owned())
                        })
                        .await
                }
                Ok(Ok(None)) => return,
                _ => Err("Couldn’t open the save dialog.".into()),
            };
            cx.update(|cx| {
                if UpdaterGlobal::is_current(cx, op) {
                    cx.global_mut::<UpdaterGlobal>().status_notice =
                        Some(result.unwrap_or_else(|e| e));
                    cx.refresh_windows();
                }
            });
        })
        .detach();
    }

    pub(crate) fn install_verified_update(&mut self, cx: &mut Context<Self>) {
        let Some(update) = self.current_download(cx) else {
            return;
        };
        let dev = current_bundle_identity(cx).is_dev;
        let op_gen = cx.update_global::<UpdaterGlobal, _>(|g, _| {
            g.op_gen = g.op_gen.saturating_add(1);
            g.install_pending = true;
            g.status_notice = None;
            g.op_gen
        });
        cx.refresh_windows();
        // The Mac restart uses the regular app quit handler. External installers
        // need in-flight imports stopped before they take control.
        let drain = (!dev && !self.service.platform_capabilities().updater_uses_appcast())
            .then(|| stop_workspace_imports(cx));
        cx.spawn(async move |weak, cx| {
            if let Some(drain) = drain {
                drain.await;
            }
            let check = cx
                .background_executor()
                .spawn(async move { update.prepare_install(dev) })
                .await;
            cx.update(|cx| {
                if !UpdaterGlobal::is_current(cx, op_gen) {
                    return;
                }
                let Some(host) = weak.upgrade() else {
                    cancel_active_update(None, cx);
                    cx.refresh_windows();
                    return;
                };
                if host.read(cx).installer_blocked(cx) {
                    cancel_active_update(Some("Unlock Cloak to install the update.".into()), cx);
                    cx.refresh_windows();
                    return;
                }
                let service = host.read(cx).service.clone();
                let g = cx.global_mut::<UpdaterGlobal>();
                g.install_pending = false;
                match check {
                    Err(err) => {
                        if let UpdaterState::Verified(previous) = &g.state {
                            g.state = UpdaterState::UpdateAvailable(previous.release.clone());
                            g.verified_channel = None;
                        }
                        g.status_notice = Some(err);
                    }
                    Ok(InstallAction::Preview(path)) => {
                        g.status_notice = Some(format!("Verified installer at {}", path.display()));
                    }
                    Ok(InstallAction::External(update)) => {
                        let result = service.handle_lifecycle_event(
                            cloak_desktop_service::LifecycleEvent::PreparingForExit,
                        );
                        let g = cx.global_mut::<UpdaterGlobal>();
                        match result {
                            Ok(_) => {
                                g.status_notice =
                                    Some(launch_verified_installer(&update.path, &update.release))
                            }
                            Err(_) => {
                                g.set_error("Couldn’t stop background work. Try again.".into())
                            }
                        }
                    }
                    Ok(InstallAction::Restart(replace)) => {
                        g.install_pending = true;
                        crate::spheres::chat::saved_work::save_for_update(
                            service,
                            cx,
                            move |saved, cx| {
                                if !UpdaterGlobal::is_current(cx, op_gen) {
                                    return;
                                }
                                let blocked = weak
                                    .upgrade()
                                    .is_none_or(|w| w.read(cx).installer_blocked(cx));
                                let g = cx.global_mut::<UpdaterGlobal>();
                                g.install_pending = false;
                                if blocked || g.verified_channel != Some(g.channel) {
                                    return;
                                }
                                if !saved {
                                    g.status_notice =
                                        Some("Save your open edits, then install again.".into());
                                    return;
                                }
                                match replace() {
                                    Ok(app) => {
                                        cx.set_restart_path(app);
                                        cx.restart();
                                    }
                                    Err(err) => g.status_notice = Some(err),
                                }
                            },
                        );
                    }
                }
                host.update(cx, |this, cx| this.sync_native_tray_state(cx));
                cx.refresh_windows();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppBundleIdentity, LinuxUpdateArtifact, UpdateChannel, classify_linux_update_artifact,
        default_update_channel_for,
    };
    use cloak_platform::{HostArch, HostOs, PlatformCapabilities};
    use std::path::Path;

    #[test]
    fn default_channel_for_identity_matches_3os_unity_rule() {
        let stable_prod = AppBundleIdentity {
            bundle_id: "sh.regents.cloak".into(),
            display_name: "Regents Cloak".into(),
            dev_letter: None,
            is_dev: false,
            short_version: "0.12.0".into(),
            build_version: "1600".into(),
        };
        let beta_tag = AppBundleIdentity {
            short_version: "0.12.0-beta.1".into(),
            ..stable_prod.clone()
        };
        let dev_build = AppBundleIdentity {
            is_dev: true,
            ..stable_prod.clone()
        };

        assert_eq!(
            default_update_channel_for(&stable_prod),
            UpdateChannel::Stable
        );
        assert_eq!(default_update_channel_for(&beta_tag), UpdateChannel::Beta);
        assert_eq!(default_update_channel_for(&dev_build), UpdateChannel::Beta);

        for (os, arch) in [
            (HostOs::MacOs, HostArch::Aarch64),
            (HostOs::Windows, HostArch::X86_64),
            (HostOs::Linux, HostArch::X86_64),
        ] {
            let caps = PlatformCapabilities::for_target(os, arch);
            assert_eq!(
                caps.default_update_channel(stable_prod.is_dev, &stable_prod.short_version),
                UpdateChannel::Stable
            );
            assert_eq!(
                caps.default_update_channel(beta_tag.is_dev, &beta_tag.short_version),
                UpdateChannel::Beta
            );
            assert_eq!(
                caps.default_update_channel(dev_build.is_dev, &dev_build.short_version),
                UpdateChannel::Beta
            );
        }
    }

    #[test]
    fn linux_artifact_classification_distinguishes_appimage_and_packages() {
        assert_eq!(
            classify_linux_update_artifact(Path::new("/tmp/RegentsCloak-0.12.0.AppImage")),
            LinuxUpdateArtifact::AppImage
        );
        assert_eq!(
            classify_linux_update_artifact(Path::new("/tmp/regents-cloak_0.12.0_amd64.deb")),
            LinuxUpdateArtifact::Package
        );
        assert_eq!(
            classify_linux_update_artifact(Path::new("/tmp/regents-cloak-0.12.0.x86_64.rpm")),
            LinuxUpdateArtifact::Package
        );
        assert_eq!(
            classify_linux_update_artifact(Path::new("/tmp/regents-cloak.tar.gz")),
            LinuxUpdateArtifact::Other
        );
    }
}
