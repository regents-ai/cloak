//! Isolated git worktree management for parallel `scoped_edits` CLI subagents.
//!
//! Security boundaries:
//! - Worktrees live strictly inside Cloak's owner-only `data_dir/peer-bridge/worktrees/`
//!   directory (`0700`, symlink-rejected) so the user's main checkout stays untouched.
//! - Every `git` invocation is non-shell (`Command::new("git")`) with bounded stdout/stderr
//!   and hard wall-clock timeouts.
//! - Only the complete text patch shown for review can be applied. A conflict leaves the
//!   worktree available for another review.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use cloak_core::storage::{make_owner_only_dir, reject_symlink_path};
use cloak_core::trust_bundle::sha256_hex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::shield::sanitize_inbound_preview;

const GIT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_GIT_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_DIFF_STAT_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeReviewState {
    Active,
    Clean,
    ReadyForReview,
    Applied,
    Discarded,
    ApplyFailed,
}

impl WorktreeReviewState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Isolated worktree",
            Self::Clean => "No file changes",
            Self::ReadyForReview => "Diff ready",
            Self::Applied => "Patch applied",
            Self::Discarded => "Diff discarded",
            Self::ApplyFailed => "Apply conflict",
        }
    }
}

#[derive(Debug, Clone)]
pub struct IsolatedWorktree {
    pub repo_root: PathBuf,
    pub worktree_root: PathBuf,
    pub worker_cwd: PathBuf,
    pub base_commit: String,
}

#[derive(Debug, Clone)]
pub struct WorktreeDiffSummary {
    pub changed_files: usize,
    pub diff_stat: String,
}

fn read_bounded(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_GIT_OUTPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_GIT_OUTPUT_BYTES {
        return Err("This change is too large to review here. The isolated copy was kept.".into());
    }
    Ok(bytes)
}

fn run_git(
    cwd: &Path,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<(i32, Vec<u8>, String), String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .arg("-c")
        .arg("core.hooksPath=")
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not launch git: {e}"))?;

    let writer = child
        .stdin
        .take()
        .zip(stdin_bytes)
        .map(|(mut input, bytes)| {
            let owned = bytes.to_vec();
            std::thread::spawn(move || input.write_all(&owned))
        });
    let out = child.stdout.take().ok_or("Missing git output.")?;
    let err = child.stderr.take().ok_or("Missing git diagnostics.")?;
    let out_h = std::thread::spawn(move || read_bounded(out));
    let err_h = std::thread::spawn(move || read_bounded(err));

    let deadline = Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "git command timed out after {}s.",
                        GIT_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("Failed waiting for git: {e}"));
            }
        }
    };

    if let Some(writer) = writer {
        let written = writer.join().map_err(|_| "Git input interrupted.")?;
        if status.success() {
            written.map_err(|e| e.to_string())?;
        }
    }
    let stdout = out_h.join().map_err(|_| "Git output interrupted.")??;
    let stderr =
        String::from_utf8_lossy(&err_h.join().map_err(|_| "Git diagnostics interrupted.")??)
            .into_owned();
    Ok((status.code().unwrap_or(-1), stdout, stderr))
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let cleaned = sanitize_inbound_preview(text);
    let mut chars = cleaned.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}… [truncated]")
    } else {
        head
    }
}

/// Creates a detached isolated git worktree under `data_dir/peer-bridge/worktrees/<slug>/<id>`.
pub fn create_isolated_worktree(
    data_dir: &Path,
    project_root: &Path,
    requested_workdir: &Path,
    project_slug: &str,
    worker_id: Uuid,
) -> Result<IsolatedWorktree, String> {
    let canon_proj = std::fs::canonicalize(project_root)
        .map_err(|e| format!("Approved project folder unavailable: {e}"))?;
    let canon_work = std::fs::canonicalize(requested_workdir)
        .map_err(|e| format!("Requested working folder unavailable: {e}"))?;
    if !canon_work.starts_with(&canon_proj) {
        return Err("Requested working folder escapes the approved project folder.".into());
    }

    let (code, top_out, top_err) = run_git(&canon_proj, &["rev-parse", "--show-toplevel"], None)?;
    if code != 0 {
        return Err(format!(
            "isolateWorktree requires a git repository: {}",
            truncate_chars(&top_err, 180)
        ));
    }
    let repo_root_raw = String::from_utf8_lossy(&top_out).trim().to_owned();
    let repo_root = std::fs::canonicalize(Path::new(&repo_root_raw))
        .map_err(|e| format!("Could not resolve git repository root: {e}"))?;
    if repo_root != canon_proj {
        return Err("Choose the repository root for an isolated edit.".into());
    }
    let rel_subdir = canon_work
        .strip_prefix(&repo_root)
        .unwrap_or_else(|_| Path::new(""))
        .to_path_buf();

    let (head_code, head_out, head_err) =
        run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], None)?;
    if head_code != 0 {
        return Err(format!(
            "Repository needs at least one commit before creating an isolated worktree: {}",
            truncate_chars(&head_err, 180)
        ));
    }
    let base_commit = String::from_utf8_lossy(&head_out).trim().to_owned();

    let base_dir = data_dir
        .join("peer-bridge")
        .join("worktrees")
        .join(project_slug);
    reject_symlink_path(&base_dir)
        .map_err(|e| format!("Blocked symlink worktree base directory: {e}"))?;
    make_owner_only_dir(&base_dir)
        .map_err(|e| format!("Failed creating owner-only worktree directory: {e}"))?;

    let short = worker_id.simple().to_string();
    let wt_path = base_dir.join(&short[..12]);
    reject_symlink_path(&wt_path).map_err(|e| format!("Blocked symlink worktree path: {e}"))?;
    if wt_path.exists() {
        return Err("A saved worktree already uses this location.".into());
    }

    let wt_str = wt_path.to_string_lossy().into_owned();
    let (add_code, _, add_err) = run_git(
        &repo_root,
        &["worktree", "add", "--detach", &wt_str, &base_commit],
        None,
    )?;
    if add_code != 0 {
        return Err(format!(
            "Could not create isolated git worktree: {}",
            truncate_chars(&add_err, 220)
        ));
    }

    let worker_cwd = wt_path.join(&rel_subdir);
    if !worker_cwd
        .canonicalize()
        .is_ok_and(|p| p.starts_with(&wt_path))
    {
        let _ = run_git(&repo_root, &["worktree", "remove", &wt_str], None);
        return Err("The working folder is unavailable in the isolated copy.".into());
    }

    Ok(IsolatedWorktree {
        repo_root,
        worktree_root: wt_path,
        worker_cwd,
        base_commit,
    })
}

fn checked(cwd: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let (code, out, err) = run_git(cwd, args, stdin)?;
    if code != 0 {
        return Err(format!(
            "Git couldn't finish the change. {}",
            truncate_chars(&err, 200)
        ));
    }
    Ok(out)
}

impl IsolatedWorktree {
    /// Reconstruct from the live project list and the original ID, never a location supplied by a worker.
    pub fn reopen(
        dir: &Path,
        roots: &[PathBuf],
        slug: &str,
        worker_id: Uuid,
        base: &str,
    ) -> Result<Self, String> {
        let root = roots
            .iter()
            .find(|p| crate::channel::canonical_project_key(p).1 == slug)
            .ok_or("This project is no longer approved.")?;
        if !matches!(base.len(), 40 | 64) || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Missing worktree starting point.".into());
        }
        let path = dir
            .join("peer-bridge")
            .join("worktrees")
            .join(slug)
            .join(&worker_id.simple().to_string()[..12]);
        reject_symlink_path(&path.join(".git")).map_err(|e| e.to_string())?;
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        if !path.join(".git").is_file()
            || checked(root, &common, None)? != checked(&path, &common, None)?
        {
            return Err("The isolated copy is missing or belongs to a different project.".into());
        }
        Ok(Self {
            repo_root: root.clone(),
            worktree_root: path.clone(),
            worker_cwd: path,
            base_commit: base.into(),
        })
    }

    fn diff(&self, format: &str) -> Result<Vec<u8>, String> {
        checked(
            &self.worktree_root,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--full-index",
                "--no-renames",
                format,
                &self.base_commit,
                "--",
            ],
            None,
        )
    }

    fn include_new_files(&self) -> Result<(), String> {
        checked(&self.worktree_root, &["add", "-N", "--", "."], None).map(|_| ())
    }

    pub fn review(&self) -> Result<(String, String), String> {
        self.include_new_files()?;
        let bytes = self.diff("--binary")?;
        let patch =
            String::from_utf8(bytes).map_err(|_| "Only UTF-8 changes can be reviewed here.")?;
        if patch.is_empty() {
            return Err("There are no changes to apply.".into());
        }
        if patch
            .lines()
            .any(|line| line == "GIT binary patch" || line.starts_with("Binary files "))
        {
            return Err("Review binary changes in the isolated copy.".into());
        }
        let digest = sha256_hex(patch.as_bytes());
        Ok((patch, digest))
    }
}

/// Include committed and untracked changes relative to the original checkout.
pub fn collect_worktree_diff(wt: &IsolatedWorktree) -> Result<WorktreeDiffSummary, String> {
    wt.include_new_files()?;
    let names = wt.diff("--name-only")?;
    let stat = wt.diff("--stat")?;
    Ok(WorktreeDiffSummary {
        changed_files: names.iter().filter(|&&b| b == b'\n').count(),
        diff_stat: truncate_chars(&String::from_utf8_lossy(&stat), MAX_DIFF_STAT_CHARS),
    })
}

/// Check and apply a single byte buffer. Never stage or merge changes on the owner's behalf.
pub fn apply_worktree_patch(wt: &IsolatedWorktree, expected: &str) -> Result<usize, String> {
    let (patch, digest) = wt.review()?;
    if digest != expected {
        return Err("The changes have moved on. Review them again.".into());
    }
    let input = Some(patch.as_bytes());
    checked(
        &wt.repo_root,
        &["apply", "--check", "--whitespace=nowarn", "-"],
        input,
    )?;
    checked(&wt.repo_root, &["apply", "--whitespace=nowarn", "-"], input)?;
    Ok(patch
        .lines()
        .filter(|line| line.starts_with("diff --git "))
        .count())
}

/// Automatic cleanup lets Git refuse removal if fresh changes appeared after the diff.
pub fn remove_worktree(wt: &IsolatedWorktree) -> Result<(), String> {
    remove(wt, false)
}

/// Only after the owner applied the reviewed bytes or chose Discard.
pub fn remove_reviewed_worktree(wt: &IsolatedWorktree) -> Result<(), String> {
    remove(wt, true)
}

fn remove(wt: &IsolatedWorktree, reviewed: bool) -> Result<(), String> {
    let wt_str = wt
        .worktree_root
        .to_str()
        .ok_or("Cannot locate the isolated copy.")?;
    let mut args = vec!["worktree", "remove"];
    if reviewed {
        args.push("--force");
    }
    args.push(wt_str);
    checked(&wt.repo_root, &args, None).map(|_| ())
}
