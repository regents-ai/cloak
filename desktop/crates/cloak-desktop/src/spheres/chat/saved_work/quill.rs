//! Chat and pop-out share the service's pacing controls. Each owns its unsent instructions.
use super::*;
use cloak_core::skycloak::{PacingSnapshot, PacingState};
use gpui_kit::component::input::{Input, InputState};

const REDIRECT_MAX_CHARS: usize = 1_024;

#[derive(Clone, PartialEq, Eq)]
struct TaskTarget {
    scope: SaveAckScope,
    run_gen: u64,
}

impl TaskTarget {
    fn key(&self, prefix: &'static str, slug: &str) -> String {
        format!(
            "{prefix}-quill-{slug}-{}-{}-{}",
            self.scope.service_gen, self.scope.thread_id, self.run_gen
        )
    }
}

struct RedirectInput {
    target: TaskTarget,
    input: Entity<InputState>,
    _sub: Subscription,
}

#[derive(Default)]
pub(super) struct QuillState {
    redirect: Option<RedirectInput>,
}

#[derive(Clone, Copy)]
enum QuillCmd {
    Pause,
    Resume,
    Step,
}

impl QuillCmd {
    const fn spec(self, paused: bool) -> (&'static str, &'static str, Btn, &'static str) {
        match self {
            Self::Pause => ("pause", "Pause", Btn::Ghost, "Pause before the next step"),
            Self::Resume if paused => ("resume", "Resume", Btn::Primary, "Resume Quill task"),
            Self::Resume => ("resume", "Resume", Btn::Ghost, "Continue without pausing"),
            Self::Step => ("step", "Step", Btn::Ghost, "Run one step"),
        }
    }
}

impl SavedWork {
    pub(super) fn clear_quill_state(&mut self) {
        self.quill.redirect = None;
    }

    pub(super) fn clear_quill_for_thread(&mut self, id: &str) {
        let _ = self
            .quill
            .redirect
            .take_if(|r| r.target.scope.thread_id == id);
    }

    pub(super) fn sync_quill_state(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = &self.quill.redirect {
            let valid = !self.locked
                && self.view.as_ref().is_some_and(|v| {
                    v.thread.can_stop()
                        && v.scope == r.target.scope
                        && v.thread.active_run_generation == r.target.run_gen
                })
                && self
                    .matching_pacing(&r.target)
                    .is_some_and(|g| !matches!(g.state, PacingState::Stopped { .. }));
            if !valid {
                if !self.locked && self.chat_visible && r.input.focus_handle(cx).is_focused(w) {
                    w.focus(&self.input.focus_handle(cx), cx);
                }
                self.clear_quill_state();
            }
        }
    }

    fn matching_pacing(&self, target: &TaskTarget) -> Option<PacingSnapshot> {
        self.service
            .skycloak_thread_pacing(&target.scope.thread_id, target.run_gen)
            .filter(|g| g.thread_id == target.scope.thread_id && g.run_gen == target.run_gen)
    }

    fn require_live_pacing(
        &mut self,
        target: &TaskTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PacingSnapshot> {
        if self.locked || is_quitting(cx) {
            self.clear_quill_state();
            return None;
        }
        if !self.showing(&target.scope, cx) {
            self.refresh(w, cx);
            return None;
        }
        let gate = self
            .matching_pacing(target)
            .filter(|g| !matches!(g.state, PacingState::Stopped { .. }));
        if gate.is_none() {
            self.refresh(w, cx);
            if self
                .view
                .as_ref()
                .is_some_and(|v| v.thread.active_run_generation == target.run_gen)
            {
                self.message = Some("This task ended.".into());
            }
        }
        gate
    }

    fn run_quill_cmd(
        &mut self,
        target: &TaskTarget,
        cmd: QuillCmd,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gate) = self.require_live_pacing(target, w, cx) else {
            return;
        };
        if matches!(cmd, QuillCmd::Step) && !matches!(gate.state, PacingState::Paused { .. }) {
            self.message = Some("Pause before running one step.".into());
            self.refresh(w, cx);
            return;
        }
        let (tid, rg) = (target.scope.thread_id.as_str(), target.run_gen);
        let res = match cmd {
            QuillCmd::Pause => {
                self.service
                    .skycloak_pause_thread(tid, Some(rg), "Paused from Chat")
            }
            QuillCmd::Resume => self.service.skycloak_resume_thread(tid, Some(rg)),
            QuillCmd::Step => self.service.skycloak_step_thread(tid, Some(rg)),
        };
        self.message = res.err().map(|_| "Couldn’t update this task.".into());
        // Only the refreshed task can tell us whether the unsent redirect still belongs to it.
        self.refresh(w, cx);
    }

    fn toggle_quill_redirect(
        &mut self,
        target: &TaskTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .quill
            .redirect
            .as_ref()
            .is_some_and(|r| r.target == *target)
        {
            self.close_quill_redirect(w, cx);
            return;
        }
        if self.require_live_pacing(target, w, cx).is_none() {
            return;
        }
        // Always open a fresh ephemeral input; never reuse unsent chat or prior redirect drafts.
        let input = cx.new(|cx| {
            InputCap::capped_input(w, cx, "New instructions for this task…", REDIRECT_MAX_CHARS)
        });
        let sub_target = target.clone();
        let sub = cx.subscribe_in(&input, w, move |ed, _, ev: &InputEvent, w, cx| match ev {
            InputEvent::Change => {
                ed.message = None;
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false,
                shift: false,
            } => ed.submit_quill_redirect(&sub_target, w, cx),
            _ => {}
        });
        self.quill.redirect = Some(RedirectInput {
            target: target.clone(),
            input: input.clone(),
            _sub: sub,
        });
        self.message = None;
        w.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn close_quill_redirect(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.quill.redirect.take().is_some() {
            self.message = None;
            w.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn submit_quill_redirect(
        &mut self,
        target: &TaskTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.require_live_pacing(target, w, cx).is_none() {
            return;
        }
        let Some(redir_input) = self
            .quill
            .redirect
            .as_ref()
            .filter(|r| r.target == *target)
            .map(|r| r.input.clone())
        else {
            return;
        };
        let inp = redir_input.read(cx);
        if inp.is_composing() {
            return;
        }
        let note = inp.value().trim().to_owned();
        if note.is_empty() {
            self.message = Some("Enter new instructions.".into());
            cx.notify();
            return;
        }
        let res = self.service.skycloak_redirect_thread(
            &target.scope.thread_id,
            Some(target.run_gen),
            &note,
        );
        match res {
            Ok(_) => {
                self.quill.redirect = None;
                self.message = None;
                w.focus(&self.input.focus_handle(cx), cx);
            }
            Err(_) => self.message = Some("Couldn’t redirect this task.".into()),
        }
        self.refresh(w, cx);
    }

    pub(super) fn render_quill_strip(
        &self,
        v: &SavedThreadView,
        tight: bool,
        quitting: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.locked || !v.thread.can_stop() {
            return None;
        }
        let target = TaskTarget {
            scope: v.scope.clone(),
            run_gen: v.thread.active_run_generation,
        };
        let gate = self.matching_pacing(&target)?;
        if matches!(gate.state, PacingState::Stopped { .. }) {
            return None;
        }
        let prefix = Format::pick(self.secondary, "popout", "chat");
        let paused = matches!(gate.state, PacingState::Paused { .. });
        let status = format!(
            "Quill · {}",
            crate::spheres::task_pacing_label(&gate, "Running")
        );
        let tone = if paused {
            NoticeTone::SecurityOrange
        } else {
            NoticeTone::InfoBlue
        };
        let redirect = self.quill.redirect.as_ref().filter(|r| r.target == target);
        let mut row = UiSurface::row_wrap()
            .w_full()
            .gap_1()
            .child(sr_live("chat-quill-live", status.clone()))
            .child(StatusPill::label(status, tone, cx));
        let actions: &[QuillCmd] = match gate.state {
            PacingState::Paused { .. } => &[QuillCmd::Resume, QuillCmd::Step],
            PacingState::StepOnce => &[QuillCmd::Resume],
            _ => &[QuillCmd::Pause],
        };
        for &cmd in actions {
            let (slug, label, kind, tip) = cmd.spec(paused);
            let t = target.clone();
            row = row.child(
                comp_btn(
                    target.key(prefix, slug),
                    label,
                    kind,
                    tight,
                    cx.listener(move |e, _, w, cx| e.run_quill_cmd(&t, cmd, w, cx)),
                )
                .disabled(quitting)
                .tooltip(tip),
            );
        }
        let t = target.clone();
        row = row.child(
            comp_btn(
                target.key(prefix, "redirect"),
                "Redirect",
                Btn::active_kind(redirect.is_some()),
                tight,
                cx.listener(move |e, _, w, cx| e.toggle_quill_redirect(&t, w, cx)),
            )
            .disabled(quitting)
            .aria_expanded(redirect.is_some())
            .tooltip("Change the next step"),
        );
        let mut strip = v_flex().w_full().min_w_0().gap_1().child(row);
        if let Some(redir) = redirect {
            strip =
                strip.child(self.render_redirect_row(redir, prefix, paused, tight, quitting, cx));
        }
        Some(strip.into_any_element())
    }

    fn render_redirect_row(
        &self,
        redir: &RedirectInput,
        prefix: &'static str,
        paused: bool,
        tight: bool,
        quitting: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (composing, empty) = {
            let inp = redir.input.read(cx);
            (inp.is_composing(), inp.value().trim().is_empty())
        };
        let (esc_inp, t_sub) = (redir.input.clone(), redir.target.clone());
        let input_id = format!("{}-quill-redirect-input", prefix);
        let input_wrap = div()
            .id(redir.target.key(prefix, "redirect-wrap"))
            .when(tight, |el| el.w_full())
            .when(!tight, |el| el.flex_1().min_w(px(120.)))
            .capture_key_down(cx.listener(move |t, ev: &KeyDownEvent, w, cx| {
                let m = &ev.keystroke.modifiers;
                let plain = !m.platform && !m.control && !m.alt && !m.shift;
                if ev.keystroke.key == "escape" && plain && !esc_inp.read(cx).is_composing() {
                    t.close_quill_redirect(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                Input::new(&redir.input)
                    .id(input_id.clone())
                    .accessibility_id(input_id)
                    .aria_label("Redirect Quill task")
                    .small()
                    .disabled(quitting)
                    .w_full(),
            );
        let submit_lbl = Format::pick(paused, "Send & resume", "Send");
        let btns = h_flex()
            .flex_shrink_0()
            .gap_1()
            .items_center()
            .when(tight, |r| r.w_full().justify_end())
            .child(
                Btn::of(
                    redir.target.key(prefix, "redirect-cancel"),
                    "Cancel",
                    Btn::Ghost,
                    quitting,
                    cx.listener(|t, _, w, cx| t.close_quill_redirect(w, cx)),
                )
                .tooltip("Close without sending (Esc)"),
            )
            .child(
                Btn::of(
                    redir.target.key(prefix, "redirect-submit"),
                    submit_lbl,
                    Btn::Primary,
                    quitting || composing || empty,
                    cx.listener(move |t, _, w, cx| t.submit_quill_redirect(&t_sub, w, cx)),
                )
                .tooltip(Format::pick(
                    paused,
                    "Send and resume",
                    "Send at the next step",
                )),
            );
        h_flex()
            .id(redir.target.key(prefix, "redirect-row"))
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .when(tight, |r| r.flex_col().items_stretch().gap_1())
            .child(input_wrap)
            .child(btns)
            .into_any_element()
    }
}
