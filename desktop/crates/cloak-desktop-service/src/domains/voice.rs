//! 3-OS Local Voice service domain:
//! - Capability A: Speech Output (Supertonic 3 offline TTS, 7-file SHA-256 pins,
//!   `MemoryGovernor` admission, 60-second idle unload, policy-downgrade download teardown,
//!   and narrow per-OS audio playback adapter).
//! - Capability B: On-Device Dictation (honest per-OS availability, `initial_prefix` draft
//!   preservation, live-edit sync, generation-token fencing, zero cloud speech).
//! - Capability C: Encrypted Voice Notes (`voice-inbox.sqlite3` encrypted at rest with
//!   `cloak_core::SecretStore` and `"regents-cloak/voice/v1/{id}"`, strictly `127.0.0.1`
//!   loopback local summarization).

use chrono::Utc;
use cloak_core::memory_governor::{AuxiliaryRuntimeKind, LeasePriority};
use cloak_core::models::{
    DEFAULT_HUGGINGFACE_BASE_URL, ModelError, ModelFileSpec, PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
    download_files_with_cancel, local_weight_search_roots, partial_downloaded_bytes,
};
use cloak_core::security_profile::{DoorRoute, check_provisioning_allowed};
use cloak_core::state::CloakConfig;
use cloak_core::storage::{
    PathKeyedCache, ProcessJobObject, SecretStore, configure_child_death_signal,
    make_owner_only_dir, open_regular_file_no_follow, reject_symlink_path,
    set_owner_only_file_permissions,
};
use cloak_core::{DEFAULT_AUXILIARY_IDLE_TIMEOUT, sha256_file_hex};
use cloak_door::{
    LoopbackUpstreamAdapter, StreamEvent, UpstreamAdapter, canonicalize_loopback_to_numeric,
    discover_loopback_servers, is_loopback_url,
};
use ort::{session::Session, value::Tensor};
use rand::RngExt;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use crate::service::{DesktopService, ServiceInner, wire_to_profile};

#[cfg(feature = "fixture-pilot")]
pub use cloak_door::ManagedLlamaConfig;

/// Hugging Face repository pinned for Supertonic 3 offline neural read-aloud.
pub const SUPERTONIC_REPO: &str = "Supertone/supertonic-3";
/// Exact immutable Git revision pinned for Supertonic 3.
pub const SUPERTONIC_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";
/// Stable local model folder identifier under `<data_dir>/models/`.
pub const SUPERTONIC_MODEL_ID: &str = "supertonic-3";
/// Default Supertonic 3 speaker voice style.
pub const SUPERTONIC_VOICE_NAME: &str = "F1";
/// Default diffusion denoising steps for Supertonic 3 offline synthesis.
pub const SUPERTONIC_DEFAULT_STEPS: usize = 8;
/// Default read-aloud speech speed multiplier.
pub const SUPERTONIC_READ_ALOUD_SPEED: f32 = 1.5;
/// Inter-chunk silence inserted between synthesized text chunks (seconds).
pub const SUPERTONIC_SILENCE_SECONDS: f32 = 0.05;
/// Maximum Latin character chunk length fed per Supertonic 3 inference pass.
pub const SUPERTONIC_MAX_CHUNK_LATIN: usize = 70;
/// Default auxiliary idle eviction timeout (60 seconds).
pub const SUPERTONIC_IDLE_UNLOAD_TIMEOUT: Duration = DEFAULT_AUXILIARY_IDLE_TIMEOUT;
/// Estimated resident memory footprint reserved through `MemoryGovernor` (260 MiB).
pub const SUPERTONIC_ESTIMATED_BYTES: u64 = 260 << 20;
/// Exact byte sum across all 7 pinned Supertonic 3 files.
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

/// Pinned SHA-256 manifest entry for one Supertonic 3 artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupertonicFilePin {
    pub rel_path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// Static compile-time pin specification for the authoritative 7-file Supertonic 3 bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaticSupertonicPin {
    pub rel_path: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

impl StaticSupertonicPin {
    pub fn to_owned_pin(self) -> SupertonicFilePin {
        SupertonicFilePin {
            rel_path: self.rel_path.to_owned(),
            bytes: self.bytes,
            sha256: self.sha256.to_owned(),
        }
    }
}

const fn pin(rel_path: &'static str, bytes: u64, sha256: &'static str) -> StaticSupertonicPin {
    StaticSupertonicPin {
        rel_path,
        bytes,
        sha256,
    }
}

/// Authoritative 7-file SHA-256 manifest matching `windows/src-tauri/src/supertonic.rs`.
pub const SUPERTONIC_PINS: [StaticSupertonicPin; 7] = [
    pin(
        "onnx/duration_predictor.onnx",
        3_700_147,
        "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db",
    ),
    pin(
        "onnx/text_encoder.onnx",
        36_416_150,
        "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff",
    ),
    pin(
        "onnx/vector_estimator.onnx",
        256_534_781,
        "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c",
    ),
    pin(
        "onnx/vocoder.onnx",
        101_424_195,
        "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba",
    ),
    pin(
        "onnx/tts.json",
        8_253,
        "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09",
    ),
    pin(
        "onnx/unicode_indexer.json",
        277_676,
        "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f",
    ),
    pin(
        "voice_styles/F1.json",
        292_046,
        "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2",
    ),
];

fn default_supertonic_pins() -> Vec<SupertonicFilePin> {
    SUPERTONIC_PINS
        .map(StaticSupertonicPin::to_owned_pin)
        .into()
}

/// Converts Supertonic file pins into `cloak_core::models::ModelFileSpec` download entries.
pub fn supertonic_file_specs(pins: &[SupertonicFilePin]) -> Vec<ModelFileSpec> {
    pins.iter()
        .map(|p| ModelFileSpec {
            path: p.rel_path.clone(),
            remote_path: p.rel_path.clone(),
            source_repo: SUPERTONIC_REPO.to_owned(),
            source_revision: SUPERTONIC_REVISION.to_owned(),
            size: p.bytes,
            sha256: p.sha256.clone(),
        })
        .collect()
}

/// Capability A — Supertonic 3 offline TTS pack installation state.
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

/// Capability A — Active speech synthesis & local audio playback state (fenced by `turn_id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum PlaybackState {
    Idle,
    Synthesizing { turn_id: String },
    Playing { turn_id: String },
    Error { reason: String },
}

/// Honest per-OS capability summary for Speech Output (Supertonic 3 + local audio playback).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechOutputCapability {
    pub os: String,
    pub engine_label: String,
    pub audio_backend: Option<String>,
    /// True out of the box via the built-in in-process `ort` ONNX Runtime engine (or explicit
    /// `CLOAK_SUPERTONIC_BIN` override if configured).
    pub synthesis_runtime_ready: bool,
    pub unavailable_reason: Option<String>,
}

impl SpeechOutputCapability {
    pub fn for_os(os: &str, _data_dir: &Path) -> Self {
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

/// Capability B — Honest per-OS on-device dictation capability (never cloud speech).
///
/// Strictly separates OS support, live microphone helper readiness (`live_mic_available`),
/// and offline local WAV import readiness (`local_wav_import_available`).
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
    pub fn for_os(os: &str) -> Self {
        Self::for_os_with_data_dir(os, None)
    }

    pub fn for_os_with_data_dir(os: &str, data_dir: Option<&Path>) -> Self {
        let helper_staged = locate_dictation_helper(data_dir).is_some();
        let os_supported = matches!(os, "macos" | "windows");
        let live = os_supported && helper_staged;
        let (engine_name, detail, unavailable) = match os {
            "macos" => (
                "Apple Speech (on-device)",
                if live {
                    "On-device macOS dictation via Apple Speech (`cloak-dictate` · \
                     zero cloud audio upload)."
                } else {
                    "On-device macOS Apple Speech helper (`cloak-dictate`) not bundled yet \
                     (zero cloud speech)."
                },
                "On-device Apple Speech dictation helper (`cloak-dictate`) is not bundled in \
                 this GPUI build yet. Your active draft stays untouched.",
            ),
            "windows" => (
                "Windows Speech (local helper)",
                if live {
                    "On-device Windows Speech live mic + local WAV transcription \
                     (voice-transcribe.ps1 · zero cloud audio upload)."
                } else {
                    "Offline local WAV transcription via Windows Speech (voice-transcribe.ps1) \
                     is ready; live microphone dictation runtime is not bundled yet."
                },
                "Live microphone dictation runtime is not bundled in this GPUI build yet \
                 (offline local WAV import via Windows Speech is available in Local -> Voice).",
            ),
            _ => (
                "Unavailable on Linux",
                "On-device offline speech-to-text is not yet available on Linux \
                 (no local offline STT worker is staged).",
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

/// Capability B — Live on-device dictation state preserving `initial_prefix`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum DictationState {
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

/// Capability C — Voice Note capture origin (interoperable with `workspace_voice.rs`).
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

/// Capability C — Encrypted Voice Note record stored in `voice-inbox.sqlite3`.
///
/// Field names and serde casing match `windows/src-tauri/src/workspace_voice.rs` exactly so
/// encrypted records are interoperable between `0.11.5` Windows/Linux and GPUI desktop builds.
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

/// Output of on-device PCM WAV transcription including parsed audio duration.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscribedWav {
    pub transcript: String,
    pub duration_seconds: f64,
}

/// Read-only, strictly side-effect-free snapshot of all 3 Local Voice capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDomainSnapshot {
    pub pack_state: VoicePackState,
    pub playback_state: PlaybackState,
    /// All pinned files are present at their expected sizes.
    pub pack_installed: bool,
    /// Playback checks the file digests before using the installed weights.
    pub synthesis_available: bool,
    /// True ONLY when an on-device live-microphone dictation helper is actually present on this host.
    pub live_mic_available: bool,
    /// True when offline local PCM WAV transcription is available (distinct from live microphone).
    pub local_wav_import_available: bool,
    pub speech_output_capability: SpeechOutputCapability,
    pub dictation_capability: DictationCapability,
    pub dictation_state: DictationState,
    /// Most recent cleanly completed dictation `(generation, composed_draft)` so fast
    /// one-shot dictation helpers never drop their final transcript before the next UI frame.
    pub dictation_last_completed: Option<(u64, String)>,
    pub pack_total_bytes: u64,
    pub pack_file_count: usize,
    pub idle_unload_secs: u64,
    pub voice_notes_db_path: PathBuf,
    pub notes_revision: u64,
}

/// Appends dictated `transcript` cleanly onto `initial_prefix` without ever clobbering the user's
/// active Chat draft (exact parity with `VoiceText.swift::merge(prefix:transcript:)`).
pub fn compose_dictated_draft(initial_prefix: &str, transcript: &str) -> String {
    let cleaned = transcript.trim();
    if cleaned.is_empty() {
        return initial_prefix.to_owned();
    }
    if initial_prefix.is_empty() || initial_prefix.ends_with(char::is_whitespace) {
        format!("{initial_prefix}{cleaned}")
    } else {
        format!("{initial_prefix} {cleaned}")
    }
}

/// Strips markdown, fenced code blocks, and `<think>` blocks for natural offline read-aloud.
pub fn spoken_text_from_markdown(markdown: &str) -> String {
    let mut visible = String::new();
    let mut rest = markdown.trim();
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
    let mut lines_out = Vec::new();
    let mut in_fence = false;
    for line in visible.lines().map(str::trim) {
        if line.starts_with("```") {
            in_fence = !in_fence;
            if in_fence {
                lines_out.push("Code block omitted.".to_owned());
            }
            continue;
        }
        if in_fence || line.is_empty() || is_horizontal_rule(line) {
            continue;
        }
        let inline = clean_inline_markdown(strip_heading_or_quote_or_bullet(line));
        let collapsed = inline.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() && collapsed != "." {
            lines_out.push(collapsed);
        }
    }
    let normalized = lines_out.join(". ").replace("..", ".").replace(". .", ".");
    let final_txt = normalized.trim();
    if final_txt == "." {
        String::new()
    } else {
        final_txt.to_owned()
    }
}

fn is_horizontal_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3 && compact.chars().all(|c| matches!(c, '-' | '*' | '_'))
}

fn strip_heading_or_quote_or_bullet(mut line: &str) -> &str {
    loop {
        let hashes = line.bytes().take_while(|&byte| byte == b'#').count();
        let rest = if (1..=6).contains(&hashes) {
            line[hashes..].strip_prefix(' ')
        } else {
            [">", "- ", "* ", "+ "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
        };
        let Some(rest) = rest else {
            return line;
        };
        line = rest.trim_start();
    }
}

fn clean_inline_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        if ch == '['
            && let Some((label, target)) = after.split_once(']')
            && let Some((_, tail)) = target.strip_prefix('(').and_then(|url| url.split_once(')'))
        {
            out.push_str(label);
            rest = tail;
            continue;
        }
        if matches!(ch, 'h' | 'H')
            && ["http://", "https://"].iter().any(|scheme| {
                rest.get(..scheme.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            })
        {
            out.push_str("link");
            rest = rest.trim_start_matches(|ch: char| !ch.is_whitespace());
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

/// Parses duration in seconds from a validated RIFF/WAVE PCM buffer.
pub fn parse_pcm_wav_duration_secs(data: &[u8]) -> Option<f64> {
    if data.len() < 44 || !has_wav_header(data) {
        return None;
    }
    let mut pos = 12usize;
    let (mut byte_rate, mut data_bytes) = (None::<u32>, None::<u32>);
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?);
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(size as usize);
        if id == b"fmt " && body_start + 12 <= data.len() {
            byte_rate = Some(u32::from_le_bytes(
                data[body_start + 8..body_start + 12].try_into().ok()?,
            ));
        } else if id == b"data" {
            let actual = (data.len().saturating_sub(body_start)).min(size as usize) as u32;
            data_bytes = Some(actual);
        }
        let padded = (size as usize).saturating_add((size as usize) & 1);
        pos = body_start.saturating_add(padded);
        if body_end > data.len() {
            break;
        }
    }
    let rate = byte_rate.filter(|&r| r > 0)? as f64;
    let bytes = data_bytes? as f64;
    let secs = bytes / rate;
    (secs.is_finite() && secs >= 0.0).then_some(secs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoiceDownloadStop {
    Pause,
    Cancel,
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
    // Set only while loaded, including when a download temporarily replaces the Ready state.
    last_used: Option<Instant>,
    stop_tx: Option<oneshot::Sender<VoiceDownloadStop>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    abort_handle: Option<tokio::task::AbortHandle>,
    idle_task_abort: Option<tokio::task::AbortHandle>,
    pins: Vec<SupertonicFilePin>,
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
        let pins = default_supertonic_pins();
        let initial_state = scan_disk_state_with_pins(&supertonic_root, &pins, false);
        Self {
            data_dir,
            supertonic_root,
            pack: Mutex::new(PackRuntime {
                state: initial_state,
                download_gen: 1,
                pending_stop: None,
                last_used: None,
                stop_tx: None,
                cancel_flag: None,
                abort_handle: None,
                idle_task_abort: None,
                pins,
            }),
            engine: Mutex::new(None),
            playback: Mutex::new(PlaybackRuntime {
                state: PlaybackState::Idle,
                playback_gen: 1,
                governor_in_flight: false,
                synth_cancel: None,
                child: None,
                child_job: None,
                task_abort: None,
                temp_wav: None,
            }),
            dictation: Mutex::new(DictationRuntime {
                state: DictationState::Idle,
                dictation_gen: 1,
                stopping: false,
                original_prefix: String::new(),
                prefix_text: String::new(),
                finalized_text: String::new(),
                last_emitted_draft: String::new(),
                last_completed: None,
                child_stdin: None,
                child: None,
                child_job: None,
                task_abort: None,
            }),
            dictation_stream_done: Arc::new((Mutex::new(0), Condvar::new())),
            download_gate: Arc::new(tokio::sync::Mutex::new(())),
            summary_gen: watch::channel(0).0,
            translation_cancel: watch::channel(()).0,
            notes_revision: AtomicU64::new(1),
        }
    }

    fn cancel_summary(&self) {
        self.summary_gen
            .send_modify(|generation| *generation = generation.saturating_add(1));
    }

    fn lock_pack(&self) -> MutexGuard<'_, PackRuntime> {
        self.pack.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_engine(&self) -> MutexGuard<'_, Option<LoadedSupertonicEngine>> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_playback(&self) -> MutexGuard<'_, PlaybackRuntime> {
        self.playback.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn current_playback(&self, generation: u64) -> Option<MutexGuard<'_, PlaybackRuntime>> {
        let playback = self.lock_playback();
        (playback.playback_gen == generation).then_some(playback)
    }

    fn lock_dictation(&self) -> MutexGuard<'_, DictationRuntime> {
        self.dictation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn current_dictation(&self, generation: u64) -> Option<MutexGuard<'_, DictationRuntime>> {
        let dictation = self.lock_dictation();
        (dictation.dictation_gen == generation).then_some(dictation)
    }

    fn drop_loaded_engine(&self) {
        *self.lock_engine() = None;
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
        let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if finished_gen > *done {
            *done = finished_gen;
        }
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

/// Removes partial checkpoints and any incomplete pack artifacts (never deletes a complete pack).
fn remove_incomplete_download_files(
    root: &Path,
    pins: &[SupertonicFilePin],
) -> std::io::Result<()> {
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
    let all_present =
        !pins.is_empty() && pins.iter().all(|p| file_matches_size_no_symlink(root, p));
    for p in pins {
        let dest = root.join(&p.rel_path);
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
    let result = if remove_pack {
        remove_pack_dir(root)
    } else {
        remove_incomplete_download_files(root, &pack.pins)
    };
    let disk = scan_disk_state_with_pins(root, &pack.pins, pack.last_used.is_some());
    if result.is_err() && (!remove_pack || disk == VoicePackState::NotInstalled) {
        return VoicePackState::Failed {
            reason:
                "Some voice pack files could not be removed. Check file permissions and try again."
                    .into(),
        };
    }
    disk
}

fn file_matches_size_no_symlink(root: &Path, pin: &SupertonicFilePin) -> bool {
    let path = root.join(&pin.rel_path);
    reject_symlink_path(&path).is_ok()
        && fs::symlink_metadata(&path)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.len() == pin.bytes)
}

fn pins_total_bytes(pins: &[SupertonicFilePin]) -> u64 {
    pins.iter().map(|p| p.bytes).sum()
}

/// Strictly side-effect-free disk inspection of Supertonic pack state.
fn scan_disk_state_with_pins(
    root: &Path,
    pins: &[SupertonicFilePin],
    loaded: bool,
) -> VoicePackState {
    if pins.is_empty() || !root.exists() {
        return VoicePackState::NotInstalled;
    }
    let total = pins_total_bytes(pins);
    let (mut downloaded, mut all_present, mut has_any) = (0u64, true, false);
    for p in pins {
        if file_matches_size_no_symlink(root, p) {
            downloaded = downloaded.saturating_add(p.bytes);
            has_any = true;
            continue;
        }
        all_present = false;
        let part = with_suffix(&root.join(&p.rel_path), ".part");
        if reject_symlink_path(&part).is_ok()
            && reject_symlink_path(&with_suffix(&part, ".json")).is_ok()
            && part.is_file()
        {
            let got = partial_downloaded_bytes(&part, p.bytes);
            downloaded = downloaded.saturating_add(got);
            has_any |= got > 0;
        }
    }
    if all_present {
        VoicePackState::Ready { loaded }
    } else if has_any {
        VoicePackState::Paused {
            downloaded_bytes: downloaded.min(total),
            total_bytes: total,
        }
    } else {
        VoicePackState::NotInstalled
    }
}

/// Verifies every pinned file exists as a regular non-symlink file with exact size and SHA-256.
pub fn verify_supertonic_pins_in_dir(root: &Path, pins: &[SupertonicFilePin]) -> bool {
    !pins.is_empty()
        && pins.iter().all(|p| {
            file_matches_size_no_symlink(root, p)
                && sha256_file_hex(&root.join(&p.rel_path))
                    .is_ok_and(|hex| hex.eq_ignore_ascii_case(&p.sha256))
        })
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|d| d.join(binary))
        .find(|p| p.is_file())
}

fn system_powershell() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

fn audio_player(os: &str) -> Option<(PathBuf, &'static str)> {
    match os {
        "macos" => {
            let system = PathBuf::from("/usr/bin/afplay");
            let bin = if system.is_file() {
                system
            } else {
                find_in_path("afplay")?
            };
            Some((bin, "afplay (CoreAudio)"))
        }
        "windows" => Some((system_powershell(), "PowerShell SoundPlayer (WAV)")),
        _ => find_in_path("paplay")
            .map(|bin| (bin, "paplay (PulseAudio / PipeWire)"))
            .or_else(|| find_in_path("aplay").map(|bin| (bin, "aplay (ALSA)"))),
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
    let path = cloak_core::env_override_binary("CLOAK_SUPERTONIC_BIN")?;
    is_executable_file(&path).then_some(path)
}

/// Returns ordered bundle-relative candidate locations for a companion helper binary alongside
/// `exe_path`, checking the executable directory plus macOS bundle `../Helpers/` and `../MacOS/`.
pub fn candidate_bundle_helper_paths(exe_path: &Path, bin_name: &str) -> Vec<PathBuf> {
    let Some(exe_dir) = exe_path.parent() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(3);
    let mut add = |dir: &Path| {
        let candidate = dir.join(bin_name);
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    if let Some(contents) = exe_dir.parent() {
        add(&contents.join("Helpers"));
        add(&contents.join("MacOS"));
        #[cfg(all(unix, not(target_os = "macos")))]
        for dir in ["lib/regents-cloak", "lib/Regents Cloak"] {
            add(&contents.join(dir));
        }
    }
    #[cfg(windows)]
    add(&exe_dir.join("binaries"));
    add(exe_dir);
    out
}

fn is_non_symlink_executable(path: &Path) -> bool {
    is_executable_file(path) && cloak_core::storage::reject_symlink_path(path).is_ok()
}

fn verified_dictation_helper(data_dir: &Path, missing: &str) -> Result<PathBuf, String> {
    let path = locate_dictation_helper(Some(data_dir)).ok_or(missing)?;
    reject_symlink_path(&path).map_err(|e| format!("On-device dictation helper rejected: {e}"))?;
    cloak_core::verify_sidecar_before_spawn(&path)
        .map_err(|e| format!("On-device dictation helper integrity check failed: {e}"))?;
    Ok(path)
}

/// Locates an on-device dictation helper (`cloak-dictate`) using an explicit executable path for
/// deterministic bundle discovery (debug env/`<data_dir>/bin/` -> installed bundle dirs).
pub fn locate_dictation_helper_from(
    exe_path: Option<&Path>,
    data_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(p) = cloak_core::env_override_binary("CLOAK_DICTATION_BIN")
        && is_non_symlink_executable(&p)
    {
        return Some(p);
    }
    let bin_name = if cfg!(windows) {
        "cloak-dictate.exe"
    } else {
        "cloak-dictate"
    };
    if cfg!(debug_assertions)
        && let Some(dir) = data_dir
    {
        let in_data = dir.join("bin").join(bin_name);
        if is_non_symlink_executable(&in_data) {
            return Some(in_data);
        }
    }
    candidate_bundle_helper_paths(exe_path?, bin_name)
        .into_iter()
        .find(|p| is_non_symlink_executable(p))
}

fn locate_dictation_helper(data_dir: Option<&Path>) -> Option<PathBuf> {
    let current_exe = std::env::current_exe().ok();
    locate_dictation_helper_from(current_exe.as_deref(), data_dir)
}

fn spawn_voice_child(
    mut cmd: Command,
    label: &str,
) -> Result<(Child, Option<ProcessJobObject>), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    configure_child_death_signal(&mut cmd);
    let child = cmd.spawn().map_err(|e| format!("{label}: {e}"))?;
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
    let (bin, _) = audio_player(std::env::consts::OS).ok_or_else(|| {
        if cfg!(target_os = "macos") {
            "macOS audio playback backend (`afplay`) was not found.".to_owned()
        } else {
            "No local Linux audio playback backend found. Install `paplay` \
             (PulseAudio/PipeWire) or `aplay` (ALSA)."
                .to_owned()
        }
    })?;
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    powershell_script(
        &mut cmd,
        "$ErrorActionPreference='Stop';\
        $p=New-Object System.Media.SoundPlayer($args[0]);\
        $p.PlaySync();\
        $p.Dispose();",
    );
    cmd.arg(wav_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_voice_child(cmd, "Could not start local audio playback")
}

/// Runs a local helper process with optional stdin payload, `ProcessJobObject` confinement,
/// and a strict wall-clock kill timeout (preventing hung child processes on any OS).
fn run_command_bounded(
    mut cmd: Command,
    stdin_payload: Option<&[u8]>,
    timeout: Duration,
    label: &str,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    cmd.stdin(if stdin_payload.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let (mut child, job) = spawn_voice_child(cmd, &format!("{label} failed"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thr = std::thread::spawn(move || read_pipe(stdout_pipe, 1024 * 1024));
    let stderr_thr = std::thread::spawn(move || read_pipe(stderr_pipe, 64 * 1024));

    if let Some(bytes) = stdin_payload
        && let Some(mut stdin) = child.stdin.take()
    {
        let write_res = stdin.write_all(bytes);
        drop(stdin);
        if write_res.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(j) = job {
                j.terminate_all();
            }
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
                if let Some(j) = job {
                    j.terminate_all();
                }
                let _ = child.kill();
                return Err(format!("{label} stopped unexpectedly: {e}"));
            }
        }
    };
    let stdout = stdout_thr.join().unwrap_or_default();
    let stderr = stderr_thr.join().unwrap_or_default();
    Ok((status, stdout, stderr))
}

fn open_voice_notes_db_for_write(root: &Path) -> Result<Connection, String> {
    let db_path = root.join(VOICE_NOTES_DB_FILE);
    reject_symlink_path(&db_path).map_err(|_| NOTES_UNREADABLE_MSG)?;
    make_owner_only_dir(root).map_err(|_| NOTE_UNSAVED_MSG)?;
    let db = Connection::open(&db_path).map_err(|_| NOTES_UNREADABLE_MSG)?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|_| NOTES_UNREADABLE_MSG)?;
    db.execute_batch(
        "PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS voice_notes (
             id TEXT PRIMARY KEY,
             sealed BLOB NOT NULL
         );",
    )
    .map_err(|_| NOTES_UNREADABLE_MSG)?;
    let _ = set_owner_only_file_permissions(&db_path);
    Ok(db)
}

fn open_voice_notes_db_readonly(root: &Path) -> Result<Option<Connection>, String> {
    let db_path = root.join(VOICE_NOTES_DB_FILE);
    if !db_path.exists() {
        return Ok(None);
    }
    reject_symlink_path(&db_path).map_err(|_| NOTES_UNREADABLE_MSG)?;
    let db = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| NOTES_UNREADABLE_MSG)?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|_| NOTES_UNREADABLE_MSG)?;
    let has_table = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='voice_notes'")
        .and_then(|mut stmt| stmt.exists([]))
        .map_err(|_| NOTES_UNREADABLE_MSG)?;
    Ok(has_table.then_some(db))
}

fn voice_note_aad(id: Uuid) -> String {
    format!("regents-cloak/voice/v1/{id}")
}

fn unseal_voice_note(store: &SecretStore, id: Uuid, sealed: &[u8]) -> Result<VoiceNote, String> {
    let bytes = store
        .unprotect(sealed, voice_note_aad(id).as_bytes())
        .map_err(|_| "Cloak could not unlock this voice note.".to_owned())?;
    serde_json::from_slice(&bytes).map_err(|_| "The saved voice note is unreadable.".to_owned())
}

fn seal_voice_note(root: &Path, note: &VoiceNote) -> Result<Vec<u8>, String> {
    let plain = serde_json::to_vec(note).map_err(|_| NOTE_UNSAVED_MSG)?;
    SecretStore::new(root)
        .protect(&plain, voice_note_aad(note.id).as_bytes())
        .map_err(|_| "Cloak could not protect this voice note.".to_owned())
}

fn reopen_note(root: &Path, id: Uuid) -> Result<VoiceNote, String> {
    let db = open_voice_notes_db_readonly(root)?.ok_or("This voice note is unavailable.")?;
    read_saved_note(&db, root, id)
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

fn with_voice_tx<T>(
    root: &Path,
    err_msg: &'static str,
    f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let mut db = open_voice_notes_db_for_write(root)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| err_msg)?;
    let out = f(&tx)?;
    tx.commit().map_err(|_| err_msg)?;
    Ok(out)
}

/// Exact prompt format matching `windows/src-tauri/src/workspace_voice.rs`.
pub fn voice_note_summary_prompt(transcript: &str, title: &str) -> String {
    let capped: String = transcript.trim().chars().take(32_000).collect();
    format!(
        "Summarize the following offline voice note / meeting transcript (\"{title}\") \
         strictly from the text provided.\n\
         Respond in exactly this format:\n\n\
         Summary:\n<2-4 concise sentences capturing key decisions and points>\n\n\
         Action Items:\n- <action item 1>\n- <action item 2>\n\
         (If there are no action items, write \"- None\".)\n\n\
         Transcript:\n{capped}"
    )
}

/// Parses structured summary and action items matching `workspace_voice.rs::parse_summary`.
pub fn parse_voice_note_summary(response: &str) -> (String, Vec<String>) {
    let action_headings = ["## action items", "**action items:**", "**action items**"];
    let summary_headings = ["## summary", "**summary:**", "**summary**"];
    let trimmed = response.trim();
    let clean_bullet = |line: &str| {
        ["- [ ] ", "- [x] ", "- ", "* ", "• "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .unwrap_or(line)
            .trim()
            .to_owned()
    };
    let (mut summary, mut items, mut in_actions) = (Vec::new(), Vec::new(), false);
    for line in trimmed.lines().map(str::trim) {
        let lower = line.to_lowercase();
        let trailing = line.split_once(':').map_or("", |(_, r)| r.trim());
        if lower.starts_with("action items:") || action_headings.contains(&lower.as_str()) {
            in_actions = true;
            if !trailing.is_empty() && !trailing.eq_ignore_ascii_case("none") && trailing != "-" {
                items.push(clean_bullet(trailing));
            }
        } else if lower.starts_with("summary:") || summary_headings.contains(&lower.as_str()) {
            in_actions = false;
            if !trailing.is_empty() {
                summary.push(trailing);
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

    /// Returns the live, strictly side-effect-free snapshot across all 3 Local Voice capabilities.
    /// Never mutates pack state or performs filesystem scans during reads.
    pub fn voice_snapshot(&self) -> VoiceDomainSnapshot {
        let mgr = self.voice_manager();
        let os = self.platform_capabilities().os;
        let (pack_state, pack_total_bytes, pack_file_count) = {
            let g = mgr.lock_pack();
            (g.state.clone(), pins_total_bytes(&g.pins), g.pins.len())
        };
        let playback_state = mgr.lock_playback().state.clone();
        let (dictation_state, dictation_last_completed) = {
            let dc = mgr.lock_dictation();
            (dc.state.clone(), dc.last_completed.clone())
        };
        let speech_output_capability = SpeechOutputCapability::for_os(os, &mgr.data_dir);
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
            pack_total_bytes,
            pack_file_count,
            idle_unload_secs: SUPERTONIC_IDLE_UNLOAD_TIMEOUT.as_secs(),
            voice_notes_db_path: mgr.data_dir.join(VOICE_NOTES_DB_FILE),
            notes_revision: mgr.notes_revision.load(Ordering::Relaxed),
        }
    }

    /// Verifies all 7 pinned Supertonic 3 SHA-256 digests on disk without mutating state.
    pub fn voice_verify_installed_pins(&self) -> bool {
        let mgr = self.voice_manager();
        let pins = mgr.lock_pack().pins.clone();
        verify_supertonic_pins_in_dir(&mgr.supertonic_root, &pins)
    }

    fn unload_unverified_pack(&self, mgr: &VoiceDomainManager, scan: Option<VoicePackState>) {
        let mut pack = mgr.lock_pack();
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

    /// Explicitly verifies installed Supertonic 3 SHA-256 digests and updates `VoicePackState`
    /// honestly (`Failed` if tampered, `Ready` if valid, `NotInstalled`/`Paused` if absent).
    pub fn voice_verify_and_update_pack_state(&self) -> bool {
        let mgr = self.voice_manager();
        let pins = {
            let g = mgr.lock_pack();
            if matches!(g.state, VoicePackState::Downloading { .. }) {
                return false;
            }
            g.pins.clone()
        };
        let verified = verify_supertonic_pins_in_dir(&mgr.supertonic_root, &pins);
        if verified {
            let mut g = mgr.lock_pack();
            g.state = g.ready_state();
        } else {
            let disk = scan_disk_state_with_pins(&mgr.supertonic_root, &pins, false);
            self.unload_unverified_pack(&mgr, Some(disk));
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

    /// Cancel summaries and downloads on teardown. Keep installed voice files for offline use.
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
        let was_downloading = matches!(mgr.lock_pack().state, VoicePackState::Downloading { .. });
        if was_downloading {
            let _ = self.voice_cancel_supertonic_download();
        }
        locked || was_downloading || was_summarizing
    }

    /// Starts or resumes a verified SHA-256 download of the 7-file Supertonic 3 voice pack.
    pub fn voice_start_supertonic_download(&self) -> Result<VoiceDomainSnapshot, String> {
        self.voice_start_supertonic_download_with_pins_from_base(
            default_supertonic_pins(),
            DEFAULT_HUGGINGFACE_BASE_URL.to_owned(),
            PARALLEL_DOWNLOAD_THRESHOLD_BYTES,
            true,
        )
    }

    /// Starts a verified download using explicit pins & base URL (used for loopback verification).
    pub fn voice_start_supertonic_download_with_pins_from_base(
        &self,
        pins: Vec<SupertonicFilePin>,
        base_url: String,
        parallel_threshold: u64,
        include_host_reuse_roots: bool,
    ) -> Result<VoiceDomainSnapshot, String> {
        self.check_voice_download_policy()?;
        if pins.is_empty() {
            return Err("Supertonic voice manifest has no pinned files.".to_owned());
        }
        let mgr = self.voice_manager();
        let total_bytes = pins_total_bytes(&pins);
        let (stop_tx, mut stop_rx) = oneshot::channel::<VoiceDownloadStop>();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let next_gen = {
            let mut g = mgr.lock_pack();
            if matches!(g.state, VoicePackState::Downloading { .. }) {
                return Err("Supertonic 3 is already downloading.".to_owned());
            }
            g.pins = pins.clone();
            g.pending_stop = None;
            g.download_gen = g.download_gen.saturating_add(1);
            let existing_bytes = match scan_disk_state_with_pins(
                &mgr.supertonic_root,
                &g.pins,
                g.last_used.is_some(),
            ) {
                VoicePackState::Ready { .. } => total_bytes,
                VoicePackState::Paused {
                    downloaded_bytes, ..
                } => downloaded_bytes,
                _ => 0,
            };
            g.state = VoicePackState::Downloading {
                downloaded_bytes: existing_bytes,
                total_bytes,
                current_file: pins.first().map(|p| p.rel_path.clone()),
            };
            g.stop_tx = Some(stop_tx);
            g.cancel_flag = Some(Arc::clone(&cancel_flag));
            g.download_gen
        };

        let models_dir = mgr.data_dir.join("models");
        let mut reuse_roots = Vec::new();
        if include_host_reuse_roots {
            reuse_roots = local_weight_search_roots(&models_dir);
            let host = self
                .inner
                .lock()
                .expect("service lock")
                .readonly_host_dir
                .clone();
            if let Some(models) = host.map(|ro| ro.join("models")).filter(|dir| dir.is_dir()) {
                reuse_roots.push(models);
            }
        }
        let files = supertonic_file_specs(&pins);
        let svc_bg = OffRuntimeServiceHandle::new(self.clone());
        let mgr_bg = Arc::clone(&mgr);
        let sub = self.subscribe(16);
        let wake_rx = sub.lock().expect("subscriber lock").wakeup_receiver();

        let handle = self.runtime_bridge().spawn(async move {
            let _keep_sub = sub;
            let _gate = mgr_bg.download_gate.lock().await;
            {
                let g = mgr_bg.lock_pack();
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
                &base_url,
                &reuse_roots,
                parallel_threshold,
                Some(Arc::clone(&cancel_flag)),
                |prog| {
                    let mut pack = mgr_bg.lock_pack();
                    if pack.download_gen != next_gen || pack.pending_stop.is_some() {
                        return;
                    }
                    pack.state = VoicePackState::Downloading {
                        downloaded_bytes: prog.overall_bytes_downloaded.min(total_bytes),
                        total_bytes,
                        current_file: Some(prog.file_path.clone()),
                    };
                    let boundary = prog.file_bytes_downloaded == 0
                        || prog.file_bytes_downloaded >= prog.file_total_bytes
                        || prog.overall_bytes_downloaded >= total_bytes;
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

            let stop_download = |stop| {
                cancel_flag.store(true, Ordering::SeqCst);
                Err(stop)
            };
            let outcome = tokio::select! {
                biased;
                () = policy_watch => stop_download(VoiceDownloadStop::Cancel),
                stop = &mut stop_rx => stop_download(stop.unwrap_or(VoiceDownloadStop::Pause)),
                res = dl_fut => Ok(res),
            };

            {
                let mut g = mgr_bg.lock_pack();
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
                        let disk = scan_disk_state_with_pins(root, &g.pins, g.last_used.is_some());
                        if disk == VoicePackState::NotInstalled {
                            VoicePackState::Paused {
                                downloaded_bytes: 0,
                                total_bytes,
                            }
                        } else {
                            disk
                        }
                    }
                    Ok(Ok(())) if verify_supertonic_pins_in_dir(root, &g.pins) => g.ready_state(),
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

        {
            let mut g = mgr.lock_pack();
            if g.download_gen == next_gen && matches!(g.state, VoicePackState::Downloading { .. }) {
                g.abort_handle = Some(handle.abort_handle());
            }
        }
        Ok(self.updated_voice_snapshot())
    }

    /// Pauses an active Supertonic 3 download, preserving partial & completed files for resume.
    pub fn voice_pause_supertonic_download(&self) -> VoiceDomainSnapshot {
        let mgr = self.voice_manager();
        {
            let mut g = mgr.lock_pack();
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
        }
        self.updated_voice_snapshot()
    }

    /// Cancels an active, paused, or failed Supertonic 3 download and cleans incomplete files.
    /// Never deletes an already-complete `Ready` pack (use `voice_remove_supertonic_pack`).
    pub fn voice_cancel_supertonic_download(&self) -> VoiceDomainSnapshot {
        self.stop_and_clean_voice_pack(false);
        self.updated_voice_snapshot()
    }

    /// Stops playback, releases Supertonic from RAM/MemoryGovernor, and removes installed files.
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
            let mut g = mgr.lock_pack();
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
        // Wait for an aborting worker to release its files before reporting the result.
        let service = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let _gate = mgr.download_gate.lock().await;
            let mut g = mgr.lock_pack();
            if g.download_gen == generation {
                g.state = clean_voice_pack(&mgr.supertonic_root, &g, remove_pack);
                drop(g);
                service.get().notify_workspace_updated(None);
            }
        });
    }

    /// Releases ONLY `SupertonicVoice`'s byte reservation in `MemoryGovernor` without ever
    /// calling `sweep_idle_all(future)` (so unrelated auxiliary runtimes stay untouched).
    fn zero_supertonic_governor_bytes(&self) {
        let g = self.inner.lock().expect("service lock");
        let now = Instant::now();
        let voice = AuxiliaryRuntimeKind::SupertonicVoice;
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

    /// Releases Supertonic 3 buffers & `MemoryGovernor` reservation if idle for at least `max_idle`.
    pub fn voice_unload_if_idle(&self, max_idle: Duration) -> bool {
        self.voice_unload_if_idle_at(Instant::now(), max_idle)
    }

    /// Deterministic clock-injected idle unload helper (for exact 60-second verification).
    pub fn voice_unload_if_idle_at(&self, now: Instant, max_idle: Duration) -> bool {
        let mgr = self.voice_manager();
        if matches!(
            mgr.lock_playback().state,
            PlaybackState::Synthesizing { .. } | PlaybackState::Playing { .. }
        ) {
            return false;
        }
        {
            let mut g = mgr.lock_pack();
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

    /// Returns whether the in-process ONNX `LoadedSupertonicEngine` sessions are currently resident.
    pub fn voice_in_process_engine_resident(&self) -> bool {
        let mgr = self.voice_manager();
        mgr.engine.try_lock().map(|g| g.is_some()).unwrap_or(true)
    }

    fn schedule_supertonic_idle_unload(&self, expected_last_used: Instant) {
        let mgr = self.voice_manager();
        let svc_bg = OffRuntimeServiceHandle::new(self.clone());
        let mgr_bg = Arc::clone(&mgr);
        let handle = self.runtime_bridge().spawn(async move {
            tokio::time::sleep(SUPERTONIC_IDLE_UNLOAD_TIMEOUT).await;
            if mgr_bg.lock_pack().last_used == Some(expected_last_used) {
                let _ = svc_bg
                    .get()
                    .voice_unload_if_idle(SUPERTONIC_IDLE_UNLOAD_TIMEOUT);
            }
        });
        let mut g = mgr.lock_pack();
        if let Some(prev) = g.idle_task_abort.replace(handle.abort_handle()) {
            prev.abort();
        }
    }

    /// Toggles offline Supertonic read-aloud for `(turn_id, text)`.
    pub fn voice_toggle_speak(&self, turn_id: &str, text: &str) -> Result<PlaybackState, String> {
        self.require_voice_unlocked("Unlock Cloak before using voice playback.")?;
        let mgr = self.voice_manager();
        let same_active = matches!(
            &mgr.lock_playback().state,
            PlaybackState::Synthesizing { turn_id: cur } | PlaybackState::Playing { turn_id: cur }
            if cur == turn_id
        );
        if same_active {
            return Ok(self.voice_stop_playback());
        }
        self.voice_speak_text(turn_id, text)
    }

    /// Synthesizes and plays `text` completely offline using verified Supertonic 3 weights.
    ///
    /// Enforces:
    /// 1. Installed 7-file SHA-256 verification before loading.
    /// 2. Honest per-OS audio backend & staged runtime binary checks BEFORE leasing memory.
    /// 3. 1-to-1 `MemoryGovernor` auxiliary admission (`AuxiliaryRuntimeKind::SupertonicVoice`).
    /// 4. Immediate child termination on stop/remove/replace & 60-second idle unload.
    pub fn voice_speak_text(&self, turn_id: &str, text: &str) -> Result<PlaybackState, String> {
        self.require_voice_unlocked("Unlock Cloak before using voice playback.")?;
        let spoken = spoken_text_from_markdown(text);
        if spoken.is_empty() {
            return Err("There is nothing to read aloud.".to_owned());
        }
        let mgr = self.voice_manager();
        let pins = mgr.lock_pack().pins.clone();
        if !pins
            .iter()
            .all(|p| file_matches_size_no_symlink(&mgr.supertonic_root, p))
        {
            let msg = "Download Supertonic 3 in Local -> Voice to use offline read-aloud.";
            return self.playback_error(msg);
        }
        if !verify_supertonic_pins_in_dir(&mgr.supertonic_root, &pins) {
            self.unload_unverified_pack(&mgr, None);
            return self.playback_error(TAMPERED_PACK_MSG);
        }

        {
            let mut pk = mgr.lock_pack();
            if !matches!(
                pk.state,
                VoicePackState::Downloading { .. } | VoicePackState::Ready { .. }
            ) {
                pk.state = pk.ready_state();
            }
        }

        if audio_player(self.platform_capabilities().os).is_none() {
            let msg = "No local audio playback backend is available on this system \
                (macOS afplay, Windows SoundPlayer, or Linux paplay/aplay required).";
            return self.playback_error(msg);
        }
        let override_bin = explicit_supertonic_override_bin();

        // Cancel any prior active playback and release its in-flight lease BEFORE acquiring the
        // new turn's lease so MemoryGovernor `in_flight` never leaks across turn replacement.
        let prev_held_lease =
            VoiceDomainManager::cancel_active_playback_locked(&mut mgr.lock_playback());
        if prev_held_lease {
            self.release_governor_in_flight(Instant::now());
        }

        let now = Instant::now();
        {
            let svc_g = self.inner.lock().expect("service lock");
            if let Err(denied) = svc_g.governor.try_acquire_auxiliary(
                AuxiliaryRuntimeKind::SupertonicVoice,
                SUPERTONIC_ESTIMATED_BYTES,
                LeasePriority::ExplicitCompute,
                now,
            ) {
                let msg = format!("Insufficient memory for Supertonic 3: {}", denied.reason);
                drop(svc_g);
                return self.playback_error(msg);
            }
        }

        let synthesizing = PlaybackState::Synthesizing {
            turn_id: turn_id.to_owned(),
        };
        let synth_cancel = Arc::new(AtomicBool::new(false));
        let next_gen = {
            let mut pb = mgr.lock_playback();
            pb.playback_gen = pb.playback_gen.saturating_add(1);
            pb.governor_in_flight = true;
            pb.synth_cancel = Some(Arc::clone(&synth_cancel));
            pb.state = synthesizing.clone();
            pb.playback_gen
        };
        abort_task(&mut mgr.lock_pack().idle_task_abort);
        self.notify_workspace_updated(None);

        let svc_bg = OffRuntimeServiceHandle::new(self.clone());
        let mgr_bg = Arc::clone(&mgr);
        let turn_bg = turn_id.to_owned();
        let handle = self.runtime_bridge().spawn(async move {
            let tmp_dir = mgr_bg.data_dir.join("tmp");
            let _ = make_owner_only_dir(&tmp_dir);
            let wav_path = tmp_dir.join(format!("supertonic-{}.wav", Uuid::new_v4()));

            let worker = Arc::clone(&mgr_bg);
            let output = wav_path.clone();
            let synth_res = tokio::task::spawn_blocking(move || match override_bin {
                Some(binary) => {
                    run_cancellable_external_synthesis(&worker, next_gen, &binary, &output, &spoken)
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
                // Verify generation AND that pack was not removed during synthesis.
                if !synth_res? || mgr_bg.lock_playback().playback_gen != next_gen {
                    return Ok(false);
                }
                mgr_bg.lock_pack().mark_loaded()?;
                {
                    let Some(mut pb) = mgr_bg.current_playback(next_gen) else {
                        return Ok(false);
                    };
                    let (child, job) = spawn_os_audio_player(&wav_path)?;
                    pb.child = Some(child);
                    pb.child_job = job;
                    pb.temp_wav = Some(wav_path.clone());
                    pb.state = PlaybackState::Playing { turn_id: turn_bg };
                }
                svc_bg.get().notify_workspace_updated(None);
                wait_playback_child(Arc::clone(&mgr_bg), next_gen).await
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
        self.voice_manager().lock_playback().state = PlaybackState::Error {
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
        let zero_bytes = if failed {
            let mut pack = mgr.lock_pack();
            if matches!(pack.state, VoicePackState::Ready { .. }) {
                pack.last_used.is_none()
            } else {
                pack.last_used = None;
                drop(pack);
                mgr.drop_loaded_engine();
                true
            }
        } else {
            false
        };
        self.finish_playback_release(held, zero_bytes);
        self.notify_workspace_updated(None);
    }

    fn finish_playback_release(&self, held_in_flight: bool, zero_bytes: bool) {
        let finished_at = Instant::now();
        if held_in_flight {
            self.release_governor_in_flight(finished_at);
        }
        if zero_bytes {
            self.zero_supertonic_governor_bytes();
            return;
        }
        let mgr = self.voice_manager();
        {
            let mut pk = mgr.lock_pack();
            if pk.last_used.is_none() {
                return;
            }
            pk.last_used = Some(finished_at);
        }
        self.schedule_supertonic_idle_unload(finished_at);
    }

    /// Stops any active Supertonic synthesis or playback immediately and starts the 60s idle timer.
    pub fn voice_stop_playback(&self) -> PlaybackState {
        let mgr = self.voice_manager();
        let held = {
            let mut pb = mgr.lock_playback();
            let held = VoiceDomainManager::cancel_active_playback_locked(&mut pb);
            pb.state = PlaybackState::Idle;
            held
        };
        let is_loaded = mgr.lock_pack().last_used.is_some();
        if held {
            self.finish_playback_release(true, !is_loaded);
        }
        self.notify_workspace_updated(None);
        PlaybackState::Idle
    }

    /// Dismisses a playback error banner cleanly.
    pub fn voice_dismiss_playback_error(&self) {
        let mgr = self.voice_manager();
        let mut pb = mgr.lock_playback();
        if matches!(pb.state, PlaybackState::Error { .. }) {
            pb.state = PlaybackState::Idle;
        }
        drop(pb);
        self.notify_workspace_updated(None);
    }

    // -------------------------------------------------------------------------
    // Capability B — On-Device Dictation (zero cloud speech)
    // -------------------------------------------------------------------------

    /// Starts on-device dictation while capturing `current_draft` as `initial_prefix`.
    pub fn voice_start_dictation(&self, current_draft: &str) -> Result<DictationState, String> {
        self.require_voice_unlocked("Unlock Cloak before starting dictation.")?;
        let mgr = self.voice_manager();
        let os = self.platform_capabilities().os;
        let cap = DictationCapability::for_os_with_data_dir(os, Some(&mgr.data_dir));
        if !cap.live_mic_available {
            return Err(
                self.dictation_unavailable(cap, "On-device dictation is unavailable on this host.")
            );
        }
        let helper_bin = verified_dictation_helper(
            &mgr.data_dir,
            "On-device dictation runtime is not bundled in this build yet. Your draft was preserved.",
        )
        .inspect_err(|reason| self.set_dictation_error(None, reason.clone()))?;

        let dict_gen = self.voice_begin_dictation_session(current_draft)?;
        let svc_bg = OffRuntimeServiceHandle::new(self.clone());
        let mgr_bg = Arc::clone(&mgr);
        let handle = self.runtime_bridge().spawn(async move {
            let spawn_res = tokio::task::spawn_blocking(move || {
                let mut cmd = Command::new(&helper_bin);
                cmd.arg("--stream")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                spawn_voice_child(cmd, "Could not start on-device dictation helper")
            })
            .await
            .unwrap_or_else(|err| Err(format!("On-device dictation startup interrupted: {err}")));

            let (mut child, job) = match spawn_res {
                Ok(pair) => pair,
                Err(err) => {
                    mgr_bg.mark_dictation_stream_done(dict_gen);
                    svc_bg.get().set_dictation_error(Some(dict_gen), err);
                    return;
                }
            };

            let child_stdin = child.stdin.take();
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            {
                let mut dc = mgr_bg.lock_dictation();
                if dc.dictation_gen != dict_gen {
                    drop(child_stdin);
                    terminate_voice_child(Some(child), job);
                    mgr_bg.mark_dictation_stream_done(dict_gen);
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
            mgr_bg.mark_dictation_stream_done(dict_gen);

            // Take child OUT of mutex before waiting so we never hold a lock across blocking I/O.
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
                let completed_draft = dc.last_emitted_draft.clone();
                dc.last_completed = Some((dict_gen, completed_draft));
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
        Ok(mgr.lock_dictation().state.clone())
    }

    /// Enters a generation-fenced on-device dictation session capturing `current_draft` as
    /// `initial_prefix` (refused honestly on platforms where dictation is unavailable).
    pub fn voice_begin_dictation_session(&self, current_draft: &str) -> Result<u64, String> {
        self.require_voice_unlocked("Unlock Cloak before starting dictation.")?;
        let cap = DictationCapability::for_os(self.platform_capabilities().os);
        if !cap.os_supported {
            return Err(self.dictation_unavailable(
                cap,
                "On-device dictation is unavailable on this operating system.",
            ));
        }
        let mgr = self.voice_manager();
        let dict_gen = {
            let mut dc = mgr.lock_dictation();
            VoiceDomainManager::cancel_active_dictation_locked(&mut dc);
            dc.original_prefix = current_draft.to_owned();
            dc.reset_prefix(current_draft);
            dc.last_completed = None;
            dc.dictation_gen
        };
        self.notify_workspace_updated(None);
        Ok(dict_gen)
    }

    /// Syncs a live manual user edit from the active composer into an ongoing dictation session
    /// so subsequent partial/final transcript chunks append cleanly without clobbering edits.
    pub fn voice_sync_live_draft(&self, generation: u64, live_draft_now: &str) {
        let mgr = self.voice_manager();
        let mut dc = mgr.lock_dictation();
        if dc.listening(generation) && live_draft_now != dc.last_emitted_draft {
            dc.reset_prefix(live_draft_now);
        }
    }

    /// Applies a streamed helper chunk under a single lock so concurrent `voice_sync_live_draft`
    /// manual edits can never be clobbered by a stale `last_emitted_draft` read.
    fn voice_apply_dictation_stream_chunk(
        &self,
        generation: u64,
        chunk: &str,
        is_final: bool,
    ) -> bool {
        let mgr = self.voice_manager();
        let mut dc = mgr.lock_dictation();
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

    /// Stops dictation cleanly, giving any active helper a brief EOF/SIGTERM grace window to flush
    /// its `FINAL:` transcript before escalating to process termination (never losing text).
    pub fn voice_stop_dictation(&self) -> String {
        let mgr = self.voice_manager();
        let (active_gen, wait_for_flush) = {
            let mut dc = mgr.lock_dictation();
            let active_gen = dc.dictation_gen;
            let flush = (dc.child.is_some() || dc.child_stdin.is_some())
                && matches!(dc.state, DictationState::Listening { .. });
            if flush {
                dc.stopping = true;
                drop(dc.child_stdin.take());
                #[cfg(unix)]
                if let Some(child) = dc.child.as_ref() {
                    // SAFETY: Sending POSIX SIGTERM to our live direct child PID for clean `FINAL:` flush.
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
            let done = lock.lock().unwrap_or_else(PoisonError::into_inner);
            let remaining = deadline.saturating_duration_since(Instant::now());
            drop(
                cvar.wait_timeout_while(done, remaining, |finished| *finished < active_gen)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }

        let final_draft = {
            let mut dc = mgr.lock_dictation();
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

    /// Cancels dictation and restores the exact original `initial_prefix`.
    pub fn voice_cancel_dictation(&self) -> String {
        let mgr = self.voice_manager();
        let preserved_prefix = {
            let mut dc = mgr.lock_dictation();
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
        preserved_prefix
    }

    /// Dismisses a dictation error cleanly.
    pub fn voice_dismiss_dictation_error(&self) {
        let mgr = self.voice_manager();
        let mut dc = mgr.lock_dictation();
        if matches!(dc.state, DictationState::Error { .. }) {
            dc.state = DictationState::Idle;
        }
        drop(dc);
        self.notify_workspace_updated(None);
    }

    fn dictation_unavailable(&self, cap: DictationCapability, message: &str) -> String {
        let reason = cap.unavailable_reason.unwrap_or_else(|| message.to_owned());
        self.set_dictation_error(None, reason.clone());
        reason
    }

    fn set_dictation_error(&self, expected_gen: Option<u64>, reason: String) {
        let mgr = self.voice_manager();
        let mut dc = mgr.lock_dictation();
        if expected_gen.is_some_and(|generation| dc.dictation_gen != generation) {
            return;
        }
        VoiceDomainManager::cancel_active_dictation_locked(&mut dc);
        dc.state = DictationState::Error { reason };
        drop(dc);
        self.notify_workspace_updated(None);
    }

    /// Transcribes a local PCM WAV file strictly on-device (rejecting symlinks & non-WAV input).
    pub fn voice_transcribe_local_wav(&self, wav_path: &Path) -> Result<String, String> {
        self.voice_transcribe_local_wav_with_duration(wav_path)
            .map(|r| r.transcript)
    }

    /// Transcribes a local PCM WAV file strictly on-device and returns both text and WAV duration.
    pub fn voice_transcribe_local_wav_with_duration(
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
            let mgr = self.voice_manager();
            let helper_bin = verified_dictation_helper(
                &mgr.data_dir,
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

    // -------------------------------------------------------------------------
    // Capability C — Encrypted Voice Notes (`voice-inbox.sqlite3`)
    // -------------------------------------------------------------------------

    fn notify_voice_notes_changed(&self) {
        self.voice_manager()
            .notes_revision
            .fetch_add(1, Ordering::Relaxed);
        self.notify_workspace_updated(None);
    }

    /// Lists all encrypted voice notes from `voice-inbox.sqlite3` (strictly read-only).
    pub fn voice_list_notes(&self) -> Result<Vec<VoiceNote>, String> {
        self.require_voice_unlocked("Unlock Cloak to view encrypted voice notes.")?;
        let root = self.data_dir();
        let Some(db) = open_voice_notes_db_readonly(&root)? else {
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

    /// Saves an encrypted voice note into `voice-inbox.sqlite3` using `SecretStore`
    /// (`"regents-cloak/voice/v1/{id}"`). Zero plaintext transcript ever touches SQLite.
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

    /// Reopens and decrypts a single voice note fresh from `voice-inbox.sqlite3`.
    pub fn voice_reopen_note(&self, id: Uuid) -> Result<VoiceNote, String> {
        self.require_voice_unlocked("Unlock Cloak to view encrypted voice notes.")?;
        reopen_note(&self.data_dir(), id)
    }

    /// Permanently deletes a voice note from `voice-inbox.sqlite3` (`PRAGMA secure_delete = ON`).
    pub fn voice_delete_note(&self, id: Uuid) -> Result<(), String> {
        self.require_voice_unlocked("Unlock Cloak before deleting a voice note.")?;
        let root = self.data_dir();
        if !root.join(VOICE_NOTES_DB_FILE).exists() {
            return Ok(());
        }
        let message = "Cloak could not delete this voice note. Try again.";
        with_voice_tx(&root, message, |tx| {
            tx.execute("DELETE FROM voice_notes WHERE id=?1", [id.to_string()])
                .map(drop)
                .map_err(|_| message.to_owned())
        })?;
        self.notify_voice_notes_changed();
        Ok(())
    }

    #[cfg(feature = "fixture-pilot")]
    pub fn fixture_managed_model(&self) -> Arc<cloak_door::ManagedLlamaRuntime> {
        assert!(self.is_fixture_mode());
        Arc::clone(&self.lock_inner().workspace_agent.managed_llama)
    }

    pub fn translation_issue(&self, (from, to): (&str, &str), text: &str) -> Option<String> {
        let languages = [
            "English",
            "French",
            "Spanish",
            "German",
            "Italian",
            "Portuguese",
        ];
        if from == to || !languages.contains(&from) || !languages.contains(&to) {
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
            }).to_string();
            let reply = tokio::select! {
                biased;
                _ = cancelled.changed() => return Err(changed.into()),
                result = client.stream_chat_completions(body.as_bytes(), |_| {}) => result.map_err(|_| failed)?,
            };
            current().then_some(reply).ok_or_else(|| changed.into())
        }
    }

    /// Summarizes a saved encrypted voice note strictly against a `127.0.0.1` loopback local
    /// model (zero cloud egress, never holds SQLite write locks across network I/O).
    pub async fn voice_summarize_note_loopback_async(
        &self,
        id: Uuid,
        explicit_loopback_url: Option<String>,
        model_override: Option<String>,
    ) -> Result<VoiceNote, String> {
        self.voice_summary_task(id, explicit_loopback_url, model_override)
            .await
    }

    // Register before scheduling so a lock followed by a quick unlock also cancels queued work.
    fn voice_summary_task(
        &self,
        id: Uuid,
        url: Option<String>,
        model: Option<String>,
    ) -> impl Future<Output = Result<VoiceNote, String>> + use<> {
        let mgr = self.voice_manager();
        let g = self.inner.lock().expect("service lock");
        mgr.cancel_summary();
        let session = VoiceSummarySession {
            inner: Arc::clone(&self.inner),
            service_generation: g.meta.service_generation,
            policy_epoch: g.meta.policy_epoch,
            generation: mgr.summary_gen.subscribe(),
        };
        let mut cancelled = session.generation.clone();
        let service = OffRuntimeServiceHandle::new(self.clone());
        async move {
            tokio::select! {
                biased;
                _ = cancelled.changed() => Err(SUMMARY_CANCELLED.into()),
                result = service.get().run_voice_summary(id, url, model, session) => result,
            }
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
            let root_r = root.clone();
            let reader = session.clone();
            tokio::task::spawn_blocking(move || {
                drop(reader.current()?);
                reopen_note(&root_r, id)
            })
            .await
            .map_err(|_| "Cloak was interrupted. Try again.".to_owned())??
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
            drop(session.current()?);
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
        let prompt = voice_note_summary_prompt(&note.transcript, &note.title);
        let body = serde_json::to_vec(&json!({
            "model": model_name,
            "messages": [{ "role": "user", "content": prompt }],
            "stream": true,
        }))
        .map_err(|e| format!("Could not encode summary request: {e}"))?;

        drop(session.current()?);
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
                    model_version: Some(version),
                    ..
                } if !version.trim().is_empty() => model_name = version,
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
            drop(session.current()?);
            with_voice_tx(&root, SUMMARY_UNSAVED_MSG, |tx| {
                drop(session.current()?);
                let mut live = read_saved_note(tx, &root, id)?;
                live.local_summary = Some(summary);
                live.action_items = action_items;
                live.model_used = Some(model_name);
                let sealed = seal_voice_note(&root, &live)?;
                // Keep lock and commit ordered even if teardown races the blocking writer.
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
        .map_err(|_| "Cloak was interrupted. Try again.".to_owned())??;
        self.notify_voice_notes_changed();
        Ok(updated)
    }

    /// Spawns a local-loopback Voice Note summarization task on the shared `RuntimeBridge`.
    pub fn voice_spawn_summarize_note_loopback(
        &self,
        id: Uuid,
        explicit_loopback_url: Option<String>,
        model_override: Option<String>,
    ) -> smol::channel::Receiver<Result<VoiceNote, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let summary = self.voice_summary_task(id, explicit_loopback_url, model_override);
        self.runtime_bridge().spawn(async move {
            let _ = tx.send(summary.await).await;
        });
        rx
    }

    /// Spawns an off-UI-thread local WAV transcription job returning text + WAV duration.
    pub fn voice_spawn_transcribe_local_wav(
        &self,
        wav_path: PathBuf,
    ) -> smol::channel::Receiver<Result<TranscribedWav, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                svc.get()
                    .voice_transcribe_local_wav_with_duration(&wav_path)
            })
            .await
            .unwrap_or_else(|_| Err("WAV transcription interrupted.".to_owned()));
            let _ = tx.send(res).await;
        });
        rx
    }
}

// -----------------------------------------------------------------------------
// In-Process 3-OS Supertonic 3 ONNX Runtime Engine (4-Stage Offline Pipeline)
// -----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct TtsConfigJson {
    ae: AeConfigJson,
    ttl: TtlConfigJson,
}

#[derive(Debug, Deserialize)]
struct AeConfigJson {
    sample_rate: usize,
    base_chunk_size: usize,
}

#[derive(Debug, Deserialize)]
struct TtlConfigJson {
    chunk_compress_factor: usize,
    latent_dim: usize,
}

#[derive(Debug, Deserialize)]
struct VoiceStyleJson {
    style_ttl: VoiceStyleComponentJson,
    style_dp: VoiceStyleComponentJson,
}

#[derive(Debug, Deserialize)]
struct VoiceStyleComponentJson {
    data: Vec<Vec<Vec<f32>>>,
    dims: Vec<usize>,
}

struct SupertonicVoiceStyle {
    ttl_values: Vec<f32>,
    ttl_dims: Vec<usize>,
    dp_values: Vec<f32>,
    dp_dims: Vec<usize>,
}

fn read_json_err<T: serde::de::DeserializeOwned>(path: &Path, name: &str) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed reading {name}: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid {name}: {e}"))
}

impl SupertonicVoiceStyle {
    fn load(path: &Path) -> Result<Self, String> {
        let parsed: VoiceStyleJson = read_json_err(path, "voice style")?;
        let flatten =
            |data: Vec<Vec<Vec<f32>>>| data.into_iter().flatten().flatten().collect::<Vec<_>>();
        let ttl_values = flatten(parsed.style_ttl.data);
        let dp_values = flatten(parsed.style_dp.data);
        let checked_product = |dims: &[usize]| -> Result<usize, String> {
            if dims.is_empty() {
                return Err("Voice style tensor dimensions are empty.".to_owned());
            }
            dims.iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .ok_or_else(|| "Voice style tensor dimensions overflow.".to_owned())
        };
        let ttl_expected = checked_product(&parsed.style_ttl.dims)?;
        let dp_expected = checked_product(&parsed.style_dp.dims)?;
        if ttl_values.len() != ttl_expected || dp_values.len() != dp_expected {
            return Err("Voice style tensor dimensions do not match data length.".to_owned());
        }
        Ok(Self {
            ttl_values,
            ttl_dims: parsed.style_ttl.dims,
            dp_values,
            dp_dims: parsed.style_dp.dims,
        })
    }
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

/// Initializes the shared in-process ONNX Runtime environment (verifying linking & availability).
pub fn verify_ort_runtime_init() -> Result<(), String> {
    shared_ort_env().map(|_| ())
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

struct SynthesisParams<'a> {
    lang: &'a str,
    total_steps: usize,
    speed: f32,
    silence_seconds: f32,
    deadline: Instant,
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
        let style = SupertonicVoiceStyle::load(
            &root_dir.join(format!("voice_styles/{SUPERTONIC_VOICE_NAME}.json")),
        )?;
        let env = shared_ort_env()?;
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 4));
        let load_session = |rel: &str| -> Result<Option<Session>, String> {
            if is_cancelled() {
                return Ok(None);
            }
            let session = Session::builder(env)
                .map_err(|e| format!("ONNX Runtime init failed ({rel}): {e}"))?
                .with_intra_threads(threads)
                .map_err(|e| format!("ONNX thread config failed ({rel}): {e}"))?
                .commit_from_file(root_dir.join(rel))
                .map_err(|e| format!("Failed loading ONNX model {rel}: {e}"))?;
            Ok(Some(session))
        };
        let Some(duration_predictor) = load_session("onnx/duration_predictor.onnx")? else {
            return Ok(None);
        };
        let Some(text_encoder) = load_session("onnx/text_encoder.onnx")? else {
            return Ok(None);
        };
        let Some(vector_estimator) = load_session("onnx/vector_estimator.onnx")? else {
            return Ok(None);
        };
        let Some(vocoder) = load_session("onnx/vocoder.onnx")? else {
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
        params: &SynthesisParams<'_>,
        is_cancelled: &F,
    ) -> Result<Option<(Vec<f32>, u32)>, String> {
        let chunks = supertonic_chunk_text(text, SUPERTONIC_MAX_CHUNK_LATIN);
        if chunks.is_empty() {
            return Err("There is nothing to read aloud.".to_owned());
        }
        let silence = (params.silence_seconds.max(0.0) * self.sample_rate as f32) as usize;
        let mut all = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            if is_cancelled() {
                return Ok(None);
            }
            if Instant::now() >= params.deadline {
                return Err("Supertonic synthesis timed out.".to_owned());
            }
            let Some(samples) = self.infer_chunk(chunk, params, is_cancelled)? else {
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
        params: &SynthesisParams<'_>,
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

        let ids: Vec<i64> = supertonic_preprocess_text(chunk, params.lang)
            .chars()
            .map(|ch| self.indexer.get(ch as usize).copied().unwrap_or(-1))
            .collect();
        let text_len = ids.len();
        if text_len == 0 {
            return Ok(Some(Vec::new()));
        }
        let mask_tensor = |label: &str| {
            Tensor::from_array(([1usize, 1, text_len], vec![1.0_f32; text_len]))
                .map_err(|e| format!("{label} tensor error: {e}"))
        };

        let dp_out = self
            .duration_predictor
            .run(ort::inputs![
                "text_ids" => tensor!("text_ids", [1usize, text_len], ids.clone()),
                "text_mask" => mask_tensor("text_mask")?,
                "style_dp" => tensor!("style_dp", self.style.dp_dims.clone(), self.style.dp_values.clone()),
            ])
            .map_err(|e| format!("duration_predictor inference failed: {e}"))?;
        let safe_dur = extract!(dp_out, "duration_predictor")
            .1
            .first()
            .copied()
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.5);
        let duration = (safe_dur / params.speed.max(0.05)).clamp(0.05, MAX_CHUNK_DURATION_SECS);
        drop(dp_out);

        if is_cancelled() {
            return Ok(None);
        }

        let te_out = self
            .text_encoder
            .run(ort::inputs![
                "text_ids" => tensor!("text_encoder text_ids", [1usize, text_len], ids),
                "text_mask" => mask_tensor("text_encoder text_mask")?,
                "style_ttl" => tensor!("style_ttl", self.style.ttl_dims.clone(), self.style.ttl_values.clone()),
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
        let emb_data: Vec<f32> = te_slice.to_vec();
        drop(te_out);

        let mut rng = rand::rng();
        let (mut latent, latent_mask, channels, latent_len) = supertonic_sample_noisy_latent(
            duration,
            self.sample_rate,
            self.base_chunk_size,
            self.chunk_compress_factor,
            self.latent_dim,
            || rng.random::<f32>(),
        );
        if latent_len == 0 {
            return Ok(Some(Vec::new()));
        }

        for step in 0..params.total_steps {
            if is_cancelled() {
                return Ok(None);
            }
            if Instant::now() >= params.deadline {
                return Err("Supertonic synthesis timed out.".to_owned());
            }
            let ve_out = self
                .vector_estimator
                .run(ort::inputs![
                    "noisy_latent" => tensor!("noisy_latent", [1usize, channels, latent_len], latent),
                    "text_emb" => tensor!("text_emb", emb_shape.clone(), emb_data.clone()),
                    "style_ttl" => tensor!(
                        "vector_estimator style_ttl",
                        self.style.ttl_dims.clone(),
                        self.style.ttl_values.clone()
                    ),
                    "latent_mask" => tensor!("latent_mask", [1usize, 1, latent_len], latent_mask.clone()),
                    "text_mask" => mask_tensor("vector_estimator text_mask")?,
                    "current_step" => tensor!("current_step", [1usize], vec![step as f32]),
                    "total_step" => tensor!("total_step", [1usize], vec![params.total_steps as f32]),
                ])
                .map_err(|e| format!("vector_estimator step {step} failed: {e}"))?;
            latent = extract!(ve_out, "vector_estimator").1.to_vec();
            let expected_latent = channels.saturating_mul(latent_len);
            if latent.len() != expected_latent {
                return Err(format!(
                    "vector_estimator step {step} returned {} floats (expected {expected_latent})",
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

/// Normalizes and wraps text in Supertonic 3's `<lang>...</lang>` Unicode format.
pub fn supertonic_preprocess_text(raw: &str, lang: &str) -> String {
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

/// Splits text into natural sentence/clause chunks bounded by `max_len` characters.
pub fn supertonic_chunk_text(raw: &str, max_len: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let lines: Vec<_> = raw.trim().lines().collect();
    for group in lines
        .split(|line| line.trim().is_empty())
        .filter(|group| !group.is_empty())
    {
        let joined = group.join("\n");
        let paragraph = joined.trim();
        if paragraph.chars().count() <= max_len {
            chunks.push(paragraph.to_owned());
        } else {
            pack_sentences(paragraph, max_len, &mut chunks);
        }
    }
    chunks
}

fn split_sentences(text: &str) -> Vec<&str> {
    const ABBRS: [&str; 21] = [
        "Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Sr.", "Jr.", "St.", "Ave.", "Rd.", "Blvd.", "Dept.",
        "Inc.", "Ltd.", "Co.", "Corp.", "etc.", "vs.", "i.e.", "e.g.", "Ph.D.",
    ];
    let mut sentences = Vec::new();
    let mut start = 0;
    for (index, mark) in text.match_indices(['.', '!', '?']) {
        let end = index + mark.len();
        let sentence = text[start..end].trim();
        if text[end..].starts_with(char::is_whitespace)
            && !ABBRS.iter().any(|abbr| sentence.ends_with(abbr))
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

fn pack_sentences(paragraph: &str, max_len: usize, out: &mut Vec<String>) {
    pack_with(
        split_sentences(paragraph),
        " ",
        max_len,
        out,
        |sentence, out| {
            pack_with(sentence.split(','), ", ", max_len, out, |clause, out| {
                pack_with(clause.split_whitespace(), " ", max_len, out, |word, out| {
                    out.push(word.into())
                })
            });
        },
    );
}

/// Samples Gaussian latent noise via Box-Muller transform for Supertonic 3 flow matching.
pub fn supertonic_sample_noisy_latent<R: FnMut() -> f32>(
    duration: f32,
    sample_rate: usize,
    base_chunk_size: usize,
    chunk_compress: usize,
    latent_dim: usize,
    mut rng: R,
) -> (Vec<f32>, Vec<f32>, usize, usize) {
    let wav_len = (duration.max(0.0) * sample_rate as f32) as usize;
    let chunk_size = base_chunk_size * chunk_compress;
    let latent_len = if wav_len == 0 || chunk_size == 0 {
        0
    } else {
        wav_len.div_ceil(chunk_size)
    };
    let channels = latent_dim * chunk_compress;
    let noisy = (0..channels * latent_len)
        .map(|_| {
            let u1 = rng().max(1e-4);
            let u2 = rng();
            (-2.0_f32 * u1.ln()).sqrt() * (2.0_f32 * std::f32::consts::PI * u2).cos()
        })
        .collect();
    (noisy, vec![1.0_f32; latent_len], channels, latent_len)
}

/// Encodes mono floating-point audio samples into a standard RIFF/WAVE 16-bit PCM WAV buffer.
pub fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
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
        let clamped = (finite * 32767.0).round() as i16;
        out.extend_from_slice(&clamped.to_le_bytes());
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
    let is_cancelled =
        || synth_cancel.load(Ordering::SeqCst) || mgr.lock_playback().playback_gen != expected_gen;
    if is_cancelled() {
        return Ok(false);
    }
    {
        let Some(mut pb) = mgr.current_playback(expected_gen) else {
            return Ok(false);
        };
        pb.temp_wav = Some(wav_path.to_owned());
    }

    let mut eng_guard = mgr.lock_engine();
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
            let mut pk = mgr.lock_pack();
            // Re-check `synth_cancel` INSIDE `lock_pack()` for a strict happens-before total
            // order with `voice_stop_playback` (which sets `synth_cancel` before checking `pk.last_used`).
            if synth_cancel.load(Ordering::SeqCst) {
                drop(pk);
                drop(loaded);
                return Ok(false);
            }
            pk.mark_loaded()?;
        }
        *eng_guard = Some(loaded);
    }

    let params = SynthesisParams {
        lang: "en",
        total_steps: SUPERTONIC_DEFAULT_STEPS,
        speed: SUPERTONIC_READ_ALOUD_SPEED,
        silence_seconds: SUPERTONIC_SILENCE_SECONDS,
        deadline: Instant::now() + SYNTH_TIMEOUT,
    };
    let engine = eng_guard
        .as_mut()
        .ok_or("Supertonic 3 engine unavailable.")?;
    let Some((samples, sample_rate)) =
        engine.synthesize_cancellable(spoken, &params, &is_cancelled)?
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

fn run_cancellable_external_synthesis(
    mgr: &VoiceDomainManager,
    expected_gen: u64,
    runtime_bin: &Path,
    wav_path: &Path,
    spoken: &str,
) -> Result<bool, String> {
    cloak_core::storage::reject_symlink_path(runtime_bin)
        .map_err(|e| format!("Supertonic runtime rejected: {e}"))?;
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
    let stderr_pipe = child.stderr.take();
    let stdin_pipe = child.stdin.take();

    {
        let mut pb = mgr.lock_playback();
        if pb.playback_gen != expected_gen {
            terminate_voice_child(Some(child), job);
            return Ok(false);
        }
        pb.child = Some(child);
        pb.child_job = job;
        pb.temp_wav = Some(wav_path.to_owned());
    }

    let stderr_thr = std::thread::spawn(move || read_stderr(stderr_pipe, 16 * 1024));
    if let Some(mut stdin) = stdin_pipe {
        let _ = stdin.write_all(spoken.as_bytes());
    }

    let deadline = Instant::now() + SYNTH_TIMEOUT;
    let status = loop {
        {
            let Some(mut pb) = mgr.current_playback(expected_gen) else {
                return Ok(false);
            };
            let Some(child) = pb.child.as_mut() else {
                return Ok(false);
            };
            match child.try_wait() {
                Ok(Some(st)) => {
                    pb.child = None;
                    pb.child_job = None;
                    break st;
                }
                Ok(None) if Instant::now() >= deadline => {
                    terminate_voice_child(pb.child.take(), pb.child_job.take());
                    return Err("Supertonic synthesis timed out.".to_owned());
                }
                Ok(None) => {}
                Err(e) => {
                    pb.child = None;
                    pb.child_job = None;
                    return Err(format!("Supertonic runtime failed: {e}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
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

async fn wait_playback_child(
    mgr: Arc<VoiceDomainManager>,
    expected_gen: u64,
) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        loop {
            {
                let Some(mut pb) = mgr.current_playback(expected_gen) else {
                    return Ok(false);
                };
                let Some(child) = pb.child.as_mut() else {
                    return Ok(true);
                };
                let status = child.try_wait();
                if !matches!(status, Ok(None)) {
                    pb.child = None;
                    pb.child_job = None;
                    if let Some(wav) = pb.temp_wav.take() {
                        let _ = fs::remove_file(wav);
                    }
                }
                match status {
                    Ok(Some(status)) if status.success() => return Ok(true),
                    Ok(Some(status)) => {
                        return Err(format!("Local audio playback stopped ({status})."));
                    }
                    Err(e) => return Err(format!("Audio playback failed: {e}")),
                    Ok(None) => {}
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })
    .await
    .map_err(|e| format!("Audio playback monitor interrupted: {e}"))?
}
