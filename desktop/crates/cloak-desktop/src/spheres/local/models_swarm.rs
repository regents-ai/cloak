//! Pillar 1 (`Models` + `Benchmarks`) and Pillar 2 (`Swarm · OpenFace 10x Hub`) renderers.

use crate::spheres::local::break_ui::apply_models_break_ui;
use crate::spheres::local::catalog::{
    LocalModelEntry, ModelCategoryTab, append_adopted_local_models, best_fit_orcarouter_mlx_id,
    build_local_model_catalog_with_space, detect_host_hardware, external_decision_launch_commands,
    inspect_kv_cache_readonly, is_orcarouter_abliterated_mlx, model_matches_category,
};
use crate::spheres::local::content_tools::read_input_trimmed;
use crate::spheres::local::model_download::{
    ActiveDownloadView, ActiveModelDownload, ModelDownloadEvent, ModelDownloadOutcome,
    ModelDownloadRequest, ModelDownloadStartError, active_download_line,
    active_download_phase_label, active_download_short_status, adapter_catalog_spec,
    delete_curated_model_on_disk, format_download_progress_notice, pinned_unfiltered_lora_rows,
    resolve_downloadable_model_spec, scan_local_models_dir_readonly, spawn_model_download,
    validate_model_download_request,
};
use crate::spheres::local::registry::{
    LocalPage, blocked_download_reason, direct_downloads_allowed, render_inline_mode_switch_bar,
    render_virtual_rows, render_wrapped_url_row,
};
#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::local::state::SwarmTransportMode;
use crate::spheres::local::state::{LocalUiState, StudioTaskAbort, StudioToolTab, local_ui_entity};
use crate::state::{CloakSphere, SessionPosture};
use crate::workspace::WorkspaceWindow;
use cloak_core::local_models_studio::{
    ArtifactProvenance, CompatibilityVerdict, HfInspectConfig, HfRepoInspection, HfSearchResponse,
    ModelArtifact, StudioError, inspect_hf_gguf_repo, inspect_hf_mlx_repo, is_apple_silicon_host,
    normalize_hf_repo_id, search_hf_gguf_repos, search_hf_mlx_repos,
};
use cloak_core::models::{
    AdapterSpec, CatalogModelSpec, DEFAULT_HUGGINGFACE_BASE_URL, InstalledModelStatus,
    default_models_dir, detect_system_memory_gib, inspect_model_on_disk,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::default_data_dir;
use cloak_desktop_service::domains::model_share::available_volume_bytes;
#[cfg(feature = "pack-p2p-serving")]
use cloak_desktop_service::domains::model_share::{
    AdoptedSwarmModel, CommittedInstallRecord, CrossSeedScanResult, DownloadTransportMode,
    HfCacheExportResult, LiveTransferStatus, ModelShareService, NostrFaceCatalogResponse,
    OfflineSha256LookupResult, OllamaExportResult, OpenFaceBrowseQuery, OpenFaceBrowseResponse,
    OpenFaceEndangeredResponse, OpenFaceError, OpenFaceSelection, PirateFaceHomeResponse,
    PirateFaceRepoLookup, SeedingPolicyConfig, SeedingPolicyPreset, Sha256ProvenanceResponse,
    ShareRuntimeSnapshot, SnapshotSyncResult, SwarmDownloadProposal, SwarmInspectResult,
    SwarmNostrFaceStartInput, SwarmOpenFaceStartInput, SwarmPirateFaceStartInput,
    SwarmSeedStartInput, VerifiedNostrFaceEvent, VerifiedServerlessPointer, WeightDedupeReport,
    WorkerSandboxPosture, is_active_transfer_phase,
};
use cloak_desktop_service::{
    DesktopService, KvCacheMode, KvCacheRuntimeSnapshot, LocalInferencePolicy,
    LocalSpeculativeStrategy, PersistedImportedModel,
};
use cloak_platform::chrome::{CloakDestination, LocalSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, CopySecretButton, EmptyState, Format, MeterCard, NoticeTone,
    PageHeader, PostureBanner, PrivacyBadgeTone, Row, SectionTabs, StatusPill, TransferRingCard,
    UiSurface,
};
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, input::InputState, v_flex};
use gpui_kit::component::{Sizable as _, button::ButtonVariants as _, popover::Popover};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
#[cfg(feature = "pack-p2p-serving")]
use std::collections::BTreeSet;
#[cfg(feature = "pack-p2p-serving")]
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(all(test, feature = "pack-p2p-serving"))]
pub(super) use cloak_pack_p2p_serving::swarm::format_swarm_catalog_row_meta;

#[cfg(feature = "pack-p2p-serving")]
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

#[cfg(feature = "pack-p2p-serving")]
impl PendingSwarmTarget {
    pub(super) fn nostrface(e: &VerifiedNostrFaceEvent) -> Self {
        Self::NostrFaceEvent {
            preverified_event: Some(Box::new(e.clone())),
            repo_id: e.repo_id.clone(),
            expected_revision: Some(e.revision.clone()),
            expected_infohash_v2: Some(e.infohash_v2.clone()),
        }
    }

    pub(super) fn repo_id(&self) -> &str {
        match self {
            Self::OpenFaceSelection(s) => &s.repo_id,
            Self::PirateFaceRepo(i) => &i.repo_id,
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
        Format::pick(
            witnessed,
            "Cross-verified in OpenFace snapshot",
            self.source_label(),
        )
    }
}

#[cfg(feature = "pack-p2p-serving")]
#[derive(Debug, Clone, Copy)]
struct SwarmTeardownEffect {
    sync_backend: bool,
    downgraded_active: bool,
}

#[cfg(feature = "pack-p2p-serving")]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

#[cfg(feature = "pack-p2p-serving")]
impl SwarmGen {
    const COUNT: usize = 28;
    const BROWSING: &[Self] = &[
        Self::SnapshotSync,
        Self::NostrFace,
        Self::NostrRelay,
        Self::LiveBrowse,
        Self::Endangered,
        Self::ShaFind,
    ];
    const DIRECT: &[Self] = &[
        Self::Start,
        Self::Stop,
        Self::StopSeeds,
        Self::SeedPermissions,
        Self::PirateFace,
        Self::PirateFaceLookup,
    ];
}

#[cfg(feature = "pack-p2p-serving")]
#[derive(Clone, Copy)]
pub(super) enum SeedSetting {
    UploadCap,
    StorageBudget,
    Rescue,
}

/// Per-window live Swarm runtime state stored outside `LocalUiState`.
#[cfg(feature = "pack-p2p-serving")]
#[derive(Default)]
pub(super) struct SwarmUiState {
    pub(super) bound_window_id: Option<WindowId>,
    _window_close_sub: Option<Subscription>,
    pub(super) input_subs: Vec<Subscription>,
    pub(super) was_visible: bool,
    gens: [u64; SwarmGen::COUNT],
    busy: BTreeSet<SwarmGen>,
    aborts: BTreeMap<SwarmGen, StudioTaskAbort>,
    runtime_rev: u64,
    pub(super) installs: BTreeMap<String, CommittedInstallRecord>,
    pub(super) worker_binary_available: bool,
    pub(super) tor_proxy_ready: bool,
    pub(super) snapshot_info: Option<SnapshotSyncResult>,
    pub(super) live_transfers: Vec<LiveTransferStatus>,
    pub(super) seed_blocks: Option<BTreeMap<String, &'static str>>,
    pub(super) sandbox_posture: Option<WorkerSandboxPosture>,
    pub(super) offline_catalog: Option<OpenFaceBrowseResponse>,
    pub(super) live_browse_catalog: Option<OpenFaceBrowseResponse>,
    pub(super) last_search_query: String,
    pub(super) pirateface_home: Option<PirateFaceHomeResponse>,
    pub(super) pirateface_lookup: Option<PirateFaceRepoLookup>,
    pub(super) nostrface_catalog: Option<NostrFaceCatalogResponse>,
    pub(super) endangered_feed: Option<OpenFaceEndangeredResponse>,
    pub(super) swarm_proposals: Vec<SwarmDownloadProposal>,
    pub(super) seeding_policy: Option<SeedingPolicyConfig>,
    pub(super) verified_pointer: Option<VerifiedServerlessPointer>,
    pub(super) sha256_lookup: Option<OfflineSha256LookupResult>,
    pub(super) paused_seed_installs: BTreeSet<String>,
    pub(super) policy_hydrated: bool,
    pub(super) pending_p2p_target: Option<PendingSwarmTarget>,
    poll_active: bool,
    teardown_in_flight: bool,
    pub(super) starting_seed: Option<String>,
    rescue_install: Option<String>,
    transfer_aborts: BTreeMap<String, StudioTaskAbort>,
    pub(super) running_adopt_id: Option<String>,
    pub(super) last_dedupe_report: Option<WeightDedupeReport>,
    pub(super) last_cross_seed_report: Option<CrossSeedScanResult>,
    pub(super) last_hf_export: Option<HfCacheExportResult>,
    pub(super) last_ollama_export: Option<OllamaExportResult>,
    pub(super) last_adopted: Option<AdoptedSwarmModel>,
    pub(super) last_packed_install: Option<CommittedInstallRecord>,
    pub(super) last_inspect: Option<SwarmInspectResult>,
    pub(super) last_sha_find: Option<Sha256ProvenanceResponse>,
    pub(super) last_serverless_verify: Option<VerifiedServerlessPointer>,
    pub(super) last_proposals_epoch: u64,
    pub(super) last_policy_epoch: u64,
    pub(super) last_online_allowed: bool,
}

#[cfg(feature = "pack-p2p-serving")]
pub(super) fn catalog_notice(
    name: &str,
    result: Result<usize, OpenFaceError>,
) -> (Option<String>, bool) {
    let msg = match result {
        Ok(n) => format!(
            "Loaded {name} · {}",
            Format::plural(n, "listing", "listings")
        ),
        Err(err) => format!("{name} lookup failed. {err}"),
    };
    (Some(msg), false)
}

#[cfg(feature = "pack-p2p-serving")]
fn same_file_set<'a>(
    expected: &BTreeSet<(&str, &str)>,
    files: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
) -> bool {
    files.len() == expected.len() && files.collect::<BTreeSet<_>>() == *expected
}

#[cfg(feature = "pack-p2p-serving")]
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
    let files: BTreeSet<_> = inst
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.sha256.as_str()))
        .collect();
    if files.len() != inst.files.len() {
        return false;
    }
    if catalog.is_some_and(|nf| {
        nf.entries.iter().any(|r| {
            let e = &r.event;
            e.repo_id == *repo
                && (e.trusted_official_indexer || r.openface_witness_verified)
                && e.seeding_eligible
                && r.seeders < 3
                && same_file_set(
                    &files,
                    e.files.iter().map(|f| (f.path.as_str(), f.sha256.as_str())),
                )
        })
    }) {
        return true;
    }
    if share.local_snapshot_status().is_none() {
        return false;
    }
    let q = OpenFaceBrowseQuery {
        query: repo.clone(),
        sort_by: Some("endangered".into()),
        limit: Some(100),
        ..Default::default()
    };
    share.search_offline_catalog(&q).is_ok_and(|page| {
        page.items.iter().any(|r| {
            let it = &r.item;
            it.repo_id == *repo
                && it.locally_verified_witnesses > 0
                && it.seeding_eligible
                && it.seeder_count.max(it.tracker_seeders) < 3
                && same_file_set(
                    &files,
                    r.files.iter().map(|f| (f.path.as_str(), f.sha256.as_str())),
                )
        })
    })
}

#[cfg(feature = "pack-p2p-serving")]
pub(super) fn remaining_seed_budget(budget: u64, transfers: &[LiveTransferStatus]) -> u64 {
    transfers
        .iter()
        .filter(|tr| tr.kind == "seed" && is_active_transfer_phase(&tr.phase))
        .fold(budget, |left, tr| left.saturating_sub(tr.total_bytes))
}

#[cfg(feature = "pack-p2p-serving")]
fn has_live_transfers(transfers: &[LiveTransferStatus]) -> bool {
    transfers.iter().any(|t| is_active_transfer_phase(&t.phase))
}

#[cfg(feature = "pack-p2p-serving")]
impl SwarmUiState {
    pub(super) fn is_busy(&self, slot: SwarmGen) -> bool {
        self.busy.contains(&slot) || self.is_armed(slot)
    }

    fn is_armed(&self, slot: SwarmGen) -> bool {
        self.aborts
            .get(&slot)
            .is_some_and(StudioTaskAbort::is_armed)
    }

    fn slot_abort(&mut self, slot: SwarmGen) -> StudioTaskAbort {
        self.aborts.entry(slot).or_default().clone()
    }

    fn arm_abort(&mut self, slot: SwarmGen, cancel: impl FnOnce() + Send + 'static) {
        self.aborts.entry(slot).or_default().arm(cancel);
    }

    pub(super) fn abort_slot(&mut self, slot: SwarmGen) {
        if let Some(a) = self.aborts.get(&slot) {
            a.abort_now();
        }
        self.busy.remove(&slot);
    }

    fn disarm_slot(&mut self, slot: SwarmGen) {
        if let Some(a) = self.aborts.get(&slot) {
            a.disarm();
        }
        self.busy.remove(&slot);
    }

    fn abort_slots(&mut self, slots: &[SwarmGen], bump: bool) {
        for &slot in slots {
            self.abort_slot(slot);
            if bump {
                self.bump(slot);
            }
        }
    }

    pub(super) fn p2p_available(&self) -> bool {
        self.worker_binary_available
            && self
                .sandbox_posture
                .as_ref()
                .is_some_and(WorkerSandboxPosture::p2p_allowed)
    }

    pub(super) fn cancel_rescue(&mut self) {
        self.bump(SwarmGen::SeedPermissions);
        let Some(install_id) = self.rescue_install.take() else {
            return;
        };
        if self.starting_seed.as_ref() == Some(&install_id) {
            self.abort_slot(SwarmGen::Start);
            self.starting_seed = None;
            self.bump(SwarmGen::Start);
        }
        if let Some(tr) = self.live_transfers.iter().find(|tr| {
            tr.kind == "seed"
                && is_active_transfer_phase(&tr.phase)
                && self.seed_install_id(tr) == Some(install_id.as_str())
        }) && let Some(abort) = self.transfer_aborts.remove(&tr.id)
        {
            abort.abort_now();
        }
    }

    pub(super) fn seed_install_id<'a>(&'a self, tr: &'a LiveTransferStatus) -> Option<&'a str> {
        if let Some(id) = &tr.install_id {
            return Some(id);
        }
        if !tr.infohash_v1.is_empty()
            && let Some(inst) = self
                .live_transfers
                .iter()
                .filter(|o| o.infohash_v1 == tr.infohash_v1)
                .find_map(|o| self.installs.get(o.install_id.as_ref()?))
        {
            return Some(&inst.install_id);
        }
        let mut m = self
            .installs
            .values()
            .filter(|i| i.repo_id.as_ref() == Some(&tr.repo_id));
        let inst = m.next()?;
        m.next().is_none().then_some(inst.install_id.as_str())
    }

    fn last_completed_download(&self, snapshot: &ShareRuntimeSnapshot) -> Option<String> {
        let active: BTreeSet<_> = self
            .live_transfers
            .iter()
            .filter(|t| t.kind != "seed" && is_active_transfer_phase(&t.phase))
            .map(|t| t.id.as_str())
            .collect();
        snapshot
            .live_transfers
            .iter()
            .rfind(|t| t.phase == "completed" && t.kind != "seed" && active.contains(t.id.as_str()))
            .map(|t| Format::middle_truncate(&t.repo_id, 28))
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
            let live = self
                .live_transfers
                .iter()
                .any(|t| t.id == *id && is_active_transfer_phase(&t.phase));
            if !live {
                abort.disarm();
            }
            live
        });
        self.seed_blocks = Some(snapshot.seed_blocks);
    }

    pub(super) fn bump(&mut self, slot: SwarmGen) -> u64 {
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

    fn abort_direct_tasks(&mut self) {
        self.pending_p2p_target = None;
        self.paused_seed_installs.clear();
        self.pirateface_lookup = None;
        self.starting_seed = None;
        self.rescue_install = None;
        self.abort_slots(SwarmGen::DIRECT, false);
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
            || self.is_armed(SwarmGen::Start)
            || !self.transfer_aborts.is_empty()
            || !self.paused_seed_installs.is_empty()
            || self.is_armed(SwarmGen::PirateFace)
            || self.is_armed(SwarmGen::PirateFaceLookup)
            || (stop_browsing && SwarmGen::BROWSING.iter().any(|&s| self.is_armed(s)));
        let has_runtime = has_live_transfers(&self.live_transfers);
        let needs_teardown =
            !online_ok && (changed || has_ui_online || (has_runtime && !self.teardown_in_flight));
        let downgraded_active = needs_teardown && (has_ui_online || has_runtime);
        self.last_policy_epoch = policy_epoch;
        self.last_online_allowed = online_ok;
        if online_ok {
            self.teardown_in_flight = false;
        }
        if stop_browsing {
            self.abort_slots(SwarmGen::BROWSING, true);
        }
        if changed || !online_ok {
            self.abort_direct_tasks();
            self.teardown_in_flight |= needs_teardown;
            self.abort_slots(SwarmGen::DIRECT, true);
        }
        SwarmTeardownEffect {
            sync_backend: needs_teardown || changed,
            downgraded_active,
        }
    }

    fn cancel_window_tasks(&mut self) {
        self.abort_slots(SwarmGen::BROWSING, false);
        self.abort_direct_tasks();
        self.busy.clear();
        self.poll_active = false;
        self.was_visible = false;
        self.teardown_in_flight = false;
        self.running_adopt_id = None;
        for g in &mut self.gens {
            *g = g.saturating_add(1);
        }
    }
}

#[cfg(feature = "pack-p2p-serving")]
#[derive(Default)]
struct SwarmUiGlobal {
    windows: BTreeMap<String, Entity<SwarmUiState>>,
    last_policy_write: Option<smol::channel::Receiver<()>>,
}

#[cfg(feature = "pack-p2p-serving")]
impl Global for SwarmUiGlobal {}

#[cfg(feature = "pack-p2p-serving")]
pub(super) fn swarm_ui_entity(window_id: &str, cx: &mut App) -> Entity<SwarmUiState> {
    let g = cx.default_global::<SwarmUiGlobal>();
    if let Some(existing) = g.windows.get(window_id).cloned() {
        return existing;
    }
    let created = cx.new(|_| SwarmUiState::default());
    cx.global_mut::<SwarmUiGlobal>()
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

#[cfg(feature = "pack-p2p-serving")]
pub(super) fn bind_swarm_window_lifecycle(
    window_id: &str,
    live_win_id: Option<WindowId>,
    swarm_ent: &Entity<SwarmUiState>,
    cx: &mut App,
) {
    let Some(live_win) = live_win_id else { return };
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
            && cx
                .try_global::<SwarmUiGlobal>()
                .and_then(|g| g.windows.get(&win_key))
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
    let path = if svc.is_fixture_mode() {
        svc.disposable_apps_home()
            .join(".config/regents-cloak/models.user.toml")
    } else {
        cloak_core::default_user_overrides_path()
    };
    let reveal_cmd = cloak_platform::PlatformCapabilities::current().reveal_file_command(&path);
    cloak_pack_sdk::path_safety::prepare_and_reveal_file(
        &path,
        b"# [models.my-model]\n# gguf_path = \"/path/to/model.gguf\"\n",
        reveal_cmd,
        svc.is_fixture_mode(),
        fixture,
    )
}

impl WorkspaceWindow {
    #[cfg(feature = "fixture-pilot")]
    pub fn set_fixture_model_revealer(&self, f: fn(&Command) -> bool, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| s.fixture_revealer = Some(f));
    }

    #[cfg(feature = "pack-p2p-serving")]
    pub(crate) fn open_local_models_with_return(
        &mut self,
        return_label: &'static str,
        return_url: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_local_ui(cx, |st| {
            st.return_deep_link = Some((return_label, return_url))
        });
        let _ = self.navigate_destination(
            cloak_platform::chrome::CloakDestination::Local {
                sub: cloak_platform::chrome::LocalSubRoute::Models,
            },
            window,
            cx,
        );
    }

    pub(crate) fn show_model_result(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let models = cloak_platform::chrome::CloakDestination::Local {
            sub: cloak_platform::chrome::LocalSubRoute::Models,
        };
        if self.navigate_destination(models, w, cx) {
            self.update_local_ui(cx, |ui| ui.search_model = Some(id));
        }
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
        let active_cat = ui.model_category;
        let active_dl = ui.active_download.as_ref().map(ActiveModelDownload::view);
        let active_dl_name = ui.active_download.as_ref().map(|a| a.display_name.clone());
        let active_dl_url = ui
            .active_download
            .as_ref()
            .and_then(|a| a.spec.files.first())
            .map(|f| f.download_url(DEFAULT_HUGGINGFACE_BASE_URL));
        let fixture = ui.fixture_revealer;
        let hw = detect_host_hardware();
        let best_abliterated_id = best_fit_orcarouter_mlx_id(&hw);
        let ram = hw.ram_gib;
        let show_mlx = hw.is_apple_silicon() && ram >= 256 && break_mode == BreakUiMode::Normal;
        let is_best_fit = move |m: &LocalModelEntry| {
            best_abliterated_id == Some(m.id.as_str()) && ram >= m.min_ram_gib
        };
        let (profile, offline) = (sess.security_profile, sess.offline_session_enforced);
        let online_ok = direct_downloads_allowed(profile, offline);
        let policy = (profile, offline, sess.locked);
        let agent_snap = self.service.workspace_agent_snapshot();
        let selected_model = agent_snap
            .active_thread
            .as_deref()
            .and_then(|t| t.selected_model_id.clone())
            .or_else(|| ui.selected_model_id.clone());
        let models_dir = self.local_models_dir();
        let free = agent_snap.missing_model_guidance.available_disk_bytes;
        let mut live_models = build_local_model_catalog_with_space(
            &host.local_models,
            &ui.observed_model_statuses,
            &hw,
            free,
        );
        append_adopted_local_models(&mut live_models, &agent_snap.local_models);
        let all_models = apply_models_break_ui(live_models, break_mode);
        let result = ui
            .search_model
            .filter(|id| all_models.iter().any(|m| m.id == *id));
        let mut cat_models: Vec<LocalModelEntry> = all_models
            .iter()
            .filter(|m| {
                result.map_or_else(|| model_matches_category(m, active_cat), |id| m.id == id)
            })
            .cloned()
            .collect();
        let is_dl = |m: &LocalModelEntry| {
            active_dl
                .as_ref()
                .is_some_and(|d| d.matches_model(&m.id, m.pinned_catalog_id.as_deref()))
        };
        let uncensored = active_cat == ModelCategoryTab::UncensoredAbliterated;
        let rank = |m: &LocalModelEntry| {
            (
                m.installed,
                is_model_selected(m, selected_model.as_deref()),
                is_dl(m),
                m.has_partials,
                m.min_ram_gib <= ram,
                m.recommended_for_host,
                uncensored && is_best_fit(m),
            )
        };
        cat_models.sort_by(|a, b| {
            let ord = rank(b).cmp(&rank(a));
            if ord.is_eq() && uncensored {
                b.working_memory_gb.total_cmp(&a.working_memory_gb)
            } else {
                ord
            }
        });
        let recommended = all_models.iter().find(|m| m.recommended_for_host);
        let rec_in_cat = recommended.is_some_and(|r| cat_models.iter().any(|m| m.id == r.id));
        let installed_count = all_models.iter().filter(|m| m.installed).count();
        let (mode_label, posture_tone) = download_mode(profile, offline);
        let posture_label = if online_ok {
            "Direct HTTPS downloads enabled".into()
        } else {
            format!("{mode_label} · Downloads paused")
        };
        let header = PageHeader::new("Local Models")
            .subtitle(format!(
                "{} · {} GB RAM · {} · {} installed",
                hw.gpu_backend,
                ram,
                hw.os_label,
                Format::plural(installed_count, "model", "models"),
            ))
            .posture(posture_label, posture_tone)
            .right(Btn::v_win(
                "models-import-from-disk",
                "Import…",
                Btn::active_kind(!online_ok || installed_count == 0),
                sess.locked
                    || break_mode != BreakUiMode::Normal
                    || ui.studio_inspecting
                    || ui.studio_importing,
                |this, w, cx| {
                    let mlx = local_ui_entity(&this.window_id, cx)
                        .read(cx)
                        .studio_format_mlx;
                    this.navigate_local_page(LocalPage::Studio, cx);
                    this.select_models_studio_tab(StudioToolTab::StudioInspector, cx);
                    this.prompt_and_inspect_local_model(mlx, w, cx);
                },
                cx,
            ))
            .render(cx);
        let reveal_btn = Btn::of(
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
        );
        let cat_tabs = UiSurface::bar()
            .id("local-models-category-tabs")
            .gap_1p5()
            .children(ModelCategoryTab::ALL.iter().copied().map(|cat| {
                let n = all_models
                    .iter()
                    .filter(|m| model_matches_category(m, cat))
                    .count();
                Btn::choice(
                    cat.id(),
                    format!("{} ({})", cat.label(), Format::thousands(n as u64)),
                    cat == active_cat,
                    cx.listener(move |t, _, _, cx| {
                        t.update_local_ui(cx, |s| s.model_category = cat)
                    }),
                )
            }));
        let return_bar = ui
            .return_deep_link
            .map(|(lbl, url)| render_models_return_bar(lbl, url, cx));
        let override_el = ui.override_notice.clone().map(|text| {
            div().id("models-override-location").child(
                UiSurface::selectable_mono("models-override-path", text.clone(), cx)
                    .test_text(text),
            )
        });
        let blocked_label = ui.blocked_download_label.clone();
        let observed_models = ui.observed_model_statuses.clone();
        let models_scroll = ui.models_scroll.clone();
        let mode_bar = (!online_ok && !sess.locked).then(|| {
            render_inline_mode_switch_bar(
                "models-top-mode-switch-bar",
                blocked_label.as_deref().unwrap_or("Local model downloads"),
                profile,
                offline,
                cx,
            )
        });
        let rec_card = recommended.filter(|_| !rec_in_cat).map(|rec| {
            render_recommended_model_card(rec, ram, free, active_dl.as_ref(), policy, cx)
        });
        let cross_card = active_dl.as_ref().map(|dl| {
            let cancel = Btn::of(
                "models-cross-tab-cancel",
                Format::pick(dl.cancelling, "Cancelling…", "Cancel"),
                Btn::Ghost,
                dl.cancelling || sess.locked,
                cx.listener(|t, _, _, cx| t.cancel_active_model_download(cx)),
            );
            let title = active_dl_name.clone().unwrap_or_else(|| dl.spec_id.clone());
            let (pct, status_line) = active_download_line(dl);
            let files_str = Format::plural(dl.total_files, "file", "files");
            let subtitle = if dl.total_bytes > 0 {
                format!("{files_str} · {}", Format::bytes(dl.total_bytes))
            } else {
                files_str
            };
            TransferRingCard::new(
                "models-cross-tab-download",
                title,
                subtitle,
                pct.map(|p| p as f32 / 100.0),
            )
            .center_sub(active_download_phase_label(dl))
            .completed(false)
            .paused(dl.cancelling)
            .header_action(cancel)
            .footer_left(status_line)
            .render(cx)
            .when_some(active_dl_url, |c, url| {
                c.child(render_wrapped_url_row(
                    "models-cross-tab-source",
                    "Download source",
                    &url,
                    cx,
                ))
            })
        });
        let cat_body: AnyElement = if cat_models.is_empty() {
            EmptyState::new(
                "models-empty-state",
                format!("No models in {}", active_cat.label()),
                "Switch categories or import a model in Model Studio.",
            )
            .render(cx)
            .into_any_element()
        } else {
            let render_card = move |model: &LocalModelEntry, cx: &mut Context<Self>| {
                render_model_row_card(
                    model,
                    (
                        ram,
                        free,
                        is_best_fit(model),
                        is_model_selected(model, selected_model.as_deref()),
                    ),
                    active_dl.as_ref(),
                    policy,
                    &observed_models,
                    &models_dir,
                    cx,
                )
            };
            if break_mode == BreakUiMode::Huge || cat_models.len() > 40 {
                let (decisions, rows): (Vec<_>, Vec<_>) =
                    cat_models.into_iter().partition(|m| m.is_external_decision);
                UiSurface::col()
                    .children(decisions.iter().map(|m| render_card(m, cx)))
                    .child(render_virtual_rows(
                        "models-virtual-list",
                        rows.len(),
                        if narrow_320 { 264.0 } else { 208.0 },
                        520.0,
                        &models_scroll,
                        cx,
                        move |_, ix, _, cx| render_card(&rows[ix], cx),
                    ))
                    .into_any_element()
            } else {
                UiSurface::col()
                    .gap_2()
                    .children(cat_models.iter().map(|m| render_card(m, cx)))
                    .into_any_element()
            }
        };

        if result.is_some() {
            return UiSurface::scroll_pane("local-model-result")
                .child(header)
                .child(Btn::v_ghost(
                    "model-result-all",
                    "All models",
                    |t, cx| t.update_local_ui(cx, |ui| ui.search_model = None),
                    cx,
                ))
                .children(mode_bar)
                .children(cross_card)
                .child(cat_body);
        }
        UiSurface::scroll_pane("local-models-page")
            .child(header)
            .child(reveal_btn)
            .children(override_el)
            .children(return_bar)
            .children(mode_bar)
            .children(rec_card)
            .children(
                show_mlx
                    .then(|| {
                        render_high_ram_abliterated_mlx_card(
                            &all_models,
                            ram,
                            best_abliterated_id,
                            cx,
                        )
                    })
                    .flatten(),
            )
            .child(
                UiSurface::col()
                    .child(cat_tabs)
                    .child(UiSurface::quiet(active_cat.subtitle(), cx)),
            )
            .children(cross_card)
            .child(cat_body)
    }

    pub(super) fn render_local_studio(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx);
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let active_studio = local_ui_entity(&self.window_id, cx).read(cx).studio_tab;
        let studio_tabs = UiSurface::bar()
            .id("local-models-studio-tabs")
            .gap_1p5()
            .children(StudioToolTab::ALL.iter().copied().map(|tab| {
                Btn::choice(
                    tab.id(),
                    tab.label(),
                    tab == active_studio,
                    cx.listener(move |t, _, _, cx| t.select_models_studio_tab(tab, cx)),
                )
            }));
        UiSurface::scroll_pane("local-studio-page")
            .child(studio_tabs)
            .child(self.render_models_studio_tab_body(active_studio, online_ok, cx))
    }

    fn render_models_studio_tab_body(
        &self,
        active_studio: StudioToolTab,
        online_ok: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sess = self.session.read(cx).clone();
        if active_studio == StudioToolTab::StudioInspector {
            return self.render_studio_inspector_panel(online_ok, &sess, cx);
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let active_dl = ui.active_download.as_ref().map(ActiveModelDownload::view);
        let policy_btn = |id: &'static str,
                          label: &'static str,
                          kind: Btn,
                          next: bool,
                          set: fn(&mut LocalInferencePolicy, bool),
                          notice: &'static str| {
            Btn::act(
                id,
                label,
                kind,
                cx.listener(move |t, _, _, cx| {
                    t.update_inference_policy_async(move |p| set(p, next), notice, cx);
                }),
            )
        };
        let (gid, rows) = match active_studio {
            StudioToolTab::LoraSpeculative => {
                let lora_unfiltered = ui.lora_unfiltered_enabled;
                let spec_mode = ui.speculative_mode;
                let mut rows = vec![Row::sub(
                    "Unfiltered LoRA Adapter (Backend-Dependent · Next Load)",
                    format!(
                        "Status: {} · Saved on DesktopService local inference policy. Requires \
                         an installed pinned LoRA adapter and engine restart to apply (no live \
                         weight splice).",
                        Format::pick(lora_unfiltered, "Enabled for next load", "Disabled")
                    ),
                    policy_btn(
                        "studio-lora-unfiltered-toggle",
                        Format::pick(lora_unfiltered, "Disable LoRA Pref", "Enable LoRA Pref"),
                        Btn::active_kind(lora_unfiltered),
                        !lora_unfiltered,
                        |p, n| p.lora_unfiltered_enabled = n,
                        Format::pick(
                            lora_unfiltered,
                            "Disabled Unfiltered LoRA preference in local inference policy.",
                            "Saved Unfiltered LoRA preference (backend-dependent; applies on next \
                             model load).",
                        ),
                    ),
                    cx,
                )];
                let (p, off) = (sess.security_profile, sess.offline_session_enforced);
                let mode = download_mode(p, off).0;
                let blocked_tip = (!online_ok).then(|| blocked_download_reason(p, off));
                for row in pinned_unfiltered_lora_rows() {
                    let aid = &row.adapter.id;
                    let installed = ui
                        .observed_model_statuses
                        .get(aid)
                        .is_some_and(|st| st.installed)
                        || ui.observed_model_statuses.values().any(|st| {
                            st.unfiltered
                                .as_ref()
                                .is_some_and(|u| u.spec.id == *aid && u.installed)
                        });
                    let is_dl = active_dl
                        .as_ref()
                        .is_some_and(|dl| dl.matches_model(aid, Some(aid)));
                    let cancelling = is_dl && active_dl.as_ref().is_some_and(|dl| dl.cancelling);
                    let sz = Format::bytes(row.adapter.file.size);
                    let scale = row
                        .adapter
                        .scale
                        .map(|s| format!(" · scale {s:.1}x"))
                        .unwrap_or_default();
                    let models = row.model_labels.join(", ");
                    let sub = if installed {
                        format!("Installed ({sz}{scale}) · SHA-256 verified · Applies to: {models}")
                    } else if let Some(dl) = active_dl.as_ref().filter(|_| is_dl) {
                        let status = active_download_short_status(dl);
                        format!("{status} ({sz}{scale}) · Applies to: {models}")
                    } else if !online_ok {
                        format!("{sz}{scale} · Paused in {mode} · Applies to: {models}")
                    } else {
                        format!("{sz}{scale} · SHA-256 pinned · Applies to: {models}")
                    };
                    let bid = format!("studio-lora-install-{aid}");
                    let act = if installed {
                        Btn::of(bid, "Installed · Verified", Btn::Ghost, true, |_, _, _| {})
                    } else if is_dl {
                        Btn::of(
                            bid,
                            Format::pick(cancelling, "Cancelling…", "Cancel"),
                            Btn::Danger,
                            cancelling || sess.locked,
                            cx.listener(|t, _, _, cx| t.cancel_active_model_download(cx)),
                        )
                    } else {
                        let (adapter, name) = (row.adapter.clone(), row.display_name.clone());
                        Btn::of(
                            bid,
                            format!("Install ({sz})"),
                            Btn::active_kind(lora_unfiltered && online_ok),
                            sess.locked || !online_ok,
                            cx.listener(move |t, _, _, cx| {
                                t.handle_unfiltered_lora_download(&adapter, &name, cx);
                            }),
                        )
                        .when_some(blocked_tip.clone(), |b, tip| b.tooltip(tip))
                    };
                    rows.push(Row::sub(row.display_name.clone(), sub, act, cx));
                }
                let active_spec = match spec_mode {
                    "External Draft" => LocalSpeculativeStrategy::ExternalDraft,
                    "Off" => LocalSpeculativeStrategy::Off,
                    _ => LocalSpeculativeStrategy::DflashMtp,
                };
                rows.push(Row::sub(
                    "Speculative Decoding & Draft Pairing (Backend-Dependent)",
                    format!(
                        "Stored preference: {spec_mode} · Saved to local-inference-policy.json. \
                         Only activates when a tokenizer-matched draft head is loaded at next \
                         server start."
                    ),
                    choice_strip(
                        "spec-mode",
                        &[
                            (LocalSpeculativeStrategy::DflashMtp, "DFlash 2 / MTP"),
                            (LocalSpeculativeStrategy::ExternalDraft, "External Draft"),
                            (LocalSpeculativeStrategy::Off, "Off"),
                        ],
                        active_spec,
                        |t, strategy, cx| {
                            let msg = format!(
                                "Saved speculative decoding preference '{}' \
                                 (backend-dependent; applies at next server start with a \
                                 compatible draft head).",
                                strategy.label()
                            );
                            t.update_inference_policy_async(
                                move |p| p.speculative_mode = strategy,
                                msg,
                                cx,
                            );
                        },
                        cx,
                    ),
                    cx,
                ));
                ("studio-lora-spec-group", rows)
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
                let pending_sealed = req_sealed && active_mode == KvCacheMode::Ephemeral;
                let detail = if pending_sealed {
                    "Requested: Sealed · Active: Ephemeral (sealed key not yet activated in this \
                     session)"
                        .into()
                } else {
                    format!(
                        "Active: {} · Requested: {}",
                        active_mode.label(),
                        Format::pick(req_sealed, "Sealed", "Ephemeral")
                    )
                };
                let mode_btn = |id, label, kind, persist| {
                    Btn::of(
                        id,
                        Format::pick(shredding, "Working…", label),
                        kind,
                        shredding || sess.locked,
                        cx.listener(move |t, _, _, cx| t.trigger_kv_cache_mode_toggle(persist, cx)),
                    )
                };
                let controls = UiSurface::row_wrap()
                    .when(pending_sealed, |bar| {
                        bar.child(mode_btn(
                            "kv-cache-activate-sealed",
                            "Activate Sealed Key",
                            Btn::Primary,
                            true,
                        ))
                    })
                    .child(mode_btn(
                        "kv-cache-toggle-persist",
                        Format::pick(req_sealed, "Switch to Ephemeral", "Persist (Sealed)"),
                        Btn::Ghost,
                        !req_sealed,
                    ))
                    .child(Btn::of(
                        "kv-cache-shred-all",
                        Format::pick(shredding, "Shredding…", "Shred KV Cache"),
                        Btn::Danger,
                        sess.locked
                            || shredding
                            || (live_entries == 0
                                && live_bytes == 0
                                && active_mode == KvCacheMode::Ephemeral
                                && !req_sealed),
                        cx.listener(|t, _, _, cx| t.trigger_kv_cache_shred_async(cx)),
                    ));
                let mut rows = vec![Row::sub(
                    "Encrypted KV Prefix Cache (XChaCha20-Poly1305)",
                    format!(
                        "{detail} · Key gen {key_gen} · {} cached ({} / 2.0 GB LRU cap) · \
                         HMAC-SHA256 filenames.",
                        Format::plural(live_entries, "prefix", "prefixes"),
                        Format::bytes(live_bytes),
                    ),
                    controls,
                    cx,
                )];
                if let Some(err) = last_err {
                    rows.push(Row::kv_sub(
                        "Last KV Cache Runtime Error",
                        err,
                        "Action needed",
                        cx,
                    ));
                }
                ("studio-kv-cache-group", rows)
            }
            StudioToolTab::PowerTools => {
                let (thinking_budget, rep_guard) =
                    (ui.thinking_budget_tokens, ui.repetition_guard_enabled);
                (
                    "studio-power-tools-group",
                    vec![
                        Row::sub(
                            "Thinking Budget Cap (DesktopService Request Policy)",
                            format!(
                                "Saved policy: {} · Persisted to local-inference-policy.json and \
                                 exposed via DesktopService::apply_local_inference_request_policy \
                                 for cloak-door / local chat runtime callers (model adherence \
                                 depends on local backend).",
                                if thinking_budget == 0 {
                                    "Off (0 tokens)".into()
                                } else {
                                    Format::plural(thinking_budget as usize, "token", "tokens")
                                }
                            ),
                            choice_strip(
                                "think-cap",
                                &[
                                    (0u32, "Off"),
                                    (1024, "1024"),
                                    (2048, "2048"),
                                    (4096, "4096"),
                                ],
                                thinking_budget,
                                |t, cap, cx| {
                                    let lbl = if cap == 0 {
                                        "Off".into()
                                    } else {
                                        cap.to_string()
                                    };
                                    let msg = format!(
                                        "Saved thinking budget cap ({lbl}) on DesktopService \
                                         local inference policy."
                                    );
                                    t.update_inference_policy_async(
                                        move |p| p.thinking_budget_tokens = cap,
                                        msg,
                                        cx,
                                    );
                                },
                                cx,
                            ),
                            cx,
                        ),
                        Row::sub(
                            "Repetition-Loop Circuit Breaker (DesktopService Post-Response Policy)",
                            format!(
                                "Saved policy: {} · Persisted to local-inference-policy.json and \
                                 exposed via DesktopService::guard_local_completion_text / \
                                 guard_local_completion_json for local chat runtime callers.",
                                Format::pick(rep_guard, "Enabled", "Disabled")
                            ),
                            policy_btn(
                                "power-repetition-guard",
                                Format::pick(rep_guard, "Disable Guard", "Enable Guard"),
                                Btn::Ghost,
                                !rep_guard,
                                |p, n| p.repetition_guard_enabled = n,
                                Format::pick(
                                    rep_guard,
                                    "Saved Repetition-Loop Circuit Breaker (disabled) on \
                                     DesktopService local inference policy.",
                                    "Saved Repetition-Loop Circuit Breaker (enabled) on \
                                     DesktopService local inference policy.",
                                ),
                            ),
                            cx,
                        ),
                    ],
                )
            }
            StudioToolTab::StagedDecision => {
                let staged_decision = ui.staged_decision_enabled;
                let nemotron_installed = ui
                    .observed_model_statuses
                    .values()
                    .any(|st| st.installed && st.spec.id.to_ascii_lowercase().contains("nemotron"));
                (
                    "studio-staged-decision-group",
                    vec![Row::sub(
                        "Staged Decision Model (NVIDIA Nemotron-3.5-Decision-8B-NVFP4 · \
                         Backend-Dependent)",
                        format!(
                            "{} Staged decisions require an NVIDIA Blackwell GPU via vLLM or \
                             SGLang serving /v1/systemone.",
                            Format::pick(
                                nemotron_installed,
                                "Weights detected on disk.",
                                "Weights are not staged on disk."
                            )
                        ),
                        policy_btn(
                            "staged-decision-toggle",
                            Format::pick(
                                staged_decision,
                                "Disable Preference",
                                "Enable Preference",
                            ),
                            Btn::Ghost,
                            !staged_decision,
                            |p, n| p.staged_decision_enabled = n,
                            if staged_decision {
                                "Disabled Staged Decision preference in local inference policy."
                            } else if nemotron_installed {
                                "Saved Staged Decision preference (applies when staged runner is \
                                 active)."
                            } else {
                                "Saved Staged Decision preference (inactive until \
                                 Nemotron-3.5-Decision-8B is installed)."
                            },
                        ),
                        cx,
                    )],
                )
            }
            StudioToolTab::StudioInspector => unreachable!(),
        };
        let group = UiSurface::group_rows(gid, rows, cx);
        if active_studio == StudioToolTab::LoraSpeculative {
            UiSurface::col()
                .child(group)
                .child(self.render_lora_studio_panel(cx))
                .into_any_element()
        } else {
            group.into_any_element()
        }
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

    /// Attaches one per-window observer to `self.session` so policy downgrades (`Local only`,
    /// `Anonymous cloud`, or `Offline Session`) immediately abort in-flight downloads and Swarm.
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
            if this.service.secrets_broker_enforce_policy_or_lock(
                live.locked,
                live.security_profile,
                live.offline_session_enforced,
            ) {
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
            #[cfg(feature = "pack-p2p-serving")]
            {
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
            }
            #[cfg(not(feature = "pack-p2p-serving"))]
            if blocked {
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
            if s._session_policy_sub.is_some() {
                return;
            }
            s._session_policy_sub = Some(sub);
            s.engines.last_service_generation = initial_svc_gen;
            if s.engines._workspace_sphere_sub.is_none() {
                s.engines._workspace_sphere_sub = Some(ent_cx.observe(&ws_entity, |st, ws, cx| {
                    if ws.read(cx).active_sphere != CloakSphere::Local
                        && st.engines.scanning_servers
                    {
                        st.engines.cancel_server_scan();
                    }
                }));
            }
        });
    }

    pub(crate) fn inspect_aborted_model_on_disk_async(
        &self,
        spec: CatalogModelSpec,
        models_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let ent = local_ui_entity(&self.window_id, cx);
        // A rescan may supersede this read before the new partial is visible.
        let captured_scan_gen = ent.update(cx, |s, _| {
            s.pending_model_inspections
                .insert(spec.id.clone(), spec.clone());
            s.model_disk_scan_gen
        });
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { inspect_model_on_disk(&models_dir, spec) })
                .await;
            let matched = weak_ent
                .update(cx, |s, cx| {
                    if s.model_disk_scan_gen != captured_scan_gen {
                        return false;
                    }
                    s.pending_model_inspections.remove(&status.spec.id);
                    if s.active_download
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

    pub(crate) fn refresh_local_models_disk_status(&self, cx: &mut Context<Self>) {
        let models_dir = self.local_models_dir();
        let ent = local_ui_entity(&self.window_id, cx);
        let (captured_gen, captured_kv_gen, import_gen, previous, pending) =
            ent.update(cx, |s, _| {
                s.model_disk_scan_gen = s.model_disk_scan_gen.saturating_add(1);
                s.local_models_dir_scanned = true;
                (
                    s.model_disk_scan_gen,
                    s.kv_cache_gen,
                    (!s.studio_importing).then_some(s.studio_import_gen),
                    s.observed_model_statuses.clone(),
                    s.pending_model_inspections.clone(),
                )
            });
        let svc_bg = self.service.clone();
        Self::run_model_job(
            &ent,
            (|s| &mut s.model_disk_scan_gen, captured_gen),
            move || {
                let mut found = scan_local_models_dir_readonly(&models_dir);
                if models_dir.is_dir() {
                    for spec in pending.values().chain(previous.values().map(|st| &st.spec)) {
                        if !found.contains_key(&spec.id) {
                            let st = inspect_model_on_disk(&models_dir, spec.clone());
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
                let _ = svc_bg.model_share_sync_pinned_adopted_models();
                (
                    (found, previous, pending),
                    kv_snap,
                    svc_bg.local_inference_policy(),
                    svc_bg.studio_list_imported_models(),
                    svc_bg.studio_list_pinned_artifacts(),
                )
            },
            move |s, (models, kv_snap, inf_policy, imported_models, pinned_store)| {
                let (mut scanned, previous, pending) = models;
                for id in pending.keys() {
                    s.pending_model_inspections.remove(id);
                }
                // Keep results received after the scan began. Unchanged rows still follow disk deletions.
                for (id, live) in &s.observed_model_statuses {
                    if previous.get(id) != Some(live) {
                        scanned.insert(id.clone(), live.clone());
                    }
                }
                let changed = s.observed_model_statuses.len() != scanned.len()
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
                changed
            },
            cx,
        );
    }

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
        if ent
            .read(cx)
            .active_download
            .as_ref()
            .is_some_and(|dl| dl.matches_model(model_id, pinned_id.as_deref()))
        {
            return self.set_local_status_notice(
                format!("Cancel the active download for {display_name} before deleting it."),
                cx,
            );
        }
        let models_dir = self.local_models_dir();
        self.set_local_status_notice(format!("Removing {display_name} from local disk…"), cx);
        let (req_id, del_id, name) = (
            model_id.to_owned(),
            target_id.clone(),
            display_name.to_owned(),
        );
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
                            set_model_download_notice(s, format!("Could not delete {name}: {err}"));
                            return;
                        }
                    };
                    for id in [target_id, req_id] {
                        s.observed_model_statuses.remove(&id);
                        if s.selected_model_id.as_ref() == Some(&id) {
                            s.selected_model_id = None;
                        }
                    }
                    let files = Format::plural(out.removed_files.len(), "file", "files");
                    let kept = out.preserved_sidecars.len();
                    set_model_download_notice(
                        s,
                        if out.removed_files.is_empty() && !out.removed_dir {
                            format!("{name} was already absent from disk.")
                        } else if kept == 0 {
                            format!("Deleted {name} ({files}).")
                        } else {
                            format!("Deleted {name} ({files}, preserved {kept} shared sidecar).")
                        },
                    );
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
            set_model_download_notice(s, reason);
            cx.notify();
            aborted
        });
        if let Some((spec, dir)) = aborted {
            self.inspect_aborted_model_on_disk_async(spec, dir, cx);
        }
        cx.notify();
    }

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
        if ent
            .read(cx)
            .active_download
            .as_ref()
            .is_some_and(|dl| dl.matches_model(model_id, pinned_id))
        {
            return self.cancel_active_model_download(cx);
        }
        let Some(spec) = pinned_spec else {
            return self.update_local_ui(cx, |s| {
                s.blocked_download_label = None;
                set_model_download_notice(
                    s,
                    format!(
                        "{display_name} does not have an active direct-download manifest in \
                         cloak-core yet (preview only — no network bytes downloaded). Copy the \
                         Hugging Face URL or import local GGUF / MLX files in Model Studio."
                    ),
                );
            });
        };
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
        if ent
            .read(cx)
            .observed_model_statuses
            .get(&spec.id)
            .is_some_and(|st| st.installed)
        {
            let msg = format!("Files for {display_name} are already present on disk.");
            return self.update_local_ui(cx, |s| set_model_download_notice(s, msg));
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

    pub(crate) fn cancel_active_model_download(&mut self, cx: &mut Context<Self>) {
        let ent = local_ui_entity(&self.window_id, cx);
        let cancel_info = ent.update(cx, |s, cx| {
            let dl = s.active_download.as_mut()?;
            if dl.cancelling {
                return None;
            }
            dl.request_cancel();
            let info = (
                dl.generation,
                dl.display_name.clone(),
                dl.spec.clone(),
                dl.models_dir.clone(),
            );
            set_model_download_notice(s, format!("Cancelling download for {}…", info.1));
            cx.notify();
            Some(info)
        });
        cx.notify();
        let Some((cancel_gen, display_name, spec, models_dir)) = cancel_info else {
            return;
        };
        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2_500))
                .await;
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
            if let Some(abort_gen) = abort_gen {
                finish_aborted_download_inspect(
                    (weak_ent, weak_self),
                    (models_dir, spec),
                    abort_gen,
                    &display_name,
                    false,
                    cx,
                )
                .await;
            }
        })
        .detach();
    }

    pub(crate) fn start_model_download_request(
        &mut self,
        req: ModelDownloadRequest,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) || self.model_service_generation().is_none() {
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
                    self.update_local_ui(cx, |s| set_model_download_notice(s, reason));
                }
            };
        }
        let new_spec_id = req.spec.id.clone();
        let (next_gen, superseded) = ent.update(cx, |s, _| {
            let prev = s.active_download.take().and_then(|mut old| {
                old.cancel_and_abort();
                (old.spec.id != new_spec_id).then_some((old.spec.clone(), old.models_dir.clone()))
            });
            s.download_gen = s.download_gen.saturating_add(1);
            (s.download_gen, prev)
        });
        if let Some((prev_spec, prev_dir)) = superseded {
            self.inspect_aborted_model_on_disk_async(prev_spec, prev_dir, cx);
        }
        let (active, rx) = match spawn_model_download(self.service.runtime_bridge(), next_gen, req)
        {
            Ok(pair) => pair,
            Err(ModelDownloadStartError::PolicyBlocked(reason)) => {
                return self.update_local_ui(cx, |s| {
                    s.blocked_download_label = Some(display_name);
                    set_model_download_notice(s, reason);
                });
            }
            Err(ModelDownloadStartError::InvalidManifest(reason)) => {
                return self.update_local_ui(cx, |s| set_model_download_notice(s, reason));
            }
        };
        let disk = (active.models_dir.clone(), active.spec.clone());
        ent.update(cx, |s, cx| {
            s.blocked_download_label = None;
            set_model_download_notice(
                s,
                format!(
                    "Connecting to download {display_name} ({} across {})…",
                    Format::bytes(active.total_bytes),
                    Format::plural(active.total_files, "file", "files")
                ),
            );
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
                        Ok(ModelDownloadEvent::Progress(p)) => latest_progress = Some(p),
                        Ok(ModelDownloadEvent::Finished(o)) => break (Some(*o), false),
                        Err(smol::channel::TryRecvError::Empty) => break (None, false),
                        Err(smol::channel::TryRecvError::Closed) => break (None, true),
                    }
                };
                if let Some(prog) = latest_progress {
                    let progress_notice = format_download_progress_notice(&display_name, &prog);
                    let keep = weak_ent
                        .update(cx, |s, cx| {
                            let dl = s.active_download.as_mut()?;
                            if s.download_gen != next_gen || dl.generation != next_gen {
                                return None;
                            }
                            dl.last_progress = Some(prog);
                            if !dl.cancelling {
                                set_model_download_notice(s, progress_notice);
                            }
                            cx.notify();
                            Some(())
                        })
                        .ok()
                        .flatten()
                        .is_some();
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                    if !keep && finished_outcome.is_none() {
                        break;
                    }
                }
                if let Some(outcome) = finished_outcome {
                    let mut should_refresh = false;
                    let _ = weak_ent.update(cx, |s, cx| {
                        if s.download_gen != next_gen {
                            return;
                        }
                        if let Some(mut dl) = s.active_download.take() {
                            dl.mark_finished();
                        }
                        let (status, notice) = match outcome {
                            ModelDownloadOutcome::Completed { receipt, status } => {
                                should_refresh = true;
                                let notice = if status.installed {
                                    format!(
                                        "Installed and verified {display_name} ({} across {}, \
                                         SHA-256 receipt {}).",
                                        Format::bytes(receipt.total_bytes),
                                        Format::plural(receipt.files.len(), "file", "files"),
                                        receipt.receipt_id
                                    )
                                } else {
                                    format!(
                                        "Verification incomplete for {display_name} ({} on disk). \
                                         Try downloading again.",
                                        Format::bytes(status.installed_bytes)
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
                                status,
                                ..
                            } => {
                                eprintln!("cloak-desktop: model download failed ({kind:?})");
                                (
                                    status,
                                    format!("Download failed for {display_name}: {message}"),
                                )
                            }
                        };
                        record_observed_model_status(&mut s.observed_model_statuses, status);
                        set_model_download_notice(s, notice);
                        cx.notify();
                    });
                    notify_models(&weak_self, should_refresh, cx);
                    break;
                }
                if disconnected {
                    let err_gen = weak_ent
                        .update(cx, |s, cx| {
                            if s.download_gen != next_gen || s.active_download.is_none() {
                                return None;
                            }
                            let generation = abort_download(s);
                            set_model_download_notice(
                                s,
                                format!(
                                    "Download stopped unexpectedly for {display_name}. \
                                     Inspecting saved files on disk…"
                                ),
                            );
                            cx.notify();
                            Some(generation)
                        })
                        .ok()
                        .flatten();
                    let _ = weak_self.update(cx, |_, cx| cx.notify());
                    if let Some(err_gen) = err_gen {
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
}

#[cfg(feature = "pack-p2p-serving")]
impl WorkspaceWindow {
    pub(super) fn is_swarm_visible(&self, cx: &App) -> bool {
        !self.session.read(cx).locked
            && !self.is_any_break_ui_active(cx)
            && self.active_sphere == CloakSphere::Local
            && cx
                .try_global::<crate::spheres::local::state::LocalWorkspaceGlobal>()
                .and_then(|g| g.windows.get(&self.window_id))
                .is_some_and(|e| e.read(cx).active_page == LocalPage::Swarm)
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
        let task = self.begin_swarm_task(
            slot,
            |s| {
                s.busy.insert(slot);
                prepare(s);
            },
            cx,
        );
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
            |s| match slot {
                SwarmGen::Stop | SwarmGen::StopSeeds => {
                    s.busy.insert(slot);
                }
                SwarmGen::NostrFace => {
                    s.abort_slot(SwarmGen::NostrRelay);
                    s.bump(SwarmGen::NostrRelay);
                    cancel_slot = Some(s.slot_abort(slot));
                }
                SwarmGen::NostrRelay => {
                    s.abort_slot(SwarmGen::NostrFace);
                    s.bump(SwarmGen::NostrFace);
                    cancel_slot = Some(s.slot_abort(slot));
                }
                SwarmGen::PirateFaceLookup => {
                    s.pirateface_lookup = None;
                    cancel_slot = Some(s.slot_abort(slot));
                }
                SwarmGen::SnapshotSync
                | SwarmGen::PirateFace
                | SwarmGen::LiveBrowse
                | SwarmGen::Endangered
                | SwarmGen::ShaFind => cancel_slot = Some(s.slot_abort(slot)),
                _ => {}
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
            let snap = refresh.then(|| svc.model_share_snapshot().ok()).flatten();
            (outcome, snap)
        });
        let weak_ui = local_ui_entity(&self.window_id, cx).downgrade();
        cx.spawn(async move |weak_self, cx| {
            let (outcome, fresh_snap) = job
                .await
                .unwrap_or_else(|_| (Err("policy sync interrupted".into()), None));
            let Some(()) = task.update(cx, |s| {
                if s.runtime_rev == revision
                    && let Some(snap) = fresh_snap
                {
                    s.apply_runtime(snap);
                }
                s.teardown_in_flight = false;
            }) else {
                return;
            };
            match outcome {
                Err(err) => {
                    set_weak_ui_notice(&weak_ui, format!("Swarm policy sync failed: {err}"), cx);
                }
                Ok(out) if out.stopped_live > 0 => set_weak_ui_notice(
                    &weak_ui,
                    format!(
                        "Privacy mode tightened: stopped {} active Swarm {}.",
                        out.stopped_live,
                        Format::pick(out.stopped_live == 1, "transfer", "transfers")
                    ),
                    cx,
                ),
                Ok(_) if downgraded_active => {
                    let _ = weak_ui.update(cx, |u, cx| {
                        if !u
                            .status_notice
                            .as_deref()
                            .is_some_and(|m| m.contains("Privacy mode tightened"))
                        {
                            u.status_notice = Some(
                                "Privacy mode tightened: paused external Swarm sync and P2P \
                                 actions."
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
            |s, res| {
                let notice = res
                    .as_ref()
                    .err()
                    .map(|e| format!("Catalog search failed: {e}"));
                s.offline_catalog = res.ok().flatten();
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
        let (need_cache, need_policy, revision) = {
            let s = sw.read(cx);
            (
                s.nostrface_catalog.is_none(),
                !s.policy_hydrated,
                s.runtime_rev,
            )
        };
        let pending_write = cx.global::<SwarmUiGlobal>().last_policy_write.clone();
        let epoch = self.session.read(cx).policy_epoch;
        let task = self.begin_swarm_task(SwarmGen::Snapshot, |_| {}, cx);
        let svc = self.service.clone();
        let proposals_epoch = svc.model_share_proposals_epoch();
        cx.spawn(async move |weak_self, cx| {
            if need_policy && let Some(write) = pending_write {
                let _ = write.recv().await;
            }
            let (posture, inventory, info, active, tor_ready, proposals, cached_nf, seeding_policy) =
                cx.background_executor()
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
                        ui.swarm_storage_budget_gib = (policy.storage_budget_bytes >> 30).min(1000);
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

    pub(super) fn persist_swarm_seeding_policy_async(
        &self,
        setting: SeedSetting,
        cx: &mut Context<Self>,
    ) {
        let ui = local_ui_entity(&self.window_id, cx);
        let u = ui.read(cx);
        let cap = u64::from(u.swarm_upload_kib_s) * 1024;
        let budget = u.swarm_storage_budget_gib << 30;
        let rescue = u.swarm_endangered_rescue && u.swarm_seeding_enabled;
        let epoch = self.session.read(cx).policy_epoch;
        let task = self.begin_swarm_task(SwarmGen::PolicySave, |s| s.policy_hydrated = true, cx);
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

    pub(super) fn check_swarm_seed_permissions(&self, rescue: bool, cx: &mut Context<Self>) {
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
                    || s.is_busy(SwarmGen::Start)
                    || s.is_busy(SwarmGen::Stop)
                    || s.is_busy(SwarmGen::StopSeeds)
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
                                && s.seed_blocks.as_ref().is_some_and(|b| !b.contains_key(id))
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

    fn ensure_swarm_transfer_poller(&self, cx: &mut Context<Self>) {
        if !self.is_swarm_visible(cx) {
            return;
        }
        let swarm_ent = swarm_ui_entity(&self.window_id, cx);
        let Some(captured_poll_gen) = swarm_ent.update(cx, |s, _| {
            (!s.poll_active).then(|| {
                s.poll_active = true;
                s.bump(SwarmGen::Poll)
            })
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
                let Some(current) = poll_revision(cx) else {
                    break;
                };
                if current != rev {
                    continue;
                }
                let mut notice = None;
                let keep_polling = weak_sw
                    .update(cx, |s, cx| {
                        match snap {
                            Ok(snap_ok) => {
                                consecutive_errs = 0;
                                notice = s.last_completed_download(&snap_ok).map(|repo| {
                                    format!(
                                        "Verified Swarm download for {repo} committed — click \
                                         Adopt & Use in Chat below."
                                    )
                                });
                                s.poll_active = has_live_transfers(&snap_ok.live_transfers);
                                s.apply_runtime(snap_ok);
                                cx.notify();
                            }
                            Err(err) => {
                                consecutive_errs = consecutive_errs.saturating_add(1);
                                if consecutive_errs >= 3 {
                                    notice =
                                        Some(format!("Could not refresh Swarm transfers: {err}"));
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

    pub(super) fn swarm_live_policy(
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

    fn trigger_swarm_feed<
        T: Send + 'static,
        F: Future<Output = Result<T, OpenFaceError>> + Send + 'static,
    >(
        &mut self,
        slot: SwarmGen,
        allow_tor: bool,
        name: &'static str,
        fetch: impl FnOnce(ModelShareService, Option<String>, bool, SecurityProfile, bool) -> F,
        store: impl FnOnce(&mut SwarmUiState, T) -> usize + 'static,
        cx: &mut Context<Self>,
    ) {
        let (mirror, via_tor) = self.current_mirror_and_tor(cx);
        let Some((profile, offline)) = self.swarm_live_policy(allow_tor || via_tor, cx) else {
            return;
        };
        let fut = fetch(
            self.service.model_share_service(),
            mirror,
            via_tor,
            profile,
            offline,
        );
        self.spawn_swarm_tokio(
            slot,
            fut,
            move |s, res| catalog_notice(name, res.map(|v| store(s, v))),
            cx,
        );
    }

    pub(super) fn trigger_openface_snapshot_sync(&mut self, cx: &mut Context<Self>) {
        let Some((profile, offline)) = self.swarm_live_policy(true, cx) else {
            return;
        };
        let (mirror, via_tor) = self.current_mirror_and_tor(cx);
        let share = self.service.model_share_service();
        self.spawn_swarm_tokio(
            SwarmGen::SnapshotSync,
            async move {
                share
                    .sync_offline_snapshot_with_tor(
                        mirror.as_deref(),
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
                        Format::thousands(sync.verified_entries as u64)
                    ),
                    Err(err) => format!("OpenFace snapshot sync failed: {err}"),
                };
                (Some(msg), true)
            },
            cx,
        );
    }

    pub(super) fn trigger_pirateface_home_fetch(&mut self, cx: &mut Context<Self>) {
        self.trigger_swarm_feed(
            SwarmGen::PirateFace,
            false,
            "PirateFace Spotlight",
            |share, _, tor, p, off| async move {
                share
                    .fetch_pirateface_home_with_tor(None, tor, p, off)
                    .await
            },
            |s, h| s.pirateface_home.insert(h).spotlights.len(),
            cx,
        );
    }

    pub(super) fn trigger_nostrface_catalog_fetch(&mut self, cx: &mut Context<Self>) {
        self.trigger_swarm_feed(
            SwarmGen::NostrFace,
            true,
            "NostrFace",
            |share, _, tor, p, off| async move {
                share
                    .fetch_nostrface_catalog_with_tor(None, tor, p, off)
                    .await
            },
            |s, nf| s.nostrface_catalog.insert(nf).entries.len(),
            cx,
        );
    }

    pub(super) fn trigger_nostrface_relay_fetch(&mut self, cx: &mut Context<Self>) {
        self.trigger_swarm_feed(
            SwarmGen::NostrRelay,
            true,
            "Nostr relays",
            |share, _, tor, p, off| async move {
                share
                    .fetch_nostrface_from_relays_with_tor(None, 300, tor, p, off)
                    .await
            },
            |s, nf| s.nostrface_catalog.insert(nf).entries.len(),
            cx,
        );
    }

    pub(super) fn run_offline_swarm_lookup<
        T: Send + 'static,
        E: std::fmt::Display + Send + 'static,
    >(
        &mut self,
        slot: SwarmGen,
        pick: fn(&LocalUiState) -> &Option<Entity<InputState>>,
        dest: fn(&mut SwarmUiState) -> &mut Option<T>,
        work: fn(&ModelShareService, &str) -> Result<T, E>,
        (empty_msg, ok_msg, err_prefix): (Option<&'static str>, &'static str, &'static str),
        cx: &mut Context<Self>,
    ) {
        if empty_msg.is_none() && !self.is_swarm_visible(cx) {
            return;
        }
        let raw = read_input_trimmed(pick(local_ui_entity(&self.window_id, cx).read(cx)), cx);
        if let Some(msg) = empty_msg.filter(|_| raw.is_empty()) {
            return self.set_local_status_notice(msg.into(), cx);
        }
        let clear_first = empty_msg.is_none();
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            slot,
            move |s| {
                if clear_first {
                    *dest(s) = None;
                }
            },
            move || work(&share, &raw),
            move |s, res| {
                let msg = match res {
                    Ok(v) => {
                        *dest(s) = Some(v);
                        ok_msg.into()
                    }
                    Err(e) => format!("{err_prefix} {e}"),
                };
                (Some(msg), false)
            },
            cx,
        );
    }

    pub(super) fn verify_swarm_pointer(&mut self, cx: &mut Context<Self>) {
        self.run_offline_swarm_lookup(
            SwarmGen::PointerVerify,
            |u| &u.swarm_pointer_input,
            |s| &mut s.verified_pointer,
            ModelShareService::verify_serverless_pointer,
            (
                None,
                "Signature verified offline.",
                "Could not verify the signed record.",
            ),
            cx,
        );
    }

    pub(super) fn find_swarm_sha256(&mut self, cx: &mut Context<Self>) {
        self.run_offline_swarm_lookup(
            SwarmGen::Sha256Find,
            |u| &u.swarm_offline_sha256_input,
            |s| &mut s.sha256_lookup,
            ModelShareService::find_sha256_provenance_offline,
            (
                None,
                "Local SHA-256 search finished.",
                "Could not look up this SHA-256.",
            ),
            cx,
        );
    }

    pub(super) fn trigger_pirateface_lookup(&mut self, cx: &mut Context<Self>) {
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
                        let repo = Format::middle_truncate(&listing.repo_id, 34);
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

    pub(super) fn set_pending_p2p_target(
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
                s.arm_abort(SwarmGen::Start, move || {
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
                s.disarm_slot(SwarmGen::Start);
                let authorized =
                    consent && seed_consent.is_none_or(|g| s.is_gen(SwarmGen::StopSeeds, g));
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

    pub(super) fn start_swarm_download_target(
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
        let repo_label = Format::middle_truncate(target.repo_id(), 28);
        let p2p = transport_mode == DownloadTransportMode::P2pConfined;
        let mode = Format::pick(p2p, "confined P2P", "8x parallel HTTPS");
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
                            preverified_event: preverified_event.map(|e| *e),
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
                    Format::middle_truncate(&st.repo_id, 28),
                    Format::middle_truncate(&st.id, 16),
                    Format::bytes(st.total_bytes)
                )
            },
            move |err| format!("Could not start Swarm transfer for {repo_label}: {err}"),
            cx,
        );
    }

    pub(super) fn stop_swarm_transfers_async(
        &mut self,
        target_id: Option<String>,
        pause: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let svc = self.service.clone();
        let seed_gen = swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| {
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
                s.abort_slot(SwarmGen::Start);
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
                    (Ok(1), Some((install, repo))) if s.is_gen(SwarmGen::StopSeeds, seed_gen) => {
                        s.paused_seed_installs.insert(install);
                        format!("Paused seeding for {}.", Format::middle_truncate(&repo, 28))
                    }
                    (Ok(n), _) => format!(
                        "Stopped {}.",
                        Format::plural(n, "Swarm transfer", "Swarm transfers")
                    ),
                    (Err(err), _) => format!("Could not confirm the transfer stopped. {err}"),
                };
                (Some(msg), true)
            },
            cx,
        );
    }

    pub(super) fn stop_active_swarm_seeds_async(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            s.paused_seed_installs.clear();
            s.rescue_install = None;
            s.bump(SwarmGen::SeedPermissions);
            if s.starting_seed.take().is_some() {
                s.abort_slot(SwarmGen::Start);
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
                        Format::plural(n, "active seed", "active seeds")
                    )),
                    Err(err) => Some(format!("Seed stop warning: {err}")),
                    Ok(_) => None,
                };
                (notice, true)
            },
            cx,
        );
    }

    pub(super) fn start_swarm_seed_async(&mut self, install_id: String, cx: &mut Context<Self>) {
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
            || state.is_busy(SwarmGen::Stop)
            || state.is_busy(SwarmGen::StopSeeds)
            || state.is_busy(SwarmGen::Start)
        {
            return;
        }
        let svc = self.service.clone();
        let (id_c, pending_id, cap_bps) = (
            install_id.clone(),
            install_id.clone(),
            u64::from(upload_kib) * 1024,
        );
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
                    Format::middle_truncate(&st.repo_id, 28)
                )
            },
            move |err| format!("Seeding refused for {install_id}: {err}"),
            cx,
        );
    }

    pub(crate) fn adopt_swarm_install_async(&mut self, install_id: String, cx: &mut Context<Self>) {
        let thread_id = self.service.workspace_agent_snapshot().active_thread_id;
        let task = self.begin_swarm_task(
            SwarmGen::Adopt,
            |s| s.running_adopt_id = Some(install_id.clone()),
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
                        Format::pick(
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
}

#[cfg(feature = "pack-p2p-serving")]
fn stop_owned_transfer(svc: &DesktopService, id: String) {
    let service = svc.clone();
    drop(svc.runtime_bridge().spawn(async move {
        let _ = service
            .model_share_service()
            .stop_transfers(Some(&id))
            .await;
    }));
}

#[cfg(feature = "pack-p2p-serving")]
fn set_weak_ui_notice(weak_ui: &WeakEntity<LocalUiState>, msg: String, cx: &mut AsyncApp) {
    let _ = weak_ui.update(cx, |u, cx| {
        u.status_notice = Some(msg);
        cx.notify();
    });
}

#[cfg(feature = "pack-p2p-serving")]
struct SwarmTask {
    state: WeakEntity<SwarmUiState>,
    slot: SwarmGen,
    generation: u64,
}

#[cfg(feature = "pack-p2p-serving")]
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
            s.disarm_slot(self.slot);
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

fn set_model_download_notice(s: &mut LocalUiState, msg: String) {
    s.model_download_notice = Some(msg.clone());
    s.status_notice = Some(msg);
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
            set_model_download_notice(s, notice);
            cx.notify();
            true
        })
        .unwrap_or(false);
    if matched {
        notify_models(&weak_self, refresh, cx);
    }
}

fn render_models_return_bar(
    ret_label: &'static str,
    ret_url: &'static str,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    UiSurface::bar()
        .justify_between()
        .px_3()
        .py_1p5()
        .rounded(px(8.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w_0().child(UiSurface::quiet(
            format!("Opened from {ret_label} · Return route: {ret_url}"),
            cx,
        )))
        .child(
            Btn::act(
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

pub(super) fn choice_strip<T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    items: &[(T, &'static str)],
    active: T,
    f: impl Fn(&mut WorkspaceWindow, T, &mut Context<WorkspaceWindow>) + 'static,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    SectionTabs::view_choices(prefix, items, active, f, cx)
}

pub(super) fn model_card(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::titled_card(id, title, Some(subtitle.into()), None, cx)
}

fn download_mode(profile: SecurityProfile, offline: bool) -> (&'static str, PrivacyBadgeTone) {
    match (offline, profile) {
        (true, _) => ("Offline Session", PrivacyBadgeTone::LocalOnly),
        (false, SecurityProfile::PrivateCloud) => ("Direct HTTPS", PrivacyBadgeTone::PrivateCloud),
        (false, SecurityProfile::AnonCloud) => ("Anon cloud", PrivacyBadgeTone::AnonymousTor),
        (false, SecurityProfile::LocalOnly) => ("Local only", PrivacyBadgeTone::LocalOnly),
    }
}

fn is_model_selected(m: &LocalModelEntry, selected_id: Option<&str>) -> bool {
    selected_id.is_some_and(|sel| sel == m.id || m.pinned_catalog_id.as_deref() == Some(sel))
}

fn render_model_source_row(
    id: impl Into<String>,
    m: &LocalModelEntry,
    show_inline_url: bool,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let id = id.into();
    let label = format!(
        "Repo: {} · rev {} · {}",
        Format::middle_truncate(&m.repo, 40),
        Format::middle_truncate(&m.revision, 12),
        m.license
    );
    if show_inline_url {
        return render_wrapped_url_row(id, &label, &m.download_url, cx);
    }
    let (mut details, url) = (label.clone(), m.download_url.clone());
    if m.pinned_files.is_empty() {
        details.push_str(&format!("\n{url}"));
    }
    for f in &m.pinned_files {
        let f_url = f.download_url(DEFAULT_HUGGINGFACE_BASE_URL);
        let (p, sz, sha) = (&f.path, Format::bytes(f.size), &f.sha256);
        details.push_str(&format!("\n\n{p} ({sz})\n{f_url}\nsha256: {sha}"));
    }
    let copy = CopySecretButton::labeled(format!("copy-url-{id}"), "Copy URL", url, false);
    let src_lbl = Format::pick(m.pinned_files.is_empty(), "Source", "Source & SHA-256");
    let pop = Popover::new(format!("{id}-src"))
        .anchor(Anchor::TopRight)
        .trigger(
            Button::new(format!("{id}-src-btn"))
                .xsmall()
                .ghost()
                .label(src_lbl)
                .accessibility_label(format!("Source and hashes for {}", m.display_name)),
        )
        .content(move |_, w, cx| {
            let text = UiSurface::selectable_mono(format!("{id}-src-text"), details.clone(), cx);
            ConfirmSheet::clamped_scroll(format!("{id}-src-scroll"), w)
                .w((w.viewport_size().width - px(32.)).min(px(360.)))
                .child(text)
        });
    UiSurface::bar()
        .justify_between()
        .child(UiSurface::quiet(label, cx).flex_1().min_w(px(140.)))
        .child(Btn::pair(pop, copy))
}

fn render_recommended_model_card(
    rec: &LocalModelEntry,
    host_ram_gib: u32,
    free: Option<u64>,
    active_dl: Option<&ActiveDownloadView>,
    policy: (SecurityProfile, bool, bool),
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let rec_active =
        active_dl.filter(|a| a.matches_model(&rec.id, rec.pinned_catalog_id.as_deref()));
    let shortfall = rec.disk_shortfall(free).unwrap_or(0);
    UiSurface::titled_card(
        "local-models-recommended-card",
        format!("Hardware-Matched Pick · {}", rec.display_name),
        Some(rec.summary.clone().into()),
        rec.more_info("recommended"),
        cx,
    )
    .child(
        UiSurface::bar()
            .justify_between()
            .child(
                UiSurface::quiet(
                    format!(
                        "{} · {} · {}",
                        model_requirements(rec),
                        rec.fit_label(host_ram_gib, free),
                        rec.license
                    ),
                    cx,
                )
                .min_w_0()
                .max_w_full(),
            )
            .child(model_download_button(
                rec, rec_active, true, shortfall, policy, cx,
            )),
    )
    .children(model_download_details(rec, rec_active, cx))
    .child(render_model_source_row(
        "recommended-model-url",
        rec,
        rec_active.is_some() || (!rec.installed && rec.has_partials),
        cx,
    ))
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
    let card = UiSurface::titled_card(
        "local-models-high-ram-abliterated-card",
        "DeepSeek V4.1 Flash 1214 Abliterated (MLX · 256 GB+ Mac)",
        Some(
            "Opt-in abliterated 763B MLX (MIT · gated Hugging Face access). Serve externally via \
         Lazarus-931/mlx-vlm@wip/deepseek-v41-support (mtp.* DSpark blocks discarded; \
         peak RAM and tok/s unmeasured; refusal guardrails reduced)."
                .into(),
        ),
        first.more_info("mlx"),
        cx,
    )
    .children(tiers.map(|m| {
        let fit = if host_ram_gib < m.min_ram_gib {
            format!("Needs {} GB RAM", m.min_ram_gib)
        } else {
            Format::pick(
                best_abliterated_id == Some(m.id.as_str()),
                "Best fit",
                "Fits RAM",
            )
            .into()
        };
        UiSurface::quiet(
            format!(
                "{} · {:.1} GB download · {fit}",
                m.display_name, m.download_gb
            ),
            cx,
        )
    }))
    .child(render_wrapped_url_row(
        "models-high-ram-mlx-url",
        "Gated Hugging Face repository",
        &first.download_url,
        cx,
    ));
    Some(card.child(Btn::v_ghost(
        "models-open-uncensored-tab",
        "Show in Uncensored / Abliterated",
        |this, cx| {
            this.update_local_ui(cx, |s| {
                s.model_category = ModelCategoryTab::UncensoredAbliterated
            });
        },
        cx,
    )))
}

#[cfg(feature = "pack-p2p-serving")]
#[derive(Clone, Copy)]
pub(super) struct SwarmDownloads {
    pub(super) name_limit: usize,
    pub(super) p2p: bool,
    pub(super) online_ok: bool,
    pub(super) posture_p2p_allowed: bool,
    pub(super) starting: bool,
}

#[cfg(feature = "pack-p2p-serving")]
impl SwarmDownloads {
    pub(super) fn p2p_allowed(self) -> bool {
        self.online_ok && self.posture_p2p_allowed
    }

    pub(super) fn label(self) -> &'static str {
        Format::pick(self.p2p, "P2P", "HTTPS 8x")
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
        Btn::of(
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
        format!(
            "Files are present on disk ({}).",
            Format::bytes(status.installed_bytes)
        )
    } else if saved > 0 {
        format!("Saved {} on disk for resume.", Format::bytes(saved))
    } else if status.has_partials {
        "Partial checkpoint ready to resume.".into()
    } else {
        Format::pick(
            unexpected,
            "Try downloading again.",
            "No partial bytes retained on disk.",
        )
        .into()
    };
    format!("{action} for {name}. {detail}")
}

pub(crate) fn render_active_download_progress(dl: &ActiveDownloadView, cx: &App) -> Div {
    let (pct, status_line) = active_download_line(dl);
    UiSurface::col()
        .gap_1()
        .child(UiSurface::quiet(status_line, cx))
        .when_some(pct, |col, p| {
            col.child(MeterCard::bar(p, NoticeTone::InfoBlue, cx))
        })
}

fn model_download_button(
    m: &LocalModelEntry,
    active: Option<&ActiveDownloadView>,
    recommended: bool,
    disk_shortfall: u64,
    (profile, offline, locked): (SecurityProfile, bool, bool),
    cx: &Context<WorkspaceWindow>,
) -> Button {
    let (model_id, display_name) = (m.id.clone(), m.display_name.clone());
    let id = if recommended {
        ElementId::from("models-top-download-btn")
    } else {
        ElementId::from(format!("model-dl-{}", m.id))
    };
    let is_cancelling = active.is_some_and(|a| a.cancelling);
    let is_pinned = m.pinned_catalog_id.is_some();
    let online_ok = direct_downloads_allowed(profile, offline);
    let blocked_online = !m.installed && active.is_none() && is_pinned && !online_ok;
    let blocked_disk = !m.installed && active.is_none() && is_pinned && disk_shortfall > 0;
    let label = if m.installed {
        Format::pick(m.is_external_decision, "Staged on disk", "Installed")
    } else if is_cancelling {
        "Cancelling…"
    } else if active.is_some() {
        Format::pick(recommended, "Cancel download", "Cancel")
    } else if !is_pinned {
        "Manual import"
    } else if m.has_partials {
        Format::pick(recommended, "Resume download", "Resume")
    } else {
        "Download"
    };
    let disabled = m.installed || is_cancelling || locked || blocked_online || blocked_disk;
    let tip = if blocked_online {
        Some(blocked_download_reason(profile, offline))
    } else if blocked_disk {
        Some(format!(
            "Not enough free disk space. {} to download.",
            LocalModelEntry::shortfall_label(disk_shortfall)
        ))
    } else {
        None
    };
    Btn::of(
        id,
        label,
        Btn::active_kind(!disabled && is_pinned),
        disabled,
        cx.listener(move |this, _, _, cx| {
            this.handle_model_download_click(&model_id, &display_name, cx);
        }),
    )
    .when_some(tip, |b, msg| b.tooltip(msg))
}

pub(crate) fn model_download_details(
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
    let status = if model.pinned_catalog_id.is_none() {
        "Check files in Model Studio"
    } else {
        "Download paused"
    };
    Some(UiSurface::quiet(
        format!("{status} · {} saved", Format::bytes(model.partial_bytes)),
        cx,
    ))
}

pub(crate) fn model_requirements(model: &LocalModelEntry) -> String {
    format!(
        "{} · {:.1} GB download · {:.1} GB memory to run",
        model.engine, model.download_gb, model.working_memory_gb
    )
}

fn render_model_row_card(
    m: &LocalModelEntry,
    (host_ram_gib, free, is_best_fit, is_selected): (u32, Option<u64>, bool, bool),
    active_download: Option<&ActiveDownloadView>,
    policy: (SecurityProfile, bool, bool),
    observed: &BTreeMap<String, cloak_core::models::InstalledModelStatus>,
    models_dir: &Path,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let locked = policy.2;
    let can_delete_curated = m
        .pinned_catalog_id
        .as_deref()
        .filter(|_| !locked)
        .and_then(|pid| observed.get(pid))
        .is_some_and(|st| st.installed || st.has_partials || st.installed_bytes > 0);
    let fits = host_ram_gib >= m.min_ram_gib;
    let disk_fit = m.disk_free_label(free);
    let disk_shortfall = m.disk_shortfall(free).unwrap_or(0);
    let row_active =
        active_download.filter(|a| a.matches_model(&m.id, m.pinned_catalog_id.as_deref()));
    let can_select = m.installed && m.chat_runnable && !m.is_external_decision;
    let mut meta = model_requirements(m);
    if m.context_tokens > 0 {
        meta.push_str(&format!(
            " · {} ctx",
            Format::thousands(m.context_tokens as u64)
        ));
    }
    let opt_in_tag = m
        .opt_in_large
        .then(|| format!("{} GB+ Opt-in", m.min_ram_gib.max(64)));
    let highlight = is_best_fit
        .then_some("Best fit")
        .or(m.highlight_tag.as_deref())
        .filter(|tag| !m.is_external_decision || !tag.contains("Decision"));
    for tag in [
        Some(m.memory_fit_label(host_ram_gib)),
        disk_fit.as_deref(),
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
        Btn::act(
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
        model_download_button(m, row_active, false, disk_shortfall, policy, cx)
    };

    let actions = UiSurface::row_wrap()
        .gap_1p5()
        .justify_end()
        .when(can_select, |bar| {
            let model_id = m.id.clone();
            let chat_id = m.pinned_catalog_id.clone().unwrap_or_else(|| m.id.clone());
            let name = m.display_name.clone();
            bar.child(Btn::of(
                format!("model-select-{}", m.id),
                Format::pick(is_selected, "Active", "Select"),
                Btn::Ghost,
                is_selected || locked,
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
                        .and_then(|t| t.route_change_prompt.clone());
                    this.update_local_ui(cx, |s| {
                        if let Some(prompt) = prompt {
                            s.status_notice = Some(prompt);
                        } else {
                            s.selected_model_id = Some(model_id.clone());
                            s.status_notice = Some(format!("Selected {name} for Local Chat."));
                        }
                    });
                }),
            ))
        })
        .when(can_delete_curated && row_active.is_none(), |bar| {
            let (model_id, name) = (m.id.clone(), m.display_name.clone());
            bar.child(Btn::act(
                format!("model-delete-{}", m.id),
                Format::pick(m.installed, "Delete", "Discard"),
                Btn::Danger,
                cx.listener(move |this, _, _, cx| {
                    this.delete_installed_local_model(&model_id, &name, cx)
                }),
            ))
        })
        .child(primary_action)
        .children(m.more_info("model"));

    let rec_reason = m.recommended_for_host.then(|| {
        if !m.installed && disk_shortfall > 0 {
            format!("Closest fit for your {host_ram_gib} GB RAM (needs more free disk space).")
        } else if free.is_some() {
            format!("Matched to your {host_ram_gib} GB RAM and free disk space.")
        } else {
            format!("Matched to your {host_ram_gib} GB RAM.")
        }
    });
    let heading_row = UiSurface::row_wrap()
        .gap_1p5()
        .child(UiSurface::heading_sm(m.display_name.clone()).text_color(cx.theme().foreground))
        .when(m.recommended_for_host, |row| {
            row.child(StatusPill::label("Recommended", NoticeTone::LiveGreen, cx))
        })
        .when(
            !m.installed && disk_shortfall > 0 && row_active.is_none(),
            |row| {
                row.child(StatusPill::label(
                    LocalModelEntry::shortfall_label(disk_shortfall),
                    NoticeTone::SecurityOrange,
                    cx,
                ))
            },
        );

    UiSurface::card(format!("model-card-{}", m.id), cx)
        .p_2p5()
        .gap_1()
        .child(
            UiSurface::bar()
                .items_start()
                .justify_between()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(160.))
                        .gap_0p5()
                        .child(heading_row)
                        .child(UiSurface::quiet(meta, cx))
                        .when_some(rec_reason, |col, note| {
                            col.child(UiSurface::quiet(note, cx))
                        }),
                )
                .child(actions),
        )
        .children(model_download_details(m, row_active, cx))
        .child(UiSurface::quiet(Format::end_truncate(&m.summary, 180), cx))
        .when(
            m.category == ModelCategoryTab::UncensoredAbliterated
                && m.pinned_catalog_id.is_none()
                && !m.evidence.is_empty(),
            |el| el.child(UiSurface::quiet(Format::end_truncate(&m.evidence, 220), cx)),
        )
        .child(render_model_source_row(
            format!("model-url-{}", m.id),
            m,
            row_active.is_some() || (!m.installed && m.has_partials),
            cx,
        ))
        .when(m.is_external_decision, |el| {
            let (vllm, sglang) = external_decision_launch_commands(m, models_dir);
            el.child(
                PostureBanner::new(
                    NoticeTone::Neutral,
                    "NVIDIA Blackwell GPU · vLLM / SGLang · /v1/systemone",
                )
                .body(
                    "Not runnable in bundled llama.cpp or Apple Silicon vMLX. Stage weights here \
                     or run vLLM / SGLang on a Blackwell host; Cloak auto-discovers loopback \
                     /v1/systemone on ports 8000 and 30000.",
                )
                .render(cx),
            )
            .children(
                [("vLLM", vllm), ("SGLang", sglang)]
                    .into_iter()
                    .map(|(runtime, cmd)| {
                        let id = format!("model-launch-{}-{runtime}", m.id);
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .child(UiSurface::selectable_mono(id.clone(), cmd.clone(), cx).flex_1())
                            .child(Btn::act(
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
                    }),
            )
        })
        .when(m.opt_in_large && !fits, |el| {
            el.child(
                PostureBanner::new(
                    NoticeTone::Neutral,
                    format!("Opt-in large model (requires >= {} GB RAM)", m.min_ram_gib),
                )
                .body(Format::pick(
                    m.working_memory_gb < m.download_gb,
                    "SSD-streamed Engram / large MoE model stays strictly opt-in.",
                    "Large opt-in model — verify available RAM and free disk before downloading.",
                ))
                .render(cx),
            )
        })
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
            UiSurface::bar()
                .justify_between()
                .child(StatusPill::privacy(verdict.label(), tone, cx))
                .child(actions),
        )
        .when_some(gated, |card, msg| {
            card.child(
                PostureBanner::new(NoticeTone::SecurityOrange, "Gated Repository")
                    .body(msg)
                    .render(cx),
            )
        })
        .when_some(reason, |card, msg| {
            card.child(UiSurface::quiet(msg.clone(), cx))
        })
}

fn render_artifact_summary_lines(art: &ModelArtifact, cx: &App) -> Div {
    let gguf = art.gguf_metadata.as_ref();
    let mlx = art.mlx_metadata.as_ref();
    let arch = gguf
        .and_then(|m| m.architecture.as_deref())
        .or_else(|| mlx.and_then(|m| m.model_type.as_deref()))
        .unwrap_or("unknown");
    let ctx = gguf
        .and_then(|m| m.context_length)
        .or_else(|| mlx.and_then(|m| m.max_position_embeddings));
    let enc = art
        .tensor_encoding
        .as_ref()
        .map(|e| e.canonical_tag())
        .unwrap_or_else(|| "unknown".into());
    let size_note = art
        .resource_estimate
        .download_bytes_known
        .map(Format::bytes)
        .unwrap_or_else(|| "size unknown".into());
    let ctx_note = ctx
        .map(|c| format!("{} ctx", Format::thousands(c as u64)))
        .unwrap_or_else(|| "ctx unknown".into());
    let mmproj_note = Format::pick(art.has_mmproj_sibling, " · +mmproj vision", "");
    let shards_note = if art.split_shard_count > 1 {
        format!(" · {} shards", art.split_shard_count)
    } else {
        String::new()
    };
    UiSurface::col()
        .child(UiSurface::quiet(
            format!("Arch: {arch} · Encoding: {enc} · {ctx_note} · {size_note}{shards_note}{mmproj_note}"),
            cx,
        ))
        .child(UiSurface::quiet(art.resource_estimate.fit_summary.clone(), cx))
        .child(UiSurface::quiet(
            format!(
                "{} · RAM fit: {} · Performance: {}",
                art.badge_text,
                Format::pick(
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
            Format::pick(
                persist,
                "Activating sealed encrypted KV cache key…",
                "Switching KV cache to ephemeral session key and shredding sealed key…",
            ),
            move |svc| svc.kv_cache_set_sealed_persist(persist),
            |res, snap| {
                let (active, key_gen) = (snap.active_mode.label(), snap.session_key_generation);
                let notice = match res {
                    Ok(_) => format!(
                        "Encrypted KV cache active mode confirmed: {active} (key gen {key_gen})."
                    ),
                    Err(err) => format!(
                        "KV cache mode update did not complete (active mode remains {active}): \
                         {err}"
                    ),
                };
                (snap, notice)
            },
            cx,
        );
    }

    pub(crate) fn trigger_kv_cache_shred_async(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) || self.model_service_generation().is_none() {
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
                            Format::plural(report.removed, "disk blob", "disk blobs")
                        )
                    } else {
                        format!(
                            "KV cache shred incomplete: removed {}, failed {} ({} / {} \
                             still on disk). Live key rotated to ephemeral (gen {key_gen}). \
                             Error: {}",
                            report.removed,
                            report.failed,
                            Format::plural(report.remaining_entries, "entry", "entries"),
                            Format::bytes(report.remaining_bytes),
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
        let prompt_title = Format::pick(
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
                            "{} · {}",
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
                (
                    edit.apply(svc),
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

    fn run_hf_lookup<T: Send + 'static, F>(
        &self,
        lookup: HfLookup,
        work: impl FnOnce(HfInspectConfig) -> F,
        apply: impl FnOnce(&mut LocalUiState, T) + 'static,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Result<T, StudioError>> + Send + 'static,
    {
        let Ok(snapshot) = self.service.snapshot() else {
            return;
        };
        let start = SessionPosture::from_snapshot(&snapshot);
        if start.locked || self.is_any_break_ui_active(cx) {
            return;
        }
        if !start.cloud_allowed() {
            let msg = blocked_download_reason(start.profile, start.offline);
            self.update_local_ui(cx, |s| s.studio_error = Some(msg));
            return;
        }
        let svc = self.service.clone();
        let config = HfInspectConfig {
            security_profile: start.profile,
            offline_session_enforced: start.offline,
            host_ram_bytes: detect_system_memory_gib()
                .unwrap_or(16)
                .saturating_mul(1_073_741_824),
            host_free_disk_bytes: available_volume_bytes(&svc.data_dir()),
            is_apple_silicon: is_apple_silicon_host(),
            ..HfInspectConfig::default()
        };
        let job = svc.runtime_bridge().spawn(work(config));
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
            let live_ok = svc
                .snapshot()
                .is_ok_and(|s| SessionPosture::from_snapshot(&s) == start);
            let _ = weak_ent.update(cx, |s, cx| {
                let (generation, busy, slot) = lookup.slots(s);
                if *generation != expected {
                    return;
                }
                if let Some(ab) = slot.take() {
                    ab.disarm();
                }
                *busy = false;
                if !live_ok {
                    cx.notify();
                    return;
                }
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
        let repo_id = match normalize_hf_repo_id(&repo_raw) {
            Ok(id) => id,
            Err(err) => {
                return self.update_local_ui(cx, |s| s.studio_error = Some(err.to_string()));
            }
        };
        self.run_hf_lookup(
            HfLookup::Inspect,
            move |cfg| async move {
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
        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            return self.update_local_ui(cx, |s| {
                s.studio_error = Some("Enter a Hugging Face search query first.".into());
            });
        }
        self.run_hf_lookup(
            HfLookup::Search,
            move |cfg| async move {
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
        let (is_mlx, inspecting, searching) = (
            ui.studio_format_mlx,
            ui.studio_inspecting,
            ui.studio_searching,
        );
        let inspect_disabled = inspecting || sess.locked;
        let remote_inspect = ui.studio_inspect_abort.is_some();
        let import_disabled = ui.studio_importing || sess.locked;
        let cards = StudioCards {
            ui,
            inspect_disabled,
            import_disabled,
        };
        let policy_note = if online_ok {
            "Local files stay on this device. Hugging Face searches and previews connect directly to huggingface.co."
        } else {
            "Inspect and import local files offline. Hugging Face lookups require Normal Web mode."
        };
        let hf_conn_pill = if online_ok {
            StatusPill::privacy(
                "Direct → huggingface.co",
                PrivacyBadgeTone::PrivateCloud,
                cx,
            )
        } else {
            StatusPill::label("Requires Normal Web", NoticeTone::Neutral, cx)
        };
        let format_choice = |id: &'static str, label: &'static str, mlx| {
            Btn::choice(
                id,
                label,
                is_mlx == mlx,
                cx.listener(move |this, _, _, cx| this.set_studio_format_mlx(mlx, cx)),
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
                    action(this, read_input_trimmed(&field, cx), is_mlx, cx);
                });
                UiSurface::input_bar(
                    bar_id,
                    input.as_ref(),
                    Btn::of(button_id, label, Btn::Ghost, disabled, submit),
                )
            };

        UiSurface::col()
            .child(UiSurface::group_rows(
                "studio-inspector-group",
                [
                    Row::sub(
                        "Import a model",
                        "Check compatibility before adding a local file or folder.",
                        UiSurface::bar()
                            .gap_1()
                            .child(format_choice("studio-fmt-gguf", "GGUF", false))
                            .child(format_choice("studio-fmt-mlx", "Apple Silicon MLX", true))
                            .child(Btn::of(
                                "studio-import-local-gguf",
                                Format::pick(is_mlx, "Choose MLX Folder…", "Choose GGUF…"),
                                Btn::Primary,
                                inspect_disabled,
                                cx.listener(move |this, _, window, cx| {
                                    this.prompt_and_inspect_local_model(is_mlx, window, cx);
                                }),
                            )),
                        cx,
                    ),
                    Row::kv_sub(
                        "Connection",
                        policy_note,
                        download_mode(sess.security_profile, sess.offline_session_enforced).0,
                        cx,
                    ),
                ],
                cx,
            ))
            .child(inspect_bar(
                "studio-local-path-bar",
                "studio-inspect-path-btn",
                &ui.studio_local_path_input,
                Format::pick(inspecting && !remote_inspect, "Inspecting…", "Inspect Path"),
                inspect_disabled,
                |this, raw, mlx, cx| {
                    this.trigger_studio_inspect_local_path(expand_user_local_path(&raw), mlx, cx)
                },
            ))
            .child(inspect_bar(
                "studio-hf-repo-bar",
                "studio-hf-inspect-btn",
                &ui.studio_hf_repo_input,
                Format::pick(remote_inspect, "Inspecting…", "Inspect HF Repo"),
                inspect_disabled || !online_ok,
                |this, raw, mlx, cx| this.trigger_studio_hf_inspect(raw, None, mlx, cx),
            ))
            .child(
                inspect_bar(
                    "studio-hf-search-bar",
                    "studio-hf-search-btn",
                    &ui.studio_hf_search_input,
                    Format::pick(searching, "Searching…", "Search Hugging Face"),
                    searching || !online_ok || sess.locked,
                    Self::trigger_studio_hf_search,
                )
                .child(hf_conn_pill),
            )
            .when_some(ui.studio_error.clone(), |el, msg| {
                el.child(
                    PostureBanner::new(NoticeTone::ErrorRed, "Model Studio")
                        .body(msg)
                        .render(cx),
                )
            })
            .children(
                ui.studio_local_artifact
                    .as_ref()
                    .map(|a| cards.local_preview(a, cx)),
            )
            .children(
                ui.studio_hf_search
                    .as_ref()
                    .map(|r| cards.search_results(r, cx)),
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
        Btn::of(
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
            Format::middle_truncate(path, 72),
            cx,
        );
        let actions = Btn::pair(
            self.pin_button(
                "studio-local-import-pin-btn",
                Format::pick(
                    self.import_disabled,
                    "Importing…",
                    "Import & Pin to Local Models",
                ),
                Btn::Primary,
                StudioPinEdit::Import(art.clone()),
                art.compatibility.is_installable(),
                cx,
            ),
            Btn::act(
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
        let (is_mlx, hits) = (self.ui.studio_format_mlx, &resp.hits);
        model_card(
            "studio-hf-search-results",
            format!(
                "Hugging Face {} Results ({})",
                Format::pick(is_mlx, "MLX", "GGUF"),
                hits.len()
            ),
            resp.privacy_notice.clone(),
            cx,
        )
        .when(hits.is_empty(), |el| {
            el.child(UiSurface::quiet("No matching repositories found.", cx))
        })
        .children(hits.iter().take(8).enumerate().map(|(ix, hit)| {
            let repo = hit.repo_id.clone();
            let repo_input = self.ui.studio_hf_repo_input.clone();
            let gated_note = Format::pick(hit.gated, " · Gated", "");
            Row::sub(
                Format::middle_truncate(&hit.repo_id, 56),
                format!(
                    "{} downloads · {} likes{gated_note}",
                    Format::thousands(hit.downloads),
                    Format::thousands(hit.likes)
                ),
                Btn::of(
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
        UiSurface::bar()
            .gap_1()
            .children(
                insp.candidates
                    .iter()
                    .take(10)
                    .enumerate()
                    .map(|(ix, cand)| {
                        let (repo, cid) = (insp.repo_id.clone(), cand.id.clone());
                        let size = cand
                            .total_bytes_known
                            .map(|b| format!(" · {}", Format::bytes(b)))
                            .unwrap_or_default();
                        Btn::of(
                            format!("studio-hf-cand-{ix}"),
                            format!("{}{size}", cand.quant_label),
                            Btn::active_kind(current_id == Some(cid.as_str())),
                            self.inspect_disabled,
                            cx.listener(move |this, _, _, cx| {
                                this.trigger_studio_hf_inspect(
                                    repo.clone(),
                                    Some(cid.clone()),
                                    false,
                                    cx,
                                )
                            }),
                        )
                    }),
            )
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
        let format = Format::pick(mlx, "MLX", "GGUF");
        let prefix = Format::pick(mlx, "studio-hf-mlx", "studio-hf-gguf");
        let pin = artifact.map(|art| {
            self.pin_button(
                Format::pick(mlx, "studio-hf-mlx-pin-btn", "studio-hf-pin-meta-btn"),
                Format::pick(self.import_disabled, "Pinning…", "Pin HF Metadata"),
                Btn::Primary,
                StudioPinEdit::Pin(art.clone()),
                verdict.is_installable()
                    && !self.inspect_disabled
                    && gguf.is_none_or(|g| {
                        g.selected_candidate_id == self.ui.studio_hf_selected_candidate
                            && g.candidates.iter().any(|c| {
                                Some(&c.id) == g.selected_candidate_id.as_ref()
                                    && c.files == art.files
                            })
                    }),
                cx,
            )
        });
        let dismiss = Btn::act(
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
        inspection_card(
            header,
            verdict,
            UiSurface::row_wrap().children(pin).child(dismiss),
            gated,
            cx,
        )
        .when_some(gguf.and_then(|g| g.inspect_stats), |card, stats| {
            card.child(UiSurface::quiet(
                format!(
                    "Bounded HTTP Range: {} · {} fetched",
                    Format::plural(stats.requests_used, "request", "requests"),
                    Format::bytes(stats.bytes_fetched)
                ),
                cx,
            ))
        })
        .when_some(
            gguf.filter(|g| g.filtered_auxiliary_gguf_count > 0),
            |card, g| {
                card.child(UiSurface::quiet(
                    format!(
                        "Excluded {} (calibration / draft sidecars)",
                        Format::plural(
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
            card.child(UiSurface::quiet("Choose GGUF variant to inspect:", cx))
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
            cards.push(
                model_card(
                    "studio-imported-models-card",
                    format!("Imported models ({})", models.len()),
                    "Removing a pin keeps the original file.",
                    cx,
                )
                .children(
                    models
                        .iter()
                        .enumerate()
                        .map(|(ix, m)| self.imported_row(ix, m, cx)),
                ),
            );
        }
        if !artifacts.is_empty() {
            cards.push(
                model_card(
                    "studio-pinned-meta-card",
                    format!("Pinned Model Metadata ({})", artifacts.len()),
                    "Saved on this device.",
                    cx,
                )
                .children(artifacts.into_iter().enumerate().map(|(ix, art)| {
                    Row::sub(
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
            .map(|c| format!(" · {} ctx", Format::thousands(c as u64)))
            .unwrap_or_default();
        UiSurface::card(format!("studio-imported-row-{ix}"), cx)
            .child(Row::sub(
                format!("{} · {}", m.display_name, m.compatibility),
                format!(
                    "{quant}{ctx} · {} · {}",
                    Format::bytes(m.total_bytes),
                    Format::middle_truncate(&m.path, 58)
                ),
                UiSurface::row_wrap()
                    .child(self.pin_button(
                        format!("studio-remove-imported-{ix}"),
                        "Remove Pin",
                        Btn::Danger,
                        StudioPinEdit::RemoveImported(m.model_id.clone()),
                        true,
                        cx,
                    ))
                    .children(
                        cloak_ui_kit::IntegrationCard::find("local-inference-engines").map(
                            |card| {
                                card.info_for(format!("imported-info-{ix}"), m.display_name.clone())
                            },
                        ),
                    ),
                cx,
            ))
            .child(UiSurface::selectable_mono(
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
                                // Send a visible partial immediately, then keep streaming while
                                // the cancellation test pumps frames on slower Windows runners.
                                let (first, tail) = body.split_at(body.len() / 2);
                                for chunk in std::iter::once(first).chain(tail.chunks(8)) {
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

        let got_progress = wait_until(&mut vcx, Duration::from_secs(10), |vcx| {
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

        let streamed = wait_until(&mut vcx, Duration::from_secs(10), |vcx| {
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
