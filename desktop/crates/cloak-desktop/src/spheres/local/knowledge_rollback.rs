//! Saved Projects / Active Project management and Knowledge Snapshot rollback UI (#4).

use cloak_core::projects::ProjectRoutePreference;
use cloak_ui_kit::{
    Btn, EmptyState, Format as Fmt, PrivacyBadgeTone as Badge, Row, StatusPill, UiSurface as Ui,
};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

use crate::spheres::local::registry::RowActions;
use crate::spheres::local::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;

fn format_project_summary(
    route: ProjectRoutePreference,
    folder_count: usize,
    notes: &str,
) -> String {
    let mut parts = Vec::new();
    if route != ProjectRoutePreference::KeepCurrent {
        parts.push(format!("{route:?}"));
    }
    if folder_count > 0 {
        parts.push(Fmt::plural(folder_count, "folder", "folders"));
    }
    let trimmed = notes.trim();
    if !trimmed.is_empty() {
        parts.push(Fmt::end_truncate(trimmed, 64));
    }
    if parts.is_empty() {
        "Local workspace profile".into()
    } else {
        parts.join(" · ")
    }
}

impl WorkspaceWindow {
    pub(super) fn render_saved_projects_section(
        &self,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let snap = self.service.saved_projects_snapshot();
        let active_name = snap
            .active_project()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "None (Personal workspace)".into());
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (name_inp, notes_inp) = (
            ui.project_name_input.clone(),
            ui.project_notes_input.clone(),
        );

        let mut section = Ui::col()
            .gap_2()
            .child(Ui::section_header(
                format!(
                    "Saved Projects ({})",
                    Fmt::plural(snap.projects.len(), "project", "projects")
                ),
                Some(
                    "Choose an active project for your workspace. Knowledge Snapshots capture and \
                     restore both saved projects and the active project."
                        .into(),
                ),
                cx,
            ))
            .child(
                Ui::row_wrap()
                    .child(StatusPill::privacy(
                        format!("Active project: {}", Fmt::end_truncate(&active_name, 40)),
                        if snap.active_project_id.is_some() {
                            Badge::LocalOnly
                        } else {
                            Badge::Neutral
                        },
                        cx,
                    ))
                    .when(snap.active_project_id.is_some(), |el| {
                        el.child(Btn::v_win(
                            "project-clear-active",
                            "Use Personal Workspace",
                            Btn::Ghost,
                            blocked,
                            |this, _, cx| this.apply_set_active_project(None, cx),
                            cx,
                        ))
                    }),
            );

        if snap.projects.is_empty() {
            section = section.child(
                EmptyState::new(
                    "saved-projects-empty",
                    "No saved projects yet",
                    "Create a project below to organize notes and track an active project in snapshots.",
                )
                .render(cx),
            );
        } else {
            let mut list = Ui::group_box("saved-projects-list", cx);
            for project in &snap.projects {
                let pid = project.id;
                let is_active = snap.active_project_id == Some(pid);
                let title = if is_active {
                    format!("{} · Active", Fmt::end_truncate(&project.name, 48))
                } else {
                    Fmt::end_truncate(&project.name, 52)
                };
                let sub = format_project_summary(
                    project.route,
                    project.approved_folders.len(),
                    &project.local_notes,
                );
                let primary_btn = if is_active {
                    Btn::v_win(
                        format!("project-deactivate-{pid}"),
                        "Deactivate",
                        Btn::Ghost,
                        blocked,
                        |this, _, cx| this.apply_set_active_project(None, cx),
                        cx,
                    )
                } else {
                    Btn::v_win(
                        format!("project-activate-{pid}"),
                        "Set Active",
                        Btn::Primary,
                        blocked,
                        move |this, _, cx| this.apply_set_active_project(Some(pid), cx),
                        cx,
                    )
                };
                let delete_btn = Btn::v_win(
                    format!("project-delete-{pid}"),
                    "Delete",
                    Btn::Danger,
                    blocked,
                    move |this, _, cx| this.apply_delete_project(pid, cx),
                    cx,
                );
                list = list.child(Row::sub(title, sub, Btn::pair(primary_btn, delete_btn), cx));
            }
            section = section.child(list);
        }

        if let (Some(n_inp), Some(d_inp)) = (name_inp, notes_inp) {
            let (n1, d1) = (n_inp.clone(), d_inp.clone());
            let (n2, d2) = (n_inp.clone(), d_inp.clone());
            let create_card = Ui::titled_card(
                "create-project-card",
                "Create Project",
                Some(
                    "Saved locally in config.json and included in Knowledge Snapshots and backups."
                        .into(),
                ),
                None,
                cx,
            )
            .child(Input::new(&n_inp).id("project-name-input").w_full())
            .child(Input::new(&d_inp).id("project-notes-input").w_full())
            .child(Btn::pair(
                Btn::v_win(
                    "project-create-active-btn",
                    "Create & Set Active",
                    Btn::Primary,
                    blocked,
                    move |this, w, cx| this.apply_create_project(&n1, &d1, true, w, cx),
                    cx,
                ),
                Btn::v_win(
                    "project-create-btn",
                    "Create Project",
                    Btn::Ghost,
                    blocked,
                    move |this, w, cx| this.apply_create_project(&n2, &d2, false, w, cx),
                    cx,
                ),
            ));
            section = section.child(create_card);
        }

        section
    }

    fn apply_create_project(
        &mut self,
        name_inp: &Entity<InputState>,
        notes_inp: &Entity<InputState>,
        set_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        let name = name_inp.read(cx).value().to_string();
        let notes = notes_inp.read(cx).value().to_string();
        match self
            .service
            .create_project_profile(&name, &notes, set_active)
        {
            Ok(snap) => {
                name_inp.update(cx, |i, cx| i.set_value("", window, cx));
                notes_inp.update(cx, |i, cx| i.set_value("", window, cx));
                let active_note = if set_active { " and set as active" } else { "" };
                self.set_local_status_notice(
                    format!(
                        "Created project '{}'{} ({} saved).",
                        name.trim(),
                        active_note,
                        snap.projects.len()
                    ),
                    cx,
                );
            }
            Err(err) => self.set_local_status_notice(err, cx),
        }
    }

    fn apply_set_active_project(&mut self, project_id: Option<Uuid>, cx: &mut Context<Self>) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        match self.service.set_active_project_profile(project_id) {
            Ok(snap) => {
                let msg = match snap.active_project() {
                    Some(p) => format!("Active project switched to '{}'.", p.name),
                    None => "Switched to Personal workspace (no active project).".into(),
                };
                self.set_local_status_notice(msg, cx);
            }
            Err(err) => self.set_local_status_notice(err, cx),
        }
    }

    fn apply_delete_project(&mut self, project_id: Uuid, cx: &mut Context<Self>) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        match self.service.delete_project_profile(project_id) {
            Ok(snap) => self.set_local_status_notice(
                format!("Deleted saved project ({} remaining).", snap.projects.len()),
                cx,
            ),
            Err(err) => self.set_local_status_notice(err, cx),
        }
    }

    pub(super) fn capture_knowledge_snapshot_v2(&mut self, cx: &mut Context<Self>) {
        if self.local_action_generation(cx).is_none() {
            return;
        }
        let notice = match self
            .service
            .capture_knowledge_snapshot("Manual local workspace snapshot", false)
        {
            Ok(outcome) => {
                self.sync_snapshots_from_disk(true, cx);
                let sha: String = outcome.meta.sha256.chars().take(16).collect();
                if outcome.deduplicated {
                    format!(
                        "Workspace unchanged since latest snapshot (sha256:{sha} deduplicated)."
                    )
                } else {
                    format!(
                        "Captured Knowledge Snapshot (AI Profile, Memory, Projects & Active \
                         Project · sha256:{sha})."
                    )
                }
            }
            Err(e) => format!("Could not capture Knowledge Snapshot: {e}"),
        };
        self.set_local_status_notice(notice, cx);
    }

    pub(super) fn render_snapshot_restore_controls(
        &self,
        snap_id: String,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> RowActions {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let busy = ui.snapshot_restore_busy;
        if ui.snapshot_restore_confirm_id.as_deref() == Some(snap_id.as_str()) {
            let confirm_id = snap_id.clone();
            return RowActions {
                primary: Some(Btn::v_win(
                    format!("snapshot-confirm-{snap_id}"),
                    if busy {
                        "Restoring…"
                    } else {
                        "Confirm Restore"
                    },
                    Btn::Primary,
                    blocked || busy,
                    move |this, _, cx| {
                        this.confirm_restore_knowledge_snapshot(confirm_id.clone(), cx)
                    },
                    cx,
                )),
                more: Some(div().child(Btn::v_win(
                    format!("snapshot-cancel-{snap_id}"),
                    "Cancel",
                    Btn::Ghost,
                    busy,
                    |this, _, cx| {
                        this.update_local_ui(cx, |s| s.snapshot_restore_confirm_id = None);
                    },
                    cx,
                ))),
            };
        }
        let arm_id = snap_id.clone();
        Btn::v_win(
            format!("snapshot-rollback-{snap_id}"),
            "Restore",
            Btn::Ghost,
            blocked || busy,
            move |this, _, cx| {
                this.update_local_ui(cx, |s| {
                    s.snapshot_restore_confirm_id = Some(arm_id.clone());
                });
            },
            cx,
        )
        .into()
    }

    fn confirm_restore_knowledge_snapshot(&mut self, snap_id: String, cx: &mut Context<Self>) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let Ok(uid) = Uuid::parse_str(&snap_id) else {
            self.set_local_status_notice("Invalid snapshot identifier.".into(), cx);
            return;
        };
        let captured_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, ui_cx| {
            s.snapshot_restore_gen = s.snapshot_restore_gen.saturating_add(1);
            s.snapshot_restore_busy = true;
            ui_cx.notify();
            s.snapshot_restore_gen
        });
        cx.notify();

        let service = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let res = service
                .runtime_bridge()
                .handle()
                .spawn_blocking(move || service.restore_knowledge_snapshot(uid))
                .await
                .map_err(|_| "Snapshot restore was interrupted. Try again.".to_owned())
                .and_then(|r| r);

            let _ = weak.update(cx, |this, cx| {
                let allowed = this.local_unlocked_generation(cx) == Some(expected_svc_gen);
                let win_id = this.window_id.clone();
                if local_ui_entity(&win_id, cx).read(cx).snapshot_restore_gen != captured_gen {
                    return;
                }
                local_ui_entity(&win_id, cx).update(cx, |s, ui_cx| {
                    s.snapshot_restore_busy = false;
                    s.snapshot_restore_confirm_id = None;
                    if allowed {
                        s.memory = None;
                    }
                    ui_cx.notify();
                });
                if !allowed {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(out) => {
                        this.refresh_preferences_store(cx);
                        this.sync_snapshots_from_disk(true, cx);
                        let msg = if out.legacy_preferences_only {
                            format!(
                                "Restored preferences ({} items) from earlier snapshot '{}'. \
                                 Memory and projects were untouched; safety checkpoint saved.",
                                out.restored_profile_items, out.restored_label
                            )
                        } else {
                            let active = out
                                .active_project_name
                                .as_deref()
                                .unwrap_or("Personal workspace (none)");
                            format!(
                                "Restored snapshot '{}' (Profile: {} items, Memory restored, \
                                 {} projects, Active project: {}). A safety checkpoint was saved first.",
                                out.restored_label,
                                out.restored_profile_items,
                                out.restored_projects,
                                active
                            )
                        };
                        this.set_local_status_notice(msg, cx);
                    }
                    Err(err) => {
                        this.refresh_preferences_store(cx);
                        this.sync_snapshots_from_disk(true, cx);
                        this.set_local_status_notice(
                            format!("Could not restore Knowledge Snapshot: {err}"),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }
}
