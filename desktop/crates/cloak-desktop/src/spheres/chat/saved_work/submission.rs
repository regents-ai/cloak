//! Hand a frozen message to the service while the composer accepts the next draft.

use super::*;

impl SavedWork {
    pub(crate) fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.capture(w, cx);
        let Some(v) = &self.view else { return };
        if is_quitting(cx)
            || self.dictation.is_some()
            || v.thread.draft_submission_busy()
            || self.submits.contains_key(&self.thread_id)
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
        if v.attachment_issue(&self.displayed).is_some() {
            return;
        }
        self.submits.insert(
            self.thread_id.clone(),
            Submit {
                scope: v.scope.clone(),
                text: self.displayed.to_string(),
                queue: v.thread.run_state.is_active(),
                rev: dirty.is_none().then_some(v.draft_rev),
                next: String::new(),
            },
        );
        self.show_text(w, cx);
        self.write_next(w, cx);
        cx.notify();
    }

    pub(super) fn cancel_pending_sends(&mut self) {
        for (_, sub) in std::mem::take(&mut self.submits) {
            self.keep_unsent(sub, false);
        }
    }

    // The first message is normally already the saved draft. If it is not, keep
    // both pieces in the local copy for comparison. Never send the combination.
    fn keep_unsent(&mut self, sub: Submit, changed_elsewhere: bool) {
        let id = sub.scope.thread_id.clone();
        if sub.next.is_empty() && !changed_elsewhere {
            return;
        }
        let mut text = sub.next;
        if changed_elsewhere || self.edits.contains_key(&id) {
            if !text.is_empty() {
                text.insert_str(0, "\n\n");
            }
            text.insert_str(0, &sub.text);
        }
        self.edits.insert(
            id,
            Edit {
                scope: sub.scope,
                expected: sub.rev.unwrap_or_default(),
                text,
                conflict: true,
            },
        );
    }

    pub(super) fn dispatch_next(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        while let Some((id, sub)) = self
            .submits
            .iter()
            .find(|(id, _)| self.edits.get(*id).is_none_or(|e| e.conflict))
        {
            let id = id.clone();
            let Some(rev) = sub.rev.filter(|_| !self.edits.contains_key(&id)) else {
                if let Some(sub) = self.submits.remove(&id) {
                    self.keep_unsent(sub, false);
                }
                if self.thread_id == id {
                    self.show_text(w, cx);
                    cx.notify();
                }
                continue;
            };
            let (scope, text, queue) = (sub.scope.clone(), sub.text.clone(), sub.queue);
            let req = format!(
                "{}-{}-{}-{}-{}",
                self.window_key, scope.service_gen, id, scope.thread_gen, rev
            );
            let svc = self.service.clone();
            self.writing = Some(id.clone());
            let sent_scope = scope.clone();
            let task = cx.background_spawn(async move {
                if queue {
                    svc.chat_queue_draft_scoped(&scope, rev)
                } else {
                    svc.chat_start_turn_scoped(&scope, rev, &req, &text)
                        .map(|r| r.thread)
                }
            });
            cx.spawn_in(w, async move |weak, cx| {
                let result = task.await;
                let _ = weak.update_in(cx, |ed, w, cx| {
                    ed.capture(w, cx);
                    ed.writing = None;
                    if ed
                        .submits
                        .get(&id)
                        .is_some_and(|s| s.scope == sent_scope && s.rev == Some(rev))
                        && let Some(sub) = ed.submits.remove(&id)
                    {
                        let visible = ed.view.as_ref().is_some_and(|v| v.scope == sub.scope);
                        let message = match result {
                            Ok(v) if v.scope == sub.scope => {
                                if !sub.next.is_empty() {
                                    ed.edits.insert(
                                        id.clone(),
                                        Edit {
                                            scope: sub.scope,
                                            expected: v.draft_rev,
                                            text: sub.next,
                                            conflict: !v.draft.is_empty(),
                                        },
                                    );
                                }
                                None
                            }
                            Ok(_) => None,
                            Err(err) => {
                                ed.keep_unsent(
                                    sub,
                                    matches!(err, StartTurnError::DraftConflict(_)),
                                );
                                start_error(err)
                            }
                        };
                        if visible {
                            ed.message = message;
                            ed.refresh(w, cx);
                        }
                    }
                    ed.write_next(w, cx);
                });
            })
            .detach();
            return true;
        }
        false
    }
}
