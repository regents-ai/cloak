//! UI-agnostic signed auto-updater backend for Regents Cloak (`regents-ai/cloak`).
//!
//! Submodules:
//! - `download`: allowlisted HTTPS feed fetch, ML-DSA-65 sidecar fetch, and `.part` atomic staging.
//! - `verify`: ML-DSA-65 / Sparkle Ed25519 / Tauri Minisign verification, URL allowlisting,
//!   and appcast XML / Tauri JSON manifest parsing.

mod download;
#[cfg(target_os = "macos")]
mod macos;
mod verify;

pub use cloak_platform::UpdateChannel;
pub(crate) use download::{HttpsStreamOutcome, HttpsStreamSpec, stream_https_checked};
pub use download::{download_and_verify_release, fetch_and_compare_updates};
pub use verify::{
    is_newer_release, parse_appcast_xml, parse_tauri_update_json, validate_https_url,
    verify_sparkle_ed25519_with_key,
};

use crate::domains::host_fs_ops::remove_path_best_effort;
use cloak_core::state::constant_time_eq;
use cloak_core::storage::{open_regular_file_no_follow, reject_symlink_path};
use cloak_core::trust_bundle::{read_capped, sha256_file_hex, sha256_hex};
use cloak_platform::{PlatformCapabilities, UpdaterInstallMode};
#[cfg(unix)]
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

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

pub(crate) const MAX_UPDATE_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/regents-ai/cloak/releases/download/";
pub(crate) const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

pub fn format_display_version(version: &str, build: Option<&str>) -> String {
    match build {
        Some(b) if !b.is_empty() && b != version => format!("{version} ({b})"),
        _ => version.to_owned(),
    }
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
        format_display_version(&self.version, self.build.as_deref())
    }

    pub fn checksums_url(&self) -> Result<String, String> {
        verify::validate_release_url(&self.download_url)?;
        let (base, _) = self
            .download_url
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .rsplit_once('/')
            .ok_or("Malformed update URL.")?;
        Ok(format!("{base}/SHA256SUMS.txt"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedUpdate {
    pub release: UpdateRelease,
    pub path: PathBuf,
    pub sha256: String,
    // Retain the signed manifest for offline bundle verification at install time.
    signed_sums: Option<Arc<str>>,
}

pub enum InstallAction {
    Preview(PathBuf),
    Restart(Box<dyn FnOnce() -> Result<PathBuf, String> + Send>),
    External(Box<VerifiedUpdate>),
}

impl VerifiedUpdate {
    pub fn has_signed_checksum(&self) -> bool {
        self.signed_sums.is_some()
    }

    pub fn copy_verified(&self, dest: &Path) -> Result<(), String> {
        let source = open_update_archive(&self.path, "downloaded update")?;
        let mut file = tempfile::NamedTempFile::new_in(dest.parent().ok_or("Missing folder.")?)
            .map_err(|_| "Choose a writable folder.")?;
        // Keep a second full-sized installer out of memory. Only publish the copy
        // after checking the exact bytes written to the destination filesystem.
        let count = std::io::copy(&mut source.take(MAX_UPDATE_ARCHIVE_BYTES + 1), &mut file)
            .and_then(|n| file.as_file().sync_all().map(|()| n))
            .map_err(|_| "Couldn’t save the update. Check available space.")?;
        if count > MAX_UPDATE_ARCHIVE_BYTES
            || sha256_file_hex(file.path()).as_ref().ok() != Some(&self.sha256)
        {
            return Err("The download has changed. Download the update again.".into());
        }
        file.persist_noclobber(dest)
            .map_err(|_| "Couldn’t save the update. Choose a new filename.")?;
        Ok(())
    }

    pub fn prepare_install(self, is_dev: bool) -> Result<InstallAction, String> {
        #[cfg(target_os = "macos")]
        if !is_dev {
            let exe = std::env::current_exe().map_err(|_| "Couldn’t locate the running app.")?;
            return macos::prepare(&self, &exe);
        }
        reverify_staged_update_digest(&self.path, &self.sha256)?;
        if is_dev {
            Ok(InstallAction::Preview(self.path))
        } else {
            Ok(InstallAction::External(Box::new(self)))
        }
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
    Verified(VerifiedUpdate),
    Error(String),
}

impl UpdaterState {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Verifying { .. }
        )
    }

    pub fn release(&self) -> Option<&UpdateRelease> {
        match self {
            Self::UpdateAvailable(r)
            | Self::Downloading { release: r, .. }
            | Self::Verifying { release: r } => Some(r),
            Self::Verified(update) => Some(&update.release),
            _ => None,
        }
    }

    pub fn available_version(&self) -> Option<String> {
        self.release().map(|r| r.version.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdaterSnapshot {
    pub install_pending: bool,
    pub channel: UpdateChannel,
    pub state: UpdaterState,
    pub status_notice: Option<String>,
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Progress { bytes_done: u64, total_bytes: u64 },
    Verifying(UpdateRelease),
    Finished(Result<UpdaterState, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxUpdateArtifact {
    AppImage,
    Package,
    Other,
}

pub fn classify_linux_update_artifact(path: &Path) -> LinuxUpdateArtifact {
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

/// Validates that a staged update path lives inside `<data_dir>/updates` with zero symlinks.
pub fn validate_staged_update_path(data_dir: &Path, path: &Path) -> Result<(), String> {
    let updates_dir = data_dir.join("updates");
    if !path.starts_with(&updates_dir) || reject_symlink_path(path).is_err() {
        return Err("Refused to open staged update outside the verified updates folder.".into());
    }
    Ok(())
}

/// Re-hashes a staged update archive on disk before launch, deleting tampered files immediately.
pub fn reverify_staged_update_digest(path: &Path, expected_sha: &str) -> Result<(), String> {
    let actual = sha256_hex(&read_update_archive(path, "staged update archive")?);
    if !constant_time_eq(actual.as_bytes(), expected_sha.as_bytes()) {
        remove_path_best_effort(path, false);
        return Err("Staged update digest changed on disk — deleted unverified file.".to_owned());
    }
    Ok(())
}

fn open_update_archive(path: &Path, label: &str) -> Result<std::fs::File, String> {
    let (file, meta) = open_regular_file_no_follow(path, label)
        .map_err(|e| format!("Could not open {label}: {e}"))?
        .ok_or_else(|| format!("Missing {label}. Download the update again."))?;
    if meta.len() > MAX_UPDATE_ARCHIVE_BYTES {
        return Err("Update archive exceeds the size limit.".into());
    }
    Ok(file)
}

pub(super) fn read_update_archive(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    read_capped(open_update_archive(path, label)?, MAX_UPDATE_ARCHIVE_BYTES)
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

fn make_owner_executable(path: &Path) -> std::io::Result<()> {
    reject_symlink_path(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn launch_verified_installer(path: &Path, release: &UpdateRelease) -> String {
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
        UpdaterInstallMode::MacOsAppBundle => "Use Install and Restart in Cloak Settings.".into(),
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
