//! Offline neural read-aloud voice (`Supertone/supertonic-3`, ONNX Runtime) with
//! 1:1 parity to macOS `LocalVoice.swift`: zero silent downloads, fail-closed SHA-256
//! pinning of all 7 files, and 100% offline 44.1 kHz 16-bit mono PCM WAV synthesis.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ort::session::Session;
use ort::value::Tensor;
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use unicode_normalization::UnicodeNormalization;

pub const SUPERTONIC_REPO: &str = "Supertone/supertonic-3";
pub const SUPERTONIC_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";
pub const SUPERTONIC_VOICE_NAME: &str = "F1";
pub const SUPERTONIC_DEFAULT_STEPS: usize = 8;
pub const SUPERTONIC_READ_ALOUD_SPEED: f32 = 1.5;
pub const SUPERTONIC_SILENCE_SECONDS: f32 = 0.05;
pub const SUPERTONIC_MAX_CHUNK_LATIN: usize = 70;
pub const EVENT_VOICE_DOWNLOAD_PROGRESS: &str = "cloak://voice-download-progress";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupertonicFilePin { pub rel_path: &'static str, pub bytes: u64, pub sha256: &'static str }

impl SupertonicFilePin {
    pub fn download_url(&self, base_override: Option<&str>) -> String {
        match base_override {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), self.rel_path),
            None => format!("https://huggingface.co/{SUPERTONIC_REPO}/resolve/{SUPERTONIC_REVISION}/{}", self.rel_path),
        }
    }
}

pub const SUPERTONIC_PINS: [SupertonicFilePin; 7] = [
    SupertonicFilePin { rel_path: "onnx/duration_predictor.onnx", bytes: 3_700_147, sha256: "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db" },
    SupertonicFilePin { rel_path: "onnx/text_encoder.onnx", bytes: 36_416_150, sha256: "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff" },
    SupertonicFilePin { rel_path: "onnx/vector_estimator.onnx", bytes: 256_534_781, sha256: "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c" },
    SupertonicFilePin { rel_path: "onnx/vocoder.onnx", bytes: 101_424_195, sha256: "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba" },
    SupertonicFilePin { rel_path: "onnx/tts.json", bytes: 8_253, sha256: "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09" },
    SupertonicFilePin { rel_path: "onnx/unicode_indexer.json", bytes: 277_676, sha256: "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f" },
    SupertonicFilePin { rel_path: "voice_styles/F1.json", bytes: 292_046, sha256: "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2" },
];
pub const SUPERTONIC_TOTAL_BYTES: u64 = 398_653_248;

camel_enum!(pub enum OfflineVoiceState { NotDownloaded, Downloading, Paused, Installed, Failed });
camel_struct!(pub struct OfflineVoiceStatusDto {
    pub state: OfflineVoiceState, pub downloaded_bytes: u64, pub total_bytes: u64,
    pub current_file: Option<String>, pub error: Option<String>,
    pub model_id: String, pub revision: String, pub voice_name: String, pub loaded: bool,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceDownloadStop { Pause, Cancel }

struct DownloadProgressState {
    state: OfflineVoiceState, downloaded_bytes: u64,
    current_file: Option<String>, error: Option<String>, stop_tx: Option<oneshot::Sender<VoiceDownloadStop>>,
}

pub struct SupertonicVoiceManager {
    root_dir: PathBuf,
    progress: Mutex<DownloadProgressState>,
    engine: Mutex<Option<LoadedSupertonicEngine>>,
    last_used: Mutex<Option<Instant>>,
}

impl SupertonicVoiceManager {
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        let root_dir = root_dir.into();
        let (state, downloaded_bytes) = scan_disk_state(&root_dir);
        Self {
            root_dir, engine: Mutex::new(None), last_used: Mutex::new(None),
            progress: Mutex::new(DownloadProgressState { state, downloaded_bytes, current_file: None, error: None, stop_tx: None }),
        }
    }

    pub fn unload_if_idle(&self, max_idle: Duration) -> bool {
        if !self.last_used.lock().ok().and_then(|g| *g).is_some_and(|t| t.elapsed() >= max_idle) { return false; }
        if let Ok(mut eng) = self.engine.lock() && eng.is_some() {
            *eng = None;
            if let Ok(mut used) = self.last_used.lock() { *used = None; }
            return true;
        }
        false
    }

    pub fn status(&self) -> OfflineVoiceStatusDto {
        let loaded = self.engine.lock().map(|g| g.is_some()).unwrap_or(false);
        let mut g = self.progress.lock().unwrap();
        if g.state != OfflineVoiceState::Downloading {
            let (disk_state, disk_bytes) = scan_disk_state(&self.root_dir);
            if g.state != OfflineVoiceState::Failed || disk_state == OfflineVoiceState::Installed {
                (g.state, g.downloaded_bytes) = (disk_state, disk_bytes);
                if disk_state == OfflineVoiceState::Installed { g.error = None; }
            }
        }
        OfflineVoiceStatusDto {
            state: g.state, downloaded_bytes: g.downloaded_bytes, total_bytes: SUPERTONIC_TOTAL_BYTES,
            current_file: g.current_file.clone(), error: g.error.clone(),
            model_id: "supertonic-3".to_string(), revision: SUPERTONIC_REVISION.to_string(),
            voice_name: SUPERTONIC_VOICE_NAME.to_string(), loaded,
        }
    }

    pub fn is_installed_quick(&self) -> bool { all_files_match_size(&self.root_dir) }
    pub fn verify_installed_pins(&self) -> bool { verify_all_files_on_disk(&self.root_dir) }

    pub fn pause_download(&self) -> OfflineVoiceStatusDto {
        if let Ok(mut g) = self.progress.lock() && let Some(tx) = g.stop_tx.take() { let _ = tx.send(VoiceDownloadStop::Pause); }
        self.status()
    }

    pub fn cancel_download(&self) -> OfflineVoiceStatusDto {
        let had_active = self.progress.lock().ok().and_then(|mut g| g.stop_tx.take())
            .is_some_and(|tx| { let _ = tx.send(VoiceDownloadStop::Cancel); true });
        if !had_active {
            delete_partial_files(&self.root_dir);
            let (disk_state, disk_bytes) = scan_disk_state(&self.root_dir);
            self.finish_stopped(disk_state, disk_bytes);
        }
        self.status()
    }

    pub fn remove_voice(&self) -> OfflineVoiceStatusDto {
        if let Ok(mut g) = self.progress.lock() && let Some(tx) = g.stop_tx.take() { let _ = tx.send(VoiceDownloadStop::Cancel); }
        if let Ok(mut eng) = self.engine.lock() { *eng = None; }
        let _ = fs::remove_dir_all(&self.root_dir);
        self.finish_stopped(OfflineVoiceState::NotDownloaded, 0);
        self.status()
    }

    pub async fn download<F: FnMut(&OfflineVoiceStatusDto)>(
        self: &Arc<Self>, base_override: Option<&str>, mut on_progress: F,
    ) -> Result<OfflineVoiceStatusDto, String> {
        let (stop_tx, mut stop_rx) = oneshot::channel::<VoiceDownloadStop>();
        {
            let mut g = self.progress.lock().unwrap();
            if g.state == OfflineVoiceState::Downloading { return Err("Supertonic 3 is already downloading.".to_string()); }
            g.state = OfflineVoiceState::Downloading;
            g.error = None;
            g.stop_tx = Some(stop_tx);
        }
        on_progress(&self.status());

        let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).timeout(Duration::from_secs(600))
            .build().map_err(|e| self.mark_failed(format!("Could not start download: {e}")))?;
        let (mut completed_bytes, mut last_emit) = (0u64, Instant::now());

        for pin in &SUPERTONIC_PINS {
            let dest = self.root_dir.join(pin.rel_path);
            if file_matches_pin(&dest, pin) {
                completed_bytes += pin.bytes;
                self.update_progress(completed_bytes, Some(pin.rel_path));
                on_progress(&self.status());
                continue;
            }
            if let Some(parent) = dest.parent() && let Err(e) = cloak_core::storage::make_owner_only_dir(parent) {
                return Err(self.mark_failed(format!("Could not create voice folder: {e}")));
            }
            let part = part_path_for(&dest);
            let mut existing_len = fs::metadata(&part).map(|m| if m.is_file() { m.len() } else { 0 }).unwrap_or(0);
            if existing_len >= pin.bytes { let _ = fs::remove_file(&part); existing_len = 0; }
            self.update_progress(completed_bytes + existing_len, Some(pin.rel_path));
            on_progress(&self.status());

            let mut req = client.get(pin.download_url(base_override));
            if existing_len > 0 { req = req.header("Range", format!("bytes={existing_len}-")); }
            let mut resp = req.send().await.map_err(|e| self.mark_failed(format!("Failed to download {}: {e}", pin.rel_path)))?;
            let status = resp.status();
            let append = if existing_len > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT { true }
                else if status.is_success() { existing_len = 0; false }
                else { return Err(self.mark_failed(format!("Download for {} failed with HTTP {}", pin.rel_path, status.as_u16()))); };
            let mut file = OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&part)
                .map_err(|e| self.mark_failed(format!("Could not open temp file for {}: {e}", pin.rel_path)))?;

            let mut file_bytes = existing_len;
            loop {
                let chunk_opt = tokio::select! {
                    biased;
                    stop = &mut stop_rx => {
                        let _ = file.flush();
                        drop(file);
                        match stop.unwrap_or(VoiceDownloadStop::Pause) {
                            VoiceDownloadStop::Pause => self.finish_stopped(OfflineVoiceState::Paused, completed_bytes + file_bytes),
                            VoiceDownloadStop::Cancel => {
                                delete_partial_files(&self.root_dir);
                                let (st, b) = scan_disk_state(&self.root_dir);
                                self.finish_stopped(st, b);
                            }
                        }
                        let snap = self.status();
                        on_progress(&snap);
                        return Ok(snap);
                    }
                    chunk = resp.chunk() => chunk.map_err(|e| { let _ = file.flush(); self.mark_failed(format!("Network error downloading {}: {e}", pin.rel_path)) })?,
                };
                let Some(chunk) = chunk_opt else { break; };
                file.write_all(&chunk).map_err(|e| self.mark_failed(format!("Disk write failed for {}: {e}", pin.rel_path)))?;
                file_bytes += chunk.len() as u64;
                if file_bytes > pin.bytes {
                    drop(file);
                    let _ = fs::remove_file(&part);
                    return Err(self.mark_failed(format!("{} exceeded expected size ({} bytes).", pin.rel_path, pin.bytes)));
                }
                if last_emit.elapsed() >= Duration::from_millis(150) {
                    self.update_progress(completed_bytes + file_bytes, Some(pin.rel_path));
                    on_progress(&self.status());
                    last_emit = Instant::now();
                }
            }
            file.sync_all().map_err(|e| self.mark_failed(format!("Could not flush {}: {e}", pin.rel_path)))?;
            drop(file);

            if file_bytes != pin.bytes {
                let _ = fs::remove_file(&part);
                return Err(self.mark_failed(format!("{} size mismatch: expected {} bytes, got {file_bytes}", pin.rel_path, pin.bytes)));
            }
            let actual_sha = sha256_file_streaming(&part).map_err(|e| {
                let _ = fs::remove_file(&part);
                self.mark_failed(format!("Could not hash {}: {e}", pin.rel_path))
            })?;
            if actual_sha != pin.sha256 {
                let _ = fs::remove_file(&part);
                return Err(self.mark_failed(format!("{} SHA-256 verification failed (expected {}, got {actual_sha})", pin.rel_path, pin.sha256)));
            }
            let _ = cloak_core::storage::set_owner_only_file_permissions(&part);
            if dest.exists() { let _ = fs::remove_file(&dest); }
            fs::rename(&part, &dest).map_err(|e| self.mark_failed(format!("Could not finalize {}: {e}", pin.rel_path)))?;
            completed_bytes += pin.bytes;
            self.update_progress(completed_bytes, Some(pin.rel_path));
            on_progress(&self.status());
        }
        self.finish_stopped(OfflineVoiceState::Installed, SUPERTONIC_TOTAL_BYTES);
        let snap = self.status();
        on_progress(&snap);
        Ok(snap)
    }

    pub fn synthesize_wav(&self, text: &str, speed: f32) -> Result<Vec<u8>, String> {
        if text.trim().is_empty() { return Err("There is nothing to read aloud.".to_string()); }
        if !self.is_installed_quick() { return Err("Download Supertonic 3 in Local Voice settings to use it.".to_string()); }
        let mut eng = self.engine.lock().map_err(|_| "Offline voice engine lock failed.".to_string())?;
        if eng.is_none() {
            if !self.verify_installed_pins() {
                return Err("The downloaded voice files changed. Download Supertonic 3 again in Local Voice settings.".to_string());
            }
            *eng = Some(LoadedSupertonicEngine::load(&self.root_dir)?);
        }
        let (samples, sr) = eng.as_mut().expect("initialized").synthesize(text, "en", SUPERTONIC_DEFAULT_STEPS, speed, SUPERTONIC_SILENCE_SECONDS)?;
        if let Ok(mut used) = self.last_used.lock() { *used = Some(Instant::now()); }
        Ok(encode_pcm16_wav(&samples, sr))
    }

    fn update_progress(&self, downloaded_bytes: u64, current_file: Option<&str>) {
        if let Ok(mut g) = self.progress.lock() {
            g.downloaded_bytes = downloaded_bytes.min(SUPERTONIC_TOTAL_BYTES);
            g.current_file = current_file.map(ToString::to_string);
        }
    }
    fn finish_stopped(&self, next_state: OfflineVoiceState, downloaded_bytes: u64) {
        if let Ok(mut g) = self.progress.lock() {
            g.state = next_state; g.downloaded_bytes = downloaded_bytes.min(SUPERTONIC_TOTAL_BYTES);
            g.current_file = None; g.error = None; g.stop_tx = None;
        }
    }
    fn mark_failed(&self, message: String) -> String {
        if let Ok(mut g) = self.progress.lock() {
            g.state = OfflineVoiceState::Failed; g.current_file = None; g.error = Some(message.clone()); g.stop_tx = None;
        }
        message
    }
}

// ---------------------------------------------------------------------------
// Loaded ONNX Runtime 4-Stage Pipeline
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)] struct TtsConfigJson { ae: AeConfigJson, ttl: TtlConfigJson }
#[derive(Debug, Deserialize)] struct AeConfigJson { sample_rate: usize, base_chunk_size: usize }
#[derive(Debug, Deserialize)] struct TtlConfigJson { chunk_compress_factor: usize, latent_dim: usize }
#[derive(Debug, Deserialize)] struct VoiceStyleJson { style_ttl: VoiceStyleComponentJson, style_dp: VoiceStyleComponentJson }
#[derive(Debug, Deserialize)] struct VoiceStyleComponentJson { data: Vec<Vec<Vec<f32>>>, dims: Vec<usize> }

struct VoiceStyle { ttl_values: Vec<f32>, ttl_dims: Vec<usize>, dp_values: Vec<f32>, dp_dims: Vec<usize> }

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, name: &str) -> Result<T, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed reading {name}: {e}"))?;
    serde_json::from_slice(&raw).map_err(|e| format!("Invalid {name}: {e}"))
}

fn flatten_3d(data: &[Vec<Vec<f32>>]) -> Vec<f32> {
    data.iter().flat_map(|p| p.iter().flat_map(|r| r.iter().copied())).collect()
}

impl VoiceStyle {
    fn load(path: &Path) -> Result<Self, String> {
        let p: VoiceStyleJson = read_json(path, "voice style")?;
        let (ttl_values, dp_values) = (flatten_3d(&p.style_ttl.data), flatten_3d(&p.style_dp.data));
        if ttl_values.len() != p.style_ttl.dims.iter().product::<usize>() || dp_values.len() != p.style_dp.dims.iter().product::<usize>() {
            return Err("Voice style tensor dimensions do not match data length.".to_string());
        }
        Ok(Self { ttl_values, ttl_dims: p.style_ttl.dims, dp_values, dp_dims: p.style_dp.dims })
    }
}

fn tensor_err(label: &str, e: impl std::fmt::Display) -> String { format!("{label} tensor error: {e}") }

struct LoadedSupertonicEngine {
    _env: ort::environment::Environment,
    sample_rate: usize, base_chunk_size: usize, chunk_compress_factor: usize, latent_dim: usize,
    indexer: Vec<i64>, style: VoiceStyle,
    duration_predictor: Session, text_encoder: Session, vector_estimator: Session, vocoder: Session,
}

impl LoadedSupertonicEngine {
    fn load(root_dir: &Path) -> Result<Self, String> {
        let tts: TtsConfigJson = read_json(&root_dir.join("onnx/tts.json"), "tts.json")?;
        let indexer: Vec<i64> = read_json(&root_dir.join("onnx/unicode_indexer.json"), "unicode_indexer.json")?;
        let style = VoiceStyle::load(&root_dir.join("voice_styles/F1.json"))?;
        let env = ort::init().with_name("cloak-supertonic3").with_telemetry(false).build()
            .map_err(|e| format!("ONNX Runtime environment init failed: {e}"))?;
        let load = |rel: &str| -> Result<Session, String> {
            Session::builder(&env).map_err(|e| format!("ONNX Runtime init failed ({rel}): {e}"))?
                .with_intra_threads(4).map_err(|e| format!("ONNX thread config failed ({rel}): {e}"))?
                .commit_from_file(root_dir.join(rel)).map_err(|e| format!("Failed loading ONNX model {rel}: {e}"))
        };
        Ok(Self {
            sample_rate: tts.ae.sample_rate, base_chunk_size: tts.ae.base_chunk_size,
            chunk_compress_factor: tts.ttl.chunk_compress_factor, latent_dim: tts.ttl.latent_dim,
            indexer, style,
            duration_predictor: load("onnx/duration_predictor.onnx")?, text_encoder: load("onnx/text_encoder.onnx")?,
            vector_estimator: load("onnx/vector_estimator.onnx")?, vocoder: load("onnx/vocoder.onnx")?, _env: env,
        })
    }

    fn synthesize(&mut self, text: &str, lang: &str, total_steps: usize, speed: f32, silence_seconds: f32) -> Result<(Vec<f32>, u32), String> {
        let chunks = chunk_text(text, SUPERTONIC_MAX_CHUNK_LATIN);
        if chunks.is_empty() { return Err("There is nothing to read aloud.".to_string()); }
        let silence_samples = (silence_seconds.max(0.0) * self.sample_rate as f32) as usize;
        let mut all = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            let samples = self.infer_chunk(chunk, lang, total_steps, speed)?;
            if idx > 0 && silence_samples > 0 { all.resize(all.len() + silence_samples, 0.0); }
            all.extend_from_slice(&samples);
        }
        if all.is_empty() { return Err("Supertonic 3 produced empty audio.".to_string()); }
        Ok((all, self.sample_rate as u32))
    }

    fn infer_chunk(&mut self, chunk: &str, lang: &str, total_steps: usize, speed: f32) -> Result<Vec<f32>, String> {
        let cleaned = preprocess_text(chunk, lang);
        if cleaned.is_empty() { return Ok(Vec::new()); }
        let ids = encode_unicode_ids(&cleaned, &self.indexer);
        let text_len = ids.len();
        if text_len == 0 { return Ok(Vec::new()); }
        let text_mask_vec = vec![1.0_f32; text_len];

        // Stage 1: duration_predictor
        let dp_out = self.duration_predictor.run(ort::inputs![
            "text_ids" => Tensor::from_array(([1usize, text_len], ids.clone())).map_err(|e| tensor_err("text_ids", e))?,
            "text_mask" => Tensor::from_array(([1usize, 1, text_len], text_mask_vec.clone())).map_err(|e| tensor_err("text_mask", e))?,
            "style_dp" => Tensor::from_array((self.style.dp_dims.clone(), self.style.dp_values.clone())).map_err(|e| tensor_err("style_dp", e))?,
        ]).map_err(|e| format!("duration_predictor inference failed: {e}"))?;
        let duration = (dp_out[0].try_extract_tensor::<f32>().map_err(|e| format!("duration_predictor output extract failed: {e}"))?.1.first().copied().unwrap_or(0.5) / speed.max(0.05)).max(0.05);
        drop(dp_out);

        // Stage 2: text_encoder
        let te_out = self.text_encoder.run(ort::inputs![
            "text_ids" => Tensor::from_array(([1usize, text_len], ids)).map_err(|e| tensor_err("text_encoder text_ids", e))?,
            "text_mask" => Tensor::from_array(([1usize, 1, text_len], text_mask_vec.clone())).map_err(|e| tensor_err("text_encoder text_mask", e))?,
            "style_ttl" => Tensor::from_array((self.style.ttl_dims.clone(), self.style.ttl_values.clone())).map_err(|e| tensor_err("style_ttl", e))?,
        ]).map_err(|e| format!("text_encoder inference failed: {e}"))?;
        let (te_shape, te_slice) = te_out[0].try_extract_tensor::<f32>().map_err(|e| format!("text_encoder output extract failed: {e}"))?;
        let (text_emb_shape, text_emb_data): (Vec<usize>, Vec<f32>) = (te_shape.iter().map(|&d| d as usize).collect(), te_slice.to_vec());
        drop(te_out);

        // Stage 3: vector_estimator loop
        let mut rng = rand::thread_rng();
        let (mut latent_data, latent_mask_data, channels, latent_len) = sample_noisy_latent(
            duration, self.sample_rate, self.base_chunk_size, self.chunk_compress_factor, self.latent_dim, || rng.r#gen::<f32>(),
        );
        if latent_len == 0 { return Ok(Vec::new()); }
        for step in 0..total_steps {
            let ve_out = self.vector_estimator.run(ort::inputs![
                "noisy_latent" => Tensor::from_array(([1usize, channels, latent_len], latent_data)).map_err(|e| tensor_err("noisy_latent", e))?,
                "text_emb" => Tensor::from_array((text_emb_shape.clone(), text_emb_data.clone())).map_err(|e| tensor_err("text_emb", e))?,
                "style_ttl" => Tensor::from_array((self.style.ttl_dims.clone(), self.style.ttl_values.clone())).map_err(|e| tensor_err("vector_estimator style_ttl", e))?,
                "latent_mask" => Tensor::from_array(([1usize, 1, latent_len], latent_mask_data.clone())).map_err(|e| tensor_err("latent_mask", e))?,
                "text_mask" => Tensor::from_array(([1usize, 1, text_len], text_mask_vec.clone())).map_err(|e| tensor_err("vector_estimator text_mask", e))?,
                "current_step" => Tensor::from_array(([1usize], vec![step as f32])).map_err(|e| tensor_err("current_step", e))?,
                "total_step" => Tensor::from_array(([1usize], vec![total_steps as f32])).map_err(|e| tensor_err("total_step", e))?,
            ]).map_err(|e| format!("vector_estimator step {step} failed: {e}"))?;
            latent_data = ve_out[0].try_extract_tensor::<f32>().map_err(|e| format!("vector_estimator output extract failed: {e}"))?.1.to_vec();
        }

        // Stage 4: vocoder
        let voc_out = self.vocoder.run(ort::inputs![
            "latent" => Tensor::from_array(([1usize, channels, latent_len], latent_data)).map_err(|e| tensor_err("vocoder latent", e))?,
        ]).map_err(|e| format!("vocoder inference failed: {e}"))?;
        let (_, wav_slice) = voc_out[0].try_extract_tensor::<f32>().map_err(|e| format!("vocoder output extract failed: {e}"))?;
        let trim_len = ((self.sample_rate as f32 * duration) as usize).min(wav_slice.len());
        Ok(if trim_len > 0 { wav_slice[..trim_len].to_vec() } else { wav_slice.to_vec() })
    }
}

// ---------------------------------------------------------------------------
// Pure Text Preprocessing, Chunking, Latent Sampling & WAV Encoding
// ---------------------------------------------------------------------------

pub fn preprocess_text(raw: &str, lang: &str) -> String {
    let mut text: String = raw.nfkd().filter(|&ch| !is_emoji_codepoint(ch as u32)).collect();
    for (old, new) in [
        ("\u{2013}", "-"), ("\u{2011}", "-"), ("\u{2014}", "-"), ("_", " "), ("\u{201C}", "\""),
        ("\u{201D}", "\""), ("\u{2018}", "'"), ("\u{2019}", "'"), ("\u{00B4}", "'"), ("`", "'"),
        ("[", " "), ("]", " "), ("|", " "), ("/", " "), ("#", " "), ("\u{2192}", " "), ("\u{2190}", " "),
        ("\u{2665}", ""), ("\u{2606}", ""), ("\u{2661}", ""), ("\u{00A9}", ""), ("\\", ""),
        ("@", " at "), ("e.g.,", "for example, "), ("i.e.,", "that is, "),
    ] { text = text.replace(old, new); }
    for spaced in [" ,", " .", " !", " ?", " ;", " :", " '"] { text = text.replace(spaced, &spaced[1..]); }
    for (dup, single) in [("\"\"", "\""), ("''", "'"), ("``", "`")] { while text.contains(dup) { text = text.replace(dup, single); } }
    let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() { return String::new(); }
    let mut final_text = trimmed;
    let ends_punc = final_text.chars().last().is_some_and(|c| matches!(
        c, '.' | '!' | '?' | ';' | ':' | ',' | '\'' | '"' | '\u{201C}' | '\u{201D}' | '\u{2018}' | '\u{2019}'
            | ')' | ']' | '}' | '…' | '。' | '」' | '』' | '】' | '〉' | '》' | '›' | '»'
    ));
    if !ends_punc { final_text.push('.'); }
    format!("<{lang}>{final_text}</{lang}>")
}

fn is_emoji_codepoint(v: u32) -> bool {
    matches!(v, 0x1F600..=0x1F64F | 0x1F300..=0x1F5FF | 0x1F680..=0x1F6FF | 0x1F700..=0x1F7FF
        | 0x1F800..=0x1FAFF | 0x2600..=0x26FF | 0x2700..=0x27BF | 0x1F1E6..=0x1F1FF)
}

fn encode_unicode_ids(text: &str, indexer: &[i64]) -> Vec<i64> {
    text.chars().map(|ch| indexer.get(ch as usize).copied().unwrap_or(-1)).collect()
}

pub fn chunk_text(raw: &str, max_len: usize) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return Vec::new(); }
    let mut chunks = Vec::new();
    for para in split_paragraphs(trimmed) {
        let p = para.trim();
        if p.is_empty() { continue; }
        if p.chars().count() <= max_len { chunks.push(p.to_string()); } else { pack_sentences(p, max_len, &mut chunks); }
    }
    chunks
}

fn split_paragraphs(text: &str) -> Vec<String> {
    let (mut out, mut cur) = (Vec::new(), Vec::new());
    for line in text.lines() {
        if line.trim().is_empty() { if !cur.is_empty() { out.push(cur.join("\n")); cur.clear(); } }
        else { cur.push(line); }
    }
    if !cur.is_empty() { out.push(cur.join("\n")); }
    out
}

fn split_sentences(text: &str) -> Vec<String> {
    const ABBRS: [&str; 21] = [
        "Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Sr.", "Jr.", "St.", "Ave.", "Rd.", "Blvd.",
        "Dept.", "Inc.", "Ltd.", "Co.", "Corp.", "etc.", "vs.", "i.e.", "e.g.", "Ph.D.",
    ];
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let (mut sentences, mut last_start, mut i) = (Vec::new(), 0usize, 0usize);
    while i < chars.len() {
        let (idx, ch) = chars[i];
        if matches!(ch, '.' | '!' | '?') && i + 1 < chars.len() && chars[i + 1].1.is_whitespace() {
            let candidate = text[last_start..idx + ch.len_utf8()].trim();
            if !ABBRS.iter().any(|a| candidate.ends_with(a)) {
                let mut next_i = i + 1;
                while next_i < chars.len() && chars[next_i].1.is_whitespace() { next_i += 1; }
                let split_at = if next_i < chars.len() { chars[next_i].0 } else { text.len() };
                sentences.push(text[last_start..split_at].trim().to_string());
                (last_start, i) = (split_at, next_i);
                continue;
            }
        }
        i += 1;
    }
    if last_start < text.len() { let rem = text[last_start..].trim(); if !rem.is_empty() { sentences.push(rem.to_string()); } }
    if sentences.is_empty() { vec![text.to_string()] } else { sentences }
}

fn flush_chunk(buf: &mut String, out: &mut Vec<String>) {
    let t = buf.trim();
    if !t.is_empty() { out.push(t.to_string()); }
    buf.clear();
}

fn pack_with<'a>(items: impl IntoIterator<Item = &'a str>, sep: &str, max_len: usize, out: &mut Vec<String>, mut overflow: impl FnMut(&str, &mut Vec<String>)) {
    let mut cur = String::new();
    for raw in items {
        let s = raw.trim();
        if s.is_empty() { continue; }
        if s.chars().count() > max_len { flush_chunk(&mut cur, out); overflow(s, out); continue; }
        if !cur.is_empty() && cur.chars().count() + s.chars().count() + sep.len() > max_len { flush_chunk(&mut cur, out); }
        if !cur.is_empty() { cur.push_str(sep); }
        cur.push_str(s);
    }
    flush_chunk(&mut cur, out);
}

fn pack_sentences(paragraph: &str, max_len: usize, out: &mut Vec<String>) {
    let sents = split_sentences(paragraph);
    pack_with(sents.iter().map(String::as_str), " ", max_len, out, |s, o| pack_commas(s, max_len, o));
}
fn pack_commas(sentence: &str, max_len: usize, out: &mut Vec<String>) {
    pack_with(sentence.split(','), ", ", max_len, out, |p, o| pack_words(p, max_len, o));
}
fn pack_words(phrase: &str, max_len: usize, out: &mut Vec<String>) {
    pack_with(phrase.split_whitespace(), " ", max_len, out, |w, o| o.push(w.to_string()));
}

pub fn sample_noisy_latent<R: FnMut() -> f32>(
    duration: f32, sample_rate: usize, base_chunk_size: usize, chunk_compress: usize, latent_dim: usize, mut rng: R,
) -> (Vec<f32>, Vec<f32>, usize, usize) {
    let wav_len = (duration.max(0.0) * sample_rate as f32) as usize;
    let chunk_size = base_chunk_size * chunk_compress;
    let latent_len = if wav_len == 0 || chunk_size == 0 { 0 } else { wav_len.div_ceil(chunk_size) };
    let channels = latent_dim * chunk_compress;
    let mut noisy = vec![0.0_f32; channels * latent_len];
    for val in &mut noisy {
        let (u1, u2) = (rng().max(1e-4), rng());
        *val = (-2.0_f32 * u1.ln()).sqrt() * (2.0_f32 * std::f32::consts::PI * u2).cos();
    }
    (noisy, vec![1.0_f32; latent_len], channels, latent_len)
}

pub fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples { out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()); }
    out
}

// Disk Inspection & Streaming SHA-256 Pin Verification
fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}
fn all_files_match_size(root: &Path) -> bool {
    SUPERTONIC_PINS.iter().all(|p| fs::metadata(root.join(p.rel_path)).is_ok_and(|m| m.is_file() && m.len() == p.bytes))
}
fn file_matches_pin(path: &Path, pin: &SupertonicFilePin) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == pin.bytes)
        && sha256_file_streaming(path).is_ok_and(|h| h == pin.sha256)
}
fn verify_all_files_on_disk(root: &Path) -> bool { SUPERTONIC_PINS.iter().all(|p| file_matches_pin(&root.join(p.rel_path), p)) }

fn scan_disk_state(root: &Path) -> (OfflineVoiceState, u64) {
    let (mut downloaded, mut all_present, mut has_any) = (0u64, true, false);
    for pin in &SUPERTONIC_PINS {
        let dest = root.join(pin.rel_path);
        if fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() == pin.bytes) {
            downloaded += pin.bytes; has_any = true; continue;
        }
        all_present = false;
        if let Ok(m) = fs::metadata(part_path_for(&dest)) && m.is_file() {
            downloaded += m.len().min(pin.bytes);
            if m.len() > 0 { has_any = true; }
        }
    }
    if all_present { (OfflineVoiceState::Installed, SUPERTONIC_TOTAL_BYTES) }
    else if has_any { (OfflineVoiceState::Paused, downloaded) }
    else { (OfflineVoiceState::NotDownloaded, 0) }
}

fn delete_partial_files(root: &Path) { for p in &SUPERTONIC_PINS { let _ = fs::remove_file(part_path_for(&root.join(p.rel_path))); } }

fn sha256_file_streaming(path: &Path) -> std::io::Result<String> {
    let (mut file, mut hasher, mut buf) = (fs::File::open(path)?, Sha256::new(), [0u8; 64 * 1024]);
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_pins_sum_to_exact_total_and_have_valid_sha256_hex() {
        assert_eq!(SUPERTONIC_PINS.iter().map(|p| p.bytes).sum::<u64>(), SUPERTONIC_TOTAL_BYTES);
        for p in &SUPERTONIC_PINS { assert_eq!(p.sha256.len(), 64); assert!(p.sha256.bytes().all(|b| b.is_ascii_hexdigit())); }
    }

    #[test]
    fn preprocess_text_strips_emoji_normalizes_punctuation_and_wraps_lang() {
        assert_eq!(preprocess_text("Hello 👋 — e.g., test@example.com  ", "en"), "<en>Hello - for example, test at example.com.</en>");
        assert_eq!(preprocess_text("Already ends!", "en"), "<en>Already ends!</en>");
        assert_eq!(preprocess_text("   ", "en"), "");
    }

    #[test]
    fn chunker_respects_abbreviations_and_length_cap() {
        let chunks = chunk_text("Dr. Smith went to St. Louis. It was a very nice day with clear blue skies, warm sunshine, and calm winds across the river.", 70);
        assert!(chunks.len() >= 2 && chunks[0].starts_with("Dr. Smith went to St. Louis."));
        for c in &chunks { assert!(c.chars().count() <= 70, "chunk too long: {c}"); }
    }

    #[test]
    fn latent_sampler_and_wav_encoder_produce_valid_shapes_and_riff_header() {
        let mut seed = 0.25_f32;
        let (latent, mask, channels, len) = sample_noisy_latent(1.0, 44_100, 512, 6, 24, || { seed = (seed + 0.13) % 0.99; seed });
        assert_eq!((channels, len, latent.len(), mask.len()), (144, 15, 144 * 15, 15));
        assert!(latent.iter().all(|v| v.is_finite()));
        let wav = encode_pcm16_wav(&[0.0, 0.5, -0.5, 1.0], 44_100);
        assert_eq!((&wav[0..4], &wav[8..12], &wav[12..16], &wav[36..40], wav.len()), (&b"RIFF"[..], &b"WAVE"[..], &b"fmt "[..], &b"data"[..], 52));
    }

    #[test]
    fn tampered_voice_files_fail_closed_before_loading_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("supertonic-3");
        let mgr = SupertonicVoiceManager::new(&root);
        assert_eq!(mgr.status().state, OfflineVoiceState::NotDownloaded);
        for p in &SUPERTONIC_PINS {
            let path = root.join(p.rel_path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::File::create(&path).unwrap().set_len(p.bytes).unwrap();
        }
        assert!(mgr.is_installed_quick() && !mgr.verify_installed_pins());
        let err = mgr.synthesize_wav("Hello world", 1.5).unwrap_err();
        assert!(err.contains("changed"), "expected tamper refusal message, got: {err}");
    }

    #[tokio::test]
    #[ignore = "downloads 398.7 MB Supertonic 3 ONNX bundle from Hugging Face"]
    async fn live_supertonic3_download_verify_and_synthesize() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(SupertonicVoiceManager::new(dir.path().join("supertonic-3")));
        let snap = mgr.download(None, |_| {}).await.expect("download supertonic-3");
        assert_eq!((snap.state, snap.downloaded_bytes), (OfflineVoiceState::Installed, SUPERTONIC_TOTAL_BYTES));
        assert!(mgr.verify_installed_pins());
        let wav = mgr.synthesize_wav("Cloak offline voice check passed.", SUPERTONIC_READ_ALOUD_SPEED).expect("synthesize WAV");
        assert_eq!((&wav[0..4], &wav[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
        assert!(wav.len() > 20_000);
        let max_abs = wav[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap_or(0);
        assert!(max_abs > 1000, "synthesized WAV was silent (peak={max_abs})");
    }
}
