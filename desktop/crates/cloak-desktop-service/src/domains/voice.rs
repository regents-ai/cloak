//! 3-OS Local Voice service domain:
//! - Capability A: Speech Output (Supertonic 3 offline TTS, 7-file SHA-256 pins, `MemoryGovernor`
//!   admission, 60-second idle unload, policy-downgrade download teardown, per-OS audio playback).
//! - Capability B: On-Device Dictation (honest per-OS availability, `initial_prefix` preservation,
//!   live-edit sync, generation-token fencing, zero cloud speech).
//! - Capability C: Encrypted Voice Notes (`voice-inbox.sqlite3` encrypted at rest with
//!   `SecretStore` + `"regents-cloak/voice/v1/{id}"`, strict `127.0.0.1` loopback summarization).

use chrono::Utc;
use cloak_core::memory_governor::{AuxiliaryRuntimeKind, LeasePriority};
use cloak_core::models::{
    DEFAULT_HUGGINGFACE_BASE_URL, ModelError, ModelFileSpec, PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
    download_files_with_cancel, local_weight_search_roots, partial_downloaded_bytes,
};
use cloak_core::security_profile::{DoorRoute, check_provisioning_allowed};
use cloak_core::sidecar_integrity::locate_installed_sidecar;
use cloak_core::state::CloakConfig;
use cloak_core::storage::{
    PathKeyedCache, ProcessJobObject, SecretStore, make_owner_only_dir,
    open_regular_file_no_follow, reject_symlink_path, set_owner_only_file_permissions,
    spawn_managed_child,
};
use cloak_core::{DEFAULT_AUXILIARY_IDLE_TIMEOUT, sha256_file_hex};
use cloak_door::{
    LoopbackUpstreamAdapter, StreamEvent, UpstreamAdapter, canonicalize_loopback_to_numeric,
    discover_loopback_servers, is_loopback_url,
};
use ort::{session::Session, value::Tensor};
use rand::Rng;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::service::{DesktopService, ServiceInner, wire_to_profile};

pub const SUPERTONIC_REPO: &str = "Supertone/supertonic-3";
pub const SUPERTONIC_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";
pub const SUPERTONIC_MODEL_ID: &str = "supertonic-3";
pub const SUPERTONIC_VOICE_NAME: &str = "F1";
pub const SUPERTONIC_DEFAULT_STEPS: usize = 8;
pub const SUPERTONIC_READ_ALOUD_SPEED: f32 = 1.5;
pub const SUPERTONIC_SILENCE_SECONDS: f32 = 0.05;
pub const SUPERTONIC_MAX_CHUNK_LATIN: usize = 70;
pub const SUPERTONIC_IDLE_UNLOAD_TIMEOUT: Duration = DEFAULT_AUXILIARY_IDLE_TIMEOUT;
pub const SUPERTONIC_ESTIMATED_BYTES: u64 = 260 << 20;
pub const SUPERTONIC_TOTAL_BYTES: u64 = 398_653_248;

const VOICE_NOTES_DB_FILE: &str = "voice-inbox.sqlite3";
const MAX_WAV_IMPORT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TRANSCRIPT_BYTES: usize = 128_000;
const MAX_TITLE_CHARS: usize = 256;
const WAV_TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(240);
const SYNTH_TIMEOUT: Duration = Duration::from_secs(120);
const DICTATION_STOP_GRACE: Duration = Duration::from_millis(350);
const MAX_CHUNK_DURATION_SECS: f32 = 60.0;

const NO_LOCAL_MODEL_MSG: &str =
    "Download or start a local model on 127.0.0.1 to summarize offline.";
const NOTES_UNREADABLE_MSG: &str =
    "Cloak could not read your voice notes. Restart Cloak, then try again.";
const NOTE_UNSAVED_MSG: &str = "Cloak could not save this voice note. Try again.";
const SUMMARY_UNSAVED_MSG: &str = "Cloak could not save the summary. Try again.";
const SUMMARY_CANCELLED: &str = "Voice note summary cancelled.";
const TAMPERED_PACK_MSG: &str = "The downloaded Supertonic 3 files changed or failed SHA-256 \
    verification. Download Supertonic 3 again in Local -> Voice.";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const WINDOWS_TRANSCRIBE_PS1: &str = concat!(
    "$ErrorActionPreference = 'Stop'\n",
    "try {\n",
    "  Add-Type -AssemblyName System.Speech\n",
    "  [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\n",
    "  $audio = New-Object System.IO.MemoryStream\n",
    "  [Console]::OpenStandardInput().CopyTo($audio)\n",
    "  $audio.Position = 0\n",
    "  $english = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |\n",
    "    Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1\n",
    "  if (-not $english) { exit 2 }\n",
    "  $engine = New-Object System.Speech.Recognition.SpeechRecognitionEngine($english)\n",
    "  $engine.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))\n",
    "  $engine.SetInputToWaveStream($audio)\n",
    "  Register-ObjectEvent -InputObject $engine -EventName SpeechRecognized -SourceIdentifier 'CloakPhrase' | Out-Null\n",
    "  Register-ObjectEvent -InputObject $engine -EventName RecognizeCompleted -SourceIdentifier 'CloakFinished' | Out-Null\n",
    "  $engine.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)\n",
    "  do {\n",
    "    $event = Wait-Event\n",
    "    Remove-Event -EventIdentifier $event.EventIdentifier\n",
    "    if ($event.SourceIdentifier -eq 'CloakPhrase') {\n",
    "      [Console]::WriteLine($event.SourceEventArgs.Result.Text)\n",
    "    }\n",
    "  } until ($event.SourceIdentifier -eq 'CloakFinished')\n",
    "  if ($event.SourceEventArgs.Error -or $event.SourceEventArgs.Cancelled) { exit 1 }\n",
    "  $engine.Dispose()\n",
    "  $audio.Dispose()\n",
    "} catch { exit 1 }\n"
);

const SUPERTONIC_PINS: [(&str, u64, &str); 7] = [
    (
        "onnx/duration_predictor.onnx",
        3_700_147,
        "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db",
    ),
    (
        "onnx/text_encoder.onnx",
        36_416_150,
        "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff",
    ),
    (
        "onnx/vector_estimator.onnx",
        256_534_781,
        "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c",
    ),
    (
        "onnx/vocoder.onnx",
        101_424_195,
        "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba",
    ),
    (
        "onnx/tts.json",
        8_253,
        "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09",
    ),
    (
        "onnx/unicode_indexer.json",
        277_676,
        "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f",
    ),
    (
        "voice_styles/F1.json",
        292_046,
        "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum VoicePackState {
    NotInstalled,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: u64,
        current_file: Option<String>,
    },
    Paused {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Ready {
        loaded: bool,
    },
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum PlaybackState {
    #[default]
    Idle,
    Synthesizing {
        turn_id: String,
    },
    Playing {
        turn_id: String,
    },
    Error {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechOutputCapability {
    pub os: String,
    pub engine_label: String,
    pub audio_backend: Option<String>,
    pub synthesis_runtime_ready: bool,
    pub unavailable_reason: Option<String>,
}

impl SpeechOutputCapability {
    fn for_os(os: &str) -> Self {
        let engine_label = if explicit_supertonic_override_bin().is_some() {
            "Supertonic 3 (CLOAK_SUPERTONIC_BIN override · offline · 60s idle unload)"
        } else {
            "Supertonic 3 ONNX (in-process · CPU · offline · 60s idle unload)"
        };
        let audio_backend = audio_player(os).map(|(_, name)| name.to_owned());
        let unavailable_reason = audio_backend.is_none().then(|| {
            "No local audio output backend was detected on this host \
             (macOS afplay, Windows SoundPlayer, or Linux paplay/aplay required)."
                .to_owned()
        });
        Self {
            os: os.to_owned(),
            engine_label: engine_label.to_owned(),
            audio_backend,
            synthesis_runtime_ready: true,
            unavailable_reason,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationCapability {
    pub os: String,
    pub os_supported: bool,
    pub live_mic_available: bool,
    pub local_wav_import_available: bool,
    pub engine_name: String,
    pub detail: String,
    pub unavailable_reason: Option<String>,
    pub helper_staged: bool,
}

impl DictationCapability {
    fn for_os_with_data_dir(os: &str, data_dir: Option<&Path>) -> Self {
        let os_supported = matches!(os, "macos" | "windows");
        let live = os_supported && locate_dictation_helper(data_dir).is_some();
        let (engine_name, detail, unavailable) = match os {
            "macos" => (
                "Apple Speech (on-device)",
                if live {
                    "On-device macOS dictation via Apple Speech (`cloak-dictate` · zero cloud audio upload)."
                } else {
                    "On-device macOS Apple Speech helper (`cloak-dictate`) not bundled yet (zero cloud speech)."
                },
                "On-device Apple Speech dictation helper (`cloak-dictate`) is not bundled in \
                 this GPUI build yet. Your active draft stays untouched.",
            ),
            "windows" => (
                "Windows Speech (local helper)",
                if live {
                    "On-device Windows Speech live mic + local WAV transcription (voice-transcribe.ps1 · zero cloud audio upload)."
                } else {
                    "Offline local WAV transcription via Windows Speech (voice-transcribe.ps1) \
                     is ready; live microphone dictation runtime is not bundled yet."
                },
                "Live microphone dictation runtime is not bundled in this GPUI build yet \
                 (offline local WAV import via Windows Speech is available in Local -> Voice).",
            ),
            _ => (
                "Unavailable on Linux",
                "On-device offline speech-to-text is not yet available on Linux (no local offline STT worker is staged).",
                "On-device dictation is not yet available on Linux. Cloak waits for a local \
                 offline STT worker and never uses cloud speech.",
            ),
        };
        Self {
            os: os.to_owned(),
            os_supported,
            live_mic_available: live,
            local_wav_import_available: live || os == "windows",
            engine_name: engine_name.to_owned(),
            detail: detail.to_owned(),
            unavailable_reason: (!live).then(|| unavailable.to_owned()),
            helper_staged: live,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum DictationState {
    #[default]
    Idle,
    Listening {
        initial_prefix: String,
        live_transcript: String,
        composed_draft: String,
        generation: u64,
    },
    Error {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoiceNoteSource {
    LiveMic,
    ImportedAudio,
}

impl VoiceNoteSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::LiveMic => "Live Mic",
            Self::ImportedAudio => "Imported Audio",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceNote {
    pub id: Uuid,
    pub title: String,
    pub created: String,
    pub duration_seconds: f64,
    pub source: VoiceNoteSource,
    pub transcript: String,
    pub local_summary: Option<String>,
    pub action_items: Vec<String>,
    pub model_used: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedWav {
    pub transcript: String,
    pub duration_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDomainSnapshot {
    pub pack_state: VoicePackState,
    pub playback_state: PlaybackState,
    pub pack_installed: bool,
    pub synthesis_available: bool,
    pub live_mic_available: bool,
    pub local_wav_import_available: bool,
    pub speech_output_capability: SpeechOutputCapability,
    pub dictation_capability: DictationCapability,
    pub dictation_state: DictationState,
    pub dictation_last_completed: Option<(u64, String)>,
    pub pack_total_bytes: u64,
    pub pack_file_count: usize,
    pub idle_unload_secs: u64,
    pub voice_notes_db_path: PathBuf,
    pub notes_revision: u64,
}

fn compose_dictated_draft(initial_prefix: &str, transcript: &str) -> String {
    let cleaned = transcript.trim();
    if cleaned.is_empty() {
        initial_prefix.to_owned()
    } else if initial_prefix.is_empty() || initial_prefix.ends_with(char::is_whitespace) {
        format!("{initial_prefix}{cleaned}")
    } else {
        format!("{initial_prefix} {cleaned}")
    }
}

fn spoken_text_from_markdown(markdown: &str) -> String {
    let (mut visible, mut rest) = (String::new(), markdown.trim());
    while let Some((before, hidden)) = rest.split_once("<think>") {
        visible.push_str(before);
        let Some((_, after)) = hidden.split_once("</think>") else {
            rest = "";
            break;
        };
        visible.push(' ');
        rest = after;
    }
    visible.push_str(rest);

    let (mut lines_out, mut in_fence) = (Vec::new(), false);
    for line in visible.lines().map(str::trim) {
        if line.starts_with("```") {
            in_fence = !in_fence;
            if in_fence {
                lines_out.push("Code block omitted.".to_owned());
            }
            continue;
        }
        let is_rule = {
            let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            compact.len() >= 3 && compact.chars().all(|c| matches!(c, '-' | '*' | '_'))
        };
        if in_fence || line.is_empty() || is_rule {
            continue;
        }
        let mut stripped = line;
        loop {
            let hashes = stripped.bytes().take_while(|&b| b == b'#').count();
            let next = if (1..=6).contains(&hashes) {
                stripped[hashes..].strip_prefix(' ')
            } else {
                [">", "- ", "* ", "+ "]
                    .iter()
                    .find_map(|p| stripped.strip_prefix(p))
            };
            let Some(next) = next else { break };
            stripped = next.trim_start();
        }
        let collapsed = clean_inline_markdown(stripped)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !collapsed.is_empty() && collapsed != "." {
            lines_out.push(collapsed);
        }
    }
    let normalized = lines_out.join(". ").replace("..", ".").replace(". .", ".");
    let trimmed = normalized.trim();
    if trimmed == "." {
        String::new()
    } else {
        trimmed.to_owned()
    }
}

fn clean_inline_markdown(line: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(line.len()), line);
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        if ch == '['
            && let Some((label, target)) = after.split_once(']')
            && let Some((_, tail)) = target.strip_prefix('(').and_then(|u| u.split_once(')'))
        {
            out.push_str(label);
            rest = tail;
            continue;
        }
        if matches!(ch, 'h' | 'H')
            && ["http://", "https://"].iter().any(|s| {
                rest.get(..s.len())
                    .is_some_and(|p| p.eq_ignore_ascii_case(s))
            })
        {
            out.push_str("link");
            rest = rest.trim_start_matches(|c: char| !c.is_whitespace());
            continue;
        }
        let skip = match ch {
            '`' | '*' | '~' => true,
            '!' => after.starts_with('['),
            '_' => {
                !line[..line.len() - rest.len()].ends_with(char::is_alphanumeric)
                    || !after.starts_with(char::is_alphanumeric)
            }
            _ => false,
        };
        if !skip {
            out.push(ch);
        }
        rest = after;
    }
    out
}

fn has_wav_header(data: &[u8]) -> bool {
    data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE")
}

fn parse_pcm_wav_duration_secs(data: &[u8]) -> Option<f64> {
    if data.len() < 44 || !has_wav_header(data) {
        return None;
    }
    let (mut pos, mut byte_rate, mut data_bytes) = (12usize, None::<u32>, None::<u32>);
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?);
        let body = pos + 8;
        if id == b"fmt " && body + 12 <= data.len() {
            byte_rate = Some(u32::from_le_bytes(
                data[body + 8..body + 12].try_into().ok()?,
            ));
        } else if id == b"data" {
            data_bytes = Some((data.len().saturating_sub(body)).min(size as usize) as u32);
        }
        let padded = (size as usize).saturating_add((size as usize) & 1);
        pos = body.saturating_add(padded);
        if body.saturating_add(size as usize) > data.len() {
            break;
        }
    }
    let secs = data_bytes? as f64 / byte_rate.filter(|&r| r > 0)? as f64;
    (secs.is_finite() && secs >= 0.0).then_some(secs)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VoiceDownloadStop {
    Pause,
    Cancel,
}

fn lock_unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn abort_task(task: &mut Option<tokio::task::AbortHandle>) {
    if let Some(handle) = task.take() {
        handle.abort();
    }
}

struct PackRuntime {
    state: VoicePackState,
    download_gen: u64,
    pending_stop: Option<VoiceDownloadStop>,
    last_used: Option<Instant>,
    stop_tx: Option<oneshot::Sender<VoiceDownloadStop>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    abort_handle: Option<tokio::task::AbortHandle>,
    idle_task_abort: Option<tokio::task::AbortHandle>,
}

impl PackRuntime {
    fn ready_state(&self) -> VoicePackState {
        VoicePackState::Ready {
            loaded: self.last_used.is_some(),
        }
    }

    fn stop_download(&mut self, stop: VoiceDownloadStop) {
        self.pending_stop = Some(stop);
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(stop);
        }
        if stop == VoiceDownloadStop::Cancel {
            self.download_gen = self.download_gen.saturating_add(1);
            self.cancel_flag = None;
            abort_task(&mut self.abort_handle);
        }
    }

    fn unload(&mut self) {
        self.last_used = None;
        abort_task(&mut self.idle_task_abort);
        if let VoicePackState::Ready { loaded } = &mut self.state {
            *loaded = false;
        }
    }

    fn mark_loaded(&mut self) -> Result<(), String> {
        let VoicePackState::Ready { loaded } = &mut self.state else {
            return Err("Supertonic 3 pack was removed during synthesis.".to_owned());
        };
        *loaded = true;
        self.last_used = Some(Instant::now());
        Ok(())
    }
}

#[derive(Default)]
struct PlaybackRuntime {
    state: PlaybackState,
    playback_gen: u64,
    governor_in_flight: bool,
    synth_cancel: Option<Arc<AtomicBool>>,
    child: Option<Child>,
    child_job: Option<ProcessJobObject>,
    task_abort: Option<tokio::task::AbortHandle>,
    temp_wav: Option<PathBuf>,
}

#[derive(Default)]
struct DictationRuntime {
    state: DictationState,
    dictation_gen: u64,
    stopping: bool,
    original_prefix: String,
    prefix_text: String,
    finalized_text: String,
    last_emitted_draft: String,
    last_completed: Option<(u64, String)>,
    child_stdin: Option<ChildStdin>,
    child: Option<Child>,
    child_job: Option<ProcessJobObject>,
    task_abort: Option<tokio::task::AbortHandle>,
}

impl DictationRuntime {
    fn listening(&self, generation: u64) -> bool {
        self.dictation_gen == generation && matches!(self.state, DictationState::Listening { .. })
    }

    fn reset_prefix(&mut self, draft: &str) {
        self.prefix_text = draft.to_owned();
        self.finalized_text.clear();
        self.publish_draft(String::new(), draft.to_owned());
    }

    fn publish_draft(&mut self, live_transcript: String, composed_draft: String) {
        self.last_emitted_draft = composed_draft.clone();
        self.state = DictationState::Listening {
            initial_prefix: self.original_prefix.clone(),
            live_transcript,
            composed_draft,
            generation: self.dictation_gen,
        };
    }
}

#[derive(Clone)]
struct VoiceSummarySession {
    inner: Arc<Mutex<ServiceInner>>,
    service_generation: u64,
    policy_epoch: u64,
    generation: watch::Receiver<u64>,
}

impl VoiceSummarySession {
    fn check(&self) -> Result<(), String> {
        self.current().map(drop)
    }

    fn current(&self) -> Result<MutexGuard<'_, ServiceInner>, String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked
            || g.meta.service_generation != self.service_generation
            || g.meta.policy_epoch != self.policy_epoch
            || self.generation.has_changed().unwrap_or(true)
        {
            return Err(SUMMARY_CANCELLED.into());
        }
        Ok(g)
    }
}

struct VoiceDomainManager {
    data_dir: PathBuf,
    supertonic_root: PathBuf,
    pack: Mutex<PackRuntime>,
    engine: Mutex<Option<LoadedSupertonicEngine>>,
    playback: Mutex<PlaybackRuntime>,
    dictation: Mutex<DictationRuntime>,
    dictation_stream_done: Arc<(Mutex<u64>, Condvar)>,
    download_gate: Arc<tokio::sync::Mutex<()>>,
    summary_gen: watch::Sender<u64>,
    translation_cancel: watch::Sender<()>,
    notes_revision: AtomicU64,
}

static VOICE_MANAGERS: PathKeyedCache<VoiceDomainManager> = PathKeyedCache::new();

impl VoiceDomainManager {
    fn new(data_dir: PathBuf) -> Self {
        let supertonic_root = data_dir.join("models").join(SUPERTONIC_MODEL_ID);
        let state = scan_disk_state(&supertonic_root, false);
        Self {
            data_dir,
            supertonic_root,
            pack: Mutex::new(PackRuntime {
                state,
                download_gen: 1,
                pending_stop: None,
                last_used: None,
                stop_tx: None,
                cancel_flag: None,
                abort_handle: None,
                idle_task_abort: None,
            }),
            engine: Mutex::new(None),
            playback: Mutex::new(PlaybackRuntime {
                playback_gen: 1,
                ..Default::default()
            }),
            dictation: Mutex::new(DictationRuntime {
                dictation_gen: 1,
                ..Default::default()
            }),
            dictation_stream_done: Arc::new((Mutex::new(0), Condvar::new())),
            download_gate: Arc::new(tokio::sync::Mutex::new(())),
            summary_gen: watch::channel(0).0,
            translation_cancel: watch::channel(()).0,
            notes_revision: AtomicU64::new(1),
        }
    }

    fn cancel_summary(&self) {
        self.summary_gen.send_modify(|g| *g = g.saturating_add(1));
    }

    fn current_playback(&self, generation: u64) -> Option<MutexGuard<'_, PlaybackRuntime>> {
        let pb = lock_unpoison(&self.playback);
        (pb.playback_gen == generation).then_some(pb)
    }

    fn current_dictation(&self, generation: u64) -> Option<MutexGuard<'_, DictationRuntime>> {
        let dc = lock_unpoison(&self.dictation);
        (dc.dictation_gen == generation).then_some(dc)
    }

    fn drop_loaded_engine(&self) {
        *lock_unpoison(&self.engine) = None;
    }

    fn cancel_active_playback_locked(pb: &mut PlaybackRuntime) -> bool {
        pb.playback_gen = pb.playback_gen.saturating_add(1);
        if let Some(flag) = pb.synth_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        abort_task(&mut pb.task_abort);
        terminate_voice_child(pb.child.take(), pb.child_job.take());
        if let Some(wav) = pb.temp_wav.take() {
            let _ = fs::remove_file(wav);
        }
        std::mem::take(&mut pb.governor_in_flight)
    }

    fn cancel_active_dictation_locked(dc: &mut DictationRuntime) {
        dc.dictation_gen = dc.dictation_gen.saturating_add(1);
        dc.stopping = false;
        drop(dc.child_stdin.take());
        abort_task(&mut dc.task_abort);
        terminate_voice_child(dc.child.take(), dc.child_job.take());
    }

    fn mark_dictation_stream_done(&self, finished_gen: u64) {
        let (lock, cvar) = &*self.dictation_stream_done;
        let mut done = lock_unpoison(lock);
        *done = (*done).max(finished_gen);
        cvar.notify_all();
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_owned();
    os.push(suffix);
    os.into()
}

fn remove_pack_dir(root: &Path) -> std::io::Result<()> {
    reject_symlink_path(root)?;
    if root.try_exists()? {
        fs::remove_dir_all(root)?;
    }
    Ok(())
}

fn remove_incomplete_download_files(root: &Path) -> std::io::Result<()> {
    let remove = |path: &Path| {
        if !path.starts_with(root) {
            return Err(std::io::Error::other("Invalid voice pack path."));
        }
        reject_symlink_path(path)?;
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => fs::remove_file(path),
            Ok(_) => Err(std::io::Error::other("Expected a regular voice pack file.")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    };
    let all_present = SUPERTONIC_PINS
        .iter()
        .all(|&(rel, bytes, _)| file_matches_size_no_symlink(root, rel, bytes));
    for (rel, _, _) in SUPERTONIC_PINS {
        let dest = root.join(rel);
        let part = with_suffix(&dest, ".part");
        remove(&part)?;
        remove(&with_suffix(&part, ".json"))?;
        if !all_present {
            remove(&dest)?;
        }
    }
    if !all_present {
        remove_pack_dir(root)?;
    }
    Ok(())
}

fn clean_voice_pack(root: &Path, pack: &PackRuntime, remove_pack: bool) -> VoicePackState {
    let res = if remove_pack {
        remove_pack_dir(root)
    } else {
        remove_incomplete_download_files(root)
    };
    let disk = scan_disk_state(root, pack.last_used.is_some());
    if res.is_err() && (!remove_pack || disk == VoicePackState::NotInstalled) {
        return VoicePackState::Failed {
            reason:
                "Some voice pack files could not be removed. Check file permissions and try again."
                    .into(),
        };
    }
    disk
}

fn file_matches_size_no_symlink(root: &Path, rel: &str, bytes: u64) -> bool {
    let path = root.join(rel);
    reject_symlink_path(&path).is_ok()
        && fs::symlink_metadata(&path)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.len() == bytes)
}

fn scan_disk_state(root: &Path, loaded: bool) -> VoicePackState {
    if !root.exists() {
        return VoicePackState::NotInstalled;
    }
    let (mut downloaded, mut all_present, mut has_any) = (0u64, true, false);
    for (rel, bytes, _) in SUPERTONIC_PINS {
        if file_matches_size_no_symlink(root, rel, bytes) {
            downloaded = downloaded.saturating_add(bytes);
            has_any = true;
            continue;
        }
        all_present = false;
        let part = with_suffix(&root.join(rel), ".part");
        if reject_symlink_path(&part).is_ok()
            && reject_symlink_path(&with_suffix(&part, ".json")).is_ok()
            && part.is_file()
        {
            let got = partial_downloaded_bytes(&part, bytes);
            downloaded = downloaded.saturating_add(got);
            has_any |= got > 0;
        }
    }
    if all_present {
        VoicePackState::Ready { loaded }
    } else if has_any {
        VoicePackState::Paused {
            downloaded_bytes: downloaded.min(SUPERTONIC_TOTAL_BYTES),
            total_bytes: SUPERTONIC_TOTAL_BYTES,
        }
    } else {
        VoicePackState::NotInstalled
    }
}

fn verify_supertonic_pins(root: &Path) -> bool {
    SUPERTONIC_PINS.iter().all(|&(rel, bytes, sha)| {
        file_matches_size_no_symlink(root, rel, bytes)
            && sha256_file_hex(&root.join(rel)).is_ok_and(|hex| hex.eq_ignore_ascii_case(sha))
    })
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(binary))
        .find(|p| p.is_file())
}

fn system_powershell() -> PathBuf {
    std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

fn audio_player(os: &str) -> Option<(PathBuf, &'static str)> {
    match os {
        "macos" => {
            let sys = PathBuf::from("/usr/bin/afplay");
            Some((
                if sys.is_file() {
                    sys
                } else {
                    find_in_path("afplay")?
                },
                "afplay (CoreAudio)",
            ))
        }
        "windows" => Some((system_powershell(), "PowerShell SoundPlayer (WAV)")),
        _ => find_in_path("paplay")
            .map(|b| (b, "paplay (PulseAudio / PipeWire)"))
            .or_else(|| find_in_path("aplay").map(|b| (b, "aplay (ALSA)"))),
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let is_reg = !meta.file_type().is_symlink() && meta.file_type().is_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        is_reg && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        is_reg
    }
}

fn explicit_supertonic_override_bin() -> Option<PathBuf> {
    cloak_core::env_override_binary("CLOAK_SUPERTONIC_BIN").filter(|p| is_executable_file(p))
}

fn is_non_symlink_executable(path: &Path) -> bool {
    is_executable_file(path) && reject_symlink_path(path).is_ok()
}

fn verified_dictation_helper(data_dir: &Path, missing: &str) -> Result<PathBuf, String> {
    let path = locate_dictation_helper(Some(data_dir)).ok_or(missing)?;
    reject_symlink_path(&path).map_err(|e| format!("On-device dictation helper rejected: {e}"))?;
    cloak_core::verify_sidecar_before_spawn(&path)
        .map_err(|e| format!("On-device dictation helper integrity check failed: {e}"))?;
    Ok(path)
}

fn locate_dictation_helper(data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = cloak_core::env_override_binary("CLOAK_DICTATION_BIN")
        && is_non_symlink_executable(&p)
    {
        return Some(p);
    }
    let bin = if cfg!(windows) {
        "cloak-dictate.exe"
    } else {
        "cloak-dictate"
    };
    if cfg!(debug_assertions)
        && let Some(in_data) = data_dir.map(|d| d.join("bin").join(bin))
        && is_non_symlink_executable(&in_data)
    {
        return Some(in_data);
    }
    locate_installed_sidecar(
        "CLOAK_DICTATION_BIN",
        &[bin],
        &["../Helpers", "../MacOS", "binaries", ""],
        &[""],
        &[],
        false,
    )
    .filter(|p| is_non_symlink_executable(p))
}

fn spawn_voice_child(
    cmd: Command,
    label: &str,
) -> Result<(Child, Option<ProcessJobObject>), String> {
    #[cfg(windows)]
    let mut cmd = cmd;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = spawn_managed_child(cmd).map_err(|e| format!("{label}: {e}"))?;
    let job = ProcessJobObject::attach_pid(child.id()).ok();
    Ok((child, job))
}

fn terminate_voice_child(child: Option<Child>, job: Option<ProcessJobObject>) {
    if let Some(job) = job {
        job.terminate_all();
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn read_pipe(pipe: Option<impl Read>, limit: u64) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(r) = pipe {
        let _ = r.take(limit).read_to_end(&mut buf);
    }
    buf
}

fn read_stderr(pipe: Option<impl Read>, limit: u64) -> String {
    String::from_utf8_lossy(&read_pipe(pipe, limit))
        .trim()
        .to_owned()
}

#[cfg(windows)]
fn powershell_script(cmd: &mut Command, script: &str) {
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ]);
}

fn spawn_os_audio_player(wav_path: &Path) -> Result<(Child, Option<ProcessJobObject>), String> {
    let (bin, _) = audio_player(std::env::consts::OS).ok_or(if cfg!(target_os = "macos") {
        "macOS audio playback backend (`afplay`) was not found."
    } else {
        "No local Linux audio playback backend found. Install `paplay` \
         (PulseAudio/PipeWire) or `aplay` (ALSA)."
    })?;
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    powershell_script(
        &mut cmd,
        "$ErrorActionPreference='Stop';\
        $p=New-Object System.Media.SoundPlayer($args[0]);\
        $p.PlaySync();$p.Dispose();",
    );
    cmd.arg(wav_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_voice_child(cmd, "Could not start local audio playback")
}

fn run_command_bounded(
    mut cmd: Command,
    stdin_payload: Option<&[u8]>,
    timeout: Duration,
    label: &str,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), String> {
    cmd.stdin(if stdin_payload.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let (mut child, job) = spawn_voice_child(cmd, &format!("{label} failed"))?;
    let (stdout_pipe, stderr_pipe) = (child.stdout.take(), child.stderr.take());
    let stdout_thr = std::thread::spawn(move || read_pipe(stdout_pipe, 1024 * 1024));
    let stderr_thr = std::thread::spawn(move || read_pipe(stderr_pipe, 64 * 1024));

    if let Some(bytes) = stdin_payload
        && let Some(mut stdin) = child.stdin.take()
    {
        let ok = stdin.write_all(bytes).is_ok();
        drop(stdin);
        if !ok {
            terminate_voice_child(Some(child), job);
            return Err(format!("{label} did not accept input audio."));
        }
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                terminate_voice_child(Some(child), job);
                return Err(format!(
                    "{label} timed out after {} seconds. Try a shorter recording.",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                terminate_voice_child(Some(child), job);
                return Err(format!("{label} stopped unexpectedly: {e}"));
            }
        }
    };
    Ok((
        status,
        stdout_thr.join().unwrap_or_default(),
        stderr_thr.join().unwrap_or_default(),
    ))
}

fn open_voice_notes_db(root: &Path, writable: bool) -> Result<Option<Connection>, String> {
    let db_path = root.join(VOICE_NOTES_DB_FILE);
    if !writable && !db_path.exists() {
        return Ok(None);
    }
    reject_symlink_path(&db_path).map_err(|_| NOTES_UNREADABLE_MSG)?;
    let db = if writable {
        make_owner_only_dir(root).map_err(|_| NOTE_UNSAVED_MSG)?;
        Connection::open(&db_path)
    } else {
        Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    }
    .map_err(|_| NOTES_UNREADABLE_MSG)?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|_| NOTES_UNREADABLE_MSG)?;
    if writable {
        db.execute_batch(
            "PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS voice_notes (
                 id TEXT PRIMARY KEY,
                 sealed BLOB NOT NULL
             );",
        )
        .map_err(|_| NOTES_UNREADABLE_MSG)?;
        let _ = set_owner_only_file_permissions(&db_path);
        Ok(Some(db))
    } else {
        let has_table = db
            .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='voice_notes'")
            .and_then(|mut s| s.exists([]))
            .map_err(|_| NOTES_UNREADABLE_MSG)?;
        Ok(has_table.then_some(db))
    }
}

fn voice_note_aad(id: Uuid) -> String {
    format!("regents-cloak/voice/v1/{id}")
}

fn unseal_voice_note(store: &SecretStore, id: Uuid, sealed: &[u8]) -> Result<VoiceNote, String> {
    let bytes = store
        .unprotect(sealed, voice_note_aad(id).as_bytes())
        .map_err(|_| "Cloak could not unlock this voice note.")?;
    serde_json::from_slice(&bytes).map_err(|_| "The saved voice note is unreadable.".to_owned())
}

fn seal_voice_note(root: &Path, note: &VoiceNote) -> Result<Vec<u8>, String> {
    let plain = serde_json::to_vec(note).map_err(|_| NOTE_UNSAVED_MSG)?;
    SecretStore::new(root)
        .protect(&plain, voice_note_aad(note.id).as_bytes())
        .map_err(|_| "Cloak could not protect this voice note.".to_owned())
}

fn sealed_note_bytes(db: &Connection, id: Uuid) -> rusqlite::Result<Vec<u8>> {
    db.query_row(
        "SELECT sealed FROM voice_notes WHERE id=?1",
        [id.to_string()],
        |r| r.get(0),
    )
}

fn read_saved_note(db: &Connection, root: &Path, id: Uuid) -> Result<VoiceNote, String> {
    let sealed = sealed_note_bytes(db, id).map_err(|_| "This voice note is unavailable.")?;
    unseal_voice_note(&SecretStore::new(root), id, &sealed)
}

fn reopen_note(root: &Path, id: Uuid) -> Result<VoiceNote, String> {
    let db = open_voice_notes_db(root, false)?.ok_or("This voice note is unavailable.")?;
    read_saved_note(&db, root, id)
}

fn with_voice_tx<T>(
    root: &Path,
    err_msg: &'static str,
    f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let mut db = open_voice_notes_db(root, true)?.expect("writable voice notes db");
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| err_msg)?;
    let out = f(&tx)?;
    tx.commit().map_err(|_| err_msg)?;
    Ok(out)
}

fn parse_voice_note_summary(response: &str) -> (String, Vec<String>) {
    fn clean_bullet(line: &str) -> String {
        ["- [ ] ", "- [x] ", "- ", "* ", "• "]
            .iter()
            .find_map(|p| line.strip_prefix(p))
            .unwrap_or(line)
            .trim()
            .to_owned()
    }
    fn section_tail<'a>(line: &'a str, lower: &str, name: &str) -> Option<&'a str> {
        let colon = format!("{name}:");
        let is_hdr = lower.starts_with(&colon)
            || lower == format!("## {name}")
            || lower == format!("**{name}:**")
            || lower == format!("**{name}**");
        is_hdr.then(|| line.split_once(':').map_or("", |(_, r)| r.trim()))
    }
    let trimmed = response.trim();
    let (mut summary, mut items, mut in_actions) = (Vec::new(), Vec::new(), false);
    for line in trimmed.lines().map(str::trim) {
        let lower = line.to_lowercase();
        if let Some(tail) = section_tail(line, &lower, "action items") {
            in_actions = true;
            if !tail.is_empty() && !tail.eq_ignore_ascii_case("none") && tail != "-" {
                items.push(clean_bullet(tail));
            }
        } else if let Some(tail) = section_tail(line, &lower, "summary") {
            in_actions = false;
            if !tail.is_empty() {
                summary.push(tail);
            }
        } else if in_actions {
            let item = clean_bullet(line);
            if !item.is_empty() && !matches!(item.to_lowercase().as_str(), "none" | "none.") {
                items.push(item);
            }
        } else if !line.is_empty() {
            summary.push(line);
        }
    }
    if summary.is_empty() {
        summary.push(trimmed);
    }
    (summary.join(" "), items)
}

impl DesktopService {
    fn voice_manager(&self) -> Arc<VoiceDomainManager> {
        let dir = self.data_dir();
        VOICE_MANAGERS.get_or_init(&dir, || VoiceDomainManager::new(dir.clone()))
    }

    fn updated_voice_snapshot(&self) -> VoiceDomainSnapshot {
        self.notify_workspace_updated(None);
        self.voice_snapshot()
    }

    fn check_voice_download_policy(&self) -> Result<(), String> {
        let g = self.inner.lock().expect("service lock");
        check_provisioning_allowed(
            wire_to_profile(&g.meta.security_profile),
            g.meta.offline_session_enforced,
            "Supertonic 3 offline voice download",
        )
    }

    pub fn voice_snapshot(&self) -> VoiceDomainSnapshot {
        let mgr = self.voice_manager();
        let os = self.platform_capabilities().os;
        let pack_state = lock_unpoison(&mgr.pack).state.clone();
        let playback_state = lock_unpoison(&mgr.playback).state.clone();
        let (dictation_state, dictation_last_completed) = {
            let dc = lock_unpoison(&mgr.dictation);
            (dc.state.clone(), dc.last_completed.clone())
        };
        let speech_output_capability = SpeechOutputCapability::for_os(os);
        let dictation_capability =
            DictationCapability::for_os_with_data_dir(os, Some(&mgr.data_dir));
        let pack_installed = matches!(pack_state, VoicePackState::Ready { .. });
        let synthesis_available = pack_installed
            && speech_output_capability.synthesis_runtime_ready
            && speech_output_capability.audio_backend.is_some();
        VoiceDomainSnapshot {
            pack_state,
            playback_state,
            pack_installed,
            synthesis_available,
            live_mic_available: dictation_capability.live_mic_available,
            local_wav_import_available: dictation_capability.local_wav_import_available,
            speech_output_capability,
            dictation_capability,
            dictation_state,
            dictation_last_completed,
            pack_total_bytes: SUPERTONIC_TOTAL_BYTES,
            pack_file_count: SUPERTONIC_PINS.len(),
            idle_unload_secs: SUPERTONIC_IDLE_UNLOAD_TIMEOUT.as_secs(),
            voice_notes_db_path: mgr.data_dir.join(VOICE_NOTES_DB_FILE),
            notes_revision: mgr.notes_revision.load(Ordering::Relaxed),
        }
    }

    fn unload_unverified_pack(&self, mgr: &VoiceDomainManager, scan: Option<VoicePackState>) {
        let mut pack = lock_unpoison(&mgr.pack);
        pack.unload();
        pack.state = match scan {
            None | Some(VoicePackState::Ready { .. }) => VoicePackState::Failed {
                reason: TAMPERED_PACK_MSG.to_owned(),
            },
            Some(state) => state,
        };
        drop(pack);
        mgr.drop_loaded_engine();
        self.zero_supertonic_governor_bytes();
    }

    pub fn voice_verify_and_update_pack_state(&self) -> bool {
        let mgr = self.voice_manager();
        if matches!(
            lock_unpoison(&mgr.pack).state,
            VoicePackState::Downloading { .. }
        ) {
            return false;
        }
        let verified = verify_supertonic_pins(&mgr.supertonic_root);
        if verified {
            let mut g = lock_unpoison(&mgr.pack);
            g.state = g.ready_state();
        } else {
            self.unload_unverified_pack(&mgr, Some(scan_disk_state(&mgr.supertonic_root, false)));
        }
        self.notify_workspace_updated(None);
        verified
    }

    fn is_voice_session_locked(&self) -> bool {
        self.inner.lock().expect("service lock").meta.locked
    }

    fn require_voice_unlocked(&self, message: &str) -> Result<(), String> {
        if self.is_voice_session_locked() {
            return Err(message.to_owned());
        }
        Ok(())
    }

    pub fn voice_enforce_policy_teardown(&self) -> bool {
        let locked = self.is_voice_session_locked();
        if !locked && self.check_voice_download_policy().is_ok() {
            return false;
        }
        let mgr = self.voice_manager();
        let was_summarizing = mgr.summary_gen.receiver_count() != 0;
        mgr.cancel_summary();
        mgr.translation_cancel.send_replace(());
        if locked {
            let _ = self.voice_stop_dictation();
            let _ = self.voice_stop_playback();
        }
        let was_downloading = matches!(
            lock_unpoison(&mgr.pack).state,
            VoicePackState::Downloading { .. }
        );
        if was_downloading {
            let _ = self.voice_cancel_supertonic_download();
        }
        locked || was_downloading || was_summarizing
    }

    pub fn voice_start_supertonic_download(&self) -> Result<VoiceDomainSnapshot, String> {
        self.check_voice_download_policy()?;
        let mgr = self.voice_manager();
        let (stop_tx, mut stop_rx) = oneshot::channel::<VoiceDownloadStop>();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let next_gen = {
            let mut g = lock_unpoison(&mgr.pack);
            if matches!(g.state, VoicePackState::Downloading { .. }) {
                return Err("Supertonic 3 is already downloading.".to_owned());
            }
            g.pending_stop = None;
            g.download_gen = g.download_gen.saturating_add(1);
            let existing_bytes = match scan_disk_state(&mgr.supertonic_root, g.last_used.is_some())
            {
                VoicePackState::Ready { .. } => SUPERTONIC_TOTAL_BYTES,
                VoicePackState::Paused {
                    downloaded_bytes, ..
                } => downloaded_bytes,
                _ => 0,
            };
            g.state = VoicePackState::Downloading {
                downloaded_bytes: existing_bytes,
                total_bytes: SUPERTONIC_TOTAL_BYTES,
                current_file: Some(SUPERTONIC_PINS[0].0.to_owned()),
            };
            g.stop_tx = Some(stop_tx);
            g.cancel_flag = Some(Arc::clone(&cancel_flag));
            g.download_gen
        };

        let models_dir = mgr.data_dir.join("models");
        let mut reuse_roots = local_weight_search_roots(&models_dir);
        if let Some(models) = self
            .inner
            .lock()
            .expect("service lock")
            .readonly_host_dir
            .as_ref()
            .map(|ro| ro.join("models"))
            .filter(|dir| dir.is_dir())
        {
            reuse_roots.push(models);
        }
        let files: Vec<ModelFileSpec> = SUPERTONIC_PINS
            .iter()
            .map(|&(rel, bytes, sha)| ModelFileSpec {
                path: rel.to_owned(),
                remote_path: rel.to_owned(),
                source_repo: SUPERTONIC_REPO.to_owned(),
                source_revision: SUPERTONIC_REVISION.to_owned(),
                size: bytes,
                sha256: sha.to_owned(),
            })
            .collect();
        let svc_bg = OffRuntimeServiceHandle::new(self.clone());
        let mgr_bg = Arc::clone(&mgr);
        let sub = self.subscribe(16);
        let wake_rx = sub.lock().expect("subscriber lock").wakeup_receiver();

        let handle = self.runtime_bridge().spawn(async move {
            let _keep_sub = sub;
            let _gate = mgr_bg.download_gate.lock().await;
            {
                let g = lock_unpoison(&mgr_bg.pack);
                if g.download_gen != next_gen || g.pending_stop.is_some() {
                    return;
                }
            }
            let mut last_emit = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
            let dl_fut = download_files_with_cancel(
                &models_dir,
                SUPERTONIC_MODEL_ID,
                &files,
                DEFAULT_HUGGINGFACE_BASE_URL,
                &reuse_roots,
                PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
                Some(Arc::clone(&cancel_flag)),
                |prog| {
                    let mut pack = lock_unpoison(&mgr_bg.pack);
                    if pack.download_gen != next_gen || pack.pending_stop.is_some() {
                        return;
                    }
                    pack.state = VoicePackState::Downloading {
                        downloaded_bytes: prog.overall_bytes_downloaded.min(SUPERTONIC_TOTAL_BYTES),
                        total_bytes: SUPERTONIC_TOTAL_BYTES,
                        current_file: Some(prog.file_path.clone()),
                    };
                    let boundary = prog.file_bytes_downloaded == 0
                        || prog.file_bytes_downloaded >= prog.file_total_bytes
                        || prog.overall_bytes_downloaded >= SUPERTONIC_TOTAL_BYTES;
                    if boundary || last_emit.elapsed() >= Duration::from_millis(120) {
                        last_emit = Instant::now();
                        drop(pack);
                        svc_bg.get().notify_workspace_updated(None);
                    }
                },
            );
            let policy_watch = async {
                while svc_bg.get().check_voice_download_policy().is_ok() {
                    if wake_rx.recv().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            };
            let stop_dl = |stop| {
                cancel_flag.store(true, Ordering::SeqCst);
                Err(stop)
            };
            let outcome = tokio::select! {
                biased;
                () = policy_watch => stop_dl(VoiceDownloadStop::Cancel),
                stop = &mut stop_rx => stop_dl(stop.unwrap_or(VoiceDownloadStop::Pause)),
                res = dl_fut => Ok(res),
            };
            {
                let mut g = lock_unpoison(&mgr_bg.pack);
                if g.download_gen != next_gen {
                    return;
                }
                let stop_intent = g.pending_stop.take();
                g.stop_tx = None;
                g.cancel_flag = None;
                g.abort_handle = None;
                let effective = match outcome {
                    Ok(Err(ModelError::Cancelled)) => {
                        Err(stop_intent.unwrap_or(VoiceDownloadStop::Pause))
                    }
                    other => other,
                };
                let root = &mgr_bg.supertonic_root;
                g.state = match effective {
                    Err(VoiceDownloadStop::Cancel) => clean_voice_pack(root, &g, false),
                    Err(VoiceDownloadStop::Pause) => {
                        match scan_disk_state(root, g.last_used.is_some()) {
                            VoicePackState::NotInstalled => VoicePackState::Paused {
                                downloaded_bytes: 0,
                                total_bytes: SUPERTONIC_TOTAL_BYTES,
                            },
                            disk => disk,
                        }
                    }
                    Ok(Ok(())) if verify_supertonic_pins(root) => g.ready_state(),
                    Ok(Ok(())) => VoicePackState::Failed {
                        reason:
                            "Downloaded Supertonic 3 files did not match pinned SHA-256 checksums."
                                .to_owned(),
                    },
                    Ok(Err(err)) => VoicePackState::Failed {
                        reason: err.to_string(),
                    },
                };
            }
            svc_bg.get().notify_workspace_updated(None);
        });

        let mut g = lock_unpoison(&mgr.pack);
        if g.download_gen == next_gen && matches!(g.state, VoicePackState::Downloading { .. }) {
            g.abort_handle = Some(handle.abort_handle());
        }
        drop(g);
        Ok(self.updated_voice_snapshot())
    }

    pub fn voice_pause_supertonic_download(&self) -> VoiceDomainSnapshot {
        let mgr = self.voice_manager();
        let mut g = lock_unpoison(&mgr.pack);
        if let VoicePackState::Downloading {
            downloaded_bytes,
            total_bytes,
            ..
        } = g.state
        {
            g.stop_download(VoiceDownloadStop::Pause);
            g.state = VoicePackState::Paused {
                downloaded_bytes,
                total_bytes,
            };
        }
        drop(g);
        self.updated_voice_snapshot()
    }

    pub fn voice_cancel_supertonic_download(&self) -> VoiceDomainSnapshot {
        self.stop_and_clean_voice_pack(false);
        self.updated_voice_snapshot()
    }

    pub fn voice_remove_supertonic_pack(&self) -> VoiceDomainSnapshot {
        if self.is_voice_session_locked() {
            return self.voice_snapshot();
        }
        self.voice_stop_playback();
        self.stop_and_clean_voice_pack(true);
        self.zero_supertonic_governor_bytes();
        self.updated_voice_snapshot()
    }

    fn stop_and_clean_voice_pack(&self, remove_pack: bool) {
        let mgr = self.voice_manager();
        if remove_pack {
            mgr.drop_loaded_engine();
        }
        let generation = {
            let mut g = lock_unpoison(&mgr.pack);
            g.stop_download(VoiceDownloadStop::Cancel);
            if remove_pack {
                g.unload();
            } else if matches!(g.state, VoicePackState::Ready { .. }) {
                return;
            }
            if let Ok(_gate) = mgr.download_gate.try_lock() {
                g.state = clean_voice_pack(&mgr.supertonic_root, &g, remove_pack);
                return;
            }
            g.download_gen
        };
        let service = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let _gate = mgr.download_gate.lock().await;
            let mut g = lock_unpoison(&mgr.pack);
            if g.download_gen == generation {
                g.state = clean_voice_pack(&mgr.supertonic_root, &g, remove_pack);
                drop(g);
                service.get().notify_workspace_updated(None);
            }
        });
    }

    fn zero_supertonic_governor_bytes(&self) {
        let g = self.inner.lock().expect("service lock");
        let (now, voice) = (Instant::now(), AuxiliaryRuntimeKind::SupertonicVoice);
        if g.governor.snapshot().active_auxiliaries.contains(&voice) {
            let _ = g
                .governor
                .try_acquire_auxiliary(voice, 0, LeasePriority::ExplicitCompute, now);
            let _ = g.governor.release_auxiliary(voice, now);
        }
    }

    fn release_governor_in_flight(&self, now: Instant) {
        let g = self.inner.lock().expect("service lock");
        let _ = g
            .governor
            .release_auxiliary(AuxiliaryRuntimeKind::SupertonicVoice, now);
    }

    pub fn voice_unload_if_idle(&self, max_idle: Duration) -> bool {
        let mgr = self.voice_manager();
        if matches!(
            lock_unpoison(&mgr.playback).state,
            PlaybackState::Synthesizing { .. } | PlaybackState::Playing { .. }
        ) {
            return false;
        }
        let now = Instant::now();
        {
            let mut g = lock_unpoison(&mgr.pack);
            if g.last_used
                .is_none_or(|used| now.saturating_duration_since(used) < max_idle)
            {
                return false;
            }
            g.unload();
        }
        mgr.drop_loaded_engine();
        self.zero_supertonic_governor_bytes();
        self.notify_workspace_updated(None);
        true
    }

    pub fn voice_in_process_engine_resident(&self) -> bool {
        self.voice_manager()
            .engine
            .try_lock()
            .map(|g| g.is_some())
            .unwrap_or(true)
    }

    fn schedule_supertonic_idle_unload(&self, expected_last_used: Instant) {
        let mgr = self.voice_manager();
        let (svc_bg, mgr_bg) = (OffRuntimeServiceHandle::new(self.clone()), Arc::clone(&mgr));
        let handle = self.runtime_bridge().spawn(async move {
            tokio::time::sleep(SUPERTONIC_IDLE_UNLOAD_TIMEOUT).await;
            if lock_unpoison(&mgr_bg.pack).last_used == Some(expected_last_used) {
                let _ = svc_bg
                    .get()
                    .voice_unload_if_idle(SUPERTONIC_IDLE_UNLOAD_TIMEOUT);
            }
        });
        if let Some(prev) = lock_unpoison(&mgr.pack)
            .idle_task_abort
            .replace(handle.abort_handle())
        {
            prev.abort();
        }
    }

    pub fn voice_toggle_speak(&self, turn_id: &str, text: &str) -> Result<PlaybackState, String> {
        self.require_voice_unlocked("Unlock Cloak before using voice playback.")?;
        let mgr = self.voice_manager();
        let same_active = matches!(
            &lock_unpoison(&mgr.playback).state,
            PlaybackState::Synthesizing { turn_id: cur } | PlaybackState::Playing { turn_id: cur }
            if cur == turn_id
        );
        if same_active {
            Ok(self.voice_stop_playback())
        } else {
            self.voice_speak_text(turn_id, text)
        }
    }

    pub fn voice_speak_text(&self, turn_id: &str, text: &str) -> Result<PlaybackState, String> {
        self.require_voice_unlocked("Unlock Cloak before using voice playback.")?;
        let spoken = spoken_text_from_markdown(text);
        if spoken.is_empty() {
            return Err("There is nothing to read aloud.".to_owned());
        }
        let mgr = self.voice_manager();
        if !SUPERTONIC_PINS
            .iter()
            .all(|&(rel, bytes, _)| file_matches_size_no_symlink(&mgr.supertonic_root, rel, bytes))
        {
            return self.playback_error(
                "Download Supertonic 3 in Local -> Voice to use offline read-aloud.",
            );
        }
        if !verify_supertonic_pins(&mgr.supertonic_root) {
            self.unload_unverified_pack(&mgr, None);
            return self.playback_error(TAMPERED_PACK_MSG);
        }
        {
            let mut pk = lock_unpoison(&mgr.pack);
            if !matches!(
                pk.state,
                VoicePackState::Downloading { .. } | VoicePackState::Ready { .. }
            ) {
                pk.state = pk.ready_state();
            }
        }
        if audio_player(self.platform_capabilities().os).is_none() {
            return self.playback_error(
                "No local audio playback backend is available on this system \
                 (macOS afplay, Windows SoundPlayer, or Linux paplay/aplay required).",
            );
        }
        let override_bin = explicit_supertonic_override_bin();
        if VoiceDomainManager::cancel_active_playback_locked(&mut lock_unpoison(&mgr.playback)) {
            self.release_governor_in_flight(Instant::now());
        }
        if let Err(denied) = self
            .inner
            .lock()
            .expect("service lock")
            .governor
            .try_acquire_auxiliary(
                AuxiliaryRuntimeKind::SupertonicVoice,
                SUPERTONIC_ESTIMATED_BYTES,
                LeasePriority::ExplicitCompute,
                Instant::now(),
            )
        {
            return self.playback_error(format!(
                "Insufficient memory for Supertonic 3: {}",
                denied.reason
            ));
        }

        let synthesizing = PlaybackState::Synthesizing {
            turn_id: turn_id.to_owned(),
        };
        let synth_cancel = Arc::new(AtomicBool::new(false));
        let next_gen = {
            let mut pb = lock_unpoison(&mgr.playback);
            pb.playback_gen = pb.playback_gen.saturating_add(1);
            pb.governor_in_flight = true;
            pb.synth_cancel = Some(Arc::clone(&synth_cancel));
            pb.state = synthesizing.clone();
            pb.playback_gen
        };
        abort_task(&mut lock_unpoison(&mgr.pack).idle_task_abort);
        self.notify_workspace_updated(None);

        let (svc_bg, mgr_bg, turn_bg) = (
            OffRuntimeServiceHandle::new(self.clone()),
            Arc::clone(&mgr),
            turn_id.to_owned(),
        );
        let handle = self.runtime_bridge().spawn(async move {
            let tmp_dir = mgr_bg.data_dir.join("tmp");
            let _ = make_owner_only_dir(&tmp_dir);
            let wav_path = tmp_dir.join(format!("supertonic-{}.wav", Uuid::new_v4()));
            if let Some(mut pb) = mgr_bg.current_playback(next_gen) {
                pb.temp_wav = Some(wav_path.clone());
            } else {
                return;
            }
            let (worker, output) = (Arc::clone(&mgr_bg), wav_path.clone());
            let synth_res = tokio::task::spawn_blocking(move || match override_bin {
                Some(bin) => {
                    run_cancellable_external_synthesis(&worker, next_gen, &bin, &output, &spoken)
                }
                None => run_cancellable_in_process_synthesis(
                    &worker,
                    next_gen,
                    &synth_cancel,
                    &output,
                    &spoken,
                ),
            })
            .await
            .unwrap_or_else(|e| Err(format!("Supertonic synthesis task interrupted: {e}")));

            let wait_res = async {
                if !synth_res? || lock_unpoison(&mgr_bg.playback).playback_gen != next_gen {
                    return Ok(false);
                }
                lock_unpoison(&mgr_bg.pack).mark_loaded()?;
                {
                    let Some(mut pb) = mgr_bg.current_playback(next_gen) else {
                        return Ok(false);
                    };
                    let (child, job) = spawn_os_audio_player(&wav_path)?;
                    pb.child = Some(child);
                    pb.child_job = job;
                    pb.state = PlaybackState::Playing { turn_id: turn_bg };
                }
                svc_bg.get().notify_workspace_updated(None);
                let mgr_wait = Arc::clone(&mgr_bg);
                tokio::task::spawn_blocking(move || {
                    match poll_playback_child(&mgr_wait, next_gen, None, "Audio playback failed")? {
                        Some(st) if st.success() => Ok(true),
                        Some(st) => Err(format!("Local audio playback stopped ({st}).")),
                        None => Ok(false),
                    }
                })
                .await
                .map_err(|e| format!("Audio playback monitor interrupted: {e}"))?
            }
            .await;
            let _ = fs::remove_file(&wav_path);
            svc_bg.get().finish_playback(&mgr_bg, next_gen, wait_res);
        });

        if let Some(mut pb) = mgr.current_playback(next_gen) {
            pb.task_abort = Some(handle.abort_handle());
        }
        Ok(synthesizing)
    }

    fn playback_error(&self, reason: impl Into<String>) -> Result<PlaybackState, String> {
        let reason = reason.into();
        lock_unpoison(&self.voice_manager().playback).state = PlaybackState::Error {
            reason: reason.clone(),
        };
        self.notify_workspace_updated(None);
        Err(reason)
    }

    fn finish_playback(
        &self,
        mgr: &VoiceDomainManager,
        expected_gen: u64,
        result: Result<bool, String>,
    ) {
        let state = match result {
            Ok(true) => PlaybackState::Idle,
            Ok(false) => return,
            Err(reason) => PlaybackState::Error { reason },
        };
        let failed = matches!(state, PlaybackState::Error { .. });
        let held = {
            let Some(mut pb) = mgr.current_playback(expected_gen) else {
                return;
            };
            pb.state = state;
            pb.task_abort = None;
            std::mem::take(&mut pb.governor_in_flight)
        };
        let zero_bytes = failed && {
            let mut pack = lock_unpoison(&mgr.pack);
            if matches!(pack.state, VoicePackState::Ready { .. }) {
                pack.last_used.is_none()
            } else {
                pack.last_used = None;
                drop(pack);
                mgr.drop_loaded_engine();
                true
            }
        };
        self.finish_playback_release(held, zero_bytes);
        self.notify_workspace_updated(None);
    }

    fn finish_playback_release(&self, held_in_flight: bool, zero_bytes: bool) {
        let now = Instant::now();
        if held_in_flight {
            self.release_governor_in_flight(now);
        }
        if zero_bytes {
            self.zero_supertonic_governor_bytes();
            return;
        }
        let mgr = self.voice_manager();
        let mut pk = lock_unpoison(&mgr.pack);
        if pk.last_used.is_some() {
            pk.last_used = Some(now);
            drop(pk);
            self.schedule_supertonic_idle_unload(now);
        }
    }

    pub fn voice_stop_playback(&self) -> PlaybackState {
        let mgr = self.voice_manager();
        let held = {
            let mut pb = lock_unpoison(&mgr.playback);
            let held = VoiceDomainManager::cancel_active_playback_locked(&mut pb);
            pb.state = PlaybackState::Idle;
            held
        };
        if held {
            let loaded = lock_unpoison(&mgr.pack).last_used.is_some();
            self.finish_playback_release(true, !loaded);
        }
        self.notify_workspace_updated(None);
        PlaybackState::Idle
    }

    pub fn voice_dismiss_playback_error(&self) {
        let mgr = self.voice_manager();
        let mut pb = lock_unpoison(&mgr.playback);
        if matches!(pb.state, PlaybackState::Error { .. }) {
            pb.state = PlaybackState::Idle;
        }
        drop(pb);
        self.notify_workspace_updated(None);
    }

    // Capability B — On-Device Dictation (zero cloud speech)

    pub fn voice_start_dictation(&self, current_draft: &str) -> Result<DictationState, String> {
        self.require_voice_unlocked("Unlock Cloak before starting dictation.")?;
        let mgr = self.voice_manager();
        let cap = DictationCapability::for_os_with_data_dir(
            self.platform_capabilities().os,
            Some(&mgr.data_dir),
        );
        if !cap.live_mic_available {
            let reason = cap
                .unavailable_reason
                .unwrap_or_else(|| "On-device dictation is unavailable on this host.".to_owned());
            self.set_dictation_error(None, reason.clone());
            return Err(reason);
        }
        let helper_bin = verified_dictation_helper(
            &mgr.data_dir,
            "On-device dictation runtime is not bundled in this build yet. Your draft was preserved.",
        )
        .inspect_err(|reason| self.set_dictation_error(None, reason.clone()))?;

        let dict_gen = {
            let mut dc = lock_unpoison(&mgr.dictation);
            VoiceDomainManager::cancel_active_dictation_locked(&mut dc);
            dc.original_prefix = current_draft.to_owned();
            dc.reset_prefix(current_draft);
            dc.last_completed = None;
            dc.dictation_gen
        };
        self.notify_workspace_updated(None);

        let (svc_bg, mgr_bg) = (OffRuntimeServiceHandle::new(self.clone()), Arc::clone(&mgr));
        let handle = self.runtime_bridge().spawn(async move {
            struct StreamDoneGuard(Arc<VoiceDomainManager>, u64);
            impl Drop for StreamDoneGuard {
                fn drop(&mut self) {
                    self.0.mark_dictation_stream_done(self.1);
                }
            }
            let stream_done = StreamDoneGuard(Arc::clone(&mgr_bg), dict_gen);
            let spawn_res = tokio::task::spawn_blocking(move || {
                let mut cmd = Command::new(&helper_bin);
                cmd.arg("--stream")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                spawn_voice_child(cmd, "Could not start on-device dictation helper")
            })
            .await
            .unwrap_or_else(|e| Err(format!("On-device dictation startup interrupted: {e}")));
            let (mut child, job) = match spawn_res {
                Ok(pair) => pair,
                Err(err) => {
                    drop(stream_done);
                    svc_bg.get().set_dictation_error(Some(dict_gen), err);
                    return;
                }
            };
            let (child_stdin, stdout, stderr) =
                (child.stdin.take(), child.stdout.take(), child.stderr.take());
            {
                let mut dc = lock_unpoison(&mgr_bg.dictation);
                if dc.dictation_gen != dict_gen {
                    drop(child_stdin);
                    terminate_voice_child(Some(child), job);
                    return;
                }
                dc.child_stdin = child_stdin;
                dc.child = Some(child);
                dc.child_job = job;
            }
            let stderr_task = tokio::task::spawn_blocking(move || read_stderr(stderr, 8 * 1024));
            if let Some(out) = stdout {
                let svc_stream = svc_bg.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        let cleaned = line.trim();
                        if cleaned.is_empty() {
                            continue;
                        }
                        let (is_final, text) = if let Some(rest) = cleaned.strip_prefix("FINAL:") {
                            (true, rest.trim())
                        } else if let Some(rest) = cleaned.strip_prefix("PARTIAL:") {
                            (false, rest.trim())
                        } else {
                            (true, cleaned)
                        };
                        if !svc_stream
                            .get()
                            .voice_apply_dictation_stream_chunk(dict_gen, text, is_final)
                        {
                            break;
                        }
                    }
                })
                .await;
            }
            drop(stream_done);

            let (taken_child, was_stopping) = {
                let Some(mut dc) = mgr_bg.current_dictation(dict_gen) else {
                    return;
                };
                drop(dc.child_stdin.take());
                dc.child_job = None;
                (dc.child.take(), dc.stopping)
            };
            let exit_status = if let Some(mut c) = taken_child {
                tokio::task::spawn_blocking(move || c.wait())
                    .await
                    .ok()
                    .and_then(Result::ok)
            } else {
                None
            };
            let stderr_msg = stderr_task.await.unwrap_or_default();
            if !was_stopping
                && let Some(status) = exit_status
                && !status.success()
            {
                let detail = if stderr_msg.is_empty() {
                    format!("On-device dictation helper stopped ({status}).")
                } else {
                    format!("On-device dictation failed: {stderr_msg}")
                };
                svc_bg.get().set_dictation_error(Some(dict_gen), detail);
                return;
            }
            if let Some(mut dc) = mgr_bg.current_dictation(dict_gen) {
                let draft = dc.last_emitted_draft.clone();
                dc.last_completed = Some((dict_gen, draft));
                dc.stopping = false;
                dc.state = DictationState::Idle;
                dc.task_abort = None;
                drop(dc);
                svc_bg.get().notify_workspace_updated(None);
            }
        });

        if let Some(mut dc) = mgr.current_dictation(dict_gen) {
            dc.task_abort = Some(handle.abort_handle());
        }
        Ok(lock_unpoison(&mgr.dictation).state.clone())
    }

    pub fn voice_sync_live_draft(&self, generation: u64, live_draft_now: &str) {
        let mgr = self.voice_manager();
        let mut dc = lock_unpoison(&mgr.dictation);
        if dc.listening(generation) && live_draft_now != dc.last_emitted_draft {
            dc.reset_prefix(live_draft_now);
        }
    }

    fn voice_apply_dictation_stream_chunk(
        &self,
        generation: u64,
        chunk: &str,
        is_final: bool,
    ) -> bool {
        let mgr = self.voice_manager();
        let mut dc = lock_unpoison(&mgr.dictation);
        if !dc.listening(generation) {
            return false;
        }
        let combined = compose_dictated_draft(&dc.finalized_text, chunk);
        if is_final {
            dc.finalized_text = combined.clone();
        }
        let merged = compose_dictated_draft(&dc.prefix_text, &combined);
        dc.publish_draft(combined, merged);
        drop(dc);
        self.notify_workspace_updated(None);
        true
    }

    pub fn voice_stop_dictation(&self) -> String {
        let mgr = self.voice_manager();
        let (active_gen, wait_for_flush) = {
            let mut dc = lock_unpoison(&mgr.dictation);
            let active_gen = dc.dictation_gen;
            let flush = (dc.child.is_some() || dc.child_stdin.is_some())
                && matches!(dc.state, DictationState::Listening { .. });
            if flush {
                dc.stopping = true;
                drop(dc.child_stdin.take());
                #[cfg(unix)]
                if let Some(child) = dc.child.as_ref() {
                    // SAFETY: Sending POSIX SIGTERM to our live direct child PID for clean FINAL flush.
                    unsafe {
                        let _ = libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
                    }
                }
            }
            (active_gen, flush)
        };
        if wait_for_flush {
            let deadline = Instant::now() + DICTATION_STOP_GRACE;
            let (lock, cvar) = &*mgr.dictation_stream_done;
            let done = lock_unpoison(lock);
            let rem = deadline.saturating_duration_since(Instant::now());
            drop(
                cvar.wait_timeout_while(done, rem, |finished| *finished < active_gen)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
        let final_draft = {
            let mut dc = lock_unpoison(&mgr.dictation);
            let draft = dc.last_emitted_draft.clone();
            if dc.dictation_gen != active_gen {
                return draft;
            }
            VoiceDomainManager::cancel_active_dictation_locked(&mut dc);
            dc.last_completed = Some((active_gen, draft.clone()));
            dc.state = DictationState::Idle;
            draft
        };
        self.notify_workspace_updated(None);
        final_draft
    }

    pub fn voice_cancel_dictation(&self) -> String {
        let mgr = self.voice_manager();
        let prefix = {
            let mut dc = lock_unpoison(&mgr.dictation);
            let prefix = dc.original_prefix.clone();
            VoiceDomainManager::cancel_active_dictation_locked(&mut dc);
            dc.prefix_text = prefix.clone();
            dc.finalized_text.clear();
            dc.last_emitted_draft = prefix.clone();
            dc.last_completed = None;
            dc.state = DictationState::Idle;
            prefix
        };
        self.notify_workspace_updated(None);
        prefix
    }

    pub fn voice_dismiss_dictation_error(&self) {
        let mgr = self.voice_manager();
        let mut dc = lock_unpoison(&mgr.dictation);
        if matches!(dc.state, DictationState::Error { .. }) {
            dc.state = DictationState::Idle;
        }
        drop(dc);
        self.notify_workspace_updated(None);
    }

    fn set_dictation_error(&self, expected_gen: Option<u64>, reason: String) {
        let mgr = self.voice_manager();
        let mut dc = lock_unpoison(&mgr.dictation);
        if expected_gen.is_some_and(|g| dc.dictation_gen != g) {
            return;
        }
        VoiceDomainManager::cancel_active_dictation_locked(&mut dc);
        dc.state = DictationState::Error { reason };
        drop(dc);
        self.notify_workspace_updated(None);
    }

    fn transcribe_local_wav_with_duration(
        &self,
        wav_path: &Path,
    ) -> Result<TranscribedWav, String> {
        self.require_voice_unlocked("Unlock Cloak before importing a voice recording.")?;
        let invalid = || "Choose a local PCM WAV recording under 32 MB.".to_owned();
        let Some((mut file, meta)) =
            open_regular_file_no_follow(wav_path, "voice WAV recording").map_err(|_| invalid())?
        else {
            return Err("Selected WAV file was not found.".to_owned());
        };
        if meta.len() < 44 || meta.len() > MAX_WAV_IMPORT_BYTES {
            return Err(invalid());
        }
        let mut data = Vec::with_capacity(meta.len() as usize);
        file.read_to_end(&mut data).map_err(|_| invalid())?;
        if !has_wav_header(&data) {
            return Err(invalid());
        }
        let duration_seconds = parse_pcm_wav_duration_secs(&data).unwrap_or(0.0);
        if self.platform_capabilities().os == "linux" {
            return Err("Offline WAV transcription is not yet available on Linux \
                 (no local offline STT worker is staged; cloud speech is never used)."
                .to_owned());
        }
        #[cfg(windows)]
        let (stdout, unreadable, empty) = {
            let mut cmd = Command::new(system_powershell());
            powershell_script(&mut cmd, WINDOWS_TRANSCRIBE_PS1);
            let (status, stdout, _) =
                run_command_bounded(cmd, Some(&data), WAV_TRANSCRIBE_TIMEOUT, "Windows Speech")?;
            if !status.success() {
                return Err(
                    "Offline recognition could not process this WAV. Install English \
                     speech recognition in Windows language settings."
                        .to_owned(),
                );
            }
            (
                stdout,
                "Windows Speech returned unreadable text.",
                "Windows Speech found no words in this recording.",
            )
        };
        #[cfg(not(windows))]
        let (stdout, unreadable, empty) = {
            let helper_bin = verified_dictation_helper(
                &self.voice_manager().data_dir,
                "WAV file verified as valid PCM RIFF/WAVE, but no local FluidAudio / \
                 Apple Speech helper (`cloak-dictate`) is staged yet. Paste or type \
                 the transcript below to save an encrypted Voice Note.",
            )?;
            let mut cmd = Command::new(helper_bin);
            cmd.arg("--wav").arg(wav_path);
            let (status, stdout, stderr) = run_command_bounded(
                cmd,
                None,
                WAV_TRANSCRIBE_TIMEOUT,
                "Local speech transcription helper",
            )?;
            if !status.success() {
                let err = String::from_utf8_lossy(&stderr).trim().to_owned();
                return Err(if err.is_empty() {
                    "Local speech helper could not transcribe this WAV.".to_owned()
                } else {
                    err
                });
            }
            (
                stdout,
                "Local speech helper returned unreadable UTF-8.",
                "No speech was detected in this WAV recording.",
            )
        };
        let text = String::from_utf8(stdout).map_err(|_| unreadable)?;
        let cleaned = text.trim();
        #[cfg(windows)]
        let cleaned = cleaned.trim_start_matches('\u{feff}').trim();
        if cleaned.is_empty() {
            return Err(empty.to_owned());
        }
        Ok(TranscribedWav {
            transcript: cleaned.to_owned(),
            duration_seconds,
        })
    }

    // Capability C — Encrypted Voice Notes (`voice-inbox.sqlite3`)

    fn notify_voice_notes_changed(&self) {
        self.voice_manager()
            .notes_revision
            .fetch_add(1, Ordering::Relaxed);
        self.notify_workspace_updated(None);
    }

    pub fn voice_list_notes(&self) -> Result<Vec<VoiceNote>, String> {
        self.require_voice_unlocked("Unlock Cloak to view encrypted voice notes.")?;
        let root = self.data_dir();
        let Some(db) = open_voice_notes_db(&root, false)? else {
            return Ok(Vec::new());
        };
        let store = SecretStore::new(&root);
        let mut stmt = db
            .prepare("SELECT id, sealed FROM voice_notes ORDER BY rowid DESC")
            .map_err(|_| NOTES_UNREADABLE_MSG)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|_| NOTES_UNREADABLE_MSG)?;
        rows.map(|row| {
            let (id_str, sealed) = row.map_err(|_| NOTES_UNREADABLE_MSG)?;
            let id = Uuid::parse_str(&id_str).map_err(|_| NOTES_UNREADABLE_MSG)?;
            unseal_voice_note(&store, id, &sealed)
        })
        .collect()
    }

    pub fn voice_save_note(
        &self,
        id: Option<Uuid>,
        title: String,
        duration_seconds: f64,
        source: VoiceNoteSource,
        transcript: String,
    ) -> Result<VoiceNote, String> {
        self.require_voice_unlocked("Unlock Cloak before saving a voice note.")?;
        let title_trimmed = title.trim();
        if title_trimmed.is_empty() || title_trimmed.chars().count() > MAX_TITLE_CHARS {
            return Err("Give the voice note a title under 256 characters.".to_owned());
        }
        if !duration_seconds.is_finite() || duration_seconds < 0.0 {
            return Err("The recording length is unreadable.".to_owned());
        }
        if transcript.trim().is_empty() || transcript.len() > MAX_TRANSCRIPT_BYTES {
            return Err("The transcript is empty or over 128 KB.".to_owned());
        }
        let root = self.data_dir();
        let note_id = id.unwrap_or_else(Uuid::new_v4);
        let note = VoiceNote {
            id: note_id,
            title: title_trimmed.to_owned(),
            created: Utc::now().to_rfc3339(),
            duration_seconds,
            source,
            transcript,
            local_summary: None,
            action_items: Vec::new(),
            model_used: None,
        };
        let saved = with_voice_tx(&root, NOTE_UNSAVED_MSG, |tx| {
            if let Some(existing_bytes) = sealed_note_bytes(tx, note_id)
                .optional()
                .map_err(|_| NOTE_UNSAVED_MSG)?
            {
                let existing =
                    unseal_voice_note(&SecretStore::new(&root), note_id, &existing_bytes)?;
                return if existing.transcript == note.transcript {
                    Ok(existing)
                } else {
                    Err("A different transcript was already saved for this recording.".to_owned())
                };
            }
            let sealed = seal_voice_note(&root, &note)?;
            tx.execute(
                "INSERT INTO voice_notes (id, sealed) VALUES (?1, ?2)",
                params![note_id.to_string(), sealed],
            )
            .map_err(|_| NOTE_UNSAVED_MSG)?;
            Ok(note)
        })?;
        self.notify_voice_notes_changed();
        Ok(saved)
    }

    pub fn voice_reopen_note(&self, id: Uuid) -> Result<VoiceNote, String> {
        self.require_voice_unlocked("Unlock Cloak to view encrypted voice notes.")?;
        reopen_note(&self.data_dir(), id)
    }

    pub fn voice_delete_note(&self, id: Uuid) -> Result<(), String> {
        self.require_voice_unlocked("Unlock Cloak before deleting a voice note.")?;
        let root = self.data_dir();
        if !root.join(VOICE_NOTES_DB_FILE).exists() {
            return Ok(());
        }
        let msg = "Cloak could not delete this voice note. Try again.";
        with_voice_tx(&root, msg, |tx| {
            tx.execute("DELETE FROM voice_notes WHERE id=?1", [id.to_string()])
                .map(drop)
                .map_err(|_| msg.to_owned())
        })?;
        self.notify_voice_notes_changed();
        Ok(())
    }

    pub fn translation_issue(&self, (from, to): (&str, &str), text: &str) -> Option<String> {
        const LANGS: [&str; 6] = [
            "English",
            "French",
            "Spanish",
            "German",
            "Italian",
            "Portuguese",
        ];
        if from == to || !LANGS.contains(&from) || !LANGS.contains(&to) {
            return Some(format!(
                "{from} to {to} is unsupported offline. Choose another pair."
            ));
        }
        if self.running_model_worker().is_none() {
            return Some("Start a local model in Chat to translate.".into());
        }
        (text.trim().is_empty() || text.len() > 4096).then(|| "Enter up to 4 KB of text.".into())
    }

    pub fn translate_workspace_text(
        &self,
        text: String,
        (from, to): (&'static str, &'static str),
    ) -> impl Future<Output = Result<String, String>> + use<> {
        let issue = self.translation_issue((from, to), &text);
        let mut cancelled = self.voice_manager().translation_cancel.subscribe();
        let inner = Arc::clone(&self.inner);
        let g = self.lock_inner();
        let status = g.workspace_agent.managed_llama.status();
        let epoch = (g.meta.service_generation, g.meta.policy_epoch);
        async move {
            if let Some(reason) = issue {
                return Err(reason);
            }
            let changed = "The model or workspace changed. Translate again.";
            let failed = "The local model could not translate this text. Try again.";
            let current = || {
                let g = inner.lock().expect("service lock");
                !g.meta.locked
                    && epoch == (g.meta.service_generation, g.meta.policy_epoch)
                    && status.running
                    && g.workspace_agent.managed_llama.status() == status
            };
            let url = status
                .base_url
                .as_deref()
                .filter(|_| current())
                .ok_or(changed)?;
            let client = cloak_door::LocalLoopbackClient::new(url).map_err(|_| failed)?;
            let prompt = format!("Translate from {from} into {to}. Return only the translation.");
            let body = json!({
                "model": status.model_name, "temperature": 0, "max_tokens": 1536,
                "messages": [{"role": "system", "content": prompt}, {"role": "user", "content": text}]
            })
            .to_string();
            let reply = tokio::select! {
                biased;
                _ = cancelled.changed() => return Err(changed.into()),
                result = client.stream_chat_completions(body.as_bytes(), |_| {}) => {
                    result.map_err(|_| failed)?
                }
            };
            current().then_some(reply).ok_or_else(|| changed.into())
        }
    }

    async fn run_voice_summary(
        &self,
        id: Uuid,
        explicit_loopback_url: Option<String>,
        model_override: Option<String>,
        session: VoiceSummarySession,
    ) -> Result<VoiceNote, String> {
        let root = self.data_dir();
        let note = {
            let (root_r, reader) = (root.clone(), session.clone());
            tokio::task::spawn_blocking(move || {
                reader.check()?;
                reopen_note(&root_r, id)
            })
            .await
            .map_err(|_| "Cloak was interrupted. Try again.")??
        };
        let (managed_url, managed_model, readonly_dir) = {
            let g = session.current()?;
            let st = g.workspace_agent.managed_llama.status();
            (st.base_url, st.model_name, g.readonly_host_dir.clone())
        };
        let cfg: CloakConfig = readonly_dir
            .as_deref()
            .into_iter()
            .chain([root.as_path()])
            .find_map(|dir| read_json_err(&dir.join("config.json"), "config.json").ok())
            .unwrap_or_default();

        if let Some(explicit) = &explicit_loopback_url
            && !is_loopback_url(explicit)
        {
            return Err(format!(
                "Refused non-loopback summary endpoint '{explicit}'. \
                 Voice Note summaries only run on 127.0.0.1."
            ));
        }
        let (raw_url, suggested_model) = if let Some(url) =
            explicit_loopback_url.or_else(|| managed_url.filter(|u| is_loopback_url(u)))
        {
            (url, managed_model)
        } else if let Some(url) = cfg
            .local_server_url
            .or_else(|| std::env::var("CLOAK_LOCAL_SERVER_URL").ok())
        {
            if !is_loopback_url(&url) {
                return Err(NO_LOCAL_MODEL_MSG.to_owned());
            }
            (url, None)
        } else {
            session.check()?;
            let srv = discover_loopback_servers(Duration::from_millis(600))
                .await
                .into_iter()
                .find(|s| is_loopback_url(&s.base_url))
                .ok_or(NO_LOCAL_MODEL_MSG)?;
            (srv.base_url, srv.models.first().cloned())
        };
        let mut model_name = model_override
            .or(suggested_model)
            .unwrap_or(cfg.default_model);
        let canonical_url = canonicalize_loopback_to_numeric(&raw_url).ok_or(
            "Refused non-loopback summary endpoint. Voice Note summaries only run on 127.0.0.1.",
        )?;
        let upstream = LoopbackUpstreamAdapter::new(Some(canonical_url))
            .map_err(|e| format!("Local loopback server rejected: {e}"))?;
        let capped: String = note.transcript.trim().chars().take(32_000).collect();
        let prompt = format!(
            "Summarize the following offline voice note / meeting transcript (\"{}\") \
             strictly from the text provided.\n\
             Respond in exactly this format:\n\n\
             Summary:\n<2-4 concise sentences capturing key decisions and points>\n\n\
             Action Items:\n- <action item 1>\n- <action item 2>\n\
             (If there are no action items, write \"- None\".)\n\n\
             Transcript:\n{capped}",
            note.title
        );
        let body = serde_json::to_vec(&json!({
            "model": model_name,
            "messages": [{ "role": "user", "content": prompt }],
            "stream": true,
        }))
        .map_err(|e| format!("Could not encode summary request: {e}"))?;

        session.check()?;
        let mut rx = upstream
            .complete_stream(DoorRoute::Local, body, "", None)
            .await
            .map_err(|e| {
                format!(
                    "Local model on 127.0.0.1 could not summarize: {}",
                    e.message
                )
            })?;
        let mut reply = String::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::Started {
                    model_version: Some(v),
                    ..
                } if !v.trim().is_empty() => model_name = v,
                StreamEvent::TextDelta { text } => reply.push_str(&text),
                StreamEvent::Failed { message, .. } => {
                    return Err(format!("Local summary failed: {message}"));
                }
                _ => {}
            }
        }
        if reply.trim().is_empty() {
            return Err("Local model returned an empty summary.".to_owned());
        }
        let (summary, action_items) = parse_voice_note_summary(&reply);
        let updated = tokio::task::spawn_blocking(move || {
            session.check()?;
            with_voice_tx(&root, SUMMARY_UNSAVED_MSG, |tx| {
                session.check()?;
                let mut live = read_saved_note(tx, &root, id)?;
                live.local_summary = Some(summary);
                live.action_items = action_items;
                live.model_used = Some(model_name);
                let sealed = seal_voice_note(&root, &live)?;
                let current = session.current()?;
                tx.execute(
                    "UPDATE voice_notes SET sealed=?2 WHERE id=?1",
                    params![id.to_string(), sealed],
                )
                .map_err(|_| SUMMARY_UNSAVED_MSG)?;
                Ok((live, current))
            })
            .map(|(live, _)| live)
        })
        .await
        .map_err(|_| "Cloak was interrupted. Try again.")??;
        self.notify_voice_notes_changed();
        Ok(updated)
    }

    fn spawn_channel<T: Send + 'static>(
        &self,
        fut: impl Future<Output = T> + Send + 'static,
    ) -> smol::channel::Receiver<T> {
        let (tx, rx) = smol::channel::bounded(1);
        self.runtime_bridge().spawn(async move {
            let _ = tx.send(fut.await).await;
        });
        rx
    }

    pub fn voice_spawn_summarize_note_loopback(
        &self,
        id: Uuid,
        explicit_loopback_url: Option<String>,
        model_override: Option<String>,
    ) -> smol::channel::Receiver<Result<VoiceNote, String>> {
        let mgr = self.voice_manager();
        let g = self.inner.lock().expect("service lock");
        mgr.cancel_summary();
        let session = VoiceSummarySession {
            inner: Arc::clone(&self.inner),
            service_generation: g.meta.service_generation,
            policy_epoch: g.meta.policy_epoch,
            generation: mgr.summary_gen.subscribe(),
        };
        drop(g);
        let mut cancelled = session.generation.clone();
        let service = OffRuntimeServiceHandle::new(self.clone());
        self.spawn_channel(async move {
            tokio::select! {
                biased;
                _ = cancelled.changed() => Err(SUMMARY_CANCELLED.into()),
                res = service.get().run_voice_summary(id, explicit_loopback_url, model_override, session) => res,
            }
        })
    }

    pub fn voice_spawn_transcribe_local_wav(
        &self,
        wav_path: PathBuf,
    ) -> smol::channel::Receiver<Result<TranscribedWav, String>> {
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.spawn_channel(async move {
            tokio::task::spawn_blocking(move || {
                svc.get().transcribe_local_wav_with_duration(&wav_path)
            })
            .await
            .unwrap_or_else(|_| Err("WAV transcription interrupted.".to_owned()))
        })
    }
}

// In-Process 3-OS Supertonic 3 ONNX Runtime Engine (4-Stage Offline Pipeline)

#[derive(Deserialize)]
struct TtsConfigJson {
    ae: AeConfigJson,
    ttl: TtlConfigJson,
}

#[derive(Deserialize)]
struct AeConfigJson {
    sample_rate: usize,
    base_chunk_size: usize,
}

#[derive(Deserialize)]
struct TtlConfigJson {
    chunk_compress_factor: usize,
    latent_dim: usize,
}

#[derive(Deserialize)]
struct VoiceStyleJson {
    style_ttl: VoiceStyleComponentJson,
    style_dp: VoiceStyleComponentJson,
}

#[derive(Deserialize)]
struct VoiceStyleComponentJson {
    data: Vec<Vec<Vec<f32>>>,
    dims: Vec<usize>,
}

struct SupertonicVoiceStyle {
    ttl: (Vec<usize>, Vec<f32>),
    dp: (Vec<usize>, Vec<f32>),
}

fn read_json_err<T: serde::de::DeserializeOwned>(path: &Path, name: &str) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed reading {name}: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid {name}: {e}"))
}

fn flatten_style_component(c: VoiceStyleComponentJson) -> Result<(Vec<usize>, Vec<f32>), String> {
    if c.dims.is_empty() {
        return Err("Voice style tensor dimensions are empty.".to_owned());
    }
    let expected = c
        .dims
        .iter()
        .try_fold(1usize, |acc, &d| acc.checked_mul(d))
        .ok_or("Voice style tensor dimensions overflow.")?;
    let values: Vec<f32> = c.data.into_iter().flatten().flatten().collect();
    if values.len() != expected {
        return Err("Voice style tensor dimensions do not match data length.".to_owned());
    }
    Ok((c.dims, values))
}

fn shared_ort_env() -> Result<&'static ort::environment::Environment, String> {
    static ENV: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        ort::init()
            .with_name("cloak-supertonic3")
            .with_telemetry(false)
            .build()
            .map_err(|e| format!("ONNX Runtime environment init failed: {e}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

struct LoadedSupertonicEngine {
    sample_rate: usize,
    base_chunk_size: usize,
    chunk_compress_factor: usize,
    latent_dim: usize,
    indexer: Vec<i64>,
    style: SupertonicVoiceStyle,
    duration_predictor: Session,
    text_encoder: Session,
    vector_estimator: Session,
    vocoder: Session,
}

impl LoadedSupertonicEngine {
    fn load_cancellable<F: Fn() -> bool>(
        root_dir: &Path,
        is_cancelled: &F,
    ) -> Result<Option<Self>, String> {
        if is_cancelled() {
            return Ok(None);
        }
        let tts: TtsConfigJson = read_json_err(&root_dir.join("onnx/tts.json"), "tts.json")?;
        if tts.ae.sample_rate == 0
            || tts.ae.base_chunk_size == 0
            || tts.ttl.chunk_compress_factor == 0
            || tts.ttl.latent_dim == 0
        {
            return Err("Invalid tts.json: audio/latent dimensions must be non-zero.".to_owned());
        }
        let indexer: Vec<i64> = read_json_err(
            &root_dir.join("onnx/unicode_indexer.json"),
            "unicode_indexer.json",
        )?;
        let parsed_style: VoiceStyleJson = read_json_err(
            &root_dir.join(format!("voice_styles/{SUPERTONIC_VOICE_NAME}.json")),
            "voice style",
        )?;
        let style = SupertonicVoiceStyle {
            ttl: flatten_style_component(parsed_style.style_ttl)?,
            dp: flatten_style_component(parsed_style.style_dp)?,
        };
        let env = shared_ort_env()?;
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 4));
        let load = |rel: &str| -> Result<Option<Session>, String> {
            if is_cancelled() {
                return Ok(None);
            }
            Session::builder(env)
                .map_err(|e| format!("ONNX Runtime init failed ({rel}): {e}"))?
                .with_intra_threads(threads)
                .map_err(|e| format!("ONNX thread config failed ({rel}): {e}"))?
                .commit_from_file(root_dir.join(rel))
                .map(Some)
                .map_err(|e| format!("Failed loading ONNX model {rel}: {e}"))
        };
        let Some(duration_predictor) = load("onnx/duration_predictor.onnx")? else {
            return Ok(None);
        };
        let Some(text_encoder) = load("onnx/text_encoder.onnx")? else {
            return Ok(None);
        };
        let Some(vector_estimator) = load("onnx/vector_estimator.onnx")? else {
            return Ok(None);
        };
        let Some(vocoder) = load("onnx/vocoder.onnx")? else {
            return Ok(None);
        };
        Ok(Some(Self {
            sample_rate: tts.ae.sample_rate,
            base_chunk_size: tts.ae.base_chunk_size,
            chunk_compress_factor: tts.ttl.chunk_compress_factor,
            latent_dim: tts.ttl.latent_dim,
            indexer,
            style,
            duration_predictor,
            text_encoder,
            vector_estimator,
            vocoder,
        }))
    }

    fn synthesize_cancellable<F: Fn() -> bool>(
        &mut self,
        text: &str,
        deadline: Instant,
        is_cancelled: &F,
    ) -> Result<Option<(Vec<f32>, u32)>, String> {
        let chunks = supertonic_chunk_text(text, SUPERTONIC_MAX_CHUNK_LATIN);
        if chunks.is_empty() {
            return Err("There is nothing to read aloud.".to_owned());
        }
        let silence = (SUPERTONIC_SILENCE_SECONDS.max(0.0) * self.sample_rate as f32) as usize;
        let mut all = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            if is_cancelled() {
                return Ok(None);
            }
            if Instant::now() >= deadline {
                return Err("Supertonic synthesis timed out.".to_owned());
            }
            let Some(samples) = self.infer_chunk(chunk, deadline, is_cancelled)? else {
                return Ok(None);
            };
            if idx > 0 && silence > 0 {
                all.resize(all.len() + silence, 0.0);
            }
            all.extend_from_slice(&samples);
        }
        if all.is_empty() {
            return Err("Supertonic 3 produced empty audio.".to_owned());
        }
        Ok(Some((all, self.sample_rate as u32)))
    }

    fn infer_chunk<F: Fn() -> bool>(
        &mut self,
        chunk: &str,
        deadline: Instant,
        is_cancelled: &F,
    ) -> Result<Option<Vec<f32>>, String> {
        macro_rules! tensor {
            ($lbl:expr, $shape:expr, $data:expr) => {
                Tensor::from_array(($shape, $data))
                    .map_err(|e| format!("{} tensor error: {e}", $lbl))?
            };
        }
        macro_rules! extract {
            ($out:expr, $stage:expr) => {
                $out[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| format!("{} output extract failed: {e}", $stage))?
            };
        }

        let ids: Vec<i64> = supertonic_preprocess_text(chunk, "en")
            .chars()
            .map(|ch| self.indexer.get(ch as usize).copied().unwrap_or(-1))
            .collect();
        let text_len = ids.len();
        if text_len == 0 {
            return Ok(Some(Vec::new()));
        }
        let mask = |lbl: &str| {
            Tensor::from_array(([1usize, 1, text_len], vec![1.0_f32; text_len]))
                .map_err(|e| format!("{lbl} tensor error: {e}"))
        };
        let style_t = |pair: &(Vec<usize>, Vec<f32>), lbl: &str| {
            Tensor::from_array((pair.0.clone(), pair.1.clone()))
                .map_err(|e| format!("{lbl} tensor error: {e}"))
        };

        let dp_out = self
            .duration_predictor
            .run(ort::inputs![
                "text_ids" => tensor!("text_ids", [1usize, text_len], ids.clone()),
                "text_mask" => mask("text_mask")?,
                "style_dp" => style_t(&self.style.dp, "style_dp")?,
            ])
            .map_err(|e| format!("duration_predictor inference failed: {e}"))?;
        let safe_dur = extract!(dp_out, "duration_predictor")
            .1
            .first()
            .copied()
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.5);
        let duration =
            (safe_dur / SUPERTONIC_READ_ALOUD_SPEED.max(0.05)).clamp(0.05, MAX_CHUNK_DURATION_SECS);
        drop(dp_out);
        if is_cancelled() {
            return Ok(None);
        }

        let te_out = self
            .text_encoder
            .run(ort::inputs![
                "text_ids" => tensor!("text_encoder text_ids", [1usize, text_len], ids),
                "text_mask" => mask("text_encoder text_mask")?,
                "style_ttl" => style_t(&self.style.ttl, "style_ttl")?,
            ])
            .map_err(|e| format!("text_encoder inference failed: {e}"))?;
        let (te_shape, te_slice) = extract!(te_out, "text_encoder");
        let emb_shape: Vec<usize> = te_shape
            .iter()
            .map(|&d| {
                usize::try_from(d)
                    .map_err(|_| format!("text_encoder returned negative dimension {d}"))
            })
            .collect::<Result<_, _>>()?;
        let emb_data = te_slice.to_vec();
        drop(te_out);

        let wav_len = (duration.max(0.0) * self.sample_rate as f32) as usize;
        let chunk_size = self.base_chunk_size * self.chunk_compress_factor;
        if wav_len == 0 || chunk_size == 0 {
            return Ok(Some(Vec::new()));
        }
        let (latent_len, channels) = (
            wav_len.div_ceil(chunk_size),
            self.latent_dim * self.chunk_compress_factor,
        );
        let mut rng = rand::thread_rng();
        let mut latent: Vec<f32> = (0..channels * latent_len)
            .map(|_| {
                let (u1, u2) = (rng.r#gen::<f32>().max(1e-4), rng.r#gen::<f32>());
                (-2.0_f32 * u1.ln()).sqrt() * (2.0_f32 * std::f32::consts::PI * u2).cos()
            })
            .collect();
        let latent_mask = vec![1.0_f32; latent_len];

        for step in 0..SUPERTONIC_DEFAULT_STEPS {
            if is_cancelled() {
                return Ok(None);
            }
            if Instant::now() >= deadline {
                return Err("Supertonic synthesis timed out.".to_owned());
            }
            let ve_out = self
                .vector_estimator
                .run(ort::inputs![
                    "noisy_latent" => tensor!("noisy_latent", [1usize, channels, latent_len], latent),
                    "text_emb" => tensor!("text_emb", emb_shape.clone(), emb_data.clone()),
                    "style_ttl" => style_t(&self.style.ttl, "vector_estimator style_ttl")?,
                    "latent_mask" => tensor!("latent_mask", [1usize, 1, latent_len], latent_mask.clone()),
                    "text_mask" => mask("vector_estimator text_mask")?,
                    "current_step" => tensor!("current_step", [1usize], vec![step as f32]),
                    "total_step" => tensor!("total_step", [1usize], vec![SUPERTONIC_DEFAULT_STEPS as f32]),
                ])
                .map_err(|e| format!("vector_estimator step {step} failed: {e}"))?;
            latent = extract!(ve_out, "vector_estimator").1.to_vec();
            let expected = channels.saturating_mul(latent_len);
            if latent.len() != expected {
                return Err(format!(
                    "vector_estimator step {step} returned {} floats (expected {expected})",
                    latent.len()
                ));
            }
        }
        if is_cancelled() {
            return Ok(None);
        }

        let voc_out = self
            .vocoder
            .run(ort::inputs![
                "latent" => tensor!("vocoder latent", [1usize, channels, latent_len], latent)
            ])
            .map_err(|e| format!("vocoder inference failed: {e}"))?;
        let wav = extract!(voc_out, "vocoder").1;
        let trim = ((self.sample_rate as f32 * duration) as usize).min(wav.len());
        Ok(Some(if trim > 0 {
            wav[..trim].to_vec()
        } else {
            wav.to_vec()
        }))
    }
}

fn supertonic_preprocess_text(raw: &str, lang: &str) -> String {
    let mut text: String = raw
        .nfkd()
        .filter_map(|ch| match ch {
            '\u{1F300}'..='\u{1F64F}'
            | '\u{1F680}'..='\u{1FAFF}'
            | '\u{2600}'..='\u{27BF}'
            | '\u{1F1E6}'..='\u{1F1FF}'
            | '©'
            | '\\' => None,
            '–' | '‑' | '—' => Some('-'),
            '“' | '”' => Some('"'),
            '‘' | '’' | '´' | '`' => Some('\''),
            '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' => Some(' '),
            _ => Some(ch),
        })
        .collect();
    text = text
        .replace('@', " at ")
        .replace("e.g.,", "for example, ")
        .replace("i.e.,", "that is, ");
    for spaced in [" ,", " .", " !", " ?", " ;", " :", " '"] {
        text = text.replace(spaced, &spaced[1..]);
    }
    for (dup, single) in [("\"\"", "\""), ("''", "'")] {
        while text.contains(dup) {
            text = text.replace(dup, single);
        }
    }
    let mut out = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() {
        return String::new();
    }
    const END_PUNCTUATION: &str = ".!?;:,'\"“”‘’)]}…。」』】〉》›»";
    if !out.ends_with(|ch| END_PUNCTUATION.contains(ch)) {
        out.push('.');
    }
    format!("<{lang}>{out}</{lang}>")
}

fn supertonic_chunk_text(raw: &str, max_len: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let lines: Vec<_> = raw.trim().lines().collect();
    for group in lines
        .split(|l| l.trim().is_empty())
        .filter(|g| !g.is_empty())
    {
        let joined = group.join("\n");
        let p = joined.trim();
        if p.chars().count() <= max_len {
            chunks.push(p.to_owned());
        } else {
            pack_with(split_sentences(p), " ", max_len, &mut chunks, |s, out| {
                pack_with(s.split(','), ", ", max_len, out, |clause, out| {
                    pack_with(clause.split_whitespace(), " ", max_len, out, |w, out| {
                        out.push(w.into())
                    })
                });
            });
        }
    }
    chunks
}

fn split_sentences(text: &str) -> Vec<&str> {
    const ABBRS: [&str; 21] = [
        "Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Sr.", "Jr.", "St.", "Ave.", "Rd.", "Blvd.", "Dept.",
        "Inc.", "Ltd.", "Co.", "Corp.", "etc.", "vs.", "i.e.", "e.g.", "Ph.D.",
    ];
    let (mut sentences, mut start) = (Vec::new(), 0);
    for (index, mark) in text.match_indices(['.', '!', '?']) {
        let end = index + mark.len();
        let sentence = text[start..end].trim();
        if text[end..].starts_with(char::is_whitespace)
            && !ABBRS.iter().any(|a| sentence.ends_with(a))
        {
            sentences.push(sentence);
            start = end;
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        sentences.push(tail);
    }
    sentences
}

fn pack_with<'a>(
    items: impl IntoIterator<Item = &'a str>,
    sep: &str,
    max_len: usize,
    out: &mut Vec<String>,
    mut overflow: impl FnMut(&str, &mut Vec<String>),
) {
    let mut cur = String::new();
    let flush = |buf: &mut String, dest: &mut Vec<String>| {
        if !buf.is_empty() {
            dest.push(std::mem::take(buf));
        }
    };
    for s in items.into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        if s.chars().count() > max_len {
            flush(&mut cur, out);
            overflow(s, out);
            continue;
        }
        if !cur.is_empty() && cur.chars().count() + s.chars().count() + sep.len() > max_len {
            flush(&mut cur, out);
        }
        if !cur.is_empty() {
            cur.push_str(sep);
        }
        cur.push_str(s);
    }
    flush(&mut cur, out);
}

fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    for chunk in [
        &b"RIFF"[..],
        &(36 + data_bytes).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &sample_rate.to_le_bytes(),
        &(sample_rate * 2).to_le_bytes(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
        b"data",
        &data_bytes.to_le_bytes(),
    ] {
        out.extend_from_slice(chunk);
    }
    for &s in samples {
        let finite = if s.is_finite() {
            s.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        out.extend_from_slice(&((finite * 32767.0).round() as i16).to_le_bytes());
    }
    out
}

fn run_cancellable_in_process_synthesis(
    mgr: &VoiceDomainManager,
    expected_gen: u64,
    synth_cancel: &AtomicBool,
    wav_path: &Path,
    spoken: &str,
) -> Result<bool, String> {
    let is_cancelled = || {
        synth_cancel.load(Ordering::SeqCst)
            || lock_unpoison(&mgr.playback).playback_gen != expected_gen
    };
    if is_cancelled() {
        return Ok(false);
    }
    let mut eng_guard = lock_unpoison(&mgr.engine);
    if is_cancelled() {
        return Ok(false);
    }
    if eng_guard.is_none() {
        let Some(loaded) =
            LoadedSupertonicEngine::load_cancellable(&mgr.supertonic_root, &is_cancelled)?
        else {
            return Ok(false);
        };
        {
            let mut pk = lock_unpoison(&mgr.pack);
            // Re-check `synth_cancel` inside `pack` lock for happens-before with `voice_stop_playback`.
            if synth_cancel.load(Ordering::SeqCst) {
                drop((pk, loaded));
                return Ok(false);
            }
            pk.mark_loaded()?;
        }
        *eng_guard = Some(loaded);
    }
    let engine = eng_guard
        .as_mut()
        .ok_or("Supertonic 3 engine unavailable.")?;
    let Some((samples, sample_rate)) =
        engine.synthesize_cancellable(spoken, Instant::now() + SYNTH_TIMEOUT, &is_cancelled)?
    else {
        return Ok(false);
    };
    drop(eng_guard);
    if is_cancelled() {
        return Ok(false);
    }
    let wav_bytes = encode_pcm16_wav(&samples, sample_rate);
    if wav_bytes.len() < 44 || !has_wav_header(&wav_bytes) {
        return Err("Supertonic 3 produced invalid WAV output.".to_owned());
    }
    fs::write(wav_path, &wav_bytes)
        .map_err(|e| format!("Failed writing synthesized WAV audio: {e}"))?;
    let _ = set_owner_only_file_permissions(wav_path);
    Ok(true)
}

/// Polls the active `PlaybackRuntime` child until exit, cancellation, or optional deadline.
/// Returns `Ok(None)` if superseded/stopped, `Ok(Some(status))` on exit, or `Err` on timeout/IO.
fn poll_playback_child(
    mgr: &VoiceDomainManager,
    expected_gen: u64,
    deadline: Option<Instant>,
    err_prefix: &str,
) -> Result<Option<ExitStatus>, String> {
    loop {
        {
            let Some(mut pb) = mgr.current_playback(expected_gen) else {
                return Ok(None);
            };
            let Some(child) = pb.child.as_mut() else {
                return Ok(None);
            };
            let done = match child.try_wait() {
                Ok(Some(st)) => Some(Ok(Some(st))),
                Ok(None) if deadline.is_some_and(|d| Instant::now() >= d) => {
                    terminate_voice_child(pb.child.take(), pb.child_job.take());
                    return Err("Supertonic synthesis timed out.".to_owned());
                }
                Ok(None) => None,
                Err(e) => Some(Err(format!("{err_prefix}: {e}"))),
            };
            if let Some(done) = done {
                pb.child = None;
                pb.child_job = None;
                if deadline.is_none()
                    && let Some(wav) = pb.temp_wav.take()
                {
                    let _ = fs::remove_file(wav);
                }
                return done;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn run_cancellable_external_synthesis(
    mgr: &VoiceDomainManager,
    expected_gen: u64,
    runtime_bin: &Path,
    wav_path: &Path,
    spoken: &str,
) -> Result<bool, String> {
    reject_symlink_path(runtime_bin).map_err(|e| format!("Supertonic runtime rejected: {e}"))?;
    if !is_executable_file(runtime_bin) {
        return Err("Supertonic runtime is missing or not a regular executable.".into());
    }
    cloak_core::verify_sidecar_before_spawn(runtime_bin)
        .map_err(|e| format!("Supertonic runtime integrity check failed: {e}"))?;
    let mut cmd = Command::new(runtime_bin);
    cmd.args([
        "--model-dir",
        &mgr.supertonic_root.to_string_lossy(),
        "--voice",
        SUPERTONIC_VOICE_NAME,
        "--out",
        &wav_path.to_string_lossy(),
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    let (mut child, job) = spawn_voice_child(cmd, "Failed to start Supertonic runtime")?;
    let (stderr_pipe, stdin_pipe) = (child.stderr.take(), child.stdin.take());
    {
        let mut pb = lock_unpoison(&mgr.playback);
        if pb.playback_gen != expected_gen {
            terminate_voice_child(Some(child), job);
            return Ok(false);
        }
        pb.child = Some(child);
        pb.child_job = job;
    }
    let stderr_thr = std::thread::spawn(move || read_stderr(stderr_pipe, 16 * 1024));
    if let Some(mut stdin) = stdin_pipe {
        let _ = stdin.write_all(spoken.as_bytes());
    }
    let Some(status) = poll_playback_child(
        mgr,
        expected_gen,
        Some(Instant::now() + SYNTH_TIMEOUT),
        "Supertonic runtime failed",
    )?
    else {
        return Ok(false);
    };
    let stderr = stderr_thr.join().unwrap_or_default();
    if !status.success() {
        let detail = if stderr.is_empty() {
            format!("exit status {status}")
        } else {
            stderr
        };
        return Err(format!("Supertonic synthesis failed: {detail}"));
    }
    let header =
        fs::read(wav_path).map_err(|e| format!("Supertonic did not produce WAV audio: {e}"))?;
    if header.len() < 44 || !has_wav_header(&header) {
        return Err("Supertonic runtime produced invalid WAV output.".to_owned());
    }
    Ok(true)
}
