//! Pillar 1 (`Models` + `Benchmarks`) and Pillar 2 (`Swarm · OpenFace 10x Hub`) renderers.

use crate::spheres::local::break_ui::{
    SwarmCatalogRow, apply_models_break_ui, swarm_rows_for_mode,
};
use crate::spheres::local::catalog::{
    LocalModelEntry, ModelCategoryTab, append_adopted_local_models, best_fit_orcarouter_mlx_id,
    build_local_model_catalog, detect_host_hardware, external_decision_launch_commands,
    inspect_kv_cache_readonly, is_orcarouter_abliterated_mlx, model_matches_category,
};
use crate::spheres::local::content_tools::read_input_trimmed;
use crate::spheres::local::model_download::{
    ActiveDownloadView, ActiveModelDownload, ModelDownloadEvent, ModelDownloadOutcome,
    ModelDownloadRequest, ModelDownloadStartError, PinnedUnfilteredLoraRow, adapter_catalog_spec,
    delete_curated_model_on_disk, pinned_unfiltered_lora_rows, resolve_downloadable_model_spec,
    scan_local_models_dir_readonly, spawn_model_download, validate_model_download_request,
};
use crate::spheres::local::models_swarm_tools::{
    render_swarm_endangered_section, render_swarm_pirateface_quant_picker,
    render_swarm_proposals_section, render_swarm_tools_workbench, set_input_text,
};
use crate::spheres::local::registry::{
    adaptive_row, blocked_download_reason, direct_downloads_allowed, local_boundary_pill,
    local_page_shell, render_empty_state, render_inline_mode_switch_bar, render_virtual_or_empty,
    render_virtual_rows, render_wrapped_url_row, vrow_line,
};
use crate::spheres::local::state::{
    LocalUiState, StudioTaskAbort, StudioToolTab, SwarmMirrorChoice, SwarmTransportMode,
    local_ui_entity,
};
use crate::state::CloakSphere;
use crate::workspace::WorkspaceWindow;
use cloak_core::local_models_studio::{
    ArtifactProvenance, CompatibilityVerdict, HfInspectConfig, HfRepoInspection, HfSearchResponse,
    ModelArtifact, StudioError, inspect_hf_gguf_repo, inspect_hf_mlx_repo, is_apple_silicon_host,
    normalize_hf_repo_id, search_hf_gguf_repos, search_hf_mlx_repos,
};
use cloak_core::models::{
    AdapterSpec, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, InstalledModelStatus,
    ModelDownloadProgress, default_models_dir, detect_system_memory_gib, inspect_model_on_disk,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::default_data_dir;
use cloak_desktop_service::domains::model_share::{
    AdoptedSwarmModel, CommittedInstallRecord, CrossSeedMatchedFile, CrossSeedScanResult,
    DownloadTransportMode, HfCacheExportResult, LiveTransferStatus, ModelShareService,
    NostrFaceCatalogResponse, OfflineSha256LookupResult, OllamaExportResult, OpenFaceAuditedItem,
    OpenFaceBrowseQuery, OpenFaceBrowseResponse, OpenFaceBrowseRow, OpenFaceEndangeredResponse,
    OpenFaceError, OpenFaceSelection, PACKING_VERSION_V1_1, PirateFaceHomeResponse,
    PirateFaceRepoLookup, SeedingPolicyConfig, SeedingPolicyPreset, Sha256ProvenanceResponse,
    ShareRuntimeSnapshot, SnapshotSyncResult, SwarmDownloadProposal, SwarmInspectResult,
    SwarmNostrFaceStartInput, SwarmOpenFaceStartInput, SwarmPirateFaceStartInput,
    SwarmSeedStartInput, VerifiedNostrFaceEvent, VerifiedServerlessPointer, WeightDedupeReport,
    WorkerSandboxPosture, available_volume_bytes, is_active_transfer_phase,
    sandbox_posture_short_label,
};
use cloak_desktop_service::{
    DesktopService, KvCacheMode, KvCacheRuntimeSnapshot, LocalInferencePolicy,
    LocalSpeculativeStrategy, PersistedImportedModel,
};
use cloak_platform::chrome::{CloakDestination, LocalSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, PrivacyBadgeTone, act_btn, action_group, action_row, banner, btn,
    btn_pair, card_box, choice_btn, choice_strip, col, end_truncate, format_bytes,
    format_thousands, grouped_rows, human_plural, input_bar, kv_sub, labeled_checkbox,
    metrics_rows, middle_truncate, page_header, pick, progress_bar, quiet_value, row_sub, row_wrap,
    section_card, section_heading_sm, section_sub, selectable_mono, wrap_bar,
};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone)]
pub(super) enum PendingSwarmTarget {
    OpenFaceSelection(Box<OpenFaceSelection>),
    PirateFaceRepo(Box<SwarmPirateFaceStartInput>),
    NostrFaceEvent {
        preverified_event: Option<Box<VerifiedNostrFaceEvent>>,
        repo_id: String,
        expected_revision: Option<String>,
        expected_infohash_v2: Option<String>,
    },
}

impl PendingSwarmTarget {
    fn nostrface(e: &VerifiedNostrFaceEvent) -> Self {
        Self::NostrFaceEvent {
            preverified_event: Some(Box::new(e.clone())),
            repo_id: e.repo_id.clone(),
            expected_revision: Some(e.revision.clone()),
            expected_infohash_v2: Some(e.infohash_v2.clone()),
        }
    }

    pub(super) fn repo_id(&self) -> &str {
        match self {
            Self::OpenFaceSelection(selection) => &selection.repo_id,
            Self::PirateFaceRepo(input) => &input.repo_id,
            Self::NostrFaceEvent { repo_id, .. } => repo_id,
        }
    }

    pub(super) fn source_label(&self) -> &'static str {
        match self {
            Self::OpenFaceSelection(_) => "OpenFace Ed25519 verified",
            Self::PirateFaceRepo(_) => "PirateFace SHA-256 verified",
            Self::NostrFaceEvent { .. } => "NostrFace BIP-340 + BEP-52 verified",
        }
    }

    pub(super) fn verification(&self, witnessed: bool) -> &'static str {
        let verified = "Cross-verified in OpenFace snapshot";
        pick(witnessed, verified, self.source_label())
    }
}

#[derive(Debug, Clone, Copy)]
struct SwarmTeardownEffect {
    sync_backend: bool,
    downgraded_active: bool,
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum SwarmGen {
    Snapshot = 0,
    SnapshotSync = 1,
    PirateFace = 2,
    Search = 3,
    Start = 4,
    Dedupe = 5,
    CrossSeed = 6,
    Export = 7,
    Adopt = 8,
    Poll = 9,
    PolicySync = 10,
    SeedPermissions = 11,
    Stop = 12,
    StopSeeds = 13,
    NostrFace = 14,
    LiveBrowse = 15,
    Endangered = 16,
    PirateFaceLookup = 17,
    Proposals = 18,
    SeedingPolicy = 19,
    PackDir = 20,
    Inspect = 21,
    ShaFind = 22,
    ServerlessVerify = 23,
    NostrRelay = 24,
    PointerVerify = 25,
    Sha256Find = 26,
    PolicySave = 27,
}

#[derive(Clone, Copy)]
enum SeedSetting {
    UploadCap,
    StorageBudget,
    Rescue,
}

/// Per-window live Swarm runtime state stored outside `LocalUiState`.
/// All disk/network reads populate this entity off-thread under independent generation tokens.
#[derive(Default)]
pub(super) struct SwarmUiState {
    bound_window_id: Option<WindowId>,
    _window_close_sub: Option<Subscription>,
    input_subs: Vec<Subscription>,
    was_visible: bool,
    gens: [u64; 28],
    runtime_rev: u64,
    installs: BTreeMap<String, CommittedInstallRecord>,
    worker_binary_available: bool,
    pub(super) tor_proxy_ready: bool,
    snapshot_info: Option<SnapshotSyncResult>,
    live_transfers: Vec<LiveTransferStatus>,
    seed_blocks: Option<BTreeMap<String, &'static str>>,
    sandbox_posture: Option<WorkerSandboxPosture>,
    offline_catalog: Option<OpenFaceBrowseResponse>,
    pub(super) live_browse_catalog: Option<OpenFaceBrowseResponse>,
    pub(super) last_search_query: String,
    pirateface_home: Option<PirateFaceHomeResponse>,
    pub(super) pirateface_lookup: Option<PirateFaceRepoLookup>,
    nostrface_catalog: Option<NostrFaceCatalogResponse>,
    pub(super) endangered_feed: Option<OpenFaceEndangeredResponse>,
    pub(super) swarm_proposals: Vec<SwarmDownloadProposal>,
    pub(super) seeding_policy: Option<SeedingPolicyConfig>,
    pub(super) saving_seeding_policy: bool,
    verified_pointer: Option<VerifiedServerlessPointer>,
    sha256_lookup: Option<OfflineSha256LookupResult>,
    paused_seed_installs: BTreeSet<String>,
    policy_hydrated: bool,
    pending_p2p_target: Option<PendingSwarmTarget>,
    poll_active: bool,
    teardown_in_flight: bool,
    snapshot_sync: StudioTaskAbort,
    pirateface_fetch: StudioTaskAbort,
    pirateface_lookup_abort: StudioTaskAbort,
    nostrface_fetch: StudioTaskAbort,
    pub(super) live_browse_fetch: StudioTaskAbort,
    pub(super) endangered_fetch: StudioTaskAbort,
    pub(super) sha_find_fetch: StudioTaskAbort,
    nostr_relay_fetch: StudioTaskAbort,
    transfer_start: StudioTaskAbort,
    starting_seed: Option<String>,
    rescue_install: Option<String>,
    stopping: bool,
    stopping_seeds: bool,
    transfer_aborts: BTreeMap<String, StudioTaskAbort>,
    running_dedupe: bool,
    running_cross_seed: bool,
    running_export: bool,
    running_adopt_id: Option<String>,
    pub(super) running_pack_dir: bool,
    pub(super) running_inspect: bool,
    pub(super) running_serverless_verify: bool,
    last_dedupe_report: Option<WeightDedupeReport>,
    last_cross_seed_report: Option<CrossSeedScanResult>,
    last_hf_export: Option<HfCacheExportResult>,
    last_ollama_export: Option<OllamaExportResult>,
    last_adopted: Option<AdoptedSwarmModel>,
    pub(super) last_packed_install: Option<CommittedInstallRecord>,
    pub(super) last_inspect: Option<SwarmInspectResult>,
    pub(super) last_sha_find: Option<Sha256ProvenanceResponse>,
    pub(super) last_serverless_verify: Option<VerifiedServerlessPointer>,
    pub(super) last_proposals_epoch: u64,
    last_policy_epoch: u64,
    last_online_allowed: bool,
}

pub(super) fn catalog_notice(
    name: &str,
    result: Result<usize, OpenFaceError>,
) -> (Option<String>, bool) {
    let msg = match result {
        Ok(n) => format!("Loaded {name} · {}", human_plural(n, "listing", "listings")),
        Err(err) => format!("{name} lookup failed. {err}"),
    };
    (Some(msg), false)
}

// The runtime's seed_blocks checks the saved SPDX decision and sharing reservations.
// A low seeder count only applies to the installed files from that exact listing.
fn endangered_install(
    share: &ModelShareService,
    catalog: Option<&NostrFaceCatalogResponse>,
    inst: &CommittedInstallRecord,
) -> bool {
    let Some(repo) = &inst.repo_id else {
        return false;
    };
    if inst.files.is_empty()
        || inst
            .license_spdx
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
    {
        return false;
    }
    let files: BTreeSet<_> = inst.files.iter().map(|f| (&f.path, &f.sha256)).collect();
    if files.len() != inst.files.len() {
        return false;
    }
    if catalog.is_some_and(|nf| {
        nf.entries.iter().any(|row| {
            let e = &row.event;
            e.repo_id == *repo
                && (e.trusted_official_indexer || row.openface_witness_verified)
                && e.seeding_eligible
                && row.seeders < 3
                && e.files.len() == files.len()
                && e.files
                    .iter()
                    .map(|f| (&f.path, &f.sha256))
                    .collect::<BTreeSet<_>>()
                    == files
        })
    }) {
        return true;
    }
    if share.local_snapshot_status().is_none() {
        return false;
    }
    let query = OpenFaceBrowseQuery {
        query: repo.clone(),
        sort_by: Some("endangered".into()),
        limit: Some(100),
        ..Default::default()
    };
    share.search_offline_catalog(&query).is_ok_and(|page| {
        page.items.iter().any(|row| {
            let item = &row.item;
            item.repo_id == *repo
                && item.locally_verified_witnesses > 0
                && item.seeding_eligible
                && item.seeder_count.max(item.tracker_seeders) < 3
                && row.files.len() == files.len()
                && row
                    .files
                    .iter()
                    .map(|f| (&f.path, &f.sha256))
                    .collect::<BTreeSet<_>>()
                    == files
        })
    })
}

fn remaining_seed_budget(budget: u64, transfers: &[LiveTransferStatus]) -> u64 {
    transfers
        .iter()
        .filter(|tr| tr.kind == "seed" && is_active_transfer_phase(&tr.phase))
        .fold(budget, |left, tr| left.saturating_sub(tr.total_bytes))
}

fn has_live_transfers(transfers: &[LiveTransferStatus]) -> bool {
    transfers
        .iter()
        .any(|transfer| is_active_transfer_phase(&transfer.phase))
}

impl SwarmUiState {
    fn p2p_available(&self) -> bool {
        self.worker_binary_available
            && self
                .sandbox_posture
                .as_ref()
                .is_some_and(WorkerSandboxPosture::p2p_allowed)
    }

    fn cancel_rescue(&mut self) {
        self.bump(SwarmGen::SeedPermissions);
        let Some(install_id) = self.rescue_install.take() else {
            return;
        };
        if self.starting_seed.as_ref() == Some(&install_id) {
            self.transfer_start.abort_now();
            self.starting_seed = None;
            self.bump(SwarmGen::Start);
        }
        let transfer = self.live_transfers.iter().find(|tr| {
            tr.kind == "seed"
                && is_active_transfer_phase(&tr.phase)
                && self.seed_install_id(tr) == Some(install_id.as_str())
        });
        if let Some(tr) = transfer
            && let Some(abort) = self.transfer_aborts.remove(&tr.id)
        {
            abort.abort_now();
        }
    }

    fn seed_install_id<'a>(&'a self, tr: &'a LiveTransferStatus) -> Option<&'a str> {
        if let Some(id) = &tr.install_id {
            return Some(id);
        }
        // Older status records can be linked through a completed download's hash.
        if !tr.infohash_v1.is_empty()
            && let Some(inst) = self
                .live_transfers
                .iter()
                .filter(|other| other.infohash_v1 == tr.infohash_v1)
                .find_map(|other| self.installs.get(other.install_id.as_ref()?))
        {
            return Some(&inst.install_id);
        }
        let mut matches = self
            .installs
            .values()
            .filter(|inst| inst.repo_id.as_ref() == Some(&tr.repo_id));
        let inst = matches.next()?;
        matches.next().is_none().then_some(inst.install_id.as_str())
    }

    fn last_completed_download(&self, snapshot: &ShareRuntimeSnapshot) -> Option<String> {
        let active: BTreeSet<_> = self
            .live_transfers
            .iter()
            .filter(|transfer| transfer.kind != "seed" && is_active_transfer_phase(&transfer.phase))
            .map(|transfer| transfer.id.as_str())
            .collect();
        snapshot
            .live_transfers
            .iter()
            .rfind(|transfer| {
                transfer.phase == "completed"
                    && transfer.kind != "seed"
                    && active.contains(transfer.id.as_str())
            })
            .map(|transfer| middle_truncate(&transfer.repo_id, 28))
    }

    fn apply_runtime(&mut self, snapshot: ShareRuntimeSnapshot) {
        self.runtime_rev = self.runtime_rev.saturating_add(1);
        self.sandbox_posture = Some(snapshot.posture);
        self.installs = snapshot.coordinator.installs;
        self.paused_seed_installs
            .retain(|id| self.installs.contains_key(id));
        self.worker_binary_available = snapshot.worker_binary_available;
        self.snapshot_info = snapshot.snapshot_info;
        self.live_transfers = snapshot.live_transfers;
        self.transfer_aborts.retain(|id, abort| {
            let active = self
                .live_transfers
                .iter()
                .any(|t| t.id == *id && is_active_transfer_phase(&t.phase));
            if !active {
                abort.disarm();
            }
            active
        });
        self.seed_blocks = Some(snapshot.seed_blocks);
    }

    fn bump(&mut self, slot: SwarmGen) -> u64 {
        let cell = &mut self.gens[slot as usize];
        *cell = cell.saturating_add(1);
        *cell
    }

    fn start_task(&mut self, slot: SwarmGen, cx: &Context<Self>) -> SwarmTask {
        SwarmTask {
            state: cx.weak_entity(),
            slot,
            generation: self.bump(slot),
        }
    }

    fn is_gen(&self, slot: SwarmGen, expected: u64) -> bool {
        self.gens[slot as usize] == expected
    }

    fn abort_browsing(&mut self) {
        self.snapshot_sync.abort_now();
        self.nostrface_fetch.abort_now();
        self.nostr_relay_fetch.abort_now();
        self.live_browse_fetch.abort_now();
        self.endangered_fetch.abort_now();
        self.sha_find_fetch.abort_now();
    }

    fn abort_direct_tasks(&mut self) {
        self.pending_p2p_target = None;
        self.paused_seed_installs.clear();
        self.pirateface_fetch.abort_now();
        self.pirateface_lookup_abort.abort_now();
        self.pirateface_lookup = None;
        self.transfer_start.abort_now();
        self.starting_seed = None;
        self.rescue_install = None;
        self.stopping = false;
        self.stopping_seeds = false;
        for (_, abort) in std::mem::take(&mut self.transfer_aborts) {
            abort.abort_now();
        }
    }

    fn enforce_policy_teardown(
        &mut self,
        policy_epoch: u64,
        profile: SecurityProfile,
        offline_enforced: bool,
        locked: bool,
    ) -> SwarmTeardownEffect {
        let online_ok = !locked && direct_downloads_allowed(profile, offline_enforced);
        let changed =
            self.last_policy_epoch != policy_epoch || self.last_online_allowed != online_ok;
        let browse_ok = !locked && !offline_enforced && profile != SecurityProfile::LocalOnly;
        let stop_browsing = changed || !browse_ok;
        let has_ui_online = self.pending_p2p_target.is_some()
            || self.transfer_start.is_armed()
            || !self.transfer_aborts.is_empty()
            || !self.paused_seed_installs.is_empty()
            || self.pirateface_fetch.is_armed()
            || self.pirateface_lookup_abort.is_armed()
            || (stop_browsing
                && (self.snapshot_sync.is_armed()
                    || self.nostrface_fetch.is_armed()
                    || self.nostr_relay_fetch.is_armed()
                    || self.live_browse_fetch.is_armed()
                    || self.endangered_fetch.is_armed()
                    || self.sha_find_fetch.is_armed()));
        let has_runtime_active = has_live_transfers(&self.live_transfers);
        let needs_teardown = !online_ok
            && (changed || has_ui_online || (has_runtime_active && !self.teardown_in_flight));
        let downgraded_active = needs_teardown && (has_ui_online || has_runtime_active);
        self.last_policy_epoch = policy_epoch;
        self.last_online_allowed = online_ok;
        if online_ok {
            self.teardown_in_flight = false;
        }
        if stop_browsing {
            self.abort_browsing();
            for slot in [
                SwarmGen::SnapshotSync,
                SwarmGen::NostrFace,
                SwarmGen::NostrRelay,
                SwarmGen::LiveBrowse,
                SwarmGen::Endangered,
                SwarmGen::ShaFind,
            ] {
                self.bump(slot);
            }
        }
        if changed || !online_ok {
            self.abort_direct_tasks();
            self.teardown_in_flight |= needs_teardown;
            for slot in [
                SwarmGen::Start,
                SwarmGen::Stop,
                SwarmGen::StopSeeds,
                SwarmGen::SeedPermissions,
                SwarmGen::PirateFace,
                SwarmGen::PirateFaceLookup,
            ] {
                self.bump(slot);
            }
        }
        SwarmTeardownEffect {
            sync_backend: needs_teardown || changed,
            downgraded_active,
        }
    }

    fn cancel_window_tasks(&mut self) {
        self.abort_browsing();
        self.abort_direct_tasks();
        self.poll_active = false;
        self.was_visible = false;
        self.teardown_in_flight = false;
        self.running_dedupe = false;
        self.running_cross_seed = false;
        self.running_export = false;
        self.running_adopt_id = None;
        self.running_pack_dir = false;
        self.running_inspect = false;
        self.running_serverless_verify = false;
        self.saving_seeding_policy = false;
        for g in &mut self.gens {
            *g = g.saturating_add(1);
        }
    }
}

#[derive(Default)]
struct SwarmUiGlobal {
    windows: BTreeMap<String, Entity<SwarmUiState>>,
    // Serialize edits in click order, including across windows sharing a profile.
    last_policy_write: Option<smol::channel::Receiver<()>>,
}

impl Global for SwarmUiGlobal {}

pub(super) fn swarm_ui_entity(window_id: &str, cx: &mut App) -> Entity<SwarmUiState> {
    if !cx.has_global::<SwarmUiGlobal>() {
        cx.set_global(SwarmUiGlobal::default());
    }
    if let Some(existing) = cx.global::<SwarmUiGlobal>().windows.get(window_id).cloned() {
        return existing;
    }
    let created = cx.new(|_| SwarmUiState::default());
    cx.global_mut::<SwarmUiGlobal>()
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

fn bind_swarm_window_lifecycle(
    window_id: &str,
    live_win_id: Option<WindowId>,
    swarm_ent: &Entity<SwarmUiState>,
    cx: &mut App,
) {
    let Some(live_win) = live_win_id else {
        return;
    };
    let needs_bind = swarm_ent.update(cx, |sw, _| {
        if sw.bound_window_id.is_some_and(|prev| prev != live_win) {
            sw.cancel_window_tasks();
            *sw = SwarmUiState {
                gens: sw.gens,
                runtime_rev: sw.runtime_rev.saturating_add(1),
                ..SwarmUiState::default()
            };
        }
        sw.bound_window_id != Some(live_win) || sw._window_close_sub.is_none()
    });
    if !needs_bind {
        return;
    }
    let win_key = window_id.to_owned();
    let close_sub = cx.on_window_closed(move |cx, closed_id| {
        if closed_id == live_win
            && cx.has_global::<SwarmUiGlobal>()
            && cx
                .global::<SwarmUiGlobal>()
                .windows
                .get(&win_key)
                .is_some_and(|e| e.read(cx).bound_window_id == Some(closed_id))
            && let Some(ent) = cx.global_mut::<SwarmUiGlobal>().windows.remove(&win_key)
        {
            ent.update(cx, |st, _| st.cancel_window_tasks());
        }
    });
    swarm_ent.update(cx, |sw, _| {
        sw.bound_window_id = Some(live_win);
        sw._window_close_sub = Some(close_sub);
    });
}

fn reveal_overrides(svc: &DesktopService, fixture: Option<fn(&Command) -> bool>) -> String {
    use cloak_core::storage::{
        create_new_owner_only_file, make_owner_only_dir, reject_symlink_path,
    };
    let path = if svc.is_fixture_mode() {
        svc.disposable_apps_home()
            .join(".config/regents-cloak/models.user.toml")
    } else {
        cloak_core::default_user_overrides_path()
    };
    let prepare = || -> std::io::Result<()> {
        reject_symlink_path(&path)?;
        if !path.try_exists()? {
            make_owner_only_dir(path.parent().unwrap())?;
            let template = b"# [models.my-model]\n# gguf_path = \"/path/to/model.gguf\"\n";
            create_new_owner_only_file(&path)?.write_all(template)?;
        }
        Ok(())
    };
    if !path.is_absolute() || prepare().is_err() || !path.is_file() {
        return format!("Check file permissions and try again. {}", path.display());
    }
    let run = |command: &mut Command| {
        if svc.is_fixture_mode() {
            return fixture.is_some_and(|reveal| reveal(command));
        }
        command.status().is_ok_and(|s| s.success())
    };
    let opened = cloak_platform::PlatformCapabilities::current()
        .reveal_file_command(&path)
        .is_some_and(|(program, args)| run(Command::new(program).args(args)));
    if opened {
        path.display().to_string()
    } else {
        format!(
            "Couldn’t show the file. Open this path or try again. {}",
            path.display()
        )
    }
}

impl WorkspaceWindow {
    #[cfg(feature = "fixture-pilot")]
    pub fn set_fixture_model_revealer(&self, f: fn(&Command) -> bool, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| s.fixture_revealer = Some(f));
    }

    /// Opens `Local -> Models` while preserving a cross-sphere return deep link (e.g. `cloak://work/antseed`).
    pub(crate) fn open_local_models_with_return(
        &mut self,
        return_label: &'static str,
        return_url: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ent = local_ui_entity(&self.window_id, cx);
        ent.update(cx, |st, cx| {
            st.return_deep_link = Some((return_label, return_url));
            cx.notify();
        });
        self.navigate_local_page(crate::spheres::local::registry::LocalPage::Models, cx);
        self.select_sphere(crate::state::CloakSphere::Local, window, cx);
    }

    /// Pillar 1, Page 1: `Local -> Models`.
    pub(crate) fn render_local_models_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        let host = self.host_readonly.read(cx).host.clone();
        self.ensure_local_session_policy_observer(cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if !ui_ent.read(cx).local_models_dir_scanned {
            self.refresh_local_models_disk_status(cx);
        }
        let break_mode = self.break_ui_mode(cx);
        let ui = ui_ent.read(cx);
        let (active_cat, active_studio) = (ui.model_category, ui.studio_tab);
        let blocked_label = ui.blocked_download_label.clone();
        let return_link = ui.return_deep_link;
        let active_dl = ui.active_download.as_ref().map(ActiveModelDownload::view);
        let observed_models = ui.observed_model_statuses.clone();
        let selected_model = ui.selected_model_id.clone();
        let models_scroll = ui.models_scroll.clone();
        let fixture = ui.fixture_revealer;
        let location = ui.override_notice.clone();

        let hw = detect_host_hardware();
        let best_abliterated_id = best_fit_orcarouter_mlx_id(&hw);
        let ram = hw.ram_gib;
        let show_mlx = hw.is_apple_silicon() && ram >= 256 && break_mode == BreakUiMode::Normal;
        let is_best_fit = move |m: &LocalModelEntry| {
            best_abliterated_id == Some(m.id.as_str()) && ram >= m.min_ram_gib
        };
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let picker_models = self.service.workspace_agent_snapshot().local_models;
        let mut live_models = build_local_model_catalog(&host.local_models, &observed_models, &hw);
        append_adopted_local_models(&mut live_models, &picker_models);
        let all_models = apply_models_break_ui(live_models, break_mode);
        let mut cat_models: Vec<LocalModelEntry> = all_models
            .iter()
            .filter(|m| model_matches_category(m, active_cat))
            .cloned()
            .collect();
        if active_cat == ModelCategoryTab::UncensoredAbliterated {
            let rank = |m: &LocalModelEntry| (m.min_ram_gib <= ram, is_best_fit(m));
            cat_models.sort_by(|a, b| {
                rank(b)
                    .cmp(&rank(a))
                    .then_with(|| b.working_memory_gb.total_cmp(&a.working_memory_gb))
            });
        }
        let recommended = all_models.iter().find(|m| m.recommended_for_host);
        let models_dir = self.local_models_dir();
        let cross_tab_dl = active_dl.as_ref().filter(|dl| {
            !cat_models
                .iter()
                .any(|m| dl.matches_model(&m.id, m.pinned_catalog_id.as_deref()))
        });
        let installed_count = all_models.iter().filter(|m| m.installed).count();

        local_page_shell("local-models-page")
            .child(page_header(
                "Local Models",
                Some(
                    format!(
                        "{} · {} GB RAM · {} · {} installed",
                        hw.gpu_backend,
                        ram,
                        hw.os_label,
                        human_plural(installed_count, "model", "models")
                    )
                    .into(),
                ),
                Some(
                    local_boundary_pill(
                        pick(online_ok, "Direct HTTPS downloads enabled", "Zero external egress"),
                        if online_ok {
                            PrivacyBadgeTone::PrivateCloud
                        } else {
                            PrivacyBadgeTone::LocalOnly
                        },
                        cx,
                    )
                    .into_any_element(),
                ),
                cx,
            ))
            .child(btn(
                "models-reveal-overrides",
                "Show Model Overrides",
                Btn::Ghost,
                sess.locked || break_mode != BreakUiMode::Normal,
                cx.listener(move |this, _, _, cx| {
                    this.spawn_model_job(
                        |s| &mut s.override_gen,
                        |s| s.override_notice = None,
                        move |svc| reveal_overrides(svc, fixture),
                        |s, text| s.override_notice = Some(text),
                        cx,
                    );
                }),
            ))
            .when_some(location, |el, text| {
                el.child(div().id("models-override-location").child(
                    selectable_mono("models-override-path", text.clone(), cx).test_text(text),
                ))
            })
            .when_some(return_link, |el, (ret_label, ret_url)| {
                el.child(render_models_return_bar(ret_label, ret_url, cx))
            })
            .when_some(recommended, |el, rec| {
                el.child(render_recommended_model_card(
                    rec,
                    ram,
                    active_dl.as_ref(),
                    online_ok,
                    blocked_label.as_deref(),
                    &sess,
                    cx,
                ))
            })
            .children(if show_mlx {
                render_high_ram_abliterated_mlx_card(&all_models, ram, best_abliterated_id, cx)
            } else {
                None
            })
            .child(
                col()
                    .child(
                        wrap_bar()
                            .id("local-models-category-tabs")
                            .gap_1p5()
                            .children(ModelCategoryTab::ALL.iter().copied().map(|cat| {
                                let count = all_models
                                    .iter()
                                    .filter(|m| model_matches_category(m, cat))
                                    .count();
                                choice_btn(
                                    cat.id(),
                                    format!("{} ({})", cat.label(), format_thousands(count as u64)),
                                    cat == active_cat,
                                    cx.listener(move |this, _, _, cx| {
                                        this.update_local_ui(cx, |s| s.model_category = cat);
                                    }),
                                )
                            })),
                    )
                    .child(quiet_value(active_cat.subtitle(), cx)),
            )
            .when_some(cross_tab_dl, |el, dl| {
                let cancel = btn(
                    "models-cross-tab-cancel",
                    "Cancel",
                    Btn::Ghost,
                    dl.cancelling,
                    cx.listener(|this, _, _, cx| this.cancel_active_model_download(cx)),
                );
                let source = ui_ent
                    .read(cx)
                    .active_download
                    .as_ref()
                    .and_then(|active| active.spec.files.first())
                    .map(|file| file.download_url(DEFAULT_HUGGINGFACE_BASE_URL));
                el.child(
                    card_box("models-cross-tab-download", cx)
                        .gap_1()
                        .child(adaptive_row(dl.spec_id.clone(), None, cancel, cx))
                        .child(render_active_download_progress(dl, cx))
                        .when_some(source, |card, url| {
                            card.child(render_wrapped_url_row(
                                "models-cross-tab-source",
                                "Download source",
                                &url,
                                cx,
                            ))
                        }),
                )
            })
            .child(if cat_models.is_empty() {
                render_empty_state(
                    "models-empty-state",
                    format!("No models in {}", active_cat.label()),
                    "Switch categories or import a local GGUF / MLX checkpoint in Model Studio below.",
                    None,
                    cx,
                )
                .into_any_element()
            } else {
                let render_card = move |model: &LocalModelEntry, cx: &mut Context<Self>| {
                    render_model_row_card(
                        model,
                        (ram, is_best_fit(model)),
                        active_dl.as_ref(),
                        selected_model.as_deref(),
                        &observed_models,
                        &models_dir,
                        cx,
                    )
                };
                if cat_models.len() > 12 || break_mode == BreakUiMode::Huge {
                    // Launch instructions need more room than a fixed-height virtual row.
                    let (decisions, rows): (Vec<_>, Vec<_>) =
                        cat_models.into_iter().partition(|m| m.is_external_decision);
                    col()
                        .children(decisions.iter().map(|m| render_card(m, cx)))
                        .child(render_virtual_rows(
                            "models-virtual-list",
                            rows.len(),
                            if narrow_320 { 384.0 } else { 280.0 },
                            380.0,
                            &models_scroll,
                            cx,
                            move |_, ix, _, cx| render_card(&rows[ix], cx),
                        ))
                        .into_any_element()
                } else {
                    col()
                        .children(cat_models.iter().map(|model| render_card(model, cx)))
                        .into_any_element()
                }
            })
            .child(section_sub(
                "Model Studio, KV Cache & Local Engines",
                "Inspect local GGUF/HF repos, fine-tune LoRA adapters, shred KV cache, manage \
                 Apple Silicon MLX runtimes, or scan loopback servers.",
                cx,
            ))
            .child(
                wrap_bar()
                    .id("local-models-studio-tabs")
                    .gap_1p5()
                    .children(StudioToolTab::ALL.iter().copied().map(|tab| {
                        choice_btn(
                            tab.id(),
                            tab.label(),
                            tab == active_studio,
                            cx.listener(move |this, _, _, cx| {
                                this.select_models_studio_tab(tab, cx);
                            }),
                        )
                    })),
            )
            .child(self.render_models_studio_tab_body(active_studio, online_ok, cx))
    }

    fn render_models_studio_tab_body(
        &self,
        active_studio: StudioToolTab,
        online_ok: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sess = self.session.read(cx).clone();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let lora_unfiltered = ui.lora_unfiltered_enabled;
        let spec_mode = ui.speculative_mode;
        let thinking_budget = ui.thinking_budget_tokens;
        let rep_guard = ui.repetition_guard_enabled;
        let staged_decision = ui.staged_decision_enabled;
        let nemotron_installed = ui
            .observed_model_statuses
            .values()
            .any(|st| st.installed && st.spec.id.to_ascii_lowercase().contains("nemotron"));
        let active_dl = ui.active_download.as_ref().map(ActiveModelDownload::view);
        let lora_adapters: Vec<(&'static PinnedUnfilteredLoraRow, bool)> =
            pinned_unfiltered_lora_rows()
                .iter()
                .map(|row| {
                    let installed = ui
                        .observed_model_statuses
                        .get(&row.adapter.id)
                        .is_some_and(|st| st.installed)
                        || ui.observed_model_statuses.values().any(|st| {
                            st.unfiltered
                                .as_ref()
                                .is_some_and(|u| u.spec.id == row.adapter.id && u.installed)
                        });
                    (row, installed)
                })
                .collect();

        let toggle = |id: &'static str,
                      label: &'static str,
                      kind,
                      next,
                      set: fn(&mut LocalInferencePolicy, bool),
                      notice: &'static str| {
            act_btn(
                id,
                label,
                kind,
                cx.listener(move |this, _, _, cx| {
                    this.update_inference_policy_async(move |p| set(p, next), notice, cx);
                }),
            )
        };
        let (gid, rows) = match active_studio {
            StudioToolTab::StudioInspector => {
                return self.render_studio_inspector_panel(online_ok, &sess, cx);
            }
            StudioToolTab::LocalServers => return self.render_local_engines_panel(cx),
            StudioToolTab::LoraSpeculative => {
                let mut lora_rows = vec![row_sub(
                    "Unfiltered LoRA Adapter (Backend-Dependent · Next Load)",
                    format!(
                        "Status: {} · Saved on DesktopService local inference policy. Requires \
                         an installed pinned LoRA adapter and engine restart to apply (no live \
                         weight splice).",
                        pick(lora_unfiltered, "Enabled for next load", "Disabled")
                    ),
                    toggle(
                        "studio-lora-unfiltered-toggle",
                        pick(lora_unfiltered, "Disable LoRA Pref", "Enable LoRA Pref"),
                        active_button_style(lora_unfiltered),
                        !lora_unfiltered,
                        |p, next| p.lora_unfiltered_enabled = next,
                        pick(
                            lora_unfiltered,
                            "Disabled Unfiltered LoRA preference in local inference policy.",
                            "Saved Unfiltered LoRA preference (backend-dependent; applies on next \
                             model load).",
                        ),
                    ),
                    cx,
                )];
                for (row, installed) in lora_adapters {
                    let adapter_id = &row.adapter.id;
                    let is_dl = active_dl
                        .as_ref()
                        .is_some_and(|dl| dl.matches_model(adapter_id, Some(adapter_id)));
                    let cancelling = is_dl && active_dl.as_ref().is_some_and(|dl| dl.cancelling);
                    let pct = active_dl
                        .as_ref()
                        .filter(|_| is_dl)
                        .and_then(ActiveDownloadView::progress_percent);
                    let size_text = format_bytes(row.adapter.file.size);
                    let scale_text = row
                        .adapter
                        .scale
                        .map(|s| format!(" · scale {s:.1}x"))
                        .unwrap_or_default();
                    let models_text = row.model_labels.join(", ");
                    let subtitle = if installed {
                        format!(
                            "Installed ({size_text}{scale_text}) · SHA-256 verified · \
                             Applies to: {models_text}"
                        )
                    } else if is_dl {
                        let prog =
                            pct.map_or_else(|| "Downloading…".to_owned(), |p| format!("{p}%"));
                        format!(
                            "{} ({size_text}{scale_text}) · {prog} · Applies to: {models_text}",
                            pick(cancelling, "Cancelling download", "Downloading")
                        )
                    } else {
                        format!(
                            "{size_text}{scale_text} · SHA-256 pinned · Applies to: {models_text}"
                        )
                    };
                    let btn_id = format!("studio-lora-install-{adapter_id}");
                    let action = if installed {
                        btn(
                            btn_id,
                            "Installed · Verified",
                            Btn::Ghost,
                            true,
                            |_, _, _| {},
                        )
                    } else if is_dl {
                        btn(
                            btn_id,
                            pick(cancelling, "Cancelling…", "Cancel"),
                            Btn::Danger,
                            cancelling,
                            cx.listener(|this, _, _, cx| this.cancel_active_model_download(cx)),
                        )
                    } else {
                        let adapter = row.adapter.clone();
                        let display_name = row.display_name.clone();
                        btn(
                            btn_id,
                            format!("Install ({size_text})"),
                            active_button_style(lora_unfiltered),
                            sess.locked,
                            cx.listener(move |this, _, _, cx| {
                                this.handle_unfiltered_lora_download(&adapter, &display_name, cx);
                            }),
                        )
                    };
                    lora_rows.push(row_sub(row.display_name.clone(), subtitle, action, cx));
                }
                lora_rows.push(row_sub(
                    "Speculative Decoding & Draft Pairing (Backend-Dependent)",
                    format!(
                        "Stored preference: {spec_mode} · Saved to local-inference-policy.json. \
                         Only activates when a tokenizer-matched draft head is loaded at next \
                         server start."
                    ),
                    policy_choices(
                        "spec-mode",
                        &[
                            (LocalSpeculativeStrategy::DflashMtp, "DFlash 2 / MTP"),
                            (LocalSpeculativeStrategy::ExternalDraft, "External Draft"),
                            (LocalSpeculativeStrategy::Off, "Off"),
                        ],
                        |_, label| label == spec_mode,
                        |p, strategy| p.speculative_mode = strategy,
                        |label| {
                            format!(
                                "Saved speculative decoding preference '{label}' \
                                 (backend-dependent; applies at next server start with a \
                                 compatible draft head)."
                            )
                        },
                        cx,
                    ),
                    cx,
                ));
                ("studio-lora-spec-group", lora_rows)
            }
            StudioToolTab::KvCache => {
                let snap = ui.kv_cache_snapshot.as_ref();
                let req_sealed = snap.map_or(ui.kv_cache_sealed, |s| s.requested_sealed_persist);
                let active_mode = snap.map_or(KvCacheMode::Ephemeral, |s| s.active_mode);
                let live_entries = snap.map_or(ui.kv_cache_entries, |s| s.entry_count);
                let live_bytes = snap.map_or(ui.kv_cache_bytes, |s| s.used_bytes);
                let key_gen = snap.map_or(1, |s| s.session_key_generation);
                let shredding = ui.kv_cache_busy || snap.is_some_and(|s| s.shred_in_flight);
                let last_err = snap.and_then(|s| s.last_error.clone());
                let pending_sealed_activation = req_sealed && active_mode == KvCacheMode::Ephemeral;
                let mode_detail = if pending_sealed_activation {
                    "Requested: Sealed · Active: Ephemeral (sealed key not yet activated in this \
                     session)"
                        .to_owned()
                } else {
                    format!(
                        "Active: {} · Requested: {}",
                        active_mode.label(),
                        pick(req_sealed, "Sealed", "Ephemeral")
                    )
                };
                let mode_button = |id: &'static str, label: &'static str, kind, persist| {
                    btn(
                        id,
                        pick(shredding, "Working…", label),
                        kind,
                        shredding || sess.locked,
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_kv_cache_mode_toggle(persist, cx)
                        }),
                    )
                };
                let kv_controls = row_wrap()
                    .when(pending_sealed_activation, |bar| {
                        bar.child(mode_button(
                            "kv-cache-activate-sealed",
                            "Activate Sealed Key",
                            Btn::Primary,
                            true,
                        ))
                    })
                    .child(mode_button(
                        "kv-cache-toggle-persist",
                        pick(req_sealed, "Switch to Ephemeral", "Persist (Sealed)"),
                        Btn::Ghost,
                        !req_sealed,
                    ))
                    .child(btn(
                        "kv-cache-shred-all",
                        pick(shredding, "Shredding…", "Shred KV Cache"),
                        Btn::Danger,
                        sess.locked
                            || shredding
                            || (live_entries == 0
                                && live_bytes == 0
                                && active_mode == KvCacheMode::Ephemeral
                                && !req_sealed),
                        cx.listener(|this, _, _, cx| {
                            this.trigger_kv_cache_shred_async(cx);
                        }),
                    ));
                let mut kv_rows = vec![row_sub(
                    "Encrypted KV Prefix Cache (XChaCha20-Poly1305)",
                    format!(
                        "{mode_detail} · Key gen {key_gen} · {} cached ({} / 2.0 GB LRU cap) · \
                         HMAC-SHA256 filenames.",
                        human_plural(live_entries, "prefix", "prefixes"),
                        format_bytes(live_bytes)
                    ),
                    kv_controls,
                    cx,
                )];
                if let Some(err) = last_err {
                    kv_rows.push(kv_sub(
                        "Last KV Cache Runtime Error",
                        err,
                        "Action needed",
                        cx,
                    ));
                }
                ("studio-kv-cache-group", kv_rows)
            }
            StudioToolTab::PowerTools => (
                "studio-power-tools-group",
                vec![
                    row_sub(
                        "Thinking Budget Cap (DesktopService Request Policy)",
                        format!(
                            "Saved policy: {} · Persisted to local-inference-policy.json and \
                             exposed via DesktopService::apply_local_inference_request_policy for \
                             cloak-door / local chat runtime callers (model adherence depends on \
                             local backend).",
                            if thinking_budget == 0 {
                                "Off (0 tokens)".into()
                            } else {
                                human_plural(thinking_budget as usize, "token", "tokens")
                            }
                        ),
                        policy_choices(
                            "think-cap",
                            &[
                                (0u32, "Off"),
                                (1024, "1024"),
                                (2048, "2048"),
                                (4096, "4096"),
                            ],
                            |cap, _| thinking_budget == cap,
                            |p, cap| p.thinking_budget_tokens = cap,
                            |label| {
                                format!(
                                    "Saved thinking budget cap ({label}) on DesktopService local inference policy."
                                )
                            },
                            cx,
                        ),
                        cx,
                    ),
                    row_sub(
                        "Repetition-Loop Circuit Breaker (DesktopService Post-Response Policy)",
                        format!(
                            "Saved policy: {} · Persisted to local-inference-policy.json and \
                             exposed via DesktopService::guard_local_completion_text / \
                             guard_local_completion_json for local chat runtime callers.",
                            pick(rep_guard, "Enabled", "Disabled")
                        ),
                        toggle(
                            "power-repetition-guard",
                            pick(rep_guard, "Disable Guard", "Enable Guard"),
                            Btn::Ghost,
                            !rep_guard,
                            |p, next| p.repetition_guard_enabled = next,
                            pick(
                                rep_guard,
                                "Saved Repetition-Loop Circuit Breaker (disabled) on DesktopService local inference policy.",
                                "Saved Repetition-Loop Circuit Breaker (enabled) on DesktopService local inference policy.",
                            ),
                        ),
                        cx,
                    ),
                ],
            ),
            StudioToolTab::StagedDecision => (
                "studio-staged-decision-group",
                vec![row_sub(
                    "Staged Decision Model (NVIDIA Nemotron-3.5-Decision-8B-NVFP4 · Backend-Dependent)",
                    format!(
                        "{} Staged decisions require an NVIDIA Blackwell GPU via vLLM or SGLang serving /v1/systemone.",
                        pick(
                            nemotron_installed,
                            "Weights detected on disk.",
                            "Weights are not staged on disk."
                        )
                    ),
                    toggle(
                        "staged-decision-toggle",
                        pick(staged_decision, "Disable Preference", "Enable Preference"),
                        Btn::Ghost,
                        !staged_decision,
                        |p, next| p.staged_decision_enabled = next,
                        if staged_decision {
                            "Disabled Staged Decision preference in local inference policy."
                        } else if nemotron_installed {
                            "Saved Staged Decision preference (applies when staged runner is active)."
                        } else {
                            "Saved Staged Decision preference (inactive until Nemotron-3.5-Decision-8B is installed)."
                        },
                    ),
                    cx,
                )],
            ),
        };
        let group = grouped_rows(gid, rows, cx);
        if active_studio == StudioToolTab::LoraSpeculative {
            col()
                .child(group)
                .child(self.render_lora_studio_panel(cx))
                .into_any_element()
        } else {
            group.into_any_element()
        }
    }

    fn observe_swarm_inputs(
        &self,
        ui: &Entity<LocalUiState>,
        sw: &Entity<SwarmUiState>,
        cx: &mut Context<Self>,
    ) {
        if !sw.read(cx).input_subs.is_empty() {
            return;
        }
        let ui = ui.read(cx);
        let inputs = [
            (ui.swarm_filter_input.clone(), SwarmGen::Search),
            (ui.swarm_pointer_input.clone(), SwarmGen::PointerVerify),
            (ui.swarm_offline_sha256_input.clone(), SwarmGen::Sha256Find),
            (
                ui.swarm_pirateface_repo_input.clone(),
                SwarmGen::PirateFaceLookup,
            ),
        ];
        let mut subs = Vec::new();
        for (input, slot) in inputs {
            let Some(input) = input else { continue };
            subs.push(
                cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    if matches!(slot, SwarmGen::Search) {
                        if this.is_swarm_visible(cx) {
                            let query = input.read(cx).value().trim().to_lowercase();
                            this.search_swarm_offline_catalog_async(query, cx);
                        }
                        cx.notify();
                        return;
                    }
                    let clear_pending = swarm_ui_entity(&this.window_id, cx).update(cx, |s, _| {
                        s.bump(slot);
                        match slot {
                            SwarmGen::PointerVerify => s.verified_pointer = None,
                            SwarmGen::Sha256Find => s.sha256_lookup = None,
                            SwarmGen::PirateFaceLookup => {
                                s.pirateface_lookup_abort.abort_now();
                                s.pirateface_lookup = None;
                            }
                            _ => {}
                        }
                        matches!(
                            (slot, &s.pending_p2p_target),
                            (
                                SwarmGen::PointerVerify,
                                Some(PendingSwarmTarget::NostrFaceEvent { .. })
                            ) | (
                                SwarmGen::PirateFaceLookup,
                                Some(PendingSwarmTarget::PirateFaceRepo(_))
                            )
                        )
                    });
                    if clear_pending {
                        this.set_pending_p2p_target(None, cx);
                    }
                    cx.notify();
                }),
            );
        }
        sw.update(cx, |s, _| s.input_subs = subs);
    }

    /// Pillar 2, Page 3: `Local -> Swarm` (OpenFace, PirateFace and NostrFace).
    pub(crate) fn render_local_swarm_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.ensure_local_session_policy_observer(cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let swarm_ent = swarm_ui_entity(&self.window_id, cx);
        let online_ok = !sess.locked
            && direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let anon_tor = sess.security_profile == SecurityProfile::AnonCloud;
        let live_bound_win = ui_ent.read(cx).bound_window_id;
        let first_bind = swarm_ent.read(cx).bound_window_id != live_bound_win;
        bind_swarm_window_lifecycle(&self.window_id, live_bound_win, &swarm_ent, cx);
        self.observe_swarm_inputs(&ui_ent, &swarm_ent, cx);
        let break_mode = self.break_ui_mode(cx);
        let live = break_mode == BreakUiMode::Normal && !sess.locked;
        let need_refresh = swarm_ent.update(cx, |sw, _| {
            let entering = live && !sw.was_visible;
            sw.was_visible = live;
            if first_bind {
                sw.last_policy_epoch = sess.policy_epoch;
                sw.last_online_allowed = online_ok;
            }
            entering
        });
        let ui = ui_ent.read(cx);
        let (swarm_scroll, filter_input) = (ui.swarm_scroll.clone(), ui.swarm_filter_input.clone());
        let query = read_input_trimmed(&filter_input, cx).to_lowercase();
        let proposals_epoch = self.service.model_share_proposals_epoch();
        if need_refresh {
            self.refresh_swarm_runtime_async(cx);
        } else {
            if live && swarm_ent.read(cx).last_search_query != query {
                swarm_ent.update(cx, |s, _| s.live_browse_catalog = None);
                self.search_swarm_offline_catalog_async(query.clone(), cx);
            }
            if live && swarm_ent.read(cx).last_proposals_epoch != proposals_epoch {
                self.refresh_swarm_proposals_async(proposals_epoch, cx);
            }
        }

        let mode_switch = (!online_ok).then(|| {
            render_inline_mode_switch_bar(
                "swarm-mode-switch-bar",
                "Swarm model downloads",
                sess.security_profile,
                sess.offline_session_enforced,
                cx,
            )
        });
        let include_patterns = self.current_include_patterns(cx);
        let ui = ui_ent.read(cx);
        let sw = swarm_ent.read(cx);
        let posture = sw.sandbox_posture.as_ref();
        let posture_p2p_allowed = sw.p2p_available();
        let seeding_on = ui.swarm_seeding_enabled;
        let transport_choice = row_sub(
            "Transfer Transport",
            if !online_ok {
                "Local only, Anonymous cloud and Offline session block HTTPS and P2P transfers."
            } else if posture_p2p_allowed {
                "8x HTTPS is the default. Confined P2P requires consent to share your IP address."
            } else {
                "8x HTTPS is available. Confined P2P requires OS worker confinement."
            },
            choice_strip(
                "swarm-transport",
                &[
                    (SwarmTransportMode::ParallelHttps8x, "8x Parallel HTTPS"),
                    (SwarmTransportMode::ConfinedP2p, "Confined P2P"),
                ],
                ui.swarm_transport,
                cx.processor(|this, mode, _, cx| {
                    this.update_local_ui(cx, |s| s.swarm_transport = mode);
                    if mode == SwarmTransportMode::ParallelHttps8x {
                        this.set_pending_p2p_target(None, cx);
                    }
                }),
            ),
            cx,
        );
        let posture_label = posture
            .map(sandbox_posture_short_label)
            .unwrap_or("Probing sandbox…");
        let posture_sub = match posture {
            Some(p) if !p.sandbox_enforced => end_truncate(&p.detail, 54),
            Some(_) if sw.worker_binary_available => "cloak-share-worker ready".into(),
            Some(_) => "HTTPS ready · worker binary absent".into(),
            None => "Checking OS confinement".into(),
        };
        let live_transfers = sw.live_transfers.as_slice();
        let active = live_transfers
            .iter()
            .filter(|t| is_active_transfer_phase(&t.phase));
        let active_transfer_count = active.clone().count();
        let active_seed_count = active.filter(|t| t.kind == "seed").count();
        let install_count = sw.installs.len();
        let snapshot_sub = sw
            .snapshot_info
            .as_ref()
            .map(|info| {
                format!(
                    "{} verified · {}",
                    format_thousands(info.verified_entries as u64),
                    info.fetched_at.format("%Y-%m-%d %H:%M UTC")
                )
            })
            .unwrap_or_else(|| "No cached snapshot on disk".into());

        let (catalog, catalog_count, using_live_browse) = if break_mode == BreakUiMode::Normal {
            let (page, is_live) = match sw.live_browse_catalog.as_ref() {
                Some(live_page) => (Some(live_page), true),
                None => (sw.offline_catalog.as_ref(), false),
            };
            let rows = page.map(|p| p.items.clone()).unwrap_or_default();
            let count = page.map_or(0, |p| p.total.max(p.items.len() as u64));
            (
                SwarmCatalog::Live(rows, count > 0 || sw.snapshot_info.is_some()),
                count,
                is_live,
            )
        } else {
            let matches = |field: &str| query.is_empty() || field.to_lowercase().contains(&query);
            let rows: Vec<_> = swarm_rows_for_mode(break_mode)
                .into_iter()
                .filter(|row| matches(&row.repo_id) || matches(&row.revision))
                .collect();
            let count = rows.len() as u64;
            (SwarmCatalog::Preview(rows), count, false)
        };
        let browse_ok = live && !sess.offline_session_enforced && (online_ok || anon_tor);
        let downloads = SwarmDownloads {
            name_limit: if narrow_320 { 16 } else { 40 },
            p2p: ui.swarm_transport == SwarmTransportMode::ConfinedP2p,
            online_ok: online_ok && live,
            posture_p2p_allowed,
            starting: sw.transfer_start.is_armed() || sw.stopping,
        };
        let tools_workbench = live.then(|| render_swarm_tools_workbench(ui, sw, browse_ok, cx));
        let (pill_text, pill_tone) = if active_seed_count > 0 {
            ("P2P Seeding Active", PrivacyBadgeTone::Caution)
        } else if seeding_on {
            ("Seeding Armed · Opt-in", PrivacyBadgeTone::Caution)
        } else {
            ("Seeding OFF · Confined Swarm", PrivacyBadgeTone::LocalOnly)
        };

        local_page_shell("local-swarm-page")
            .child(page_header(
                "Swarm · OpenFace, PirateFace & NostrFace",
                Some(
                    "Verify Ed25519-witnessed snapshots locally or via Tor .onion, download via \
                     8x parallel HTTPS or confined P2P with selective quant filters, adopt into \
                     Chat, and deduplicate weights."
                        .into(),
                ),
                Some(local_boundary_pill(pill_text, pill_tone, cx).into_any_element()),
                cx,
            ))
            .children(mode_switch)
            .child(metrics_rows(
                [
                    ("Worker Sandbox", posture_label.to_owned(), posture_sub),
                    (
                        "Witness Catalog",
                        format_thousands(catalog_count),
                        snapshot_sub,
                    ),
                    (
                        "Committed Bundles",
                        format_thousands(install_count as u64),
                        format!(
                            "{} active",
                            human_plural(active_transfer_count, "transfer", "transfers")
                        ),
                    ),
                    (
                        "Tor Control Plane",
                        pick(sw.tor_proxy_ready, "Tor Ready", "Tor Offline").into(),
                        if active_seed_count > 0 {
                            format!(
                                "{} · {} KiB/s",
                                human_plural(active_seed_count, "seed", "seeds"),
                                ui.swarm_upload_kib_s
                            )
                        } else {
                            format!(
                                "{} · {} KiB/s cap",
                                pick(seeding_on, "Seeding armed", "Seeding off"),
                                ui.swarm_upload_kib_s
                            )
                        },
                    ),
                ],
                cx,
            ))
            .when(live, |el| {
                el.child(Self::render_swarm_controls_group(
                    transport_choice,
                    ui,
                    sw,
                    downloads,
                    browse_ok,
                    anon_tor,
                    cx,
                ))
                .when_some(sw.pending_p2p_target.as_ref(), |el, target| {
                    el.child(render_swarm_p2p_confirm_card(
                        target,
                        downloads,
                        &include_patterns,
                        ui.swarm_allow_dht,
                        cx,
                    ))
                })
                .when_some(render_swarm_proposals_section(&sw.swarm_proposals, cx), |el, card| {
                    el.child(card)
                })
                .child(render_swarm_reports_and_transfers(
                    sw,
                    live_transfers,
                    active_transfer_count,
                    ui.swarm_cow_cross_seed,
                    downloads.name_limit,
                    cx,
                ))
                .child(render_swarm_tools_section(ui, sw, downloads, cx))
            })
            .when(live && install_count > 0, |el| {
                let remaining =
                    remaining_seed_budget(ui.swarm_storage_budget_gib << 30, live_transfers);
                let rows = sw.installs.values().enumerate().map(|(ix, inst)| {
                    render_committed_install_row(
                        ix,
                        inst,
                        match &sw.seed_blocks {
                            Some(blocks) => blocks.get(&inst.install_id).copied().or_else(|| {
                                (inst.total_bytes > remaining)
                                    .then_some("Increase the budget or pause another seed first.")
                            }),
                            None => Some("Enable seeding to check sharing permissions."),
                        },
                        downloads.p2p_allowed()
                            && seeding_on
                            && !downloads.starting
                            && !sw.stopping_seeds,
                        downloads.name_limit,
                        sw,
                        cx,
                    )
                    .into_any_element()
                });
                el.child(action_group(
                    "swarm-committed-installs-group",
                    "Committed Verified Swarm Bundles",
                    Some(
                        "SHA-256 verified installs ready to adopt into Local Chat, \
                             export to HF/Ollama, or seed when permitted."
                            .into(),
                    ),
                    rows,
                    cx,
                ))
            })
            .when_some(sw.pirateface_lookup.as_ref().filter(|_| live), |el, lk| {
                el.child(render_swarm_pirateface_quant_picker(lk, downloads, cx))
            })
            .when_some(
                live.then(|| {
                    render_swarm_endangered_section(
                        sw.endangered_feed.as_ref(),
                        sw.pirateface_home.as_ref(),
                        downloads,
                        cx,
                    )
                })
                .flatten(),
                |el, card| el.child(card),
            )
            .when_some(sw.pirateface_home.as_ref().filter(|_| live), |el, pf| {
                el.child(render_swarm_pirateface_section(pf, downloads, cx))
            })
            .when_some(filter_input, |el, inp| {
                el.child(Input::new(&inp).id("swarm-catalog-search").w_full())
            })
            .when(using_live_browse, |el| {
                let mirror = sw
                    .live_browse_catalog
                    .as_ref()
                    .map(|c| c.mirror_url.as_str())
                    .unwrap_or("live mirror");
                el.child(row_sub(
                    format!("Showing Live Mirror Results ({mirror})"),
                    "Switch back to your local verified offline snapshot at any time.",
                    act_btn(
                        "swarm-clear-live-browse",
                        "Show Offline Snapshot",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            swarm_ui_entity(&this.window_id, cx).update(cx, |s, cx| {
                                s.live_browse_catalog = None;
                                cx.notify();
                            });
                        }),
                    ),
                    cx,
                ))
            })
            .when_some(sw.nostrface_catalog.as_ref().filter(|_| live), |el, nf| {
                el.child(render_swarm_nostrface_section(nf, &query, downloads, cx))
            })
            .child(render_swarm_catalog_section(
                catalog,
                downloads,
                narrow_320,
                &swarm_scroll,
                cx,
            ))
            .children(tools_workbench)
    }

    fn render_swarm_controls_group(
        transport_choice: AnyElement,
        ui: &LocalUiState,
        sw: &SwarmUiState,
        downloads: SwarmDownloads,
        browse_ok: bool,
        anon_tor: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let cap = ui.swarm_upload_kib_s;
        let syncing = sw.snapshot_sync.is_armed();
        let browsing_live = sw.live_browse_fetch.is_armed();
        let loading_endangered = sw.endangered_fetch.is_armed();
        let fetching = sw.pirateface_fetch.is_armed();
        let via_tor_effective =
            anon_tor || ui.swarm_via_tor || ui.swarm_mirror == SwarmMirrorChoice::TorOnion;
        let nf_label = pick(via_tor_effective, "NostrFace (.onion)", "NostrFace Catalog");
        let loading_nf = sw.nostrface_fetch.is_armed();
        let loading_relays = sw.nostr_relay_fetch.is_armed();
        let sync_label = pick(
            via_tor_effective,
            "Sync OpenFace (.onion)",
            "Sync OpenFace Snapshot",
        );
        let relay_label = pick(via_tor_effective, "Relays (.onion)", "Query Relays");
        let budget = ui.swarm_storage_budget_gib;
        let adjust_button = |id, label, disabled, setting, adjust: fn(&mut LocalUiState)| {
            btn(
                id,
                label,
                Btn::Ghost,
                disabled || !sw.policy_hydrated || sw.starting_seed.is_some(),
                cx.listener(move |this, _, _, cx| {
                    if this.is_swarm_visible(cx) {
                        this.update_local_ui(cx, adjust);
                        this.persist_swarm_seeding_policy_async(setting, cx);
                    }
                }),
            )
        };
        let mirror_row = col()
            .gap_1p5()
            .child(row_sub(
                "Catalog Mirror & Tor Control Plane",
                if via_tor_effective && !sw.tor_proxy_ready {
                    "Tor proxy is offline. Start Cloak's Tor service before using Tor or \
                     .onion mirrors (BitTorrent P2P never routes over Tor)."
                } else if via_tor_effective {
                    "Catalog sync, Nostr relays, and mirror browsing route through Cloak's Tor \
                     SOCKS5 proxy. BitTorrent P2P stays off Tor."
                } else {
                    "Select openface.co, EU Tor (.onion), or a custom HTTPS mirror for catalog \
                     and snapshot requests."
                },
                row_wrap()
                    .gap_2()
                    .child(choice_strip(
                        "swarm-mirror-choice",
                        &[
                            (SwarmMirrorChoice::OpenFaceCo, "openface.co"),
                            (SwarmMirrorChoice::TorOnion, "EU Tor (.onion)"),
                            (SwarmMirrorChoice::CustomHttps, "Custom HTTPS"),
                        ],
                        ui.swarm_mirror,
                        cx.processor(|this, mirror, _, cx| {
                            this.update_local_ui(cx, |s| {
                                s.swarm_mirror = mirror;
                                if mirror == SwarmMirrorChoice::TorOnion {
                                    s.swarm_via_tor = true;
                                }
                            });
                        }),
                    ))
                    .child(labeled_checkbox(
                        "swarm-via-tor-toggle",
                        pick(
                            anon_tor,
                            "Tor required (Anon cloud)",
                            "Route catalog via Tor",
                        ),
                        via_tor_effective,
                        anon_tor || ui.swarm_mirror == SwarmMirrorChoice::TorOnion || !browse_ok,
                        cx.listener(|this, checked, _, cx| {
                            let v = *checked;
                            this.update_local_ui(cx, |s| s.swarm_via_tor = v);
                        }),
                    )),
                cx,
            ))
            .when(ui.swarm_mirror == SwarmMirrorChoice::CustomHttps, |el| {
                el.when_some(ui.swarm_mirror_custom_input.as_ref(), |el, inp| {
                    el.child(Input::new(inp).id("swarm-mirror-custom-input").w_full())
                })
            })
            .into_any_element();

        let quants = [
            ("", "All files"),
            ("*Q4_K_M*.gguf", "Q4_K_M"),
            ("*Q5_K_M*.gguf", "Q5_K_M"),
            ("*Q6_K*.gguf", "Q6_K"),
            ("*Q8_0*.gguf", "Q8_0"),
            ("*IQ4_XS*.gguf", "IQ4_XS"),
        ];
        let chips = quants
            .into_iter()
            .enumerate()
            .map(|(ix, (pattern, label))| {
                choice_btn(
                    format!("swarm-quant-{ix}"),
                    end_truncate(label, 12),
                    ui.swarm_quant_filter == pattern,
                    cx.listener(move |this, _, window, cx| {
                        this.update_local_ui(cx, |s| s.swarm_quant_filter = pattern.into());
                        let inp = local_ui_entity(&this.window_id, cx)
                            .read(cx)
                            .swarm_include_input
                            .clone();
                        set_input_text(&inp, pattern, window, cx);
                        this.set_pending_p2p_target(None, cx);
                        swarm_ui_entity(&this.window_id, cx).update(cx, |s, _| {
                            s.pirateface_lookup_abort.abort_now();
                            s.bump(SwarmGen::PirateFaceLookup);
                            s.pirateface_lookup = None;
                        });
                    }),
                )
            });

        let quant_row = col()
            .gap_1p5()
            .child(row_sub(
                "Selective Quant Filter (`--include`) & Mainline DHT",
                "Select a single GGUF quant or custom globs (automatically keeps sibling shards, \
                 mmproj, and LICENSE files). Mainline DHT is opt-in and off by default.",
                row_wrap()
                    .gap_1p5()
                    .children(chips)
                    .child(labeled_checkbox(
                        "swarm-dht-toggle",
                        "Allow Mainline DHT (opt-in)",
                        ui.swarm_allow_dht,
                        !downloads.p2p_allowed(),
                        cx.listener(|this, checked, _, cx| {
                            let v = *checked;
                            this.update_local_ui(cx, |s| s.swarm_allow_dht = v);
                        }),
                    )),
                cx,
            ))
            .when_some(ui.swarm_include_input.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("swarm-include-input").w_full())
            })
            .into_any_element();

        grouped_rows(
            "swarm-transport-group",
            [
                transport_choice,
                mirror_row,
                quant_row,
                row_sub(
                    "Confined P2P seeding",
                    "Seeding exposes your IP address. Rescue shares one eligible installed bundle \
                     with fewer than 3 seeders, within your budget. Caps apply to new seeds.",
                    row_wrap()
                        .gap_2()
                        .child(labeled_checkbox(
                            "swarm-seeding-toggle",
                            "Allow seeding",
                            ui.swarm_seeding_enabled,
                            sw.stopping_seeds
                                || (!ui.swarm_seeding_enabled
                                    && (!downloads.p2p_allowed() || !sw.policy_hydrated)),
                            cx.listener(|this, checked, _, cx| {
                                if *checked && this.swarm_live_policy(false, cx).is_none() {
                                    return;
                                }
                                this.update_local_ui(cx, |s| {
                                    s.swarm_seeding_enabled = *checked;
                                    if !*checked {
                                        s.swarm_endangered_rescue = false;
                                    }
                                });
                                if *checked {
                                    this.check_swarm_seed_permissions(false, cx);
                                } else {
                                    this.persist_swarm_seeding_policy_async(
                                        SeedSetting::Rescue,
                                        cx,
                                    );
                                    this.stop_active_swarm_seeds_async(cx);
                                }
                            }),
                        ))
                        .child(quiet_value(format!("Upload: {cap} KiB/s"), cx))
                        .child(adjust_button(
                            "swarm-cap-down",
                            "-256 KiB/s",
                            cap <= 128,
                            SeedSetting::UploadCap,
                            |s| {
                                s.swarm_upload_kib_s =
                                    s.swarm_upload_kib_s.saturating_sub(256).max(128);
                            },
                        ))
                        .child(adjust_button(
                            "swarm-cap-up",
                            "+256 KiB/s",
                            cap >= 16_384,
                            SeedSetting::UploadCap,
                            |s| {
                                s.swarm_upload_kib_s = (s.swarm_upload_kib_s + 256).min(16_384);
                            },
                        ))
                        .child(quiet_value(format!("Budget: {budget} GiB"), cx))
                        .child(adjust_button(
                            "swarm-budget-down",
                            "-10 GiB",
                            budget <= 10,
                            SeedSetting::StorageBudget,
                            |s| {
                                s.swarm_storage_budget_gib =
                                    s.swarm_storage_budget_gib.saturating_sub(10).max(10);
                            },
                        ))
                        .child(adjust_button(
                            "swarm-budget-up",
                            "+10 GiB",
                            budget >= 1000,
                            SeedSetting::StorageBudget,
                            |s| {
                                s.swarm_storage_budget_gib =
                                    (s.swarm_storage_budget_gib + 10).min(1000);
                            },
                        ))
                        .child(labeled_checkbox(
                            "swarm-rescue-toggle",
                            "Endangered rescue",
                            ui.swarm_endangered_rescue,
                            !ui.swarm_endangered_rescue
                                && (!ui.swarm_seeding_enabled
                                    || !downloads.p2p_allowed()
                                    || !sw.policy_hydrated
                                    || downloads.starting),
                            cx.listener(|this, checked, _, cx| {
                                if *checked && this.swarm_live_policy(false, cx).is_none() {
                                    return;
                                }
                                this.update_local_ui(cx, |s| {
                                    s.swarm_endangered_rescue = *checked && s.swarm_seeding_enabled;
                                });
                                this.persist_swarm_seeding_policy_async(SeedSetting::Rescue, cx);
                                if !*checked {
                                    swarm_ui_entity(&this.window_id, cx)
                                        .update(cx, |s, _| s.cancel_rescue());
                                }
                                this.check_swarm_seed_permissions(*checked, cx);
                            }),
                        )),
                    cx,
                ),
                row_sub(
                    "Catalog Sync, Live Mirror, Relays & Cache Tools",
                    "Sync offline snapshots, browse NostrFace/live mirrors, query Nostr relays \
                     (all support Tor .onion in Anonymous cloud), rescue endangered models (<3 seeders), \
                     or deduplicate caches.",
                    row_wrap()
                        .child(btn(
                            "swarm-sync-snapshot-btn",
                            pick(syncing, "Syncing…", sync_label),
                            Btn::Primary,
                            !browse_ok || syncing,
                            cx.listener(|this, _, _, cx| this.trigger_openface_snapshot_sync(cx)),
                        ))
                        .child(btn(
                            "swarm-live-browse-btn",
                            pick(
                                browsing_live,
                                "Browsing…",
                                pick(
                                    via_tor_effective,
                                    "Browse Mirror (Tor)",
                                    "Browse Live Mirror",
                                ),
                            ),
                            Btn::Ghost,
                            !browse_ok || browsing_live,
                            cx.listener(|this, _, _, cx| this.trigger_openface_live_browse(cx)),
                        ))
                        .child(btn(
                            "swarm-endangered-btn",
                            pick(loading_endangered, "Loading…", "Endangered (<3)"),
                            Btn::Ghost,
                            !browse_ok || loading_endangered,
                            cx.listener(|this, _, _, cx| {
                                this.trigger_openface_endangered_fetch(cx)
                            }),
                        ))
                        .child(btn(
                            "swarm-pirateface-load-btn",
                            pick(fetching, "Loading…", "PirateFace Spotlight"),
                            Btn::Ghost,
                            !browse_ok || fetching,
                            cx.listener(|this, _, _, cx| this.trigger_pirateface_home_fetch(cx)),
                        ))
                        .child(btn(
                            "swarm-nostrface-load-btn",
                            pick(loading_nf, "Loading NostrFace…", nf_label),
                            Btn::Ghost,
                            !browse_ok || loading_nf,
                            cx.listener(|this, _, _, cx| this.trigger_nostrface_catalog_fetch(cx)),
                        ))
                        .child(btn(
                            "swarm-nostr-relays-btn",
                            pick(loading_relays, "Querying…", relay_label),
                            Btn::Ghost,
                            !browse_ok || loading_relays,
                            cx.listener(|this, _, _, cx| this.trigger_nostrface_relay_fetch(cx)),
                        ))
                        .child(labeled_checkbox(
                            "swarm-cow-toggle",
                            "OS CoW",
                            ui.swarm_cow_cross_seed,
                            false,
                            cx.listener(|this, checked, _, cx| {
                                let v = *checked;
                                this.update_local_ui(cx, |s| s.swarm_cow_cross_seed = v);
                            }),
                        ))
                        .child(btn(
                            "swarm-cache-dedupe",
                            pick(sw.running_dedupe, "Scanning…", "Dedupe Cache"),
                            Btn::Ghost,
                            sw.running_dedupe,
                            cx.listener(|this, _, _, cx| this.trigger_swarm_dedupe(false, cx)),
                        ))
                        .child(btn(
                            "swarm-cross-seed-scan",
                            pick(sw.running_cross_seed, "Scanning…", "Cross-Seed Scan"),
                            Btn::Ghost,
                            sw.running_cross_seed,
                            cx.listener(|this, _, _, cx| this.trigger_swarm_cross_seed_scan(cx)),
                        ))
                        .child(act_btn(
                            "swarm-refresh-btn",
                            "Refresh",
                            Btn::Ghost,
                            cx.listener(|this, _, _, cx| this.refresh_swarm_runtime_async(cx)),
                        )),
                    cx,
                ),
            ],
            cx,
        )
    }

    /// Resolves the isolated writable `models/` directory for this desktop service instance
    /// (never writes into any attached `--readonly-host-dir`).
    pub(crate) fn local_models_dir(&self) -> PathBuf {
        let data_dir = self
            .service
            .db_path()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_data_dir);
        default_models_dir(&data_dir)
    }

    /// Attaches one per-window observer to `self.session` so any policy downgrade (`Local only`,
    /// `Anonymous cloud`, or `Offline Session`) immediately cancels & aborts in-flight model
    /// downloads AND stops confined Swarm transfers/seeding even while viewing another sphere
    /// (State-Machine Invariant #5).
    pub(super) fn ensure_local_session_policy_observer(&self, cx: &mut Context<Self>) {
        let ent = local_ui_entity(&self.window_id, cx);
        if ent.read(cx)._session_policy_sub.is_some() {
            return;
        }
        let initial_svc_gen = self.session.read(cx).service_generation;
        let ws_entity = cx.entity();
        let sub = cx.observe(&self.session, |this, session, cx| {
            let live = session.read(cx).clone();
            let ui_ent = local_ui_entity(&this.window_id, cx);
            let aborted = ui_ent.update(cx, |s, cx| {
                let aborted = s.enforce_policy_teardown(
                    live.policy_epoch,
                    live.security_profile,
                    live.offline_session_enforced,
                );
                let prev_gen = s.engines.last_service_generation;
                let gen_changed = prev_gen != 0 && prev_gen != live.service_generation;
                if live.locked && (!s.last_locked || gen_changed) {
                    s.on_session_locked();
                } else if !live.locked && gen_changed {
                    s.engines.cancel_all(true);
                }
                s.last_locked = live.locked;
                s.engines.last_service_generation = live.service_generation;
                cx.notify();
                aborted
            });
            let stopped_broker = this.service.secrets_broker_enforce_policy_or_lock(
                live.locked,
                live.security_profile,
                live.offline_session_enforced,
            );
            if stopped_broker {
                ui_ent.update(cx, |s, cx| {
                    s.secrets_broker_running = false;
                    s.secrets_broker_busy = false;
                    if let Some(snap) = s.secrets_broker_snapshot.as_mut() {
                        snap.is_running = false;
                        snap.pid = None;
                        snap.active_approvals.clear();
                    }
                    s.status_notice = Some(
                        "Stopped Secrets & SSH Broker sockets and revoked timed approvals due to \
                         lock or privacy posture change."
                            .into(),
                    );
                    cx.notify();
                });
                this.refresh_secrets_broker_snapshot_async(cx);
            }
            let blocked = live.locked
                || !direct_downloads_allowed(live.security_profile, live.offline_session_enforced);
            let existing_swarm = cx
                .try_global::<SwarmUiGlobal>()
                .and_then(|g| g.windows.get(&this.window_id))
                .cloned();
            if let Some(swarm_ent) = existing_swarm {
                let effect = swarm_ent.update(cx, |sw, cx| {
                    if live.locked {
                        sw.cancel_window_tasks();
                    }
                    let effect = sw.enforce_policy_teardown(
                        live.policy_epoch,
                        live.security_profile,
                        live.offline_session_enforced,
                        live.locked,
                    );
                    cx.notify();
                    effect
                });
                if effect.sync_backend {
                    this.sync_swarm_policy_and_refresh_async(effect.downgraded_active, cx);
                }
            } else if blocked {
                this.service.model_share_enforce_policy_teardown_async(
                    live.security_profile,
                    live.offline_session_enforced,
                );
            }
            if let Some((spec, models_dir)) = aborted {
                this.inspect_aborted_model_on_disk_async(spec, models_dir, cx);
            }
            cx.notify();
        });
        ent.update(cx, |s, ent_cx| {
            if s._session_policy_sub.is_none() {
                s._session_policy_sub = Some(sub);
                s.engines.last_service_generation = initial_svc_gen;
                if s.engines._workspace_sphere_sub.is_none() {
                    s.engines._workspace_sphere_sub =
                        Some(ent_cx.observe(&ws_entity, |st, ws, cx| {
                            if ws.read(cx).active_sphere != CloakSphere::Local
                                && st.engines.scanning_servers
                            {
                                st.engines.cancel_server_scan();
                            }
                        }));
                }
            }
        });
    }

    /// Strictly read-only, generation-fenced background inspection of a single aborted or
    /// superseded model so saved partial bytes remain visible on its card for resume.
    pub(crate) fn inspect_aborted_model_on_disk_async(
        &self,
        spec: CatalogModelSpec,
        models_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let ent = local_ui_entity(&self.window_id, cx);
        let captured_scan_gen = ent.read(cx).model_disk_scan_gen;
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            let Some(status) = cx
                .background_executor()
                .spawn(async move {
                    models_dir
                        .is_dir()
                        .then(|| inspect_model_on_disk(&models_dir, spec))
                })
                .await
            else {
                return;
            };
            let matched = weak_ent
                .update(cx, |s, cx| {
                    if s.model_disk_scan_gen != captured_scan_gen
                        || s.active_download
                            .as_ref()
                            .is_some_and(|dl| dl.spec.id == status.spec.id)
                    {
                        return false;
                    }
                    if status.installed || status.has_partials || status.installed_bytes > 0 {
                        s.observed_model_statuses
                            .insert(status.spec.id.clone(), status);
                    } else {
                        s.observed_model_statuses.remove(&status.spec.id);
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if matched {
                notify_models(&weak_self, false, cx);
            }
        })
        .detach();
    }

    /// Generation-token guarded, strictly read-only background scan of `local_models_dir()`,
    /// encrypted KV cache metadata, and previously adopted Swarm pins (zero disk I/O in `render()`).
    pub(crate) fn refresh_local_models_disk_status(&self, cx: &mut Context<Self>) {
        let models_dir = self.local_models_dir();
        let ent = local_ui_entity(&self.window_id, cx);
        let (captured_gen, captured_kv_gen, import_gen, tracked_specs) = ent.update(cx, |s, _| {
            s.model_disk_scan_gen = s.model_disk_scan_gen.saturating_add(1);
            s.local_models_dir_scanned = true;
            let specs: Vec<CatalogModelSpec> = s
                .observed_model_statuses
                .values()
                .map(|st| st.spec.clone())
                .collect();
            (
                s.model_disk_scan_gen,
                s.kv_cache_gen,
                (!s.studio_importing).then_some(s.studio_import_gen),
                specs,
            )
        });
        let svc_bg = self.service.clone();
        Self::run_model_job(
            &ent,
            (|s| &mut s.model_disk_scan_gen, captured_gen),
            move || {
                let mut found = scan_local_models_dir_readonly(&models_dir);
                if models_dir.is_dir() {
                    for spec in tracked_specs {
                        if !found.contains_key(&spec.id) {
                            let st = inspect_model_on_disk(&models_dir, spec);
                            if st.installed || st.has_partials || st.installed_bytes > 0 {
                                found.insert(st.spec.id.clone(), st);
                            }
                        }
                    }
                }
                let mut kv_snap = svc_bg.kv_cache_snapshot();
                let (disk_kv_n, disk_kv_b) = inspect_kv_cache_readonly(&svc_bg.data_dir());
                if kv_snap.entry_count == 0 && disk_kv_n > 0 {
                    kv_snap.entry_count = disk_kv_n;
                    kv_snap.used_bytes = disk_kv_b;
                }
                let inf_policy = svc_bg.local_inference_policy();
                let imported = svc_bg.studio_list_imported_models();
                let pinned = svc_bg.studio_list_pinned_artifacts();
                let _ = svc_bg.model_share_sync_pinned_adopted_models();
                (found, kv_snap, inf_policy, imported, pinned)
            },
            move |s, (scanned, kv_snap, inf_policy, imported_models, pinned_store)| {
                let disk_status_changed = s.observed_model_statuses.len() != scanned.len()
                    || s.observed_model_statuses.iter().any(|(k, prev)| {
                        scanned
                            .get(k)
                            .is_none_or(|cur| cur.installed != prev.installed)
                    });
                s.observed_model_statuses = scanned;
                if s.kv_cache_gen == captured_kv_gen && !s.kv_cache_busy {
                    apply_kv_snapshot_to_ui(s, kv_snap);
                }
                if !s.inference_policy_loaded {
                    apply_inference_policy_to_ui(s, &inf_policy);
                }
                if Some(s.studio_import_gen) == import_gen {
                    s.studio_imported_models = imported_models;
                    s.studio_pinned_store = pinned_store;
                }
                disk_status_changed
            },
            cx,
        );
    }

    /// Refreshes Wave 2A's off-lock `Arc<[LocalPickerModel]>` cache on GPUI's background
    /// executor so UI rendering never stalls and `WorkspaceWindow`'s event-driven wakeup loop
    /// stays deterministic under `#[gpui_kit::test]` (avoids waking GPUI's `TestScheduler`
    /// from a foreign Tokio thread via `broadcast_workspace_update`).
    fn refresh_local_models_cache_async(&self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = svc.workspace_refresh_local_models();
            })
            .detach();
    }

    fn model_service_generation(&self) -> Option<u64> {
        let session = self.service.snapshot().ok()?;
        (!session.locked).then_some(session.service_generation)
    }

    /// Each deletion finishes independently. Only the following disk scans supersede each other.
    pub(crate) fn delete_installed_local_model(
        &mut self,
        model_id: &str,
        display_name: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(service_gen) = self.model_service_generation() else {
            return;
        };
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let ent = local_ui_entity(&self.window_id, cx);
        let pinned_id = resolve_downloadable_model_spec(model_id).map(|s| s.id);
        let target_id = pinned_id.clone().unwrap_or_else(|| model_id.to_owned());
        let is_downloading = ent
            .read(cx)
            .active_download
            .as_ref()
            .is_some_and(|dl| dl.matches_model(model_id, pinned_id.as_deref()));
        if is_downloading {
            self.set_local_status_notice(
                format!("Cancel the active download for {display_name} before deleting it."),
                cx,
            );
            return;
        }
        let models_dir = self.local_models_dir();
        self.set_local_status_notice(format!("Removing {display_name} from local disk…"), cx);
        let req_id = model_id.to_owned();
        let del_id = target_id.clone();
        let name = display_name.to_owned();
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { delete_curated_model_on_disk(&models_dir, &del_id) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let Some(ent) = weak_ent.upgrade() else {
                    return;
                };
                if this.model_service_generation() != Some(service_gen) {
                    return;
                }
                ent.update(cx, |s, cx| {
                    cx.notify();
                    let out = match result {
                        Ok(out) => out,
                        Err(err) => {
                            s.status_notice = Some(format!("Could not delete {name}: {err}"));
                            return;
                        }
                    };
                    for id in [target_id, req_id] {
                        s.observed_model_statuses.remove(&id);
                        if s.selected_model_id.as_ref() == Some(&id) {
                            s.selected_model_id = None;
                        }
                    }
                    let files = human_plural(out.removed_files.len(), "file", "files");
                    let kept = out.preserved_sidecars.len();
                    s.status_notice = Some(if out.removed_files.is_empty() && !out.removed_dir {
                        format!("{name} was already absent from disk.")
                    } else if kept == 0 {
                        format!("Deleted {name} ({files}).")
                    } else {
                        format!("Deleted {name} ({files}, preserved {kept} shared sidecar).")
                    });
                });
                this.refresh_local_models_cache_async(cx);
                this.refresh_local_models_disk_status(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_download_policy_blocked(
        &self,
        display_name: String,
        epoch: Option<u64>,
        profile: SecurityProfile,
        offline: bool,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        let ent = local_ui_entity(&self.window_id, cx);
        let aborted = ent.update(cx, |s, cx| {
            let aborted =
                s.enforce_policy_teardown(epoch.unwrap_or(s.last_policy_epoch), profile, offline);
            s.blocked_download_label = Some(display_name);
            s.status_notice = Some(reason);
            cx.notify();
            aborted
        });
        if let Some((aborted_spec, aborted_dir)) = aborted {
            self.inspect_aborted_model_on_disk_async(aborted_spec, aborted_dir, cx);
        }
        cx.notify();
    }

    /// Generation-token guarded real model download / cancel handler backed by
    /// `cloak_core::models` + `RuntimeBridge`.
    ///
    /// Never announces a started or cancelled download unless a real `cloak_core::models`
    /// download task was genuinely spawned or cancelled.
    pub(crate) fn handle_model_download_click(
        &mut self,
        model_id: &str,
        display_name: &str,
        cx: &mut Context<Self>,
    ) {
        self.handle_pinned_download(
            model_id,
            display_name,
            resolve_downloadable_model_spec(model_id),
            cx,
        );
    }

    pub(crate) fn handle_unfiltered_lora_download(
        &mut self,
        adapter: &AdapterSpec,
        display_name: &str,
        cx: &mut Context<Self>,
    ) {
        let spec = adapter_catalog_spec(adapter, display_name);
        self.handle_pinned_download(&adapter.id, display_name, Some(spec), cx);
    }

    // The prompt rewriter is pinned in the release manifest, outside the Chat picker catalog.
    // Use the same transfer, policy, cancellation and disk verification as the Local page.
    pub(crate) fn handle_rewriter_download(
        &mut self,
        pin: &cloak_core::models::RewordingModelSpec,
        cx: &mut Context<Self>,
    ) {
        let spec = pin
            .files
            .iter()
            .find(|file| file.is_weights_gguf())
            .map(|weights| CatalogModelSpec {
                id: pin.name.clone(),
                manifest_name: pin.name.clone(),
                display_name: pin.label.clone(),
                role: cloak_core::models::ModelRole::MoreModels,
                role_title: "Prompt Rewriter".into(),
                catalog_category: Default::default(),
                summary: "Local prompt rewriting".into(),
                repo: weights.source_repo.clone(),
                revision: weights.source_revision.clone(),
                license: "See model repository".into(),
                declared_license: None,
                engine: "llama.cpp".into(),
                is_gguf: true,
                has_mmproj: pin.files.iter().any(|f| f.is_mmproj()),
                total_bytes: pin.total_bytes,
                memory_gib: pin.cloak_memory_gib as f64,
                context_tokens: pin.context_tokens,
                files: pin.files.clone(),
                unfiltered_lora: None,
                min_engine_build: None,
                drafters: vec![],
            });
        self.handle_pinned_download(&pin.name, &pin.label, spec, cx);
    }

    fn handle_pinned_download(
        &mut self,
        model_id: &str,
        display_name: &str,
        pinned_spec: Option<CatalogModelSpec>,
        cx: &mut Context<Self>,
    ) {
        let pinned_id = pinned_spec.as_ref().map(|s| s.id.as_str());
        let ent = local_ui_entity(&self.window_id, cx);

        // 1. Clicking an already-running download requests real cooperative cancellation.
        if ent
            .read(cx)
            .active_download
            .as_ref()
            .is_some_and(|dl| dl.matches_model(model_id, pinned_id))
        {
            return self.cancel_active_model_download(cx);
        }

        // 2. Refuse to fake a download (or prompt weakening privacy mode!) for preview/reference
        //    entries that do not have a pinned direct-download manifest in cloak-core.
        let Some(spec) = pinned_spec else {
            return self.update_local_ui(cx, |s| {
                s.blocked_download_label = None;
                s.status_notice = Some(format!(
                    "{display_name} does not have an active direct-download manifest in cloak-core yet \
                     (preview only — no network bytes downloaded). Copy the Hugging Face URL \
                     or import local GGUF / MLX files in Model Studio."
                ));
            });
        };

        // 3. Re-validate live privacy/offline policy before touching network sockets.
        let sess = self.session.read(cx).clone();
        if !direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced) {
            let reason =
                blocked_download_reason(sess.security_profile, sess.offline_session_enforced);
            return self.handle_download_policy_blocked(
                display_name.to_owned(),
                Some(sess.policy_epoch),
                sess.security_profile,
                sess.offline_session_enforced,
                reason,
                cx,
            );
        }

        // 4. Avoid redundant multi-GB re-hash if already observed installed on disk.
        if ent
            .read(cx)
            .observed_model_statuses
            .get(&spec.id)
            .is_some_and(|st| st.installed)
        {
            return self.set_local_status_notice(
                format!("Files for {display_name} are already present on disk."),
                cx,
            );
        }

        let req = ModelDownloadRequest::for_curated_spec(
            model_id,
            display_name,
            spec,
            self.local_models_dir(),
            sess.security_profile,
            sess.offline_session_enforced,
        );
        self.start_model_download_request(req, cx);
    }

    /// Requests real cooperative cancellation of the currently running `cloak_core::models` task,
    /// with a short grace watchdog that aborts hung connect-phase sockets cleanly.
    fn cancel_active_model_download(&mut self, cx: &mut Context<Self>) {
        let ent = local_ui_entity(&self.window_id, cx);
        let cancel_info = ent.update(cx, |s, cx| {
            let dl = s.active_download.as_mut()?;
            if dl.cancelling {
                return None;
            }
            dl.request_cancel();
            let gen_id = dl.generation;
            let name = dl.display_name.clone();
            let spec = dl.spec.clone();
            let models_dir = dl.models_dir.clone();
            s.status_notice = Some(format!("Cancelling download for {name}…"));
            cx.notify();
            Some((gen_id, name, spec, models_dir))
        });
        cx.notify();

        let Some((cancel_gen, display_name, spec, models_dir)) = cancel_info else {
            return;
        };
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            // If the Tokio worker is still blocked in connect/headers after 500ms, abort it now.
            let abort_gen = weak_ent
                .update(cx, |s, _| {
                    let dl = s.active_download.as_ref()?;
                    if s.download_gen != cancel_gen || dl.generation != cancel_gen || !dl.cancelling
                    {
                        return None;
                    }
                    Some(abort_download(s))
                })
                .ok()
                .flatten();
            let Some(abort_gen) = abort_gen else {
                return;
            };
            finish_aborted_download_inspect(
                (weak_ent, weak_self),
                (models_dir, spec),
                abort_gen,
                &display_name,
                false,
                cx,
            )
            .await;
        })
        .detach();
    }

    /// Spawns a real `cloak_core::models` download on `self.service.runtime_bridge()` and streams
    /// real progress, errors, and final `InstalledModelStatus` back into `LocalUiState`.
    pub(crate) fn start_model_download_request(
        &mut self,
        req: ModelDownloadRequest,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        self.ensure_local_session_policy_observer(cx);
        let ent = local_ui_entity(&self.window_id, cx);
        let display_name = req.display_name.clone();

        if let Err(err) = validate_model_download_request(&req) {
            return match err {
                ModelDownloadStartError::PolicyBlocked(reason) => self
                    .handle_download_policy_blocked(
                        display_name,
                        None,
                        req.security_profile,
                        req.offline_session_enforced,
                        reason,
                        cx,
                    ),
                ModelDownloadStartError::InvalidManifest(reason) => {
                    self.set_local_status_notice(reason, cx);
                }
            };
        }

        // Cancel and abort any previous active download BEFORE spawning its replacement so two
        // downloads never overlap and the superseded model's partial bytes stay visible on disk.
        let new_spec_id = req.spec.id.clone();
        let (next_gen, superseded_model) = ent.update(cx, |s, _| {
            let prev = s.active_download.take().and_then(|mut old| {
                old.cancel_and_abort();
                (old.spec.id != new_spec_id).then_some((old.spec.clone(), old.models_dir.clone()))
            });
            s.download_gen = s.download_gen.saturating_add(1);
            (s.download_gen, prev)
        });
        if let Some((prev_spec, prev_dir)) = superseded_model {
            self.inspect_aborted_model_on_disk_async(prev_spec, prev_dir, cx);
        }

        let (active, rx) = match spawn_model_download(self.service.runtime_bridge(), next_gen, req)
        {
            Ok(pair) => pair,
            Err(ModelDownloadStartError::PolicyBlocked(reason)) => {
                return self.update_local_ui(cx, |s| {
                    s.blocked_download_label = Some(display_name);
                    s.status_notice = Some(reason);
                });
            }
            Err(ModelDownloadStartError::InvalidManifest(reason)) => {
                return self.set_local_status_notice(reason, cx);
            }
        };

        let disk = (active.models_dir.clone(), active.spec.clone());
        ent.update(cx, |s, cx| {
            s.blocked_download_label = None;
            s.status_notice = Some(format!(
                "Connecting to download {display_name} ({} across {})…",
                format_bytes(active.total_bytes),
                human_plural(active.total_files, "file", "files")
            ));
            s.active_download = Some(active);
            cx.notify();
        });
        cx.notify();

        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            loop {
                let mut latest_progress = None;
                let (finished_outcome, disconnected) = loop {
                    match rx.try_recv() {
                        Ok(ModelDownloadEvent::Progress(prog)) => latest_progress = Some(prog),
                        Ok(ModelDownloadEvent::Finished(outcome)) => break (Some(*outcome), false),
                        Err(smol::channel::TryRecvError::Empty) => break (None, false),
                        Err(smol::channel::TryRecvError::Closed) => break (None, true),
                    }
                };

                if let Some(prog) = latest_progress {
                    let progress_notice = format_download_progress_notice(&display_name, &prog);
                    let keep = weak_ent
                        .update(cx, |s, cx| {
                            let Some(dl) = s.active_download.as_mut() else {
                                return false;
                            };
                            if s.download_gen != next_gen || dl.generation != next_gen {
                                return false;
                            }
                            dl.last_progress = Some(prog);
                            if !dl.cancelling {
                                s.status_notice = Some(progress_notice);
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                    if !keep && finished_outcome.is_none() {
                        break;
                    }
                }

                if let Some(outcome) = finished_outcome {
                    let mut should_refresh_picker = false;
                    let _ = weak_ent.update(cx, |s, cx| {
                        if s.download_gen != next_gen {
                            return;
                        }
                        if let Some(mut dl) = s.active_download.take() {
                            dl.mark_finished();
                        }
                        let (status, notice) = match outcome {
                            ModelDownloadOutcome::Completed { receipt, status } => {
                                should_refresh_picker = true;
                                let notice = if status.installed {
                                    format!(
                                        "Installed and verified {display_name} ({} across {}, SHA-256 receipt {}).",
                                        format_bytes(receipt.total_bytes),
                                        human_plural(receipt.files.len(), "file", "files"),
                                        receipt.receipt_id
                                    )
                                } else {
                                    format!(
                                        "Verification incomplete for {display_name} ({} on disk). Try downloading again.",
                                        format_bytes(status.installed_bytes)
                                    )
                                };
                                (status, notice)
                            }
                            ModelDownloadOutcome::Cancelled { status } => {
                                let notice =
                                    format_cancelled_download_notice(&display_name, &status);
                                (status, notice)
                            }
                            ModelDownloadOutcome::Failed {
                                kind,
                                message,
                                detail,
                                status,
                            } => {
                                eprintln!(
                                    "cloak-desktop: model download failed ({kind:?}): {detail}"
                                );
                                (status, format!("Download failed for {display_name}: {message}"))
                            }
                        };
                        record_observed_model_status(&mut s.observed_model_statuses, status);
                        s.status_notice = Some(notice);
                        cx.notify();
                    });
                    notify_models(&weak_self, should_refresh_picker, cx);
                    break;
                }

                if disconnected {
                    // Never leave `active_download` stuck if the worker exited unexpectedly
                    // without sending `Finished`.
                    let unexpected_gen = weak_ent
                        .update(cx, |s, cx| {
                            if s.download_gen != next_gen || s.active_download.is_none() {
                                return None;
                            }
                            let generation = abort_download(s);
                            s.status_notice = Some(format!(
                                "Download stopped unexpectedly for {display_name}. Inspecting saved files on disk…"
                            ));
                            cx.notify();
                            Some(generation)
                        })
                        .ok()
                        .flatten();
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                    if let Some(err_gen) = unexpected_gen {
                        finish_aborted_download_inspect(
                            (weak_ent, weak_self),
                            disk,
                            err_gen,
                            &display_name,
                            true,
                            cx,
                        )
                        .await;
                    }
                    break;
                }

                let still_current = weak_ent
                    .read_with(cx, |s, _| {
                        s.download_gen == next_gen && s.active_download.is_some()
                    })
                    .unwrap_or(false);
                if !still_current {
                    break;
                }

                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
        })
        .detach();
    }

    fn is_swarm_visible(&self, cx: &App) -> bool {
        !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && self.active_sphere == CloakSphere::Local
            && cx.has_global::<crate::spheres::local::state::LocalWorkspaceGlobal>()
            && cx
                .global::<crate::spheres::local::state::LocalWorkspaceGlobal>()
                .windows
                .get(&self.window_id)
                .is_some_and(|e| {
                    e.read(cx).active_page == crate::spheres::local::registry::LocalPage::Swarm
                })
    }

    fn begin_swarm_task(
        &self,
        slot: SwarmGen,
        prepare: impl FnOnce(&mut SwarmUiState),
        cx: &mut Context<Self>,
    ) -> SwarmTask {
        cx.notify();
        swarm_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            let task = s.start_task(slot, cx);
            prepare(s);
            cx.notify();
            task
        })
    }

    pub(super) fn spawn_swarm_bg<T: Send + 'static>(
        &self,
        slot: SwarmGen,
        prepare: impl FnOnce(&mut SwarmUiState),
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut SwarmUiState, T) -> (Option<String>, bool) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = self.begin_swarm_task(slot, prepare, cx);
        let weak_ui = local_ui_entity(&self.window_id, cx).downgrade();
        cx.spawn(async move |weak_self, cx| {
            let res = cx.background_executor().spawn(async move { work() }).await;
            task.finish(&weak_ui, &weak_self, |s| done(s, res), cx);
        })
        .detach();
    }

    pub(super) fn spawn_swarm_tokio<T: Send + 'static>(
        &self,
        slot: SwarmGen,
        fut: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut SwarmUiState, T) -> (Option<String>, bool) + 'static,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let policy = (
            session.policy_epoch,
            session.security_profile,
            session.offline_session_enforced,
            session.locked,
        );
        let mut cancel_slot = None;
        let task = self.begin_swarm_task(
            slot,
            |s| {
                let cancel = match slot {
                    SwarmGen::Stop => {
                        s.stopping = true;
                        return;
                    }
                    SwarmGen::StopSeeds => {
                        s.stopping_seeds = true;
                        return;
                    }
                    SwarmGen::SnapshotSync => &s.snapshot_sync,
                    SwarmGen::PirateFace => &s.pirateface_fetch,
                    SwarmGen::NostrFace => {
                        s.nostr_relay_fetch.abort_now();
                        s.bump(SwarmGen::NostrRelay);
                        &s.nostrface_fetch
                    }
                    SwarmGen::NostrRelay => {
                        s.nostrface_fetch.abort_now();
                        s.bump(SwarmGen::NostrFace);
                        &s.nostr_relay_fetch
                    }
                    SwarmGen::LiveBrowse => &s.live_browse_fetch,
                    SwarmGen::Endangered => &s.endangered_fetch,
                    SwarmGen::PirateFaceLookup => {
                        s.pirateface_lookup = None;
                        &s.pirateface_lookup_abort
                    }
                    SwarmGen::ShaFind => &s.sha_find_fetch,
                    _ => return,
                };
                cancel_slot = Some(cancel.clone());
            },
            cx,
        );
        let svc = self.service.clone();
        let job = self.service.runtime_bridge().spawn(async move {
            if svc.model_share_live_policy_with_epoch() != policy
                && !matches!(slot, SwarmGen::Stop | SwarmGen::StopSeeds)
            {
                return None;
            }
            Some(fut.await)
        });
        if let Some(cancel) = cancel_slot {
            let abort = job.abort_handle();
            cancel.arm(move || abort.abort());
        }
        let weak_ui = local_ui_entity(&self.window_id, cx).downgrade();
        cx.spawn(async move |weak_self, cx| {
            let res = job.await;
            let current = weak_self
                .read_with(cx, |this, _| {
                    this.service.model_share_live_policy_with_epoch() == policy
                })
                .unwrap_or(false);
            task.finish(
                &weak_ui,
                &weak_self,
                |s| {
                    res.ok()
                        .flatten()
                        .filter(|_| current)
                        .map_or((None, false), |r| done(s, r))
                },
                cx,
            );
        })
        .detach();
    }

    /// Serialized, generation-fenced policy sync & teardown (`sync_policy` + `stop_transfers`)
    /// that refreshes live transfer status before clearing
    /// `teardown_in_flight` so stopped transfers never linger stale or re-trigger teardown.
    fn sync_swarm_policy_and_refresh_async(&self, downgraded_active: bool, cx: &mut Context<Self>) {
        let swarm_ent = swarm_ui_entity(&self.window_id, cx);
        let live_bound_win = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .bound_window_id;
        bind_swarm_window_lifecycle(&self.window_id, live_bound_win, &swarm_ent, cx);
        let revision = swarm_ent.read(cx).runtime_rev;
        let task = swarm_ent.update(cx, |s, cx| s.start_task(SwarmGen::PolicySync, cx));
        let svc = self.service.clone();
        let refresh = !self.is_any_break_ui_active(cx) && !self.session.read(cx).locked;
        let job = self.service.runtime_bridge().spawn(async move {
            let outcome = svc.model_share_sync_live_policy().await;
            let snap = if refresh {
                svc.model_share_snapshot().ok()
            } else {
                None
            };
            (outcome, snap)
        });
        let weak_ui = local_ui_entity(&self.window_id, cx).downgrade();
        cx.spawn(async move |weak_self, cx| {
            let (outcome, fresh_snap) = job
                .await
                .unwrap_or_else(|_| (Err("policy sync interrupted".into()), None));
            let Some(()) = task.update(cx, |s| {
                if s.runtime_rev == revision && let Some(snap) = fresh_snap {
                    s.apply_runtime(snap);
                }
                s.teardown_in_flight = false;
            }) else {
                return;
            };
            match outcome {
                Err(err) => set_weak_ui_notice(&weak_ui, format!("Swarm policy sync failed: {err}"), cx),
                Ok(outcome) if outcome.stopped_live > 0 => {
                    set_weak_ui_notice(
                        &weak_ui,
                        format!(
                            "Privacy mode tightened: stopped {} active Swarm {}.",
                            outcome.stopped_live,
                            pick(outcome.stopped_live == 1, "transfer", "transfers")
                        ),
                        cx,
                    );
                }
                Ok(_) if downgraded_active => {
                    let _ = weak_ui.update(cx, |u, cx| {
                        if !u
                            .status_notice
                            .as_deref()
                            .is_some_and(|m| m.contains("Privacy mode tightened"))
                        {
                            u.status_notice = Some(
                                "Privacy mode tightened: paused external Swarm sync and P2P actions."
                                    .into(),
                            );
                        }
                        cx.notify();
                    });
                }
                Ok(_) => {}
            }
            let _ = weak_self.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    // Typing, reopening, and syncing the catalog all use this one search generation.
    pub(super) fn search_swarm_offline_catalog_async(&self, query: String, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        let request = OpenFaceBrowseQuery {
            query: query.clone(),
            limit: Some(100),
            ..Default::default()
        };
        self.spawn_swarm_bg(
            SwarmGen::Search,
            move |s| {
                if s.last_search_query != query {
                    s.offline_catalog = None;
                }
                s.last_search_query = query;
            },
            move || {
                let share = svc.model_share_service();
                share
                    .local_snapshot_status()
                    .map(|_| share.search_offline_catalog(&request))
                    .transpose()
            },
            |state, result| {
                let notice = result
                    .as_ref()
                    .err()
                    .map(|err| format!("Catalog search failed: {err}"));
                state.offline_catalog = result.ok().flatten();
                (notice, false)
            },
            cx,
        );
    }

    /// Passive refresh reads the journal without opening or recovering the coordinator.
    pub(crate) fn refresh_swarm_runtime_async(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) || self.session.read(cx).locked {
            return;
        }
        let ui = local_ui_entity(&self.window_id, cx);
        let query = read_input_trimmed(&ui.read(cx).swarm_filter_input, cx).to_lowercase();
        self.search_swarm_offline_catalog_async(query, cx);
        let sw = swarm_ui_entity(&self.window_id, cx);
        let need_cache = sw.read(cx).nostrface_catalog.is_none();
        let need_policy = !sw.read(cx).policy_hydrated;
        let pending_write = cx.global::<SwarmUiGlobal>().last_policy_write.clone();
        let revision = sw.read(cx).runtime_rev;
        let epoch = self.session.read(cx).policy_epoch;
        let task = self.begin_swarm_task(SwarmGen::Snapshot, |_| {}, cx);
        let svc = self.service.clone();
        let proposals_epoch = svc.model_share_proposals_epoch();
        cx.spawn(async move |weak_self, cx| {
            if need_policy && let Some(write) = pending_write {
                let _ = write.recv().await;
            }
            let (posture, inventory, info, active, tor_ready, proposals, cached_nf, seeding_policy) = cx
                .background_executor()
                .spawn(async move {
                    let share = svc.model_share_service();
                    let (https, p2p, seed) = share.telemetry_flags();
                    (
                        svc.model_share_sandbox_posture(),
                        svc.studio_swarm_inventory_readonly(),
                        share.local_snapshot_status(),
                        https || p2p || seed,
                        share.tor_socks_proxy().is_some(),
                        share.list_swarm_proposals().unwrap_or_default(),
                        need_cache
                            .then(|| share.load_cached_nostrface_catalog())
                            .flatten(),
                        need_policy.then(|| share.load_seeding_policy()),
                    )
                })
                .await;
            let Some((error, poll, policy)) = task.update(cx, |s| {
                if s.nostrface_catalog.is_none() {
                    s.nostrface_catalog = cached_nf;
                }
                s.tor_proxy_ready = tor_ready;
                s.swarm_proposals = proposals;
                s.last_proposals_epoch = proposals_epoch;
                let policy = seeding_policy.filter(|_| !s.policy_hydrated);
                if let Some(ref cfg) = policy {
                    s.seeding_policy = Some(cfg.clone());
                }
                s.policy_hydrated |= policy.is_some();
                if revision != s.runtime_rev {
                    return (None, has_live_transfers(&s.live_transfers), policy);
                }
                s.sandbox_posture = Some(posture);
                s.snapshot_info = info;
                let error = match inventory {
                    Ok((installs, worker)) => {
                        s.installs = installs;
                        s.worker_binary_available = worker;
                        None
                    }
                    Err(err) => {
                        s.installs.clear();
                        Some(err)
                    }
                };
                (
                    error,
                    active || has_live_transfers(&s.live_transfers),
                    policy,
                )
            }) else {
                return;
            };
            let _ = weak_self.update(cx, |this, cx| {
                if let Some(policy) = policy {
                    let (current, profile, offline, locked) =
                        this.service.model_share_live_policy_with_epoch();
                    let online_ok =
                        epoch == current && !locked && direct_downloads_allowed(profile, offline);
                    this.update_local_ui(cx, |ui| {
                        ui.swarm_upload_kib_s =
                            (policy.upload_cap_bps / 1024).clamp(128, 16_384) as u32;
                        // Never round a saved limit up to the first slider step.
                        ui.swarm_storage_budget_gib = (policy.storage_budget_bytes >> 30).min(1000);
                        // A saved preference cannot opt a new session into sharing.
                        ui.swarm_endangered_rescue =
                            policy.auto_rescue_endangered && online_ok && ui.swarm_seeding_enabled;
                    });
                }
                if let Some(err) = error {
                    this.set_local_status_notice(err, cx);
                }
                if poll {
                    this.ensure_swarm_transfer_poller(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn persist_swarm_seeding_policy_async(&self, setting: SeedSetting, cx: &mut Context<Self>) {
        let ui = local_ui_entity(&self.window_id, cx);
        let u = ui.read(cx);
        let cap = u64::from(u.swarm_upload_kib_s) * 1024;
        let budget = u.swarm_storage_budget_gib << 30;
        let rescue = u.swarm_endangered_rescue && u.swarm_seeding_enabled;
        let epoch = self.session.read(cx).policy_epoch;
        let task = self.begin_swarm_task(SwarmGen::PolicySave, |s| s.policy_hydrated = true, cx);
        // Closing the sender wakes every queued reader and the next edit.
        let (finished, next) = smol::channel::bounded(1);
        let previous = cx
            .global_mut::<SwarmUiGlobal>()
            .last_policy_write
            .replace(next);
        let weak_ui = ui.downgrade();
        let svc = self.service.clone();
        cx.spawn(async move |weak_self, cx| {
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let share = svc.model_share_service();
                    let mut cfg = share.load_seeding_policy();
                    match setting {
                        SeedSetting::UploadCap => {
                            cfg.preset = SeedingPolicyPreset::Custom;
                            cfg.upload_cap_bps = cap;
                        }
                        SeedSetting::StorageBudget => cfg.storage_budget_bytes = budget,
                        SeedSetting::Rescue => {
                            let (current, profile, offline, locked) =
                                svc.model_share_live_policy_with_epoch();
                            cfg.auto_rescue_endangered = rescue
                                && epoch == current
                                && !locked
                                && direct_downloads_allowed(profile, offline);
                        }
                    }
                    share.save_seeding_policy(cfg)
                })
                .await;
            drop(finished);
            task.finish(
                &weak_ui,
                &weak_self,
                |s| match result {
                    Ok(saved) => {
                        s.seeding_policy = Some(saved);
                        (None, false)
                    }
                    Err(e) => (Some(format!("Could not save seeding settings. {e}")), false),
                },
                cx,
            );
        })
        .detach();
    }

    // Only the live coordinator can check saved sharing permissions and seed reservations.
    fn check_swarm_seed_permissions(&self, rescue: bool, cx: &mut Context<Self>) {
        if !self.is_swarm_visible(cx) {
            return;
        }
        let svc = self.service.clone();
        let ui = local_ui_entity(&self.window_id, cx);
        let rescue = rescue && ui.read(cx).swarm_endangered_rescue;
        let weak_ui = ui.downgrade();
        let revision = swarm_ui_entity(&self.window_id, cx).read(cx).runtime_rev;
        let task = self.begin_swarm_task(SwarmGen::SeedPermissions, |_| {}, cx);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let share = svc.model_share_service();
                    let snapshot = share.snapshot()?;
                    let mut candidates = Vec::new();
                    if rescue {
                        let catalog = share.load_cached_nostrface_catalog();
                        for (id, inst) in &snapshot.coordinator.installs {
                            if !snapshot.seed_blocks.contains_key(id)
                                && endangered_install(&share, catalog.as_ref(), inst)
                            {
                                candidates.push((id.clone(), inst.total_bytes));
                            }
                        }
                    }
                    Ok::<_, String>((snapshot, candidates))
                })
                .await;
            let Ok((budget, rescue)) = weak_ui.read_with(cx, |u, _| {
                (
                    u.swarm_storage_budget_gib << 30,
                    rescue && u.swarm_endangered_rescue && u.swarm_seeding_enabled,
                )
            }) else {
                return;
            };
            let Some(outcome) = task.update(cx, |s| {
                let (snapshot, candidates) = result?;
                if s.runtime_rev == revision {
                    s.seed_blocks = Some(snapshot.seed_blocks);
                    s.worker_binary_available = snapshot.worker_binary_available;
                    s.sandbox_posture = Some(snapshot.posture);
                }
                if !rescue
                    || !s.p2p_available()
                    || s.transfer_start.is_armed()
                    || s.stopping
                    || s.stopping_seeds
                {
                    return Ok(None);
                }
                let transfers = if s.runtime_rev == revision {
                    &snapshot.live_transfers
                } else {
                    &s.live_transfers
                };
                let remaining = remaining_seed_budget(budget, transfers);
                Ok::<_, String>(
                    candidates
                        .into_iter()
                        .find(|(id, size)| {
                            *size <= remaining
                                && !s.paused_seed_installs.contains(id)
                                && s.seed_blocks
                                    .as_ref()
                                    .is_some_and(|blocks| !blocks.contains_key(id))
                        })
                        .map(|(id, _)| id),
                )
            }) else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if !this.is_swarm_visible(cx) || this.service.model_share_live_policy_with_epoch().3
                {
                    return;
                }
                match outcome {
                    Ok(Some(id)) => this.start_swarm_seed(id, true, cx),
                    Ok(None) if rescue => this.set_local_status_notice(
                        "No eligible installed bundle is available for rescue within this budget."
                            .into(),
                        cx,
                    ),
                    Ok(None) => cx.notify(),
                    Err(e) => this.set_local_status_notice(
                        format!("Could not check sharing permissions. {e}"),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    /// Visibility-aware, generation-fenced on-demand poller active ONLY while `Local -> Swarm` is
    /// visible AND `ShareRuntimeManager` has an in-flight transfer or seed session; pauses cleanly
    /// when leaving Swarm (Invariant #5) and resumes on return.
    fn ensure_swarm_transfer_poller(&self, cx: &mut Context<Self>) {
        if !self.is_swarm_visible(cx) {
            return;
        }
        let swarm_ent = swarm_ui_entity(&self.window_id, cx);
        let Some(captured_poll_gen) = swarm_ent.update(cx, |s, _| {
            if s.poll_active {
                None
            } else {
                s.poll_active = true;
                Some(s.bump(SwarmGen::Poll))
            }
        }) else {
            return;
        };
        let svc = self.service.clone();
        let weak_sw = swarm_ent.downgrade();
        let weak_ui = local_ui_entity(&self.window_id, cx).downgrade();
        cx.spawn(async move |weak_self, cx| {
            let mut consecutive_errs = 0u8;
            let poll_revision = |cx: &mut AsyncApp| {
                let visible = weak_self
                    .read_with(cx, |this, cx| this.is_swarm_visible(cx))
                    .unwrap_or(false);
                weak_sw
                    .update(cx, |s, _| {
                        if !s.poll_active || !s.is_gen(SwarmGen::Poll, captured_poll_gen) {
                            return None;
                        }
                        if !visible {
                            s.poll_active = false;
                            s.was_visible = false;
                        }
                        visible.then_some(s.runtime_rev)
                    })
                    .ok()
                    .flatten()
            };
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let Some(rev) = poll_revision(cx) else { break };
                let svc_bg = svc.clone();
                let snap = cx
                    .background_executor()
                    .spawn(async move { svc_bg.model_share_snapshot() })
                    .await;
                let Some(current) = poll_revision(cx) else { break };
                if current != rev {
                    continue;
                }
                let mut notice = None;
                let keep_polling = weak_sw
                    .update(cx, |s, cx| {
                        match snap {
                            Ok(snap_ok) => {
                                consecutive_errs = 0;
                                notice = s.last_completed_download(&snap_ok).map(|repo| format!(
                                    "Verified Swarm download for {repo} committed — click Adopt & Use in Chat below."
                                ));
                                s.poll_active = has_live_transfers(&snap_ok.live_transfers);
                                s.apply_runtime(snap_ok);
                                cx.notify();
                            }
                            Err(err) => {
                                consecutive_errs = consecutive_errs.saturating_add(1);
                                if consecutive_errs >= 3 {
                                    notice = Some(format!("Could not refresh Swarm transfers: {err}"));
                                    s.poll_active = false;
                                }
                            }
                        }
                        s.poll_active
                    })
                    .unwrap_or(false);
                let unlocked = weak_self
                    .update(cx, |this, cx| {
                        let ok = !this.service.model_share_live_policy_with_epoch().3;
                        if ok {
                            cx.notify();
                        }
                        ok
                    })
                    .unwrap_or(false);
                if unlocked && let Some(msg) = notice {
                    set_weak_ui_notice(&weak_ui, msg, cx);
                }
                if !unlocked || !keep_polling {
                    let _ = weak_sw.update(cx, |s, _| {
                        if s.is_gen(SwarmGen::Poll, captured_poll_gen) {
                            s.poll_active = false;
                        }
                    });
                    break;
                }
            }
        })
        .detach();
    }

    fn swarm_live_policy(
        &mut self,
        allow_tor: bool,
        cx: &mut Context<Self>,
    ) -> Option<(SecurityProfile, bool)> {
        self.ensure_local_session_policy_observer(cx);
        let (epoch, profile, offline, locked) = self.service.model_share_live_policy_with_epoch();
        if locked || self.session.read(cx).locked {
            self.set_local_status_notice("Unlock Cloak to use Swarm.".into(), cx);
            return None;
        }
        let session = self.session.read(cx);
        if !self.is_swarm_visible(cx)
            || epoch != session.policy_epoch
            || profile != session.security_profile
            || offline != session.offline_session_enforced
        {
            return None;
        }
        if offline
            || profile == SecurityProfile::LocalOnly
            || (!allow_tor && profile == SecurityProfile::AnonCloud)
        {
            self.set_local_status_notice(blocked_download_reason(profile, offline), cx);
            return None;
        }
        Some((profile, offline))
    }

    fn trigger_openface_snapshot_sync(&mut self, cx: &mut Context<Self>) {
        let Some((profile, offline)) = self.swarm_live_policy(true, cx) else {
            return;
        };
        let (mirror_url, via_tor) = self.current_mirror_and_tor(cx);
        let svc = self.service.clone();
        self.spawn_swarm_tokio(
            SwarmGen::SnapshotSync,
            async move {
                svc.model_share_service()
                    .sync_offline_snapshot_with_tor(
                        mirror_url.as_deref(),
                        false,
                        false,
                        via_tor,
                        profile,
                        offline,
                    )
                    .await
            },
            |_, res| {
                let msg = match res {
                    Ok(sync) => format!(
                        "Synced OpenFace snapshot ({} verified entries).",
                        format_thousands(sync.verified_entries as u64)
                    ),
                    Err(err) => format!("OpenFace snapshot sync failed: {err}"),
                };
                (Some(msg), true)
            },
            cx,
        );
    }

    fn trigger_pirateface_home_fetch(&mut self, cx: &mut Context<Self>) {
        let (_, via_tor) = self.current_mirror_and_tor(cx);
        let Some((profile, offline)) = self.swarm_live_policy(via_tor, cx) else {
            return;
        };
        let svc = self.service.clone();
        self.spawn_swarm_tokio(
            SwarmGen::PirateFace,
            async move {
                svc.model_share_service()
                    .fetch_pirateface_home_with_tor(None, via_tor, profile, offline)
                    .await
            },
            |s, res| {
                let count = res.map(|home| s.pirateface_home.insert(home).spotlights.len());
                catalog_notice("PirateFace Spotlight", count)
            },
            cx,
        );
    }

    fn trigger_nostrface_catalog_fetch(&mut self, cx: &mut Context<Self>) {
        let Some((profile, offline)) = self.swarm_live_policy(true, cx) else {
            return;
        };
        let (_, via_tor) = self.current_mirror_and_tor(cx);
        let svc = self.service.clone();
        self.spawn_swarm_tokio(
            SwarmGen::NostrFace,
            async move {
                svc.model_share_service()
                    .fetch_nostrface_catalog_with_tor(None, via_tor, profile, offline)
                    .await
            },
            |s, res| {
                let count = res.map(|nf| s.nostrface_catalog.insert(nf).entries.len());
                catalog_notice("NostrFace", count)
            },
            cx,
        );
    }

    fn trigger_nostrface_relay_fetch(&mut self, cx: &mut Context<Self>) {
        let Some((profile, offline)) = self.swarm_live_policy(true, cx) else {
            return;
        };
        let (_, via_tor) = self.current_mirror_and_tor(cx);
        let svc = self.service.clone();
        self.spawn_swarm_tokio(
            SwarmGen::NostrRelay,
            async move {
                svc.model_share_service()
                    .fetch_nostrface_from_relays_with_tor(None, 300, via_tor, profile, offline)
                    .await
            },
            |s, res| {
                let count = res.map(|nf| s.nostrface_catalog.insert(nf).entries.len());
                catalog_notice("Nostr relays", count)
            },
            cx,
        );
    }

    fn verify_swarm_pointer(&self, cx: &mut Context<Self>) {
        if !self.is_swarm_visible(cx) {
            return;
        }
        let ui = local_ui_entity(&self.window_id, cx);
        let raw = read_input_trimmed(&ui.read(cx).swarm_pointer_input, cx);
        let svc = self.service.clone();
        self.spawn_swarm_bg(
            SwarmGen::PointerVerify,
            |s| s.verified_pointer = None,
            move || svc.model_share_service().verify_serverless_pointer(&raw),
            |s, result| {
                let msg = match result {
                    Ok(pointer) => {
                        s.verified_pointer = Some(pointer);
                        "Signature verified offline.".into()
                    }
                    Err(e) => format!("Could not verify the signed record. {e}"),
                };
                (Some(msg), false)
            },
            cx,
        );
    }

    fn find_swarm_sha256(&self, cx: &mut Context<Self>) {
        if !self.is_swarm_visible(cx) {
            return;
        }
        let ui = local_ui_entity(&self.window_id, cx);
        let hash = read_input_trimmed(&ui.read(cx).swarm_offline_sha256_input, cx);
        let svc = self.service.clone();
        self.spawn_swarm_bg(
            SwarmGen::Sha256Find,
            |s| s.sha256_lookup = None,
            move || {
                svc.model_share_service()
                    .find_sha256_provenance_offline(&hash)
            },
            |s, result| {
                let msg = match result {
                    Ok(hits) => {
                        s.sha256_lookup = Some(hits);
                        "Local SHA-256 search finished.".into()
                    }
                    Err(e) => format!("Could not look up this SHA-256. {e}"),
                };
                (Some(msg), false)
            },
            cx,
        );
    }

    fn trigger_pirateface_lookup(&mut self, cx: &mut Context<Self>) {
        let Some((profile, offline)) = self.swarm_live_policy(false, cx) else {
            return;
        };
        let ui = local_ui_entity(&self.window_id, cx);
        let repo = read_input_trimmed(&ui.read(cx).swarm_pirateface_repo_input, cx);
        let quant = ui
            .read(cx)
            .swarm_quant_filter
            .strip_prefix('*')
            .and_then(|s| s.strip_suffix("*.gguf"))
            .map(str::to_owned);
        let svc = self.service.clone();
        self.spawn_swarm_tokio(
            SwarmGen::PirateFaceLookup,
            async move {
                svc.model_share_service()
                    .lookup_pirateface_repo(None, &repo, quant.as_deref(), profile, offline)
                    .await
            },
            |s, res| {
                let msg = match res {
                    Ok(listing) => {
                        let repo = middle_truncate(&listing.repo_id, 34);
                        s.pirateface_lookup = Some(listing);
                        format!("Found {repo} on PirateFace.")
                    }
                    Err(e) => format!("PirateFace lookup failed. {e}"),
                };
                (Some(msg), false)
            },
            cx,
        );
    }

    fn set_pending_p2p_target(
        &mut self,
        target: Option<PendingSwarmTarget>,
        cx: &mut Context<Self>,
    ) {
        let repo = target.as_ref().map(|t| t.repo_id().to_owned());
        swarm_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            s.pending_p2p_target = target;
            cx.notify();
        });
        self.update_local_ui(cx, |s| s.swarm_pending_p2p_repo = repo);
    }

    pub(super) fn handle_swarm_download_click(
        &mut self,
        target: PendingSwarmTarget,
        witness_ok: bool,
        cx: &mut Context<Self>,
    ) {
        if self.swarm_live_policy(false, cx).is_none() {
            return;
        }
        let transport = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .swarm_transport;
        if transport == SwarmTransportMode::ConfinedP2p {
            if !witness_ok {
                return self.set_local_status_notice(
                    "Refused Confined P2P: OpenFace Ed25519 witness attestation missing.".into(),
                    cx,
                );
            }
            if !swarm_ui_entity(&self.window_id, cx)
                .read(cx)
                .p2p_available()
            {
                return self.set_local_status_notice(
                    "Confined P2P requires an active worker sandbox.".into(),
                    cx,
                );
            }
            self.set_pending_p2p_target(Some(target), cx);
        } else {
            self.start_swarm_download_target(target, DownloadTransportMode::HttpsOnly, false, cx);
        }
    }

    fn spawn_swarm_transfer_start<E, Fut, OkMsg, ErrMsg>(
        &self,
        seed_consent: Option<u64>,
        matches_start: impl Fn(&LiveTransferStatus) -> bool + Send + Sync + 'static,
        fut: Fut,
        ok_msg: OkMsg,
        err_msg: ErrMsg,
        cx: &mut Context<Self>,
    ) where
        E: std::fmt::Display + Send + 'static,
        Fut: std::future::Future<Output = Result<LiveTransferStatus, E>> + Send + 'static,
        OkMsg: FnOnce(&LiveTransferStatus) -> String + 'static,
        ErrMsg: FnOnce(String) -> String + 'static,
    {
        let (cancel, cancelled) = smol::channel::bounded(1);
        let task = self.begin_swarm_task(
            SwarmGen::Start,
            |s| {
                if seed_consent.is_none() {
                    s.pending_p2p_target = None;
                }
                s.transfer_start.arm(move || {
                    let _ = cancel.try_send(());
                });
            },
            cx,
        );
        let svc = self.service.clone();
        let epoch = self.session.read(cx).policy_epoch;
        let job = self.service.runtime_bridge().spawn(async move {
            svc.model_share_sync_live_policy().await?;
            let (current, profile, offline, locked) = svc.model_share_live_policy_with_epoch();
            if epoch != current
                || locked
                || !direct_downloads_allowed(profile, offline)
                || cancelled.try_recv().is_ok()
            {
                return Err("Workspace settings changed before the transfer started.".into());
            }
            // Stop through the manager so a pending launch releases its worker and journal reservation.
            let stop = async {
                let _ = cancelled.recv().await;
                if let Ok(snap) = svc.model_share_snapshot()
                    && let Some(tr) = snap
                        .live_transfers
                        .iter()
                        .find(|tr| is_active_transfer_phase(&tr.phase) && matches_start(tr))
                {
                    stop_owned_transfer(&svc, tr.id.clone());
                }
                Err("Transfer cancelled.".to_owned())
            };
            smol::future::or(stop, async { fut.await.map_err(|err| err.to_string()) }).await
        });
        let svc = self.service.clone();
        let weak_ui = local_ui_entity(&self.window_id, cx).downgrade();
        cx.spawn(async move |weak_self, cx| {
            let res = job
                .await
                .unwrap_or_else(|_| Err("Transfer start interrupted.".into()));
            let (current, profile, offline, locked) = svc.model_share_live_policy_with_epoch();
            let consent = seed_consent.is_none()
                || weak_ui
                    .read_with(cx, |u, _| u.swarm_seeding_enabled)
                    .unwrap_or(false);
            let current_start = task.update(cx, |s| {
                s.transfer_start.disarm();
                let authorized = consent
                    && seed_consent
                        .is_none_or(|generation| s.is_gen(SwarmGen::StopSeeds, generation));
                if let Some(id) = s.starting_seed.take() {
                    if authorized && res.is_ok() {
                        s.paused_seed_installs.remove(&id);
                    } else if s.rescue_install.as_ref() == Some(&id) {
                        s.rescue_install = None;
                    }
                }
                authorized
            });
            if current_start != Some(true)
                || epoch != current
                || locked
                || !direct_downloads_allowed(profile, offline)
            {
                if let Ok(st) = res {
                    stop_owned_transfer(&svc, st.id);
                }
                return;
            }
            let (msg, started) = match res {
                Ok(st) => {
                    let msg = ok_msg(&st);
                    let _ = task.update(cx, |s| {
                        let id = st.id.clone();
                        s.transfer_aborts.insert(
                            id.clone(),
                            StudioTaskAbort::new(move || stop_owned_transfer(&svc, id)),
                        );
                        if !s.live_transfers.iter().any(|t| t.id == st.id) {
                            s.live_transfers.push(st);
                        }
                        s.runtime_rev = s.runtime_rev.saturating_add(1);
                    });
                    (msg, true)
                }
                Err(err) => (err_msg(err), false),
            };
            set_weak_ui_notice(&weak_ui, msg, cx);
            let _ = weak_self.update(cx, |this, cx| {
                this.refresh_swarm_runtime_async(cx);
                if started {
                    this.ensure_swarm_transfer_poller(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_swarm_download_target(
        &mut self,
        target: PendingSwarmTarget,
        transport_mode: DownloadTransportMode,
        explicit_p2p_consent: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((profile, offline)) = self.swarm_live_policy(false, cx) else {
            return self.set_pending_p2p_target(None, cx);
        };
        let mut include_patterns = self.current_include_patterns(cx);
        if include_patterns.is_empty() {
            let filter = local_ui_entity(&self.window_id, cx)
                .read(cx)
                .swarm_quant_filter
                .trim()
                .to_owned();
            if !filter.is_empty() {
                include_patterns.push(filter);
            }
        }
        let (_, via_tor) = self.current_mirror_and_tor(cx);
        let allow_dht = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .swarm_allow_dht;
        let repo_label = middle_truncate(target.repo_id(), 28);
        let p2p = transport_mode == DownloadTransportMode::P2pConfined;
        let mode = pick(p2p, "confined P2P", "8x parallel HTTPS");
        self.update_local_ui(cx, |s| {
            s.swarm_pending_p2p_repo = None;
            s.status_notice = Some(format!("Starting {mode} transfer for {repo_label}…"));
        });
        let svc = self.service.clone();
        let repo = target.repo_id().to_owned();
        let patterns = match &target {
            PendingSwarmTarget::PirateFaceRepo(input) if !input.include_patterns.is_empty() => {
                input.include_patterns.clone()
            }
            _ => include_patterns.clone(),
        };
        self.spawn_swarm_transfer_start(
            None,
            move |tr| tr.kind != "seed" && tr.repo_id == repo && tr.include_patterns == patterns,
            async move {
                let share = svc.model_share_service();
                match target {
                    PendingSwarmTarget::OpenFaceSelection(selection) => {
                        let input = SwarmOpenFaceStartInput {
                            selection: *selection,
                            include_patterns,
                            transport_mode,
                            allow_dht: p2p && allow_dht,
                            via_tor,
                            explicit_p2p_consent,
                        };
                        share.start_openface_download(input, profile, offline).await
                    }
                    PendingSwarmTarget::PirateFaceRepo(mut input) => {
                        if input.include_patterns.is_empty() {
                            input.include_patterns = include_patterns;
                        }
                        input.transport_mode = transport_mode;
                        input.allow_dht = p2p && allow_dht;
                        input.via_tor = via_tor;
                        input.explicit_p2p_consent = explicit_p2p_consent;
                        share
                            .start_pirateface_download(*input, profile, offline)
                            .await
                    }
                    PendingSwarmTarget::NostrFaceEvent {
                        preverified_event,
                        repo_id,
                        expected_revision,
                        expected_infohash_v2,
                    } => {
                        let input = SwarmNostrFaceStartInput {
                            preverified_event: preverified_event.map(|event| *event),
                            repo_id,
                            include_patterns,
                            expected_revision,
                            expected_infohash_v2,
                            transport_mode,
                            allow_dht: p2p && allow_dht,
                            via_tor,
                            explicit_p2p_consent,
                            ..Default::default()
                        };
                        share
                            .start_nostrface_download(input, profile, offline)
                            .await
                    }
                }
            },
            |st| {
                format!(
                    "Started {} transfer for {} (job {}, {}).",
                    st.kind,
                    middle_truncate(&st.repo_id, 28),
                    middle_truncate(&st.id, 16),
                    format_bytes(st.total_bytes)
                )
            },
            move |err| format!("Could not start Swarm transfer for {repo_label}: {err}"),
            cx,
        );
    }

    fn stop_swarm_transfers_async(
        &mut self,
        target_id: Option<String>,
        pause: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let svc = self.service.clone();
        let seed_generation = swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            if let Some(target) = &target_id {
                let install = s
                    .live_transfers
                    .iter()
                    .find(|tr| tr.id == *target && tr.kind == "seed")
                    .and_then(|tr| s.seed_install_id(tr))
                    .map(str::to_owned);
                if let Some(id) = install {
                    s.bump(SwarmGen::SeedPermissions);
                    s.paused_seed_installs.remove(&id);
                    if s.rescue_install.as_ref() == Some(&id) {
                        s.rescue_install = None;
                    }
                }
            } else {
                s.paused_seed_installs.clear();
                s.rescue_install = None;
                s.transfer_start.abort_now();
                s.starting_seed = None;
                s.bump(SwarmGen::Start);
                s.bump(SwarmGen::SeedPermissions);
            }
            s.gens[SwarmGen::StopSeeds as usize]
        });
        self.spawn_swarm_tokio(
            SwarmGen::Stop,
            async move {
                svc.model_share_service()
                    .stop_transfers(target_id.as_deref())
                    .await
            },
            move |s, res| {
                let msg = match (res, pause) {
                    (Ok(1), Some((install, repo)))
                        if s.is_gen(SwarmGen::StopSeeds, seed_generation) =>
                    {
                        s.paused_seed_installs.insert(install);
                        format!("Paused seeding for {}.", middle_truncate(&repo, 28))
                    }
                    (Ok(n), _) => format!(
                        "Stopped {}.",
                        human_plural(n, "Swarm transfer", "Swarm transfers")
                    ),
                    (Err(err), _) => format!("Could not confirm the transfer stopped. {err}"),
                };
                (Some(msg), true)
            },
            cx,
        );
    }

    fn stop_active_swarm_seeds_async(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            s.paused_seed_installs.clear();
            s.rescue_install = None;
            s.bump(SwarmGen::SeedPermissions);
            if s.starting_seed.take().is_some() {
                s.transfer_start.abort_now();
                s.bump(SwarmGen::Start);
            }
        });
        self.spawn_swarm_tokio(
            SwarmGen::StopSeeds,
            async move { svc.model_share_service().stop_active_seeds().await },
            |_, res| {
                let notice = match res {
                    Ok(n) if n > 0 => Some(format!(
                        "Stopped {} after disabling seeding.",
                        human_plural(n, "active seed", "active seeds")
                    )),
                    Err(err) => Some(format!("Seed stop warning: {err}")),
                    Ok(_) => None,
                };
                (notice, true)
            },
            cx,
        );
    }

    fn start_swarm_seed_async(&mut self, install_id: String, cx: &mut Context<Self>) {
        self.start_swarm_seed(install_id, false, cx);
    }

    fn start_swarm_seed(&mut self, install_id: String, rescue: bool, cx: &mut Context<Self>) {
        let Some((profile, offline)) = self.swarm_live_policy(false, cx) else {
            return;
        };
        let (seeding_on, upload_kib, budget, allow_dht) = {
            let u = local_ui_entity(&self.window_id, cx).read(cx);
            (
                u.swarm_seeding_enabled && (!rescue || u.swarm_endangered_rescue),
                u.swarm_upload_kib_s,
                u.swarm_storage_budget_gib << 30,
                u.swarm_allow_dht,
            )
        };
        if !seeding_on {
            return self.set_local_status_notice(
                "Enable 'Allow seeding' first (seeding stays off by default).".into(),
                cx,
            );
        }
        let sw = swarm_ui_entity(&self.window_id, cx);
        let state = sw.read(cx);
        if !state.p2p_available()
            || state.stopping
            || state.stopping_seeds
            || state.transfer_start.is_armed()
        {
            return;
        }
        let svc = self.service.clone();
        let id_c = install_id.clone();
        let pending_id = install_id.clone();
        let cap_bps = u64::from(upload_kib) * 1024;
        let consent = sw.update(cx, |s, _| {
            if rescue {
                s.rescue_install = Some(install_id.clone());
            } else if s.rescue_install.as_ref() == Some(&install_id) {
                s.rescue_install = None;
            }
            s.starting_seed = Some(install_id.clone());
            s.gens[SwarmGen::StopSeeds as usize]
        });
        self.spawn_swarm_transfer_start(
            Some(consent),
            move |tr| tr.kind == "seed" && tr.install_id.as_ref() == Some(&pending_id),
            async move {
                let share = svc.model_share_service();
                let snap = share.snapshot()?;
                if snap.coordinator.installs.get(&id_c).is_some_and(|inst| {
                    inst.total_bytes > remaining_seed_budget(budget, &snap.live_transfers)
                }) {
                    return Err(
                        "Increase the storage budget or pause another seed first.".to_owned()
                    );
                }
                share
                    .start_seed_for_install(
                        SwarmSeedStartInput {
                            install_id: id_c,
                            upload_cap_bps: Some(cap_bps),
                            allow_dht,
                            explicit_seed_consent: true,
                        },
                        profile,
                        offline,
                    )
                    .await
            },
            move |st| {
                format!(
                    "Started confined read-only seeding for {} (cap {upload_kib} KiB/s).",
                    middle_truncate(&st.repo_id, 28)
                )
            },
            move |err| format!("Seeding refused for {install_id}: {err}"),
            cx,
        );
    }

    /// Import off-thread. Only the initiating conversation may opt into the adopted model.
    pub(crate) fn adopt_swarm_install_async(&mut self, install_id: String, cx: &mut Context<Self>) {
        let thread_id = self.service.workspace_agent_snapshot().active_thread_id;
        let task = self.begin_swarm_task(
            SwarmGen::Adopt,
            |state| state.running_adopt_id = Some(install_id.clone()),
            cx,
        );
        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { svc.studio_adopt_swarm_model(&install_id) })
                .await;
            if task
                .update(cx, |s| {
                    s.running_adopt_id = None;
                    if let Ok(adopted) = &result {
                        s.last_adopted = Some(adopted.clone());
                    }
                })
                .is_none()
            {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                if this.service.model_share_live_policy_with_epoch().3 {
                    return;
                }
                let adopted = match result {
                    Ok(model) => model,
                    Err(err) => {
                        return this.set_local_status_notice(
                            format!("Could not adopt Swarm bundle: {err}"),
                            cx,
                        );
                    }
                };
                let active = this.service.workspace_agent_snapshot().active_thread_id == thread_id;
                let selection =
                    active.then(|| this.service.model_share_use_adopted_in_chat(&adopted));
                let thread = selection
                    .as_ref()
                    .and_then(|snap| snap.active_thread.as_deref());
                let selected =
                    thread.is_some_and(|t| t.selected_model_id.as_ref() == Some(&adopted.model_id));
                let detail = thread
                    .and_then(|t| t.route_change_prompt.as_deref())
                    .unwrap_or_else(|| {
                        pick(
                            selected,
                            "Selected for Local Chat.",
                            "Your current chat was left unchanged.",
                        )
                    });
                this.update_local_ui(cx, |ui| {
                    ui.status_notice = Some(format!(
                        "Adopted {} ({} · {}) for Local Models. {detail}",
                        adopted.display_name, adopted.filename, adopted.model_id
                    ));
                    if selected {
                        ui.selected_model_id = Some(adopted.model_id);
                    }
                });
            });
        })
        .detach();
    }

    fn spawn_swarm_report<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
        &self,
        slot: SwarmGen,
        fields: fn(&mut SwarmUiState) -> (&mut bool, &mut Option<T>),
        failure: impl std::fmt::Display + 'static,
        work: impl FnOnce() -> Result<T, E> + Send + 'static,
        summarize: impl FnOnce(&T) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_swarm_bg(
            slot,
            |s| *fields(s).0 = true,
            work,
            move |s, result| {
                let (_, destination) = fields(s);
                let notice = match result {
                    Ok(report) => summarize(destination.insert(report)),
                    Err(error) => format!("{failure}: {error}"),
                };
                (Some(notice), false)
            },
            cx,
        );
    }

    fn trigger_swarm_dedupe(&mut self, apply_cow: bool, cx: &mut Context<Self>) {
        if apply_cow
            && !local_ui_entity(&self.window_id, cx)
                .read(cx)
                .swarm_cow_cross_seed
        {
            return self.set_local_status_notice(
                "Enable OS CoW before applying Copy-on-Write cache deduplication.".into(),
                cx,
            );
        }
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::Dedupe,
            |s| (&mut s.running_dedupe, &mut s.last_dedupe_report),
            "Weight cache dedupe failed",
            move || {
                svc.model_share_service()
                    .dedupe_local_weights(&[], apply_cow)
            },
            move |report| {
                if apply_cow {
                    format!(
                        "CoW dedupe finished: {} file(s) deduplicated, {} reclaimed.",
                        report.files_deduped,
                        format_bytes(report.reclaimed_bytes)
                    )
                } else {
                    format!(
                        "Dedupe dry-run scanned {} file(s): {} duplicate(s), {} reclaimable.",
                        format_thousands(report.files_scanned as u64),
                        format_thousands(report.duplicate_files as u64),
                        format_bytes(report.reclaimable_bytes)
                    )
                }
            },
            cx,
        );
    }

    fn trigger_swarm_cross_seed_scan(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::CrossSeed,
            |s| (&mut s.running_cross_seed, &mut s.last_cross_seed_report),
            "Cross-seed scan unavailable",
            move || {
                let share = svc.model_share_service();
                let dirs: Vec<PathBuf> = share
                    .discover_model_cache_dirs()
                    .into_iter()
                    .map(|r| PathBuf::from(r.path))
                    .collect();
                if dirs.is_empty() {
                    return Err(
                        "No external model cache directories found (HF, LM Studio, Ollama, llama.cpp)."
                            .to_owned(),
                    );
                }
                share.scan_cross_seed_dirs(&dirs).map_err(|e| e.to_string())
            },
            move |report| {
                format!(
                    "Cross-seed scan visited {} file(s): {} repo match(es) ({} full).",
                    format_thousands(report.stats.files_visited as u64),
                    format_thousands(report.stats.matched_repos as u64),
                    format_thousands(report.stats.full_repos as u64),
                )
            },
            cx,
        );
    }

    fn trigger_swarm_cross_seed_ingest(
        &mut self,
        repo_id: String,
        infohash_v2: String,
        matched_files: Vec<CrossSeedMatchedFile>,
        cx: &mut Context<Self>,
    ) {
        if !local_ui_entity(&self.window_id, cx)
            .read(cx)
            .swarm_cow_cross_seed
        {
            return self.set_local_status_notice(
                "Enable OS CoW before ingesting local weights into Cloak's isolated Swarm store."
                    .into(),
                cx,
            );
        }
        let svc = self.service.clone();
        self.spawn_swarm_bg(
            SwarmGen::CrossSeed,
            |s| s.running_cross_seed = true,
            move || {
                svc.model_share_service()
                    .ingest_cross_seed_repo(&infohash_v2, &matched_files)
            },
            move |_, res| match res {
                Ok(ing) => (
                    Some(format!(
                        "CoW-ingested {} ({}, {} clone(s), {} copy(ies)) as verified bundle {}.",
                        ing.repo_id,
                        format_bytes(ing.total_bytes),
                        ing.cow_clones,
                        ing.atomic_copies,
                        ing.install_id
                    )),
                    true,
                ),
                Err(err) => (
                    Some(format!("CoW ingest refused for {repo_id}: {err}")),
                    false,
                ),
            },
            cx,
        );
    }

    fn trigger_swarm_hf_export(&mut self, install_id: String, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::Export,
            |s| (&mut s.running_export, &mut s.last_hf_export),
            format!("HF cache export failed for {install_id}"),
            move || {
                svc.model_share_service()
                    .export_install_to_hf_cache(&install_id, None, true)
            },
            move |report| {
                format!(
                    "Exported {} to Hugging Face cache ({}, {} CoW clones).",
                    report.repo_id,
                    format_bytes(report.total_bytes),
                    report.cow_clones
                )
            },
            cx,
        );
    }

    fn trigger_swarm_ollama_export(&mut self, install_id: String, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::Export,
            |s| (&mut s.running_export, &mut s.last_ollama_export),
            format!("Ollama export failed for {install_id}"),
            move || {
                svc.model_share_service()
                    .export_install_to_ollama(&install_id, None, false)
            },
            move |report| {
                format!(
                    "Prepared Ollama Modelfile for {} ({}).",
                    report.model_name, report.modelfile_path
                )
            },
            cx,
        );
    }
}

fn stop_owned_transfer(svc: &DesktopService, id: String) {
    let service = svc.clone();
    drop(svc.runtime_bridge().spawn(async move {
        let _ = service
            .model_share_service()
            .stop_transfers(Some(&id))
            .await;
    }));
}

fn set_weak_ui_notice(weak_ui: &WeakEntity<LocalUiState>, msg: String, cx: &mut AsyncApp) {
    let _ = weak_ui.update(cx, |u, cx| {
        u.status_notice = Some(msg);
        cx.notify();
    });
}

struct SwarmTask {
    state: WeakEntity<SwarmUiState>,
    slot: SwarmGen,
    generation: u64,
}

impl SwarmTask {
    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        apply: impl FnOnce(&mut SwarmUiState) -> T,
    ) -> Option<T> {
        self.state
            .update(cx, |s, cx| {
                if !s.is_gen(self.slot, self.generation) {
                    return None;
                }
                let result = apply(s);
                cx.notify();
                Some(result)
            })
            .ok()
            .flatten()
    }

    fn finish(
        self,
        weak_ui: &WeakEntity<LocalUiState>,
        weak_self: &WeakEntity<WorkspaceWindow>,
        done: impl FnOnce(&mut SwarmUiState) -> (Option<String>, bool),
        cx: &mut AsyncApp,
    ) {
        let unlocked = weak_self
            .read_with(cx, |this, cx| {
                !this.session.read(cx).locked
                    && !this.service.model_share_live_policy_with_epoch().3
            })
            .unwrap_or(false);
        let result = self.update(cx, |s| {
            match self.slot {
                SwarmGen::Stop => s.stopping = false,
                SwarmGen::StopSeeds => s.stopping_seeds = false,
                SwarmGen::SnapshotSync => s.snapshot_sync.disarm(),
                SwarmGen::PirateFace => s.pirateface_fetch.disarm(),
                SwarmGen::NostrFace => s.nostrface_fetch.disarm(),
                SwarmGen::LiveBrowse => s.live_browse_fetch.disarm(),
                SwarmGen::Endangered => s.endangered_fetch.disarm(),
                SwarmGen::ShaFind => s.sha_find_fetch.disarm(),
                SwarmGen::NostrRelay => s.nostr_relay_fetch.disarm(),
                SwarmGen::PirateFaceLookup => s.pirateface_lookup_abort.disarm(),
                SwarmGen::Dedupe => s.running_dedupe = false,
                SwarmGen::CrossSeed => s.running_cross_seed = false,
                SwarmGen::Export => s.running_export = false,
                SwarmGen::PackDir => s.running_pack_dir = false,
                SwarmGen::Inspect => s.running_inspect = false,
                SwarmGen::ServerlessVerify => s.running_serverless_verify = false,
                SwarmGen::SeedingPolicy => s.saving_seeding_policy = false,
                _ => {}
            }
            unlocked.then(|| done(s))
        });
        if let Some((notice, refresh)) = result.flatten() {
            if let Some(msg) = notice {
                set_weak_ui_notice(weak_ui, msg, cx);
            }
            let _ = weak_self.update(cx, |this, cx| {
                if refresh {
                    this.refresh_swarm_runtime_async(cx);
                }
                cx.notify();
            });
        }
    }
}

fn abort_download(s: &mut LocalUiState) -> u64 {
    if let Some(mut download) = s.active_download.take() {
        download.cancel_and_abort();
    }
    s.download_gen = s.download_gen.saturating_add(1);
    s.download_gen
}

fn record_observed_model_status(
    statuses: &mut BTreeMap<String, InstalledModelStatus>,
    status: InstalledModelStatus,
) {
    let target_id = status.spec.id.clone();
    let installed = status.installed;
    let downloaded_bytes = status.installed_bytes.saturating_add(status.partial_bytes);
    for existing in statuses.values_mut() {
        if let Some(unfiltered) = existing.unfiltered.as_mut()
            && unfiltered.spec.id == target_id
        {
            unfiltered.installed = installed;
            unfiltered.downloaded_bytes = downloaded_bytes;
        }
    }
    statuses.insert(target_id, status);
}

fn notify_models(weak: &WeakEntity<WorkspaceWindow>, refresh: bool, cx: &mut AsyncApp) {
    let _ = weak.update(cx, |this, cx| {
        if refresh {
            this.refresh_local_models_cache_async(cx);
        }
        cx.notify();
    });
}

async fn finish_aborted_download_inspect(
    targets: (WeakEntity<LocalUiState>, WeakEntity<WorkspaceWindow>),
    disk: (PathBuf, CatalogModelSpec),
    expected_gen: u64,
    display_name: &str,
    unexpected: bool,
    cx: &mut AsyncApp,
) {
    let ((weak_ent, weak_self), (models_dir, spec)) = (targets, disk);
    let status = cx
        .background_executor()
        .spawn(async move { inspect_model_on_disk(&models_dir, spec) })
        .await;
    let refresh = unexpected && status.installed;
    let notice = stopped_download_notice(display_name, &status, unexpected);
    let matched = weak_ent
        .update(cx, |s, cx| {
            if s.download_gen != expected_gen {
                return false;
            }
            record_observed_model_status(&mut s.observed_model_statuses, status);
            s.status_notice = Some(notice);
            cx.notify();
            true
        })
        .unwrap_or(false);
    if matched {
        notify_models(&weak_self, refresh, cx);
    }
}

pub(super) fn active_button_style(active: bool) -> Btn {
    if active { Btn::Primary } else { Btn::Ghost }
}

fn percent_u64(done: u64, total: u64) -> u64 {
    if total > 0 {
        (((done as u128) * 100) / (total as u128)).min(100) as u64
    } else {
        0
    }
}

pub(super) fn download_progress(done: u64, total: u64) -> (u64, String) {
    (
        percent_u64(done, total),
        format!("{} / {}", format_bytes(done), format_bytes(total)),
    )
}

fn render_models_return_bar(
    ret_label: &'static str,
    ret_url: &'static str,
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    wrap_bar()
        .justify_between()
        .px_3()
        .py_1p5()
        .rounded(px(8.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w_0().child(quiet_value(
            format!("Opened from {ret_label} · Return route: {ret_url}"),
            cx,
        )))
        .child(
            act_btn(
                "local-models-return-btn",
                format!("← Return to {ret_label}"),
                Btn::Primary,
                cx.listener(move |this, _, window, cx| {
                    local_ui_entity(&this.window_id, cx).update(cx, |st, cx| {
                        st.return_deep_link = None;
                        cx.notify();
                    });
                    let _ = this.apply_deep_link(ret_url, window, cx);
                }),
            )
            .flex_shrink_0(),
        )
}

pub(super) fn model_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    section_card(id, title, Some(subtitle.into()), cx)
}

fn render_recommended_model_card(
    rec: &LocalModelEntry,
    host_ram_gib: u32,
    active_dl: Option<&ActiveDownloadView>,
    online_ok: bool,
    blocked_label: Option<&str>,
    session: &crate::state::AppSession,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let rec_active =
        active_dl.filter(|a| a.matches_model(&rec.id, rec.pinned_catalog_id.as_deref()));
    let fits = host_ram_gib >= rec.min_ram_gib;
    model_card(
        "local-models-recommended-card",
        format!("Hardware-Matched Pick · {}", rec.display_name),
        rec.summary.clone(),
        cx,
    )
    .child(
        wrap_bar()
            .justify_between()
            .child(quiet_value(
                format!(
                    "{} · {} · {}",
                    model_requirements(rec),
                    pick(fits, "Fits this machine", "Needs more RAM"),
                    rec.license
                ),
                cx,
            ))
            .child(model_download_button(rec, rec_active, true, cx)),
    )
    .children(model_download_details(rec, rec_active, cx))
    .child(render_wrapped_url_row(
        "recommended-model-url",
        pick(
            rec.pinned_catalog_id.is_some(),
            "Hugging Face download source",
            "Hugging Face model repo (manual import)",
        ),
        &rec.download_url,
        cx,
    ))
    .when(!online_ok && !rec.installed, |card| {
        let target = blocked_label.unwrap_or(pick(
            rec.pinned_catalog_id.is_some(),
            &rec.display_name,
            "Local model downloads",
        ));
        card.child(render_inline_mode_switch_bar(
            "models-top-mode-switch-bar",
            target,
            session.security_profile,
            session.offline_session_enforced,
            cx,
        ))
    })
}

fn render_high_ram_abliterated_mlx_card(
    all_models: &[LocalModelEntry],
    host_ram_gib: u32,
    best_abliterated_id: Option<&str>,
    cx: &mut Context<WorkspaceWindow>,
) -> Option<Stateful<Div>> {
    let mut tiers = all_models
        .iter()
        .filter(|m| is_orcarouter_abliterated_mlx(&m.id))
        .peekable();
    let first = *tiers.peek()?;
    let card = model_card(
        "local-models-high-ram-abliterated-card",
        "DeepSeek V4.1 Flash 1214 Abliterated (MLX · 256 GB+ Mac)",
        "Opt-in abliterated 763B MLX (MIT · gated Hugging Face access). Serve externally via \
         Lazarus-931/mlx-vlm@wip/deepseek-v41-support (mtp.* DSpark blocks discarded; \
         peak RAM and tok/s unmeasured; refusal guardrails reduced).",
        cx,
    )
    .children(tiers.map(|m| {
        let fit = if host_ram_gib < m.min_ram_gib {
            format!("Needs {} GB RAM", m.min_ram_gib)
        } else {
            pick(
                best_abliterated_id == Some(m.id.as_str()),
                "Best fit",
                "Fits RAM",
            )
            .into()
        };
        let line = format!(
            "{} · {:.1} GB download · {fit}",
            m.display_name, m.download_gb
        );
        quiet_value(line, cx)
    }))
    .child(render_wrapped_url_row(
        "models-high-ram-mlx-url",
        "Gated Hugging Face repository",
        &first.download_url,
        cx,
    ));
    Some(card.child(act_btn(
        "models-open-uncensored-tab",
        "Show in Uncensored / Abliterated",
        Btn::Ghost,
        cx.listener(|this, _, _, cx| {
            this.update_local_ui(cx, |s| {
                s.model_category = ModelCategoryTab::UncensoredAbliterated
            })
        }),
    )))
}

fn render_swarm_p2p_confirm_card(
    target: &PendingSwarmTarget,
    downloads: SwarmDownloads,
    include_patterns: &[String],
    allow_dht: bool,
    cx: &Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let target_go = target.clone();
    let filter_note = if include_patterns.is_empty() {
        "Full archive".to_owned()
    } else {
        format!("Selective quant filter: {}", include_patterns.join(", "))
    };
    let dht_note = pick(allow_dht, "Mainline DHT: ON (opt-in)", "Mainline DHT: OFF");
    model_card(
        "swarm-p2p-confirm-card",
        format!(
            "Confirm Confined P2P Download · {} ({})",
            middle_truncate(target.repo_id(), downloads.name_limit),
            target.source_label()
        ),
        format!(
            "Confined P2P downloads run with uploads disabled inside OS confinement, \
             but still expose your IP address to public trackers and peers. Seeding \
             remains OFF unless separately enabled. ({filter_note} · {dht_note}.)"
        ),
        cx,
    )
    .child(btn_pair(
        btn(
            "swarm-p2p-confirm-go",
            "Download via Confined P2P",
            Btn::Primary,
            !downloads.p2p_allowed() || downloads.starting,
            cx.listener(move |this, _, _, cx| {
                this.start_swarm_download_target(
                    target_go.clone(),
                    DownloadTransportMode::P2pConfined,
                    true,
                    cx,
                );
            }),
        )
        .tooltip(target.repo_id().to_owned()),
        act_btn(
            "swarm-p2p-confirm-cancel",
            "Cancel",
            Btn::Ghost,
            cx.listener(|this, _, _, cx| this.set_pending_p2p_target(None, cx)),
        ),
    ))
}

fn render_swarm_reports_and_transfers(
    sw: &SwarmUiState,
    live_transfers: &[LiveTransferStatus],
    active_transfer_count: usize,
    cow_cross_seed: bool,
    name_limit: usize,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    col()
        .when_some(sw.last_adopted.as_ref(), |el, adopted| {
            let adopted_open = adopted.clone();
            el.child(
                model_card(
                    "swarm-adopted-chat-card",
                    format!(
                        "Ready for Local Chat · {}",
                        middle_truncate(&adopted.display_name, name_limit)
                    ),
                    format!(
                        "model_id: {} · file: {} · format: {} · {}",
                        middle_truncate(&adopted.model_id, name_limit),
                        middle_truncate(&adopted.filename, name_limit),
                        adopted.format.to_uppercase(),
                        format_bytes(adopted.total_bytes)
                    ),
                    cx,
                )
                .child(btn_pair(
                    act_btn(
                        "swarm-open-adopted-chat",
                        "Use in Chat",
                        Btn::Primary,
                        cx.listener(move |this, _, window, cx| {
                            if this.service.model_share_live_policy_with_epoch().3 {
                                return;
                            }
                            let _ = this.service.model_share_use_adopted_in_chat(&adopted_open);
                            this.select_sphere(CloakSphere::Chat, window, cx);
                        }),
                    ),
                    act_btn(
                        "swarm-view-in-local-models",
                        "View in Local Models",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| {
                            this.navigate_local_page(
                                crate::spheres::local::registry::LocalPage::Models,
                                cx,
                            );
                        }),
                    ),
                )),
            )
        })
        .when(!live_transfers.is_empty(), |el| {
            let mut rows: Vec<AnyElement> = Vec::new();
            if active_transfer_count > 0 {
                rows.push(action_row(
                    "Active Swarm Transfers",
                    format!(
                        "{} running inside Cloak's transfer boundary.",
                        human_plural(active_transfer_count, "transfer", "transfers")
                    ),
                    (
                        "swarm-stop-all-btn",
                        "Stop All Transfers",
                        Btn::Danger,
                        sw.stopping,
                    ),
                    cx.listener(|this, _, _, cx| this.stop_swarm_transfers_async(None, None, cx)),
                    cx,
                ));
            }
            let active = live_transfers
                .iter()
                .filter(|t| is_active_transfer_phase(&t.phase));
            let finished = live_transfers
                .iter()
                .filter(|t| !is_active_transfer_phase(&t.phase));
            rows.extend(
                active
                    .chain(finished)
                    .take(active_transfer_count.max(8))
                    .enumerate()
                    .map(|(ix, tr)| {
                        render_live_transfer_row(ix, tr, sw, name_limit, cx).into_any_element()
                    }),
            );
            el.child(grouped_rows("swarm-live-transfers-group", rows, cx))
        })
        .when_some(sw.last_dedupe_report.as_ref(), |el, d| {
            let has_dups = d.dry_run && d.duplicate_files > 0 && !sw.running_dedupe;
            el.child(
                model_card(
                    "swarm-dedupe-report-card",
                    format!(
                        "Weight Cache Dedupe · {} scanned · {} duplicate(s)",
                        format_thousands(d.files_scanned as u64),
                        format_thousands(d.duplicate_files as u64)
                    ),
                    format!(
                        "Reclaimable: {} · Reclaimed: {} · {}",
                        format_bytes(d.reclaimable_bytes),
                        format_bytes(d.reclaimed_bytes),
                        d.note
                    ),
                    cx,
                )
                .when(has_dups, |card| {
                    card.child(
                        row_wrap()
                            .gap_2()
                            .child(btn(
                                "swarm-cache-dedupe-apply",
                                format!(
                                    "Apply OS CoW Dedupe ({})",
                                    format_bytes(d.reclaimable_bytes)
                                ),
                                Btn::Primary,
                                !cow_cross_seed,
                                cx.listener(|this, _, _, cx| this.trigger_swarm_dedupe(true, cx)),
                            ))
                            .when(!cow_cross_seed, |row| {
                                row.child(quiet_value(
                                    "Enable OS CoW above to apply Copy-on-Write deduplication.",
                                    cx,
                                ))
                            }),
                    )
                }),
            )
        })
        .when_some(sw.last_cross_seed_report.as_ref(), |el, cs| {
            let ingestable = cs
                .matches
                .iter()
                .filter(|m| m.full_match && m.seeding_eligible && !m.already_installed)
                .take(4);
            el.child(
                model_card(
                    "swarm-cross-seed-report-card",
                    format!(
                        "Local Cross-Seed Scan · {} repo match(es) · {} full",
                        format_thousands(cs.stats.matched_repos as u64),
                        format_thousands(cs.stats.full_repos as u64)
                    ),
                    format!(
                        "Visited {} file(s) across {} cache dir(s); {} matched.",
                        format_thousands(cs.stats.files_visited as u64),
                        cs.scanned_dirs.len(),
                        format_bytes(cs.stats.matched_bytes)
                    ),
                    cx,
                )
                .children(ingestable.enumerate().map(|(ix, m)| {
                    let (v2, repo, files) = (
                        m.infohash_v2.clone(),
                        m.repo_id.clone(),
                        m.matched_files.clone(),
                    );
                    row_sub(
                        middle_truncate(&m.repo_id, name_limit),
                        format!(
                            "{} · {} · permissive license ready for isolated CoW ingest",
                            format_bytes(m.matched_bytes),
                            m.license.as_deref().unwrap_or("License unspecified")
                        ),
                        btn(
                            format!("swarm-cross-seed-ingest-{ix}-{}", m.infohash_v2),
                            "CoW Ingest",
                            Btn::Primary,
                            !cow_cross_seed || sw.running_cross_seed,
                            cx.listener(move |this, _, _, cx| {
                                this.trigger_swarm_cross_seed_ingest(
                                    repo.clone(),
                                    v2.clone(),
                                    files.clone(),
                                    cx,
                                );
                            }),
                        ),
                        cx,
                    )
                })),
            )
        })
        .when_some(sw.last_hf_export.as_ref(), |el, hf| {
            el.child(model_card(
                "swarm-hf-export-card",
                format!(
                    "Exported to Hugging Face Cache · {}",
                    middle_truncate(&hf.repo_id, name_limit)
                ),
                format!(
                    "{} ({}) · {} CoW clone(s), {} atomic copy(ies) · {}",
                    human_plural(hf.files_written, "file", "files"),
                    format_bytes(hf.total_bytes),
                    hf.cow_clones,
                    hf.atomic_copies,
                    middle_truncate(&hf.repo_cache_dir, name_limit)
                ),
                cx,
            ))
        })
        .when_some(sw.last_ollama_export.as_ref(), |el, ol| {
            let cmd = ol.command_hint.clone();
            el.child(
                model_card(
                    "swarm-ollama-export-card",
                    format!(
                        "Prepared Ollama Modelfile · {}",
                        middle_truncate(&ol.model_name, name_limit)
                    ),
                    format!(
                        "Isolated GGUF + owner-only Modelfile ready: {}",
                        middle_truncate(&ol.command_hint, name_limit)
                    ),
                    cx,
                )
                .child(act_btn(
                    "swarm-ollama-copy-cmd",
                    "Copy ollama create command",
                    Btn::Ghost,
                    cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                        this.set_local_status_notice(format!("Copied Ollama command: {cmd}"), cx);
                    }),
                )),
            )
        })
}

#[derive(Clone, Copy)]
pub(super) struct SwarmDownloads {
    pub(super) name_limit: usize,
    pub(super) p2p: bool,
    pub(super) online_ok: bool,
    pub(super) posture_p2p_allowed: bool,
    pub(super) starting: bool,
}

impl SwarmDownloads {
    fn p2p_allowed(self) -> bool {
        self.online_ok && self.posture_p2p_allowed
    }

    fn label(self) -> &'static str {
        pick(self.p2p, "P2P", "HTTPS 8x")
    }

    pub(super) fn button(
        self,
        id: String,
        target: PendingSwarmTarget,
        witness_ok: bool,
        has_issue: bool,
        cx: &Context<WorkspaceWindow>,
    ) -> Button {
        let disabled = !self.online_ok
            || self.starting
            || has_issue
            || (self.p2p && (!witness_ok || !self.posture_p2p_allowed));
        let repo = target.repo_id().to_owned();
        btn(
            id,
            self.label(),
            Btn::Primary,
            disabled,
            cx.listener(move |this, _, _, cx| {
                this.handle_swarm_download_click(target.clone(), witness_ok, cx)
            }),
        )
        .tooltip(repo)
    }
}

fn render_swarm_tools_section(
    ui: &LocalUiState,
    sw: &SwarmUiState,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let tool = |title: &'static str,
                id: &'static str,
                input: &Option<Entity<InputState>>,
                button: Button| {
        col()
            .px_3()
            .py_2()
            .child(section_heading_sm(title))
            .child(input_bar(id, input.as_ref(), button))
    };
    let verify = tool(
        "Signed Nostr KIND:2003 or OpenFace BEP-44 JSON",
        "swarm-pointer-input",
        &ui.swarm_pointer_input,
        act_btn(
            "swarm-pointer-verify",
            "Verify Offline",
            Btn::Ghost,
            cx.listener(|this, _, _, cx| this.verify_swarm_pointer(cx)),
        ),
    )
    .when_some(sw.verified_pointer.as_ref(), |row, pointer| {
        row.child(render_swarm_pointer(pointer, downloads, cx))
    });
    let find = tool(
        "Local file provenance",
        "swarm-offline-sha256-input",
        &ui.swarm_offline_sha256_input,
        act_btn(
            "swarm-sha256-find",
            "Find SHA-256",
            Btn::Ghost,
            cx.listener(|this, _, _, cx| this.find_swarm_sha256(cx)),
        ),
    )
    .when_some(sw.sha256_lookup.as_ref(), |row, hits| {
        row.child(render_swarm_provenance(hits, downloads.name_limit, cx))
    });
    let fetching = sw.pirateface_lookup_abort.is_armed();
    let lookup = tool(
        "Exact PirateFace repository",
        "swarm-pirateface-repo-input",
        &ui.swarm_pirateface_repo_input,
        btn(
            "swarm-pirateface-lookup",
            pick(fetching, "Looking up…", "Lookup PirateFace"),
            Btn::Ghost,
            !downloads.online_ok || fetching,
            cx.listener(|this, _, _, cx| this.trigger_pirateface_lookup(cx)),
        ),
    )
    .when_some(sw.pirateface_lookup.as_ref(), |row, listing| {
        let target = PendingSwarmTarget::PirateFaceRepo(Box::new(SwarmPirateFaceStartInput {
            api_base: Some(listing.api_base.clone()),
            repo_id: listing.repo_id.clone(),
            quant: listing.active_quant.clone(),
            license_hint: listing.license.clone(),
            expected_revision: Some(listing.revision.clone()),
            expected_infohash: Some(listing.infohash.clone()),
            expected_manifest_fingerprint: Some(listing.manifest_fingerprint.clone()),
            ..Default::default()
        }));
        let issue = if listing.torrent_url.is_none() {
            Some("No torrent available")
        } else if !listing.hf_backed && !downloads.p2p {
            Some("Requires confined P2P")
        } else {
            None
        };
        let warnings = swarm_warnings(
            listing.typosquat_of.as_deref(),
            listing.pickle_warning_files.len(),
            listing.has_python_code || !listing.python_warning_files.is_empty(),
            issue,
        );
        let witness = pick(
            listing.openface_witness_verified,
            "OpenFace witness verified",
            "No OpenFace witness",
        );
        row.child(adaptive_row(
            middle_truncate(&listing.repo_id, downloads.name_limit),
            Some(
                format!(
                    "{witness} · rev {}{warnings}",
                    middle_truncate(&listing.revision, 14)
                )
                .into(),
            ),
            downloads.button(
                "swarm-pf-exact-dl".into(),
                target,
                true,
                issue.is_some(),
                cx,
            ),
            cx,
        ))
        .child(swarm_hashes(
            "swarm-pf-exact-sha256",
            format!("Manifest SHA-256\n{}", listing.manifest_fingerprint),
            cx,
        ))
    });
    action_group(
        "swarm-tools-group",
        "Offline Verification & Exact Lookups",
        Some(
            "Verification and SHA-256 search stay on this device. PirateFace uses Private cloud."
                .into(),
        ),
        [
            verify.into_any_element(),
            find.into_any_element(),
            lookup.into_any_element(),
        ],
        cx,
    )
}

fn swarm_hashes(id: &'static str, text: String, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(format!("{id}-scroll"))
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .child(
            selectable_mono(id, text, cx)
                .w_auto()
                .flex_shrink_0()
                .whitespace_nowrap(),
        )
}

fn render_swarm_pointer(
    pointer: &VerifiedServerlessPointer,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let summary =
        |repo: &str, publisher: &str, trusted: bool, v1: &str, v2: &str, detail: String| {
            let badge = pick(trusted, publisher, "Signed · Unknown publisher");
            let tone = if trusted {
                PrivacyBadgeTone::Neutral
            } else {
                PrivacyBadgeTone::Caution
            };
            col()
                .child(row_wrap().child(local_boundary_pill(badge, tone, cx)))
                .child(section_heading_sm(middle_truncate(
                    repo,
                    downloads.name_limit,
                )))
                .child(quiet_value(detail, cx))
                .child(swarm_hashes(
                    "swarm-pointer-hashes",
                    format!("Infohash v1\n{v1}\nInfohash v2\n{v2}"),
                    cx,
                ))
        };
    let (repo, p) = match pointer {
        VerifiedServerlessPointer::Bep44(p) => ("BEP-44 · Repository not included", p),
        VerifiedServerlessPointer::NostrNip35(e) => (e.repo_id.as_str(), &e.witness_pointer),
        VerifiedServerlessPointer::NostrFace(e) => {
            let rights = pick(e.seeding_eligible, "SPDX seedable", "download-only");
            return summary(
                &e.repo_id,
                "Official NostrFace indexer",
                e.trusted_official_indexer,
                &e.infohash_v1,
                &e.infohash_v2,
                format!("{rights}{}", nostrface_warnings(e)),
            )
            .child(row_wrap().child(downloads.button(
                "swarm-pointer-dl".into(),
                PendingSwarmTarget::nostrface(e),
                e.trusted_official_indexer,
                false,
                cx,
            )));
        }
    };
    let mut detail = format!(
        "download-only{}",
        swarm_warnings(None, 0, p.has_python_code, None)
    );
    if p.has_pickle_files {
        detail.push_str(" · ⚠ Contains pickle files");
    }
    summary(
        repo,
        "Official OpenFace witness",
        p.trusted_official_witness,
        &p.infohash_v1,
        &p.infohash_v2,
        detail,
    )
}

fn render_swarm_provenance(hits: &OfflineSha256LookupResult, name_limit: usize, cx: &App) -> Div {
    if hits.openface_matches.is_empty() && hits.nostrface_matches.is_empty() {
        return quiet_value("No local provenance matches found.", cx);
    }
    let mut rows = col().child(quiet_value(
        format!("SHA-256 · {}", middle_truncate(&hits.query_sha256, 22)),
        cx,
    ));
    let add = |repo: &str, path: &str, revision: &str, badge: &str| {
        adaptive_row(
            middle_truncate(repo, name_limit),
            Some(
                format!(
                    "{} · rev {}",
                    middle_truncate(path, name_limit),
                    middle_truncate(revision, 14)
                )
                .into(),
            ),
            local_boundary_pill(badge, PrivacyBadgeTone::Neutral, cx),
            cx,
        )
    };
    for hit in &hits.openface_matches {
        let badge = pick(
            hit.locally_verified_witnesses > 0,
            "OpenFace · Witness verified",
            "OpenFace · No witness",
        );
        rows = rows.child(add(&hit.repo_id, &hit.file_path, &hit.revision, badge));
    }
    for hit in &hits.nostrface_matches {
        let e = &hit.event;
        let badge = pick(
            e.trusted_official_indexer,
            "NostrFace · Official signer",
            "NostrFace · Unknown signer",
        );
        if e.infohash_v2.eq_ignore_ascii_case(&hits.query_sha256) {
            rows = rows.child(add(&e.repo_id, "Bundle infohash v2", &e.revision, badge));
        }
        for file in &e.files {
            if file.sha256.eq_ignore_ascii_case(&hits.query_sha256) {
                rows = rows.child(add(&e.repo_id, &file.path, &e.revision, badge));
            }
        }
    }
    rows
}

fn render_swarm_pirateface_section(
    pf: &PirateFaceHomeResponse,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let note = pf.note.clone();
    if pf.spotlights.is_empty() {
        let hint = if note.trim().is_empty() {
            "Try PirateFace Spotlight again later.".to_owned()
        } else {
            note
        };
        return div().child(render_empty_state(
            "swarm-pf-empty",
            "No Spotlight listings",
            hint,
            None,
            cx,
        ));
    }
    let rows = pf.spotlights.iter().take(6).enumerate().map(|(ix, sp)| {
        let id = format!("{ix}-{}-{}", sp.repo_id, sp.infohash);
        let repo_for_q = sp.repo_id.clone();
        let target = PendingSwarmTarget::PirateFaceRepo(Box::new(SwarmPirateFaceStartInput {
            repo_id: sp.repo_id.clone(),
            expected_infohash: (!sp.infohash.is_empty()).then(|| sp.infohash.clone()),
            license_hint: sp.license.clone(),
            ..Default::default()
        }));
        vrow_line(
            format!("swarm-pf-spot-{ix}"),
            format!(
                "Spotlight · {}",
                middle_truncate(&sp.repo_id, downloads.name_limit)
            ),
            format!(
                "{} · {} · {} · {}",
                format_bytes(sp.size_bytes),
                human_plural(sp.seeders as usize, "seeder", "seeders"),
                sp.license.as_deref().unwrap_or("license unspecified"),
                target.verification(sp.openface_witness_verified)
            ),
            row_wrap()
                .gap_1p5()
                .child(act_btn(
                    format!("swarm-pf-q-{id}"),
                    "Quants…",
                    Btn::Ghost,
                    cx.listener(move |this, _, _, cx| {
                        this.trigger_pirateface_repo_lookup(repo_for_q.clone(), cx);
                    }),
                ))
                .child(downloads.button(format!("swarm-pf-dl-{id}"), target, true, false, cx)),
            cx,
        )
        .into_any_element()
    });
    let title = "PirateFace Spotlight";
    action_group("swarm-pirateface-group", title, Some(note.into()), rows, cx)
}

fn nostrface_warnings(e: &VerifiedNostrFaceEvent) -> String {
    swarm_warnings(
        e.typosquat_of.as_deref(),
        e.pickle_warning_files.len(),
        e.has_python_code || !e.python_warning_files.is_empty(),
        None,
    )
}

fn nostrface_format_hint(e: &VerifiedNostrFaceEvent) -> &'static str {
    let mut mlx = e.repo_id.to_ascii_lowercase().contains("mlx");
    let mut safetensors = false;
    for file in &e.files {
        let path = file.path.to_ascii_lowercase();
        if path.ends_with(".gguf") {
            return "GGUF · Local Chat ready";
        }
        mlx |= path.contains("mlx");
        safetensors |= path.ends_with(".safetensors");
    }
    if mlx {
        "MLX · Local Chat ready"
    } else if safetensors {
        "BF16 Safetensors · Export HF / vLLM"
    } else {
        "Verified weights"
    }
}

fn render_swarm_nostrface_section(
    nf: &NostrFaceCatalogResponse,
    query: &str,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let matches = |field: &str| query.is_empty() || field.to_lowercase().contains(query);
    let entries = nf.entries.iter().enumerate().filter(|(_, item)| {
        let e = &item.event;
        matches(&e.repo_id) || matches(&e.infohash_v1) || matches(&e.infohash_v2)
    });
    let mut rows = Vec::new();
    for (ix, item) in entries.take(6) {
        let e = &item.event;
        let target = PendingSwarmTarget::nostrface(e);
        let id = format!("swarm-nf-{ix}");
        let dl = format!("swarm-nf-dl-{ix}");
        let warnings = nostrface_warnings(e);
        let badge = pick(warnings.is_empty(), "", "⚠ ");
        let title = format!(
            "{badge}{}",
            middle_truncate(&e.repo_id, downloads.name_limit)
        );
        let sub = format!(
            "{} · {} · {} · {} · {}{warnings}",
            format_bytes(e.total_size_bytes),
            human_plural(item.seeders as usize, "seeder", "seeders"),
            end_truncate(
                e.license.as_deref().unwrap_or("license unspecified"),
                downloads.name_limit
            ),
            pick(e.seeding_eligible, "SPDX seedable", "download-only"),
            target.verification(item.openface_witness_verified)
        );
        let trusted = e.trusted_official_indexer || item.openface_witness_verified;
        let button = downloads.button(dl, target, trusted, false, cx);
        rows.push(
            adaptive_row(
                title,
                Some(sub.into()),
                row_wrap()
                    .child(local_boundary_pill(
                        nostrface_format_hint(e),
                        PrivacyBadgeTone::Neutral,
                        cx,
                    ))
                    .child(button),
                cx,
            )
            .id(id)
            .into_any_element(),
        );
    }
    let source = if nf.not_modified {
        "Cache up to date"
    } else if nf.from_cache {
        "Offline cache"
    } else {
        "Live catalog"
    };
    let route = pick(nf.via_tor, "Tor", "Direct");
    let note = format!(
        "{source} · {route} · {} · {}",
        middle_truncate(&nf.api_base, downloads.name_limit),
        end_truncate(&nf.note, 120)
    );
    if rows.is_empty() {
        let hint = pick(
            query.is_empty(),
            "No listings",
            "No matches. Try another search.",
        );
        let title = format!("NostrFace · {hint}");
        return div().child(render_empty_state("swarm-nf-empty", title, note, None, cx));
    }
    action_group("swarm-nf-group", "NostrFace", Some(note.into()), rows, cx)
}

fn swarm_warnings(typo: Option<&str>, pickles: usize, python: bool, issue: Option<&str>) -> String {
    let mut warnings = String::new();
    if let Some(target) = typo {
        warnings.push_str(&format!(
            " · ⚠ Possible typosquat of {}",
            middle_truncate(target, 28)
        ));
    }
    if pickles > 0 {
        warnings.push_str(&format!(
            " · ⚠ Pickle warning ({})",
            human_plural(pickles, "file", "files")
        ));
    }
    if python {
        warnings.push_str(" · ⚠ Contains Python code");
    }
    if let Some(issue) = issue {
        warnings.push_str(&format!(" · ⚠ {issue}"));
    }
    warnings
}

enum SwarmCatalog {
    Live(Vec<OpenFaceBrowseRow>, bool),
    Preview(Vec<SwarmCatalogRow>),
}

fn format_swarm_catalog_row_meta(
    it: &OpenFaceAuditedItem,
    url: &str,
    warn_suffix: &str,
    narrow_320: bool,
) -> String {
    let witness_ok = it.locally_verified_witnesses > 0;
    let witness_lbl = if witness_ok {
        format!(
            "{} Ed25519 verified",
            human_plural(it.locally_verified_witnesses, "witness", "witnesses")
        )
    } else {
        "Unverified witness (P2P blocked)".into()
    };
    let mut extra_suffix = String::new();
    if it.packing_version == PACKING_VERSION_V1_1 {
        extra_suffix.push_str(" · Packing v1.1");
    }
    let filtered = it.auxiliary_gguf_filtered_count;
    if filtered > 0 {
        let files = human_plural(filtered, "auxiliary GGUF", "auxiliary GGUFs");
        extra_suffix.push_str(&format!(" · {files} filtered"));
    }
    format!(
        "rev {} · {} · {} · {}{extra_suffix} · {witness_lbl} · {}{warn_suffix}",
        middle_truncate(&it.revision, if narrow_320 { 8 } else { 14 }),
        format_bytes(it.total_size_bytes),
        human_plural(it.seeder_count as usize, "peer", "peers"),
        it.health,
        middle_truncate(url, if narrow_320 { 22 } else { 44 })
    )
}

fn render_swarm_catalog_section(
    catalog: SwarmCatalog,
    downloads: SwarmDownloads,
    narrow_320: bool,
    swarm_scroll: &gpui_kit::component::VirtualListScrollHandle,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    match catalog {
        SwarmCatalog::Live(rows, has_catalog) => render_virtual_or_empty(
            rows,
            (
                "swarm-empty-state",
                pick(
                    has_catalog,
                    "No matching models",
                    "No cached OpenFace snapshot entries on this device",
                ),
                pick(
                    has_catalog,
                    "Try another search or clear the filter.",
                    "Sync OpenFace in Private cloud or Anonymous cloud to browse the catalog offline.",
                ),
                None,
            ),
            "swarm-catalog-virtual",
            (if narrow_320 { 132.0 } else { 88.0 }, 340.0),
            swarm_scroll,
            cx,
            move |_this, row, ix, _win, cx| {
                let it = &row.item;
                let witness_ok = it.locally_verified_witnesses > 0;
                let target = PendingSwarmTarget::OpenFaceSelection(Box::new(row.selection.clone()));
                let url = if it.upstream_url.is_empty() {
                    format!("https://huggingface.co/{}", it.repo_id)
                } else {
                    it.upstream_url.clone()
                };
                let warn_suffix = swarm_warnings(
                    it.typosquat_of.as_deref(),
                    it.pickle_warning_files.len(),
                    it.has_python_code,
                    row.download_issue.as_deref(),
                );
                vrow_line(
                    format!("swarm-row-{ix}"),
                    middle_truncate(&it.repo_id, if narrow_320 { 28 } else { 64 }),
                    format_swarm_catalog_row_meta(it, &url, &warn_suffix, narrow_320),
                    downloads.button(
                        format!("swarm-dl-{ix}"),
                        target,
                        witness_ok,
                        row.download_issue.is_some(),
                        cx,
                    ),
                    cx,
                )
            },
        ),
        SwarmCatalog::Preview(rows) => render_virtual_or_empty(
            rows,
            (
                "swarm-empty-state",
                "No OpenFace witness entries match",
                "Clear the search filter or switch /break-ui mode.",
                None,
            ),
            "swarm-catalog-virtual",
            (if narrow_320 { 132.0 } else { 86.0 }, 340.0),
            swarm_scroll,
            cx,
            move |_this, item, ix, _win, cx| {
                let (repo_for_dl, witness_ok) = (item.repo_id.clone(), item.witness_verified);
                vrow_line(
                    format!("swarm-row-{ix}-{}", item.id),
                    middle_truncate(&item.repo_id, if narrow_320 { 28 } else { 64 }),
                    format!(
                        "rev {} · {} · {} · {} · {} · {}",
                        middle_truncate(&item.revision, if narrow_320 { 8 } else { 14 }),
                        item.size_label,
                        human_plural(item.seeders as usize, "peer", "peers"),
                        item.health_label,
                        pick(
                            witness_ok,
                            "OpenFace Ed25519 verified",
                            "Unverified witness (P2P blocked)"
                        ),
                        middle_truncate(&item.source_url, if narrow_320 { 22 } else { 48 })
                    ),
                    btn(
                        format!("swarm-dl-{ix}-{}", item.id),
                        downloads.label(),
                        Btn::Primary,
                        !downloads.online_ok || (downloads.p2p && !witness_ok),
                        cx.listener(move |this, _, _, cx| {
                            if !this.require_local_downloads_allowed(cx) {
                                return;
                            }
                            this.set_local_status_notice(
                                format!(
                                    "Stress fixture row '{repo_for_dl}' is synthetic \
                                     (/break-ui mode; switch to Normal for live transfers)."
                                ),
                                cx,
                            );
                        }),
                    ),
                    cx,
                )
            },
        ),
    }
}

fn render_live_transfer_row(
    ix: usize,
    tr: &LiveTransferStatus,
    sw: &SwarmUiState,
    name_limit: usize,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let active = is_active_transfer_phase(&tr.phase);
    let total = tr.total_bytes;
    let pct = percent_u64(tr.downloaded_bytes, total);
    let kind = &tr.kind;
    let phase = &tr.phase;
    let peers = human_plural(tr.live_peers, "peer", "peers");
    let detail = if let Some(err) = &tr.error {
        format!("{kind} · {phase} · error: {}", end_truncate(err, 96))
    } else if kind == "seed" {
        format!(
            "seed · {phase} · uploaded {} · {}/s up · {peers}",
            format_bytes(tr.uploaded_bytes),
            format_bytes(tr.upload_speed_bps),
        )
    } else {
        let size = if total == 0 {
            "unknown size".into()
        } else {
            format!("{} ({pct}%)", format_bytes(total))
        };
        format!(
            "{kind} · {phase} · {} / {size} · {}/s · {peers}",
            format_bytes(tr.downloaded_bytes),
            format_bytes(tr.download_speed_bps),
        )
    };
    let right = if active {
        let stop_id = tr.id.clone();
        let stopping =
            sw.stopping || tr.phase == "stopping" || (kind == "seed" && sw.stopping_seeds);
        row_wrap()
            .when(kind == "seed", |row| {
                let id = tr.id.clone();
                let pause = sw
                    .seed_install_id(tr)
                    .filter(|id| sw.installs.contains_key(*id))
                    .map(|id| (id.to_owned(), tr.repo_id.clone()));
                row.child(btn(
                    format!("swarm-pause-{ix}-{id}"),
                    "Pause",
                    Btn::Ghost,
                    stopping || pause.is_none(),
                    cx.listener(move |this, _, _, cx| {
                        this.stop_swarm_transfers_async(Some(id.clone()), pause.clone(), cx);
                    }),
                ))
            })
            .child(btn(
                format!("swarm-stop-transfer-{ix}-{}", tr.id),
                pick(kind == "seed", "Stop", "Cancel"),
                Btn::Danger,
                stopping,
                cx.listener(move |this, _, _, cx| {
                    this.stop_swarm_transfers_async(Some(stop_id.clone()), None, cx);
                }),
            ))
            .into_any_element()
    } else {
        quiet_value(tr.phase.clone(), cx).into_any_element()
    };
    col()
        .gap_1()
        .child(adaptive_row(
            middle_truncate(&tr.repo_id, name_limit),
            Some(detail.into()),
            right,
            cx,
        ))
        .when(active && tr.kind != "seed" && total > 0, |el| {
            el.child(progress_bar(pct, cx))
        })
}

fn render_committed_install_row(
    ix: usize,
    inst: &CommittedInstallRecord,
    seed_block: Option<&'static str>,
    seeding_allowed: bool,
    name_limit: usize,
    sw: &SwarmUiState,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let title = inst.repo_id.as_deref().unwrap_or(&inst.install_id);
    let seed_note = seed_block.unwrap_or("Eligible for opt-in seeding (off by default)");
    let sub = format!(
        "{} · {} · {} · {seed_note}",
        format_bytes(inst.total_bytes),
        human_plural(inst.files.len(), "file", "files"),
        end_truncate(
            inst.license_spdx
                .as_deref()
                .unwrap_or("license unspecified"),
            name_limit
        ),
    );
    let can_seed = seeding_allowed && seed_block.is_none();
    let adopting = sw.running_adopt_id.as_deref() == Some(inst.install_id.as_str());
    type InstallActionFn = fn(&mut WorkspaceWindow, String, &mut Context<WorkspaceWindow>);
    let actions: [(&str, &str, Btn, bool, InstallActionFn); 4] = [
        (
            "swarm-adopt",
            pick(adopting, "Adopting…", "Adopt & Use in Chat"),
            Btn::Primary,
            sw.running_adopt_id.is_some(),
            WorkspaceWindow::adopt_swarm_install_async,
        ),
        (
            "swarm-export-hf",
            "Export HF",
            Btn::Ghost,
            sw.running_export,
            WorkspaceWindow::trigger_swarm_hf_export,
        ),
        (
            "swarm-export-ollama",
            "Export Ollama",
            Btn::Ghost,
            sw.running_export,
            WorkspaceWindow::trigger_swarm_ollama_export,
        ),
        (
            "swarm-seed",
            pick(
                sw.paused_seed_installs.contains(&inst.install_id),
                "Resume Seed",
                "Seed",
            ),
            Btn::Ghost,
            !can_seed,
            WorkspaceWindow::start_swarm_seed_async,
        ),
    ];

    adaptive_row(
        middle_truncate(title, name_limit),
        Some(sub.into()),
        row_wrap().children(actions.into_iter().map(|(prefix, lbl, kind, dis, act)| {
            let id_c = inst.install_id.clone();
            btn(
                format!("{prefix}-{ix}-{}", inst.install_id),
                lbl,
                kind,
                dis,
                cx.listener(move |this, _, _, cx| act(this, id_c.clone(), cx)),
            )
            .tooltip(title.to_owned())
        })),
        cx,
    )
}

fn model_progress(prog: &ModelDownloadProgress) -> (u64, String, String, bool) {
    let total = prog.overall_total_bytes.max(prog.overall_bytes_downloaded);
    let (pct, bytes) = download_progress(prog.overall_bytes_downloaded, total);
    let index = prog.file_index.saturating_add(1);
    let file = format!("file {index}/{}", prog.total_files.max(1));
    let verifying = total > 0 && prog.overall_bytes_downloaded >= total;
    (pct, bytes, file, verifying)
}

fn format_download_progress_notice(name: &str, prog: &ModelDownloadProgress) -> String {
    let (pct, bytes, file, verifying) = model_progress(prog);
    let reused_tag = pick(prog.reused, " (reused from local cache)", "");
    if verifying {
        format!("Verifying SHA-256 for {name} ({bytes} · {file}){reused_tag}…")
    } else {
        format!("Downloading {name}: {bytes} ({pct}%) · {file}{reused_tag}")
    }
}

fn format_cancelled_download_notice(
    display_name: &str,
    status: &cloak_core::models::InstalledModelStatus,
) -> String {
    stopped_download_notice(display_name, status, false)
}

fn stopped_download_notice(
    name: &str,
    status: &cloak_core::models::InstalledModelStatus,
    unexpected: bool,
) -> String {
    let action = match (unexpected, status.installed) {
        (true, _) => "Download stopped unexpectedly",
        (false, true) => "Cancellation requested",
        (false, false) => "Cancelled download",
    };
    let saved = status.installed_bytes.saturating_add(status.partial_bytes);
    let detail = if status.installed {
        let bytes = format_bytes(status.installed_bytes);
        format!("Files are present on disk ({bytes}).")
    } else if saved > 0 {
        format!("Saved {} on disk for resume.", format_bytes(saved))
    } else {
        pick(
            unexpected,
            "Try downloading again.",
            "No partial bytes retained on disk.",
        )
        .into()
    };
    format!("{action} for {name}. {detail}")
}

fn render_active_download_progress(dl: &ActiveDownloadView, cx: &App) -> Div {
    let (pct, status_line) = if let Some(prog) = &dl.last_progress {
        let (pct, bytes, file, verifying) = model_progress(prog);
        let action = if dl.cancelling {
            "Cancelling"
        } else if verifying {
            "Verifying SHA-256"
        } else {
            "Downloading"
        };
        let reused_note = pick(prog.reused, " · reused from local cache", "");
        let path = middle_truncate(&prog.file_path, 36);
        let status = format!("{action} {bytes} ({pct}%) · {file}: {path}{reused_note}");
        (pct, status)
    } else if dl.cancelling {
        (0, "Cancelling active download…".to_owned())
    } else {
        let connecting = format!(
            "Connecting to download ({} across {})…",
            format_bytes(dl.total_bytes),
            human_plural(dl.total_files, "file", "files")
        );
        (0, connecting)
    };
    col()
        .gap_1()
        .child(quiet_value(status_line, cx))
        .child(progress_bar(pct, cx))
}

fn model_download_button(
    m: &LocalModelEntry,
    active: Option<&ActiveDownloadView>,
    recommended: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Button {
    let (model_id, display_name) = (m.id.clone(), m.display_name.clone());
    let id = if recommended {
        ElementId::from("models-top-download-btn")
    } else {
        ElementId::from(format!("model-dl-{}", m.id))
    };
    let is_cancelling = active.is_some_and(|a| a.cancelling);
    let label = if m.installed {
        pick(m.is_external_decision, "Staged on disk", "Installed")
    } else if is_cancelling {
        "Cancelling…"
    } else if active.is_some() {
        pick(recommended, "Cancel download", "Cancel")
    } else if m.pinned_catalog_id.is_none() {
        "Manual import"
    } else if m.has_partials {
        pick(recommended, "Resume download", "Resume")
    } else {
        "Download"
    };
    btn(
        id,
        label,
        Btn::Primary,
        m.installed || is_cancelling,
        cx.listener(move |this, _, _, cx| {
            this.handle_model_download_click(&model_id, &display_name, cx);
        }),
    )
}

fn model_download_details(
    model: &LocalModelEntry,
    active: Option<&ActiveDownloadView>,
    cx: &App,
) -> Option<Div> {
    if let Some(download) = active {
        return Some(render_active_download_progress(download, cx));
    }
    if model.installed || !model.has_partials || model.partial_bytes == 0 {
        return None;
    }
    let hint = pick(
        model.pinned_catalog_id.is_some(),
        "click Resume to continue SHA-256 verification",
        "import or verify local files in Model Studio",
    );
    let saved = format_bytes(model.partial_bytes);
    Some(quiet_value(
        format!("Partial download on disk: {saved} saved ({hint})."),
        cx,
    ))
}

fn model_requirements(model: &LocalModelEntry) -> String {
    format!(
        "{} · {:.1} GB download · {:.1} GB RAM",
        model.engine, model.download_gb, model.working_memory_gb
    )
}

fn render_model_row_card(
    m: &LocalModelEntry,
    (host_ram_gib, is_best_fit): (u32, bool),
    active_download: Option<&ActiveDownloadView>,
    selected_model_id: Option<&str>,
    observed: &BTreeMap<String, cloak_core::models::InstalledModelStatus>,
    models_dir: &Path,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let can_delete_curated = m
        .pinned_catalog_id
        .as_deref()
        .and_then(|pid| observed.get(pid))
        .is_some_and(|st| st.installed);
    let is_selected = selected_model_id == Some(m.id.as_str());
    let fits = host_ram_gib >= m.min_ram_gib;
    let row_active =
        active_download.filter(|a| a.matches_model(&m.id, m.pinned_catalog_id.as_deref()));
    let can_select = m.installed && m.chat_runnable && !m.is_external_decision;
    let mut meta = model_requirements(m);
    if m.context_tokens > 0 {
        let context = format_thousands(m.context_tokens as u64);
        meta.push_str(&format!(" · {context} ctx"));
    }
    let opt_in_tag = m
        .opt_in_large
        .then(|| format!("{} GB+ Opt-in", m.min_ram_gib.max(64)));
    let highlight = is_best_fit
        .then_some("Best fit")
        .or(m.highlight_tag.as_deref())
        .filter(|tag| !m.is_external_decision || !tag.contains("Decision"));
    for tag in [
        Some(pick(fits, "Fits RAM", "Exceeds host RAM")),
        m.supports_vision.then_some("Vision"),
        m.supports_tools.then_some("Tools"),
        opt_in_tag.as_deref().filter(|tag| Some(*tag) != highlight),
        m.is_external_decision.then_some("Decision · /v1/systemone"),
        (m.supports_unfiltered_lora && m.category != ModelCategoryTab::UncensoredAbliterated)
            .then_some("Optional Unfiltered LoRA"),
        highlight,
    ]
    .into_iter()
    .flatten()
    {
        meta.push_str(" · ");
        meta.push_str(tag);
    }

    let primary_action = if m.category == ModelCategoryTab::Scientific
        && !m.chat_runnable
        && m.pinned_catalog_id.is_none()
    {
        meta.push_str(" · For marimo notebooks in Bio & Molecule");
        act_btn(
            format!("model-open-bio-{}", m.id),
            "Open in Bio Workbench",
            Btn::Primary,
            cx.listener(|this, _, window, cx| {
                this.navigate_with_return(
                    "Local → Models",
                    CloakDestination::Local {
                        sub: LocalSubRoute::Models,
                    },
                    CloakDestination::Work {
                        sub: WorkSubRoute::Bio,
                        item_id: None,
                    },
                    window,
                    cx,
                );
            }),
        )
    } else {
        model_download_button(m, row_active, false, cx)
    };

    let actions = h_flex()
        .flex_shrink_0()
        .gap_1p5()
        .when(can_select, |bar| {
            let model_id = m.id.clone();
            let chat_id = m.pinned_catalog_id.clone().unwrap_or_else(|| m.id.clone());
            let name = m.display_name.clone();
            bar.child(btn(
                format!("model-select-{}", m.id),
                pick(is_selected, "Active", "Select"),
                Btn::Ghost,
                is_selected,
                cx.listener(move |this, _, _, cx| {
                    let snapshot = this.service.workspace_request_route_change_with_id(
                        "local",
                        Some(&chat_id),
                        &name,
                        false,
                    );
                    let prompt = snapshot
                        .active_thread
                        .as_deref()
                        .and_then(|thread| thread.route_change_prompt.clone());
                    this.update_local_ui(cx, |state| {
                        if let Some(prompt) = prompt {
                            state.status_notice = Some(prompt);
                        } else {
                            state.selected_model_id = Some(model_id.clone());
                            state.status_notice = Some(format!("Selected {name} for Local Chat."));
                        }
                    });
                }),
            ))
        })
        .when(can_delete_curated && row_active.is_none(), |bar| {
            let model_id = m.id.clone();
            let name = m.display_name.clone();
            bar.child(act_btn(
                format!("model-delete-{}", m.id),
                "Delete",
                Btn::Danger,
                cx.listener(move |this, _, _, cx| {
                    this.delete_installed_local_model(&model_id, &name, cx)
                }),
            ))
        })
        .child(primary_action);

    card_box(format!("model-card-{}", m.id), cx)
        .gap_1p5()
        .child(
            wrap_bar()
                .items_start()
                .justify_between()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(160.))
                        .gap_0p5()
                        .child(
                            section_heading_sm(m.display_name.clone())
                                .text_color(cx.theme().foreground),
                        )
                        .child(quiet_value(meta, cx)),
                )
                .child(actions),
        )
        .children(model_download_details(m, row_active, cx))
        .child(quiet_value(end_truncate(&m.summary, 180), cx))
        .when(
            m.category == ModelCategoryTab::UncensoredAbliterated
                && m.pinned_catalog_id.is_none()
                && !m.evidence.is_empty(),
            |el| el.child(quiet_value(end_truncate(&m.evidence, 220), cx)),
        )
        .child(render_wrapped_url_row(
            format!("model-url-{}", m.id),
            &format!(
                "Repo: {} · rev {} · {}",
                middle_truncate(&m.repo, 44),
                middle_truncate(&m.revision, 12),
                m.license
            ),
            &m.download_url,
            cx,
        ))
        .when(m.is_external_decision, |el| {
            let (vllm, sglang) = external_decision_launch_commands(m, models_dir);
            let commands = [("vLLM", vllm), ("SGLang", sglang)];
            el.child(banner(
                NoticeTone::Neutral,
                "NVIDIA Blackwell GPU · vLLM / SGLang · /v1/systemone",
                "Not runnable in bundled llama.cpp or Apple Silicon vMLX. Stage weights here or \
                 run vLLM / SGLang on a Blackwell host; Cloak auto-discovers loopback \
                 /v1/systemone on ports 8000 and 30000.",
                cx,
            ))
            .children(commands.into_iter().map(|(runtime, cmd)| {
                let id = format!("model-launch-{}-{runtime}", m.id);
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(selectable_mono(id.clone(), cmd.clone(), cx).flex_1())
                    .child(act_btn(
                        format!("copy-{id}"),
                        "Copy",
                        Btn::Ghost,
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                            this.set_local_status_notice(
                                format!("Copied {runtime} launch command."),
                                cx,
                            );
                        }),
                    ))
            }))
        })
        .when(m.opt_in_large && !fits, |el| {
            el.child(banner(
                NoticeTone::Neutral,
                format!("Opt-in large model (requires >= {} GB RAM)", m.min_ram_gib),
                pick(
                    m.working_memory_gb < m.download_gb,
                    "SSD-streamed Engram / large MoE model stays strictly opt-in.",
                    "Large opt-in model — verify unified RAM and free disk before downloading.",
                ),
                cx,
            ))
        })
}

fn policy_choices<T: Copy + Send + 'static>(
    prefix: &'static str,
    options: &[(T, &'static str)],
    selected: impl Fn(T, &str) -> bool,
    set: fn(&mut LocalInferencePolicy, T),
    notice: fn(&str) -> String,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    wrap_bar()
        .gap_1()
        .children(options.iter().enumerate().map(|(ix, &(value, label))| {
            choice_btn(
                format!("{prefix}-{ix}"),
                label,
                selected(value, label),
                cx.listener(move |this, _, _, cx| {
                    this.update_inference_policy_async(move |p| set(p, value), notice(label), cx);
                }),
            )
        }))
}

fn apply_inference_policy_to_ui(s: &mut LocalUiState, policy: &LocalInferencePolicy) {
    s.inference_policy_loaded = true;
    s.thinking_budget_tokens = policy.thinking_budget_tokens;
    s.repetition_guard_enabled = policy.repetition_guard_enabled;
    s.speculative_mode = policy.speculative_mode.label();
    s.lora_unfiltered_enabled = policy.lora_unfiltered_enabled;
    s.staged_decision_enabled = policy.staged_decision_enabled;
}

fn apply_kv_snapshot_to_ui(s: &mut LocalUiState, snap: KvCacheRuntimeSnapshot) {
    s.kv_cache_entries = snap.entry_count;
    s.kv_cache_bytes = snap.used_bytes;
    s.kv_cache_sealed = snap.active_mode == KvCacheMode::Sealed;
    s.kv_cache_snapshot = Some(snap);
}

fn inspection_card(
    header: Stateful<Div>,
    verdict: &CompatibilityVerdict,
    actions: Div,
    gated: Option<String>,
    cx: &App,
) -> Stateful<Div> {
    let (tone, reason) = match verdict {
        CompatibilityVerdict::Supported => (PrivacyBadgeTone::LocalOnly, None),
        CompatibilityVerdict::Experimental { reason }
        | CompatibilityVerdict::MetadataIncomplete { reason } => {
            (PrivacyBadgeTone::PrivateCloud, Some(reason))
        }
        CompatibilityVerdict::Unsupported { reason } => (PrivacyBadgeTone::Caution, Some(reason)),
    };
    header
        .child(
            wrap_bar()
                .justify_between()
                .child(local_boundary_pill(verdict.label(), tone, cx))
                .child(actions),
        )
        .when_some(gated, |card, message| {
            card.child(banner(
                NoticeTone::SecurityOrange,
                "Gated Repository",
                message,
                cx,
            ))
        })
        .when_some(reason, |card, message| {
            card.child(quiet_value(message.clone(), cx))
        })
}

fn render_artifact_summary_lines(art: &ModelArtifact, cx: &App) -> Div {
    let gguf = art.gguf_metadata.as_ref();
    let mlx = art.mlx_metadata.as_ref();
    let arch = gguf
        .and_then(|meta| meta.architecture.as_deref())
        .or_else(|| mlx.and_then(|meta| meta.model_type.as_deref()))
        .unwrap_or("unknown");
    let ctx = gguf
        .and_then(|meta| meta.context_length)
        .or_else(|| mlx.and_then(|meta| meta.max_position_embeddings));
    let enc = art
        .tensor_encoding
        .as_ref()
        .map(|e| e.canonical_tag())
        .unwrap_or_else(|| "unknown".into());
    let size_note = art
        .resource_estimate
        .download_bytes_known
        .map(format_bytes)
        .unwrap_or_else(|| "size unknown".into());
    let ctx_note = ctx
        .map(|c| format!("{} ctx", format_thousands(c as u64)))
        .unwrap_or_else(|| "ctx unknown".into());
    let mmproj_note = pick(art.has_mmproj_sibling, " · +mmproj vision", "");
    let shards_note = if art.split_shard_count > 1 {
        format!(" · {} shards", art.split_shard_count)
    } else {
        String::new()
    };
    col()
        .child(quiet_value(
            format!(
                "Arch: {arch} · Encoding: {enc} · {ctx_note} · {size_note}{shards_note}{mmproj_note}"
            ),
            cx,
        ))
        .child(quiet_value(art.resource_estimate.fit_summary.clone(), cx))
        .child(quiet_value(
            format!(
                "{} · RAM fit: {} · Performance: {}",
                art.badge_text,
                pick(
                    art.resource_estimate.fits_ram_conservatively,
                    "Fits host RAM",
                    "Exceeds conservative RAM cap",
                ),
                art.resource_estimate.performance_status,
            ),
            cx,
        ))
}

fn expand_user_local_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

#[derive(Clone)]
enum StudioPinEdit {
    Import(ModelArtifact),
    Pin(ModelArtifact),
    RemoveImported(String),
    RemovePinned(String),
}

impl StudioPinEdit {
    fn apply(self, svc: &DesktopService) -> Result<String, String> {
        Ok(match self {
            Self::Import(art) => {
                let entry = svc.studio_import_local_artifact(&art)?;
                format!("Imported and pinned '{}'.", entry.display_name)
            }
            Self::Pin(art) => {
                let name = art.display_name.clone();
                svc.studio_pin_remote_artifact(art)?;
                format!("Pinned Hugging Face metadata for '{name}'. Model files are not installed.")
            }
            Self::RemoveImported(id) => {
                if svc.studio_remove_imported_model(&id)? {
                    format!("Removed imported pin '{id}'. The original files stay on disk.")
                } else {
                    format!("Imported pin '{id}' was already removed.")
                }
            }
            Self::RemovePinned(id) => {
                if svc.studio_remove_pinned_artifact(&id)? {
                    "Removed pinned model metadata.".into()
                } else {
                    "Pinned model metadata was already removed.".into()
                }
            }
        })
    }
}

enum HfLookup {
    Inspect,
    Search,
}

impl HfLookup {
    fn slots<'a>(
        &self,
        s: &'a mut LocalUiState,
    ) -> (&'a mut u64, &'a mut bool, &'a mut Option<StudioTaskAbort>) {
        match self {
            Self::Inspect => (
                &mut s.studio_inspect_gen,
                &mut s.studio_inspecting,
                &mut s.studio_inspect_abort,
            ),
            Self::Search => (
                &mut s.studio_search_gen,
                &mut s.studio_searching,
                &mut s.studio_search_abort,
            ),
        }
    }
}

impl WorkspaceWindow {
    pub(super) fn spawn_model_job<T: Send + 'static>(
        &self,
        generation: fn(&mut LocalUiState) -> &mut u64,
        prepare: impl FnOnce(&mut LocalUiState),
        work: impl FnOnce(&DesktopService) -> T + Send + 'static,
        apply: impl FnOnce(&mut LocalUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let ent = local_ui_entity(&self.window_id, cx);
        let expected = ent.update(cx, |s, cx| {
            let slot = generation(s);
            *slot = slot.saturating_add(1);
            let expected = *slot;
            prepare(s);
            cx.notify();
            expected
        });
        let svc = self.service.clone();
        Self::run_model_job(
            &ent,
            (generation, expected),
            move || work(&svc),
            move |s, result| {
                apply(s, result);
                false
            },
            cx,
        );
    }

    /// The result handler requests a Chat picker refresh only when the installed models changed.
    fn run_model_job<T: Send + 'static>(
        ent: &Entity<LocalUiState>,
        (generation, expected): (fn(&mut LocalUiState) -> &mut u64, u64),
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut LocalUiState, T) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            let refresh = weak_ent
                .update(cx, |s, cx| {
                    if *generation(s) != expected {
                        return false;
                    }
                    let refresh = apply(s, result);
                    cx.notify();
                    refresh
                })
                .unwrap_or(false);
            notify_models(&weak, refresh, cx);
        })
        .detach();
    }

    fn update_inference_policy_async(
        &self,
        mutate: impl FnOnce(&mut LocalInferencePolicy) + Send + 'static,
        success_notice: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let notice = success_notice.into();
        self.spawn_model_job(
            |s| &mut s.inference_policy_gen,
            |_| {},
            move |svc| svc.update_local_inference_policy(mutate),
            move |s, res| match res {
                Ok(saved) => {
                    apply_inference_policy_to_ui(s, &saved);
                    s.status_notice = Some(notice);
                }
                Err(err) => {
                    s.status_notice = Some(format!("Could not save local inference policy: {err}"));
                }
            },
            cx,
        );
    }

    fn run_kv_cache_job<T: Send + 'static>(
        &self,
        pending: &'static str,
        work: impl FnOnce(&DesktopService) -> T + Send + 'static,
        result: impl FnOnce(T, KvCacheRuntimeSnapshot) -> (KvCacheRuntimeSnapshot, String) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_model_job(
            |s| &mut s.kv_cache_gen,
            |s| {
                s.kv_cache_busy = true;
                s.status_notice = Some(pending.into());
            },
            move |svc| (work(svc), svc.kv_cache_snapshot()),
            move |s, (outcome, snap)| {
                s.kv_cache_busy = false;
                let (snapshot, notice) = result(outcome, snap);
                apply_kv_snapshot_to_ui(s, snapshot);
                s.status_notice = Some(notice);
            },
            cx,
        );
    }

    fn trigger_kv_cache_mode_toggle(&mut self, persist: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self.set_local_status_notice(
                "Unlock Cloak before changing KV cache sealing mode.".into(),
                cx,
            );
        }
        self.run_kv_cache_job(
            pick(
                persist,
                "Activating sealed encrypted KV cache key…",
                "Switching KV cache to ephemeral session key and shredding sealed key…",
            ),
            move |svc| svc.kv_cache_set_sealed_persist(persist),
            |res, snap| {
                let active = snap.active_mode.label();
                let key_gen = snap.session_key_generation;
                let notice = match res {
                    Ok(_) => format!(
                        "Encrypted KV cache active mode confirmed: {active} (key gen {key_gen})."
                    ),
                    Err(err) => format!(
                        "KV cache mode update did not complete (active mode remains {active}): {err}"
                    ),
                };
                (snap, notice)
            },
            cx,
        );
    }

    pub(crate) fn trigger_kv_cache_shred_async(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            return;
        }
        self.run_kv_cache_job(
            "Shredding encrypted KV cache blobs off UI thread…",
            DesktopService::kv_cache_shred_all,
            |res, snap| match res {
                Ok(shred) => {
                    let key_gen = shred.snapshot.session_key_generation;
                    let report = shred.report;
                    let notice = if report.failed == 0 {
                        format!(
                            "Shredded encrypted KV cache ({}) and rotated session key \
                             (gen {key_gen}; 0 entries remaining).",
                            human_plural(report.removed, "disk blob", "disk blobs")
                        )
                    } else {
                        format!(
                            "KV cache shred incomplete: removed {}, failed {} ({} / {} \
                             still on disk). Live key rotated to ephemeral (gen {key_gen}). \
                             Error: {}",
                            report.removed,
                            report.failed,
                            human_plural(report.remaining_entries, "entry", "entries"),
                            format_bytes(report.remaining_bytes),
                            report.first_error.as_deref().unwrap_or("I/O error"),
                        )
                    };
                    (shred.snapshot, notice)
                }
                Err(err) => (snap, format!("KV cache shred failed: {err}")),
            },
            cx,
        );
    }

    pub(super) fn prompt_local_path(
        title: &'static str,
        directory: bool,
        window: &Window,
        cx: &mut Context<Self>,
        picked: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let handle = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |weak, cx| {
            let paths = rx.await.ok().and_then(|r| r.ok()).flatten();
            let Some(path) = paths.and_then(|mut paths| paths.pop()) else {
                return;
            };
            let _ = handle.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |this, cx| picked(this, path, window, cx));
            });
        })
        .detach();
    }

    fn prompt_and_inspect_local_model(
        &mut self,
        is_mlx: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let Some(svc_gen) = self.model_service_generation() else {
            return;
        };
        let prompt_title = pick(
            is_mlx,
            "Choose an Apple Silicon MLX Snapshot Folder",
            "Choose a Local GGUF Model File",
        );
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let (path_input, inspect_gen) = ui_ent.update(cx, |st, _| {
            st.studio_inspect_gen = st.studio_inspect_gen.saturating_add(1);
            (st.studio_local_path_input.clone(), st.studio_inspect_gen)
        });
        Self::prompt_local_path(
            prompt_title,
            is_mlx,
            window,
            cx,
            move |this, path, window, cx| {
                let st = local_ui_entity(&this.window_id, cx).read(cx);
                let allowed = this.model_service_generation() == Some(svc_gen)
                    && st.studio_inspect_gen == inspect_gen
                    && st.studio_format_mlx == is_mlx
                    && !this.is_any_break_ui_active(cx);
                if !allowed {
                    return;
                }
                if let Some(inp) = path_input {
                    let display = path.to_string_lossy().into_owned();
                    inp.update(cx, |st, cx| st.set_value(display, window, cx));
                }
                this.trigger_studio_inspect_local_path(path, is_mlx, cx);
            },
        );
    }

    fn trigger_studio_inspect_local_path(
        &self,
        path: PathBuf,
        is_mlx: bool,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked {
            return;
        }
        if path.as_os_str().is_empty() {
            return self.update_local_ui(cx, |s| {
                s.studio_error = Some(
                    "Choose a local .gguf file or MLX folder, or paste its full path first.".into(),
                );
            });
        }
        self.spawn_model_job(
            |s| &mut s.studio_inspect_gen,
            |s| {
                if let Some(ab) = s.studio_inspect_abort.take() {
                    ab.abort_now();
                }
                s.studio_inspecting = true;
                s.studio_error = None;
                s.studio_local_artifact = None;
            },
            move |svc| svc.studio_inspect_local_model(&path, is_mlx),
            |s, res| {
                s.studio_inspecting = false;
                match res {
                    Ok(art) => {
                        s.studio_error = None;
                        s.status_notice = Some(format!(
                            "Inspected {} ({}) offline — review compatibility and click Import & \
                             Pin to add to Local Models.",
                            art.display_name,
                            art.compatibility.label()
                        ));
                        s.studio_local_artifact = Some(art);
                    }
                    Err(err) => s.studio_error = Some(err),
                }
            },
            cx,
        );
    }

    fn edit_studio_pins(&mut self, edit: StudioPinEdit, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return self
                .set_local_status_notice("Unlock Cloak to change pinned models.".into(), cx);
        }
        self.spawn_model_job(
            |s| &mut s.studio_import_gen,
            |s| {
                s.studio_importing = true;
                s.studio_error = None;
                s.status_notice = None;
            },
            move |svc| {
                let result = edit.apply(svc);
                (
                    result,
                    svc.studio_list_imported_models(),
                    svc.studio_list_pinned_artifacts(),
                )
            },
            |s, (result, imported, pinned)| {
                s.studio_importing = false;
                s.studio_imported_models = imported;
                s.studio_pinned_store = pinned;
                s.status_notice = Some(result.unwrap_or_else(|err| {
                    s.studio_error = Some(err.clone());
                    err
                }));
            },
            cx,
        );
    }

    fn studio_hf_allowed(&self, cx: &mut Context<Self>) -> bool {
        let sess = self.session.read(cx);
        if sess.locked {
            return false;
        }
        if !direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced) {
            let msg = blocked_download_reason(sess.security_profile, sess.offline_session_enforced);
            self.update_local_ui(cx, |s| s.studio_error = Some(msg));
            return false;
        }
        true
    }

    fn build_hf_inspect_config(&self, cx: &App) -> HfInspectConfig {
        let sess = self.session.read(cx).clone();
        let data_dir = self.service.data_dir();
        HfInspectConfig {
            security_profile: sess.security_profile,
            offline_session_enforced: sess.offline_session_enforced,
            host_ram_bytes: detect_system_memory_gib()
                .unwrap_or(16)
                .saturating_mul(1_073_741_824),
            host_free_disk_bytes: available_volume_bytes(&data_dir),
            is_apple_silicon: is_apple_silicon_host(),
            ..HfInspectConfig::default()
        }
    }

    fn run_hf_lookup<T: Send + 'static>(
        &self,
        lookup: HfLookup,
        work: impl Future<Output = Result<T, StudioError>> + Send + 'static,
        apply: impl FnOnce(&mut LocalUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.service.runtime_bridge().spawn(work);
        let abort = job.abort_handle();
        let ent = local_ui_entity(&self.window_id, cx);
        let expected = ent.update(cx, |s, cx| {
            s.studio_error = None;
            let (generation, busy, slot) = lookup.slots(s);
            if let Some(prev) = slot.replace(StudioTaskAbort::new(move || abort.abort())) {
                prev.abort_now();
            }
            *generation = generation.saturating_add(1);
            *busy = true;
            cx.notify();
            *generation
        });
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak, cx| {
            let outcome = job.await;
            let _ = weak_ent.update(cx, |s, cx| {
                let (generation, busy, slot) = lookup.slots(s);
                if *generation != expected {
                    return;
                }
                if let Some(ab) = slot.take() {
                    ab.disarm();
                }
                *busy = false;
                s.studio_error = match outcome {
                    Ok(Ok(value)) => {
                        apply(s, value);
                        None
                    }
                    Ok(Err(err)) => Some(err.to_string()),
                    Err(_) => Some(match lookup {
                        HfLookup::Inspect => "Hugging Face inspection was interrupted.".into(),
                        HfLookup::Search => "Hugging Face search was interrupted.".into(),
                    }),
                };
                cx.notify();
            });
            let _ = weak.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn trigger_studio_hf_inspect(
        &self,
        repo_raw: String,
        preferred_file: Option<String>,
        is_mlx: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_local_ui(cx, |s| {
            s.studio_hf_selected_candidate = preferred_file.clone();
            s.studio_hf_gguf = None;
            s.studio_hf_mlx = None;
        });
        if !self.studio_hf_allowed(cx) {
            return;
        }
        let repo_id = match normalize_hf_repo_id(&repo_raw) {
            Ok(id) => id,
            Err(err) => {
                return self.update_local_ui(cx, |s| s.studio_error = Some(err.to_string()));
            }
        };
        let cfg = self.build_hf_inspect_config(cx);
        self.run_hf_lookup(
            HfLookup::Inspect,
            async move {
                if is_mlx {
                    inspect_hf_mlx_repo(&repo_id, &cfg)
                        .await
                        .map(|m| (None, Some(m)))
                } else {
                    let g = inspect_hf_gguf_repo(&repo_id, preferred_file.as_deref(), &cfg).await?;
                    if preferred_file.is_some() && preferred_file != g.selected_candidate_id {
                        return Err(StudioError::InvalidRef(
                            "The selected GGUF variant is no longer available.".into(),
                        ));
                    }
                    Ok((Some(g), None))
                }
            },
            |s, (gguf, mlx)| {
                if let Some(ref g) = gguf {
                    s.studio_hf_selected_candidate = g.selected_candidate_id.clone();
                }
                s.studio_hf_gguf = gguf;
                s.studio_hf_mlx = mlx;
            },
            cx,
        );
    }

    fn trigger_studio_hf_search(&self, query: String, is_mlx: bool, cx: &mut Context<Self>) {
        if !self.studio_hf_allowed(cx) {
            return;
        }
        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            return self.update_local_ui(cx, |s| {
                s.studio_error = Some("Enter a Hugging Face search query first.".into());
            });
        }
        let cfg = self.build_hf_inspect_config(cx);
        self.run_hf_lookup(
            HfLookup::Search,
            async move {
                if is_mlx {
                    search_hf_mlx_repos(&trimmed, 8, &cfg).await
                } else {
                    search_hf_gguf_repos(&trimmed, 8, &cfg).await
                }
            },
            |s, resp| s.studio_hf_search = Some(resp),
            cx,
        );
    }

    fn set_studio_format_mlx(&self, is_mlx: bool, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            if s.studio_format_mlx == is_mlx {
                return;
            }
            s.studio_format_mlx = is_mlx;
            for lookup in [HfLookup::Inspect, HfLookup::Search] {
                let (generation, busy, slot) = lookup.slots(s);
                if let Some(ab) = slot.take() {
                    ab.abort_now();
                }
                *generation = generation.saturating_add(1);
                *busy = false;
            }
            s.studio_local_artifact = None;
            s.studio_hf_gguf = None;
            s.studio_hf_mlx = None;
            s.studio_hf_selected_candidate = None;
            s.studio_hf_search = None;
            s.studio_error = None;
        });
    }

    fn render_studio_inspector_panel(
        &self,
        online_ok: bool,
        sess: &crate::state::AppSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let is_mlx = ui.studio_format_mlx;
        let inspecting = ui.studio_inspecting;
        let searching = ui.studio_searching;
        let inspect_disabled = inspecting || sess.locked;
        let import_disabled = ui.studio_importing || sess.locked;
        let cards = StudioCards {
            ui,
            inspect_disabled,
            import_disabled,
        };

        let policy_note = if sess.offline_session_enforced {
            "Offline Session is on. Local GGUF / MLX inspection & import work 100% offline; \
             Hugging Face lookups are blocked."
        } else if sess.security_profile == SecurityProfile::LocalOnly {
            "Local only enforces zero external egress. Import a local GGUF file or MLX folder \
             offline, or switch to Private cloud for bounded Hugging Face Range lookups."
        } else if sess.security_profile == SecurityProfile::AnonCloud {
            "Hugging Face lookups use direct HTTPS and are paused in Anonymous cloud. Import \
             locally offline or switch to Private cloud."
        } else {
            "Direct HTTPS bounded Range lookup to huggingface.co. Chat prompts are never sent \
             and inspection stays independent of the active Chat conversation."
        };

        let format_choice = |id: &'static str, label: &'static str, mlx| {
            choice_btn(
                id,
                label,
                is_mlx == mlx,
                cx.listener(move |this, _, _, cx| {
                    this.set_studio_format_mlx(mlx, cx);
                }),
            )
        };
        let inspect_bar =
            |bar_id: &'static str,
             button_id: &'static str,
             input: &Option<Entity<InputState>>,
             label: &'static str,
             disabled,
             action: fn(&Self, String, bool, &mut Context<Self>)| {
                let field = input.clone();
                let submit = cx.listener(move |this, _, _, cx| {
                    let raw = read_input_trimmed(&field, cx);
                    action(this, raw, is_mlx, cx);
                });
                input_bar(
                    bar_id,
                    input.as_ref(),
                    btn(button_id, label, Btn::Ghost, disabled, submit),
                )
            };

        col()
            .child(grouped_rows(
                "studio-inspector-group",
                [
                    row_sub(
                        "Model Format & Offline Inspection",
                        "Inspect a local GGUF file or Apple Silicon MLX folder offline, review \
                         compatibility and RAM fit, then explicitly import/pin.",
                        wrap_bar()
                            .gap_1()
                            .child(format_choice("studio-fmt-gguf", "GGUF", false))
                            .child(format_choice("studio-fmt-mlx", "Apple Silicon MLX", true))
                            .child(btn(
                                "studio-import-local-gguf",
                                pick(
                                    inspecting,
                                    "Inspecting…",
                                    pick(is_mlx, "Choose MLX Folder…", "Inspect Local GGUF…"),
                                ),
                                Btn::Primary,
                                inspect_disabled,
                                cx.listener(move |this, _, window, cx| {
                                    this.prompt_and_inspect_local_model(is_mlx, window, cx);
                                }),
                            )),
                        cx,
                    ),
                    kv_sub(
                        "Security Boundary & Policy",
                        policy_note,
                        pick(online_ok, "HF Range allowed", "Offline import only"),
                        cx,
                    ),
                ],
                cx,
            ))
            .child(inspect_bar(
                "studio-local-path-bar",
                "studio-inspect-path-btn",
                &ui.studio_local_path_input,
                pick(inspecting, "Inspecting…", "Inspect Path"),
                inspect_disabled,
                |this, raw, mlx, cx| {
                    this.trigger_studio_inspect_local_path(expand_user_local_path(&raw), mlx, cx)
                },
            ))
            .child(inspect_bar(
                "studio-hf-repo-bar",
                "studio-hf-inspect-btn",
                &ui.studio_hf_repo_input,
                pick(inspecting, "Inspecting…", "Inspect HF Repo"),
                inspect_disabled || !online_ok,
                |this, raw, mlx, cx| this.trigger_studio_hf_inspect(raw, None, mlx, cx),
            ))
            .child(inspect_bar(
                "studio-hf-search-bar",
                "studio-hf-search-btn",
                &ui.studio_hf_search_input,
                pick(searching, "Searching…", "Search HF"),
                searching || !online_ok || sess.locked,
                Self::trigger_studio_hf_search,
            ))
            .when_some(ui.studio_error.clone(), |el, msg| {
                el.child(banner(NoticeTone::ErrorRed, "Model Studio", msg, cx))
            })
            .children(
                ui.studio_local_artifact
                    .as_ref()
                    .map(|art| cards.local_preview(art, cx)),
            )
            .children(
                ui.studio_hf_search
                    .as_ref()
                    .map(|resp| cards.search_results(resp, cx)),
            )
            .children(ui.studio_hf_gguf.as_ref().map(|g| {
                cards.hf_preview(
                    (&g.repo_id, &g.commit_sha, &g.privacy_notice),
                    &g.compatibility,
                    g.gated_notice.clone(),
                    g.selected_artifact.as_ref(),
                    Some(g),
                    cx,
                )
            }))
            .children(ui.studio_hf_mlx.as_ref().map(|m| {
                cards.hf_preview(
                    (&m.repo_id, &m.commit_sha, &m.privacy_notice),
                    &m.compatibility,
                    m.gated_notice.clone(),
                    m.artifact.as_ref(),
                    None,
                    cx,
                )
            }))
            .children(cards.saved_pins(cx))
            .into_any_element()
    }
}

struct StudioCards<'a> {
    ui: &'a LocalUiState,
    inspect_disabled: bool,
    import_disabled: bool,
}

impl StudioCards<'_> {
    fn pin_button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        kind: Btn,
        edit: StudioPinEdit,
        allowed: bool,
        cx: &Context<WorkspaceWindow>,
    ) -> Button {
        btn(
            id,
            label,
            kind,
            self.import_disabled || !allowed,
            cx.listener(move |this, _, _, cx| this.edit_studio_pins(edit.clone(), cx)),
        )
    }

    fn local_preview(&self, art: &ModelArtifact, cx: &Context<WorkspaceWindow>) -> Stateful<Div> {
        let path = match &art.provenance {
            ArtifactProvenance::LocalFile { path } => path,
            ArtifactProvenance::HuggingFace { repo_id, .. } => repo_id,
        };
        let header = model_card(
            "studio-local-inspection-preview",
            format!("Local Inspection Preview · {}", art.display_name),
            middle_truncate(path, 72),
            cx,
        );
        let actions = btn_pair(
            self.pin_button(
                "studio-local-import-pin-btn",
                pick(
                    self.import_disabled,
                    "Importing…",
                    "Import & Pin to Local Models",
                ),
                Btn::Primary,
                StudioPinEdit::Import(art.clone()),
                art.compatibility.is_installable(),
                cx,
            ),
            act_btn(
                "studio-local-clear-preview",
                "Dismiss",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.update_local_ui(cx, |s| s.studio_local_artifact = None)
                }),
            ),
        );
        inspection_card(header, &art.compatibility, actions, None, cx)
            .child(render_artifact_summary_lines(art, cx))
    }

    fn search_results(
        &self,
        resp: &HfSearchResponse,
        cx: &Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let is_mlx = self.ui.studio_format_mlx;
        let hits = &resp.hits;
        model_card(
            "studio-hf-search-results",
            format!(
                "Hugging Face {} Results ({})",
                pick(is_mlx, "MLX", "GGUF"),
                hits.len()
            ),
            resp.privacy_notice.clone(),
            cx,
        )
        .when(hits.is_empty(), |el| {
            el.child(quiet_value("No matching repositories found.", cx))
        })
        .children(hits.iter().take(8).enumerate().map(|(ix, hit)| {
            let repo = hit.repo_id.clone();
            let repo_input = self.ui.studio_hf_repo_input.clone();
            let gated_note = pick(hit.gated, " · Gated", "");
            row_sub(
                middle_truncate(&hit.repo_id, 56),
                format!(
                    "{} downloads · {} likes{gated_note}",
                    format_thousands(hit.downloads),
                    format_thousands(hit.likes)
                ),
                btn(
                    format!("studio-hf-hit-inspect-{ix}"),
                    "Inspect",
                    Btn::Ghost,
                    self.inspect_disabled,
                    cx.listener(move |this, _, window, cx| {
                        if let Some(inp) = repo_input.as_ref() {
                            inp.update(cx, |st, cx| st.set_value(repo.clone(), window, cx));
                        }
                        this.trigger_studio_hf_inspect(repo.clone(), None, is_mlx, cx);
                    }),
                ),
                cx,
            )
        }))
    }

    fn gguf_choices(&self, insp: &HfRepoInspection, cx: &Context<WorkspaceWindow>) -> Div {
        let current_id = self
            .ui
            .studio_hf_selected_candidate
            .as_deref()
            .or(insp.selected_candidate_id.as_deref())
            .or_else(|| insp.candidates.first().map(|c| c.id.as_str()));
        let buttons = insp
            .candidates
            .iter()
            .take(10)
            .enumerate()
            .map(|(ix, cand)| {
                let repo = insp.repo_id.clone();
                let cid = cand.id.clone();
                let size = cand
                    .total_bytes_known
                    .map(|b| format!(" · {}", format_bytes(b)))
                    .unwrap_or_default();
                let selected = current_id == Some(cid.as_str());
                btn(
                    format!("studio-hf-cand-{ix}"),
                    format!("{}{size}", cand.quant_label),
                    active_button_style(selected),
                    self.inspect_disabled,
                    cx.listener(move |this, _, _, cx| {
                        this.trigger_studio_hf_inspect(repo.clone(), Some(cid.clone()), false, cx)
                    }),
                )
            });
        wrap_bar().gap_1().children(buttons)
    }

    fn hf_preview(
        &self,
        (repo, commit, privacy): (&str, &str, &str),
        verdict: &CompatibilityVerdict,
        gated: Option<String>,
        artifact: Option<&ModelArtifact>,
        gguf: Option<&HfRepoInspection>,
        cx: &Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let mlx = gguf.is_none();
        let format = pick(mlx, "MLX", "GGUF");
        let prefix = pick(mlx, "studio-hf-mlx", "studio-hf-gguf");
        let pin = artifact.map(|art| {
            self.pin_button(
                pick(mlx, "studio-hf-mlx-pin-btn", "studio-hf-pin-meta-btn"),
                pick(self.import_disabled, "Pinning…", "Pin HF Metadata"),
                Btn::Primary,
                StudioPinEdit::Pin(art.clone()),
                verdict.is_installable()
                    && !self.inspect_disabled
                    && gguf.is_none_or(|g| {
                        g.selected_candidate_id == self.ui.studio_hf_selected_candidate
                            && g.candidates.iter().any(|candidate| {
                                Some(&candidate.id) == g.selected_candidate_id.as_ref()
                                    && candidate.files == art.files
                            })
                    }),
                cx,
            )
        });
        let dismiss = act_btn(
            format!("{prefix}-dismiss"),
            "Dismiss",
            Btn::Ghost,
            cx.listener(move |this, _, _, cx| {
                this.update_local_ui(cx, |s| {
                    if mlx {
                        s.studio_hf_mlx = None;
                    } else {
                        s.studio_hf_gguf = None;
                    }
                })
            }),
        );
        let header = model_card(
            format!("{prefix}-card"),
            format!("HF {format} Inspection · {repo}"),
            format!("Commit {commit:.12} · {privacy}"),
            cx,
        );
        let actions = row_wrap().children(pin).child(dismiss);
        inspection_card(header, verdict, actions, gated, cx)
            .when_some(gguf.and_then(|g| g.inspect_stats), |card, stats| {
                card.child(quiet_value(
                    format!(
                        "Bounded HTTP Range: {} · {} fetched",
                        human_plural(stats.requests_used, "request", "requests"),
                        format_bytes(stats.bytes_fetched)
                    ),
                    cx,
                ))
            })
            .when_some(
                gguf.filter(|g| g.filtered_auxiliary_gguf_count > 0),
                |card, g| {
                    card.child(quiet_value(
                        format!(
                            "Excluded {} (calibration / draft sidecars)",
                            human_plural(
                                g.filtered_auxiliary_gguf_count,
                                "auxiliary GGUF",
                                "auxiliary GGUFs"
                            )
                        ),
                        cx,
                    ))
                },
            )
            .when_some(gguf.filter(|g| g.candidates.len() > 1), |card, g| {
                card.child(quiet_value("Choose GGUF variant to inspect:", cx))
                    .child(self.gguf_choices(g, cx))
            })
            .children(artifact.map(|art| render_artifact_summary_lines(art, cx)))
    }

    fn saved_pins(&self, cx: &Context<WorkspaceWindow>) -> Vec<Stateful<Div>> {
        let models = &self.ui.studio_imported_models;
        let artifacts: Vec<_> = self
            .ui
            .studio_pinned_store
            .artifacts
            .iter()
            .filter(|a| {
                !models
                    .iter()
                    .any(|m| m.artifact_id.as_deref() == Some(a.artifact_id.as_str()))
            })
            .collect();
        let mut cards = Vec::new();
        if !models.is_empty() {
            let card = model_card(
                "studio-imported-models-card",
                format!("Persisted Imported Local Models ({})", models.len()),
                "Saved to <data_dir>/imported-local-models.json (0600) so they survive restart.",
                cx,
            );
            cards.push(
                card.children(
                    models
                        .iter()
                        .enumerate()
                        .map(|(ix, m)| self.imported_row(ix, m, cx)),
                ),
            );
        }
        if !artifacts.is_empty() {
            let card = model_card(
                "studio-pinned-meta-card",
                format!("Pinned Model Metadata ({})", artifacts.len()),
                "Stored in <data_dir>/local-model-pins.json.",
                cx,
            );
            cards.push(
                card.children(artifacts.into_iter().enumerate().map(|(ix, art)| {
                    row_sub(
                        format!("{} · {}", art.display_name, art.compatibility.label()),
                        format!("{} · {}", art.badge_text, art.resource_estimate.fit_summary),
                        self.pin_button(
                            format!("studio-remove-pin-{ix}"),
                            "Remove",
                            Btn::Ghost,
                            StudioPinEdit::RemovePinned(art.artifact_id.clone()),
                            true,
                            cx,
                        ),
                        cx,
                    )
                })),
            );
        }
        cards
    }

    fn imported_row(
        &self,
        ix: usize,
        m: &PersistedImportedModel,
        cx: &Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let quant = m.quant_label.as_deref().unwrap_or(&m.format);
        let ctx = m
            .context_length
            .map(|c| format!(" · {} ctx", format_thousands(c as u64)))
            .unwrap_or_default();
        card_box(format!("studio-imported-row-{ix}"), cx)
            .child(row_sub(
                format!("{} · {}", m.display_name, m.compatibility),
                format!(
                    "{quant}{ctx} · {} · {}",
                    format_bytes(m.total_bytes),
                    middle_truncate(&m.path, 58)
                ),
                self.pin_button(
                    format!("studio-remove-imported-{ix}"),
                    "Remove Pin",
                    Btn::Danger,
                    StudioPinEdit::RemoveImported(m.model_id.clone()),
                    true,
                    cx,
                ),
                cx,
            ))
            .child(selectable_mono(
                format!("studio-imported-id-{ix}"),
                format!("id={} · imported {}", m.model_id, m.imported_at),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use crate::spheres::local::model_download::ModelDownloadRequest;
    use crate::spheres::local::state::local_ui_entity;
    use crate::state::CloakSphere;
    use crate::workspace::WorkspaceWindow;
    use cloak_core::models::{CatalogModelSpec, ModelFileSpec, ModelRole};
    use cloak_core::security_profile::SecurityProfile;
    use cloak_desktop_service::{DesktopService, LifecycleEvent};
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext, Window};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    const TEST_CHUNK: &[u8] = b"cloak-desktop-live-model-download-test-payload-";
    const TEST_REPEATS: usize = 512;
    const TEST_PAYLOAD_SHA256: &str =
        "91628db8b8b53697cb7618e0cc2f3402dd1cd93b7146fa8a4478f4f573194a6c";

    fn open_test_workspace(
        cx: &mut TestAppContext,
        svc: DesktopService,
    ) -> (VisualTestContext, Entity<WorkspaceWindow>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
        });
        let mut holder: Option<Entity<WorkspaceWindow>> = None;
        let window = cx.add_window(|window: &mut Window, cx| {
            let view = cx.new(|cx| WorkspaceWindow::new(svc, "models-test-win", window, cx));
            holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.update(|window, cx| {
            window.render_frame(cx);
        });
        (vcx, holder.expect("view initialized"))
    }

    fn make_test_spec(id: &str, size: u64, sha256: &str) -> CatalogModelSpec {
        CatalogModelSpec {
            id: id.into(),
            manifest_name: id.into(),
            display_name: "Loopback Verified Test Model".into(),
            role: ModelRole::FastSmall,
            role_title: "Fast & small".into(),
            catalog_category: Default::default(),
            summary: "Test model".into(),
            repo: "regents/test-model".into(),
            revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
            license: "mit".into(),
            declared_license: Some("mit".into()),
            engine: "llama.cpp".into(),
            is_gguf: true,
            has_mmproj: false,
            total_bytes: size,
            memory_gib: 1.0,
            context_tokens: 4096,
            files: vec![ModelFileSpec {
                path: "weights.gguf".into(),
                remote_path: "weights.gguf".into(),
                source_repo: "regents/test-model".into(),
                source_revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
                size,
                sha256: sha256.into(),
            }],
            unfiltered_lora: None,
            min_engine_build: None,
            drafters: Vec::new(),
        }
    }

    fn spawn_loopback_server(
        payload: Vec<u8>,
        chunk_delay: Option<Duration>,
        hang_headers: bool,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        listener.set_nonblocking(true).expect("nonblocking");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let body = payload.clone();
                        let stop_conn = Arc::clone(&stop_bg);
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut buf = [0u8; 1024];
                            let _ = stream.read(&mut buf);
                            if hang_headers {
                                while !stop_conn.load(Ordering::Relaxed) {
                                    std::thread::sleep(Duration::from_millis(20));
                                }
                                return;
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(hdr.as_bytes()).is_err() {
                                return;
                            }
                            if let Some(delay) = chunk_delay {
                                for chunk in body.chunks(256) {
                                    if stop_conn.load(Ordering::Relaxed)
                                        || stream.write_all(chunk).is_err()
                                    {
                                        return;
                                    }
                                    let _ = stream.flush();
                                    std::thread::sleep(delay);
                                }
                            } else {
                                let _ = stream.write_all(&body);
                                let _ = stream.flush();
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), hits, stop)
    }

    fn read_local_ui<R>(
        vcx: &mut VisualTestContext,
        f: impl FnOnce(&crate::spheres::local::state::LocalUiState) -> R,
    ) -> R {
        vcx.update(|_, cx| {
            let ui = local_ui_entity("models-test-win", cx);
            f(ui.read(cx))
        })
    }

    fn wait_until<F>(vcx: &mut VisualTestContext, timeout: Duration, mut pred: F) -> bool
    where
        F: FnMut(&mut VisualTestContext) -> bool,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            vcx.run_until_parked();
            if pred(vcx) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
            vcx.background_executor
                .advance_clock(Duration::from_millis(50));
        }
        vcx.run_until_parked();
        pred(vcx)
    }

    #[gpui_kit::test]
    fn model_download_click_never_fakes_success_when_blocked_or_unpinned(cx: &mut TestAppContext) {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let (mut vcx, view) = open_test_workspace(cx, svc.clone());

        // 1. Default LocalOnly mode: clicking Download MUST block with zero active download.
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.handle_model_download_click("smollm2-360m-instruct", "SmolLM2 360M", cx);
            });
            window.render_frame(cx);
        });
        let (active_none, notice) = read_local_ui(&mut vcx, |s| {
            (s.active_download.is_none(), s.status_notice.clone())
        });
        assert!(active_none);
        let msg = notice.expect("blocked notice");
        assert!(msg.contains("Local only"));
        assert!(!msg.contains("Started verified SHA-256 download"));

        // 2. Switch to PrivateCloud and click an unpinned preview model:
        //    MUST NOT set active_download or fake a started download!
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.refresh_all_stores(cx);
                v.handle_model_download_click(
                    "unpinned-manual-preview",
                    "Unpinned Manual Preview Model",
                    cx,
                );
            });
            window.render_frame(cx);
        });
        let (active_none2, notice2) = read_local_ui(&mut vcx, |s| {
            (s.active_download.is_none(), s.status_notice.clone())
        });
        assert!(active_none2);
        let msg2 = notice2.expect("unpinned notice");
        assert!(msg2.contains("no network bytes downloaded"));
        assert!(!msg2.contains("Started verified SHA-256 download"));
    }

    #[gpui_kit::test]
    fn real_model_download_streams_verifies_sha256_and_records_installed_status(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let (mut vcx, view) = open_test_workspace(cx, svc);

        let payload = TEST_CHUNK.repeat(TEST_REPEATS);
        let (base_url, hits, stop) = spawn_loopback_server(payload.clone(), None, false);
        let spec = make_test_spec("gpui-live-model", payload.len() as u64, TEST_PAYLOAD_SHA256);

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let models_dir = v.local_models_dir();
                let req = ModelDownloadRequest {
                    catalog_key: spec.id.clone(),
                    display_name: spec.display_name.clone(),
                    spec: spec.clone(),
                    models_dir,
                    base_url: base_url.clone(),
                    reuse_roots: Vec::new(),
                    parallel_threshold: u64::MAX,
                    security_profile: SecurityProfile::PrivateCloud,
                    offline_session_enforced: false,
                };
                v.start_model_download_request(req, cx);
            });
            window.render_frame(cx);
        });

        let finished = wait_until(&mut vcx, Duration::from_secs(5), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download.is_none()
                    && s.observed_model_statuses.contains_key("gpui-live-model")
            })
        });
        assert!(finished, "expected real download to complete cleanly");
        assert!(hits.load(Ordering::SeqCst) >= 1);

        let (installed, bytes, notice) = read_local_ui(&mut vcx, |s| {
            let st = s
                .observed_model_statuses
                .get("gpui-live-model")
                .expect("observed status");
            (st.installed, st.installed_bytes, s.status_notice.clone())
        });
        assert!(installed);
        assert_eq!(bytes, payload.len() as u64);
        let notice = notice.expect("completion notice");
        assert!(notice.contains("Installed and verified"));
        assert!(notice.contains("SHA-256 receipt rcpt-"));
        stop.store(true, Ordering::Relaxed);
    }

    #[gpui_kit::test]
    fn real_download_cancel_and_cross_sphere_policy_downgrade_teardown(cx: &mut TestAppContext) {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let (mut vcx, view) = open_test_workspace(cx, svc.clone());

        // Case 1: Mid-stream cooperative cancel via `handle_model_download_click`.
        let payload = TEST_CHUNK.repeat(TEST_REPEATS);
        let (slow_url, _, stop_slow) =
            spawn_loopback_server(payload.clone(), Some(Duration::from_millis(15)), false);
        let spec_cancel = make_test_spec(
            "gpui-cancel-model",
            payload.len() as u64,
            TEST_PAYLOAD_SHA256,
        );

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let req = ModelDownloadRequest {
                    catalog_key: spec_cancel.id.clone(),
                    display_name: spec_cancel.display_name.clone(),
                    spec: spec_cancel.clone(),
                    models_dir: v.local_models_dir(),
                    base_url: slow_url.clone(),
                    reuse_roots: Vec::new(),
                    parallel_threshold: u64::MAX,
                    security_profile: SecurityProfile::PrivateCloud,
                    offline_session_enforced: false,
                };
                v.start_model_download_request(req, cx);
            });
            window.render_frame(cx);
        });

        let got_progress = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download
                    .as_ref()
                    .and_then(|d| d.last_progress.as_ref())
                    .is_some_and(|p| p.overall_bytes_downloaded > 0)
            })
        });
        assert!(got_progress, "expected observed bytes before cancel");

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.handle_model_download_click(
                    "gpui-cancel-model",
                    "Loopback Verified Test Model",
                    cx,
                );
            });
            window.render_frame(cx);
        });

        let cancelled = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download.is_none()
                    && s.observed_model_statuses.contains_key("gpui-cancel-model")
            })
        });
        assert!(cancelled, "expected cooperative cancel to settle cleanly");
        let (has_partials, partial_bytes, notice) = read_local_ui(&mut vcx, |s| {
            let st = s.observed_model_statuses.get("gpui-cancel-model").unwrap();
            (st.has_partials, st.partial_bytes, s.status_notice.clone())
        });
        assert!(has_partials);
        assert!(partial_bytes > 0);
        assert!(
            notice
                .as_deref()
                .is_some_and(|n| n.contains("Cancelled download for"))
        );
        stop_slow.store(true, Ordering::Relaxed);

        // Case 2: Policy downgrade to LocalOnly while viewing Settings sphere MUST immediately
        // tear down & abort an active download via live `session` observer AND refresh saved
        // partial bytes on disk into `observed_model_statuses`!
        let (slow_down_url, _, stop_slow_down) =
            spawn_loopback_server(payload.clone(), Some(Duration::from_millis(15)), false);
        let spec_hang =
            make_test_spec("gpui-hang-model", payload.len() as u64, TEST_PAYLOAD_SHA256);

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let req = ModelDownloadRequest {
                    catalog_key: spec_hang.id.clone(),
                    display_name: spec_hang.display_name.clone(),
                    spec: spec_hang.clone(),
                    models_dir: v.local_models_dir(),
                    base_url: slow_down_url.clone(),
                    reuse_roots: Vec::new(),
                    parallel_threshold: u64::MAX,
                    security_profile: SecurityProfile::PrivateCloud,
                    offline_session_enforced: false,
                };
                v.start_model_download_request(req, cx);
            });
            // Leave Local sphere for Settings while download is in flight.
            window.click("sphere-settings", cx);
            window.render_frame(cx);
        });
        assert_eq!(
            vcx.read(|cx| view.read(cx).active_sphere()),
            CloakSphere::Settings
        );

        let streamed = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download
                    .as_ref()
                    .and_then(|d| d.last_progress.as_ref())
                    .is_some_and(|p| p.overall_bytes_downloaded > 0)
            })
        });
        assert!(
            streamed,
            "expected partial bytes written before policy downgrade"
        );

        let gen_before = read_local_ui(&mut vcx, |s| s.download_gen);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::LocalOnly,
        ));
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| v.refresh_all_stores(cx));
            window.render_frame(cx);
        });

        let (active_after, gen_after, notice_after) = read_local_ui(&mut vcx, |s| {
            (
                s.active_download.is_none(),
                s.download_gen,
                s.status_notice.clone(),
            )
        });
        assert!(
            active_after,
            "policy downgrade must abort active download immediately"
        );
        assert!(
            gen_after > gen_before,
            "download_gen must advance on teardown"
        );
        assert!(
            notice_after
                .as_deref()
                .is_some_and(|n| n.contains("Privacy mode tightened"))
        );
        let partials_refreshed = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.observed_model_statuses
                    .get("gpui-hang-model")
                    .is_some_and(|st| st.has_partials && st.partial_bytes > 0)
            })
        });
        assert!(
            partials_refreshed,
            "policy downgrade must asynchronously refresh aborted model's partial bytes on disk"
        );
        stop_slow_down.store(true, Ordering::Relaxed);
    }

    #[gpui_kit::test]
    fn real_download_checksum_mismatch_and_hung_connect_cancel_watchdog(cx: &mut TestAppContext) {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let (mut vcx, view) = open_test_workspace(cx, svc);

        // 1. Tampered payload fails SHA-256 verification honestly and leaves installed=false.
        let payload = TEST_CHUNK.repeat(TEST_REPEATS);
        let (ok_url, _, stop_ok) = spawn_loopback_server(payload.clone(), None, false);
        let bad_spec = make_test_spec("gpui-bad-sha", payload.len() as u64, &"0".repeat(64));

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let req = ModelDownloadRequest {
                    catalog_key: bad_spec.id.clone(),
                    display_name: bad_spec.display_name.clone(),
                    spec: bad_spec.clone(),
                    models_dir: v.local_models_dir(),
                    base_url: ok_url.clone(),
                    reuse_roots: Vec::new(),
                    parallel_threshold: u64::MAX,
                    security_profile: SecurityProfile::PrivateCloud,
                    offline_session_enforced: false,
                };
                v.start_model_download_request(req, cx);
            });
            window.render_frame(cx);
        });

        let failed = wait_until(&mut vcx, Duration::from_secs(5), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download.is_none()
                    && s.observed_model_statuses.contains_key("gpui-bad-sha")
            })
        });
        assert!(failed, "expected checksum mismatch to finish with Failed");
        let (installed, notice) = read_local_ui(&mut vcx, |s| {
            (
                s.observed_model_statuses["gpui-bad-sha"].installed,
                s.status_notice.clone(),
            )
        });
        assert!(!installed);
        assert!(
            notice
                .as_deref()
                .is_some_and(|n| n.contains("Download failed for"))
        );
        stop_ok.store(true, Ordering::Relaxed);

        // 2. Hung connect/headers cancel triggers 500ms watchdog abort cleanly.
        let (hang_url, hang_hits, stop_hang) = spawn_loopback_server(payload.clone(), None, true);
        let hang_spec = make_test_spec(
            "gpui-hung-cancel",
            payload.len() as u64,
            TEST_PAYLOAD_SHA256,
        );

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let req = ModelDownloadRequest {
                    catalog_key: hang_spec.id.clone(),
                    display_name: hang_spec.display_name.clone(),
                    spec: hang_spec.clone(),
                    models_dir: v.local_models_dir(),
                    base_url: hang_url.clone(),
                    reuse_roots: Vec::new(),
                    parallel_threshold: u64::MAX,
                    security_profile: SecurityProfile::PrivateCloud,
                    offline_session_enforced: false,
                };
                v.start_model_download_request(req, cx);
            });
            window.render_frame(cx);
        });
        assert!(wait_until(&mut vcx, Duration::from_secs(2), |_| {
            hang_hits.load(Ordering::SeqCst) >= 1
        }));

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.handle_model_download_click(
                    "gpui-hung-cancel",
                    "Loopback Verified Test Model",
                    cx,
                );
            });
            window.render_frame(cx);
        });
        // Advance GPUI simulated test clock past the 500ms cancel grace watchdog.
        vcx.background_executor
            .advance_clock(Duration::from_millis(600));
        let watchdog_cancelled = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download.is_none()
                    && s.observed_model_statuses.contains_key("gpui-hung-cancel")
            })
        });
        assert!(
            watchdog_cancelled,
            "expected 500ms cancel watchdog to abort hung task"
        );
        let notice2 = read_local_ui(&mut vcx, |s| s.status_notice.clone());
        assert!(
            notice2
                .as_deref()
                .is_some_and(|n| n.contains("Cancelled download for"))
        );
        stop_hang.store(true, Ordering::Relaxed);
    }

    #[gpui_kit::test]
    fn unpinned_manual_import_in_local_only_never_prompts_privacy_downgrade(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let (mut vcx, view) = open_test_workspace(cx, svc);

        // Default profile is LocalOnly. Clicking an unpinned manual-import model MUST NOT tell
        // the user to switch to PrivateCloud (since it can't be downloaded directly there either).
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.handle_model_download_click(
                    "unpinned-manual-preview",
                    "Unpinned Manual Preview Model",
                    cx,
                );
            });
            window.render_frame(cx);
        });
        let (blocked_label, active_none, notice) = read_local_ui(&mut vcx, |s| {
            (
                s.blocked_download_label.clone(),
                s.active_download.is_none(),
                s.status_notice.clone(),
            )
        });
        assert!(active_none);
        assert!(
            blocked_label.is_none(),
            "unpinned manual-import click must not set blocked_download_label"
        );
        let msg = notice.expect("manual-import notice");
        assert!(msg.contains("no network bytes downloaded"));
        assert!(!msg.contains("Switch to Private cloud"));
    }

    #[gpui_kit::test]
    fn model_a_to_b_switch_preserves_a_partials_fences_gen_and_clears_deleted_models(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let (mut vcx, view) = open_test_workspace(cx, svc);

        let payload = TEST_CHUNK.repeat(TEST_REPEATS);
        let (slow_url, _, stop_slow) =
            spawn_loopback_server(payload.clone(), Some(Duration::from_millis(15)), false);
        let (fast_url, _, stop_fast) = spawn_loopback_server(payload.clone(), None, false);
        let spec_a = make_test_spec("gpui-switch-a", payload.len() as u64, TEST_PAYLOAD_SHA256);
        let mut spec_b = make_test_spec("gpui-switch-b", payload.len() as u64, TEST_PAYLOAD_SHA256);
        spec_b.display_name = "Loopback Model B".into();

        // Start Model A and wait for live partial bytes on disk.
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.start_model_download_request(
                    ModelDownloadRequest {
                        catalog_key: spec_a.id.clone(),
                        display_name: spec_a.display_name.clone(),
                        spec: spec_a.clone(),
                        models_dir: v.local_models_dir(),
                        base_url: slow_url.clone(),
                        reuse_roots: Vec::new(),
                        parallel_threshold: u64::MAX,
                        security_profile: SecurityProfile::PrivateCloud,
                        offline_session_enforced: false,
                    },
                    cx,
                );
            });
            window.render_frame(cx);
        });
        assert!(wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download
                    .as_ref()
                    .and_then(|d| d.last_progress.as_ref())
                    .is_some_and(|p| p.overall_bytes_downloaded > 0)
            })
        }));
        let gen_a = read_local_ui(&mut vcx, |s| s.download_gen);

        // Immediately switch mid-stream to Model B: Model A must abort cleanly, its partial bytes
        // must be recorded in `observed_model_statuses`, and Model B must complete verified!
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.start_model_download_request(
                    ModelDownloadRequest {
                        catalog_key: spec_b.id.clone(),
                        display_name: spec_b.display_name.clone(),
                        spec: spec_b.clone(),
                        models_dir: v.local_models_dir(),
                        base_url: fast_url.clone(),
                        reuse_roots: Vec::new(),
                        parallel_threshold: u64::MAX,
                        security_profile: SecurityProfile::PrivateCloud,
                        offline_session_enforced: false,
                    },
                    cx,
                );
            });
            window.render_frame(cx);
        });

        let settled = wait_until(&mut vcx, Duration::from_secs(5), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download.is_none()
                    && s.observed_model_statuses
                        .get("gpui-switch-b")
                        .is_some_and(|st| st.installed)
                    && s.observed_model_statuses
                        .get("gpui-switch-a")
                        .is_some_and(|st| st.has_partials && st.partial_bytes > 0)
            })
        });
        assert!(
            settled,
            "switching A -> B must finish B and keep A's real partial bytes visible"
        );
        let gen_b = read_local_ui(&mut vcx, |s| s.download_gen);
        assert!(gen_b > gen_a);
        stop_slow.store(true, Ordering::Relaxed);
        stop_fast.store(true, Ordering::Relaxed);

        // Externally deleting Model B and calling `refresh_local_models_disk_status` MUST remove
        // the stale installed entry from `observed_model_statuses`.
        let model_b_dir = vcx.read(|cx| view.read(cx).local_models_dir().join("gpui-switch-b"));
        std::fs::remove_dir_all(&model_b_dir).expect("delete model B externally");
        vcx.update(|_, cx| {
            view.update(cx, |v, cx| v.refresh_local_models_disk_status(cx));
        });
        let cleared = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                !s.observed_model_statuses.contains_key("gpui-switch-b")
            })
        });
        assert!(
            cleared,
            "disk refresh must clear externally deleted models instead of keeping stale installed=true"
        );
    }

    #[gpui_kit::test]
    fn window_close_synchronously_aborts_hung_download_and_clears_global_state(
        cx: &mut TestAppContext,
    ) {
        use crate::spheres::local::state::LocalWorkspaceGlobal;

        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let (mut vcx, view) = open_test_workspace(cx, svc);

        // Navigate into Local sphere so `ensure_local_inputs` binds `on_window_closed`.
        vcx.update(|window, cx| {
            window.click("sphere-local", cx);
            window.render_frame(cx);
        });

        let payload = TEST_CHUNK.repeat(TEST_REPEATS);
        let (hang_url, hang_hits, stop_hang) = spawn_loopback_server(payload.clone(), None, true);
        let spec_hang = make_test_spec(
            "gpui-window-close",
            payload.len() as u64,
            TEST_PAYLOAD_SHA256,
        );

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.start_model_download_request(
                    ModelDownloadRequest {
                        catalog_key: spec_hang.id.clone(),
                        display_name: spec_hang.display_name.clone(),
                        spec: spec_hang.clone(),
                        models_dir: v.local_models_dir(),
                        base_url: hang_url.clone(),
                        reuse_roots: Vec::new(),
                        parallel_threshold: u64::MAX,
                        security_profile: SecurityProfile::PrivateCloud,
                        offline_session_enforced: false,
                    },
                    cx,
                );
            });
            window.render_frame(cx);
        });
        assert!(wait_until(&mut vcx, Duration::from_secs(2), |_| {
            hang_hits.load(Ordering::SeqCst) >= 1
        }));

        // Close the window while the hung HTTP download is in flight.
        vcx.update(|window, _| {
            window.remove_window();
        });
        vcx.run_until_parked();

        // Global state for the closed window must be pruned cleanly (with active_download aborted).
        let still_registered = cx.read(|cx| {
            cx.has_global::<LocalWorkspaceGlobal>()
                && cx
                    .global::<LocalWorkspaceGlobal>()
                    .windows
                    .contains_key("models-test-win")
        });
        assert!(
            !still_registered,
            "on_window_closed must prune LocalUiState and abort its active download"
        );
        stop_hang.store(true, Ordering::Relaxed);
    }

    #[gpui_kit::test]
    fn unexpected_worker_disconnect_clears_active_download_and_cancelled_notice_handles_installed_and_multifile(
        cx: &mut TestAppContext,
    ) {
        use super::format_cancelled_download_notice;
        use cloak_core::models::InstalledModelStatus;

        // 1. Verify `format_cancelled_download_notice` never lies when installed or multi-file saved.
        let spec = make_test_spec("notice-check", 2048, TEST_PAYLOAD_SHA256);
        let installed_status = InstalledModelStatus {
            spec: spec.clone(),
            installed: true,
            installed_bytes: 2048,
            partial_bytes: 0,
            has_partials: false,
            weights_path: None,
            mmproj_path: None,
            unfiltered: None,
        };
        let msg_inst = format_cancelled_download_notice("Demo Model", &installed_status);
        assert!(msg_inst.contains("Files are present on disk"));
        assert!(!msg_inst.contains("verified"));
        assert!(!msg_inst.contains("No partial bytes retained"));

        let multifile_between = InstalledModelStatus {
            spec: spec.clone(),
            installed: false,
            installed_bytes: 1024,
            partial_bytes: 0,
            has_partials: false,
            weights_path: None,
            mmproj_path: None,
            unfiltered: None,
        };
        let msg_multi = format_cancelled_download_notice("Demo Model", &multifile_between);
        assert!(msg_multi.contains("Saved 1.0 KB on disk for resume"));

        // 2. Verify level-triggered policy teardown even if `last_online_allowed == false` and
        //    `last_policy_epoch == 0` (init lag regression check), AND unexpected channel disconnect
        //    recovery when a worker task aborts without bumping `download_gen`.
        let dir = TempDir::new().unwrap();
        let svc = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let _ = svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(
            SecurityProfile::PrivateCloud,
        ));
        let _ = svc.handle_lifecycle_event(LifecycleEvent::UnlockWithFreshPresence);
        let (mut vcx, view) = open_test_workspace(cx, svc);

        let payload = TEST_CHUNK.repeat(TEST_REPEATS);
        let (hang_url, hang_hits, stop_hang) = spawn_loopback_server(payload.clone(), None, true);
        let spec_disc =
            make_test_spec("gpui-disconnect", payload.len() as u64, TEST_PAYLOAD_SHA256);

        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.start_model_download_request(
                    ModelDownloadRequest {
                        catalog_key: spec_disc.id.clone(),
                        display_name: spec_disc.display_name.clone(),
                        spec: spec_disc.clone(),
                        models_dir: v.local_models_dir(),
                        base_url: hang_url.clone(),
                        reuse_roots: Vec::new(),
                        parallel_threshold: u64::MAX,
                        security_profile: SecurityProfile::PrivateCloud,
                        offline_session_enforced: false,
                    },
                    cx,
                );
            });
            window.render_frame(cx);
        });
        assert!(wait_until(&mut vcx, Duration::from_secs(2), |_| {
            hang_hits.load(Ordering::SeqCst) >= 1
        }));

        // Simulate unexpected Tokio worker abort WITHOUT bumping `download_gen` or clearing
        // `active_download`: GPUI poller must observe channel close and clear `active_download`!
        vcx.update(|_, cx| {
            let ui = local_ui_entity("models-test-win", cx);
            ui.update(cx, |s, _| {
                if let Some(dl) = s.active_download.as_mut() {
                    dl.cancel_and_abort();
                }
            });
        });
        let recovered = wait_until(&mut vcx, Duration::from_secs(3), |vcx| {
            read_local_ui(vcx, |s| {
                s.active_download.is_none()
                    && s.status_notice
                        .as_deref()
                        .is_some_and(|n| n.contains("stopped unexpectedly"))
            })
        });
        assert!(
            recovered,
            "unexpected channel close must clear active_download instead of sticking forever"
        );

        // Now verify level-triggered `enforce_policy_teardown` with default init values (epoch=0,
        // last_online_allowed=false) still aborts any active download when policy is LocalOnly!
        vcx.update(|_, cx| {
            let ui = local_ui_entity("models-test-win", cx);
            view.update(cx, |v, cx| {
                v.start_model_download_request(
                    ModelDownloadRequest {
                        catalog_key: spec_disc.id.clone(),
                        display_name: spec_disc.display_name.clone(),
                        spec: spec_disc.clone(),
                        models_dir: v.local_models_dir(),
                        base_url: hang_url.clone(),
                        reuse_roots: Vec::new(),
                        parallel_threshold: u64::MAX,
                        security_profile: SecurityProfile::PrivateCloud,
                        offline_session_enforced: false,
                    },
                    cx,
                );
            });
            let aborted = ui.update(cx, |s, _| {
                s.last_online_allowed = false;
                s.last_policy_epoch = 0;
                s.enforce_policy_teardown(0, SecurityProfile::LocalOnly, false)
            });
            assert!(
                aborted.is_some(),
                "level-triggered teardown must abort active_download even when last_online_allowed=false and epoch unchanged"
            );
            assert!(ui.read(cx).active_download.is_none());
        });
        stop_hang.store(true, Ordering::Relaxed);
    }

    #[test]
    fn swarm_catalog_meta_surfaces_packing_v1_1_and_auxiliary_gguf_filter_counts() {
        use super::format_swarm_catalog_row_meta;
        use cloak_desktop_service::domains::model_share::{
            OpenFaceAuditedItem, PACKING_VERSION_V1_0, PACKING_VERSION_V1_1, TrustBadge,
        };

        let base = OpenFaceAuditedItem {
            repo_id: "bartowski/Qwen3-Demo-GGUF".into(),
            repo_type: "model".into(),
            revision: "3ef64303abd01111111111111111111111111111".into(),
            upstream_url: "https://huggingface.co/bartowski/Qwen3-Demo-GGUF".into(),
            license: Some("Apache-2.0".into()),
            total_size_bytes: 4_000_000_000,
            file_count: 5,
            formats: vec!["gguf".into()],
            infohash_v1: "a".repeat(40),
            infohash_v2: "b".repeat(64),
            magnet_uri: String::new(),
            seeder_count: 12,
            tracker_seeders: 12,
            tracker_leechers: 2,
            health: "healthy".into(),
            has_torrent_blob: true,
            locally_verified_witnesses: 1,
            valid_signature_count: 1,
            trust_badge: TrustBadge::OpenFaceWitnessAttested,
            pickle_warning_files: vec![],
            has_python_code: false,
            python_warning_files: vec![],
            verified_witness_labels: vec!["openface-wave-c".into()],
            is_official_org: false,
            typosquat_of: None,
            seeding_eligible: true,
            seeding_denial_reason: None,
            summary: String::new(),
            torrent_url: "https://openface.co/api/v1/torrents/test.torrent".into(),
            tags: vec![],
            category: "chat".into(),
            created_at: "2026-12-20T00:00:00Z".into(),
            packing_version: PACKING_VERSION_V1_1.into(),
            runnable_weight_count: 3,
            auxiliary_gguf_filtered_count: 2,
        };
        let v11_meta = format_swarm_catalog_row_meta(&base, &base.upstream_url, "", false);
        assert!(v11_meta.contains("Packing v1.1"), "{v11_meta}");
        assert!(
            v11_meta.contains("2 auxiliary GGUFs filtered"),
            "{v11_meta}"
        );
        assert!(
            v11_meta.contains("1 witness Ed25519 verified"),
            "{v11_meta}"
        );

        let legacy = OpenFaceAuditedItem {
            packing_version: PACKING_VERSION_V1_0.into(),
            auxiliary_gguf_filtered_count: 0,
            ..base
        };
        let v10_meta = format_swarm_catalog_row_meta(&legacy, &legacy.upstream_url, "", false);
        assert!(!v10_meta.contains("Packing v1.1"), "{v10_meta}");
        assert!(!v10_meta.contains("auxiliary GGUF"), "{v10_meta}");
    }
}
