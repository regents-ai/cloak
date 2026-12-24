use std::time::{Duration, Instant};

use cloak_desktop_service::domains::voice::DictationState;
use cloak_desktop_service::{ChatMode, ConversationThread, SaveAckScope};
use cloak_ui_kit::{BrandMark, Btn, LucideIcon};
use gpui_kit::base::motion::Easing;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ChatCtx, ChatViewCtx};

const SUGGESTIONS: &[(&str, &str)] = &[
    (
        "Turn notes into next steps",
        "Turn these notes into next steps. Include owners and dates where known.\n\n",
    ),
    (
        "Reply to a difficult email",
        "Draft a calm, direct reply to this email.\n\n",
    ),
    (
        "Compare two offers",
        "Compare these offers and list the questions I should ask before deciding.\n\n",
    ),
    (
        "Prepare for a meeting",
        "Make a short agenda for this meeting. Start with the decision we need.\n\n",
    ),
];
const PROJECT: &[(&str, &str)] = &[
    (
        "Show me around this project",
        "Read the project and explain where to start. Leave the files unchanged.",
    ),
    (
        "Find unfinished work",
        "Find unfinished work and point me to the relevant files. Leave the files unchanged.",
    ),
    (
        "Review recent changes",
        "Summarize recent edits and flag anything worth a closer look. Leave the files unchanged.",
    ),
];

struct Rotation {
    index: usize,
    changed: Option<Instant>,
    hovered: bool,
    focus: FocusHandle,
    timer: Option<Task<()>>,
}

#[derive(IntoElement)]
pub(super) struct Starter {
    ctx: ChatCtx,
    target: (SaveAckScope, u64),
    project: bool,
}

impl Starter {
    pub(super) fn for_thread(
        vc: &ChatViewCtx<'_>,
        t: &ConversationThread,
        cx: &App,
    ) -> Option<Self> {
        let ui = vc.ui.read(cx);
        let input = vc.chat_input.read(cx);
        if vc.sess.locked
            || ui.s.picker_open
            || ui.s.folder_picker_open
            || ui.dictation_generation.is_some()
            || matches!(vc.voice.dictation_state, DictationState::Listening { .. })
            || !input.value().is_empty()
            || !t.draft.is_empty()
            || t.has_pending_work()
            || !t.messages.is_empty()
        {
            return None;
        }
        let editor = vc.saved_work.read(cx);
        if editor.protected_draft(&t.id, cx).is_some()
            || editor.has_open_edits(&t.id, vc.saved_work.entity_id(), cx)
        {
            return None;
        }
        let project = t.mode == ChatMode::Agent
            && vc
                .ws
                .grants
                .iter()
                .any(|g| !g.revoked && t.project_grant_id.as_ref() == Some(&g.id));
        Some(Self {
            ctx: vc.ctx(),
            target: editor.attachment_target(t, cx)?,
            project,
        })
    }

    fn insert(&self, draft: &'static str, w: &mut Window, cx: &mut App) {
        let ui = self.ctx.ui.read(cx);
        if ui.dictation_generation.is_some()
            || ui.s.folder_picker_open
            || ui.s.picker_open
            || !self.ctx.is_live_unlocked_normal(cx)
            || w.has_active_dialog(cx)
        {
            return;
        }
        self.ctx.saved_work.update(cx, |editor, cx| {
            editor.insert_starter(&self.target, draft, w, cx);
        });
        self.ctx.notify(cx);
    }
}

impl Rotation {
    fn rotating(&self, w: &mut Window, cx: &mut App) -> bool {
        !self.hovered
            && !self.focus.is_focused(w)
            && !w.is_a11y_active()
            && w.is_window_active()
            && w.is_visible()
            && !cx.reduce_motion()
            && !w.has_active_dialog(cx)
    }

    fn schedule(&mut self, count: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.rotating(w, cx) {
            self.timer = None;
            self.changed = None;
        } else if self.timer.is_none() {
            self.timer = Some(cx.spawn_in(w, async move |weak, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let _ = weak.update_in(cx, |state, w, cx| {
                    state.timer = None;
                    if state.rotating(w, cx) {
                        state.index = (state.index + 1) % count;
                        state.changed = Some(cx.background_executor().now());
                        cx.notify();
                    }
                });
            }));
        }
    }
}

impl RenderOnce for Starter {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let items = if self.project { PROJECT } else { SUGGESTIONS };
        let key = format!("starter-{}-{}", self.target.0.thread_id, self.project);
        let rotation = w.use_keyed_state(key, cx, |_, cx| Rotation {
            index: 0,
            changed: None,
            hovered: false,
            focus: cx.focus_handle(),
            timer: None,
        });
        rotation.update(cx, |r, cx| r.schedule(items.len(), w, cx));
        let r = rotation.read(cx);
        let (label, draft) = items[r.index];
        let old = items[(r.index + items.len() - 1) % items.len()].0;
        let fade = r.changed.map_or(1., |then| {
            let t = cx
                .background_executor()
                .now()
                .saturating_duration_since(then)
                .as_secs_f32()
                / 0.16;
            if t >= 1. {
                return 1.;
            }
            w.request_animation_frame();
            Easing::CubicBezier {
                x1: 0.23,
                y1: 1.,
                x2: 0.32,
                y2: 1.,
            }
            .sample(t)
        });
        let focus = r.focus.clone();
        let text = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(div().truncate().opacity(fade).child(label))
            .when(fade < 1., |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .truncate()
                        .opacity(1. - fade)
                        .child(old),
                )
            });
        let id = format!(
            "chat-start-prompt-{}-{}-{}",
            self.target.0.thread_id, self.project, r.index
        );
        Btn::interactive(id, move |_, w, cx| self.insert(draft, w, cx))
            .outline()
            .small()
            .w_full()
            .max_w(px(302.))
            .h(px(38.))
            .track_focus(&focus)
            .accessibility_label(format!("Insert prompt: {label}"))
            .on_hover(move |over, _, cx| {
                rotation.update(cx, |r, cx| {
                    r.hovered = *over;
                    cx.notify();
                })
            })
            .child(
                h_flex().w_full().items_center().gap_2().child(text).child(
                    BrandMark::icon(LucideIcon::ArrowRight, 14.).text_color(cx.theme().primary),
                ),
            )
    }
}
