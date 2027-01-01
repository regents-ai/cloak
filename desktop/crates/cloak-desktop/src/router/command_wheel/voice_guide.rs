//! The current voice call sees only named Cloak controls painted in its own window.
use super::*;
use cloak_core::voice::guide::{Choice, Control, Guide};
use gpui_kit::component::WindowExt as _;
use std::cell::RefCell;
use std::time::Instant;

pub(super) type Screen = Rc<RefCell<Vec<Control>>>;

pub(super) struct FollowUp {
    page: CloakDestination,
    pub(super) idle_since: Option<Instant>,
    pub(super) choice: Choice,
}

impl FollowUp {
    pub(super) fn expired(
        &self,
        window: &Window,
        page: &CloakDestination,
        screen: &[Control],
    ) -> bool {
        self.idle_since
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(10))
            || !window.is_window_active()
            || self.page != *page
            || !self.choice.still_visible(screen)
    }
}

pub(super) struct Cue {
    guide: Guide,
    pub(super) in_transcript: bool,
    drawn: Rc<Cell<bool>>,
    started: Instant,
}

impl Cue {
    pub(super) fn new(guide: Guide, in_transcript: bool) -> Self {
        Self {
            guide,
            in_transcript,
            drawn: Rc::default(),
            started: Instant::now(),
        }
    }

    pub(super) fn ring_visible(&self) -> bool {
        self.started.elapsed() < Duration::from_millis(4500)
    }

    pub(super) fn feedback(
        &self,
        screen: &[Control],
        page: CloakDestination,
        spanish: bool,
    ) -> Option<(String, Option<FollowUp>)> {
        if self.guide.choice().is_some_and(|c| c.overview_only()) {
            return Some((
                Format::pick(
                    spanish,
                    "Puedo responder preguntas. No veo controles disponibles.",
                    "I can answer questions. There are no controls to highlight here.",
                )
                .into(),
                None,
            ));
        }
        let Some(choice) = self.guide.choice().filter(|c| c.still_visible(screen)) else {
            let message = Format::pick(
                spanish,
                "Ese control no está disponible aquí.",
                "That control isn’t available here.",
            );
            return Some((message.into(), None));
        };
        // A busy window may paint late. Only a painted ring confirms a selection.
        if !choice.asking() && !self.drawn.get() {
            return None;
        }
        let follow = FollowUp {
            idle_since: None,
            page,
            choice: choice.clone(),
        };
        let answer = choice.feedback(spanish);
        Some((answer, Some(follow)))
    }
}

impl WorkspaceWindow {
    pub(crate) fn begin_voice_frame(&self, cx: &App) {
        if let Some(call) = self.shell_overlay_state(cx).and_then(|st| st.call.as_ref()) {
            call.screen.borrow_mut().clear();
        }
    }

    // Labels are supplied by the controls, never by the contents of an input or a document.
    pub(crate) fn voice_ring(
        &self,
        id: &str,
        label: &str,
        group: &'static str,
        enabled: bool,
        current: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let state = self.shell_overlay_state(cx)?;
        let call = state.call.as_ref()?;
        if call.task.is_some()
            || (self.rail_peek_open && !matches!(group, "sidebar" | "voice controls"))
            || state.wheel.visible
            || self.onboarding.modal_open
            || self.active_context_prompt.is_some()
        {
            return None;
        }
        let owner = call.window;
        let screen = call.screen.clone();
        let control = Control {
            id: id.into(),
            label: label.into(),
            group,
            enabled,
            current,
        };
        let drawn = call
            .guide
            .as_ref()
            .filter(|cue| cue.ring_visible())
            .and_then(|cue| (cue.guide.choice()?.target()? == &control).then(|| cue.drawn.clone()));
        let highlight = drawn.is_some();
        let accent = cx.theme().primary;
        let round = id == "mic";
        let ring = canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                if w.window_handle() != owner {
                    return;
                }
                let outer = bounds.dilate(px(5.));
                let visible = !bounds.is_empty()
                    && !w.has_active_dialog(cx)
                    && outer.intersect(&w.content_mask().bounds) == outer;
                if visible {
                    let mut list = screen.borrow_mut();
                    if !list.iter().any(|c| c.id == control.id) {
                        list.push(control);
                    }
                }
                let Some(drawn) = drawn else { return };
                drawn.set(visible);
                if !visible {
                    return;
                }
                let radius = if round { px(40.) } else { px(9.) };
                for (outset, width, alpha) in [(5., 6., 0.17), (4., 2., 1.)] {
                    w.paint_quad(
                        fill(bounds.dilate(px(outset)), hsla(0., 0., 0., 0.))
                            .corner_radii(Corners::all(radius))
                            .border_widths(Edges::all(px(width)))
                            .border_color(accent.alpha(alpha)),
                    );
                }
            },
        )
        .absolute()
        .inset_0();
        if !highlight {
            return Some(ring.into_any_element());
        }
        let overlay = div()
            .id(format!("voice-guide-{id}"))
            .absolute()
            .inset_0()
            .child(ring)
            .test_support();
        Some(if cx.reduce_motion() {
            overlay.into_any_element()
        } else {
            overlay
                .with_animation(
                    "voice-guide-pulse",
                    Animation::new(Duration::from_millis(1400))
                        .repeat()
                        .with_max_fps(24.),
                    |el, t| el.opacity(0.8 + 0.2 * (std::f32::consts::TAU * t).cos()),
                )
                .into_any_element()
        })
    }
}
