//! Per-window GPUI state for the 7-Pillar / 17-Page Local Workspace.
//!
//! Stored in a GPUI `Global` keyed by `window_id` so multiple windows never collide and
//! `workspace.rs` stays strictly untouched. Enforces:
//! - Monotonic generation tokens (`download_gen`, `scan_gen`, `import_gen`, `benchmark_gen`,
//!   `bench_submit_gen`, `legacy_import_gen`, `pqc_audit_gen`, `pqc_probe_gen`)
//! - Unconditional teardown when policy downgrades to `Local only` or `Offline Session`
//! - Read-only snapshot access (zero mutation during listing/rendering)

use crate::spheres::local::break_ui::{LocalInboxEntry, SnapshotRow};
use crate::spheres::local::catalog::{ModelCategoryTab, ModelsCatalogCache};
use crate::spheres::local::engines::{LocalEnginesInputs, LocalEnginesState};
use crate::spheres::local::model_download::ActiveModelDownload;
use crate::spheres::local::registry::{LocalPage, direct_downloads_allowed};
use cloak_core::local_models_studio::{
    HfMlxInspection, HfRepoInspection, HfSearchResponse, ModelArtifact, PinnedArtifactStoreData,
};
use cloak_core::models::{CatalogModelSpec, InstalledModelStatus};
use cloak_core::notebooks::{
    NotebookDocument, NotebookLibrarySnapshot, NotebookTemplateKind, ProposedCellEdit,
    build_template_cells, render_marimo_source,
};
use cloak_core::pqc_audit::{PqcAuditReport, PqcTlsProbeResult};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::benchmarks::{
    ActiveBenchmarkHandle, ActiveBenchmarkSubmitHandle, BenchProgress, BenchmarkSubmitPreview,
    StoredBenchReceipt,
};
use cloak_desktop_service::domains::legacy_chat_import::{LegacyChatImportReport, LegacyStoreKind};
use cloak_desktop_service::domains::local_runtime::websites::{
    SavedWebsiteEntry, WebsitePageRecord, WebsitePreviewRecord, WebsiteSearchMatch,
};
use cloak_desktop_service::domains::preferences::OnefoldImportPreviewWithConflicts;
use cloak_desktop_service::{
    ArchiveRestorePreview, ArchiveRestoreSelection, BUILTIN_RENEWAL_RECIPE_ID,
    CloudRecipeBriefPreview, DocumentRecipe, KvCacheRuntimeSnapshot, PersistedImportedModel,
    RecipeComparisonReport, RecipeReadinessCheckItem, RecipeRunResult,
    SecretsBrokerRuntimeSnapshot,
};
use gpui_kit::component::VirtualListScrollHandle;
use gpui_kit::component::diff::{DiffFile, DiffMode, DiffState};
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

pub(crate) type FileStamp = (SystemTime, u64);
pub(crate) type BenchStoreStamp = (Option<FileStamp>, Option<FileStamp>);

// Define each tab's position, element ID and label together.
macro_rules! local_tabs {
    (
        $(#[$doc:meta])*
        pub(crate) enum $tab:ident {
            $($(#[$attr:meta])* $variant:ident => ($id:literal, $label:literal),)+
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub(crate) enum $tab {
            $($(#[$attr])* $variant,)+
        }

        impl $tab {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            pub const fn id(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)+
                }
            }

            pub const fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)+
                }
            }
        }
    };
}

local_tabs! {
    /// Sub-workbench tabs inside `Local -> Models`.
    pub(crate) enum StudioToolTab {
        #[default]
        StudioInspector => ("studio-tab-inspector", "GGUF & HF Studio"),
        LoraSpeculative => ("studio-tab-lora-spec", "LoRA & Speculative"),
        KvCache => ("studio-tab-kv-cache", "KV Cache"),
        PowerTools => ("studio-tab-power", "Power Tools"),
        StagedDecision => ("studio-tab-decision", "Staged Decision"),
    }
}

/// Transport mode inside `Local -> Swarm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SwarmTransportMode {
    #[default]
    ParallelHttps8x,
    ConfinedP2p,
}

/// Mirror preset for OpenFace catalog & snapshot control-plane queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SwarmMirrorChoice {
    #[default]
    OpenFaceCo,
    TorOnion,
    CustomHttps,
}

/// Sub-workbench tabs inside `Local -> Swarm` advanced tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SwarmToolsTab {
    #[default]
    SeedingPolicy,
    PackLocalDir,
    InspectVerify,
}

/// Scope passed to the `cloak-web` offline website capture helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum WebsiteImportScope {
    #[default]
    Page,
    Site,
}

impl WebsiteImportScope {
    pub const fn cli_arg(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Site => "site",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Page => "Single Page",
            Self::Site => "Site Docs",
        }
    }
}

/// Cancellation handle for an active off-UI-thread `cloak-web` capture.
pub(crate) struct ActiveWebsiteImportHandle {
    pub url: String,
    pub scope: WebsiteImportScope,
    pub cancel: Arc<AtomicBool>,
    pub finished: smol::channel::Receiver<()>,
}

impl Drop for ActiveWebsiteImportHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Explicit state machine for `Local -> Websites` capture, preview, and retry.
#[derive(Default)]
pub(crate) enum WebsiteImportPhase {
    #[default]
    Idle,
    InProgress {
        handle: ActiveWebsiteImportHandle,
    },
    Preview {
        url: String,
        scope: WebsiteImportScope,
        preview: WebsitePreviewRecord,
        saving: bool,
    },
    Failed {
        url: String,
        scope: WebsiteImportScope,
        message: String,
    },
}

/// Reopened persisted website snapshot displayed in the offline reader.
#[derive(Debug, Clone)]
pub(crate) struct OpenedWebsiteView {
    pub record: SavedWebsiteEntry,
    pub pages: Vec<WebsitePageRecord>,
    pub selected_page_ix: usize,
}

local_tabs! {
    /// Sub-tabs inside `Local -> Recipes` separating the `0.11.5` document-recipe shelf from the
    /// Wave 6B Scrubbed Chat JSONL dataset builder.
    pub(crate) enum RecipesSubTab {
        #[default]
        RunRecipe => ("recipes-tab-run", "Run Recipe"),
        DraftManage => ("recipes-tab-draft", "Draft & Manage"),
        OfflineReadiness => ("recipes-tab-readiness", "Offline Readiness"),
        ScrubbedJsonl => ("recipes-tab-jsonl", "Scrubbed Chat JSONL"),
    }
}

pub(crate) type StudioTaskAbort = crate::state::AbortSlot;

/// Verified fresh passage opened from a `Local -> Recipes` match or comparison finding.
#[derive(Debug, Clone)]
pub(crate) struct VerifiedRecipeCitation {
    pub relative_path: String,
    pub citation: String,
    pub passage: String,
    pub folder_name: String,
}

/// Real Privacy-Shield-scrubbed recipe preview over actual local workspace turns.
#[derive(Debug, Clone)]
pub(crate) struct RecipePreviewResult {
    pub format: &'static str,
    pub thread_count: usize,
    pub raw_turn_count: usize,
    pub included_record_count: usize,
    pub deduped_count: usize,
    pub secrets_redacted: usize,
    pub output_bytes: usize,
    pub approx_tokens: usize,
    pub full_jsonl: String,
    pub preview_excerpt: String,
    pub truncated_preview: bool,
}

// Keep nonstandard defaults beside their fields so a new field only needs one declaration.
macro_rules! local_ui_state {
    ($name:ident, $($(#[$attr:meta])* $vis:vis $field:ident: $ty:ty $(= $initial:expr)?,)*) => {
        /// Per-window UI state entity for `CloakSphere::Local`.
        pub(crate) struct $name {
            $($(#[$attr])* $vis $field: $ty,)*
        }

        impl Default for $name {
            fn default() -> Self {
                Self {
                    $($(#[$attr])* $field: local_ui_state!(@init $($initial)?),)*
                }
            }
        }
    };
    (@init $initial:expr) => { $initial };
    (@init) => { Default::default() };
}
pub(super) use local_ui_state;

#[derive(Clone)]
pub(crate) struct CaptureReview {
    pub origin: Option<cloak_desktop_service::SaveAckScope>,
    pub warning: Option<String>,
}

local_ui_state! {
    LocalUiState,
    pub bound_window_id: Option<WindowId>,
    pub _window_close_sub: Option<Subscription>,
    pub _app_quit_sub: Option<Subscription>,
    pub _session_policy_sub: Option<Subscription>,
    pub _pqc_probe_input_sub: Option<Subscription>,
    pub active_page: LocalPage = LocalPage::AiProfile,
    pub page_initialized: bool,
    pub last_policy_epoch: u64,
    pub last_locked: bool,
    pub last_online_allowed: bool,

    // Dev-only /break-ui controls
    pub narrow_320_preview: bool,
    pub show_agent_details: bool,

    // Monotonic generation tokens (Invariant #2)
    pub download_gen: u64 = 1,
    pub model_disk_scan_gen: u64 = 1,
    pub import_gen: u64 = 1,
    #[cfg(all(feature = "hkv-lab", debug_assertions))]
    pub(super) hkv_lab: super::hkv_lab::Viewer,
    pub benchmark_gen: u64 = 1,
    pub bench_submit_gen: u64 = 1,
    pub legacy_import_gen: u64 = 1,
    pub pqc_audit_gen: u64 = 1,
    pub pqc_probe_gen: u64 = 1,
    pub notebook_load_gen: u64 = 1,
    pub notebook_mutate_gen: u64 = 1,
    pub notebook_launch_gen: u64 = 1,
    pub website_load_gen: u64 = 1,
    pub website_import_gen: u64 = 1,
    pub website_save_gen: u64 = 1,
    pub website_open_gen: u64 = 1,
    pub website_delete_gen: u64 = 1,
    pub website_search_gen: u64 = 1,
    pub recipe_gen: u64 = 1,
    pub kv_cache_gen: u64 = 1,
    pub inference_policy_gen: u64 = 1,
    pub studio_inspect_gen: u64 = 1,
    pub studio_search_gen: u64 = 1,
    pub studio_import_gen: u64 = 1,
    pub secrets_broker_gen: u64 = 1,
    pub recipes_load_gen: u64 = 1,
    pub recipes_mutate_gen: u64 = 1,
    pub recipes_run_gen: u64 = 1,
    pub recipes_verify_gen: u64 = 1,
    pub recipes_export_gen: u64 = 1,
    pub recipes_readiness_gen: u64 = 1,
    pub archive_v2_gen: u64 = 1,
    pub snapshot_restore_gen: u64 = 1,

    // Transient notices & cross-sphere return link
    pub status_notice: Option<String>,
    pub model_download_notice: Option<String>,
    pub media_unavailable_notice: bool,
    pub return_deep_link: Option<(&'static str, &'static str)>,

    // Models & Benchmarks
    pub model_category: ModelCategoryTab = ModelCategoryTab::EverydayAgentic,
    pub models_tour_step: Option<usize>,
    pub studio_tab: StudioToolTab = StudioToolTab::StudioInspector,
    pub selected_model_id: Option<String>,
    pub search_model: Option<&'static str>,
    pub override_gen: u64,
    pub override_notice: Option<String>,
    pub fixture_revealer: Option<fn(&std::process::Command) -> bool>,
    pub blocked_download_label: Option<String>,
    pub active_download: Option<ActiveModelDownload>,
    pub local_models_dir_scanned: bool,
    pub observed_model_statuses: BTreeMap<String, InstalledModelStatus>,
    pub pending_model_inspections: BTreeMap<String, CatalogModelSpec>,
    pub kv_cache_sealed: bool,
    pub kv_cache_entries: usize,
    pub kv_cache_bytes: u64,
    pub kv_cache_snapshot: Option<KvCacheRuntimeSnapshot>,
    pub kv_cache_busy: bool,
    pub inference_policy_loaded: bool,
    pub studio_format_mlx: bool,
    pub studio_inspecting: bool,
    pub studio_searching: bool,
    pub studio_importing: bool,
    pub studio_inspect_abort: Option<StudioTaskAbort>,
    pub studio_search_abort: Option<StudioTaskAbort>,
    pub studio_local_artifact: Option<ModelArtifact>,
    pub studio_hf_gguf: Option<HfRepoInspection>,
    pub studio_hf_mlx: Option<HfMlxInspection>,
    pub studio_hf_selected_candidate: Option<String>,
    pub studio_hf_search: Option<HfSearchResponse>,
    pub studio_error: Option<String>,
    pub studio_imported_models: Vec<PersistedImportedModel>,
    pub studio_pinned_store: PinnedArtifactStoreData,
    pub staged_decision_enabled: bool,
    pub thinking_budget_tokens: u32 = 2048,
    pub repetition_guard_enabled: bool = true,
    pub speculative_mode: &'static str = "DFlash 2 / MTP",
    pub lora_unfiltered_enabled: bool,
    pub engines: LocalEnginesState,
    pub bench_suite: &'static str = "speed-mem-v1",
    pub bench_running: bool,
    pub bench_receipts_loaded: bool,
    pub bench_store_stamp: Option<BenchStoreStamp>,
    pub bench_receipts: Vec<StoredBenchReceipt>,
    pub active_benchmark: Option<ActiveBenchmarkHandle>,
    pub bench_progress: Option<BenchProgress>,
    pub active_bench_submit: Option<ActiveBenchmarkSubmitHandle>,
    pub bench_pending_submit_preview: Option<BenchmarkSubmitPreview>,
    pub bench_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub models_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub models_cache: std::cell::RefCell<ModelsCatalogCache>,

    // Swarm
    pub swarm_transport: SwarmTransportMode = SwarmTransportMode::ParallelHttps8x,
    pub swarm_mirror: SwarmMirrorChoice = SwarmMirrorChoice::OpenFaceCo,
    pub swarm_via_tor: bool,
    pub swarm_allow_dht: bool,
    pub swarm_quant_filter: String,
    pub swarm_seeding_enabled: bool,
    pub swarm_upload_kib_s: u32 = 512,
    pub swarm_storage_budget_gib: u64 = 50,
    pub swarm_endangered_rescue: bool,
    pub swarm_cow_cross_seed: bool = true,
    pub swarm_tools_tab: SwarmToolsTab = SwarmToolsTab::SeedingPolicy,
    pub swarm_pack_license: &'static str = "Apache-2.0",
    pub swarm_sha_include_pf: bool,
    pub swarm_pending_p2p_repo: Option<String>,
    pub swarm_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),

    // Files / Websites / Notebooks / Recipes
    pub rag_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub rag_renewal_notice: Option<String>,
    pub website_library_loading: bool,
    pub website_library_loaded: bool,
    pub website_scope: WebsiteImportScope = WebsiteImportScope::Page,
    pub website_records: Vec<SavedWebsiteEntry>,
    pub website_import_phase: WebsiteImportPhase = WebsiteImportPhase::Idle,
    pub website_opened: Option<OpenedWebsiteView>,
    pub website_store_notice: Option<String>,
    pub website_search_query: String,
    pub website_searching: bool,
    pub website_search_hits: Vec<WebsiteSearchMatch>,
    pub websites_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub notebook_selected_id: String = "bioemu2-mlx".into(),
    pub notebook_selected_doc_id: Option<String>,
    pub notebook_pending_target_doc_id: Option<String>,
    pub notebook_selected_revision: u64,
    pub notebook_library_loading: bool,
    pub notebook_library_loaded: bool,
    pub notebook_library_snapshot: Option<NotebookLibrarySnapshot>,
    pub notebook_diff_mode: DiffMode = DiffMode::Unified,
    pub notebook_diff_label: String,
    pub notebook_diff_state: Option<Entity<DiffState>>,
    pub notebook_launch_notice: Option<String>,
    pub notebook_error_notice: Option<String>,
    pub recipe_format: &'static str = "ChatML JSONL",
    pub recipe_running: bool,
    pub recipe_preview: Option<RecipePreviewResult>,
    pub recipes_tab: RecipesSubTab = RecipesSubTab::RunRecipe,
    pub recipes_loaded: bool,
    pub recipes_shelf: Vec<DocumentRecipe> = vec![DocumentRecipe::built_in_renewal_review()],
    pub recipes_shelf_error: Option<String>,
    pub recipes_selected_id: String = BUILTIN_RENEWAL_RECIPE_ID.into(),
    pub recipes_selected_collection_id: Option<String>,
    pub recipes_selected_collection_fp: Option<(String, PathBuf, u64)>,
    pub recipes_editing_id: Option<String>,
    pub recipes_running_match: bool,
    pub recipes_exporting: bool,
    pub recipes_readiness_running: bool,
    pub recipes_run_result: Option<RecipeRunResult>,
    pub recipes_comparison: Option<RecipeComparisonReport>,
    pub recipes_verified_citation: Option<VerifiedRecipeCitation>,
    pub recipes_citation_error: Option<String>,
    pub recipes_export_notice: Option<String>,
    pub recipes_cloud_preview: Option<CloudRecipeBriefPreview>,
    pub recipes_cloud_error: Option<String>,
    pub recipes_readiness_checks: Vec<RecipeReadinessCheckItem>,
    pub recipes_only_matched_docs: bool,
    pub recipes_last_policy_epoch: u64,

    // Voice & Media
    pub voice_translate_pair: (&'static str, &'static str) = ("English", "Spanish"),
    pub translation_gen: u64,
    pub translating: bool,
    pub translation: Option<String>,
    pub media_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),

    // Inbox, AI Profile (Onefold v0.2.3), Memory & Projects
    pub memory: Option<super::memory::MemoryEditor>,
    pub inbox_items: Vec<LocalInboxEntry>,
    pub inbox_disk_loaded: bool,
    pub inbox_file_stamp: Option<(SystemTime, u64)>,
    pub inbox_corrupt_notice: Option<String>,
    pub inbox_selected_id: Option<String>,
    pub inbox_edit: Option<super::profile_security::InboxEdit>,
    pub inbox_importing: Option<u64>,
    pub profile_importing: Option<u64>,
    pub inbox_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub snapshots: Vec<SnapshotRow>,
    pub snapshots_disk_loaded: bool,
    pub snapshots_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub snapshot_restore_confirm_id: Option<String>,
    pub snapshot_restore_busy: bool,
    pub project_name_input: Option<Entity<InputState>>,
    pub project_notes_input: Option<Entity<InputState>>,
    pub prefs_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub active_pending_guide_id: Option<String>,
    pub onefold_preview: Option<OnefoldImportPreviewWithConflicts>,
    pub onefold_accept_busy: bool,
    pub onefold_selected_core: BTreeSet<usize>,
    pub onefold_selected_guides: BTreeSet<String>,
    pub onefold_import_error: Option<String>,
    pub capture_review: Option<CaptureReview>,

    // Quill
    pub quill_sizing: Option<cloak_desktop_service::domains::quill::daily::Lane>,
    pub quill_mode: Option<cloak_core::predict::desk::Mode>,
    pub(super) predict_page: [super::quill_assist::Page; 3],
    pub quill_question: [Option<(Entity<InputState>, Entity<InputState>)>; 3],
    pub quill_markets_scroll: Option<gpui_kit::ListState>,
    pub quill_expiry: Option<(chrono::DateTime<chrono::Local>, gpui_kit::Task<()>)>,
    pub quill_filter: Option<Entity<InputState>>,
    pub quill_list: Option<gpui_kit::ListState>,
    pub(super) quill_replay: Option<super::quill_replay::Replay>,
    pub quill_forget: Option<uuid::Uuid>,
    pub quill_notice: Option<String>,
    pub quill_focus_task: Option<uuid::Uuid>,

    // Skycloak Guide & Computer Controller
    pub skycloak_gen: u64,
    pub skycloak_busy: bool,
    pub skycloak_notice: Option<String>,
    pub skycloak_show_details: bool,

    // Lazy GPUI InputState entities initialized via `ensure_local_inputs(window, cx)`
    pub capture_input: Option<Entity<InputState>>,
    pub pending_guide_edit_input: Option<Entity<InputState>>,
    pub onefold_path_input: Option<Entity<InputState>>,
    pub swarm_filter_input: Option<Entity<InputState>>,
    pub swarm_mirror_custom_input: Option<Entity<InputState>>,
    pub swarm_include_input: Option<Entity<InputState>>,
    pub swarm_pack_dir_input: Option<Entity<InputState>>,
    pub swarm_pack_repo_input: Option<Entity<InputState>>,
    pub swarm_pack_rev_input: Option<Entity<InputState>>,
    pub swarm_inspect_input: Option<Entity<InputState>>,
    pub swarm_sha256_input: Option<Entity<InputState>>,
    pub swarm_offline_sha256_input: Option<Entity<InputState>>,
    pub swarm_serverless_input: Option<Entity<InputState>>,
    pub swarm_pointer_input: Option<Entity<InputState>>,
    pub swarm_pirateface_repo_input: Option<Entity<InputState>>,
    pub rag_filter_input: Option<Entity<InputState>>,
    pub website_url_input: Option<Entity<InputState>>,
    pub website_search_input: Option<Entity<InputState>>,
    pub website_question_input: Option<Entity<InputState>>,
    pub bench_endpoint_input: Option<Entity<InputState>>,
    pub bench_model_input: Option<Entity<InputState>>,
    pub inbox_note_input: Option<Entity<InputState>>,
    pub pqc_probe_host_input: Option<Entity<InputState>>,
    pub legacy_import_path_input: Option<Entity<InputState>>,
    pub notebook_import_path_input: Option<Entity<InputState>>,
    pub studio_local_path_input: Option<Entity<InputState>>,
    pub studio_hf_repo_input: Option<Entity<InputState>>,
    pub studio_hf_search_input: Option<Entity<InputState>>,
    pub recipes_brief_input: Option<Entity<InputState>>,
    pub recipes_title_input: Option<Entity<InputState>>,
    pub recipes_phrases_input: Option<Entity<InputState>>,

    // Secrets & SSH + nested Local PQC Audit (always run off UI thread)
    pub secrets_broker_running: bool,
    pub secrets_broker_busy: bool,
    pub secrets_broker_loaded: bool,
    pub secrets_broker_snapshot: Option<SecretsBrokerRuntimeSnapshot>,
    pub git_signing_only: bool,
    pub pqc_audit_running: bool,
    pub pqc_audit_report: Option<PqcAuditReport>,
    pub pqc_audit_error: Option<String>,
    pub pqc_audit_notice: Option<String>,
    pub pqc_selected_cookbook: Option<String>,
    pub pqc_show_not_in_use: bool,
    pub pqc_show_live_probe: bool,
    pub pqc_probe_running: bool,
    pub pqc_probe_via_tor: bool,
    pub pqc_probe_result: Option<PqcTlsProbeResult>,
    pub pqc_probe_error: Option<String>,
    pub pqc_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),

    // Offline Packs, Archive v2, Legacy Chat Continuity, Local Access
    pub offline_pack_levels: BTreeMap<String, u8> = BTreeMap::from([("devdocs".into(), 1), ("kiwix".into(), 1)]),
    pub packs_scroll: VirtualListScrollHandle = VirtualListScrollHandle::new(),
    pub legacy_import_running: bool,
    pub legacy_import_kind: Option<LegacyStoreKind>,
    pub legacy_import_report: Option<LegacyChatImportReport>,
    pub legacy_import_error: Option<String>,
    pub archive_v2_busy: bool,
    pub archive_v2_include_folder: bool,
    pub archive_v2_selected_folder: Option<PathBuf>,
    pub archive_v2_preview: Option<ArchiveRestorePreview>,
    pub archive_v2_selection: ArchiveRestoreSelection,
    pub archive_v2_verified_pass: Option<cloak_core::credentials::WalletSigningKey>,
    pub archive_v2_notice: Option<String>,
    pub archive_v2_error: Option<String>,
    pub archive_v2_restored_folder: Option<PathBuf>,
    pub archive_v2_pass_input: Option<Entity<InputState>>,
    pub archive_v2_confirm_input: Option<Entity<InputState>>,
    pub _archive_v2_input_subs: Vec<Subscription>,
}

impl LocalUiState {
    pub(super) fn finish_page_change(&mut self, previous: LocalPage) {
        if previous != self.active_page {
            match previous {
                LocalPage::Engines => self.engines.cancel_server_scan(),
                #[cfg(all(feature = "hkv-lab", debug_assertions))]
                LocalPage::Benchmarks => self.hkv_lab.clear(),
                _ => {}
            }
        }
    }

    pub(super) fn invalidate_pqc_probe(&mut self) {
        self.pqc_probe_gen = self.pqc_probe_gen.saturating_add(1);
        self.pqc_probe_running = false;
        self.pqc_probe_error = None;
        self.pqc_probe_result = None;
    }

    fn cancel_online_jobs(&mut self, all_jobs: bool) -> Option<(CatalogModelSpec, PathBuf)> {
        self.invalidate_pqc_probe();
        let mut aborted_model = None;
        if let Some(mut download) = self.active_download.take() {
            download.cancel_and_abort();
            if !all_jobs {
                aborted_model = Some((download.spec.clone(), download.models_dir.clone()));
            }
        }
        self.download_gen = self.download_gen.saturating_add(1);
        if let Some(mut sub) = self.active_bench_submit.take() {
            sub.cancel_and_abort();
        }
        self.bench_submit_gen = self.bench_submit_gen.saturating_add(1);
        self.bench_pending_submit_preview = None;
        self.swarm_seeding_enabled = false;
        self.swarm_allow_dht = false;
        self.swarm_endangered_rescue = false;
        self.swarm_pending_p2p_repo = None;
        if matches!(
            self.website_import_phase,
            WebsiteImportPhase::InProgress { .. }
        ) {
            self.website_import_phase = WebsiteImportPhase::Idle;
        }
        self.website_import_gen = self.website_import_gen.saturating_add(1);
        // Local file inspection shares the busy indicator with remote lookup. Only the
        // remote job has an abort handle. A network policy change must leave local reads alone.
        if all_jobs || self.studio_inspect_abort.is_some() {
            if let Some(ab) = self.studio_inspect_abort.take() {
                ab.abort_now();
            }
            self.studio_inspect_gen = self.studio_inspect_gen.saturating_add(1);
            self.studio_inspecting = false;
        }
        if all_jobs || self.studio_search_abort.is_some() {
            if let Some(ab) = self.studio_search_abort.take() {
                ab.abort_now();
            }
            self.studio_search_gen = self.studio_search_gen.saturating_add(1);
            self.studio_searching = false;
        }
        self.recipes_cloud_preview = None;
        self.recipes_cloud_error = None;
        if all_jobs {
            self.onefold_accept_busy = false;
            self.import_gen = self.import_gen.saturating_add(1);
        }
        self.engines.cancel_online_lora();
        aborted_model
    }

    /// Immediately invalidates all collection- and recipe-scoped match, comparison, citation,
    /// export, and readiness state whenever the selected collection, selected recipe, lock state,
    /// or security policy changes.
    pub fn invalidate_recipes_scoped_state(&mut self) {
        self.recipes_run_gen = self.recipes_run_gen.saturating_add(1);
        self.recipes_verify_gen = self.recipes_verify_gen.saturating_add(1);
        self.recipes_export_gen = self.recipes_export_gen.saturating_add(1);
        self.recipes_readiness_gen = self.recipes_readiness_gen.saturating_add(1);
        self.recipes_running_match = false;
        self.recipes_exporting = false;
        self.recipes_readiness_running = false;
        self.recipes_run_result = None;
        self.recipes_comparison = None;
        self.recipes_verified_citation = None;
        self.recipes_citation_error = None;
        self.recipes_export_notice = None;
        self.recipes_cloud_preview = None;
        self.recipes_cloud_error = None;
        self.recipes_readiness_checks.clear();
    }

    fn cancel_workspace_jobs(&mut self) {
        #[cfg(all(feature = "hkv-lab", debug_assertions))]
        self.hkv_lab.clear();
        let _ = self.cancel_online_jobs(true);
        if let Some(mut bench) = self.active_benchmark.take() {
            bench.request_cancel();
        }
        self.benchmark_gen = self.benchmark_gen.saturating_add(1);
        self.bench_running = false;
        self.bench_progress = None;
        self.legacy_import_gen = self.legacy_import_gen.saturating_add(1);
        self.legacy_import_running = false;
        self.archive_v2_gen = self.archive_v2_gen.saturating_add(1);
        self.archive_v2_busy = false;
        self.archive_v2_verified_pass = None;
        self.snapshot_restore_gen = self.snapshot_restore_gen.saturating_add(1);
        self.snapshot_restore_busy = false;
        self.snapshot_restore_confirm_id = None;
        self.kv_cache_gen = self.kv_cache_gen.saturating_add(1);
        self.kv_cache_busy = false;
        self.pqc_audit_gen = self.pqc_audit_gen.saturating_add(1);
        self.pqc_audit_running = false;
        self.model_disk_scan_gen = self.model_disk_scan_gen.saturating_add(1);
        self.pending_model_inspections.clear();
        self.inference_policy_gen = self.inference_policy_gen.saturating_add(1);
        self.website_load_gen = self.website_load_gen.saturating_add(1);
        self.website_save_gen = self.website_save_gen.saturating_add(1);
        self.website_delete_gen = self.website_delete_gen.saturating_add(1);
        self.website_open_gen = self.website_open_gen.saturating_add(1);
        self.website_search_gen = self.website_search_gen.saturating_add(1);
        self.notebook_launch_gen = self.notebook_launch_gen.saturating_add(1);
        self.recipe_gen = self.recipe_gen.saturating_add(1);
        self.studio_import_gen = self.studio_import_gen.saturating_add(1);
        self.studio_importing = false;
        self.secrets_broker_gen = self.secrets_broker_gen.saturating_add(1);
        self.secrets_broker_busy = false;
        self.skycloak_gen = self.skycloak_gen.saturating_add(1);
        self.skycloak_busy = false;
        self.recipe_running = false;
        self.recipe_preview = None;
        self.invalidate_recipes_scoped_state();
        self.website_library_loading = false;
        self.website_library_loaded = false;
        self.website_opened = None;
        self.website_searching = false;
        self.website_search_hits.clear();
    }

    pub fn reset_translation(&mut self) {
        self.translation_gen = self.translation_gen.saturating_add(1);
        self.translating = false;
        self.translation = None;
    }

    pub(super) fn close_quill_journal(&mut self) {
        self.quill_filter = None;
        self.quill_list = None;
        self.quill_forget = None;
    }

    pub(super) fn clear_quill(&mut self) {
        self.quill_sizing = None;
        self.quill_markets_scroll = None;
        self.quill_expiry = None;
        self.quill_mode = None;
        self.predict_page = Default::default();
        self.quill_question = Default::default();
        self.quill_replay = None;
        self.close_quill_journal();
        self.quill_notice = None;
        self.quill_focus_task = None;
        self.skycloak_show_details = false;
    }

    pub fn on_session_locked(&mut self) {
        self.model_download_notice = None;
        self.pqc_audit_notice = None;
        self.media_unavailable_notice = false;
        self.capture_review = None;
        self.capture_input = None;
        self.memory = None;
        self.inbox_edit = None;
        self.inbox_items.clear();
        self.inbox_selected_id = None;
        self.inbox_disk_loaded = false;
        self.inbox_file_stamp = None;
        self.inbox_importing = None;
        self.profile_importing = None;
        self.reset_translation();
        self.override_notice = None;
        self.override_gen = self.override_gen.saturating_add(1);
        self.cancel_workspace_jobs();
        self.recipes_load_gen = self.recipes_load_gen.saturating_add(1);
        self.recipes_mutate_gen = self.recipes_mutate_gen.saturating_add(1);
        self.secrets_broker_running = false;
        self.website_records.clear();
        self.website_search_query.clear();
        self.website_store_notice = None;
        if matches!(
            self.website_import_phase,
            WebsiteImportPhase::Preview { saving: true, .. }
        ) {
            self.website_import_phase = WebsiteImportPhase::Idle;
        }
        self.notebook_launch_notice = None;
        self.skycloak_notice = None;
        self.archive_v2_preview = None;
        self.archive_v2_selection = ArchiveRestoreSelection::default();
        self.archive_v2_verified_pass = None;
        self.archive_v2_notice = None;
        self.archive_v2_error = None;
        self.archive_v2_restored_folder = None;
        self.archive_v2_pass_input = None;
        self.archive_v2_confirm_input = None;
        self._archive_v2_input_subs.clear();
        self.clear_quill();
        self.engines.cancel_all(true);
    }

    pub(super) fn cancel_all_jobs(&mut self) {
        self.capture_review = None;
        self.capture_input = None;
        self.cancel_workspace_jobs();
        self.notebook_load_gen = self.notebook_load_gen.saturating_add(1);
        self.notebook_mutate_gen = self.notebook_mutate_gen.saturating_add(1);
        self.notebook_library_loading = false;
        self.notebook_library_loaded = false;
        self.website_import_phase = WebsiteImportPhase::Idle;
        self.engines.cancel_all(false);
    }

    pub fn enforce_policy_teardown(
        &mut self,
        policy_epoch: u64,
        profile: SecurityProfile,
        offline_enforced: bool,
    ) -> Option<(CatalogModelSpec, PathBuf)> {
        if self.last_policy_epoch != policy_epoch {
            self.reset_translation();
            self.invalidate_pqc_probe();
            self.recipes_cloud_preview = None;
            self.recipes_cloud_error = None;
            self.engines.cancel_online_lora();
        }
        let probes_blocked = profile == SecurityProfile::LocalOnly || offline_enforced;
        if probes_blocked {
            self.pqc_probe_error = None;
            self.secrets_broker_gen = self.secrets_broker_gen.saturating_add(1);
            self.secrets_broker_busy = false;
            self.secrets_broker_running = false;
        }
        let online_allowed = direct_downloads_allowed(profile, offline_enforced);
        let has_bench_submit =
            self.active_bench_submit.is_some() || self.bench_pending_submit_preview.is_some();
        let has_website = matches!(
            self.website_import_phase,
            WebsiteImportPhase::InProgress { .. }
        );
        let had_seeding = self.swarm_seeding_enabled;
        let had_pending_p2p = self.swarm_pending_p2p_repo.is_some();
        let has_online = self.active_download.is_some()
            || has_bench_submit
            || has_website
            || self.studio_inspect_abort.is_some()
            || self.studio_search_abort.is_some()
            || had_seeding
            || self.swarm_endangered_rescue
            || had_pending_p2p
            || self.engines.has_active_online_lora()
            // Anonymous cloud blocks direct downloads but permits a probe over Tor.
            || self.pqc_probe_running && probes_blocked;
        let mut aborted_model = None;
        if online_allowed {
            self.blocked_download_label = None;
            if self.last_policy_epoch != policy_epoch {
                self.swarm_pending_p2p_repo = None;
                self.swarm_endangered_rescue = false;
            }
        } else if self.last_online_allowed || self.last_policy_epoch != policy_epoch || has_online {
            aborted_model = self.cancel_online_jobs(false);
            let notice = match (aborted_model.is_some(), had_seeding) {
                (true, true) => Some("cancelled model download and disabled P2P seeding."),
                (true, false) => Some("cancelled active model download."),
                (false, true) => Some("disabled P2P seeding."),
                _ if had_pending_p2p => Some("cleared pending P2P request."),
                _ if has_bench_submit => Some("cancelled opt-in benchmark submission immediately."),
                _ if has_website => Some("cancelled active website capture."),
                _ => None,
            };
            if let Some(notice) = notice {
                let msg = format!("Privacy mode tightened: {notice}");
                if aborted_model.is_some() {
                    self.model_download_notice = Some(msg.clone());
                }
                self.status_notice = Some(msg);
            }
        }
        self.last_policy_epoch = policy_epoch;
        self.last_online_allowed = online_allowed;
        aborted_model
    }

    pub fn selected_notebook_doc(&self) -> Option<&NotebookDocument> {
        let doc_id = self.notebook_selected_doc_id.as_deref()?;
        self.notebook_library_snapshot
            .as_ref()?
            .notebooks
            .iter()
            .find(|d| d.document_id == doc_id)
    }

    pub fn ensure_notebook_diff(&mut self, cx: &mut App) -> Entity<DiffState> {
        if self.notebook_diff_state.is_none() {
            self.rebuild_notebook_diff(cx);
        }
        self.notebook_diff_state.clone().expect("diff initialized")
    }

    pub fn rebuild_notebook_diff(&mut self, cx: &mut App) {
        let (rev, (label, patch)) = match self.selected_notebook_doc() {
            Some(doc) => (doc.local_document_revision, build_document_diff(doc)),
            None => (0, build_template_preview_diff(&self.notebook_selected_id)),
        };
        self.notebook_selected_revision = rev;
        let files = DiffFile::parse(&patch).unwrap_or_default();
        let mode = self.notebook_diff_mode;
        self.notebook_diff_label = label;
        self.notebook_diff_state = Some(cx.new(|cx| DiffState::new(files, cx).with_mode(mode)));
    }
}

fn format_source_as_unified_diff(rel_path: &str, source: &str) -> String {
    let lines: Vec<&str> = source.lines().take(240).collect();
    let line_count = lines.len().max(1);
    let mut out = format!(
        "diff --git a/{rel_path} b/{rel_path}\n--- /dev/null\n+++ b/{rel_path}\n@@ -0,0 +1,{line_count} @@\n"
    );
    if lines.is_empty() {
        out.push_str("+# (empty notebook)\n");
    } else {
        for line in lines {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn format_cell_edit_unified_diff(doc: &NotebookDocument, prop: &ProposedCellEdit) -> String {
    let rel_path = format!("notebooks/{}/{}.py", doc.document_id, prop.cell_id);
    let old_code = doc
        .cells
        .iter()
        .find(|c| c.cell_id == prop.cell_id)
        .map(|c| c.code.as_str())
        .unwrap_or("");
    let old_lines: Vec<&str> = old_code.lines().collect();
    let new_lines: Vec<&str> = prop.proposed_code.lines().collect();
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old_lines[prefix..]
        .iter()
        .rev()
        .zip(new_lines[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_mid_end = old_lines.len() - suffix;
    let new_mid_end = new_lines.len() - suffix;
    let mut out = format!(
        "diff --git a/{rel_path} b/{rel_path}\n--- a/{rel_path}\n+++ b/{rel_path}\n\
         @@ -{},{} +{},{} @@\n",
        usize::from(!old_lines.is_empty()),
        old_lines.len(),
        usize::from(!new_lines.is_empty()),
        new_lines.len(),
    );
    for (marker, lines) in [
        (' ', &old_lines[..prefix]),
        ('-', &old_lines[prefix..old_mid_end]),
        ('+', &new_lines[prefix..new_mid_end]),
        (' ', &old_lines[old_mid_end..]),
    ] {
        for line in lines {
            out.push(marker);
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub(crate) fn build_document_diff(doc: &NotebookDocument) -> (String, String) {
    if let Some(prop) = doc.proposed_edits.iter().find(|p| !p.committed) {
        let label = format!(
            "Proposed Cell Edit · {} · {} (rev {})",
            doc.title, prop.cell_id, doc.local_document_revision
        );
        return (label, format_cell_edit_unified_diff(doc, prop));
    }
    let source = render_marimo_source(&doc.title, &doc.dependencies, &doc.cells);
    let rel_path = format!("notebooks/{}/notebook.py", doc.document_id);
    let label = format!(
        "Saved Notebook · {} (rev {} · {})",
        doc.title,
        doc.local_document_revision,
        cloak_ui_kit::Format::plural(doc.cells.len(), "cell", "cells")
    );
    (label, format_source_as_unified_diff(&rel_path, &source))
}

pub(crate) fn build_template_preview_diff(template_slug: &str) -> (String, String) {
    let kind =
        NotebookTemplateKind::parse(template_slug).unwrap_or(NotebookTemplateKind::BioEmu2Mlx);
    let deps = kind.dependencies();
    let cells = build_template_cells(kind);
    let source = render_marimo_source(kind.default_title(), &deps, &cells);
    let rel_path = format!("template-preview/{}.py", kind.id());
    let label = format!(
        "Template Preview (unsaved) · {} ({})",
        kind.default_title(),
        cloak_ui_kit::Format::plural(cells.len(), "cell", "cells")
    );
    (label, format_source_as_unified_diff(&rel_path, &source))
}

/// GPUI Global storing isolated `Entity<LocalUiState>` instances keyed by `window_id`.
#[derive(Default)]
pub(crate) struct LocalWorkspaceGlobal {
    pub windows: BTreeMap<String, Entity<LocalUiState>>,
}

impl Global for LocalWorkspaceGlobal {}

pub(super) fn existing_local_ui(window_id: &str, cx: &App) -> Option<Entity<LocalUiState>> {
    cx.try_global::<LocalWorkspaceGlobal>()?
        .windows
        .get(window_id)
        .cloned()
}

fn new_local_ui(window_id: &str, cx: &mut App) -> Entity<LocalUiState> {
    if !cx.has_global::<LocalWorkspaceGlobal>() {
        cx.set_global(LocalWorkspaceGlobal::default());
    }
    let created = cx.new(|_| LocalUiState::default());
    cx.global_mut::<LocalWorkspaceGlobal>()
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

/// Fetches or creates the isolated `Entity<LocalUiState>` for `window_id`.
pub(crate) fn local_ui_entity(window_id: &str, cx: &mut App) -> Entity<LocalUiState> {
    existing_local_ui(window_id, cx).unwrap_or_else(|| new_local_ui(window_id, cx))
}

// Quill needs window cleanup without constructing all the Local settings editors.
pub(super) fn bind_local_window(
    window_id: &str,
    window: &Window,
    cx: &mut App,
) -> Entity<LocalUiState> {
    let live_win_id = window.window_handle().window_id();
    let mut entity = local_ui_entity(window_id, cx);
    if let Some(prev) = entity.read(cx).bound_window_id {
        if prev == live_win_id {
            return entity;
        }
        entity.update(cx, |st, _| st.cancel_all_jobs());
        entity = new_local_ui(window_id, cx);
    }
    let win_key = window_id.to_owned();
    let close_sub = cx.on_window_closed(move |cx, closed_id| {
        if closed_id == live_win_id
            && existing_local_ui(&win_key, cx)
                .is_some_and(|e| e.read(cx).bound_window_id == Some(closed_id))
            && let Some(ent) = cx
                .global_mut::<LocalWorkspaceGlobal>()
                .windows
                .remove(&win_key)
        {
            ent.update(cx, |st, _| st.cancel_all_jobs());
        }
    });
    let quit_key = window_id.to_owned();
    let quit_sub = cx.on_app_quit(move |cx| {
        if let Some(ent) = existing_local_ui(&quit_key, cx) {
            ent.update(cx, |st, _| st.cancel_all_jobs());
        }
        async {}
    });

    entity.update(cx, |st, _| {
        st.bound_window_id = Some(live_win_id);
        st._window_close_sub = Some(close_sub);
        st._app_quit_sub = Some(quit_sub);
    });
    entity
}

pub(crate) fn ensure_local_inputs(window_id: &str, window: &mut Window, cx: &mut App) {
    let entity = bind_local_window(window_id, window, cx);
    if entity.read(cx).capture_input.is_some() {
        return;
    }
    // Lock clears only the private proposal. Keep unrelated editors and their drafts.
    let capture = cx.new(|cx| {
        cloak_ui_kit::InputCap::capped_input(
            window,
            cx,
            "Remember that I want the change first...",
            4_096,
        )
    });
    if entity.read(cx).pending_guide_edit_input.is_some() {
        entity.update(cx, |st, _| st.capture_input = Some(capture));
        return;
    }

    // Create the inputs before borrowing the window state, then attach them in one update.
    macro_rules! local_inputs {
        ($($field:ident => ($hint:literal, $max_len:literal),)+) => {{
            $(let $field = cx.new(|cx| cloak_ui_kit::InputCap::capped_input(window, cx, $hint, $max_len));)+
            move |st: &mut LocalUiState| {
                $(st.$field = Some($field);)+
            }
        }};
    }
    let attach_inputs = local_inputs! {
        pending_guide_edit_input => ("Review or edit full-length proposal before saving...", 16_384),
        onefold_path_input => ("Choose or paste a Onefold folder path (imported read-only)...", 4_096),
        swarm_filter_input => ("Search OpenFace & NostrFace catalogs (Nemotron, Qwen, DeepSeek)...", 256),
        swarm_mirror_custom_input => ("Custom HTTPS mirror URL (e.g. https://openface.fi)", 512),
        swarm_include_input => ("Optional quant/file filter (e.g. *Q4_K_M*, *Q5_K_M* — blank = all files)", 512),
        swarm_pack_dir_input => ("Local model directory path to pack for sharing (Packing Standard v1.1)", 4_096),
        swarm_pack_repo_input => ("Repository ID (org/name, e.g. myorg/my-model-gguf)", 256),
        swarm_pack_rev_input => ("40-character hex commit revision SHA", 64),
        swarm_inspect_input => ("magnet:?xt=urn:btih:... URI or local .torrent file path (zero network)", 4_096),
        swarm_sha256_input => ("64-character file SHA-256 hex digest to trace provenance", 128),
        swarm_offline_sha256_input => ("Paste 64-hex SHA-256 to find local OpenFace/NostrFace provenance...", 128),
        swarm_serverless_input => ("Paste BEP-44 DHT JSON record or Nostr NIP-35 kind:2003 event JSON", 65_536),
        swarm_pointer_input => ("Paste signed Nostr KIND:2003 or OpenFace BEP-44 JSON to verify offline...", 65_536),
        swarm_pirateface_repo_input => ("Exact PirateFace repo (owner/model, e.g. Qwen/Qwen2.5-7B-Instruct-GGUF)...", 256),
        rag_filter_input => ("Search approved local folders & citations...", 256),
        website_url_input => ("https://docs.example.org/guide (import & preview offline Markdown)", 2_048),
        website_search_input => ("Search saved offline website snapshots...", 256),
        website_question_input => ("Ask Local AI about this saved page (e.g. What are the main points?)...", 4_096),
        bench_endpoint_input => ("Loopback endpoint (default http://127.0.0.1:8742, localhost, or [::1])", 512),
        bench_model_input => ("Optional model ID (leave blank to auto-discover via /v1/models)", 256),
        inbox_note_input => ("New note…", 8_192),
        pqc_probe_host_input => ("Public domain (e.g. example.com)", 253),
        legacy_import_path_input => ("Folder path", 4_096),
        notebook_import_path_input => ("Local .ipynb or .py file path to import as a read-only marimo notebook...", 4_096),
        studio_local_path_input => ("Absolute path to a local .gguf file or MLX snapshot directory...", 4_096),
        studio_hf_repo_input => ("Hugging Face repo (e.g. Qwen/Qwen3-8B-GGUF or mlx-community/Qwen3-8B-4bit)", 256),
        studio_hf_search_input => ("Search Hugging Face GGUF / MLX repos…", 256),
        recipes_brief_input => ("Describe clauses to find with fictional terms (e.g. auto-renewal and 30-day notice)...", 2_048),
        recipes_title_input => ("Recipe title (e.g. Lease Notice Check)", 256),
        recipes_phrases_input => ("1–12 search phrases separated by commas or newlines (e.g. renew, nonrenewal, 30 days)", 1_024),
        project_name_input => ("New project name (e.g. Q4 Lease Review)", 80),
        project_notes_input => ("Optional local-only project notes...", 1_500),
    };
    let engines_inputs = LocalEnginesInputs::init(window, cx);
    entity.update(cx, |st, cx| {
        st.capture_input = Some(capture);
        st.engines.inputs = engines_inputs;
        st.engines.mlx.init_input(window, cx);
        st.engines.muse.init_input(window, cx);
        attach_inputs(st);
        cx.notify();
    });
}
