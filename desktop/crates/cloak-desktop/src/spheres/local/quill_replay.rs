//! Optional paper walkthrough, kept only in this window.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
pub(super) use cloak_core::predict::replay::Replay;
use cloak_core::predict::replay::Step;
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::*;

impl WorkspaceWindow {
    pub(super) fn replay_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sample = local_ui_entity(&self.window_id, cx).read(cx).quill_replay;
        let replace = |next| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                this.update_local_ui(cx, |ui| ui.quill_replay = next);
            }
        };
        let mut actions = UiSurface::row_wrap();
        let Some(replay) = sample else {
            let start = replace(Some(Replay::default()));
            return actions.child(Btn::v_ghost(
                "quill-replay-start",
                "Try a fictional forecast",
                start,
                cx,
            ));
        };
        let mut choices = UiSurface::row_wrap();
        let prefix = if replay.step == Step::Forecast {
            "example"
        } else {
            "outcome"
        };
        for (i, (label, choice)) in replay.choices().into_iter().enumerate() {
            let id = format!("quill-{prefix}-{i}");
            choices = choices.child(Btn::v_choice(
                id,
                label,
                replay == choice,
                replace(Some(choice)),
                cx,
            ));
        }
        if let Some((label, next)) = replay.next_step() {
            let id = if next.step == Step::Morning {
                "quill-replay-morning"
            } else {
                "quill-replay-result"
            };
            actions = actions.child(Btn::v_primary(id, label, false, replace(Some(next)), cx));
        }
        if replay.step != Step::Forecast {
            let again = Replay {
                example: replay.example,
                ..Default::default()
            };
            actions = actions.child(Btn::v_ghost(
                "quill-replay-again",
                "Compare again",
                replace(Some(again)),
                cx,
            ));
        }
        let prompt = "Will everyone have access by January 31? Your call is No. \
                      The publisher’s release log decides at 11:59 pm Eastern on January 31, 2027. Nothing is saved.";
        let close = Btn::v_ghost("quill-replay-close", "Close example", replace(None), cx);
        UiSurface::col()
            .child(UiSurface::heading_sm("Atlas 4 · Fictional forecast"))
            .child(UiSurface::quiet_wrap(prompt, cx))
            .child(choices)
            .child(UiSurface::quiet_wrap(replay.explanation(), cx))
            .child(actions.child(close))
    }
}
