//! Local Models catalog (`cloak-core`), hardware-matched recommendations,
//! and categorized Offline Packs.

use crate::runtime_packs::offline_data::{DATASETS, DatasetDisk};
use crate::runtime_packs::{
    PackCardMeta, RELEASES_FALLBACK_URL, RuntimePackGroup, RuntimePackStatus,
    catalog as runtime_pack_catalog,
};
use cloak_core::models::{
    CatalogCategory, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, InstalledModelStatus,
    NEMOTRON_CASCADE_3_MLX_4BIT, TESTED_LOCAL_MODELS_JSON, detect_gpu_backend,
    detect_system_memory_gib, load_curated_catalog,
};
use cloak_desktop_service::domains::frontier_local_models::{
    SpeculativeDraftKind, frontier_model_by_id,
};
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    ExecutionBackendDescriptor, ExecutionHostBackendKind, current_host_has_execution_backend,
};
use cloak_desktop_service::{LocalPickerModel, ModelInventoryEntry};
use cloak_ui_kit::Format;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum ModelCategoryTab {
    FastDecisions,
    #[default]
    EverydayAgentic,
    SmarterSlower,
    Scientific,
    UncensoredAbliterated,
}

impl From<CatalogCategory> for ModelCategoryTab {
    fn from(category: CatalogCategory) -> Self {
        match category {
            CatalogCategory::FastDecisions => Self::FastDecisions,
            CatalogCategory::EverydayAgentic => Self::EverydayAgentic,
            CatalogCategory::SmarterSlower => Self::SmarterSlower,
            CatalogCategory::Scientific => Self::Scientific,
            CatalogCategory::UncensoredAbliterated => Self::UncensoredAbliterated,
        }
    }
}

impl ModelCategoryTab {
    pub const ALL: &'static [Self] = &[
        Self::FastDecisions,
        Self::EverydayAgentic,
        Self::SmarterSlower,
        Self::Scientific,
        Self::UncensoredAbliterated,
    ];

    const fn meta(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::FastDecisions => (
                "models-cat-fast-decisions",
                "Fast Decisions",
                "Low-latency routing, staged decisions, quick triage, and 8 GB+ machines.",
            ),
            Self::EverydayAgentic => (
                "models-cat-everyday-agentic",
                "Everyday, Agentic",
                "Daily writing, local RAG citations, vision Q&A, and multi-step tool calling.",
            ),
            Self::SmarterSlower => (
                "models-cat-smarter-slower",
                "Smarter, Slower",
                "Deep coding, security triage, and opt-in 64 GB+ 1-bit frontier MoE weights.",
            ),
            Self::Scientific => (
                "models-cat-scientific",
                "Scientific",
                "Local protein ensembles, biomedical literature, and offline scientific analysis.",
            ),
            Self::UncensoredAbliterated => (
                "models-cat-uncensored-abliterated",
                "Uncensored / Abliterated",
                "Opt-in refusal-removed and abliterated models (plus built-in models with an \
                 optional Unfiltered LoRA) for research and red-teaming.",
            ),
        }
    }

    pub const fn id(self) -> &'static str {
        self.meta().0
    }
    pub const fn label(self) -> &'static str {
        self.meta().1
    }
    pub const fn subtitle(self) -> &'static str {
        self.meta().2
    }

    pub(super) fn chat_runnable(self, context_tokens: u32, is_external_decision: bool) -> bool {
        !is_external_decision && (self != Self::Scientific || context_tokens > 0)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LocalModelEntry {
    pub id: String,
    pub display_name: String,
    pub category: ModelCategoryTab,
    pub engine: String,
    pub repo: String,
    pub revision: String,
    pub download_url: String,
    pub license: String,
    pub summary: String,
    pub evidence: String,
    pub download_gb: f64,
    pub working_memory_gb: f64,
    pub min_ram_gib: u32,
    pub context_tokens: u32,
    pub installed: bool,
    pub has_partials: bool,
    pub partial_bytes: u64,
    pub pinned_catalog_id: Option<String>,
    pub opt_in_large: bool,
    pub supports_vision: bool,
    pub supports_tools: bool,
    pub is_external_decision: bool,
    pub chat_runnable: bool,
    pub supports_unfiltered_lora: bool,
    pub recommended_for_host: bool,
    pub highlight_tag: Option<String>,
}

pub(crate) fn model_matches_category(entry: &LocalModelEntry, cat: ModelCategoryTab) -> bool {
    entry.category == cat
        || (cat == ModelCategoryTab::UncensoredAbliterated && entry.supports_unfiltered_lora)
}

pub(crate) fn external_decision_launch_commands(
    entry: &LocalModelEntry,
    models_dir: &Path,
) -> (String, String) {
    let mut target = if entry.installed {
        models_dir
            .join(entry.pinned_catalog_id.as_deref().unwrap_or(&entry.id))
            .display()
            .to_string()
    } else {
        entry.repo.clone()
    };
    if target.contains(char::is_whitespace) {
        target = format!("\"{target}\"");
    }
    (
        format!("vllm serve {target} --port 8000"),
        format!("python3 -m sglang.launch_server --model-path {target} --port 30000"),
    )
}

#[derive(Debug, Clone)]
pub(crate) struct HostHardwareSummary {
    pub ram_gib: u32,
    pub gpu_backend: String,
    pub os_label: String,
}

impl HostHardwareSummary {
    pub(crate) fn is_apple_silicon(&self) -> bool {
        self.os_label == "macOS (aarch64)"
    }
}

pub(crate) const ORCAROUTER_ABLITERATED_PREFIX: &str = "deepseek-v41-flash-1214-abliterated-mlx-";

pub(crate) fn is_orcarouter_abliterated_mlx(id: &str) -> bool {
    id.starts_with(ORCAROUTER_ABLITERATED_PREFIX)
}

pub(crate) fn best_fit_orcarouter_mlx_id(hw: &HostHardwareSummary) -> Option<&'static str> {
    match (hw.is_apple_silicon(), hw.ram_gib) {
        (true, 512..) => Some("deepseek-v41-flash-1214-abliterated-mlx-4bit"),
        (true, 256..512) => Some("deepseek-v41-flash-1214-abliterated-mlx-2bit"),
        _ => None,
    }
}

pub(crate) fn friendly_os_name(os: &str) -> &'static str {
    match os {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        _ => "Desktop",
    }
}

pub(crate) fn detect_host_hardware() -> HostHardwareSummary {
    HostHardwareSummary {
        ram_gib: detect_system_memory_gib()
            .unwrap_or(16)
            .min(u32::MAX as u64) as u32,
        gpu_backend: detect_gpu_backend().label().to_owned(),
        os_label: format!(
            "{} ({})",
            friendly_os_name(std::env::consts::OS),
            std::env::consts::ARCH
        ),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TestedModelCaps {
    images: bool,
    tools: bool,
    #[serde(default)]
    decision: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTestedModel {
    id: String,
    built_in_model_name: Option<String>,
    name: String,
    role: String,
    #[serde(default)]
    catalog_category: Option<CatalogCategory>,
    used_for: String,
    #[serde(default)]
    evidence: String,
    repo: String,
    revision: String,
    license: String,
    engine: String,
    #[serde(rename = "downloadGB")]
    download_gb: f64,
    #[serde(rename = "workingMemoryGB")]
    working_memory_gb: f64,
    tested_context_tokens: u32,
    #[serde(rename = "minMacRAMGiB")]
    min_ram_gib: u32,
    capabilities: TestedModelCaps,
    highlight_badge: Option<String>,
}

pub(super) fn uses_external_decision_runtime(
    id: &str,
    engine: &str,
    curated: Option<&CatalogModelSpec>,
) -> bool {
    let engine = engine.to_ascii_lowercase();
    curated.is_some_and(CatalogModelSpec::is_external_decision_runtime)
        || id == "nvidia-nemotron-3.5-decision-8b-nvfp4"
        || engine.contains("vllm")
        || engine.contains("sglang")
}

fn map_tested_role(id: &str, role: &str, _min_ram: u32) -> ModelCategoryTab {
    let id = id.to_ascii_lowercase();
    if id.contains("abliterated") || id.contains("uncensored") || id.contains("unbound") {
        ModelCategoryTab::UncensoredAbliterated
    } else if role == "science" {
        ModelCategoryTab::Scientific
    } else if role == "fastSmall" || id.contains("nemotron-3.5-decision") {
        ModelCategoryTab::FastDecisions
    } else if id.contains("deepseek-v41-flash")
        || id.contains("flash-next")
        || id.contains("kolibri")
    {
        ModelCategoryTab::SmarterSlower
    } else {
        ModelCategoryTab::EverydayAgentic
    }
}

fn catalog_download_url(curated: Option<&CatalogModelSpec>, repo: &str, revision: &str) -> String {
    if let Some(file) = curated.and_then(|spec| spec.files.first()) {
        return file.download_url(DEFAULT_HUGGINGFACE_BASE_URL);
    }
    let pending = revision.is_empty() || revision.starts_with("pending");
    let revision = Format::pick(pending, "main", revision);
    format!("{DEFAULT_HUGGINGFACE_BASE_URL}/{repo}/tree/{revision}")
}

pub(crate) fn build_local_model_catalog(
    host_installed: &[ModelInventoryEntry],
    observed_statuses: &BTreeMap<String, InstalledModelStatus>,
    hw: &HostHardwareSummary,
) -> Vec<LocalModelEntry> {
    let (mut entries, mut seen_keys) = (Vec::new(), BTreeSet::new());
    let curated_list = load_curated_catalog(None).unwrap_or_default();
    let curated_by_manifest: BTreeMap<_, _> = curated_list
        .iter()
        .map(|spec| (spec.manifest_name.as_str(), spec))
        .collect();
    let disk_flags = |id: &str, manifest: Option<&str>, pinned: Option<&str>| {
        let matches_id = |key: &str| key == id || manifest == Some(key) || pinned == Some(key);
        let host = host_installed.iter().find(|model| matches_id(&model.id));
        let observed = [pinned, Some(id), manifest]
            .into_iter()
            .flatten()
            .find_map(|key| observed_statuses.get(key))
            .or_else(|| {
                observed_statuses.values().find(|status| {
                    let spec = &status.spec;
                    matches_id(&spec.id)
                        || spec.manifest_name == id
                        || manifest == Some(spec.manifest_name.as_str())
                })
            });
        if host.is_some_and(|model| model.installed)
            || observed.is_some_and(|status| status.installed)
        {
            return (true, false, 0);
        }
        let partial = host.is_some_and(|model| model.has_partials)
            || observed.is_some_and(|status| status.has_partials || status.installed_bytes > 0);
        let saved = observed.map_or(0, |status| {
            status.installed_bytes.saturating_add(status.partial_bytes)
        });
        (false, partial, saved)
    };

    if let Ok(raw_list) = serde_json::from_str::<Vec<RawTestedModel>>(TESTED_LOCAL_MODELS_JSON) {
        for raw in raw_list {
            if (is_orcarouter_abliterated_mlx(&raw.id) || raw.id == NEMOTRON_CASCADE_3_MLX_4BIT)
                && !hw.is_apple_silicon()
            {
                continue;
            }
            let manifest = raw.built_in_model_name.as_deref();
            let curated = curated_by_manifest
                .get(raw.id.as_str())
                .or_else(|| manifest.and_then(|name| curated_by_manifest.get(name)))
                .copied();
            let pinned_catalog_id = curated.map(|spec| spec.id.clone());
            let (installed, has_partials, partial_bytes) =
                disk_flags(&raw.id, manifest, pinned_catalog_id.as_deref());
            let download_url = catalog_download_url(curated, &raw.repo, &raw.revision);
            // The matched manifest is always the tested ID or its built-in name.
            seen_keys.insert(raw.id.clone());
            seen_keys.extend(raw.built_in_model_name);
            seen_keys.extend(pinned_catalog_id.clone());
            let category = raw
                .catalog_category
                .map(ModelCategoryTab::from)
                .unwrap_or_else(|| map_tested_role(&raw.id, &raw.role, raw.min_ram_gib));
            let is_external_decision = raw.capabilities.decision
                || uses_external_decision_runtime(&raw.id, &raw.engine, curated);
            let frontier = frontier_model_by_id(&raw.id);
            let highlight_tag = raw.highlight_badge.or_else(|| {
                frontier.and_then(|profile| match profile.speculative_kind {
                    SpeculativeDraftKind::DFlash2 => Some("1M Context · DFlash 2".to_owned()),
                    SpeculativeDraftKind::NativeMtp => Some("1M Context · MTP".to_owned()),
                    SpeculativeDraftKind::DSpark => Some("DSpark".to_owned()),
                    SpeculativeDraftKind::None => None,
                })
            });
            entries.push(LocalModelEntry {
                category,
                is_external_decision,
                chat_runnable: category
                    .chat_runnable(raw.tested_context_tokens, is_external_decision),
                supports_unfiltered_lora: curated.is_some_and(|s| s.unfiltered_lora.is_some()),
                opt_in_large: raw.min_ram_gib >= 64 || raw.download_gb >= 100.0,
                id: raw.id,
                display_name: raw.name,
                engine: raw.engine,
                repo: raw.repo,
                revision: raw.revision,
                download_url,
                license: raw.license,
                summary: raw.used_for,
                evidence: raw.evidence,
                download_gb: raw.download_gb,
                working_memory_gb: raw.working_memory_gb,
                min_ram_gib: raw.min_ram_gib,
                context_tokens: raw.tested_context_tokens,
                installed,
                has_partials,
                partial_bytes,
                pinned_catalog_id,
                supports_vision: raw.capabilities.images
                    || frontier.is_some_and(|p| p.supports_vision),
                supports_tools: raw.capabilities.tools && frontier.is_none_or(|p| p.supports_tools),
                recommended_for_host: false,
                highlight_tag,
            });
        }
    }

    for spec in &curated_list {
        if seen_keys.contains(&spec.id)
            || seen_keys.contains(&spec.manifest_name)
            || (spec.id == NEMOTRON_CASCADE_3_MLX_4BIT && !hw.is_apple_silicon())
        {
            continue;
        }
        seen_keys.extend([spec.id.clone(), spec.manifest_name.clone()]);
        let (installed, has_partials, partial_bytes) =
            disk_flags(&spec.id, Some(&spec.manifest_name), Some(&spec.id));
        let min_ram = if spec.memory_gib.is_finite() {
            spec.memory_gib.ceil().clamp(4.0, 16_384.0) as u32
        } else {
            4
        };
        let category = ModelCategoryTab::from(spec.catalog_category);
        let frontier = frontier_model_by_id(&spec.id);
        let is_external_decision =
            uses_external_decision_runtime(&spec.id, &spec.engine, Some(spec));
        let opt_in_large = spec.requires_engram_ssd_streaming() || min_ram >= 48;
        let highlight_tag = frontier
            .and_then(|profile| match profile.speculative_kind {
                SpeculativeDraftKind::DFlash2 => Some("1M Context · DFlash 2".to_owned()),
                SpeculativeDraftKind::NativeMtp => Some("1M Context · MTP".to_owned()),
                SpeculativeDraftKind::DSpark => Some("DSpark".to_owned()),
                SpeculativeDraftKind::None => None,
            })
            .or_else(|| opt_in_large.then(|| format!("{} GB+ Opt-in", min_ram.max(64))));
        entries.push(LocalModelEntry {
            id: spec.id.clone(),
            display_name: spec.display_name.clone(),
            category,
            engine: spec.engine.clone(),
            repo: spec.repo.clone(),
            revision: spec.revision.clone(),
            download_url: catalog_download_url(Some(spec), &spec.repo, &spec.revision),
            license: spec.license.clone(),
            summary: spec.summary.clone(),
            evidence: String::new(),
            download_gb: (spec.total_bytes as f64) / 1_000_000_000.0,
            working_memory_gb: spec.memory_gib,
            min_ram_gib: min_ram,
            context_tokens: spec.context_tokens,
            installed,
            has_partials,
            partial_bytes,
            pinned_catalog_id: Some(spec.id.clone()),
            opt_in_large,
            supports_vision: spec.has_mmproj || frontier.is_some_and(|p| p.supports_vision),
            supports_tools: frontier.is_none_or(|p| p.supports_tools),
            is_external_decision,
            chat_runnable: category.chat_runnable(spec.context_tokens, is_external_decision),
            supports_unfiltered_lora: spec.unfiltered_lora.is_some(),
            recommended_for_host: false,
            highlight_tag,
        });
    }

    let priority: &[&str] = match hw.ram_gib {
        32.. => &[
            "qwen4-35b-a3b-ud-q3",
            "inkling-mini-ora-2.6bpw",
            "qwen35-4b-vmlx",
        ],
        16..32 => &["inkling-mini-ora-2.6bpw", "qwen35-4b-vmlx"],
        _ => &["qwen35-4b-vmlx", "qwen35-4b", "qwen3-4b"],
    };
    for &id in priority {
        if let Some(entry) = entries
            .iter_mut()
            .find(|e| e.id == id && e.chat_runnable && !e.is_external_decision)
        {
            entry.recommended_for_host = true;
            break;
        }
    }
    entries
}

/// Appends Swarm-adopted and locally imported models from Wave 2A's off-lock
/// `Arc<[LocalPickerModel]>` cache into the `Local -> Models` catalog with zero disk I/O.
pub(crate) fn append_adopted_local_models(
    entries: &mut Vec<LocalModelEntry>,
    picker_models: &[LocalPickerModel],
) {
    let mut existing: BTreeSet<String> = entries.iter().map(|e| e.id.clone()).collect();
    for model in picker_models {
        if !model.imported || !model.installed || !existing.insert(model.model_id.clone()) {
            continue;
        }
        let download_gb = (model.total_bytes as f64) / 1_000_000_000.0;
        let manifest = &model.manifest_name;
        let is_external_decision =
            uses_external_decision_runtime(&model.model_id, &model.engine, None);
        let chat_runnable = model.runnable_on_host && !is_external_decision;
        let summary = if chat_runnable {
            format!("Verified local/Swarm bundle ({manifest}) ready for on-device Local Chat.")
        } else {
            format!(
                "Verified local/Swarm bundle ({manifest}) — {} weights are not runnable on this host.",
                model.engine
            )
        };
        entries.push(LocalModelEntry {
            id: model.model_id.clone(),
            display_name: model.display_name.clone(),
            category: ModelCategoryTab::EverydayAgentic,
            engine: model.engine.clone(),
            repo: format!("local/{manifest}"),
            revision: "sha256-verified".into(),
            download_url: format!("local://{manifest}"),
            license: "Verified local / Swarm".into(),
            summary,
            evidence: String::new(),
            download_gb,
            working_memory_gb: (download_gb * 1.2).max(1.0),
            min_ram_gib: 8,
            context_tokens: if model.context_tokens > 0 {
                model.context_tokens
            } else {
                8_192
            },
            installed: true,
            has_partials: false,
            partial_bytes: 0,
            pinned_catalog_id: None,
            opt_in_large: false,
            supports_vision: false,
            supports_tools: true,
            is_external_decision,
            chat_runnable,
            supports_unfiltered_lora: false,
            recommended_for_host: false,
            highlight_tag: Some("Swarm / Local Adopted".into()),
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OfflinePackGroup {
    LocalAi,
    PrivateCloudSandbox,
    PrivateMoneyTor,
}

impl OfflinePackGroup {
    pub const ALL: &'static [Self] = &[
        Self::LocalAi,
        Self::PrivateCloudSandbox,
        Self::PrivateMoneyTor,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::LocalAi => "Local AI",
            Self::PrivateCloudSandbox => "Private Cloud & Sealed Sandbox",
            Self::PrivateMoneyTor => "Private Money (Opt-in · Over Tor)",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::LocalAi => {
                "Optional on-device engines and offline reference libraries searchable in Local chats."
            }
            Self::PrivateCloudSandbox if !current_host_has_execution_backend() => Format::pick(
                cloak_platform::PlatformCapabilities::current().is_macos(),
                concat!(
                    "Isolated Linux checks are not supported on Intel macOS. ",
                    "File review, apply, and undo stay available everywhere."
                ),
                concat!(
                    "Isolated Linux checks are not supported on this architecture. ",
                    "File review, apply, and undo stay available everywhere."
                ),
            ),
            Self::PrivateCloudSandbox => match ExecutionBackendDescriptor::current().kind {
                ExecutionHostBackendKind::MacOsVirtualizationFramework => concat!(
                    "Optional Linux guest and isolation runtimes. Execution-only Linux ",
                    "checks run offline via Virtualization.framework once installed."
                ),
                ExecutionHostBackendKind::LinuxKvmFirecracker => concat!(
                    "Optional Linux guest and isolation runtimes. Linux x86_64/aarch64 ",
                    "uses KVM/Firecracker once a matching pinned guest pack is staged; ",
                    "file review, apply, and undo stay available everywhere."
                ),
                ExecutionHostBackendKind::WindowsHyperVHcs => concat!(
                    "Optional Linux guest and isolation runtimes. Windows 11 x64 uses ",
                    "Hyper-V HCS once a matching pinned guest pack and helper are ",
                    "staged; file review, apply, and undo stay available everywhere."
                ),
            },
            Self::PrivateMoneyTor => concat!(
                "Opt-in — only needed if you use Private Funds. Downloads strictly over Tor ",
                "so GitHub and your ISP do not log opt-in."
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CategorizedOfflinePack {
    pub id: String,
    pub group: OfflinePackGroup,
    pub name: String,
    pub summary: String,
    pub source_url: String,
    pub installed_files: usize,
    pub total_files: usize,
    pub size_label: String,
    pub requires_tor: bool,
    pub searchable: bool,
}

fn map_runtime_pack_group(group: RuntimePackGroup) -> OfflinePackGroup {
    match group {
        RuntimePackGroup::LocalAi => OfflinePackGroup::LocalAi,
        RuntimePackGroup::PrivateCloudSandbox => OfflinePackGroup::PrivateCloudSandbox,
        RuntimePackGroup::PrivateMoney => OfflinePackGroup::PrivateMoneyTor,
    }
}

/// Render from the current workspace scan without touching disk on each frame.
pub(crate) fn build_categorized_offline_packs(
    levels: &BTreeMap<String, u8>,
    card_meta: &BTreeMap<&'static str, PackCardMeta>,
    dataset_installed: &BTreeMap<&'static str, DatasetDisk>,
    runtime_statuses: &BTreeMap<&'static str, RuntimePackStatus>,
) -> Vec<CategorizedOfflinePack> {
    let mut out = Vec::new();
    for &spec in runtime_pack_catalog() {
        let meta = card_meta.get(spec.id);
        let size_bytes = runtime_statuses
            .get(spec.id)
            .and_then(RuntimePackStatus::bytes_on_disk)
            .unwrap_or(spec.size_bytes);
        out.push(CategorizedOfflinePack {
            id: spec.id.to_owned(),
            group: map_runtime_pack_group(spec.group),
            name: spec.title.to_owned(),
            summary: spec.note.to_owned(),
            source_url: meta
                .map_or(RELEASES_FALLBACK_URL, |card| card.source_url.as_str())
                .to_owned(),
            installed_files: meta.map_or(0, |m| m.installed_files),
            total_files: meta.map_or(0, |m| m.total_files),
            size_label: Format::bytes(size_bytes),
            requires_tor: spec.requires_tor,
            searchable: false,
        });
    }
    for ds in DATASETS.iter() {
        let level = levels.get(ds.id).copied().unwrap_or(1);
        let files = ds.files.iter().filter(|f| f.min_level <= level);
        let disk = dataset_installed.get(ds.id);
        out.push(CategorizedOfflinePack {
            id: ds.id.to_owned(),
            group: OfflinePackGroup::LocalAi,
            name: ds.name.into(),
            summary: ds.subtitle_pc.into(),
            source_url: ds.website_url.clone(),
            installed_files: disk.map_or(0, |d| d.installed),
            total_files: files.clone().count(),
            size_label: Format::bytes(files.map(|f| f.bytes).sum()),
            requires_tor: false,
            searchable: ds.searchable,
        });
    }
    out
}

pub(crate) fn inspect_kv_cache_readonly(data_dir: &Path) -> (usize, u64) {
    let Ok(rd) =
        fs::read_dir(cloak_core::encrypted_kv_cache::EncryptedKvCache::default_dir(data_dir))
    else {
        return (0, 0);
    };
    let (mut count, mut bytes) = (0usize, 0u64);
    for ent in rd.flatten().take(4_096) {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("ekv")
            && let Ok(meta) = fs::symlink_metadata(&p)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            count += 1;
            bytes = bytes.saturating_add(meta.len());
        }
    }
    (count, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ModelCategoryTab as C;

    const NEMOTRON: &str = "nvidia-nemotron-3.5-decision-8b-nvfp4";
    const APPLE_SILICON: &str = "macOS (aarch64)";
    const MLX_4BIT: &str = "deepseek-v41-flash-1214-abliterated-mlx-4bit";
    const MLX_3BIT: &str = "deepseek-v41-flash-1214-abliterated-mlx-3bit";
    const MLX_2BIT: &str = "deepseek-v41-flash-1214-abliterated-mlx-2bit";

    fn host(os_label: &str, ram_gib: u32) -> HostHardwareSummary {
        HostHardwareSummary {
            ram_gib,
            gpu_backend: String::new(),
            os_label: os_label.into(),
        }
    }

    fn catalog(ram_gib: u32) -> Vec<LocalModelEntry> {
        let hw = host(APPLE_SILICON, ram_gib);
        build_local_model_catalog(&[], &BTreeMap::new(), &hw)
    }

    fn model<'a>(entries: &'a [LocalModelEntry], id: &str) -> &'a LocalModelEntry {
        entries.iter().find(|m| m.id == id).expect(id)
    }

    #[test]
    fn catalog_populates_all_tabs_and_shares_optional_loras() {
        let entries = catalog(32);
        for &cat in C::ALL {
            assert!(
                entries.iter().any(|m| model_matches_category(m, cat)),
                "{cat:?}"
            );
        }
        for id in ["qwen38-27b-vmlx", "inkling-mini-cyber-iq4"] {
            assert_eq!(model(&entries, id).category, C::EverydayAgentic);
        }
        let inkling = model(&entries, "inkling-mini-ora-2.6bpw");
        assert!(inkling.supports_unfiltered_lora);
        assert!(model_matches_category(inkling, C::EverydayAgentic));
        assert!(model_matches_category(inkling, C::UncensoredAbliterated));
        assert!(!model(&entries, "bioemu2-mlx").chat_runnable);
        assert!(model(&entries, "biomistral-7b").chat_runnable);
    }

    #[test]
    fn recommendations_only_select_chat_models() {
        for ram in [8, 12, 16, 32, 64] {
            let entries = catalog(ram);
            let nemotron = model(&entries, NEMOTRON);
            assert_eq!(nemotron.category, C::FastDecisions);
            assert!(nemotron.is_external_decision);
            assert!(!nemotron.chat_runnable && !nemotron.recommended_for_host);
            let mut picks = entries.iter().filter(|m| m.recommended_for_host);
            let pick = picks.next().unwrap();
            assert!(pick.chat_runnable && !pick.is_external_decision);
            assert_eq!(
                pick.id,
                match ram {
                    8 | 12 => "qwen35-4b-vmlx",
                    16 => "inkling-mini-ora-2.6bpw",
                    _ => "qwen4-35b-a3b-ud-q3",
                }
            );
            assert!(picks.next().is_none());
        }
    }

    #[test]
    fn decision_commands_switch_from_repo_to_quoted_staged_path() {
        let mut entry = model(&catalog(16), NEMOTRON).clone();
        let dir = Path::new("Local Models");
        let commands = |target: &str| {
            (
                format!("vllm serve {target} --port 8000"),
                format!("python3 -m sglang.launch_server --model-path {target} --port 30000"),
            )
        };
        assert_eq!(
            external_decision_launch_commands(&entry, dir),
            commands(&entry.repo)
        );
        entry.installed = true;
        entry.pinned_catalog_id = Some("pinned-id".into());
        let path = dir.join("pinned-id");
        assert_eq!(
            external_decision_launch_commands(&entry, dir),
            commands(&format!("\"{}\"", path.display()))
        );
    }

    #[test]
    fn opt_in_tab_follows_scientific() {
        assert_eq!(
            C::ALL,
            &[
                C::FastDecisions,
                C::EverydayAgentic,
                C::SmarterSlower,
                C::Scientific,
                C::UncensoredAbliterated,
            ]
        );
        assert_eq!(
            C::UncensoredAbliterated.id(),
            "models-cat-uncensored-abliterated"
        );
        assert_eq!(C::UncensoredAbliterated.label(), "Uncensored / Abliterated");
    }

    #[test]
    fn apple_silicon_catalog_keeps_opt_in_models_separate_at_every_ram_tier() {
        for ram in [16, 32, 256, 512] {
            let models = catalog(ram);
            let entry = |id: &str| model(&models, id);
            assert_eq!(entry("qwen4-35b-a3b-ud-q3").category, C::EverydayAgentic);
            assert_eq!(
                entry("deepseek-v41-flash-1214-iq1m").category,
                C::SmarterSlower
            );
            for id in ["inkling-mini-unbound", MLX_4BIT, MLX_3BIT, MLX_2BIT] {
                let m = entry(id);
                assert_eq!(m.category, C::UncensoredAbliterated, "{id}");
                assert!(!model_matches_category(m, C::SmarterSlower), "{id}");
            }
            for id in [MLX_4BIT, MLX_3BIT, MLX_2BIT] {
                let m = entry(id);
                assert_eq!(m.revision, "778b94fb1e705cdcb234e1fee141b97fbbd9c5e8");
                assert_eq!(m.license, "MIT");
                assert!(m.pinned_catalog_id.is_none());
                assert!(!m.evidence.is_empty());
                assert!(m.opt_in_large);
            }
            let inkling = entry("inkling-mini-ora-2.6bpw");
            assert_eq!(inkling.category, C::EverydayAgentic);
        }
    }

    #[test]
    fn other_hosts_keep_unbound_but_omit_orcarouter_mlx() {
        for os in ["Windows (x86_64)", "Linux (x86_64)", "macOS (x86_64)"] {
            let hw = host(os, 512);
            let models = build_local_model_catalog(&[], &BTreeMap::new(), &hw);
            for id in [MLX_4BIT, MLX_3BIT, MLX_2BIT] {
                assert!(!models.iter().any(|m| m.id == id), "{id} on {os}");
            }
            assert!(models.iter().any(|m| {
                m.id == "inkling-mini-unbound" && m.category == C::UncensoredAbliterated
            }));
            assert_eq!(best_fit_orcarouter_mlx_id(&hw), None);
        }
    }

    #[test]
    fn orcarouter_best_fit_uses_apple_silicon_ram_thresholds() {
        for (ram, expected) in [
            (192, None),
            (256, Some(MLX_2BIT)),
            (384, Some(MLX_2BIT)),
            (512, Some(MLX_4BIT)),
        ] {
            assert_eq!(
                best_fit_orcarouter_mlx_id(&host(APPLE_SILICON, ram)),
                expected
            );
        }
    }

    #[test]
    fn frontier_profiles_wire_accurate_tools_vision_and_speculation_badges() {
        let entries = catalog(96);
        let glimmer = model(&entries, cloak_core::models::MUSE_GLIMMER_15_Q4_XL);
        assert!(!glimmer.supports_tools);
        assert!(glimmer.supports_vision);
        assert_eq!(glimmer.context_tokens, 32_768);
        assert_eq!(
            glimmer.highlight_tag.as_deref(),
            Some("1M Context · DFlash 2")
        );
        assert_eq!(
            frontier_model_by_id(&glimmer.id).map(|p| p.context_window_tokens),
            Some(1_048_576)
        );

        let nemochonk = model(&entries, cloak_core::models::MISTRAL_5_NEMOCHONK_MXFP4);
        assert!(nemochonk.supports_tools);
        assert!(nemochonk.supports_vision);
        assert_eq!(nemochonk.context_tokens, 32_768);
        assert_eq!(
            nemochonk.highlight_tag.as_deref(),
            Some("95B MoE · 1M Context")
        );
        let nemochonk_q4 = model(&entries, cloak_core::models::MISTRAL_5_NEMOCHONK_UD_Q4);
        assert_eq!(nemochonk_q4.highlight_tag.as_deref(), Some("64 GB+ Opt-in"));
        let glimmer_meta = model(&entries, cloak_core::models::MUSE_GLIMMER_15);
        assert_eq!(
            glimmer_meta.highlight_tag.as_deref(),
            Some("1M Context · DFlash 2")
        );
        assert_eq!(
            frontier_model_by_id(&nemochonk.id).map(|p| p.context_window_tokens),
            Some(1_048_576)
        );
    }
}
