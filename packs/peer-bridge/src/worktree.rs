//! Isolated git worktree management for parallel `scoped_edits` CLI subagents.
//!
//! Security boundaries:
//! - Worktrees live strictly inside Cloak's owner-only `data_dir/peer-bridge/worktrees/`
//!   directory (`0700`, symlink-rejected) so the user's main checkout stays untouched.
//! - Every `git` invocation is non-shell (`Command::new("git")`) with bounded stdout/stderr
//!   and hard wall-clock timeouts.
//! - Applying a patch always runs `git apply --check --3way` first; on any conflict or drift
//!   it leaves the main checkout untouched and keeps the worktree intact for manual review.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use cloak_core::storage::{make_owner_only_dir, reject_symlink_path};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::shield::sanitize_inbound_preview;

const GIT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_GIT_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_DIFF_STAT_CHARS: usize = 2_000;
const MAX_PATCH_PREVIEW_CHARS: usize = 12_000;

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
    pub patch_preview: String,
}

fn read_bounded(mut reader: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() >= MAX_GIT_OUTPUT_BYTES {
            break;
        }
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(MAX_GIT_OUTPUT_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
        }
    }
    buf
}

fn run_git(
    cwd: &Path,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<(i32, Vec<u8>, String), String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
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

    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let owned = bytes.to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&owned);
            });
        }
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_h = std::thread::spawn(move || stdout_pipe.map(read_bounded).unwrap_or_default());
    let err_h = std::thread::spawn(move || stderr_pipe.map(read_bounded).unwrap_or_default());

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

    let stdout = out_h.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default()).into_owned();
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
    if !canon_work.starts_with(&repo_root) {
        return Err("Requested working folder is outside the git repository root.".into());
    }
    let rel_subdir = canon_work
        .strip_prefix(&repo_root)
        .unwrap_or_else(|_| Path::new(""))
        .to_path_buf();

    let (head_code, head_out, head_err) =
        run_git(&repo_root, &["rev-parse", "--short=10", "HEAD"], None)?;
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
        let _ = std::fs::remove_dir_all(&wt_path);
    }

    let wt_str = wt_path.to_string_lossy().into_owned();
    let (add_code, _, add_err) = run_git(
        &repo_root,
        &["worktree", "add", "--detach", &wt_str, "HEAD"],
        None,
    )?;
    if add_code != 0 {
        return Err(format!(
            "Could not create isolated git worktree: {}",
            truncate_chars(&add_err, 220)
        ));
    }

    let worker_cwd = if rel_subdir.as_os_str().is_empty() {
        wt_path.clone()
    } else {
        let joined = wt_path.join(&rel_subdir);
        if joined.is_dir() {
            joined
        } else {
            wt_path.clone()
        }
    };

    Ok(IsolatedWorktree {
        repo_root,
        worktree_root: wt_path,
        worker_cwd,
        base_commit,
    })
}

/// Captures modified and newly added files inside the isolated worktree relative to `HEAD`.
pub fn collect_worktree_diff(wt: &IsolatedWorktree) -> Result<WorktreeDiffSummary, String> {
    if !wt.worktree_root.is_dir() {
        return Err("Isolated worktree directory no longer exists.".into());
    }
    // Mark untracked non-ignored files intent-to-add so `git diff HEAD` captures new files too.
    let _ = run_git(&wt.worktree_root, &["add", "-N", "."], None);

    let (st_code, st_out, st_err) = run_git(&wt.worktree_root, &["status", "--porcelain"], None)?;
    if st_code != 0 {
        return Err(format!(
            "Could not inspect worktree status: {}",
            truncate_chars(&st_err, 180)
        ));
    }
    let status_text = String::from_utf8_lossy(&st_out);
    let changed_files = status_text.lines().filter(|l| !l.trim().is_empty()).count();
    if changed_files == 0 {
        return Ok(WorktreeDiffSummary {
            changed_files: 0,
            diff_stat: String::new(),
            patch_preview: String::new(),
        });
    }

    let (_, stat_out, _) = run_git(&wt.worktree_root, &["diff", "--stat", "HEAD"], None)?;
    let (_, diff_out, _) = run_git(&wt.worktree_root, &["diff", "HEAD"], None)?;

    Ok(WorktreeDiffSummary {
        changed_files,
        diff_stat: truncate_chars(&String::from_utf8_lossy(&stat_out), MAX_DIFF_STAT_CHARS),
        patch_preview: truncate_chars(&String::from_utf8_lossy(&diff_out), MAX_PATCH_PREVIEW_CHARS),
    })
}

/// Verifies with `git apply --check --3way` and applies the isolated worktree's patch to `repo_root`,
/// then cleans up the temporary worktree on success.
pub fn apply_worktree_patch(
    wt: &IsolatedWorktree,
    approved_roots: &[PathBuf],
) -> Result<usize, String> {
    let canon_repo = std::fs::canonicalize(&wt.repo_root)
        .map_err(|e| format!("Repository root unavailable: {e}"))?;
    let allowed = approved_roots.iter().any(|r| {
        let canon = std::fs::canonicalize(r).unwrap_or_else(|_| r.clone());
        canon_repo == canon || canon_repo.starts_with(&canon) || canon.starts_with(&canon_repo)
    });
    if !allowed {
        return Err("Repository is no longer in your approved Cloak project folders.".into());
    }
    if !wt.worktree_root.is_dir() {
        return Err("Isolated worktree was already cleaned up.".into());
    }

    let _ = run_git(&wt.worktree_root, &["add", "-N", "."], None);
    let (diff_code, patch_bytes, diff_err) =
        run_git(&wt.worktree_root, &["diff", "--binary", "HEAD"], None)?;
    if diff_code != 0 {
        return Err(format!(
            "Could not build patch from isolated worktree: {}",
            truncate_chars(&diff_err, 220)
        ));
    }
    if patch_bytes.is_empty() {
        let _ = remove_worktree(wt);
        return Ok(0);
    }

    let (chk_code, _, chk_err) = run_git(
        &canon_repo,
        &["apply", "--check", "--3way", "-"],
        Some(&patch_bytes),
    )?;
    if chk_code != 0 {
        return Err(format!(
            "Patch conflicts with your current working tree (no files were modified): {}",
            truncate_chars(&chk_err, 220)
        ));
    }

    let (ap_code, _, ap_err) = run_git(&canon_repo, &["apply", "--3way", "-"], Some(&patch_bytes))?;
    if ap_code != 0 {
        return Err(format!(
            "git apply failed: {}",
            truncate_chars(&ap_err, 220)
        ));
    }

    let (_, st_out, _) = run_git(&wt.worktree_root, &["status", "--porcelain"], None)?;
    let changed = String::from_utf8_lossy(&st_out)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    let _ = remove_worktree(wt);
    Ok(changed)
}

/// Removes the temporary detached worktree cleanly without touching the main checkout.
pub fn remove_worktree(wt: &IsolatedWorktree) -> Result<(), String> {
    let wt_str = wt.worktree_root.to_string_lossy().into_owned();
    let _ = run_git(
        &wt.repo_root,
        &["worktree", "remove", "--force", &wt_str],
        None,
    );
    if wt.worktree_root.exists() {
        let _ = std::fs::remove_dir_all(&wt.worktree_root);
    }
    let _ = run_git(&wt.repo_root, &["worktree", "prune"], None);
    Ok(())
}
