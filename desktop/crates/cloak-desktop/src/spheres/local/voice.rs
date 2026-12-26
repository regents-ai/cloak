//! `Local -> Voice & Offline Translate`: Supertonic 3 offline TTS, on-device dictation,
//! SecretStore-encrypted Voice Notes (`voice-inbox.sqlite3`), and local model translation.

use crate::spheres::local::{
    catalog::friendly_os_name,
    content_tools::{read_input_raw, read_input_trimmed},
    model_download::download_progress,
    registry::{
        RowActions, direct_downloads_allowed, render_inline_mode_switch_bar,
        render_virtual_or_empty, vrow_line,
    },
    state::{local_ui_entity, local_ui_state},
};
use crate::state::{AppSession, CloakSphere};
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::{
    DesktopService,
    domains::voice::{
        DictationState, PlaybackState, SUPERTONIC_REVISION, SUPERTONIC_VOICE_NAME,
        VoiceDomainSnapshot, VoiceNote, VoiceNoteSource, VoicePackState,
    },
};
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, Btn, FormPageBuilder, Format, InputCap, MeterCard, NoticeTone,
    PageHeader, PostureBanner, PrivacyBadgeTone, Row, StatusPill, UiSurface, WindowStore,
};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    ActiveTheme as _, VirtualListScrollHandle,
    button::Button,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use uuid::Uuid;

const SAMPLE_TURN_ID: &str = "local-voice-sample";
const SAMPLE_TEXT: &str =
    "Cloak offline voice check passed. Audio synthesis stays completely on this device.";
const TRANSLATE_PAIRS: &[((&str, &str), &str)] = &[
    (("English", "Spanish"), "English → Spanish"),
    (("English", "Japanese"), "English → Japanese"),
    (("German", "English"), "German → English"),
];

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
    note_dictation_gen: Option<u64>,
    last_synced_note_draft: String,
    notes_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    note_title_input: Option<Entity<InputState>>,
    note_transcript_input: Option<Entity<InputState>>,
    note_wav_path_input: Option<Entity<InputState>>,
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
            DictationState::Listening { generation, .. } if self.note_dictation_gen == Some(generation)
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
        return sync_voice_dictation_and_notes(&ent, service, window, cx);
    }
    let mut mk = |ph, lim| cx.new(|cx| InputCap::capped_input(window, cx, ph, lim));
    let title = mk("Note title (e.g. Weekly design sync)", 256);
    let transcript = mk(
        "Dictate on-device, import WAV, or enter transcript text...",
        32_768,
    );
    let wav = mk(
        "Choose a PCM .wav recording (RIFF/WAVE under 32 MB)…",
        4_096,
    );
    let search = mk("Filter encrypted voice notes...", 256);
    let translate = mk("Original text", 4_096);
    for inp in [&title, &transcript, &wav] {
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
            s.note_wav_path_input = Some(wav);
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
    window: &mut Window,
    cx: &mut App,
) {
    if !service.snapshot().is_ok_and(|s| !s.locked) {
        return;
    }
    let snap = service.voice_snapshot();
    let s = ent.read(cx);
    let (loaded, rev, dgen) = (s.notes_loaded, s.last_notes_revision, s.note_dictation_gen);
    let (tr_opt, last) = (
        s.note_transcript_input.clone(),
        s.last_synced_note_draft.clone(),
    );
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
    let (Some(dgen), Some(tr)) = (dgen, tr_opt) else {
        return;
    };
    let (cur, composing) = {
        let state = tr.read(cx);
        (state.value().to_string(), state.is_composing())
    };
    let mut sync = |draft: &str, cx: &mut App| {
        tr.update(cx, |i, cx| i.set_value(draft.to_owned(), window, cx));
        ent.update(cx, |s, _| draft.clone_into(&mut s.last_synced_note_draft));
    };
    if let DictationState::Listening {
        composed_draft,
        generation,
        ..
    } = &snap.dictation_state
        && *generation == dgen
    {
        if composing {
            return;
        }
        if cur != last {
            service.voice_sync_live_draft(dgen, &cur);
            ent.update(cx, |s, _| s.last_synced_note_draft = cur);
        } else if composed_draft != &last {
            sync(composed_draft, cx);
        }
        return;
    }
    if matches!(snap.dictation_state, DictationState::Idle)
        && let Some((done_gen, final_draft)) = &snap.dictation_last_completed
        && *done_gen == dgen
        && cur == last
        && final_draft != &last
    {
        if composing {
            return;
        }
        sync(final_draft, cx);
    }
    ent.update(cx, |s, _| s.note_dictation_gen = None);
}

fn playback_turn(snap: &VoiceDomainSnapshot) -> Option<&str> {
    match &snap.playback_state {
        PlaybackState::Synthesizing { turn_id } | PlaybackState::Playing { turn_id } => {
            Some(turn_id)
        }
        _ => None,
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

    fn start_pack_dl(&mut self, ok_msg: Option<&str>, cx: &mut Context<Self>) {
        if !self.require_local_downloads_allowed(cx) {
            return;
        }
        let msg = match self.service.voice_start_supertonic_download() {
            Ok(_) => ok_msg.map(str::to_owned),
            Err(e) => Some(e),
        };
        if let Some(m) = msg {
            self.set_local_status_notice(m, cx);
        }
    }

    fn run_pack_op(
        &mut self,
        op: fn(&DesktopService) -> VoiceDomainSnapshot,
        ok: &str,
        cx: &mut Context<Self>,
    ) {
        let msg = match op(&self.service).pack_state {
            VoicePackState::Failed { reason } => reason,
            _ => ok.into(),
        };
        self.set_local_status_notice(msg, cx);
    }

    fn toggle_sample_playback(&mut self, sample_on: bool, cx: &mut Context<Self>) {
        if sample_on {
            self.service.voice_stop_playback();
        } else if let Err(reason) = self.service.voice_speak_text(SAMPLE_TURN_ID, SAMPLE_TEXT) {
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

    fn remove_voice_pack(&mut self, cx: &mut Context<Self>) {
        let msg = match self.service.voice_remove_supertonic_pack().pack_state {
            VoicePackState::NotInstalled => "Removed the Supertonic 3 voice pack.".into(),
            VoicePackState::Failed { reason } => reason,
            _ => "Could not confirm voice pack removal. Check the files and try again.".into(),
        };
        self.set_local_status_notice(msg, cx);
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

    fn cancel_dictation(
        &mut self,
        owned: bool,
        tr: &Option<Entity<InputState>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let restored = self.service.voice_cancel_dictation();
        if owned && let Some(i) = tr {
            i.update(cx, |s, cx| s.set_value(restored, w, cx));
        }
        self.update_voice_ui(cx, |s| {
            s.note_dictation_gen = None;
            s.last_synced_note_draft.clear();
        });
        self.set_local_status_notice("Dictation cancelled; draft prefix restored.".into(), cx);
    }

    fn toggle_dictation(
        &mut self,
        stop: bool,
        owned: bool,
        in_composer: bool,
        tr: &Option<Entity<InputState>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if stop {
            let draft = self.service.voice_stop_dictation();
            if owned && let Some(i) = tr {
                i.update(cx, |s, cx| s.set_value(draft.clone(), w, cx));
            }
            self.update_voice_ui(cx, |s| {
                if owned {
                    s.last_synced_note_draft = draft;
                }
                s.note_dictation_gen = None;
            });
            let msg = Format::pick(
                in_composer,
                "Stopped note dictation; transcript preserved.",
                "On-device dictation stopped.",
            );
            return self.set_local_status_notice(msg.into(), cx);
        }
        if self.voice_live_locked(cx) {
            return;
        }
        match self.service.voice_start_dictation(&read_input_raw(tr, cx)) {
            Ok(DictationState::Listening {
                generation,
                composed_draft,
                ..
            }) => {
                self.update_voice_ui(cx, |s| {
                    s.note_dictation_gen = Some(generation);
                    s.last_synced_note_draft = composed_draft;
                    s.pending_source = VoiceNoteSource::LiveMic;
                    s.pending_duration_secs = 0.0;
                });
                let msg = Format::pick(
                    in_composer,
                    "Listening on device for encrypted Voice Note...",
                    "Listening on device — streaming into Voice Note transcript.",
                );
                self.set_local_status_notice(msg.into(), cx);
            }
            Ok(_) => {}
            Err(e) => self.set_local_status_notice(e, cx),
        }
    }

    pub(crate) fn render_local_voice_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let routed = self
            .host_readonly
            .read(cx)
            .last_deep_link
            .as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().contains("voice"));
        let caps = self.service.platform_capabilities();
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
        let sub = format!(
            "Host OS: {} ({}) — Speech Output, Dictation, Voice Notes, and Translate stay on device.",
            friendly_os_name(caps.os),
            caps.arch
        );
        let pill = routed.then(|| {
            StatusPill::label("Voice Notes ready", NoticeTone::InfoBlue, cx).into_any_element()
        });
        let header = PageHeader::new("Local Voice & Offline Translate")
            .subtitle(sub)
            .posture("On-device audio only", PrivacyBadgeTone::LocalOnly)
            .maybe_right(pill)
            .render(cx);
        let mount = WindowStore::mount_hook(move |w, cx| {
            ensure_voice_ui_mounted(&win_id, &svc, owner, w, cx);
        });
        FormPageBuilder::new("local-voice-page")
            .standalone(mount, cx)
            .standalone(header, cx)
            .standalone(self.render_speech_output(&snap, &sess, online_ok, cx), cx)
            .standalone(self.render_dictation(&snap, &voice_ui, cx), cx)
            .standalone(
                self.render_voice_notes(&snap, &voice_ui, break_mode, narrow_320, cx),
                cx,
            )
            .standalone(self.render_offline_translate(&voice_ui, cx), cx)
            .finish_scroll(cx)
    }

    fn render_speech_output(
        &self,
        snap: &VoiceDomainSnapshot,
        sess: &AppSession,
        online_ok: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let cap = &snap.speech_output_capability;
        let sample_on = playback_turn(snap) == Some(SAMPLE_TURN_ID);
        let cancel_btn = |kind, cx: &mut Context<Self>| {
            Btn::view(
                "voice-supertonic-cancel",
                "Cancel",
                kind,
                false,
                |t, cx| {
                    t.run_pack_op(
                        DesktopService::voice_cancel_supertonic_download,
                        "Cancelled the Supertonic 3 download.",
                        cx,
                    );
                },
                cx,
            )
        };
        let (badge, tone, detail, pct, btns): (
            String,
            NoticeTone,
            String,
            Option<u64>,
            Vec<Button>,
        ) = match &snap.pack_state {
            VoicePackState::NotInstalled => (
                "Not installed".into(),
                NoticeTone::Neutral,
                format!(
                    "{} · {} SHA-256 files ({}) · Voice {SUPERTONIC_VOICE_NAME}",
                    cap.engine_label,
                    snap.pack_file_count,
                    Format::bytes(snap.pack_total_bytes)
                ),
                None,
                vec![Btn::v_primary(
                    "voice-supertonic-install",
                    "Install Voice Pack",
                    !online_ok,
                    |t, cx| {
                        t.start_pack_dl(
                            Some("Started downloading the Supertonic 3 voice pack."),
                            cx,
                        )
                    },
                    cx,
                )],
            ),
            VoicePackState::Downloading {
                downloaded_bytes,
                total_bytes,
                current_file,
            } => {
                let (p, b) = download_progress(*downloaded_bytes, *total_bytes);
                let cur = current_file.as_deref().map_or_else(String::new, |f| {
                    format!(" · {}", Format::middle_truncate(f, 34))
                });
                let pause = Btn::v_ghost(
                    "voice-supertonic-pause",
                    "Pause",
                    |t, cx| {
                        t.run_pack_op(
                            DesktopService::voice_pause_supertonic_download,
                            "Paused Supertonic 3 download; partial files preserved on disk.",
                            cx,
                        );
                    },
                    cx,
                );
                (
                    format!("Downloading {p}%"),
                    NoticeTone::InfoBlue,
                    format!("{b} downloaded{cur}"),
                    Some(p),
                    vec![pause, cancel_btn(Btn::Danger, cx)],
                )
            }
            VoicePackState::Paused {
                downloaded_bytes,
                total_bytes,
            } => {
                let (p, b) = download_progress(*downloaded_bytes, *total_bytes);
                let resume = Btn::v_primary(
                    "voice-supertonic-resume",
                    "Resume",
                    !online_ok,
                    |t, cx| {
                        t.start_pack_dl(Some("Resumed the Supertonic 3 download."), cx);
                    },
                    cx,
                );
                (
                    format!("Paused ({p}%)"),
                    NoticeTone::SecurityOrange,
                    format!("{b} saved on disk — resume anytime when online."),
                    Some(p),
                    vec![resume, cancel_btn(Btn::Ghost, cx)],
                )
            }
            VoicePackState::Ready { loaded } => {
                let lbl = if sample_on {
                    "Stop Sample"
                } else if snap.synthesis_available {
                    "Play Sample"
                } else {
                    "Playback unavailable"
                };
                let sample = Btn::v_primary(
                    "voice-supertonic-sample",
                    lbl,
                    !sample_on && !snap.synthesis_available,
                    move |t, cx| t.toggle_sample_playback(sample_on, cx),
                    cx,
                );
                let verify = Btn::v_ghost(
                    "voice-supertonic-verify",
                    "Verify SHA-256",
                    Self::verify_voice_pack,
                    cx,
                );
                let rm = Btn::view(
                    "voice-supertonic-remove",
                    "Remove",
                    Btn::Danger,
                    false,
                    Self::remove_voice_pack,
                    cx,
                );
                let status = Format::pick(*loaded, "Loaded in memory", "Verified before playback");
                (
                    Format::pick(*loaded, "Ready · Loaded", "Installed · Files present").into(),
                    if *loaded {
                        NoticeTone::LiveGreen
                    } else {
                        NoticeTone::Neutral
                    },
                    format!(
                        "{} · {status} ({}s idle unload; works offline)",
                        cap.engine_label, snap.idle_unload_secs
                    ),
                    None,
                    vec![sample, verify, rm],
                )
            }
            VoicePackState::Failed { reason } => {
                let retry = Btn::v_primary(
                    "voice-supertonic-retry",
                    "Retry Install",
                    !online_ok,
                    |t, cx| {
                        t.start_pack_dl(None, cx);
                    },
                    cx,
                );
                let clear = Btn::v_ghost(
                    "voice-supertonic-clear-failed",
                    "Clear Partial",
                    |t, cx| {
                        let _ = t.service.voice_cancel_supertonic_download();
                        cx.notify();
                    },
                    cx,
                );
                (
                    "Voice pack error".into(),
                    NoticeTone::ErrorRed,
                    Format::end_truncate(reason, 120),
                    None,
                    vec![retry, clear],
                )
            }
        };
        let controls = UiSurface::row_wrap()
            .flex_shrink_0()
            .child(StatusPill::label(badge, tone, cx))
            .children(btns);
        let audio = cap
            .audio_backend
            .as_deref()
            .unwrap_or("No local audio player found");
        let rt = if cap.synthesis_runtime_ready {
            Format::pick(
                cap.audio_backend.is_some(),
                "Built-in ONNX Runtime ready (in-process · offline)",
                "Built-in ONNX Runtime ready; no local audio player detected",
            )
        } else {
            "Offline speech unavailable"
        };
        let rows = [
            Row::sub("Supertonic 3 Voice Pack", detail, controls, cx),
            Row::kv_sub(
                "Speech and audio output",
                format!(
                    "Revision {} · Audio output: {audio}",
                    &SUPERTONIC_REVISION[..10]
                ),
                rt,
                cx,
            ),
        ];
        let desc =
            "All 7 files are verified with SHA-256 before playback. Installed packs work offline.";
        let group = FormPageBuilder::group_section(
            "voice-tts-group",
            "1. Speech Output · Supertonic 3 Offline TTS",
            Some(desc.into()),
            rows,
            None,
            cx,
        );
        let mut sec = UiSurface::col().id("voice-section-tts").child(group);
        if let Some(p) = pct {
            sec = sec.child(MeterCard::bar(p, tone, cx));
        }
        if snap.pack_installed && !snap.synthesis_available {
            let msg = cap.unavailable_reason.clone().unwrap_or_else(|| {
                "Offline synthesis playback is not ready on this host yet.".into()
            });
            sec = sec.child(PostureBanner::note(
                NoticeTone::Neutral,
                "Playback unavailable · Check your audio player and verify the voice pack",
                msg,
                cx,
            ));
        }
        match &snap.playback_state {
            PlaybackState::Idle => {}
            PlaybackState::Synthesizing { .. } => {
                sec = sec.child(PostureBanner::note(
                    NoticeTone::InfoBlue,
                    "Preparing audio…",
                    "On this device",
                    cx,
                ));
            }
            PlaybackState::Playing { .. } => {
                sec = sec.child(PostureBanner::note(
                    NoticeTone::LiveGreen,
                    "Playing",
                    "On this device",
                    cx,
                ));
            }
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
        if !online_ok && !snap.pack_installed {
            sec = sec.child(render_inline_mode_switch_bar(
                "voice-supertonic-mode-switch",
                "Supertonic 3 voice pack download",
                sess.security_profile,
                sess.offline_session_enforced,
                cx,
            ));
        }
        sec
    }

    fn note_dictation_button(
        snap: &VoiceDomainSnapshot,
        owned: bool,
        tr: Option<Entity<InputState>>,
        in_composer: bool,
        cx: &Context<Self>,
    ) -> Button {
        let stop = owned
            || (!in_composer && matches!(snap.dictation_state, DictationState::Listening { .. }));
        let linux = snap.dictation_capability.os == "linux";
        let id = if in_composer {
            "voice-note-dictate-btn"
        } else {
            Format::pick(stop, "voice-dictation-stop", "voice-dictation-test")
        };
        let label = if stop {
            Format::pick(in_composer, "Stop Dictating", "Stop")
        } else if snap.live_mic_available {
            "Dictate Note"
        } else if in_composer {
            Format::pick(
                linux,
                "Dictation unavailable on Linux",
                "Dictation unavailable",
            )
        } else {
            Format::pick(linux, "Unavailable on Linux", "Dictation unavailable")
        };
        let click = cx
            .listener(move |t, _, w, cx| t.toggle_dictation(stop, owned, in_composer, &tr, w, cx));
        Btn::of(
            id,
            label,
            Btn::active_kind(stop),
            !stop && !snap.live_mic_available,
            click,
        )
    }

    fn render_dictation(
        &self,
        snap: &VoiceDomainSnapshot,
        voice_ui: &Entity<VoiceUiState>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let cap = &snap.dictation_capability;
        let listening = matches!(snap.dictation_state, DictationState::Listening { .. });
        let (owned, tr) = {
            let st = voice_ui.read(cx);
            (st.owns_dictation(snap), st.note_transcript_input.clone())
        };
        let (pill, tone) = if listening {
            ("Listening on device", NoticeTone::InfoBlue)
        } else if snap.live_mic_available {
            ("Ready on this device", NoticeTone::LiveGreen)
        } else if cap.os == "linux" {
            ("Unavailable on Linux", NoticeTone::SecurityOrange)
        } else {
            ("Dictation unavailable", NoticeTone::Neutral)
        };
        let controls = UiSurface::row_wrap()
            .flex_shrink_0()
            .child(StatusPill::label(pill, tone, cx))
            .child(Self::note_dictation_button(
                snap,
                owned,
                tr.clone(),
                false,
                cx,
            ))
            .when(listening, |c| {
                let click = cx.listener(move |t, _, w, cx| t.cancel_dictation(owned, &tr, w, cx));
                c.child(Btn::ghost("voice-dictation-cancel", "Cancel", click))
            });
        let desc = if snap.live_mic_available {
            "Dictated text is added to the end of your draft."
        } else {
            "On-device dictation is unavailable. Type or paste a transcript into a new voice note."
        };
        let group = FormPageBuilder::group_section(
            "voice-dictation-group",
            "2. On-Device Dictation · Chat Composer & Voice Notes",
            Some(desc.into()),
            [Row::sub(
                cap.engine_name.clone(),
                cap.detail.clone(),
                controls,
                cx,
            )],
            None,
            cx,
        );
        let mut sec = UiSurface::col().id("voice-section-dictation").child(group);
        match &snap.dictation_state {
            DictationState::Listening {
                live_transcript, ..
            } if !live_transcript.is_empty() => {
                sec = sec.child(PostureBanner::note(
                    NoticeTone::InfoBlue,
                    "Live On-Device Transcript",
                    Format::end_truncate(live_transcript, 180),
                    cx,
                ));
            }
            DictationState::Error { reason } => {
                sec = sec.child(err_banner(
                    "On-Device Dictation Notice",
                    reason.clone(),
                    "voice-dictation-err-dismiss",
                    DesktopService::voice_dismiss_dictation_error,
                    cx,
                ));
            }
            _ if cap.os == "linux" => {
                let msg = cap
                    .unavailable_reason
                    .clone()
                    .unwrap_or_else(|| "On-device dictation is not yet available on Linux.".into());
                sec = sec.child(PostureBanner::note(
                    NoticeTone::SecurityOrange,
                    "Linux On-Device Dictation Status",
                    msg,
                    cx,
                ));
            }
            _ => {}
        }
        sec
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
        let meta = format!(
            "{} · {} · {}{}",
            note.source.label(),
            format_duration_secs(note.duration_seconds),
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
            Format::pick(is_sum, "Summarizing...", "Summarize"),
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
        let q = read_input_trimmed(&st.note_search_input, cx).to_ascii_lowercase();
        let filtered: Vec<VoiceNote> = notes_for_break_mode(&st.notes, break_mode)
            .into_iter()
            .filter(|n| {
                q.is_empty()
                    || n.title.to_ascii_lowercase().contains(&q)
                    || n.transcript.to_ascii_lowercase().contains(&q)
                    || n.local_summary
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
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
        let active_turn = playback_turn(snap).map(str::to_owned);
        let flags = (
            snap.synthesis_available,
            break_mode != BreakUiMode::Normal,
            narrow_320,
        );
        let composer = self.render_note_composer(snap, voice_ui, break_mode, cx);
        let sub = format!(
            "Encrypted at rest in {} via SecretStore. Local summaries run on 127.0.0.1.",
            Format::middle_truncate(&snap.voice_notes_db_path.to_string_lossy(), 54)
        );
        let empty = (
            "voice-notes-empty",
            "No encrypted voice notes saved yet",
            "Save a dictated memo or imported WAV transcript above.",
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
        let head = format!(
            "3. Encrypted Voice Notes ({})",
            Format::plural(count, "note", "notes")
        );
        UiSurface::col()
            .id("voice-section-notes")
            .child(UiSurface::section_header(head, Some(sub.into()), cx))
            .when_some(notes_err, |c, err| {
                c.child(PostureBanner::note(
                    NoticeTone::ErrorRed,
                    "Voice Notes Storage Error",
                    err,
                    cx,
                ))
            })
            .child(composer)
            .when_some(search_in.as_ref(), |c, inp| {
                c.child(Input::new(inp).id("voice-notes-search-input").w_full())
            })
            .child(list)
            .when_some(selected, |c, note| {
                c.child(self.render_selected_note(note, sum_id, break_mode, cx))
            })
    }

    fn browse_wav_path(&mut self, inp: Entity<InputState>, w: &mut Window, cx: &mut Context<Self>) {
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
                    let p = path.to_string_lossy().into_owned();
                    inp.update(cx, |s, cx| s.set_value(p, w, cx));
                }
                cx.notify();
            },
        );
    }

    fn import_wav_from_input(
        &mut self,
        inp: &Entity<InputState>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.voice_note_blocked(cx) {
            return;
        }
        let raw = inp.read(cx).value().trim().to_owned();
        if raw.is_empty() {
            return self.set_local_status_notice(
                "Choose or enter a local PCM WAV file path to import.".into(),
                cx,
            );
        }
        self.trigger_local_wav_import(PathBuf::from(raw), w, cx);
    }

    fn render_wav_bar(
        &self,
        snap: &VoiceDomainSnapshot,
        inp: &Entity<InputState>,
        wav_busy: bool,
        dis: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (browse_in, click_in) = (inp.clone(), inp.clone());
        let lbl = if wav_busy {
            "Transcribing WAV..."
        } else if snap.local_wav_import_available {
            "Import Local WAV"
        } else if snap.dictation_capability.os == "linux" {
            "WAV import unavailable on Linux"
        } else {
            "WAV transcription unavailable"
        };
        let browse = Btn::of(
            "voice-note-browse-wav-btn",
            "Browse…",
            Btn::Ghost,
            dis,
            cx.listener(move |t, _, w, cx| t.browse_wav_path(browse_in.clone(), w, cx)),
        );
        let import = Btn::of(
            "voice-note-import-wav-btn",
            lbl,
            Btn::Ghost,
            dis || !snap.local_wav_import_available,
            cx.listener(move |t, _, w, cx| t.import_wav_from_input(&click_in, w, cx)),
        );
        UiSurface::bar()
            .child(UiSurface::flex_input(
                "voice-note-wav-path-input",
                160.0,
                inp,
                false,
            ))
            .child(browse)
            .child(import)
    }

    fn render_note_composer(
        &self,
        snap: &VoiceDomainSnapshot,
        voice_ui: &Entity<VoiceUiState>,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let locked = self.session.read(cx).locked;
        let (wav_busy, owned, title_in, tr_in, wav_in, wav_review) = {
            let st = voice_ui.read(cx);
            (
                st.wav_start.is_some(),
                st.owns_dictation(snap),
                st.note_title_input.clone(),
                st.note_transcript_input.clone(),
                st.note_wav_path_input.clone(),
                st.wav_review.clone(),
            )
        };
        let (t_save, tr_save) = (title_in.clone(), tr_in.clone());
        let wav_dis = wav_busy || locked || break_mode != BreakUiMode::Normal;
        let wav_row = wav_in
            .as_ref()
            .map(|i| self.render_wav_bar(snap, i, wav_busy, wav_dis, cx));
        let dictate = Self::note_dictation_button(snap, owned, tr_in.clone(), true, cx);
        let save = Btn::act(
            "voice-note-save-btn",
            "Save Encrypted Note",
            Btn::Primary,
            cx.listener(move |t, _, w, cx| t.save_voice_note(&t_save, &tr_save, w, cx)),
        );
        let reload = Btn::v_ghost(
            "voice-note-reload-btn",
            "Reload from Disk",
            |t, cx| {
                if !t.voice_live_locked(cx) {
                    t.reload_voice_notes(None, cx);
                    t.set_local_status_notice(
                        "Reloaded voice notes from voice-inbox.sqlite3.".into(),
                        cx,
                    );
                }
            },
            cx,
        );
        let top = UiSurface::bar()
            .justify_between()
            .child(
                UiSurface::heading_xs("New Encrypted Voice Note").text_color(cx.theme().foreground),
            )
            .child(StatusPill::label(
                "SecretStore · regents-cloak/voice/v1",
                NoticeTone::LiveGreen,
                cx,
            ));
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
            .child(top)
            .when_some(title_in.as_ref(), |c, i| {
                c.child(Input::new(i).id("voice-note-title-input").w_full())
            })
            .when_some(tr_in.as_ref(), |c, i| {
                c.child(Input::new(i).id("voice-note-transcript-input").w_full())
            })
            .when_some(review_block, |c, b| c.child(b))
            .when_some(wav_row, |c, r| c.child(r))
            .child(UiSurface::bar().child(save).child(dictate).child(reload))
    }

    fn save_voice_note(
        &mut self,
        title_in: &Option<Entity<InputState>>,
        tr_in: &Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.voice_note_blocked(cx) {
            return;
        }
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
        let _ = self.service.voice_stop_dictation();
        for inp in [title_in, tr_in].into_iter().flatten() {
            inp.update(cx, |s, cx| s.set_value("", window, cx));
        }
        ent.update(cx, |s, _| {
            s.pending_source = VoiceNoteSource::LiveMic;
            s.pending_duration_secs = 0.0;
            s.note_dictation_gen = None;
            s.last_synced_note_draft.clear();
            s.wav_import_gen = s.wav_import_gen.saturating_add(1);
            s.wav_start = None;
            s.wav_review = None;
        });
        self.reload_voice_notes(Some(saved.id), cx);
        let msg = format!(
            "Encrypted and saved '{}' to voice-inbox.sqlite3.",
            saved.title
        );
        self.set_local_status_notice(msg, cx);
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
            Format::pick(is_sum, "Summarizing...", "Summarize (127.0.0.1)"),
            is_sum || break_mode != BreakUiMode::Normal,
            move |t, cx| t.trigger_local_voice_note_summary(nid, cx),
            cx,
        );
        let chat_btn = Btn::ghost(
            "voice-note-detail-open-chat",
            "Open in Chat",
            cx.listener(move |t, _, w, cx| {
                if !t.voice_note_blocked(cx) {
                    t.set_chat_draft(chat.clone(), w, cx);
                    t.select_sphere(CloakSphere::Chat, w, cx);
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
        let sub = format!(
            "{} · {} · SecretStore (regents-cloak/voice/v1/{})",
            note.source.label(),
            note.created,
            Format::end_truncate(&note.id.to_string(), 12)
        );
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
            let lbl = note.model_used.as_deref().map_or_else(
                || "Local Summary (127.0.0.1)".into(),
                |m| format!("Local Summary · {m} (127.0.0.1)"),
            );
            card = card.child(PostureBanner::note(NoticeTone::LiveGreen, lbl, summary, cx));
        }
        if !items.is_empty() {
            card = card.child(UiSurface::col().children(items));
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
                                s.note_edit_revision != rev || read_input_raw(&tri, cx) != txt
                            });
                            let composing = [&ti, &tri]
                                .into_iter()
                                .flatten()
                                .any(|i| i.read(cx).is_composing());
                            if edited || s.note_dictation_gen.is_some() || composing {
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
                            let msg =
                                "Transcribed WAV on device. Click Save Encrypted Note to store it.";
                            t.set_local_status_notice(msg.into(), cx);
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
                    Ok(upd) => {
                        let model = upd.model_used.as_deref().unwrap_or("local model");
                        t.reload_voice_notes(Some(upd.id), cx);
                        let msg =
                            format!("Summarized locally via {model} (127.0.0.1 · 0 bytes out).");
                        t.set_local_status_notice(msg, cx);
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
        let disabled = issue.is_some() || busy || self.voice_note_blocked(cx);
        let result = issue.or_else(|| translated.filter(|_| !busy));
        let run = Btn::v_primary(
            "translate-run",
            Format::pick(busy, "Translating…", "Translate"),
            disabled,
            move |t, cx| {
                if t.voice_note_blocked(cx) {
                    return;
                }
                let task = t.service.translate_workspace_text(original.clone(), pair);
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
        let pair_row = self.local_choice_row(
            "Language pair",
            "Uses the local model running in Cloak.",
            ("translate-pair", TRANSLATE_PAIRS, pair),
            |s, p| {
                s.voice_translate_pair = p;
                s.reset_translation();
            },
            cx,
        );
        UiSurface::card("voice-section-translate", cx)
            .child(UiSurface::heading_sm("4. Offline Translate"))
            .child(pair_row)
            .child(UiSurface::input_bar("translate-input", input.as_ref(), run))
            .when_some(result, |el, text| {
                el.child(
                    UiSurface::selectable_text("translation", text.clone(), cx).test_text(text),
                )
            })
    }
}
