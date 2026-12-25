//! Optional walkthrough. State is local to this window and discarded on close.
use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::quill::replay::{Example, Outcome};
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::*;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Forecast,
    Morning,
    Result,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Replay {
    step: Step,
    example: Example,
    outcome: Outcome,
}

impl WorkspaceWindow {
    pub(super) fn replay_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sample = local_ui_entity(&self.window_id, cx).read(cx).quill_replay;
        let replace = |next| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                this.update_local_ui(cx, |ui| ui.quill_replay = next);
            }
        };
        let Some(sample) = sample else {
            return UiSurface::row_wrap()
                .child(Btn::v_ghost(
                    "quill-replay-start",
                    "Try a fictional forecast",
                    replace(Some(Replay::default())),
                    cx,
                ))
                .into_any_element();
        };
        let Replay {
            step,
            example,
            outcome,
        } = sample;
        let mut body = UiSurface::col()
            .gap_2()
            .child(UiSurface::heading_sm("Atlas 4  ·  Fictional replay"))
            .child(UiSurface::quiet(
                "Sample data only. Nothing is saved and no money moves.",
                cx,
            ))
            .child(UiSurface::heading_sm(
                "Will everyone have access by January 31?  ·  No",
            ))
            .child(UiSurface::quiet(
                "The publisher’s release log decides at 11:59 pm Eastern on January 31, 2027.",
                cx,
            ));
        let mut actions = UiSurface::row_wrap();
        match step {
            Step::Forecast => {
                let mut cases = UiSurface::row_wrap();
                for (index, (choice, label)) in Example::ALL.into_iter().enumerate() {
                    cases = cases.child(Btn::view(
                        format!("quill-example-{index}"),
                        label,
                        if choice == example {
                            Btn::Primary
                        } else {
                            Btn::Secondary
                        },
                        false,
                        replace(Some(Replay {
                            example: choice,
                            ..sample
                        })),
                        cx,
                    ));
                }
                body = body
                    .child(UiSurface::quiet(
                        "January 4, 09:14:00 Eastern  ·  Compare a rule or a price at send time.",
                        cx,
                    ))
                    .child(cases)
                    .child(UiSurface::quiet(example.explanation(), cx));
                actions = actions.child(Btn::view(
                    "quill-replay-morning",
                    "Next morning",
                    Btn::Primary,
                    false,
                    replace(Some(Replay {
                        step: Step::Morning,
                        ..sample
                    })),
                    cx,
                ));
            }
            Step::Morning => {
                body = body
                    .child(UiSurface::heading_sm("January 5  ·  Invitations go out"))
                    .child(UiSurface::quiet(
                        "The private preview requires an invitation. The public release question stays open.",
                        cx,
                    ))
                    .child(UiSurface::quiet(example.explanation(), cx));
                actions = actions.child(Btn::view(
                    "quill-replay-result",
                    "See the outcome",
                    Btn::Primary,
                    false,
                    replace(Some(Replay {
                        step: Step::Result,
                        ..sample
                    })),
                    cx,
                ));
            }
            Step::Result => {
                let mut results = UiSurface::row_wrap();
                for (index, (choice, label)) in [
                    (Outcome::Missed, "Deadline missed"),
                    (Outcome::Released, "Released on time"),
                    (Outcome::Disputed, "Disputed"),
                    (Outcome::Void, "Void"),
                ]
                .into_iter()
                .enumerate()
                {
                    results = results.child(Btn::view(
                        format!("quill-outcome-{index}"),
                        label,
                        if choice == outcome {
                            Btn::Primary
                        } else {
                            Btn::Secondary
                        },
                        false,
                        replace(Some(Replay {
                            outcome: choice,
                            ..sample
                        })),
                        cx,
                    ));
                }
                body = body
                    .child(UiSurface::quiet(
                        "February 1  ·  Try a different outcome.",
                        cx,
                    ))
                    .child(results)
                    .child(UiSurface::quiet(example.settlement(outcome), cx));
            }
        }
        if step != Step::Forecast {
            actions = actions.child(Btn::v_ghost(
                "quill-replay-again",
                "Compare again",
                replace(Some(Replay {
                    example,
                    ..Replay::default()
                })),
                cx,
            ));
        }
        body.child(actions.child(Btn::v_ghost(
            "quill-replay-close",
            "Close example",
            replace(None),
            cx,
        )))
        .into_any_element()
    }
}
