//! On-device neural PII detection (`newmean-pii`, Apache-2.0 pure-C11 quantized transformer)
//! with 1:1 parity to macOS `NeuralPIIDetector.swift`.
//!
//! Invariants: zero silent downloads, fail-closed size + SHA-256 verification, strict separation
//! from Private Data Mask credential rules (`Label::Secret`/`Url`/`UrlL2` excluded), and distinct error vs clean scan.

use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use newmean_pii::{Label, ModelFile, Redactor, Size, Variant};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// A single entity span detected by the on-device neural PII model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeuralSpan { pub range: Range<usize>, pub kind: &'static str }

/// Why on-device neural PII inspection could not complete. Always distinct from "zero PII found".
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum NeuralDetectionError {
    #[error("Smart masking is unavailable ({status}).")]
    ModelNotLoaded { status: String },
    #[error("Smart masking failed ({0}).")]
    InferenceFailed(String),
}

impl NeuralDetectionError {
    pub fn user_message(&self) -> String { self.to_string() }
}

/// Synchronous, thread-safe neural span detector injected into `RedactionMap` and `PrivacyShield`.
pub trait NeuralSpanDetector: Send + Sync {
    fn check_ready(&self) -> Result<(), NeuralDetectionError>;
    fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError>;
}

/// Lifecycle state of the on-device `NewmeanPII` model, mirrored 1:1 with `NeuralPIIDetector.swift`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum NeuralPiiStatus {
    NotDownloaded,
    Installed,
    Downloading,
    Loading,
    Ready,
    Failed { message: String },
}

impl NeuralPiiStatus {
    pub fn summary(&self) -> String {
        match self {
            Self::NotDownloaded => "model not downloaded".into(),
            Self::Installed => "model installed on disk but not loaded".into(),
            Self::Downloading => "model is still downloading".into(),
            Self::Loading => "model is still loading".into(),
            Self::Ready => "ready".into(),
            Self::Failed { message } => message.clone(),
        }
    }
}

/// Serializable status snapshot returned to desktop UIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeuralPiiStatusSnapshot {
    pub status: NeuralPiiStatus,
    pub total_bytes: u64,
    pub formatted_size: String,
    pub model_version: String,
    pub is_installed_on_disk: bool,
    pub is_loaded: bool,
    pub build_info: Option<String>,
}

/// Labels delegated to the neural model (excludes `Label::Secret`, `Label::Url`, `Label::UrlL2`).
pub const TRACKED_LABELS: [Label; 10] = [
    Label::Person, Label::PersonL2, Label::Org, Label::Phone, Label::Address,
    Label::IdNumber, Label::Financial, Label::DateOfBirth, Label::Username, Label::Email,
];

/// Curated developer, OS, AI, and crypto identifiers suppressed from neural NER.
pub const DEVELOPER_ALLOW_LIST: &[&str] = &[
    "Swift", "SwiftUI", "Apple", "macOS", "Windows", "Xcode", "Metal", "MLX", "GGUF",
    "Rust", "Cargo", "Python", "TypeScript", "JavaScript", "React", "Solidity", "Ethereum",
    "Bitcoin", "Solana", "Base", "Tempo", "Arc", "USDC", "ETH", "ERC-20", "GitHub", "GitLab",
    "Docker", "Linux", "Postgres", "PostgreSQL", "Redis", "SQLite", "OpenAI", "Anthropic",
    "Claude", "Gemini", "Venice", "Boundless", "NEAR", "Tor", "Cloak", "Regents",
    "Regents Cloak", "Darkbloom", "Sparkle", "Stripe", "Circle", "Cloudflare", "Alloy",
    "Hugging Face", "Ollama", "LM Studio", "Antigravity", "Grok Build", "Cursor", "ChatGPT", "Codex", "OpenCode",
    "Goose", "Hermes", "Prime Agent", "Aider", "Cline", "Roo Code", "Continue", "Zed",
    "Obsidian", "MCP",
];

/// Maps `newmean_pii::Label` into Cloak `RedactionMap` alias namespaces.
pub fn alias_kind(label: Label) -> Option<&'static str> {
    match label.family() {
        Label::Person => Some("PERSON"),
        Label::Org => Some("ORG"),
        Label::Phone => Some("PHONE"),
        Label::Address => Some("ADDRESS"),
        Label::IdNumber => Some("ID"),
        Label::Financial => Some("FIN"),
        Label::DateOfBirth => Some("DOB"),
        Label::Username => Some("USER"),
        Label::Email => Some("EMAIL"),
        _ => None,
    }
}

struct ManagerInner {
    status: NeuralPiiStatus,
    redactor: Option<Arc<Redactor>>,
    build_info: Option<String>,
    last_used: Option<Instant>,
}

impl ManagerInner {
    fn clear(&mut self, status: NeuralPiiStatus) -> NeuralPiiStatus {
        self.redactor = None;
        self.build_info = None;
        self.last_used = None;
        self.status = status;
        self.status.clone()
    }
}

struct StatusResetGuard<'a> {
    mgr: &'a NeuralPiiManager,
    active: bool,
}

impl<'a> StatusResetGuard<'a> {
    fn new(mgr: &'a NeuralPiiManager) -> Self { Self { mgr, active: true } }
    fn disarm(&mut self) { self.active = false; }
}

impl Drop for StatusResetGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let idle = self.mgr.disk_idle_status();
            let mut g = self.mgr.inner.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(g.status, NeuralPiiStatus::Downloading | NeuralPiiStatus::Loading) {
                g.clear(idle);
            }
        }
    }
}

/// Manages the optional on-device `NewmeanPII` model weights and in-memory `Redactor`.
pub struct NeuralPiiManager { directory: PathBuf, size: Size, variant: Variant, inner: Mutex<ManagerInner> }

impl std::fmt::Debug for NeuralPiiManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NeuralPiiManager")
            .field("directory", &self.directory)
            .field("size", &self.size).field("variant", &self.variant).field("status", &self.status()).finish()
    }
}

impl NeuralPiiManager {
    pub fn new(directory: impl Into<PathBuf>) -> Self { Self::with_size(directory, Size::Medium, None) }
    pub fn with_size(directory: impl Into<PathBuf>, size: Size, variant: Option<Variant>) -> Self {
        let directory = directory.into();
        let variant = variant.unwrap_or_else(|| size.default_variant());
        let initial = if Self::files_present_on_disk_at(&directory, size, variant) {
            NeuralPiiStatus::Installed
        } else { NeuralPiiStatus::NotDownloaded };
        Self {
            directory,
            size,
            variant,
            inner: Mutex::new(ManagerInner { status: initial, redactor: None, build_info: None, last_used: None }),
        }
    }
    pub fn directory(&self) -> &Path { &self.directory }
    pub fn model_directory(&self) -> PathBuf { Self::model_directory_for(&self.directory, self.size) }
    fn model_directory_for(root: &Path, size: Size) -> PathBuf {
        root.join(format!("v{}", newmean_pii::MODEL_VERSION)).join(format!("pii-{size}"))
    }
    pub fn pinned_files(&self) -> [ModelFile; 2] { newmean_pii::model_files(self.size, Some(self.variant)) }
    pub fn total_bytes(&self) -> u64 { self.pinned_files().iter().map(|f| f.bytes).sum() }
    pub fn formatted_size(&self) -> String {
        format!("{:.1} MB", self.total_bytes() as f64 / 1_000_000.0)
    }
    pub fn status(&self) -> NeuralPiiStatus { self.inner.lock().unwrap_or_else(|e| e.into_inner()).status.clone() }
    pub fn is_loaded(&self) -> bool { self.inner.lock().unwrap_or_else(|e| e.into_inner()).redactor.is_some() }
    pub fn is_installed_on_disk(&self) -> bool { Self::files_present_on_disk_at(&self.directory, self.size, self.variant) }
    fn disk_idle_status(&self) -> NeuralPiiStatus {
        if self.is_installed_on_disk() { NeuralPiiStatus::Installed } else { NeuralPiiStatus::NotDownloaded }
    }
    pub fn snapshot(&self) -> NeuralPiiStatusSnapshot {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        NeuralPiiStatusSnapshot {
            status: guard.status.clone(),
            total_bytes: self.total_bytes(),
            formatted_size: self.formatted_size(),
            model_version: newmean_pii::MODEL_VERSION.to_string(),
            is_installed_on_disk: self.is_installed_on_disk(),
            is_loaded: guard.redactor.is_some(),
            build_info: guard.build_info.clone(),
        }
    }
    /// Checks disk locally (zero network calls) and loads the neural model into RAM if requested.
    pub fn refresh_install_state(&self, load_if_present: bool) -> NeuralPiiStatus {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(g.status, NeuralPiiStatus::Downloading | NeuralPiiStatus::Loading) {
                return g.status.clone();
            }
            if !self.is_installed_on_disk() {
                return g.clear(NeuralPiiStatus::NotDownloaded);
            }
            if g.redactor.is_some() { g.status = NeuralPiiStatus::Ready; return g.status.clone(); }
            if !load_if_present { g.status = NeuralPiiStatus::Installed; return g.status.clone(); }
            g.status = NeuralPiiStatus::Loading;
        }
        let mut reset_guard = StatusResetGuard::new(self);
        let res = build_redactor(&self.model_directory(), self.size, self.variant);
        let status = self.commit_loaded(res).unwrap_or_else(|message| NeuralPiiStatus::Failed { message });
        reset_guard.disarm();
        status
    }
    pub fn unload_model(&self) -> NeuralPiiStatus {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(g.status, NeuralPiiStatus::Downloading | NeuralPiiStatus::Loading) { return g.status.clone(); }
        g.clear(self.disk_idle_status())
    }
    pub fn unload_if_idle(&self, max_idle: Duration) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.redactor.is_none() || matches!(g.status, NeuralPiiStatus::Downloading | NeuralPiiStatus::Loading) { return false; }
        match g.last_used {
            Some(t) if t.elapsed() < max_idle => return false,
            None => { g.last_used = Some(Instant::now()); return false; }
            Some(_) => {}
        }
        g.clear(self.disk_idle_status());
        true
    }
    pub fn touch_used(&self) {
        if let Ok(mut g) = self.inner.lock() { g.last_used = Some(Instant::now()); }
    }
    pub fn remove_model(&self) -> NeuralPiiStatus {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(g.status, NeuralPiiStatus::Downloading | NeuralPiiStatus::Loading) {
            return g.status.clone();
        }
        let _ = fs::remove_dir_all(self.model_directory());
        g.clear(NeuralPiiStatus::NotDownloaded)
    }
    pub async fn download_and_load(&self) -> Result<NeuralPiiStatusSnapshot, String> { self.download_and_load_from_base(None).await }
    pub async fn download_and_load_from_base(&self, override_base_url: Option<&str>) -> Result<NeuralPiiStatusSnapshot, String> {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.status == NeuralPiiStatus::Downloading { return Err("Smart masking model is already downloading.".into()); }
            if g.status == NeuralPiiStatus::Loading { return Err("Smart masking model is already loading.".into()); }
            g.status = NeuralPiiStatus::Downloading;
        }
        let mut reset_guard = StatusResetGuard::new(self);
        let files = self.pinned_files();
        let model_dir = self.model_directory();
        if let Err(err) = download_pinned_files(&model_dir, &files, override_base_url).await {
            self.inner.lock().unwrap_or_else(|e| e.into_inner()).clear(NeuralPiiStatus::Failed { message: err.clone() });
            reset_guard.disarm();
            return Err(err);
        }
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).status = NeuralPiiStatus::Loading;
        let (size, variant) = (self.size, self.variant);
        let loaded = match tokio::task::spawn_blocking(move || build_redactor(&model_dir, size, variant)).await {
            Ok(res) => res,
            Err(e) => {
                let msg = format!("Failed to join model loader task: {e}");
                self.inner.lock().unwrap_or_else(|e| e.into_inner()).clear(NeuralPiiStatus::Failed { message: msg.clone() });
                reset_guard.disarm();
                return Err(msg);
            }
        };
        let committed = self.commit_loaded(loaded);
        reset_guard.disarm();
        committed?;
        Ok(self.snapshot())
    }
    fn commit_loaded(&self, result: Result<Redactor, newmean_pii::Error>) -> Result<NeuralPiiStatus, String> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(redactor) => {
                g.build_info = Some(redactor.info().build);
                g.redactor = Some(Arc::new(redactor));
                g.last_used = Some(Instant::now());
                g.status = NeuralPiiStatus::Ready;
                Ok(NeuralPiiStatus::Ready)
            }
            Err(err) => {
                let msg = format!("Model verification failed: {err}");
                g.clear(NeuralPiiStatus::Failed { message: msg.clone() });
                Err(msg)
            }
        }
    }
    fn files_present_on_disk_at(root: &Path, size: Size, variant: Variant) -> bool {
        let dir = Self::model_directory_for(root, size);
        newmean_pii::model_files(size, Some(variant))
            .iter().all(|f| fs::metadata(dir.join(f.path)).is_ok_and(|m| m.is_file() && m.len() == f.bytes))
    }
}

impl NeuralSpanDetector for NeuralPiiManager {
    fn check_ready(&self) -> Result<(), NeuralDetectionError> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.redactor.is_some() {
            Ok(())
        } else {
            Err(NeuralDetectionError::ModelNotLoaded { status: g.status.summary() })
        }
    }
    fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError> {
        let redactor = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let r = g.redactor.as_ref().map(Arc::clone)
                .ok_or_else(|| NeuralDetectionError::ModelNotLoaded { status: g.status.summary() })?;
            g.last_used = Some(Instant::now());
            r
        };
        if text.chars().count() < 2 { return Ok(Vec::new()); }
        let spans = redactor.detect(text).map_err(|e| NeuralDetectionError::InferenceFailed(e.to_string()))?;
        Ok(spans.into_iter()
            .filter_map(|span| {
                let kind = alias_kind(span.label)?;
                let slice = text.get(span.start..span.end)?;
                (slice.chars().count() >= 2).then_some(NeuralSpan { range: span.start..span.end, kind })
            }).collect())
    }
}

fn build_redactor(model_dir: &Path, size: Size, variant: Variant) -> Result<Redactor, newmean_pii::Error> {
    let mut builder = Redactor::builder()
        .size(size)
        .variant(variant)
        .sensitivity(0.0).labels(TRACKED_LABELS).keep_emoji(false).whole_words(true).strict_short_names(false).model_dir(model_dir);
    for term in DEVELOPER_ALLOW_LIST { builder = builder.allow(*term); }
    builder.build()
}

async fn download_pinned_files(model_dir: &Path, files: &[ModelFile; 2], override_base_url: Option<&str>) -> Result<(), String> {
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).timeout(Duration::from_secs(120)).build()
        .map_err(|e| format!("Could not build HTTP client: {e}"))?;
    for file in files {
        let dest = model_dir.join(file.path);
        if verify_file_on_disk(&dest, file.bytes, file.sha256) { continue; }
        let url = override_base_url.map_or_else(|| file.url.clone(), |base| format!("{}/{}", base.trim_end_matches('/'), file.path));
        let resp = client.get(&url).send().await.map_err(|e| format!("Failed to download {}: {e}", file.path))?;
        if !resp.status().is_success() {
            return Err(format!("Download for {} failed with HTTP {}", file.path, resp.status().as_u16()));
        }
        let bytes = resp.bytes().await.map_err(|e| format!("Failed reading {} body: {e}", file.path))?;
        if bytes.len() as u64 != file.bytes {
            return Err(format!("{} size mismatch: expected {} bytes, got {}", file.path, file.bytes, bytes.len()));
        }
        let actual_sha = hex::encode(Sha256::digest(&bytes));
        if actual_sha != file.sha256 {
            return Err(format!("{} SHA-256 verification failed (expected {}, got {actual_sha})", file.path, file.sha256));
        }
        crate::storage::write_owner_only_atomically(&dest, &bytes)
            .map_err(|e| format!("Could not save {}: {e}", file.path))?;
    }
    Ok(())
}

fn verify_file_on_disk(path: &Path, expected_bytes: u64, expected_sha256: &str) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == expected_bytes)
        && fs::read(path).is_ok_and(|b| hex::encode(Sha256::digest(&b)) == expected_sha256)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alias_kind_maps_tracked_labels_and_excludes_secret_and_urls() {
        for (label, expected) in [
            (Label::Person, Some("PERSON")), (Label::PersonL2, Some("PERSON")),
            (Label::Org, Some("ORG")), (Label::Phone, Some("PHONE")),
            (Label::Address, Some("ADDRESS")), (Label::IdNumber, Some("ID")),
            (Label::Financial, Some("FIN")), (Label::DateOfBirth, Some("DOB")),
            (Label::Username, Some("USER")), (Label::Email, Some("EMAIL")),
            (Label::Secret, None), (Label::Url, None), (Label::UrlL2, None),
        ] { assert_eq!(alias_kind(label), expected); }
    }
    #[test]
    fn manager_starts_not_downloaded_and_fails_closed_when_unloaded() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        assert_eq!(mgr.status(), NeuralPiiStatus::NotDownloaded);
        assert!(!mgr.is_installed_on_disk() && !mgr.is_loaded());
        assert!(mgr.total_bytes() > 10_000_000 && mgr.formatted_size().ends_with(" MB"));
        assert_eq!(
            mgr.detect_spans("Call Alice Smith at 555-0199").unwrap_err(),
            NeuralDetectionError::ModelNotLoaded { status: "model not downloaded".into() }
        );
    }
    #[test]
    fn tampered_files_on_disk_fail_verification_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        for file in mgr.pinned_files() {
            let path = mgr.model_directory().join(file.path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, vec![0u8; file.bytes as usize]).unwrap();
        }
        assert!(mgr.is_installed_on_disk());
        assert!(matches!(mgr.refresh_install_state(true), NeuralPiiStatus::Failed { .. }));
        assert!(!mgr.is_loaded() && mgr.check_ready().is_err());
        assert_eq!(mgr.remove_model(), NeuralPiiStatus::NotDownloaded);
        assert!(!mgr.is_installed_on_disk());
        // WL11 / CRS-4: None last_used must never be treated as idle; touch_used keeps model alive
        assert!(!mgr.unload_if_idle(Duration::from_secs(60)));
        mgr.touch_used();
        assert!(mgr.inner.lock().unwrap().last_used.is_some());
    }
    #[test]
    fn drop_guard_resets_wedged_loading_and_guards_remove_and_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        {
            let mut g = mgr.inner.lock().unwrap();
            g.status = NeuralPiiStatus::Loading;
        }
        assert_eq!(mgr.refresh_install_state(true), NeuralPiiStatus::Loading);
        assert_eq!(mgr.remove_model(), NeuralPiiStatus::Loading);
        {
            let _guard = StatusResetGuard::new(&mgr);
            // Dropped without disarm -> resets Loading back to disk idle status.
        }
        assert_eq!(mgr.status(), NeuralPiiStatus::NotDownloaded);
    }
    #[tokio::test]
    #[ignore = "downloads ~12.1 MB NewmeanPII model from Hugging Face"]
    async fn live_newmean_pii_download_verify_and_detect() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        let snap = mgr.download_and_load().await.expect("download & load newmean-pii");
        assert!(snap.status == NeuralPiiStatus::Ready && snap.is_loaded && snap.is_installed_on_disk);
        let text = "Please call Elena Rostova at 555-234-5678 about the Rust and Ethereum contract.";
        let spans = mgr.detect_spans(text).expect("detect spans");
        let detected: Vec<(&str, &str)> = spans.iter().map(|s| (s.kind, &text[s.range.clone()])).collect();
        assert!(detected.iter().any(|(k, v)| *k == "PERSON" && v.contains("Elena")), "got {detected:?}");
        assert!(detected.iter().any(|(k, v)| *k == "PHONE" && v.contains("555")), "got {detected:?}");
        assert!(!detected.iter().any(|(_, v)| v.contains("Rust") || v.contains("Ethereum")), "got {detected:?}");
    }
}
