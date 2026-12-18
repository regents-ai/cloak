//! Offline neural read-aloud voice (`Supertone/supertonic-3`, ONNX Runtime):
//! zero silent downloads, fail-closed SHA-256 pinning of all 7 files, and offline 44.1 kHz PCM WAV synthesis.

use std::{fs, path::{Path, PathBuf}, sync::{Arc, Mutex, MutexGuard, PoisonError}, time::{Duration, Instant}};
use cloak_core::{ModelFileSpec, sha256_file_hex};
use ort::{session::Session, value::Tensor};
use rand::RngExt;
use serde::Deserialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;
use unicode_normalization::UnicodeNormalization;
use crate::{AppError, CloakRuntime};

pub const SUPERTONIC_REPO: &str = "Supertone/supertonic-3";
pub const SUPERTONIC_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";
pub const SUPERTONIC_VOICE_NAME: &str = "F1";
pub const SUPERTONIC_DEFAULT_STEPS: usize = 8;
pub const SUPERTONIC_READ_ALOUD_SPEED: f32 = 1.5;
pub const SUPERTONIC_SILENCE_SECONDS: f32 = 0.05;
pub const SUPERTONIC_MAX_CHUNK_LATIN: usize = 70;
pub const EVENT_VOICE_DOWNLOAD_PROGRESS: &str = "cloak://voice-download-progress";

#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct SupertonicFilePin { pub rel_path: &'static str, pub bytes: u64, pub sha256: &'static str }
const fn pin(rel_path: &'static str, bytes: u64, sha256: &'static str) -> SupertonicFilePin { SupertonicFilePin { rel_path, bytes, sha256 } }
pub const SUPERTONIC_PINS: [SupertonicFilePin; 7] = [
    pin("onnx/duration_predictor.onnx", 3_700_147, "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"),
    pin("onnx/text_encoder.onnx", 36_416_150, "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"),
    pin("onnx/vector_estimator.onnx", 256_534_781, "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c"),
    pin("onnx/vocoder.onnx", 101_424_195, "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba"),
    pin("onnx/tts.json", 8_253, "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09"),
    pin("onnx/unicode_indexer.json", 277_676, "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f"),
    pin("voice_styles/F1.json", 292_046, "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2"),
];
pub const SUPERTONIC_TOTAL_BYTES: u64 = 398_653_248;

camel_enum!(pub enum OfflineVoiceState { NotDownloaded, Downloading, Paused, Installed, Failed });
camel_struct!(pub struct OfflineVoiceStatusDto {
    pub state: OfflineVoiceState, pub downloaded_bytes: u64, pub total_bytes: u64, pub current_file: Option<String>,
    pub error: Option<String>, pub model_id: String, pub revision: String, pub voice_name: String, pub loaded: bool,
});
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum VoiceDownloadStop { Pause, Cancel }
struct DownloadProgressState { state: OfflineVoiceState, downloaded_bytes: u64, current_file: Option<String>, error: Option<String>, stop_tx: Option<oneshot::Sender<VoiceDownloadStop>> }
pub struct SupertonicVoiceManager { root_dir: PathBuf, progress: Mutex<DownloadProgressState>, engine: Mutex<Option<LoadedSupertonicEngine>>, last_used: Mutex<Option<Instant>>, download_gate: tokio::sync::Mutex<()> }
fn file_matches_size(root: &Path, p: &SupertonicFilePin) -> bool { fs::metadata(root.join(p.rel_path)).is_ok_and(|m| m.is_file() && m.len() == p.bytes) }

impl SupertonicVoiceManager {
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        let root_dir = root_dir.into();
        let (state, downloaded_bytes) = scan_disk_state(&root_dir);
        Self { root_dir, engine: Mutex::new(None), last_used: Mutex::new(None), download_gate: tokio::sync::Mutex::new(()), progress: Mutex::new(DownloadProgressState { state, downloaded_bytes, current_file: None, error: None, stop_tx: None }) }
    }
    fn lock_progress(&self) -> MutexGuard<'_, DownloadProgressState> { self.progress.lock().unwrap_or_else(PoisonError::into_inner) }
    fn send_stop(&self, stop: VoiceDownloadStop) -> bool { self.lock_progress().stop_tx.take().is_some_and(|tx| { let _ = tx.send(stop); true }) }

    pub fn unload_if_idle(&self, max_idle: Duration) -> bool {
        if self.last_used.lock().ok().and_then(|g| *g).is_none_or(|t| t.elapsed() < max_idle) { return false; }
        if let Ok(mut eng) = self.engine.lock() && eng.is_some() { *eng = None; if let Ok(mut u) = self.last_used.lock() { *u = None; } return true; }
        false
    }
    pub fn status(&self) -> OfflineVoiceStatusDto {
        let loaded = self.engine.lock().map(|g| g.is_some()).unwrap_or(false);
        let mut g = self.lock_progress();
        if g.state != OfflineVoiceState::Downloading {
            let (st, bytes) = scan_disk_state(&self.root_dir);
            if g.state != OfflineVoiceState::Failed || st == OfflineVoiceState::Installed {
                (g.state, g.downloaded_bytes) = (st, bytes);
                if st == OfflineVoiceState::Installed { g.error = None; }
            }
        }
        OfflineVoiceStatusDto {
            state: g.state, downloaded_bytes: g.downloaded_bytes, total_bytes: SUPERTONIC_TOTAL_BYTES,
            current_file: g.current_file.clone(), error: g.error.clone(),
            model_id: "supertonic-3".into(), revision: SUPERTONIC_REVISION.into(), voice_name: SUPERTONIC_VOICE_NAME.into(), loaded,
        }
    }
    pub fn is_downloading(&self) -> bool { self.lock_progress().state == OfflineVoiceState::Downloading }
    pub fn is_installed_quick(&self) -> bool { SUPERTONIC_PINS.iter().all(|p| file_matches_size(&self.root_dir, p)) }
    pub fn verify_installed_pins(&self) -> bool {
        SUPERTONIC_PINS.iter().all(|p| file_matches_size(&self.root_dir, p) && sha256_file_hex(&self.root_dir.join(p.rel_path)).is_ok_and(|h| h == p.sha256))
    }
    pub async fn pause_download_async(&self) -> OfflineVoiceStatusDto {
        self.send_stop(VoiceDownloadStop::Pause);
        let _dl = self.download_gate.lock().await;
        self.status()
    }
    pub async fn cancel_download_async(&self) -> OfflineVoiceStatusDto {
        let signalled = self.send_stop(VoiceDownloadStop::Cancel);
        let _dl = self.download_gate.lock().await;
        if !signalled { delete_partial_files(&self.root_dir); let (st, b) = scan_disk_state(&self.root_dir); self.finish_stopped(st, b); }
        self.status()
    }
    pub async fn remove_voice_async(&self) -> OfflineVoiceStatusDto {
        self.send_stop(VoiceDownloadStop::Cancel);
        let _dl = self.download_gate.lock().await;
        if let Ok(mut eng) = self.engine.lock() { *eng = None; }
        if let Ok(mut u) = self.last_used.lock() { *u = None; }
        let _ = fs::remove_dir_all(&self.root_dir);
        self.finish_stopped(OfflineVoiceState::NotDownloaded, 0);
        self.status()
    }
    pub async fn download<F: FnMut(&OfflineVoiceStatusDto)>(self: &Arc<Self>, mut on_progress: F) -> Result<OfflineVoiceStatusDto, String> {
        let Ok(_dl) = self.download_gate.try_lock() else { return Err("Supertonic 3 is already downloading.".into()); };
        let (stop_tx, mut stop_rx) = oneshot::channel::<VoiceDownloadStop>();
        {
            let mut g = self.lock_progress();
            if g.state == OfflineVoiceState::Downloading { return Err("Supertonic 3 is already downloading.".into()); }
            (g.state, g.error, g.stop_tx) = (OfflineVoiceState::Downloading, None, Some(stop_tx));
        }
        on_progress(&self.status());
        let models_dir = self.root_dir.parent().unwrap_or_else(|| Path::new("."));
        let id = self.root_dir.file_name().and_then(|s| s.to_str()).unwrap_or("supertonic-3");
        let files: Vec<ModelFileSpec> = SUPERTONIC_PINS.iter().map(|p| ModelFileSpec {
            path: p.rel_path.into(), remote_path: p.rel_path.into(), source_repo: SUPERTONIC_REPO.into(),
            source_revision: SUPERTONIC_REVISION.into(), size: p.bytes, sha256: p.sha256.into(),
        }).collect();
        let (mut last_emit, cancel, reuse_roots) = (Instant::now(), Arc::new(std::sync::atomic::AtomicBool::new(false)), cloak_core::local_weight_search_roots(models_dir));
        let outcome = {
            let dl = cloak_core::download_files_with_cancel(models_dir, id, &files, cloak_core::DEFAULT_HUGGINGFACE_BASE_URL, &reuse_roots, cloak_core::PARALLEL_DOWNLOAD_THRESHOLD_BYTES, Some(Arc::clone(&cancel)), |p| {
                self.update_progress(p.overall_bytes_downloaded, Some(&p.file_path));
                if last_emit.elapsed() >= Duration::from_millis(150) || p.file_bytes_downloaded >= p.file_total_bytes { on_progress(&self.status()); last_emit = Instant::now(); }
            });
            tokio::select! { biased; stop = &mut stop_rx => { cancel.store(true, std::sync::atomic::Ordering::SeqCst); Err(stop.unwrap_or(VoiceDownloadStop::Pause)) } res = dl => Ok(res) }
        };
        match outcome {
            Err(VoiceDownloadStop::Pause) => self.finish_stopped(OfflineVoiceState::Paused, scan_disk_state(&self.root_dir).1),
            Err(VoiceDownloadStop::Cancel) => { delete_partial_files(&self.root_dir); let (st, b) = scan_disk_state(&self.root_dir); self.finish_stopped(st, b); }
            Ok(Ok(())) => self.finish_stopped(OfflineVoiceState::Installed, SUPERTONIC_TOTAL_BYTES),
            Ok(Err(e)) => return Err(self.mark_failed(e.to_string())),
        }
        let snap = self.status(); on_progress(&snap); Ok(snap)
    }
    pub fn synthesize_wav(&self, text: &str, speed: f32) -> Result<Vec<u8>, String> {
        if text.trim().is_empty() { return Err("There is nothing to read aloud.".into()); }
        if !self.is_installed_quick() { return Err("Download Supertonic 3 in Local Voice settings to use it.".into()); }
        let mut eng = self.engine.lock().map_err(|_| "Offline voice engine lock failed.".to_string())?;
        if eng.is_none() {
            if !self.verify_installed_pins() { return Err("The downloaded voice files changed. Download Supertonic 3 again in Local Voice settings.".into()); }
            *eng = Some(LoadedSupertonicEngine::load(&self.root_dir)?);
        }
        let (samples, sr) = eng.as_mut().ok_or("Offline voice engine unavailable.")?.synthesize(text, "en", SUPERTONIC_DEFAULT_STEPS, speed, SUPERTONIC_SILENCE_SECONDS)?;
        if let Ok(mut used) = self.last_used.lock() { *used = Some(Instant::now()); }
        Ok(encode_pcm16_wav(&samples, sr))
    }
    fn update_progress(&self, bytes: u64, file: Option<&str>) { let mut g = self.lock_progress(); (g.downloaded_bytes, g.current_file) = (bytes.min(SUPERTONIC_TOTAL_BYTES), file.map(ToString::to_string)); }
    fn finish_stopped(&self, state: OfflineVoiceState, bytes: u64) { let mut g = self.lock_progress(); (g.state, g.downloaded_bytes, g.current_file, g.error, g.stop_tx) = (state, bytes.min(SUPERTONIC_TOTAL_BYTES), None, None, None); }
    fn mark_failed(&self, msg: String) -> String { let mut g = self.lock_progress(); (g.state, g.current_file, g.error, g.stop_tx) = (OfflineVoiceState::Failed, None, Some(msg.clone()), None); msg }
}

// Loaded ONNX Runtime 4-Stage Pipeline
#[derive(Debug, Deserialize)] struct TtsConfigJson { ae: AeConfigJson, ttl: TtlConfigJson }
#[derive(Debug, Deserialize)] struct AeConfigJson { sample_rate: usize, base_chunk_size: usize }
#[derive(Debug, Deserialize)] struct TtlConfigJson { chunk_compress_factor: usize, latent_dim: usize }
#[derive(Debug, Deserialize)] struct VoiceStyleJson { style_ttl: VoiceStyleComponentJson, style_dp: VoiceStyleComponentJson }
#[derive(Debug, Deserialize)] struct VoiceStyleComponentJson { data: Vec<Vec<Vec<f32>>>, dims: Vec<usize> }
struct VoiceStyle { ttl_values: Vec<f32>, ttl_dims: Vec<usize>, dp_values: Vec<f32>, dp_dims: Vec<usize> }

fn read_json_err<T: serde::de::DeserializeOwned>(path: &Path, name: &str) -> Result<T, String> {
    serde_json::from_slice(&fs::read(path).map_err(|e| format!("Failed reading {name}: {e}"))?).map_err(|e| format!("Invalid {name}: {e}"))
}
impl VoiceStyle {
    fn load(path: &Path) -> Result<Self, String> {
        let p: VoiceStyleJson = read_json_err(path, "voice style")?;
        let flat = |d: &[Vec<Vec<f32>>]| d.iter().flat_map(|x| x.iter().flat_map(|r| r.iter().copied())).collect::<Vec<f32>>();
        let (ttl_values, dp_values) = (flat(&p.style_ttl.data), flat(&p.style_dp.data));
        if ttl_values.len() != p.style_ttl.dims.iter().product::<usize>() || dp_values.len() != p.style_dp.dims.iter().product::<usize>() {
            return Err("Voice style tensor dimensions do not match data length.".into());
        }
        Ok(Self { ttl_values, ttl_dims: p.style_ttl.dims, dp_values, dp_dims: p.style_dp.dims })
    }
}

struct LoadedSupertonicEngine {
    sample_rate: usize, base_chunk_size: usize, chunk_compress_factor: usize, latent_dim: usize, indexer: Vec<i64>, style: VoiceStyle,
    duration_predictor: Session, text_encoder: Session, vector_estimator: Session, vocoder: Session,
}
fn shared_ort_env() -> Result<&'static ort::environment::Environment, String> {
    static ENV: std::sync::OnceLock<Result<ort::environment::Environment, String>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| ort::init().with_name("cloak-supertonic3").with_telemetry(false).build().map_err(|e| format!("ONNX Runtime environment init failed: {e}")))
        .as_ref().map_err(Clone::clone)
}
impl LoadedSupertonicEngine {
    fn load(root_dir: &Path) -> Result<Self, String> {
        let (tts, indexer): (TtsConfigJson, Vec<i64>) = (read_json_err(&root_dir.join("onnx/tts.json"), "tts.json")?, read_json_err(&root_dir.join("onnx/unicode_indexer.json"), "unicode_indexer.json")?);
        let (style, env) = (VoiceStyle::load(&root_dir.join("voice_styles/F1.json"))?, shared_ort_env()?);
        let load = |rel: &str| Session::builder(env).map_err(|e| format!("ONNX Runtime init failed ({rel}): {e}"))?
            .with_intra_threads(4).map_err(|e| format!("ONNX thread config failed ({rel}): {e}"))?
            .commit_from_file(root_dir.join(rel)).map_err(|e| format!("Failed loading ONNX model {rel}: {e}"));
        Ok(Self {
            sample_rate: tts.ae.sample_rate, base_chunk_size: tts.ae.base_chunk_size, chunk_compress_factor: tts.ttl.chunk_compress_factor,
            latent_dim: tts.ttl.latent_dim, indexer, style, duration_predictor: load("onnx/duration_predictor.onnx")?,
            text_encoder: load("onnx/text_encoder.onnx")?, vector_estimator: load("onnx/vector_estimator.onnx")?, vocoder: load("onnx/vocoder.onnx")?,
        })
    }
    fn synthesize(&mut self, text: &str, lang: &str, total_steps: usize, speed: f32, silence_seconds: f32) -> Result<(Vec<f32>, u32), String> {
        let chunks = chunk_text(text, SUPERTONIC_MAX_CHUNK_LATIN);
        if chunks.is_empty() { return Err("There is nothing to read aloud.".into()); }
        let silence = (silence_seconds.max(0.0) * self.sample_rate as f32) as usize;
        let mut all = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            let samples = self.infer_chunk(chunk, lang, total_steps, speed)?;
            if idx > 0 && silence > 0 { all.resize(all.len() + silence, 0.0); }
            all.extend_from_slice(&samples);
        }
        if all.is_empty() { return Err("Supertonic 3 produced empty audio.".into()); }
        Ok((all, self.sample_rate as u32))
    }
    fn infer_chunk(&mut self, chunk: &str, lang: &str, total_steps: usize, speed: f32) -> Result<Vec<f32>, String> {
        macro_rules! tensor { ($lbl:expr, $shape:expr, $data:expr) => { Tensor::from_array(($shape, $data)).map_err(|e| format!("{} tensor error: {e}", $lbl))? }; }
        macro_rules! extract { ($out:expr, $stage:expr) => { $out[0].try_extract_tensor::<f32>().map_err(|e| format!("{} output extract failed: {e}", $stage))? }; }
        let ids: Vec<i64> = preprocess_text(chunk, lang).chars().map(|ch| self.indexer.get(ch as usize).copied().unwrap_or(-1)).collect();
        let text_len = ids.len();
        if text_len == 0 { return Ok(Vec::new()); }
        let text_mask = vec![1.0_f32; text_len];
        let dp_out = self.duration_predictor.run(ort::inputs![
            "text_ids" => tensor!("text_ids", [1usize, text_len], ids.clone()),
            "text_mask" => tensor!("text_mask", [1usize, 1, text_len], text_mask.clone()),
            "style_dp" => tensor!("style_dp", self.style.dp_dims.clone(), self.style.dp_values.clone()),
        ]).map_err(|e| format!("duration_predictor inference failed: {e}"))?;
        let duration = (extract!(dp_out, "duration_predictor").1.first().copied().unwrap_or(0.5) / speed.max(0.05)).max(0.05);
        drop(dp_out);
        let te_out = self.text_encoder.run(ort::inputs![
            "text_ids" => tensor!("text_encoder text_ids", [1usize, text_len], ids),
            "text_mask" => tensor!("text_encoder text_mask", [1usize, 1, text_len], text_mask.clone()),
            "style_ttl" => tensor!("style_ttl", self.style.ttl_dims.clone(), self.style.ttl_values.clone()),
        ]).map_err(|e| format!("text_encoder inference failed: {e}"))?;
        let (te_shape, te_slice) = extract!(te_out, "text_encoder");
        let (emb_shape, emb_data): (Vec<usize>, Vec<f32>) = (te_shape.iter().map(|&d| d as usize).collect(), te_slice.to_vec());
        drop(te_out);
        let mut rng = rand::rng();
        let (mut latent, latent_mask, channels, latent_len) = sample_noisy_latent(duration, self.sample_rate, self.base_chunk_size, self.chunk_compress_factor, self.latent_dim, || rng.random::<f32>());
        if latent_len == 0 { return Ok(Vec::new()); }
        for step in 0..total_steps {
            let ve_out = self.vector_estimator.run(ort::inputs![
                "noisy_latent" => tensor!("noisy_latent", [1usize, channels, latent_len], latent),
                "text_emb" => tensor!("text_emb", emb_shape.clone(), emb_data.clone()),
                "style_ttl" => tensor!("vector_estimator style_ttl", self.style.ttl_dims.clone(), self.style.ttl_values.clone()),
                "latent_mask" => tensor!("latent_mask", [1usize, 1, latent_len], latent_mask.clone()),
                "text_mask" => tensor!("vector_estimator text_mask", [1usize, 1, text_len], text_mask.clone()),
                "current_step" => tensor!("current_step", [1usize], vec![step as f32]),
                "total_step" => tensor!("total_step", [1usize], vec![total_steps as f32]),
            ]).map_err(|e| format!("vector_estimator step {step} failed: {e}"))?;
            latent = extract!(ve_out, "vector_estimator").1.to_vec();
        }
        let voc_out = self.vocoder.run(ort::inputs!["latent" => tensor!("vocoder latent", [1usize, channels, latent_len], latent)]).map_err(|e| format!("vocoder inference failed: {e}"))?;
        let wav = extract!(voc_out, "vocoder").1;
        let trim = ((self.sample_rate as f32 * duration) as usize).min(wav.len());
        Ok(if trim > 0 { wav[..trim].to_vec() } else { wav.to_vec() })
    }
}

// Pure Text Preprocessing, Chunking, Latent Sampling & WAV Encoding
pub fn preprocess_text(raw: &str, lang: &str) -> String {
    let mut text: String = raw.nfkd().filter(|&ch| !matches!(
        ch as u32, 0x1F600..=0x1F64F | 0x1F300..=0x1F5FF | 0x1F680..=0x1F6FF | 0x1F700..=0x1F7FF
            | 0x1F800..=0x1FAFF | 0x2600..=0x26FF | 0x2700..=0x27BF | 0x1F1E6..=0x1F1FF
    )).collect();
    for (old, new) in [
        ("\u{2013}", "-"), ("\u{2011}", "-"), ("\u{2014}", "-"), ("_", " "), ("\u{201C}", "\""), ("\u{201D}", "\""),
        ("\u{2018}", "'"), ("\u{2019}", "'"), ("\u{00B4}", "'"), ("`", "'"), ("[", " "), ("]", " "), ("|", " "),
        ("/", " "), ("#", " "), ("\u{2192}", " "), ("\u{2190}", " "), ("\u{2665}", ""), ("\u{2606}", ""),
        ("\u{2661}", ""), ("\u{00A9}", ""), ("\\", ""), ("@", " at "), ("e.g.,", "for example, "), ("i.e.,", "that is, "),
    ] { text = text.replace(old, new); }
    for spaced in [" ,", " .", " !", " ?", " ;", " :", " '"] { text = text.replace(spaced, &spaced[1..]); }
    for (dup, single) in [("\"\"", "\""), ("''", "'"), ("``", "`")] { while text.contains(dup) { text = text.replace(dup, single); } }
    let mut out = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { return String::new(); }
    if !out.chars().last().is_some_and(|c| matches!(
        c, '.' | '!' | '?' | ';' | ':' | ',' | '\'' | '"' | '\u{201C}' | '\u{201D}' | '\u{2018}' | '\u{2019}'
            | ')' | ']' | '}' | '…' | '。' | '」' | '』' | '】' | '〉' | '》' | '›' | '»'
    )) { out.push('.'); }
    format!("<{lang}>{out}</{lang}>")
}
pub fn chunk_text(raw: &str, max_len: usize) -> Vec<String> {
    let (mut chunks, mut cur) = (Vec::new(), Vec::new());
    let flush = |lines: &mut Vec<&str>, out: &mut Vec<String>| {
        if lines.is_empty() { return; }
        let joined = lines.join("\n"); lines.clear();
        let p = joined.trim();
        if p.chars().count() <= max_len { out.push(p.into()); } else { pack_sentences(p, max_len, out); }
    };
    for line in raw.trim().lines() { if line.trim().is_empty() { flush(&mut cur, &mut chunks); } else { cur.push(line); } }
    flush(&mut cur, &mut chunks);
    chunks
}
fn split_sentences(text: &str) -> Vec<String> {
    const ABBRS: [&str; 21] = ["Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Sr.", "Jr.", "St.", "Ave.", "Rd.", "Blvd.", "Dept.", "Inc.", "Ltd.", "Co.", "Corp.", "etc.", "vs.", "i.e.", "e.g.", "Ph.D."];
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let (mut out, mut start, mut i) = (Vec::new(), 0usize, 0usize);
    while i < chars.len() {
        let (idx, ch) = chars[i];
        if matches!(ch, '.' | '!' | '?') && chars.get(i + 1).is_some_and(|(_, c)| c.is_whitespace())
            && !ABBRS.iter().any(|a| text[start..idx + ch.len_utf8()].trim().ends_with(a))
        {
            let next = (i + 1..chars.len()).find(|&k| !chars[k].1.is_whitespace()).unwrap_or(chars.len());
            let split = chars.get(next).map_or(text.len(), |&(b, _)| b);
            out.push(text[start..split].trim().into());
            (start, i) = (split, next);
            continue;
        }
        i += 1;
    }
    if start < text.len() && !text[start..].trim().is_empty() { out.push(text[start..].trim().into()); }
    if out.is_empty() { vec![text.into()] } else { out }
}
fn pack_with<'a>(items: impl IntoIterator<Item = &'a str>, sep: &str, max_len: usize, out: &mut Vec<String>, mut overflow: impl FnMut(&str, &mut Vec<String>)) {
    let mut cur = String::new();
    let flush = |b: &mut String, o: &mut Vec<String>| { let t = b.trim(); if !t.is_empty() { o.push(t.into()); } b.clear(); };
    for s in items.into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        if s.chars().count() > max_len { flush(&mut cur, out); overflow(s, out); continue; }
        if !cur.is_empty() && cur.chars().count() + s.chars().count() + sep.len() > max_len { flush(&mut cur, out); }
        if !cur.is_empty() { cur.push_str(sep); }
        cur.push_str(s);
    }
    flush(&mut cur, out);
}
fn pack_sentences(paragraph: &str, max_len: usize, out: &mut Vec<String>) {
    let sents = split_sentences(paragraph);
    pack_with(sents.iter().map(String::as_str), " ", max_len, out, |s, o| {
        pack_with(s.split(','), ", ", max_len, o, |p, o2| pack_with(p.split_whitespace(), " ", max_len, o2, |w, o3| o3.push(w.into())));
    });
}
pub fn sample_noisy_latent<R: FnMut() -> f32>(
    duration: f32, sample_rate: usize, base_chunk_size: usize, chunk_compress: usize, latent_dim: usize, mut rng: R,
) -> (Vec<f32>, Vec<f32>, usize, usize) {
    let (wav_len, chunk_size) = ((duration.max(0.0) * sample_rate as f32) as usize, base_chunk_size * chunk_compress);
    let latent_len = if wav_len == 0 || chunk_size == 0 { 0 } else { wav_len.div_ceil(chunk_size) };
    let channels = latent_dim * chunk_compress;
    let noisy = (0..channels * latent_len).map(|_| { let (u1, u2) = (rng().max(1e-4), rng()); (-2.0_f32 * u1.ln()).sqrt() * (2.0_f32 * std::f32::consts::PI * u2).cos() }).collect();
    (noisy, vec![1.0_f32; latent_len], channels, latent_len)
}
pub fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    for b in [&b"RIFF"[..], &(36 + data_bytes).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(), &sample_rate.to_le_bytes(), &(sample_rate * 2).to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &data_bytes.to_le_bytes()] { out.extend_from_slice(b); }
    for &s in samples { out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()); }
    out
}

fn part_path_for(dest: &Path) -> PathBuf { let mut os = dest.as_os_str().to_os_string(); os.push(".part"); PathBuf::from(os) }
fn delete_partial_files(root: &Path) { for p in &SUPERTONIC_PINS { let _ = fs::remove_file(part_path_for(&root.join(p.rel_path))); } }
fn scan_disk_state(root: &Path) -> (OfflineVoiceState, u64) {
    let (mut downloaded, mut all_present, mut has_any) = (0u64, true, false);
    for p in &SUPERTONIC_PINS {
        if file_matches_size(root, p) { downloaded += p.bytes; has_any = true; continue; }
        all_present = false;
        let part = part_path_for(&root.join(p.rel_path));
        if part.is_file() { let got = cloak_core::partial_downloaded_bytes(&part, p.bytes); downloaded += got; has_any |= got > 0; }
    }
    if all_present { (OfflineVoiceState::Installed, SUPERTONIC_TOTAL_BYTES) } else if has_any { (OfflineVoiceState::Paused, downloaded) } else { (OfflineVoiceState::NotDownloaded, 0) }
}
fn emit_voice(app: &AppHandle, status: OfflineVoiceStatusDto) -> Result<OfflineVoiceStatusDto, AppError> { let _ = app.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, &status); Ok(status) }

#[tauri::command] pub async fn synthesize_speech(text: String, runtime: tauri::State<'_, Arc<CloakRuntime>>) -> Result<tauri::ipc::Response, AppError> {
    if text.trim().is_empty() { return Err(AppError::InvalidInput("There is nothing to read aloud.".into())); }
    let wav = if runtime.door_state.config().local_use_downloaded_voice {
        let voice = Arc::clone(&runtime.supertonic_voice);
        tokio::task::spawn_blocking(move || voice.synthesize_wav(&text, SUPERTONIC_READ_ALOUD_SPEED).map_err(AppError::Runtime)).await??
    } else { tokio::task::spawn_blocking(move || speak_system(&text)).await?? };
    Ok(tauri::ipc::Response::new(wav))
}
tauri_rt_cmd!(pub get_offline_voice_status() -> OfflineVoiceStatusDto, |rt| Ok(rt.supertonic_voice.status()));
#[tauri::command] pub async fn download_offline_voice(app: AppHandle, runtime: tauri::State<'_, Arc<CloakRuntime>>) -> Result<OfflineVoiceStatusDto, AppError> {
    crate::ensure_provisioning_allowed(&runtime, "Offline voice download")?;
    let (voice, emit_app) = (Arc::clone(&runtime.supertonic_voice), app.clone());
    emit_voice(&app, voice.download(move |p| { let _ = emit_app.emit(EVENT_VOICE_DOWNLOAD_PROGRESS, p); }).await.map_err(AppError::Model)?)
}
#[tauri::command] pub async fn pause_offline_voice_download(app: AppHandle, runtime: tauri::State<'_, Arc<CloakRuntime>>) -> Result<OfflineVoiceStatusDto, AppError> { emit_voice(&app, runtime.supertonic_voice.pause_download_async().await) }
#[tauri::command] pub async fn cancel_offline_voice_download(app: AppHandle, runtime: tauri::State<'_, Arc<CloakRuntime>>) -> Result<OfflineVoiceStatusDto, AppError> { emit_voice(&app, runtime.supertonic_voice.cancel_download_async().await) }
#[tauri::command] pub async fn remove_offline_voice(app: AppHandle, runtime: tauri::State<'_, Arc<CloakRuntime>>) -> Result<OfflineVoiceStatusDto, AppError> {
    let cfg = runtime.door_state.update_config(|c| c.local_use_downloaded_voice = false);
    runtime.save_config_and_sync(&cfg)?;
    emit_voice(&app, runtime.supertonic_voice.remove_voice_async().await)
}

#[cfg(windows)]
fn speak_system(text: &str) -> Result<Vec<u8>, AppError> {
    use windows::{Media::SpeechSynthesis::SpeechSynthesizer, Storage::Streams::DataReader, core::HSTRING};
    let failed = |e: windows::core::Error| { crate::session_log::note("read-aloud", format!("Windows couldn't read a reply aloud: {e:?}")); AppError::Runtime("Windows couldn't read this reply aloud. Try again.".into()) };
    let synth = SpeechSynthesizer::new().map_err(failed)?;
    synth.Options().and_then(|o| o.SetSpeakingRate(1.5)).map_err(failed)?;
    let stream = synth.SynthesizeTextToStreamAsync(&HSTRING::from(text)).and_then(|op| op.join()).map_err(failed)?;
    let size = u32::try_from(stream.Size().map_err(failed)?).map_err(|_| AppError::Runtime("This reply is too long to read aloud.".into()))?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).map_err(failed)?).map_err(failed)?;
    let mut wav = vec![0; reader.LoadAsync(size).and_then(|op| op.join()).map_err(failed)? as usize];
    reader.ReadBytes(&mut wav).map_err(failed)?;
    Ok(wav)
}
#[cfg(not(windows))]
fn speak_system(_text: &str) -> Result<Vec<u8>, AppError> {
    Err(AppError::Runtime("Built-in read-aloud needs Windows, or enable the downloaded Supertonic 3 voice in General → Local Voice.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_preprocess_chunk_latent_wav_and_tamper_checks() {
        assert_eq!(SUPERTONIC_PINS.iter().map(|p| p.bytes).sum::<u64>(), SUPERTONIC_TOTAL_BYTES);
        for p in &SUPERTONIC_PINS { assert!(p.sha256.len() == 64 && p.sha256.bytes().all(|b| b.is_ascii_hexdigit())); }
        assert_eq!(preprocess_text("Hello 👋 — e.g., test@example.com  ", "en"), "<en>Hello - for example, test at example.com.</en>");
        assert_eq!((preprocess_text("Already ends!", "en"), preprocess_text("   ", "en")), ("<en>Already ends!</en>".into(), String::new()));
        let chunks = chunk_text("Dr. Smith went to St. Louis. It was a very nice day with clear blue skies, warm sunshine, and calm winds across the river.", 70);
        assert!(chunks.len() >= 2 && chunks[0].starts_with("Dr. Smith went to St. Louis.") && chunks.iter().all(|c| c.chars().count() <= 70));
        let mut seed = 0.25_f32;
        let (latent, mask, channels, len) = sample_noisy_latent(1.0, 44_100, 512, 6, 24, || { seed = (seed + 0.13) % 0.99; seed });
        assert!(channels == 144 && len == 15 && latent.len() == 144 * 15 && mask.len() == 15 && latent.iter().all(|v| v.is_finite()));
        let wav = encode_pcm16_wav(&[0.0, 0.5, -0.5, 1.0], 44_100);
        assert_eq!((&wav[0..4], &wav[8..12], &wav[12..16], &wav[36..40], wav.len()), (&b"RIFF"[..], &b"WAVE"[..], &b"fmt "[..], &b"data"[..], 52));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("supertonic-3");
        let mgr = SupertonicVoiceManager::new(&root);
        assert_eq!(mgr.status().state, OfflineVoiceState::NotDownloaded);
        for p in &SUPERTONIC_PINS { let path = root.join(p.rel_path); fs::create_dir_all(path.parent().unwrap()).unwrap(); fs::File::create(&path).unwrap().set_len(p.bytes).unwrap(); }
        assert!(mgr.is_installed_quick() && !mgr.verify_installed_pins() && mgr.synthesize_wav("Hello world", 1.5).unwrap_err().contains("changed"));
    }
    #[tokio::test]
    #[ignore = "downloads 398.7 MB Supertonic 3 ONNX bundle from Hugging Face"]
    async fn live_supertonic3_download_verify_and_synthesize() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(SupertonicVoiceManager::new(dir.path().join("supertonic-3")));
        let snap = mgr.download(|_| {}).await.expect("download supertonic-3");
        assert!(snap.state == OfflineVoiceState::Installed && snap.downloaded_bytes == SUPERTONIC_TOTAL_BYTES && mgr.verify_installed_pins());
        let wav = mgr.synthesize_wav("Cloak offline voice check passed.", SUPERTONIC_READ_ALOUD_SPEED).expect("synthesize WAV");
        assert!(&wav[0..4] == b"RIFF" && &wav[8..12] == b"WAVE" && wav.len() > 20_000 && wav[44..].as_chunks::<2>().0.iter().map(|&c| i16::from_le_bytes(c).unsigned_abs()).max().unwrap_or(0) > 1000);
    }
}
