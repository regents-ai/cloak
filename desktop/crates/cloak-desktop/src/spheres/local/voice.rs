//! `Local -> Voice & Offline Translate`: Supertonic 3 offline TTS, on-device dictation,
//! SecretStore-encrypted Voice Notes (`voice-inbox.sqlite3`), and local model translation.

use crate::spheres::local::{
    content_tools::{read_input_raw, read_input_trimmed},
    model_download::download_progress,
    registry::{
        RowActions, direct_downloads_allowed, render_inline_mode_switch_bar,
        render_virtual_or_empty, vrow_line,
    },
    state::{local_ui_entity, local_ui_state},
};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::{
    DesktopService,
    domains::voice::{
        DictationSession, DictationState, PlaybackState, SPEECH_LANGUAGES, SUPERTONIC_VOICE_NAME,
        SpeechLanguage, TRANSLATION_LANGUAGES, VoiceDomainSnapshot, VoiceNote, VoiceNoteSource,
        VoicePack, VoicePackState,
    },
};
use cloak_ui_kit::{
    BrandMark, BreakUiHarness, BreakUiMode, Btn, FormPageBuilder, Format, InputCap, LucideIcon,
    MeterCard, NoticeTone, PageHeader, PostureBanner, Row, StatusPill, UiSurface, WindowStore,
};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, VirtualListScrollHandle,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use uuid::Uuid;

const SAMPLE_TURN_ID: &str = "local-voice-sample";

local_ui_state! {
    VoiceUiState,
    last_policy_epoch: u64,
    notes_loaded: bool,
    last_notes_revision: u64,
    notes: Vec<VoiceNote>,
    notes_error: Option<String>,
    selected_note: Option<VoiceNote>,
    summarizing_note_id: Option<Uuid>,
    summary_gen: u64 = 1,
    wav_start: Option<(u64, String)>,
    wav_import_gen: u64 = 1,
    note_edit_revision: u64,
    wav_review: Option<String>,
    pending_source: VoiceNoteSource = VoiceNoteSource::LiveMic,
    pending_duration_secs: f64,
    dictation: Option<DictationSession>,
    saving_note: bool,
    dictation_notice: Option<String>,
    preview: &'static SpeechLanguage = &SPEECH_LANGUAGES[0],
    notes_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    note_title_input: Option<Entity<InputState>>,
    note_transcript_input: Option<Entity<InputState>>,
    note_search_input: Option<Entity<InputState>>,
    translate_input: Option<Entity<InputState>>,
}

impl VoiceUiState {
    fn apply_notes(&mut self, rev: u64, res: Result<Vec<VoiceNote>, String>) {
        self.notes_loaded = true;
        self.last_notes_revision = rev;
        match res {
            Ok(notes) => {
                self.notes = notes;
                self.notes_error = None;
            }
            Err(err) => self.notes_error = Some(err),
        }
    }

    fn owns_dictation(&self, snap: &VoiceDomainSnapshot) -> bool {
        matches!(
            snap.dictation_state,
            DictationState::Listening { generation, .. } if self.dictation.as_ref().is_some_and(|d| d.generation() == generation)
        )
    }
}

cloak_ui_kit::impl_window_store_global!(VoiceUiGlobal, Entity<VoiceUiState>);

fn voice_ui_entity(win_id: &str, cx: &mut App) -> Entity<VoiceUiState> {
    WindowStore::entity_for::<VoiceUiState, VoiceUiGlobal>(win_id, cx)
}

fn ensure_voice_ui_mounted(
    win_id: &str,
    service: &DesktopService,
    owner: EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    WindowStore::ensure_eviction::<Entity<VoiceUiState>, VoiceUiGlobal>(win_id, window, cx);
    if !service.snapshot().is_ok_and(|s| !s.locked) {
        return;
    }
    let ent = voice_ui_entity(win_id, cx);
    if ent.read(cx).note_title_input.is_some() {
        return sync_voice_dictation_and_notes(&ent, service, owner, window, cx);
    }
    let mut mk = |ph, lim| cx.new(|cx| InputCap::capped_input(window, cx, ph, lim));
    let title = mk("Title", 256);
    let transcript = mk("Start a note…", 32_768);
    let search = mk("Search notes", 256);
    let translate = mk("Original text", 4_096);
    for inp in [&title, &transcript] {
        let owner = ent.downgrade();
        cx.subscribe(inp, move |_, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                let _ = owner.update(cx, |s, _| {
                    s.note_edit_revision = s.note_edit_revision.saturating_add(1);
                });
            }
        })
        .detach();
    }
    let local_ui = local_ui_entity(win_id, cx).downgrade();
    cx.subscribe(&translate, move |_, ev, cx| {
        if matches!(ev, InputEvent::Change)
            && local_ui
                .update(cx, |s, cx| {
                    s.reset_translation();
                    cx.notify();
                })
                .is_ok()
        {
            cx.notify(owner);
        }
    })
    .detach();
    let (snap, loaded) = (service.voice_snapshot(), service.voice_list_notes());
    let restore = service.voice_prepare_notes();
    let state = ent.downgrade();
    let session = service.snapshot().ok().map(|s| s.service_generation);
    let svc = service.clone();
    cx.spawn(async move |cx| {
        let error = match restore.recv().await {
            Ok(Ok(())) => return,
            Ok(Err(reason)) => reason,
            Err(_) => "Reopen Voice Notes to finish restoring.".to_owned(),
        };
        cx.update(|cx| {
            if svc
                .snapshot()
                .is_ok_and(|s| !s.locked && Some(s.service_generation) == session)
            {
                let _ = state.update(cx, |s, cx| {
                    s.notes_error = Some(error);
                    cx.notify();
                });
            }
        });
    })
    .detach();
    ent.update(cx, |s, cx| {
        if s.note_title_input.is_none() {
            s.note_title_input = Some(title);
            s.note_transcript_input = Some(transcript);
            s.note_search_input = Some(search);
            s.translate_input = Some(translate);
            s.apply_notes(snap.notes_revision, loaded);
            cx.notify();
        }
    });
}

fn sync_voice_dictation_and_notes(
    ent: &Entity<VoiceUiState>,
    service: &DesktopService,
    owner: EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    if !service.snapshot().is_ok_and(|s| !s.locked) {
        return;
    }
    let snap = service.voice_snapshot();
    let s = ent.read(cx);
    let (loaded, rev) = (s.notes_loaded, s.last_notes_revision);
    let transcript = s.note_transcript_input.clone();
    if loaded && rev != snap.notes_revision {
        let res = service.voice_list_notes();
        ent.update(cx, |s, cx| {
            s.apply_notes(snap.notes_revision, res);
            if s.notes_error.is_none()
                && let Some(sel) = &s.selected_note
            {
                s.selected_note = s.notes.iter().find(|n| n.id == sel.id).cloned();
            }
            cx.notify();
        });
    }
    let Some(tr) = transcript else { return };
    if ent.read(cx).saving_note || ent.read(cx).dictation.is_none() || tr.read(cx).is_composing() {
        return;
    }
    let current = tr.read(cx).value().to_string();
    let next = ent.update(cx, |s, _| {
        let session = s.dictation.as_mut()?;
        let (next, result) = session.sync(&current);
        if let Some(done) = result {
            s.dictation_notice = done.err();
            s.dictation = None;
        }
        next
    });
    if let Some(text) = next {
        tr.update(cx, |i, cx| i.set_value(text.clone(), window, cx));
        if tr.read(cx).value().as_ref() != text {
            ent.update(cx, |state, _| {
                state.dictation = None;
                state.dictation_notice = Some("Dictation stopped. The note is full.".into());
            });
        }
    }
    if ent.read(cx).dictation.is_none() {
        cx.notify(owner);
    }
}

fn format_duration_secs(secs: f64) -> String {
    let t = if secs.is_finite() && secs > 0.0 {
        secs.min(359_999.0).round() as u64
    } else {
        0
    };
    let (h, m, s) = (t / 3600, (t % 3600) / 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn notes_for_break_mode(live: &[VoiceNote], mode: BreakUiMode) -> Vec<VoiceNote> {
    let mk = |id, title, dur, source, transcript| VoiceNote {
        id: Uuid::from_u128(id),
        title,
        created: "2026-12-16T14:00:00Z".into(),
        duration_seconds: dur,
        source,
        transcript,
        local_summary: None,
        action_items: Vec::new(),
        reviews: Default::default(),
        action_sources: Default::default(),
        model_used: None,
    };
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => live.first().cloned().into_iter().collect(),
        BreakUiMode::WorstCase => {
            let mut n = mk(
                0x1111_2222_3333_4444_5555_6666_7777_8888,
                format!(
                    "{} · {}",
                    BreakUiHarness::WORST_NAME,
                    BreakUiHarness::WORST_CJK_RTL
                ),
                3_725.0,
                VoiceNoteSource::ImportedAudio,
                format!(
                    "{} — Offline encryption check.",
                    BreakUiHarness::WORST_CJK_RTL
                ),
            );
            n.local_summary = Some("Transcripts stay encrypted in voice-inbox.sqlite3.".into());
            n.action_items = vec![
                "Verify SecretStore encryption on voice-inbox.sqlite3".into(),
                "Confirm 127.0.0.1 loopback summarization".into(),
            ];
            n.model_used = Some("qwen3.5-4b-local".into());
            vec![n]
        }
        BreakUiMode::Huge => (0..1_000usize)
            .map(|ix| {
                let src = if ix.is_multiple_of(2) {
                    VoiceNoteSource::LiveMic
                } else {
                    VoiceNoteSource::ImportedAudio
                };
                mk(
                    (ix as u128) + 1,
                    format!("Encrypted Voice Note #{:04}", ix + 1),
                    ((ix % 600) + 15) as f64,
                    src,
                    format!(
                        "Virtualized voice memo #{:04} in voice-inbox.sqlite3.",
                        ix + 1
                    ),
                )
            })
            .collect(),
    }
}

fn err_banner(
    title: &str,
    body: String,
    id: &'static str,
    dismiss: fn(&DesktopService),
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    let act = Btn::v_ghost(
        id,
        "Dismiss",
        move |t, cx| {
            dismiss(&t.service);
            cx.notify();
        },
        cx,
    )
    .into_any_element();
    PostureBanner::new(NoticeTone::SecurityOrange, title)
        .body(body)
        .action(act)
        .render(cx)
}

impl WorkspaceWindow {
    fn voice_live_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn voice_note_blocked(&self, cx: &App) -> bool {
        self.voice_live_locked(cx) || self.is_any_break_ui_active(cx)
    }

    fn voice_job_generation(&self, cx: &App) -> Option<u64> {
        (!self.voice_note_blocked(cx)).then(|| self.session.read(cx).service_generation)
    }

    fn update_voice_ui(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut VoiceUiState)) {
        voice_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            f(s);
            cx.notify();
        });
        cx.notify();
    }

    fn reload_voice_notes(&mut self, select_id: Option<Uuid>, cx: &mut Context<Self>) {
        if self.voice_live_locked(cx) {
            return;
        }
        let rev = self.service.voice_snapshot().notes_revision;
        let list = self.service.voice_list_notes();
        let reopened = select_id.and_then(|id| self.service.voice_reopen_note(id).ok());
        self.update_voice_ui(cx, |s| {
            s.apply_notes(rev, list);
            if let Some(n) = reopened {
                s.selected_note = Some(n);
            } else if let Some(sel) = &s.selected_note {
                s.selected_note = s.notes.iter().find(|n| n.id == sel.id).cloned();
            }
        });
    }

    pub(crate) fn finish_voice_note_dictation(&self, cx: &App) {
        if let Some(session) = cx
            .try_global::<VoiceUiGlobal>()
            .and_then(|g| g.inner.windows.get(&self.window_id))
            .and_then(|ent| ent.read(cx).dictation.as_ref())
        {
            session.stop();
        }
    }

    pub(crate) fn on_voice_ui_session_locked(&self, cx: &mut App) {
        let Some(ent) = cx
            .try_global::<VoiceUiGlobal>()
            .and_then(|g| g.inner.windows.get(&self.window_id).cloned())
        else {
            return;
        };
        ent.update(cx, |st, cx| {
            *st = VoiceUiState {
                wav_import_gen: st.wav_import_gen.saturating_add(1),
                summary_gen: st.summary_gen.saturating_add(1),
                last_policy_epoch: st.last_policy_epoch,
                notes_scroll: st.notes_scroll.clone(),
                ..Default::default()
            };
            cx.notify();
        });
    }

    fn toggle_sample_playback(&mut self, sample_on: bool, cx: &mut Context<Self>) {
        if sample_on {
            self.service.voice_stop_playback();
        } else if let Err(reason) = self.service.voice_preview(
            SAMPLE_TURN_ID,
            voice_ui_entity(&self.window_id, cx).read(cx).preview,
        ) {
            return self.set_local_status_notice(reason, cx);
        }
        self.update_local_ui(cx, |ui| ui.status_notice = None);
    }

    fn verify_voice_pack(&mut self, cx: &mut Context<Self>) {
        let msg = Format::pick(
            self.service.voice_verify_and_update_pack_state(),
            "All 7 Supertonic 3 files passed SHA-256 verification.",
            "SHA-256 verification failed: reinstall Supertonic 3.",
        );
        self.set_local_status_notice(msg.into(), cx);
    }

    fn open_voice_note(&mut self, nid: Uuid, prev: Option<&VoiceNote>, cx: &mut Context<Self>) {
        if let Some(n) = prev {
            return self.update_voice_ui(cx, |s| s.selected_note = Some(n.clone()));
        }
        if self.voice_live_locked(cx) {
            return;
        }
        let msg = match self.service.voice_reopen_note(nid) {
            Ok(n) => {
                let m = format!(
                    "Decrypted and reopened '{}' from voice-inbox.sqlite3.",
                    n.title
                );
                self.update_voice_ui(cx, |s| s.selected_note = Some(n));
                m
            }
            Err(e) => e,
        };
        self.set_local_status_notice(msg, cx);
    }

    fn speak_voice_note(&mut self, key: &str, transcript: &str, cx: &mut Context<Self>) {
        if !self.voice_live_locked(cx) {
            if let Err(e) = self.service.voice_toggle_speak(key, transcript) {
                self.set_local_status_notice(e, cx);
            }
            cx.notify();
        }
    }

    fn delete_voice_note(&mut self, nid: Uuid, cx: &mut Context<Self>) {
        if self.voice_note_blocked(cx) {
            return;
        }
        let msg = match self.service.voice_delete_note(nid) {
            Ok(()) => {
                self.reload_voice_notes(None, cx);
                "Permanently deleted voice note from voice-inbox.sqlite3.".into()
            }
            Err(e) => e,
        };
        self.set_local_status_notice(msg, cx);
    }

    fn cancel_dictation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let ent = voice_ui_entity(&self.window_id, cx);
        let session = ent.update(cx, |s, _| {
            s.saving_note = false;
            s.dictation.take()
        });
        if let (Some(session), Some(input)) = (session, ent.read(cx).note_transcript_input.clone())
            && let Some(draft) = session.without_speech(&input.read(cx).value())
        {
            input.update(cx, |s, cx| s.set_value(draft, w, cx));
        }
        cx.notify();
    }

    fn toggle_dictation(&mut self, cx: &mut Context<Self>) {
        if self.voice_note_blocked(cx) {
            return;
        }
        let ent = voice_ui_entity(&self.window_id, cx);
        let state = ent.read(cx);
        if let Some(session) = &state.dictation {
            return session.stop();
        }
        let draft = read_input_raw(&state.note_transcript_input, cx);
        match self.service.voice_start_dictation(&draft) {
            Ok(session) => self.update_voice_ui(cx, |s| {
                s.dictation = Some(session);
                s.dictation_notice = None;
                s.pending_source = VoiceNoteSource::LiveMic;
                s.pending_duration_secs = 0.0;
            }),
            Err(e) => self.set_local_status_notice(e, cx),
        }
    }

    pub(crate) fn render_local_voice_page(
        &self,
        narrow_320: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let break_mode = self.break_ui_mode(cx);
        let voice_ui = voice_ui_entity(&self.window_id, cx);
        if voice_ui.read(cx).last_policy_epoch != sess.policy_epoch {
            let _ = self.service.voice_enforce_policy_teardown();
            voice_ui.update(cx, |s, _| s.last_policy_epoch = sess.policy_epoch);
        }
        let snap = self.service.voice_snapshot();
        let (owner, win_id, svc) = (cx.entity_id(), self.window_id.clone(), self.service.clone());
        let mount = WindowStore::mount_hook(move |w, cx| {
            ensure_voice_ui_mounted(&win_id, &svc, owner, w, cx);
        });
        let header = PageHeader::new("Voice")
            .subtitle(
                "On-device voice conversation, encrypted Voice Notes, and offline translation.",
            )
            .render(cx);
        let voice_hero = self.render_embedded_voice_hero(window, cx);
        let mut form = FormPageBuilder::new("local-voice-page")
            .standalone(mount, cx)
            .standalone(header, cx);
        if let Some(hero) = voice_hero {
            form = form.standalone(hero, cx);
        }
        form.standalone(
            self.render_voice_pack(VoicePack::TinyAsr, &snap, &sess, online_ok, cx),
            cx,
        )
        .standalone(
            self.render_voice_notes(&snap, &voice_ui, break_mode, narrow_320, cx),
            cx,
        )
        .standalone(self.render_offline_translate(&voice_ui, cx), cx)
        .standalone(
            self.render_voice_pack(VoicePack::Supertonic, &snap, &sess, online_ok, cx),
            cx,
        )
        .finish_scroll(cx)
    }

    fn render_voice_pack(
        &self,
        kind: VoicePack,
        snap: &VoiceDomainSnapshot,
        sess: &AppSession,
        online_ok: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let cap = &snap.speech_output_capability;
        let sample_on = snap.playback_state.active_turn() == Some(SAMPLE_TURN_ID);
        let input = kind == VoicePack::TinyAsr;
        let state = if input {
            &snap.recognition_pack
        } else {
            &snap.pack_state
        };
        let prefix = Format::pick(input, "tinyasr", "supertonic");
        let id = |action: &str| SharedString::from(format!("voice-{prefix}-{action}"));
        let start = |action: &str, label: &'static str, cx: &mut Context<Self>| {
            Btn::v_primary(
                id(action),
                label,
                !online_ok,
                move |t: &mut Self, cx| {
                    if t.require_local_downloads_allowed(cx)
                        && let Err(message) = t.service.voice_start_download(kind)
                    {
                        t.set_local_status_notice(message, cx);
                    }
                },
                cx,
            )
            .accessibility_label(format!("{label} {}", kind.name()))
        };
        let cancel = |cx: &mut Context<Self>| {
            Btn::v_ghost(
                id("cancel"),
                "Cancel",
                move |t: &mut Self, _| {
                    t.service.voice_cancel_download(kind);
                },
                cx,
            )
        };
        let remove = |cx: &mut Context<Self>| {
            Btn::view(
                id("remove"),
                "Remove",
                Btn::Danger,
                self.voice_live_locked(cx)
                    || input && matches!(snap.dictation_state, DictationState::Listening { .. }),
                move |t: &mut Self, _| {
                    t.service.voice_remove_pack(kind);
                },
                cx,
            )
        };
        let (badge, tone, detail, pct, btns) = match state {
            VoicePackState::NotInstalled => (
                Format::pick(input, "Recommended", "Not installed").into(),
                NoticeTone::Neutral,
                Format::bytes(kind.total()),
                None,
                vec![start("install", "Download", cx)],
            ),
            VoicePackState::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let (p, b) = download_progress(*downloaded_bytes, *total_bytes);
                let pause = Btn::v_ghost(
                    id("pause"),
                    "Pause",
                    move |t: &mut Self, _| {
                        t.service.voice_pause_download(kind);
                    },
                    cx,
                );
                (
                    format!("Downloading {p}%"),
                    NoticeTone::InfoBlue,
                    b,
                    Some(p),
                    vec![pause, cancel(cx)],
                )
            }
            VoicePackState::Paused {
                downloaded_bytes,
                total_bytes,
            } => {
                let (p, b) = download_progress(*downloaded_bytes, *total_bytes);
                (
                    format!("Paused {p}%"),
                    NoticeTone::SecurityOrange,
                    b,
                    Some(p),
                    vec![start("resume", "Resume", cx), cancel(cx)],
                )
            }
            VoicePackState::NeedsRepair { reason } => (
                "Repair needed".into(),
                NoticeTone::ErrorRed,
                reason.clone(),
                None,
                vec![start("retry", "Retry", cx), remove(cx)],
            ),
            VoicePackState::Failed { reason } => (
                "Download failed".into(),
                NoticeTone::ErrorRed,
                reason.clone(),
                None,
                vec![start("retry", "Retry", cx), cancel(cx)],
            ),
            VoicePackState::Ready { loaded } => {
                let mut controls = Vec::new();
                if !input {
                    controls.push(
                        Btn::symbol(
                            id("sample"),
                            if sample_on {
                                "Stop Sample"
                            } else if snap.synthesis_available {
                                "Play Sample"
                            } else {
                                "Playback unavailable"
                            },
                            if sample_on {
                                LucideIcon::Square
                            } else {
                                LucideIcon::Play
                            },
                            cx.listener(move |t, _, _, cx| t.toggle_sample_playback(sample_on, cx)),
                        )
                        .disabled(!sample_on && !snap.synthesis_available),
                    );
                    controls.push(Btn::symbol(
                        id("verify"),
                        "Verify SHA-256",
                        LucideIcon::ShieldCheck,
                        cx.listener(|t, _, _, cx| t.verify_voice_pack(cx)),
                    ));
                }
                controls.push(remove(cx));
                (
                    Format::pick(*loaded, "Ready", "Installed").into(),
                    NoticeTone::Neutral,
                    if input {
                        "On device".into()
                    } else {
                        format!("Voice {SUPERTONIC_VOICE_NAME}")
                    },
                    None,
                    controls,
                )
            }
        };
        let controls = UiSurface::row_wrap()
            .flex_shrink_0()
            .child(StatusPill::label(badge, tone, cx))
            .when(
                !input && matches!(state, VoicePackState::Ready { .. }),
                |row| {
                    let preview = voice_ui_entity(&self.window_id, cx).read(cx).preview;
                    let owner = cx.entity();
                    let language = Button::new("voice-sample-language")
                        .label(preview.label)
                        .accessibility_label("Preview language")
                        .disabled(sample_on)
                        .dropdown_menu(move |menu, window, _| {
                            SPEECH_LANGUAGES.iter().filter(|l| l.sample.is_some()).fold(
                                menu,
                                |menu, choice| {
                                    let pick =
                                        window.listener_for(&owner, move |this, _, _, cx| {
                                            this.update_voice_ui(cx, |s| s.preview = choice);
                                        });
                                    menu.item(
                                        PopupMenuItem::new(choice.label)
                                            .checked(choice.locale == preview.locale)
                                            .on_click(pick),
                                    )
                                },
                            )
                        });
                    row.child(language)
                },
            )
            .children(btns);
        let detail = if input {
            format!("English, Spanish, Italian, Portuguese · {detail}")
        } else {
            detail
        };
        let group = FormPageBuilder::group_section(
            Format::pick(input, "voice-asr-group", "voice-tts-group"),
            Format::pick(input, "Speech to Text", "Read Aloud"),
            None,
            [Row::sub(kind.name(), detail, controls, cx)],
            None,
            cx,
        );
        let mut sec = UiSurface::col().id(id("section")).child(group);
        if !matches!(state, VoicePackState::Ready { .. }) {
            let url = format!("https://huggingface.co/{}", kind.repo());
            sec = sec.child(Btn::of(
                id("source"),
                url.clone(),
                Btn::Ghost,
                false,
                cx.listener(move |t, _, w, cx| {
                    crate::spheres::shared_integration::open_external_url_confirm_dialog(
                        &t.service,
                        t.window_id.clone(),
                        "voice-source",
                        url.clone(),
                        w,
                        cx,
                    );
                }),
            ));
            if !online_ok {
                sec = sec.child(render_inline_mode_switch_bar(
                    id("mode-switch"),
                    kind.name(),
                    sess.security_profile,
                    sess.offline_session_enforced,
                    cx,
                ));
            }
        }
        if let Some(p) = pct {
            sec = sec.child(MeterCard::bar(p, tone, cx));
        }
        if input {
            return sec;
        }
        if snap.pack_installed && !snap.synthesis_available {
            let msg = cap.unavailable_reason.clone().unwrap_or_else(|| {
                "Offline synthesis playback is not ready on this host yet.".into()
            });
            sec = sec.child(PostureBanner::note(
                NoticeTone::Neutral,
                "Playback unavailable",
                msg,
                cx,
            ));
        }
        match &snap.playback_state {
            PlaybackState::Idle => {}
            PlaybackState::Synthesizing { .. } => {
                sec = sec.child(UiSurface::quiet("Preparing audio…", cx));
            }
            PlaybackState::Playing { .. } => {}
            PlaybackState::Error { reason } => {
                sec = sec.child(err_banner(
                    "Speech Output Status",
                    reason.clone(),
                    "voice-playback-err-dismiss",
                    DesktopService::voice_dismiss_playback_error,
                    cx,
                ));
            }
        }
        sec
    }

    fn note_dictation_button(
        snap: &VoiceDomainSnapshot,
        owned: bool,
        cx: &Context<Self>,
    ) -> Button {
        let recording = matches!(snap.dictation_state, DictationState::Listening { .. });
        let stopping = matches!(
            snap.dictation_state,
            DictationState::Listening { stopping: true, .. }
        );
        let label = if owned {
            Format::pick(stopping, "Finishing…", "Stop")
        } else if recording {
            "Mic in Use"
        } else {
            "Dictate"
        };
        Btn::symbol(
            "voice-note-dictate-btn",
            label,
            if owned {
                LucideIcon::Square
            } else {
                LucideIcon::Mic
            },
            cx.listener(|t, _, _, cx| t.toggle_dictation(cx)),
        )
        .when(owned, |b| b.primary())
        .disabled(stopping || (!owned && (recording || !snap.live_mic_available)))
    }

    fn render_note_row(
        note: &VoiceNote,
        sel_id: Option<Uuid>,
        sum_id: Option<Uuid>,
        active_turn: Option<&str>,
        flags: (bool, bool, bool),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (synth_ok, preview, narrow_320) = flags;
        let (nid, transcript) = (note.id, note.transcript.clone());
        let (is_sel, is_sum) = (sel_id == Some(nid), sum_id == Some(nid));
        let key = format!("voice-note:{nid}");
        let speaking = active_turn == Some(key.as_str());
        let prev = preview.then(|| note.clone());
        let duration = if note.duration_seconds > 0.0 {
            format!(" · {}", format_duration_secs(note.duration_seconds))
        } else {
            String::new()
        };
        let meta = format!(
            "{}{duration} · {}{}",
            note.source.label(),
            Format::end_truncate(&note.transcript, if narrow_320 { 42 } else { 88 }),
            Format::pick(note.local_summary.is_some(), " · Summarized locally", "")
        );
        let open_btn = Btn::view(
            format!("voice-note-open-{nid}"),
            Format::pick(is_sel, "Viewing", "Open"),
            Btn::active_kind(is_sel),
            false,
            move |t, cx| t.open_voice_note(nid, prev.as_ref(), cx),
            cx,
        );
        let sum_btn = Btn::view(
            format!("voice-note-summarize-{nid}"),
            Format::pick(is_sum, "Summarizing…", "Summarize"),
            Btn::Ghost,
            is_sum || preview,
            move |t, cx| t.trigger_local_voice_note_summary(nid, cx),
            cx,
        );
        let speak_btn = Btn::view(
            format!("voice-note-speak-{nid}"),
            Format::pick(speaking, "Stop", "Read Aloud"),
            Btn::active_kind(speaking),
            !synth_ok && !speaking,
            move |t, cx| t.speak_voice_note(&key, &transcript, cx),
            cx,
        );
        let del_btn = Btn::view(
            format!("voice-note-delete-{nid}"),
            "Delete",
            Btn::Danger,
            preview,
            move |t, cx| t.delete_voice_note(nid, cx),
            cx,
        );
        let acts = RowActions {
            primary: Some(open_btn),
            more: Some(
                UiSurface::row_wrap()
                    .min_w_0()
                    .child(sum_btn)
                    .child(speak_btn)
                    .child(del_btn),
            ),
        };
        let title = Format::end_truncate(&note.title, if narrow_320 { 28 } else { 58 });
        vrow_line(format!("voice-note-row-{nid}"), title, meta, acts, cx)
    }

    fn render_voice_notes(
        &self,
        snap: &VoiceDomainSnapshot,
        voice_ui: &Entity<VoiceUiState>,
        break_mode: BreakUiMode,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let st = voice_ui.read(cx);
        let q = read_input_trimmed(&st.note_search_input, cx).to_lowercase();
        let filtered: Vec<VoiceNote> = notes_for_break_mode(&st.notes, break_mode)
            .into_iter()
            .filter(|n| {
                q.is_empty()
                    || n.title.to_lowercase().contains(&q)
                    || n.transcript.to_lowercase().contains(&q)
                    || n.local_summary
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&q))
            })
            .collect();
        let count = filtered.len();
        let (selected, sum_id, scroll) = (
            st.selected_note.clone(),
            st.summarizing_note_id,
            st.notes_scroll.clone(),
        );
        let (notes_err, search_in) = (st.notes_error.clone(), st.note_search_input.clone());
        let sel_id = selected.as_ref().map(|n| n.id);
        let active_turn = snap.playback_state.active_turn().map(str::to_owned);
        let flags = (
            snap.synthesis_available,
            break_mode != BreakUiMode::Normal,
            narrow_320,
        );
        let composer = self.render_note_composer(snap, voice_ui, break_mode, cx);
        let empty = (
            "voice-notes-empty",
            "No matches",
            "Try another search.",
            None,
        );
        let list = render_virtual_or_empty(
            filtered,
            empty,
            "voice-notes-virtual-list",
            (if narrow_320 { 156.0 } else { 86.0 }, 300.0),
            &scroll,
            cx,
            move |_, note, _, _, cx| {
                Self::render_note_row(note, sel_id, sum_id, active_turn.as_deref(), flags, cx)
            },
        );
        let reload = Btn::symbol(
            "voice-note-reload-btn",
            "Refresh notes",
            LucideIcon::RefreshCw,
            cx.listener(|t, _, _, cx| {
                if !t.voice_live_locked(cx) {
                    t.reload_voice_notes(None, cx);
                }
            }),
        );
        UiSurface::col()
            .id("voice-section-notes")
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(
                        UiSurface::row_wrap()
                            .child(UiSurface::heading_sm("Voice Notes"))
                            .child(
                                div()
                                    .id("voice-notes-encrypted")
                                    .text_color(cx.theme().muted_foreground)
                                    .tooltip(UiSurface::hint("Notes are encrypted on this device"))
                                    .child(BrandMark::icon(LucideIcon::Lock, 13.)),
                            ),
                    )
                    .child(reload),
            )
            .when_some(notes_err, |c, err| {
                c.child(PostureBanner::note(
                    NoticeTone::ErrorRed,
                    "Voice Notes Storage Error",
                    err,
                    cx,
                ))
            })
            .child(composer)
            .when(count > 0 || !q.is_empty(), |c| {
                c.when_some(search_in.as_ref(), |c, inp| {
                    c.child(
                        Input::new(inp)
                            .id("voice-notes-search-input")
                            .aria_label("Search notes")
                            .w_full(),
                    )
                })
                .child(list)
            })
            .when_some(selected, |c, note| {
                c.child(self.render_selected_note(note, sum_id, break_mode, cx))
            })
    }

    fn import_wav(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sgen) = self.voice_job_generation(cx) else {
            return;
        };
        let (wav_gen, edit_rev) = {
            let st = voice_ui_entity(&self.window_id, cx).read(cx);
            (st.wav_import_gen, st.note_edit_revision)
        };
        Self::prompt_local_path(
            "Choose a PCM WAV recording",
            false,
            w,
            cx,
            move |t, path, w, cx| {
                let unchanged = {
                    let st = voice_ui_entity(&t.window_id, cx).read(cx);
                    st.wav_start.is_none()
                        && st.wav_import_gen == wav_gen
                        && st.note_edit_revision == edit_rev
                };
                if t.voice_job_generation(cx) == Some(sgen) && unchanged {
                    t.trigger_local_wav_import(path, w, cx);
                }
                cx.notify();
            },
        );
    }

    fn render_note_composer(
        &self,
        snap: &VoiceDomainSnapshot,
        voice_ui: &Entity<VoiceUiState>,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let locked = self.session.read(cx).locked;
        let (wav_busy, owned, title_in, tr_in, wav_review) = {
            let st = voice_ui.read(cx);
            (
                st.wav_start.is_some(),
                st.owns_dictation(snap),
                st.note_title_input.clone(),
                st.note_transcript_input.clone(),
                st.wav_review.clone(),
            )
        };
        let (t_save, tr_save) = (title_in.clone(), tr_in.clone());
        let saving = voice_ui.read(cx).saving_note;
        let wav_dis = wav_busy || owned || saving || locked || break_mode != BreakUiMode::Normal;
        let import = snap.local_wav_import_available.then(|| {
            Btn::symbol(
                "voice-note-import-wav-btn",
                "Import WAV",
                LucideIcon::FolderOpen,
                cx.listener(|t, _, w, cx| t.import_wav(w, cx)),
            )
            .tooltip("Import PCM WAV · Up to 32 MB")
            .disabled(wav_dis)
        });
        let dictate = (snap.live_mic_available || owned)
            .then(|| Self::note_dictation_button(snap, owned, cx));
        let save = Btn::of(
            "voice-note-save-btn",
            Format::pick(saving, "Finishing…", "Save"),
            Btn::Primary,
            saving || locked || break_mode != BreakUiMode::Normal,
            cx.listener(move |t, _, w, cx| t.save_voice_note(&t_save, &tr_save, w, cx)),
        );
        let review_block = wav_review.map(|text| {
            let dismiss = Btn::v_ghost(
                "voice-note-dismiss-wav",
                "Dismiss",
                |t, cx| {
                    t.update_voice_ui(cx, |s| s.wav_review = None);
                },
                cx,
            );
            let bar = UiSurface::bar()
                .justify_between()
                .child(UiSurface::heading_xs(
                    "Imported transcript · note unchanged",
                ))
                .child(dismiss);
            let body = div()
                .id("voice-note-wav-review")
                .max_h(px(160.))
                .overflow_y_scroll()
                .child(UiSurface::selectable_text(
                    "voice-note-imported-text",
                    text,
                    cx,
                ));
            UiSurface::col().child(bar).child(body)
        });
        UiSurface::card("voice-note-create-card", cx)
            .relative()
            .children(self.voice_ring("voice-notes", "Voice Notes", "notes", true, false, cx))
            .when_some(title_in.as_ref(), |c, i| {
                c.child(
                    Input::new(i)
                        .id("voice-note-title-input")
                        .aria_label("Note title")
                        .w_full(),
                )
            })
            .when_some(tr_in.as_ref(), |c, i| {
                c.child(
                    Input::new(i)
                        .id("voice-note-transcript-input")
                        .aria_label("Note transcript")
                        .w_full(),
                )
            })
            .when_some(voice_ui.read(cx).dictation_notice.clone(), |c, msg| {
                c.child(PostureBanner::note(
                    NoticeTone::SecurityOrange,
                    "Dictation",
                    msg,
                    cx,
                ))
            })
            .when_some(review_block, |c, b| c.child(b))
            .when(!snap.live_mic_available && !owned, |c| {
                c.child(UiSurface::quiet("Dictation unavailable on this device", cx))
            })
            .child(
                UiSurface::row_wrap()
                    .justify_between()
                    .children(import)
                    .when(wav_busy, |r| r.child(UiSurface::quiet("Transcribing…", cx)))
                    .child(
                        UiSurface::row_wrap()
                            .when(owned, |c| {
                                let click = cx.listener(|t, _, w, cx| t.cancel_dictation(w, cx));
                                let ready = voice_ui
                                    .read(cx)
                                    .dictation
                                    .as_ref()
                                    .and_then(|d| d.input_level())
                                    .is_some();
                                let stopping = matches!(
                                    snap.dictation_state,
                                    DictationState::Listening { stopping: true, .. }
                                );
                                c.child(UiSurface::quiet(
                                    if stopping {
                                        "Finishing…"
                                    } else if ready {
                                        "Listening…"
                                    } else {
                                        "Starting…"
                                    },
                                    cx,
                                ))
                                .child(Btn::symbol(
                                    "voice-dictation-cancel",
                                    "Cancel dictation",
                                    LucideIcon::X,
                                    click,
                                ))
                            })
                            .children(dictate)
                            .child(save),
                    ),
            )
    }

    fn save_voice_note(
        &mut self,
        title_in: &Option<Entity<InputState>>,
        tr_in: &Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(service_gen) = self.voice_job_generation(cx) else {
            return;
        };
        let ent = voice_ui_entity(&self.window_id, cx);
        let state = ent.read(cx);
        if state.saving_note
            || [title_in, tr_in]
                .into_iter()
                .flatten()
                .any(|i| i.read(cx).is_composing())
        {
            return;
        }
        let Some(session) = &state.dictation else {
            return self.persist_voice_note(title_in, tr_in, window, cx);
        };
        let generation = session.generation();
        let transcript = read_input_raw(tr_in, cx);
        let title = read_input_raw(title_in, cx);
        let pending = session.finish_note(&transcript);
        let win = window.window_handle();
        self.update_voice_ui(cx, |s| s.saving_note = true);
        cx.spawn(async move |weak, cx| {
            let result = pending.await;
            let _ = cx.update_window(win, |_, w, cx| {
                let _ = weak.update(cx, |t, cx| {
                    let state = ent.read(cx);
                    if !state.saving_note
                        || state.dictation.as_ref().map(DictationSession::generation)
                            != Some(generation)
                    {
                        return;
                    }
                    let (ti, tr) = (
                        state.note_title_input.clone(),
                        state.note_transcript_input.clone(),
                    );
                    let session = ent.update(cx, |s, _| {
                        s.saving_note = false;
                        s.dictation.take()
                    });
                    cx.notify();
                    if t.voice_job_generation(cx) != Some(service_gen) {
                        return;
                    }
                    let Some(input) = &tr else { return };
                    let tr_unchanged =
                        read_input_raw(&tr, cx) == transcript && !input.read(cx).is_composing();
                    let ti_unchanged = read_input_raw(&ti, cx) == title
                        && ti.as_ref().is_none_or(|i| !i.read(cx).is_composing());
                    let text = match result {
                        Ok(text) => {
                            if tr_unchanged {
                                input.update(cx, |i, cx| i.set_value(text.clone(), w, cx));
                            }
                            text
                        }
                        Err(reason) => {
                            if tr_unchanged
                                && let Some(partial) =
                                    session.and_then(|mut d| d.sync(&transcript).0)
                            {
                                input.update(cx, |i, cx| i.set_value(partial, w, cx));
                            }
                            return t.update_voice_ui(cx, |s| s.dictation_notice = Some(reason));
                        }
                    };
                    if !tr_unchanged || !ti_unchanged {
                        return t.set_local_status_notice(
                            "Review your edits before saving.".into(),
                            cx,
                        );
                    }
                    if read_input_raw(&tr, cx) != text {
                        return t.set_local_status_notice(
                            "Check the transcript length before saving.".into(),
                            cx,
                        );
                    }
                    t.persist_voice_note(&ti, &tr, w, cx);
                });
            });
        })
        .detach();
    }

    fn persist_voice_note(
        &mut self,
        title_in: &Option<Entity<InputState>>,
        tr_in: &Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut title = read_input_trimmed(title_in, cx);
        if title.is_empty() {
            title = format!(
                "Voice Note · {}",
                chrono::Utc::now().format("%Y-%m-%d %H:%M")
            );
        }
        let ent = voice_ui_entity(&self.window_id, cx);
        let (dur, src) = {
            let s = ent.read(cx);
            (s.pending_duration_secs, s.pending_source)
        };
        let saved =
            match self
                .service
                .voice_save_note(None, title, dur, src, read_input_raw(tr_in, cx))
            {
                Ok(n) => n,
                Err(e) => return self.set_local_status_notice(e, cx),
            };
        for inp in [title_in, tr_in].into_iter().flatten() {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
        }
        ent.update(cx, |s, _| {
            s.pending_source = VoiceNoteSource::LiveMic;
            s.dictation_notice = None;
            s.pending_duration_secs = 0.0;
            s.wav_import_gen = s.wav_import_gen.saturating_add(1);
            s.wav_start = None;
            s.wav_review = None;
        });
        self.reload_voice_notes(Some(saved.id), cx);
        self.update_local_ui(cx, |s| s.status_notice = None);
    }

    fn render_selected_note(
        &self,
        note: VoiceNote,
        sum_id: Option<Uuid>,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let nid = note.id;
        let chat = format!(
            "Here is my offline voice note (\"{}\"):\n\n{}",
            note.title, note.transcript
        );
        let is_sum = sum_id == Some(nid);
        let sum_btn = Btn::v_primary(
            "voice-note-detail-summarize",
            Format::pick(is_sum, "Summarizing…", "Summarize"),
            is_sum || break_mode != BreakUiMode::Normal,
            move |t, cx| t.trigger_local_voice_note_summary(nid, cx),
            cx,
        );
        let chat_btn = Btn::ghost(
            "voice-note-detail-open-chat",
            "Open in Chat",
            cx.listener(move |t, _, w, cx| {
                if !t.voice_note_blocked(cx) && !t.open_local_chat_with_draft(&chat, w, cx) {
                    t.set_local_status_notice("Could not open a new local chat.".into(), cx);
                }
            }),
        );
        let close_btn = Btn::v_ghost(
            "voice-note-detail-close",
            "Close",
            |t, cx| {
                t.update_voice_ui(cx, |s| s.selected_note = None);
            },
            cx,
        );
        let actions = UiSurface::row_wrap()
            .child(sum_btn)
            .child(chat_btn)
            .child(close_btn);
        let when = chrono::DateTime::parse_from_rfc3339(&note.created)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%b %-d, %Y · %H:%M")
                    .to_string()
            })
            .unwrap_or(note.created.clone());
        let sub = format!("{} · {when}", note.source.label());
        let mut card = UiSurface::titled_card(
            "voice-note-detail-card",
            note.title.clone(),
            Some(sub.into()),
            Some(actions.into_any_element()),
            cx,
        );
        let items = note
            .visible_actions()
            .into_iter()
            .map(|(item, state)| {
                use cloak_desktop_service::domains::voice::ReviewState;
                let prefix = if state == ReviewState::Saved {
                    "✓ Saved"
                } else {
                    "•"
                };
                UiSurface::quiet(format!("{prefix} {item}"), cx)
            })
            .collect::<Vec<_>>();
        if let Some(summary) = note.local_summary {
            let label = note.model_used.as_deref().map_or_else(
                || "Local summary".into(),
                |m| format!("Local summary · {m}"),
            );
            card = card
                .child(UiSurface::quiet(label, cx))
                .child(UiSurface::selectable_text(
                    "voice-note-summary",
                    summary,
                    cx,
                ));
        }
        if !items.is_empty() {
            card = card.child(
                UiSurface::col()
                    .child(UiSurface::quiet("Tasks", cx))
                    .children(items),
            );
        }
        card.child(
            UiSurface::inset_text(note.transcript, false, cx)
                .p_2p5()
                .rounded(px(8.)),
        )
    }

    fn trigger_local_wav_import(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sgen) = self.voice_job_generation(cx) else {
            return;
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Imported Voice Note")
            .to_owned();
        let wav_gen = voice_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            s.wav_import_gen = s.wav_import_gen.saturating_add(1);
            s.wav_start = Some((
                s.note_edit_revision,
                read_input_raw(&s.note_transcript_input, cx),
            ));
            s.wav_review = None;
            cx.notify();
            s.wav_import_gen
        });
        let (rx, win) = (
            self.service.voice_spawn_transcribe_local_wav(path),
            window.window_handle(),
        );
        cx.spawn(async move |weak, cx| {
            let res = rx.recv().await;
            let _ = cx.update_window(win, |_, w, cx| {
                let _ = weak.update(cx, |t, cx| {
                    let ent = voice_ui_entity(&t.window_id, cx);
                    if ent.read(cx).wav_import_gen != wav_gen {
                        return;
                    }
                    let start = ent.update(cx, |s, _| s.wav_start.take());
                    if t.voice_job_generation(cx) != Some(sgen) {
                        return cx.notify();
                    }
                    let outcome = res.unwrap_or_else(|_| {
                        Err("Local WAV transcription ended unexpectedly.".into())
                    });
                    match outcome {
                        Ok(done) => {
                            let s = ent.read(cx);
                            let (ti, tri) =
                                (s.note_title_input.clone(), s.note_transcript_input.clone());
                            // Dictation can update the field without emitting a typing event.
                            let edited = start.is_none_or(|(rev, txt)| {
                                !txt.is_empty()
                                    || s.note_edit_revision != rev
                                    || read_input_raw(&tri, cx) != txt
                            });
                            let composing = [&ti, &tri]
                                .into_iter()
                                .flatten()
                                .any(|i| i.read(cx).is_composing());
                            if edited || s.dictation.is_some() || composing {
                                ent.update(cx, |s, _| s.wav_review = Some(done.transcript));
                                return cx.notify();
                            }
                            if let Some(i) = &ti
                                && i.read(cx).value().trim().is_empty()
                            {
                                i.update(cx, |st, cx| st.set_value(stem, w, cx));
                            }
                            if let Some(i) = &tri {
                                i.update(cx, |st, cx| st.set_value(done.transcript, w, cx));
                            }
                            ent.update(cx, |s, _| {
                                s.pending_source = VoiceNoteSource::ImportedAudio;
                                s.pending_duration_secs = done.duration_seconds;
                            });
                        }
                        Err(e) => t.set_local_status_notice(e, cx),
                    }
                });
            });
        })
        .detach();
    }

    fn trigger_local_voice_note_summary(&mut self, note_id: Uuid, cx: &mut Context<Self>) {
        let Some(sgen) = self.voice_job_generation(cx) else {
            return;
        };
        let sum_gen = voice_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            s.summary_gen = s.summary_gen.saturating_add(1);
            s.summarizing_note_id = Some(note_id);
            cx.notify();
            s.summary_gen
        });
        cx.notify();
        let rx = self
            .service
            .voice_spawn_summarize_note_loopback(note_id, None, None);
        cx.spawn(async move |weak, cx| {
            let res = rx.recv().await;
            let _ = weak.update(cx, |t, cx| {
                let ent = voice_ui_entity(&t.window_id, cx);
                if ent.read(cx).summary_gen != sum_gen {
                    return;
                }
                ent.update(cx, |s, _| s.summarizing_note_id = None);
                if t.voice_job_generation(cx) != Some(sgen) {
                    return cx.notify();
                }
                let outcome = res
                    .unwrap_or_else(|_| Err("Local voice note summary ended unexpectedly.".into()));
                match outcome {
                    Ok(_) => {
                        t.reload_voice_notes(None, cx);
                        t.update_local_ui(cx, |s| s.status_notice = None);
                    }
                    Err(e) => t.set_local_status_notice(e, cx),
                }
            });
        })
        .detach();
    }

    fn render_offline_translate(
        &self,
        voice: &Entity<VoiceUiState>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (pair, busy, translated) = {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            (
                ui.voice_translate_pair,
                ui.translating,
                ui.translation.clone(),
            )
        };
        let input = voice.read(cx).translate_input.clone();
        let original = read_input_raw(&input, cx);
        let issue = self.service.translation_issue(pair, &original);
        let blocked = self.voice_note_blocked(cx);
        let disabled = issue.is_some() || busy || blocked;
        let result = issue.or_else(|| translated.filter(|_| !busy));
        let run_input = input.clone();
        let run = Btn::v_primary(
            "translate-run",
            Format::pick(busy, "Translating…", "Translate"),
            disabled,
            move |t, cx| {
                if t.voice_note_blocked(cx)
                    || run_input
                        .as_ref()
                        .is_some_and(|i| i.read(cx).is_composing())
                {
                    return;
                }
                let pair = local_ui_entity(&t.window_id, cx)
                    .read(cx)
                    .voice_translate_pair;
                let text = read_input_raw(&run_input, cx);
                let task = t.service.translate_workspace_text(text, pair);
                t.spawn_model_job(
                    |s| &mut s.translation_gen,
                    |s| s.translating = true,
                    move |svc| svc.runtime_bridge().block_on(task),
                    |s, reply| {
                        s.translating = false;
                        s.translation = Some(reply.unwrap_or_else(|e| e));
                    },
                    cx,
                );
                cx.notify();
            },
            cx,
        );
        let language = |id: &'static str, current: &'static str, source: bool| {
            let owner = cx.entity();
            let a11y = Format::pick(source, "Source language", "Target language");
            Button::new(id)
                .label(current)
                .accessibility_label(a11y)
                .disabled(blocked)
                .dropdown_menu(move |menu, window, _| {
                    TRANSLATION_LANGUAGES.iter().fold(menu, |menu, &choice| {
                        let pick = window.listener_for(&owner, move |this, _, _, cx| {
                            if this.voice_note_blocked(cx) {
                                return;
                            }
                            this.update_local_ui(cx, |s| {
                                let (from, to) = s.voice_translate_pair;
                                if (source && choice == from) || (!source && choice == to) {
                                    return;
                                }
                                s.voice_translate_pair = match source {
                                    true if choice != to => (choice, to),
                                    false if choice != from => (from, choice),
                                    _ => (to, from),
                                };
                                s.reset_translation();
                            });
                        });
                        menu.item(
                            PopupMenuItem::new(choice)
                                .checked(choice == current)
                                .on_click(pick),
                        )
                    })
                })
        };
        let marked = |id: &'static str, title: &str, group, enabled, button: AnyElement| {
            div()
                .relative()
                .child(button)
                .children(self.voice_ring(id, title, group, enabled, false, cx))
        };
        let pair_row = UiSurface::row_wrap()
            .child(marked(
                "translate-from",
                "From",
                "language",
                !blocked,
                language("translate-from", pair.0, true).into_any_element(),
            ))
            .child("→")
            .child(marked(
                "translate-to",
                "To",
                "language",
                !blocked,
                language("translate-to", pair.1, false).into_any_element(),
            ));
        UiSurface::card("voice-section-translate", cx)
            .child(UiSurface::heading_sm("Translate"))
            .child(pair_row)
            .child(UiSurface::input_bar(
                "translate-input",
                input.as_ref(),
                marked(
                    "translate-run",
                    "Translate",
                    "translation",
                    !disabled,
                    run.into_any_element(),
                ),
            ))
            .when_some(result, |el, text| {
                el.child(
                    UiSurface::selectable_text("translation", text.clone(), cx).test_text(text),
                )
            })
    }
}
