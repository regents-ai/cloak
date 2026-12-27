//! Native cross-platform Rust host operations for Darkbloom (`Work -> Darkbloom`).
//!
//! Keeps all OS-specific verification (`codesign`, `tar`, `plutil`, `pmset`, `sysctl`)
//! inside `cloak-core` so the GPUI desktop shell stays 100% platform-agnostic.

use std::path::Path;
use std::sync::atomic::AtomicBool;
#[cfg(target_os = "macos")]
use std::time::Duration;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::{fs, path::PathBuf, sync::atomic::Ordering};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use serde::Deserialize;
use serde_json::Value;

use crate::integration_kit::TypedStore;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use crate::{
    integration_kit::{DirectHttpOptions, IntegrationHttp},
    storage::reject_symlink_path,
};

pub const RELEASE_METADATA_URL: &str =
    "https://api.darkbloom.dev/v1/releases/latest?platform=macos-arm64";
pub const DARKBLOOM_CODESIGN_REQUIREMENT: &str = concat!(
    r#"anchor apple generic and identifier "io.darkbloom.provider" "#,
    r#"and certificate leaf[subject.OU] = "SLDQ2GJ6TL" "#,
    r#"and certificate leaf = H"95b67556e04653f56ba5411d20d33dd263ef6e2a""#,
);
pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "api.darkbloom.dev",
    "darkbloom.dev",
    "releases.darkbloom.dev",
    "pub-3d1cb668259340eeb2276e1d375c846d.r2.dev",
    "github.com",
    "objects.githubusercontent.com",
];
pub const MIN_DARKBLOOM_VERSION: [u32; 3] = [0, 10, 16];
pub const MAX_BUNDLE_BYTES: u64 = 4 * 1_073_741_824;
pub const MAX_ARCHIVE_LISTING_BYTES: usize = 16 * 1_048_576;

const SETTINGS_FILE: &str = "darkbloom_ui_settings.json";
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// Host battery, Low Power Mode, and thermal state sampled for Darkbloom QoS enforcement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostPowerThermal {
    pub on_battery: bool,
    pub low_power_mode: bool,
    pub thermal_high: bool,
    pub detail: Option<String>,
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseRecord {
    version: String,
    url: String,
    bundle_hash: String,
    #[serde(default)]
    binary_hash: Option<String>,
    #[serde(default)]
    metallib_hash: Option<String>,
}

/// Strictly side-effect-free reader for `<data_dir>/darkbloom_ui_settings.json` returning whether
/// Instant Handoff (`darkbloomLocalHandoff`) is enabled for local OpenAI loopback discovery.
pub fn read_darkbloom_local_handoff_enabled(data_dir: &Path) -> bool {
    TypedStore::<Value>::with_options(
        data_dir.join(SETTINGS_FILE),
        MAX_SETTINGS_BYTES,
        "Darkbloom UI settings",
    )
    .load_opt_read_only()
    .ok()
    .flatten()
    .and_then(|val| val.get("darkbloomLocalHandoff").and_then(Value::as_bool))
    .unwrap_or(false)
}

pub fn parse_release_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().split('.');
    let mut next_u32 = || {
        let s = parts.next()?;
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let out = [next_u32()?, next_u32()?, next_u32()?];
    parts.next().is_none().then_some(out)
}

pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_allowed_download_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    url.scheme().eq_ignore_ascii_case("https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|h| {
            let lower = h.to_ascii_lowercase();
            ALLOWED_DOWNLOAD_HOSTS
                .iter()
                .any(|allowed| *allowed == lower)
        })
}

pub fn is_safe_archive_member(entry: &str) -> bool {
    let t = entry.trim();
    !t.is_empty()
        && !t.starts_with('/')
        && !t.starts_with('\\')
        && !t.contains('\0')
        && !t.split('/').any(|seg| seg == "..")
}

pub fn is_safe_relative_link_target(member_path: &str, target: &str) -> bool {
    let clean = target.trim();
    if clean.is_empty() || clean.starts_with('/') || clean.starts_with('\\') || clean.contains('\0')
    {
        return false;
    }
    let mut stack: Vec<&str> = Vec::new();
    let parent = member_path.rsplit_once('/').map_or("", |(p, _)| p);
    for seg in parent.split('/').chain(clean.split('/')) {
        match seg {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return false;
                }
            }
            part => stack.push(part),
        }
    }
    stack.first().copied() == Some("Darkbloom.app")
}

/// Validates a single `tar -tvzf` verbose listing line against path traversal, absolute
/// targets, escaping symlinks/hardlinks, and disallowed device/FIFO entry types.
pub fn is_safe_verbose_tar_line(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(mode_char) = trimmed.chars().next() else {
        return false;
    };
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    for _ in 0..8 {
        while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            return false;
        }
    }
    let payload = &trimmed[i..];
    match mode_char {
        'l' => payload
            .split_once(" -> ")
            .is_some_and(|(m, t)| is_safe_archive_member(m) && is_safe_relative_link_target(m, t)),
        'h' => payload
            .split_once(" link to ")
            .is_some_and(|(m, t)| is_safe_archive_member(m) && is_safe_archive_member(t)),
        '-' | 'd' => is_safe_archive_member(payload),
        _ => false,
    }
}

/// Samples current host battery, Low Power Mode, and thermal pressure for QoS pausing.
pub fn sample_host_power_thermal() -> HostPowerThermal {
    #[cfg(target_os = "macos")]
    {
        sample_macos_power_thermal()
    }
    #[cfg(not(target_os = "macos"))]
    {
        HostPowerThermal::default()
    }
}

#[cfg(target_os = "macos")]
fn sample_macos_power_thermal() -> HostPowerThermal {
    let two_s = Duration::from_secs(2);
    let on_battery = run_command_bounded("/usr/bin/pmset", &["-g", "batt"], two_s)
        .is_ok_and(|b| b.contains("Battery Power"));
    let low_power_mode = run_command_bounded("/usr/bin/pmset", &["-g"], two_s).is_ok_and(|s| {
        s.lines().any(|l| {
            let t = l.trim();
            t.starts_with("lowpowermode") && t.split_whitespace().nth(1) == Some("1")
        })
    });
    let thermal_high = run_command_bounded(
        "/usr/sbin/sysctl",
        &["-n", "machdep.xcpm.cpu_thermal_level"],
        two_s,
    )
    .is_ok_and(|t| t.trim().parse::<u32>().is_ok_and(|lvl| lvl >= 70));
    let reasons: Vec<&str> = [
        on_battery.then_some("battery power"),
        low_power_mode.then_some("Low Power Mode"),
        thermal_high.then_some("elevated thermal level"),
    ]
    .into_iter()
    .flatten()
    .collect();
    HostPowerThermal {
        on_battery,
        low_power_mode,
        thermal_high,
        detail: (!reasons.is_empty()).then(|| reasons.join(", ")),
    }
}

/// Starts or reconnects the verified `~/.darkbloom/bin/darkbloom` daemon via `desktop ensure`.
pub fn ensure_darkbloom_daemon_blocking(home_dir: &Path) -> Result<String, String> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let root = home_dir.join(".darkbloom");
        reject_symlink_path(&root)
            .map_err(|e| format!("Refusing symlinked ~/.darkbloom directory: {e}"))?;
        let cli = root.join("bin").join("darkbloom");
        if !cli.exists() {
            return Err(
                "Darkbloom runtime is not installed yet. Click Install Verified Darkbloom first."
                    .into(),
            );
        }
        let canon_root =
            fs::canonicalize(&root).map_err(|e| format!("Could not resolve ~/.darkbloom: {e}"))?;
        let canon_cli = fs::canonicalize(&cli)
            .map_err(|e| format!("Could not resolve Darkbloom binary: {e}"))?;
        if !canon_cli.starts_with(&canon_root) {
            return Err("Refusing Darkbloom binary that resolves outside ~/.darkbloom.".into());
        }
        verify_darkbloom_codesign(&canon_cli)?;
        let out = run_command_bounded(
            &canon_cli.to_string_lossy(),
            &["desktop", "ensure"],
            Duration::from_secs(20),
        )?;
        let trimmed = out.trim();
        Ok(if trimmed.is_empty() {
            "Verified Darkbloom daemon started and ready on 127.0.0.1.".into()
        } else {
            format!(
                "Darkbloom daemon ready: {}",
                trimmed.lines().last().unwrap_or(trimmed)
            )
        })
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = home_dir;
        Err("Darkbloom host runtime requires an Apple Silicon Mac.".into())
    }
}

/// Downloads, SHA-256 verifies, inspects, Apple Developer ID signature verifies, and
/// atomically installs the latest signed Darkbloom release into `~/.darkbloom`.
pub async fn install_verified_darkbloom(
    home_dir: &Path,
    cancel: &AtomicBool,
    can_commit: &(dyn Fn() -> bool + Send + Sync),
) -> Result<String, String> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        install_verified_darkbloom_macos(home_dir, cancel, can_commit).await
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = (home_dir, cancel, can_commit);
        Err("Darkbloom host runtime requires an Apple Silicon Mac.".into())
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn verify_darkbloom_codesign(path: &Path) -> Result<(), String> {
    let mut args = vec!["--verify", "--strict"];
    if path.is_dir() {
        args.push("--deep");
    }
    let path_str = path.to_string_lossy().into_owned();
    args.extend(["-R", DARKBLOOM_CODESIGN_REQUIREMENT, &path_str]);
    run_command_bounded("/usr/bin/codesign", &args, Duration::from_secs(20))
        .map(|_| ())
        .map_err(|e| {
            format!(
                "Apple Developer ID signature verification failed (Team SLDQ2GJ6TL required): {e}"
            )
        })
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
struct StagingGuard(PathBuf);

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn verify_optional_file_sha256(
    path: &Path,
    expected: Option<&str>,
    missing_msg: &str,
    mismatch_msg: &str,
) -> Result<(), String> {
    if let Some(exp) = expected {
        if !path.is_file() {
            return Err(missing_msg.into());
        }
        if !sha256_file(path)?.eq_ignore_ascii_case(exp) {
            return Err(mismatch_msg.into());
        }
    }
    Ok(())
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
async fn install_verified_darkbloom_macos(
    home_dir: &Path,
    cancel: &AtomicBool,
    can_commit: &(dyn Fn() -> bool + Send + Sync),
) -> Result<String, String> {
    use crate::storage::{make_owner_only_dir, set_owner_only_file_permissions};
    use sha2::{Digest as _, Sha256};
    use std::io::Write as _;

    let check_ok = || {
        if cancel.load(Ordering::Acquire) || !can_commit() {
            Err(
                "Install cancelled or blocked because privacy posture or session state changed."
                    .to_owned(),
            )
        } else {
            Ok(())
        }
    };
    check_ok()?;

    let client = IntegrationHttp::build_direct(DirectHttpOptions {
        timeout: Duration::from_secs(600),
        user_agent: Some("RegentsCloak/0.12"),
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;

    let meta_resp = client
        .get(RELEASE_METADATA_URL)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Release lookup failed: {e}"))?;
    if !meta_resp.status().is_success() {
        return Err(format!(
            "api.darkbloom.dev returned HTTP {} for latest release.",
            meta_resp.status().as_u16()
        ));
    }
    let meta_bytes = read_response_capped(meta_resp, 1_048_576, cancel, can_commit).await?;
    let rec: ReleaseRecord = serde_json::from_slice(&meta_bytes)
        .map_err(|e| format!("Invalid Darkbloom release metadata: {e}"))?;
    let rel_ver = parse_release_version(&rec.version)
        .ok_or_else(|| "Darkbloom release version format is invalid.".to_owned())?;
    if rel_ver < MIN_DARKBLOOM_VERSION {
        return Err(format!(
            "Darkbloom release {} is older than minimum supported 0.10.16.",
            rec.version
        ));
    }
    if !is_allowed_download_url(&rec.url) {
        return Err("Darkbloom release URL did not match the allowed download hosts.".into());
    }
    for (hash, label) in [
        (Some(rec.bundle_hash.as_str()), "bundle"),
        (rec.binary_hash.as_deref(), "binary"),
        (rec.metallib_hash.as_deref(), "shader"),
    ] {
        if let Some(h) = hash
            && !is_valid_sha256_hex(h)
        {
            return Err(format!(
                "Darkbloom release metadata contained an invalid {label} SHA-256."
            ));
        }
    }

    let root = home_dir.join(".darkbloom");
    reject_symlink_path(&root).map_err(|e| format!("Refusing symlinked ~/.darkbloom path: {e}"))?;
    make_owner_only_dir(&root)
        .map_err(|e| format!("Could not prepare ~/.darkbloom directory: {e}"))?;
    let staging = root.join(format!(
        ".cloak-install-{}-{}",
        std::process::id(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    let _guard = StagingGuard(staging.clone());
    let extract_dir = staging.join("extract");
    make_owner_only_dir(&staging).map_err(|e| format!("Could not create staging dir: {e}"))?;
    make_owner_only_dir(&extract_dir).map_err(|e| format!("Could not create extract dir: {e}"))?;

    let archive_path = staging.join("bundle.tar.gz");
    let mut dl_resp = client
        .get(&rec.url)
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !dl_resp.status().is_success() {
        return Err(format!(
            "Darkbloom archive download returned HTTP {}.",
            dl_resp.status().as_u16()
        ));
    }
    if dl_resp
        .content_length()
        .is_some_and(|len| len > MAX_BUNDLE_BYTES)
    {
        return Err("Darkbloom archive exceeds the 4 GiB safety limit.".into());
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&archive_path)
        .map_err(|e| format!("Could not create staged archive: {e}"))?;
    let _ = set_owner_only_file_permissions(&archive_path);
    let (mut hasher, mut written) = (Sha256::new(), 0u64);
    while let Some(chunk) = dl_resp
        .chunk()
        .await
        .map_err(|e| format!("Download interrupted: {e}"))?
    {
        check_ok()?;
        written = written.saturating_add(chunk.len() as u64);
        if written > MAX_BUNDLE_BYTES {
            return Err("Darkbloom archive exceeded the 4 GiB safety limit.".into());
        }
        file.write_all(&chunk)
            .map_err(|e| format!("Could not write staged archive: {e}"))?;
        hasher.update(&chunk);
    }
    drop(file);

    if !hex::encode(hasher.finalize()).eq_ignore_ascii_case(&rec.bundle_hash) {
        return Err(
            "Downloaded Darkbloom archive did not match its published SHA-256 digest.".into(),
        );
    }

    let archive_str = archive_path.to_string_lossy().into_owned();
    let listing = run_command_bounded_bytes(
        "/usr/bin/tar",
        &["-tvzf", &archive_str],
        Duration::from_secs(60),
        MAX_ARCHIVE_LISTING_BYTES,
    )?;
    let lines: Vec<&str> = listing.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() || !lines.iter().all(|l| is_safe_verbose_tar_line(l)) {
        return Err(
            "Darkbloom archive contained a disallowed file path, symlink escape, or entry type."
                .into(),
        );
    }
    check_ok()?;

    let extract_str = extract_dir.to_string_lossy().into_owned();
    run_command_bounded(
        "/usr/bin/tar",
        &["-xzf", &archive_str, "-C", &extract_str],
        Duration::from_secs(120),
    )?;

    let staged_app = extract_dir.join("Darkbloom.app");
    reject_symlink_path(&staged_app)
        .map_err(|e| format!("Refusing symlinked extracted Darkbloom.app: {e}"))?;
    verify_extracted_tree_contained(&staged_app)?;

    let staged_bin = staged_app.join("Contents/MacOS/darkbloom");
    if !staged_bin.is_file() {
        return Err("Extracted Darkbloom.app is missing Contents/MacOS/darkbloom.".into());
    }
    verify_optional_file_sha256(
        &staged_bin,
        rec.binary_hash.as_deref(),
        "Extracted Darkbloom.app is missing Contents/MacOS/darkbloom.",
        "Darkbloom binary did not match its published SHA-256 digest.",
    )?;
    verify_optional_file_sha256(
        &staged_app.join("Contents/MacOS/mlx.metallib"),
        rec.metallib_hash.as_deref(),
        "Extracted Darkbloom.app is missing expected mlx.metallib.",
        "Darkbloom Metal library did not match its published SHA-256 digest.",
    )?;

    verify_darkbloom_codesign(&staged_app)?;
    let plist_str = staged_app
        .join("Contents/Info.plist")
        .to_string_lossy()
        .into_owned();
    let bundle_ver = run_command_bounded(
        "/usr/bin/plutil",
        &[
            "-extract",
            "CFBundleShortVersionString",
            "raw",
            "-o",
            "-",
            &plist_str,
        ],
        Duration::from_secs(10),
    )?
    .trim()
    .to_owned();
    if bundle_ver != rec.version {
        return Err(format!(
            "Signed bundle version '{bundle_ver}' did not match release '{}'.",
            rec.version
        ));
    }

    check_ok()?;
    let dest_app = root.join("Darkbloom.app");
    let backup_app = root.join(format!(".cloak-backup-{}", std::process::id()));
    let bin_dir = root.join("bin");
    reject_symlink_path(&root).map_err(|e| format!("Unsafe ~/.darkbloom path: {e}"))?;
    reject_symlink_path(&dest_app).map_err(|e| format!("Unsafe Darkbloom.app path: {e}"))?;
    reject_symlink_path(&bin_dir).map_err(|e| format!("Unsafe ~/.darkbloom/bin path: {e}"))?;
    make_owner_only_dir(&bin_dir)
        .map_err(|e| format!("Could not prepare ~/.darkbloom/bin: {e}"))?;

    let had_existing = dest_app.exists();
    if had_existing {
        let _ = fs::remove_dir_all(&backup_app);
        fs::rename(&dest_app, &backup_app)
            .map_err(|e| format!("Could not stage existing Darkbloom.app backup: {e}"))?;
    }
    let commit_res: Result<(), String> = (|| {
        fs::rename(&staged_app, &dest_app)
            .map_err(|e| format!("Could not move verified Darkbloom.app into place: {e}"))?;
        for name in ["darkbloom", "darkbloom-enclave", "mlx.metallib"] {
            if !dest_app.join("Contents/MacOS").join(name).exists() {
                continue;
            }
            let link = bin_dir.join(name);
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(format!("../Darkbloom.app/Contents/MacOS/{name}"), &link)
                .map_err(|e| format!("Could not link ~/.darkbloom/bin/{name}: {e}"))?;
        }
        Ok(())
    })();
    if let Err(err) = commit_res {
        let _ = fs::remove_dir_all(&dest_app);
        if had_existing && backup_app.exists() && !dest_app.exists() {
            let _ = fs::rename(&backup_app, &dest_app);
        }
        return Err(err);
    }
    if had_existing {
        let _ = fs::remove_dir_all(&backup_app);
    }
    let dest_str = dest_app.to_string_lossy().into_owned();
    let _ = run_command_bounded(
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
        &["-f", &dest_str],
        Duration::from_secs(10),
    );
    Ok(rec.version)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
async fn read_response_capped(
    mut resp: reqwest::Response,
    max_bytes: usize,
    cancel: &AtomicBool,
    can_commit: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Failed reading response: {e}"))?
    {
        if cancel.load(Ordering::Acquire) || !can_commit() {
            return Err("Install cancelled or blocked by privacy posture.".into());
        }
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err("Release metadata exceeded size safety cap.".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;
    let mut file = fs::File::open(path).map_err(|e| format!("Could not hash file: {e}"))?;
    let (mut hasher, mut buf) = (Sha256::new(), [0u8; 65_536]);
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Could not read file for hashing: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn verify_extracted_tree_contained(staged_app: &Path) -> Result<(), String> {
    let root_canon = fs::canonicalize(staged_app)
        .map_err(|e| format!("Could not inspect extracted Darkbloom.app: {e}"))?;
    let mut stack = vec![staged_app.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)
            .map_err(|e| format!("Could not scan extracted Darkbloom.app: {e}"))?
        {
            let path = entry
                .map_err(|e| format!("Failed reading extracted entry: {e}"))?
                .path();
            let resolved = fs::canonicalize(&path).map_err(|_| {
                "Extracted Darkbloom.app contained a broken or escaping symbolic link.".to_owned()
            })?;
            if !resolved.starts_with(&root_canon) {
                return Err("Extracted Darkbloom.app contained a link escaping the bundle.".into());
            }
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("Could not stat extracted entry: {e}"))?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                stack.push(path);
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn run_command_bounded(bin: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    run_command_bounded_bytes(bin, args, timeout, 1_048_576)
}

#[cfg(target_os = "macos")]
fn run_command_bounded_bytes(
    bin: &str,
    args: &[&str],
    timeout: Duration,
    max_stdout: usize,
) -> Result<String, String> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start {bin}: {e}"))?;
    let spawn_reader = |pipe: Option<Box<dyn std::io::Read + Send>>, cap: usize| {
        std::thread::spawn(move || {
            let (mut buf, mut overflowed) = (Vec::new(), false);
            if let Some(mut p) = pipe {
                let mut chunk = [0u8; 16_384];
                while let Ok(n) = p.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    if buf.len().saturating_add(n) > cap {
                        overflowed = true;
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
            (buf, overflowed)
        })
    };
    let out_h = spawn_reader(child.stdout.take().map(|p| Box::new(p) as _), max_stdout);
    let err_h = spawn_reader(child.stderr.take().map(|p| Box::new(p) as _), 65_536);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{bin} timed out after {}s.", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for {bin}: {e}"));
            }
        }
    };
    let (stdout_buf, overflowed) = out_h.join().unwrap_or_default();
    let (stderr_buf, _) = err_h.join().unwrap_or_default();
    if overflowed {
        return Err(format!("{bin} output exceeded safety limit."));
    }
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr_buf).trim().to_owned();
        return Err(if err.is_empty() {
            format!("exit {:?}", status.code())
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&stdout_buf).into_owned())
}
