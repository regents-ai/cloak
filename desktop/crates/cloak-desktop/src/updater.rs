//! Live signed auto-updater executing against pinned `regents-ai/cloak` release feeds.
//!
//! - Reuses `cloak_platform::evaluate_signed_updater_gate` (strictly blocking `LocalOnly`,
//!   `OfflineSession`, and `AnonCloud`, plus locked sessions, `BreakUiMode != Normal`,
//!   `fixture-pilot`, and headless CLI probes).
//! - Routes all HTTP requests through `cloak_core::TorSocksResolver::build_http_client`
//!   (`no_proxy`, `Policy::none()`, manual HTTPS redirect allowlist, zero `reqwest::Client::new()`).
//! - Verifies pinned Ed25519 (macOS Sparkle) or Minisign Ed25519 (Windows/Linux Tauri)
//!   signatures via `cloak_core::trust_bundle::verify_minisign_signature` (plus SHA-256 when
//!   published) before staging any archive; discards temp files immediately on any failure.

use crate::workspace::{WorkspaceWindow, is_headless_cli_probe};
use cloak_core::TorSocksResolver;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::state::constant_time_eq;
#[cfg(windows)]
use cloak_core::storage::set_owner_only_file_permissions;
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, open_regular_file_no_follow,
    reject_symlink_path,
};
use cloak_core::trust_bundle::{
    PINNED_MLDSA65_RELEASE_PUBKEY, PINNED_TAURI_UPDATER_PUBKEY,
    encode_standard_base64 as b64_encode, parse_signed_sha256sums, read_capped,
    require_pinned_mldsa65_public_key, sha256_hex, verify_minisign_signature,
    verify_minisign_signature_with_trusted_comment, verify_mldsa65_release_signature,
};
pub use cloak_platform::UpdateChannel;
use cloak_platform::{
    HostOs, PlatformCapabilities, UpdaterInstallMode, evaluate_signed_updater_gate,
};
use cloak_ui_kit::Format;
use gpui_kit::*;
use serde::Deserialize;
use std::cmp::Ordering as CmpOrdering;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use uuid::Uuid;

pub const MACOS_STABLE_APPCAST_URL: &str =
    "https://github.com/regents-ai/cloak/releases/latest/download/appcast.xml";
pub const MACOS_BETA_APPCAST_URL: &str =
    "https://raw.githubusercontent.com/regents-ai/cloak/main/app/beta-appcast.xml";
/// Pinned Sparkle Ed25519 public key from `app/release.json` (`update_key`).
pub const PINNED_MACOS_SPARKLE_PUBKEY: &str = "Dw2edhocMd1y+8c+Q5Lm0kG15miKI4TX+zj7tYuomjk=";
pub const WINDOWS_STABLE_FEED_URL: &str =
    "https://github.com/regents-ai/cloak/releases/latest/download/latest.json";
pub const WINDOWS_BETA_FEED_URL: &str =
    "https://raw.githubusercontent.com/regents-ai/cloak/main/windows/beta-update.json";
pub const RELEASES_PAGE_URL: &str = "https://github.com/regents-ai/cloak/releases";

const MAX_FEED_BYTES: usize = 1_048_576;
const MAX_PQ_SIDECAR_BYTES: usize = 262_144;
const MAX_UPDATE_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const PROGRESS_STEP_BYTES: u64 = 128 * 1024;
const MAX_REDIRECTS: usize = 6;
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/regents-ai/cloak/releases/download/";

const ALLOWED_FEED_HOSTS: &[&str] = &[
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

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

fn display_version(version: &str, build: Option<&str>) -> String {
    match build {
        Some(b) if !b.is_empty() && b != version => format!("{version} ({b})"),
        _ => version.to_owned(),
    }
}

impl AppBundleIdentity {
    pub fn display_version(&self) -> String {
        display_version(&self.short_version, Some(&self.build_version))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureKind {
    SparkleEd25519,
    TauriMinisign,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRelease {
    pub version: String,
    pub build: Option<String>,
    pub notes_url: Option<String>,
    pub download_url: String,
    pub signature: String,
    pub sha256: Option<String>,
    pub expected_bytes: Option<u64>,
    pub signature_kind: SignatureKind,
}

impl UpdateRelease {
    pub fn display_version(&self) -> String {
        display_version(&self.version, self.build.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdaterState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        installed: String,
        latest: String,
    },
    UpdateAvailable(UpdateRelease),
    Downloading {
        release: UpdateRelease,
        bytes_done: u64,
        total_bytes: u64,
    },
    Verifying {
        release: UpdateRelease,
    },
    Verified {
        release: UpdateRelease,
        path: PathBuf,
        sha256: String,
    },
    Error(String),
}

impl UpdaterState {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Verifying { .. }
        )
    }

    pub fn available_version(&self) -> Option<String> {
        match self {
            Self::UpdateAvailable(r)
            | Self::Downloading { release: r, .. }
            | Self::Verifying { release: r }
            | Self::Verified { release: r, .. } => Some(r.version.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdaterSnapshot {
    pub channel: UpdateChannel,
    pub state: UpdaterState,
    pub status_notice: Option<String>,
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

/// Privacy changes stop transfers. A lock also cancels a pending installer launch.
/// Routine store refreshes leave idle notices and local installer checks alone.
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

enum UpdateEvent {
    Progress { bytes_done: u64, total_bytes: u64 },
    Verifying(UpdateRelease),
    Finished(Result<UpdaterState, String>),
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
            runtime.spawn(async move {
                let result = fetch_and_compare_updates(channel, &identity, &worker_cancel).await;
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
        let updates_dir = self.service.data_dir().join("updates");
        if !path.starts_with(&updates_dir) || reject_symlink_path(&path).is_err() {
            cx.update_global::<UpdaterGlobal, _>(|g, _| {
                g.cancel_active_locked(None);
                g.set_error(
                    "Refused to open staged update outside the verified updates folder.".into(),
                );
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
                    let actual = sha256_hex(&read_update_archive(&path, "staged update archive")?);
                    if !constant_time_eq(actual.as_bytes(), expected_sha.as_bytes()) {
                        let _ = fs::remove_file(&path);
                        return Err(
                            "Staged update digest changed on disk — deleted unverified file."
                                .to_owned(),
                        );
                    }
                    Ok((path, identity, release))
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
                                Ok(_) => g.status_notice = Some(launch_verified_installer(&path, &release)),
                                Err(_) => g.set_error("Couldn’t stop background work. Try again.".into()),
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

fn read_update_archive(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    let (file, meta) = open_regular_file_no_follow(path, label)
        .map_err(|e| format!("Could not open {label}: {e}"))?
        .ok_or_else(|| format!("Missing {label}. Download the update again."))?;
    if meta.len() > MAX_UPDATE_ARCHIVE_BYTES {
        return Err("Update archive exceeds the size limit.".into());
    }
    read_capped(file, MAX_UPDATE_ARCHIVE_BYTES)
        .map_err(|e| format!("Could not read {label}: {e}"))?
        .ok_or_else(|| "Update archive exceeds the size limit.".into())
}

#[cfg(windows)]
fn windows_msiexec() -> std::io::Result<PathBuf> {
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buf: *mut u16, size: u32) -> u32;
    }

    let mut buf = [0u16; 32768];
    // SAFETY: buf is writable for the given number of UTF-16 code units.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= buf.len() {
        return Err(io::Error::other(
            "The Windows system directory path is too long.",
        ));
    }
    let sys_dir = PathBuf::from(OsString::from_wide(&buf[..len]));
    reject_symlink_path(&sys_dir)?;
    let msiexec = sys_dir.join("msiexec.exe");
    reject_symlink_path(&msiexec)?;
    Ok(msiexec)
}

#[cfg(windows)]
fn launch_windows_msi(path: &Path) -> std::io::Result<std::process::Child> {
    use std::process::{Command, Stdio};
    let msiexec = windows_msiexec()?;
    Command::new(msiexec)
        .arg("/i")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[cfg(not(windows))]
fn launch_windows_msi(_path: &Path) -> std::io::Result<std::process::Child> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "MSI installer is only supported on Windows.",
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxUpdateArtifact {
    AppImage,
    Package,
    Other,
}

fn classify_linux_update_artifact(path: &Path) -> LinuxUpdateArtifact {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("appimage") => LinuxUpdateArtifact::AppImage,
        Some("deb" | "rpm") => LinuxUpdateArtifact::Package,
        _ => LinuxUpdateArtifact::Other,
    }
}

fn make_owner_executable(path: &Path) -> std::io::Result<()> {
    reject_symlink_path(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn launch_verified_installer(path: &Path, release: &UpdateRelease) -> String {
    use std::process::{Command, Stdio};

    let caps = PlatformCapabilities::current();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("installer");
    let launch = |command: &mut Command| {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    match caps.updater_install_mode {
        UpdaterInstallMode::MacOsAppBundle => {
            if !matches!(ext.as_deref(), Some("dmg" | "pkg")) {
                return format!(
                    "Verified & staged at {} — open manually to install.",
                    path.display()
                );
            }
            match launch(Command::new("/usr/bin/open").arg(path)) {
                Ok(_) => format!(
                    "Opened verified installer ({file_name}). Drag Cloak to Applications to finish updating."
                ),
                Err(e) => format!(
                    "Could not open verified installer automatically ({e}); staged at {}.",
                    path.display()
                ),
            }
        }
        UpdaterInstallMode::WindowsInstaller => {
            let spawned = match ext.as_deref() {
                Some("msi") => launch_windows_msi(path),
                Some("exe") => launch(&mut Command::new(path)),
                _ => {
                    return format!("Verified & staged at {} — launch to apply.", path.display());
                }
            };
            match spawned {
                Ok(_) => format!("Launched verified installer at {}.", path.display()),
                Err(e) => format!(
                    "Could not launch verified installer ({e}); staged at {}.",
                    path.display()
                ),
            }
        }
        UpdaterInstallMode::LinuxAppImageOrPackage => match classify_linux_update_artifact(path) {
            LinuxUpdateArtifact::AppImage => {
                if let Err(e) = make_owner_executable(path) {
                    return format!(
                        "Could not mark verified AppImage executable ({e}); staged at {}.",
                        path.display()
                    );
                }
                match launch(&mut Command::new(path)) {
                    Ok(_) => format!("Launched verified AppImage ({file_name})."),
                    Err(e) => format!(
                        "Could not launch verified AppImage ({e}); staged at {}.",
                        path.display()
                    ),
                }
            }
            LinuxUpdateArtifact::Package => {
                if reject_symlink_path(path).is_err() {
                    return format!(
                        "Refused symlink package at {} — install via your package manager.",
                        path.display()
                    );
                }
                match launch(Command::new("xdg-open").arg(path)) {
                    Ok(_) => format!(
                        "Opened verified package ({file_name}) with your desktop package installer \
                         (or install with your package manager from {}).",
                        path.display()
                    ),
                    Err(_) => format!(
                        "Verified {} & staged at {} — install with your package manager (e.g. apt or dnf).",
                        release.display_version(),
                        path.display()
                    ),
                }
            }
            LinuxUpdateArtifact::Other => format!(
                "Verified {} & staged at {} — install manually.",
                release.display_version(),
                path.display()
            ),
        },
        UpdaterInstallMode::ManualOnly => format!(
            "Verified {} & staged at {} — open manually to install.",
            release.display_version(),
            path.display()
        ),
    }
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.path {
            let _ = fs::remove_file(p);
        }
    }
}

fn feed_url_for_host(channel: UpdateChannel) -> Option<&'static str> {
    let caps = PlatformCapabilities::current();
    match (caps.host_os, channel) {
        (HostOs::MacOs, UpdateChannel::Stable) => Some(MACOS_STABLE_APPCAST_URL),
        (HostOs::MacOs, UpdateChannel::Beta) => Some(MACOS_BETA_APPCAST_URL),
        (HostOs::Windows, UpdateChannel::Stable) => Some(WINDOWS_STABLE_FEED_URL),
        (HostOs::Windows, UpdateChannel::Beta) => Some(WINDOWS_BETA_FEED_URL),
        (HostOs::Linux, UpdateChannel::Stable)
            if !caps.updater_requires_manual_install_current() =>
        {
            Some(WINDOWS_STABLE_FEED_URL)
        }
        _ => None,
    }
}

async fn fetch_and_compare_updates(
    channel: UpdateChannel,
    identity: &AppBundleIdentity,
    cancel: &Arc<AtomicBool>,
) -> Result<UpdaterState, String> {
    let Some(feed_url) = feed_url_for_host(channel) else {
        return Err(
            "No signed automatic update feed is configured for this OS; check GitHub Releases."
                .into(),
        );
    };
    validate_https_url(feed_url, ALLOWED_FEED_HOSTS, None)?;
    // Keep resolver alive across the full request lifetime.
    let resolver = TorSocksResolver::new(None);
    let client = resolver
        .build_http_client(
            false,
            Duration::from_secs(20),
            Some("regents-cloak-updater/1.0"),
            "Tor proxy is required and unavailable.",
            |e| e,
            |e| e,
        )
        .map_err(|e| format!("Could not initialize update HTTP client: {e}"))?;

    let mut current_url = feed_url.to_owned();
    let mut final_resp = None;
    for _ in 0..MAX_REDIRECTS {
        if cancel.load(Ordering::SeqCst) {
            return Err("Update check cancelled.".into());
        }
        let resp = client
            .get(&current_url)
            .send()
            .await
            .map_err(|e| format!("Could not fetch signed update feed: {e}"))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "Blocked update feed redirect without Location header.".to_owned()
                })?;
            let resolved = resolve_redirect_url(&current_url, loc)?;
            validate_https_url(&resolved, ALLOWED_FEED_HOSTS, None)?;
            current_url = resolved;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("Update feed returned HTTP {status}."));
        }
        final_resp = Some(resp);
        break;
    }
    let mut resp =
        final_resp.ok_or_else(|| "Too many redirects fetching update feed.".to_owned())?;
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_FEED_BYTES as u64)
    {
        return Err("Update feed exceeded 1 MiB safety limit.".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Interrupted reading update feed: {e}"))?
    {
        if cancel.load(Ordering::SeqCst) {
            return Err("Update check cancelled.".into());
        }
        if body.len().saturating_add(chunk.len()) > MAX_FEED_BYTES {
            return Err("Update feed exceeded 1 MiB safety limit.".into());
        }
        body.extend_from_slice(chunk.as_ref());
    }
    let text = String::from_utf8(body).map_err(|_| "Update feed is not valid UTF-8.".to_owned())?;
    let caps = PlatformCapabilities::current();
    let latest = if caps.updater_uses_appcast() {
        parse_appcast_xml(&text, channel)?
    } else {
        parse_tauri_update_json(&text, caps.os, caps.arch)?
    };
    if is_newer_release(
        &identity.short_version,
        &identity.build_version,
        &latest.version,
        latest.build.as_deref(),
    ) {
        Ok(UpdaterState::UpdateAvailable(latest))
    } else {
        Ok(UpdaterState::UpToDate {
            installed: identity.display_version(),
            latest: latest.display_version(),
        })
    }
}

async fn download_and_verify_release(
    release: &UpdateRelease,
    data_dir: &Path,
    cancel: &Arc<AtomicBool>,
    tx: &smol::channel::Sender<UpdateEvent>,
    rt_bridge: &cloak_desktop_service::RuntimeBridge,
) -> Result<(PathBuf, String), String> {
    validate_release_url(&release.download_url)?;
    let _ = require_pinned_mldsa65_public_key(PINNED_MLDSA65_RELEASE_PUBKEY)?;
    if let Some(exp) = release.expected_bytes
        && (exp == 0 || exp > MAX_UPDATE_ARCHIVE_BYTES)
    {
        return Err("Update archive size is outside allowed safety limits.".into());
    }
    let updates_dir = data_dir.join("updates");
    reject_symlink_path(data_dir).map_err(|e| format!("Refused symlink data directory: {e}"))?;
    make_owner_only_dir(&updates_dir)
        .map_err(|e| format!("Could not create updates staging folder: {e}"))?;
    reject_symlink_path(&updates_dir)
        .map_err(|e| format!("Refused symlink updates staging folder: {e}"))?;

    let filename = safe_release_filename(&release.download_url)?;
    let part_path = updates_dir.join(format!("update-{}-{}.part", Uuid::new_v4(), filename));
    let final_path = updates_dir.join(&filename);
    reject_symlink_path(&part_path).map_err(|e| format!("Refused symlink temp path: {e}"))?;
    reject_symlink_path(&final_path).map_err(|e| format!("Refused symlink target path: {e}"))?;

    let resolver = TorSocksResolver::new(None);
    let client = resolver
        .build_http_client(
            false,
            Duration::from_secs(300),
            Some("regents-cloak-updater/1.0"),
            "Tor proxy is required and unavailable.",
            |e| e,
            |e| e,
        )
        .map_err(|e| format!("Could not initialize download client: {e}"))?;

    // Stage 1 post-quantum check: verify ML-DSA-65 signed SHA256SUMS.txt before archive download.
    let mldsa_expected_sha256 = fetch_and_verify_mldsa65_sha256(
        &client,
        &release.download_url,
        &filename,
        release.signature_kind == SignatureKind::SparkleEd25519,
        cancel,
    )
    .await?;

    let mut current_url = release.download_url.clone();
    let mut final_resp = None;
    for _ in 0..MAX_REDIRECTS {
        if cancel.load(Ordering::SeqCst) {
            return Err("Update download cancelled.".into());
        }
        let resp = client
            .get(&current_url)
            .send()
            .await
            .map_err(|e| format!("Update download failed: {e}"))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Blocked download redirect without Location header.".to_owned())?;
            let resolved = resolve_redirect_url(&current_url, loc)?;
            validate_https_url(&resolved, ALLOWED_DOWNLOAD_HOSTS, None)?;
            current_url = resolved;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("Update server returned HTTP {status}."));
        }
        final_resp = Some(resp);
        break;
    }
    let mut resp = final_resp.ok_or_else(|| "Too many redirects downloading update.".to_owned())?;
    let expected_total = release
        .expected_bytes
        .or_else(|| resp.content_length())
        .unwrap_or(0);
    let size_limit = release
        .expected_bytes
        .map_or(MAX_UPDATE_ARCHIVE_BYTES, |n| {
            n.min(MAX_UPDATE_ARCHIVE_BYTES)
        });
    if resp.content_length().is_some_and(|n| n > size_limit) {
        return Err("Update archive exceeds pinned size cap.".into());
    }

    let mut file = create_new_owner_only_file(&part_path)
        .map_err(|e| format!("Could not create temp update file: {e}"))?;
    let mut guard = TempFileGuard::new(part_path.clone());
    #[cfg(windows)]
    set_owner_only_file_permissions(&part_path)
        .map_err(|e| format!("Could not restrict access to the update file: {e}"))?;

    let mut written = 0u64;
    let mut last_reported = 0u64;
    let report_progress = |bytes_done| {
        let _ = tx.try_send(UpdateEvent::Progress {
            bytes_done,
            total_bytes: expected_total,
        });
    };
    report_progress(0);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Download stream interrupted: {e}"))?
    {
        if cancel.load(Ordering::SeqCst) {
            return Err("Update download cancelled.".into());
        }
        written = written.saturating_add(chunk.len() as u64);
        if written > size_limit {
            return Err("Update archive exceeded maximum allowed size — discarded.".into());
        }
        file.write_all(chunk.as_ref())
            .map_err(|e| format!("Failed writing staged update file: {e}"))?;
        if written.saturating_sub(last_reported) >= PROGRESS_STEP_BYTES {
            last_reported = written;
            report_progress(written);
        }
    }
    file.flush()
        .map_err(|e| format!("Failed flushing staged update file: {e}"))?;
    drop(file);
    report_progress(written);
    if let Some(exp) = release.expected_bytes
        && written != exp
    {
        return Err(format!(
            "Downloaded size mismatch (expected {}, got {}) — discarded.",
            Format::bytes(exp),
            Format::bytes(written)
        ));
    }
    let _ = tx.send(UpdateEvent::Verifying(release.clone())).await;

    let part_c = part_path.clone();
    let release = release.clone();
    let cancel_v = Arc::clone(cancel);
    let mldsa_sha = mldsa_expected_sha256.clone();
    let actual_sha = rt_bridge
        .handle()
        .spawn_blocking(move || -> Result<String, String> {
            let verify_inner = || -> Result<String, String> {
                if cancel_v.load(Ordering::SeqCst) {
                    return Err("Update verification cancelled.".into());
                }
                let bytes = read_update_archive(&part_c, "downloaded update archive")?;
                if cancel_v.load(Ordering::SeqCst) {
                    return Err("Update verification cancelled.".into());
                }
                let digest = sha256_hex(&bytes).to_ascii_lowercase();
                if let Some(exp) = &release.sha256 {
                    let norm = exp.trim().to_ascii_lowercase();
                    if norm.len() != 64 || !norm.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("Manifest published malformed SHA-256 — discarded.".into());
                    }
                    if !constant_time_eq(digest.as_bytes(), norm.as_bytes()) {
                        return Err(
                            "SHA-256 checksum mismatch — discarded unverified update.".into()
                        );
                    }
                }
                if let Some(pq_sha) = &mldsa_sha
                    && !constant_time_eq(digest.as_bytes(), pq_sha.as_bytes())
                {
                    return Err(
                        "ML-DSA-65 signed SHA256SUMS digest mismatch — discarded unverified update."
                            .into(),
                    );
                }
                verify_release_signature_for_release(&release, &bytes, &filename)?;
                Ok(digest)
            };
            let res = verify_inner();
            if res.is_err() || cancel_v.load(Ordering::SeqCst) {
                let _ = fs::remove_file(&part_c);
            }
            res
        })
        .await
        .map_err(|_| "Verification worker stopped unexpectedly.".to_owned())??;

    if cancel.load(Ordering::SeqCst) {
        return Err("Update cancelled before staging.".into());
    }
    reject_symlink_path(&final_path).map_err(|e| format!("Refused symlink target path: {e}"))?;
    // On Unix `fs::rename` replaces `final_path` atomically; only remove upfront on Windows.
    #[cfg(windows)]
    if fs::symlink_metadata(&final_path).is_ok() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Could not finalize verified update file: {e}"))?;
    guard.disarm();
    #[cfg(windows)]
    let _ = set_owner_only_file_permissions(&final_path);
    Ok((final_path, actual_sha))
}

async fn fetch_bounded_sidecar(
    client: &cloak_core::HttpClient,
    url: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<Vec<u8>>, String> {
    validate_https_url(url, ALLOWED_DOWNLOAD_HOSTS, Some(RELEASE_DOWNLOAD_PREFIX))?;
    let mut current_url = url.to_owned();
    for _ in 0..MAX_REDIRECTS {
        if cancel.load(Ordering::SeqCst) {
            return Err("Update verification cancelled.".into());
        }
        let resp = client
            .get(&current_url)
            .send()
            .await
            .map_err(|e| format!("Could not fetch release signature metadata: {e}"))?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Blocked redirect without Location header.".to_owned())?;
            let resolved = resolve_redirect_url(&current_url, loc)?;
            validate_https_url(&resolved, ALLOWED_DOWNLOAD_HOSTS, None)?;
            current_url = resolved;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!(
                "Could not fetch ML-DSA-65 release metadata (HTTP {status})."
            ));
        }
        let mut resp = resp;
        let mut out = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Interrupted reading release metadata: {e}"))?
        {
            if out.len().saturating_add(chunk.len()) > MAX_PQ_SIDECAR_BYTES {
                return Err("ML-DSA-65 release metadata exceeded safety size limit.".into());
            }
            out.extend_from_slice(chunk.as_ref());
        }
        return Ok(Some(out));
    }
    Err("Too many redirects fetching ML-DSA-65 release metadata.".into())
}

/// Fetches and verifies `SHA256SUMS.txt` + `SHA256SUMS.txt.mldsa65.sig` from the exact
/// release tag directory against `PINNED_MLDSA65_RELEASE_PUBKEY`.
async fn fetch_and_verify_mldsa65_sha256(
    client: &cloak_core::HttpClient,
    download_url: &str,
    filename: &str,
    mandatory: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<String>, String> {
    let base = download_url
        .rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .ok_or_else(|| "Malformed release download URL.".to_owned())?;
    let sums_url = format!("{base}/SHA256SUMS.txt");
    let sig_url = format!("{base}/SHA256SUMS.txt.mldsa65.sig");
    let sums_bytes = match fetch_bounded_sidecar(client, &sums_url, cancel).await? {
        Some(bytes) => bytes,
        None if !mandatory => return Ok(None),
        None => {
            return Err(
                "Release is missing ML-DSA-65 signed SHA256SUMS.txt — blocked unverified update."
                    .into(),
            );
        }
    };
    let sig_bytes = match fetch_bounded_sidecar(client, &sig_url, cancel).await? {
        Some(bytes) => bytes,
        None if !mandatory => return Ok(None),
        None => {
            return Err(
                "Release is missing SHA256SUMS.txt.mldsa65.sig — blocked unverified update.".into(),
            );
        }
    };
    let sig_text = std::str::from_utf8(&sig_bytes)
        .map_err(|_| "ML-DSA-65 signature file is not valid UTF-8.".to_owned())?;
    verify_mldsa65_release_signature(&sums_bytes, sig_text, PINNED_MLDSA65_RELEASE_PUBKEY)?;
    let sums_text = std::str::from_utf8(&sums_bytes)
        .map_err(|_| "Signed SHA256SUMS.txt is not valid UTF-8.".to_owned())?;
    let map = parse_signed_sha256sums(sums_text)?;
    let expected = map.get(filename).cloned().ok_or_else(|| {
        format!("Update archive {filename} is not listed in ML-DSA-65 signed SHA256SUMS.txt.")
    })?;
    Ok(Some(expected))
}

fn verify_release_signature_for_release(
    release: &UpdateRelease,
    data: &[u8],
    expected_file: &str,
) -> Result<(), String> {
    let signature_b64 = &release.signature;
    if signature_b64.trim().is_empty() {
        return Err("Release entry is missing a cryptographic signature.".into());
    }
    let clean_ver = release.version.trim().trim_start_matches('v');
    if !clean_ver.is_empty()
        && !release.download_url.contains(clean_ver)
        && !expected_file.contains(clean_ver)
    {
        return Err("Release download URL does not match the declared version.".into());
    }
    match release.signature_kind {
        SignatureKind::TauriMinisign => {
            let tc = verify_minisign_signature_with_trusted_comment(
                PINNED_TAURI_UPDATER_PUBKEY,
                signature_b64,
                data,
            )?;
            let mut saw_file = None;
            let mut saw_version = None;
            for tok in tc.split('\t') {
                if let Some(f) = tok.strip_prefix("file:") {
                    saw_file = Some(f.trim());
                } else if let Some(v) = tok.strip_prefix("version:") {
                    saw_version = Some(v.trim().trim_start_matches('v'));
                }
            }
            if saw_file != Some(expected_file) {
                return Err(
                    "Minisign trusted comment filename does not match release file.".into(),
                );
            }
            if let Some(v) = saw_version
                && !clean_ver.is_empty()
                && v != clean_ver
            {
                return Err("Minisign trusted comment version does not match release.".into());
            }
            Ok(())
        }
        SignatureKind::SparkleEd25519 => {
            verify_sparkle_ed25519_with_key(PINNED_MACOS_SPARKLE_PUBKEY, signature_b64, data)
        }
    }
}

/// Verifies a raw 64-byte Sparkle Ed25519 signature against a raw 32-byte Ed25519 public key
/// by framing both in pure-Ed25519 Minisign envelopes (`"Ed"`) and delegating to `trust_bundle`.
pub fn verify_sparkle_ed25519_with_key(
    pubkey_b64: &str,
    signature_b64: &str,
    data: &[u8],
) -> Result<(), String> {
    let pk_raw = b64_decode(pubkey_b64)?;
    if pk_raw.len() != 32 {
        return Err("Pinned Sparkle Ed25519 public key must be 32 bytes.".into());
    }
    let sig_raw = b64_decode(signature_b64)?;
    if sig_raw.len() != 64 {
        return Err("Sparkle Ed25519 signature must be 64 bytes.".into());
    }
    let mut wrapped_pk = [0u8; 42];
    wrapped_pk[..2].copy_from_slice(b"Ed");
    wrapped_pk[10..42].copy_from_slice(&pk_raw);
    let mut wrapped_sig = [0u8; 74];
    wrapped_sig[..2].copy_from_slice(b"Ed");
    wrapped_sig[10..74].copy_from_slice(&sig_raw);
    verify_minisign_signature(&b64_encode(&wrapped_pk), &b64_encode(&wrapped_sig), data)
}

/// Validates an `https://` URL against an exact lowercase host allowlist (and optional prefix).
pub fn validate_https_url(
    raw: &str,
    allowed_hosts: &[&str],
    required_prefix: Option<&str>,
) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || !trimmed.starts_with("https://")
    {
        return Err("Blocked non-HTTPS or malformed update URL.".into());
    }
    let rest = &trimmed["https://".len()..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err("Blocked update URL containing userinfo or empty host.".into());
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if authority.contains(':') && !authority.eq_ignore_ascii_case(&format!("{host}:443")) {
        return Err("Blocked update URL using a non-standard port.".into());
    }
    if !allowed_hosts.iter().any(|h| *h == host) {
        return Err(format!("Blocked untrusted update host '{host}'."));
    }
    let path_and_more = &rest[authority_end..];
    let path_only = path_and_more.split(['?', '#']).next().unwrap_or("");
    let lower_path = path_only.to_ascii_lowercase();
    if path_only.split('/').any(|seg| seg == "..")
        || lower_path.contains("%2e%2e")
        || lower_path.contains("%5c")
    {
        return Err("Blocked update URL containing parent path traversal.".into());
    }
    if let Some(prefix) = required_prefix
        && (!trimmed.starts_with(prefix)
            || path_and_more.contains(['?', '#'])
            || path_only.split('/').any(|seg| seg == ".")
            || lower_path.contains("%2e")
            || lower_path.contains("%2f"))
    {
        return Err("Blocked update download URL outside regents-ai/cloak releases.".into());
    }
    Ok(())
}

fn validate_release_url(url: &str) -> Result<(), String> {
    validate_https_url(url, ALLOWED_DOWNLOAD_HOSTS, Some(RELEASE_DOWNLOAD_PREFIX))
}

fn resolve_redirect_url(base: &str, location: &str) -> Result<String, String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_owned());
    }
    if location.starts_with("//") {
        return Ok(format!("https:{location}"));
    }
    if location.starts_with('/') {
        let rest = base
            .strip_prefix("https://")
            .ok_or_else(|| "Invalid redirect base URL.".to_owned())?;
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        return Ok(format!("https://{}{location}", &rest[..auth_end]));
    }
    Err("Blocked relative update redirect URL.".into())
}

fn safe_release_filename(url: &str) -> Result<String, String> {
    let without_q = url.split(['?', '#']).next().unwrap_or(url);
    let raw = without_q.rsplit('/').next().unwrap_or("");
    let ok = !raw.is_empty()
        && raw.len() <= 160
        && !raw.contains("..")
        && !raw.starts_with('.')
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !ok {
        return Err("Release URL contains an unsafe filename.".into());
    }
    Ok(raw.to_owned())
}

/// Parses a Sparkle 2 appcast XML document (no external entities) and returns the newest
/// full enclosure matching `channel`.
pub fn parse_appcast_xml(xml: &str, channel: UpdateChannel) -> Result<UpdateRelease, String> {
    let upper = xml.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err("Rejected appcast XML containing DOCTYPE or ENTITY declarations.".into());
    }
    let cleaned = sanitize_xml_comments_and_cdata(xml);
    let mut best: Option<UpdateRelease> = None;
    let mut rest = cleaned.as_str();
    while let Some((_, after_tag)) = rest.split_once("<item") {
        let Some(first_ch) = after_tag.chars().next() else {
            break;
        };
        if first_ch != '>' && !first_ch.is_ascii_whitespace() {
            rest = after_tag;
            continue;
        }
        let Some((_, body)) = after_tag.split_once('>') else {
            break;
        };
        let Some((item_raw, after)) = body.split_once("</item>") else {
            break;
        };
        rest = after;

        let item_no_deltas = strip_xml_block(item_raw, "sparkle:deltas");
        let item = strip_xml_block(&item_no_deltas, "description");
        let item_channel = xml_tag_text(&item, "sparkle:channel").unwrap_or_default();
        if channel == UpdateChannel::Stable && !item_channel.is_empty() {
            continue;
        }
        if !item_channel.is_empty() && !item_channel.eq_ignore_ascii_case("beta") {
            continue;
        }
        let Some(enc_tag) = find_opening_tag(&item, "enclosure") else {
            continue;
        };
        if let Some(os) = xml_attr(enc_tag, "sparkle:os")
            && !os.eq_ignore_ascii_case("macos")
        {
            continue;
        }
        let Some(download_url) = xml_attr(enc_tag, "url") else {
            continue;
        };
        let Some(signature) = xml_attr(enc_tag, "sparkle:edSignature") else {
            continue;
        };
        if validate_release_url(&download_url).is_err() {
            continue;
        }
        let build =
            xml_tag_text(&item, "sparkle:version").or_else(|| xml_attr(enc_tag, "sparkle:version"));
        let version = xml_tag_text(&item, "sparkle:shortVersionString")
            .or_else(|| xml_attr(enc_tag, "sparkle:shortVersionString"))
            .or_else(|| xml_tag_text(&item, "title"))
            .or_else(|| build.clone());
        let Some(version) = version else {
            continue;
        };
        let notes_url = xml_tag_text(&item, "sparkle:fullReleaseNotesLink")
            .or_else(|| xml_tag_text(&item, "link"))
            .filter(|u| validate_https_url(u, &["github.com", "regents.sh"], None).is_ok());
        let expected_bytes = xml_attr(enc_tag, "length").and_then(|s| s.parse::<u64>().ok());
        let candidate = UpdateRelease {
            version,
            build,
            notes_url,
            download_url,
            signature,
            sha256: None,
            expected_bytes,
            signature_kind: SignatureKind::SparkleEd25519,
        };
        if best.as_ref().is_none_or(|cur| {
            is_newer_release(
                &cur.version,
                cur.build.as_deref().unwrap_or(""),
                &candidate.version,
                candidate.build.as_deref(),
            )
        }) {
            best = Some(candidate);
        }
    }
    best.ok_or_else(|| {
        format!(
            "No signed macOS release found in {} appcast.",
            channel.label()
        )
    })
}

#[derive(Deserialize)]
struct TauriManifest {
    version: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    platforms: BTreeMap<String, TauriPlatformEntry>,
}

#[derive(Deserialize)]
struct TauriPlatformEntry {
    url: String,
    signature: String,
    #[serde(default)]
    sha256: Option<String>,
}

/// Parses a Tauri v2 updater JSON manifest (`beta-update.json` / `latest.json`).
pub fn parse_tauri_update_json(raw: &str, os: &str, arch: &str) -> Result<UpdateRelease, String> {
    let manifest: TauriManifest =
        serde_json::from_str(raw).map_err(|_| "Malformed JSON in update manifest.".to_owned())?;
    let keys: &[&str] = match (os, arch) {
        ("windows", "x86_64") => &[
            "windows-x86_64-nsis",
            "windows-x86_64-msi",
            "windows-x86_64",
        ],
        ("windows", "aarch64") => &[
            "windows-aarch64-nsis",
            "windows-aarch64-msi",
            "windows-aarch64",
        ],
        ("linux", "x86_64") => &["linux-x86_64-appimage", "linux-x86_64"],
        ("linux", "aarch64") => &["linux-aarch64-appimage", "linux-aarch64"],
        _ => &[],
    };
    let (download_url, signature, sha256) =
        if let Some(entry) = keys.iter().find_map(|k| manifest.platforms.get(*k)) {
            (
                entry.url.trim().to_owned(),
                entry.signature.trim().to_owned(),
                entry.sha256.clone(),
            )
        } else if manifest.platforms.is_empty()
            && let (Some(u), Some(s)) = (manifest.url, manifest.signature)
        {
            (u.trim().to_owned(), s.trim().to_owned(), manifest.sha256)
        } else {
            return Err(format!("No signed update artifact listed for {os}/{arch}."));
        };
    validate_release_url(&download_url)?;
    if signature.is_empty() {
        return Err("Update manifest entry is missing a Minisign signature.".into());
    }
    let version = manifest.version.trim().to_owned();
    if version.is_empty() {
        return Err("Update manifest is missing a version string.".into());
    }
    Ok(UpdateRelease {
        version,
        build: None,
        notes_url: Some(RELEASES_PAGE_URL.into()),
        download_url,
        signature,
        sha256,
        expected_bytes: None,
        signature_kind: SignatureKind::TauriMinisign,
    })
}

/// Returns `true` when `(cand_ver, cand_build)` is strictly newer than `(cur_ver, cur_build)`.
pub fn is_newer_release(
    cur_ver: &str,
    cur_build: &str,
    cand_ver: &str,
    cand_build: Option<&str>,
) -> bool {
    let parse_ver = |raw: &str| -> ([u64; 3], Option<String>) {
        let trimmed = raw.trim().trim_start_matches('v');
        let main = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre) = match main.split_once('-') {
            Some((c, p)) => (c, (!p.is_empty()).then(|| p.to_owned())),
            None => (main, None),
        };
        let mut nums = [0u64; 3];
        for (slot, part) in nums.iter_mut().zip(core.split('.')) {
            *slot = part.parse::<u64>().unwrap_or(0);
        }
        (nums, pre)
    };
    let (cur_n, cur_pre) = parse_ver(cur_ver);
    let (cand_n, cand_pre) = parse_ver(cand_ver);
    match cand_n.cmp(&cur_n) {
        CmpOrdering::Greater => return true,
        CmpOrdering::Less => return false,
        CmpOrdering::Equal => {}
    }
    match (&cur_pre, &cand_pre) {
        (Some(_), None) => return true,
        (None, Some(_)) => return false,
        (Some(a), Some(b)) if a != b => return compare_prerelease(b, a) == CmpOrdering::Greater,
        _ => {}
    }
    if let Some(cb) = cand_build.and_then(|s| s.trim().parse::<u64>().ok())
        && let Ok(cur_b) = cur_build.trim().parse::<u64>()
    {
        return cb > cur_b;
    }
    false
}

fn compare_prerelease(a: &str, b: &str) -> CmpOrdering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return CmpOrdering::Equal,
            (None, Some(_)) => return CmpOrdering::Less,
            (Some(_), None) => return CmpOrdering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => CmpOrdering::Less,
                    (Err(_), Ok(_)) => CmpOrdering::Greater,
                    (Err(_), Err(_)) => sa.cmp(sb),
                };
                if ord != CmpOrdering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn sanitize_xml_comments_and_cdata(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while !rest.is_empty() {
        let comment = rest.find("<!--");
        let cdata = rest.find("<![CDATA[");
        if let Some(start) = comment
            && cdata.is_none_or(|pos| start <= pos)
        {
            out.push_str(&rest[..start]);
            rest = rest[start + 4..]
                .split_once("-->")
                .map_or("", |(_, after)| after);
        } else if let Some(start) = cdata {
            out.push_str(&rest[..start]);
            let body = &rest[start + 9..];
            let (inner, after) = body.split_once("]]>").unwrap_or((body, ""));
            for ch in inner.chars() {
                match ch {
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    _ => out.push(ch),
                }
            }
            rest = after;
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

fn strip_xml_block(xml: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(idx) = find_tag_start(rest, &open) {
        out.push_str(&rest[..idx]);
        let Some(opening) = opening_tag(&rest[idx..]) else {
            return out;
        };
        rest = &rest[idx + opening.len()..];
        if !opening.ends_with("/>") {
            let Some((_, after)) = rest.split_once(&close) else {
                return out;
            };
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn find_tag_start(xml: &str, needle: &str) -> Option<usize> {
    xml.match_indices(needle).find_map(|(idx, _)| {
        xml.as_bytes()
            .get(idx + needle.len())
            .is_some_and(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'))
            .then_some(idx)
    })
}

fn opening_tag(xml: &str) -> Option<&str> {
    let mut quote = None;
    for (pos, b) in xml.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(&xml[..=pos]),
            None => {}
        }
    }
    None
}

fn find_opening_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let idx = find_tag_start(xml, &format!("<{tag}"))?;
    opening_tag(&xml[idx..])
}

fn xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = find_opening_tag(xml, tag)?;
    if open.ends_with("/>") {
        return None;
    }
    let (_, body) = xml.split_once(open)?;
    let (text, _) = body.split_once(&format!("</{tag}>"))?;
    let mut inner = text.trim();
    if let Some(stripped) = inner
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        inner = stripped.trim();
    }
    let decoded = decode_xml_entities(inner);
    (!decoded.is_empty()).then_some(decoded)
}

fn xml_attr(tag: &str, attr: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let needle = attr.as_bytes();
    let mut i = 1usize;
    while i + needle.len() < bytes.len() {
        if bytes[i - 1].is_ascii_whitespace() && &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let val_start = j + 1;
                    if let Some(rel_end) = bytes[val_start..].iter().position(|b| *b == quote) {
                        let raw = &tag[val_start..val_start + rel_end];
                        let decoded = decode_xml_entities(raw.trim());
                        return (!decoded.is_empty()).then_some(decoded);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn decode_xml_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn b64_decode(raw: &str) -> Result<Vec<u8>, String> {
    cloak_core::trust_bundle::decode_standard_base64(raw)
        .map_err(|e| format!("Invalid base64 in release signature: {e}"))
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
