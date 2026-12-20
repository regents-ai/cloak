//! Collapsible Right-Side Chat Project Rail (`Connect Folder`, `Add File`, read-only bounded
//! `Project Files` tree, and instant jump into Cloak's sandboxed Diff Review & Partial-File
//! Accept card).
//!
//! Layout & Security Invariants:
//! - Automatically collapses below `PROJECT_RAIL_MIN_WIDTH_PX` (`900px`) and in compact / `320×460`
//!   mode so narrow windows stay completely uncrowded.
//! - File listing runs strictly off the UI thread with monotonic generation tokens and lock checks.
//! - Skips symlinks, excludes Cloak's secret patterns (`.env*`, `*.pem`, `*.key`, SSH keys, `.git`)
//!   and noisy build directories, and bounds depth + total entry count so large repos stay instant.

use super::attach_local_file;
use super::state::{ChatCtx, ChatViewCtx, inset_box, muted_xs};
use cloak_desktop_service::{
    ConversationThread, ProjectGrant, SaveAckScope, StagedFileStatus, StagedPatch,
};
use cloak_ui_kit::{
    Btn, LucideIcon, NoticeTone, banner, col, end_truncate, format_bytes, human_plural,
    lucide_icon, middle_truncate, pick, section_heading_xs, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::fs;
use std::path::{Path, PathBuf};

/// Minimum viewport width (in logical px) to auto-display the right-side Project Rail.
pub(crate) const PROJECT_RAIL_MIN_WIDTH_PX: f32 = 900.0;
pub(crate) const MAX_RAIL_ENTRIES: usize = 120;
pub(crate) const MAX_RAIL_DEPTH: usize = 3;

const NOISY_DIR_EXCLUDES: &[&str] = &[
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

/// Returns `true` when the viewport is wide enough to show the right-side Project Rail by default.
pub(crate) fn should_auto_show_project_rail(
    viewport_width_px: f32,
    compact: bool,
    narrow_320: bool,
) -> bool {
    !compact && !narrow_320 && viewport_width_px >= PROJECT_RAIL_MIN_WIDTH_PX
}

/// One read-only entry in the bounded Project Files listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectRailEntry {
    pub rel_path: String,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub byte_len: u64,
}

/// Bounded read-only directory scan outcome.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProjectRailScanResult {
    pub entries: Vec<ProjectRailEntry>,
    pub truncated: bool,
    pub error: Option<String>,
}

fn matches_excluded_pattern(name: &str, patterns: &[String]) -> bool {
    if NOISY_DIR_EXCLUDES
        .iter()
        .any(|d| d.eq_ignore_ascii_case(name))
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    for raw in patterns {
        let pat = raw.trim().to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        if let Some(prefix) = pat.strip_suffix('*') {
            if lower.starts_with(prefix) {
                return true;
            }
        } else if let Some(suffix) = pat.strip_prefix('*') {
            if lower.ends_with(suffix) {
                return true;
            }
        } else if lower == pat {
            return true;
        }
    }
    false
}

/// Performs a strictly read-only, symlink-skipping, secret-excluding, depth- and count-bounded
/// listing of a granted project folder. Safe to run on a background worker thread.
pub(crate) fn scan_project_files_bounded(
    root: &Path,
    excluded_patterns: &[String],
    max_entries: usize,
    max_depth: usize,
) -> ProjectRailScanResult {
    if !root.is_dir() {
        return ProjectRailScanResult {
            entries: Vec::new(),
            truncated: false,
            error: Some("Connected folder is no longer accessible.".into()),
        };
    }
    let mut out = ProjectRailScanResult::default();
    walk_dir_bounded(
        root,
        root,
        0,
        max_depth,
        max_entries.max(1),
        excluded_patterns,
        &mut out,
    );
    out
}

fn walk_dir_bounded(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_entries: usize,
    excluded_patterns: &[String],
    out: &mut ProjectRailScanResult,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        if depth == 0 && out.error.is_none() {
            out.error = Some("Could not read folder contents.".into());
        }
        return;
    };
    let mut children: Vec<(String, PathBuf, bool, u64)> = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches_excluded_pattern(&name, excluded_patterns) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let is_dir = ft.is_dir();
        let byte_len = if is_dir {
            0
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        children.push((name, path, is_dir, byte_len));
    }
    children.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()))
    });

    for (name, path, is_dir, byte_len) in children {
        if out.entries.len() >= max_entries {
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
        if is_dir && depth + 1 < max_depth {
            walk_dir_bounded(
                root,
                &path,
                depth + 1,
                max_depth,
                max_entries,
                excluded_patterns,
                out,
            );
            if out.truncated {
                return;
            }
        }
    }
}

/// Opens the native folder picker and grants explicit scoped access on selection.
pub(crate) fn connect_project_folder(ctx: &ChatCtx, window: &mut Window, cx: &mut App) {
    ctx.prompt_path(
        PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Connect a project folder".into()),
        },
        window,
        cx,
        |path, ctx, _, cx| {
            let raw = path.to_string_lossy().into_owned();
            match ctx.service.workspace_grant_folder_path(&raw) {
                Ok(_) => {
                    ctx.ui.update(cx, |u, _| u.folder_picker_open = false);
                    ctx.toast("Connected project folder with secret files excluded.", cx);
                }
                Err(err) => ctx.toast(format!("Folder access refused: {err}"), cx),
            }
        },
    );
}

fn attach_project_file_by_path(
    ctx: &ChatCtx,
    scope: SaveAckScope,
    rev: u64,
    path: PathBuf,
    filename: String,
    window: &mut Window,
    cx: &mut App,
) {
    let max_b = cloak_desktop_service::domains::workspace_agent::MAX_CHAT_ATTACHMENT_BYTES;
    ctx.spawn_guarded(
        window,
        cx,
        move || {
            cloak_core::storage::read_bounded_regular_file_if_present(&path, max_b, "attachment")
        },
        move |outcome, valid, ctx, _, cx| {
            let still_ok = valid
                && !ctx.parent.read(cx).is_any_break_ui_active(cx)
                && ctx
                    .service
                    .snapshot()
                    .is_ok_and(|s| !s.locked && s.service_generation == scope.service_gen);
            if !still_ok {
                return;
            }
            let res = match outcome {
                Ok(Some(bytes)) => ctx
                    .service
                    .workspace_attach_bytes_to_thread_scoped(&scope, rev, &filename, &bytes)
                    .map(|_| ()),
                Ok(None) => Err("Selected file is no longer present.".into()),
                Err(e) => Err(format!("Could not read file: {e}")),
            };
            ctx.toast_result(res, Some("Attached read-only file copy to chat."), cx);
        },
    );
}

fn render_diff_review_jump_card(
    patch: &StagedPatch,
    full_width: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Stateful<Div> {
    let pending = patch
        .edits
        .iter()
        .filter(|e| e.status == StagedFileStatus::Pending)
        .count();
    let applied = patch
        .edits
        .iter()
        .filter(|e| e.status == StagedFileStatus::Applied)
        .count();
    let subtitle = if pending > 0 && applied > 0 {
        format!(
            "{} pending · {} saved (Undo ready)",
            human_plural(pending, "file", "files"),
            applied
        )
    } else if pending > 0 {
        format!(
            "{} staged · 0 bytes written until you approve",
            human_plural(pending, "file", "files")
        )
    } else {
        format!(
            "{} saved · Undo ready",
            human_plural(applied, "file", "files")
        )
    };
    let jump_btn = ctx.act(
        "chat-project-rail-jump-review",
        "Inspect Diff & Review",
        Btn::Primary,
        move |ctx, _, cx| {
            ctx.ui.update(cx, |u, cx| {
                u.show_exact_diff = true;
                if full_width {
                    u.project_rail_open = false;
                }
                cx.notify();
            });
            ctx.notify(cx);
        },
    );
    v_flex()
        .id("chat-project-rail-diff-card")
        .w_full()
        .min_w_0()
        .p_2()
        .gap_1p5()
        .rounded(px(8.))
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().primary)
        .child(banner(
            NoticeTone::InfoBlue,
            "Sandboxed Diff Review",
            subtitle,
            cx,
        ))
        .child(
            col()
                .gap_0p5()
                .children(patch.edits.iter().take(6).map(|e| {
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .child(middle_truncate(&e.rel_path, 24)),
                        )
                        .child(muted_xs(e.status.label(), cx).flex_shrink_0())
                })),
        )
        .child(jump_btn)
}

/// Renders the collapsible right-side Project Rail (`Connect Folder`, `Add File`, live bounded
/// `Project Files` tree, and instant badge/jump into Cloak's sandboxed Diff Review).
pub(crate) fn render_project_rail(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    active_patch: Option<&StagedPatch>,
    full_width: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = view_ctx.ctx();
    let win_id = view_ctx.parent.read(cx).window_id.clone();
    let in_break = view_ctx.parent.read(cx).is_any_break_ui_active(cx);
    let locked = view_ctx.sess.locked;
    let file_target = thread.and_then(|t| view_ctx.saved_work.read(cx).attachment_target(t, cx));
    let files_disabled = locked || in_break || file_target.is_none();
    let active_grant = grant.filter(|g| !g.revoked);

    let ui_read = view_ctx.ui.read(cx);
    let entries = ui_read.project_rail_entries.clone();
    let truncated = ui_read.project_rail_truncated;
    let scanning = ui_read.project_rail_scanning;
    let scan_error = ui_read.project_rail_error.clone();

    let close_wid = win_id.clone();
    let close_btn = ctx
        .act(
            "chat-project-rail-close",
            "Hide",
            Btn::Ghost,
            move |ctx, w, cx| {
                ctx.ui.update(cx, |u, cx| {
                    u.project_rail_open = false;
                    cx.notify();
                });
                if !full_width {
                    super::state::set_project_rail_open(&close_wid, false, w, cx);
                }
                ctx.notify(cx);
            },
        )
        .tooltip("Hide Project Rail");

    let connect_btn = Button::new("chat-project-rail-connect-folder")
        .xsmall()
        .ghost()
        .disabled(locked || in_break)
        .tooltip("Grant explicit read/stage access to a local folder (secrets excluded)")
        .on_click({
            let ctx_c = ctx.clone();
            move |_, w, cx| connect_project_folder(&ctx_c, w, cx)
        })
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(lucide_icon(LucideIcon::Folder, 13.))
                .child(div().text_xs().child(pick(
                    active_grant.is_some(),
                    "Change Folder",
                    "Connect Folder",
                ))),
        );

    let add_file_btn = Button::new("chat-project-rail-add-file")
        .xsmall()
        .ghost()
        .disabled(files_disabled)
        .tooltip("Attach a read-only file copy to this chat")
        .on_click({
            let ctx_a = ctx.clone();
            let target = file_target.clone();
            move |_, w, cx| {
                if let Some((scope, rev)) = target.clone() {
                    attach_local_file(&ctx_a, scope, rev, w, cx);
                }
            }
        })
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(lucide_icon(LucideIcon::Paperclip, 13.))
                .child(div().text_xs().child("Add File")),
        );

    let attachments = thread.map(|t| t.attachments.as_slice()).unwrap_or(&[]);

    v_flex()
        .id("chat-project-rail")
        .when(full_width, |d| d.flex_1().min_w_0())
        .when(!full_width, |d| d.w(px(264.)).flex_shrink_0().border_l_1())
        .h_full()
        .p_3()
        .gap_2()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1()
                .child(section_heading_xs("Project"))
                .child(close_btn),
        )
        .child(
            wrap_bar()
                .id("chat-project-rail-actions")
                .gap_1()
                .child(connect_btn)
                .child(add_file_btn),
        )
        .when_some(active_patch, |el, patch| {
            el.child(render_diff_review_jump_card(patch, full_width, &ctx, cx))
        })
        .when(!attachments.is_empty(), |el| {
            el.child(
                inset_box(cx)
                    .child(section_heading_xs(format!(
                        "Attached ({})",
                        attachments.len()
                    )))
                    .children(attachments.iter().take(6).map(|att| {
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .truncate()
                                    .child(end_truncate(&att.filename, 22)),
                            )
                            .child(muted_xs(format_bytes(att.byte_len), cx).flex_shrink_0())
                    })),
            )
        })
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1()
                .child(section_heading_xs("Project Files"))
                .when_some(active_grant, |hdr, g| {
                    let gid = g.id.clone();
                    hdr.child(
                        ctx.act(
                            "chat-project-rail-revoke",
                            "Disconnect",
                            Btn::Ghost,
                            move |ctx, _, cx| {
                                let _ = ctx.service.workspace_revoke_grant(&gid);
                                ctx.notify(cx);
                            },
                        )
                        .tooltip("Revoke folder access immediately"),
                    )
                }),
        )
        .child(
            v_flex()
                .id("chat-project-rail-files-scroll")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .gap_1()
                .overflow_y_scroll()
                .map(|list| {
                    let Some(g) = active_grant else {
                        return list.child(
                            inset_box(cx)
                                .id("chat-project-rail-empty")
                                .p_3()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child("Nothing here yet."),
                                )
                                .child(muted_xs(
                                    "Connect a folder to browse files read-only and review staged \
                                     diffs before anything touches disk.",
                                    cx,
                                ))
                                .child(ctx.btn(
                                    "chat-project-rail-empty-connect",
                                    "Connect Folder",
                                    Btn::Primary,
                                    locked || in_break,
                                    connect_project_folder,
                                )),
                        );
                    };
                    let root_path = g.root_path.clone();
                    list.child(
                        inset_box(cx)
                            .p_1p5()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(end_truncate(&g.name, 26)),
                            )
                            .child(muted_xs(
                                middle_truncate(&g.root_path.display().to_string(), 30),
                                cx,
                            ))
                            .child(muted_xs(
                                "Read-only browse · Secrets hidden · Edits require approval",
                                cx,
                            )),
                    )
                    .when_some(scan_error, |el, err| el.child(muted_xs(err, cx)))
                    .when(scanning && entries.is_empty(), |el| {
                        el.child(muted_xs("Scanning project files…", cx))
                    })
                    .when(!scanning && entries.is_empty(), |el| {
                        el.child(muted_xs(
                            "Folder is empty (or contains only excluded files).",
                            cx,
                        ))
                    })
                    .children(entries.iter().enumerate().map(|(ix, entry)| {
                        let indent = px((entry.depth as f32) * 10.0);
                        let icon = if entry.is_dir {
                            LucideIcon::Folder
                        } else {
                            LucideIcon::FileLock
                        };
                        let attach_row_btn = (!entry.is_dir && !files_disabled).then(|| {
                            let full = root_path.join(&entry.rel_path);
                            let fname = entry.name.clone();
                            let target = file_target.clone();
                            let ctx_f = ctx.clone();
                            Button::new(("chat-project-rail-attach-row", ix))
                                .xsmall()
                                .ghost()
                                .label("+")
                                .accessibility_label(format!("Attach {}", entry.name))
                                .tooltip("Attach a read-only copy of this file to chat")
                                .on_click(move |_, w, cx| {
                                    if let Some((scope, rev)) = target.clone() {
                                        attach_project_file_by_path(
                                            &ctx_f,
                                            scope,
                                            rev,
                                            full.clone(),
                                            fname.clone(),
                                            w,
                                            cx,
                                        );
                                    }
                                })
                        });
                        h_flex()
                            .id(("chat-project-rail-entry", ix))
                            .w_full()
                            .min_w_0()
                            .pl(indent)
                            .pr_1()
                            .py_0p5()
                            .gap_1()
                            .items_center()
                            .justify_between()
                            .rounded_sm()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        lucide_icon(icon, 12.)
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .when(entry.is_dir, |d| d.font_medium())
                                            .truncate()
                                            .child(end_truncate(&entry.name, 24)),
                                    ),
                            )
                            .when(entry.is_dir, |row| row.child(muted_xs("/", cx)))
                            .when(!entry.is_dir && attach_row_btn.is_none(), |row| {
                                row.child(muted_xs(format_bytes(entry.byte_len), cx))
                            })
                            .children(attach_row_btn)
                    }))
                    .when(truncated, |el| {
                        el.child(muted_xs(
                            format!("Showing first {MAX_RAIL_ENTRIES} entries (bounded view)."),
                            cx,
                        ))
                    })
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_RAIL_DEPTH, MAX_RAIL_ENTRIES, scan_project_files_bounded, should_auto_show_project_rail,
    };
    use std::fs;

    #[test]
    fn narrow_collapse_threshold_matches_900px_and_compact_modes() {
        assert!(!should_auto_show_project_rail(320.0, false, true));
        assert!(!should_auto_show_project_rail(899.0, false, false));
        assert!(!should_auto_show_project_rail(1200.0, true, false));
        assert!(should_auto_show_project_rail(900.0, false, false));
        assert!(should_auto_show_project_rail(1280.0, false, false));
    }

    #[test]
    fn bounded_project_file_scan_excludes_secrets_symlinks_and_caps_count() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("src/nested/deep/too_deep")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("README.md"), "hello").unwrap();
        fs::write(root.join(".env.local"), "SECRET=1").unwrap();
        fs::write(root.join("server.pem"), "KEY").unwrap();
        fs::write(root.join("id_ed25519"), "SSH").unwrap();
        fs::write(root.join(".git/HEAD"), "ref").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src/nested/lib.rs"), "pub fn ok() {}").unwrap();
        fs::write(root.join("src/nested/deep/too_deep/hidden.rs"), "x").unwrap();

        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(root.join("README.md"), root.join("link.md"));

        let excluded: Vec<String> = [".env*", "*.pem", "*.key", "id_rsa", "id_ed25519", ".git"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let res = scan_project_files_bounded(root, &excluded, MAX_RAIL_ENTRIES, MAX_RAIL_DEPTH);
        assert!(res.error.is_none());
        assert!(!res.truncated);
        let paths: Vec<&str> = res.entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert!(paths.contains(&"README.md"));
        assert!(paths.contains(&"src"));
        assert!(paths.contains(&"src/main.rs"));
        assert!(paths.contains(&"src/nested"));
        assert!(paths.contains(&"src/nested/lib.rs"));
        assert!(!paths.iter().any(|p| p.contains(".env")));
        assert!(!paths.iter().any(|p| p.contains(".pem")));
        assert!(!paths.iter().any(|p| p.contains("id_ed25519")));
        assert!(!paths.iter().any(|p| p.contains(".git")));
        assert!(!paths.iter().any(|p| p.contains("node_modules")));
        assert!(!paths.iter().any(|p| p.contains("link.md")));
        assert!(!paths.iter().any(|p| p.contains("hidden.rs")));

        // Verify strict entry count cap sets `truncated = true`.
        let capped = scan_project_files_bounded(root, &excluded, 2, MAX_RAIL_DEPTH);
        assert_eq!(capped.entries.len(), 2);
        assert!(capped.truncated);
    }
}
