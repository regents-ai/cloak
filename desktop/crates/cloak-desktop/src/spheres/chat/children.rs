//! Chat and detached windows display the same child receipts and edit only their own composer.
use super::saved_work::{SavedWork, is_quitting};
use cloak_core::agent_home::JobState;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::workspace_agent::{ChildActivity, ChildRole};
use cloak_ui_kit::{Btn, ConfirmSheet};
use gpui_kit::base::SelectableText;
use gpui_kit::component::{WindowExt as _, h_flex};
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

    pub(super) fn action(&self, mid: u64, child: ChildActivity, name: &str) -> Option<AnyElement> {
        use JobState::*;
        let (key, label) = match child.state {
            Reconciling | StopUnconfirmed => ("review", "Check status"),
            _ if child.role == ChildRole::Review => return None,
            Completed if self.has_project => ("open", "Open result"),
            Queued | Running if self.has_project && child.role == ChildRole::Gemini => {
                ("stop", "Stop")
            }
            AwaitingApproval => ("review", "Review"),
            Completed | Running | Queued | SuspendedOnSleep => ("review", "Agents"),
            _ => return None,
        };
        let c = self.clone();
        let id = child.id;
        let hint = format!("{label} · {name} · {}", &id.to_string()[..8]);
        let name = name.to_owned();
        let button = Btn::ghost(format!("child-{key}-{id}"), label, move |_, w, cx| {
            if key == "review" {
                (c.review)(id, w, cx);
            } else {
                c.open(mid, child, name.clone(), w, cx);
            }
        });
        Some(button.accessibility_label(hint).into_any_element())
    }

    fn open(&self, mid: u64, child: ChildActivity, name: String, w: &mut Window, cx: &mut App) {
        let id = child.id;
        if !self.current(mid, id, cx) {
            return;
        }
        let stop = child.state != JobState::Completed;
        let scope = self.editor.read(cx).current_scope().cloned();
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
                if w.has_active_dialog(cx) || !controls.current(mid, id, cx) {
                    return;
                }
                let ok = result.is_ok();
                let text = result.unwrap_or_else(|e| e);
                let title = format!("{name} · {}", if ok { "Result" } else { "Task" });
                w.open_dialog(cx, move |d, w, cx| {
                    let current = controls.current(mid, id, cx)
                        && controls.editor.read(cx).current_scope() == scope.as_ref();
                    let mut footer = h_flex().flex_wrap().justify_end().gap_2();
                    if current && ok && controls.editor.read(cx).follow_up_ready(cx) {
                        let draft = |key, label, prompt: String| {
                            let c = controls.clone();
                            Btn::ghost(key, label, move |_, w, cx| {
                                if c.current(mid, id, cx)
                                    && let Some(input) = c
                                        .editor
                                        .update(cx, |e, cx| e.insert_follow_up(&prompt, w, cx))
                                {
                                    w.close_dialog(cx);
                                    w.focus(&input, cx);
                                }
                            })
                        };
                        let task = child.reference();
                        footer = footer.child(draft(
                            "child-reply",
                            "Reply",
                            format!("Follow up with {name} on {task}. "),
                        ));
                        if !child.delivered {
                            footer = footer.child(draft(
                                "child-continue",
                                "Continue",
                                format!("Use the result from {name} for {task} to continue."),
                            ));
                        }
                    } else if current && !ok {
                        let show = controls.review.clone();
                        footer = footer.child(Btn::ghost(
                            "child-status",
                            "Check status",
                            move |_, w, cx| {
                                w.close_dialog(cx);
                                show(id, w, cx);
                            },
                        ));
                    }
                    let visible = if current {
                        text.clone()
                    } else {
                        "This task is no longer available.".to_owned()
                    };
                    ConfirmSheet::dialog(d, title.clone(), 480.)
                        .w((w.viewport_size().width - px(24.)).min(px(480.)))
                        .child(
                            ConfirmSheet::clamped_scroll("child-output", w)
                                .child(SelectableText::new("child-text", visible)),
                        )
                        .footer(footer.child(Btn::ghost("child-done", "Done", |_, w, cx| {
                            w.close_dialog(cx)
                        })))
                });
            });
        })
        .detach();
    }

    fn current(&self, mid: u64, id: Uuid, cx: &App) -> bool {
        !is_quitting(cx)
            && self.service.workspace_child_visible(&self.thread, mid, id)
            && self
                .editor
                .read(cx)
                .current_scope()
                .is_some_and(|s| s.thread_id == self.thread)
    }
}
