//! Local Models catalog (`cloak-core`), hardware-matched recommendations,
//! and categorized Offline Packs.

use crate::runtime_packs::offline_data::{DATASETS, DatasetDisk};
use crate::runtime_packs::{
    PackCardMeta, RELEASES_FALLBACK_URL, RuntimePackGroup, RuntimePackStatus,
    catalog as runtime_pack_catalog,
};
use cloak_core::models::{
    CatalogCategory, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, InstalledModelStatus,
    ModelFileSpec, TESTED_LOCAL_MODELS_JSON, detect_gpu_backend, detect_system_memory_gib,
    find_curated_model, load_curated_catalog,
};
use cloak_desktop_service::domains::frontier_local_models::{
    SpeculativeDraftKind, catalog_recommendation_priority, frontier_model_by_id,
    is_model_runnable_on_host,
};
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    ExecutionBackendDescriptor, ExecutionHostBackendKind, current_host_has_execution_backend,
};
use cloak_desktop_service::{LocalPickerModel, ModelInventoryEntry};
use cloak_ui_kit::{BreakUiMode, Format};
use serde::Deserialize;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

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

    const META: [(&'static str, &'static str, &'static str); 5] = [
        (
            "models-cat-fast-decisions",
            "Fast Decisions",
            "Low-latency routing, staged decisions, quick triage, and 8 GB+ machines.",
        ),
        (
            "models-cat-everyday-agentic",
            "Everyday, Agentic",
            "Daily writing, local RAG citations, vision Q&A, and multi-step tool calling.",
        ),
        (
            "models-cat-smarter-slower",
            "Smarter, Slower",
            "Deep coding, security triage, and opt-in 64 GB+ 1-bit frontier MoE weights.",
        ),
        (
            "models-cat-scientific",
            "Scientific",
            "Local protein ensembles, biomedical literature, and offline scientific analysis.",
        ),
        (
            "models-cat-uncensored-abliterated",
            "Uncensored / Abliterated",
            "Opt-in refusal-removed and abliterated models (plus built-in models with an \
             optional Unfiltered LoRA) for research and red-teaming.",
        ),
    ];

    pub const fn id(self) -> &'static str {
        Self::META[self as usize].0
    }
    pub const fn label(self) -> &'static str {
        Self::META[self as usize].1
    }
    pub const fn subtitle(self) -> &'static str {
        Self::META[self as usize].2
    }
    pub(super) fn chat_runnable(self, context_tokens: u32, is_external_decision: bool) -> bool {
        !is_external_decision && (self != Self::Scientific || context_tokens > 0)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LocalModelEntry {
    pub id: String,
    pub display_name: String,
    pub category: ModelCategoryTab,
    pub engine: String,
    pub repo: String,
    pub revision: String,
    pub download_url: String,
    pub pinned_files: Vec<ModelFileSpec>,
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

impl LocalModelEntry {
    pub(crate) fn disk_shortfall(&self, free: Option<u64>) -> Option<u64> {
        if self.installed {
            return Some(0);
        }
        let avail = free?;
        let total = if self.pinned_files.is_empty() {
            (self.download_gb * 1e9).ceil() as u64
        } else {
            self.pinned_files.iter().map(|f| f.size).sum()
        };
        Some(
            total
                .saturating_sub(self.partial_bytes)
                .saturating_sub(avail),
        )
    }

    pub(crate) fn memory_fit_label(&self, ram_gib: u32) -> &'static str {
        if ram_gib < self.min_ram_gib {
            "Needs more RAM"
        } else {
            "Fits RAM"
        }
    }

    pub(crate) fn shortfall_label(missing: u64) -> String {
        format!(
            "Free {:.1} GB more",
            missing.div_ceil(100_000_000) as f64 / 10.0
        )
    }

    pub(crate) fn disk_free_label(&self, free: Option<u64>) -> Option<String> {
        if self.installed {
            return None;
        }
        Some(match free {
            None => "Disk space unavailable".into(),
            Some(avail) => format!("{:.1} GB free on disk", avail as f64 / 1e9),
        })
    }

    pub(crate) fn disk_fit_label(&self, free: Option<u64>) -> Option<String> {
        let base = self.disk_free_label(free)?;
        match (free, self.disk_shortfall(free)) {
            (Some(avail), Some(missing)) if missing > 0 => Some(format!(
                "{:.1} GB free · {}",
                avail as f64 / 1e9,
                Self::shortfall_label(missing)
            )),
            _ => Some(base),
        }
    }

    pub(crate) fn fit_label(&self, ram_gib: u32, free: Option<u64>) -> String {
        let mem = self.memory_fit_label(ram_gib);
        match self.disk_fit_label(free) {
            Some(disk) => format!("{mem} · {disk}"),
            None => mem.to_owned(),
        }
    }

    pub(super) fn more_info(&self, where_shown: &str) -> Option<gpui_kit::AnyElement> {
        use gpui_kit::IntoElement as _;
        let id = self.id.to_ascii_lowercase();
        let card = if id.contains("qwen") {
            "qwen"
        } else if id.contains("inkling") {
            "thinking-machines"
        } else if id.contains("newmean") {
            "newmean"
        } else if id.contains("bioemu") {
            "bioemu2-mlx"
        } else if self.is_external_decision || !self.chat_runnable {
            "local-inference-engines"
        } else {
            "local_models"
        };
        cloak_ui_kit::IntegrationCard::find(card).map(|c| {
            c.info_for(
                format!("info-{where_shown}-{}", self.id),
                self.display_name.clone(),
            )
            .into_any_element()
        })
    }
}

pub(crate) fn model_matches_category(entry: &LocalModelEntry, cat: ModelCategoryTab) -> bool {
    entry.category == cat
        || (cat == ModelCategoryTab::UncensoredAbliterated && entry.supports_unfiltered_lora)
}

pub(crate) fn external_decision_launch_commands(
    entry: &LocalModelEntry,
    models_dir: &Path,
) -> (String, String) {
    let raw = if entry.installed {
        let leaf = entry.pinned_catalog_id.as_deref().unwrap_or(&entry.id);
        models_dir.join(leaf).display().to_string()
    } else {
        entry.repo.clone()
    };
    let target = if raw.contains(char::is_whitespace) {
        format!("\"{raw}\"")
    } else {
        raw
    };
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
    static HW: std::sync::OnceLock<HostHardwareSummary> = std::sync::OnceLock::new();
    HW.get_or_init(|| {
        let ram = detect_system_memory_gib().unwrap_or(16);
        HostHardwareSummary {
            ram_gib: ram.min(u32::MAX as u64) as u32,
            gpu_backend: detect_gpu_backend().label().to_owned(),
            os_label: format!(
                "{} ({})",
                friendly_os_name(std::env::consts::OS),
                std::env::consts::ARCH
            ),
        }
    })
    .clone()
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
struct TestedModelCaps {
    images: bool,
    tools: bool,
    decision: bool,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawTestedModel {
    id: String,
    built_in_model_name: Option<String>,
    name: String,
    role: String,
    catalog_category: Option<CatalogCategory>,
    used_for: String,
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

fn tested_models() -> &'static [RawTestedModel] {
    static LIST: std::sync::OnceLock<Vec<RawTestedModel>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| serde_json::from_str(TESTED_LOCAL_MODELS_JSON).unwrap_or_default())
}

pub(crate) fn model_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    let silicon = cloak_platform::PlatformCapabilities::current().apple_silicon_mlx;
    tested_models()
        .iter()
        .filter(move |raw| is_model_runnable_on_host(&raw.id, &raw.engine, silicon))
        .map(|raw| (raw.id.as_str(), raw.name.as_str()))
}

pub(super) fn uses_external_decision_runtime(
    id: &str,
    engine: &str,
    curated: Option<&CatalogModelSpec>,
) -> bool {
    let eng = engine.to_ascii_lowercase();
    curated.is_some_and(CatalogModelSpec::is_external_decision_runtime)
        || id == "nvidia-nemotron-3.5-decision-8b-nvfp4"
        || eng.contains("vllm")
        || eng.contains("sglang")
}

fn map_tested_role(id: &str, role: &str) -> ModelCategoryTab {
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

fn speculative_tag(kind: SpeculativeDraftKind) -> Option<String> {
    match kind {
        SpeculativeDraftKind::DFlash2 => Some("1M Context · DFlash 2".into()),
        SpeculativeDraftKind::NativeMtp => Some("1M Context · MTP".into()),
        SpeculativeDraftKind::DSpark => Some("DSpark".into()),
        SpeculativeDraftKind::None => None,
    }
}

fn catalog_download_url(curated: Option<&CatalogModelSpec>, repo: &str, revision: &str) -> String {
    if let Some(file) = curated.and_then(|spec| spec.files.first()) {
        return file.download_url(DEFAULT_HUGGINGFACE_BASE_URL);
    }
    let rev = Format::pick(
        revision.is_empty() || revision.starts_with("pending"),
        "main",
        revision,
    );
    format!("{DEFAULT_HUGGINGFACE_BASE_URL}/{repo}/tree/{rev}")
}

fn disk_flags(
    host_installed: &[ModelInventoryEntry],
    observed: &BTreeMap<String, InstalledModelStatus>,
    id: &str,
    manifest: Option<&str>,
    pinned: Option<&str>,
) -> (bool, bool, u64) {
    let hit = |k: &str| k == id || manifest == Some(k) || pinned == Some(k);
    let host = host_installed.iter().find(|m| hit(&m.id));
    let obs = [pinned, Some(id), manifest]
        .into_iter()
        .flatten()
        .find_map(|k| observed.get(k))
        .or_else(|| {
            observed.values().find(|st| {
                hit(&st.spec.id)
                    || st.spec.manifest_name == id
                    || manifest == Some(st.spec.manifest_name.as_str())
            })
        });
    if host.is_some_and(|m| m.installed) || obs.is_some_and(|s| s.installed) {
        return (true, false, 0);
    }
    let partial = obs.map_or_else(|| host.is_some_and(|m| m.has_partials), |s| s.can_resume());
    let saved = obs.map_or(0, |s| s.installed_bytes.saturating_add(s.partial_bytes));
    (false, partial, saved)
}

fn hydrate_catalog_entry(
    mut entry: LocalModelEntry,
    manifest: Option<&str>,
    curated: Option<&CatalogModelSpec>,
    (raw_vision, raw_tools): (bool, bool),
    host_installed: &[ModelInventoryEntry],
    observed: &BTreeMap<String, InstalledModelStatus>,
) -> LocalModelEntry {
    let pinned = curated.map(|s| s.id.clone());
    let (installed, has_partials, partial_bytes) = disk_flags(
        host_installed,
        observed,
        &entry.id,
        manifest,
        pinned.as_deref(),
    );
    let frontier = frontier_model_by_id(&entry.id);
    entry.is_external_decision |= uses_external_decision_runtime(&entry.id, &entry.engine, curated);
    entry.chat_runnable = entry
        .category
        .chat_runnable(entry.context_tokens, entry.is_external_decision);
    entry.download_url = catalog_download_url(curated, &entry.repo, &entry.revision);
    entry.pinned_files = curated.map(|s| s.files.clone()).unwrap_or_default();
    entry.installed = installed;
    entry.has_partials = has_partials;
    entry.partial_bytes = partial_bytes;
    entry.pinned_catalog_id = pinned;
    entry.supports_vision = raw_vision || frontier.is_some_and(|p| p.supports_vision);
    entry.supports_tools = raw_tools && frontier.is_none_or(|p| p.supports_tools);
    entry.supports_unfiltered_lora = curated.is_some_and(|s| s.unfiltered_lora.is_some());
    if entry.highlight_tag.is_none() {
        entry.highlight_tag = frontier.and_then(|p| speculative_tag(p.speculative_kind));
    }
    entry
}

pub(crate) fn build_local_model_catalog(
    host_installed: &[ModelInventoryEntry],
    observed_statuses: &BTreeMap<String, InstalledModelStatus>,
    hw: &HostHardwareSummary,
) -> Vec<LocalModelEntry> {
    build_local_model_catalog_with_space(host_installed, observed_statuses, hw, None)
}

fn curated_catalog_with_fallbacks()
-> &'static (Vec<CatalogModelSpec>, BTreeMap<String, CatalogModelSpec>) {
    static CACHE: std::sync::OnceLock<(Vec<CatalogModelSpec>, BTreeMap<String, CatalogModelSpec>)> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let list = load_curated_catalog(None).unwrap_or_default();
        let by_name: BTreeSet<&str> = list.iter().map(|s| s.manifest_name.as_str()).collect();
        let mut fallbacks = BTreeMap::new();
        for raw in tested_models() {
            if !by_name.contains(raw.id.as_str())
                && let Some(name) = raw.built_in_model_name.as_deref()
                && !by_name.contains(name)
                && !fallbacks.contains_key(name)
                && let Ok(spec) = find_curated_model(name, None)
            {
                fallbacks.insert(name.to_owned(), spec);
            }
        }
        (list, fallbacks)
    })
}

pub(crate) fn build_local_model_catalog_with_space(
    host_installed: &[ModelInventoryEntry],
    observed_statuses: &BTreeMap<String, InstalledModelStatus>,
    hw: &HostHardwareSummary,
    free: Option<u64>,
) -> Vec<LocalModelEntry> {
    let (mut entries, mut seen_keys) = (Vec::new(), BTreeSet::new());
    let (curated_list, fallbacks) = curated_catalog_with_fallbacks();
    let curated_by_manifest: BTreeMap<_, _> = curated_list
        .iter()
        .map(|s| (s.manifest_name.as_str(), s))
        .collect();

    for raw in tested_models().iter().cloned() {
        if !is_model_runnable_on_host(&raw.id, &raw.engine, hw.is_apple_silicon()) {
            continue;
        }
        let manifest = raw.built_in_model_name.as_deref();
        let curated = curated_by_manifest
            .get(raw.id.as_str())
            .or_else(|| manifest.and_then(|n| curated_by_manifest.get(n)))
            .copied()
            .or_else(|| manifest.and_then(|n| fallbacks.get(n)));
        seen_keys.insert(raw.id.clone());
        seen_keys.extend(raw.built_in_model_name.clone());
        seen_keys.extend(curated.map(|s| s.id.clone()));
        let category = raw
            .catalog_category
            .map(ModelCategoryTab::from)
            .unwrap_or_else(|| map_tested_role(&raw.id, &raw.role));
        let entry = LocalModelEntry {
            id: raw.id,
            display_name: raw.name,
            category,
            engine: raw.engine,
            repo: raw.repo,
            revision: raw.revision,
            license: raw.license,
            summary: raw.used_for,
            evidence: raw.evidence,
            download_gb: raw.download_gb,
            working_memory_gb: raw.working_memory_gb,
            min_ram_gib: raw.min_ram_gib,
            context_tokens: raw.tested_context_tokens,
            opt_in_large: raw.min_ram_gib >= 64 || raw.download_gb >= 100.0,
            is_external_decision: raw.capabilities.decision,
            highlight_tag: raw.highlight_badge,
            ..Default::default()
        };
        entries.push(hydrate_catalog_entry(
            entry,
            manifest,
            curated,
            (raw.capabilities.images, raw.capabilities.tools),
            host_installed,
            observed_statuses,
        ));
    }

    for spec in curated_list {
        if seen_keys.contains(&spec.id)
            || seen_keys.contains(&spec.manifest_name)
            || !is_model_runnable_on_host(&spec.id, &spec.engine, hw.is_apple_silicon())
        {
            continue;
        }
        seen_keys.extend([spec.id.clone(), spec.manifest_name.clone()]);
        let min_ram = if spec.memory_gib.is_finite() {
            spec.memory_gib.ceil().clamp(4.0, 16_384.0) as u32
        } else {
            4
        };
        let opt_in_large = spec.requires_engram_ssd_streaming() || min_ram >= 48;
        let mut entry = hydrate_catalog_entry(
            LocalModelEntry {
                id: spec.id.clone(),
                display_name: spec.display_name.clone(),
                category: ModelCategoryTab::from(spec.catalog_category),
                engine: spec.engine.clone(),
                repo: spec.repo.clone(),
                revision: spec.revision.clone(),
                license: spec.license.clone(),
                summary: spec.summary.clone(),
                download_gb: (spec.total_bytes as f64) / 1_000_000_000.0,
                working_memory_gb: spec.memory_gib,
                min_ram_gib: min_ram,
                context_tokens: spec.context_tokens,
                opt_in_large,
                ..Default::default()
            },
            Some(&spec.manifest_name),
            Some(spec),
            (spec.has_mmproj, true),
            host_installed,
            observed_statuses,
        );
        if entry.highlight_tag.is_none() && opt_in_large {
            entry.highlight_tag = Some(format!("{} GB+ Opt-in", min_ram.max(64)));
        }
        entries.push(entry);
    }

    let priority = catalog_recommendation_priority(hw.ram_gib, hw.is_apple_silicon());
    // Keep hardware order among downloads that fit. Otherwise minimize the space to free.
    let pick = priority
        .iter()
        .filter_map(|&id| {
            entries
                .iter()
                .position(|e| e.id == id && e.chat_runnable && !e.is_external_decision)
        })
        .min_by_key(|&ix| {
            let m = &entries[ix];
            let missing = m.disk_shortfall(free).unwrap_or(0);
            let manual = !m.installed && m.pinned_catalog_id.is_none();
            (missing > 0, manual, missing)
        });
    if let Some(ix) = pick {
        entries[ix].recommended_for_host = true;
    }
    entries
}

/// Appends Swarm-adopted and locally imported models from the off-lock picker cache (zero disk I/O).
pub(crate) fn append_adopted_local_models(
    entries: &mut Vec<LocalModelEntry>,
    picker_models: &[LocalPickerModel],
) {
    let mut existing: BTreeSet<String> = entries.iter().map(|e| e.id.clone()).collect();
    for m in picker_models {
        if !m.imported || !m.installed || !existing.insert(m.model_id.clone()) {
            continue;
        }
        let download_gb = (m.total_bytes as f64) / 1_000_000_000.0;
        let is_external_decision = uses_external_decision_runtime(&m.model_id, &m.engine, None);
        let chat_runnable = m.runnable_on_host && !is_external_decision;
        let summary = if chat_runnable {
            format!(
                "Verified local/Swarm bundle ({}) ready for on-device Local Chat.",
                m.manifest_name
            )
        } else {
            format!(
                "Verified local/Swarm bundle ({}) — {} weights are not runnable on this host.",
                m.manifest_name, m.engine
            )
        };
        entries.push(LocalModelEntry {
            id: m.model_id.clone(),
            display_name: m.display_name.clone(),
            category: ModelCategoryTab::EverydayAgentic,
            engine: m.engine.clone(),
            repo: format!("local/{}", m.manifest_name),
            revision: "sha256-verified".into(),
            download_url: format!("local://{}", m.manifest_name),
            license: "Verified local / Swarm".into(),
            summary,
            download_gb,
            working_memory_gb: (download_gb * 1.2).max(1.0),
            min_ram_gib: 8,
            context_tokens: if m.context_tokens > 0 {
                m.context_tokens
            } else {
                8_192
            },
            installed: true,
            supports_tools: true,
            is_external_decision,
            chat_runnable,
            highlight_tag: Some("Swarm / Local Adopted".into()),
            ..Default::default()
        });
    }
}

pub(crate) fn is_model_selected(m: &LocalModelEntry, selected_id: Option<&str>) -> bool {
    selected_id.is_some_and(|sel| sel == m.id || m.pinned_catalog_id.as_deref() == Some(sel))
}

#[derive(Clone, Default)]
pub(crate) struct ModelsCatalogView {
    pub all_models: Arc<Vec<LocalModelEntry>>,
    pub cat_models: Arc<Vec<LocalModelEntry>>,
    pub observed_rc: Rc<BTreeMap<String, InstalledModelStatus>>,
    pub search_hit: Option<&'static str>,
    pub recommended_ix: Option<usize>,
    pub rec_in_cat: bool,
    pub installed_count: usize,
    pub fit_count: usize,
}

#[derive(Default)]
pub(crate) struct ModelsCatalogCache {
    all_key: Option<u64>,
    cat_key: Option<u64>,
    view: ModelsCatalogView,
}

impl ModelsCatalogCache {
    pub(crate) fn resolve(
        &mut self,
        (host_installed, observed, adopted, hw): (
            &[ModelInventoryEntry],
            &BTreeMap<String, InstalledModelStatus>,
            &[LocalPickerModel],
            &HostHardwareSummary,
        ),
        (free, break_mode, active_cat): (Option<u64>, BreakUiMode, ModelCategoryTab),
        (search_model, selected_model, active_dl): (
            Option<&'static str>,
            Option<&str>,
            Option<&crate::spheres::local::model_download::ActiveDownloadView>,
        ),
    ) -> ModelsCatalogView {
        let mut h = DefaultHasher::new();
        std::mem::discriminant(&break_mode).hash(&mut h);
        (free, host_installed.len(), observed.len()).hash(&mut h);
        for m in host_installed {
            (&m.id, m.installed, m.has_partials).hash(&mut h);
        }
        for (k, s) in observed {
            (k, &s.spec.id, &s.spec.manifest_name, s.installed).hash(&mut h);
            (s.has_partials, s.installed_bytes, s.partial_bytes).hash(&mut h);
        }
        for m in adopted.iter().filter(|m| m.imported && m.installed) {
            (&m.model_id, &m.display_name, &m.manifest_name, &m.engine).hash(&mut h);
            (m.total_bytes, m.context_tokens, m.runnable_on_host).hash(&mut h);
        }
        let all_key = h.finish();
        if self.all_key != Some(all_key) {
            let mut live = build_local_model_catalog_with_space(host_installed, observed, hw, free);
            append_adopted_local_models(&mut live, adopted);
            let all = crate::spheres::local::break_ui::apply_models_break_ui(live, break_mode);
            self.view.installed_count = all.iter().filter(|m| m.installed).count();
            self.view.recommended_ix = all.iter().position(|m| m.recommended_for_host);
            self.view.all_models = Arc::new(all);
            self.view.observed_rc = Rc::new(observed.clone());
            self.all_key = Some(all_key);
            self.cat_key = None;
        }
        let mut ch = DefaultHasher::new();
        let dl_key = active_dl.map(|d| (&d.catalog_key, &d.spec_id, &d.manifest_name));
        (all_key, active_cat, search_model, selected_model, dl_key).hash(&mut ch);
        let cat_key = ch.finish();
        if self.cat_key != Some(cat_key) {
            let (ram, best_id) = (hw.ram_gib, best_fit_orcarouter_mlx_id(hw));
            let result = search_model.filter(|id| self.view.all_models.iter().any(|m| m.id == *id));
            let mut cat: Vec<_> = self
                .view
                .all_models
                .iter()
                .filter(|m| {
                    result.map_or_else(|| model_matches_category(m, active_cat), |id| m.id == id)
                })
                .cloned()
                .collect();
            let unc = active_cat == ModelCategoryTab::UncensoredAbliterated;
            let rank = |m: &LocalModelEntry| {
                let dl = active_dl
                    .is_some_and(|d| d.matches_model(&m.id, m.pinned_catalog_id.as_deref()));
                let best = unc && best_id == Some(m.id.as_str()) && ram >= m.min_ram_gib;
                (
                    m.installed,
                    is_model_selected(m, selected_model),
                    dl,
                    m.has_partials,
                    m.min_ram_gib <= ram,
                    m.recommended_for_host,
                    best,
                )
            };
            cat.sort_by(|a, b| match rank(b).cmp(&rank(a)) {
                std::cmp::Ordering::Equal if unc => {
                    b.working_memory_gb.total_cmp(&a.working_memory_gb)
                }
                ord => ord,
            });
            self.view.search_hit = result;
            self.view.fit_count = cat.iter().filter(|m| m.min_ram_gib <= ram).count();
            self.view.rec_in_cat = self
                .view
                .recommended_ix
                .and_then(|ix| self.view.all_models.get(ix))
                .is_some_and(|r| cat.iter().any(|m| m.id == r.id));
            self.view.cat_models = Arc::new(cat);
            self.cat_key = Some(cat_key);
        }
        self.view.clone()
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
                "Isolated Linux checks are not supported on Intel macOS. \
                 File review, apply, and undo stay available everywhere.",
                "Isolated Linux checks are not supported on this architecture. \
                 File review, apply, and undo stay available everywhere.",
            ),
            Self::PrivateCloudSandbox => match ExecutionBackendDescriptor::current().kind {
                ExecutionHostBackendKind::MacOsVirtualizationFramework => {
                    "Optional Linux guest and isolation runtimes. Execution-only Linux \
                     checks run offline via Virtualization.framework once installed."
                }
                ExecutionHostBackendKind::LinuxKvmFirecracker => {
                    "Optional Linux guest and isolation runtimes. Linux x86_64/aarch64 \
                     uses KVM/Firecracker once a matching pinned guest pack is staged; \
                     file review, apply, and undo stay available everywhere."
                }
                ExecutionHostBackendKind::WindowsHyperVHcs => {
                    "Optional Linux guest and isolation runtimes. Windows 11 x64 uses \
                     Hyper-V HCS once a matching pinned guest pack and helper are \
                     staged; file review, apply, and undo stay available everywhere."
                }
            },
            Self::PrivateMoneyTor => "Optional tools for Private Funds. Downloads require Tor.",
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

/// Render from the current workspace scan without touching disk on each frame.
pub(crate) fn build_categorized_offline_packs(
    levels: &BTreeMap<String, u8>,
    card_meta: &BTreeMap<&'static str, PackCardMeta>,
    dataset_installed: &BTreeMap<&'static str, DatasetDisk>,
    runtime_statuses: &BTreeMap<&'static str, RuntimePackStatus>,
) -> Vec<CategorizedOfflinePack> {
    let packs = runtime_pack_catalog().iter().map(|&spec| {
        let meta = card_meta.get(spec.id);
        let bytes = runtime_statuses
            .get(spec.id)
            .and_then(RuntimePackStatus::bytes_on_disk)
            .unwrap_or(spec.size_bytes);
        let group = match spec.group {
            RuntimePackGroup::LocalAi => OfflinePackGroup::LocalAi,
            RuntimePackGroup::PrivateCloudSandbox => OfflinePackGroup::PrivateCloudSandbox,
            RuntimePackGroup::PrivateMoney => OfflinePackGroup::PrivateMoneyTor,
        };
        CategorizedOfflinePack {
            id: spec.id.to_owned(),
            group,
            name: spec.title.to_owned(),
            summary: spec.note.to_owned(),
            source_url: meta
                .map_or(RELEASES_FALLBACK_URL, |c| c.source_url.as_str())
                .to_owned(),
            installed_files: meta.map_or(0, |m| m.installed_files),
            total_files: meta.map_or(0, |m| m.total_files),
            size_label: Format::bytes(bytes),
            requires_tor: spec.requires_tor,
            searchable: false,
        }
    });
    let datasets = DATASETS.iter().map(|ds| {
        let level = levels.get(ds.id).copied().unwrap_or(1);
        let files = ds.files.iter().filter(|f| f.min_level <= level);
        CategorizedOfflinePack {
            id: ds.id.to_owned(),
            group: OfflinePackGroup::LocalAi,
            name: ds.name.into(),
            summary: ds.subtitle_pc.into(),
            source_url: ds.website_url.clone(),
            installed_files: dataset_installed.get(ds.id).map_or(0, |d| d.installed),
            total_files: files.clone().count(),
            size_label: Format::bytes(files.map(|f| f.bytes).sum()),
            requires_tor: false,
            searchable: ds.searchable,
        }
    });
    packs.chain(datasets).collect()
}

pub(crate) fn inspect_kv_cache_readonly(data_dir: &Path) -> (usize, u64) {
    cloak_desktop_service::domains::host_fs_ops::inspect_kv_cache_readonly(data_dir)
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
                    8 | 12 => "qwen35-4b",
                    16 => "inkling-mini-ora-2.6bpw",
                    _ => cloak_core::models::MUSE_GLIMMER_15_Q4_XL,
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
        assert!(glimmer.supports_tools);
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
