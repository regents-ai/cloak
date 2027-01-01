//! Quit and update flush orchestration, unsaved-work review modal, and recovery copy export.

use super::*;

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

pub(super) fn live_editors(cx: &App) -> Vec<Entity<SavedWork>> {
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
        let mut idle_wait_ms = 20u64;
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
                    .timer(Duration::from_millis(idle_wait_ms))
                    .await;
                idle_wait_ms = (idle_wait_ms * 2).min(80);
            } else {
                idle_wait_ms = 20;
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
                        "Cancel quit to keep editing your unsaved work.",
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
