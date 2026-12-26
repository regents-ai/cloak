//! Window-owned draft and waiting-question controls for a named service conversation.
//! Both windows share the service, never the input, selection or scroll handle.

use super::state::sr_live;
use cloak_desktop_service::{
    AgentRunState, DeleteThreadAction, DeleteThreadError, DeleteThreadPolicy, DesktopService,
    MessageCompletionStatus, SaveAckScope, SavedThreadView, ServiceEventKind, StartTurnError,
    WaitingItem, WaitingItemError,
};
use cloak_ui_kit::{
    Btn, ConfirmSheet, FormPageBuilder, Format, InputCap, NoticeTone, Row, StatusPill, UiSurface,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::Dialog,
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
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
        let inp = self.input.read(cx);
        inp.is_composing() || inp.value().as_ref() != self.item.text
    }
}
mod quill;
mod submission;

struct Submit {
    scope: SaveAckScope,
    text: String,
    queue: bool,
    rev: Option<u64>,
    next: String,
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
    quit_pending: bool,
    review: BTreeMap<Review, AnyWindowHandle>,
}
impl Global for Windows {}
impl Windows {
    fn ensure(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
            cx.on_window_closed(|cx, id| {
                cx.global_mut::<Self>()
                    .review
                    .retain(|_, o| o.window_id() != id);
            })
            .detach();
        }
    }
}

fn is_unlocked(s: &DesktopService) -> bool {
    s.snapshot().is_ok_and(|s| !s.locked)
}
pub(super) fn is_quitting(cx: &App) -> bool {
    cx.try_global::<Windows>()
        .is_some_and(|w| w.quitting || w.quit_pending)
}
pub(super) fn has_quit_review(w: &mut Window, cx: &mut App) -> bool {
    let Some(owner) = cx
        .try_global::<Windows>()
        .and_then(|g| g.review.get(&Review::Quit).copied())
    else {
        return false;
    };
    let open = if owner == w.window_handle() {
        w.has_active_dialog(cx)
    } else {
        match owner.update(cx, |_, w, cx| w.has_active_dialog(cx)) {
            Ok(open) => open,
            Err(_) => cx.windows().contains(&owner),
        }
    };
    if !open {
        cx.global_mut::<Windows>().review.remove(&Review::Quit);
    }
    open
}

fn focus_existing(
    key: &Review,
    cur: Option<AnyWindowHandle>,
    w: Option<&mut Window>,
    cx: &mut App,
) -> bool {
    let Some(owner) = cx
        .try_global::<Windows>()
        .and_then(|g| g.review.get(key).copied())
    else {
        return false;
    };
    if cur == Some(owner) {
        return w.is_some_and(|w| w.has_active_dialog(cx));
    }
    let open = match owner.update(cx, |_, w, cx| {
        let open = w.has_active_dialog(cx);
        if open {
            w.activate_window();
        }
        open
    }) {
        Ok(open) => open,
        Err(_) => cx.windows().contains(&owner),
    };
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
    let h = w.window_handle();
    if is_quitting(cx) || focus_existing(&key, Some(h), Some(w), cx) {
        return;
    }
    cx.global_mut::<Windows>().review.insert(key.clone(), h);
    w.open_dialog(cx, move |d, w, cx| {
        let k = key.clone();
        build(d, w, cx).on_close(move |_, _, cx| {
            cx.global_mut::<Windows>().review.remove(&k);
        })
    });
}

fn dlg_scroll(id: &'static str, w: &Window) -> Stateful<Div> {
    ConfirmSheet::clamped_scroll(id, w).gap_2()
}
fn dlg_err(msg: String, cx: &App) -> Div {
    div().text_sm().text_color(cx.theme().danger).child(msg)
}
fn dlg_shell(
    d: Dialog,
    title: impl Into<SharedString>,
    closable: bool,
    body: impl IntoElement,
    foot: impl IntoElement,
    w: &Window,
) -> Dialog {
    ConfirmSheet::dialog(d, title, 490.)
        .w((w.viewport_size().width - px(24.)).min(px(490.)))
        .when(!closable, |d| d.overlay_closable(false))
        .child(body)
        .footer(foot)
        .on_ok(|_, _, _| false)
}
fn b_def(
    id: impl Into<ElementId>,
    lbl: impl Into<SharedString>,
    f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Btn::ghost(id, lbl, f)
        .with_variant(ButtonVariant::Default)
        .small()
}
fn b_close(id: &'static str, lbl: &'static str, ghost: bool) -> Button {
    let f = |_: &ClickEvent, w: &mut Window, cx: &mut App| close_review(w, cx);
    if ghost {
        Btn::ghost(id, lbl, f).small()
    } else {
        b_def(id, lbl, f)
    }
}
fn comp_btn(
    id: impl Into<ElementId>,
    lbl: &'static str,
    kind: Btn,
    tight: bool,
    f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Btn::act(id, lbl, kind, f).when(!tight, |b| b.small())
}
fn close_review(w: &mut Window, cx: &mut App) {
    let h = w.window_handle();
    let owners = &mut cx.global_mut::<Windows>().review;
    if owners.get(&Review::Quit) == Some(&h) {
        owners.remove(&Review::Quit);
    } else {
        owners.retain(|_, o| *o != h);
    }
    w.close_dialog(cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseIntent {
    Close,
    Dock,
}
#[derive(Clone)]
enum BarCmd {
    Compare,
    Retry,
    Tools(u64),
    Waiting,
}

type DeferredCloseHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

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
    on_deferred_close: Option<DeferredCloseHandler>,
    submits: BTreeMap<String, Submit>,
    message: Option<String>,
    editing: BTreeMap<String, QuestionEdit>,
    quill: quill::QuillState,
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
        w: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        Windows::ensure(cx);
        let ed = cx.new(|cx: &mut Context<Self>| {
            let events = service.subscribe_events(None);
            let locked = !is_unlocked(&service);
            let temporary_only = service.door_gateway_snapshot().paranoid.enabled;
            let wake = events.lock().expect("chat subscription").wakeup_receiver();
            let sub = service.clone();
            let watch = cx.spawn_in(w, async move |weak, cx| {
                while wake.recv().await.is_ok() {
                    let batch = sub.drain_subscriber(&events);
                    if weak
                        .update_in(cx, |ed, w, cx| ed.handle_batch(batch, w, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let comp = cx.observe_in(&input, w, |ed, inp, w, cx| {
                if ed.refresh_after_ime && !inp.read(cx).is_composing() {
                    ed.refresh(w, cx);
                }
            });
            let in_sub = cx.subscribe_in(&input, w, |ed, _, ev: &InputEvent, w, cx| match ev {
                InputEvent::Change => ed.capture(w, cx),
                InputEvent::PressEnter { shift: false, .. } => ed.send(w, cx),
                _ => {}
            });
            let mut s = Self {
                service,
                secondary,
                compact_input: false,
                chat_visible: secondary,
                window: w.window_handle(),
                input,
                thread_id: String::new(),
                view: None,
                displayed: SharedString::default(),
                edits: BTreeMap::new(),
                carets: BTreeMap::new(),
                debounce: None,
                writing: None,
                closing: None,
                on_deferred_close: None,
                submits: BTreeMap::new(),
                message: None,
                editing: BTreeMap::new(),
                quill: quill::QuillState::default(),
                temporary_only,
                last_event: None,
                window_key: Uuid::new_v4(),
                locked,
                refresh_after_ime: false,
                _composition: comp,
                _watch: watch,
                _input: in_sub,
            };
            s.bind(thread_id, w, cx);
            s
        });
        let wins = cx.global_mut::<Windows>();
        wins.editors.retain(|w| w.upgrade().is_some());
        wins.editors.push(ed.downgrade());
        ed
    }

    fn handle_batch(
        &mut self,
        batch: Result<
            Vec<cloak_desktop_service::ServiceEvent>,
            cloak_desktop_service::ServiceError,
        >,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut refresh = batch.is_err();
        let mut lifecycle = refresh;
        for ev in batch.unwrap_or_default() {
            match ev.kind {
                ServiceEventKind::WorkspaceUpdated {
                    thread_id,
                    event_seq,
                } => {
                    let gap = self
                        .last_event
                        .replace(event_seq)
                        .is_some_and(|l| event_seq != l.saturating_add(1));
                    lifecycle |= gap || thread_id.is_none();
                    refresh |= gap || thread_id.as_deref().is_none_or(|id| id == self.thread_id);
                }
                ServiceEventKind::SaveAck { ack } => {
                    refresh |= self.view.as_ref().is_some_and(|v| v.scope == ack.scope)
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
            let snap = self.service.snapshot();
            let locked = !snap.as_ref().is_ok_and(|s| !s.locked);
            let rotated = snap.is_ok_and(|s| {
                self.view
                    .as_ref()
                    .is_some_and(|v| v.scope.service_gen != s.service_generation)
            });
            resume = !locked && (self.locked || rotated);
            if (locked || rotated) && !self.locked {
                self.finish_composition(w, cx);
                self.capture(w, cx);
                self.view = None;
                self.debounce = None;
                self.cancel_pending_sends();
                self.clear_quill_state();
                self.closing = None;
                if self.secondary {
                    super::popout::set_pending_dock(&self.thread_id, false, cx);
                }
                self.message = None;
                cx.global_mut::<Windows>()
                    .review
                    .retain(|_, o| *o != self.window);
                w.close_all_dialogs(cx);
            }
            self.locked = locked;
            self.temporary_only = self.service.door_gateway_snapshot().paranoid.enabled;
        }
        if refresh {
            self.refresh(w, cx);
        }
        if resume {
            self.write_next(w, cx);
        }
    }

    pub(crate) fn bind(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.thread_id == id {
            return;
        }
        self.finish_composition(w, cx);
        self.capture(w, cx);
        if let Some(v) = &self.view {
            self.carets.insert(
                self.thread_id.clone(),
                Caret {
                    scope: v.scope.clone(),
                    text: self.displayed.clone(),
                    ranges: self.input.read(cx).selections(),
                },
            );
        }
        self.message = None;
        self.clear_quill_state();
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
        self.capture(w, cx);
        self.refresh_after_ime = false;
        if self.locked {
            self.view = None;
            self.clear_quill_state();
            self.show_text(w, cx);
            cx.notify();
            return;
        }
        if self.input.read(cx).is_composing() {
            self.refresh_after_ime = true;
            return;
        }
        let prev = self.view.take();
        let cur = self.service.chat_get_thread(&self.thread_id);
        let prior = prev
            .as_ref()
            .map(|v| &v.scope)
            .or_else(|| self.edits.get(&self.thread_id).map(|e| &e.scope))
            .or_else(|| self.editing.get(&self.thread_id).map(|e| &e.scope));
        if let Some(old) = prior
            && cur.as_ref().is_none_or(|v| !same_thread(old, &v.scope))
        {
            self.forget(&old.thread_id.clone());
        }
        self.view = cur;
        self.sync_quill_state(w, cx);
        if let (Some(o), Some(n)) = (&prev, &self.view)
            && o.scope == n.scope
            && o.draft_rev == n.draft_rev
            && save_failed(o)
            && !save_failed(n)
            && !n.has_pending_save
        {
            self.message = None;
        }
        if prev.is_none()
            && let Some(v) = &self.view
        {
            if let Some(e) = self.edits.get_mut(&self.thread_id)
                && same_thread(&e.scope, &v.scope)
            {
                e.scope = v.scope.clone();
            }
            if let Some(e) = self.editing.get_mut(&self.thread_id)
                && same_thread(&e.scope, &v.scope)
            {
                e.scope = v.scope.clone();
            }
        }
        if let Some(e) = self.edits.get_mut(&self.thread_id)
            && self.writing.as_deref() != Some(&self.thread_id)
            && self
                .view
                .as_ref()
                .is_none_or(|v| v.scope != e.scope || v.draft_rev != e.expected)
        {
            e.conflict = true;
        }
        // Only the foreground conversation may auto-read a newly completed answer.
        if self.chat_visible
            && w.is_window_active()
            && let (Some(o), Some(n)) = (&prev, &self.view)
            && o.scope == n.scope
            && o.active_run_id.is_some()
            && n.active_run_id.is_none()
            && let Some(rep) = n.thread.messages.last()
            && rep.role == "assistant"
            && !rep.streaming
            && rep.completion_status.is_none()
            && !rep.content.trim().is_empty()
            && o.thread
                .messages
                .last()
                .is_none_or(|m| m.id != rep.id || m.streaming)
            && (self.secondary || !super::popout::is_thread_popped_out(&self.thread_id, cx))
            && crate::spheres::settings::SettingsGlobal::read_aloud(&self.service.db_path(), cx)
            && self.service.voice_snapshot().synthesis_available
        {
            let (svc, tid, body) = (
                self.service.clone(),
                format!("{}:{}", self.thread_id, rep.id),
                rep.content.clone(),
            );
            cx.background_spawn(async move { _ = svc.voice_speak_text(&tid, &body) })
                .detach();
        }
        self.show_text(w, cx);
        cx.notify();
    }

    fn forget(&mut self, id: &str) {
        self.edits.remove(id);
        self.carets.remove(id);
        self.editing.remove(id);
        self.submits.remove(id);
        self.clear_quill_for_thread(id);
        if self.thread_id == id {
            self.view = None;
            self.closing = None;
            self.message = None;
        }
    }

    fn show_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let text = self.view.as_ref().filter(|_| !self.locked).map_or("", |v| {
            self.submits
                .get(&self.thread_id)
                .filter(|s| s.scope == v.scope)
                .map(|s| s.next.as_str())
                .or_else(|| {
                    self.edits
                        .get(&self.thread_id)
                        .filter(|e| e.scope == v.scope)
                        .map(|e| e.text.as_str())
                })
                .unwrap_or(&v.draft)
        });
        if self.input.read(cx).value().as_ref() != text {
            // The old selection belongs to different text. Continue after the restored draft.
            self.input.update(cx, |i, cx| {
                i.set_value(text.to_owned(), w, cx);
                let end = i.value().len();
                i.set_selected_range(end..end, cx);
            });
        }
        self.displayed = self.input.read(cx).value();
    }

    fn capture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &self.view else { return };
        let inp = self.input.read(cx);
        let text = inp.value();
        if inp.is_composing() {
            return;
        }
        if text == self.displayed {
            return;
        }
        if text.len() > InputCap::LONG
            && text.chars().count() > InputCap::LONG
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
        if let Some(s) = self.submits.get_mut(&self.thread_id) {
            s.next = text.to_string();
            cx.notify();
            return;
        }
        let edit = self
            .edits
            .entry(self.thread_id.clone())
            .or_insert_with(|| Edit {
                scope: v.scope.clone(),
                expected: v.draft_rev,
                text: String::new(),
                conflict: false,
            });
        edit.text = text.to_string();
        if !edit.conflict && self.debounce.is_none() && self.writing.is_none() {
            self.debounce = Some(cx.spawn_in(w, async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = weak.update_in(cx, |ed, w, cx| ed.write_next(w, cx));
            }));
        }
        cx.notify();
    }

    fn write_next(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.debounce = None;
        if self.writing.is_some() || self.locked {
            return;
        }
        if is_quitting(cx) {
            self.cancel_pending_sends();
            self.closing = None;
        }
        if self.dispatch_next(w, cx) {
            return;
        }
        let Some(edit) = self
            .edits
            .values()
            .filter(|e| !e.conflict)
            .min_by_key(|e| !self.submits.contains_key(&e.scope.thread_id))
            .cloned()
        else {
            if let Some(intent) = self.closing.take()
                && self.prepare_close(intent, w, cx)
            {
                if let Some(finish) = self.on_deferred_close.clone() {
                    self.closing = Some(intent);
                    let (ed, win) = (cx.weak_entity(), self.window);
                    cx.defer(move |cx| {
                        let _ = cx.update_window(win, |_, w, cx| {
                            let ok = ed
                                .update(cx, |e, _| e.closing.take() == Some(intent))
                                .unwrap_or(false);
                            if ok {
                                finish(intent == CloseIntent::Dock, w, cx);
                            }
                        });
                    });
                } else {
                    w.remove_window();
                }
            }
            return;
        };
        let (id, svc) = (edit.scope.thread_id.clone(), self.service.clone());
        self.writing = Some(id.clone());
        let task = cx.background_spawn(async move {
            let res = svc.chat_edit_draft_scoped(&edit.scope, edit.expected, &edit.text);
            (edit, res)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (sent, res) = task.await;
            let _ = weak.update_in(cx, |ed, w, cx| {
                ed.capture(w, cx);
                ed.writing = None;
                if let Some(e) = ed.edits.get_mut(&id)
                    && sent.scope == e.scope
                    && sent.expected == e.expected
                {
                    match res {
                        Ok(v) if v.scope == sent.scope && v.draft == sent.text => {
                            if e.text == sent.text {
                                if save_failed(&v) {
                                    if ed.submits.contains_key(&id) && ed.thread_id == id {
                                        ed.message = Some("Question not sent.".into());
                                    }
                                } else if let Some(p) = ed.submits.get_mut(&id)
                                    && p.scope == sent.scope
                                    && p.text == sent.text
                                {
                                    p.rev = Some(v.draft_rev);
                                }
                                ed.edits.remove(&id);
                                if ed.thread_id == id
                                    && ed.input.read(cx).is_composing()
                                    && ed.view.as_ref().is_some_and(|v| {
                                        v.scope == sent.scope && v.draft_rev == sent.expected
                                    })
                                {
                                    ed.view = Some(v);
                                }
                            } else {
                                e.expected = v.draft_rev;
                            }
                        }
                        _ if ed.locked => {}
                        _ => e.conflict = true,
                    }
                }
                if ed.thread_id == id {
                    ed.refresh(w, cx);
                }
                ed.write_next(w, cx);
            });
        })
        .detach();
    }

    pub(crate) fn current_scope(&self) -> Option<&SaveAckScope> {
        self.view.as_ref().map(|view| &view.scope)
    }

    pub(super) fn protected_draft(&self, id: &str, cx: &App) -> Option<&SaveAckScope> {
        let v = self.view.as_ref()?;
        (v.draft_unavailable
            && v.scope.thread_id == id
            && !v.has_pending_save
            && !v.thread.run_state.is_active()
            && !self.edits.contains_key(id)
            && !self.submits.contains_key(id)
            && !self.input.read(cx).is_composing()
            && self.input.read(cx).value() == self.displayed)
            .then_some(&v.scope)
    }

    pub(super) fn attachment_target(
        &self,
        t: &cloak_desktop_service::ConversationThread,
        cx: &App,
    ) -> Option<(SaveAckScope, u64)> {
        let v = self.view.as_ref()?;
        let inp = self.input.read(cx);
        (v.scope.thread_id == t.id
            && v.scope.thread_gen == t.thread_generation
            && !self.edits.contains_key(&t.id)
            && !self.submits.contains_key(&t.id)
            && !inp.is_composing()
            && inp.value() == self.displayed
            && !is_quitting(cx))
        .then(|| (v.scope.clone(), v.draft_rev))
    }

    fn stop(&mut self, tid: &str, rg: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.thread_id == tid && !self.locked {
            self.clear_quill_state();
            let _ = self.service.workspace_stop_thread_run(tid, Some(rg));
            self.refresh(w, cx);
        }
    }
    pub(crate) fn sync(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.capture(w, cx);
        self.write_next(w, cx);
    }
    pub(crate) fn set_draft(&mut self, text: String, w: &mut Window, cx: &mut Context<Self>) {
        if !self.locked && !is_quitting(cx) {
            self.input.update(cx, |i, cx| i.set_value(text, w, cx));
            self.capture(w, cx);
        }
    }
    pub(super) fn has_open_edits(&self, tid: &str, owner: EntityId, cx: &App) -> bool {
        live_editors(cx).iter().any(|ed| {
            let e = if ed.entity_id() == owner {
                self
            } else {
                ed.read(cx)
            };
            let inp = e.input.read(cx);
            e.edits.contains_key(tid)
                || e.submits.contains_key(tid)
                || e.editing.get(tid).is_some_and(|q| q.changed(cx))
                || (e.thread_id == tid && (inp.is_composing() || inp.value() != e.displayed))
        })
    }

    #[cfg(feature = "pack-peer-bridge")]
    pub(super) fn insert_follow_up(
        &mut self,
        thread: &str,
        prompt: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked || self.thread_id != thread || is_quitting(cx) {
            return;
        }
        let input = self.input.read(cx);
        if !input.is_editable() || input.is_composing() {
            return;
        }
        let prior = input.value().to_string();
        let value = if prior.is_empty() {
            prompt.to_owned()
        } else {
            format!("{prior}\n{prompt}")
        };
        self.set_draft(value, w, cx);
        self.input.update(cx, |i, cx| i.focus(w, cx));
    }

    pub(super) fn insert_starter(
        &mut self,
        target: &(SaveAckScope, u64),
        text: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.input.read(cx);
        if self.locked || !input.is_editable() || !input.value().is_empty() {
            return;
        }
        let Some(live) = self.service.chat_get_thread(&self.thread_id) else {
            return;
        };
        if live.scope != target.0
            || live.draft_rev != target.1
            || live.draft_unavailable
            || !live.draft.is_empty()
            || !live.thread.messages.is_empty()
            || live.thread.has_pending_work()
            || self.has_open_edits(&live.thread.id, cx.entity_id(), cx)
            || self.attachment_target(&live.thread, cx).as_ref() != Some(target)
        {
            return;
        }
        // An insertion leaves the caret at the end and can be undone as one edit.
        self.input.update(cx, |input, cx| {
            input.insert(text, w, cx);
            input.focus(w, cx);
        });
        self.capture(w, cx);
    }

    fn showing(&self, sc: &SaveAckScope, cx: &App) -> bool {
        !self.locked
            && !is_quitting(cx)
            && self.view.as_ref().is_some_and(|v| v.scope == *sc)
            && self
                .service
                .chat_get_thread(&sc.thread_id)
                .is_some_and(|v| v.scope == *sc)
    }

    fn resolve_conflict(
        &mut self,
        sc: &SaveAckScope,
        rev: u64,
        txt: &str,
        keep: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh(w, cx);
        if self
            .view
            .as_ref()
            .is_none_or(|v| v.scope != *sc || v.draft_rev != rev)
            || self.edits.get(&sc.thread_id).is_none_or(|e| e.text != txt)
        {
            self.message = Some("The draft changed again. Compare the latest versions.".into());
            return;
        }
        if keep {
            self.edits.insert(
                sc.thread_id.clone(),
                Edit {
                    scope: sc.clone(),
                    expected: rev,
                    text: txt.to_owned(),
                    conflict: false,
                },
            );
            self.write_next(w, cx);
        } else {
            self.edits.remove(&sc.thread_id);
            self.show_text(w, cx);
        }
        self.message = None;
        cx.notify();
    }

    fn compare(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mine) = self.edits.get(&self.thread_id).cloned() else {
            return;
        };
        let Some(v) = self.view.as_ref().filter(|v| v.scope == mine.scope) else {
            return;
        };
        let (rev, other, sc) = (v.draft_rev, v.draft.clone(), v.scope.clone());
        let files: Vec<_> = v
            .thread
            .attachments
            .iter()
            .map(|f| Format::end_truncate(&f.filename, 52))
            .collect();
        let same = mine.text == other;
        let atts = match (files.is_empty(), same) {
            (true, _) => "No files are attached.".into(),
            (false, true) => format!("Current attachments: {}", files.join(", ")),
            (false, false) => format!("Both choices keep these attachments: {}", files.join(", ")),
        };
        let owner = cx.weak_entity();
        open_review(
            Review::Draft(sc.thread_id.clone()),
            w,
            cx,
            move |d, w, cx| {
                let pick = |keep: bool| {
                    let (o, txt, sc) = (owner.clone(), mine.text.clone(), sc.clone());
                    move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                        close_review(w, cx);
                        let _ =
                            o.update(cx, |t, cx| t.resolve_conflict(&sc, rev, &txt, keep, w, cx));
                    }
                };
                let ver = |lbl: &'static str, txt: &str| {
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(UiSurface::quiet(lbl, cx))
                        .child(Format::pick(txt.is_empty(), "(empty)", txt).to_owned())
                };
                let body = if same {
                    dlg_scroll("draft-versions", w)
                        .gap_3()
                        .child(ver("Both windows have the same text", &other))
                } else {
                    dlg_scroll("draft-versions", w)
                        .gap_3()
                        .child(ver("This window", &mine.text))
                        .child(ver("Other window", &other))
                };
                let foot = UiSurface::row_wrap()
                    .gap_2()
                    .child(b_close("draft-cancel", "Cancel", true))
                    .child(b_def(
                        "draft-other",
                        Format::pick(same, "Use current draft", "Use other window’s draft"),
                        pick(false),
                    ))
                    .when(!same, |f| {
                        f.child(b_def("draft-mine", "Keep this window’s draft", pick(true)))
                    });
                dlg_shell(
                    d,
                    Format::pick(same, "Review draft changes", "Choose a draft"),
                    false,
                    body.child(div().text_sm().child(atts.clone())),
                    foot,
                    w,
                )
            },
        );
    }

    fn review_tools(&self, sc: SaveAckScope, rg: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(results) = self.service.chat_tool_results_for_review(&sc, rg) else {
            return;
        };
        let ed = cx.entity();
        open_review(
            Review::Tools(sc.thread_id.clone()),
            w,
            cx,
            move |d, w, cx| {
                if !ed.read(cx).view.as_ref().is_some_and(|v| {
                    v.scope == sc && v.active_run_gen == rg && v.tool_review.is_some()
                }) {
                    return ConfirmSheet::dialog(d, "Tool results", 490.)
                        .child("This review is no longer open.");
                }
                let note = "Cloak can’t resume this answer. \
“Retry save” saves the chat without running the model or tools again.";
                let body = results.iter().fold(
                    dlg_scroll("chat-tool-results", w).child(note),
                    |b, (name, res)| {
                        let txt = match res.as_deref() {
                            None => {
                                "No result recorded. Check the outcome \
before requesting this action again."
                            }
                            Some("") => "The tool returned an empty result.",
                            Some(t) => t,
                        };
                        b.child(UiSurface::quiet(name.to_owned(), cx))
                            .child(div().text_sm().child(txt.to_owned()))
                    },
                );
                dlg_shell(
                    d,
                    "Tool results",
                    true,
                    body,
                    b_close("chat-tool-close", "Close", false),
                    w,
                )
            },
        );
    }

    fn waiting(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &self.view else { return };
        let (sc, ed) = (v.scope.clone(), cx.entity());
        open_review(
            Review::Waiting(sc.thread_id.clone()),
            w,
            cx,
            move |d, w, cx| {
                let this = ed.read(cx);
                let Some(cur) = this.view.as_ref().filter(|v| v.scope == sc) else {
                    return ConfirmSheet::dialog(d, "Waiting questions", 490.)
                        .child("This conversation is no longer open.");
                };
                let mut list = dlg_scroll("waiting-list", w).gap_3();
                let mut foot = UiSurface::row_wrap().gap_2();
                if let Some(edit) = this.editing.get(&sc.thread_id).filter(|e| e.scope == sc) {
                    let latest = cur.waiting_items.iter().find(|it| it.id == edit.item.id);
                    let changed = latest.is_none_or(|it| it.rev != edit.item.rev);
                    if changed {
                        list = list.child(match latest {
                            Some(it) => format!(
                                "Changed in another window. Review before replacing.\n\n{}",
                                it.text
                            ),
                            None => "Question removed. You can still copy your edit.".into(),
                        });
                    }
                    let editor_h = px(112.).min((w.viewport_size().height - px(184.)).max(px(84.)));
                    list = list.child(
                        Textarea::new(&edit.input)
                            .readonly(is_quitting(cx))
                            .accessibility_id("waiting-text")
                            .aria_label("Edit waiting question")
                            .w_full()
                            .h(editor_h),
                    );
                    let id = sc.thread_id.clone();
                    foot = foot.child(b_def(
                        "waiting-edit-cancel",
                        "Cancel edit",
                        w.listener_for(&ed, move |t, _, _, cx| {
                            t.editing.remove(&id);
                            t.message = None;
                            cx.notify();
                        }),
                    ));
                    if let Some(item) = latest.cloned() {
                        let sc2 = sc.clone();
                        foot = foot.child(
                            Btn::act(
                                "waiting-apply",
                                Format::pick(changed, "Replace reviewed version", "Save question"),
                                Btn::Primary,
                                w.listener_for(&ed, move |t, _, w, cx| {
                                    t.apply_question(&sc2, &item, w, cx)
                                }),
                            )
                            .small(),
                        );
                    }
                } else {
                    let rows: Vec<AnyElement> = cur
                        .waiting_items
                        .iter()
                        .enumerate()
                        .map(|(ix, it)| question_row(&ed, cur, ix, it, w, cx))
                        .collect();
                    list = list.child(FormPageBuilder::rows_or_empty(
                        "waiting-items-group",
                        "No waiting questions.",
                        rows,
                        cx,
                    ));
                    foot = foot.child(b_close("waiting-done", "Done", false));
                }
                if let Some(msg) = &this.message {
                    list = list.child(dlg_err(msg.clone(), cx));
                }
                dlg_shell(d, "Waiting questions", false, list, foot, w)
            },
        );
    }

    fn apply_question(
        &mut self,
        sc: &SaveAckScope,
        item: &WaitingItem,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.showing(sc, cx) {
            return;
        }
        let Some(edit) = self
            .editing
            .get(&sc.thread_id)
            .filter(|e| e.scope == *sc && e.item.id == item.id)
        else {
            return;
        };
        let inp = edit.input.read(cx);
        if inp.is_composing() {
            return;
        }
        let txt = inp.value();
        if txt.chars().count() > InputCap::LONG {
            self.message = Some("Shorten the question to 65,536 characters.".into());
            cx.notify();
            return;
        }
        let res = self
            .service
            .chat_edit_waiting_item_scoped(sc, &item.id, item.rev, &txt);
        if res.is_ok() {
            self.editing.remove(&sc.thread_id);
        }
        self.message = res.err().map(question_error);
        self.refresh(w, cx);
    }

    fn run_waiting_cmd(
        &mut self,
        sc: &SaveAckScope,
        item: &WaitingItem,
        cmd: WaitCmd,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.showing(sc, cx) {
            return;
        }
        match cmd {
            WaitCmd::Send => {
                let req = format!("waiting-{}-{}", item.id, item.rev);
                self.message = self
                    .service
                    .chat_send_waiting_item_scoped(sc, &item.id, item.rev, &req)
                    .err()
                    .and_then(start_error);
                if self.message.is_none() {
                    close_review(w, cx);
                }
                self.refresh(w, cx);
            }
            WaitCmd::Edit => {
                let inp = cx.new(|cx| TextareaState::new(w, cx).soft_wrap(true).rows(4));
                inp.update(cx, |i, cx| i.set_value(item.text.clone(), w, cx));
                self.editing.insert(
                    sc.thread_id.clone(),
                    QuestionEdit {
                        scope: sc.clone(),
                        item: item.clone(),
                        input: inp.clone(),
                    },
                );
                self.message = None;
                w.focus(&inp.focus_handle(cx), cx);
                cx.notify();
            }
            WaitCmd::Remove => {
                self.message = self
                    .service
                    .chat_remove_waiting_item_scoped(sc, &item.id, item.rev)
                    .err()
                    .map(question_error);
                self.refresh(w, cx);
            }
        }
    }

    pub(crate) fn has_local_work(&self, cx: &App) -> bool {
        let inp = self.input.read(cx);
        !self.edits.is_empty()
            || !self.submits.is_empty()
            || self.writing.is_some()
            || inp.is_composing()
            || inp.value() != self.displayed
            || self.editing.values().any(|e| e.changed(cx))
    }
    pub(super) fn set_on_deferred_close(
        &mut self,
        f: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) {
        self.on_deferred_close = Some(Rc::new(f));
    }
    pub(super) fn has_pending_close(&self) -> bool {
        self.closing == Some(CloseIntent::Close)
    }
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
        self.capture(w, cx);
        if w.has_active_dialog(cx) || is_quitting(cx) || has_quit_review(w, cx) {
            return false;
        }
        let prev = self.closing.take();
        if intent == CloseIntent::Dock && prev == Some(CloseIntent::Close) {
            self.closing = prev;
            return false;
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
        if self.writing.is_some() || !self.edits.is_empty() || !self.submits.is_empty() {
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
        if self.locked || self.temporary_only || self.thread_id != tid || is_quitting(cx) {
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

    fn reconcile_removal(
        &self,
        sc: &SaveAckScope,
        ids: &[String],
        rem: &Entity<(SavedThreadView, bool)>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.locked {
            return None;
        }
        if let Err(e) = self
            .service
            .workspace_reconcile_uncertain_review_for_thread(&sc.thread_id, ids)
        {
            return Some(format!("Couldn’t check files. {e}"));
        }
        if let Some(latest) = self
            .service
            .chat_get_thread(&sc.thread_id)
            .filter(|v| v.scope == *sc)
        {
            rem.update(cx, |(rev, chk), _| {
                rev.unresolved_op_ids = latest.unresolved_op_ids;
                Arc::make_mut(&mut rev.thread).review_state = latest.thread.review_state.clone();
                *chk = true;
            });
            None
        } else {
            Some("This chat changed. Close this dialog and review it again.".into())
        }
    }

    fn confirm_removal(&mut self, tid: &str, delete: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.locked {
            return;
        }
        let Some(init) = self.service.chat_get_thread(tid) else {
            return;
        };
        let (ed, rem, err) = (
            cx.entity(),
            cx.new(|_| (init, false)),
            cx.new(|_| None::<String>),
        );
        self.message = None;
        open_review(Review::Removal(tid.to_owned()), w, cx, move |d, w, cx| {
            let (rev, checked) = rem.read(cx);
            let unc = delete && !rev.unresolved_op_ids.is_empty();
            let apply = |act| {
                let (rv, er) = (rev.clone(), err.clone());
                w.listener_for(&ed, move |t, _, w, cx| {
                    let res = t.finish_removal(&rv, delete, act, w, cx);
                    er.update(cx, |m, _| *m = res.err().map(String::from));
                    cx.notify();
                })
            };
            let lbl = match (delete, unc) {
                (false, _) => "Turn off history",
                (true, false) => "Delete chat",
                (true, true) => "Delete chat, keep recovery",
            };
            let mut acts = UiSurface::row_wrap()
                .gap_2()
                .child(b_close("chat-remove-cancel", "Cancel", true))
                .child(
                    Btn::act(
                        "chat-remove-confirm",
                        lbl,
                        Btn::Danger,
                        apply(DeleteThreadAction::KeepRecoveryRecord),
                    )
                    .small(),
                );
            let mut body = dlg_scroll("remove-chat-body", w)
                .child(div().text_sm().child(rev.thread.title.clone()))
                .child(Format::pick(
                    delete,
                    "Remove this chat, its draft and waiting questions from this device?",
                    "Messages, waiting questions and drafts will stay in this session only.",
                ));
            if *checked {
                body = body.child(Format::pick(
                    unc,
                    "Files checked. Some changes still need review.",
                    "Files checked. No changes need recovery.",
                ));
            }
            if unc {
                let (sc, ids, rm, er) = (
                    rev.scope.clone(),
                    rev.unresolved_op_ids.clone(),
                    rem.clone(),
                    err.clone(),
                );
                acts = acts
                    .child(b_def(
                        "chat-remove-check-files",
                        "Check files",
                        w.listener_for(&ed, move |t, _, _, cx| {
                            let msg = t.reconcile_removal(&sc, &ids, &rm, cx);
                            er.update(cx, |m, _| *m = msg);
                            cx.notify();
                        }),
                    ))
                    .child(
                        Btn::ghost(
                            "chat-remove-evidence",
                            "Delete chat and recovery",
                            apply(DeleteThreadAction::DiscardRecoveryRecord),
                        )
                        .small(),
                    );
                body =
                    body.child("Keep the recovery record to review uncertain file changes later.");
                if let Some(det) = rev
                    .thread
                    .review_state
                    .as_ref()
                    .and_then(|s| s.uncertain_summary())
                {
                    body = body
                        .child(div().text_sm().child("Last recorded file checks"))
                        .child(div().text_sm().child(det));
                }
                body = body.children(
                    rev.unresolved_op_ids
                        .iter()
                        .map(|id| div().text_xs().child(id.clone())),
                );
            }
            if let Some(m) = err.read(cx).clone() {
                body = body.child(dlg_err(m, cx));
            }
            dlg_shell(
                d,
                Format::pick(delete, "Delete conversation?", "Turn off saved history?"),
                true,
                body,
                acts,
                w,
            )
        });
    }

    fn finish_removal(
        &mut self,
        rev: &SavedThreadView,
        delete: bool,
        act: DeleteThreadAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let tid = &rev.scope.thread_id;
        if self.locked
            || is_quitting(cx)
            || self
                .service
                .chat_get_thread(tid)
                .as_ref()
                .is_none_or(|v| !same_version(v, rev))
        {
            return Err("This chat changed. Close this dialog and review it again.");
        }
        if self.has_open_edits(tid, cx.entity_id(), cx) {
            return Err("Finish the open edits in both windows, then try again.");
        }
        if !delete {
            self.message = match self.service.chat_set_saved(tid, false) {
                Ok(v) if v.thread.saved || save_failed(&v) => {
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
            reviewed_op_ids: rev.unresolved_op_ids.clone(),
            action: act,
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

    fn bar_btn(
        &self,
        id: &'static str,
        lbl: impl Into<SharedString>,
        sc: SaveAckScope,
        cmd: BarCmd,
        cx: &mut Context<Self>,
    ) -> Button {
        let ghost = matches!(cmd, BarCmd::Waiting);
        let cb = cx.listener(move |t, _, w, cx| {
            if t.showing(&sc, cx) {
                match &cmd {
                    BarCmd::Compare => t.compare(w, cx),
                    BarCmd::Retry => {
                        let (svc, scope) = (t.service.clone(), sc.clone());
                        cx.background_spawn(async move {
                            svc.chat_retry_save_scoped(&scope);
                        })
                        .detach();
                    }
                    BarCmd::Tools(rg) => t.review_tools(sc.clone(), *rg, w, cx),
                    BarCmd::Waiting => t.waiting(w, cx),
                }
            }
        });
        Btn::ghost(id, lbl, cb).when(!ghost, |b| b.with_variant(ButtonVariant::Default))
    }
}

#[derive(Clone, Copy)]
enum WaitCmd {
    Send,
    Edit,
    Remove,
}

fn question_row(
    ed: &Entity<SavedWork>,
    cur: &SavedThreadView,
    ix: usize,
    item: &WaitingItem,
    w: &mut Window,
    cx: &App,
) -> AnyElement {
    let files = cur.thread.waiting_attachment_names(&item.id);
    let mk = |id: &'static str, lbl: &'static str, ghost: bool, dis: bool, cmd: WaitCmd| {
        let (sc, it) = (cur.scope.clone(), item.clone());
        let cb = w.listener_for(ed, move |t, _, w, cx| {
            t.run_waiting_cmd(&sc, &it, cmd, w, cx)
        });
        if ghost {
            Btn::ghost((id, ix), lbl, cb).small()
        } else {
            b_def((id, ix), lbl, cb)
        }
        .disabled(dis)
    };
    let btns = UiSurface::row_wrap()
        .gap_1()
        .child(mk(
            "waiting-send",
            "Send now",
            false,
            cur.thread.run_state.is_active(),
            WaitCmd::Send,
        ))
        .child(mk("waiting-edit", "Edit", true, false, WaitCmd::Edit))
        .child(mk("waiting-remove", "Remove", true, false, WaitCmd::Remove));
    let sub: Option<SharedString> =
        (!files.is_empty()).then(|| format!("Attached · {}", files.join(" · ")).into());
    Row::new(format!("{}. {}", ix + 1, item.text))
        .maybe_subtitle(sub)
        .stacked(true)
        .trailing(btns)
        .render(cx)
        .into_any_element()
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
        StartTurnError::AwaitingDisclosure(_) => return None,
        StartTurnError::Rejected(r) => r,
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

fn attachment_list(
    v: &SavedThreadView,
    dis: bool,
    w: &Window,
    cx: &mut Context<SavedWork>,
) -> impl IntoElement {
    let atts = &v.thread.attachments;
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for a in atts {
        *totals.entry(a.filename.to_ascii_lowercase()).or_insert(0) += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings: Vec<String> = atts
        .iter()
        .filter_map(|a| {
            a.warning
                .as_ref()
                .map(|w| format!("{} · {w}", Format::middle_truncate(&a.filename, 24)))
        })
        .collect();
    let agent = v.thread.mode == cloak_desktop_service::ChatMode::Agent;
    if agent {
        const LIMIT: usize = 32 * 1024;
        let mut bytes = 2;
        for a in atts.iter().filter(|a| a.supported) {
            let name = a.filename.rsplit(['/', '\\']).next().unwrap_or_default();
            let txt = a.text_content.as_deref().unwrap_or_default();
            if txt.is_empty() {
                if a.warning.is_none() {
                    warnings.push(format!(
                        "{} · no readable text",
                        Format::middle_truncate(name, 20)
                    ));
                }
            } else if a.warning.is_some()
                || txt.len() as u64 != a.byte_len
                || name.to_ascii_lowercase().ends_with(".pdf")
                || txt.starts_with("%PDF-")
                || txt
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            {
                warnings.push(format!(
                    "{} · needs complete UTF-8 text",
                    Format::middle_truncate(name, 20)
                ));
            }
            if a.byte_len > LIMIT as u64 {
                bytes = LIMIT + 1;
            } else if bytes <= LIMIT {
                let row = serde_json::json!({
                    "basename": name, "sha256": "0".repeat(64), "bytes": a.byte_len, "text": txt,
                });
                bytes += usize::from(bytes > 2) + row.to_string().len();
            }
        }
        if bytes > LIMIT {
            warnings.push(
                "Over Agent’s 32 KiB limit with file details. Remove files or shorten the text."
                    .into(),
            );
        }
    }
    let chips = UiSurface::row_wrap()
        .w_full()
        .gap_1()
        .children(atts.iter().map(|a| {
            let (aid, sc, rev, key) = (
                a.id.clone(),
                v.scope.clone(),
                v.draft_rev,
                a.filename.to_ascii_lowercase(),
            );
            let ord = {
                let c = seen.entry(key.clone()).or_insert(0);
                *c += 1;
                *c
            };
            let cap = if agent {
                14
            } else if a.supported {
                24
            } else {
                20
            };
            let base = Format::middle_truncate(&a.filename, cap);
            let name = if totals.get(&key).copied().unwrap_or(0) > 1 {
                format!("{base} #{ord}")
            } else {
                base
            };
            let lbl = if a.supported {
                let lim = match (a.text_content.is_none(), a.warning.as_deref()) {
                    (true, Some(w)) if w.contains("Local MP4 video") => " · local video",
                    (true, Some(w)) if w.contains("Local image") => " · local vision",
                    (true, Some(w)) if w.contains("cannot read pixels") => " · image not sent",
                    (_, Some(w)) if w.contains("Truncated") => " · truncated",
                    (_, Some(_)) => " · limited",
                    _ => "",
                };
                format!("{name} ({}){lim} ×", Format::bytes(a.byte_len))
            } else {
                format!("{name} · unavailable ×")
            };
            Btn::of(
                format!("chat-att-{}", a.id),
                lbl,
                if a.supported { Btn::Ghost } else { Btn::Danger },
                dis,
                cx.listener(move |t, _, w, cx| {
                    if t.showing(&sc, cx) {
                        t.message = t
                            .service
                            .workspace_remove_attachment_scoped(&sc, rev, &aid)
                            .err();
                        t.refresh(w, cx);
                    }
                }),
            )
            .tooltip(format!("Remove {}", a.filename))
        }));
    v_flex()
        .id("chat-attachment-list")
        .w_full()
        .gap_1()
        .max_h((w.viewport_size().height * 0.2).min(px(132.)))
        .overflow_y_scroll()
        .child(chips)
        .when(agent, |el| {
            el.child(UiSurface::quiet("Read-only copy · for this turn", cx))
        })
        .when(!warnings.is_empty(), |el| {
            el.child(UiSurface::quiet(warnings.join(" · "), cx).w_full())
        })
}

impl Render for SavedWork {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(v) = &self.view else {
            return v_flex().w_full().into_any_element();
        };
        if self.secondary && self.protected_draft(&self.thread_id, cx).is_some() {
            return UiSurface::quiet(
                "Draft unavailable. Return to Chat to continue in a copy.",
                cx,
            )
            .into_any_element();
        }
        let running = v.thread.run_state.is_active();
        let tight = w.viewport_size().width < cx.theme().font_size * 28.;
        if self.compact_input != tight {
            self.compact_input = tight;
            self.input.update(cx, |i, cx| {
                i.set_auto_grow(1, if tight { 2 } else { 6 }, cx)
            });
        }
        let (can_stop, tid, rg) = (
            v.thread.can_stop(),
            v.scope.thread_id.clone(),
            v.thread.active_run_generation,
        );
        let stack = can_stop && tight;
        let active_edit = self
            .editing
            .get(&self.thread_id)
            .is_some_and(|e| e.scope == v.scope);
        let (field, send_id) = if self.secondary {
            ("popout-chat-draft-input", "popout-chat-send-btn")
        } else {
            ("chat-draft-input", "chat-send-btn")
        };
        let (quitting, failed) = (is_quitting(cx), save_failed(v));
        let conflict = self.edits.get(&self.thread_id).is_some_and(|e| e.conflict);
        let last = v.thread.messages.last().and_then(|m| m.completion_status);
        let same = conflict && self.displayed.as_ref() == v.draft;
        let inp = self.input.read(cx);
        let dirty = self.edits.contains_key(&self.thread_id)
            || self.submits.contains_key(&self.thread_id)
            || inp.is_composing()
            || inp.value() != self.displayed
            || v.has_pending_save;
        let base_st = match (conflict, failed, self.temporary_only, v.thread.saved, dirty) {
            (true, ..) => Format::pick(same, "Draft changed", "Two drafts"),
            (_, true, ..) => "Save failed",
            (_, _, true, ..) => "Temporary · Paranoid Mode",
            (_, _, _, false, _) => "Temporary chat",
            (_, _, _, _, true) => "Saving…",
            _ => "Saved",
        };
        let mut status = match last {
            Some(MessageCompletionStatus::Interrupted) if !running => {
                format!("Interrupted · {base_st}")
            }
            _ if v.thread.run_state == AgentRunState::Stopped
                || (v.thread.run_state == AgentRunState::Ready
                    && last == Some(MessageCompletionStatus::Stopped)) =>
            {
                format!("Stopped · {base_st}")
            }
            _ => base_st.to_owned(),
        };
        if conflict && failed {
            status.push_str(" · Save failed");
        } else if let Some(lanes) = self.service.quill_chat_status(&self.thread_id) {
            status.push_str(" · Quill · ");
            status.push_str(lanes);
        }
        let (count, sc, text, rev, tool_review) = (
            v.waiting_items.len(),
            v.scope.clone(),
            self.displayed.clone(),
            v.draft_rev,
            v.tool_review.clone(),
        );
        let status_tone = if failed || conflict {
            NoticeTone::ErrorRed
        } else {
            NoticeTone::Neutral
        };
        let bar = UiSurface::bar()
            .id("chat-saved-work")
            .child(sr_live(
                "draft-status",
                format!("{status}. {count} waiting."),
            ))
            .child(StatusPill::label(status, status_tone, cx))
            .when(conflict, |b| {
                b.child(self.bar_btn(
                    "draft-compare",
                    Format::pick(same, "Review", "Compare"),
                    sc.clone(),
                    BarCmd::Compare,
                    cx,
                ))
            })
            .when(failed, |b| {
                b.child(self.bar_btn("draft-retry", "Retry save", sc.clone(), BarCmd::Retry, cx))
            })
            .when(tool_review.is_some(), |b| {
                b.child(self.bar_btn(
                    "chat-tool-results-open",
                    "View tool results",
                    sc.clone(),
                    BarCmd::Tools(rg),
                    cx,
                ))
            })
            .when(count > 0 || active_edit, |b| {
                let lbl = if active_edit {
                    "Resume edit".into()
                } else {
                    format!("{} waiting", Format::thousands(count as u64))
                };
                b.child(self.bar_btn("waiting-open", lbl, sc.clone(), BarCmd::Waiting, cx))
            })
            .when_some(self.message.as_deref(), |b, msg| {
                b.child(UiSurface::quiet(Format::end_truncate(msg, 240), cx).min_w_0())
            });

        let sc_send = sc.clone();
        let send_btn = comp_btn(
            send_id,
            Format::pick(running, "Queue", "Send"),
            Btn::Primary,
            tight,
            cx.listener(move |t, _, w, cx| {
                if !t.showing(&sc_send, cx) {
                    return;
                }
                let ch = t.input.read(cx).value() != text
                    || t.view.as_ref().is_none_or(|v| {
                        v.draft_rev != rev || running != v.thread.run_state.is_active()
                    });
                if ch {
                    t.message =
                        Some("The draft or reply changed. Review it before sending.".into());
                    cx.notify();
                    return;
                }
                t.send(w, cx);
            }),
        )
        .tooltip("Enter to submit · Shift+Enter for a new line")
        .disabled(quitting || self.displayed.trim().is_empty() || self.submits.contains_key(&tid));
        let mut acts = h_flex()
            .when(stack, |r| r.w_full().justify_end())
            .gap_1()
            .items_center();
        if can_stop {
            acts = acts.child(comp_btn(
                format!("chat-stop-run-{}-{tid}-{rg}", sc.service_gen),
                "Stop",
                Btn::Danger,
                tight,
                cx.listener(move |t, _, w, cx| {
                    if t.showing(&sc, cx) {
                        t.stop(&tid, rg, w, cx);
                    }
                }),
            ));
        }
        // Keep Send on the trailing edge so a finishing reply never puts Send under Stop.
        let acts = acts.child(send_btn);
        let mut root = v_flex().w_full().min_w_0().gap_1();
        if let Some(call) = self.service.quill_suggestion(&self.thread_id) {
            use cloak_desktop_service::domains::quill::QuillAction;
            let key = call.id;
            let mut actions = UiSurface::row_wrap();
            for (save, title) in [(true, "Save my call"), (false, "Dismiss")] {
                let scope = v.scope.clone();
                actions = actions.child(comp_btn(
                    format!("quill-{key}-{save}"),
                    title,
                    if save { Btn::Secondary } else { Btn::Ghost },
                    tight,
                    cx.listener(move |editor, _, _, cx| {
                        if !editor.showing(&scope, cx) {
                            return;
                        }
                        let action = if save {
                            QuillAction::Save(key)
                        } else {
                            QuillAction::Dismiss(key)
                        };
                        editor.message = match editor.service.quill_action(action) {
                            Ok(()) if save => {
                                Some("Forecast saved. Review it in Quill → Memory.".into())
                            }
                            Ok(()) => None,
                            Err(message) => Some(message),
                        };
                        cx.notify();
                    }),
                ));
            }
            root = root
                .child(UiSurface::section_header(
                    format!("Quill (Predict)  ·  {}", call.title),
                    Some(call.statement.into()),
                    cx,
                ))
                .child(actions);
        }
        if let Some(hint) = tool_review {
            let txt = format!("Needs review · {hint}");
            root = root.child(sr_live("chat-tool-status", txt.clone())).child(
                div()
                    .id("chat-tool-review")
                    .w_full()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(txt),
            );
        }
        if let Some(v) = &self.view
            && !v.thread.attachments.is_empty()
        {
            root = root.child(attachment_list(
                v,
                self.attachment_target(&v.thread, cx).is_none(),
                w,
                cx,
            ));
        }
        if let Some(v) = &self.view
            && let Some(strip) = self.render_quill_strip(v, tight, quitting, cx)
        {
            root = root.child(strip);
        }
        let textarea = Textarea::new(&self.input)
            .readonly(quitting)
            .accessibility_id(field)
            .aria_label(Format::pick(running, "Queue a question", "Message"))
            .min_w_0()
            .when(tight, |e| e.small())
            .map(|e| if stack { e.w_full() } else { e.flex_1() });
        root.child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .when(stack, |r| r.flex_col().gap_1())
                .child(textarea)
                .child(acts),
        )
        .child(bar)
        .into_any_element()
    }
}

fn same_thread(a: &SaveAckScope, b: &SaveAckScope) -> bool {
    a.workspace_id == b.workspace_id && a.thread_id == b.thread_id && a.thread_gen == b.thread_gen
}
fn same_edit(v: &SavedThreadView, o: &SavedThreadView) -> bool {
    v.scope == o.scope
        && v.content_rev == o.content_rev
        && v.draft_rev == o.draft_rev
        && v.stream_seq == o.stream_seq
        && v.active_run_gen == o.active_run_gen
}
fn same_version(v: &SavedThreadView, o: &SavedThreadView) -> bool {
    same_edit(v, o)
        && v.latest_snapshot_seq == o.latest_snapshot_seq
        && v.thread.saved == o.thread.saved
        && v.thread.title == o.thread.title
        && v.thread.messages == o.thread.messages
        && v.thread.attachments == o.thread.attachments
        && v.thread.review_state == o.thread.review_state
        && v.tool_review == o.tool_review
        && v.draft == o.draft
        && v.waiting_items == o.waiting_items
        && v.unresolved_op_ids == o.unresolved_op_ids
}
fn save_failed(v: &SavedThreadView) -> bool {
    v.last_save_error.is_some()
}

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
    fn same_work(&self, r: &Self) -> bool {
        self.local == r.local
            && self.missing == r.missing
            && self.conversations.len() == r.conversations.len()
            && self
                .conversations
                .iter()
                .all(|(id, v)| r.conversations.get(id).is_some_and(|o| same_version(v, o)))
    }
    fn add_pending(&mut self, svc: &DesktopService) {
        for t in svc.chat_pending_save_targets() {
            self.include(svc, &t.thread_id);
        }
    }
    fn include(&mut self, svc: &DesktopService, id: &str) {
        if self.conversations.contains_key(id) || self.missing.iter().any(|k| k == id) {
            return;
        }
        match svc.chat_get_thread(id) {
            Some(v) => _ = self.conversations.insert(id.to_owned(), v),
            None => self.missing.push(id.to_owned()),
        }
    }
    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::from("Cloak · Unsaved conversations\n");
        for (id, v) in &self.conversations {
            let _ = writeln!(s, "\n{} · {id}\n", v.thread.title);
            for m in v.thread.messages.iter() {
                let tag = match m.completion_status {
                    Some(MessageCompletionStatus::Interrupted) => " (interrupted)",
                    Some(MessageCompletionStatus::Stopped) => " (stopped)",
                    None if m.streaming => " (partial)",
                    None => "",
                };
                let _ = writeln!(s, "{}{tag}\n{}\n", m.role, m.content);
            }
            for (i, it) in v.waiting_items.iter().enumerate() {
                let _ = writeln!(s, "Waiting question {}\n{}\n", i + 1, it.text);
            }
            let _ = writeln!(s, "Draft\n{}\n", v.draft);
        }
        for (id, k, body) in &self.local {
            let _ = writeln!(s, "\n{k} · {id}\n{body}\n");
        }
        for id in &self.missing {
            let _ = writeln!(
                s,
                "\nConversation {id} was unavailable and could not be included."
            );
        }
        s
    }
}

fn live_editors(cx: &App) -> Vec<Entity<SavedWork>> {
    cx.try_global::<Windows>()
        .map(|w| w.editors.iter().filter_map(WeakEntity::upgrade).collect())
        .unwrap_or_default()
}

fn collect_editors(cx: &mut App, drain: bool) -> (bool, Unwritten) {
    let (mut waiting, mut issues) = (false, Unwritten::default());
    let clear_pending = drain || is_quitting(cx);
    for ed in live_editors(cx) {
        let _ = ed.read(cx).window.update(cx, |_, w, cx| {
            ed.update(cx, |e, cx| {
                if clear_pending {
                    e.closing = None;
                    e.cancel_pending_sends();
                }
                if is_quitting(cx) {
                    e.clear_quill_state();
                }
                if drain && !e.locked {
                    e.sync(w, cx);
                }
                waiting |= e.writing.is_some();
                let inp = e.input.read(cx);
                if inp.is_composing() || inp.value() != e.displayed {
                    issues.local.push((
                        e.thread_id.clone(),
                        "Unfinished text",
                        inp.value().to_string(),
                    ));
                }
                for (id, edit) in &e.edits {
                    if !drain || edit.conflict || e.locked {
                        issues
                            .local
                            .push((id.clone(), "Window draft", edit.text.clone()));
                    }
                }
                for edit in e.editing.values().filter(|q| q.changed(cx)) {
                    issues.local.push((
                        edit.scope.thread_id.clone(),
                        "Unfinished waiting question",
                        edit.input.read(cx).value().to_string(),
                    ));
                }
            });
        });
    }
    (waiting, issues)
}

pub fn request_quit(service: DesktopService, cx: &mut App) {
    Windows::ensure(cx);
    if is_quitting(cx) {
        return;
    }
    cx.global_mut::<Windows>().quit_pending = true;
    cx.defer(move |cx| {
        cx.global_mut::<Windows>().quit_pending = false;
        if !cx.global::<Windows>().quitting && !focus_existing(&Review::Quit, None, None, cx) {
            settle(service, None, None, cx);
        }
    });
}

type AfterSave = Box<dyn FnOnce(bool, &mut App)>;

/// An update must never discard work. If a draft needs review, leave the app running.
pub(crate) fn save_for_update(
    svc: DesktopService,
    cx: &mut App,
    ready: impl FnOnce(bool, &mut App) + 'static,
) {
    Windows::ensure(cx);
    if is_quitting(cx) || focus_existing(&Review::Quit, None, None, cx) {
        ready(false, cx);
        return;
    }
    settle(svc, None, Some(Box::new(ready)), cx);
}

fn settle(
    svc: DesktopService,
    discard: Option<Rc<Unwritten>>,
    mut after_save: Option<AfterSave>,
    cx: &mut App,
) {
    Windows::ensure(cx);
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
                for mut t in svc.chat_pending_save_targets() {
                    let id = &t.thread_id;
                    let Some(v) = svc.chat_get_thread(id) else {
                        issues.missing.push(id.clone());
                        continue;
                    };
                    if discard.is_none() && attempts.get(id).is_none_or(|(o, _)| !same_edit(&v, o))
                    {
                        t.target_snapshot_seq = v.latest_snapshot_seq;
                        attempts.insert(id.clone(), (v, false));
                        targets.push(t);
                    } else {
                        issues.conversations.insert(id.clone(), v);
                    }
                }
                if !targets.is_empty() {
                    return false;
                }
                for (id, (att, saved)) in &attempts {
                    if !saved && svc.chat_get_thread(id).is_none_or(|v| same_edit(&v, att)) {
                        issues.include(&svc, id);
                    }
                }
                for (id, _, _) in issues.local.clone() {
                    issues.include(&svc, &id);
                }
                if let Some(ready) = after_save.take() {
                    cx.global_mut::<Windows>().quitting = false;
                    ready(issues.is_empty(), cx);
                    cx.refresh_windows();
                    return true;
                }
                if issues.is_empty() || discard.as_ref().is_some_and(|o| issues.same_work(o)) {
                    if !cfg!(test) {
                        cx.quit();
                    }
                    return true;
                }
                cx.global_mut::<Windows>().quitting = false;
                cx.refresh_windows();
                let active = cx.active_window();
                let mut wins = live_editors(cx);
                wins.sort_by_key(|ed| {
                    let e = ed.read(cx);
                    (e.secondary && e.locked, Some(e.window) != active)
                });
                let rev = Rc::new(issues);
                for ed in wins {
                    if ed
                        .read(cx)
                        .window
                        .update(cx, |_, w, cx| {
                            w.activate_window();
                            quit_dialog(svc.clone(), rev.clone(), discard.is_some(), w, cx);
                        })
                        .is_ok()
                    {
                        return true;
                    }
                }
                crate::shared_shell::tray::dispatch_app_tray_action(
                    cloak_platform::TrayAction::Quit,
                    cx,
                );
                true
            });
            if done {
                break;
            }
            if targets.is_empty() {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
            } else {
                let s = svc.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { s.chat_flush_pending_saves(&targets) })
                    .await;
                for r in res {
                    if let Some((att, saved)) = attempts.get_mut(&r.thread_id) {
                        *saved = r.ok && r.target_snapshot_seq == att.latest_snapshot_seq;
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

#[derive(Clone)]
struct CopyCtx {
    svc: DesktopService,
    wk: Rc<Unwritten>,
    who: AnyWindowHandle,
    ch: Entity<Choice>,
    st: Entity<String>,
    home: std::path::PathBuf,
    fname: String,
}

fn spawn_copy_save(c: CopyCtx, path: Option<std::path::PathBuf>, cx: &mut App) {
    if !is_unlocked(&c.svc) {
        return;
    }
    let picker = path
        .is_none()
        .then(|| cx.prompt_for_new_path(&c.home, Some(&c.fname)));
    cx.spawn(async move |cx| {
        let path = match picker {
            Some(rx) => rx.await.ok().and_then(Result::ok).flatten(),
            None => path,
        };
        let Some(path) = path else { return };
        let res = copy_reviewed(&c.svc, &c.wk, c.who, path, cx).await;
        cx.update(|cx| {
            c.st.update(cx, |v, _| *v = res.into());
            c.ch.update(cx, |ch, _| *ch = Choice::Review);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn quit_dialog(
    svc: DesktopService,
    items: Rc<Unwritten>,
    changed: bool,
    w: &mut Window,
    cx: &mut App,
) {
    let (choice, status, who) = (
        cx.new(|_| Choice::Review),
        cx.new(|_| String::new()),
        w.window_handle(),
    );
    open_review(Review::Quit, w, cx, move |dialog, w, cx| {
        let (locked, stage) = (!is_unlocked(&svc), *choice.read(cx));
        let choose = |next| {
            let (c, s) = (choice.clone(), svc.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                if next == Choice::Copy && !is_unlocked(&s) {
                    return;
                }
                c.update(cx, |v, _| *v = next);
                cx.refresh_windows();
            }
        };
        let act = |discard: bool| {
            let (it, s) = (items.clone(), svc.clone());
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                if is_quitting(cx) {
                    return;
                }
                close_review(w, cx);
                let (s, prev) = (s.clone(), discard.then(|| it.clone()));
                cx.global_mut::<Windows>().quit_pending = true;
                cx.defer(move |cx| {
                    cx.global_mut::<Windows>().quit_pending = false;
                    if !cx.global::<Windows>().quitting {
                        settle(s, prev, None, cx);
                    }
                });
            }
        };
        let mut acts = UiSurface::row_wrap().gap_2();
        let mut body = dlg_scroll("quit-details", w).text_sm();
        let title = match stage {
            Choice::Review => {
                if changed {
                    body = body.child("The work changed. Review it again before discarding.");
                }
                if !items.local.is_empty() {
                    body = body.child("An edit is still open. Cancel quit to finish it.");
                }
                if !locked && !items.conversations.is_empty() {
                    let rows = items.conversations.values().map(|v| {
                        let (lbl, tone) = if save_failed(v) {
                            ("Save failed", NoticeTone::ErrorRed)
                        } else {
                            ("Unsaved work", NoticeTone::SecurityOrange)
                        };
                        Row::new(Format::end_truncate(&v.thread.title, 84))
                            .status(lbl, tone, cx)
                            .render(cx)
                            .into_any_element()
                    });
                    body = body.child(UiSurface::group_rows("quit-conversations-group", rows, cx));
                }
                for (on, msg) in [
                    (
                        !items.missing.is_empty(),
                        "A conversation is no longer available.",
                    ),
                    (
                        items.conversations.values().any(save_failed),
                        "Cloak couldn’t finish updating storage. Check free space and folder permissions, then retry.",
                    ),
                    (locked, "Unlock Cloak to review your work or save a copy."),
                ] {
                    if on {
                        body = body.child(msg);
                    }
                }
                if !status.read(cx).is_empty() {
                    body = body.child(status.read(cx).clone());
                }
                let retryable = !locked
                    && items
                        .conversations
                        .values()
                        .any(|v| save_failed(v) || v.has_pending_save);
                acts = acts
                    .child(b_close("quit-cancel", "Cancel quit", false))
                    .when(!locked, |a| {
                        a.child(b_def("quit-copy", "Save a copy…", choose(Choice::Copy)))
                    })
                    .when(retryable, |a| {
                        a.child(
                            Btn::act("quit-retry", "Retry save", Btn::Primary, act(false)).small(),
                        )
                    })
                    .child(
                        Btn::ghost(
                            "quit-discard",
                            "Quit without saving…",
                            choose(Choice::Discard),
                        )
                        .small(),
                    );
                "Unsaved work"
            }
            Choice::Discard => {
                body = body
                    .child("Unsaved drafts, waiting questions and partial replies will be lost.")
                    .child("If removing history failed, a saved copy may remain on this device.");
                acts = acts
                    .child(b_def("discard-back", "Back", choose(Choice::Review)))
                    .child(
                        Btn::act(
                            "discard-confirm",
                            "Discard changes and quit",
                            Btn::Danger,
                            act(true),
                        )
                        .small(),
                    );
                "Discard unsaved work?"
            }
            Choice::Copy => {
                let home = std::env::home_dir().unwrap_or_else(|| svc.data_dir());
                let downloads = home.join("Downloads");
                let fname = format!(
                    "Cloak recovery {}.txt",
                    chrono::Utc::now().format("%Y-%m-%d %H%M%S")
                );
                let copy_ctx = CopyCtx {
                    svc: svc.clone(),
                    wk: items.clone(),
                    who,
                    ch: choice.clone(),
                    st: status.clone(),
                    home,
                    fname: fname.clone(),
                };
                let save = |path: Option<std::path::PathBuf>| {
                    let cc = copy_ctx.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        spawn_copy_save(cc.clone(), path.clone(), cx)
                    }
                };
                body = body.child(
                    "Anyone with the file can read these chats, drafts and waiting questions.",
                );
                acts = acts
                    .child(b_def("copy-back", "Back", choose(Choice::Review)))
                    .child(b_def("copy-choose", "Choose location…", save(None)).disabled(locked))
                    .when(downloads.is_dir(), |a| {
                        a.child(
                            Btn::act(
                                "copy-downloads",
                                "Save in Downloads",
                                Btn::Primary,
                                save(Some(downloads.join(&fname))),
                            )
                            .small()
                            .disabled(locked),
                        )
                    });
                "Save a plain text copy?"
            }
        };
        dlg_shell(dialog, title, false, body, acts, w)
    });
}

async fn copy_reviewed(
    svc: &DesktopService,
    rev: &Unwritten,
    win: AnyWindowHandle,
    path: std::path::PathBuf,
    cx: &mut AsyncApp,
) -> &'static str {
    let current = cx.update(|cx| {
        if cx.global::<Windows>().review.get(&Review::Quit) != Some(&win) || !is_unlocked(svc) {
            return false;
        }
        let (writing, mut latest) = collect_editors(cx, false);
        if writing {
            return false;
        }
        latest.add_pending(svc);
        for id in rev.conversations.keys().chain(&rev.missing) {
            latest.include(svc, id);
        }
        latest.same_work(rev)
    });
    if !current {
        return "The work changed. Select Retry to review the latest changes before copying.";
    }
    let text = rev.text();
    if smol::unblock(move || save_copy(&path, &text)).await.is_ok() {
        "Text copy saved. This doesn’t change what’s saved in Cloak."
    } else {
        "Couldn’t create the copy. Choose a new filename in a writable folder."
    }
}

fn save_copy(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = cloak_core::storage::create_new_owner_only_file(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}
