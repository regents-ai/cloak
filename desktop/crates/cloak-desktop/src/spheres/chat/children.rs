//! Chat and detached windows display the same child receipts and edit only their own composer.
use super::saved_work::{SavedWork, is_quitting};
use cloak_core::agent_home::JobState;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::workspace_agent::{
    WorkTraceStep, WorkTraceStepKind, format_work_duration_ms,
};
use cloak_ui_kit::{BrandMark, Btn, ConfirmSheet, LucideIcon, UiSurface};
use gpui_kit::base::SelectableText;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use uuid::Uuid;

type ShowAgentHome = Rc<dyn Fn(&mut Window, &mut App)>;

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
        review: impl Fn(&mut Window, &mut App) + 'static,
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

    pub(super) fn row(&self, mid: u64, step: &WorkTraceStep, cx: &App) -> Option<AnyElement> {
        let WorkTraceStepKind::Child { id, state, .. } = step.kind else {
            return None;
        };
        let mut row = h_flex()
            .id(format!("child-{id}"))
            .min_w_0()
            .w_full()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(BrandMark::icon(LucideIcon::Users, 14.).text_color(cx.theme().muted_foreground))
            .child(
                div()
                    .flex_1()
                    .min_w(px(96.))
                    .text_sm()
                    .truncate()
                    .child(step.tool_name.clone()),
            )
            .child(UiSurface::quiet(step.summary.clone(), cx))
            .when_some(
                (step.elapsed_ms > 0).then(|| format_work_duration_ms(step.elapsed_ms)),
                |r, time| r.child(UiSurface::quiet(time, cx)),
            );
        let c = self.clone();
        let kind = step.kind;
        let button = match state {
            JobState::Completed if self.has_project => Btn::ghost(
                format!("child-open-{id}"),
                "Open result",
                move |_, w, cx| c.open(mid, kind, w, cx),
            ),
            JobState::Queued | JobState::Running if self.has_project => {
                Btn::ghost(format!("child-stop-{id}"), "Stop", move |_, w, cx| {
                    c.open(mid, kind, w, cx)
                })
            }
            JobState::Completed | JobState::Running | JobState::Queued => Btn::ghost(
                format!("child-review-{id}"),
                "Agent Home",
                move |_, w, cx| (c.review)(w, cx),
            ),
            JobState::AwaitingApproval | JobState::Reconciling | JobState::StopUnconfirmed => {
                Btn::ghost(format!("child-review-{id}"), "Review", move |_, w, cx| {
                    (c.review)(w, cx)
                })
            }
            _ => return Some(row.into_any_element()),
        };
        row = row.child(button.xsmall());
        Some(row.into_any_element())
    }

    fn open(&self, mid: u64, kind: WorkTraceStepKind, w: &mut Window, cx: &mut App) {
        let WorkTraceStepKind::Child {
            id,
            state,
            delivered,
        } = kind
        else {
            return;
        };
        if is_quitting(cx) || !self.current(mid, id, cx) {
            return;
        }
        let stop = state != JobState::Completed;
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
                        .when(ok && !delivered, |r| {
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
