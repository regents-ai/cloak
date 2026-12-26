//! One explicitly started local Ask conversation. Dictation in notes and Chat stays draft-only.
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
    parked_draft: String,
    indicator: Option<std::sync::Arc<cloak_platform::NativeTrayHandle>>,
    _task: Task<()>,
}

impl Drop for VoiceCall {
    fn drop(&mut self) {
        if let Some(tray) = &self.indicator {
            tray.voice_level(None);
        }
    }
}

fn words(text: &str) -> String {
    // Apple can spell out single digits during recognition. Only the comparison
    // uses these forms. Keep both the displayed and submitted text verbatim.
    const DIGITS: [&str; 10] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|word| match word.as_bytes() {
            [digit @ b'0'..=b'9'] => DIGITS[usize::from(digit - b'0')],
            _ => word,
        })
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl VoiceCall {
    fn filter_echo(&mut self, text: &mut String, ready: bool) -> bool {
        let Some((reply, when)) = &mut self.echo else {
            return false;
        };
        if self.turn != Turn::Reading && when.elapsed() >= Duration::from_millis(1250) {
            self.echo = None;
            return false;
        }

        // Speech can finalize the playback and the start of a follow-up in
        // one update. Remove only a complete matching sentence before it.
        let mut rest = text.as_str();
        while let Some((sentence, tail)) = rest.split_once(['.', '!', '。', '！']) {
            if tail.trim().is_empty() || !reply.contains(&format!(" {} ", words(sentence))) {
                break;
            }
            rest = tail.trim_start();
        }
        // A partial can end halfway through a word. A completed question
        // must match whole words, including its last one.
        let end = if ready { " " } else { "" };
        let matched = reply.contains(&format!(" {}{end}", words(rest)));
        if matched || rest.len() != text.len() {
            // Recognition can finish after the speaker does. Follow the same
            // partial through its final correction, then retire this reply.
            if !ready {
                *when = Instant::now();
            } else if self.turn != Turn::Reading {
                self.echo = None;
            }
            text.drain(..text.len() - rest.len());
        }
        matched
    }
}

impl WorkspaceWindow {
    pub(super) fn voice_call(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .is_some_and(|s| s.call.is_some())
    }

    pub(crate) fn voice_visible_in_menu(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .and_then(|st| st.call.as_ref())
            .is_some_and(|call| call.indicator.is_some())
    }

    pub(super) fn start_call(&mut self, mac: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let lang = st.quick_bar.language;
        let service_generation = self.session.read(cx).service_generation;
        let ongoing = st.quick_bar.active_run_service_gen == Some(service_generation)
            && st
                .quick_bar
                .active_run
                .as_ref()
                .is_some_and(|run| self.resumable_voice_thread(run));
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
        let indicator = crate::shared_shell::tray::voice_indicator(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if !ongoing {
                st.detach_quick_bar_run();
            }
            st.quick_bar.last_status = None;
            st.call = Some(VoiceCall {
                indicator,
                parked_draft: std::mem::take(&mut st.quick_bar.model.draft),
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
            if let Some(mut call) = st.call.take()
                && !call.parked_draft.is_empty()
            {
                if !st.quick_bar.model.draft.is_empty() {
                    call.parked_draft.push('\n');
                    call.parked_draft.push_str(&st.quick_bar.model.draft);
                }
                st.quick_bar.model.draft = std::mem::take(&mut call.parked_draft);
            }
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
        let peak = if cx.reduce_motion() {
            2
        } else {
            call.mic.input_level().unwrap_or_default()
        };
        if call
            .indicator
            .as_ref()
            .is_some_and(|tray| !tray.voice_level(Some(peak)))
            || call.service_generation != self.session.read(cx).service_generation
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
                Ok(Some(voice)) => {
                    let (mut text, ready) = match voice {
                        VoiceInput::Hearing(s) => (s, false),
                        VoiceInput::Question(s) => (s, true),
                    };
                    let echo = call.filter_echo(&mut text, ready);
                    Some(Ok((text, ready, echo)))
                }
                Err(e) => Some(Err(e)),
                _ => None,
            }
        });
        if let Some(event) = input {
            let (text, ready, echo) = match event {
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
            if !stop && !cancel && echo {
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
                qb.transcript_scroll.scroll_to_bottom();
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
