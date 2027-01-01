//! One explicitly started local Ask conversation. Dictation in notes and Chat stays draft-only.
use super::voice_guide::Cue;
use super::*;
use cloak_core::voice::{
    SpokenReply, ends_voice_call, guide::Guide, speech_words, spoken_text_from_markdown,
};
use cloak_desktop_service::domains::voice::{PlaybackState, VoiceInput, VoiceRevision};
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
    pub(super) window: AnyWindowHandle,
    pub(super) screen: voice_guide::Screen,
    pub(super) guide: Option<Cue>,
    pub(super) task: Option<cloak_desktop_service::domains::skycloak::VoiceTask>,
    pub(super) last_cue: Option<voice_guide::FollowUp>,
    taken_over: Option<u64>,
    pointer: Point<Pixels>,
    // The timer runs only between utterances. A pending correction has no deadline.
    echo: Option<(SpokenReply, Option<Instant>)>,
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
        let Some((reply, when)) = &mut self.echo else {
            return false;
        };
        if self.turn != Turn::Reading
            && when.is_some_and(|at| at.elapsed() >= Duration::from_millis(1250))
        {
            self.echo = None;
            return false;
        }
        *when = ready.then(Instant::now);

        let matched = reply.filter(text, ready);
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
        let stop = ends_voice_call(&text, &command);
        let cancel = stop
            || matches!(
                command.as_str(),
                "stop" | "wait" | "cancel" | "para" | "espera" | "cancela"
            );
        // A manual takeover also dismisses the unfinished answer, including late revisions.
        if !stop
            && call
                .revision()
                .is_some_and(|(_, rev)| call.taken_over == Some(rev.phrase))
        {
            self.quick_bar.model.draft.clear();
            call.turn = Turn::Listening;
            return Ok(None);
        }
        // A short answer can repeat one word of the clarification prompt.
        let choosing = call.last_cue.as_ref().filter(|cue| cue.choice.asking());
        let choice = ready && choosing.is_some_and(|cue| cue.choice.accepts_answer(&command));
        if !cancel && !choice && echo {
            if call.turn == Turn::Listening && !self.quick_bar.model.draft.is_empty() {
                self.quick_bar.model.draft.clear();
                self.voice_contours = Default::default();
                return Ok(Some(false));
            }
            return Ok(None);
        }
        self.quick_bar_prepare = None;
        self.quick_bar.last_status = None;
        let dismiss = choosing.is_some() && matches!(command.as_str(), "yes" | "no" | "sí" | "si");
        let skip = ready && (cancel || dismiss || command.is_empty());
        if skip {
            call.last_cue = None;
        } else if let Some(cue) = &mut call.last_cue {
            cue.idle_since = (!ready).then(Instant::now);
        }
        if skip || cancel || call.turn == Turn::Reading {
            self.voice_contours = Default::default();
        }
        if !skip && !cancel {
            self.voice_contours
                .revise(&self.quick_bar.model.draft, &text);
            self.voice_contours.hear(&text, ready);
        }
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
            st.voice_contours = Default::default();
            st.call = Some(VoiceCall {
                indicator,
                parked_draft: std::mem::take(&mut st.quick_bar.model.draft),
                mic,
                service_generation,
                turn: Turn::Listening,
                window: window.window_handle(),
                screen: Default::default(),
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
            st.voice_contours = Default::default();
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
            show_voice_draft(&input, draft, window, cx);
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
                    st.voice_contours = Default::default();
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
        let guiding = call.last_cue.is_some() || call.guide.is_some();
        if !guiding && call.task.is_none() {
            return;
        }
        let paused = call.task.as_ref().is_some_and(|task| task.take_over());
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                if let Some(position) = pointer {
                    call.pointer = position;
                }
                if guiding || paused {
                    call.taken_over = call.mic.active_phrase();
                    st.quick_bar.last_status = None;
                }
            }
        });
        if guiding {
            self.forget_cue(cx);
        }
        cx.notify();
    }

    fn forget_cue(&self, cx: &mut Context<Self>) {
        self.clear_cue(cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                call.last_cue = None;
            }
        });
    }

    fn set_voice_turn(&self, turn: Turn, cx: &mut App) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                if call.turn == Turn::Reading {
                    st.voice_contours = Default::default();
                    if let Some((_, Some(when))) = &mut call.echo {
                        *when = Instant::now();
                    }
                }
                if turn == Turn::Listening
                    && let Some(cue) = &mut call.last_cue
                {
                    cue.idle_since = Some(Instant::now());
                }
                call.turn = turn;
            }
        });
    }

    fn voice_playback_error(&self, reason: &str, cx: &mut Context<Self>) {
        let caption = self.shell_overlay_state(cx).and_then(|st| {
            st.call.as_ref()?.guide.as_ref()?;
            st.quick_bar.last_status.as_deref()
        });
        if let Some(prompt) = caption {
            self.set_quick_bar_status(&format!("{prompt} {reason}"), cx);
        } else {
            self.set_quick_bar_status(reason, cx);
        }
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
            return self.voice_playback_error(&reason, cx);
        }
        let english = lang.is_some_and(|l| l.locale == "en-US");
        let spoken = SpokenReply::new(reply, english);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                st.voice_contours
                    .prepare_reply(&spoken_text_from_markdown(reply));
                call.turn = Turn::Reading;
                call.echo = Some((spoken, Some(Instant::now())));
            }
        });
        cx.notify();
    }

    fn point_to(&self, guide: Cue, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active() {
            ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                st.quick_bar.model.draft.clear();
            });
            self.set_voice_turn(Turn::Listening, cx);
            return self.set_quick_bar_status("Return to Cloak to highlight a control.", cx);
        }
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let Some(call) = &mut st.call else { return };
            call.last_cue = None;
            call.guide = Some(guide);
            call.pointer = window.mouse_position();
            call.turn = Turn::Pointing;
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
        if call.last_cue.as_ref().is_some_and(|cue| {
            cue.expired(window, &self.current_destination(cx), &call.screen.borrow())
        }) {
            self.forget_cue(cx);
            return;
        }
        // A ring may fade while Quill is still speaking. Playback owns its own lifetime.
        if call.turn != Turn::Reading
            && call
                .guide
                .as_ref()
                .is_some_and(|guide| !guide.ring_visible())
            && !call
                .last_cue
                .as_ref()
                .is_some_and(|cue| cue.choice.asking())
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
                if call.revision().is_none() {
                    return;
                }
                let words = qb.model.draft.trim();
                if words.is_empty() {
                    task.pause();
                    return;
                }
                let settled = call.turn == Turn::Ready;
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
                let guide = Guide::request(
                    &qb.model.draft,
                    &call.screen.borrow(),
                    call.last_cue.as_ref().map(|cue| &cue.choice),
                );
                if let Some(guide) = guide {
                    return self.point_to(Cue::new(guide, false), window, cx);
                }
                let run = qb.active_run.as_ref();
                if run.is_some_and(|r| self.quick_bar_run_active(r)) {
                    return;
                }
                if self.service.workspace_agent_snapshot().missing_local_model {
                    return self.end_call(window, cx);
                }
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        let text = &st.quick_bar.model.draft;
                        call.last_cue.take_if(|c| !c.choice.prepare_reply(text));
                    }
                });
                self.set_voice_turn(Turn::Preparing, cx);
                if !self.send_quick_bar_message(None, window, cx) {
                    self.end_call(window, cx);
                }
            }
            Turn::Pointing => {
                let Some(guide) = &call.guide else { return };
                let language = qb.language.or_else(|| call.mic.speech_language());
                let Some((reply, follow)) = guide.feedback(
                    &call.screen.borrow(),
                    self.current_destination(cx),
                    language.is_some_and(|l| l.locale.starts_with("es-")),
                ) else {
                    return;
                };
                let Some(id) = call.cue_id() else { return };
                let caption = (!guide.in_transcript || follow.is_none()).then(|| reply.clone());
                ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        call.last_cue = follow;
                    }
                    st.quick_bar.model.draft.clear();
                    st.quick_bar.last_status = caption;
                });
                self.read_voice_reply(&id, &reply, cx);
            }
            Turn::Preparing => {
                if st.quick_bar_prepare.is_some() || call.revision().is_none() {
                    return;
                }
                // If the model can't see the menu, repeat the choices locally.
                // A name or number can still be resolved without sending another request.
                if qb.last_status.is_some()
                    && let Some(cue) = &call.last_cue
                    && cue.choice.choosing_control()
                    && !cue.expired(window, &self.current_destination(cx), &call.screen.borrow())
                {
                    let guide = Guide::Choose(cue.choice.clone());
                    return self.point_to(Cue::new(guide, false), window, cx);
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
                    self.forget_cue(cx);
                    // Stop in the answer panel cancels just this turn. End voice closes the mic.
                    self.set_voice_turn(Turn::Listening, cx);
                    return;
                }
                if !run.answered() {
                    return self.end_call(window, cx);
                }
                if let (Some(id), Some(reply)) = (qb.speech_id(), run.answer_text) {
                    qb.transcript_scroll.scroll_to_bottom();
                    if let Some(cue) = &call.last_cue
                        && let Some(guide) = cue.choice.suggestion(&reply)
                    {
                        return self.point_to(Cue::new(guide, true), window, cx);
                    }
                    self.forget_cue(cx);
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
                    if matches!(playback, PlaybackState::Playing { .. })
                        && ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                            st.voice_contours.playing()
                        })
                    {
                        cx.notify();
                    }
                    return;
                }
                self.set_voice_turn(Turn::Listening, cx);
                if let PlaybackState::Error { reason } = playback {
                    return self.voice_playback_error(&reason, cx);
                }
                cx.notify();
            }
        }
    }
}
