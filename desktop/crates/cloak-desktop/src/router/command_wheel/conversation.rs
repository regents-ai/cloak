//! One foreground, local Ask conversation. Dictation in notes and Chat stays draft-only.
use super::*;
use cloak_desktop_service::domains::voice::{PlaybackState, VoiceInput};
use std::time::Instant;

#[derive(PartialEq, Eq)]
enum Turn {
    Listening,
    Ready,
    Preparing,
    Waiting,
    Reading,
}

pub(super) struct VoiceCall {
    pub(super) mic: DictationSession,
    service_generation: u64,
    turn: Turn,
    echo: Option<(String, Instant)>,
    _task: Task<()>,
}

fn words(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl VoiceCall {
    fn is_echo(&self, speech: &str) -> bool {
        self.echo.as_ref().is_some_and(|(reply, time)| {
            (self.turn == Turn::Reading || time.elapsed() < Duration::from_millis(1250))
                && reply.contains(&format!(" {speech} "))
        })
    }
}

impl WorkspaceWindow {
    pub(super) fn voice_call(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .is_some_and(|s| s.call.is_some())
    }

    pub(super) fn start_call(&mut self, mac: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let lang = st.quick_bar.language;
        let service_generation = self.session.read(cx).service_generation;
        let mic = match self.service.voice_start_conversation(lang, mac) {
            Ok(mic) => mic,
            Err(reason) => return self.set_quick_bar_status(&reason, cx),
        };
        let generation = mic.generation();
        let task = cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(90))
                    .await;
                if !matches!(
                    weak.update_in(cx, |this, w, cx| {
                        if !this.shell_overlay_state(cx).is_some_and(|st| {
                            st.call
                                .as_ref()
                                .is_some_and(|call| call.mic.generation() == generation)
                        }) {
                            return false;
                        }
                        this.advance_call(w, cx);
                        this.voice_call(cx)
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        });
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.detach_quick_bar_run();
            st.quick_bar.last_status = None;
            st.call = Some(VoiceCall {
                mic,
                service_generation,
                turn: Turn::Listening,
                echo: None,
                _task: task,
            });
        });
        window.focus(&self.window_focus, cx);
        cx.notify();
    }

    pub(super) fn end_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.voice_call(cx) {
            return;
        }
        let (input, draft) = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.offer_mac_mic = st.quick_bar.active_run.is_none()
                && st.quick_bar.model.draft.is_empty()
                && st.call.as_ref().is_some_and(|c| c.mic.offer_mac_mic());
            st.call = None;
            st.quick_bar_prepare = None;
            (st.quick_bar.input.clone(), st.quick_bar.model.draft.clone())
        });
        self.stop_quick_bar_run_if_active(cx);
        if let Some(input) = input {
            input.update(cx, |i, cx| i.set_value(draft, window, cx));
        }
        cx.notify();
    }

    fn advance_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(call) = st.call.as_ref() else { return };
        if call.service_generation != self.session.read(cx).service_generation
            || !st.quick_bar.model.visible
            || self.active_review.is_some()
            || self.active_context_prompt.is_some()
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return self.end_call(window, cx);
        }
        let input = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let call = st.call.as_mut()?;
            match call.mic.next_voice_input() {
                Ok(Some(VoiceInput::Hearing(s))) => Some(Ok((s, false))),
                Ok(Some(VoiceInput::Question(s))) => Some(Ok((s, true))),
                Err(e) => Some(Err(e)),
                _ => None,
            }
        });
        if let Some(event) = input {
            let (text, ready) = match event {
                Err(reason) => {
                    self.end_call(window, cx);
                    return self.set_quick_bar_status(&reason, cx);
                }
                Ok(event) => event,
            };
            if text.chars().count() > InputCap::PROMPT {
                self.end_call(window, cx);
                return self
                    .set_quick_bar_status("This question is too long. Try a shorter one.", cx);
            }
            let command = words(&text);
            let stop = matches!(
                command.as_str(),
                "stop listening" | "end voice" | "deja de escuchar"
            );
            let cancel = matches!(
                command.as_str(),
                "stop" | "wait" | "cancel" | "para" | "espera" | "cancela"
            );
            // A command must still work when the reply itself mentions “stop”.
            if !stop
                && !cancel
                && self
                    .shell_overlay_state(cx)
                    .and_then(|st| st.call.as_ref())
                    .is_some_and(|call| call.is_echo(&command))
            {
                return;
            }
            let interrupt = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                let Some(call) = &mut st.call else {
                    return false;
                };
                let interrupt =
                    matches!(call.turn, Turn::Preparing | Turn::Waiting | Turn::Reading);
                st.quick_bar_prepare = None;
                st.quick_bar.last_status = None;
                let skip = ready && (stop || cancel || command.is_empty());
                st.quick_bar.model.draft = if skip { String::new() } else { text };
                call.turn = if ready && !skip {
                    Turn::Ready
                } else {
                    Turn::Listening
                };
                interrupt
            });
            if interrupt {
                self.stop_quick_bar_run_if_active(cx);
            }
            cx.notify();
            if ready && stop {
                return self.end_call(window, cx);
            }
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(call) = st.call.as_ref() else { return };
        match call.turn {
            Turn::Listening => {}
            Turn::Ready => {
                if st
                    .quick_bar
                    .active_run
                    .as_ref()
                    .is_some_and(|r| self.quick_bar_run_active(r))
                {
                    return;
                }
                if self.service.workspace_agent_snapshot().missing_local_model {
                    return self.end_call(window, cx);
                }
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        call.turn = Turn::Preparing;
                    }
                });
                if !self.send_quick_bar_message(None, window, cx) {
                    self.end_call(window, cx);
                }
            }
            Turn::Preparing => {
                if st.quick_bar_prepare.is_some() {
                    return;
                }
                if st.quick_bar.last_status.is_some() || st.quick_bar.active_run.is_none() {
                    return self.end_call(window, cx);
                }
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        call.turn = Turn::Waiting;
                    }
                });
            }
            Turn::Waiting => {
                let qb = &st.quick_bar;
                let run = self.inspect_quick_bar_run(
                    qb.active_run.as_ref(),
                    qb.active_run_service_gen,
                    cx,
                );
                if run.activity_label.is_some() {
                    return;
                }
                if run.cancelled {
                    // Stop in the answer panel cancels just this turn. End voice closes the mic.
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        if let Some(call) = &mut st.call {
                            call.turn = Turn::Listening;
                        }
                    });
                    return;
                }
                let (Some(id), Some(reply), None) =
                    (qb.speech_id(), run.answer_text, run.error_text)
                else {
                    return self.end_call(window, cx);
                };
                let lang = qb.language.or_else(|| call.mic.speech_language());
                let status = self.service.voice_speak_reply(&id, &reply, lang, true);
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        match status {
                            Ok(_) => {
                                call.turn = Turn::Reading;
                                call.echo = Some((format!(" {} ", words(&reply)), Instant::now()));
                            }
                            Err(reason) => {
                                call.turn = Turn::Listening;
                                st.quick_bar.last_status = Some(reason);
                            }
                        }
                    }
                });
                cx.notify();
            }
            Turn::Reading => {
                let playback = self.service.voice_playback_state();
                if playback
                    .active_turn()
                    .is_some_and(|id| st.quick_bar.speech_id().as_deref() == Some(id))
                {
                    return;
                }
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        call.turn = Turn::Listening;
                        if let Some((_, when)) = &mut call.echo {
                            *when = Instant::now();
                        }
                    }
                    if let PlaybackState::Error { reason } = playback {
                        st.quick_bar.last_status = Some(reason);
                    }
                });
                cx.notify();
            }
        }
    }
}
