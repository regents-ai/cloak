//! Pillar 4, Page 1 (`Local -> Voice & Offline Translate`) renderer.
//!
//! Strictly separates four on-device capabilities with honest 3-OS availability:
//! 1. Speech Output — Supertonic 3 offline neural TTS (7-file SHA-256 verified pack,
//!    Memory Governor admission, 60-second idle unload, policy-downgrade teardown).
//! 2. On-Device Dictation — macOS FluidAudio/Apple Speech, Windows Speech local helper,
//!    or honest Linux unavailability (zero cloud speech).
//! 3. Encrypted Voice Notes — `voice-inbox.sqlite3` encrypted via `SecretStore`
//!    (`regents-cloak/voice/v1/{id}`), local WAV import, and `127.0.0.1` loopback summarization.
//! 4. Offline Translate — the running managed model only.

use crate::spheres::local::catalog::friendly_os_name;
use crate::spheres::local::content_tools::{read_input_raw, read_input_trimmed};
use crate::spheres::local::models_swarm::{active_button_style, download_progress};
use crate::spheres::local::registry::{
    direct_downloads_allowed, local_boundary_pill, local_page_shell, render_inline_mode_switch_bar,
    render_virtual_or_empty, vrow_line,
};
use crate::spheres::local::state::{local_ui_entity, local_ui_state};
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::voice::{
    DictationState, PlaybackState, SUPERTONIC_REVISION, SUPERTONIC_VOICE_NAME, VoiceDomainSnapshot,
    VoiceNote, VoiceNoteSource, VoicePackState,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, PrivacyBadgeTone, WORST_CJK_RTL, WORST_NAME, act_btn,
    action_group, banner, btn, card_box, col, end_truncate, ensure_global_window_eviction,
    format_bytes, human_plural, inset_text_box, kv_sub, middle_truncate, page_header, pick,
    progress_bar_toned, quiet_value, row_sub, row_wrap, section_heading_sm, section_heading_xs,
    section_sub, selectable_text, status_pill, window_mount_hook, wrap_bar,
};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    ActiveTheme as _, VirtualListScrollHandle,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use uuid::Uuid;

const SAMPLE_TURN_ID: &str = "local-voice-sample";
const SAMPLE_READ_ALOUD_TEXT: &str =
    "Cloak offline voice check passed. Audio synthesis stays completely on this device.";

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
    fn apply_note_list(&mut self, revision: u64, result: Result<Vec<VoiceNote>, String>) {
        self.notes_loaded = true;
        self.last_notes_revision = revision;
        match result {
            Ok(notes) => {
                self.notes = notes;
                self.notes_error = None;
            }
            Err(err) => self.notes_error = Some(err),
        }
    }

    fn refresh_selected_note(&mut self) {
        if let Some(selected) = &self.selected_note {
            self.selected_note = self.notes.iter().find(|n| n.id == selected.id).cloned();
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

fn existing_voice_ui(window_id: &str, cx: &App) -> Option<Entity<VoiceUiState>> {
    let global = cx.try_global::<VoiceUiGlobal>()?;
    global.inner.windows.get(window_id).cloned()
}

fn voice_ui_entity(window_id: &str, cx: &mut App) -> Entity<VoiceUiState> {
    if let Some(existing) = existing_voice_ui(window_id, cx) {
        return existing;
    }
    let created = cx.new(|_| VoiceUiState::default());
    cx.default_global::<VoiceUiGlobal>()
        .inner
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

fn ensure_voice_ui_mounted(
    window_id: &str,
    service: &DesktopService,
    workspace: WeakEntity<WorkspaceWindow>,
    window: &mut Window,
    cx: &mut App,
) {
    ensure_global_window_eviction::<Entity<VoiceUiState>, VoiceUiGlobal>(window_id, window, cx);
    if service.snapshot().is_ok_and(|s| s.locked) {
        return;
    }
    let ent = voice_ui_entity(window_id, cx);
    if ent.read(cx).note_title_input.is_some() {
        sync_voice_note_dictation_and_notes(&ent, service, window, cx);
        return;
    }

    let mut input = |placeholder, limit| {
        cx.new(|cx| cloak_ui_kit::capped_input(window, cx, placeholder, limit))
    };
    let title_inp = input("Note title (e.g. Weekly design sync)", 256);
    let transcript_inp = input(
        "Dictate on-device, import a local WAV, or enter transcript text to seal...",
        32_768,
    );
    let wav_inp = input(
        "Choose a PCM .wav recording (RIFF/WAVE under 32 MB)…",
        4_096,
    );
    let search_inp = input("Filter encrypted voice notes...", 256);
    let translate_input = input("Original text", 4096);
    for input in [&title_inp, &transcript_inp, &wav_inp] {
        let owner = ent.downgrade();
        cx.subscribe(input, move |_, event, cx| {
            if matches!(event, InputEvent::Change) {
                let _ = owner.update(cx, |st, _| {
                    st.note_edit_revision = st.note_edit_revision.saturating_add(1);
                });
            }
        })
        .detach();
    }
    cx.subscribe(&translate_input, move |_, event, cx| {
        if matches!(event, InputEvent::Change) {
            let _ = workspace.update(cx, |w, cx| w.update_local_ui(cx, |s| s.reset_translation()));
        }
    })
    .detach();

    let snap = service.voice_snapshot();
    let loaded_notes = service.voice_list_notes();
    ent.update(cx, |st, cx| {
        if st.note_title_input.is_none() {
            st.note_title_input = Some(title_inp);
            st.note_transcript_input = Some(transcript_inp);
            st.note_wav_path_input = Some(wav_inp);
            st.note_search_input = Some(search_inp);
            st.translate_input = Some(translate_input);
            st.apply_note_list(snap.notes_revision, loaded_notes);
            cx.notify();
        }
    });
}

/// Syncs live Voice Note dictation (preserving manual edits & fast one-shot completions) and
/// automatically reloads `voice-inbox.sqlite3` whenever `notes_revision` advances.
fn sync_voice_note_dictation_and_notes(
    ent: &Entity<VoiceUiState>,
    service: &DesktopService,
    window: &mut Window,
    cx: &mut App,
) {
    if service.snapshot().is_ok_and(|s| s.locked) {
        return;
    }
    let snap = service.voice_snapshot();
    let st = ent.read(cx);
    let active_gen = st.note_dictation_gen;
    let transcript_inp = st.note_transcript_input.clone();
    let last_synced = st.last_synced_note_draft.clone();
    if st.notes_loaded && st.last_notes_revision != snap.notes_revision {
        let list_res = service.voice_list_notes();
        ent.update(cx, |st, cx| {
            st.apply_note_list(snap.notes_revision, list_res);
            if st.notes_error.is_none() {
                st.refresh_selected_note();
            }
            cx.notify();
        });
    }
    let (Some(dict_gen), Some(tr_inp)) = (active_gen, transcript_inp) else {
        return;
    };
    let current = tr_inp.read(cx).value().to_string();
    let mut sync_draft = |draft: &str, cx: &mut App| {
        tr_inp.update(cx, |inp, cx| inp.set_value(draft.to_owned(), window, cx));
        ent.update(cx, |st, _| draft.clone_into(&mut st.last_synced_note_draft));
    };
    if let DictationState::Listening {
        composed_draft,
        generation,
        ..
    } = &snap.dictation_state
        && *generation == dict_gen
    {
        if current != last_synced {
            service.voice_sync_live_draft(dict_gen, &current);
            ent.update(cx, |st, _| st.last_synced_note_draft = current);
        } else if composed_draft != &last_synced {
            sync_draft(composed_draft, cx);
        }
        return;
    }
    if matches!(snap.dictation_state, DictationState::Idle)
        && let Some((done_gen, final_draft)) = &snap.dictation_last_completed
        && *done_gen == dict_gen
        && current == last_synced
        && final_draft != &last_synced
    {
        sync_draft(final_draft, cx);
    }
    ent.update(cx, |st, _| st.note_dictation_gen = None);
}

fn playback_turn(snap: &VoiceDomainSnapshot) -> Option<&str> {
    match &snap.playback_state {
        PlaybackState::Synthesizing { turn_id } | PlaybackState::Playing { turn_id } => {
            Some(turn_id)
        }
        PlaybackState::Idle | PlaybackState::Error { .. } => None,
    }
}

fn format_duration_secs(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs.min(359_999.0).round() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn notes_for_break_mode(live: &[VoiceNote], mode: BreakUiMode) -> Vec<VoiceNote> {
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => live.first().cloned().into_iter().collect(),
        BreakUiMode::WorstCase => vec![VoiceNote {
            id: Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
            title: format!("{WORST_NAME} · {WORST_CJK_RTL}"),
            created: "2026-12-16T14:21:03Z".into(),
            duration_seconds: 3_725.0,
            source: VoiceNoteSource::ImportedAudio,
            transcript: format!(
                "{WORST_CJK_RTL} — Reviewed offline encryption boundaries and zero-egress storage."
            ),
            local_summary: Some(
                "All voice transcripts remain encrypted in voice-inbox.sqlite3 with zero cloud calls."
                    .into(),
            ),
            action_items: vec![
                "Verify SecretStore encryption on voice-inbox.sqlite3".into(),
                "Confirm 127.0.0.1 loopback summarization".into(),
            ],
            model_used: Some("qwen3.5-4b-local".into()),
        }],
        BreakUiMode::Huge => (0..1_000usize)
            .map(|ix| VoiceNote {
                id: Uuid::from_u128((ix as u128) + 1),
                title: format!("Encrypted Voice Note #{:04}", ix + 1),
                created: "2026-12-16T14:00:00Z".into(),
                duration_seconds: ((ix % 600) + 15) as f64,
                source: if ix.is_multiple_of(2) {
                    VoiceNoteSource::LiveMic
                } else {
                    VoiceNoteSource::ImportedAudio
                },
                transcript: format!(
                    "Virtualized encrypted voice memo #{:04} stored in voice-inbox.sqlite3.",
                    ix + 1
                ),
                local_summary: None,
                action_items: Vec::new(),
                model_used: None,
            })
            .collect(),
    }
}

fn dismissible_notice_row(
    tone: NoticeTone,
    title: &'static str,
    msg: String,
    dismiss_id: Option<&'static str>,
    dismiss: fn(&DesktopService),
    cx: &Context<WorkspaceWindow>,
) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .items_start()
        .child(div().flex_1().min_w_0().child(banner(tone, title, msg, cx)))
        .when_some(dismiss_id, |row, id| {
            let click = cx.listener(move |this, _, _, cx| {
                dismiss(&this.service);
                cx.notify();
            });
            row.child(act_btn(id, "Dismiss", Btn::Ghost, click))
        })
}

impl WorkspaceWindow {
    fn select_voice_note(&self, note: Option<VoiceNote>, cx: &mut App) {
        voice_ui_entity(&self.window_id, cx).update(cx, |st, cx| {
            st.selected_note = note;
            cx.notify();
        });
    }

    fn voice_note_action_blocked(&self, cx: &App) -> bool {
        self.service.snapshot().is_ok_and(|s| s.locked) || self.is_any_break_ui_active(cx)
    }

    fn reload_voice_notes_state(&mut self, select_id: Option<Uuid>, cx: &mut Context<Self>) {
        if self.service.snapshot().is_ok_and(|s| s.locked) {
            return;
        }
        let rev = self.service.voice_snapshot().notes_revision;
        let list_res = self.service.voice_list_notes();
        let reopened = select_id.and_then(|id| self.service.voice_reopen_note(id).ok());
        let ent = voice_ui_entity(&self.window_id, cx);
        ent.update(cx, |st, cx| {
            st.apply_note_list(rev, list_res);
            if let Some(note) = reopened {
                st.selected_note = Some(note);
            } else {
                st.refresh_selected_note();
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn render_local_voice_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let routed_to_notes = self
            .host_readonly
            .read(cx)
            .last_deep_link
            .as_deref()
            .is_some_and(|link| link.to_ascii_lowercase().contains("voice"));
        let caps = self.service.platform_capabilities();
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);

        let break_mode = self.break_ui_mode(cx);
        let voice_ui = voice_ui_entity(&self.window_id, cx);
        if voice_ui.read(cx).last_policy_epoch != sess.policy_epoch {
            let _ = self.service.voice_enforce_policy_teardown();
            voice_ui.update(cx, |st, _| st.last_policy_epoch = sess.policy_epoch);
        }

        let snap = self.service.voice_snapshot();

        let workspace = cx.weak_entity();
        let win_id_mount = self.window_id.clone();
        let svc_mount = self.service.clone();

        local_page_shell("local-voice-page")
            .child(window_mount_hook(move |window, cx| {
                ensure_voice_ui_mounted(&win_id_mount, &svc_mount, workspace, window, cx);
            }))
            .child(page_header(
                "Local Voice & Offline Translate",
                Some(
                    format!(
                        "Host OS: {} ({}) — Speech Output, On-Device Dictation, \
                         Encrypted Voice Notes, and Offline Translate stay on this device.",
                        friendly_os_name(caps.os),
                        caps.arch
                    )
                    .into(),
                ),
                Some(
                    row_wrap()
                        .child(local_boundary_pill(
                            "On-device audio only",
                            PrivacyBadgeTone::LocalOnly,
                            cx,
                        ))
                        .when(routed_to_notes, |row| {
                            row.child(status_pill("Voice Notes ready", NoticeTone::InfoBlue, cx))
                        })
                        .into_any_element(),
                ),
                cx,
            ))
            .child(self.render_speech_output_section(&snap, &sess, online_ok, cx))
            .child(self.render_dictation_section(&snap, voice_ui.read(cx), cx))
            .child(self.render_voice_notes_section(&snap, &voice_ui, break_mode, narrow_320, cx))
            .child(self.render_offline_translate_section(&voice_ui, cx))
    }

    fn render_speech_output_section(
        &self,
        snap: &VoiceDomainSnapshot,
        sess: &crate::state::AppSession,
        online_ok: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pack_ready = snap.pack_installed;
        let cap = &snap.speech_output_capability;
        let (pack_badge, pack_tone, pack_detail, bar_pct) = match &snap.pack_state {
            VoicePackState::NotInstalled => (
                "Not installed".to_owned(),
                NoticeTone::Neutral,
                format!(
                    "{} · {} pinned SHA-256 files ({}) · Voice {SUPERTONIC_VOICE_NAME}",
                    cap.engine_label,
                    snap.pack_file_count,
                    format_bytes(snap.pack_total_bytes),
                ),
                None,
            ),
            VoicePackState::Downloading {
                downloaded_bytes,
                total_bytes,
                current_file,
            } => {
                let (pct, bytes) = download_progress(*downloaded_bytes, *total_bytes);
                let cur = current_file
                    .as_deref()
                    .map(|f| format!(" · {}", middle_truncate(f, 34)))
                    .unwrap_or_default();
                (
                    format!("Downloading {pct}%"),
                    NoticeTone::InfoBlue,
                    format!("{bytes} downloaded{cur}"),
                    Some(pct),
                )
            }
            VoicePackState::Paused {
                downloaded_bytes,
                total_bytes,
            } => {
                let (pct, bytes) = download_progress(*downloaded_bytes, *total_bytes);
                (
                    format!("Paused ({pct}%)"),
                    NoticeTone::SecurityOrange,
                    format!("{bytes} saved on disk — resume anytime when online."),
                    Some(pct),
                )
            }
            VoicePackState::Ready { loaded } => (
                pick(*loaded, "Ready · Loaded", "Installed · Files present").to_owned(),
                if *loaded {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::Neutral
                },
                format!(
                    "{} · {} ({}s idle unload; works 100% offline)",
                    cap.engine_label,
                    pick(
                        *loaded,
                        "Resident in Memory Governor",
                        "Cloak will check the files before playback"
                    ),
                    snap.idle_unload_secs,
                ),
                None,
            ),
            VoicePackState::Failed { reason } => (
                "Voice pack error".to_owned(),
                NoticeTone::ErrorRed,
                end_truncate(reason, 120),
                None,
            ),
        };

        let sample_active = playback_turn(snap) == Some(SAMPLE_TURN_ID);
        let audio_backend_label = cap
            .audio_backend
            .as_deref()
            .unwrap_or("No local audio player found");
        let runtime_status = if cap.synthesis_runtime_ready {
            pick(
                cap.audio_backend.is_some(),
                "Built-in ONNX Runtime ready (in-process · offline)",
                "Built-in ONNX Runtime ready; no local audio player detected",
            )
        } else {
            "Offline synthesis runtime unavailable"
        };

        let controls =
            self.render_pack_controls(snap, pack_badge, pack_tone, online_ok, sample_active, cx);

        let playback_notice = match &snap.playback_state {
            PlaybackState::Idle => None,
            PlaybackState::Synthesizing { turn_id } => Some((
                NoticeTone::InfoBlue,
                format!("Synthesizing offline audio ({turn_id})..."),
                false,
            )),
            PlaybackState::Playing { turn_id } => Some((
                NoticeTone::LiveGreen,
                format!("Playing offline Supertonic 3 audio ({turn_id})."),
                false,
            )),
            PlaybackState::Error { reason } => {
                Some((NoticeTone::SecurityOrange, reason.clone(), true))
            }
        };

        action_group(
            "voice-tts-group",
            "1. Speech Output · Supertonic 3 Offline TTS",
            Some(
                "Cloak checks all 7 files with SHA-256 before playback. Installed packs work offline."
                    .into(),
            ),
            [
                row_sub("Supertonic 3 Voice Pack", pack_detail, controls, cx),
                kv_sub(
                    "Audio Backend & Synthesis Runtime",
                    format!(
                        "Revision {} · Audio output: {audio_backend_label}",
                        &SUPERTONIC_REVISION[..10]
                    ),
                    runtime_status,
                    cx,
                ),
            ],
            cx,
        )
        .id("voice-section-tts")
        .when_some(bar_pct, |el, pct| {
            el.child(progress_bar_toned(pct, pack_tone, cx))
        })
        .when(pack_ready && !snap.synthesis_available, |el| {
            let msg = cap.unavailable_reason.clone().unwrap_or_else(|| {
                "Offline synthesis playback is not ready on this host yet.".to_owned()
            });
            el.child(banner(
                NoticeTone::Neutral,
                "Local Audio Output Unavailable",
                msg,
                cx,
            ))
        })
        .when_some(playback_notice, |el, (tone, msg, dismissible)| {
            el.child(dismissible_notice_row(
                tone,
                "Speech Output Status",
                msg,
                dismissible.then_some("voice-playback-err-dismiss"),
                DesktopService::voice_dismiss_playback_error,
                cx,
            ))
        })
        .when(!online_ok && !pack_ready, |el| {
            el.child(render_inline_mode_switch_bar(
                "voice-supertonic-mode-switch",
                "Supertonic 3 voice pack download",
                sess.security_profile,
                sess.offline_session_enforced,
                cx,
            ))
        })
    }

    fn render_pack_controls(
        &self,
        snap: &VoiceDomainSnapshot,
        pack_badge: String,
        pack_tone: NoticeTone,
        online_ok: bool,
        sample_active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = row_wrap()
            .flex_shrink_0()
            .child(status_pill(pack_badge, pack_tone, cx));
        let download = |id: &'static str, label: &'static str, notice: Option<&'static str>| {
            btn(
                id,
                label,
                Btn::Primary,
                !online_ok,
                cx.listener(move |this, _, _, cx| {
                    if !this.require_local_downloads_allowed(cx) {
                        return;
                    }
                    let msg = match this.service.voice_start_supertonic_download() {
                        Ok(_) => notice.map(str::to_owned),
                        Err(err) => Some(err),
                    };
                    if let Some(msg) = msg {
                        this.set_local_status_notice(msg, cx);
                    }
                }),
            )
        };
        let pack_action = |id: &'static str,
                           label: &'static str,
                           style,
                           action: fn(&DesktopService) -> VoiceDomainSnapshot,
                           notice: &'static str| {
            act_btn(
                id,
                label,
                style,
                cx.listener(move |this, _, _, cx| {
                    let message = match action(&this.service).pack_state {
                        VoicePackState::Failed { reason } => reason,
                        _ => notice.into(),
                    };
                    this.set_local_status_notice(message, cx);
                }),
            )
        };
        let cancel = |style| {
            pack_action(
                "voice-supertonic-cancel",
                "Cancel",
                style,
                DesktopService::voice_cancel_supertonic_download,
                "Cancelled the Supertonic 3 download.",
            )
        };
        match &snap.pack_state {
            VoicePackState::NotInstalled => base.child(download(
                "voice-supertonic-install",
                "Install Voice Pack",
                Some("Started downloading the Supertonic 3 voice pack."),
            )),
            VoicePackState::Downloading { .. } => base
                .child(pack_action(
                    "voice-supertonic-pause",
                    "Pause",
                    Btn::Ghost,
                    DesktopService::voice_pause_supertonic_download,
                    "Paused Supertonic 3 download; partial files preserved on disk.",
                ))
                .child(cancel(Btn::Danger)),
            VoicePackState::Paused { .. } => base
                .child(download(
                    "voice-supertonic-resume",
                    "Resume",
                    Some("Resumed the Supertonic 3 download."),
                ))
                .child(cancel(Btn::Ghost)),
            VoicePackState::Ready { .. } => base
                .child(btn(
                    "voice-supertonic-sample",
                    if sample_active {
                        "Stop Sample"
                    } else if snap.synthesis_available {
                        "Play Sample"
                    } else {
                        "Audio Backend Missing"
                    },
                    Btn::Primary,
                    !sample_active && !snap.synthesis_available,
                    cx.listener(move |this, _, _, cx| {
                        let notice = if sample_active {
                            let _ = this.service.voice_stop_playback();
                            "Stopped offline Supertonic playback.".into()
                        } else {
                            match this
                                .service
                                .voice_speak_text(SAMPLE_TURN_ID, SAMPLE_READ_ALOUD_TEXT)
                            {
                                Ok(_) => "Synthesizing offline Supertonic 3 sample...".into(),
                                Err(err) => err,
                            }
                        };
                        this.set_local_status_notice(notice, cx);
                    }),
                ))
                .child(act_btn(
                    "voice-supertonic-verify",
                    "Verify SHA-256",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        let notice = pick(
                            this.service.voice_verify_and_update_pack_state(),
                            "All 7 Supertonic 3 files passed SHA-256 verification.",
                            "SHA-256 verification failed: reinstall Supertonic 3.",
                        );
                        this.set_local_status_notice(notice.into(), cx);
                    }),
                ))
                .child(act_btn(
                    "voice-supertonic-remove",
                    "Remove",
                    Btn::Danger,
                    cx.listener(|this, _, _, cx| {
                        let message = match this.service.voice_remove_supertonic_pack().pack_state {
                            VoicePackState::NotInstalled => "Removed the Supertonic 3 voice pack.".into(),
                            VoicePackState::Failed { reason } => reason,
                            _ => "Could not confirm voice pack removal. Check the files and try again.".into(),
                        };
                        this.set_local_status_notice(message, cx);
                    }),
                )),
            VoicePackState::Failed { .. } => base
                .child(download("voice-supertonic-retry", "Retry Install", None))
                .child(act_btn(
                    "voice-supertonic-clear-failed",
                    "Clear Partial",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        let _ = this.service.voice_cancel_supertonic_download();
                        cx.notify();
                    }),
                )),
        }
        .into_any_element()
    }

    fn note_dictation_button(
        snap: &VoiceDomainSnapshot,
        st: &VoiceUiState,
        in_composer: bool,
        cx: &Context<Self>,
    ) -> Button {
        let owned = st.owns_dictation(snap);
        let stop = owned
            || (!in_composer && matches!(snap.dictation_state, DictationState::Listening { .. }));
        let linux = snap.dictation_capability.os == "linux";
        let id = if in_composer {
            "voice-note-dictate-btn"
        } else {
            pick(stop, "voice-dictation-stop", "voice-dictation-test")
        };
        let label = if stop {
            pick(in_composer, "Stop Dictating", "Stop")
        } else if snap.live_mic_available {
            "Dictate Note"
        } else if in_composer {
            pick(linux, "Dictate (Linux N/A)", "Dictate (Runtime N/A)")
        } else {
            pick(linux, "Unavailable on Linux", "Runtime not bundled")
        };
        let transcript = st.note_transcript_input.clone();
        btn(
            id,
            label,
            active_button_style(stop),
            !stop && !snap.live_mic_available,
            cx.listener(move |this, _, window, cx| {
                if stop {
                    let draft = this.service.voice_stop_dictation();
                    if owned && let Some(input) = &transcript {
                        input.update(cx, |i, cx| i.set_value(draft.clone(), window, cx));
                    }
                    voice_ui_entity(&this.window_id, cx).update(cx, |st, _| {
                        if owned {
                            st.last_synced_note_draft = draft;
                        }
                        st.note_dictation_gen = None;
                    });
                    let notice = pick(
                        in_composer,
                        "Stopped note dictation; transcript preserved.",
                        "On-device dictation stopped.",
                    );
                    return this.set_local_status_notice(notice.into(), cx);
                }
                let prefix = read_input_raw(&transcript, cx);
                match this.service.voice_start_dictation(&prefix) {
                    Ok(DictationState::Listening {
                        generation,
                        composed_draft,
                        ..
                    }) => {
                        voice_ui_entity(&this.window_id, cx).update(cx, |st, _| {
                            st.note_dictation_gen = Some(generation);
                            st.last_synced_note_draft = composed_draft;
                            st.pending_source = VoiceNoteSource::LiveMic;
                        });
                        let notice = pick(
                            in_composer,
                            "Listening on device for encrypted Voice Note...",
                            "Listening on device — streaming into Voice Note transcript.",
                        );
                        this.set_local_status_notice(notice.into(), cx);
                    }
                    Ok(_) => {}
                    Err(err) => this.set_local_status_notice(err, cx),
                }
            }),
        )
    }

    fn render_dictation_section(
        &self,
        snap: &VoiceDomainSnapshot,
        st: &VoiceUiState,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let cap = &snap.dictation_capability;
        let listening = matches!(snap.dictation_state, DictationState::Listening { .. });
        let is_note_owned = st.owns_dictation(snap);
        let (live_preview, dictation_err) = match &snap.dictation_state {
            DictationState::Listening {
                live_transcript, ..
            } if !live_transcript.is_empty() => (Some(live_transcript), None),
            DictationState::Error { reason } => (None, Some(reason.clone())),
            _ => (None, None),
        };
        let (pill_label, pill_tone) = if listening {
            ("Listening on device", NoticeTone::InfoBlue)
        } else if snap.live_mic_available {
            ("Ready on this device", NoticeTone::LiveGreen)
        } else if cap.os == "linux" {
            ("Unavailable on Linux", NoticeTone::SecurityOrange)
        } else {
            ("Runtime not bundled", NoticeTone::Neutral)
        };
        let tr_for_cancel = st.note_transcript_input.clone();
        let controls = row_wrap()
            .flex_shrink_0()
            .child(status_pill(pill_label, pill_tone, cx))
            .child(Self::note_dictation_button(snap, st, false, cx))
            .when(listening, |row| {
                row.child(act_btn(
                    "voice-dictation-cancel",
                    "Cancel",
                    Btn::Ghost,
                    cx.listener(move |this, _, window, cx| {
                        let restored = this.service.voice_cancel_dictation();
                        if is_note_owned && let Some(tr) = &tr_for_cancel {
                            tr.update(cx, |i, cx| i.set_value(restored, window, cx));
                        }
                        voice_ui_entity(&this.window_id, cx).update(cx, |st, _| {
                            st.note_dictation_gen = None;
                            st.last_synced_note_draft.clear();
                        });
                        this.set_local_status_notice(
                            "Dictation cancelled; draft prefix restored.".into(),
                            cx,
                        );
                    }),
                ))
            });

        action_group(
            "voice-dictation-group",
            "2. On-Device Dictation · Chat Composer & Voice Notes",
            Some(
                "Captures your active draft before listening so dictated text appends \
                     cleanly and never clobbers existing text."
                    .into(),
            ),
            [row_sub(
                cap.engine_name.clone(),
                cap.detail.clone(),
                controls,
                cx,
            )],
            cx,
        )
        .id("voice-section-dictation")
        .when_some(live_preview, |el, preview| {
            el.child(banner(
                NoticeTone::InfoBlue,
                "Live On-Device Transcript",
                end_truncate(preview, 180),
                cx,
            ))
        })
        .when(cap.os == "linux" && dictation_err.is_none(), |el| {
            let reason = cap
                .unavailable_reason
                .clone()
                .unwrap_or_else(|| "On-device dictation is not yet available on Linux.".to_owned());
            el.child(banner(
                NoticeTone::SecurityOrange,
                "Linux On-Device Dictation Status",
                reason,
                cx,
            ))
        })
        .when_some(dictation_err, |el, err| {
            el.child(dismissible_notice_row(
                NoticeTone::SecurityOrange,
                "On-Device Dictation Notice",
                err,
                Some("voice-dictation-err-dismiss"),
                DesktopService::voice_dismiss_dictation_error,
                cx,
            ))
        })
    }

    fn render_voice_notes_section(
        &self,
        snap: &VoiceDomainSnapshot,
        voice_ui: &Entity<VoiceUiState>,
        break_mode: BreakUiMode,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let st = voice_ui.read(cx);
        let query = read_input_trimmed(&st.note_search_input, cx).to_ascii_lowercase();
        let filtered: Vec<VoiceNote> = notes_for_break_mode(&st.notes, break_mode)
            .into_iter()
            .filter(|n| {
                query.is_empty()
                    || n.title.to_ascii_lowercase().contains(&query)
                    || n.transcript.to_ascii_lowercase().contains(&query)
                    || n.local_summary
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&query))
            })
            .collect();
        let selected_note = st.selected_note.clone();
        let selected_id = selected_note.as_ref().map(|n| n.id);
        let summarizing_id = st.summarizing_note_id;
        let notes_scroll = st.notes_scroll.clone();
        let active_playback_turn = playback_turn(snap).map(str::to_owned);
        let synthesis_ready = snap.synthesis_available;
        let preview = break_mode != BreakUiMode::Normal;
        col()
            .id("voice-section-notes")
            .child(section_sub(
                format!(
                    "3. Encrypted Voice Notes ({})",
                    human_plural(filtered.len(), "note", "notes")
                ),
                format!(
                    "Encrypted at rest in {} using SecretStore (zero plaintext in SQLite). \
                         Local summaries run strictly on 127.0.0.1.",
                    middle_truncate(&snap.voice_notes_db_path.to_string_lossy(), 54)
                ),
                cx,
            ))
            .when_some(st.notes_error.clone(), |el, err| {
                el.child(banner(
                    NoticeTone::ErrorRed,
                    "Voice Notes Storage Error",
                    err,
                    cx,
                ))
            })
            .child(self.render_voice_note_composer_card(snap, st, break_mode, cx))
            .when_some(st.note_search_input.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("voice-notes-search-input").w_full())
            })
            .child(render_virtual_or_empty(
                filtered,
                (
                    "voice-notes-empty",
                    "No encrypted voice notes saved yet",
                    "Save a dictated memo or imported WAV transcript above. \
                     Notes are encrypted with SecretStore before writing to voice-inbox.sqlite3.",
                    None,
                ),
                "voice-notes-virtual-list",
                (if narrow_320 { 156.0 } else { 86.0 }, 300.0),
                &notes_scroll,
                cx,
                move |_this, note, _ix, _win, cx| {
                    let preview_note = preview.then(|| note.clone());
                    let note_id = note.id;
                    let note_transcript = note.transcript.clone();
                    let is_selected = selected_id == Some(note_id);
                    let is_summarizing = summarizing_id == Some(note_id);
                    let turn_key = format!("voice-note:{note_id}");
                    let is_speaking = active_playback_turn.as_deref() == Some(turn_key.as_str());
                    let summary_tag = pick(note.local_summary.is_some(), " · Summarized locally", "");
                    let meta = format!(
                        "{} · {} · {}{summary_tag}",
                        note.source.label(),
                        format_duration_secs(note.duration_seconds),
                        end_truncate(&note.transcript, if narrow_320 { 42 } else { 88 })
                    );
                    vrow_line(
                        format!("voice-note-row-{note_id}"),
                        end_truncate(&note.title, if narrow_320 { 28 } else { 58 }),
                        meta,
                        row_wrap()
                            .min_w_0()
                            .child(act_btn(
                                format!("voice-note-open-{note_id}"),
                                pick(is_selected, "Reopened", "Open"),
                                active_button_style(is_selected),
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(note) = &preview_note {
                                        return this.select_voice_note(Some(note.clone()), cx);
                                    }
                                    let message = match this.service.voice_reopen_note(note_id) {
                                        Ok(note) => {
                                            let msg = format!(
                                                "Decrypted and reopened '{}' from voice-inbox.sqlite3.",
                                                note.title
                                            );
                                            this.select_voice_note(Some(note), cx);
                                            msg
                                        }
                                        Err(err) => err,
                                    };
                                    this.set_local_status_notice(message, cx);
                                }),
                            ))
                            .child(btn(
                                format!("voice-note-summarize-{note_id}"),
                                pick(is_summarizing, "Summarizing...", "Summarize"),
                                Btn::Ghost,
                                is_summarizing || preview,
                                cx.listener(move |this, _, _, cx| {
                                    this.trigger_local_voice_note_summary(note_id, cx);
                                }),
                            ))
                            .child(btn(
                                format!("voice-note-speak-{note_id}"),
                                pick(is_speaking, "Stop", "Read Aloud"),
                                active_button_style(is_speaking),
                                !synthesis_ready && !is_speaking,
                                cx.listener(move |this, _, _, cx| {
                                    if let Err(err) =
                                        this.service.voice_toggle_speak(&turn_key, &note_transcript)
                                    {
                                        this.set_local_status_notice(err, cx);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(btn(
                                format!("voice-note-delete-{note_id}"),
                                "Delete",
                                Btn::Danger,
                                preview,
                                cx.listener(move |this, _, _, cx| {
                                    let notice = match this.service.voice_delete_note(note_id) {
                                        Ok(()) => {
                                            this.reload_voice_notes_state(None, cx);
                                            "Permanently deleted voice note from voice-inbox.sqlite3.".into()
                                        }
                                        Err(err) => err,
                                    };
                                    this.set_local_status_notice(notice, cx);
                                }),
                            )),
                        cx,
                    )
                },
            ))
            .when_some(selected_note, |el, note| {
                el.child(self.render_selected_voice_note_card(note, summarizing_id, break_mode, cx))
            })
    }

    fn render_voice_note_composer_card(
        &self,
        snap: &VoiceDomainSnapshot,
        st: &VoiceUiState,
        break_mode: BreakUiMode,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let locked = self.session.read(cx).locked;
        let wav_importing = st.wav_start.is_some();
        let title_inp = st.note_title_input.clone();
        let transcript_inp = st.note_transcript_input.clone();
        card_box("voice-note-create-card", cx)
            .child(
                wrap_bar()
                    .justify_between()
                    .child(
                        section_heading_xs("New Encrypted Voice Note")
                            .text_color(cx.theme().foreground),
                    )
                    .child(status_pill(
                        "SecretStore · regents-cloak/voice/v1",
                        NoticeTone::LiveGreen,
                        cx,
                    )),
            )
            .when_some(title_inp.as_ref(), |c, inp| {
                c.child(Input::new(inp).id("voice-note-title-input").w_full())
            })
            .when_some(transcript_inp.as_ref(), |c, inp| {
                c.child(Input::new(inp).id("voice-note-transcript-input").w_full())
            })
            .when_some(st.wav_review.as_ref(), |c, text| {
                c.child(
                    wrap_bar()
                        .justify_between()
                        .child(section_heading_xs("Imported transcript · note unchanged"))
                        .child(act_btn(
                            "voice-note-dismiss-wav",
                            "Dismiss",
                            Btn::Ghost,
                            cx.listener(|this, _, _, cx| {
                                voice_ui_entity(&this.window_id, cx)
                                    .update(cx, |st, _| st.wav_review = None);
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    div()
                        .id("voice-note-wav-review")
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .child(selectable_text(
                            "voice-note-imported-text",
                            text.clone(),
                            cx,
                        )),
                )
            })
            .when_some(st.note_wav_path_input.as_ref(), |c, inp| {
                let wav_inp_click = inp.clone();
                let wav_inp_browse = inp.clone();
                let wav_disabled = wav_importing || locked || break_mode != BreakUiMode::Normal;
                c.child(
                    wrap_bar()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.))
                                .child(Input::new(inp).id("voice-note-wav-path-input").w_full()),
                        )
                        .child(btn(
                            "voice-note-browse-wav-btn",
                            "Browse…",
                            Btn::Ghost,
                            wav_disabled,
                            cx.listener(move |this, _, window, cx| {
                                if this.voice_note_action_blocked(cx) {
                                    return;
                                }
                                let input = wav_inp_browse.clone();
                                let generation = this.session.read(cx).service_generation;
                                Self::prompt_local_path(
                                    "Choose a PCM WAV recording",
                                    false,
                                    window,
                                    cx,
                                    move |this, path, window, cx| {
                                        if this.voice_job_generation(cx) == Some(generation) {
                                            let display = path.to_string_lossy().into_owned();
                                            input.update(cx, |st, cx| {
                                                st.set_value(display, window, cx);
                                            });
                                        }
                                        cx.notify();
                                    },
                                );
                            }),
                        ))
                        .child(btn(
                            "voice-note-import-wav-btn",
                            if wav_importing {
                                "Transcribing WAV..."
                            } else if snap.local_wav_import_available {
                                "Import Local WAV"
                            } else if snap.dictation_capability.os == "linux" {
                                "WAV Import (Linux N/A)"
                            } else {
                                "WAV Import (Runtime N/A)"
                            },
                            Btn::Ghost,
                            wav_disabled || !snap.local_wav_import_available,
                            cx.listener(move |this, _, window, cx| {
                                if this.voice_note_action_blocked(cx) {
                                    return;
                                }
                                let raw_path = wav_inp_click.read(cx).value().trim().to_owned();
                                if raw_path.is_empty() {
                                    return this.set_local_status_notice(
                                        "Choose or enter a local PCM WAV file path to import."
                                            .into(),
                                        cx,
                                    );
                                }
                                this.trigger_local_wav_import(PathBuf::from(raw_path), window, cx);
                            }),
                        )),
                )
            })
            .child(
                wrap_bar()
                    .child(act_btn(
                        "voice-note-save-btn",
                        "Save Encrypted Note",
                        Btn::Primary,
                        cx.listener(move |this, _, window, cx| {
                            this.save_voice_note(&title_inp, &transcript_inp, window, cx)
                        }),
                    ))
                    .child(Self::note_dictation_button(snap, st, true, cx))
                    .child(act_btn(
                        "voice-note-reload-btn",
                        "Reload from Disk",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.reload_voice_notes_state(None, cx);
                            this.set_local_status_notice(
                                "Reloaded encrypted voice notes from voice-inbox.sqlite3.".into(),
                                cx,
                            );
                        }),
                    )),
            )
    }

    fn save_voice_note(
        &mut self,
        title_input: &Option<Entity<InputState>>,
        transcript_input: &Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.voice_note_action_blocked(cx) {
            return;
        }
        let mut title = read_input_trimmed(title_input, cx);
        let transcript = read_input_raw(transcript_input, cx);
        if title.is_empty() {
            let now = chrono::Utc::now();
            title = format!("Voice Note · {}", now.format("%Y-%m-%d %H:%M"));
        }
        let ent = voice_ui_entity(&self.window_id, cx);
        let st = ent.read(cx);
        let saved = match self.service.voice_save_note(
            None,
            title,
            st.pending_duration_secs,
            st.pending_source,
            transcript,
        ) {
            Ok(note) => note,
            Err(err) => return self.set_local_status_notice(err, cx),
        };
        let _ = self.service.voice_stop_dictation();
        for input in [title_input, transcript_input].into_iter().flatten() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        ent.update(cx, |st, _| {
            st.pending_source = VoiceNoteSource::LiveMic;
            st.pending_duration_secs = 0.0;
            st.note_dictation_gen = None;
            st.last_synced_note_draft.clear();
            st.wav_import_gen = st.wav_import_gen.saturating_add(1);
            st.wav_start = None;
            st.wav_review = None;
        });
        self.reload_voice_notes_state(Some(saved.id), cx);
        let notice = format!(
            "Encrypted and saved '{}' to voice-inbox.sqlite3.",
            saved.title
        );
        self.set_local_status_notice(notice, cx);
    }

    fn render_selected_voice_note_card(
        &self,
        note: VoiceNote,
        summarizing_id: Option<Uuid>,
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let note_id = note.id;
        let note_for_chat = format!(
            "Here is my offline voice note (\"{}\"):\n\n{}",
            note.title, note.transcript
        );
        let is_sum = summarizing_id == Some(note_id);
        card_box("voice-note-detail-card", cx)
            .child(
                wrap_bar()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                section_heading_sm(note.title)
                                    .text_color(cx.theme().foreground)
                                    .text_ellipsis()
                                    .overflow_hidden(),
                            )
                            .child(quiet_value(
                                format!(
                                    "{} · {} · Unlocked via SecretStore (regents-cloak/voice/v1/{})",
                                    note.source.label(),
                                    note.created,
                                    end_truncate(&note.id.to_string(), 12)
                                ),
                                cx,
                            )),
                    )
                    .child(
                        row_wrap()
                            .child(btn(
                                "voice-note-detail-summarize",
                                pick(is_sum, "Summarizing...", "Summarize (127.0.0.1)"),
                                Btn::Primary,
                                is_sum || break_mode != BreakUiMode::Normal,
                                cx.listener(move |this, _, _, cx| {
                                    this.trigger_local_voice_note_summary(note_id, cx);
                                }),
                            ))
                            .child(act_btn(
                                "voice-note-detail-open-chat",
                                "Open in Chat",
                                Btn::Ghost,
                                cx.listener(move |this, _, window, cx| {
                                    if this.voice_note_action_blocked(cx) {
                                        return;
                                    }
                                    this.set_chat_draft(note_for_chat.clone(), window, cx);
                                    this.select_sphere(CloakSphere::Chat, window, cx);
                                }),
                            ))
                            .child(act_btn(
                                "voice-note-detail-close",
                                "Close",
                                Btn::Ghost,
                                cx.listener(|this, _, _, cx| {
                                    this.select_voice_note(None, cx);
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .when_some(note.local_summary, |card, summary| {
                let model_lbl = note
                    .model_used
                    .as_deref()
                    .map(|m| format!("Local Summary · {m} (127.0.0.1)"))
                    .unwrap_or_else(|| "Local Summary (127.0.0.1)".to_owned());
                card.child(banner(NoticeTone::LiveGreen, model_lbl, summary, cx))
                    .when(!note.action_items.is_empty(), |c| {
                        let items = note.action_items.iter().map(|item| quiet_value(format!("• {item}"), cx));
                        c.child(col().children(items))
                    })
            })
            .child(
                inset_text_box(note.transcript, false, cx)
                    .min_w_0()
                    .p_2p5()
                    .rounded(px(8.)),
            )
    }

    pub(crate) fn on_voice_ui_session_locked(&self, cx: &mut App) {
        let Some(ent) = existing_voice_ui(&self.window_id, cx) else {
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

    fn voice_job_generation(&self, cx: &App) -> Option<u64> {
        let session = self.session.read(cx);
        (!session.locked && !self.is_any_break_ui_active(cx)).then_some(session.service_generation)
    }

    fn trigger_local_wav_import(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_sgen) = self.voice_job_generation(cx) else {
            return;
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Imported Voice Note")
            .to_owned();
        let ent = voice_ui_entity(&self.window_id, cx);
        let wav_gen = ent.update(cx, |st, cx| {
            st.wav_import_gen = st.wav_import_gen.saturating_add(1);
            st.wav_start = Some((
                st.note_edit_revision,
                read_input_raw(&st.note_transcript_input, cx),
            ));
            st.wav_review = None;
            cx.notify();
            st.wav_import_gen
        });
        let rx = self.service.voice_spawn_transcribe_local_wav(path);
        let win_handle = window.window_handle();
        cx.spawn(async move |weak_self, cx| {
            let recv_res = rx.recv().await;
            let _ = cx.update_window(win_handle, |_, w, cx| {
                let _ = weak_self.update(cx, |this, cx| {
                    let ent = voice_ui_entity(&this.window_id, cx);
                    if ent.read(cx).wav_import_gen != wav_gen {
                        return;
                    }
                    let start = ent.update(cx, |st, _| st.wav_start.take());
                    if this.voice_job_generation(cx) != Some(expected_sgen) {
                        cx.notify();
                        return;
                    }
                    match recv_res.unwrap_or_else(|_| {
                        Err("Local WAV transcription ended unexpectedly.".into())
                    }) {
                        Ok(done) => {
                            let st = ent.read(cx);
                            let title_inp = st.note_title_input.clone();
                            let transcript_inp = st.note_transcript_input.clone();
                            // Dictation can update the field without emitting a typing event.
                            let edited = start.is_none_or(|(revision, text)| {
                                st.note_edit_revision != revision
                                    || read_input_raw(&transcript_inp, cx) != text
                            });
                            if edited
                                || st.note_dictation_gen.is_some()
                                || [&title_inp, &transcript_inp]
                                    .into_iter()
                                    .flatten()
                                    .any(|input| input.read(cx).is_composing())
                            {
                                ent.update(cx, |st, _| st.wav_review = Some(done.transcript));
                                cx.notify();
                                return;
                            }
                            if let Some(ti) = &title_inp
                                && ti.read(cx).value().trim().is_empty()
                            {
                                ti.update(cx, |i, cx| i.set_value(stem, w, cx));
                            }
                            if let Some(tri) = &transcript_inp {
                                tri.update(cx, |i, cx| i.set_value(done.transcript, w, cx));
                            }
                            ent.update(cx, |st, _| {
                                st.pending_source = VoiceNoteSource::ImportedAudio;
                                st.pending_duration_secs = done.duration_seconds;
                            });
                            this.set_local_status_notice(
                                "Transcribed local WAV on this device. Click Save Encrypted \
                                 Note to store it."
                                    .into(),
                                cx,
                            );
                        }
                        Err(err) => this.set_local_status_notice(err, cx),
                    }
                });
            });
        })
        .detach();
    }

    fn trigger_local_voice_note_summary(&mut self, note_id: Uuid, cx: &mut Context<Self>) {
        let Some(expected_sgen) = self.voice_job_generation(cx) else {
            return;
        };
        let ent = voice_ui_entity(&self.window_id, cx);
        let sum_gen = ent.update(cx, |st, cx| {
            st.summary_gen = st.summary_gen.saturating_add(1);
            st.summarizing_note_id = Some(note_id);
            cx.notify();
            st.summary_gen
        });
        cx.notify();

        let rx = self
            .service
            .voice_spawn_summarize_note_loopback(note_id, None, None);
        cx.spawn(async move |weak_self, cx| {
            let recv_res = rx.recv().await;
            let _ = weak_self.update(cx, |this, cx| {
                let ent = voice_ui_entity(&this.window_id, cx);
                if ent.read(cx).summary_gen != sum_gen {
                    return;
                }
                ent.update(cx, |st, _| st.summarizing_note_id = None);
                if this.voice_job_generation(cx) != Some(expected_sgen) {
                    cx.notify();
                    return;
                }
                match recv_res
                    .unwrap_or_else(|_| Err("Local voice note summary ended unexpectedly.".into()))
                {
                    Ok(updated) => {
                        let model = updated.model_used.as_deref().unwrap_or("local model");
                        this.reload_voice_notes_state(Some(updated.id), cx);
                        this.set_local_status_notice(
                            format!(
                                "Summarized voice note locally via {model} \
                                 (127.0.0.1 · 0 bytes out)."
                            ),
                            cx,
                        );
                    }
                    Err(err) => this.set_local_status_notice(err, cx),
                }
            });
        })
        .detach();
    }

    fn render_offline_translate_section(
        &self,
        voice: &Entity<VoiceUiState>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let pair = ui.voice_translate_pair;
        let input = voice.read(cx).translate_input.clone();
        let original = read_input_raw(&input, cx);
        let issue = self.service.translation_issue(pair, &original);
        let busy = ui.translating;
        let disabled = issue.is_some() || busy || self.voice_note_action_blocked(cx);
        let result = issue.or_else(|| ui.translation.clone().filter(|_| !busy));
        let run = btn(
            "translate-run",
            pick(busy, "Translating…", "Translate"),
            Btn::Primary,
            disabled,
            cx.listener(move |this, _, _, cx| {
                let task = this
                    .service
                    .translate_workspace_text(original.clone(), pair);
                this.spawn_model_job(
                    |s| &mut s.translation_gen,
                    |s| s.translating = true,
                    move |svc| svc.runtime_bridge().block_on(task),
                    |s, reply| {
                        s.translating = false;
                        s.translation = Some(reply.unwrap_or_else(|err| err));
                    },
                    cx,
                );
                cx.notify();
            }),
        );
        let pairs = [
            (("English", "Spanish"), "English → Spanish"),
            (("English", "Japanese"), "English → Japanese"),
            (("German", "English"), "German → English"),
        ];
        card_box("voice-section-translate", cx)
            .child(section_heading_sm("4. Offline Translate"))
            .child(self.local_choice_row(
                "Language pair",
                "Uses the local model running in Cloak.",
                ("translate-pair", &pairs, pair),
                |s, pair| {
                    s.voice_translate_pair = pair;
                    s.reset_translation();
                },
                cx,
            ))
            .child(cloak_ui_kit::input_bar(
                "translate-input",
                input.as_ref(),
                run,
            ))
            .when_some(result, |el, text| {
                el.child(selectable_text("translation", text.clone(), cx).test_text(text))
            })
    }
}
