//! Window-owned draft and waiting-question controls for a named service conversation.
//! Both windows share the service, never the input, selection or scroll handle.
use super::state::muted_xs;
use cloak_desktop_service::{
    AgentRunState, DeleteThreadAction, DeleteThreadError, DeleteThreadPolicy, DesktopService,
    MessageCompletionStatus, SaveAckScope, SavedThreadView, ServiceEventKind, StartTurnError,
    WaitingItem, WaitingItemError,
};
use cloak_ui_kit::{INPUT_MAX_LONG, end_truncate, format_bytes, middle_truncate, pick, wrap_bar};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::Dialog,
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        live_region::LiveRegion,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{collections::BTreeMap, ops::Range, rc::Rc, sync::Arc, time::Duration};
use uuid::Uuid;

// Only unsent local edits live here. The service owns the transcript and saved queue.
#[derive(Clone)]
struct Edit {
    scope: SaveAckScope,
    expected: u64,
    text: String,
    conflict: bool,
}

struct Caret {
    scope: SaveAckScope,
    text: SharedString,
    ranges: Vec<(Range<usize>, bool)>,
}

struct QuestionEdit {
    scope: SaveAckScope,
    item: WaitingItem,
    input: Entity<TextareaState>,
}

impl QuestionEdit {
    fn changed(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing() || self.input.read(cx).value().as_ref() != self.item.text
    }
}

struct Submit {
    scope: SaveAckScope,
    text: String,
    queue: bool,
    // A dirty draft gets its send revision only from its own successful write.
    rev: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Review {
    Quit,
    Draft(String),
    Tools(String),
    Waiting(String),
    Removal(String),
}

#[derive(Default)]
struct Windows {
    editors: Vec<WeakEntity<SavedWork>>,
    quitting: bool,
    review: BTreeMap<Review, AnyWindowHandle>,
}
impl Global for Windows {}

fn focus_existing_review(
    key: &Review,
    current: Option<AnyWindowHandle>,
    w: Option<&mut Window>,
    cx: &mut App,
) -> bool {
    let Some(owner) = cx
        .try_global::<Windows>()
        .and_then(|g| g.review.get(key).copied())
    else {
        return false;
    };
    if current == Some(owner) {
        return w.is_some_and(|w| w.has_active_dialog(cx));
    }
    let open = owner
        .update(cx, |_, w, cx| {
            let open = w.has_active_dialog(cx);
            if open {
                w.activate_window();
            }
            open
        })
        .unwrap_or(false);
    if !open {
        cx.global_mut::<Windows>().review.remove(key);
    }
    open
}

fn open_review(
    key: Review,
    w: &mut Window,
    cx: &mut App,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) {
    let handle = w.window_handle();
    if cx.global::<Windows>().quitting || focus_existing_review(&key, Some(handle), Some(w), cx) {
        return;
    }
    cx.global_mut::<Windows>()
        .review
        .insert(key.clone(), handle);
    w.open_dialog(cx, move |dialog, w, cx| {
        let key = key.clone();
        build(dialog, w, cx).on_close(move |_, _, cx| {
            cx.global_mut::<Windows>().review.remove(&key);
        })
    });
}

fn dialog_body(id: &'static str, w: &Window) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w_full()
        .max_h(dialog_height(w))
        .overflow_y_scroll()
        .gap_2()
}

fn dialog_shell(
    d: Dialog,
    title: impl Into<SharedString>,
    overlay_closable: bool,
    body: impl IntoElement,
    footer: impl IntoElement,
    w: &Window,
) -> Dialog {
    d.title(title.into())
        .w(dialog_width(w))
        .centered()
        .when(!overlay_closable, |d| d.overlay_closable(false))
        .child(body)
        .footer(footer)
        .on_ok(|_, _, _| false)
}

fn close_review_btn(id: &'static str, label: &'static str, ghost: bool) -> Button {
    let b = Button::new(id)
        .label(label)
        .on_click(|_, w, cx| close_review(w, cx));
    if ghost { b.ghost() } else { b }
}

fn danger_text(msg: String, cx: &App) -> Div {
    div().text_sm().text_color(cx.theme().danger).child(msg)
}

fn close_review(w: &mut Window, cx: &mut App) {
    let handle = w.window_handle();
    let owners = &mut cx.global_mut::<Windows>().review;
    // A Quit prompt can sit above the editor's own dialog.
    if owners.get(&Review::Quit) == Some(&handle) {
        owners.remove(&Review::Quit);
    } else {
        owners.retain(|_, owner| *owner != handle);
    }
    w.close_dialog(cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseIntent {
    Close,
    Dock,
}

pub(crate) struct SavedWork {
    service: DesktopService,
    secondary: bool,
    compact_input: bool,
    pub(crate) chat_visible: bool,
    window: AnyWindowHandle,
    input: Entity<TextareaState>,
    thread_id: String,
    view: Option<SavedThreadView>,
    displayed: SharedString,
    edits: BTreeMap<String, Edit>,
    carets: BTreeMap<String, Caret>,
    debounce: Option<Task<()>>,
    writing: Option<String>,
    closing: Option<CloseIntent>,
    submits: BTreeMap<String, Submit>,
    message: Option<String>,
    editing: BTreeMap<String, QuestionEdit>,
    temporary_only: bool,
    last_event: Option<u64>,
    window_key: Uuid,
    locked: bool,
    refresh_after_ime: bool,
    _composition: Subscription,
    _watch: Task<()>,
    _input: Subscription,
}

impl SavedWork {
    pub(crate) fn composer(w: &mut Window, cx: &mut App) -> Entity<TextareaState> {
        cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder("Message")
                .soft_wrap(true)
                .auto_grow(1, 6)
                .submit_on_enter(true)
        })
    }

    pub(crate) fn attach(
        service: DesktopService,
        input: Entity<TextareaState>,
        thread_id: &str,
        secondary: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        if !cx.has_global::<Windows>() {
            cx.set_global(Windows::default());
            cx.on_window_closed(|cx, id| {
                cx.global_mut::<Windows>()
                    .review
                    .retain(|_, owner| owner.window_id() != id);
            })
            .detach();
        }
        let editor = cx.new(|cx: &mut Context<Self>| {
            // Subscribe before reading the first snapshot. A missed event always
            // causes a fresh projection of this window's own thread.
            let events = service.subscribe_events(None);
            let locked = !service.snapshot().is_ok_and(|s| !s.locked);
            let temporary_only = service.door_gateway_snapshot().paranoid.enabled;
            let wake = events.lock().expect("chat subscription").wakeup_receiver();
            let sub = service.clone();
            let watch = cx.spawn_in(window, async move |weak, cx| {
                while wake.recv().await.is_ok() {
                    let batch = sub.drain_subscriber(&events);
                    if weak
                        .update_in(cx, |editor, w, cx| {
                            let mut refresh = batch.is_err();
                            let mut lifecycle = refresh;
                            for event in batch.unwrap_or_default() {
                                match event.kind {
                                    ServiceEventKind::WorkspaceUpdated {
                                        thread_id,
                                        event_seq,
                                    } => {
                                        let gap = editor.last_event.replace(event_seq).is_some_and(
                                            |last| event_seq != last.saturating_add(1),
                                        );
                                        lifecycle |= gap || thread_id.is_none();
                                        refresh |= gap
                                            || thread_id
                                                .as_deref()
                                                .is_none_or(|id| id == editor.thread_id);
                                    }
                                    ServiceEventKind::SaveAck { ack } => {
                                        refresh |= editor
                                            .view
                                            .as_ref()
                                            .is_some_and(|v| v.scope == ack.scope);
                                    }
                                    ServiceEventKind::LifecycleChanged { .. }
                                    | ServiceEventKind::SnapshotResync { .. } => {
                                        refresh = true;
                                        lifecycle = true;
                                    }
                                    _ => {}
                                }
                            }
                            let mut resume = false;
                            if lifecycle {
                                let snapshot = editor.service.snapshot();
                                let locked = !snapshot.as_ref().is_ok_and(|s| !s.locked);
                                // A lock and unlock can share one event batch.
                                let rotated = snapshot.is_ok_and(|s| {
                                    editor.view.as_ref().is_some_and(|v| {
                                        v.scope.service_gen != s.service_generation
                                    })
                                });
                                resume = !locked && (editor.locked || rotated);
                                if (locked || rotated) && !editor.locked {
                                    editor.finish_composition(w, cx);
                                    editor.capture(w, cx);
                                    editor.view = None;
                                    editor.debounce = None;
                                    editor.submits.clear();
                                    editor.closing = None;
                                    if editor.secondary {
                                        super::popout::set_pending_dock(
                                            &editor.thread_id,
                                            false,
                                            cx,
                                        );
                                    }
                                    editor.message = None;
                                    cx.global_mut::<Windows>()
                                        .review
                                        .retain(|_, owner| *owner != editor.window);
                                    w.close_all_dialogs(cx);
                                }
                                editor.locked = locked;
                                editor.temporary_only =
                                    editor.service.door_gateway_snapshot().paranoid.enabled;
                            }
                            if refresh {
                                editor.refresh(w, cx);
                            }
                            if resume {
                                editor.write_next(w, cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            // Cancelling marked text can end composition without a Change event.
            let composition = cx.observe_in(&input, window, |editor, input, w, cx| {
                if editor.refresh_after_ime && !input.read(cx).is_composing() {
                    editor.refresh(w, cx);
                }
            });
            let input_sub = cx.subscribe_in(
                &input,
                window,
                |editor, _, event: &InputEvent, w, cx| match event {
                    InputEvent::Change => editor.capture(w, cx),
                    InputEvent::PressEnter { shift: false, .. } => editor.send(w, cx),
                    _ => {}
                },
            );
            let mut editor = Self {
                service,
                secondary,
                compact_input: false,
                chat_visible: secondary,
                input,
                window: window.window_handle(),
                thread_id: String::new(),
                view: None,
                displayed: SharedString::default(),
                edits: BTreeMap::new(),
                carets: BTreeMap::new(),
                debounce: None,
                writing: None,
                closing: None,
                submits: BTreeMap::new(),
                message: None,
                editing: BTreeMap::new(),
                temporary_only,
                last_event: None,
                window_key: Uuid::new_v4(),
                locked,
                refresh_after_ime: false,
                _composition: composition,
                _watch: watch,
                _input: input_sub,
            };
            editor.bind(thread_id, window, cx);
            editor
        });
        let windows = cx.global_mut::<Windows>();
        windows.editors.retain(|weak| weak.upgrade().is_some());
        windows.editors.push(editor.downgrade());
        editor
    }

    /// Call before changing the composer to a different thread. The previous
    /// thread keeps its own revision even if its write completes after the switch.
    pub(crate) fn bind(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.thread_id == id {
            return;
        }
        self.finish_composition(w, cx);
        self.capture(w, cx);
        if let Some(view) = &self.view {
            self.carets.insert(
                self.thread_id.clone(),
                Caret {
                    scope: view.scope.clone(),
                    text: self.displayed.clone(),
                    ranges: self.input.read(cx).selections(),
                },
            );
        }
        self.message = None;
        self.closing = None;
        self.thread_id = id.to_owned();
        self.view = None;
        self.refresh(w, cx);
        if let Some(old) = self.carets.remove(id)
            && self.view.as_ref().is_some_and(|v| v.scope == old.scope)
            && self.displayed == old.text
        {
            self.input
                .update(cx, |i, cx| i.set_selections(old.ranges, cx));
        }
        self.write_next(w, cx);
    }

    fn finish_composition(&self, w: &mut Window, cx: &mut App) {
        if self.input.read(cx).is_composing() {
            self.input.update(cx, |i, cx| i.unmark_text(w, cx));
        }
    }

    fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // An input event can be queued behind the service wakeup in the same frame.
        self.capture(w, cx);
        self.refresh_after_ime = false;
        if self.locked {
            self.view = None;
            self.show_text(w, cx);
            cx.notify();
            return;
        }
        // Until the IME commits we must keep the revision of the text the user saw.
        // A new draft in another window will then trigger comparison on commit.
        if self.input.read(cx).is_composing() {
            self.refresh_after_ime = true;
            return;
        }
        let previous = self.view.take();
        let current = self.service.chat_get_thread(&self.thread_id);
        let prior_scope = previous
            .as_ref()
            .map(|v| &v.scope)
            .or_else(|| self.edits.get(&self.thread_id).map(|edit| &edit.scope))
            .or_else(|| self.editing.get(&self.thread_id).map(|edit| &edit.scope));
        if let Some(old) = prior_scope
            && current.as_ref().is_none_or(|v| !same_thread(old, &v.scope))
        {
            // A deleted conversation can never own a new draft or dock.
            self.forget(&old.thread_id.clone());
        }
        self.view = current;
        // A storage retry in either window can settle this draft.
        if let (Some(old), Some(new)) = (&previous, &self.view)
            && old.scope == new.scope
            && old.draft_rev == new.draft_rev
            && save_failed(old)
            && !save_failed(new)
            && !new.has_pending_save
        {
            self.message = None;
        }
        if previous.is_none()
            && let Some(view) = &self.view
        {
            // Hard lock rotates the service generation. Only reattach in-memory
            // edits to the very same workspace, thread and thread generation.
            if let Some(edit) = self.edits.get_mut(&self.thread_id)
                && same_thread(&edit.scope, &view.scope)
            {
                edit.scope = view.scope.clone();
            }
            if let Some(edit) = self.editing.get_mut(&self.thread_id)
                && same_thread(&edit.scope, &view.scope)
            {
                edit.scope = view.scope.clone();
            }
        }
        if let Some(edit) = self.edits.get_mut(&self.thread_id)
            && self.writing.as_deref() != Some(&self.thread_id)
        {
            // The same text can have a different set of attachments. Only our
            // own completion can acknowledge the captured edit.
            if self
                .view
                .as_ref()
                .is_none_or(|v| v.scope != edit.scope || v.draft_rev != edit.expected)
            {
                edit.conflict = true;
            }
        }
        // Only the foreground conversation may read a newly completed answer.
        // Reopening history, switching threads and partial replies must stay silent.
        if self.chat_visible
            && w.is_window_active()
            && let (Some(old), Some(new)) = (&previous, &self.view)
            && old.scope == new.scope
            && old.active_run_id.is_some()
            && new.active_run_id.is_none()
            && let Some(reply) = new.thread.messages.last()
            && reply.role == "assistant"
            && !reply.streaming
            && reply.completion_status.is_none()
            && !reply.content.trim().is_empty()
            && old
                .thread
                .messages
                .last()
                .is_none_or(|m| m.id != reply.id || m.streaming)
            && (self.secondary || !super::popout::is_thread_popped_out(&self.thread_id, cx))
            && crate::spheres::settings::SettingsGlobal::read_aloud(&self.service.db_path(), cx)
            && self.service.voice_snapshot().synthesis_available
        {
            let svc = self.service.clone();
            let turn_id = format!("{}:{}", self.thread_id, reply.id);
            let content = reply.content.clone();
            cx.background_spawn(async move {
                let _ = svc.voice_speak_text(&turn_id, &content);
            })
            .detach();
        }
        let preserve =
            previous.is_some_and(|old| self.view.as_ref().is_some_and(|v| old.scope == v.scope));
        let selection = (preserve
            && !self.input.read(cx).value().is_empty()
            && self
                .view
                .as_ref()
                .is_some_and(|v| v.draft != self.displayed.as_ref())
            && !self.edits.contains_key(&self.thread_id))
        .then(|| self.input.read(cx).selections());
        self.show_text(w, cx);
        if let Some(ranges) = selection {
            self.input.update(cx, |i, cx| i.set_selections(ranges, cx));
        }
        cx.notify();
    }

    fn forget(&mut self, id: &str) {
        self.edits.remove(id);
        self.carets.remove(id);
        self.editing.remove(id);
        self.submits.remove(id);
        if self.thread_id == id {
            self.view = None;
            self.closing = None;
            self.message = None;
        }
    }

    fn show_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let text = (!self.locked)
            .then(|| self.edits.get(&self.thread_id))
            .flatten()
            .filter(|e| self.view.as_ref().is_some_and(|v| v.scope == e.scope))
            .map(|e| e.text.as_str())
            .or_else(|| self.view.as_ref().map(|v| v.draft.as_str()))
            .unwrap_or_default();
        if self.input.read(cx).value().as_ref() != text {
            self.input
                .update(cx, |i, cx| i.set_value(text.to_owned(), w, cx));
        }
        self.displayed = self.input.read(cx).value();
    }

    fn capture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else { return };
        let text = self.input.read(cx).value();
        if self.input.read(cx).is_composing() {
            self.submits.remove(&self.thread_id);
            return;
        }
        if text == self.displayed {
            return;
        }
        if text.len() > INPUT_MAX_LONG
            && text.chars().count() > INPUT_MAX_LONG
            && text.len() > self.displayed.len()
        {
            self.input
                .update(cx, |i, cx| i.set_value(self.displayed.to_string(), w, cx));
            self.message = Some(
                "Messages can contain up to 65,536 characters. Shorten the pasted text.".into(),
            );
            cx.notify();
            return;
        }
        self.closing = None;
        self.displayed = text.clone();
        self.message = None;
        self.submits.remove(&self.thread_id);
        let edit = self
            .edits
            .entry(self.thread_id.clone())
            .or_insert_with(|| Edit {
                scope: view.scope.clone(),
                expected: view.draft_rev,
                text: String::new(),
                conflict: false,
            });
        edit.text = text.to_string();
        if !edit.conflict && self.debounce.is_none() && self.writing.is_none() {
            self.debounce = Some(cx.spawn_in(w, async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = weak.update_in(cx, |editor, w, cx| editor.write_next(w, cx));
            }));
        }
        cx.notify();
    }

    fn write_next(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.debounce = None;
        if self.writing.is_some() || self.locked {
            return;
        }
        if cx.global::<Windows>().quitting {
            self.submits.clear();
            self.closing = None;
        }
        let Some(edit) = self.edits.values().find(|e| !e.conflict).cloned() else {
            while let Some((_, submit)) = self.submits.pop_first() {
                self.dispatch(submit, w, cx);
            }
            if let Some(intent) = self.closing.take()
                && self.prepare_close(intent, w, cx)
            {
                // Publish a dock only when the window is actually leaving. A blocked
                // or cancelled request must not affect a later ordinary close.
                if intent == CloseIntent::Dock {
                    super::popout::set_pending_dock(&self.thread_id, true, cx);
                }
                w.remove_window();
            }
            return;
        };
        let id = edit.scope.thread_id.clone();
        self.writing = Some(id.clone());
        let service = self.service.clone();
        let task = cx.background_spawn(async move {
            let result = service.chat_edit_draft_scoped(&edit.scope, edit.expected, &edit.text);
            (edit, result)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (sent, result) = task.await;
            let _ = weak.update_in(cx, |editor, w, cx| {
                // Input can arrive before its Change event. Preserve it before
                // retiring the revision it was based on.
                editor.capture(w, cx);
                editor.writing = None;
                if let Some(edit) = editor.edits.get_mut(&id)
                    && sent.scope == edit.scope
                    && sent.expected == edit.expected
                {
                    match result {
                        Ok(view) if view.scope == sent.scope && view.draft == sent.text => {
                            if edit.text == sent.text {
                                // A draft can be current in memory after its disk write failed.
                                // Retrying storage must never dispatch that pending Send.
                                if save_failed(&view) {
                                    if editor.submits.remove(&id).is_some()
                                        && editor.thread_id == id
                                    {
                                        editor.message = Some("Question not sent.".into());
                                    }
                                } else if let Some(pending) = editor.submits.get_mut(&id)
                                    && pending.scope == sent.scope
                                    && pending.text == sent.text
                                {
                                    pending.rev = Some(view.draft_rev);
                                }
                                editor.edits.remove(&id);
                                if editor.thread_id == id
                                    && editor.input.read(cx).is_composing()
                                    && editor.view.as_ref().is_some_and(|v| {
                                        v.scope == sent.scope && v.draft_rev == sent.expected
                                    })
                                {
                                    editor.view = Some(view);
                                }
                            } else {
                                edit.expected = view.draft_rev;
                            }
                        }
                        _ if editor.locked => {}
                        _ => edit.conflict = true,
                    }
                }
                if editor.thread_id == id {
                    editor.refresh(w, cx);
                }
                editor.write_next(w, cx);
            });
        })
        .detach();
    }

    /// File controls and the composer must agree on the displayed draft.
    pub(super) fn attachment_target(
        &self,
        thread: &cloak_desktop_service::ConversationThread,
        cx: &App,
    ) -> Option<(SaveAckScope, u64)> {
        let view = self.view.as_ref()?;
        (view.scope.thread_id == thread.id
            && view.scope.thread_gen == thread.thread_generation
            && !self.edits.contains_key(&thread.id)
            && !self.submits.contains_key(&thread.id)
            && !self.input.read(cx).is_composing()
            && self.input.read(cx).value() == self.displayed
            && !cx.global::<Windows>().quitting)
            .then(|| (view.scope.clone(), view.draft_rev))
    }

    pub(crate) fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.capture(w, cx);
        let Some(v) = &self.view else {
            return;
        };
        if cx.global::<Windows>().quitting
            || self.displayed.trim().is_empty()
            || self.input.read(cx).is_composing()
        {
            return;
        }
        let dirty = self.edits.get(&self.thread_id);
        if dirty.is_some_and(|e| e.conflict) {
            self.compare(w, cx);
            return;
        }
        self.submits.insert(
            self.thread_id.clone(),
            Submit {
                scope: v.scope.clone(),
                text: self.displayed.to_string(),
                queue: v.thread.run_state.is_active(),
                rev: dirty.is_none().then_some(v.draft_rev),
            },
        );
        self.write_next(w, cx);
    }

    fn dispatch(&mut self, submit: Submit, w: &mut Window, cx: &mut Context<Self>) {
        // A draft write can finish after this window has switched conversations.
        let id = &submit.scope.thread_id;
        let visible = self.view.as_ref().is_some_and(|v| v.scope == submit.scope);
        let Some(rev) = submit.rev.filter(|_| !self.edits.contains_key(id)) else {
            if visible {
                self.message = Some("Draft changed. Review it before sending.".into());
                cx.notify();
            }
            return;
        };
        let outcome = if submit.queue {
            self.service
                .chat_queue_draft_scoped(&submit.scope, rev)
                .map(|_| ())
        } else {
            let request = format!(
                "{}-{}-{}-{}-{}",
                self.window_key, submit.scope.service_gen, id, submit.scope.thread_gen, rev
            );
            self.service
                .chat_start_turn_scoped(&submit.scope, rev, &request, &submit.text)
                .map(|_| ())
        };
        let message = match outcome {
            Ok(()) => None,
            Err(StartTurnError::DraftConflict(_)) => {
                self.edits.insert(
                    id.clone(),
                    Edit {
                        scope: submit.scope,
                        expected: rev,
                        text: submit.text,
                        conflict: true,
                    },
                );
                None
            }
            Err(e) => start_error(e),
        };
        if visible {
            self.message = message;
            self.refresh(w, cx);
        }
    }

    fn stop(&mut self, thread: &str, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.thread_id != thread || self.locked {
            return;
        }
        let _ = self
            .service
            .workspace_stop_thread_run(thread, Some(generation));
        self.refresh(w, cx);
    }

    pub(crate) fn sync(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.capture(w, cx);
        self.write_next(w, cx);
    }

    pub(crate) fn set_draft(&mut self, text: String, w: &mut Window, cx: &mut Context<Self>) {
        if !self.locked && !cx.global::<Windows>().quitting {
            self.input.update(cx, |i, cx| i.set_value(text, w, cx));
            self.capture(w, cx);
        }
    }

    fn compare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mine) = self.edits.get(&self.thread_id).cloned() else {
            return;
        };
        let Some(view) = self.view.as_ref().filter(|v| v.scope == mine.scope) else {
            return;
        };
        let rev = view.draft_rev;
        let other = view.draft.clone();
        let scope = view.scope.clone();
        let files = view
            .thread
            .attachments
            .iter()
            .map(|file| end_truncate(&file.filename, 52))
            .collect::<Vec<_>>();
        let same_text = mine.text == other;
        let attachments = match (files.is_empty(), same_text) {
            (true, _) => "No files are attached.".to_owned(),
            (false, true) => format!("Current attachments: {}", files.join(", ")),
            (false, false) => format!("Both choices keep these attachments: {}", files.join(", ")),
        };
        let owner = cx.weak_entity();
        let key = Review::Draft(scope.thread_id.clone());
        open_review(key, w, cx, move |d, w, cx| {
            let choose = |keep_mine: bool| {
                let owner = owner.clone();
                let mine = mine.clone();
                let scope = scope.clone();
                move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                    close_review(w, cx);
                    let _ = owner.update(cx, |this, cx| {
                        this.refresh(w, cx);
                        if this
                            .view
                            .as_ref()
                            .is_none_or(|v| v.scope != scope || v.draft_rev != rev)
                            || this
                                .edits
                                .get(&scope.thread_id)
                                .is_none_or(|edit| edit.text != mine.text)
                        {
                            this.message = Some(
                                "The draft changed again. Compare the latest versions.".into(),
                            );
                            return;
                        }
                        if keep_mine {
                            this.edits.insert(
                                scope.thread_id.clone(),
                                Edit {
                                    scope: scope.clone(),
                                    expected: rev,
                                    text: mine.text.clone(),
                                    conflict: false,
                                },
                            );
                            this.write_next(w, cx);
                        } else {
                            this.edits.remove(&scope.thread_id);
                            this.show_text(w, cx);
                        }
                        this.message = None;
                        cx.notify();
                    });
                }
            };
            let version = |label: &'static str, text: &str| {
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(muted_xs(label, cx))
                    .child(pick(text.is_empty(), "(empty)", text).to_owned())
            };
            let body = dialog_body("draft-versions", w)
                .gap_3()
                .when(same_text, |el| {
                    el.child(version("Both windows have the same text", &other))
                })
                .when(!same_text, |el| {
                    el.child(version("This window", &mine.text))
                        .child(version("Other window", &other))
                })
                .child(div().text_sm().child(attachments.clone()));
            let footer = h_flex()
                .flex_wrap()
                .gap_2()
                .child(close_review_btn("draft-cancel", "Cancel", true))
                .child(
                    Button::new("draft-other")
                        .label(pick(same_text, "Use current draft", "Use other"))
                        .on_click(choose(false)),
                )
                .when(!same_text, |el| {
                    el.child(
                        Button::new("draft-mine")
                            .label("Keep mine")
                            .on_click(choose(true)),
                    )
                });
            dialog_shell(
                d,
                pick(same_text, "Review draft changes", "Choose a draft"),
                false,
                body,
                footer,
                w,
            )
        });
    }

    fn review_tools(
        &self,
        scope: SaveAckScope,
        generation: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(results) = self
            .service
            .chat_tool_results_for_review(&scope, generation)
        else {
            return;
        };
        let editor = cx.entity();
        let key = Review::Tools(scope.thread_id.clone());
        open_review(key, w, cx, move |d, w, cx| {
            if !editor.read(cx).view.as_ref().is_some_and(|v| {
                v.scope == scope && v.active_run_gen == generation && v.tool_review.is_some()
            }) {
                return d
                    .title("Tool results")
                    .child("This review is no longer open.");
            };
            let mut body = dialog_body("chat-tool-results", w).child(
                "Cloak can’t resume this answer. “Retry save” saves the chat without running the model or tools again.",
            );
            for (name, result) in &results {
                let text = match result.as_deref() {
                    None => {
                        "No result recorded. Check the outcome before requesting this action again."
                    }
                    Some("") => "The tool returned an empty result.",
                    Some(text) => text,
                };
                body = body
                    .child(muted_xs(name.to_owned(), cx))
                    .child(div().text_sm().child(text.to_owned()));
            }
            dialog_shell(
                d,
                "Tool results",
                true,
                body,
                close_review_btn("chat-tool-close", "Close", false),
                w,
            )
        });
    }

    fn waiting(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.view else { return };
        let scope = view.scope.clone();
        let editor = cx.entity();
        let key = Review::Waiting(scope.thread_id.clone());
        open_review(key, w, cx, move |d, w, cx| {
            let this = editor.read(cx);
            let Some(current) = this.view.as_ref().filter(|v| v.scope == scope) else {
                return d
                    .title("Waiting questions")
                    .child("This conversation is no longer open.");
            };
            let mut list = dialog_body("waiting-list", w).gap_3();
            let mut footer = h_flex().gap_2().flex_wrap();
            if let Some(edit) = this
                .editing
                .get(&scope.thread_id)
                .filter(|e| e.scope == scope)
            {
                let latest = current
                    .waiting_items
                    .iter()
                    .find(|it| it.id == edit.item.id);
                let changed = latest.is_none_or(|it| it.rev != edit.item.rev);
                if changed {
                    list = list.child(if let Some(item) = latest {
                        format!(
                            "Changed in another window. Review before replacing.\n\n{}",
                            item.text
                        )
                    } else {
                        "Question removed. You can still copy your edit.".into()
                    });
                }
                list = list.child(
                    Textarea::new(&edit.input)
                        .readonly(cx.global::<Windows>().quitting)
                        .accessibility_id("waiting-text")
                        .aria_label("Edit waiting question")
                        .w_full()
                        .h(px(112.).min(dialog_height(w))),
                );
                let id = scope.thread_id.clone();
                footer = footer.child(
                    Button::new("waiting-edit-cancel")
                        .label("Cancel edit")
                        .on_click(w.listener_for(&editor, move |this, _, _, cx| {
                            this.editing.remove(&id);
                            this.message = None;
                            cx.notify();
                        })),
                );
                if let Some(item) = latest {
                    let (item, owner) = (item.clone(), scope.clone());
                    footer = footer.child(
                        Button::new("waiting-apply")
                            .primary()
                            .label(pick(changed, "Replace reviewed version", "Save question"))
                            .on_click(w.listener_for(&editor, move |this, _, w, cx| {
                                this.apply_question(&owner, &item, w, cx);
                            })),
                    );
                }
            } else {
                if current.waiting_items.is_empty() {
                    list = list.child("No waiting questions.");
                }
                for (ix, item) in current.waiting_items.iter().enumerate() {
                    list = list.child(question_row(&editor, current, ix, item, w));
                }
                footer = footer.child(close_review_btn("waiting-done", "Done", false));
            }
            if let Some(msg) = &this.message {
                list = list.child(danger_text(msg.clone(), cx));
            }
            dialog_shell(d, "Waiting questions", false, list, footer, w)
        });
    }

    fn apply_question(
        &mut self,
        owner: &SaveAckScope,
        item: &WaitingItem,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.showing(owner, cx) {
            return;
        }
        let Some(edit) = self
            .editing
            .get(&owner.thread_id)
            .filter(|e| e.scope == *owner && e.item.id == item.id)
        else {
            return;
        };
        let input = edit.input.read(cx);
        if input.is_composing() {
            return;
        }
        let text = input.value();
        if text.chars().count() > INPUT_MAX_LONG {
            self.message = Some("Shorten the question to 65,536 characters.".into());
            cx.notify();
            return;
        }
        let result = self
            .service
            .chat_edit_waiting_item_scoped(owner, &item.id, item.rev, &text);
        if result.is_ok() {
            self.editing.remove(&owner.thread_id);
        }
        self.message = result.err().map(question_error);
        self.refresh(w, cx);
    }

    fn showing(&self, scope: &SaveAckScope, cx: &App) -> bool {
        !self.locked
            && !cx.global::<Windows>().quitting
            && self.view.as_ref().is_some_and(|v| v.scope == *scope)
            && self
                .service
                .chat_get_thread(&scope.thread_id)
                .is_some_and(|v| v.scope == *scope)
    }
}

fn question_row(
    editor: &Entity<SavedWork>,
    current: &SavedThreadView,
    ix: usize,
    item: &WaitingItem,
    w: &mut Window,
) -> Div {
    let send = item.clone();
    let edit = item.clone();
    let remove = item.clone();
    let for_send = current.scope.clone();
    let for_edit = current.scope.clone();
    let for_remove = current.scope.clone();
    let send_btn = Button::new(("waiting-send", ix))
        .small()
        .label("Send now")
        .disabled(current.thread.run_state.is_active())
        .on_click(w.listener_for(editor, move |this, _, w, cx| {
            if !this.showing(&for_send, cx) {
                return;
            }
            let request = format!("waiting-{}-{}", send.id, send.rev);
            let outcome = this
                .service
                .chat_send_waiting_item_scoped(&for_send, &send.id, send.rev, &request);
            this.message = outcome.err().and_then(start_error);
            if this.message.is_none() {
                close_review(w, cx);
            }
            this.refresh(w, cx);
        }));
    let edit_btn = Button::new(("waiting-edit", ix))
        .small()
        .ghost()
        .label("Edit")
        .on_click(w.listener_for(editor, move |this, _, w, cx| {
            if !this.showing(&for_edit, cx) {
                return;
            }
            let input = cx.new(|cx| TextareaState::new(w, cx).soft_wrap(true).rows(4));
            input.update(cx, |i, cx| i.set_value(edit.text.clone(), w, cx));
            this.editing.insert(
                for_edit.thread_id.clone(),
                QuestionEdit {
                    scope: for_edit.clone(),
                    item: edit.clone(),
                    input: input.clone(),
                },
            );
            this.message = None;
            w.focus(&input.focus_handle(cx), cx);
            cx.notify();
        }));
    let remove_btn = Button::new(("waiting-remove", ix))
        .small()
        .ghost()
        .label("Remove")
        .on_click(w.listener_for(editor, move |this, _, w, cx| {
            if !this.showing(&for_remove, cx) {
                return;
            }
            this.message = this
                .service
                .chat_remove_waiting_item_scoped(&for_remove, &remove.id, remove.rev)
                .err()
                .map(question_error);
            this.refresh(w, cx);
        }));
    let files = current.thread.waiting_attachment_names(&item.id);
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(div().text_sm().child(format!("{}. {}", ix + 1, item.text)))
        .when(!files.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .child(format!("Attached · {}", files.join(" · "))),
            )
        })
        .child(
            h_flex()
                .gap_1()
                .flex_wrap()
                .child(send_btn)
                .child(edit_btn)
                .child(remove_btn),
        )
}

fn dialog_width(w: &Window) -> Pixels {
    (w.viewport_size().width - px(24.)).min(px(490.))
}
fn dialog_height(w: &Window) -> Pixels {
    (w.viewport_size().height - px(184.))
        .max(px(84.))
        .min(px(470.))
}

fn start_error(e: StartTurnError) -> Option<String> {
    Some(match e {
        StartTurnError::DraftConflict(_) => {
            "The draft changed in another window. Review it before sending.".into()
        }
        StartTurnError::WaitingConflict(_) => {
            "This question changed or was removed. Nothing was sent.".into()
        }
        StartTurnError::Busy => {
            "An answer is already in progress. You can queue this question.".into()
        }
        StartTurnError::NotFound => "This conversation is no longer available.".into(),
        StartTurnError::EmptyPrompt => "Type a message first.".into(),
        StartTurnError::Storage(_) => {
            "Couldn’t save this message. Review the conversation before trying again.".into()
        }
        // The live review card clears in both windows when either one resolves it.
        StartTurnError::AwaitingDisclosure(_) => return None,
        StartTurnError::Rejected(reason) => reason,
    })
}

fn question_error(e: WaitingItemError) -> String {
    match e {
        WaitingItemError::EmptyText => "Type a question first.",
        WaitingItemError::NotFound => "This conversation is no longer available.",
        WaitingItemError::Conflict(_) => {
            "This question changed or was removed. Check the latest version."
        }
    }
    .into()
}

// Use the same attachment list and warnings in the main window and pop-out.
fn attachment_list(
    view: &SavedThreadView,
    files_disabled: bool,
    w: &Window,
    cx: &mut Context<SavedWork>,
) -> impl IntoElement {
    let attachments = &view.thread.attachments;
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for att in attachments {
        *totals.entry(att.filename.to_ascii_lowercase()).or_insert(0) += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings: Vec<String> = attachments
        .iter()
        .filter_map(|att| {
            att.warning
                .as_ref()
                .map(|w| format!("{} · {w}", middle_truncate(&att.filename, 24)))
        })
        .collect();
    let agent = view.thread.mode == cloak_desktop_service::ChatMode::Agent;
    if agent {
        // Count the same escaped JSON as dispatch, including the fixed-width SHA-256.
        const LIMIT: usize = 32 * 1024;
        let mut bytes = 2;
        for att in attachments.iter().filter(|a| a.supported) {
            let name = att.filename.rsplit(['/', '\\']).next().unwrap_or_default();
            let text = att.text_content.as_deref().unwrap_or_default();
            if text.is_empty() {
                if att.warning.is_none() {
                    warnings.push(format!("{} · no readable text", middle_truncate(name, 20)));
                }
            } else if att.warning.is_some()
                || text.len() as u64 != att.byte_len
                || name.to_ascii_lowercase().ends_with(".pdf")
                || text.starts_with("%PDF-")
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            {
                warnings.push(format!(
                    "{} · needs complete UTF-8 text",
                    middle_truncate(name, 20)
                ));
            }
            if att.byte_len > LIMIT as u64 {
                bytes = LIMIT + 1;
            } else if bytes <= LIMIT {
                bytes += usize::from(bytes > 2) + serde_json::json!({
                    "basename": name, "sha256": "0".repeat(64), "bytes": att.byte_len, "text": text
                })
                .to_string()
                .len();
            }
        }
        if bytes > LIMIT {
            warnings.push(
                "Over Agent’s 32 KiB limit with file details. Remove files or shorten the text."
                    .into(),
            );
        }
    }
    let chips = h_flex()
        .w_full()
        .gap_1()
        .flex_wrap()
        .children(attachments.iter().map(|att| {
            let aid = att.id.clone();
            let scope = view.scope.clone();
            let rev = view.draft_rev;
            let key = att.filename.to_ascii_lowercase();
            let ord = {
                let c = seen.entry(key.clone()).or_insert(0);
                *c += 1;
                *c
            };
            let base = middle_truncate(
                &att.filename,
                if agent {
                    14
                } else if att.supported {
                    24
                } else {
                    20
                },
            );
            let name = if totals.get(&key).copied().unwrap_or(0) > 1 {
                format!("{base} #{ord}")
            } else {
                base
            };
            let label = if att.supported {
                let limit = match (att.text_content.is_none(), att.warning.as_deref()) {
                    (true, Some(w)) if w.contains("Local MP4 video") => " · local video",
                    (true, Some(w)) if w.contains("Local image") => " · local vision",
                    (true, Some(w)) if w.contains("cannot read pixels") => " · image not sent",
                    (_, Some(w)) if w.contains("Truncated") => " · truncated",
                    (_, Some(_)) => " · limited",
                    _ => "",
                };
                format!("{name} ({}){limit} ×", format_bytes(att.byte_len))
            } else {
                format!("{name} · unavailable ×")
            };
            let mut b = Button::new(format!("chat-att-{}", att.id))
                .xsmall()
                .label(label)
                .tooltip(format!("Remove {}", att.filename))
                .disabled(files_disabled)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if !this.showing(&scope, cx) {
                        return;
                    }
                    this.message = this
                        .service
                        .workspace_remove_attachment_scoped(&scope, rev, &aid)
                        .err();
                    this.refresh(w, cx);
                }));
            b = if att.supported { b.ghost() } else { b.danger() };
            b
        }));
    v_flex()
        .id("chat-attachment-list")
        .w_full()
        .gap_1()
        .max_h((w.viewport_size().height * 0.2).min(px(132.)))
        .overflow_y_scroll()
        .child(chips)
        .when(agent, |el| {
            el.child(muted_xs("Read-only copy · for this turn", cx))
        })
        .when(!warnings.is_empty(), |el| {
            el.child(muted_xs(warnings.join(" · "), cx).w_full())
        })
}

impl Render for SavedWork {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = h_flex()
            .id("chat-saved-work")
            .min_w_0()
            .w_full()
            .gap_2()
            .flex_wrap()
            .text_xs()
            .text_color(cx.theme().muted_foreground);
        let Some(v) = &self.view else {
            return v_flex().w_full().into_any_element();
        };
        let running = v.thread.run_state.is_active();
        let tight = w.viewport_size().width < cx.theme().font_size * 28.;
        if self.compact_input != tight {
            self.compact_input = tight;
            self.input.update(cx, |input, cx| {
                input.set_auto_grow(1, if tight { 2 } else { 6 }, cx);
            });
        }
        let can_stop = v.thread.can_stop();
        let stack = can_stop && tight;
        let tid = v.scope.thread_id.clone();
        let generation = v.thread.active_run_generation;
        let active_edit = self
            .editing
            .get(&self.thread_id)
            .is_some_and(|edit| edit.scope == v.scope);
        let (field, send) = if self.secondary {
            ("popout-chat-draft-input", "popout-chat-send-btn")
        } else {
            ("chat-draft-input", "chat-send-btn")
        };
        let quitting = cx.global::<Windows>().quitting;
        let conflict = self.edits.get(&self.thread_id).is_some_and(|e| e.conflict);
        let for_send = v.scope.clone();
        let text = self.displayed.clone();
        let rev = v.draft_rev;
        let for_waiting = v.scope.clone();
        let for_stop = v.scope.clone();
        let failed = save_failed(v);
        let last = v.thread.messages.last().and_then(|m| m.completion_status);
        let same_text = conflict && self.displayed.as_ref() == v.draft;
        let input = self.input.read(cx);
        let status = if conflict {
            pick(same_text, "Draft changed", "Two drafts")
        } else if failed {
            "Save failed"
        } else if self.temporary_only {
            "Temporary · Paranoid Mode"
        } else if !v.thread.saved {
            "Temporary chat"
        } else if self.edits.contains_key(&self.thread_id)
            || input.is_composing()
            || input.value() != self.displayed
            || v.has_pending_save
        {
            "Saving…"
        } else {
            "Saved"
        };
        let mut status = match last {
            Some(MessageCompletionStatus::Interrupted) if !running => {
                format!("Interrupted · {status}")
            }
            _ if v.thread.run_state == AgentRunState::Stopped
                || (v.thread.run_state == AgentRunState::Ready
                    && last == Some(MessageCompletionStatus::Stopped)) =>
            {
                format!("Stopped · {status}")
            }
            _ => status.to_owned(),
        };
        if conflict && failed {
            status.push_str(" · Save failed");
        }
        let count = v.waiting_items.len();
        bar = bar
            .child(
                LiveRegion::new("draft-status", format!("{status}. {count} waiting."))
                    .absolute()
                    .size_0()
                    .overflow_hidden(),
            )
            .child(
                div()
                    .when(failed || conflict, |d| d.text_color(cx.theme().danger))
                    .child(status),
            );
        if conflict {
            bar = bar.child(
                Button::new("draft-compare")
                    .xsmall()
                    .label(if same_text { "Review" } else { "Compare" })
                    .on_click(cx.listener(|this, _, w, cx| this.compare(w, cx))),
            );
        }
        if failed {
            let owner = v.scope.clone();
            bar = bar.child(
                Button::new("draft-retry")
                    .xsmall()
                    .label("Retry save")
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if !this.showing(&owner, cx) {
                            return;
                        }
                        let _ = this.service.chat_retry_save_scoped(&owner);
                        this.refresh(w, cx);
                    })),
            );
        }
        if v.tool_review.is_some() {
            let owner = v.scope.clone();
            bar = bar.child(
                Button::new("chat-tool-results-open")
                    .xsmall()
                    .label("View tool results")
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.showing(&owner, cx) {
                            this.review_tools(owner.clone(), generation, w, cx);
                        }
                    })),
            );
        }
        if count > 0 || active_edit {
            bar = bar.child(
                Button::new("waiting-open")
                    .xsmall()
                    .ghost()
                    .label(if active_edit {
                        "Resume edit".into()
                    } else {
                        format!("{} waiting", cloak_ui_kit::format_thousands(count as u64))
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.showing(&for_waiting, cx) {
                            this.waiting(w, cx);
                        }
                    })),
            );
        }
        if let Some(msg) = &self.message {
            bar = bar.child(div().min_w_0().child(end_truncate(msg, 240)));
        }
        let actions = h_flex()
            .when(stack, |row| row.w_full().justify_end())
            .gap_1()
            .items_center()
            .child(
                Button::new(send)
                    .small()
                    .when(tight, |b| b.xsmall())
                    .primary()
                    .label(if running { "Queue" } else { "Send" })
                    .tooltip("Enter to submit · Shift+Enter for a new line")
                    .disabled(
                        quitting
                            || self.displayed.trim().is_empty()
                            || self.submits.contains_key(&tid),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if !this.showing(&for_send, cx) {
                            return;
                        }
                        let changed = this.input.read(cx).value() != text
                            || this.view.as_ref().is_none_or(|v| {
                                v.draft_rev != rev || running != v.thread.run_state.is_active()
                            });
                        if changed {
                            this.message = Some(
                                "The draft or reply changed. Review it before sending.".into(),
                            );
                            cx.notify();
                            return;
                        }
                        this.send(w, cx);
                    })),
            )
            .when(can_stop, |row| {
                let sky_gate = self
                    .service
                    .skycloak_snapshot()
                    .active_pacing_gates
                    .into_iter()
                    .find(|g| g.thread_id == tid && g.run_gen == generation);
                row.when_some(sky_gate, |row, gate| {
                    let is_paused =
                        matches!(gate.state, cloak_core::skycloak::PacingState::Paused { .. });
                    let tid_pace = tid.clone();
                    let for_pace = for_stop.clone();
                    row.child(
                        Button::new("chat-skycloak-pace")
                            .small()
                            .when(tight, |b| b.xsmall())
                            .ghost()
                            .label(if is_paused { "Resume" } else { "Pause" })
                            .tooltip("Skycloak Guide: pause or resume before the next model step")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if !this.showing(&for_pace, cx) || this.locked {
                                    return;
                                }
                                let res = if is_paused {
                                    this.service
                                        .skycloak_resume_thread(&tid_pace, Some(generation))
                                } else {
                                    this.service.skycloak_pause_thread(
                                        &tid_pace,
                                        Some(generation),
                                        "Paused from Chat",
                                    )
                                };
                                this.message = Some(match res {
                                    Ok(_) if is_paused => "Resumed supervised task.".into(),
                                    Ok(_) => {
                                        "Pausing before the next model step (Skycloak Guide)."
                                            .into()
                                    }
                                    Err(err) => err.to_string(),
                                });
                                this.refresh(w, cx);
                            })),
                    )
                })
                .child(
                    Button::new("chat-stop-run")
                        .small()
                        .when(tight, |b| b.xsmall())
                        .danger()
                        .label("Stop")
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if this.showing(&for_stop, cx) {
                                this.stop(&tid, generation, w, cx)
                            }
                        })),
                )
            });
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .when_some(v.tool_review.as_ref(), |el, hint| {
                let review = format!("Needs review · {hint}");
                el.child(
                    LiveRegion::new("chat-tool-status", review.clone())
                        .absolute()
                        .size_0()
                        .overflow_hidden(),
                )
                .child(
                    div()
                        .id("chat-tool-review")
                        .w_full()
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child(review),
                )
            })
            .when(!v.thread.attachments.is_empty(), |el| {
                let disabled = self.attachment_target(&v.thread, cx).is_none();
                el.child(attachment_list(v, disabled, w, cx))
            })
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .when(stack, |row| row.flex_col().gap_1())
                    .child(
                        Textarea::new(&self.input)
                            .readonly(quitting)
                            .accessibility_id(field)
                            .aria_label(if running {
                                "Queue a question"
                            } else {
                                "Message"
                            })
                            .min_w_0()
                            .when(tight, |e| e.small())
                            .map(|e| if stack { e.w_full() } else { e.flex_1() }),
                    )
                    .child(actions),
            )
            .child(bar)
            .into_any_element()
    }
}

impl SavedWork {
    /// Keep the editor in memory at lock if it is the only owner of an edit.
    pub(crate) fn has_local_work(&self, cx: &App) -> bool {
        !self.edits.is_empty()
            || self.writing.is_some()
            || self.input.read(cx).is_composing()
            || self.input.read(cx).value() != self.displayed
            || self.editing.values().any(|edit| edit.changed(cx))
    }

    /// A pending write closes the window from its completion unless another edit intervenes.
    pub(crate) fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.prepare_close(CloseIntent::Close, w, cx)
    }

    pub(super) fn close_for_dock(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.prepare_close(CloseIntent::Dock, w, cx)
    }

    fn prepare_close(
        &mut self,
        intent: CloseIntent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.closing = None;
        self.capture(w, cx);
        if cx.global::<Windows>().quitting {
            return false;
        }
        if let Some(&handle) = cx.global::<Windows>().review.get(&Review::Quit) {
            let open = if handle == self.window {
                w.has_active_dialog(cx)
            } else {
                handle
                    .update(cx, |_, w, cx| w.has_active_dialog(cx))
                    .unwrap_or(false)
            };
            if open {
                return false;
            }
            cx.global_mut::<Windows>().review.remove(&Review::Quit);
        }
        if intent == CloseIntent::Close
            && !cloak_platform::PlatformCapabilities::current().supports_dock_reopen_without_windows
            && cx.windows().len() == 1
        {
            request_quit(self.service.clone(), cx);
            return false;
        }
        if self.locked {
            return !self.has_local_work(cx);
        }
        if self.input.read(cx).is_composing() {
            return false;
        }
        if self.editing.values().any(|e| e.changed(cx)) {
            self.message = Some("Finish or cancel your question edit before closing.".into());
            cx.notify();
            return false;
        }
        if let Some(e) = self.edits.values().find(|e| e.conflict) {
            self.message = Some("Compare drafts before closing.".into());
            if e.scope.thread_id == self.thread_id {
                self.compare(w, cx);
            }
            cx.notify();
            return false;
        }
        if self
            .service
            .chat_get_thread(&self.thread_id)
            .as_ref()
            .is_some_and(save_failed)
        {
            self.message = Some("Retry the save or use Quit for recovery options.".into());
            self.refresh(w, cx);
            return false;
        }
        if self.writing.is_some() || !self.edits.is_empty() {
            self.closing = Some(intent);
            self.write_next(w, cx);
            return false;
        }
        true
    }

    pub(crate) fn set_saved(
        &mut self,
        tid: &str,
        saved: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked
            || self.temporary_only
            || self.thread_id != tid
            || cx.global::<Windows>().quitting
        {
            return;
        }
        if saved {
            self.message = self
                .service
                .chat_set_saved(tid, true)
                .err()
                .map(|_| "Couldn’t save this chat.".into());
            self.refresh(w, cx);
            self.sync(w, cx);
        } else {
            self.confirm_removal(tid, false, w, cx);
        }
    }

    pub(crate) fn delete(&mut self, tid: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.confirm_removal(tid, true, w, cx);
    }

    fn confirm_removal(&mut self, tid: &str, delete: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.locked {
            return;
        }
        let Some(initial) = self.service.chat_get_thread(tid) else {
            return;
        };
        let editor = cx.entity();
        let removal = cx.new(|_| (initial, false));
        let error = cx.new(|_| None::<String>);
        self.message = None;
        let key = Review::Removal(tid.to_owned());
        open_review(key, w, cx, move |d, w, cx| {
            let (review, files_checked) = removal.read(cx);
            let uncertain = delete && !review.unresolved_op_ids.is_empty();
            let apply = |action| {
                let review = review.clone();
                let error = error.clone();
                w.listener_for(&editor, move |this, _, w, cx| {
                    let result = this.finish_removal(&review, delete, action, w, cx);
                    error.update(cx, |msg, _| *msg = result.err().map(String::from));
                    cx.notify();
                })
            };
            let label = match (delete, uncertain) {
                (false, _) => "Turn off history",
                (true, false) => "Delete chat",
                (true, true) => "Delete chat, keep recovery",
            };
            let mut actions = h_flex()
                .gap_2()
                .flex_wrap()
                .child(close_review_btn("chat-remove-cancel", "Cancel", true))
                .child(
                    Button::new("chat-remove-confirm")
                        .danger()
                        .label(label)
                        .on_click(apply(DeleteThreadAction::KeepRecoveryRecord)),
                );
            let mut body = dialog_body("remove-chat-body", w)
                .child(div().text_sm().child(review.thread.title.clone()))
                .child(pick(
                    delete,
                    "Remove this chat, its draft and waiting questions from this device?",
                    "Messages, waiting questions and drafts will stay in this session only.",
                ));
            if *files_checked {
                body = body.child(pick(
                    uncertain,
                    "Files checked. Some changes still need review.",
                    "Files checked. No changes need recovery.",
                ));
            }
            if uncertain {
                let (scope, ids, removal, failure) = (
                    review.scope.clone(),
                    review.unresolved_op_ids.clone(),
                    removal.clone(),
                    error.clone(),
                );
                actions = actions.child(
                    Button::new("chat-remove-check-files")
                        .label("Check files")
                        .on_click(w.listener_for(&editor, move |this, _, _, cx| {
                            if this.locked {
                                return;
                            }
                            let tid = &scope.thread_id;
                            let message = if let Err(e) = this
                                .service
                                .workspace_reconcile_uncertain_review_for_thread(tid, &ids)
                            {
                                Some(format!("Couldn’t check files. {e}"))
                            } else if let Some(latest) = this
                                .service
                                .chat_get_thread(tid)
                                .filter(|v| v.scope == scope)
                            {
                                // A file check must not approve edits made in another window.
                                removal.update(cx, |(review, files_checked), _| {
                                    review.unresolved_op_ids = latest.unresolved_op_ids;
                                    Arc::make_mut(&mut review.thread).review_state =
                                        latest.thread.review_state.clone();
                                    *files_checked = true;
                                });
                                None
                            } else {
                                Some(
                                    "This chat changed. Close this dialog and review it again."
                                        .into(),
                                )
                            };
                            failure.update(cx, |msg, _| *msg = message);
                            cx.notify();
                        })),
                );
                body =
                    body.child("Keep the recovery record to review uncertain file changes later.");
                if let Some(details) = review
                    .thread
                    .review_state
                    .as_ref()
                    .and_then(|state| state.uncertain_summary())
                {
                    body = body
                        .child(div().text_sm().child("Last recorded file checks"))
                        .child(div().text_sm().child(details));
                }
                body = body.children(
                    review
                        .unresolved_op_ids
                        .iter()
                        .map(|id| div().text_xs().child(id.clone())),
                );
                actions = actions.child(
                    Button::new("chat-remove-evidence")
                        .ghost()
                        .label("Delete chat and recovery")
                        .on_click(apply(DeleteThreadAction::DiscardRecoveryRecord)),
                );
            }
            if let Some(msg) = error.read(cx).clone() {
                body = body.child(danger_text(msg, cx));
            }
            dialog_shell(
                d,
                pick(delete, "Delete conversation?", "Turn off saved history?"),
                true,
                body,
                actions,
                w,
            )
        });
    }

    fn finish_removal(
        &mut self,
        review: &SavedThreadView,
        delete: bool,
        action: DeleteThreadAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let tid = &review.scope.thread_id;
        let current = self.service.chat_get_thread(tid);
        if self.locked
            || cx.global::<Windows>().quitting
            || current.as_ref().is_none_or(|v| !same_version(v, review))
        {
            return Err("This chat changed. Close this dialog and review it again.");
        }
        let unsent = live_editors(cx).iter().any(|editor| {
            let e = if editor.entity_id() == cx.entity_id() {
                &*self
            } else {
                editor.read(cx)
            };
            e.edits.contains_key(tid)
                || e.submits.contains_key(tid)
                || e.editing.get(tid).is_some_and(|edit| edit.changed(cx))
                || (&e.thread_id == tid
                    && (e.input.read(cx).is_composing() || e.input.read(cx).value() != e.displayed))
        });
        if unsent {
            return Err("Finish the open edits in both windows, then try again.");
        }
        if !delete {
            self.message = match self.service.chat_set_saved(tid, false) {
                Ok(view) if view.thread.saved || save_failed(&view) => {
                    Some("Couldn’t remove the saved copy. Retry when storage is available.".into())
                }
                Err(_) => Some("Couldn’t change chat history.".into()),
                Ok(_) => None,
            };
            self.refresh(w, cx);
            close_review(w, cx);
            return Ok(());
        }
        let policy = DeleteThreadPolicy {
            reviewed_op_ids: review.unresolved_op_ids.clone(),
            action,
        };
        let next = self
            .service
            .chat_delete_thread(tid, policy)
            .map_err(|e| match e {
                DeleteThreadError::Storage(_) => {
                    "Couldn’t remove the chat. Check your storage and try again."
                }
                DeleteThreadError::NotFound => "This chat was already removed.",
                DeleteThreadError::UnreviewedOperations { .. } => {
                    "File recovery changed. Review the latest details."
                }
            })?;
        self.forget(tid);
        super::popout::close_popout_for_thread(tid, cx);
        self.bind(&next.active_thread_id, w, cx);
        close_review(w, cx);
        Ok(())
    }
}

fn same_thread(a: &SaveAckScope, b: &SaveAckScope) -> bool {
    a.workspace_id == b.workspace_id && a.thread_id == b.thread_id && a.thread_gen == b.thread_gen
}

fn same_edit(view: &SavedThreadView, old: &SavedThreadView) -> bool {
    view.scope == old.scope
        && view.content_rev == old.content_rev
        && view.draft_rev == old.draft_rev
        && view.stream_seq == old.stream_seq
        && view.active_run_gen == old.active_run_gen
}

fn same_version(view: &SavedThreadView, old: &SavedThreadView) -> bool {
    same_edit(view, old)
        && view.latest_snapshot_seq == old.latest_snapshot_seq
        && view.thread.saved == old.thread.saved
        && view.thread.title == old.thread.title
        && view.thread.messages == old.thread.messages
        && view.thread.attachments == old.thread.attachments
        && view.thread.review_state == old.thread.review_state
        && view.tool_review == old.tool_review
        && view.draft == old.draft
        && view.waiting_items == old.waiting_items
        && view.unresolved_op_ids == old.unresolved_op_ids
}

fn save_failed(v: &SavedThreadView) -> bool {
    v.last_save_error.is_some()
}

// Voluntary Quit is a decision about every window, including conversations no
// longer on screen. A window close only detaches the editor that is closing.
#[derive(Default)]
struct Unwritten {
    conversations: BTreeMap<String, SavedThreadView>,
    local: Vec<(String, &'static str, String)>,
    missing: Vec<String>,
}

impl Unwritten {
    fn is_empty(&self) -> bool {
        self.local.is_empty() && self.conversations.is_empty() && self.missing.is_empty()
    }

    // Retrying a write changes the storage sequence and possibly the error.
    // Those details don't change the work the user agreed to discard.
    fn same_work(&self, reviewed: &Self) -> bool {
        self.local == reviewed.local
            && self.missing == reviewed.missing
            && self.conversations.len() == reviewed.conversations.len()
            && self.conversations.iter().all(|(id, view)| {
                reviewed
                    .conversations
                    .get(id)
                    .is_some_and(|old| same_version(view, old))
            })
    }

    // Recheck without writing. Another thread may have started failing while
    // the user reviewed the previous list.
    fn add_pending(&mut self, service: &DesktopService) {
        for target in service.chat_pending_save_targets() {
            self.include(service, &target.thread_id);
        }
    }

    fn include(&mut self, service: &DesktopService, id: &str) {
        if self.conversations.contains_key(id) || self.missing.iter().any(|key| key == id) {
            return;
        }
        if let Some(view) = service.chat_get_thread(id) {
            self.conversations.insert(id.to_owned(), view);
        } else {
            self.missing.push(id.to_owned());
        }
    }

    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut text = String::from("Cloak · Unsaved conversations\n");
        for (id, v) in &self.conversations {
            let _ = writeln!(text, "\n{} · {id}\n", v.thread.title);
            for msg in v.thread.messages.iter() {
                let _ = writeln!(
                    text,
                    "{}{}\n{}\n",
                    msg.role,
                    match msg.completion_status {
                        Some(MessageCompletionStatus::Interrupted) => " (interrupted)",
                        Some(MessageCompletionStatus::Stopped) => " (stopped)",
                        None if msg.streaming => " (partial)",
                        None => "",
                    },
                    msg.content
                );
            }
            for (i, item) in v.waiting_items.iter().enumerate() {
                let _ = writeln!(text, "Waiting question {}\n{}\n", i + 1, item.text);
            }
            let _ = writeln!(text, "Draft\n{}\n", v.draft);
        }
        for (id, kind, body) in &self.local {
            let _ = writeln!(text, "\n{kind} · {id}\n{body}\n");
        }
        for id in &self.missing {
            let _ = writeln!(
                text,
                "\nConversation {id} was unavailable and could not be included."
            );
        }
        text
    }
}

fn live_editors(cx: &App) -> Vec<Entity<SavedWork>> {
    cx.try_global::<Windows>()
        .map(|windows| {
            windows
                .editors
                .iter()
                .filter_map(WeakEntity::upgrade)
                .collect()
        })
        .unwrap_or_default()
}

fn collect_editors(cx: &mut App, drain: bool) -> (bool, Unwritten) {
    let mut waiting = false;
    let mut issues = Unwritten::default();
    for editor in live_editors(cx) {
        let handle = editor.read(cx).window;
        let _ = handle.update(cx, |_, w, cx| {
            editor.update(cx, |e, cx| {
                if drain {
                    e.closing = None;
                    e.submits.clear();
                    if !e.locked {
                        e.sync(w, cx);
                    }
                }
                waiting |= e.writing.is_some();
                if e.input.read(cx).is_composing() || e.input.read(cx).value() != e.displayed {
                    issues.local.push((
                        e.thread_id.clone(),
                        "Unfinished text",
                        e.input.read(cx).value().to_string(),
                    ));
                }
                for (id, edit) in &e.edits {
                    if !drain || edit.conflict || e.locked {
                        issues
                            .local
                            .push((id.clone(), "Window draft", edit.text.clone()));
                    }
                }
                for edit in e.editing.values().filter(|edit| edit.changed(cx)) {
                    issues.local.push((
                        edit.scope.thread_id.clone(),
                        "Unfinished waiting question",
                        edit.input.read(cx).value().to_string(),
                    ));
                }
            })
        });
    }
    (waiting, issues)
}

pub fn request_quit(service: DesktopService, cx: &mut App) {
    cx.defer(move |cx| {
        if cx.default_global::<Windows>().quitting
            || focus_existing_review(&Review::Quit, None, None, cx)
        {
            return;
        }
        settle(service, None, cx);
    });
}

fn settle(service: DesktopService, discard: Option<Rc<Unwritten>>, cx: &mut App) {
    cx.global_mut::<Windows>().quitting = true;
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        let mut attempts = BTreeMap::<String, (SavedThreadView, bool)>::new();
        loop {
            let mut targets = Vec::new();
            let done = cx.update(|cx| {
                let (writing, mut issues) = collect_editors(cx, discard.is_none());
                if writing {
                    return false;
                }
                // Drain each pending revision once. An unrelated new edit must
                // not restart a failed write or turn discard into another save.
                for mut target in service.chat_pending_save_targets() {
                    let id = &target.thread_id;
                    let Some(view) = service.chat_get_thread(id) else {
                        issues.missing.push(id.clone());
                        continue;
                    };
                    if discard.is_none()
                        && attempts
                            .get(id)
                            .is_none_or(|(old, _)| !same_edit(&view, old))
                    {
                        target.target_snapshot_seq = view.latest_snapshot_seq;
                        attempts.insert(id.clone(), (view, false));
                        targets.push(target);
                    } else {
                        issues.conversations.insert(id.clone(), view);
                    }
                }
                if !targets.is_empty() {
                    return false;
                }
                for (id, (attempt, saved)) in &attempts {
                    if !saved
                        && service
                            .chat_get_thread(id)
                            .is_none_or(|v| same_edit(&v, attempt))
                    {
                        issues.include(&service, id);
                    }
                }
                for (id, _, _) in issues.local.clone() {
                    issues.include(&service, &id);
                }
                if issues.is_empty() || discard.as_ref().is_some_and(|old| issues.same_work(old)) {
                    if !cfg!(test) {
                        cx.quit();
                    }
                    return true;
                }
                cx.global_mut::<Windows>().quitting = false;
                cx.refresh_windows();
                let active = cx.active_window();
                let mut windows = live_editors(cx);
                windows.sort_by_key(|editor| {
                    let e = editor.read(cx);
                    (e.secondary && e.locked, Some(e.window) != active)
                });
                let review = Rc::new(issues);
                for editor in windows {
                    let handle = editor.read(cx).window;
                    if handle
                        .update(cx, |_, w, cx| {
                            w.activate_window();
                            quit_dialog(service.clone(), review.clone(), discard.is_some(), w, cx);
                        })
                        .is_ok()
                    {
                        return true;
                    }
                }
                // A tray quit can arrive with no window. Reopen through the
                // shell so it can offer recovery without discarding work.
                crate::workspace::dispatch_tray_action_on_app(cloak_platform::TrayAction::Quit, cx);
                true
            });
            if done {
                break;
            }
            if targets.is_empty() {
                // Let the editors finish their asynchronous writes.
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
            } else {
                let svc = service.clone();
                let results = cx
                    .background_executor()
                    .spawn(async move { svc.chat_flush_pending_saves(&targets) })
                    .await;
                for result in results {
                    if let Some((attempt, saved)) = attempts.get_mut(&result.thread_id) {
                        *saved =
                            result.ok && result.target_snapshot_seq == attempt.latest_snapshot_seq;
                    }
                }
            }
        }
    })
    .detach();
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Choice {
    #[default]
    Review,
    Copy,
    Discard,
}

fn quit_dialog(
    service: DesktopService,
    items: Rc<Unwritten>,
    changed: bool,
    w: &mut Window,
    cx: &mut App,
) {
    let choice = cx.new(|_| Choice::Review);
    let status = cx.new(|_| String::new());
    let who = w.window_handle();
    open_review(Review::Quit, w, cx, move |dialog, w, cx| {
        let locked = !service.snapshot().is_ok_and(|s| !s.locked);
        let stage = *choice.read(cx);
        let choose = |next| {
            let choice = choice.clone();
            let service = service.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                if next == Choice::Copy && !service.snapshot().is_ok_and(|s| !s.locked) {
                    return;
                }
                choice.update(cx, |choice, _| *choice = next);
                cx.refresh_windows();
            }
        };
        let act = |discard: bool| {
            let items = items.clone();
            let service = service.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                close_review(w, cx);
                let service = service.clone();
                let previous = discard.then(|| items.clone());
                cx.defer(move |cx| settle(service, previous, cx));
            }
        };
        let mut actions = wrap_bar().w_auto();
        let mut body = dialog_body("quit-details", w).text_sm();
        let title = match stage {
            Choice::Review => {
                if changed {
                    body = body.child("The work changed. Review it again before discarding.");
                }
                if !items.local.is_empty() {
                    body = body.child("An edit is still open. Cancel quit to finish it.");
                }
                if !locked {
                    body = body.children(items.conversations.values().map(|v| {
                        div().child(format!(
                            "{} · {}",
                            end_truncate(&v.thread.title, 84),
                            pick(save_failed(v), "Save failed", "Unsaved work")
                        ))
                    }));
                }
                if !items.missing.is_empty() {
                    body = body.child("A conversation is no longer available.");
                }
                if items.conversations.values().any(save_failed) {
                    body = body.child("Cloak couldn’t finish updating storage. Check free space and folder permissions, then retry.");
                }
                if locked {
                    body = body.child("Unlock Cloak to review your work or save a copy.");
                }
                if !status.read(cx).is_empty() {
                    body = body.child(status.read(cx).clone());
                }
                actions = actions
                    .child(close_review_btn("quit-cancel", "Cancel quit", false))
                    .when(!locked, |row| {
                        row.child(
                            Button::new("quit-copy")
                                .label("Save a copy…")
                                .on_click(choose(Choice::Copy)),
                        )
                    })
                    .when(
                        !locked
                            && items
                                .conversations
                                .values()
                                .any(|v| save_failed(v) || v.has_pending_save),
                        |row| {
                            row.child(
                                Button::new("quit-retry")
                                    .label("Retry save")
                                    .primary()
                                    .on_click(act(false)),
                            )
                        },
                    )
                    .child(
                        Button::new("quit-discard")
                            .ghost()
                            .label("Quit without saving…")
                            .on_click(choose(Choice::Discard)),
                    );
                "Unsaved work"
            }
            Choice::Discard => {
                body = body
                    .child("Unsaved drafts, waiting questions and partial replies will be lost.")
                    .child("If removing history failed, a saved copy may remain on this device.");
                actions = actions
                    .child(
                        Button::new("discard-back")
                            .label("Back")
                            .on_click(choose(Choice::Review)),
                    )
                    .child(
                        Button::new("discard-confirm")
                            .danger()
                            .label("Discard changes and quit")
                            .on_click(act(true)),
                    );
                "Discard unsaved work?"
            }
            Choice::Copy => {
                let home = std::env::home_dir().unwrap_or_else(|| service.data_dir());
                let downloads = home.join("Downloads");
                let filename = format!(
                    "Cloak recovery {}.txt",
                    chrono::Utc::now().format("%Y-%m-%d %H%M%S")
                );
                let save = |path: Option<std::path::PathBuf>| {
                    let (service, work, choice, status, home, filename) = (
                        service.clone(),
                        items.clone(),
                        choice.clone(),
                        status.clone(),
                        home.clone(),
                        filename.clone(),
                    );
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        if !service.snapshot().is_ok_and(|s| !s.locked) {
                            return;
                        }
                        let picker = path
                            .is_none()
                            .then(|| cx.prompt_for_new_path(&home, Some(&filename)));
                        let (to, service, work, choice, status) = (
                            path.clone(),
                            service.clone(),
                            work.clone(),
                            choice.clone(),
                            status.clone(),
                        );
                        cx.spawn(async move |cx| {
                            let path = match picker {
                                Some(rx) => rx.await.ok().and_then(Result::ok).flatten(),
                                None => to,
                            };
                            let Some(path) = path else { return };
                            let result = copy_reviewed(&service, &work, who, path, cx).await;
                            cx.update(|cx| {
                                status.update(cx, |s, _| *s = result.into());
                                choice.update(cx, |c, _| *c = Choice::Review);
                                cx.refresh_windows();
                            });
                        })
                        .detach();
                    }
                };
                body = body.child(
                    "Anyone with the file can read these chats, drafts and waiting questions.",
                );
                actions = actions
                    .child(
                        Button::new("copy-back")
                            .label("Back")
                            .on_click(choose(Choice::Review)),
                    )
                    .child(
                        Button::new("copy-choose")
                            .label("Choose location…")
                            .disabled(locked)
                            .on_click(save(None)),
                    )
                    .when(downloads.is_dir(), |row| {
                        row.child(
                            Button::new("copy-downloads")
                                .primary()
                                .label("Save in Downloads")
                                .disabled(locked)
                                .on_click(save(Some(downloads.join(&filename)))),
                        )
                    });
                "Save a plain text copy?"
            }
        };
        dialog_shell(dialog, title, false, body, actions, w)
            .entrance(gpui_kit::component::dialog::DialogEntrance::None)
    });
}

async fn copy_reviewed(
    service: &DesktopService,
    reviewed: &Unwritten,
    window: AnyWindowHandle,
    path: std::path::PathBuf,
    cx: &mut AsyncApp,
) -> &'static str {
    // The other window can still be edited while a system file picker is open.
    let current = cx.update(|cx| {
        if cx.global::<Windows>().review.get(&Review::Quit) != Some(&window)
            || !service.snapshot().is_ok_and(|s| !s.locked)
        {
            return false;
        }
        let (writing, mut latest) = collect_editors(cx, false);
        if writing {
            return false;
        }
        latest.add_pending(service);
        for id in reviewed.conversations.keys().chain(&reviewed.missing) {
            latest.include(service, id);
        }
        latest.same_work(reviewed)
    });
    if !current {
        return "The work changed. Select Retry to review the latest changes before copying.";
    }
    let text = reviewed.text();
    if smol::unblock(move || save_copy(&path, &text)).await.is_ok() {
        "Text copy saved. This doesn’t change what’s saved in Cloak."
    } else {
        "Couldn’t create the copy. Choose a new filename in a writable folder."
    }
}

fn save_copy(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

gpui_kit::actions!(cloak, [CloseWindow, QuitCloak, ShowSettings]);

pub fn install_window_actions(service: DesktopService, cx: &mut App) {
    use MenuItem as Item;
    use gpui_kit::component::input as edit;
    let shortcut = |key: &str, action: Box<dyn Action>| {
        KeyBinding::load(key, action, None, false, None, cx).expect("standard platform shortcut")
    };
    let bindings = [
        shortcut("secondary-,", Box::new(ShowSettings)),
        shortcut("secondary-w", Box::new(CloseWindow)),
        shortcut("secondary-q", Box::new(QuitCloak)),
    ];
    cx.bind_keys(bindings);
    cx.on_action(move |_: &QuitCloak, cx| request_quit(service.clone(), cx));
    cx.set_menus([
        Menu::new("Cloak").items([
            Item::action("Settings…", ShowSettings),
            Item::separator(),
            Item::action("Quit Cloak", QuitCloak),
        ]),
        Menu::new("File").items([Item::action("Close Window", CloseWindow)]),
        Menu::new("Edit").items([
            Item::os_action("Undo", edit::Undo, OsAction::Undo),
            Item::os_action("Redo", edit::Redo, OsAction::Redo),
            Item::separator(),
            Item::os_action("Cut", edit::Cut, OsAction::Cut),
            Item::os_action("Copy", edit::Copy, OsAction::Copy),
            Item::os_action("Paste", edit::Paste, OsAction::Paste),
            Item::os_action("Select All", edit::SelectAll, OsAction::SelectAll),
        ]),
    ]);
}
