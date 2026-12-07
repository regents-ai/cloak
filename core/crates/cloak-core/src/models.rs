use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::storage::{make_owner_only_dir, set_owner_only_file_permissions, user_home_dir};

const EMBEDDED_MODELS_JSON: &str = include_str!("../../../../reference/models.json");
const WINDOWS_MODELS_JSON: &str = include_str!("../../../../reference/windows-models.json");
pub const DEFAULT_HUGGINGFACE_BASE_URL: &str = "https://huggingface.co";

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("Cloak's model list couldn't be read. Reinstall Cloak.")]
    Manifest(String),
    #[error("That model isn't in Cloak's list.")]
    NotFound(String),
    #[error("That model name isn't allowed.")]
    UnsafePath(String),
    #[error("The download stopped. Check your connection, then try again.")]
    Download { path: String, detail: String },
    #[error("The downloaded file didn't match. Delete the model and download it again.")]
    ChecksumMismatch { path: String, expected: String, actual: String },
    #[error("Model file '{0}' failed verification. Delete the model and download it again.")]
    ModifiedModel(String),
    #[error("Cloak couldn't read or save the model. Check free space, then try again.")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelRole {
    Everyday,
    FastSmall,
    CodingTools,
    MoreModels,
}

impl ModelRole {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Everyday => "Everyday",
            Self::FastSmall => "Fast & small",
            Self::CodingTools => "Coding & tools",
            Self::MoreModels => "More models",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuBackend {
    Cuda,
    Vulkan,
    Rocm,
    Metal,
    CpuAvx2,
    CpuArm64,
}

impl GpuBackend {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cuda => "CUDA",
            Self::Vulkan => "Vulkan",
            Self::Rocm => "ROCm",
            Self::Metal => "Metal",
            Self::CpuAvx2 => "CPU",
            Self::CpuArm64 => "CPU (ARM64)",
        }
    }

    pub const fn is_gpu_accelerated(self) -> bool {
        !matches!(self, Self::CpuAvx2 | Self::CpuArm64)
    }
}

pub const fn default_cpu_backend() -> GpuBackend {
    #[cfg(target_arch = "aarch64")]
    { GpuBackend::CpuArm64 }
    #[cfg(not(target_arch = "aarch64"))]
    { GpuBackend::CpuAvx2 }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFileSpec {
    pub path: String,
    pub remote_path: String,
    pub source_repo: String,
    pub source_revision: String,
    pub size: u64,
    pub sha256: String,
}

impl ModelFileSpec {
    pub fn download_url(&self, base_url: &str) -> String {
        format!(
            "{}/{}/resolve/{}/{}",
            base_url.trim_end_matches('/'),
            self.source_repo,
            self.source_revision,
            self.remote_path
        )
    }

    pub fn is_mmproj(&self) -> bool {
        let lower = self.path.to_ascii_lowercase();
        lower.contains("mmproj") && lower.ends_with(".gguf")
    }

    pub fn is_weights_gguf(&self) -> bool {
        let lower = self.path.to_ascii_lowercase();
        lower.ends_with(".gguf") && !lower.contains("mmproj") && !lower.contains("lora")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModelSpec {
    pub id: String,
    pub manifest_name: String,
    pub display_name: String,
    pub role: ModelRole,
    pub role_title: String,
    pub summary: String,
    pub repo: String,
    pub revision: String,
    pub license: String,
    pub engine: String,
    pub is_gguf: bool,
    pub has_mmproj: bool,
    pub total_bytes: u64,
    pub memory_gib: f64,
    pub context_tokens: u32,
    pub files: Vec<ModelFileSpec>,
    pub unfiltered_lora: Option<AdapterSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterSpec {
    pub id: String,
    pub repo: String,
    pub file: ModelFileSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterStatus {
    pub spec: AdapterSpec,
    pub installed: bool,
    pub downloaded_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModelStatus {
    pub spec: CatalogModelSpec,
    pub installed: bool,
    pub installed_bytes: u64,
    pub partial_bytes: u64,
    pub weights_path: Option<PathBuf>,
    pub mmproj_path: Option<PathBuf>,
    pub unfiltered: Option<AdapterStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadProgress {
    pub model_id: String,
    pub file_path: String,
    pub file_index: usize,
    pub total_files: usize,
    pub file_bytes_downloaded: u64,
    pub file_total_bytes: u64,
    pub overall_bytes_downloaded: u64,
    pub overall_total_bytes: u64,
    pub reused: bool,
}

#[derive(Debug, Deserialize)]
struct RawManifest {
    models: Vec<RawManifestModel>,
}

#[derive(Debug, Deserialize)]
struct RawManifestModel {
    name: String,
    #[serde(default)] role: String,
    repo: String,
    revision: String,
    #[serde(default)] license: Option<String>,
    #[serde(default)] engine: Option<String>,
    #[serde(default)] total_bytes: u64,
    #[serde(default)] answers: Option<RawAnswers>,
    #[serde(default)] files: Vec<RawManifestFile>,
    #[serde(default)] unfiltered_lora: Option<String>,
    #[serde(default)] chat_template_context: serde_json::Map<String, serde_json::Value>,
    #[serde(default)] grammar: Option<RawGrammar>,
}

#[derive(Debug, Deserialize)]
struct RawGrammar {
    file: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct RawAnswers {
    #[serde(default)] label: Option<String>,
    #[serde(default)] memory_gib: Option<f64>,
    #[serde(default)] context_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawManifestFile {
    path: String,
    #[serde(default)] remote_path: Option<String>,
    #[serde(default)] size: u64,
    #[serde(default)] sha256: String,
    #[serde(default)] from: Option<String>,
}

struct CuratedMapping {
    id: &'static str,
    manifest_name: &'static str,
    display_name: &'static str,
    role: ModelRole,
    summary: &'static str,
    default_memory_gib: f64,
    default_context: u32,
}

const fn curated(
    id: &'static str,
    manifest_name: &'static str,
    display_name: &'static str,
    role: ModelRole,
    summary: &'static str,
    default_memory_gib: f64,
    default_context: u32,
) -> CuratedMapping {
    CuratedMapping { id, manifest_name, display_name, role, summary, default_memory_gib, default_context }
}

const CURATED_WINDOWS_CATALOG: &[CuratedMapping] = &[
    curated("inkling-2-mini-2.6", "inkling-mini-ora-2.6bpw", "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)", ModelRole::Everyday,
        "9.1 GB mixed-sensitivity GGUF + BF16 vision projector for everyday chat & local docs (16 GB+ RAM).", 9.5, 19_456),
    curated("inkling-2-mini-2.4", "inkling-mini-ora-2.4bpw", "Inkling 2 Mini (Ultra-Compact + Vision · Ora 2.4bpw)", ModelRole::Everyday,
        "8.4 GB ultra-compact vision GGUF + BF16 projector keeping maximum RAM headroom on 16 GB PCs.", 8.9, 19_456),
    curated("smollm2-360m-instruct", "smollm2-360m-instruct", "SmolLM2 360M Instruct", ModelRole::FastSmall,
        "A small model for short offline chats. Choose Qwen3 4B for Library questions.", 1.0, 4_096),
    curated("qwen3-4b", "qwen3-4b", "Qwen3 4B", ModelRole::FastSmall,
        "Ask questions about your Library or chat offline after downloading the model.", 4.0, 4_096),
    curated("qwen35-4b", "qwen35-4b-vmlx", "Qwen 3.5 4B (Fast + Vision)", ModelRole::FastSmall,
        "Compact 3.1 GB multimodal model for quick replies, summaries, and tight-memory systems (8 GB+ RAM).", 4.2, 32_768),
    curated("qwen38-27b", "qwen38-27b-vmlx", "Qwen 3.8 27B (Coding + Vision)", ModelRole::CodingTools,
        "Flagship 27B coding, tool-calling, and vision checkpoint for high-memory workstations (32 GB+ RAM).", 26.0, 32_768),
    curated("inkling-mini-cyber-iq4", "inkling-mini-cyber-iq4", "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)", ModelRole::MoreModels,
        "Opt-in cybersecurity & CVE triage GGUF specialist + F16 mmproj vision projector (24 GB+ VRAM / 32 GB RAM).", 19.0, 19_456),
    curated("inkling-mini-cyber-q6k", "inkling-mini-cyber-q6k", "Inkling 2 Mini Cyber (High Precision · Q6_K)", ModelRole::MoreModels,
        "Higher-precision Q6_K cybersecurity GGUF specialist + F16 mmproj vision projector (32 GB+ VRAM / 36 GB+ RAM).", 26.0, 19_456),
];

pub fn load_curated_catalog(override_path: Option<&Path>) -> Result<Vec<CatalogModelSpec>, ModelError> {
    let raw_str = match override_path {
        Some(path) if path.is_file() => fs::read_to_string(path)?,
        _ => EMBEDDED_MODELS_JSON.to_string(),
    };
    parse_curated_catalog_json(&raw_str)
}

pub fn parse_curated_catalog_json(json_str: &str) -> Result<Vec<CatalogModelSpec>, ModelError> {
    let mut manifest: RawManifest =
        serde_json::from_str(json_str).map_err(|e| ModelError::Manifest(e.to_string()))?;
    let windows: RawManifest =
        serde_json::from_str(WINDOWS_MODELS_JSON).map_err(|e| ModelError::Manifest(e.to_string()))?;
    manifest.models.extend(windows.models);
    let by_name: HashMap<&str, &RawManifestModel> =
        manifest.models.iter().map(|m| (m.name.as_str(), m)).collect();

    CURATED_WINDOWS_CATALOG
        .iter()
        .map(|curated| {
            let entry = by_name.get(curated.manifest_name).ok_or_else(|| {
                ModelError::Manifest(format!("missing curated manifest entry '{}'", curated.manifest_name))
            })?;
            let files = resolve_manifest_files(entry, &by_name)?;
            let is_gguf = files.iter().any(ModelFileSpec::is_weights_gguf);
            let has_mmproj = files.iter().any(ModelFileSpec::is_mmproj);
            let total_bytes = if entry.total_bytes > 0 { entry.total_bytes } else { files.iter().map(|f| f.size).sum() };
            let answers = entry.answers.as_ref();
            let unfiltered_lora = entry
                .unfiltered_lora
                .as_deref()
                .map(|name| resolve_adapter(name, &by_name))
                .transpose()?;
            Ok(CatalogModelSpec {
                id: curated.id.into(),
                manifest_name: entry.name.clone(),
                display_name: answers.and_then(|a| a.label.clone()).unwrap_or_else(|| curated.display_name.into()),
                role: curated.role,
                role_title: curated.role.title().into(),
                summary: if curated.summary.is_empty() { entry.role.clone() } else { curated.summary.into() },
                repo: entry.repo.clone(),
                revision: entry.revision.clone(),
                license: entry.license.clone().unwrap_or_else(|| "apache-2.0".into()),
                engine: entry.engine.clone().unwrap_or_else(|| if is_gguf { "llama.cpp" } else { "mlx" }.into()),
                is_gguf,
                has_mmproj,
                total_bytes,
                memory_gib: answers.and_then(|a| a.memory_gib).unwrap_or(curated.default_memory_gib),
                context_tokens: answers.and_then(|a| a.context_tokens).unwrap_or(curated.default_context),
                files,
                unfiltered_lora,
            })
        })
        .collect()
}

fn resolve_adapter(name: &str, by_name: &HashMap<&str, &RawManifestModel>) -> Result<AdapterSpec, ModelError> {
    let entry = by_name.get(name).ok_or_else(|| ModelError::Manifest(format!("unknown adapter '{name}'")))?;
    let file = resolve_manifest_files(entry, by_name)?
        .into_iter()
        .next()
        .ok_or_else(|| ModelError::Manifest(format!("adapter '{name}' has no file")))?;
    Ok(AdapterSpec { id: entry.name.clone(), repo: entry.repo.clone(), file })
}

pub fn find_curated_model(id_or_manifest_name: &str, override_path: Option<&Path>) -> Result<CatalogModelSpec, ModelError> {
    let needle = id_or_manifest_name.trim();
    load_curated_catalog(override_path)?
        .into_iter()
        .find(|m| m.id == needle || m.manifest_name == needle)
        .ok_or_else(|| ModelError::NotFound(needle.into()))
}

fn resolve_manifest_files(
    entry: &RawManifestModel,
    by_name: &HashMap<&str, &RawManifestModel>,
) -> Result<Vec<ModelFileSpec>, ModelError> {
    entry
        .files
        .iter()
        .map(|f| {
            validate_relative_model_path(&f.path)?;
            let src = match f.from.as_deref() {
                Some(from_name) => *by_name.get(from_name).ok_or_else(|| {
                    ModelError::Manifest(format!("file '{}' references unknown source model '{from_name}'", f.path))
                })?,
                None => entry,
            };
            Ok(ModelFileSpec {
                path: f.path.clone(),
                remote_path: f.remote_path.clone().unwrap_or_else(|| f.path.clone()),
                source_repo: src.repo.clone(),
                source_revision: src.revision.clone(),
                size: f.size,
                sha256: f.sha256.to_ascii_lowercase(),
            })
        })
        .collect()
}

pub fn is_safe_model_id(model_id: &str) -> bool {
    !model_id.is_empty()
        && model_id.len() <= 96
        && !model_id.starts_with('.')
        && !model_id.contains("..")
        && model_id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn validate_relative_model_path(rel: &str) -> Result<(), ModelError> {
    let path = Path::new(rel);
    if rel.trim().is_empty()
        || rel.starts_with(['/', '\\'])
        || rel.contains('\\')
        || path.is_absolute()
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(ModelError::UnsafePath(rel.into()));
    }
    Ok(())
}

pub fn default_models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

pub fn scan_installed_models(models_dir: &Path, override_manifest: Option<&Path>) -> Result<Vec<InstalledModelStatus>, ModelError> {
    Ok(load_curated_catalog(override_manifest)?
        .into_iter()
        .map(|spec| inspect_model_on_disk(models_dir, spec))
        .collect())
}

pub fn installed_model_dir(models_dir: &Path, spec: &CatalogModelSpec) -> PathBuf {
    let primary = models_dir.join(&spec.id);
    let fallback = models_dir.join(&spec.manifest_name);
    if !primary.is_dir() && fallback.is_dir() { fallback } else { primary }
}

fn verify_all_files(dir: &Path, files: &[ModelFileSpec]) -> Result<(), ModelError> {
    for file in files {
        if !verify_file_sha256(&dir.join(&file.path), &file.sha256, file.size)? {
            return Err(ModelError::ModifiedModel(file.path.clone()));
        }
    }
    Ok(())
}

pub fn verify_installed_model(models_dir: &Path, spec: &CatalogModelSpec) -> Result<(), ModelError> {
    verify_all_files(&installed_model_dir(models_dir, spec), &spec.files)
}

fn adapter_path(models_dir: &Path, spec: &AdapterSpec) -> PathBuf {
    models_dir.join(&spec.id).join(&spec.file.path)
}

pub fn inspect_adapter_on_disk(models_dir: &Path, spec: AdapterSpec) -> AdapterStatus {
    let path = adapter_path(models_dir, &spec);
    let partial = fs::metadata(part_file_path(&path)).map_or(0, |m| m.len());
    let whole = fs::metadata(&path).ok().filter(|m| m.is_file()).map_or(0, |m| m.len());
    AdapterStatus { installed: whole == spec.file.size, downloaded_bytes: whole.saturating_add(partial), spec }
}

pub fn verify_adapter(models_dir: &Path, spec: &AdapterSpec) -> Result<PathBuf, ModelError> {
    let path = adapter_path(models_dir, spec);
    if verify_file_sha256(&path, &spec.file.sha256, spec.file.size)? {
        Ok(path)
    } else {
        Err(ModelError::ModifiedModel(spec.file.path.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewordingModelSpec {
    pub name: String,
    pub label: String,
    pub total_bytes: u64,
    pub cloak_memory_gib: u64,
    pub context_tokens: u32,
    pub files: Vec<ModelFileSpec>,
    pub chat_template_kwargs: String,
    weights: String,
    grammar: (String, String),
}

impl RewordingModelSpec {
    pub fn dir(&self, models_dir: &Path) -> PathBuf { models_dir.join(&self.name) }

    pub fn pins_grammar(&self, file: &str, grammar: &str) -> bool {
        self.grammar.0 == file && hex::encode(Sha256::digest(grammar.as_bytes())) == self.grammar.1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewordingModelStatus {
    pub installed: bool,
    pub downloaded_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewordingTier {
    Standard,
    Compact,
}

impl RewordingTier {
    pub const fn recommended(system_ram_gib: Option<u64>, prefer_compact: bool) -> Self {
        match (prefer_compact, system_ram_gib) {
            (true, _) => Self::Compact,
            (false, Some(ram)) if ram <= 16 => Self::Compact,
            _ => Self::Standard,
        }
    }
}

pub fn rewording_model_for_tier(tier: RewordingTier) -> Result<RewordingModelSpec, ModelError> {
    #[derive(Deserialize)]
    struct Release { model: String, cloak_memory_gib: u64 }
    let release: Release = serde_json::from_str(include_str!("../../../../app/release.json"))
        .map_err(|e| ModelError::Manifest(e.to_string()))?;
    let (target_name, fallback_label, fallback_ctx, memory_gib) = match tier {
        RewordingTier::Standard => (release.model.as_str(), None, None, release.cloak_memory_gib),
        RewordingTier::Compact => ("standin-gguf-grammar", Some("Qwen 3.5 Compact Rewriter (2B Q4)".into()), Some(8192u32), 4u64),
    };
    let manifest: RawManifest =
        serde_json::from_str(EMBEDDED_MODELS_JSON).map_err(|e| ModelError::Manifest(e.to_string()))?;
    let by_name: HashMap<&str, &RawManifestModel> =
        manifest.models.iter().map(|m| (m.name.as_str(), m)).collect();
    let incomplete = || ModelError::Manifest(format!("rewording model '{target_name}' is incomplete"));
    let entry = by_name.get(target_name).ok_or_else(|| ModelError::NotFound(target_name.into()))?;
    let grammar = entry.grammar.as_ref().ok_or_else(incomplete)?;
    let answers = entry.answers.as_ref();
    let label = answers.and_then(|a| a.label.clone()).or(fallback_label).ok_or_else(incomplete)?;
    let context_tokens = answers.and_then(|a| a.context_tokens).or(fallback_ctx).ok_or_else(incomplete)?;
    let files = resolve_manifest_files(entry, &by_name)?;
    let weights = files.iter().find(|f| f.is_weights_gguf()).ok_or_else(incomplete)?.path.clone();
    Ok(RewordingModelSpec {
        name: entry.name.clone(),
        label,
        total_bytes: files.iter().map(|f| f.size).sum(),
        cloak_memory_gib: memory_gib,
        context_tokens,
        chat_template_kwargs: serde_json::Value::Object(entry.chat_template_context.clone()).to_string(),
        weights,
        grammar: (grammar.file.clone(), grammar.sha256.to_ascii_lowercase()),
        files,
    })
}

pub fn rewording_model() -> Result<RewordingModelSpec, ModelError> {
    rewording_model_for_tier(RewordingTier::Standard)
}

pub fn inspect_rewording_model(models_dir: &Path, spec: &RewordingModelSpec) -> RewordingModelStatus {
    let dir = spec.dir(models_dir);
    let mut status = RewordingModelStatus { installed: true, downloaded_bytes: 0 };
    for file in &spec.files {
        let path = dir.join(&file.path);
        let done = if fs::metadata(&path).ok().filter(|m| m.is_file()).is_some_and(|m| m.len() == file.size) {
            file.size
        } else {
            status.installed = false;
            fs::metadata(part_file_path(&path)).map_or(0, |m| m.len().min(file.size))
        };
        status.downloaded_bytes = status.downloaded_bytes.saturating_add(done);
    }
    status
}

pub fn verify_rewording_model(models_dir: &Path, spec: &RewordingModelSpec) -> Result<PathBuf, ModelError> {
    let dir = spec.dir(models_dir);
    verify_all_files(&dir, &spec.files)?;
    Ok(dir.join(&spec.weights))
}

pub fn inspect_model_on_disk(models_dir: &Path, spec: CatalogModelSpec) -> InstalledModelStatus {
    let unfiltered = spec.unfiltered_lora.clone().map(|a| inspect_adapter_on_disk(models_dir, a));
    let model_dir = installed_model_dir(models_dir, &spec);
    let (mut installed_bytes, mut partial_bytes) = (0u64, 0u64);
    let mut all_present = !spec.files.is_empty();
    let (mut weights_path, mut mmproj_path) = (None, None);

    for file in &spec.files {
        let candidate = model_dir.join(&file.path);
        if let Ok(meta) = fs::metadata(part_file_path(&candidate)) {
            partial_bytes = partial_bytes.saturating_add(meta.len());
        }
        match fs::metadata(&candidate) {
            Ok(meta) if meta.is_file() => {
                installed_bytes = installed_bytes.saturating_add(meta.len());
                if file.size > 0 && meta.len() != file.size {
                    all_present = false;
                }
                if file.is_weights_gguf() && weights_path.is_none() {
                    weights_path = Some(candidate);
                } else if file.is_mmproj() && mmproj_path.is_none() {
                    mmproj_path = Some(candidate);
                }
            }
            _ => all_present = false,
        }
    }
    InstalledModelStatus {
        spec,
        installed: all_present,
        installed_bytes,
        partial_bytes,
        weights_path: all_present.then_some(weights_path).flatten(),
        mmproj_path: all_present.then_some(mmproj_path).flatten(),
        unfiltered,
    }
}

pub async fn download_model_files<F: FnMut(ModelDownloadProgress)>(
    models_dir: &Path,
    spec: &CatalogModelSpec,
    progress_cb: F,
) -> Result<InstalledModelStatus, ModelError> {
    download_model_files_from_base(models_dir, spec, DEFAULT_HUGGINGFACE_BASE_URL, &local_weight_search_roots(models_dir), progress_cb).await
}

pub async fn download_model_files_from_base<F: FnMut(ModelDownloadProgress)>(
    models_dir: &Path,
    spec: &CatalogModelSpec,
    base_url: &str,
    reuse_roots: &[PathBuf],
    progress_cb: F,
) -> Result<InstalledModelStatus, ModelError> {
    download_files_from_base(models_dir, &spec.id, &spec.files, base_url, reuse_roots, progress_cb).await?;
    Ok(inspect_model_on_disk(models_dir, spec.clone()))
}

pub async fn download_files<F: FnMut(ModelDownloadProgress)>(
    models_dir: &Path,
    id: &str,
    files: &[ModelFileSpec],
    progress_cb: F,
) -> Result<(), ModelError> {
    download_files_from_base(models_dir, id, files, DEFAULT_HUGGINGFACE_BASE_URL, &local_weight_search_roots(models_dir), progress_cb).await
}

async fn download_files_from_base<F: FnMut(ModelDownloadProgress)>(
    models_dir: &Path,
    id: &str,
    files: &[ModelFileSpec],
    base_url: &str,
    reuse_roots: &[PathBuf],
    mut progress_cb: F,
) -> Result<(), ModelError> {
    if !is_safe_model_id(id) {
        return Err(ModelError::UnsafePath(id.into()));
    }
    let target_dir = models_dir.join(id);
    make_owner_only_dir(&target_dir)?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .user_agent("curl/8.7.1")
        .build()
        .map_err(|e| ModelError::Download { path: id.into(), detail: e.to_string() })?;

    let total_files = files.len();
    let overall_total_bytes: u64 = files.iter().map(|f| f.size).sum();
    let mut completed_bytes: u64 = 0;

    for (idx, file) in files.iter().enumerate() {
        validate_relative_model_path(&file.path)?;
        let dest = target_dir.join(&file.path);
        if let Some(parent) = dest.parent() {
            make_owner_only_dir(parent)?;
        }
        let in_place = dest.is_file() && verify_file_sha256(&dest, &file.sha256, file.size).unwrap_or(false);
        let reused = !in_place && reuse_local_copy(file, &dest, reuse_roots).await;
        let part_path = part_file_path(&dest);
        if in_place || reused {
            if reused {
                let _ = fs::remove_file(&part_path);
            }
            completed_bytes = completed_bytes.saturating_add(file.size);
            progress_cb(ModelDownloadProgress {
                model_id: id.into(), file_path: file.path.clone(), file_index: idx, total_files,
                file_bytes_downloaded: file.size, file_total_bytes: file.size,
                overall_bytes_downloaded: completed_bytes, overall_total_bytes, reused,
            });
            continue;
        }
        let downloaded = stream_verified_file(
            &client, &file.download_url(base_url), &part_path, file, id, idx, total_files,
            completed_bytes, overall_total_bytes, &mut progress_cb,
        ).await?;
        set_owner_only_file_permissions(&part_path)?;
        #[cfg(windows)]
        if dest.exists() { let _ = fs::remove_file(&dest); }
        fs::rename(&part_path, &dest)?;
        completed_bytes = completed_bytes.saturating_add(downloaded);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn stream_verified_file<F: FnMut(ModelDownloadProgress)>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    file: &ModelFileSpec,
    model_id: &str,
    file_index: usize,
    total_files: usize,
    completed_before: u64,
    overall_total_bytes: u64,
    progress_cb: &mut F,
) -> Result<u64, ModelError> {
    let progress = |downloaded: u64| ModelDownloadProgress {
        model_id: model_id.into(), file_path: file.path.clone(), file_index, total_files,
        file_bytes_downloaded: downloaded, file_total_bytes: file.size.max(downloaded),
        overall_bytes_downloaded: completed_before.saturating_add(downloaded),
        overall_total_bytes: overall_total_bytes.max(completed_before.saturating_add(downloaded)),
        reused: false,
    };
    let mut hasher = Sha256::new();
    let mut downloaded = hash_partial_file(part_path, file.size, &mut hasher)?;
    if downloaded > 0 {
        progress_cb(progress(downloaded));
    }

    if file.size == 0 || downloaded < file.size {
        let mut req = client.get(url);
        if downloaded > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={downloaded}-"));
        }
        let mut resp = req.send().await.map_err(|e| ModelError::Download { path: file.path.clone(), detail: e.to_string() })?;
        if !resp.status().is_success() {
            return Err(ModelError::Download { path: file.path.clone(), detail: format!("HTTP {}", resp.status()) });
        }
        let mut out = if downloaded > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            fs::OpenOptions::new().append(true).open(part_path)?
        } else {
            hasher = Sha256::new();
            downloaded = 0;
            File::create(part_path)?
        };
        while let Some(chunk) = resp.chunk().await.map_err(|e| ModelError::Download { path: file.path.clone(), detail: e.to_string() })? {
            out.write_all(&chunk)?;
            hasher.update(&chunk);
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            progress_cb(progress(downloaded));
        }
        out.flush()?;
        out.sync_all()?;
    }

    let digest_hex = hex::encode(hasher.finalize());
    let expected = file.sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || digest_hex != expected {
        let _ = fs::remove_file(part_path);
        return Err(ModelError::ChecksumMismatch { path: file.path.clone(), expected, actual: digest_hex });
    }
    if file.size > 0 && downloaded != file.size {
        let _ = fs::remove_file(part_path);
        return Err(ModelError::Download {
            path: file.path.clone(),
            detail: format!("downloaded byte count mismatch: expected {}, got {downloaded}", file.size),
        });
    }
    Ok(downloaded)
}

fn hash_partial_file(part_path: &Path, expected_size: u64, hasher: &mut Sha256) -> io::Result<u64> {
    let Ok(mut part) = File::open(part_path) else { return Ok(0) };
    let len = part.metadata()?.len();
    if expected_size == 0 || len > expected_size {
        return Ok(0);
    }
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = part.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(len)
}

fn local_weight_search_roots(models_dir: &Path) -> Vec<PathBuf> {
    let mut roots = user_home_dir()
        .map(|h| vec![h.join(".cache/huggingface/hub"), h.join(".lmstudio/models"), h.join(".ollama/models/blobs")])
        .unwrap_or_default();
    roots.push(models_dir.to_path_buf());
    roots
}

const REUSE_WALK_LIMIT: usize = 4_000;

async fn reuse_local_copy(file: &ModelFileSpec, dest: &Path, roots: &[PathBuf]) -> bool {
    let (file, dest, roots) = (file.clone(), dest.to_path_buf(), roots.to_vec());
    tokio::task::spawn_blocking(move || copy_verified_local_file(&file, &dest, &roots))
        .await
        .unwrap_or(false)
}

fn copy_verified_local_file(file: &ModelFileSpec, dest: &Path, roots: &[PathBuf]) -> bool {
    if file.size == 0 {
        return false;
    }
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else { return false };
    for candidate in find_reuse_candidates(file, roots, dest) {
        if !verify_file_sha256(&candidate, &file.sha256, file.size).unwrap_or(false) {
            continue;
        }
        let temp = parent.join(format!(".{}.{}.clone", name.to_string_lossy(), uuid::Uuid::new_v4()));
        if fs::copy(&candidate, &temp).is_ok()
            && set_owner_only_file_permissions(&temp).is_ok()
            && verify_file_sha256(&temp, &file.sha256, file.size).unwrap_or(false)
            && fs::rename(&temp, dest).is_ok()
        {
            return true;
        }
        let _ = fs::remove_file(&temp);
    }
    false
}

fn find_reuse_candidates(file: &ModelFileSpec, roots: &[PathBuf], dest: &Path) -> Vec<PathBuf> {
    let hash_name = file.sha256.trim().to_ascii_lowercase();
    let blob_name = format!("sha256-{hash_name}");
    let own_name = Path::new(&file.path).file_name();
    let is_candidate = |p: &Path| {
        p != dest && fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file() && m.len() == file.size)
    };
    let mut found = Vec::new();
    for root in roots {
        for direct in [root.join(&blob_name), root.join(&hash_name)] {
            if is_candidate(&direct) && !found.contains(&direct) {
                found.push(direct);
            }
        }
        let (mut visited, mut pending) = (0usize, vec![root.clone()]);
        'walk: while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                visited += 1;
                if visited > REUSE_WALK_LIMIT { break 'walk; }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else { continue };
                if kind.is_dir() {
                    pending.push(path);
                } else if kind.is_file() && is_candidate(&path) && !found.contains(&path) {
                    let name = path.file_name();
                    if name == Some(OsStr::new(&blob_name)) || name == Some(OsStr::new(&hash_name)) || name == own_name {
                        found.insert(0, path);
                    } else {
                        found.push(path);
                    }
                }
            }
        }
    }
    found
}

fn part_file_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

fn verify_file_sha256(path: &Path, expected_hex: &str, expected_size: u64) -> io::Result<bool> {
    let meta = fs::metadata(path)?;
    let expected = expected_hex.trim().to_ascii_lowercase();
    if !meta.is_file() || (expected_size > 0 && meta.len() != expected_size) || expected.len() != 64 {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()) == expected)
}

pub fn delete_model_files(models_dir: &Path, model_id: &str) -> Result<bool, ModelError> {
    if !is_safe_model_id(model_id) {
        return Err(ModelError::UnsafePath(model_id.into()));
    }
    let dir = models_dir.join(model_id);
    if !dir.exists() {
        return Ok(false);
    }
    fs::remove_dir_all(&dir)?;
    Ok(true)
}

pub fn detect_gpu_backend() -> GpuBackend {
    #[cfg(target_os = "macos")]
    { if cfg!(target_arch = "aarch64") { GpuBackend::Metal } else { GpuBackend::CpuAvx2 } }
    #[cfg(windows)]
    {
        if probe_windows_dll("nvcuda.dll") { GpuBackend::Cuda }
        else if probe_windows_dll("vulkan-1.dll") { GpuBackend::Vulkan }
        else { default_cpu_backend() }
    }
    #[cfg(target_os = "linux")]
    {
        detect_linux_gpu_from_paths(
            Path::new("/dev/nvidiactl"),
            Path::new("/dev/kfd"),
            Path::new("/dev/dri"),
            &[Path::new("/usr/share/vulkan/icd.d"), Path::new("/etc/vulkan/icd.d"), Path::new("/usr/local/share/vulkan/icd.d")],
            default_cpu_backend(),
        )
    }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    { default_cpu_backend() }
}

pub fn detect_linux_gpu_from_paths(
    nvidia_ctl: &Path,
    rocm_kfd: &Path,
    dri_dir: &Path,
    vulkan_icd_dirs: &[&Path],
    cpu_fallback: GpuBackend,
) -> GpuBackend {
    if nvidia_ctl.exists() { return GpuBackend::Cuda; }
    if rocm_kfd.exists() { return GpuBackend::Rocm; }
    let has_render = fs::read_dir(dri_dir)
        .ok()
        .is_some_and(|e| e.flatten().any(|f| f.file_name().to_str().is_some_and(|n| n.starts_with("renderD"))));
    let has_hw_icd = vulkan_icd_dirs.iter().any(|dir| {
        fs::read_dir(dir).ok().is_some_and(|entries| {
            entries.flatten().any(|e| {
                e.file_name().to_str().map(str::to_ascii_lowercase).is_some_and(|n| {
                    n.ends_with(".json") && !["lvp", "lavapipe", "llvmpipe", "swiftshader"].iter().any(|sw| n.contains(sw))
                })
            })
        })
    });
    if has_render && has_hw_icd { GpuBackend::Vulkan } else { cpu_fallback }
}

pub fn detect_linux_vram_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    { detect_linux_vram_bytes_in(Path::new("/sys/class/drm")) }
    #[cfg(not(target_os = "linux"))]
    { None }
}

pub fn detect_linux_vram_bytes_in(drm_sysfs_dir: &Path) -> Option<u64> {
    fs::read_dir(drm_sysfs_dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("card") && !n.contains('-')))
        .filter_map(|e| fs::read_to_string(e.path().join("device/mem_info_vram_total")).ok()?.trim().parse::<u64>().ok())
        .filter(|&b| b > 0)
        .max()
}

pub fn detect_system_memory_gib() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
        let mut kib = 0u64;
        (unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 && kib > 0).then_some(kib / (1024 * 1024))
    }
    #[cfg(target_os = "linux")]
    {
        let content = fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = content.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb / (1024 * 1024))
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok()).flatten().map(|b| b / (1024 * 1024 * 1024))
    }
}

#[cfg(windows)]
fn probe_windows_dll(name: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let wide: Vec<u16> = OsStr::new(name).encode_wide().chain([0]).collect();
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() { return false; }
    unsafe { FreeLibrary(handle); }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn embedded_manifest_exposes_curated_models_with_pinned_digests() {
        let catalog = load_curated_catalog(None).expect("embedded manifest must parse");
        assert_eq!(catalog.len(), 8);
        let ids: Vec<&str> = catalog.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["inkling-2-mini-2.6", "inkling-2-mini-2.4", "smollm2-360m-instruct", "qwen3-4b", "qwen35-4b", "qwen38-27b", "inkling-mini-cyber-iq4", "inkling-mini-cyber-q6k"]);

        let inkling26 = &catalog[0];
        assert!(inkling26.role == ModelRole::Everyday && inkling26.is_gguf && inkling26.has_mmproj && inkling26.revision.len() == 40);
        let template = inkling26.files.iter().find(|f| f.path == "chat_template.jinja").expect("chat_template.jinja");
        assert_eq!((template.source_repo.as_str(), template.sha256.len()), ("thinkingmachines/Inkling-2-Mini", 64));

        let cyber_iq4 = find_curated_model("inkling-mini-cyber-iq4", None).unwrap();
        assert!(cyber_iq4.role == ModelRole::MoreModels && cyber_iq4.is_gguf && cyber_iq4.has_mmproj);
        assert_eq!(find_curated_model("inkling-mini-ora-2.6bpw", None).unwrap().id, "inkling-2-mini-2.6");
    }

    async fn spawn_mock_file_server(payload: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = payload.clone();
                tokio::spawn(async move {
                    let _ = sock.read(&mut [0u8; 1024]).await;
                    let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn download_verifies_sha256_atomically_and_fails_closed_on_mismatch() {
        let payload = b"cloak-gguf-test-weights-payload-v0.6.4".to_vec();
        let expected_sha = hex::encode(Sha256::digest(&payload));
        let base_url = spawn_mock_file_server(payload.clone()).await;

        let spec = CatalogModelSpec {
            id: "test-model-gguf".into(), manifest_name: "test-model-gguf".into(), display_name: "Test Model".into(),
            role: ModelRole::Everyday, role_title: "Everyday".into(), summary: "test".into(),
            repo: "regent/test".into(), revision: "deadbeef".into(), license: "apache-2.0".into(),
            engine: "llama.cpp".into(), is_gguf: true, has_mmproj: false, total_bytes: payload.len() as u64,
            memory_gib: 1.0, context_tokens: 4096, unfiltered_lora: None,
            files: vec![ModelFileSpec {
                path: "weights.gguf".into(), remote_path: "weights.gguf".into(),
                source_repo: "regent/test".into(), source_revision: "deadbeef".into(),
                size: payload.len() as u64, sha256: expected_sha,
            }],
        };

        let dir = tempfile::tempdir().unwrap();
        let mut updates = Vec::new();
        let status = download_model_files_from_base(dir.path(), &spec, &base_url, &[], |p| updates.push(p)).await.unwrap();
        assert!(status.installed && status.installed_bytes == payload.len() as u64 && status.weights_path.is_some() && !updates.is_empty());
        assert!(!dir.path().join("test-model-gguf/weights.gguf.part").exists());

        let mut bad = spec.clone();
        bad.id = "tampered-model".into();
        bad.files[0].sha256 = "0".repeat(64);
        assert!(matches!(download_model_files_from_base(dir.path(), &bad, &base_url, &[], |_| {}).await, Err(ModelError::ChecksumMismatch { .. })));
        assert!(!dir.path().join("tampered-model/weights.gguf").exists() && !dir.path().join("tampered-model/weights.gguf.part").exists());

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let no_network = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let cache = tempfile::tempdir().unwrap();
        let roots = [cache.path().to_path_buf()];
        let mut other = payload.clone();
        other[0] ^= 1;
        fs::write(cache.path().join("weights.gguf"), &other).unwrap();
        let mut copied = CatalogModelSpec { id: "not-copied".into(), ..spec.clone() };
        assert!(matches!(download_model_files_from_base(dir.path(), &copied, &no_network, &roots, |_| {}).await, Err(ModelError::Download { .. })));
        assert!(!dir.path().join("not-copied/weights.gguf").exists());

        let blobs = cache.path().join("blobs");
        fs::create_dir(&blobs).unwrap();
        fs::write(blobs.join(&spec.files[0].sha256), &payload).unwrap();
        copied.id = "copied".into();
        let mut copied_updates = Vec::new();
        let status = download_model_files_from_base(dir.path(), &copied, &no_network, &roots, |p| copied_updates.push(p)).await.unwrap();
        assert!(status.installed && copied_updates.iter().all(|p| p.reused));
        assert_eq!(fs::read(dir.path().join("copied/weights.gguf")).unwrap(), payload);

        assert!(delete_model_files(dir.path(), "test-model-gguf").unwrap());
        assert!(!dir.path().join("test-model-gguf").exists());
        assert!(matches!(delete_model_files(dir.path(), "../escape"), Err(ModelError::UnsafePath(_))));
    }

    #[test]
    fn linux_gpu_and_vram_detection_handles_cuda_rocm_vulkan_and_arm64_cpu() {
        assert!(!GpuBackend::CpuArm64.is_gpu_accelerated() && GpuBackend::CpuArm64.label() == "CPU (ARM64)");
        assert!(GpuBackend::Rocm.is_gpu_accelerated() && GpuBackend::Rocm.label() == "ROCm");

        let root = tempfile::tempdir().unwrap();
        let (nvidia, kfd, dri, icd) = (root.path().join("nvidiactl"), root.path().join("kfd"), root.path().join("dri"), root.path().join("icd.d"));
        fs::create_dir_all(&dri).unwrap();
        fs::create_dir_all(&icd).unwrap();

        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuArm64), GpuBackend::CpuArm64);
        fs::write(dri.join("renderD128"), b"").unwrap();
        fs::write(icd.join("lvp_icd.x86_64.json"), b"{}").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::CpuAvx2);
        fs::write(icd.join("radeon_icd.x86_64.json"), b"{}").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::Vulkan);
        fs::write(&kfd, b"").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::Rocm);
        fs::write(&nvidia, b"").unwrap();
        assert_eq!(detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2), GpuBackend::Cuda);

        let drm = root.path().join("drm");
        for (card, bytes) in [("card0/device", "8589934592\n"), ("card1/device", "25769803776\n")] {
            fs::create_dir_all(drm.join(card)).unwrap();
            fs::write(drm.join(card).join("mem_info_vram_total"), bytes).unwrap();
        }
        assert_eq!(detect_linux_vram_bytes_in(&drm), Some(25_769_803_776));
    }
}
