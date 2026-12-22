//! Collapsible Right-Side Chat Project Rail (`Connect Folder`, `Add File`, read-only bounded
//! `Project Files` tree, and instant jump into Cloak's sandboxed Diff Review card).
//! Auto-collapses below `900px`, runs off-UI-thread with generation tokens, skips symlinks and secrets.

use super::attach_local_file;
use super::state::{ChatCtx, ChatViewCtx, banner, h_between, inset_box, marked_btn, set_pane_open};
use cloak_desktop_service::{ConversationThread, ProjectGrant, StagedFileStatus, StagedPatch};
use cloak_ui_kit::{
    BrandMark, Btn, EmptyState, Format, InspectorDrawer, LucideIcon, NavTreeRow, NoticeTone,
    ThemeTokens, UiSurface,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::fs;
use std::path::Path;

pub(crate) const PROJECT_RAIL_MIN_WIDTH_PX: f32 = 900.0;
pub(crate) const MAX_RAIL_ENTRIES: usize = 120;
pub(crate) const MAX_RAIL_DEPTH: usize = 3;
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

pub(crate) fn should_auto_show_project_rail(vp_w: f32, compact: bool, narrow_320: bool) -> bool {
    !compact && !narrow_320 && vp_w >= PROJECT_RAIL_MIN_WIDTH_PX
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectRailEntry {
    pub rel_path: String,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub byte_len: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProjectRailScanResult {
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
pub(crate) fn scan_project_files_bounded(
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
    walk_dir(root, root, 0, (max_d, max_n.max(1)), excl, &mut out);
    out
}

fn walk_dir(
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
            walk_dir(root, &path, depth + 1, (max_d, max_n), excl, out);
            if out.truncated {
                return;
            }
        }
    }
}

pub(crate) fn connect_project_folder(ctx: &ChatCtx, w: &mut Window, cx: &mut App) {
    let opts = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Connect a project folder".into()),
    };
    ctx.prompt_path(opts, w, cx, |path, c, _, cx| {
        match c
            .service
            .workspace_grant_folder_path(&path.to_string_lossy())
        {
            Ok(_) => {
                c.ui.update(cx, |u, _| u.s.folder_picker_open = false);
                c.toast("Connected project folder with secret files excluded.", cx);
            }
            Err(e) => c.toast(format!("Folder access refused: {e}"), cx),
        }
    });
}

fn kv_line(left: String, right: String, cx: &App) -> Div {
    h_between(4.)
        .child(div().flex_1().min_w_0().text_xs().truncate().child(left))
        .child(
            UiSurface::quiet(right, cx)
                .flex_shrink_0()
                .font_features(ThemeTokens::tabular_nums()),
        )
}

fn diff_jump_card(p: &StagedPatch, fw: bool, ctx: &ChatCtx, cx: &App) -> Stateful<Div> {
    let n = |st| p.edits.iter().filter(|e| e.status == st).count();
    let pend = n(StagedFileStatus::Pending);
    let app = n(StagedFileStatus::Applied);
    let sub = match (pend > 0, app > 0) {
        (true, true) => format!(
            "{} pending · {app} saved (Undo ready)",
            Format::plural(pend, "file", "files")
        ),
        (true, false) => format!(
            "{} staged · 0 bytes written until you approve",
            Format::plural(pend, "file", "files")
        ),
        (false, _) => format!(
            "{} saved · Undo ready",
            Format::plural(app, "file", "files")
        ),
    };
    let jump = ctx.act(
        "chat-project-rail-jump-review",
        "Inspect Diff & Review",
        Btn::Primary,
        move |c, _, cx| {
            c.ui_set(cx, |u| {
                u.s.show_exact_diff = true;
                if fw {
                    u.project_rail_open = false;
                }
            });
            c.notify(cx);
        },
    );
    let rows = p.edits.iter().take(6).map(|e| {
        kv_line(
            Format::middle_truncate(&e.rel_path, 24),
            e.status.label().into(),
            cx,
        )
    });
    UiSurface::card("chat-project-rail-diff-card", cx)
        .p_2()
        .gap_1p5()
        .bg(ThemeTokens::of(cx).canvas)
        .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
        .child(banner(
            NoticeTone::InfoBlue,
            "Sandboxed Diff Review",
            Some(sub),
            Some(jump.into_any_element()),
            cx,
        ))
        .child(UiSurface::col().gap_0p5().children(rows))
}

pub(crate) fn render_project_rail(
    thread: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    patch: Option<&StagedPatch>,
    fw: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = vc.ctx();
    let par = vc.parent.read(cx);
    let win_id = par.window_id.clone();
    let in_break = par.is_any_break_ui_active(cx);
    let target = thread.and_then(|t| vc.saved_work.read(cx).attachment_target(t, cx));
    let locked = vc.sess.locked;
    let files_dis = locked || in_break || target.is_none();
    let active_grant = grant.filter(|g| !g.revoked);
    let c_ctx = ctx.clone();
    let c1 = ctx.clone();
    let c2 = ctx.clone();
    let t2 = target.clone();
    let connect = marked_btn(
        "chat-project-rail-connect-folder",
        BrandMark::icon(LucideIcon::Folder, 13.),
        Format::pick(active_grant.is_some(), "Change Folder", "Connect Folder"),
        false,
        locked || in_break,
        move |_, w, cx| connect_project_folder(&c1, w, cx),
    )
    .tooltip("Grant explicit read/stage access to a local folder (secrets excluded)");
    let add_file = marked_btn(
        "chat-project-rail-add-file",
        BrandMark::icon(LucideIcon::Paperclip, 13.),
        "Add File",
        false,
        files_dis,
        move |_, w, cx| {
            if let Some((s, r)) = t2.clone() {
                attach_local_file(&c2, s, r, w, cx);
            }
        },
    )
    .tooltip("Attach a read-only file copy to this chat");

    let mut drawer = InspectorDrawer::new("chat-project-rail", "Project")
        .width(264.0)
        .full_width(fw)
        .on_close("chat-project-rail-close", move |_, w, cx| {
            c_ctx.ui_set(cx, |u| u.project_rail_open = false);
            if !fw {
                set_pane_open(&win_id, true, false, w, cx);
            }
            c_ctx.notify(cx);
        })
        .sub_bar(
            UiSurface::bar()
                .id("chat-project-rail-actions")
                .gap_1()
                .child(connect)
                .child(add_file),
        );
    if let Some(p) = patch {
        drawer = drawer.child(diff_jump_card(p, fw, &ctx, cx));
    }
    let atts = thread.map_or(&[][..], |t| t.attachments.as_slice());
    if !atts.is_empty() {
        let rows = atts.iter().take(6).map(|a| {
            kv_line(
                Format::end_truncate(&a.filename, 22),
                Format::bytes(a.byte_len),
                cx,
            )
        });
        drawer = drawer.child(
            inset_box(cx)
                .child(UiSurface::heading_xs(format!("Attached ({})", atts.len())))
                .children(rows),
        );
    }
    let mut hdr = h_between(4.).child(UiSurface::heading_xs("Project Files"));
    if let Some(g) = active_grant {
        let gid = g.id.clone();
        hdr = hdr.child(
            ctx.svc_act(
                "chat-project-rail-revoke",
                "Disconnect",
                Btn::Ghost,
                move |s| s.workspace_revoke_grant(&gid),
            )
            .tooltip("Revoke folder access immediately"),
        );
    }
    let mut list = v_flex()
        .id("chat-project-rail-files-scroll")
        .min_w_0()
        .gap_1();
    if let Some(g) = active_grant {
        let rail = &vc.ui.read(cx).rail;
        let root_path = g.root_path.clone();
        let meta_box = inset_box(cx)
            .p_1p5()
            .gap_0p5()
            .child(UiSurface::heading_xs(Format::end_truncate(&g.name, 26)).truncate())
            .child(UiSurface::quiet(
                Format::middle_truncate(&g.root_path.display().to_string(), 30),
                cx,
            ))
            .child(UiSurface::quiet(
                "Read-only browse · Secrets hidden · Edits require approval",
                cx,
            ));
        let rows = rail.entries.iter().enumerate().map(|(ix, e)| {
            let att = (!e.is_dir && !files_dis).then(|| {
                let full = root_path.join(&e.rel_path);
                let fname = e.name.clone();
                let tgt = target.clone();
                let c = ctx.clone();
                Btn::ghost(
                    ("chat-project-rail-attach-row", ix),
                    "+",
                    move |_, w, cx| {
                        if let Some((s, r)) = tgt.clone() {
                            c.attach_file_path(
                                (s, r),
                                (full.clone(), fname.clone()),
                                Some("Attached read-only file copy to chat."),
                                w,
                                cx,
                            );
                        }
                    },
                )
                .accessibility_label(format!("Attach {}", e.name))
                .tooltip("Attach a read-only copy of this file to chat")
            });
            let mut row = NavTreeRow::new(
                ("chat-project-rail-entry", ix),
                Format::end_truncate(&e.name, 24),
                e.depth,
            )
            .directory(e.is_dir, e.is_dir);
            if e.is_dir {
                row = row.meta("/");
            } else if att.is_none() {
                row = row.meta(Format::bytes(e.byte_len));
            }
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_1()
                .child(div().flex_1().min_w_0().child(row.render(cx)))
                .children(att)
        });
        list = list
            .child(meta_box)
            .when_some(rail.error.as_deref(), |el, e| {
                el.child(UiSurface::quiet(e.to_owned(), cx))
            })
            .when(rail.entries.is_empty(), |el| {
                el.child(UiSurface::quiet(
                    Format::pick(
                        rail.scanning,
                        "Scanning project files…",
                        "Folder is empty (or contains only excluded files).",
                    ),
                    cx,
                ))
            })
            .children(rows)
            .when(rail.truncated, |el| {
                el.child(UiSurface::quiet(
                    format!("Showing first {MAX_RAIL_ENTRIES} entries (bounded view)."),
                    cx,
                ))
            });
    } else {
        let cta = ctx.btn(
            "chat-project-rail-empty-connect",
            "Connect Folder",
            Btn::Primary,
            locked || in_break,
            connect_project_folder,
        );
        let body = concat!(
            "Connect a folder to browse files read-only and review staged diffs ",
            "before anything touches disk."
        );
        list = list.child(
            EmptyState::new("chat-project-rail-empty", "Nothing here yet.", body)
                .action(cta)
                .render(cx)
                .p_3(),
        );
    }
    drawer.child(hdr).child(list).render(cx)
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
