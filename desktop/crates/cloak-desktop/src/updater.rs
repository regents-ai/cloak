//! Pure GPUI state, generation-fenced lifecycle observer, and window hooks for the signed
//! auto-updater. All HTTP, signature verification, disk staging, and OS installer execution
//! live in `cloak_desktop_service::domains::updater`.

use crate::shared_shell::is_headless_cli_probe;
use crate::workspace::WorkspaceWindow;
use cloak_core::diagnostics::redact_diagnostic_text;
#[cfg(test)]
use cloak_desktop_service::domains::updater::{
    LinuxUpdateArtifact, classify_linux_update_artifact,
};
pub use cloak_desktop_service::domains::updater::{
    MACOS_BETA_APPCAST_URL, MACOS_STABLE_APPCAST_URL, PINNED_MACOS_SPARKLE_PUBKEY,
    RELEASES_PAGE_URL, SignatureKind, UpdateChannel, UpdateEvent, UpdateRelease, UpdaterSnapshot,
    UpdaterState, WINDOWS_BETA_FEED_URL, WINDOWS_STABLE_FEED_URL, is_newer_release,
    parse_appcast_xml, parse_tauri_update_json, validate_https_url,
    verify_sparkle_ed25519_with_key,
};
use cloak_desktop_service::domains::updater::{
    download_and_verify_release, fetch_and_compare_updates, format_display_version,
    launch_verified_installer, reverify_staged_update_digest, validate_staged_update_path,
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
                self.set_error(redact_diagnostic_text(&err));
                return false;
            }
        };
        let mut notify = false;
        self.status_notice = match &next {
            UpdaterState::UpToDate { latest, .. } => Some(format!(
                "Up to date (latest {}: {latest}).",
                self.channel.label()
            )),
            UpdaterState::UpdateAvailable(release) => {
                let version = release.display_version();
                let notice = format!("Signed release {version} is available.");
                if self.last_notified_version.as_ref() != Some(&version) {
                    self.last_notified_version = Some(version);
                    notify = true;
                }
                Some(notice)
            }
            UpdaterState::Verified {
                release, sha256, ..
            } => {
                self.verified_channel = Some(self.channel);
                let prefix: String = sha256.chars().take(12).collect();
                Some(format!(
                    "Signature verified for {} (sha256:{prefix}…).",
                    release.display_version()
                ))
            }
            _ => None,
        };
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
        if self.state.is_busy() {
            self.state = UpdaterState::Idle;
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
            channel: g.channel,
            state: g.state.clone(),
            status_notice: g.status_notice.clone(),
        }
    } else {
        let ident = current_bundle_identity(cx);
        UpdaterSnapshot {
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

pub fn set_updater_channel(channel: UpdateChannel, cx: &mut App) {
    UpdaterGlobal::ensure(cx);
    cx.update_global::<UpdaterGlobal, _>(|g, _| {
        if g.channel != channel {
            g.cancel_active_locked(None);
            let notice = if matches!(g.state, UpdaterState::Verified { .. }) {
                format!(
                    "Switched to {}. Cleared the {} installer from Updates.",
                    channel.label(),
                    g.channel.label()
                )
            } else {
                format!("Update channel set to {}.", channel.label())
            };
            g.channel = channel;
            g.state = UpdaterState::Idle;
            g.verified_channel = None;
            g.status_notice = Some(notice);
        }
    });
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
        let channel = g.channel;
        let checking = release.is_none();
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
                        .map(|(path, sha256)| UpdaterState::Verified {
                            release,
                            path,
                            sha256,
                        });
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
                let _ = tx.send(UpdateEvent::Finished(result)).await;
            })
        };
        let g = cx.global_mut::<UpdaterGlobal>();
        g.cancel_active_locked(None);
        g.verified_channel = None;
        if let Some(release) = release {
            g.status_notice = Some(format!(
                "Downloading release {}…",
                release.display_version()
            ));
            g.state = UpdaterState::Downloading {
                total_bytes: release.expected_bytes.unwrap_or(0),
                bytes_done: 0,
                release,
            };
        } else {
            g.state = UpdaterState::Checking;
            g.status_notice = Some(format!("Checking {} signed release feed…", channel.label()));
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
                            g.status_notice =
                                Some("Verifying cryptographic signature and SHA-256…".into());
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

    fn installer_blocked(&self, cx: &mut App) -> bool {
        cfg!(test)
            || self.service.is_fixture_mode()
            || is_headless_cli_probe()
            || self.is_any_break_ui_active(cx)
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    pub(crate) fn install_verified_update(&mut self, cx: &mut Context<Self>) {
        const BLOCKED: &str =
            "Cloak needs an unlocked session outside preview or probe mode to open the installer.";
        UpdaterGlobal::ensure(cx);
        if self.installer_blocked(cx) {
            cancel_active_update(Some(BLOCKED.into()), cx);
            self.sync_native_tray_state(cx);
            cx.notify();
            return;
        }
        let g = cx.global::<UpdaterGlobal>();
        let verified = match &g.state {
            UpdaterState::Verified {
                release,
                path,
                sha256,
            } if g.verified_channel == Some(g.channel) => {
                (release.clone(), path.clone(), sha256.clone())
            }
            _ => return,
        };
        let (release, path, expected_sha) = verified;
        if let Err(err) = validate_staged_update_path(&self.service.data_dir(), &path) {
            cx.update_global::<UpdaterGlobal, _>(|g, _| {
                g.cancel_active_locked(None);
                g.set_error(err);
            });
            self.sync_native_tray_state(cx);
            cx.notify();
            return;
        }
        let identity = current_bundle_identity(cx);
        let op_gen = cx.update_global::<UpdaterGlobal, u64>(|g, _| {
            g.op_gen = g.op_gen.saturating_add(1);
            g.install_pending = true;
            g.status_notice = Some("Re-verifying staged update digest before opening…".into());
            g.op_gen
        });
        cx.notify();
        let drain = (!identity.is_dev).then(|| stop_workspace_imports(cx));
        cx.spawn(async move |weak, cx| {
            if let Some(drain) = drain {
                drain.await;
            }
            let check = cx
                .background_executor()
                .spawn(async move {
                    reverify_staged_update_digest(&path, &expected_sha)?;
                    Ok::<_, String>((path, identity, release))
                })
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
                if host.update(cx, |this, cx| this.installer_blocked(cx)) {
                    cancel_active_update(Some(BLOCKED.into()), cx);
                } else {
                    let g = cx.global_mut::<UpdaterGlobal>();
                    g.install_pending = false;
                    if g.verified_channel != Some(g.channel) {
                        return;
                    }
                    match check {
                        Err(err) => g.set_error(err),
                        Ok((path, identity, _)) if identity.is_dev => {
                            g.status_notice = Some(format!(
                                "Dev build ({}): open verified release manually at {} (production Cloak is untouched).",
                                identity.display_name,
                                path.display()
                            ));
                        }
                        Ok((path, _, release)) => {
                            let service = host.read(cx).service.clone();
                            let result = service.handle_lifecycle_event(
                                cloak_desktop_service::LifecycleEvent::PreparingForExit,
                            );
                            let g = cx.global_mut::<UpdaterGlobal>();
                            match result {
                                Ok(_) => {
                                    g.status_notice =
                                        Some(launch_verified_installer(&path, &release));
                                }
                                Err(_) => {
                                    g.set_error("Couldn’t stop background work. Try again.".into());
                                }
                            }
                        }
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
