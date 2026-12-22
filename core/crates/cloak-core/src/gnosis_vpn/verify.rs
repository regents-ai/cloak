//! Verified binary discovery and SHA-256 pinning for Gnosis VPN client binaries.
//!
//! Security boundary:
//! - Cloak NEVER spawns an unverified `gnosis_vpn-ctl`, `gnosis_vpn-root`, or `gnosis_vpn-worker`
//!   binary. Every candidate path is checked to ensure it is a regular non-symlink file with
//!   non-world-writable permissions on Unix, and its SHA-256 digest must match an explicit
//!   owner-confirmed pin (compared in constant time) before any command can be executed.
//! - Guided install instructions point only to official Gnosis VPN releases and include
//!   explicit checksum and GPG verification commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::app_platform::reject_symlink_path;
use crate::state::constant_time_eq;
use crate::trust_bundle::sha256_file_hex;

pub const GNOSIS_VPN_GENESIS_URL: &str = "https://genesis.vpn.gnosis.eth.limo/";
pub const GNOSIS_VPN_RELEASES_URL: &str = "https://github.com/gnosis/gnosis_vpn/releases/latest";
pub const GNOSIS_VPN_CLIENT_REPO_URL: &str = "https://github.com/gnosis/gnosis_vpn-client";
pub const GNOSIS_VPN_LATEST_VERSION: &str = "1.5.1";
pub const GNOSIS_VPN_GPG_KEY_ID: &str = "84F73FEA46D10972";
pub const GNOSIS_VPN_GPG_FINGERPRINT: &str = "9A30 8031 FD3B FE8E DBF5 076D 84F7 3FEA 46D1 0972";
pub const GNOSIS_VPN_CHAIN_ID: u64 = 100;

#[cfg(target_os = "macos")]
pub const DEFAULT_SOCKET_PATH: &str = "/var/run/gnosisvpn.sock";
#[cfg(target_os = "linux")]
pub const DEFAULT_SOCKET_PATH: &str = "/run/gnosisvpn/gnosisvpn.sock";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const DEFAULT_SOCKET_PATH: &str = "";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GnosisVpnBinaryRole {
    Ctl,
    Root,
    Worker,
}

impl GnosisVpnBinaryRole {
    pub const ALL: [Self; 3] = [Self::Ctl, Self::Root, Self::Worker];

    pub const fn binary_name(self) -> &'static str {
        match self {
            Self::Ctl => "gnosis_vpn-ctl",
            Self::Root => "gnosis_vpn-root",
            Self::Worker => "gnosis_vpn-worker",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Ctl => "ctl",
            Self::Root => "root",
            Self::Worker => "worker",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ctl" | "gnosis_vpn-ctl" => Some(Self::Ctl),
            "root" | "gnosis_vpn-root" => Some(Self::Root),
            "worker" | "gnosis_vpn-worker" => Some(Self::Worker),
            _ => None,
        }
    }

    pub const fn privilege_summary(self) -> &'static str {
        match self {
            Self::Ctl => "Unprivileged control CLI speaking JSON over the local daemon socket.",
            Self::Root => {
                "Privileged system daemon managing WireGuard routing and worker spawning."
            }
            Self::Worker => "Per-user unprivileged HOPR mixnet, Safe, and PIX session worker.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BinaryPinState {
    Verified,
    NotInstalled,
    Unpinned,
    HashMismatch,
    UnsafePath,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedBinaryEntry {
    pub role: GnosisVpnBinaryRole,
    pub path: String,
    pub sha256: String,
    pub pinned_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnBinaryStatus {
    pub role: GnosisVpnBinaryRole,
    pub binary_name: String,
    pub privilege_summary: String,
    pub state: BinaryPinState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnInstallStep {
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnInstallGuide {
    pub platform: String,
    pub native_daemon_supported: bool,
    pub latest_release_version: String,
    pub genesis_url: String,
    pub releases_url: String,
    pub repo_url: String,
    pub gpg_key_id: String,
    pub gpg_fingerprint: String,
    pub summary: String,
    pub steps: Vec<GnosisVpnInstallStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GnosisVpnBinaryReport {
    pub ctl_verified: bool,
    pub all_discovered_verified: bool,
    pub socket_path: String,
    pub socket_exists: bool,
    pub binaries: Vec<GnosisVpnBinaryStatus>,
    pub install_guide: GnosisVpnInstallGuide,
}

pub fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .strip_prefix("sha256:")
        .or_else(|| raw.trim().strip_prefix("SHA256:"))
        .unwrap_or(raw.trim())
        .trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn standard_install_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/Applications/Gnosis VPN.app/Contents/MacOS"),
            PathBuf::from("/Applications/GnosisVPN.app/Contents/MacOS"),
            PathBuf::from("/Library/Application Support/GnosisVPN/bin"),
            PathBuf::from("/usr/bin"),
        ]
    }
    #[cfg(target_os = "linux")]
    {
        vec![
            PathBuf::from("/usr/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/libexec/gnosisvpn"),
            PathBuf::from("/opt/gnosisvpn/bin"),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

pub fn validate_pinned_binary_location(
    role: GnosisVpnBinaryRole,
    path: &Path,
    allowed_dirs: &[PathBuf],
) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Binary path must be absolute.".into());
    }
    if path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )
    }) {
        return Err("Binary path must not contain '.' or '..' segments.".into());
    }
    let expected_name = role.binary_name();
    let actual_name = path.file_name().and_then(|n| n.to_str());
    if actual_name != Some(expected_name) {
        return Err(format!(
            "Binary filename must exactly match '{expected_name}'."
        ));
    }
    let Some(parent) = path.parent() else {
        return Err("Binary path must have a parent directory.".into());
    };
    if !allowed_dirs.iter().any(|dir| dir.as_path() == parent) {
        return Err(format!(
            "{expected_name} must reside in an approved system install directory."
        ));
    }
    Ok(())
}

pub fn validate_socket_path(path: &Path) -> Result<(), String> {
    let raw = path
        .to_str()
        .ok_or_else(|| "Socket path must be valid UTF-8.".to_string())?;
    if raw.is_empty() || raw.starts_with('-') || !path.is_absolute() {
        return Err("Socket path must be an absolute path not starting with '-'.".into());
    }
    if raw.chars().any(char::is_control) {
        return Err("Socket path contains control characters.".into());
    }
    reject_symlink_path(path).map_err(|e| format!("Refusing symlinked socket path: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.file_type().is_socket() => {
                return Err("Socket path exists but is not a Unix domain socket.".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not inspect socket path: {e}")),
        }
    }
    Ok(())
}

pub fn is_safe_binary_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Binary path must be absolute.".into());
    }
    reject_symlink_path(path).map_err(|e| format!("Refusing symlinked binary path: {e}"))?;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Could not inspect binary metadata: {e}"))?;
    if !meta.file_type().is_file() {
        return Err("Path is not a regular executable file.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let euid = unsafe { libc::geteuid() };
        let mode = meta.permissions().mode();
        if mode & 0o022 != 0 {
            return Err("Refusing group- or world-writable binary.".into());
        }
        if mode & 0o111 == 0 {
            return Err("Binary does not have execute permission.".into());
        }
        if meta.uid() != 0 && meta.uid() != euid {
            return Err("Binary must be owned by root or the current user.".into());
        }
        let parent = path
            .parent()
            .ok_or_else(|| "Binary path must have a parent directory.".to_string())?;
        let pmeta = std::fs::symlink_metadata(parent)
            .map_err(|e| format!("Could not inspect parent directory metadata: {e}"))?;
        if !pmeta.file_type().is_dir() {
            return Err("Binary parent path is not a directory.".into());
        }
        if pmeta.permissions().mode() & 0o022 != 0 {
            return Err("Refusing binary inside a group- or world-writable directory.".into());
        }
        if pmeta.uid() != 0 && pmeta.uid() != euid {
            return Err(
                "Binary parent directory must be owned by root or the current user.".into(),
            );
        }
    }
    Ok(())
}

pub fn discover_binary_in_dirs(role: GnosisVpnBinaryRole, dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = role.binary_name();
    for dir in dirs {
        let candidate = dir.join(name);
        if std::fs::symlink_metadata(&candidate).is_ok() {
            return Some(candidate);
        }
    }
    None
}

pub fn inspect_single_binary(
    role: GnosisVpnBinaryRole,
    pinned: Option<&PinnedBinaryEntry>,
    search_dirs: &[PathBuf],
) -> GnosisVpnBinaryStatus {
    let candidate = if let Some(pin) = pinned {
        let p = PathBuf::from(&pin.path);
        if let Err(reason) = validate_pinned_binary_location(role, &p, search_dirs) {
            return GnosisVpnBinaryStatus {
                role,
                binary_name: role.binary_name().into(),
                privilege_summary: role.privilege_summary().into(),
                state: BinaryPinState::UnsafePath,
                resolved_path: Some(pin.path.clone()),
                observed_sha256: None,
                pinned_sha256: Some(pin.sha256.clone()),
                detail: Some(reason),
            };
        }
        if std::fs::symlink_metadata(&p).is_ok() {
            Some(p)
        } else {
            None
        }
    } else {
        discover_binary_in_dirs(role, search_dirs)
    };

    let Some(path) = candidate else {
        return GnosisVpnBinaryStatus {
            role,
            binary_name: role.binary_name().into(),
            privilege_summary: role.privilege_summary().into(),
            state: BinaryPinState::NotInstalled,
            resolved_path: pinned.map(|p| p.path.clone()),
            observed_sha256: None,
            pinned_sha256: pinned.map(|p| p.sha256.clone()),
            detail: Some(format!(
                "{} was not found in standard system install paths.",
                role.binary_name()
            )),
        };
    };

    let path_str = path.to_string_lossy().into_owned();
    if let Err(reason) = is_safe_binary_path(&path) {
        return GnosisVpnBinaryStatus {
            role,
            binary_name: role.binary_name().into(),
            privilege_summary: role.privilege_summary().into(),
            state: BinaryPinState::UnsafePath,
            resolved_path: Some(path_str),
            observed_sha256: None,
            pinned_sha256: pinned.map(|p| p.sha256.clone()),
            detail: Some(reason),
        };
    }

    let observed = match sha256_file_hex(&path) {
        Ok(hash) => hash.to_ascii_lowercase(),
        Err(e) => {
            let detail = if role == GnosisVpnBinaryRole::Root
                && e.kind() == std::io::ErrorKind::PermissionDenied
            {
                concat!(
                    "Installed with root-only permissions (0750) for the system daemon; ",
                    "only gnosis_vpn-ctl needs a SHA-256 pin."
                )
                .into()
            } else {
                format!("Could not hash binary: {e}")
            };
            return GnosisVpnBinaryStatus {
                role,
                binary_name: role.binary_name().into(),
                privilege_summary: role.privilege_summary().into(),
                state: BinaryPinState::Unreadable,
                resolved_path: Some(path_str),
                observed_sha256: None,
                pinned_sha256: pinned.map(|p| p.sha256.clone()),
                detail: Some(detail),
            };
        }
    };

    let Some(pin) = pinned else {
        return GnosisVpnBinaryStatus {
            role,
            binary_name: role.binary_name().into(),
            privilege_summary: role.privilege_summary().into(),
            state: BinaryPinState::Unpinned,
            resolved_path: Some(path_str),
            observed_sha256: Some(observed),
            pinned_sha256: None,
            detail: Some(
                "Binary found locally, but its SHA-256 digest is not pinned yet. Verify against official release checksums before pinning."
                    .into(),
            ),
        };
    };

    let expected = pin.sha256.to_ascii_lowercase();
    if !constant_time_eq(observed.as_bytes(), expected.as_bytes()) {
        return GnosisVpnBinaryStatus {
            role,
            binary_name: role.binary_name().into(),
            privilege_summary: role.privilege_summary().into(),
            state: BinaryPinState::HashMismatch,
            resolved_path: Some(path_str),
            observed_sha256: Some(observed),
            pinned_sha256: Some(expected),
            detail: Some(
                "SHA-256 mismatch against pinned digest. Cloak blocks execution until you verify and re-pin."
                    .into(),
            ),
        };
    }

    GnosisVpnBinaryStatus {
        role,
        binary_name: role.binary_name().into(),
        privilege_summary: role.privilege_summary().into(),
        state: BinaryPinState::Verified,
        resolved_path: Some(path_str),
        observed_sha256: Some(observed),
        pinned_sha256: Some(expected),
        detail: Some("Verified SHA-256 matches owner-pinned digest.".into()),
    }
}

fn make_install_guide(
    platform: &str,
    native_daemon_supported: bool,
    summary: &str,
    steps: Vec<GnosisVpnInstallStep>,
) -> GnosisVpnInstallGuide {
    GnosisVpnInstallGuide {
        platform: platform.into(),
        native_daemon_supported,
        latest_release_version: GNOSIS_VPN_LATEST_VERSION.into(),
        genesis_url: GNOSIS_VPN_GENESIS_URL.into(),
        releases_url: GNOSIS_VPN_RELEASES_URL.into(),
        repo_url: GNOSIS_VPN_CLIENT_REPO_URL.into(),
        gpg_key_id: GNOSIS_VPN_GPG_KEY_ID.into(),
        gpg_fingerprint: GNOSIS_VPN_GPG_FINGERPRINT.into(),
        summary: summary.into(),
        steps,
    }
}

pub fn build_install_guide(platform: &str) -> GnosisVpnInstallGuide {
    let v = GNOSIS_VPN_LATEST_VERSION;
    match platform {
        "macos" => make_install_guide(
            "macos",
            true,
            concat!(
                "Run Steps 1 and 2 in Terminal to install Gnosis VPN, click Check Installation ",
                "in Cloak, then cross-check and pin gnosis_vpn-ctl in Step 3."
            ),
            vec![
                GnosisVpnInstallStep {
                    label: "Step 1: Download & verify signed macOS package".into(),
                    command: format!(
                        concat!(
                            "BASE=https://github.com/gnosis/gnosis_vpn/releases/download/v{v}\n",
                            "curl -fsSLO \"$BASE/gnosisvpn_{v}_arm64.pkg\" ",
                            "&& curl -fsSLO \"$BASE/gnosisvpn_{v}_arm64.pkg.sha256\" ",
                            "&& shasum -a 256 -c gnosisvpn_{v}_arm64.pkg.sha256",
                        ),
                        v = v,
                    ),
                },
                GnosisVpnInstallStep {
                    label: "Step 2: Run the macOS installer".into(),
                    command: format!("open gnosisvpn_{v}_arm64.pkg"),
                },
                GnosisVpnInstallStep {
                    label:
                        "Step 3: Print installed gnosis_vpn-ctl SHA-256 (after installer finishes)"
                            .into(),
                    command: "shasum -a 256 /usr/local/bin/gnosis_vpn-ctl".into(),
                },
            ],
        ),
        "linux" => make_install_guide(
            "linux",
            true,
            concat!(
                "Run Steps 1–3 in Terminal to verify and install the signed package, click Check ",
                "Installation in Cloak, then cross-check and pin gnosis_vpn-ctl in Step 4."
            ),
            vec![
                GnosisVpnInstallStep {
                    label: "Step 1: Verify fingerprint and import Gnosis VPN release GPG key"
                        .into(),
                    command: concat!(
                        "curl -fsSLO https://raw.githubusercontent.com/gnosis/gnosis_vpn-client/",
                        "main/gnosisvpn-public-key.asc\n",
                        "gpg --batch --show-keys --with-colons gnosisvpn-public-key.asc ",
                        "| grep -q '^fpr:::::::::9A308031FD3BFE8EDBF5076D84F73FEA46D10972:$' ",
                        "&& gpg --import gnosisvpn-public-key.asc",
                    )
                    .into(),
                },
                GnosisVpnInstallStep {
                    label: "Step 2: Download & verify signed .deb package".into(),
                    command: format!(
                        concat!(
                            "BASE=https://github.com/gnosis/gnosis_vpn/releases/download/v{v}\n",
                            "curl -fsSLO \"$BASE/gnosisvpn_{v}_amd64.deb\" ",
                            "&& curl -fsSLO \"$BASE/gnosisvpn_{v}_amd64.deb.sha256\" ",
                            "&& curl -fsSLO \"$BASE/gnosisvpn_{v}_amd64.deb.asc\"\n",
                            "sha256sum -c gnosisvpn_{v}_amd64.deb.sha256 ",
                            "&& gpg --verify gnosisvpn_{v}_amd64.deb.asc gnosisvpn_{v}_amd64.deb",
                        ),
                        v = v,
                    ),
                },
                GnosisVpnInstallStep {
                    label: "Step 3: Install package".into(),
                    command: format!("sudo apt install ./gnosisvpn_{v}_amd64.deb"),
                },
                GnosisVpnInstallStep {
                    label:
                        "Step 4: Print installed gnosis_vpn-ctl SHA-256 (after install finishes)"
                            .into(),
                    command: concat!(
                        "CTL=\"$(command -v gnosis_vpn-ctl || echo /usr/bin/gnosis_vpn-ctl)\" ",
                        "&& sha256sum \"$CTL\"",
                    )
                    .into(),
                },
            ],
        ),
        _ => make_install_guide(
            platform,
            false,
            concat!(
                "Upstream Gnosis VPN currently ships native system daemons for macOS and Linux. ",
                "Windows support is tracked upstream; Cloak's app-scoped Tor remains available now."
            ),
            vec![GnosisVpnInstallStep {
                label: "Track upstream Gnosis VPN releases and Windows roadmap".into(),
                command: format!("echo {GNOSIS_VPN_RELEASES_URL}"),
            }],
        ),
    }
}

pub fn current_platform_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        "unknown"
    }
}

pub fn inspect_binaries(
    pins: &BTreeMap<String, PinnedBinaryEntry>,
    search_dirs: &[PathBuf],
    socket_path: &Path,
    platform: &str,
) -> GnosisVpnBinaryReport {
    let binaries: Vec<GnosisVpnBinaryStatus> = GnosisVpnBinaryRole::ALL
        .iter()
        .map(|&role| inspect_single_binary(role, pins.get(role.key()), search_dirs))
        .collect();
    let ctl_verified = binaries
        .iter()
        .any(|b| b.role == GnosisVpnBinaryRole::Ctl && b.state == BinaryPinState::Verified);
    let all_discovered_verified = binaries
        .iter()
        .filter(|b| b.state != BinaryPinState::NotInstalled)
        .all(|b| b.state == BinaryPinState::Verified)
        && ctl_verified;
    let socket_exists = !socket_path.as_os_str().is_empty() && socket_path.exists();

    GnosisVpnBinaryReport {
        ctl_verified,
        all_discovered_verified,
        socket_path: socket_path.to_string_lossy().into_owned(),
        socket_exists,
        binaries,
        install_guide: build_install_guide(platform),
    }
}

pub fn verify_ctl_for_execution(
    pins: &BTreeMap<String, PinnedBinaryEntry>,
    search_dirs: &[PathBuf],
) -> Result<(PathBuf, String), (&'static str, String)> {
    let status = inspect_single_binary(
        GnosisVpnBinaryRole::Ctl,
        pins.get(GnosisVpnBinaryRole::Ctl.key()),
        search_dirs,
    );
    match status.state {
        BinaryPinState::Verified => {
            let path = status
                .resolved_path
                .map(PathBuf::from)
                .ok_or(("gnosis_vpn_not_installed", "gnosis_vpn-ctl path missing.".into()))?;
            let hash = status
                .observed_sha256
                .ok_or(("gnosis_vpn_unverified", "gnosis_vpn-ctl digest missing.".into()))?;
            Ok((path, hash))
        }
        BinaryPinState::NotInstalled => Err((
            "gnosis_vpn_not_installed",
            "gnosis_vpn-ctl is not installed. Follow the verified install guide before starting."
                .into(),
        )),
        BinaryPinState::Unpinned => Err((
            "gnosis_vpn_pin_required",
            "gnosis_vpn-ctl was found locally, but its SHA-256 digest must be confirmed and pinned before Cloak will run it."
                .into(),
        )),
        BinaryPinState::HashMismatch => Err((
            "gnosis_vpn_hash_mismatch",
            "gnosis_vpn-ctl SHA-256 does not match your pinned digest. Execution is blocked until verified."
                .into(),
        )),
        BinaryPinState::UnsafePath => Err((
            "gnosis_vpn_unsafe_binary",
            status
                .detail
                .unwrap_or_else(|| "gnosis_vpn-ctl failed path and permission verification.".into()),
        )),
        BinaryPinState::Unreadable => Err((
            "gnosis_vpn_unreadable_binary",
            status
                .detail
                .unwrap_or_else(|| "Could not read gnosis_vpn-ctl to verify SHA-256.".into()),
        )),
    }
}
