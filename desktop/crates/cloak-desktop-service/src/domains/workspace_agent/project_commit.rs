//! Capability-scoped atomic `ProjectCommit`, durable pre-write intent recovery,
//! `similar::TextDiff` unified diffs/excerpts, `package.json` command inspection,
//! unread named-file detection, and 3-OS zero-network confined worker spawn.

use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, OpenOptions};
use chrono::Utc;
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

/// Maximum UTF-8 text file size accepted for scoped reading and atomic commits (1 MiB).
pub const PROJECT_TEXT_LIMIT: u64 = 1 << 20;

pub fn sha256_hex(bytes: impl AsRef<[u8]>) -> String {
    cloak_core::trust_bundle::sha256_hex(bytes.as_ref())
}

/// Normalizes a path segment or filename to Unicode NFC lowercase for alias collision checks.
pub fn alias(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// Returns `true` when a single path segment is visible, safe, and not a secret/build artifact.
pub fn allowed_part(name: &str) -> bool {
    const PROTECTED_NAMES: &[&str] = &[
        "target",
        "node_modules",
        "vendor",
        "dist",
        "build",
        "secrets",
        "credentials",
        "id_ed25519",
        "id_rsa",
        "credentials.json",
        "secrets.json",
        "__pycache__",
    ];
    const PROTECTED_EXTENSIONS: &[&str] = &[
        "pem", "crt", "der", "key", "pfx", "p12", "keystore", "kdbx", "sqlite", "db", "env",
    ];
    let lower = name.to_lowercase();
    let extension = lower.rsplit('.').next().unwrap_or_default();
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['\\', '/', ':', '\0'])
        && !name.ends_with([' ', '.'])
        && !name.chars().any(char::is_control)
        && !PROTECTED_NAMES.contains(&lower.as_str())
        && !PROTECTED_EXTENSIONS.contains(&extension)
}

pub fn dir_identity(meta: &Metadata) -> String {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt as _;
        format!("{}:{}", meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        format!("{:?}", meta.created())
    }
}

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt as _;
        meta.is_file() && meta.nlink() == 1
    }
    #[cfg(not(unix))]
    {
        meta.is_file() && !meta.is_symlink()
    }
}

fn file_mode(meta: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        if meta.permissions().readonly() {
            0o444
        } else {
            0o600
        }
    }
}

fn verified_file(parent: &Dir, name: &str) -> Result<Option<FileContent>, String> {
    let metadata = match parent.symlink_metadata(name) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Could not inspect '{name}': {e}")),
    };
    if !ordinary(&metadata) || metadata.len() > PROJECT_TEXT_LIMIT {
        return Err(format!(
            "'{name}' must be a regular unlinked text file up to 1 MB."
        ));
    }
    let file = parent
        .open(name)
        .map_err(|e| format!("Could not open '{name}': {e}"))?;
    let opened = file
        .metadata()
        .map_err(|e| format!("Could not inspect opened '{name}': {e}"))?;
    if !ordinary(&opened) || dir_identity(&opened) != dir_identity(&metadata) {
        return Err(format!("'{name}' changed while opening."));
    }
    let mut text = String::new();
    file.take(PROJECT_TEXT_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| format!("Only UTF-8 text files can be opened ('{name}')."))?;
    if text.contains('\0') || text.len() as u64 > PROJECT_TEXT_LIMIT {
        return Err(format!("'{name}' is too large or contains binary data."));
    }
    Ok(Some(FileContent {
        text,
        mode: file_mode(&metadata),
    }))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileContent {
    pub text: String,
    pub mode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub destination: Option<String>,
    pub before: Option<FileContent>,
    pub after: Option<FileContent>,
    pub selected: bool,
}

impl FileChange {
    pub fn verb(&self) -> &'static str {
        if self.destination.is_some() {
            "Rename"
        } else if self.before.is_none() {
            "Create"
        } else if self.after.is_none() {
            "Remove"
        } else {
            "Edit"
        }
    }

    pub fn label(&self) -> String {
        if let Some(to) = &self.destination {
            format!("{} -> {to}", self.path)
        } else {
            self.path.clone()
        }
    }

    fn texts(&self) -> (Option<&str>, Option<&str>) {
        (
            self.before.as_ref().map(|file| file.text.as_str()),
            self.after.as_ref().map(|file| file.text.as_str()),
        )
    }

    /// Generates a crisp `similar::TextDiff` unified diff with 3 lines of context.
    pub fn diff(&self) -> String {
        if let Some(to) = &self.destination {
            return format!("rename from {}\nrename to {to}", self.path);
        }
        let (before, after) = self.texts();
        diff_body(&self.path, before, after)
    }

    /// Returns a concise up-to-3-line removed + up-to-3-line added excerpt for quick scanning.
    pub fn excerpt(&self) -> Vec<(bool, String)> {
        fn shared_bytes<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> usize {
            pairs
                .take_while(|(left, right)| left == right)
                .map(|(line, _)| line.len())
                .sum()
        }
        if self.destination.is_some() {
            return Vec::new();
        }
        let (before, after) = self.texts();
        let before = before.unwrap_or_default();
        let after = after.unwrap_or_default();
        let old_lines = before.split_inclusive('\n');
        let new_lines = after.split_inclusive('\n');
        let first = shared_bytes(old_lines.zip(new_lines));
        let removed = &before[first..];
        let inserted = &after[first..];
        let old_tail = removed.split_inclusive('\n').rev();
        let new_tail = inserted.split_inclusive('\n').rev();
        let tail = shared_bytes(old_tail.zip(new_tail));
        let mut lines = Vec::new();
        for (added, body) in [(false, removed), (true, inserted)] {
            let trimmed_len = body.len().saturating_sub(tail);
            let mut excerpt = body[..trimmed_len].lines();
            for line in excerpt.by_ref().take(3) {
                let text = match line.char_indices().nth(170) {
                    Some((cut, _)) => format!("{}…", &line[..cut]),
                    None if line.is_empty() => "Blank line".to_owned(),
                    None => line.to_owned(),
                };
                lines.push((added, text));
            }
            if excerpt.next().is_some() {
                lines.push((
                    added,
                    "… See exact changes for the remaining lines".to_owned(),
                ));
            }
        }
        lines
    }

    pub fn reversed(&self) -> Self {
        Self {
            path: self
                .destination
                .clone()
                .unwrap_or_else(|| self.path.clone()),
            destination: self.destination.as_ref().map(|_| self.path.clone()),
            before: self.after.clone(),
            after: self.before.clone(),
            selected: true,
        }
    }

    pub fn files(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.path.as_str()).chain(self.destination.as_deref())
    }
}

fn diff_body(path: &str, before: Option<&str>, after: Option<&str>) -> String {
    let header = |side: &str, text: Option<&str>| match text {
        Some(_) => format!("{side}/{path}"),
        None => "/dev/null".to_owned(),
    };
    similar::TextDiff::from_lines(before.unwrap_or_default(), after.unwrap_or_default())
        .unified_diff()
        .context_radius(3)
        .header(&header("a", before), &header("b", after))
        .to_string()
}

/// Builds a standard git-header unified diff using `similar::TextDiff` (accepted by GPUI Kit `Diff`).
pub fn unified_diff(rel_path: &str, original: &str, proposed: &str) -> String {
    let body = diff_body(rel_path, Some(original), Some(proposed));
    if body.is_empty() {
        return String::new();
    }
    format!("diff --git a/{rel_path} b/{rel_path}\n{body}")
}

/// Capability-scoped project folder handle pinning `(dev, ino)` identity across every operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRoot {
    pub path: PathBuf,
    pub name: String,
    pub read_only: bool,
    pub excluded: BTreeSet<String>,
    pub identity: String,
    #[serde(skip)]
    dir: Option<Arc<Dir>>,
}

impl ProjectRoot {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        cloak_core::storage::reject_symlink_path(&path)
            .map_err(|e| format!("Project folder symlink rejected: {e}"))?;
        let canon = path
            .canonicalize()
            .map_err(|e| format!("Folder unreadable: {e}"))?;
        let name = canon
            .file_name()
            .ok_or_else(|| "Choose a specific project folder.".to_owned())?
            .to_string_lossy()
            .into_owned();
        let dir = Dir::open_ambient_dir(&canon, ambient_authority())
            .map_err(|e| format!("Could not open folder capability: {e}"))?;
        let meta = dir
            .dir_metadata()
            .map_err(|e| format!("Could not inspect folder identity: {e}"))?;
        Ok(Self {
            path: canon,
            name,
            read_only: false,
            excluded: BTreeSet::new(),
            identity: dir_identity(&meta),
            dir: Some(Arc::new(dir)),
        })
    }

    pub fn open_verified(
        path: PathBuf,
        expected_identity: &str,
        read_only: bool,
        excluded: BTreeSet<String>,
    ) -> Result<Self, String> {
        let mut opened = Self::open(path)?;
        if !expected_identity.is_empty() && opened.identity != expected_identity {
            return Err(
                "The granted project folder was moved or replaced. Reconnect it to continue."
                    .into(),
            );
        }
        opened.read_only = read_only;
        opened.excluded = excluded;
        Ok(opened)
    }

    pub fn root(&self) -> Result<&Dir, String> {
        let dir = self
            .dir
            .as_deref()
            .ok_or_else(|| "Reconnect the project folder to continue.".to_owned())?;
        let current = Dir::open_ambient_dir(&self.path, ambient_authority())
            .map_err(|_| "The project folder is no longer available.".to_owned())?;
        let live_meta = current
            .dir_metadata()
            .map_err(|_| "Could not verify project folder identity.".to_owned())?;
        if dir_identity(&live_meta) != self.identity {
            return Err("The project folder was moved or replaced. Choose it again.".into());
        }
        Ok(dir)
    }

    pub fn resolve(&self, path: &str) -> Result<(Dir, String), String> {
        let trimmed = path.strip_prefix("./").unwrap_or(path);
        if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains('\\') {
            return Err(format!(
                "Use a relative visible path inside the project ('{path}')."
            ));
        }
        let normalized = |name: &str| alias(name.trim_start_matches("./").trim_end_matches('/'));
        let check_exclusion = |candidate: &str| {
            if self
                .excluded
                .iter()
                .any(|entry| normalized(entry) == normalized(candidate))
            {
                return Err(format!("'{path}' is excluded from project access."));
            }
            Ok(())
        };
        check_exclusion(trimmed)?;
        let mut parts = trimmed.split('/').peekable();
        let mut prefix = String::new();
        let mut dir = self
            .root()?
            .try_clone()
            .map_err(|e| format!("Could not clone folder capability: {e}"))?;
        while let Some(part) = parts.next() {
            if !allowed_part(part) {
                return Err(format!(
                    "Secret or protected path '{path}' is excluded from project access."
                ));
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            check_exclusion(&prefix)?;
            if parts.peek().is_none() {
                return Ok((dir, part.to_owned()));
            }
            let meta = dir
                .symlink_metadata(part)
                .map_err(|e| format!("Folder segment '{part}' unavailable: {e}"))?;
            if !meta.is_dir() || meta.is_symlink() {
                return Err(format!("'{path}' traverses a symlink or non-directory."));
            }
            let sub = dir
                .open_dir(part)
                .map_err(|e| format!("Could not open directory '{part}': {e}"))?;
            let sub_meta = sub
                .dir_metadata()
                .map_err(|e| format!("Could not verify directory '{part}': {e}"))?;
            if dir_identity(&sub_meta) != dir_identity(&meta) {
                return Err(format!("Directory '{part}' changed while opening."));
            }
            dir = sub;
        }
        Err("Supply a filename.".into())
    }

    /// Reads a file after verifying Unicode NFC/case spelling uniqueness in its parent directory.
    pub fn read(&self, path: &str) -> Result<Option<FileContent>, String> {
        let (dir, name) = self.resolve(path)?;
        let mut found = false;
        let normalized = alias(&name);
        let entries = dir
            .entries()
            .map_err(|e| format!("Could not list parent directory for '{path}': {e}"))?;
        for entry in entries.flatten() {
            let other = entry.file_name();
            if alias(&other.to_string_lossy()) == normalized {
                if found || other != name.as_str() {
                    return Err(format!(
                        "Use the exact filename spelling for '{path}' (Unicode/case alias rejected)."
                    ));
                }
                found = true;
            }
        }
        verified_file(&dir, &name)
    }

    pub fn list_files(&self, limit: u64, max: usize) -> Result<Vec<String>, String> {
        let root = self.root()?;
        let cloned = root
            .try_clone()
            .map_err(|e| format!("Could not clone root capability: {e}"))?;
        let mut stack = vec![(String::new(), cloned)];
        let mut paths = Vec::new();
        'walk: while let Some((prefix, dir)) = stack.pop() {
            let Ok(entries) = dir.entries() else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if !allowed_part(&name) {
                    continue;
                }
                let rel = format!("{prefix}{name}");
                if self.excluded.iter().any(|ex| alias(ex) == alias(&rel)) {
                    continue;
                }
                let Ok(meta) = dir.symlink_metadata(&name) else {
                    continue;
                };
                if meta.is_dir()
                    && !meta.is_symlink()
                    && let Ok(child) = dir.open_dir(&name)
                    && child
                        .dir_metadata()
                        .is_ok_and(|o| dir_identity(&o) == dir_identity(&meta))
                {
                    stack.push((format!("{rel}/"), child));
                } else if ordinary(&meta) && meta.len() <= limit {
                    paths.push(rel);
                    if paths.len() >= max {
                        break 'walk;
                    }
                }
            }
        }
        paths.sort();
        Ok(paths)
    }

    pub fn preflight(&self, change: &FileChange) -> Result<(), String> {
        if self.read_only {
            return Err("This folder is read-only.".into());
        }
        let path = &change.path;
        if change.destination.is_none() && change.before.is_none() && change.after.is_none() {
            return Err(format!("Empty file change for '{path}' is invalid."));
        }
        if change.destination.is_some()
            && (change.before.is_none() || change.after != change.before)
        {
            return Err(format!(
                "Rename for '{path}' requires matching before and after bytes."
            ));
        }
        if self.read(path)? != change.before {
            return Err(format!("{path} changed outside Cloak."));
        }
        if let Some(before) = &change.before
            && before.mode & 0o222 == 0
        {
            return Err(format!("{path} is read-only."));
        }
        if let Some(after) = &change.after
            && (after.text.len() as u64 > PROJECT_TEXT_LIMIT || after.text.contains('\0'))
        {
            return Err("This change is too large or contains binary data.".into());
        }
        if let Some(to) = &change.destination
            && (alias(to) == alias(path) || self.read(to)?.is_some())
        {
            return Err(format!("Destination '{}' is already in use.", to));
        }
        Ok(())
    }

    pub fn applied(&self, change: &FileChange) -> Result<bool, String> {
        if let Some(to) = &change.destination {
            return Ok(self.read(&change.path)?.is_none() && self.read(to)? == change.after);
        }
        Ok(self.read(&change.path)? == change.after)
    }

    /// Atomically commits one file change (Create / Edit / Rename / Delete) inside `self`.
    pub fn apply_one(&self, change: &FileChange) -> Result<(), String> {
        self.preflight(change)?;
        let path = &change.path;
        let (dir, name) = self.resolve(path)?;
        let temp = format!(".cloak-{}", Uuid::new_v4().simple());
        if let Some(to) = &change.destination {
            let (out, to_name) = self.resolve(to)?;
            move_new(&dir, &name, &out, &to_name)
                .map_err(|e| format!("Atomic rename failed for '{path}': {e}"))?;
            if verified_file(&out, &to_name)? != change.after {
                let _ = move_new(&out, &to_name, &dir, &name);
                return Err(format!("'{path}' changed during rename."));
            }
            sync_dir_best_effort(&out);
        } else if let Some(next) = &change.after {
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut stage = dir
                .open_with(&temp, &options)
                .map_err(|e| format!("Could not create temp file for '{path}': {e}"))?;
            let prep = (|| -> Result<(), String> {
                stage
                    .write_all(next.text.as_bytes())
                    .map_err(|e| format!("Write failed for '{path}': {e}"))?;
                #[cfg(unix)]
                {
                    use cap_std::fs::{Permissions, PermissionsExt as _};
                    let safe_mode = next.mode & 0o777;
                    stage
                        .set_permissions(Permissions::from_mode(safe_mode))
                        .map_err(|e| format!("Permission restore failed: {e}"))?;
                }
                stage
                    .sync_all()
                    .map_err(|e| format!("Sync failed for '{path}': {e}"))?;
                self.preflight(change)
            })();
            drop(stage);
            if let Err(err) = prep {
                let _ = dir.remove_file(&temp);
                return Err(err);
            }
            if let Some(expected_before) = &change.before {
                swap_staged_edit(&dir, &temp, &name, expected_before, next)?;
            } else if let Err(err) = move_new(&dir, &temp, &dir, &name) {
                let _ = dir.remove_file(&temp);
                return Err(format!("Atomic create failed for '{path}': {err}"));
            }
        } else {
            move_new(&dir, &name, &dir, &temp)
                .map_err(|e| format!("Atomic delete stage failed for '{path}': {e}"))?;
            if !matches!(verified_file(&dir, &temp), Ok(old) if old == change.before) {
                let _ = move_new(&dir, &temp, &dir, &name);
                return Err(format!("'{path}' changed externally before removal."));
            }
            dir.remove_file(&temp)
                .map_err(|e| format!("Could not remove '{path}': {e}"))?;
        }
        sync_dir_best_effort(&dir);
        if !self.applied(change)? {
            return Err(format!("Could not verify saved bytes for '{path}'."));
        }
        Ok(())
    }
}

/// Atomically swaps a staged temp file with an existing target using `RenameFlags::EXCHANGE`
/// on macOS/Linux, immediately reversing the swap if the displaced file drifted concurrently.
pub fn swap_staged_edit(
    dir: &Dir,
    temp_name: &str,
    target_name: &str,
    expected_before: &FileContent,
    expected_after: &FileContent,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use rustix::fs::{RenameFlags, renameat_with};
        let swap = || renameat_with(dir, temp_name, dir, target_name, RenameFlags::EXCHANGE);
        if let Err(err) = swap() {
            let _ = dir.remove_file(temp_name);
            return Err(format!("Atomic swap failed on '{target_name}': {err}"));
        }
        if matches!(verified_file(dir, temp_name), Ok(Some(old)) if &old == expected_before) {
            return dir
                .remove_file(temp_name)
                .map_err(|e| format!("Could not clean temp file for '{target_name}': {e}"));
        }
        if !matches!(verified_file(dir, target_name), Ok(Some(current)) if current.text == expected_after.text)
        {
            return Err(format!(
                "'{target_name}' changed externally while saving; displaced bytes kept in '{temp_name}' for inspection."
            ));
        }
        swap().map_err(|err| {
            format!(
                "'{target_name}' changed externally while saving and rollback swap failed ({err}); \
                 displaced bytes kept in '{temp_name}'."
            )
        })?;
        let _ = dir.remove_file(temp_name);
        Err(format!(
            "'{target_name}' changed externally while saving; original external edit preserved."
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (expected_before, expected_after);
        dir.rename(temp_name, dir, target_name)
            .map_err(|e| format!("Atomic replace failed on '{target_name}': {e}"))
    }
}

fn sync_dir_best_effort(dir: &Dir) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let _ = rustix::fs::fsync(dir);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = dir;
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn move_new(source: &Dir, from: &str, dest: &Dir, to: &str) -> std::io::Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};
    renameat_with(source, from, dest, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn move_new(source: &Dir, from: &str, dest: &Dir, to: &str) -> std::io::Result<()> {
    source.hard_link(from, dest, to)?;
    source.remove_file(from)
}

/// Validates a relative path strictly stays inside `root` using capability-based traversal.
pub fn validate_scoped_rel_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.trim().is_empty() || p.is_absolute() || rel.chars().any(char::is_control) {
        return Err(
            "Absolute, control, or empty paths are refused outside the granted folder.".into(),
        );
    }
    let mut normalized_parts = Vec::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if !allowed_part(&s) {
                    return Err(format!(
                        "Secret or protected path '{rel}' is excluded from agent access."
                    ));
                }
                normalized_parts.push(s.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Path escape '{rel}' is refused."));
            }
        }
    }
    if normalized_parts.is_empty() {
        return Err("Supply a filename.".into());
    }
    let normalized = normalized_parts.join("/");
    let project = ProjectRoot::open(root.to_path_buf())?;
    let (dir, leaf) = project.resolve(&normalized)?;
    match dir.symlink_metadata(&leaf) {
        Ok(meta) if meta.is_symlink() => {
            return Err(format!("Symlink '{rel}' is refused inside scoped folder."));
        }
        Ok(meta) if !ordinary(&meta) => {
            return Err(format!(
                "Hardlinked or non-regular file '{rel}' is refused inside scoped folder."
            ));
        }
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(format!("Metadata error for '{rel}': {err}")),
    }
    let mut out = project.path;
    out.extend(normalized_parts);
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileDiskState {
    MatchesRequested,
    Unchanged,
    NeedsReview,
}

impl FileDiskState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::MatchesRequested => "matches requested change",
            Self::Unchanged => "unchanged",
            Self::NeedsReview => "needs review",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecoveryStatus {
    pub path: String,
    pub state: FileDiskState,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Proposed,
    Applying,
    Saved,
    Discarded,
    Undoing,
    Undone,
    Conflict(String),
    Uncertain(Vec<FileRecoveryStatus>),
}

impl ReviewState {
    pub fn uncertain_summary(&self) -> Option<String> {
        match self {
            Self::Uncertain(rows) => Some(
                rows.iter()
                    .map(|r| format!("{} · {} ({})", r.path, r.state.label(), r.detail))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => None,
        }
    }
}

/// Persisted pre-write commit intent stored in SQLite WAL BEFORE the first filesystem write.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectCommit {
    pub operation: String,
    pub thread_id: String,
    pub patch_id: String,
    pub project: ProjectRoot,
    pub changes: Vec<FileChange>,
    pub undo: bool,
}

impl ProjectCommit {
    fn review_states(&self) -> (ReviewState, ReviewState) {
        if self.undo {
            (ReviewState::Saved, ReviewState::Undone)
        } else {
            (ReviewState::Proposed, ReviewState::Saved)
        }
    }

    fn recovery_report(
        &self,
        describe: impl Fn(&FileChange) -> (FileDiskState, String),
    ) -> ReviewState {
        let rows = self
            .changes
            .iter()
            .map(|change| {
                let (state, detail) = describe(change);
                FileRecoveryStatus {
                    path: change.path.clone(),
                    state,
                    detail,
                }
            })
            .collect();
        ReviewState::Uncertain(rows)
    }

    /// Inspects live disk state without mutating any project file.
    pub fn outcome(&self) -> ReviewState {
        self.outcome_at(&self.project)
    }

    fn outcome_at(&self, project: &ProjectRoot) -> ReviewState {
        let (original, target) = self.review_states();
        let applied = |change: &FileChange| project.applied(change).unwrap_or(false);
        let unchanged = |change: &FileChange| project.preflight(change).is_ok();
        if self.changes.iter().all(applied) {
            return target;
        }
        if self.changes.iter().all(unchanged) {
            return original;
        }
        self.recovery_report(|change| {
            if applied(change) {
                (
                    FileDiskState::MatchesRequested,
                    "Disk contents match the requested update.".into(),
                )
            } else if unchanged(change) {
                (
                    FileDiskState::Unchanged,
                    "Original bytes are still intact on disk.".into(),
                )
            } else {
                (
                    FileDiskState::NeedsReview,
                    "Disk bytes match neither expected before nor after.".into(),
                )
            }
        })
    }

    /// Re-opens the project capability read-only and returns its live `ReviewState` without writing.
    pub fn inspect_live_outcome(&self) -> Result<ReviewState, String> {
        let live_root = ProjectRoot::open_verified(
            self.project.path.clone(),
            &self.project.identity,
            self.project.read_only,
            self.project.excluded.clone(),
        )?;
        Ok(self.outcome_at(&live_root))
    }

    /// Re-opens the project capability read-only to reconcile an interrupted intent on startup.
    pub fn reconcile_interrupted(&self) -> ReviewState {
        let (original, target) = self.review_states();
        let (state, detail) = match self.inspect_live_outcome() {
            Ok(report @ ReviewState::Uncertain(_)) => return report,
            Ok(result) if result == target => (
                FileDiskState::MatchesRequested,
                "Cloak closed before verification finished; files match target state.".to_owned(),
            ),
            Ok(result) if result == original => (
                FileDiskState::Unchanged,
                "Cloak closed before verification finished; original bytes are intact.".to_owned(),
            ),
            Ok(_) => (
                FileDiskState::NeedsReview,
                "Cloak closed before verification finished; compare files before writing."
                    .to_owned(),
            ),
            Err(err) => (
                FileDiskState::NeedsReview,
                format!("Cloak closed before verification finished ({err}). Nothing was written."),
            ),
        };
        self.recovery_report(|_| (state, detail.clone()))
    }

    /// Executes a durable multi-file commit:
    /// 1. Preflights EVERY file before touching disk.
    /// 2. Persists pre-write intent to SQLite WAL (`synchronous = FULL`).
    /// 3. Applies each file atomically (`apply_one`).
    /// 4. Rolls back earlier files in reverse on any failure, surfacing `ReviewState::Uncertain`
    ///    if disk state cannot be verified clean.
    pub fn commit(&self, store: &CommitIntentStore) -> ReviewState {
        self.commit_with_gate(store, || Ok(()))
    }

    pub fn commit_with_gate(
        &self,
        store: &CommitIntentStore,
        mut still_valid: impl FnMut() -> Result<(), String>,
    ) -> ReviewState {
        if self.changes.is_empty() {
            return ReviewState::Conflict("No file changes were selected.".into());
        }
        for change in &self.changes {
            if let Err(err) = self.project.preflight(change) {
                return ReviewState::Conflict(format!("{err} No files were written."));
            }
        }
        if let Err(err) = store.record_in_progress(self) {
            return ReviewState::Conflict(format!(
                "Could not persist pre-write recovery log ({err}). No files were written."
            ));
        }
        let interrupted = || {
            let _ = store.mark_uncertain(&self.operation);
            self.outcome()
        };
        if let Err(reason) = still_valid() {
            if store.clear_intent(&self.operation).is_ok() {
                return ReviewState::Conflict(format!("{reason} No files were written."));
            }
            return interrupted();
        }
        let (original, target) = self.review_states();
        for (index, change) in self.changes.iter().enumerate() {
            if index > 0 && still_valid().is_err() {
                return interrupted();
            }
            if let Err(err) = self.project.apply_one(change) {
                if index > 0 && still_valid().is_err() {
                    return interrupted();
                }
                for saved in self.changes[..index].iter().rev() {
                    let _ = self.project.apply_one(&saved.reversed());
                }
                let outcome = self.outcome();
                if matches!(outcome, ReviewState::Uncertain(_)) {
                    let _ = store.mark_uncertain(&self.operation);
                } else {
                    let _ = store.clear_intent(&self.operation);
                }
                if outcome == original {
                    return ReviewState::Conflict(format!(
                        "{err} The original contents are in place."
                    ));
                }
                return outcome;
            }
        }
        let outcome = self.outcome();
        if outcome == target {
            let _ = store.clear_intent(&self.operation);
        } else {
            let _ = store.mark_uncertain(&self.operation);
        }
        outcome
    }
}

type UnresolvedIntentCache = Option<BTreeMap<String, BTreeSet<String>>>;

/// Owner-only SQLite WAL intent journal for durable pre-write crash recovery.
#[derive(Clone, Debug)]
pub struct CommitIntentStore {
    db_path: PathBuf,
    cached_unresolved: Arc<Mutex<UnresolvedIntentCache>>,
    #[cfg(test)]
    disk_list_queries: Arc<std::sync::atomic::AtomicUsize>,
}

impl CommitIntentStore {
    pub fn new(workspace_root: &Path) -> Self {
        let db_path = workspace_root.join("project_commit_intents.sqlite");
        let initial_cache = (!db_path.exists()).then(BTreeMap::new);
        Self {
            db_path,
            cached_unresolved: Arc::new(Mutex::new(initial_cache)),
            #[cfg(test)]
            disk_list_queries: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn lock_cache(&self) -> std::sync::MutexGuard<'_, UnresolvedIntentCache> {
        self.cached_unresolved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns cached unresolved operation IDs for `thread_id` without touching disk.
    /// Populated at startup and kept current across `record_in_progress`, `clear_intent`,
    /// `clear_intents_for_thread`, and `list_unresolved_intents`.
    pub fn cached_unresolved_ops_for_thread(&self, thread_id: &str) -> Vec<String> {
        self.lock_cache()
            .as_ref()
            .and_then(|map| map.get(thread_id))
            .map(|ops| ops.iter().cloned().collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn disk_list_query_count(&self) -> usize {
        self.disk_list_queries
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn open_conn(&self) -> Result<Connection, String> {
        if let Some(parent) = self.db_path.parent() {
            cloak_core::storage::make_owner_only_dir(parent)
                .map_err(|e| format!("Could not prepare intent store directory: {e}"))?;
        }
        #[cfg(unix)]
        if !self.db_path.exists() {
            use std::os::unix::fs::OpenOptionsExt as _;
            let _ = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&self.db_path);
        }
        let conn = Connection::open(&self.db_path)
            .map_err(|e| format!("Could not open commit intent database: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS pending_project_commits (
                 operation_id TEXT PRIMARY KEY,
                 thread_id TEXT NOT NULL,
                 patch_id TEXT NOT NULL,
                 status TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("Could not initialize commit intent schema: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&self.db_path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(conn)
    }

    pub fn record_in_progress(&self, commit: &ProjectCommit) -> Result<(), String> {
        let conn = self.open_conn()?;
        let payload = serde_json::to_string(commit)
            .map_err(|e| format!("Could not serialize commit intent: {e}"))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR REPLACE INTO pending_project_commits
             (operation_id, thread_id, patch_id, status, payload_json, updated_at)
             VALUES (?1, ?2, ?3, 'in_progress', ?4, ?5)",
            params![
                commit.operation,
                commit.thread_id,
                commit.patch_id,
                payload,
                now
            ],
        )
        .map_err(|e| format!("Could not write commit intent: {e}"))?;
        self.lock_cache()
            .get_or_insert_with(BTreeMap::new)
            .entry(commit.thread_id.clone())
            .or_default()
            .insert(commit.operation.clone());
        Ok(())
    }

    pub fn mark_uncertain(&self, operation_id: &str) -> Result<(), String> {
        let conn = self.open_conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE pending_project_commits SET status = 'uncertain', updated_at = ?2
             WHERE operation_id = ?1",
            params![operation_id, now],
        )
        .map_err(|e| format!("Could not update commit intent status: {e}"))?;
        Ok(())
    }

    pub fn clear_intent(&self, operation_id: &str) -> Result<(), String> {
        if !self.db_path.exists() {
            return Ok(());
        }
        let conn = self.open_conn()?;
        conn.execute(
            "DELETE FROM pending_project_commits WHERE operation_id = ?1",
            params![operation_id],
        )
        .map_err(|e| format!("Could not clear commit intent: {e}"))?;
        if let Some(map) = self.lock_cache().as_mut() {
            for ops in map.values_mut() {
                ops.remove(operation_id);
            }
            map.retain(|_, ops| !ops.is_empty());
        }
        Ok(())
    }

    pub fn clear_intents_for_thread(&self, thread_id: &str) -> Result<(), String> {
        if !self.db_path.exists() {
            if let Some(map) = self.lock_cache().as_mut() {
                map.remove(thread_id);
            }
            return Ok(());
        }
        let conn = self.open_conn()?;
        conn.execute(
            "DELETE FROM pending_project_commits WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| format!("Could not clear thread commit intents: {e}"))?;
        if let Some(map) = self.lock_cache().as_mut() {
            map.remove(thread_id);
        }
        Ok(())
    }

    /// Reads unresolved intents strictly side-effect free (read-only SQLite open; never mutates
    /// project files, DB rows, schema, or WAL state).
    pub fn list_unresolved_intents(&self) -> Result<Vec<ProjectCommit>, String> {
        #[cfg(test)]
        self.disk_list_queries
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if !self.db_path.exists() {
            *self.lock_cache() = Some(BTreeMap::new());
            return Ok(Vec::new());
        }
        let conn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("Could not open commit intent database read-only: {e}"))?;
        let mut stmt = match conn.prepare(
            "SELECT payload_json FROM pending_project_commits
             WHERE status IN ('in_progress', 'uncertain')
             ORDER BY updated_at ASC",
        ) {
            Ok(stmt) => stmt,
            Err(rusqlite::Error::SqliteFailure(_, Some(msg))) if msg.contains("no such table") => {
                return Ok(Vec::new());
            }
            Err(e) => return Err(format!("Could not query commit intents: {e}")),
        };
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("Could not read commit intent rows: {e}"))?;
        let mut out = Vec::new();
        let mut refreshed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for item in rows {
            if let Ok(raw) = item
                && let Ok(commit) = serde_json::from_str::<ProjectCommit>(&raw)
            {
                refreshed
                    .entry(commit.thread_id.clone())
                    .or_default()
                    .insert(commit.operation.clone());
                out.push(commit);
            }
        }
        *self.lock_cache() = Some(refreshed);
        Ok(out)
    }
}
