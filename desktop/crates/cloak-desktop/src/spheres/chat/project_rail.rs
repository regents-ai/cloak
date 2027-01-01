//! Collapsible Right-Side Chat Project Rail (`Connect Folder`, `Add File`, read-only bounded
//! `Project Files` tree, and instant jump into Cloak's sandboxed Diff Review card).
//! Auto-collapses below `900px`, runs off-UI-thread with generation tokens, skips symlinks and secrets.

use super::state::{banner, h_between, inset_box, marked_btn, set_pane_open};
use super::{ChatCtx, ChatViewCtx, attach_local_file};
pub(crate) use cloak_desktop_service::domains::host_fs_ops::{
    ProjectRailEntry, scan_project_files_bounded,
};
use cloak_desktop_service::{
    ConversationThread, ProjectGrant, SaveAckScope, StagedFileStatus, StagedPatch,
};
use cloak_ui_kit::{
    BrandMark, Btn, EmptyState, Format, InspectorDrawer, LucideIcon, NavTreeRow, NoticeTone,
    ThemeTokens, UiSurface,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;
use std::sync::Arc;

pub(crate) const PROJECT_RAIL_MIN_WIDTH_PX: f32 = 900.0;
pub(crate) const MAX_RAIL_ENTRIES: usize = 120;
pub(crate) const MAX_RAIL_DEPTH: usize = 3;
const RAIL_VIRTUAL_THRESHOLD: usize = 16;
const RAIL_ROW_HEIGHT_PX: f32 = 28.0;

fn render_rail_entry(
    ix: usize,
    e: &ProjectRailEntry,
    root_path: &Path,
    attach_target: Option<&(SaveAckScope, u64)>,
    ctx: &ChatCtx,
    cx: &App,
) -> Div {
    let att = (!e.is_dir)
        .then_some(attach_target)
        .flatten()
        .cloned()
        .map(|tgt| {
            let full = root_path.join(&e.rel_path);
            let label = format!("Attach {}", e.rel_path);
            let c = ctx.clone();
            Btn::ghost(
                ("chat-project-rail-attach-row", ix),
                "+",
                move |_, w, cx| {
                    c.attach_files(tgt.clone(), vec![full.clone()], None, w, cx);
                },
            )
            .accessibility_label(label.clone())
            .tooltip(label)
        });
    let mut row = NavTreeRow::new(
        ("chat-project-rail-entry", ix),
        Format::middle_truncate(&e.name, 24),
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
}

pub(crate) fn should_auto_show_project_rail(vp_w: f32, compact: bool, narrow_320: bool) -> bool {
    !compact && !narrow_320 && vp_w >= PROJECT_RAIL_MIN_WIDTH_PX
}

pub(crate) fn connect_project_folder(ctx: &ChatCtx, w: &mut Window, cx: &mut App) {
    let opts = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Connect a project folder".into()),
    };
    let Some(scope) = ctx.saved_work.read(cx).current_scope().cloned() else {
        return ctx.toast("Choose a chat first.", cx);
    };
    ctx.prompt_path(opts, w, cx, move |path, c, _, cx| {
        if c.saved_work.read(cx).current_scope() != Some(&scope) {
            return c.toast("Chat changed. Choose the folder again.", cx);
        }
        match c
            .service
            .workspace_grant_folder_path_scoped(&scope, &path.to_string_lossy())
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
    let mut sub = match (pend, app) {
        (0, _) if n(StagedFileStatus::ConflictStale) > 0 => "Files changed · Refresh review".into(),
        (0, _) if p.preferences_revoked() => "Preferences revoked".into(),
        (0, 0) if n(StagedFileStatus::Reverted) > 0 => "Changes undone".into(),
        (0, 0) => "No pending edits".into(),
        (0, _) => format!("{} saved", Format::plural(app, "file", "files")),
        (_, 0) => format!("{} pending", Format::plural(pend, "file", "files")),
        _ => format!("{pend} pending · {app} saved"),
    };
    if !p.undo_records.is_empty() {
        sub.push_str(" · Undo ready");
    }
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
        .border_color(NoticeTone::InfoBlue.subtle_border(cx))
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
    let attach_ctx = ctx.clone();
    let file_target = target.clone();
    let add_file = marked_btn(
        "chat-project-rail-add-file",
        BrandMark::icon(LucideIcon::Paperclip, 13.),
        "Add File",
        false,
        files_dis,
        move |_, w, cx| {
            if let Some((s, r)) = file_target.clone() {
                attach_local_file(&attach_ctx, s, r, w, cx);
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
        });
    let mut hdr = h_between(4.).child(UiSurface::heading_xs("Project Files"));
    if let Some(g) = active_grant {
        let c = ctx.clone();
        let change = marked_btn(
            "chat-project-rail-connect-folder",
            BrandMark::icon(LucideIcon::Folder, 13.),
            "Change Folder",
            false,
            locked || in_break,
            move |_, w, cx| connect_project_folder(&c, w, cx),
        )
        .tooltip("Choose a folder for this project");
        drawer = drawer.sub_bar(
            UiSurface::bar()
                .id("chat-project-rail-actions")
                .gap_1()
                .child(change)
                .child(add_file),
        );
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
    } else {
        hdr = hdr.child(add_file);
    }
    if let Some(p) = patch {
        drawer = drawer.child(diff_jump_card(p, fw, &ctx, cx));
    }
    let atts = thread.map_or(&[][..], |t| t.attachments.as_slice());
    if !atts.is_empty() {
        let rows = atts.iter().take(6).map(|a| {
            kv_line(
                Format::middle_truncate(&a.filename, 22),
                if a.supported {
                    Format::bytes(a.byte_len)
                } else {
                    "Unsupported".into()
                },
                cx,
            )
        });
        drawer = drawer.child(
            inset_box(cx)
                .child(UiSurface::heading_xs(format!("Files ({})", atts.len())))
                .children(rows),
        );
    }
    let mut list = v_flex()
        .id("chat-project-rail-files-scroll")
        .min_w_0()
        .gap_1();
    if let Some(g) = active_grant {
        let ui_read = vc.ui.read(cx);
        let (rail, rail_scroll) = (&ui_read.rail, ui_read.rail_scroll.clone());
        let root_path = g.root_path.clone();
        let attach_target = (!files_dis).then_some(target).flatten();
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
            });
        if rail.entries.len() > RAIL_VIRTUAL_THRESHOLD {
            let entries = Arc::clone(&rail.entries);
            let count = entries.len();
            let ctx_list = ctx.clone();
            let vlist = uniform_list(
                "chat-project-rail-uniform-list",
                count,
                move |range, _, cx| {
                    range
                        .map(|ix| {
                            render_rail_entry(
                                ix,
                                &entries[ix],
                                &root_path,
                                attach_target.as_ref(),
                                &ctx_list,
                                cx,
                            )
                            .h(px(RAIL_ROW_HEIGHT_PX))
                        })
                        .collect()
                },
            )
            .track_scroll(&rail_scroll)
            .size_full();
            let frame_h = (count.min(14) as f32) * RAIL_ROW_HEIGHT_PX + 4.0;
            list = list.child(
                div()
                    .id("chat-project-rail-virtual-frame")
                    .w_full()
                    .min_w_0()
                    .h(px(frame_h))
                    .child(vlist),
            );
        } else {
            let rows = rail.entries.iter().enumerate().map(|(ix, e)| {
                render_rail_entry(ix, e, &root_path, attach_target.as_ref(), &ctx, cx)
            });
            list = list.children(rows);
        }
        list = list.when(rail.truncated, |el| {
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
