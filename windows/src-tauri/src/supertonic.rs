//! Offline neural read-aloud voice (`Supertone/supertonic-3`, ONNX Runtime) with
//! 1:1 parity to macOS `LocalVoice.swift` (`docs/windows-plan.md` row 36).
//!
//! Design invariants:
//! - **Zero silent downloads:** The 398.7 MB ONNX bundle is NEVER downloaded automatically.
//!   Only an explicit user click in **General → Local Voice** starts a resumable `.part`
//!   download.
//! - **Fail-closed SHA-256 pinning:** All 7 files of `Supertone/supertonic-3` at commit
//!   `3cadd1ee6394adea1bd021217a0e650ede09a323` are pinned by exact byte length and SHA-256.
//!   Every file is verified both on download completion and again before loading sessions.
//! - **100% offline synthesis:** Once downloaded, `synthesize_wav` performs zero network I/O
//!   and produces standard 44.1 kHz 16-bit mono PCM WAV bytes at 1.5× Mac read-aloud speed.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ort::session::Session;
use ort::value::Tensor;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use unicode_normalization::UnicodeNormalization;

/// Hugging Face repository & pinned commit for Supertonic 3 ONNX assets.
pub const SUPERTONIC_REPO: &str = "Supertone/supertonic-3";
pub const SUPERTONIC_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";
pub const SUPERTONIC_VOICE_NAME: &str = "F1";
pub const SUPERTONIC_DEFAULT_STEPS: usize = 8;
pub const SUPERTONIC_READ_ALOUD_SPEED: f32 = 1.5;
pub const SUPERTONIC_SILENCE_SECONDS: f32 = 0.05;
pub const SUPERTONIC_MAX_CHUNK_LATIN: usize = 70;

/// Event emitted while downloading the Supertonic 3 offline voice bundle.
pub const EVENT_VOICE_DOWNLOAD_PROGRESS: &str = "cloak://voice-download-progress";

/// One pinned file of the `Supertone/supertonic-3` ONNX voice bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupertonicFilePin {
    pub rel_path: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

impl SupertonicFilePin {
    pub fn download_url(&self, base_override: Option<&str>) -> String {
        match base_override {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), self.rel_path),
            None => format!(
                "https://huggingface.co/{SUPERTONIC_REPO}/resolve/{SUPERTONIC_REVISION}/{}",
                self.rel_path
            ),
        }
    }
}

/// Exact verified 7-file manifest (`398,653,248` bytes total) at commit
/// `3cadd1ee6394adea1bd021217a0e650ede09a323`.
pub const SUPERTONIC_PINS: [SupertonicFilePin; 7] = [
    SupertonicFilePin {
        rel_path: "onnx/duration_predictor.onnx",
        bytes: 3_700_147,
        sha256: "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db",
    },
    SupertonicFilePin {
        rel_path: "onnx/text_encoder.onnx",
        bytes: 36_416_150,
        sha256: "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff",
    },
    SupertonicFilePin {
        rel_path: "onnx/vector_estimator.onnx",
        bytes: 256_534_781,
        sha256: "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c",
    },
    SupertonicFilePin {
        rel_path: "onnx/vocoder.onnx",
        bytes: 101_424_195,
        sha256: "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba",
    },
    SupertonicFilePin {
        rel_path: "onnx/tts.json",
        bytes: 8_253,
        sha256: "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09",
    },
    SupertonicFilePin {
        rel_path: "onnx/unicode_indexer.json",
        bytes: 277_676,
        sha256: "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f",
    },
    SupertonicFilePin {
        rel_path: "voice_styles/F1.json",
        bytes: 292_046,
        sha256: "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2",
    },
];

pub const SUPERTONIC_TOTAL_BYTES: u64 = 398_653_248;

/// Serializable lifecycle state for the Supertonic 3 offline voice card in General settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OfflineVoiceState {
    NotDownloaded,
    Downloading,
    Paused,
    Installed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineVoiceStatusDto {
    pub state: OfflineVoiceState,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub current_file: Option<String>,
    pub error: Option<String>,
    pub model_id: String,
    pub revision: String,
    pub voice_name: String,
    pub loaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceDownloadStop {
    Pause,
    Cancel,
}

struct DownloadProgressState {
    state: OfflineVoiceState,
    downloaded_bytes: u64,
    current_file: Option<String>,
    error: Option<String>,
    stop_tx: Option<oneshot::Sender<VoiceDownloadStop>>,
}

/// Manages downloading, verifying, caching, and synthesizing with Supertonic 3 ONNX.
pub struct SupertonicVoiceManager {
    root_dir: PathBuf,
    progress: Mutex<DownloadProgressState>,
    engine: Mutex<Option<LoadedSupertonicEngine>>,
    last_used: Mutex<Option<std::time::Instant>>,
}

impl SupertonicVoiceManager {
    /// Creates a manager rooted at `<data_dir>/models/supertonic-3`.
    /// Performs zero network I/O and loads no ONNX models on startup.
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        let root_dir = root_dir.into();
        let (state, downloaded_bytes) = scan_disk_state(&root_dir);
        Self {
            root_dir,
            progress: Mutex::new(DownloadProgressState {
                state,
                downloaded_bytes,
                current_file: None,
                error: None,
                stop_tx: None,
            }),
            engine: Mutex::new(None),
            last_used: Mutex::new(None),
        }
    }

    /// Releases loaded Supertonic 3 ONNX sessions (~180–350 MB) if unused for at least `max_idle`.
    pub fn unload_if_idle(&self, max_idle: std::time::Duration) -> bool {
        let should_unload = self
            .last_used
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t| t.elapsed() >= max_idle);
        if !should_unload {
            return false;
        }
        if let Ok(mut eng) = self.engine.lock()
            && eng.is_some()
        {
            *eng = None;
            if let Ok(mut used) = self.last_used.lock() {
                *used = None;
            }
            return true;
        }
        false
    }

    pub fn status(&self) -> OfflineVoiceStatusDto {
        let loaded = self.engine.lock().map(|g| g.is_some()).unwrap_or(false);
        let mut guard = self.progress.lock().unwrap();
        if guard.state != OfflineVoiceState::Downloading {
            let (disk_state, disk_bytes) = scan_disk_state(&self.root_dir);
            if guard.state != OfflineVoiceState::Failed || disk_state == OfflineVoiceState::Installed
            {
                guard.state = disk_state;
                guard.downloaded_bytes = disk_bytes;
                if disk_state == OfflineVoiceState::Installed {
                    guard.error = None;
                }
            }
        }
        OfflineVoiceStatusDto {
            state: guard.state,
            downloaded_bytes: guard.downloaded_bytes,
            total_bytes: SUPERTONIC_TOTAL_BYTES,
            current_file: guard.current_file.clone(),
            error: guard.error.clone(),
            model_id: "supertonic-3".to_string(),
            revision: SUPERTONIC_REVISION.to_string(),
            voice_name: SUPERTONIC_VOICE_NAME.to_string(),
            loaded,
        }
    }

    pub fn is_installed_quick(&self) -> bool {
        all_files_match_size(&self.root_dir)
    }

    /// Verifies all 7 files on disk against their exact pinned byte lengths and SHA-256 digests.
    pub fn verify_installed_pins(&self) -> bool {
        verify_all_files_on_disk(&self.root_dir)
    }

    /// Signals an active download to pause (keeping `.part` files for resume).
    pub fn pause_download(&self) -> OfflineVoiceStatusDto {
        if let Ok(mut guard) = self.progress.lock()
            && let Some(tx) = guard.stop_tx.take()
        {
            let _ = tx.send(VoiceDownloadStop::Pause);
        }
        self.status()
    }

    /// Signals an active download to cancel and deletes partial `.part` files.
    pub fn cancel_download(&self) -> OfflineVoiceStatusDto {
        let had_active = if let Ok(mut guard) = self.progress.lock() {
            if let Some(tx) = guard.stop_tx.take() {
                let _ = tx.send(VoiceDownloadStop::Cancel);
                true
            } else {
                false
            }
        } else {
            false
        };
        if !had_active {
            delete_partial_files(&self.root_dir);
            if let Ok(mut guard) = self.progress.lock() {
                let (disk_state, disk_bytes) = scan_disk_state(&self.root_dir);
                guard.state = disk_state;
                guard.downloaded_bytes = disk_bytes;
                guard.current_file = None;
                guard.error = None;
            }
        }
        self.status()
    }

    /// Unloads ONNX sessions and deletes all Supertonic 3 files from disk.
    pub fn remove_voice(&self) -> OfflineVoiceStatusDto {
        if let Ok(mut guard) = self.progress.lock()
            && let Some(tx) = guard.stop_tx.take()
        {
            let _ = tx.send(VoiceDownloadStop::Cancel);
        }
        if let Ok(mut eng) = self.engine.lock() {
            *eng = None;
        }
        let _ = fs::remove_dir_all(&self.root_dir);
        if let Ok(mut guard) = self.progress.lock() {
            guard.state = OfflineVoiceState::NotDownloaded;
            guard.downloaded_bytes = 0;
            guard.current_file = None;
            guard.error = None;
        }
        self.status()
    }

    /// Resumable, SHA-256-verified download of all 7 pinned `Supertone/supertonic-3` files.
    /// Calls `on_progress` periodically with updated snapshots.
    pub async fn download<F>(
        self: &Arc<Self>,
        base_override: Option<&str>,
        mut on_progress: F,
    ) -> Result<OfflineVoiceStatusDto, String>
    where
        F: FnMut(&OfflineVoiceStatusDto),
    {
        let (stop_tx, mut stop_rx) = oneshot::channel::<VoiceDownloadStop>();
        {
            let mut guard = self.progress.lock().unwrap();
            if guard.state == OfflineVoiceState::Downloading {
                return Err("Supertonic 3 is already downloading.".to_string());
            }
            guard.state = OfflineVoiceState::Downloading;
            guard.error = None;
            guard.stop_tx = Some(stop_tx);
        }
        on_progress(&self.status());

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| self.mark_failed(format!("Could not start download: {e}")))?;

        let mut completed_bytes: u64 = 0;
        let mut last_emit = Instant::now();

        for pin in &SUPERTONIC_PINS {
            let dest = self.root_dir.join(pin.rel_path);
            if file_matches_pin(&dest, pin) {
                completed_bytes += pin.bytes;
                self.update_progress(completed_bytes, Some(pin.rel_path));
                on_progress(&self.status());
                continue;
            }

            if let Some(parent) = dest.parent()
                && let Err(e) = cloak_core::storage::make_owner_only_dir(parent)
            {
                return Err(self.mark_failed(format!("Could not create voice folder: {e}")));
            }

            let part = part_path_for(&dest);
            let mut existing_len = fs::metadata(&part)
                .map(|m| if m.is_file() { m.len() } else { 0 })
                .unwrap_or(0);
            if existing_len >= pin.bytes {
                let _ = fs::remove_file(&part);
                existing_len = 0;
            }

            self.update_progress(completed_bytes + existing_len, Some(pin.rel_path));
            on_progress(&self.status());

            let url = pin.download_url(base_override);
            let mut req = client.get(&url);
            if existing_len > 0 {
                req = req.header("Range", format!("bytes={existing_len}-"));
            }
            let mut resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    return Err(
                        self.mark_failed(format!("Failed to download {}: {e}", pin.rel_path))
                    );
                }
            };

            let status = resp.status();
            let append = if existing_len > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT {
                true
            } else if status.is_success() {
                existing_len = 0;
                false
            } else {
                return Err(self.mark_failed(format!(
                    "Download for {} failed with HTTP {}",
                    pin.rel_path,
                    status.as_u16()
                )));
            };

            let mut file = match OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&part)
            {
                Ok(f) => f,
                Err(e) => {
                    return Err(
                        self.mark_failed(format!("Could not open temp file for {}: {e}", pin.rel_path))
                    );
                }
            };

            let mut file_bytes = existing_len;
            loop {
                let chunk_opt = tokio::select! {
                    biased;
                    stop = &mut stop_rx => {
                        let _ = file.flush();
                        drop(file);
                        match stop.unwrap_or(VoiceDownloadStop::Pause) {
                            VoiceDownloadStop::Pause => {
                                self.finish_stopped(OfflineVoiceState::Paused, completed_bytes + file_bytes);
                                let snap = self.status();
                                on_progress(&snap);
                                return Ok(snap);
                            }
                            VoiceDownloadStop::Cancel => {
                                delete_partial_files(&self.root_dir);
                                let (disk_state, disk_bytes) = scan_disk_state(&self.root_dir);
                                self.finish_stopped(disk_state, disk_bytes);
                                let snap = self.status();
                                on_progress(&snap);
                                return Ok(snap);
                            }
                        }
                    }
                    chunk = resp.chunk() => {
                        match chunk {
                            Ok(c) => c,
                            Err(e) => {
                                let _ = file.flush();
                                return Err(self.mark_failed(format!(
                                    "Network error downloading {}: {e}",
                                    pin.rel_path
                                )));
                            }
                        }
                    }
                };

                let Some(chunk) = chunk_opt else {
                    break;
                };
                if let Err(e) = file.write_all(&chunk) {
                    return Err(
                        self.mark_failed(format!("Disk write failed for {}: {e}", pin.rel_path))
                    );
                }
                file_bytes += chunk.len() as u64;
                if file_bytes > pin.bytes {
                    drop(file);
                    let _ = fs::remove_file(&part);
                    return Err(self.mark_failed(format!(
                        "{} exceeded expected size ({} bytes).",
                        pin.rel_path, pin.bytes
                    )));
                }
                if last_emit.elapsed() >= Duration::from_millis(150) {
                    self.update_progress(completed_bytes + file_bytes, Some(pin.rel_path));
                    on_progress(&self.status());
                    last_emit = Instant::now();
                }
            }

            if let Err(e) = file.sync_all() {
                return Err(self.mark_failed(format!("Could not flush {}: {e}", pin.rel_path)));
            }
            drop(file);

            if file_bytes != pin.bytes {
                let _ = fs::remove_file(&part);
                return Err(self.mark_failed(format!(
                    "{} size mismatch: expected {} bytes, got {file_bytes}",
                    pin.rel_path, pin.bytes
                )));
            }
            let actual_sha = match sha256_file_streaming(&part) {
                Ok(h) => h,
                Err(e) => {
                    let _ = fs::remove_file(&part);
                    return Err(
                        self.mark_failed(format!("Could not hash {}: {e}", pin.rel_path))
                    );
                }
            };
            if actual_sha != pin.sha256 {
                let _ = fs::remove_file(&part);
                return Err(self.mark_failed(format!(
                    "{} SHA-256 verification failed (expected {}, got {actual_sha})",
                    pin.rel_path, pin.sha256
                )));
            }

            let _ = cloak_core::storage::set_owner_only_file_permissions(&part);
            if dest.exists() {
                let _ = fs::remove_file(&dest);
            }
            if let Err(e) = fs::rename(&part, &dest) {
                return Err(
                    self.mark_failed(format!("Could not finalize {}: {e}", pin.rel_path))
                );
            }

            completed_bytes += pin.bytes;
            self.update_progress(completed_bytes, Some(pin.rel_path));
            on_progress(&self.status());
        }

        {
            let mut guard = self.progress.lock().unwrap();
            guard.state = OfflineVoiceState::Installed;
            guard.downloaded_bytes = SUPERTONIC_TOTAL_BYTES;
            guard.current_file = None;
            guard.error = None;
            guard.stop_tx = None;
        }
        let snap = self.status();
        on_progress(&snap);
        Ok(snap)
    }

    /// Synthesizes `text` strictly offline using the verified Supertonic 3 ONNX sessions,
    /// returning standard 44.1 kHz 16-bit mono PCM WAV bytes.
    pub fn synthesize_wav(&self, text: &str, speed: f32) -> Result<Vec<u8>, String> {
        if text.trim().is_empty() {
            return Err("There is nothing to read aloud.".to_string());
        }
        if !self.is_installed_quick() {
            return Err(
                "Download Supertonic 3 in Local Voice settings to use it.".to_string(),
            );
        }

        let mut engine_guard = self
            .engine
            .lock()
            .map_err(|_| "Offline voice engine lock failed.".to_string())?;
        if engine_guard.is_none() {
            if !self.verify_installed_pins() {
                return Err(
                    "The downloaded voice files changed. Download Supertonic 3 again in Local Voice settings."
                        .to_string(),
                );
            }
            let loaded = LoadedSupertonicEngine::load(&self.root_dir)?;
            *engine_guard = Some(loaded);
        }
        let engine = engine_guard
            .as_mut()
            .expect("Supertonic 3 engine initialized above");
        let (samples, sample_rate) = engine.synthesize(
            text,
            "en",
            SUPERTONIC_DEFAULT_STEPS,
            speed,
            SUPERTONIC_SILENCE_SECONDS,
        )?;
        if let Ok(mut used) = self.last_used.lock() {
            *used = Some(std::time::Instant::now());
        }
        Ok(encode_pcm16_wav(&samples, sample_rate))
    }

    fn update_progress(&self, downloaded_bytes: u64, current_file: Option<&str>) {
        if let Ok(mut guard) = self.progress.lock() {
            guard.downloaded_bytes = downloaded_bytes.min(SUPERTONIC_TOTAL_BYTES);
            guard.current_file = current_file.map(ToString::to_string);
        }
    }

    fn finish_stopped(&self, next_state: OfflineVoiceState, downloaded_bytes: u64) {
        if let Ok(mut guard) = self.progress.lock() {
            guard.state = next_state;
            guard.downloaded_bytes = downloaded_bytes.min(SUPERTONIC_TOTAL_BYTES);
            guard.current_file = None;
            guard.error = None;
            guard.stop_tx = None;
        }
    }

    fn mark_failed(&self, message: String) -> String {
        if let Ok(mut guard) = self.progress.lock() {
            guard.state = OfflineVoiceState::Failed;
            guard.current_file = None;
            guard.error = Some(message.clone());
            guard.stop_tx = None;
        }
        message
    }
}

// ---------------------------------------------------------------------------
// Loaded ONNX Runtime 4-Stage Pipeline
// ---------------------------------------------------------------------------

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

struct VoiceStyle {
    ttl_values: Vec<f32>,
    ttl_dims: Vec<usize>,
    dp_values: Vec<f32>,
    dp_dims: Vec<usize>,
}

impl VoiceStyle {
    fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read(path).map_err(|e| format!("Failed reading voice style: {e}"))?;
        let parsed: VoiceStyleJson =
            serde_json::from_slice(&raw).map_err(|e| format!("Invalid voice style JSON: {e}"))?;
        let ttl_values = flatten_3d(&parsed.style_ttl.data);
        let dp_values = flatten_3d(&parsed.style_dp.data);
        let ttl_expected: usize = parsed.style_ttl.dims.iter().product();
        let dp_expected: usize = parsed.style_dp.dims.iter().product();
        if ttl_values.len() != ttl_expected || dp_values.len() != dp_expected {
            return Err("Voice style tensor dimensions do not match data length.".to_string());
        }
        Ok(Self {
            ttl_values,
            ttl_dims: parsed.style_ttl.dims,
            dp_values,
            dp_dims: parsed.style_dp.dims,
        })
    }
}

fn flatten_3d(data: &[Vec<Vec<f32>>]) -> Vec<f32> {
    let mut out = Vec::new();
    for plane in data {
        for row in plane {
            out.extend_from_slice(row);
        }
    }
    out
}

struct LoadedSupertonicEngine {
    _env: ort::environment::Environment,
    sample_rate: usize,
    base_chunk_size: usize,
    chunk_compress_factor: usize,
    latent_dim: usize,
    indexer: Vec<i64>,
    style: VoiceStyle,
    duration_predictor: Session,
    text_encoder: Session,
    vector_estimator: Session,
    vocoder: Session,
}

impl LoadedSupertonicEngine {
    fn load(root_dir: &Path) -> Result<Self, String> {
        let tts_raw = fs::read(root_dir.join("onnx/tts.json"))
            .map_err(|e| format!("Failed reading tts.json: {e}"))?;
        let tts_cfg: TtsConfigJson =
            serde_json::from_slice(&tts_raw).map_err(|e| format!("Invalid tts.json: {e}"))?;

        let idx_raw = fs::read(root_dir.join("onnx/unicode_indexer.json"))
            .map_err(|e| format!("Failed reading unicode_indexer.json: {e}"))?;
        let indexer: Vec<i64> = serde_json::from_slice(&idx_raw)
            .map_err(|e| format!("Invalid unicode_indexer.json: {e}"))?;

        let style = VoiceStyle::load(&root_dir.join("voice_styles/F1.json"))?;

        let env = ort::init()
            .with_name("cloak-supertonic3")
            .with_telemetry(false)
            .build()
            .map_err(|e| format!("ONNX Runtime environment init failed: {e}"))?;

        let load_session = |rel: &str| -> Result<Session, String> {
            let path = root_dir.join(rel);
            Session::builder(&env)
                .map_err(|e| format!("ONNX Runtime init failed ({rel}): {e}"))?
                .with_intra_threads(4)
                .map_err(|e| format!("ONNX thread config failed ({rel}): {e}"))?
                .commit_from_file(&path)
                .map_err(|e| format!("Failed loading ONNX model {rel}: {e}"))
        };

        let duration_predictor = load_session("onnx/duration_predictor.onnx")?;
        let text_encoder = load_session("onnx/text_encoder.onnx")?;
        let vector_estimator = load_session("onnx/vector_estimator.onnx")?;
        let vocoder = load_session("onnx/vocoder.onnx")?;

        Ok(Self {
            _env: env,
            sample_rate: tts_cfg.ae.sample_rate,
            base_chunk_size: tts_cfg.ae.base_chunk_size,
            chunk_compress_factor: tts_cfg.ttl.chunk_compress_factor,
            latent_dim: tts_cfg.ttl.latent_dim,
            indexer,
            style,
            duration_predictor,
            text_encoder,
            vector_estimator,
            vocoder,
        })
    }

    fn synthesize(
        &mut self,
        text: &str,
        lang: &str,
        total_steps: usize,
        speed: f32,
        silence_seconds: f32,
    ) -> Result<(Vec<f32>, u32), String> {
        let chunks = chunk_text(text, SUPERTONIC_MAX_CHUNK_LATIN);
        if chunks.is_empty() {
            return Err("There is nothing to read aloud.".to_string());
        }

        let silence_samples = ((silence_seconds.max(0.0)) * self.sample_rate as f32) as usize;
        let mut all_samples: Vec<f32> = Vec::new();

        for (idx, chunk) in chunks.iter().enumerate() {
            let chunk_samples = self.infer_chunk(chunk, lang, total_steps, speed)?;
            if idx > 0 && silence_samples > 0 {
                all_samples.resize(all_samples.len() + silence_samples, 0.0);
            }
            all_samples.extend_from_slice(&chunk_samples);
        }

        if all_samples.is_empty() {
            return Err("Supertonic 3 produced empty audio.".to_string());
        }

        Ok((all_samples, self.sample_rate as u32))
    }

    fn infer_chunk(
        &mut self,
        chunk: &str,
        lang: &str,
        total_steps: usize,
        speed: f32,
    ) -> Result<Vec<f32>, String> {
        let cleaned = preprocess_text(chunk, lang);
        if cleaned.is_empty() {
            return Ok(Vec::new());
        }

        let ids = encode_unicode_ids(&cleaned, &self.indexer);
        let text_len = ids.len();
        if text_len == 0 {
            return Ok(Vec::new());
        }
        let text_mask_vec = vec![1.0_f32; text_len];

        // --- Stage 1: duration_predictor ---
        let dp_text_ids = Tensor::from_array(([1usize, text_len], ids.clone()))
            .map_err(|e| format!("text_ids tensor error: {e}"))?;
        let dp_text_mask = Tensor::from_array(([1usize, 1usize, text_len], text_mask_vec.clone()))
            .map_err(|e| format!("text_mask tensor error: {e}"))?;
        let dp_style = Tensor::from_array((self.style.dp_dims.clone(), self.style.dp_values.clone()))
            .map_err(|e| format!("style_dp tensor error: {e}"))?;

        let dp_outputs = self
            .duration_predictor
            .run(ort::inputs![
                "text_ids" => dp_text_ids,
                "text_mask" => dp_text_mask,
                "style_dp" => dp_style,
            ])
            .map_err(|e| format!("duration_predictor inference failed: {e}"))?;
        let (_, dur_slice) = dp_outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("duration_predictor output extract failed: {e}"))?;
        let raw_dur = dur_slice.first().copied().unwrap_or(0.5);
        let duration = (raw_dur / speed.max(0.05)).max(0.05);
        drop(dp_outputs);

        // --- Stage 2: text_encoder ---
        let te_text_ids = Tensor::from_array(([1usize, text_len], ids))
            .map_err(|e| format!("text_encoder text_ids tensor error: {e}"))?;
        let te_text_mask = Tensor::from_array(([1usize, 1usize, text_len], text_mask_vec.clone()))
            .map_err(|e| format!("text_encoder text_mask tensor error: {e}"))?;
        let te_style_ttl =
            Tensor::from_array((self.style.ttl_dims.clone(), self.style.ttl_values.clone()))
                .map_err(|e| format!("style_ttl tensor error: {e}"))?;

        let te_outputs = self
            .text_encoder
            .run(ort::inputs![
                "text_ids" => te_text_ids,
                "text_mask" => te_text_mask,
                "style_ttl" => te_style_ttl,
            ])
            .map_err(|e| format!("text_encoder inference failed: {e}"))?;
        let (te_shape, te_slice) = te_outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("text_encoder output extract failed: {e}"))?;
        let text_emb_shape: Vec<usize> = te_shape.iter().map(|&d| d as usize).collect();
        let text_emb_data: Vec<f32> = te_slice.to_vec();
        drop(te_outputs);

        // --- Stage 3: sample noisy latent & run vector_estimator loop ---
        let mut rng = rand::thread_rng();
        let (mut latent_data, latent_mask_data, channels, latent_len) = sample_noisy_latent(
            duration,
            self.sample_rate,
            self.base_chunk_size,
            self.chunk_compress_factor,
            self.latent_dim,
            || rng.r#gen::<f32>(),
        );
        if latent_len == 0 {
            return Ok(Vec::new());
        }

        for step in 0..total_steps {
            let noisy_t = Tensor::from_array(([1usize, channels, latent_len], latent_data))
                .map_err(|e| format!("noisy_latent tensor error: {e}"))?;
            let text_emb_t =
                Tensor::from_array((text_emb_shape.clone(), text_emb_data.clone()))
                    .map_err(|e| format!("text_emb tensor error: {e}"))?;
            let style_ttl_t =
                Tensor::from_array((self.style.ttl_dims.clone(), self.style.ttl_values.clone()))
                    .map_err(|e| format!("vector_estimator style_ttl error: {e}"))?;
            let latent_mask_t =
                Tensor::from_array(([1usize, 1usize, latent_len], latent_mask_data.clone()))
                    .map_err(|e| format!("latent_mask tensor error: {e}"))?;
            let text_mask_t =
                Tensor::from_array(([1usize, 1usize, text_len], text_mask_vec.clone()))
                    .map_err(|e| format!("vector_estimator text_mask error: {e}"))?;
            let cur_step_t = Tensor::from_array(([1usize], vec![step as f32]))
                .map_err(|e| format!("current_step tensor error: {e}"))?;
            let tot_step_t = Tensor::from_array(([1usize], vec![total_steps as f32]))
                .map_err(|e| format!("total_step tensor error: {e}"))?;

            let ve_outputs = self
                .vector_estimator
                .run(ort::inputs![
                    "noisy_latent" => noisy_t,
                    "text_emb" => text_emb_t,
                    "style_ttl" => style_ttl_t,
                    "latent_mask" => latent_mask_t,
                    "text_mask" => text_mask_t,
                    "current_step" => cur_step_t,
                    "total_step" => tot_step_t,
                ])
                .map_err(|e| format!("vector_estimator step {step} failed: {e}"))?;
            let (_, denoised_slice) = ve_outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("vector_estimator output extract failed: {e}"))?;
            latent_data = denoised_slice.to_vec();
        }

        // --- Stage 4: vocoder ---
        let voc_latent = Tensor::from_array(([1usize, channels, latent_len], latent_data))
            .map_err(|e| format!("vocoder latent tensor error: {e}"))?;
        let voc_outputs = self
            .vocoder
            .run(ort::inputs!["latent" => voc_latent])
            .map_err(|e| format!("vocoder inference failed: {e}"))?;
        let (_, wav_slice) = voc_outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("vocoder output extract failed: {e}"))?;

        let trim_len = ((self.sample_rate as f32 * duration) as usize).min(wav_slice.len());
        let out = if trim_len > 0 {
            wav_slice[..trim_len].to_vec()
        } else {
            wav_slice.to_vec()
        };
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Pure Text Preprocessing, Chunking, Latent Sampling & WAV Encoding
// ---------------------------------------------------------------------------

/// Preprocesses text verbatim with `Supertonic3UnicodeProcessor.preprocess`.
pub fn preprocess_text(raw: &str, lang: &str) -> String {
    let mut text: String = raw
        .nfkd()
        .filter(|&ch| !is_emoji_codepoint(ch as u32))
        .collect();

    const SYMBOL_REPLACEMENTS: [(&str, &str); 17] = [
        ("\u{2013}", "-"),
        ("\u{2011}", "-"),
        ("\u{2014}", "-"),
        ("_", " "),
        ("\u{201C}", "\""),
        ("\u{201D}", "\""),
        ("\u{2018}", "'"),
        ("\u{2019}", "'"),
        ("\u{00B4}", "'"),
        ("`", "'"),
        ("[", " "),
        ("]", " "),
        ("|", " "),
        ("/", " "),
        ("#", " "),
        ("\u{2192}", " "),
        ("\u{2190}", " "),
    ];
    for (old, new) in SYMBOL_REPLACEMENTS {
        text = text.replace(old, new);
    }

    const DECORATIVE_SYMBOLS: [&str; 5] = ["\u{2665}", "\u{2606}", "\u{2661}", "\u{00A9}", "\\"];
    for sym in DECORATIVE_SYMBOLS {
        text = text.replace(sym, "");
    }

    const EXPRESSION_REPLACEMENTS: [(&str, &str); 3] = [
        ("@", " at "),
        ("e.g.,", "for example, "),
        ("i.e.,", "that is, "),
    ];
    for (old, new) in EXPRESSION_REPLACEMENTS {
        text = text.replace(old, new);
    }

    for spaced in [" ,", " .", " !", " ?", " ;", " :", " '"] {
        text = text.replace(spaced, &spaced[1..]);
    }
    for (dup, single) in [("\"\"", "\""), ("''", "'"), ("``", "`")] {
        while text.contains(dup) {
            text = text.replace(dup, single);
        }
    }

    text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut final_text = trimmed.to_string();
    let ends_with_punc = final_text.chars().last().is_some_and(|c| {
        matches!(
            c,
            '.' | '!'
                | '?'
                | ';'
                | ':'
                | ','
                | '\''
                | '"'
                | '\u{201C}'
                | '\u{201D}'
                | '\u{2018}'
                | '\u{2019}'
                | ')'
                | ']'
                | '}'
                | '…'
                | '。'
                | '」'
                | '』'
                | '】'
                | '〉'
                | '》'
                | '›'
                | '»'
        )
    });
    if !ends_with_punc {
        final_text.push('.');
    }

    format!("<{lang}>{final_text}</{lang}>")
}

fn is_emoji_codepoint(v: u32) -> bool {
    matches!(
        v,
        0x1F600..=0x1F64F
            | 0x1F300..=0x1F5FF
            | 0x1F680..=0x1F6FF
            | 0x1F700..=0x1F77F
            | 0x1F780..=0x1F7FF
            | 0x1F800..=0x1F8FF
            | 0x1F900..=0x1F9FF
            | 0x1FA00..=0x1FA6F
            | 0x1FA70..=0x1FAFF
            | 0x2600..=0x26FF
            | 0x2700..=0x27BF
            | 0x1F1E6..=0x1F1FF
    )
}

fn encode_unicode_ids(text: &str, indexer: &[i64]) -> Vec<i64> {
    text.chars()
        .map(|ch| {
            let cp = ch as usize;
            indexer.get(cp).copied().unwrap_or(-1)
        })
        .collect()
}

/// Abbreviation-aware text chunker mirroring `Supertonic3TextChunker.chunk`.
pub fn chunk_text(raw: &str, max_len: usize) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut chunks = Vec::new();
    for para in split_paragraphs(trimmed) {
        let p = para.trim();
        if p.is_empty() {
            continue;
        }
        if p.chars().count() <= max_len {
            chunks.push(p.to_string());
            continue;
        }
        pack_sentences(p, max_len, &mut chunks);
    }
    chunks
}

fn split_paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(cur.join("\n"));
                cur.clear();
            }
        } else {
            cur.push(line);
        }
    }
    if !cur.is_empty() {
        out.push(cur.join("\n"));
    }
    out
}

fn split_sentences(text: &str) -> Vec<String> {
    const ABBREVIATIONS: [&str; 21] = [
        "Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Sr.", "Jr.", "St.", "Ave.", "Rd.", "Blvd.",
        "Dept.", "Inc.", "Ltd.", "Co.", "Corp.", "etc.", "vs.", "i.e.", "e.g.", "Ph.D.",
    ];
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut sentences = Vec::new();
    let mut last_start = 0usize;

    let mut i = 0usize;
    while i < chars.len() {
        let (idx, ch) = chars[i];
        if matches!(ch, '.' | '!' | '?') && i + 1 < chars.len() && chars[i + 1].1.is_whitespace() {
            let end_punc = idx + ch.len_utf8();
            let candidate = text[last_start..end_punc].trim();
            let is_abbr = ABBREVIATIONS.iter().any(|a| candidate.ends_with(a));
            if !is_abbr {
                let mut next_i = i + 1;
                while next_i < chars.len() && chars[next_i].1.is_whitespace() {
                    next_i += 1;
                }
                let split_at = if next_i < chars.len() {
                    chars[next_i].0
                } else {
                    text.len()
                };
                sentences.push(text[last_start..split_at].trim().to_string());
                last_start = split_at;
                i = next_i;
                continue;
            }
        }
        i += 1;
    }
    if last_start < text.len() {
        let rem = text[last_start..].trim();
        if !rem.is_empty() {
            sentences.push(rem.to_string());
        }
    }
    if sentences.is_empty() {
        vec![text.to_string()]
    } else {
        sentences
    }
}

fn pack_sentences(paragraph: &str, max_len: usize, out: &mut Vec<String>) {
    let mut current = String::new();
    for sent in split_sentences(paragraph) {
        let s = sent.trim();
        if s.is_empty() {
            continue;
        }
        if s.chars().count() > max_len {
            flush_chunk(&mut current, out);
            pack_commas(s, max_len, out);
            continue;
        }
        if !current.is_empty() && current.chars().count() + s.chars().count() + 1 > max_len {
            flush_chunk(&mut current, out);
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(s);
    }
    flush_chunk(&mut current, out);
}

fn pack_commas(sentence: &str, max_len: usize, out: &mut Vec<String>) {
    let mut current = String::new();
    for raw_part in sentence.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        if part.chars().count() > max_len {
            flush_chunk(&mut current, out);
            pack_words(part, max_len, out);
            continue;
        }
        if !current.is_empty() && current.chars().count() + part.chars().count() + 2 > max_len {
            flush_chunk(&mut current, out);
        }
        if !current.is_empty() {
            current.push_str(", ");
        }
        current.push_str(part);
    }
    flush_chunk(&mut current, out);
}

fn pack_words(phrase: &str, max_len: usize, out: &mut Vec<String>) {
    let mut current = String::new();
    for word in phrase.split_whitespace() {
        if !current.is_empty() && current.chars().count() + word.chars().count() + 1 > max_len {
            flush_chunk(&mut current, out);
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    flush_chunk(&mut current, out);
}

fn flush_chunk(buf: &mut String, out: &mut Vec<String>) {
    let trimmed = buf.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    buf.clear();
}

/// Box-Muller noisy latent sampler mirroring `Supertonic3LatentSampler.sampleNoisyLatent`.
pub fn sample_noisy_latent<R: FnMut() -> f32>(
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
    let mut noisy = vec![0.0_f32; channels * latent_len];
    for c in 0..channels {
        let row = c * latent_len;
        for t in 0..latent_len {
            let u1 = rng().max(1e-4);
            let u2 = rng();
            noisy[row + t] = (-2.0_f32 * u1.ln()).sqrt() * (2.0_f32 * std::f32::consts::PI * u2).cos();
        }
    }
    let mask = vec![1.0_f32; latent_len];
    (noisy, mask, channels, latent_len)
}

/// Encodes normalized mono Float32 PCM (`[-1.0, 1.0]`) into a standard RIFF PCM-16 WAV buffer.
pub fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let num_channels: u16 = 1;
    let bits_per_sample: u16 = 16;
    let byte_rate: u32 = sample_rate * num_channels as u32 * (bits_per_sample as u32 / 8);
    let block_align: u16 = num_channels * (bits_per_sample / 8);
    let data_bytes: u32 = (samples.len() * 2) as u32;
    let riff_size: u32 = 36 + data_bytes;

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format = 1
    out.extend_from_slice(&num_channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// Disk Inspection & Streaming SHA-256 Pin Verification
// ---------------------------------------------------------------------------

fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn all_files_match_size(root_dir: &Path) -> bool {
    SUPERTONIC_PINS.iter().all(|pin| {
        let path = root_dir.join(pin.rel_path);
        fs::metadata(&path)
            .map(|m| m.is_file() && m.len() == pin.bytes)
            .unwrap_or(false)
    })
}

fn file_matches_pin(path: &Path, pin: &SupertonicFilePin) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != pin.bytes {
        return false;
    }
    sha256_file_streaming(path)
        .map(|h| h == pin.sha256)
        .unwrap_or(false)
}

fn verify_all_files_on_disk(root_dir: &Path) -> bool {
    SUPERTONIC_PINS
        .iter()
        .all(|pin| file_matches_pin(&root_dir.join(pin.rel_path), pin))
}

fn scan_disk_state(root_dir: &Path) -> (OfflineVoiceState, u64) {
    let mut downloaded = 0u64;
    let mut all_present = true;
    let mut has_any = false;
    for pin in &SUPERTONIC_PINS {
        let dest = root_dir.join(pin.rel_path);
        if let Ok(meta) = fs::metadata(&dest)
            && meta.is_file()
            && meta.len() == pin.bytes
        {
            downloaded += pin.bytes;
            has_any = true;
            continue;
        }
        all_present = false;
        let part = part_path_for(&dest);
        if let Ok(meta) = fs::metadata(&part)
            && meta.is_file()
        {
            downloaded += meta.len().min(pin.bytes);
            if meta.len() > 0 {
                has_any = true;
            }
        }
    }
    if all_present {
        (OfflineVoiceState::Installed, SUPERTONIC_TOTAL_BYTES)
    } else if has_any {
        (OfflineVoiceState::Paused, downloaded)
    } else {
        (OfflineVoiceState::NotDownloaded, 0)
    }
}

fn delete_partial_files(root_dir: &Path) {
    for pin in &SUPERTONIC_PINS {
        let part = part_path_for(&root_dir.join(pin.rel_path));
        let _ = fs::remove_file(&part);
    }
}

fn sha256_file_streaming(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_pins_sum_to_exact_total_and_have_valid_sha256_hex() {
        let sum: u64 = SUPERTONIC_PINS.iter().map(|p| p.bytes).sum();
        assert_eq!(sum, SUPERTONIC_TOTAL_BYTES);
        for pin in &SUPERTONIC_PINS {
            assert_eq!(pin.sha256.len(), 64, "bad sha256 len for {}", pin.rel_path);
            assert!(pin.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn preprocess_text_strips_emoji_normalizes_punctuation_and_wraps_lang() {
        let cleaned = preprocess_text("Hello 👋 — e.g., test@example.com  ", "en");
        assert_eq!(
            cleaned,
            "<en>Hello - for example, test at example.com.</en>"
        );
        assert_eq!(preprocess_text("Already ends!", "en"), "<en>Already ends!</en>");
        assert_eq!(preprocess_text("   ", "en"), "");
    }

    #[test]
    fn chunker_respects_abbreviations_and_length_cap() {
        let input = "Dr. Smith went to St. Louis. It was a very nice day with clear blue skies, warm sunshine, and calm winds across the river.";
        let chunks = chunk_text(input, 70);
        assert!(chunks.len() >= 2);
        assert!(chunks[0].starts_with("Dr. Smith went to St. Louis."));
        for c in &chunks {
            assert!(c.chars().count() <= 70, "chunk too long: {c}");
        }
    }

    #[test]
    fn latent_sampler_and_wav_encoder_produce_valid_shapes_and_riff_header() {
        let mut seed = 0.25_f32;
        let (latent, mask, channels, len) = sample_noisy_latent(1.0, 44_100, 512, 6, 24, || {
            seed = (seed + 0.13) % 0.99;
            seed
        });
        assert_eq!(channels, 144);
        assert_eq!(len, 15); // ceil(44100 / 3072) = 15
        assert_eq!(latent.len(), 144 * 15);
        assert_eq!(mask.len(), 15);
        assert!(latent.iter().all(|v| v.is_finite()));

        let wav = encode_pcm16_wav(&[0.0, 0.5, -0.5, 1.0], 44_100);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 8);
    }

    #[test]
    fn tampered_voice_files_fail_closed_before_loading_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("supertonic-3");
        let mgr = SupertonicVoiceManager::new(&root);
        assert_eq!(mgr.status().state, OfflineVoiceState::NotDownloaded);

        // Write fake files of exact pinned lengths (only small ones + sparse placeholder) -> must reject!
        for pin in &SUPERTONIC_PINS {
            let path = root.join(pin.rel_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let f = fs::File::create(&path).unwrap();
            f.set_len(pin.bytes).unwrap();
        }
        assert!(mgr.is_installed_quick());
        assert!(!mgr.verify_installed_pins());

        let err = mgr.synthesize_wav("Hello world", 1.5).unwrap_err();
        assert!(
            err.contains("changed"),
            "expected tamper refusal message, got: {err}"
        );
    }

    /// Opt-in live end-to-end test: downloads the real 398.7 MB `Supertone/supertonic-3`
    /// ONNX bundle into a temporary directory, verifies all 7 SHA-256 pins, runs all 4
    /// ONNX stages, verifies non-silent 44.1 kHz WAV output, and deletes the temp files on drop.
    #[tokio::test]
    #[ignore = "downloads 398.7 MB Supertonic 3 ONNX bundle from Hugging Face"]
    async fn live_supertonic3_download_verify_and_synthesize() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(SupertonicVoiceManager::new(dir.path().join("supertonic-3")));
        let snap = mgr.download(None, |_| {}).await.expect("download supertonic-3");
        assert_eq!(snap.state, OfflineVoiceState::Installed);
        assert_eq!(snap.downloaded_bytes, SUPERTONIC_TOTAL_BYTES);
        assert!(mgr.verify_installed_pins());

        let wav = mgr
            .synthesize_wav("Cloak offline voice check passed.", SUPERTONIC_READ_ALOUD_SPEED)
            .expect("synthesize WAV");
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert!(wav.len() > 20_000, "WAV unexpectedly short: {} bytes", wav.len());
        // Verify audio is genuinely non-silent (RMS energy > 0).
        let pcm_bytes = &wav[44..];
        let max_abs = pcm_bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(max_abs > 1000, "synthesized WAV was silent (peak={max_abs})");
    }
}
