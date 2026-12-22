//! Shared read-only folder inspection, bounded project tree scanning, owner-only temp previews,
//! and cross-platform symlink / reparse-point safety helpers for desktop UI and runtime domains.

use cloak_core::storage::{create_new_owner_only_file, reject_symlink_path};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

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

/// True iff `path` exists as a regular file and neither `path` nor any ancestor is a symlink.
pub fn is_regular_non_symlink(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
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
