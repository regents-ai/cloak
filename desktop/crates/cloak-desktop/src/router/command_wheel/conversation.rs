//! One explicitly started local Ask conversation. Dictation in notes and Chat stays draft-only.
use super::*;
use cloak_desktop_service::domains::voice::{
    PlaybackState, VoiceInput, VoiceRevision, speech_words, spoken_text_from_markdown,
};
use std::time::Instant;

#[derive(PartialEq, Eq)]
enum Turn {
    Listening,
    Ready,
    Preparing,
    Pointing,
    Waiting,
    Reading,
}

pub(super) struct VoiceCall {
    pub(super) mic: DictationSession,
    service_generation: u64,
    turn: Turn,
    pub(super) guide: Option<voice_guide::Cue>,
    pub(super) task: Option<cloak_desktop_service::domains::skycloak::VoiceTask>,
    last_cue: Option<Instant>,
    taken_over: Option<u64>,
    pointer: Point<Pixels>,
    // The timer runs only between utterances. A pending correction has no deadline.
    echo: Option<(String, bool, Option<Instant>)>,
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

fn echo_phrase(text: &str, english: bool) -> String {
    // “42 days?” can be a follow-up to the statement “42 days.”
    let clauses = text
        .split(['?', '？', '؟'])
        .map(|s| speech_words(s, english))
        .collect::<Vec<_>>();
    format!(" {} ", clauses.join(" ? ").trim())
}

fn echoed(reply: &str, text: &str, ready: bool, english: bool) -> bool {
    let heard = echo_phrase(text, english);
    // A partial can end mid-word. A final must match whole words.
    let matches = |phrase: &str| reply.contains(if ready { phrase } else { phrase.trim_end() });
    if matches(&heard) {
        return true;
    }
    // Apple can hear “in” as “and”. Only tolerate one such substitution
    // in a longer statement when every other word agrees with playback.
    english
        && !heard.contains('?')
        && heard.split_whitespace().count() >= 5
        && matches(&heard.replacen(" and ", " in ", 1))
}

impl VoiceCall {
    pub(super) fn revision(&self) -> Option<(u64, VoiceRevision)> {
        Some((self.mic.generation(), self.mic.voice_revision()?))
    }

    pub(super) fn cue_id(&self) -> Option<String> {
        self.guide
            .as_ref()
            .map(|_| format!("voice-guide:{}", self.mic.generation()))
    }

    fn filter_echo(&mut self, text: &mut String, ready: bool) -> bool {
        let Some((reply, english, when)) = &mut self.echo else {
            return false;
        };
        if self.turn != Turn::Reading
            && when.is_some_and(|at| at.elapsed() >= Duration::from_millis(1250))
        {
            self.echo = None;
            return false;
        }
        *when = ready.then(Instant::now);

        // Speech can finalize the playback and the start of a follow-up in
        // one update. Remove only a complete matching sentence before it.
        let mut rest = text.as_str();
        while let Some((sentence, tail)) = rest.split_once(['.', '!', '。', '！']) {
            if tail.trim().is_empty()
                || tail.starts_with(char::is_numeric)
                || !echoed(reply, sentence, true, *english)
            {
                break;
            }
            rest = tail.trim_start();
        }
        let matched = echoed(reply, rest, ready, *english);
        text.drain(..text.len() - rest.len());
        if ready && self.turn != Turn::Reading {
            self.echo = None;
        }
        matched
    }
}

impl ShellOverlayWindowState {
    // Update the draft and the call together. Playback and cancellation run after this borrow.
    fn hear(&mut self) -> Result<Option<bool>, String> {
        let Some(call) = &mut self.call else {
            return Ok(None);
        };
        let Some(voice) = call.mic.next_voice_input()? else {
            return Ok(None);
        };
        let (mut text, ready) = match voice {
            VoiceInput::Hearing(s) => (s, false),
            VoiceInput::Question(s) => (s, true),
        };
        let echo = call.filter_echo(&mut text, ready);
        if text.chars().count() > InputCap::PROMPT {
            return Err("This question is too long. Try a shorter one.".into());
        }
        let command = speech_words(&text, false);
        let (stop, cancel) = match command.as_str() {
            "stop listening" | "end voice" | "deja de escuchar" => (true, true),
            "stop" | "wait" | "cancel" | "para" | "espera" | "cancela" => (false, true),
            _ => (false, false),
        };
        // Stop still works when the reply itself mentions it.
        if !cancel && echo {
            if call.turn == Turn::Listening && !self.quick_bar.model.draft.is_empty() {
                self.quick_bar.model.draft.clear();
                return Ok(Some(false));
            }
            return Ok(None);
        }
        self.quick_bar_prepare = None;
        self.quick_bar.last_status = None;
        let skip = ready && (cancel || command.is_empty());
        self.quick_bar.model.draft = if skip { String::new() } else { text };
        call.turn = if ready && !skip {
            Turn::Ready
        } else {
            Turn::Listening
        };
        Ok(Some(ready && stop))
    }
}

impl WorkspaceWindow {
    pub(crate) fn voice_call(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .is_some_and(|s| s.call.is_some())
    }

    pub(crate) fn voice_visible_in_menu(&self, cx: &App) -> bool {
        self.shell_overlay_state(cx)
            .and_then(|st| st.call.as_ref())
            .is_some_and(|call| call.indicator.is_some())
    }

    pub(crate) fn guide_task_by_voice(
        &mut self,
        thread: &str,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_quick_bar_open(cx) || !self.service.local_conversation_available() {
            return;
        }
        let Some(task) = self.service.guide_by_voice(thread, generation) else {
            return;
        };
        self.start_voice_bar(false, window, cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                call.task = Some(task);
            }
        });
    }

    pub(super) fn start_call(&mut self, mac: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let bar = &st.quick_bar;
        let lang = bar.language;
        let service_generation = self.session.read(cx).service_generation;
        let run = bar.active_run.as_ref();
        let ongoing = bar.active_run_service_gen == Some(service_generation)
            && run.is_some_and(|r| self.resumable_voice_thread(r));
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
                let current = weak.update_in(cx, |this, w, cx| {
                    let call = this.shell_overlay_state(cx).and_then(|st| st.call.as_ref());
                    if call.is_none_or(|c| c.mic.generation() != generation) {
                        return false;
                    }
                    this.advance_call(w, cx);
                    this.voice_call(cx)
                });
                if !matches!(current, Ok(true)) {
                    break;
                }
            }
        });
        let indicator = crate::shared_shell::tray::voice_indicator(cx);
        let pointer = window.mouse_position();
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
                guide: None,
                task: None,
                last_cue: None,
                taken_over: None,
                pointer,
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
        self.clear_cue(cx);
        let (input, draft) = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            st.quick_bar.offer_mac_mic = st.quick_bar.active_run.is_none()
                && st.quick_bar.model.draft.is_empty()
                && st.call.as_ref().is_some_and(|c| c.mic.offer_mac_mic());
            if let Some(mut call) = st.call.take() {
                // Task directions never become ordinary Quick Bar queries.
                if call.task.is_some() {
                    st.quick_bar.model.draft = std::mem::take(&mut call.parked_draft);
                    st.quick_bar.last_status = None;
                } else if !call.parked_draft.is_empty() {
                    if !st.quick_bar.model.draft.is_empty() {
                        call.parked_draft.push('\n');
                        call.parked_draft.push_str(&st.quick_bar.model.draft);
                    }
                    st.quick_bar.model.draft = std::mem::take(&mut call.parked_draft);
                }
            }
            st.quick_bar_prepare = None;
            (st.quick_bar.input.clone(), st.quick_bar.model.draft.clone())
        });
        self.stop_quick_bar_run_if_active(cx);
        if let Some(input) = input {
            input.update(cx, |i, cx| i.set_value(draft, window, cx));
            if self.window_focus.is_focused(window) && self.quick_bar_actions_allowed(cx) {
                window.focus(&input.read(cx).focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    fn clear_cue(&self, cx: &mut Context<Self>) {
        let Some(id) = self
            .shell_overlay_state(cx)
            .and_then(|s| s.call.as_ref()?.cue_id())
        else {
            return;
        };
        self.service.voice_stop_playback_for(Some(&id));
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                call.guide = None;
                if matches!(call.turn, Turn::Pointing | Turn::Reading) {
                    call.turn = Turn::Listening;
                    st.quick_bar.model.draft.clear();
                }
            }
            st.quick_bar.last_status = None;
        });
        cx.notify();
    }

    pub(crate) fn voice_takeover(&self, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(call) = self.shell_overlay_state(cx).and_then(|s| s.call.as_ref()) else {
            return;
        };
        if pointer == Some(call.pointer) {
            return;
        }
        if let Some(task) = &call.task {
            let paused = task.take_over();
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                if let Some(call) = &mut st.call {
                    if let Some(position) = pointer {
                        call.pointer = position;
                    }
                    if paused {
                        call.taken_over = call.mic.active_phrase();
                        if st.quick_bar.last_status.is_some() {
                            st.quick_bar.last_status = Some("Task paused.".into());
                        }
                    }
                }
            });
            if paused {
                cx.notify();
            }
        }
        self.clear_cue(cx);
    }

    fn set_voice_turn(&self, turn: Turn, cx: &mut App) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                if call.turn == Turn::Reading
                    && let Some((_, _, Some(when))) = &mut call.echo
                {
                    *when = Instant::now();
                }
                call.turn = turn;
            }
        });
    }

    fn read_voice_reply(&mut self, id: &str, reply: &str, cx: &mut Context<Self>) {
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let lang = st
            .quick_bar
            .language
            .or_else(|| st.call.as_ref()?.mic.speech_language());
        if let Err(reason) = self.service.voice_speak_reply(id, reply, lang, true) {
            self.set_voice_turn(Turn::Listening, cx);
            return self.set_quick_bar_status(&reason, cx);
        }
        let english = lang.is_some_and(|l| l.locale == "en-US");
        let spoken = echo_phrase(&spoken_text_from_markdown(reply), english);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                call.turn = Turn::Reading;
                call.echo = Some((spoken, english, Some(Instant::now())));
            }
        });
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
            || call
                .task
                .as_ref()
                .is_some_and(|t| !t.is_current(&self.service))
            || !st.quick_bar.model.visible
            || self.active_review.is_some()
            || self.active_context_prompt.is_some()
            || self.session.read(cx).locked
            || self.is_any_break_ui_active(cx)
        {
            return self.end_call(window, cx);
        }
        if call
            .guide
            .as_ref()
            .is_some_and(|guide| guide.started.elapsed() >= Duration::from_millis(4500))
        {
            self.clear_cue(cx);
            return;
        }
        let interrupt = matches!(call.turn, Turn::Preparing | Turn::Waiting | Turn::Reading);
        let input = ShellOverlayGlobal::mutate(&self.window_id, cx, ShellOverlayWindowState::hear);
        match input {
            Err(reason) => {
                self.end_call(window, cx);
                return self.set_quick_bar_status(&reason, cx);
            }
            Ok(Some(stop)) => {
                self.clear_cue(cx);
                if interrupt {
                    self.stop_quick_bar_run_if_active(cx);
                }
                if stop {
                    return self.end_call(window, cx);
                }
                cx.notify();
            }
            Ok(None) => {}
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(call) = st.call.as_ref() else { return };
        let qb = &st.quick_bar;
        if let Some(task) = &call.task {
            if let Ok(Some(_)) = input {
                let Some((_, rev)) = call.revision() else {
                    return;
                };
                let words = qb.model.draft.trim();
                if words.is_empty() {
                    task.pause();
                    return;
                }
                let settled = call.turn == Turn::Ready;
                if call.taken_over == Some(rev.phrase) {
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        st.quick_bar.model.draft.clear()
                    });
                    return self.set_voice_turn(Turn::Listening, cx);
                }
                if words.chars().count() > 1024
                    || !task.update(&self.service, settled.then_some(words))
                {
                    self.end_call(window, cx);
                    return self.set_quick_bar_status(
                        "Direction not applied. Review the task in Quill.",
                        cx,
                    );
                }
                if settled {
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        st.quick_bar.last_status =
                            Some(std::mem::take(&mut st.quick_bar.model.draft));
                    });
                    self.set_voice_turn(Turn::Listening, cx);
                }
            }
            return;
        }
        match call.turn {
            Turn::Listening => {}
            Turn::Ready => {
                if call.revision().is_none() {
                    return;
                }
                let follow_up = call
                    .last_cue
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(10));
                if let Some(guide) = voice_guide::Cue::request(&qb.model.draft, follow_up) {
                    if !window.is_window_active() {
                        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                            st.quick_bar.model.draft.clear();
                        });
                        self.set_voice_turn(Turn::Listening, cx);
                        return self
                            .set_quick_bar_status("Return to Cloak to highlight a control.", cx);
                    }
                    ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                        let Some(call) = &mut st.call else { return };
                        call.last_cue = Some(Instant::now());
                        call.guide = Some(guide);
                        call.pointer = window.mouse_position();
                        call.turn = Turn::Pointing;
                    });
                    cx.notify();
                    return;
                }
                let run = qb.active_run.as_ref();
                if run.is_some_and(|r| self.quick_bar_run_active(r)) {
                    return;
                }
                if self.service.workspace_agent_snapshot().missing_local_model {
                    return self.end_call(window, cx);
                }
                self.set_voice_turn(Turn::Preparing, cx);
                if !self.send_quick_bar_message(None, window, cx) {
                    self.end_call(window, cx);
                }
            }
            Turn::Pointing => {
                let Some(guide) = &call.guide else { return };
                let language = qb.language.or_else(|| call.mic.speech_language());
                let Some(reply) =
                    guide.feedback(language.is_some_and(|l| l.locale.starts_with("es-")))
                else {
                    return;
                };
                let Some(id) = call.cue_id() else { return };
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    st.quick_bar.model.draft.clear();
                    st.quick_bar.last_status = Some(reply.clone());
                });
                self.read_voice_reply(&id, &reply, cx);
            }
            Turn::Preparing => {
                if st.quick_bar_prepare.is_some() || call.revision().is_none() {
                    return;
                }
                if qb.last_status.is_some()
                    || qb.active_run.is_none()
                    || qb.submitted != call.revision()
                {
                    return self.end_call(window, cx);
                }
                self.set_voice_turn(Turn::Waiting, cx);
            }
            Turn::Waiting => {
                let run = self.inspect_quick_bar_run(qb, cx);
                if run.activity_label.is_some() {
                    return;
                }
                if run.cancelled {
                    // Stop in the answer panel cancels just this turn. End voice closes the mic.
                    self.set_voice_turn(Turn::Listening, cx);
                    return;
                }
                if !run.answered() {
                    return self.end_call(window, cx);
                }
                if let (Some(id), Some(reply)) = (qb.speech_id(), run.answer_text) {
                    qb.transcript_scroll.scroll_to_bottom();
                    self.read_voice_reply(&id, &reply, cx);
                }
            }
            Turn::Reading => {
                let playback = self.service.voice_playback_state();
                let owner = call.cue_id().or_else(|| qb.speech_id());
                if playback
                    .active_turn()
                    .is_some_and(|id| owner.as_deref() == Some(id))
                {
                    return;
                }
                self.set_voice_turn(Turn::Listening, cx);
                if let PlaybackState::Error { reason } = playback {
                    return self.set_quick_bar_status(&reason, cx);
                }
                cx.notify();
            }
        }
    }
}
