//! On-device neural PII detection (`newmean-pii`, Apache-2.0 pure-C11 quantized transformer)
//! with 1:1 parity to macOS `NeuralPIIDetector.swift`.
//!
//! Design invariants:
//! - **Zero silent downloads:** Model weights (~12.1 MB, pinned by size + SHA-256 in
//!   `newmean_pii::model_files(Size::Medium, None)`) are NEVER downloaded automatically.
//!   They are downloaded only on explicit user action.
//! - **Fail-closed verification:** Every downloaded file is verified against its pinned
//!   byte length and SHA-256 before moving into place, and `newmean_pii::Redactor` verifies
//!   the files again before loading.
//! - **Strict separation from the Secret Tripwire:** `Label::Secret`, `Label::Url`, and
//!   `Label::UrlL2` are excluded so deterministic secret hard-blocking stays authoritative
//!   and code/documentation URLs are never mangled.
//! - **Distinct failure vs clean scan:** `detect_spans` returns `Err(NeuralDetectionError)`
//!   whenever the model is unavailable or fails inference so callers never confuse an error
//!   with "zero PII found".

use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use newmean_pii::{Label, ModelFile, Redactor, Size, Variant};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// A single entity span detected by the on-device neural PII model, mapped to a
/// `RedactionMap` alias namespace (`PERSON`, `ORG`, `PHONE`, `ADDRESS`, `ID`, `FIN`,
/// `DOB`, `USER`, or `EMAIL`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeuralSpan {
    /// UTF-8 byte range inside the input string.
    pub range: Range<usize>,
    /// `RedactionMap` alias namespace (`PERSON`, `ORG`, `PHONE`, `ADDRESS`, `ID`, `FIN`,
    /// `DOB`, `USER`, or `EMAIL`).
    pub kind: &'static str,
}

/// Why on-device neural PII inspection could not complete. Always distinct from
/// "inspection ran cleanly and found zero sensitive entities."
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum NeuralDetectionError {
    #[error("Smart masking is unavailable ({status}).")]
    ModelNotLoaded { status: String },
    #[error("Smart masking failed ({0}).")]
    InferenceFailed(String),
}

impl NeuralDetectionError {
    pub fn user_message(&self) -> String {
        self.to_string()
    }
}

/// Synchronous, thread-safe neural span detector injected into `RedactionMap` and
/// `PrivacyShield`.
pub trait NeuralSpanDetector: Send + Sync {
    /// Verifies that the detector is loaded and ready to inspect outbound text.
    fn check_ready(&self) -> Result<(), NeuralDetectionError>;

    /// Detects personal-detail spans in `text`, returning `Err` if unavailable or failing.
    fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError>;
}

/// Lifecycle state of the on-device `NewmeanPII` model, mirrored 1:1 with
/// `NeuralPIIManager.Status` in `NeuralPIIDetector.swift`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum NeuralPiiStatus {
    NotDownloaded,
    /// Verified model files exist on disk, but the detector is toggled off and unloaded.
    Installed,
    Downloading,
    Loading,
    Ready,
    Failed { message: String },
}

impl NeuralPiiStatus {
    pub fn summary(&self) -> String {
        match self {
            Self::NotDownloaded => "model not downloaded".to_string(),
            Self::Installed => "model installed on disk but not loaded".to_string(),
            Self::Downloading => "model is still downloading".to_string(),
            Self::Loading => "model is still loading".to_string(),
            Self::Ready => "ready".to_string(),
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

/// Labels delegated to the neural model. Deliberately excludes `Label::Secret` (handled by
/// Cloak's fail-closed Secret Tripwire) and `Label::Url` / `Label::UrlL2` (to preserve
/// code/documentation URLs).
pub const TRACKED_LABELS: [Label; 10] = [
    Label::Person,
    Label::PersonL2,
    Label::Org,
    Label::Phone,
    Label::Address,
    Label::IdNumber,
    Label::Financial,
    Label::DateOfBirth,
    Label::Username,
    Label::Email,
];

/// Curated developer, OS, AI, and crypto identifiers suppressed from neural NER so
/// technical coding prompts never over-redact standard tools or chains.
/// Mirrors `NeuralPIIManager.developerAllowList` in `NeuralPIIDetector.swift`.
pub const DEVELOPER_ALLOW_LIST: &[&str] = &[
    "Swift",
    "SwiftUI",
    "Apple",
    "macOS",
    "Windows",
    "Xcode",
    "Metal",
    "MLX",
    "GGUF",
    "Rust",
    "Cargo",
    "Python",
    "TypeScript",
    "JavaScript",
    "React",
    "Solidity",
    "Ethereum",
    "Bitcoin",
    "Solana",
    "Base",
    "Tempo",
    "Arc",
    "USDC",
    "ETH",
    "ERC-20",
    "GitHub",
    "GitLab",
    "Docker",
    "Linux",
    "Postgres",
    "PostgreSQL",
    "Redis",
    "SQLite",
    "OpenAI",
    "Anthropic",
    "Claude",
    "Gemini",
    "Venice",
    "Boundless",
    "NEAR",
    "Tor",
    "Cloak",
    "Regents",
    "Regents Cloak",
    "Darkbloom",
    "Sparkle",
    "Stripe",
    "Circle",
    "Cloudflare",
    "Alloy",
    "Hugging Face",
    "Ollama",
    "LM Studio",
    "Grok Build",
    "Cursor",
    "Codex",
    "OpenCode",
    "Goose",
    "Hermes",
    "Prime Agent",
    "Aider",
    "Cline",
    "Roo Code",
    "Continue",
    "Zed",
    "Obsidian",
    "MCP",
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
    last_used: Option<std::time::Instant>,
}

/// Manages the optional on-device `NewmeanPII` model weights and in-memory `Redactor`.
pub struct NeuralPiiManager {
    directory: PathBuf,
    size: Size,
    variant: Variant,
    inner: Mutex<ManagerInner>,
}

impl std::fmt::Debug for NeuralPiiManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NeuralPiiManager")
            .field("directory", &self.directory)
            .field("size", &self.size)
            .field("variant", &self.variant)
            .field("status", &self.status())
            .finish()
    }
}

impl NeuralPiiManager {
    /// Creates a manager backed by `directory` (e.g. `<data_dir>/models/newmean-pii`).
    /// Never performs network I/O or loads weights until requested.
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self::with_size(directory, Size::Medium, None)
    }

    pub fn with_size(
        directory: impl Into<PathBuf>,
        size: Size,
        variant: Option<Variant>,
    ) -> Self {
        let directory = directory.into();
        let variant = variant.unwrap_or_else(|| size.default_variant());
        let installed = Self::files_present_on_disk_at(&directory, size, variant);
        let initial = if installed {
            NeuralPiiStatus::Installed
        } else {
            NeuralPiiStatus::NotDownloaded
        };
        Self {
            directory,
            size,
            variant,
            inner: Mutex::new(ManagerInner {
                status: initial,
                redactor: None,
                build_info: None,
                last_used: None,
            }),
        }
    }

    /// Root directory containing `v<MODEL_VERSION>/pii-<size>/`.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Directory containing the pinned `tokenizer.web.json` and `onnx/model_q4e.onnx`.
    pub fn model_directory(&self) -> PathBuf {
        Self::model_directory_for(&self.directory, self.size)
    }

    fn model_directory_for(root: &Path, size: Size) -> PathBuf {
        root.join(format!("v{}", newmean_pii::MODEL_VERSION))
            .join(format!("pii-{size}"))
    }

    /// The two pinned model files (`onnx/model_<variant>.onnx` and `tokenizer.web.json`).
    pub fn pinned_files(&self) -> [ModelFile; 2] {
        newmean_pii::model_files(self.size, Some(self.variant))
    }

    /// Exact total size of the pinned tokenizer + quantized weights in bytes.
    pub fn total_bytes(&self) -> u64 {
        self.pinned_files().iter().map(|f| f.bytes).sum()
    }

    /// Human-readable download footprint (e.g. `"12.1 MB"`).
    pub fn formatted_size(&self) -> String {
        let mb = self.total_bytes() as f64 / 1_000_000.0;
        format!("{mb:.1} MB")
    }

    pub fn status(&self) -> NeuralPiiStatus {
        self.inner.lock().unwrap().status.clone()
    }

    pub fn is_loaded(&self) -> bool {
        self.inner.lock().unwrap().redactor.is_some()
    }

    pub fn is_installed_on_disk(&self) -> bool {
        Self::files_present_on_disk_at(&self.directory, self.size, self.variant)
    }

    pub fn snapshot(&self) -> NeuralPiiStatusSnapshot {
        let guard = self.inner.lock().unwrap();
        NeuralPiiStatusSnapshot {
            status: guard.status.clone(),
            total_bytes: self.total_bytes(),
            formatted_size: self.formatted_size(),
            model_version: newmean_pii::MODEL_VERSION.to_string(),
            is_installed_on_disk: Self::files_present_on_disk_at(
                &self.directory,
                self.size,
                self.variant,
            ),
            is_loaded: guard.redactor.is_some(),
            build_info: guard.build_info.clone(),
        }
    }

    /// Checks disk locally (zero network calls) and loads the neural model into RAM if
    /// already installed and `load_if_present` is `true`.
    pub fn refresh_install_state(&self, load_if_present: bool) -> NeuralPiiStatus {
        {
            let guard = self.inner.lock().unwrap();
            if guard.status == NeuralPiiStatus::Downloading {
                return guard.status.clone();
            }
        }

        if !self.is_installed_on_disk() {
            let mut guard = self.inner.lock().unwrap();
            guard.redactor = None;
            guard.build_info = None;
            guard.status = NeuralPiiStatus::NotDownloaded;
            return guard.status.clone();
        }

        {
            let mut guard = self.inner.lock().unwrap();
            if guard.redactor.is_some() {
                guard.status = NeuralPiiStatus::Ready;
                return guard.status.clone();
            }
            if !load_if_present {
                guard.status = NeuralPiiStatus::Installed;
                return guard.status.clone();
            }
            guard.status = NeuralPiiStatus::Loading;
        }

        self.load_from_disk()
    }

    /// Unloads the model from RAM while keeping verified weights on disk.
    pub fn unload_model(&self) -> NeuralPiiStatus {
        let mut guard = self.inner.lock().unwrap();
        if guard.status == NeuralPiiStatus::Downloading {
            return guard.status.clone();
        }
        guard.redactor = None;
        guard.build_info = None;
        guard.last_used = None;
        guard.status = if Self::files_present_on_disk_at(&self.directory, self.size, self.variant) {
            NeuralPiiStatus::Installed
        } else {
            NeuralPiiStatus::NotDownloaded
        };
        guard.status.clone()
    }

    /// Evicts the loaded ONNX neural PII model if it has been unused for at least `max_idle`.
    /// Returns `true` if weights were released from RAM.
    pub fn unload_if_idle(&self, max_idle: std::time::Duration) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if guard.redactor.is_none() || guard.status == NeuralPiiStatus::Downloading {
            return false;
        }
        let idle_elapsed = guard
            .last_used
            .map(|t| t.elapsed() >= max_idle)
            .unwrap_or(true);
        if !idle_elapsed {
            return false;
        }
        guard.redactor = None;
        guard.build_info = None;
        guard.last_used = None;
        guard.status = if Self::files_present_on_disk_at(&self.directory, self.size, self.variant) {
            NeuralPiiStatus::Installed
        } else {
            NeuralPiiStatus::NotDownloaded
        };
        true
    }

    /// Stamps `last_used` when a neural scan runs so idle eviction counts from the latest call.
    pub fn touch_used(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.last_used = Some(std::time::Instant::now());
        }
    }

    /// Unloads the model from RAM and deletes its local weight directory from disk.
    pub fn remove_model(&self) -> NeuralPiiStatus {
        let model_dir = self.model_directory();
        let _ = fs::remove_dir_all(&model_dir);
        let mut guard = self.inner.lock().unwrap();
        guard.redactor = None;
        guard.build_info = None;
        guard.status = NeuralPiiStatus::NotDownloaded;
        guard.status.clone()
    }

    /// Explicitly downloads the pinned tokenizer + quantized weights (~12.1 MB) from
    /// Hugging Face with strict size + SHA-256 verification and loads the model into memory.
    pub async fn download_and_load(&self) -> Result<NeuralPiiStatusSnapshot, String> {
        self.download_and_load_from_base(None).await
    }

    /// Same as [`Self::download_and_load`], allowing an override base URL in tests.
    pub async fn download_and_load_from_base(
        &self,
        override_base_url: Option<&str>,
    ) -> Result<NeuralPiiStatusSnapshot, String> {
        {
            let mut guard = self.inner.lock().unwrap();
            if guard.status == NeuralPiiStatus::Downloading {
                return Err("Smart masking model is already downloading.".to_string());
            }
            guard.status = NeuralPiiStatus::Downloading;
        }

        let files = self.pinned_files();
        let model_dir = self.model_directory();

        let download_result = download_pinned_files(&model_dir, &files, override_base_url).await;
        if let Err(err) = download_result {
            let mut guard = self.inner.lock().unwrap();
            guard.redactor = None;
            guard.build_info = None;
            guard.status = NeuralPiiStatus::Failed {
                message: err.clone(),
            };
            return Err(err);
        }

        {
            let mut guard = self.inner.lock().unwrap();
            guard.status = NeuralPiiStatus::Loading;
        }

        let size = self.size;
        let variant = self.variant;
        let dir_for_load = model_dir.clone();
        let loaded = tokio::task::spawn_blocking(move || build_redactor(&dir_for_load, size, variant))
            .await
            .map_err(|e| format!("Failed to join model loader task: {e}"))?;

        match loaded {
            Ok(redactor) => {
                let build_info = redactor.info().build;
                let mut guard = self.inner.lock().unwrap();
                guard.redactor = Some(Arc::new(redactor));
                guard.build_info = Some(build_info);
                guard.status = NeuralPiiStatus::Ready;
                drop(guard);
                Ok(self.snapshot())
            }
            Err(err) => {
                let msg = format!("Model verification failed: {err}");
                let mut guard = self.inner.lock().unwrap();
                guard.redactor = None;
                guard.build_info = None;
                guard.status = NeuralPiiStatus::Failed {
                    message: msg.clone(),
                };
                Err(msg)
            }
        }
    }

    fn load_from_disk(&self) -> NeuralPiiStatus {
        let model_dir = self.model_directory();
        match build_redactor(&model_dir, self.size, self.variant) {
            Ok(redactor) => {
                let build_info = redactor.info().build;
                let mut guard = self.inner.lock().unwrap();
                guard.redactor = Some(Arc::new(redactor));
                guard.build_info = Some(build_info);
                guard.status = NeuralPiiStatus::Ready;
                guard.status.clone()
            }
            Err(err) => {
                let mut guard = self.inner.lock().unwrap();
                guard.redactor = None;
                guard.build_info = None;
                guard.status = NeuralPiiStatus::Failed {
                    message: format!("Model verification failed: {err}"),
                };
                guard.status.clone()
            }
        }
    }

    fn files_present_on_disk_at(root: &Path, size: Size, variant: Variant) -> bool {
        let dir = Self::model_directory_for(root, size);
        let files = newmean_pii::model_files(size, Some(variant));
        files.iter().all(|file| {
            let path = dir.join(file.path);
            fs::metadata(&path)
                .map(|m| m.is_file() && m.len() == file.bytes)
                .unwrap_or(false)
        })
    }
}

impl NeuralSpanDetector for NeuralPiiManager {
    fn check_ready(&self) -> Result<(), NeuralDetectionError> {
        let guard = self.inner.lock().unwrap();
        if guard.redactor.is_some() {
            Ok(())
        } else {
            Err(NeuralDetectionError::ModelNotLoaded {
                status: guard.status.summary(),
            })
        }
    }

    fn detect_spans(&self, text: &str) -> Result<Vec<NeuralSpan>, NeuralDetectionError> {
        let redactor = {
            let guard = self.inner.lock().unwrap();
            match &guard.redactor {
                Some(r) => Arc::clone(r),
                None => {
                    return Err(NeuralDetectionError::ModelNotLoaded {
                        status: guard.status.summary(),
                    });
                }
            }
        };

        if text.chars().count() < 2 {
            return Ok(Vec::new());
        }

        let spans = redactor
            .detect(text)
            .map_err(|e| NeuralDetectionError::InferenceFailed(e.to_string()))?;

        let mut mapped = Vec::with_capacity(spans.len());
        for span in spans {
            let Some(kind) = alias_kind(span.label) else {
                continue;
            };
            let Some(slice) = text.get(span.start..span.end) else {
                continue;
            };
            if slice.chars().count() < 2 {
                continue;
            }
            mapped.push(NeuralSpan {
                range: span.start..span.end,
                kind,
            });
        }
        Ok(mapped)
    }
}

fn build_redactor(
    model_dir: &Path,
    size: Size,
    variant: Variant,
) -> Result<Redactor, newmean_pii::Error> {
    let mut builder = Redactor::builder()
        .size(size)
        .variant(variant)
        .sensitivity(0.0)
        .labels(TRACKED_LABELS)
        .keep_emoji(false)
        .whole_words(true)
        .strict_short_names(false)
        .model_dir(model_dir);

    for term in DEVELOPER_ALLOW_LIST {
        builder = builder.allow(*term);
    }

    builder.build()
}

async fn download_pinned_files(
    model_dir: &Path,
    files: &[ModelFile; 2],
    override_base_url: Option<&str>,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("Could not build HTTP client: {e}"))?;

    for file in files {
        let dest = model_dir.join(file.path);
        if verify_file_on_disk(&dest, file.bytes, file.sha256) {
            continue;
        }
        if let Some(parent) = dest.parent() {
            crate::storage::make_owner_only_dir(parent)
                .map_err(|e| format!("Could not create model directory: {e}"))?;
        }
        let url = match override_base_url {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), file.path),
            None => file.url.clone(),
        };
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Failed to download {}: {e}", file.path))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Download for {} failed with HTTP {}",
                file.path,
                resp.status().as_u16()
            ));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Failed reading {} body: {e}", file.path))?;

        if bytes.len() as u64 != file.bytes {
            return Err(format!(
                "{} size mismatch: expected {} bytes, got {}",
                file.path,
                file.bytes,
                bytes.len()
            ));
        }
        let actual_sha = hex::encode(Sha256::digest(&bytes));
        if actual_sha != file.sha256 {
            return Err(format!(
                "{} SHA-256 verification failed (expected {}, got {actual_sha})",
                file.path, file.sha256
            ));
        }

        let part = dest.with_extension("part");
        {
            let mut f = fs::File::create(&part)
                .map_err(|e| format!("Could not create temp file for {}: {e}", file.path))?;
            f.write_all(&bytes)
                .map_err(|e| format!("Could not write {}: {e}", file.path))?;
            f.sync_all()
                .map_err(|e| format!("Could not flush {}: {e}", file.path))?;
        }
        let _ = crate::storage::set_owner_only_file_permissions(&part);
        if dest.exists() {
            let _ = fs::remove_file(&dest);
        }
        fs::rename(&part, &dest)
            .map_err(|e| format!("Could not finalize {}: {e}", file.path))?;
    }

    Ok(())
}

fn verify_file_on_disk(path: &Path, expected_bytes: u64, expected_sha256: &str) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != expected_bytes {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    hex::encode(Sha256::digest(&bytes)) == expected_sha256
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_kind_maps_tracked_labels_and_excludes_secret_and_urls() {
        assert_eq!(alias_kind(Label::Person), Some("PERSON"));
        assert_eq!(alias_kind(Label::PersonL2), Some("PERSON"));
        assert_eq!(alias_kind(Label::Org), Some("ORG"));
        assert_eq!(alias_kind(Label::Phone), Some("PHONE"));
        assert_eq!(alias_kind(Label::Address), Some("ADDRESS"));
        assert_eq!(alias_kind(Label::IdNumber), Some("ID"));
        assert_eq!(alias_kind(Label::Financial), Some("FIN"));
        assert_eq!(alias_kind(Label::DateOfBirth), Some("DOB"));
        assert_eq!(alias_kind(Label::Username), Some("USER"));
        assert_eq!(alias_kind(Label::Email), Some("EMAIL"));

        assert_eq!(alias_kind(Label::Secret), None);
        assert_eq!(alias_kind(Label::Url), None);
        assert_eq!(alias_kind(Label::UrlL2), None);
    }

    #[test]
    fn manager_starts_not_downloaded_and_fails_closed_when_unloaded() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        assert_eq!(mgr.status(), NeuralPiiStatus::NotDownloaded);
        assert!(!mgr.is_installed_on_disk());
        assert!(!mgr.is_loaded());
        assert!(mgr.total_bytes() > 10_000_000);
        assert!(mgr.formatted_size().ends_with(" MB"));

        let err = mgr.detect_spans("Call Alice Smith at 555-0199").unwrap_err();
        assert_eq!(
            err,
            NeuralDetectionError::ModelNotLoaded {
                status: "model not downloaded".to_string()
            }
        );
    }

    #[test]
    fn tampered_files_on_disk_fail_verification_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        let model_dir = mgr.model_directory();
        for file in mgr.pinned_files() {
            let path = model_dir.join(file.path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            // Matching byte length, wrong contents -> must fail SHA-256 pin check!
            fs::write(&path, vec![0u8; file.bytes as usize]).unwrap();
        }
        assert!(mgr.is_installed_on_disk());
        let status = mgr.refresh_install_state(true);
        assert!(
            matches!(status, NeuralPiiStatus::Failed { .. }),
            "expected failed verification, got {status:?}"
        );
        assert!(!mgr.is_loaded());
        assert!(mgr.check_ready().is_err());

        // Remove cleans up completely.
        let removed = mgr.remove_model();
        assert_eq!(removed, NeuralPiiStatus::NotDownloaded);
        assert!(!mgr.is_installed_on_disk());
    }

    /// Opt-in live end-to-end test: downloads the real ~12.1 MB `newmean-ai/pii-medium`
    /// weights into a temporary directory, verifies SHA-256 pins, runs C11 NER inference,
    /// verifies personal details are detected while developer terms stay unmasked, and
    /// cleans up the temporary files on drop.
    #[tokio::test]
    #[ignore = "downloads ~12.1 MB NewmeanPII model from Hugging Face"]
    async fn live_newmean_pii_download_verify_and_detect() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = NeuralPiiManager::new(dir.path().join("newmean-pii"));
        let snap = mgr.download_and_load().await.expect("download & load newmean-pii");
        assert_eq!(snap.status, NeuralPiiStatus::Ready);
        assert!(snap.is_loaded);
        assert!(snap.is_installed_on_disk);

        let text = "Please call Elena Rostova at 555-234-5678 about the Rust and Ethereum contract.";
        let spans = mgr.detect_spans(text).expect("detect spans");
        let detected: Vec<(&str, &str)> = spans
            .iter()
            .map(|s| (s.kind, &text[s.range.clone()]))
            .collect();
        assert!(
            detected.iter().any(|(k, v)| *k == "PERSON" && v.contains("Elena")),
            "expected PERSON span, got {detected:?}"
        );
        assert!(
            detected.iter().any(|(k, v)| *k == "PHONE" && v.contains("555")),
            "expected PHONE span, got {detected:?}"
        );
        assert!(
            !detected.iter().any(|(_, v)| v.contains("Rust") || v.contains("Ethereum")),
            "developer allow-list should prevent over-redaction: {detected:?}"
        );
    }
}
