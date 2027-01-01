//! Shared read-only folder inspection, bounded project tree scanning, owner-only temp previews,
//! and cross-platform symlink / reparse-point safety helpers for desktop UI and runtime domains.

use cloak_core::rag::media::file_digest;
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, set_owner_only_file_permissions, write_owner_only_atomically,
};
use cloak_core::trust_bundle::{decode_standard_base64, sha256_file_hex, sha256_hex};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const NOISY_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".next",
    ".turbo",
    "__pycache__",
    ".venv",
    "dist",
    "build",
    ".DS_Store",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRailEntry {
    pub rel_path: String,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub byte_len: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectRailScanResult {
    pub entries: Vec<ProjectRailEntry>,
    pub truncated: bool,
    pub error: Option<String>,
}

fn is_excluded(name: &str, patterns: &[String]) -> bool {
    let low = name.to_ascii_lowercase();
    NOISY_DIRS.iter().any(|d| d.eq_ignore_ascii_case(name))
        || patterns.iter().any(|raw| {
            let p = raw.trim().to_ascii_lowercase();
            !p.is_empty()
                && p.strip_suffix('*').map_or_else(
                    || p.strip_prefix('*').map_or(low == p, |s| low.ends_with(s)),
                    |pre| low.starts_with(pre),
                )
        })
}

/// Strictly read-only, symlink-skipping, secret-excluding, depth- and count-bounded listing.
pub fn scan_project_files_bounded(
    root: &Path,
    excl: &[String],
    max_n: usize,
    max_d: usize,
) -> ProjectRailScanResult {
    let mut out = ProjectRailScanResult::default();
    if !root.is_dir() {
        out.error = Some("Connected folder is no longer accessible.".into());
        return out;
    }
    walk_project_dir(root, root, 0, (max_d, max_n.max(1)), excl, &mut out);
    out
}

fn walk_project_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    (max_d, max_n): (usize, usize),
    excl: &[String],
    out: &mut ProjectRailScanResult,
) {
    let Ok(rd) = fs::read_dir(dir) else {
        if depth == 0 && out.error.is_none() {
            out.error = Some("Could not read folder contents.".into());
        }
        return;
    };
    let mut items: Vec<_> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ft = (!is_excluded(&name, excl))
                .then(|| e.file_type().ok())
                .flatten()
                .filter(|t| !t.is_symlink())?;
            let is_dir = ft.is_dir();
            let len = if is_dir {
                0
            } else {
                e.metadata().map_or(0, |m| m.len())
            };
            Some((name, e.path(), is_dir, len))
        })
        .collect();
    items.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()))
    });
    for (name, path, is_dir, byte_len) in items {
        if out.entries.len() >= max_n {
            out.truncated = true;
            return;
        }
        let rel_path = path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| name.clone());
        out.entries.push(ProjectRailEntry {
            rel_path,
            name,
            depth,
            is_dir,
            byte_len,
        });
        if is_dir && depth + 1 < max_d {
            walk_project_dir(root, &path, depth + 1, (max_d, max_n), excl, out);
            if out.truncated {
                return;
            }
        }
    }
}

/// Rejects Windows NTFS junctions/reparse points along `path`. No-op on non-Windows hosts.
pub fn reject_windows_reparse_points(path: &Path, message: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let mut cur = PathBuf::new();
        for comp in path.components() {
            cur.push(comp);
            if let Ok(meta) = fs::symlink_metadata(&cur)
                && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
            {
                return Err(message.to_owned());
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (path, message);
    Ok(())
}

fn check_regular_dir(path: &Path, label: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| format!("{label} is unavailable ({}).", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "{label} is a symbolic link or not a regular directory."
        ));
    }
    Ok(())
}

/// Validates that an approved folder exists, is a regular directory, and has no symlink or
/// reparse-point components, returning its canonical path.
pub fn inspect_approved_folder_safe(root: &Path) -> Result<PathBuf, String> {
    if !root.is_absolute() {
        return Err("Approved folder path must be an absolute directory path.".into());
    }
    reject_symlink_path(root).map_err(|_| {
        "Approved folder contains a symbolic link or parent traversal and was skipped.".to_owned()
    })?;
    reject_windows_reparse_points(
        root,
        "Approved folder contains a reparse point and was skipped for safety.",
    )?;
    check_regular_dir(root, "Approved folder")?;
    let canonical = fs::canonicalize(root)
        .map_err(|_| format!("Could not resolve approved folder ({}).", root.display()))?;
    check_regular_dir(&canonical, "Resolved approved folder")?;
    Ok(canonical)
}

/// Side-effect-free canonicalization of an existing directory path.
pub fn canonicalize_existing_dir(root: &Path) -> Option<PathBuf> {
    fs::canonicalize(root).ok().filter(|p| p.is_dir())
}

/// True when `a` and `b` resolve to the same canonical path (falling back to raw path equality).
pub fn paths_refer_to_same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    norm(a) == norm(b)
}

/// Reads an optional file as raw bytes without creating or mutating anything on disk.
pub fn read_file_bytes_optional(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

/// Reads an optional symlink-checked file as raw bytes.
pub fn read_file_bytes_no_symlink(path: &Path) -> Option<Vec<u8>> {
    reject_symlink_path(path).ok()?;
    fs::read(path).ok()
}

/// Reads an optional UTF-8 text file without creating or mutating anything on disk.
pub fn read_text_file_optional(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// Writes raw bytes to `path` (used by CLI smoke/probe output sinks in desktop shell).
pub fn write_file_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    fs::write(path, bytes)
}

/// Atomically writes an owner-only (`0600`) symlink-checked file inside `dir`.
pub fn write_owner_only_atomic_in_dir(dir: &Path, filename: &str, bytes: &[u8]) -> bool {
    let final_path = dir.join(filename);
    if reject_symlink_path(&final_path).is_err() || make_owner_only_dir(dir).is_err() {
        return false;
    }
    write_owner_only_atomically(&final_path, bytes).is_ok()
}

/// Opens a symlink-checked, owner-only SQLite database (`0600` on create, `busy_timeout = 5s`).
/// When `writable` is false, returns `Ok(None)` if the file does not exist or lacks `required_table`.
pub fn open_owner_sqlite(
    db_path: &Path,
    writable: bool,
    init_sql: &str,
    required_table: &str,
) -> Result<Option<Connection>, String> {
    if !writable && !db_path.exists() {
        return Ok(None);
    }
    if writable && let Some(parent) = db_path.parent() {
        make_owner_only_dir(parent)
            .map_err(|e| format!("Could not prepare database folder: {e}"))?;
    }
    reject_symlink_path(db_path).map_err(|e| format!("Refusing unsafe database path: {e}"))?;
    let db = if writable {
        if !db_path.exists() {
            let _ = create_new_owner_only_file(db_path);
        }
        Connection::open(db_path)
    } else {
        Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    }
    .map_err(|e| format!("Could not open database {}: {e}", db_path.display()))?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| format!("Could not configure database timeout: {e}"))?;
    if writable {
        db.execute_batch(init_sql)
            .map_err(|e| format!("Could not initialize database schema: {e}"))?;
        let _ = set_owner_only_file_permissions(db_path);
        return Ok(Some(db));
    }
    let has_table = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1")
        .and_then(|mut s| s.exists([required_table]))
        .map_err(|e| format!("Could not inspect database schema: {e}"))?;
    Ok(has_table.then_some(db))
}

/// Runs `f` inside an `IMMEDIATE` transaction on an owner-only SQLite database, mapping only
/// SQLite open/begin/commit errors through `map_db_err` while preserving errors from `f`.
pub fn with_immediate_tx<T>(
    db_path: &Path,
    init_sql: &str,
    map_db_err: impl Fn(String) -> String,
    f: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let mut db = open_owner_sqlite(db_path, true, init_sql, "")
        .map_err(&map_db_err)?
        .ok_or_else(|| map_db_err("SQLite database unavailable.".to_owned()))?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| map_db_err(format!("Could not begin database transaction: {e}")))?;
    let out = f(&tx)?;
    tx.commit()
        .map_err(|e| map_db_err(format!("Could not commit database transaction: {e}")))?;
    Ok(out)
}

/// Writes verified media bytes into an owner-only temporary directory for external preview.
pub fn write_temp_media_preview(
    rel_path: &str,
    bytes: &[u8],
) -> Result<(tempfile::TempDir, PathBuf), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let name = Path::new(rel_path).file_name().ok_or("Missing filename.")?;
    let path = dir.path().join(name);
    let mut file = create_new_owner_only_file(&path).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    Ok((dir, path))
}

/// Return only the revision of a coding tool's settings. A missing file is
/// distinct from a file the scan could not read safely.
pub fn tool_config_digest(path: &Path) -> std::io::Result<Option<[u8; 32]>> {
    reject_symlink_path(path)?;
    let bytes = read_bounded_regular_file_if_present(path, 16 << 20, "Tool settings")?;
    Ok(bytes.map(|b| cloak_core::state::sha256(&b)))
}

pub fn has_tool_backup(path: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct BackupState {
        #[serde(default)]
        consumed: bool,
    }
    reject_symlink_path(path).is_ok()
        && read_bounded_regular_file_if_present(path, 32 << 20, "Tool backup")
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<BackupState>(&b).ok())
            .is_some_and(|state| !state.consumed)
}

/// True iff `path` exists as a regular file and neither `path` nor any ancestor is a symlink.
pub fn is_regular_non_symlink(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// True iff `path` is a regular executable file with no symlink components.
pub fn is_non_symlink_executable(path: &Path) -> bool {
    if reject_symlink_path(path).is_err() {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let is_reg = !meta.file_type().is_symlink() && meta.file_type().is_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        is_reg && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        is_reg
    }
}

/// Returns byte length of `path` only when it is a regular file with no symlink ancestors.
pub fn safe_regular_file_size(path: &Path) -> Option<u64> {
    reject_symlink_path(path).ok()?;
    let meta = fs::symlink_metadata(path).ok()?;
    meta.file_type().is_file().then_some(meta.len())
}

/// Best-effort removal of a file or directory (used for staging/temp cleanup).
pub fn remove_path_best_effort(path: &Path, is_dir: bool) {
    if is_dir {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

/// RAII staging guard that deletes a temporary file or directory on Drop unless disarmed.
pub struct TempPathGuard {
    path: Option<PathBuf>,
    is_dir: bool,
}

impl TempPathGuard {
    pub fn file(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            is_dir: false,
        }
    }

    pub fn dir(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            is_dir: true,
        }
    }

    pub fn path(&self) -> &Path {
        self.path.as_deref().unwrap_or_else(|| Path::new(""))
    }

    pub fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.path {
            remove_path_best_effort(p, self.is_dir);
        }
    }
}

/// Compact human-readable byte size (`B`, `KB`, `MB`, `GB`) shared across service domains.
pub fn format_bytes_compact(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// UTF-8 char-safe end truncation with trailing ellipsis.
pub fn truncate_end(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// UTF-8 char-safe middle truncation with center ellipsis.
pub fn truncate_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars < 5 {
        return text.to_owned();
    }
    let keep = (max_chars - 1) / 2;
    let head: String = chars[..keep].iter().collect();
    let tail: String = chars[chars.len() - keep..].iter().collect();
    format!("{head}…{tail}")
}

/// Read-only inspection of encrypted KV cache `.ekv` files (skipping symlinks, capped at 4,096).
pub fn inspect_kv_cache_readonly(data_dir: &Path) -> (usize, u64) {
    let Ok(rd) =
        fs::read_dir(cloak_core::encrypted_kv_cache::EncryptedKvCache::default_dir(data_dir))
    else {
        return (0, 0);
    };
    rd.flatten().take(4_096).fold((0, 0), |(n, b), ent| {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("ekv")
            && let Ok(meta) = fs::symlink_metadata(&p)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            (n + 1, b.saturating_add(meta.len()))
        } else {
            (n, b)
        }
    })
}

/// Running binary digest, Apple code signature status, CDHash, and embedded PQ release key hash.
#[derive(Clone, Default)]
pub struct ReleaseVerificationInfo {
    pub executable: PathBuf,
    pub sha256: Option<String>,
    pub signature: String,
    pub cd_hash: Option<String>,
    pub release_key: Option<String>,
}

/// Inspects the currently running binary's SHA-256 and (on macOS) `Info.plist` PQ release key +
/// `codesign` status off the UI thread.
pub fn inspect_running_release_verification() -> ReleaseVerificationInfo {
    let mut info = ReleaseVerificationInfo::default();
    let Ok(path) = std::env::current_exe() else {
        return info;
    };
    info.sha256 = sha256_file_hex(&path).ok();
    info.executable = path;
    if !cloak_platform::PlatformCapabilities::current().supports_apple_code_signature() {
        return info;
    }
    if let Some(c) = info
        .executable
        .parent()
        .and_then(|d| d.parent())
        .filter(|d| d.ends_with("Contents"))
        && let Ok(o) = Command::new("/usr/bin/plutil")
            .args(["-extract", "RegentsPQReleasePublicKey", "raw", "-o", "-"])
            .arg(c.join("Info.plist"))
            .output()
        && o.status.success()
        && let Ok(b) = decode_standard_base64(String::from_utf8_lossy(&o.stdout).trim())
        && b.len() == 1952
    {
        info.release_key = Some(sha256_hex(&b));
    }
    info.signature = "Unavailable".into();
    let cs = |args: &[&str]| {
        Command::new("/usr/bin/codesign")
            .args(args)
            .arg(&info.executable)
            .output()
    };
    let Ok(det) = cs(&["--display", "--verbose=4"]) else {
        return info;
    };
    let txt = String::from_utf8_lossy(&det.stderr);
    if !det.status.success() {
        if txt.contains("not signed at all") {
            info.signature = "Unsigned".into();
        }
        return info;
    }
    let fld = |k: &str| txt.lines().find_map(|l| l.strip_prefix(k));
    info.cd_hash = fld("CDHash=").map(str::to_owned);
    let Ok(chk) = cs(&["--verify"]) else {
        return info;
    };
    info.signature = if !chk.status.success() {
        "Invalid".into()
    } else if fld("Signature=") == Some("adhoc") {
        "Ad-hoc (Dev)".into()
    } else if let Some(t) = fld("TeamIdentifier=").filter(|s| *s != "not set") {
        format!("Team {t}")
    } else {
        "Signed".into()
    };
    info
}

/// Verifies a Windows offline media pack tree against pinned SHA-256 hashes (optionally copying
/// verified files into `copy_dest` while rejecting reparse points and cancellation).
pub fn verify_windows_media_pack(
    pack: &Path,
    copy_dest: Option<&Path>,
    (files_manifest, pin, invalid_msg): (&str, &str, &str),
    active: &AtomicBool,
) -> Result<(), String> {
    let manifest = pack.join("files.sha256");
    let mut expected = BTreeMap::from([(manifest.clone(), pin.trim())]);
    for line in files_manifest.lines() {
        let (hash, name) = line
            .split_once("  ")
            .ok_or_else(|| invalid_msg.to_owned())?;
        expected.insert(pack.join(name), hash);
    }
    reject_windows_reparse_points(&manifest, invalid_msg)?;
    let meta = fs::metadata(&manifest).map_err(|e| e.to_string())?;
    if meta.len() > 2 << 20 {
        return Err(invalid_msg.to_owned());
    }
    let mut dirs = vec![pack.to_owned()];
    while let Some(dir) = dirs.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| e.to_string())?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if !active.load(Ordering::Acquire) {
                return Err("Cancelled".into());
            }
            reject_windows_reparse_points(&path, invalid_msg)?;
            if path.is_dir() && expected.keys().any(|p| p.starts_with(&path)) {
                dirs.push(path);
                continue;
            }
            let hash = expected
                .remove(&path)
                .ok_or_else(|| invalid_msg.to_owned())?;
            let digest = file_digest(&path).map_err(|e| e.to_string())?;
            if !path.is_file() || digest != hash {
                return Err(invalid_msg.to_owned());
            }
            if let Some(dest) = copy_dest {
                let rel = path.strip_prefix(pack).map_err(|e| e.to_string())?;
                let target = dest.join(rel);
                let parent = target.parent().ok_or_else(|| invalid_msg.to_owned())?;
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                fs::copy(&path, &target).map_err(|e| e.to_string())?;
            }
        }
    }
    if !expected.is_empty() {
        return Err(invalid_msg.to_owned());
    }
    Ok(())
}

/// Verifies and (if not yet installed) atomically stages a Windows offline media pack into `pack`.
pub fn install_windows_media_pack(
    src: &Path,
    data_dir: &Path,
    pack: &Path,
    spec: (&str, &str, &str),
    active: &AtomicBool,
    is_current: impl Fn() -> bool,
) -> Result<(), String> {
    if !is_current() {
        return Err("Cancelled".into());
    }
    let stage = tempfile::tempdir_in(data_dir).map_err(|e| e.to_string())?;
    let install = !pack.exists();
    verify_windows_media_pack(src, install.then_some(stage.path()), spec, active)?;
    verify_windows_media_pack(
        if install { stage.path() } else { pack },
        None,
        spec,
        active,
    )?;
    if !is_current() {
        return Err("Cancelled".into());
    }
    if install {
        fs::rename(stage.path(), pack).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Runs the Windows AppContainer offline media ranking script over verified `(id, bytes)` entries
/// and returns the ranked IDs in order.
pub fn run_windows_media_rank(
    pack: &Path,
    query: &str,
    items: Vec<(String, Vec<u8>)>,
    launch_script: &str,
    is_current: impl Fn() -> bool,
) -> Result<Vec<String>, String> {
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    let dir = scratch.path();
    let mut ids = Vec::with_capacity(items.len());
    for (id, bytes) in items {
        if !is_current() {
            return Err("Folder access changed.".into());
        }
        fs::write(dir.join(&id), bytes).map_err(|e| e.to_string())?;
        ids.push(id);
    }
    let request = serde_json::json!({
        "query": query,
        "ids": ids,
        "cached": {},
        "retain": [],
    });
    let req_bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    fs::write(dir.join("request.json"), req_bytes).map_err(|e| e.to_string())?;
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows unavailable")?);
    let shell = system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let keys = [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "USERPROFILE",
        "ProgramFiles",
    ];
    let mut cmd = Command::new(shell);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", launch_script])
        .env_clear()
        .envs(
            keys.into_iter()
                .filter_map(|k| std::env::var_os(k).map(|v| (k, v))),
        )
        .env("CLOAK_MEDIA_PACK", pack)
        .env("CLOAK_MEDIA_SCRATCH", dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut backoff = Duration::from_millis(2);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if !is_current() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Folder access changed.".into());
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_millis(100));
    };
    if status.code() == Some(36) {
        return Err(
            "Offline media search stopped on Windows Server. Search indexed text in Library or \
             open the collection on Windows 11."
                .into(),
        );
    }
    if !status.success() {
        return Err("Windows couldn’t finish the offline search.".into());
    }
    let bad = "Incomplete search results. Try again.";
    let data = read_bounded_regular_file_if_present(&dir.join("result.json"), 32 << 20, bad)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| bad.to_owned())?;
    let result: serde_json::Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    let ranked_arr = result["ranked"].as_array().ok_or_else(|| bad.to_owned())?;
    let mut ranked = Vec::with_capacity(ranked_arr.len());
    for item in ranked_arr {
        if item["score"].as_f64().is_none() {
            return Err(bad.to_owned());
        }
        let id = item["id"].as_str().ok_or_else(|| bad.to_owned())?;
        ranked.push(id.to_owned());
    }
    if !is_current() {
        return Err(bad.to_owned());
    }
    Ok(ranked)
}
