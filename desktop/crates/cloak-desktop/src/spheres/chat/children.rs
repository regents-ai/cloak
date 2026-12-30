//! Chat and detached windows display the same child receipts and edit only their own composer.
use super::saved_work::{SavedWork, is_quitting};
use cloak_core::agent_home::JobState;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::workspace_agent::{ChildActivity, ChildRole};
use cloak_ui_kit::{Btn, ConfirmSheet};
use gpui_kit::base::SelectableText;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use uuid::Uuid;

type ShowAgentHome = Rc<dyn Fn(Uuid, &mut Window, &mut App)>;

#[derive(Clone)]
pub(super) struct ChildControls {
    service: DesktopService,
    thread: String,
    has_project: bool,
    editor: Entity<SavedWork>,
    review: ShowAgentHome,
}

impl ChildControls {
    pub(super) fn new(
        service: &DesktopService,
        thread: Option<&super::ConversationThread>,
        grants: &[super::ProjectGrant],
        editor: &Entity<SavedWork>,
        review: impl Fn(Uuid, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            service: service.clone(),
            thread: thread.map(|t| t.id.clone()).unwrap_or_default(),
            has_project: thread
                .and_then(|t| t.project_grant_id.as_ref())
                .is_some_and(|id| grants.iter().any(|grant| grant.id == *id && !grant.revoked)),
            editor: editor.clone(),
            review: Rc::new(review),
        }
    }

    pub(super) fn action(&self, mid: u64, child: ChildActivity) -> Option<AnyElement> {
        use JobState::*;
        let id = child.id;
        let c = self.clone();
        let show = self.review.clone();
        let review = move |_: &ClickEvent, w: &mut Window, cx: &mut App| show(id, w, cx);
        let open = move |_: &ClickEvent, w: &mut Window, cx: &mut App| c.open(mid, child, w, cx);
        let key = format!("child-review-{id}");
        let button = match child.state {
            Reconciling | StopUnconfirmed => Btn::ghost(key, "Check status", review),
            _ if child.role == ChildRole::Review => return None,
            Completed if self.has_project => {
                Btn::ghost(format!("child-open-{id}"), "Open result", open)
            }
            Queued | Running if self.has_project && child.role == ChildRole::Gemini => {
                Btn::ghost(format!("child-stop-{id}"), "Stop", open)
            }
            AwaitingApproval => Btn::ghost(key, "Review", review),
            Completed | Running | Queued | SuspendedOnSleep => Btn::ghost(key, "Agents", review),
            _ => return None,
        };
        Some(button.xsmall().into_any_element())
    }

    fn open(&self, mid: u64, child: ChildActivity, w: &mut Window, cx: &mut App) {
        let id = child.id;
        if is_quitting(cx) || !self.current(mid, id, cx) {
            return;
        }
        let stop = child.state != JobState::Completed;
        let (svc, tid, win, controls) = (
            self.service.clone(),
            self.thread.clone(),
            w.window_handle(),
            self.clone(),
        );
        cx.spawn(async move |cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if stop {
                        svc.workspace_stop_child(&tid, mid, id)
                            .map(|_| String::new())
                    } else {
                        svc.workspace_child_preview(&tid, mid, id)
                    }
                })
                .await;
            if stop && result.is_ok() {
                return;
            }
            let _ = win.update(cx, move |_, w, cx| {
                if is_quitting(cx) || w.has_active_dialog(cx) || !controls.current(mid, id, cx) {
                    return;
                }
                let ok = result.is_ok();
                let text = result.unwrap_or_else(|e| e);
                w.open_dialog(cx, move |d, w, cx| {
                    let c = controls.clone();
                    let footer = h_flex()
                        .justify_end()
                        .gap_2()
                        .when(ok, |r| {
                            r.child(Btn::ghost("child-reply", "Reply", move |_, w, cx| {
                                c.draft(mid, id, true, w, cx);
                            }))
                        })
                        .when(ok && !child.delivered, |r| {
                            let c = controls.clone();
                            r.child(Btn::ghost("child-continue", "Continue", move |_, w, cx| {
                                c.draft(mid, id, false, w, cx);
                            }))
                        })
                        .child(Btn::ghost("child-done", "Done", |_, w, cx| {
                            w.close_dialog(cx)
                        }));
                    let visible = if controls.current(mid, id, cx) {
                        text.clone()
                    } else {
                        String::new()
                    };
                    ConfirmSheet::dialog(d, if ok { "Agent result" } else { "Agent task" }, 480.)
                        .w((w.viewport_size().width - px(24.)).min(px(480.)))
                        .child(
                            ConfirmSheet::clamped_scroll("child-output", w)
                                .child(SelectableText::new("child-text", visible)),
                        )
                        .footer(footer)
                });
            });
        })
        .detach();
    }

    fn current(&self, mid: u64, id: Uuid, cx: &App) -> bool {
        self.service.workspace_child_visible(&self.thread, mid, id)
            && self
                .editor
                .read(cx)
                .current_scope()
                .is_some_and(|s| s.thread_id == self.thread)
    }

    fn draft(&self, mid: u64, id: Uuid, reply: bool, w: &mut Window, cx: &mut App) {
        if !self.current(mid, id, cx) {
            return;
        }
        // Start a draft, never send an answer or buy a new prediction on the user's behalf.
        let prompt = if reply {
            format!("Follow up on task {id}. ")
        } else {
            format!("Use the result of task {id} to continue.")
        };
        self.editor
            .update(cx, |e, cx| e.insert_follow_up(&self.thread, &prompt, w, cx));
        w.close_dialog(cx);
    }
}
