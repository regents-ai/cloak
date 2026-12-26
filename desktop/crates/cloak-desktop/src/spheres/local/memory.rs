//! Review local notes or opt into two-way Hermes sharing.

use super::{local_ui_entity, reject_windows_reparse_points};
use crate::workspace::WorkspaceWindow;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
};
use cloak_desktop_service::{DesktopService, domains::memory::read_memory_note};
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::io;
use std::path::{Path, PathBuf};

struct Note {
    file: &'static str,
    label: &'static str,
    limit: usize,
    saved: Option<String>,
    draft: Entity<TextareaState>,
}

pub(crate) struct MemoryEditor {
    dir: PathBuf,
    generation: u64,
    linked: bool,
    confirm_link: bool,
    notes: [Note; 2],
    review: Option<(usize, Entity<TextareaState>)>,
    notice: Option<&'static str>,
}

fn read_note(path: &Path, limit: usize) -> io::Result<String> {
    reject_windows_reparse_points(path, "Redirected memory path").map_err(io::Error::other)?;
    let bytes = read_bounded_regular_file_if_present(path, (limit * 4) as u64, "local memory")?;
    let text = String::from_utf8(bytes.unwrap_or_default()).map_err(io::Error::other)?;
    if text.chars().count() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

fn textarea(text: String, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .soft_wrap(true)
            .rows(3)
            .default_value(text)
    })
}

impl MemoryEditor {
    fn open(
        dir: PathBuf,
        generation: u64,
        linked: bool,
        window: &mut Window,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Self {
        let mut load = |file: &'static str, label, limit| {
            let saved = read_memory_note(&dir.join(file), limit, linked).ok();
            let draft = textarea(saved.clone().unwrap_or_default(), window, cx);
            cx.subscribe(&draft, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.edit_memory(cx, |m, _| m.notice = None);
                }
            })
            .detach();
            Note {
                file,
                label,
                limit,
                saved,
                draft,
            }
        };
        Self {
            notes: [
                load("USER.md", "Local profile", 1_375),
                load("MEMORY.md", "Local memory", 2_200),
            ],
            dir,
            generation,
            linked,
            confirm_link: false,
            review: None,
            notice: None,
        }
    }

    fn show_folder(&mut self, cx: &App) {
        self.notice = if reject_symlink_path(&self.dir).is_ok()
            && reject_windows_reparse_points(&self.dir, "Redirected folder").is_ok()
            && make_owner_only_dir(&self.dir).is_ok()
        {
            cx.open_with_system(&self.dir);
            None
        } else {
            Some("Couldn’t open the memory folder. Check its location and permissions.")
        };
    }

    fn save(&mut self, index: usize, service: &DesktopService, cx: &App) {
        let note = &mut self.notes[index];
        let draft = note.draft.read(cx);
        let text = draft.value().to_string();
        if self.review.is_some() || draft.is_composing() || text.chars().count() > note.limit {
            return;
        }
        let Some(saved) = &note.saved else {
            return;
        };
        self.notice = Some(
            match service.save_memory_note(note.file, saved, &text, self.linked) {
                Ok(shared) => {
                    note.saved = Some(text);
                    if shared {
                        "Saved."
                    } else {
                        "Saved locally. Couldn’t update Hermes."
                    }
                }
                Err(e) => e,
            },
        );
    }

    fn preview(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), &'static str> {
        let (index, note) = self
            .notes
            .iter()
            .enumerate()
            .find(|(_, note)| path.file_name().and_then(|s| s.to_str()) == Some(note.file))
            .ok_or("Choose USER.md or MEMORY.md from your Hermes memories folder.")?;
        if note.saved.is_none() || note.draft.read(cx).is_composing() {
            return Err("Finish editing or reopen the local file before importing.");
        }
        let sample = read_note(path, note.limit)
            .map_err(|_| "Check the selected file’s size, text format and permissions.")?;
        if sample.trim().is_empty() {
            return Err("Choose a Hermes file that contains text.");
        }
        self.review_text(index, &sample, window, cx)
    }

    fn review_text(
        &mut self,
        index: usize,
        sample: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), &'static str> {
        let note = &self.notes[index];
        if self.review.is_some() || note.saved.is_none() || note.draft.read(cx).is_composing() {
            return Err("Finish reviewing the current draft in Memory first.");
        }
        let mut merged = note.draft.read(cx).value().to_string();
        if merged.contains(sample) {
            return Err("This text is already in the draft.");
        }
        if !merged.is_empty() {
            merged.push_str("\n\n");
        }
        merged.push_str(sample);
        if merged.chars().count() > note.limit {
            return Err("The combined text is too long. Shorten the draft before importing.");
        }
        self.review = Some((index, textarea(merged, window, cx)));
        Ok(())
    }

    fn add_to_draft(&mut self, window: &mut Window, cx: &mut App) {
        if let Some((index, preview)) = self.review.take() {
            let text = preview.read(cx).value().to_string();
            self.notes[index]
                .draft
                .update(cx, |s, cx| s.set_value(text, window, cx));
            self.notice = Some("Added to the draft. Save to keep the changes.");
        }
    }

    fn render(&self, cx: &Context<WorkspaceWindow>) -> Div {
        let reviewing = self.review.is_some();
        let unsaved = reviewing
            || self.notes.iter().any(|note| {
                note.saved
                    .as_deref()
                    .is_some_and(|s| s != note.draft.read(cx).value().as_ref())
            });
        let mut body = UiSurface::col().flex_shrink_0().child(
            Btn::pair(
                Btn::of(
                    "memory-import",
                    "Import from Hermes…",
                    Btn::Ghost,
                    reviewing,
                    cx.listener(|this, _, window, cx| this.pick_memory_file(window, cx)),
                ),
                Btn::act(
                    "memory-show-folder",
                    "Show Folder",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| this.edit_memory(cx, |m, cx| m.show_folder(cx))),
                ),
            )
            .child(Btn::of(
                "memory-link-hermes",
                if self.linked {
                    "Disconnect Hermes"
                } else {
                    "Sync with Hermes…"
                },
                Btn::Ghost,
                unsaved || self.confirm_link,
                cx.listener(|this, _, _, cx| this.toggle_hermes_link(false, cx)),
            )),
        );
        if self.confirm_link {
            body = body
                .child(UiSurface::quiet(
                    "Show newer Hermes notes here. Saving also updates Cloak’s section in Hermes.",
                    cx,
                ))
                .child(Btn::pair(
                    Btn::of(
                        "memory-confirm-link",
                        "Sync",
                        Btn::Primary,
                        unsaved,
                        cx.listener(|this, _, _, cx| this.toggle_hermes_link(true, cx)),
                    ),
                    Btn::act(
                        "memory-cancel-link",
                        "Cancel",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.edit_memory(cx, |m, _| m.confirm_link = false)
                        }),
                    ),
                ));
        }
        if let Some((index, preview)) = &self.review {
            let title = format!("{} after import", self.notes[*index].label);
            body = body
                .child(UiSurface::quiet(title, cx))
                .child(
                    Textarea::new(preview)
                        .aria_label("Memory preview")
                        .readonly(true)
                        .w_full(),
                )
                .child(Btn::pair(
                    Btn::act(
                        "memory-add-import",
                        "Add to draft",
                        Btn::Primary,
                        cx.listener(|this, _, window, cx| {
                            this.edit_memory(cx, |m, cx| m.add_to_draft(window, cx));
                        }),
                    ),
                    Btn::act(
                        "memory-cancel-import",
                        "Cancel",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| this.edit_memory(cx, |m, _| m.review = None)),
                    ),
                ));
        }
        body = body.when_some(self.notice, |el, msg| el.child(UiSurface::quiet(msg, cx)));
        for (i, note) in self.notes.iter().enumerate() {
            let Some(saved) = &note.saved else {
                let issue = format!(
                    "Couldn’t read {}. Check access, text format and the {}-character limit.",
                    note.file, note.limit
                );
                let retry = Btn::act(
                    format!("memory-retry-{i}"),
                    "Retry",
                    Btn::Ghost,
                    cx.listener(move |this, _, window, cx| {
                        this.edit_memory(cx, |m, cx| {
                            let note = &mut m.notes[i];
                            if let Ok(text) =
                                read_memory_note(&m.dir.join(note.file), note.limit, m.linked)
                            {
                                note.draft
                                    .update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                                note.saved = Some(text);
                            }
                        });
                    }),
                );
                body = body.child(
                    UiSurface::row_wrap()
                        .child(UiSurface::quiet(issue, cx))
                        .child(retry),
                );
                continue;
            };
            let input = note.draft.read(cx);
            let value = input.value();
            let count = value.chars().count();
            let heading = if count > note.limit {
                format!(
                    "{} · Shorten to {} characters to save.",
                    note.label, note.limit
                )
            } else {
                format!("{} · {count} / {}", note.label, note.limit)
            };
            let (id, label) = if i == 0 {
                ("memory-save-profile", "Save profile")
            } else {
                ("memory-save-note", "Save memory")
            };
            let disabled = reviewing
                || input.is_composing()
                || count > note.limit
                || value.as_ref() == saved.as_str();
            let save = Btn::of(
                id,
                label,
                Btn::Primary,
                disabled,
                cx.listener(move |this, _, _, cx| {
                    let service = this.service.clone();
                    this.edit_memory(cx, |m, cx| m.save(i, &service, cx));
                }),
            );
            body = body
                .child(
                    UiSurface::row_wrap()
                        .child(UiSurface::quiet(heading, cx))
                        .child(save),
                )
                .child(
                    Textarea::new(&note.draft)
                        .aria_label(note.label)
                        .readonly(reviewing)
                        .w_full(),
                );
        }
        body
    }
}

impl WorkspaceWindow {
    fn toggle_hermes_link(&self, confirmed: bool, cx: &mut Context<Self>) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        let ui = local_ui_entity(&self.window_id, cx);
        let Some(editor) = ui.read(cx).memory.as_ref() else {
            return;
        };
        if !editor.linked && !confirmed {
            return self.edit_memory(cx, |m, _| m.confirm_link = true);
        }
        match self
            .service
            .set_hermes_memory_sync(generation, !editor.linked)
        {
            Ok(()) => ui.update(cx, |s, _| s.memory = None),
            Err(e) => self.edit_memory(cx, |m, _| m.notice = Some(e)),
        }
        cx.notify();
    }

    fn edit_memory(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut MemoryEditor, &mut App)) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            if let Some(editor) = &mut s.memory
                && editor.generation == generation
                && editor.dir == self.service.data_dir().join("memories")
            {
                edit(editor, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn review_inbox_memory(
        &mut self,
        sample: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        let dir = self.service.data_dir().join("memories");
        let ui = local_ui_entity(&self.window_id, cx);
        if !ui
            .read(cx)
            .memory
            .as_ref()
            .is_some_and(|m| m.generation == generation && m.dir == dir)
        {
            let editor = MemoryEditor::open(
                dir,
                generation,
                self.service.hermes_memory_sync(),
                window,
                cx,
            );
            ui.update(cx, |s, _| s.memory = Some(editor));
        }
        let result = ui.update(cx, |s, cx| {
            s.memory
                .as_mut()
                .ok_or("Open Memory first.")?
                .review_text(1, sample, window, cx)
        });
        match result {
            Ok(()) => self.navigate_local_page(super::registry::LocalPage::MemoryProjects, cx),
            Err(e) => self.set_local_status_notice(e.to_owned(), cx),
        }
    }

    fn pick_memory_file(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(generation) = self.local_action_generation(cx) else {
            return;
        };
        let dir = self.service.data_dir().join("memories");
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Hermes USER.md or MEMORY.md".into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = picker.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.edit_memory(cx, |m, cx| {
                    if m.generation != generation || m.dir != dir || m.review.is_some() {
                        return;
                    }
                    m.notice = match result {
                        Ok(Ok(Some(paths))) if paths.len() == 1 => {
                            m.preview(&paths[0], window, cx).err()
                        }
                        Ok(Ok(None)) => return,
                        _ => Some("Couldn’t choose a file. Try opening the picker again."),
                    };
                });
            });
        })
        .detach();
    }

    pub(super) fn render_memory_editor(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(generation) = self.local_action_generation(cx) else {
            return div();
        };
        let dir = self.service.data_dir().join("memories");
        let ui = local_ui_entity(&self.window_id, cx);
        if let Some(editor) = &ui.read(cx).memory
            && editor.dir == dir
            && editor.generation == generation
        {
            return editor.render(cx);
        }
        let editor = MemoryEditor::open(
            dir,
            generation,
            self.service.hermes_memory_sync(),
            window,
            cx,
        );
        let body = editor.render(cx);
        ui.update(cx, |s, _| s.memory = Some(editor));
        body
    }
}
