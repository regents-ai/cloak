//! Local inbox capture, review and explicit promotion to Library.

use super::super::library;
use super::*;
use gpui_kit::component::Disableable as _;

impl WorkspaceWindow {
    fn apply_inbox_mutation(&mut self, id_str: &str, op: InboxMutation, cx: &mut Context<Self>) {
        let (Ok(uid), Some(dir)) = (Uuid::parse_str(id_str), self.guard_inbox_mutation_dir(cx))
        else {
            return;
        };
        let mut store = PrivateInboxStore::open(&dir);
        let res = match op {
            InboxMutation::SetStatus(st) => store.set_status(uid, st).map(|_| match st {
                PrivateInboxStatus::Archived => "Archived Private Inbox item.".into(),
                _ => format!("Updated item status to {}.", inbox_status_str(st)),
            }),
            InboxMutation::Delete => store
                .delete(uid)
                .map(|()| "Deleted item from Private Inbox.".into()),
        };
        self.finish_inbox_mutation(res, cx);
    }

    fn finish_inbox_mutation(
        &mut self,
        res: Result<String, impl ToString>,
        cx: &mut Context<Self>,
    ) {
        self.sync_private_inbox_from_disk(res.is_ok(), cx);
        self.set_local_status_notice(res.unwrap_or_else(|e| e.to_string()), cx);
    }

    fn choose_library_grant(&mut self, cx: &mut Context<Self>) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        let Some(scope) = self.saved_work.read(cx).current_scope().cloned() else {
            return self.set_local_status_notice("Choose a local chat first.".into(), cx);
        };
        let picked = library::pick_path(
            cx,
            true,
            "Connect this folder to the current chat and Library",
        );
        cx.spawn(async move |weak, cx| {
            let result = picked.await;
            let _ = weak.update(cx, |this, cx| {
                if this.local_action_generation(cx) != Some(generation) {
                    return;
                }
                if this.saved_work.read(cx).current_scope() != Some(&scope) {
                    return this.set_local_status_notice(
                        "Chat changed. Choose the folder again.".into(),
                        cx,
                    );
                }
                let path = match result {
                    Ok(Some(p)) => p,
                    Ok(None) => return,
                    Err(e) => return this.set_local_status_notice(e.to_string(), cx),
                };
                match this
                    .service
                    .workspace_grant_folder_path_scoped(&scope, &path.to_string_lossy())
                {
                    Ok(_) => this.trigger_manual_rag_rescan(cx),
                    Err(e) => this.set_local_status_notice(e.to_string(), cx),
                }
            });
        })
        .detach();
    }

    fn promote_inbox_item(
        &mut self,
        id: &str,
        grant: cloak_desktop_service::ProjectGrant,
        cx: &mut Context<Self>,
    ) {
        let (Ok(id), Some(generation)) = (Uuid::parse_str(id), self.local_action_generation(cx))
        else {
            return;
        };
        let service = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(
                    async move { service.save_inbox_to_library(generation, id, &grant) },
                )
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.local_action_generation(cx) == Some(generation) {
                    if result.is_ok() {
                        this.trigger_manual_rag_rescan(cx);
                    }
                    this.finish_inbox_mutation(result.map(|p| format!("Saved {p}")), cx);
                }
            });
        })
        .detach();
    }

    fn suggest_inbox_item(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        let cat = cloak_core::AiProfileCategory::WhatIveLearned;
        match self
            .service
            .suggest_local_preferences(generation, "Private Inbox", vec![(cat, text)])
        {
            Ok(_) => {
                self.refresh_preferences_store(cx);
                self.navigate_local_page(LocalPage::AiProfile, cx);
            }
            Err(e) => self.set_local_status_notice(e.to_string(), cx),
        }
    }

    pub(crate) fn import_profile_messages(
        &mut self,
        dropped: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        if local_ui_entity(&self.window_id, cx)
            .read(cx)
            .profile_importing
            == Some(generation)
        {
            return;
        }
        let task = match dropped {
            Some(path) => Task::ready(Ok(Some(path))),
            None => library::pick_path(cx, false, "Choose ZIP or conversations.json"),
        };
        let svc = self.service.clone();
        self.update_local_ui(cx, |s| s.profile_importing = Some(generation));
        cx.spawn(async move |weak, cx| {
            let result = match task.await {
                Ok(Some(path)) => {
                    let live = weak
                        .update(cx, |this, cx| this.local_action_generation(cx))
                        .ok()
                        .flatten();
                    if live != Some(generation) {
                        return;
                    }
                    Some(
                        cx.background_spawn(async move {
                            svc.review_conversation_export(generation, &path)
                                .unwrap_or_else(|e| e)
                        })
                        .await,
                    )
                }
                Ok(None) => None,
                Err(_) => Some("Couldn’t open the file picker.".into()),
            };
            let _ = weak.update(cx, |this, cx| {
                if this.local_action_generation(cx) != Some(generation) {
                    return;
                }
                this.update_local_ui(cx, |s| s.profile_importing = None);
                if let Some(message) = result {
                    this.refresh_preferences_store(cx);
                    this.set_pref_notice(message, cx);
                }
            });
        })
        .detach();
    }

    fn capture_inbox_file(&mut self, dropped: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        let Some(dir) = self.guard_inbox_mutation_dir(cx) else {
            return;
        };
        if local_ui_entity(&self.window_id, cx)
            .read(cx)
            .inbox_importing
            == Some(generation)
        {
            return;
        }
        let task = match dropped {
            Some(path) => Task::ready(Ok(Some(path))),
            None => library::pick_path(cx, false, "Add to Inbox"),
        };
        self.update_local_ui(cx, |s| s.inbox_importing = Some(generation));
        cx.spawn(async move |weak, cx| {
            let result = match task.await {
                Ok(Some(path)) => {
                    let live = weak
                        .update(cx, |this, cx| this.local_action_generation(cx))
                        .ok()
                        .flatten();
                    if live != Some(generation) {
                        return;
                    }
                    cx.background_spawn(async move {
                        cloak_desktop_service::prepare_attachment_from_path(
                            &path,
                            &dir,
                            &Default::default(),
                        )
                    })
                    .await
                    .map(Some)
                }
                Ok(None) => Ok(None),
                Err(_) => Err("Couldn’t open the file picker.".into()),
            };
            let _ = weak.update(cx, |this, cx| {
                if this.local_action_generation(cx) != Some(generation) {
                    return;
                }
                this.update_local_ui(cx, |s| s.inbox_importing = None);
                let file = match result {
                    Ok(Some(file)) => file,
                    Ok(None) => return,
                    Err(e) => return this.set_local_status_notice(e, cx),
                };
                let Some(text) = file.text_content.filter(|s| !s.trim().is_empty()) else {
                    return this.set_local_status_notice(
                        "No readable text found in that file.".into(),
                        cx,
                    );
                };
                let Some(dir) = this.guard_inbox_mutation_dir(cx) else {
                    return;
                };
                let source = match file.filename.to_ascii_lowercase().rsplit('.').next() {
                    Some("pdf") => PrivateInboxSource::Pdf,
                    Some("wav" | "mp3" | "m4a" | "mp4" | "mov" | "m4v") => {
                        PrivateInboxSource::AudioTranscript
                    }
                    _ if file.media_bytes.is_some() => PrivateInboxSource::ImageOcr,
                    _ => PrivateInboxSource::File,
                };
                let saved = PrivateInboxStore::open(&dir)
                    .add_item(
                        Some(file.filename.clone()),
                        text,
                        source,
                        Some(file.filename),
                    )
                    .map(|item| {
                        this.update_local_ui(cx, |s| {
                            s.inbox_selected_id = Some(item.id.to_string())
                        });
                        file.warning.unwrap_or_else(|| "Saved to Inbox.".into())
                    });
                this.finish_inbox_mutation(saved, cx);
            });
        })
        .detach();
    }

    fn save_private_inbox_note(
        &mut self,
        note_input: &Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = read_input_raw(note_input, cx);
        let Some(data_dir) = self.guard_inbox_mutation_dir(cx) else {
            return;
        };
        if local_ui_entity(&self.window_id, cx)
            .read(cx)
            .inbox_corrupt_notice
            .is_some()
        {
            let msg = "Private Inbox file needs recovery before saving new notes.";
            return self.set_local_status_notice(msg.into(), cx);
        }
        let mut store = PrivateInboxStore::open(&data_dir);
        let res = store
            .add_item(None, body, PrivateInboxSource::Note, None)
            .map(|added| {
                if let Some(inp) = note_input {
                    inp.update(cx, |s, cx| s.set_value("", window, cx));
                }
                format!("Saved '{}' to Private Inbox.", added.title)
            });
        self.finish_inbox_mutation(res, cx);
    }

    pub(crate) fn render_local_inbox_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.sync_private_inbox_from_disk(false, cx);
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let items = inbox_items_for_mode(&ui.inbox_items, self.break_ui_mode(cx));
        let (reading, corrupt, scroll, sel_id, note_inp) = (
            ui.inbox_importing
                .is_some_and(|g| Some(g) == self.local_action_generation(cx)),
            ui.inbox_corrupt_notice.clone(),
            ui.inbox_scroll.clone(),
            ui.inbox_selected_id.clone(),
            ui.inbox_note_input.clone(),
        );
        let sel_entry = sel_id
            .as_deref()
            .and_then(|s| items.iter().find(|i| i.id == s))
            .cloned();
        let locked = self.session.read(cx).locked;
        let ro = locked || self.is_any_break_ui_active(cx);
        let editing = ui.inbox_edit.clone();
        let note_save = note_inp.clone();
        let actions = ActionBar::new("inbox-header-actions")
            .secondary(Btn::symbol(
                "inbox-refresh-btn",
                "Refresh",
                cloak_ui_kit::LucideIcon::RefreshCw,
                cx.listener(|this, _, _, cx| {
                    this.sync_private_inbox_from_disk(true, cx);
                    cx.notify();
                }),
            ))
            .secondary(
                Btn::symbol(
                    "inbox-capture-file",
                    if reading { "Reading…" } else { "Add file" },
                    if reading {
                        cloak_ui_kit::LucideIcon::Loader
                    } else {
                        cloak_ui_kit::LucideIcon::Paperclip
                    },
                    cx.listener(|this, _, _, cx| this.capture_inbox_file(None, cx)),
                )
                .disabled(ro || reading),
            )
            .primary(Btn::v_win_act(
                "inbox-open-ai-profile",
                "AI Profile",
                Btn::Primary,
                |t, _, cx| t.navigate_local_page(LocalPage::AiProfile, cx),
                cx,
            ))
            .render(cx)
            .into_any_element();
        let save_btn = Btn::v_win(
            "inbox-add-note-btn",
            "Save Note",
            Btn::Primary,
            ro,
            move |this, w, cx| this.save_private_inbox_note(&note_save, w, cx),
            cx,
        );
        let list = render_virtual_or_empty(
            items,
            (
                "inbox-empty-state",
                "Private Inbox is clear",
                "Drop a document or a photo here.",
                None,
            ),
            "local-inbox-virtual",
            (if narrow_320 { 172.0 } else { 92.0 }, 360.0),
            &scroll,
            cx,
            move |_, item, _, _, cx| {
                render_inbox_row(item, narrow_320, sel_id.as_deref(), locked, ro, cx)
            },
        );
        page_form(
            "local-inbox-page",
            "Private Inbox",
            "Drop a document or photo to extract text.",
            None,
            Some(actions),
            cx,
        )
        .when_some(corrupt, |f, c| {
            f.banner(
                Tone::ErrorRed,
                "Private Inbox File Protected (Needs Recovery)",
                Some(c.into()),
                cx,
            )
        })
        .standalone(
            Ui::input_bar("inbox-quick-note-input", note_inp.as_ref(), save_btn),
            cx,
        )
        .when_some(sel_entry, |f, e| {
            let grants = self.active_project_grants();
            f.standalone(render_inbox_detail_card(e, editing, grants, ro, cx), cx)
        })
        .standalone(list, cx)
        .finish_scroll(cx)
        .on_drop(
            cx.listener(|this, paths: &ExternalPaths, _, cx| match paths.paths() {
                [path] => this.capture_inbox_file(Some(path.clone()), cx),
                _ => this.set_local_status_notice("Drop one file at a time.".into(), cx),
            }),
        )
    }
}

fn render_inbox_detail_card(
    entry: LocalInboxEntry,
    editing: Option<InboxEdit>,
    grants: Vec<cloak_desktop_service::ProjectGrant>,
    locked: bool,
    cx: WinCx<'_, '_>,
) -> Stateful<Div> {
    let locked = locked || !entry.is_live;
    let mut sub = format!("{} · {}", entry.source_label, entry.created_at);
    if entry.promoted && !entry.promoted_to.is_empty() {
        sub.push_str(&format!(" · Promoted: {}", entry.promoted_to.join(", ")));
    }
    let card = Ui::titled_card(
        "inbox-selected-detail-card",
        format!("{} · {}", entry.title, entry.status),
        Some(sub.into()),
        None,
        cx,
    );
    let id = entry.id.clone();
    let editor = editing.filter(|edit| edit.id == id && !locked);
    if let Some(InboxEdit {
        original, input, ..
    }) = editor
    {
        let field = Textarea::new(&input).aria_label("Note text").w_full();
        let save = Btn::v_win(
            "inbox-detail-save",
            "Save changes",
            Btn::Primary,
            false,
            move |this, _, cx| {
                let Some(dir) = this.guard_inbox_mutation_dir(cx) else {
                    return;
                };
                let Ok(id) = Uuid::parse_str(&id) else { return };
                let draft = input.read(cx);
                if draft.is_composing() {
                    return;
                }
                let result = PrivateInboxStore::open(&dir).edit_body(id, &original, &draft.value());
                if result.is_ok() {
                    this.update_local_ui(cx, |s| s.inbox_edit = None);
                }
                this.finish_inbox_mutation(result.map(|()| "Note saved.".into()), cx);
            },
            cx,
        );
        let cancel = Btn::v_ghost(
            "inbox-detail-cancel",
            "Cancel",
            |this, cx| {
                this.update_local_ui(cx, |s| s.inbox_edit = None);
            },
            cx,
        );
        return card.child(field).child(Btn::pair(cancel, save));
    }
    let original = entry.content.clone();
    let edit = Btn::v_win(
        "inbox-detail-edit",
        "Edit",
        Btn::Ghost,
        locked,
        move |this, window, cx| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .soft_wrap(true)
                    .rows(4)
                    .default_value(original.clone())
            });
            this.update_local_ui(cx, |s| {
                s.inbox_edit = Some(InboxEdit {
                    id: id.clone(),
                    original: original.clone(),
                    input,
                });
            });
        },
        cx,
    );
    let copy = copy_btn(
        "inbox-detail-copy",
        "Copy",
        entry.content.clone(),
        "Copied Private Inbox note to clipboard.",
        locked,
        cx,
    );
    let close = Btn::v_ghost(
        "inbox-detail-close",
        "Close",
        |this, cx| this.update_local_ui(cx, |s| s.inbox_selected_id = None),
        cx,
    );
    let review = entry.content.clone();
    let memory = entry.content.clone();
    let mut actions = Ui::row_wrap()
        .gap_2()
        .child(edit)
        .child(copy)
        .child(Btn::v_win(
            "inbox-profile",
            "Review in AI Profile",
            Btn::Ghost,
            locked,
            move |t, _, cx| {
                t.suggest_inbox_item(review.clone(), cx);
            },
            cx,
        ))
        .child(Btn::v_win(
            "inbox-memory",
            "Review in Memory",
            Btn::Ghost,
            locked,
            move |t, w, cx| {
                t.review_inbox_memory(&memory, w, cx);
            },
            cx,
        ));
    for grant in grants {
        let id = entry.id.clone();
        let label = format!("Save to {}", end(&grant.name, 32));
        actions = actions.child(Btn::v_win(
            format!("inbox-library-{}", grant.id),
            label,
            Btn::Primary,
            locked,
            move |t, _, cx| t.promote_inbox_item(&id, grant.clone(), cx),
            cx,
        ));
    }
    let connect = Btn::v_win(
        "inbox-add-folder",
        "Connect folder to chat…",
        Btn::Ghost,
        locked,
        |t, _, cx| t.choose_library_grant(cx),
        cx,
    );
    card.child(Ui::inset_text(entry.content, false, cx))
        .child(actions.child(connect).child(close))
}

fn render_inbox_row(
    item: &LocalInboxEntry,
    narrow_320: bool,
    selected_id: Option<&str>,
    locked: bool,
    read_only: bool,
    cx: WinRef<'_, '_>,
) -> Stateful<Div> {
    use InboxMutation::{Delete, SetStatus};
    use PrivateInboxStatus::{Archived, Inbox, Triaged};

    let (id, is_open) = (&item.id, selected_id == Some(item.id.as_str()));
    let next_st = if item.status == "Inbox" {
        Triaged
    } else {
        Inbox
    };
    let ops = [
        (
            true,
            "handle",
            Fmt::pick(item.status == "Inbox", "Mark Handled", "Reopen"),
            Btn::Ghost,
            false,
            SetStatus(next_st),
        ),
        (
            item.status != "Archived",
            "archive",
            "Archive",
            Btn::Ghost,
            false,
            SetStatus(Archived),
        ),
        (true, "delete", "Delete", Btn::Danger, false, Delete),
    ];
    let id_open = id.clone();
    let open = Btn::symbol(
        format!("inbox-open-{id}"),
        Fmt::pick(is_open, "Hide", "Open"),
        if is_open {
            cloak_ui_kit::LucideIcon::ChevronDown
        } else {
            cloak_ui_kit::LucideIcon::ChevronRight
        },
        cx.listener(move |this, _, _, cx| {
            this.update_local_ui(cx, |s| toggle_opt(&mut s.inbox_selected_id, &id_open));
        }),
    );
    let actions = Ui::row_wrap()
        .gap_1()
        .w_full()
        .child(copy_btn(
            format!("inbox-copy-{id}"),
            "Copy",
            item.content.clone(),
            "Copied Private Inbox item to clipboard.",
            locked,
            cx,
        ))
        .children(ops.into_iter().filter(|(show, ..)| *show).map(
            |(_, pre, lbl, kind, extra_dis, op)| {
                let row_id = id.clone();
                Btn::v_win(
                    format!("inbox-{pre}-{id}"),
                    lbl,
                    kind,
                    read_only || !item.is_live || extra_dis,
                    move |this, _, cx| this.apply_inbox_mutation(&row_id, op.clone(), cx),
                    cx,
                )
            },
        ));
    let title = collapse_ws(&item.title);
    let full_title = format!("{title} · {}", item.status);
    let preview = collapse_ws(&item.preview);
    let meta = format!(
        "{} · {}",
        collapse_ws(&item.source_label),
        collapse_ws(&item.created_at)
    );
    let full_sub = if preview.is_empty() || preview == title {
        meta
    } else {
        format!("{preview} · {meta}")
    };
    let row_id = format!("inbox-row-{id}");
    if narrow_320 {
        return Row::new(end(&full_title, 48))
            .subtitle(end(&full_sub, 84))
            .stacked(true)
            .trailing(Ui::row_wrap().child(open).child(actions))
            .render(cx)
            .id(row_id)
            .border_b_1()
            .border_color(cx.theme().border);
    }
    vrow_line(
        row_id,
        end(&full_title, 64),
        end(&full_sub, 110),
        RowActions {
            primary: Some(open),
            more: Some(actions),
        },
        cx,
    )
}
