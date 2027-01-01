//! Main and detached chat editors each own their own recording and draft.

use super::*;
use cloak_desktop_service::domains::voice::{DictationState, VoiceDomainSnapshot};
use cloak_ui_kit::LucideIcon;

impl SavedWork {
    pub(in crate::spheres::chat) fn toggle_dictation(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.dictation {
            return session.stop();
        }
        let input = self.input.read(cx);
        if input.is_composing()
            || self
                .view
                .as_ref()
                .is_none_or(|v| !self.showing(&v.scope, cx))
        {
            return;
        }
        match self.service.voice_start_dictation(&input.value()) {
            Ok(session) => {
                self.message = None;
                self.dictation = Some(session);
            }
            Err(reason) => self.message = Some(reason),
        }
        cx.notify();
    }

    fn cancel_dictation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.dictation.take() {
            if let Some(draft) = session.without_speech(&self.input.read(cx).value()) {
                self.set_draft(draft, w, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn finish_dictation(&self) {
        if let Some(session) = &self.dictation {
            session.stop();
        }
    }

    // Finish the old draft through the existing edit queue. Never put a late
    // correction into the newly selected conversation or replace a newer edit.
    pub(super) fn finish_previous_dictation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(session), Some(view)) = (self.dictation.take(), &self.view) else {
            return;
        };
        let (before, scope) = (self.displayed.clone(), view.scope.clone());
        let final_draft = session.finish_note(&before);
        cx.spawn_in(w, async move |weak, cx| {
            let result = final_draft.await;
            drop(session);
            let Ok(text) = result else { return };
            let _ = weak.update_in(cx, |ed, w, cx| {
                let id = &scope.thread_id;
                let Some(view) = ed.service.chat_get_thread(id) else {
                    return;
                };
                if view.scope != scope
                    || ed.locked
                    || ed.submits.contains_key(id)
                    || is_quitting(cx)
                    || text == before
                    || text.chars().count() > InputCap::LONG
                {
                    return;
                }
                if &ed.thread_id == id {
                    let input = ed.input.read(cx);
                    if !input.is_composing() && input.value() == before {
                        ed.set_draft(text, w, cx);
                    }
                } else if let Some(edit) = ed.edits.get_mut(id) {
                    if edit.scope == scope && !edit.conflict && edit.text == before {
                        edit.text = text;
                    }
                } else if view.draft == before {
                    ed.edits.insert(
                        id.clone(),
                        Edit {
                            expected: view.draft_rev,
                            scope,
                            text,
                            conflict: false,
                        },
                    );
                }
                ed.write_next(w, cx);
            });
        })
        .detach();
    }

    // Keep speech actions attached to the editor that owns the draft, even after detaching a chat.
    pub(in crate::spheres::chat) fn dictation_controls(
        &self,
        editor: Entity<SavedWork>,
        voice: &VoiceDomainSnapshot,
        disabled: bool,
        toggle: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Option<Div> {
        let active = self.dictation.as_ref();
        if active.is_none()
            && (!voice.live_mic_available
                || matches!(voice.dictation_state, DictationState::Listening { .. }))
        {
            return None;
        }
        let ids = if self.secondary {
            ("popout-dictate", "popout-dictation-cancel")
        } else {
            ("chat-composer-dictate-btn", "chat-dictation-cancel-btn")
        };
        let stopping = matches!(
            voice.dictation_state,
            DictationState::Listening { stopping: true, .. }
        );
        let (name, icon) = if active.is_some() {
            ("Stop dictation", LucideIcon::Square)
        } else {
            ("Dictate in chat", LucideIcon::Mic)
        };
        let button = Btn::symbol(ids.0, name, icon, move |_, w, cx| toggle(w, cx))
            .disabled(disabled || stopping)
            .when(active.is_some(), |b| b.primary());
        Some(
            h_flex()
                .gap_1()
                .when_some(active, |row, session| {
                    let status = if stopping {
                        "Finishing…"
                    } else if session.input_level().is_some() {
                        "Listening…"
                    } else {
                        "Starting…"
                    };
                    row.child(UiSurface::quiet(status, cx)).child(Btn::symbol(
                        ids.1,
                        "Cancel dictation",
                        LucideIcon::X,
                        move |_, w, cx| editor.update(cx, |ed, cx| ed.cancel_dictation(w, cx)),
                    ))
                })
                .child(button),
        )
    }
}
