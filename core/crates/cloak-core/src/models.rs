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

/// Embedded Cloak model provenance manifest shared with macOS (`reference/models.json`).
const EMBEDDED_MODELS_JSON: &str = include_str!("../../../../reference/models.json");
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
    ChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },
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

/// Returns the architecture-appropriate CPU-only backend (`CpuArm64` on `aarch64`, `CpuAvx2` elsewhere).
pub const fn default_cpu_backend() -> GpuBackend {
    #[cfg(target_arch = "aarch64")]
    {
        GpuBackend::CpuArm64
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        GpuBackend::CpuAvx2
    }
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
        let base = base_url.trim_end_matches('/');
        format!(
            "{base}/{}/resolve/{}/{}",
            self.source_repo, self.source_revision, self.remote_path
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
    /// The optional adapter that takes the model's refusals away (the Mac's `unfilteredLora`).
    pub unfiltered_lora: Option<AdapterSpec>,
}

/// A LoRA adapter a model can load: one pinned file, kept in `<models_dir>/<id>/`
/// (the Mac's `Manifest.Model.Adapter`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterSpec {
    pub id: String,
    pub repo: String,
    pub file: ModelFileSpec,
}

/// An adapter on this PC: whole, or the bytes a paused download left for Continue.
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
    /// Bytes of paused or interrupted downloads (`<file>.part`) that Continue picks up.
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
    /// The file came from a verified copy already on this computer, not from the network.
    pub reused: bool,
}

#[derive(Debug, Deserialize)]
struct RawManifest {
    models: Vec<RawManifestModel>,
}

#[derive(Debug, Deserialize)]
struct RawManifestModel {
    name: String,
    #[serde(default)]
    role: String,
    repo: String,
    revision: String,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    total_bytes: u64,
    #[serde(default)]
    answers: Option<RawAnswers>,
    #[serde(default)]
    files: Vec<RawManifestFile>,
    #[serde(default)]
    unfiltered_lora: Option<String>,
    #[serde(default)]
    chat_template_context: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    grammar: Option<RawGrammar>,
}

/// The reply grammar a model decodes under, by file name and SHA-256 (the Mac's `Pin.grammar`).
#[derive(Debug, Deserialize)]
struct RawGrammar {
    file: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct RawAnswers {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    memory_gib: Option<f64>,
    #[serde(default)]
    context_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawManifestFile {
    path: String,
    #[serde(default)]
    remote_path: Option<String>,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    from: Option<String>,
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

const CURATED_WINDOWS_CATALOG: &[CuratedMapping] = &[
    CuratedMapping {
        id: "inkling-2-mini-2.6",
        manifest_name: "inkling-mini-ora-2.6bpw",
        display_name: "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)",
        role: ModelRole::Everyday,
        summary: "9.1 GB mixed-sensitivity GGUF + BF16 vision projector for everyday chat & local docs (16 GB+ RAM).",
        default_memory_gib: 9.5,
        default_context: 19_456,
    },
    CuratedMapping {
        id: "inkling-2-mini-2.4",
        manifest_name: "inkling-mini-ora-2.4bpw",
        display_name: "Inkling 2 Mini (Ultra-Compact + Vision · Ora 2.4bpw)",
        role: ModelRole::Everyday,
        summary: "8.4 GB ultra-compact vision GGUF + BF16 projector keeping maximum RAM headroom on 16 GB PCs.",
        default_memory_gib: 8.9,
        default_context: 19_456,
    },
    CuratedMapping {
        id: "smollm2-360m-instruct",
        manifest_name: "smollm2-360m-instruct",
        display_name: "SmolLM2 360M Instruct",
        role: ModelRole::FastSmall,
        summary: "A small model for short offline chats. Choose Qwen3 4B for Library questions.",
        default_memory_gib: 1.0,
        default_context: 4_096,
    },
    CuratedMapping {
        id: "qwen3-4b",
        manifest_name: "qwen3-4b",
        display_name: "Qwen3 4B",
        role: ModelRole::FastSmall,
        summary: "Ask questions about your Library or chat offline after downloading the model.",
        default_memory_gib: 4.0,
        default_context: 4_096,
    },
    CuratedMapping {
        id: "qwen35-4b",
        manifest_name: "qwen35-4b-vmlx",
        display_name: "Qwen 3.5 4B (Fast + Vision)",
        role: ModelRole::FastSmall,
        summary: "Compact 3.1 GB multimodal model for quick replies, summaries, and tight-memory systems (8 GB+ RAM).",
        default_memory_gib: 4.2,
        default_context: 32_768,
    },
    CuratedMapping {
        id: "qwen38-27b",
        manifest_name: "qwen38-27b-vmlx",
        display_name: "Qwen 3.8 27B (Coding + Vision)",
        role: ModelRole::CodingTools,
        summary: "Flagship 27B coding, tool-calling, and vision checkpoint for high-memory workstations (32 GB+ RAM).",
        default_memory_gib: 26.0,
        default_context: 32_768,
    },
    CuratedMapping {
        id: "inkling-mini-cyber-iq4",
        manifest_name: "inkling-mini-cyber-iq4",
        display_name: "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)",
        role: ModelRole::MoreModels,
        summary: "Opt-in cybersecurity & CVE triage GGUF specialist + F16 mmproj vision projector (24 GB+ VRAM / 32 GB RAM).",
        default_memory_gib: 19.0,
        default_context: 19_456,
    },
    CuratedMapping {
        id: "inkling-mini-cyber-q6k",
        manifest_name: "inkling-mini-cyber-q6k",
        display_name: "Inkling 2 Mini Cyber (High Precision · Q6_K)",
        role: ModelRole::MoreModels,
        summary: "Higher-precision Q6_K cybersecurity GGUF specialist + F16 mmproj vision projector (32 GB+ VRAM / 36 GB+ RAM).",
        default_memory_gib: 26.0,
        default_context: 19_456,
    },
];

/// Parses the curated Windows local model catalog from an optional runtime `models.json`
/// override path, falling back cleanly to the compile-time embedded `reference/models.json`.
pub fn load_curated_catalog(override_path: Option<&Path>) -> Result<Vec<CatalogModelSpec>, ModelError> {
    let raw_str = match override_path {
        Some(path) if path.is_file() => fs::read_to_string(path)?,
        _ => EMBEDDED_MODELS_JSON.to_string(),
    };
    parse_curated_catalog_json(&raw_str)
}

/// Parses the curated catalog from a `models.json` JSON string.
pub fn parse_curated_catalog_json(json_str: &str) -> Result<Vec<CatalogModelSpec>, ModelError> {
    let mut manifest: RawManifest =
        serde_json::from_str(json_str).map_err(|e| ModelError::Manifest(e.to_string()))?;
    let windows: RawManifest = serde_json::from_str(include_str!("../../../../reference/windows-models.json"))
        .map_err(|e| ModelError::Manifest(e.to_string()))?;
    manifest.models.extend(windows.models);
    let by_name: HashMap<&str, &RawManifestModel> = manifest
        .models
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();

    let mut out = Vec::with_capacity(CURATED_WINDOWS_CATALOG.len());
    for curated in CURATED_WINDOWS_CATALOG {
        let Some(entry) = by_name.get(curated.manifest_name) else {
            return Err(ModelError::Manifest(format!(
                "missing curated manifest entry '{}'",
                curated.manifest_name
            )));
        };
        let files = resolve_manifest_files(entry, &by_name)?;
        let is_gguf = files.iter().any(ModelFileSpec::is_weights_gguf);
        let has_mmproj = files.iter().any(ModelFileSpec::is_mmproj);
        let computed_bytes: u64 = files.iter().map(|f| f.size).sum();
        let total_bytes = if entry.total_bytes > 0 {
            entry.total_bytes
        } else {
            computed_bytes
        };
        let answers = entry.answers.as_ref();
        let display_name = answers
            .and_then(|a| a.label.clone())
            .unwrap_or_else(|| curated.display_name.to_string());
        let memory_gib = answers
            .and_then(|a| a.memory_gib)
            .unwrap_or(curated.default_memory_gib);
        let context_tokens = answers
            .and_then(|a| a.context_tokens)
            .unwrap_or(curated.default_context);
        let engine = entry.engine.clone().unwrap_or_else(|| {
            if is_gguf {
                "llama.cpp".to_string()
            } else {
                "mlx".to_string()
            }
        });
        let summary = if curated.summary.is_empty() {
            entry.role.clone()
        } else {
            curated.summary.to_string()
        };
        let unfiltered_lora = entry
            .unfiltered_lora
            .as_deref()
            .map(|name| resolve_adapter(name, &by_name))
            .transpose()?;

        out.push(CatalogModelSpec {
            id: curated.id.to_string(),
            manifest_name: entry.name.clone(),
            display_name,
            role: curated.role,
            role_title: curated.role.title().to_string(),
            summary,
            repo: entry.repo.clone(),
            revision: entry.revision.clone(),
            license: entry
                .license
                .clone()
                .unwrap_or_else(|| "apache-2.0".to_string()),
            engine,
            is_gguf,
            has_mmproj,
            total_bytes,
            memory_gib,
            context_tokens,
            files,
            unfiltered_lora,
        });
    }
    Ok(out)
}

/// The adapter named `name` in the manifest, with its one pinned file.
fn resolve_adapter(
    name: &str,
    by_name: &HashMap<&str, &RawManifestModel>,
) -> Result<AdapterSpec, ModelError> {
    let entry = by_name
        .get(name)
        .ok_or_else(|| ModelError::Manifest(format!("unknown adapter '{name}'")))?;
    let file = resolve_manifest_files(entry, by_name)?
        .into_iter()
        .next()
        .ok_or_else(|| ModelError::Manifest(format!("adapter '{name}' has no file")))?;
    Ok(AdapterSpec {
        id: entry.name.clone(),
        repo: entry.repo.clone(),
        file,
    })
}

/// Finds a curated model by either its short catalog ID (`inkling-2-mini-2.6`) or its
/// `reference/models.json` manifest name (`inkling-mini-ora-2.6bpw`).
pub fn find_curated_model(
    id_or_manifest_name: &str,
    override_path: Option<&Path>,
) -> Result<CatalogModelSpec, ModelError> {
    let needle = id_or_manifest_name.trim();
    let catalog = load_curated_catalog(override_path)?;
    catalog
        .into_iter()
        .find(|m| m.id == needle || m.manifest_name == needle)
        .ok_or_else(|| ModelError::NotFound(needle.to_string()))
}

fn resolve_manifest_files(
    entry: &RawManifestModel,
    by_name: &HashMap<&str, &RawManifestModel>,
) -> Result<Vec<ModelFileSpec>, ModelError> {
    let mut files = Vec::with_capacity(entry.files.len());
    for f in &entry.files {
        validate_relative_model_path(&f.path)?;
        let (source_repo, source_revision) = if let Some(from_name) = f.from.as_deref() {
            let parent = by_name.get(from_name).ok_or_else(|| {
                ModelError::Manifest(format!(
                    "file '{}' references unknown source model '{}'",
                    f.path, from_name
                ))
            })?;
            (parent.repo.clone(), parent.revision.clone())
        } else {
            (entry.repo.clone(), entry.revision.clone())
        };
        let remote_path = f.remote_path.clone().unwrap_or_else(|| f.path.clone());
        files.push(ModelFileSpec {
            path: f.path.clone(),
            remote_path,
            source_repo,
            source_revision,
            size: f.size,
            sha256: f.sha256.to_ascii_lowercase(),
        });
    }
    Ok(files)
}

pub fn is_safe_model_id(model_id: &str) -> bool {
    !model_id.is_empty()
        && model_id.len() <= 96
        && !model_id.starts_with('.')
        && !model_id.contains("..")
        && model_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn validate_relative_model_path(rel: &str) -> Result<(), ModelError> {
    if rel.trim().is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\\')
    {
        return Err(ModelError::UnsafePath(rel.to_string()));
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return Err(ModelError::UnsafePath(rel.to_string()));
    }
    for comp in path.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err(ModelError::UnsafePath(rel.to_string())),
        }
    }
    Ok(())
}

/// Default owner-only local models directory (`<data_dir>/models`).
pub fn default_models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

/// Scans `<models_dir>` for installation status of every curated model.
pub fn scan_installed_models(
    models_dir: &Path,
    override_manifest: Option<&Path>,
) -> Result<Vec<InstalledModelStatus>, ModelError> {
    let specs = load_curated_catalog(override_manifest)?;
    Ok(specs
        .into_iter()
        .map(|spec| inspect_model_on_disk(models_dir, spec))
        .collect())
}

/// The folder `spec`'s files sit in under `models_dir`.
pub fn installed_model_dir(models_dir: &Path, spec: &CatalogModelSpec) -> PathBuf {
    let primary_dir = models_dir.join(&spec.id);
    let fallback_dir = models_dir.join(&spec.manifest_name);
    if !primary_dir.is_dir() && fallback_dir.is_dir() {
        fallback_dir
    } else {
        primary_dir
    }
}

/// Recheck every pinned file before starting a downloaded model, including its vision projector.
pub fn verify_installed_model(models_dir: &Path, spec: &CatalogModelSpec) -> Result<(), ModelError> {
    let dir = installed_model_dir(models_dir, spec);
    for file in &spec.files {
        if !verify_file_sha256(&dir.join(&file.path), &file.sha256, file.size)? {
            return Err(ModelError::ModifiedModel(file.path.clone()));
        }
    }
    Ok(())
}

/// Where `spec`'s adapter file sits once downloaded.
fn adapter_path(models_dir: &Path, spec: &AdapterSpec) -> PathBuf {
    models_dir.join(&spec.id).join(&spec.file.path)
}

/// What of `spec`'s adapter is on this PC; it counts as installed once its whole file is there,
/// and its SHA-256 is checked when a model loads it ([`verify_adapter`]).
pub fn inspect_adapter_on_disk(models_dir: &Path, spec: AdapterSpec) -> AdapterStatus {
    let path = adapter_path(models_dir, &spec);
    let partial = fs::metadata(part_file_path(&path)).map_or(0, |meta| meta.len());
    let whole = fs::metadata(&path)
        .ok()
        .filter(|meta| meta.is_file())
        .map_or(0, |meta| meta.len());
    AdapterStatus {
        installed: whole == spec.file.size,
        downloaded_bytes: whole.saturating_add(partial),
        spec,
    }
}

/// Rechecks the adapter's pinned SHA-256 before a model loads it, and answers its path.
pub fn verify_adapter(models_dir: &Path, spec: &AdapterSpec) -> Result<PathBuf, ModelError> {
    let path = adapter_path(models_dir, spec);
    if verify_file_sha256(&path, &spec.file.sha256, spec.file.size)? {
        Ok(path)
    } else {
        Err(ModelError::ModifiedModel(spec.file.path.clone()))
    }
}

/// The model that rewords a message before it goes to a cloud provider: `model` in
/// `app/release.json`, pinned in `reference/models.json` with its chat template settings and
/// reply grammar (the Mac's `Manifest.rewordingModel`). Its files sit in `<models_dir>/<name>/`.
#[derive(Debug, Clone, PartialEq)]
pub struct RewordingModelSpec {
    pub name: String,
    pub label: String,
    pub total_bytes: u64,
    /// The memory all of Cloak needs while it rewords: `cloak_memory_gib` in `app/release.json`
    /// (the Mac's `Manifest.cloakMemory`, which `Manifest.answerCheck` holds this model to).
    pub cloak_memory_gib: u64,
    pub context_tokens: u32,
    pub files: Vec<ModelFileSpec>,
    /// The pin's `chat_template_context` as one JSON object, for llama-server's
    /// `--chat-template-kwargs`.
    pub chat_template_kwargs: String,
    /// The weights file's path among `files`.
    weights: String,
    /// The pinned grammar's file name and SHA-256.
    grammar: (String, String),
}

impl RewordingModelSpec {
    /// The folder its files sit in.
    pub fn dir(&self, models_dir: &Path) -> PathBuf {
        models_dir.join(&self.name)
    }

    /// Whether `grammar`, named `file`, is the grammar this model pins, byte for byte.
    pub fn pins_grammar(&self, file: &str, grammar: &str) -> bool {
        self.grammar.0 == file && hex::encode(Sha256::digest(grammar.as_bytes())) == self.grammar.1
    }
}

/// What of the rewording model is on this PC: installed once every file is there at its pinned
/// size, whose SHA-256 is checked each time it starts ([`verify_rewording_model`]), and the bytes
/// toward it, a paused download's included (the Mac's `ModelDownload.done`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewordingModelStatus {
    pub installed: bool,
    pub downloaded_bytes: u64,
}

/// Reads the rewording model's pin.
pub fn rewording_model() -> Result<RewordingModelSpec, ModelError> {
    #[derive(Deserialize)]
    struct Release {
        model: String,
        cloak_memory_gib: u64,
    }
    let release: Release = serde_json::from_str(include_str!("../../../../app/release.json"))
        .map_err(|e| ModelError::Manifest(e.to_string()))?;
    let manifest: RawManifest = serde_json::from_str(EMBEDDED_MODELS_JSON)
        .map_err(|e| ModelError::Manifest(e.to_string()))?;
    let by_name: HashMap<&str, &RawManifestModel> = manifest
        .models
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();
    let incomplete =
        || ModelError::Manifest(format!("rewording model '{}' is incomplete", release.model));
    let entry = by_name
        .get(release.model.as_str())
        .ok_or_else(|| ModelError::NotFound(release.model.clone()))?;
    let answers = entry.answers.as_ref().ok_or_else(incomplete)?;
    let grammar = entry.grammar.as_ref().ok_or_else(incomplete)?;
    let (Some(label), Some(context_tokens)) = (answers.label.clone(), answers.context_tokens)
    else {
        return Err(incomplete());
    };
    let files = resolve_manifest_files(entry, &by_name)?;
    let weights = files
        .iter()
        .find(|f| f.is_weights_gguf())
        .ok_or_else(incomplete)?
        .path
        .clone();
    Ok(RewordingModelSpec {
        name: entry.name.clone(),
        label,
        total_bytes: files.iter().map(|f| f.size).sum(),
        cloak_memory_gib: release.cloak_memory_gib,
        context_tokens,
        chat_template_kwargs: serde_json::Value::Object(entry.chat_template_context.clone())
            .to_string(),
        weights,
        grammar: (grammar.file.clone(), grammar.sha256.to_ascii_lowercase()),
        files,
    })
}

pub fn inspect_rewording_model(
    models_dir: &Path,
    spec: &RewordingModelSpec,
) -> RewordingModelStatus {
    let dir = spec.dir(models_dir);
    let mut status = RewordingModelStatus {
        installed: true,
        downloaded_bytes: 0,
    };
    for file in &spec.files {
        let path = dir.join(&file.path);
        let whole = fs::metadata(&path).ok().filter(|meta| meta.is_file());
        let done = if whole.is_some_and(|meta| meta.len() == file.size) {
            file.size
        } else {
            status.installed = false;
            fs::metadata(part_file_path(&path)).map_or(0, |meta| meta.len().min(file.size))
        };
        status.downloaded_bytes = status.downloaded_bytes.saturating_add(done);
    }
    status
}

/// Rechecks every pinned file of the rewording model before it starts, as the Mac's worker
/// does, and answers its weights file's path.
pub fn verify_rewording_model(
    models_dir: &Path,
    spec: &RewordingModelSpec,
) -> Result<PathBuf, ModelError> {
    let dir = spec.dir(models_dir);
    for file in &spec.files {
        if !verify_file_sha256(&dir.join(&file.path), &file.sha256, file.size)? {
            return Err(ModelError::ModifiedModel(file.path.clone()));
        }
    }
    Ok(dir.join(&spec.weights))
}

pub fn inspect_model_on_disk(models_dir: &Path, spec: CatalogModelSpec) -> InstalledModelStatus {
    let unfiltered = spec
        .unfiltered_lora
        .clone()
        .map(|adapter| inspect_adapter_on_disk(models_dir, adapter));
    let model_dir = installed_model_dir(models_dir, &spec);

    let mut installed_bytes = 0u64;
    let mut partial_bytes = 0u64;
    let mut all_present = !spec.files.is_empty();
    let mut weights_path = None;
    let mut mmproj_path = None;

    for file in &spec.files {
        let candidate = model_dir.join(&file.path);
        if let Ok(meta) = fs::metadata(part_file_path(&candidate)) {
            partial_bytes = partial_bytes.saturating_add(meta.len());
        }
        match fs::metadata(&candidate) {
            Ok(meta) if meta.is_file() => {
                let len = meta.len();
                installed_bytes = installed_bytes.saturating_add(len);
                if file.size > 0 && len != file.size {
                    all_present = false;
                }
                if file.is_weights_gguf() && weights_path.is_none() {
                    weights_path = Some(candidate);
                } else if file.is_mmproj() && mmproj_path.is_none() {
                    mmproj_path = Some(candidate);
                }
            }
            _ => {
                all_present = false;
            }
        }
    }

    InstalledModelStatus {
        spec,
        installed: all_present,
        installed_bytes,
        partial_bytes,
        weights_path: if all_present { weights_path } else { None },
        mmproj_path: if all_present { mmproj_path } else { None },
        unfiltered,
    }
}

/// Downloads all pinned files for `spec` from Hugging Face into `<models_dir>/<spec.id>/`, as
/// [`download_files`] does.
pub async fn download_model_files<F>(
    models_dir: &Path,
    spec: &CatalogModelSpec,
    progress_cb: F,
) -> Result<InstalledModelStatus, ModelError>
where
    F: FnMut(ModelDownloadProgress),
{
    download_model_files_from_base(
        models_dir,
        spec,
        DEFAULT_HUGGINGFACE_BASE_URL,
        &local_weight_search_roots(models_dir),
        progress_cb,
    )
    .await
}

/// Same as [`download_model_files`] with an injectable base URL and the folders searched for
/// a copy already on this computer (used for loopback mock tests and enterprise mirror
/// overrides).
pub async fn download_model_files_from_base<F>(
    models_dir: &Path,
    spec: &CatalogModelSpec,
    base_url: &str,
    reuse_roots: &[PathBuf],
    progress_cb: F,
) -> Result<InstalledModelStatus, ModelError>
where
    F: FnMut(ModelDownloadProgress),
{
    download_files_from_base(
        models_dir,
        &spec.id,
        &spec.files,
        base_url,
        reuse_roots,
        progress_cb,
    )
    .await?;
    Ok(inspect_model_on_disk(models_dir, spec.clone()))
}

/// Downloads pinned `files` from Hugging Face into `<models_dir>/<id>/`, streaming each file to
/// `<file>.part`, verifying its exact SHA-256 digest (deleting `.part` fail-closed on mismatch),
/// and atomically renaming into place. A file whose exact copy is already on this computer
/// ([`local_weight_search_roots`]) is copied from there and not fetched
/// (`LocalWeightCacheReuse.swift` on the Mac). A `.part` left by a paused or interrupted download is
/// continued with an HTTP range request (`ModelDownload.swift` on the Mac); dropping the
/// returned future pauses, keeping each `.part` on disk.
pub async fn download_files<F>(
    models_dir: &Path,
    id: &str,
    files: &[ModelFileSpec],
    progress_cb: F,
) -> Result<(), ModelError>
where
    F: FnMut(ModelDownloadProgress),
{
    download_files_from_base(
        models_dir,
        id,
        files,
        DEFAULT_HUGGINGFACE_BASE_URL,
        &local_weight_search_roots(models_dir),
        progress_cb,
    )
    .await
}

async fn download_files_from_base<F>(
    models_dir: &Path,
    id: &str,
    files: &[ModelFileSpec],
    base_url: &str,
    reuse_roots: &[PathBuf],
    mut progress_cb: F,
) -> Result<(), ModelError>
where
    F: FnMut(ModelDownloadProgress),
{
    if !is_safe_model_id(id) {
        return Err(ModelError::UnsafePath(id.to_string()));
    }
    let target_dir = models_dir.join(id);
    make_owner_only_dir(&target_dir)?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .user_agent("RegentsCloak/0.6.4")
        .build()
        .map_err(|e| ModelError::Download {
            path: id.to_string(),
            detail: e.to_string(),
        })?;

    let total_files = files.len();
    let overall_total_bytes: u64 = files.iter().map(|f| f.size).sum();
    let mut completed_bytes: u64 = 0;

    for (idx, file) in files.iter().enumerate() {
        validate_relative_model_path(&file.path)?;
        let dest = target_dir.join(&file.path);
        if let Some(parent) = dest.parent() {
            make_owner_only_dir(parent)?;
        }

        // Skip re-downloading if an already verified copy exists on disk, here or in another
        // app's model folder.
        let in_place =
            dest.is_file() && verify_file_sha256(&dest, &file.sha256, file.size).unwrap_or(false);
        let reused = !in_place && reuse_local_copy(file, &dest, reuse_roots).await;
        let part_path = part_file_path(&dest);
        if in_place || reused {
            if reused {
                // The copy replaces whatever a paused download had fetched of this file.
                let _ = fs::remove_file(&part_path);
            }
            completed_bytes = completed_bytes.saturating_add(file.size);
            progress_cb(ModelDownloadProgress {
                model_id: id.to_string(),
                file_path: file.path.clone(),
                file_index: idx,
                total_files,
                file_bytes_downloaded: file.size,
                file_total_bytes: file.size,
                overall_bytes_downloaded: completed_bytes,
                overall_total_bytes,
                reused,
            });
            continue;
        }

        let url = file.download_url(base_url);
        let downloaded = stream_verified_file(
            &client,
            &url,
            &part_path,
            file,
            id,
            idx,
            total_files,
            completed_bytes,
            overall_total_bytes,
            &mut progress_cb,
        )
        .await?;
        set_owner_only_file_permissions(&part_path)?;
        #[cfg(windows)]
        {
            if dest.exists() {
                let _ = fs::remove_file(&dest);
            }
        }
        fs::rename(&part_path, &dest)?;
        completed_bytes = completed_bytes.saturating_add(downloaded);
    }
    Ok(())
}

/// Streams `url` into `part_path`. Bytes a paused download left there are continued with a
/// range request when the server answers it (206); a server that sends the whole file (200)
/// starts it over. A network failure keeps the part for Continue; finished bytes that fail
/// their SHA-256 or size check are deleted.
#[allow(clippy::too_many_arguments)]
async fn stream_verified_file<F>(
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
) -> Result<u64, ModelError>
where
    F: FnMut(ModelDownloadProgress),
{
    let progress = |downloaded: u64| ModelDownloadProgress {
        model_id: model_id.to_string(),
        file_path: file.path.clone(),
        file_index,
        total_files,
        file_bytes_downloaded: downloaded,
        file_total_bytes: file.size.max(downloaded),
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
        let mut request = client.get(url);
        if downloaded > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={downloaded}-"));
        }
        let mut resp = request.send().await.map_err(|e| ModelError::Download {
            path: file.path.clone(),
            detail: e.to_string(),
        })?;
        if !resp.status().is_success() {
            return Err(ModelError::Download {
                path: file.path.clone(),
                detail: format!("HTTP {}", resp.status()),
            });
        }
        let mut out = if downloaded > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            fs::OpenOptions::new().append(true).open(part_path)?
        } else {
            hasher = Sha256::new();
            downloaded = 0;
            File::create(part_path)?
        };

        while let Some(chunk) = resp.chunk().await.map_err(|e| ModelError::Download {
            path: file.path.clone(),
            detail: e.to_string(),
        })? {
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
        return Err(ModelError::ChecksumMismatch {
            path: file.path.clone(),
            expected,
            actual: digest_hex,
        });
    }
    if file.size > 0 && downloaded != file.size {
        let _ = fs::remove_file(part_path);
        return Err(ModelError::Download {
            path: file.path.clone(),
            detail: format!(
                "downloaded byte count mismatch: expected {}, got {downloaded}",
                file.size
            ),
        });
    }
    Ok(downloaded)
}

/// Hashes the bytes a paused download left in `part_path` and returns how many there are. A
/// part with no known final size, or longer than the file, is not continued.
fn hash_partial_file(part_path: &Path, expected_size: u64, hasher: &mut Sha256) -> io::Result<u64> {
    let Ok(mut part) = File::open(part_path) else {
        return Ok(0);
    };
    let len = part.metadata()?.len();
    if expected_size == 0 || len > expected_size {
        return Ok(0);
    }
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = part.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(len)
}

/// The folders searched for a copy of a model file before it is downloaded: the Hugging Face,
/// LM Studio and Ollama model folders in the user's home, and Cloak's own models folder
/// (`LocalWeightCacheReuse.defaultSearchRoots` on the Mac).
fn local_weight_search_roots(models_dir: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = user_home_dir()
        .map(|home| {
            vec![
                home.join(".cache").join("huggingface").join("hub"),
                home.join(".lmstudio").join("models"),
                home.join(".ollama").join("models").join("blobs"),
            ]
        })
        .unwrap_or_default();
    roots.push(models_dir.to_path_buf());
    roots
}

/// The most entries looked at under one search folder.
const REUSE_WALK_LIMIT: usize = 4_000;

/// Puts an exact copy of `file` found under `roots` at `dest`, off the async worker threads.
/// True only when `dest` now holds the file with its pinned size and SHA-256.
async fn reuse_local_copy(file: &ModelFileSpec, dest: &Path, roots: &[PathBuf]) -> bool {
    let (file, dest, roots) = (file.clone(), dest.to_path_buf(), roots.to_vec());
    tokio::task::spawn_blocking(move || copy_verified_local_file(&file, &dest, &roots))
        .await
        .unwrap_or(false)
}

/// Copies the first file under `roots` that has `file`'s exact size and SHA-256 to `dest`.
/// Names and folders are never trusted: the copy itself is hashed again before it is moved
/// into place, so nothing but the pinned bytes can land at `dest`.
fn copy_verified_local_file(file: &ModelFileSpec, dest: &Path, roots: &[PathBuf]) -> bool {
    if file.size == 0 {
        return false;
    }
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
        return false;
    };
    for candidate in find_reuse_candidates(file, roots, dest) {
        if !verify_file_sha256(&candidate, &file.sha256, file.size).unwrap_or(false) {
            continue;
        }
        let temp = parent.join(format!(
            ".{}.{}.clone",
            name.to_string_lossy(),
            uuid::Uuid::new_v4()
        ));
        let installed = fs::copy(&candidate, &temp).is_ok()
            && set_owner_only_file_permissions(&temp).is_ok()
            && verify_file_sha256(&temp, &file.sha256, file.size).unwrap_or(false)
            && fs::rename(&temp, dest).is_ok();
        if installed {
            return true;
        }
        let _ = fs::remove_file(&temp);
    }
    false
}

/// Files under `roots` that could be `file`: regular files of its exact size, never links,
/// with files named for its hash or by its own name first. No file is read here.
fn find_reuse_candidates(file: &ModelFileSpec, roots: &[PathBuf], dest: &Path) -> Vec<PathBuf> {
    let hash_name = file.sha256.trim().to_ascii_lowercase();
    let blob_name = format!("sha256-{hash_name}");
    let own_name = Path::new(&file.path).file_name();
    let is_candidate = |path: &Path| {
        path != dest
            && fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.file_type().is_file() && meta.len() == file.size)
    };

    let mut found: Vec<PathBuf> = Vec::new();
    for root in roots {
        // Ollama keeps each file as `sha256-<hash>`; other folders may name it by the hash alone.
        for direct in [root.join(&blob_name), root.join(&hash_name)] {
            if is_candidate(&direct) && !found.contains(&direct) {
                found.push(direct);
            }
        }

        let mut visited = 0usize;
        let mut pending = vec![root.clone()];
        'walk: while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited > REUSE_WALK_LIMIT {
                    break 'walk;
                }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    pending.push(path);
                } else if kind.is_file() && is_candidate(&path) && !found.contains(&path) {
                    let name = path.file_name();
                    let named_for_it = name == Some(OsStr::new(&blob_name))
                        || name == Some(OsStr::new(&hash_name))
                        || name == own_name;
                    if named_for_it {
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
    if !meta.is_file() {
        return Ok(false);
    }
    if expected_size > 0 && meta.len() != expected_size {
        return Ok(false);
    }
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()) == expected)
}

/// Deletes `<models_dir>/<model_id>` safely after rejecting any path-traversal identifier.
pub fn delete_model_files(models_dir: &Path, model_id: &str) -> Result<bool, ModelError> {
    if !is_safe_model_id(model_id) {
        return Err(ModelError::UnsafePath(model_id.to_string()));
    }
    let dir = models_dir.join(model_id);
    if !dir.exists() {
        return Ok(false);
    }
    fs::remove_dir_all(&dir)?;
    Ok(true)
}

/// Detects the preferred local inference acceleration backend for this host.
pub fn detect_gpu_backend() -> GpuBackend {
    #[cfg(target_os = "macos")]
    {
        if cfg!(target_arch = "aarch64") {
            GpuBackend::Metal
        } else {
            GpuBackend::CpuAvx2
        }
    }
    #[cfg(windows)]
    {
        if probe_windows_dll("nvcuda.dll") {
            GpuBackend::Cuda
        } else if probe_windows_dll("vulkan-1.dll") {
            GpuBackend::Vulkan
        } else {
            default_cpu_backend()
        }
    }
    #[cfg(target_os = "linux")]
    {
        detect_linux_gpu_from_paths(
            Path::new("/dev/nvidiactl"),
            Path::new("/dev/kfd"),
            Path::new("/dev/dri"),
            &[
                Path::new("/usr/share/vulkan/icd.d"),
                Path::new("/etc/vulkan/icd.d"),
                Path::new("/usr/local/share/vulkan/icd.d"),
            ],
            default_cpu_backend(),
        )
    }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    {
        default_cpu_backend()
    }
}

/// Evaluates Linux GPU hardware & Vulkan ICD paths, returning the best local backend or `cpu_fallback`.
pub fn detect_linux_gpu_from_paths(
    nvidia_ctl: &Path,
    rocm_kfd: &Path,
    dri_dir: &Path,
    vulkan_icd_dirs: &[&Path],
    cpu_fallback: GpuBackend,
) -> GpuBackend {
    if nvidia_ctl.exists() {
        return GpuBackend::Cuda;
    }
    if rocm_kfd.exists() {
        return GpuBackend::Rocm;
    }
    if has_dri_render_node(dri_dir) && has_hardware_vulkan_icd(vulkan_icd_dirs) {
        return GpuBackend::Vulkan;
    }
    cpu_fallback
}

fn has_dri_render_node(dri_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dri_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("renderD"))
    })
}

fn has_hardware_vulkan_icd(icd_dirs: &[&Path]) -> bool {
    for dir in icd_dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_ascii_lowercase) else {
                continue;
            };
            if !name.ends_with(".json") {
                continue;
            }
            // Exclude software-only Vulkan ICDs (lavapipe / llvmpipe / swiftshader).
            if name.contains("lvp")
                || name.contains("lavapipe")
                || name.contains("llvmpipe")
                || name.contains("swiftshader")
            {
                continue;
            }
            return true;
        }
    }
    false
}

/// Reads dedicated GPU VRAM in bytes from Linux DRM sysfs (`/sys/class/drm/card*/device/mem_info_vram_total`).
pub fn detect_linux_vram_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        detect_linux_vram_bytes_in(Path::new("/sys/class/drm"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Reads maximum non-zero VRAM in bytes from `<drm_sysfs_dir>/card*/device/mem_info_vram_total`.
pub fn detect_linux_vram_bytes_in(drm_sysfs_dir: &Path) -> Option<u64> {
    let entries = fs::read_dir(drm_sysfs_dir).ok()?;
    let mut max_vram: Option<u64> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("card") || name_str.contains('-') {
            continue;
        }
        let vram_path = entry.path().join("device").join("mem_info_vram_total");
        if let Ok(raw) = fs::read_to_string(vram_path)
            && let Ok(bytes) = raw.trim().parse::<u64>()
            && bytes > 0
        {
            max_vram = Some(max_vram.map_or(bytes, |prev| prev.max(bytes)));
        }
    }
    max_vram
}

/// Returns total physical RAM in GiB when detectable on the current platform.
pub fn detect_system_memory_gib() -> Option<u64> {
    #[cfg(windows)]
    {
        // The installed amount, as the Mac reads it, so a 16 GB PC reads 16 rather than the
        // slightly smaller figure Windows leaves usable.
        use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
        let mut kib: u64 = 0;
        let ok = unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) };
        if ok != 0 && kib > 0 {
            return Some(kib / (1024 * 1024));
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let content = fs::read_to_string("/proc/meminfo").ok()?;
        let line = content.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb / (1024 * 1024))
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(bytes / (1024 * 1024 * 1024))
    }
}

#[cfg(windows)]
fn probe_windows_dll(name: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide: Vec<u16> = OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    unsafe {
        FreeLibrary(handle);
    }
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
        assert_eq!(
            ids,
            vec![
                "inkling-2-mini-2.6",
                "inkling-2-mini-2.4",
                "smollm2-360m-instruct",
                "qwen3-4b",
                "qwen35-4b",
                "qwen38-27b",
                "inkling-mini-cyber-iq4",
                "inkling-mini-cyber-q6k",
            ]
        );

        let inkling26 = &catalog[0];
        assert_eq!(inkling26.role, ModelRole::Everyday);
        assert!(inkling26.is_gguf);
        assert!(inkling26.has_mmproj);
        assert_eq!(inkling26.revision.len(), 40);
        // Verify cross-repo `from: inkling-mini-base` resolution on chat_template.jinja.
        let template = inkling26
            .files
            .iter()
            .find(|f| f.path == "chat_template.jinja")
            .expect("chat_template.jinja present");
        assert_eq!(template.source_repo, "thinkingmachines/Inkling-2-Mini");
        assert_eq!(template.sha256.len(), 64);

        let cyber_iq4 = find_curated_model("inkling-mini-cyber-iq4", None).unwrap();
        assert_eq!(cyber_iq4.role, ModelRole::MoreModels);
        assert!(cyber_iq4.is_gguf);
        assert!(cyber_iq4.has_mmproj);

        // Also resolvable via manifest name alias.
        let by_manifest = find_curated_model("inkling-mini-ora-2.6bpw", None).unwrap();
        assert_eq!(by_manifest.id, "inkling-2-mini-2.6");
    }

    async fn spawn_mock_file_server(payload: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = payload.clone();
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 1024];
                    let _ = sock.read(&mut req_buf).await;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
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
            id: "test-model-gguf".to_string(),
            manifest_name: "test-model-gguf".to_string(),
            display_name: "Test Model".to_string(),
            role: ModelRole::Everyday,
            role_title: "Everyday".to_string(),
            summary: "test".to_string(),
            repo: "regent/test".to_string(),
            revision: "deadbeef".to_string(),
            license: "apache-2.0".to_string(),
            engine: "llama.cpp".to_string(),
            is_gguf: true,
            has_mmproj: false,
            total_bytes: payload.len() as u64,
            memory_gib: 1.0,
            context_tokens: 4096,
            files: vec![ModelFileSpec {
                path: "weights.gguf".to_string(),
                remote_path: "weights.gguf".to_string(),
                source_repo: "regent/test".to_string(),
                source_revision: "deadbeef".to_string(),
                size: payload.len() as u64,
                sha256: expected_sha,
            }],
            unfiltered_lora: None,
        };

        let dir = tempfile::tempdir().unwrap();
        let mut updates = Vec::new();
        let status = download_model_files_from_base(dir.path(), &spec, &base_url, &[], |p| {
            updates.push(p);
        })
        .await
        .expect("valid sha256 download succeeds");

        assert!(status.installed);
        assert_eq!(status.installed_bytes, payload.len() as u64);
        assert!(status.weights_path.is_some());
        assert!(!updates.is_empty());
        assert!(!dir.path().join("test-model-gguf/weights.gguf.part").exists());

        // Tampered digest must fail closed and leave no `.part` or final file.
        let mut bad_spec = spec.clone();
        bad_spec.id = "tampered-model".to_string();
        bad_spec.files[0].sha256 = "0".repeat(64);
        let err = download_model_files_from_base(dir.path(), &bad_spec, &base_url, &[], |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, ModelError::ChecksumMismatch { .. }));
        assert!(!dir.path().join("tampered-model/weights.gguf").exists());
        assert!(!dir.path().join("tampered-model/weights.gguf.part").exists());

        // A verified copy already on this computer is used and nothing is fetched; a file with
        // the right name and size but other bytes is never taken.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let no_network = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let cache = tempfile::tempdir().unwrap();
        let roots = [cache.path().to_path_buf()];
        let mut other_bytes = payload.clone();
        other_bytes[0] ^= 1;
        fs::write(cache.path().join("weights.gguf"), &other_bytes).unwrap();
        let mut copied_spec = spec.clone();
        copied_spec.id = "not-copied".to_string();
        let err =
            download_model_files_from_base(dir.path(), &copied_spec, &no_network, &roots, |_| {})
                .await
                .unwrap_err();
        assert!(matches!(err, ModelError::Download { .. }));
        assert!(!dir.path().join("not-copied/weights.gguf").exists());

        let blobs = cache.path().join("blobs");
        fs::create_dir(&blobs).unwrap();
        fs::write(blobs.join(&spec.files[0].sha256), &payload).unwrap();
        copied_spec.id = "copied".to_string();
        let mut copied_updates = Vec::new();
        let status =
            download_model_files_from_base(dir.path(), &copied_spec, &no_network, &roots, |p| {
                copied_updates.push(p);
            })
            .await
            .expect("the copy on this computer is used");
        assert!(status.installed);
        assert!(copied_updates.iter().all(|p| p.reused));
        assert_eq!(
            fs::read(dir.path().join("copied/weights.gguf")).unwrap(),
            payload
        );

        // Delete removes installed model and blocks path traversal.
        assert!(delete_model_files(dir.path(), "test-model-gguf").unwrap());
        assert!(!dir.path().join("test-model-gguf").exists());
        assert!(matches!(
            delete_model_files(dir.path(), "../escape"),
            Err(ModelError::UnsafePath(_))
        ));
    }

    #[test]
    fn linux_gpu_and_vram_detection_handles_cuda_rocm_vulkan_and_arm64_cpu() {
        assert!(!GpuBackend::CpuArm64.is_gpu_accelerated());
        assert_eq!(GpuBackend::CpuArm64.label(), "CPU (ARM64)");
        assert!(GpuBackend::Rocm.is_gpu_accelerated());
        assert_eq!(GpuBackend::Rocm.label(), "ROCm");

        let root = tempfile::tempdir().unwrap();
        let nvidia = root.path().join("nvidiactl");
        let kfd = root.path().join("kfd");
        let dri = root.path().join("dri");
        let icd = root.path().join("icd.d");
        fs::create_dir_all(&dri).unwrap();
        fs::create_dir_all(&icd).unwrap();

        // Empty devices -> falls back to ARM64 CPU on aarch64.
        assert_eq!(
            detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuArm64),
            GpuBackend::CpuArm64
        );

        // Software-only lavapipe ICD + renderD128 must NOT trigger hardware Vulkan.
        fs::write(dri.join("renderD128"), b"").unwrap();
        fs::write(icd.join("lvp_icd.x86_64.json"), b"{}").unwrap();
        assert_eq!(
            detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2),
            GpuBackend::CpuAvx2
        );

        // Real hardware Vulkan ICD (e.g. RADV / ANV) selects Vulkan.
        fs::write(icd.join("radeon_icd.x86_64.json"), b"{}").unwrap();
        assert_eq!(
            detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2),
            GpuBackend::Vulkan
        );

        // AMD ROCm `/dev/kfd` selects ROCm.
        fs::write(&kfd, b"").unwrap();
        assert_eq!(
            detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2),
            GpuBackend::Rocm
        );

        // NVIDIA `/dev/nvidiactl` takes top priority -> CUDA.
        fs::write(&nvidia, b"").unwrap();
        assert_eq!(
            detect_linux_gpu_from_paths(&nvidia, &kfd, &dri, &[icd.as_path()], GpuBackend::CpuAvx2),
            GpuBackend::Cuda
        );

        // DRM sysfs VRAM parsing picks the largest card VRAM in bytes.
        let drm = root.path().join("drm");
        fs::create_dir_all(drm.join("card0/device")).unwrap();
        fs::create_dir_all(drm.join("card1/device")).unwrap();
        fs::write(drm.join("card0/device/mem_info_vram_total"), "8589934592\n").unwrap();
        fs::write(drm.join("card1/device/mem_info_vram_total"), "25769803776\n").unwrap();
        assert_eq!(detect_linux_vram_bytes_in(&drm), Some(25_769_803_776));
    }
}
