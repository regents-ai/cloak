//! Full encrypted `.cloaklibrary` v1/v2 backup export, read-only inspect & selective restore (#3).

use std::path::PathBuf;

use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_desktop_service::{ArchiveRestorePreview, ArchiveRestoreSelection, ProjectGrant};
use cloak_ui_kit::{
    Btn, Format as Fmt, InputCap, NoticeTone as Tone, PostureBanner, PrivacyBadgeTone as Badge,
    Row, StatusPill, UiSurface as Ui,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use crate::spheres::local::registry::LocalPage;
use crate::spheres::local::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;

type ToggleFn = fn(&mut ArchiveRestoreSelection);

fn named_count_summary(count: usize, sg: &str, pl: &str, names: &[String], empty: &str) -> String {
    if names.is_empty() {
        empty.to_owned()
    } else {
        format!(
            "{}: {}",
            Fmt::plural(count, sg, pl),
            Fmt::end_truncate(&names.join(", "), 64)
        )
    }
}

fn category_toggle_row(
    title: &'static str,
    sub: String,
    btn_id: &'static str,
    selected: bool,
    disabled: bool,
    mutate: ToggleFn,
    cx: &Context<WorkspaceWindow>,
) -> AnyElement {
    let btn = Btn::v_win(
        btn_id,
        if selected { "Restore" } else { "Skip" },
        if selected { Btn::Primary } else { Btn::Ghost },
        disabled,
        move |this, _, cx| {
            this.update_local_ui(cx, |s| mutate(&mut s.archive_v2_selection));
        },
        cx,
    );
    Row::sub(title, sub, btn, cx).into_any_element()
}

fn masked_input_with_sub(
    label: &'static str,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> (Entity<InputState>, Subscription) {
    let inp = cx.new(|cx| InputCap::capped_input(window, cx, label, 1024).masked(true));
    let sub = cx.subscribe(&inp, |_, _, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::Change) {
            cx.notify();
        }
    });
    (inp, sub)
}

impl WorkspaceWindow {
    fn ensure_archive_v2_inputs(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Entity<InputState>) {
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let existing = {
            let ui = ui_ent.read(cx);
            ui.archive_v2_pass_input
                .clone()
                .zip(ui.archive_v2_confirm_input.clone())
        };
        if let Some(pair) = existing {
            return pair;
        }
        let (pass, sub_a) = masked_input_with_sub("Enter passphrase", window, cx);
        let (confirm, sub_b) = masked_input_with_sub("Re-enter for export", window, cx);
        ui_ent.update(cx, |s, _| {
            s.archive_v2_pass_input = Some(pass.clone());
            s.archive_v2_confirm_input = Some(confirm.clone());
            s._archive_v2_input_subs = vec![sub_a, sub_b];
        });
        (pass, confirm)
    }

    pub(super) fn stage_v2_archive_restore_from_library(
        &mut self,
        preview: ArchiveRestorePreview,
        pass: SecretBuf,
        parent_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let mut selection = ArchiveRestoreSelection::from_preview(&preview);
        selection.collection_parent_dir = parent_dir;
        let name = preview
            .archive_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive.cloaklibrary")
            .to_owned();
        self.update_local_ui(cx, |s| {
            s.archive_v2_gen = s.archive_v2_gen.saturating_add(1);
            s.archive_v2_busy = false;
            s.archive_v2_preview = Some(preview);
            s.archive_v2_selection = selection;
            s.archive_v2_verified_pass = Some(pass);
            s.archive_v2_error = None;
            s.archive_v2_notice = Some(format!(
                "Inspected full backup '{name}'. Choose which categories to restore below."
            ));
            s.archive_v2_restored_folder = None;
        });
        self.navigate_local_page(LocalPage::Archive, cx);
    }

    pub(super) fn render_full_archive_section(
        &self,
        blocked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (pass_inp, confirm_inp) = self.ensure_archive_v2_inputs(window, cx);
        let pass_val = pass_inp.read(cx).value().to_string();
        let confirm_val = confirm_inp.read(cx).value().to_string();
        let export_ready = pass_val.chars().count() >= 12 && pass_val == confirm_val;
        let inspect_ready = !pass_val.is_empty();

        let grants: Vec<ProjectGrant> = self.active_project_grants();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let busy = ui.archive_v2_busy;
        let include_folder = ui.archive_v2_include_folder && !grants.is_empty();
        let selected_folder = ui
            .archive_v2_selected_folder
            .clone()
            .filter(|p| grants.iter().any(|g| g.root_path == *p))
            .or_else(|| grants.first().map(|g| g.root_path.clone()));
        let (preview, selection, notice, error, restored_folder) = (
            ui.archive_v2_preview.clone(),
            ui.archive_v2_selection.clone(),
            ui.archive_v2_notice.clone(),
            ui.archive_v2_error.clone(),
            ui.archive_v2_restored_folder.clone(),
        );

        let pass_hint = if pass_val.is_empty() {
            "Exports require at least 12 matching characters. Leave confirmation blank to inspect or restore."
        } else if pass_val.chars().count() < 12 {
            "Ready to inspect or restore. Use at least 12 characters to export."
        } else if confirm_val.is_empty() || confirm_val != pass_val {
            "Ready to inspect or restore. Enter the same passphrase in both fields to export."
        } else {
            "Passphrase ready for AES-256-GCM export or restore."
        };

        let export_folder = if include_folder {
            selected_folder.clone()
        } else {
            None
        };
        let badge = StatusPill::privacy(".cloaklibrary v1/v2", Badge::LocalOnly, cx);
        let mut card = Ui::titled_card(
            "archive-v2-card",
            "Full Encrypted Backup & Restore (.cloaklibrary)",
            Some(
                "Bundles AI Profile, Private Inbox, Memory (USER.md & MEMORY.md), saved Projects, \
                 Recipes, and an optional approved folder. Chat history is imported separately below."
                    .into(),
            ),
            Some(badge.into_any_element()),
            cx,
        )
        .child(
            Ui::col()
                .gap_1()
                .child(Ui::heading_xs("Passphrase"))
                .child(
                    Input::new(&pass_inp)
                        .id("archive-v2-passphrase")
                        .aria_label("Passphrase")
                        .w_full(),
                ),
        )
        .child(
            Ui::col()
                .gap_1()
                .child(Ui::heading_xs("Confirm passphrase"))
                .child(
                    Input::new(&confirm_inp)
                        .id("archive-v2-confirm")
                        .aria_label("Confirm passphrase")
                        .w_full(),
                ),
        )
        .child(Ui::quiet(pass_hint, cx));

        if !grants.is_empty() {
            let folder_sub = if include_folder {
                selected_folder
                    .as_ref()
                    .map(|p| Fmt::middle_truncate(&p.display().to_string(), 58))
                    .unwrap_or_else(|| "Select a folder below".into())
            } else {
                "Optional: bundle indexed files alongside your workspace data.".into()
            };
            card = card.child(Row::sub(
                "Include an approved folder in export",
                folder_sub,
                Btn::v_win(
                    "archive-v2-toggle-folder",
                    if include_folder {
                        "Included"
                    } else {
                        "Not included"
                    },
                    if include_folder {
                        Btn::Primary
                    } else {
                        Btn::Ghost
                    },
                    blocked || busy,
                    move |this, _, cx| {
                        this.update_local_ui(cx, |s| s.archive_v2_include_folder = !include_folder);
                    },
                    cx,
                ),
                cx,
            ));
            if include_folder && grants.len() > 1 {
                let mut row = Ui::row_wrap();
                for g in &grants {
                    let path = g.root_path.clone();
                    let chosen = selected_folder.as_ref() == Some(&path);
                    row = row.child(Btn::v_win(
                        format!("archive-v2-folder-{}", g.id),
                        Fmt::end_truncate(&g.name, 28),
                        if chosen { Btn::Primary } else { Btn::Ghost },
                        blocked || busy,
                        move |this, _, cx| {
                            this.update_local_ui(cx, |s| {
                                s.archive_v2_selected_folder = Some(path.clone());
                            });
                        },
                        cx,
                    ));
                }
                card = card.child(row);
            }
        }

        let export_lbl = if busy {
            "Working…"
        } else {
            "Export Full Backup…"
        };
        let inspect_lbl = if busy {
            "Working…"
        } else {
            "Inspect & Restore Backup…"
        };
        card = card.child(
            Ui::row_wrap()
                .child(Btn::v_win(
                    "archive-v2-export-full",
                    export_lbl,
                    Btn::Primary,
                    blocked || busy || !export_ready,
                    move |this, w, cx| this.trigger_archive_v2_export(export_folder.clone(), w, cx),
                    cx,
                ))
                .child(Btn::v_win(
                    "archive-v2-inspect-restore",
                    inspect_lbl,
                    Btn::Ghost,
                    blocked || busy || !inspect_ready,
                    |this, w, cx| this.trigger_archive_v2_inspect(w, cx),
                    cx,
                ))
                .child(Btn::v_win(
                    "archive-v2-folder-only-link",
                    "Folder-only Backup",
                    Btn::Ghost,
                    blocked,
                    |this, _, cx| this.navigate_local_page(LocalPage::Library, cx),
                    cx,
                )),
        );

        let mut container = Ui::col().gap_2().child(card);
        if let Some(err) = error {
            container = container.child(
                PostureBanner::new(Tone::ErrorRed, "Backup / Restore Error")
                    .maybe_body(Some(err.into()))
                    .render(cx),
            );
        }
        if let Some(msg) = notice {
            let mut banner =
                PostureBanner::new(Tone::Neutral, "Encrypted Backup").maybe_body(Some(msg.into()));
            if let Some(folder) = restored_folder {
                banner = banner.action(Btn::v_win_act(
                    "archive-v2-open-restored-folder",
                    "Show Restored Folder",
                    Btn::Ghost,
                    move |_, _, cx| cx.open_with_system(&folder),
                    cx,
                ));
            }
            container = container.child(banner.render(cx));
        }
        if let Some(prev) = preview {
            container = container.child(self.render_archive_restore_review(
                &prev,
                &selection,
                blocked || busy,
                cx,
            ));
        }
        container
    }

    fn render_archive_restore_review(
        &self,
        preview: &ArchiveRestorePreview,
        sel: &ArchiveRestoreSelection,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let file_name = preview
            .archive_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archive.cloaklibrary");
        let version_label = if preview.version == 2 {
            "v2 Full Backup"
        } else {
            "v1 Folder Archive"
        };
        let exported = preview
            .exported_at
            .as_deref()
            .map(|d| format!(" · exported {d}"))
            .unwrap_or_default();
        let sha_short: String = preview.archive_sha256.chars().take(12).collect();

        let mut card = Ui::titled_card(
            "archive-v2-restore-review",
            format!("Restore Preview · {file_name}"),
            Some(
                format!(
                    "{version_label}{exported} · sha256:{sha_short}. Restoring automatically \
                     saves a Knowledge Snapshot checkpoint first."
                )
                .into(),
            ),
            None,
            cx,
        );

        if preview.has_intelligence {
            let mem_sub = if preview.has_memory() {
                format!(
                    "USER.md ({} chars) · MEMORY.md ({} chars)",
                    preview.user_memory_chars, preview.notes_memory_chars
                )
            } else if sel.restore_memory {
                "Empty in backup (restoring will clear current local memory)".into()
            } else {
                "Empty in this backup".into()
            };
            let proj_sub = if preview.project_names.is_empty() {
                if sel.restore_projects {
                    "No saved projects (restoring will clear current projects)".into()
                } else {
                    "No saved projects in this backup".into()
                }
            } else {
                let active_note = preview
                    .active_project_name
                    .as_deref()
                    .map(|a| format!(" · active: {}", Fmt::end_truncate(a, 24)))
                    .unwrap_or_default();
                format!(
                    "{}{active_note}: {}",
                    Fmt::plural(preview.project_count, "project", "projects"),
                    Fmt::end_truncate(&preview.project_names.join(", "), 52)
                )
            };
            let rec_sub = named_count_summary(
                preview.recipe_count,
                "recipe",
                "recipes",
                &preview.recipe_titles,
                if sel.restore_recipes {
                    "No custom recipes (restoring will clear custom recipes)"
                } else {
                    "No custom recipes (built-in Renewal Review stays available)"
                },
            );
            let dismissed_note = if preview.profile_dismissed_count > 0 {
                format!(" · {} dismissed", preview.profile_dismissed_count)
            } else {
                String::new()
            };
            let mut rows: Vec<(&'static str, String, &'static str, bool, ToggleFn)> = vec![(
                "AI Profile",
                format!(
                    "{} approved · {} pending · {} disabled{dismissed_note}",
                    preview.profile_approved_count,
                    preview.profile_pending_count,
                    preview.profile_disabled_count
                ),
                "archive-sel-profile",
                sel.restore_profile,
                |s| s.restore_profile = !s.restore_profile,
            )];
            if preview.has_inbox {
                rows.push((
                    "Private Inbox",
                    Fmt::plural(preview.inbox_count, "saved note", "saved notes"),
                    "archive-sel-inbox",
                    sel.restore_inbox,
                    |s| s.restore_inbox = !s.restore_inbox,
                ));
            }
            rows.extend([
                (
                    "Local Memory",
                    mem_sub,
                    "archive-sel-memory",
                    sel.restore_memory,
                    (|s| s.restore_memory = !s.restore_memory) as ToggleFn,
                ),
                (
                    "Saved Projects",
                    proj_sub,
                    "archive-sel-projects",
                    sel.restore_projects,
                    |s| s.restore_projects = !s.restore_projects,
                ),
                (
                    "Document Recipes",
                    rec_sub,
                    "archive-sel-recipes",
                    sel.restore_recipes,
                    |s| s.restore_recipes = !s.restore_recipes,
                ),
            ]);
            for (title, sub, id, on, toggle) in rows {
                card = card.child(category_toggle_row(
                    title, sub, id, on, disabled, toggle, cx,
                ));
            }
        }

        if preview.has_collection {
            card = card.child(category_toggle_row(
                "Document Collection",
                format!(
                    "{} ({}) — extracted into a new folder without overwriting existing files",
                    Fmt::plural(preview.collection_file_count, "file", "files"),
                    Fmt::bytes(preview.collection_bytes as u64)
                ),
                "archive-sel-collection",
                sel.restore_collection,
                disabled,
                |s| s.restore_collection = !s.restore_collection,
                cx,
            ));
            if sel.restore_collection {
                let dest_sub = sel
                    .collection_parent_dir
                    .as_ref()
                    .map(|p| Fmt::middle_truncate(&p.display().to_string(), 64))
                    .unwrap_or_else(|| "Choose a parent folder before restoring documents.".into());
                card = card.child(Row::sub(
                    "Document Destination",
                    dest_sub,
                    Btn::v_win(
                        "archive-pick-collection-dest",
                        "Choose Folder…",
                        Btn::Ghost,
                        disabled,
                        |this, w, cx| this.pick_archive_collection_dest(w, cx),
                        cx,
                    ),
                    cx,
                ));
            }
        }

        let needs_dest = sel.restore_collection && sel.collection_parent_dir.is_none();
        let can_apply = !disabled && sel.any_selected() && !needs_dest;
        if needs_dest {
            card = card.child(Ui::quiet(
                "Choose a destination folder above (or skip Document Collection) to restore.",
                cx,
            ));
        } else if !sel.any_selected() {
            card = card.child(Ui::quiet(
                "Select at least one category above to restore.",
                cx,
            ));
        }

        card.child(Btn::pair(
            Btn::v_win(
                "archive-v2-apply-restore",
                "Restore Selected",
                Btn::Primary,
                !can_apply,
                |this, w, cx| this.trigger_archive_v2_restore(w, cx),
                cx,
            ),
            Btn::v_win(
                "archive-v2-cancel-restore",
                "Cancel",
                Btn::Ghost,
                disabled,
                |this, w, cx| this.cancel_archive_v2_preview(w, cx),
                cx,
            ),
        ))
    }
}
