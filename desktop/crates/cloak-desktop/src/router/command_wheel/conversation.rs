//! One explicitly started local Ask conversation. Dictation in notes and Chat stays draft-only.
use super::voice_guide::Cue;
use super::*;
use cloak_core::voice::{
    SpokenReply, VoiceCommand, guide::Guide, speech_words, spoken_text_from_markdown, voice_command,
};
use cloak_desktop_service::domains::skycloak::{ScreenVoice, VoiceTask};
use cloak_desktop_service::domains::voice::{
    PlaybackState, VoiceInput, VoiceRevision, VoiceSpeechStream,
};
use std::time::Instant;
mod team;
use cloak_desktop_service::domains::workspace_agent::{VOICE_MENU_RETRY, VoiceProject};
use team::ProjectRun;

#[derive(PartialEq, Eq)]
enum Turn {
    Listening,
    Ready,
    Preparing,
    Assigning,
    Pointing,
    Waiting,
    Reading,
}

pub(super) enum VoiceTarget {
    Project(ProjectRun),
    Screen(ScreenVoice),
}

enum Heard {
    Quiet,
    Updated,
    Speech,
    End,
}

struct PlaybackEcho {
    reply: SpokenReply,
    stopped: Option<Instant>,
    phrase: Option<u64>,
}

struct StreamingReply {
    owner: String,
    received: String,
    speech: VoiceSpeechStream,
}

pub(super) struct VoiceCall {
    pub(super) mic: DictationSession,
    service_generation: u64,
    turn: Turn,
    pub(super) window: AnyWindowHandle,
    pub(super) screen: voice_guide::Screen,
    pub(super) guide: Option<Cue>,
    pub(super) task: Option<VoiceTarget>,
    pub(super) last_cue: Option<voice_guide::FollowUp>,
    taken_over: Option<u64>,
    project: Option<VoiceProject>,
    notice: bool,
    pointer: Point<Pixels>,
    echo: Option<PlaybackEcho>,
    early_reply: Option<StreamingReply>,
    parked_draft: String,
    indicator: Option<std::sync::Arc<cloak_platform::NativeTrayHandle>>,
    _task: Task<()>,
}

impl Drop for VoiceCall {
    fn drop(&mut self) {
        // Retire directions before closing the mic. A user stop isn't a mic failure.
        self.task.take();
        if let Some(tray) = &self.indicator {
            tray.voice_level(None);
        }
    }
}

impl VoiceCall {
    pub(super) fn screen(&self) -> Option<&ScreenVoice> {
        match &self.task {
            Some(VoiceTarget::Screen(screen)) => Some(screen),
            _ => None,
        }
    }

    pub(super) fn revision(&self) -> Option<(u64, VoiceRevision)> {
        Some((self.mic.generation(), self.mic.voice_revision()?))
    }

    pub(super) fn cue_id(&self) -> Option<String> {
        (self.guide.is_some() || self.notice)
            .then(|| format!("voice-guide:{}", self.mic.generation()))
    }

    fn filter_echo(&mut self, text: &mut String, ready: bool) -> bool {
        let phrase = self.revision().map(|(_, revision)| revision.phrase);
        let Some(echo) = &mut self.echo else {
            return false;
        };
        // A partial can outlive playback. Only that same phrase gets the longer grace.
        if self.turn != Turn::Reading {
            let elapsed = echo.stopped.get_or_insert_with(Instant::now).elapsed();
            let continuing = phrase.is_some() && phrase == echo.phrase;
            if elapsed >= Duration::from_millis(if continuing { 4000 } else { 1250 }) {
                self.echo = None;
                return false;
            }
        }
        let before = text.len();
        let matched = echo.reply.filter(text, ready);
        if ready {
            echo.phrase = None;
            if self.turn != Turn::Reading {
                self.echo = None;
            }
        } else if matched || text.len() != before {
            echo.phrase = phrase;
        }
        matched
    }
}

impl ShellOverlayWindowState {
    // The model reports the full reply on each update. Hand only new text to the
    // sentence queue. A replacement cancels the old voice rather than replaying it.
    fn read_stream(&mut self, text: String, complete: bool) {
        let Some(call) = &mut self.call else { return };
        let Some(mut reply) = call.early_reply.take() else {
            return;
        };
        let Some(delta) = text.strip_prefix(&reply.received) else {
            call.turn = Turn::Listening;
            self.voice_contours = Default::default();
            return;
        };
        let mut queued = reply.speech.push_delta(delta);
        if !complete && queued.is_empty() {
            reply.received = text;
            call.early_reply = Some(reply);
            return;
        }
        let mut spoken = reply.speech.spoken_so_far().to_owned();
        if complete {
            if let Some(tail) = reply.speech.finish() {
                spoken.push(' ');
                spoken.push_str(&tail);
                queued.push(tail);
            }
        } else {
            reply.received = text;
            call.early_reply = Some(reply);
        }
        if !queued.is_empty() {
            let lang = self
                .quick_bar
                .language
                .or_else(|| call.mic.speech_language());
            let english = lang.is_some_and(|l| l.locale == "en-US");
            self.voice_contours.prepare_reply(&queued.join(" "));
            call.echo = Some(PlaybackEcho {
                reply: SpokenReply::new(&spoken, english),
                stopped: None,
                phrase: call.echo.as_ref().and_then(|echo| echo.phrase),
            });
        }
    }

    // Update the draft and the call together. Playback and cancellation run after this borrow.
    fn hear(&mut self) -> Result<Heard, String> {
        let Some(call) = &mut self.call else {
            return Ok(Heard::Quiet);
        };
        if let Some(VoiceTarget::Screen(screen)) = &call.task {
            return Ok(if screen.listen(&mut call.mic) {
                Heard::Quiet
            } else {
                Heard::End
            });
        }
        let Some(voice) = call.mic.next_voice_reply()? else {
            return Ok(Heard::Quiet);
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
        let intent = ready.then(|| voice_command(&text)).flatten();
        let stop = intent == Some(VoiceCommand::EndVoice);
        let cancel = intent.is_some();
        // A manual takeover also dismisses the unfinished answer, including late revisions.
        if !stop
            && call
                .revision()
                .is_some_and(|(_, rev)| call.taken_over == Some(rev.phrase))
        {
            self.quick_bar.model.draft.clear();
            self.voice_contours = Default::default();
            call.early_reply = None;
            self.quick_bar_prepare = None;
            call.turn = Turn::Listening;
            return Ok(Heard::Updated);
        }
        // A short answer can repeat one word of the clarification prompt.
        let choosing = call.last_cue.as_ref().filter(|cue| cue.choice.asking());
        let choice = ready && choosing.is_some_and(|cue| cue.choice.accepts_answer(&command));
        let dismiss = ready
            && !choice
            && choosing.is_some()
            && matches!(command.as_str(), "yes" | "no" | "sí" | "si");
        if !cancel && !choice && !dismiss && (echo || command.is_empty()) {
            if call.turn == Turn::Listening && !self.quick_bar.model.draft.is_empty() {
                self.quick_bar.model.draft.clear();
                self.voice_contours = Default::default();
                return Ok(Heard::Updated);
            }
            return Ok(Heard::Quiet);
        }
        call.early_reply = None;
        self.quick_bar_prepare = None;
        self.quick_bar.last_status = None;
        let skip = stop || dismiss || cancel && call.task.is_none();
        if skip {
            call.last_cue = None;
        } else if let Some(cue) = &mut call.last_cue {
            cue.idle_since = (!ready).then(Instant::now);
        }
        if skip || call.turn == Turn::Reading {
            self.voice_contours = Default::default();
        }
        if !skip {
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
        Ok(if stop { Heard::End } else { Heard::Speech })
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

    pub(crate) fn start_live_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.can_use_workspace_shortcut(window, cx)
            || self.is_any_break_ui_active(cx)
            || self.is_quick_bar_open(cx)
            || self.is_command_wheel_open(cx)
            || self.active_review.is_some()
            || self.active_context_prompt.is_some()
            || self.service.has_external_readonly_host()
            || self.shell_overlay_state(cx).is_some_and(|st| {
                st.quick_dictation.is_some()
                    || st.call.is_some()
                    || st.quick_bar.review.is_some()
                    || st.quick_bar_prepare.is_some()
                    || !st.quick_bar.model.draft.is_empty()
                    || st.quick_bar.attached_selection.is_some()
                    || st
                        .quick_bar
                        .active_run
                        .as_ref()
                        .is_some_and(|r| self.quick_bar_run_active(r))
            })
        {
            return Err("Finish the current task or close Quick Bar first.".into());
        }
        self.service.check_live_screen_access()?;
        self.toggle_quick_bar(window, cx);
        if !self.quick_bar_actions_allowed(cx) || !self.select_quick_bar_route("local", cx) {
            self.dismiss_quick_bar(window, cx);
            return Err("Local voice is unavailable. Check your voice settings.".into());
        }
        // An ordinary dictation fallback would leave the owner speaking into a draft.
        self.start_call(false, window, cx);
        let result = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let Some(call) = &mut st.call else {
                return Err(st
                    .quick_bar
                    .last_status
                    .clone()
                    .unwrap_or_else(|| "Couldn’t start voice.".into()));
            };
            if call.indicator.is_none() {
                return Err(
                    "Show Cloak in the menu bar so you can stop voice from another window.".into(),
                );
            }
            let screen = self
                .service
                .guide_screen_by_voice(&call.mic)
                .map_err(|e| e.to_string())?;
            call.task = Some(VoiceTarget::Screen(screen));
            Ok(())
        });
        if result.is_err() {
            self.end_call(window, cx);
            self.dismiss_quick_bar(window, cx);
        }
        result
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
        let Some(scope) = self
            .service
            .voice_project()
            .filter(|p| p.thread_id == thread)
        else {
            return;
        };
        self.start_voice_bar(false, window, cx);
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                call.task = Some(VoiceTarget::Project(ProjectRun::new(
                    scope,
                    generation,
                    Some(task),
                )));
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
            let mut interval = 90;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(interval))
                    .await;
                let current = weak.update_in(cx, |this, w, cx| {
                    let call = this.shell_overlay_state(cx).and_then(|st| st.call.as_ref());
                    if call.is_none_or(|c| c.mic.generation() != generation) {
                        return false;
                    }
                    this.advance_call(w, cx);
                    let Some(st) = this.shell_overlay_state(cx) else {
                        return false;
                    };
                    let Some(call) = st.call.as_ref() else {
                        return false;
                    };
                    // Poll faster only until playback begins. Idle calls keep their usual cadence.
                    interval = if matches!(call.turn, Turn::Preparing | Turn::Waiting)
                        || call.turn == Turn::Listening && !st.quick_bar.model.draft.is_empty()
                    {
                        25
                    } else {
                        90
                    };
                    true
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
                project: self.service.voice_project(),
                notice: false,
                pointer,
                echo: None,
                early_reply: None,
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
        // Live Screen opens its own empty bar. On stop, return to Agent controls
        // without closing an ordinary voice draft or leaving Start unavailable.
        let close_screen_bar = self.shell_overlay_state(cx).is_some_and(|st| {
            st.call
                .as_ref()
                .is_some_and(|call| call.screen().is_some() && call.parked_draft.is_empty())
        });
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
        if close_screen_bar {
            self.dismiss_quick_bar(window, cx);
            cx.notify();
            return;
        }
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
                call.notice = false;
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
        let paused = matches!(&call.task, Some(VoiceTarget::Project(run)) if run.worker.as_ref().is_some_and(VoiceTask::take_over));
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

    pub(super) fn stop_voice_answer(&mut self, cx: &mut Context<Self>) {
        self.stop_quick_bar_run_if_active(cx);
        self.set_voice_turn(Turn::Listening, cx);
    }

    fn set_voice_turn(&self, turn: Turn, cx: &mut App) {
        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            if let Some(call) = &mut st.call {
                if call.turn == Turn::Reading {
                    st.voice_contours = Default::default();
                    if let Some(echo) = &mut call.echo {
                        echo.stopped = Some(Instant::now());
                    }
                }
                if turn == Turn::Listening
                    && let Some(cue) = &mut call.last_cue
                {
                    cue.idle_since = Some(Instant::now());
                }
                if turn != Turn::Reading {
                    call.notice = false;
                    call.early_reply = None;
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
                call.echo = Some(PlaybackEcho {
                    reply: spoken,
                    stopped: None,
                    phrase: None,
                });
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
            Ok(Heard::End) => return self.end_call(window, cx),
            Ok(Heard::Speech) => {
                self.clear_cue(cx);
                if interrupt {
                    self.stop_quick_bar_run_if_active(cx);
                }
                cx.notify();
            }
            Ok(Heard::Updated) => {
                if interrupt {
                    self.stop_quick_bar_run_if_active(cx);
                }
                cx.notify();
            }
            Ok(Heard::Quiet) => {}
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(call) = st.call.as_ref() else { return };
        if call.screen().is_some() {
            return;
        }
        if call.task.is_some() && call.turn != Turn::Reading {
            self.project_tick(matches!(input, Ok(Heard::Speech)), cx);
            return;
        }
        if call.turn == Turn::Preparing {
            let qb = &st.quick_bar;
            if st.quick_bar_prepare.is_some() || call.revision().is_none() {
                return;
            }
            if qb.last_status.as_deref() == Some(VOICE_MENU_RETRY)
                && let Some(cue) = &call.last_cue
                && cue.choice.choosing_control()
                && !cue.expired(window, &self.current_destination(cx), &call.screen.borrow())
            {
                let guide = Guide::Choose(cue.choice.clone());
                return self.point_to(Cue::new(guide, false), window, cx);
            }
            // Keep the draft and the microphone on a local preparation error.
            if qb.last_status.is_some() {
                self.set_voice_turn(Turn::Listening, cx);
                return;
            }
            if qb.active_run.is_none() || qb.submitted != call.revision() {
                return self.end_call(window, cx);
            }
            // A warm model may already have a sentence ready on this frame.
            self.set_voice_turn(Turn::Waiting, cx);
        } else if call.turn == Turn::Ready
            && (call.revision().is_none() || self.team_request(window, cx))
        {
            return;
        }
        let Some(st) = self.shell_overlay_state(cx) else {
            return;
        };
        let Some(call) = st.call.as_ref() else { return };
        let qb = &st.quick_bar;
        match call.turn {
            Turn::Listening | Turn::Assigning | Turn::Preparing => {}
            Turn::Ready => {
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
                if !self.service.workspace_chat_route_status().1 {
                    let hint = if qb.spanish() {
                        "Elige un modelo local para responder. Aún puedes preguntar por los controles."
                    } else {
                        "Choose a local model for answers. You can still ask about controls."
                    };
                    self.set_voice_turn(Turn::Listening, cx);
                    return self.set_quick_bar_status(hint, cx);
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
            Turn::Waiting => {
                let run = self.inspect_quick_bar_run(qb, cx);
                if run.activity_label.is_some() {
                    if run.streaming_reply
                        && call.last_cue.is_none()
                        && let Some(id) = qb.speech_id()
                        && let Some(text) = run.answer_text
                        && VoiceSpeechStream::first_sentence(&text).is_some()
                        && self.service.voice_playback_state().active_turn().is_none()
                    {
                        let lang = qb.language.or_else(|| call.mic.speech_language());
                        let speech = match self.service.voice_begin_stream_reply(&id, lang, true) {
                            Ok(stream) => stream,
                            Err(reason) => {
                                self.set_voice_turn(Turn::Listening, cx);
                                return self.voice_playback_error(&reason, cx);
                            }
                        };
                        qb.transcript_scroll.scroll_to_bottom();
                        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                            if let Some(call) = &mut st.call {
                                call.early_reply = Some(StreamingReply {
                                    owner: id,
                                    received: String::new(),
                                    speech,
                                });
                                call.turn = Turn::Reading;
                                st.read_stream(text, false);
                            }
                        });
                        cx.notify();
                    }
                    return;
                }
                if run.cancelled || run.error_text.is_some() {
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
                if let Some(reply) = &call.early_reply {
                    let run = self.inspect_quick_bar_run(qb, cx);
                    let complete = run.answered();
                    if owner.as_ref() != Some(&reply.owner)
                        || run.cancelled
                        || !run.streaming_reply && !complete
                    {
                        self.set_voice_turn(Turn::Listening, cx);
                        return;
                    }
                    if reply.speech.is_active()
                        && let Some(text) = run.answer_text
                        && (complete || text != reply.received)
                    {
                        ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
                            st.read_stream(text, complete)
                        });
                    }
                }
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
