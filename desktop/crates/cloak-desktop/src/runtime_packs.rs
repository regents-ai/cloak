//! Unified runtime-pack engine shared by `Settings -> Advanced -> Runtime Packs` and
//! `Local -> Offline Packs`.

use crate::state::{AppSession, MissingPack, Readiness, ReadinessChecks, readiness};
use crate::workspace::WorkspaceWindow;
use cloak_core::TorSocksResolver;
use cloak_core::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
use cloak_core::models::OFFLINE_DATASETS_JSON;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::locate_bundled_manifest;
use cloak_core::state::constant_time_eq;
#[cfg(windows)]
use cloak_core::storage::set_owner_only_file_permissions;
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, reject_symlink_path, spawn_managed_child,
};
use cloak_core::trust_bundle::sha256_file_hex;
use cloak_desktop_service::domains::workspace_agent::execution_guest::manifest::{
    bundled_manifest_has_matching_linux_vm_pack, is_macos_arm64_pin, is_valid_sha256_hex,
    resolve_non_symlink_path, target_matches,
};
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    HostIsolatedCheckAvailability, current_host_has_execution_backend,
    current_host_supports_isolated_checks, host_isolated_check_availability,
    static_linux_vm_pack_availability,
};
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, Btn, Format, NoticeTone, PostureBanner, Row, UiSurface,
    WindowStore,
};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAX_PACK_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_PACK_SCAN_ENTRIES: usize = 4096;
const MAX_TAR_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const RELEASES_FALLBACK_URL: &str = "https://github.com/regents-ai/cloak/releases";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimePackGroup {
    LocalAi,
    PrivateCloudSandbox,
    PrivateMoney,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuntimePackSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub group: RuntimePackGroup,
    pub size_bytes: u64,
    pub requires_tor: bool,
    pub note: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PackPolicy {
    service_generation: u64,
    policy_epoch: u64,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
}

impl PackPolicy {
    pub(crate) fn from_session(s: &AppSession) -> Self {
        Self {
            service_generation: s.service_generation,
            policy_epoch: s.policy_epoch,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    fn from_snapshot(s: &ServiceSnapshot) -> Self {
        Self {
            service_generation: s.service_generation,
            policy_epoch: s.policy_epoch,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    pub(crate) fn downloads_allowed(self) -> bool {
        !self.offline && self.profile != SecurityProfile::LocalOnly
    }

    pub(crate) fn requires_tor_for(self, pack: RuntimePackSpec) -> bool {
        pack.requires_tor || self.profile == SecurityProfile::AnonCloud
    }
}

const fn pack(
    id: &'static str,
    title: &'static str,
    group: RuntimePackGroup,
    mb: u64,
    requires_tor: bool,
    note: &'static str,
) -> RuntimePackSpec {
    RuntimePackSpec {
        id,
        title,
        group,
        size_bytes: mb * 1024 * 1024,
        requires_tor,
        note,
    }
}

const RUNTIME_PACK_CATALOG: &[RuntimePackSpec] = &[
    pack(
        "vmlx",
        "Apple Silicon MLX Engine",
        RuntimePackGroup::LocalAi,
        184,
        false,
        "High-throughput local Metal inference on Apple Silicon.",
    ),
    pack(
        "linux_vm",
        "Execution-Only Linux Guest Pack",
        RuntimePackGroup::PrivateCloudSandbox,
        312,
        false,
        "Networkless kernel + initramfs for isolated project checks.",
    ),
    pack(
        "orbio_incognito",
        "Orbio Incognito Runtime",
        RuntimePackGroup::PrivateCloudSandbox,
        92,
        false,
        "Attested Orbio private enclave transport helper.",
    ),
    pack(
        "anon_funds_ppv2",
        "Privacy Pools v2 Prover",
        RuntimePackGroup::PrivateMoney,
        145,
        true,
        "On-demand Groth16 association-set prover downloaded over Tor.",
    ),
    pack(
        "anon_funds_zcash",
        "Zcash Orchard + Sapling Pack",
        RuntimePackGroup::PrivateMoney,
        210,
        true,
        "Isolated shielded ZEC wallet prover downloaded over Tor.",
    ),
    pack(
        "anon_funds_aztec",
        "Aztec Private Prover",
        RuntimePackGroup::PrivateMoney,
        268,
        true,
        "Opt-in zk.money preview prover downloaded over Tor.",
    ),
    pack(
        "anon_funds_zama",
        "Zama Confidential Runtime",
        RuntimePackGroup::PrivateMoney,
        84,
        true,
        "Opt-in Zama Sepolia FHE worker downloaded over Tor.",
    ),
    pack(
        "anon_funds_seal",
        "SEAL Sepolia Worker",
        RuntimePackGroup::PrivateMoney,
        18,
        true,
        "Confined seal-cli prover & wallet binary downloaded over Tor.",
    ),
];

pub(crate) const fn catalog() -> &'static [RuntimePackSpec] {
    RUNTIME_PACK_CATALOG
}

pub(crate) fn find_spec(id: &str) -> Option<RuntimePackSpec> {
    catalog().iter().copied().find(|p| p.id == id)
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RuntimeManifestDoc {
    #[serde(default, alias = "targetOs")]
    target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    target_arch: Option<String>,
    #[serde(default)]
    pins: Vec<RuntimeManifestPin>,
    #[serde(default, alias = "runtimePacks")]
    runtime_packs: Vec<RuntimeManifestPack>,
}

#[derive(Debug, Clone, Deserialize)]
struct RuntimeManifestPin {
    part: String,
    path: String,
    sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RuntimeManifestPack {
    id: String,
    #[serde(default, alias = "targetOs")]
    target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    target_arch: Option<String>,
    #[serde(default, alias = "archiveUrl")]
    archive_url: String,
    #[serde(default, alias = "archiveSize")]
    archive_size: u64,
    #[serde(default, alias = "archiveSha256")]
    archive_sha256: String,
    #[serde(default)]
    parts: Vec<String>,
}

pub(crate) mod offline_data;
use offline_data::{DATASETS, Dataset, DatasetDisk};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuntimePackStatus {
    Refreshing(BreakUiMode),
    Unpublished,
    NotInstalled,
    InstalledUnverified {
        bytes_on_disk: u64,
    },
    InstalledVerified {
        bytes_on_disk: u64,
        sha_prefix: String,
    },
    InstalledNeedsReinstall {
        bytes_on_disk: u64,
        reason: String,
        unpublished: bool,
    },
    Checking,
    Cancelling,
    Removing,
    Downloading {
        bytes_done: u64,
        total_bytes: u64,
        via_tor: bool,
    },
    Error(String),
}

impl RuntimePackStatus {
    pub(crate) fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Removing | Self::Cancelling | Self::Downloading { .. }
        )
    }

    pub(crate) fn is_on_disk(&self) -> bool {
        matches!(
            self,
            Self::InstalledUnverified { .. } | Self::InstalledVerified { .. }
        )
    }

    pub(crate) fn needs_reinstall(&self) -> bool {
        matches!(self, Self::InstalledNeedsReinstall { .. })
    }

    pub(crate) fn bytes_on_disk(&self) -> Option<u64> {
        match self {
            Self::InstalledUnverified { bytes_on_disk }
            | Self::InstalledVerified { bytes_on_disk, .. }
            | Self::InstalledNeedsReinstall { bytes_on_disk, .. } => Some(*bytes_on_disk),
            _ => None,
        }
    }

    pub(crate) fn status_label(&self) -> String {
        match self {
            Self::Refreshing(_) | Self::Checking => "Checking…".into(),
            Self::Unpublished => "Unavailable for this build".into(),
            Self::NotInstalled => "Not Installed".into(),
            Self::InstalledUnverified { bytes_on_disk } => {
                format!("Installed (Unverified · {})", Format::bytes(*bytes_on_disk))
            }
            Self::InstalledVerified {
                bytes_on_disk,
                sha_prefix,
            } => format!(
                "Installed (Verified {sha_prefix}… · {})",
                Format::bytes(*bytes_on_disk)
            ),
            Self::InstalledNeedsReinstall { bytes_on_disk, .. } => {
                format!("Needs Reinstall ({})", Format::bytes(*bytes_on_disk))
            }
            Self::Cancelling => "Cancelling…".into(),
            Self::Removing => "Removing…".into(),
            Self::Downloading {
                bytes_done,
                total_bytes,
                via_tor,
            } => {
                let via = Format::pick(*via_tor, " over Tor", "");
                if *total_bytes > 0 {
                    let pct = ((*bytes_done as u128 * 100) / (*total_bytes as u128)).min(100);
                    format!("Downloading… {pct}%{via}")
                } else {
                    format!("Downloading… {}{via}", Format::bytes(*bytes_done))
                }
            }
            Self::Error(_) => "Error".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PackCardMeta {
    pub installed_files: usize,
    pub total_files: usize,
    pub source_url: String,
}

pub(crate) struct PackDiskCatalogScan {
    pub statuses: BTreeMap<&'static str, RuntimePackStatus>,
    pub card_meta: BTreeMap<&'static str, PackCardMeta>,
    pub dataset_installed: BTreeMap<&'static str, DatasetDisk>,
}

pub(crate) struct RuntimePacksSnapshot {
    pub statuses: BTreeMap<&'static str, RuntimePackStatus>,
    pub card_meta: BTreeMap<&'static str, PackCardMeta>,
    pub dataset_installed: BTreeMap<&'static str, DatasetDisk>,
    pub cancelled_any: bool,
}

pub(crate) struct RuntimePackActionView {
    unpublished: bool,
    pub needs_reinstall: bool,
    pub is_busy: bool,
    can_cancel: bool,
    pub can_act: bool,
    pub can_remove: bool,
    pub button_label: &'static str,
    pub status_label: String,
    pub detail: String,
    pub summary_note: String,
}

pub(crate) fn pack_supported_on_host(pack_id: &str) -> bool {
    pack_id != "linux_vm"
        || current_host_supports_isolated_checks()
        || (current_host_has_execution_backend() && bundled_manifest_has_matching_linux_vm_pack())
}

pub(crate) fn pack_action_view(
    pack: RuntimePackSpec,
    st: &RuntimePackStatus,
    policy: PackPolicy,
) -> RuntimePackActionView {
    let availability = (pack.id == "linux_vm").then(static_linux_vm_pack_availability);
    pack_action_view_for_availability(pack, st, policy, availability.as_ref())
}

pub(crate) fn pack_action_view_for_availability(
    pack: RuntimePackSpec,
    st: &RuntimePackStatus,
    policy: PackPolicy,
    linux_vm_availability: Option<&HostIsolatedCheckAvailability>,
) -> RuntimePackActionView {
    let (on_disk, needs_reinstall) = (st.is_on_disk(), st.needs_reinstall());
    let has_disk_files = on_disk || needs_reinstall;
    let needs_tor_now = policy.requires_tor_for(pack);
    let blocked_avail = linux_vm_availability.filter(|a| !a.can_download_pack());
    let unpublished = !on_disk
        && (matches!(
            st,
            RuntimePackStatus::Unpublished
                | RuntimePackStatus::InstalledNeedsReinstall {
                    unpublished: true,
                    ..
                }
        ) || matches!(
            blocked_avail,
            Some(HostIsolatedCheckAvailability::PackNotPublishedYet(_))
        ));
    let mode = match st {
        RuntimePackStatus::Refreshing(mode) => *mode,
        _ => BreakUiMode::Normal,
    };
    let checking =
        matches!(st, RuntimePackStatus::Refreshing(BreakUiMode::Normal)) && !policy.locked;
    let needs_download = !on_disk && !st.is_busy() && !checking;
    let state = readiness(ReadinessChecks {
        locked: policy.locked,
        mode,
        offline_forbidden: needs_download && policy.offline,
        local_only_forbidden: needs_download && policy.profile == SecurityProfile::LocalOnly,
        missing_pack: needs_download.then_some(if unpublished {
            MissingPack::Unpublished
        } else {
            MissingPack::Installable
        }),
        ..Default::default()
    });
    let idle = !policy.locked && mode == BreakUiMode::Normal && !checking && !st.is_busy();
    let can_remove = idle && has_disk_files;
    let can_act = idle
        && (on_disk
            || (!unpublished
                && blocked_avail.is_none()
                && policy.downloads_allowed()
                && (!needs_tor_now || policy.tor_available)));
    let blocked_tag = blocked_avail.map(|avail| match avail {
        HostIsolatedCheckAvailability::PackNotPublishedYet(_) => "Unavailable for this build",
        HostIsolatedCheckAvailability::SupportedNeedsHostPrereq(_) => "Prerequisite needed",
        HostIsolatedCheckAvailability::UnsupportedHost(reason)
            if reason.contains("Apple Silicon") =>
        {
            "Apple Silicon only"
        }
        _ => "Unsupported host",
    });
    let status_label = if let Readiness::Blocked(reason, _) = state
        && (!idle || !has_disk_files && !matches!(st, RuntimePackStatus::Error(_)))
    {
        reason.to_owned()
    } else {
        st.status_label()
    };
    let summary_note = match st {
        _ if policy.locked || mode != BreakUiMode::Normal => pack.note.to_owned(),
        RuntimePackStatus::Error(err) => Format::middle_truncate(err, 88),
        RuntimePackStatus::InstalledNeedsReinstall { .. } if blocked_avail.is_some() => {
            "Existing guest files do not match this host or build; use Remove to free space.".into()
        }
        RuntimePackStatus::InstalledNeedsReinstall { reason, .. } => {
            Format::middle_truncate(reason, 88)
        }
        _ if blocked_avail.is_some() => format!(
            "{} File review, apply, and undo stay available.",
            blocked_avail
                .and_then(HostIsolatedCheckAvailability::unavailable_message)
                .unwrap_or_default()
        ),
        _ if on_disk => pack.note.to_owned(),
        _ => format!("~{} · {}", Format::bytes(pack.size_bytes), pack.note),
    };
    let detail = format!("{status_label} · {summary_note}");
    let button_label = if checking {
        "Checking…"
    } else if !can_act
        && let Readiness::Blocked(_, Some(action)) = state
        && (!idle || !policy.downloads_allowed())
    {
        action
    } else if on_disk {
        "Verify Disk"
    } else if let Some(tag) = blocked_tag {
        tag
    } else if needs_tor_now && !policy.tor_available {
        "Requires Tor"
    } else if needs_reinstall {
        "Reinstall"
    } else if needs_tor_now {
        "Install over Tor"
    } else {
        "Verify / Install"
    };
    RuntimePackActionView {
        unpublished,
        needs_reinstall,
        is_busy: st.is_busy(),
        can_cancel: matches!(
            st,
            RuntimePackStatus::Checking | RuntimePackStatus::Downloading { .. }
        ),
        can_act,
        can_remove,
        button_label,
        status_label,
        detail,
        summary_note,
    }
}

struct ActivePackJob {
    pack_gen: u64,
    cancel: Arc<AtomicBool>,
    abort: Option<Box<dyn FnOnce() + Send>>,
}

impl Drop for ActivePackJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(abort) = self.abort.take() {
            abort();
        }
    }
}

#[derive(Default)]
struct WindowRuntimePacksState {
    policy_gen: u64,
    next_pack_gen: u64,
    last_scope: Option<(PackPolicy, BreakUiMode)>,
    scan: Option<Task<()>>,
    scanned_dir: Option<PathBuf>,
    statuses: BTreeMap<&'static str, RuntimePackStatus>,
    card_meta: BTreeMap<&'static str, PackCardMeta>,
    dataset_installed: BTreeMap<&'static str, DatasetDisk>,
    active_jobs: BTreeMap<&'static str, ActivePackJob>,
    last_notice: Option<String>,
}

cloak_ui_kit::impl_window_store_global!(pub(crate) RuntimePacksGlobal, WindowRuntimePacksState);

impl WindowRuntimePacksState {
    fn request_cancel(&mut self, id: &'static str) {
        if find_spec(id).is_none() {
            self.active_jobs.remove(id);
            self.statuses.remove(id);
        } else if let Some(job) = self.active_jobs.get(id) {
            job.cancel.store(true, Ordering::SeqCst);
            self.statuses.insert(id, RuntimePackStatus::Cancelling);
        }
    }

    fn apply_scan(&mut self, mut fresh: PackDiskCatalogScan) {
        if self.scan.is_some() {
            fresh.dataset_installed.append(&mut self.dataset_installed);
        }
        self.dataset_installed = fresh.dataset_installed;
        for (id, status) in fresh.statuses {
            if !self.active_jobs.contains_key(id)
                && (self.scan.is_none()
                    || matches!(
                        self.statuses.get(id),
                        Some(RuntimePackStatus::Refreshing(_))
                    ))
            {
                self.statuses.insert(id, status);
                if let Some(meta) = fresh.card_meta.remove(id) {
                    self.card_meta.insert(id, meta);
                }
            }
        }
    }
}

impl RuntimePacksGlobal {
    pub(crate) fn stop_downloads(cx: &mut App) {
        if cx.has_global::<Self>() {
            for state in cx.global_mut::<Self>().inner.windows.values_mut() {
                state.active_jobs.clear();
                state.last_scope = None;
            }
        }
    }

    fn pack_in_use(data_dir: &Path, pack_id: &str, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|g| {
            g.inner.windows.values().any(|state| {
                state
                    .scanned_dir
                    .as_deref()
                    .is_none_or(|dir| dir == data_dir)
                    && state.active_jobs.contains_key(pack_id)
            })
        })
    }

    fn get_win<'a>(cx: &'a App, window_id: &str) -> Option<&'a WindowRuntimePacksState> {
        cx.try_global::<Self>()
            .and_then(|g| g.inner.windows.get(window_id))
    }

    fn update_win<R>(
        cx: &mut App,
        window_id: &str,
        f: impl FnOnce(&mut WindowRuntimePacksState) -> R,
    ) -> R {
        cx.default_global::<Self>();
        cx.update_global::<Self, R>(|g, _| f(g.inner.entry_mut(window_id)))
    }

    fn update_existing(
        cx: &mut App,
        window_id: &str,
        f: impl FnOnce(&mut WindowRuntimePacksState),
    ) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|g, _| {
                if let Some(st) = g.inner.windows.get_mut(window_id) {
                    f(st);
                }
            });
        }
    }

    pub(crate) fn sync_and_snapshot(
        window_id: &str,
        data_dir: &Path,
        policy: PackPolicy,
        cx: &mut App,
    ) -> RuntimePacksSnapshot {
        let mode = BreakUiHarness::mode_for(window_id, cx);
        let scope = (policy, mode);
        let st = cx.default_global::<Self>().inner.entry_mut(window_id);
        let mut cancelled_any = false;
        if st.last_scope != Some(scope) || st.scanned_dir.as_deref() != Some(data_dir) {
            cancelled_any = !st.active_jobs.is_empty();
            st.active_jobs.retain(|id, job| {
                job.cancel.store(true, Ordering::SeqCst);
                find_spec(id).is_some()
            });
            st.scan = None;
            st.policy_gen = st.policy_gen.saturating_add(1);
            st.last_scope = Some(scope);
            st.scanned_dir = Some(data_dir.to_owned());
            st.last_notice = None;
            st.card_meta.clear();
            st.dataset_installed.clear();
            st.statuses = catalog()
                .iter()
                .map(|p| (p.id, RuntimePackStatus::Refreshing(mode)))
                .collect();
            if !policy.locked && mode == BreakUiMode::Normal {
                for &id in st.active_jobs.keys() {
                    st.statuses.insert(id, RuntimePackStatus::Cancelling);
                }
                let id = window_id.to_owned();
                let dir = data_dir.to_owned();
                let generation = st.policy_gen;
                let task = cx.spawn(async move |cx| {
                    let fresh = cx
                        .background_executor()
                        .spawn(async move { scan_all_packs_and_datasets_readonly(&dir) })
                        .await;
                    cx.update(|cx| {
                        let windows = &mut cx.default_global::<Self>().inner.windows;
                        if let Some(st) = windows.get_mut(&id)
                            && st.policy_gen == generation
                        {
                            st.apply_scan(fresh);
                            cx.refresh_windows();
                        }
                    });
                });
                Self::update_win(cx, window_id, |st| st.scan = Some(task));
            }
        }
        let st = cx.default_global::<Self>().inner.entry_mut(window_id);
        RuntimePacksSnapshot {
            statuses: st.statuses.clone(),
            card_meta: st.card_meta.clone(),
            dataset_installed: st.dataset_installed.clone(),
            cancelled_any,
        }
    }

    pub(crate) fn bind_window_lifecycle(
        window_id: &str,
        session_entity: &Entity<AppSession>,
        window: &mut Window,
        cx: &mut Context<WorkspaceWindow>,
    ) {
        let live_win_id = window.window_handle().window_id();
        if cx
            .try_global::<Self>()
            .and_then(|g| g.inner.bound_windows.get(window_id))
            == Some(&live_win_id)
        {
            return;
        }
        WindowStore::ensure_eviction::<WindowRuntimePacksState, Self>(window_id, window, cx);
        let session_sub = cx.observe(session_entity, |this, s, cx| {
            let policy = PackPolicy::from_session(s.read(cx));
            let data_dir = this.service.data_dir();
            if Self::sync_and_snapshot(&this.window_id, &data_dir, policy, cx).cancelled_any {
                cx.notify();
            }
        });
        let preview_sub = cx.observe_self(|this, cx| {
            let mode = this.break_ui_mode(cx);
            if Self::get_win(cx, &this.window_id)
                .and_then(|st| st.last_scope)
                .is_some_and(|(_, m)| m != mode)
            {
                let policy = PackPolicy::from_session(this.session.read(cx));
                Self::sync_and_snapshot(&this.window_id, &this.service.data_dir(), policy, cx);
                cx.notify();
            }
        });
        cx.update_global::<Self, _>(|g, _| {
            g.inner
                .extend_subscriptions(window_id, [session_sub, preview_sub])
        });
    }

    pub(crate) fn notice(window_id: &str, cx: &App) -> Option<String> {
        Self::get_win(cx, window_id).and_then(|st| st.last_notice.clone())
    }

    pub(crate) fn clear_notice(window_id: &str, cx: &mut App) {
        Self::update_existing(cx, window_id, |st| st.last_notice = None);
    }

    fn rescan_idle_packs(window_id: &str, data_dir: &Path, cx: &mut App) {
        let fresh = scan_all_packs_and_datasets_readonly(data_dir);
        Self::update_win(cx, window_id, |st| {
            st.scan = None;
            st.scanned_dir = Some(data_dir.to_path_buf());
            st.apply_scan(fresh);
        });
    }
}

#[derive(Clone, Copy)]
enum PackRequest {
    Dataset(&'static Dataset, u8),
    CheckOrInstall { force_reinstall: bool },
    Remove,
}

fn is_directory_pack(id: &str) -> bool {
    matches!(
        id,
        "orbio_incognito"
            | "anon_funds_ppv2"
            | "anon_funds_zcash"
            | "anon_funds_aztec"
            | "anon_funds_seal"
            | "anon_funds_zama"
            | "mlx_serve"
    )
}

#[cfg(unix)]
fn part_install_permissions(part: &str) -> u32 {
    match part {
        "worker" | "vmlx_worker" | "nano_worker" | "nano_engine" | "ppv2_node" | "orbio_node"
        | "zcash_wallet" | "aztec_helper" | "aztec_prover" | "seal_cli" | "mlx_serve_bin"
        | "agent_worker" | "tor" | "near" | "sender" | "zama_node" | "firecracker"
        | "check_service" | "cloak_check_host" => 0o755,
        _ => 0o644,
    }
}

fn default_pack_parts(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "vmlx" => &[
            ("vmlx_worker", "worker/cloak-worker-vmlx"),
            (
                "vmlx_metallib",
                "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib",
            ),
        ],
        "linux_vm" => {
            let caps = cloak_platform::PlatformCapabilities::current();
            if caps.is_linux() && caps.host_arch == cloak_platform::HostArch::X86_64 {
                &[("kernel", "guest/vmlinux"), ("initrd", "guest/initrd.gz")]
            } else {
                &[("kernel", "guest/Image"), ("initrd", "guest/initrd.gz")]
            }
        }
        "orbio_incognito" => &[
            ("orbio_node", "orbio_incognito/node"),
            ("orbio_worker", "orbio_incognito/worker/src/worker.mjs"),
        ],
        "anon_funds_ppv2" => &[
            ("ppv2_node", "anon_funds_ppv2/node"),
            ("ppv2_worker", "anon_funds_ppv2/worker/src/worker.mjs"),
        ],
        "anon_funds_zcash" => &[("zcash_wallet", "anon_funds_zcash/cloak-zcash-wallet")],
        "anon_funds_aztec" => &[
            ("aztec_helper", "anon_funds_aztec/cloak-aztec-helper"),
            ("aztec_prover", "anon_funds_aztec/bb"),
            ("aztec_crs", "anon_funds_aztec/crs/bn254_g1_compressed.dat"),
        ],
        "anon_funds_zama" => &[
            ("zama_node", "anon_funds_zama/node"),
            ("zama_worker", "anon_funds_zama/worker/src/worker.mjs"),
        ],
        "anon_funds_seal" => {
            if cloak_platform::PlatformCapabilities::current().is_windows() {
                &[("seal_cli", "anon_funds_seal/seal.exe")]
            } else {
                &[("seal_cli", "anon_funds_seal/seal")]
            }
        }
        _ => &[],
    }
}

pub(crate) fn is_safe_rel_path(rel: &str) -> bool {
    let p = Path::new(rel);
    !rel.trim().is_empty()
        && !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Loads the signed bundled `manifest.json` read-only. Release builds never trust a writable
/// `data_dir/manifest.json` over the signed bundle; debug builds permit a `data_dir/manifest.json`
/// fallback only when no bundled manifest exists.
fn load_runtime_manifest_readonly(data_dir: &Path) -> Option<(PathBuf, RuntimeManifestDoc)> {
    let path = match locate_bundled_manifest(std::env::current_exe().ok().as_deref()) {
        Some(raw) => resolve_non_symlink_path(&raw).ok()?,
        #[cfg(debug_assertions)]
        None => {
            let dev = data_dir.join("manifest.json");
            reject_symlink_path(&dev).ok()?;
            dev
        }
        #[cfg(not(debug_assertions))]
        None => {
            let _ = data_dir;
            return None;
        }
    };
    let doc = read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES).ok()??;
    Some((path, doc))
}

pub(crate) fn safe_regular_file_size(path: &Path) -> Option<u64> {
    reject_symlink_path(path).ok()?;
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.file_type().is_file())
        .map(|m| m.len())
}

fn perm_denied(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, e.to_string())
}

fn walk_pack_tree(root: &Path, strict_symlinks: bool) -> io::Result<u64> {
    reject_symlink_path(root).map_err(perm_denied)?;
    if !root.is_dir() {
        return Ok(0);
    }
    let (mut total, mut visited, mut stack) = (0u64, 0usize, vec![root.to_path_buf()]);
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            if strict_symlinks {
                return Err(io::Error::other("could not read extracted pack directory"));
            }
            continue;
        };
        for entry in rd {
            visited += 1;
            if visited > MAX_PACK_SCAN_ENTRIES {
                return if strict_symlinks {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "extracted pack exceeded file entry safety limit",
                    ))
                } else {
                    Ok(total)
                };
            }
            let file = entry.and_then(|entry| {
                let path = entry.path();
                fs::symlink_metadata(&path).map(|meta| (path, meta))
            });
            let (path, meta) = match file {
                Ok(pair) => pair,
                Err(e) if strict_symlinks => return Err(e),
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() {
                if strict_symlinks {
                    return Err(perm_denied("extracted archive contained a symlink"));
                }
                continue;
            }
            if meta.file_type().is_dir() {
                stack.push(path);
            } else if meta.file_type().is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

fn linux_vm_manifest_target_matches(
    doc: &RuntimeManifestDoc,
    pack: Option<&RuntimeManifestPack>,
) -> bool {
    if !current_host_has_execution_backend() {
        return false;
    }
    let caps = cloak_platform::PlatformCapabilities::current();
    let (os, arch) = (caps.runtime_pack_os, caps.runtime_pack_arch);
    let (root_os, root_arch) = (doc.target_os.as_deref(), doc.target_arch.as_deref());
    let (root_compat, root_explicit) = target_matches(root_os, root_arch, os, arch);
    if !root_compat {
        return false;
    }
    let (pack_compat, pack_explicit) = match pack {
        Some(p) => target_matches(
            p.target_os.as_deref().or(root_os),
            p.target_arch.as_deref().or(root_arch),
            os,
            arch,
        ),
        None => (true, false),
    };
    pack_compat && (current_host_supports_isolated_checks() || root_explicit || pack_explicit)
}

fn is_incompatible_macos_arm64_pin(sha_lower: &str) -> bool {
    cloak_platform::PlatformCapabilities::current().host_arch == cloak_platform::HostArch::X86_64
        && is_macos_arm64_pin(sha_lower)
}

fn resolve_pack_part_specs(
    pack_id: &str,
    manifest: Option<&RuntimeManifestDoc>,
) -> Vec<(String, String, Option<String>)> {
    let defaults = default_pack_parts(pack_id);
    let entry = manifest.and_then(|doc| doc.runtime_packs.iter().find(|p| p.id == pack_id));
    if let Some(doc) = manifest
        && (pack_id != "linux_vm" || linux_vm_manifest_target_matches(doc, entry))
    {
        let names: Vec<_> = match entry.filter(|p| !p.parts.is_empty()) {
            Some(p) => p.parts.iter().map(String::as_str).collect(),
            None => defaults.iter().map(|&(name, _)| name).collect(),
        };
        let pins = names.into_iter().map(|name| {
            let pin = doc
                .pins
                .iter()
                .find(|p| p.part == name && is_safe_rel_path(&p.path))?;
            let sha = is_valid_sha256_hex(&pin.sha256)
                .then(|| pin.sha256.trim().to_ascii_lowercase())
                .filter(|s| pack_id != "linux_vm" || !is_incompatible_macos_arm64_pin(s));
            Some((pin.part.clone(), pin.path.clone(), sha))
        });
        if let Some(parts) = pins.collect::<Option<Vec<_>>>() {
            return parts;
        }
    }
    defaults
        .iter()
        .map(|&(part, rel)| (part.to_owned(), rel.to_owned(), None))
        .collect()
}

fn pack_root(data_dir: &Path, pack_id: &str) -> PathBuf {
    let root = Format::pick(is_directory_pack(pack_id), "runtime-packs", "runtimes");
    data_dir.join(root)
}

fn removable_pack_paths(
    data_dir: &Path,
    id: &str,
    doc: Option<&RuntimeManifestDoc>,
) -> Vec<PathBuf> {
    let root = pack_root(data_dir, id);
    if is_directory_pack(id) {
        return vec![root.join(id)];
    }
    let mut paths: Vec<_> = resolve_pack_part_specs(id, doc)
        .into_iter()
        .filter(|(_, rel, _)| is_safe_rel_path(rel))
        .map(|(_, rel, _)| root.join(rel))
        .collect();
    if id == "linux_vm" {
        for rel in ["guest/Image", "guest/vmlinux", "guest/initrd.gz"] {
            let path = root.join(rel);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

fn locate_existing_part_file(
    data_dir: &Path,
    bundle_dir: Option<&Path>,
    pack_id: &str,
    rel_path: &str,
) -> Option<(PathBuf, u64)> {
    if !is_safe_rel_path(rel_path) {
        return None;
    }
    if let Some(bundled) = bundle_dir.map(|d| d.join(rel_path))
        && let Some(sz) = safe_regular_file_size(&bundled)
    {
        return Some((bundled, sz));
    }
    let installed = pack_root(data_dir, pack_id).join(rel_path);
    safe_regular_file_size(&installed).map(|sz| (installed, sz))
}

struct PackDiskScan {
    total_parts: usize,
    present_files: Vec<(PathBuf, u64, Option<String>)>,
    total_bytes: u64,
    mismatched_kernel_name: bool,
}

fn scan_pack_disk_parts(
    data_dir: &Path,
    pack_id: &str,
    manifest_pair: Option<&(PathBuf, RuntimeManifestDoc)>,
) -> PackDiskScan {
    let bundle_dir = manifest_pair
        .and_then(|(p, _)| p.parent())
        .filter(|d| *d != data_dir);
    let parts = resolve_pack_part_specs(pack_id, manifest_pair.map(|(_, m)| m));
    let total_parts = parts.len();
    let mut mismatched_kernel_name = false;
    let locate = |rel: &str| locate_existing_part_file(data_dir, bundle_dir, pack_id, rel);
    let mut present_files = Vec::with_capacity(total_parts);
    for (part, rel, sha) in parts {
        if let Some((path, sz)) = locate(&rel) {
            present_files.push((path, sz, sha));
        } else if pack_id == "linux_vm" && part == "kernel" {
            let alt = match rel.as_str() {
                "guest/vmlinux" => "guest/Image",
                "guest/Image" => "guest/vmlinux",
                _ => continue,
            };
            if let Some((path, sz)) = locate(alt) {
                mismatched_kernel_name |= sha.is_some();
                present_files.push((path, sz, None));
            }
        }
    }
    let dir_bytes = if is_directory_pack(pack_id) {
        walk_pack_tree(&data_dir.join("runtime-packs").join(pack_id), false).unwrap_or(0)
    } else {
        0
    };
    let part_bytes: u64 = present_files.iter().map(|(_, sz, _)| *sz).sum();
    PackDiskScan {
        total_parts,
        present_files,
        total_bytes: part_bytes.max(dir_bytes),
        mismatched_kernel_name,
    }
}

fn inspect_pack(
    data_dir: &Path,
    id: &str,
    manifest: Option<&(PathBuf, RuntimeManifestDoc)>,
) -> (RuntimePackStatus, PackCardMeta) {
    let scan = scan_pack_disk_parts(data_dir, id, manifest);
    let doc = manifest.map(|(_, doc)| doc);
    let status = if scan.total_parts > 0 && scan.present_files.len() == scan.total_parts {
        RuntimePackStatus::InstalledUnverified {
            bytes_on_disk: scan.total_bytes,
        }
    } else {
        let unpublished = find_spec(id).is_some_and(|pack| published_archive(pack, doc).is_err());
        if removable_pack_paths(data_dir, id, doc).iter().any(|path| {
            reject_symlink_path(path).is_ok()
                && if is_directory_pack(id) {
                    path.is_dir()
                } else {
                    path.is_file()
                }
        }) {
            RuntimePackStatus::InstalledNeedsReinstall {
                bytes_on_disk: scan.total_bytes,
                reason: "Some pack files are missing. Use Remove to clean up.".into(),
                unpublished,
            }
        } else if unpublished {
            RuntimePackStatus::Unpublished
        } else {
            RuntimePackStatus::NotInstalled
        }
    };
    let source_url = doc
        .and_then(|doc| {
            doc.runtime_packs
                .iter()
                .find(|p| p.id == id)
                .filter(|p| id != "linux_vm" || linux_vm_manifest_target_matches(doc, Some(p)))
        })
        .map(|p| p.archive_url.trim())
        .filter(|u| !u.is_empty())
        .unwrap_or(RELEASES_FALLBACK_URL);
    let meta = PackCardMeta {
        installed_files: scan.present_files.len(),
        total_files: scan.total_parts,
        source_url: source_url.to_owned(),
    };
    (status, meta)
}

fn inspect_single_pack_and_meta_readonly(
    data_dir: &Path,
    id: &str,
) -> (RuntimePackStatus, PackCardMeta) {
    inspect_pack(
        data_dir,
        id,
        load_runtime_manifest_readonly(data_dir).as_ref(),
    )
}

pub(crate) fn inspect_single_pack_readonly(data_dir: &Path, pack_id: &str) -> RuntimePackStatus {
    inspect_single_pack_and_meta_readonly(data_dir, pack_id).0
}

/// Single-pass read-only scan of all cataloged runtime packs (status + card metadata) and
/// `<data_dir>/offline-data` datasets.
pub(crate) fn scan_all_packs_and_datasets_readonly(data_dir: &Path) -> PackDiskCatalogScan {
    let manifest_pair = load_runtime_manifest_readonly(data_dir);
    let (mut statuses, mut card_meta) = (BTreeMap::new(), BTreeMap::new());
    for spec in catalog() {
        let (status, meta) = inspect_pack(data_dir, spec.id, manifest_pair.as_ref());
        statuses.insert(spec.id, status);
        card_meta.insert(spec.id, meta);
    }
    PackDiskCatalogScan {
        statuses,
        card_meta,
        dataset_installed: DATASETS
            .iter()
            .map(|ds| (ds.id, ds.scan(data_dir)))
            .collect(),
    }
}

fn pack_err(msg: String) -> (RuntimePackStatus, String) {
    (RuntimePackStatus::Error(msg.clone()), msg)
}

/// Enforces Offline Session, Local-only, and mandatory Tor rules before ANY network egress.
fn check_pack_download_policy(
    pack: RuntimePackSpec,
    data_dir: &Path,
    policy: PackPolicy,
) -> Result<(bool, Option<String>), (String, bool)> {
    let title = pack.title;
    let blocked = |msg| Err((msg, false));
    if policy.offline {
        return blocked(format!(
            "Offline Session is active — blocked download for '{title}' (zero network traffic)."
        ));
    }
    if policy.profile == SecurityProfile::LocalOnly {
        return blocked(format!(
            "Local only mode blocks downloading '{title}'. Switch to Cloud allowed to install."
        ));
    }
    let must_use_tor = policy.requires_tor_for(pack);
    let tor_proxy = cloak_desktop_service::discover_managed_tor_endpoint_in(data_dir, true);
    if must_use_tor && (!policy.tor_available || tor_proxy.is_none()) {
        let msg = format!(
            "Start Tor before installing '{title}'. Clearnet fallback is blocked for Private Money and Anonymous Cloud packs."
        );
        return Err((msg, true));
    }
    Ok((must_use_tor, tor_proxy))
}

struct TempPathGuard(PathBuf, bool);

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        let _ = if self.1 {
            fs::remove_dir_all(&self.0)
        } else {
            fs::remove_file(&self.0)
        };
    }
}

async fn run_blocking_io<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = smol::channel::bounded::<T>(1);
    std::thread::Builder::new()
        .name("cloak-pack-io".into())
        .spawn(move || drop(tx.send_blocking(f())))
        .map_err(|e| format!("Could not start background pack worker: {e}"))?;
    rx.recv()
        .await
        .map_err(|_| "Background pack worker stopped unexpectedly.".to_string())
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    mut reader: R,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = reader
            .by_ref()
            .take(MAX_TAR_OUTPUT_BYTES)
            .read_to_end(&mut buf);
        let (mut truncated, mut drain) = (false, [0u8; 512]);
        while matches!(reader.read(&mut drain), Ok(n) if n > 0) {
            truncated = true;
        }
        (buf, truncated)
    })
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    Ok(())
}

fn run_tar_checked(args: &[&OsStr], cancel: &Arc<AtomicBool>) -> Result<String, String> {
    check_cancelled(cancel)?;
    #[cfg(windows)]
    let tar = {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| {
                p.is_absolute()
                    && matches!(p.components().next(), Some(Component::Prefix(prefix))
                        if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
            })
            .ok_or_else(|| "Could not locate the Windows system directory.".to_owned())?;
        let path = root.join("System32").join("tar.exe");
        reject_symlink_path(&path).map_err(|e| format!("Invalid system tar path: {e}"))?;
        path
    };
    #[cfg(not(windows))]
    let tar = if cloak_platform::PlatformCapabilities::current().is_linux()
        && !Path::new("/usr/bin/tar").is_file()
    {
        "/bin/tar"
    } else {
        "/usr/bin/tar"
    };
    let mut cmd = Command::new(tar);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = spawn_managed_child(cmd).map_err(|e| format!("tar launch failed: {e}"))?;
    let stdout_handle = child.stdout.take().map(spawn_bounded_reader);
    let stderr_handle = child.stderr.take().map(spawn_bounded_reader);
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.map(|h| h.join());
            let _ = stderr_handle.map(|h| h.join());
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("tar wait failed: {e}"));
            }
        }
    };
    let read_output = |handle: Option<std::thread::JoinHandle<_>>| {
        handle.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    let (out, out_truncated) = read_output(stdout_handle);
    let (err, _) = read_output(stderr_handle);
    if !status.success() {
        let msg = String::from_utf8_lossy(&err).trim().to_owned();
        return Err(if msg.is_empty() {
            format!("tar exited with status {status}")
        } else {
            format!("tar failed: {msg}")
        });
    }
    if out_truncated {
        return Err("Archive listing exceeded safety output limit.".into());
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn tar_nonempty_lines(
    flag: &str,
    part_path: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<String>, String> {
    let raw = run_tar_checked(&[OsStr::new(flag), part_path.as_os_str()], cancel)?;
    let mut lines = Vec::new();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if lines.len() >= MAX_PACK_SCAN_ENTRIES {
            return Err("Archive exceeds maximum entry safety limit.".into());
        }
        lines.push(line.to_owned());
    }
    Ok(lines)
}

fn validate_tar_archive_before_extract(
    part_path: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    for trimmed in tar_nonempty_lines("-tvzf", part_path, cancel)? {
        if !matches!(trimmed.as_bytes().first(), Some(b'-' | b'd')) {
            return Err(format!(
                "Archive contains disallowed non-regular entry: {}",
                Format::middle_truncate(&trimmed, 72)
            ));
        }
    }
    for entry in tar_nonempty_lines("-tzf", part_path, cancel)? {
        let has_drive = entry
            .split(['/', '\\'])
            .next()
            .is_some_and(|first| first.contains(':'));
        let has_parent = entry.split(['/', '\\']).any(|seg| seg == "..");
        let has_ctrl = entry.bytes().any(|b| b < 0x20 || b == 0x7F);
        if entry.starts_with('/') || entry.starts_with('\\') || has_drive || has_parent || has_ctrl
        {
            return Err(format!(
                "Archive contains unsafe path entry: {}",
                Format::middle_truncate(&entry, 72)
            ));
        }
    }
    Ok(())
}

fn swap_into_place(src: &Path, dest: &Path) -> io::Result<Option<PathBuf>> {
    reject_symlink_path(dest).map_err(perm_denied)?;
    let src_is_dir = fs::symlink_metadata(src)?.is_dir();
    let backup = match fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || meta.is_dir() != src_is_dir {
                return Err(perm_denied(format!(
                    "unexpected destination entry type at '{}'",
                    dest.display()
                )));
            }
            let name = dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("pack-item");
            let bk_name = format!(".{name}.backup-{}", Uuid::new_v4().simple());
            let bk = dest
                .parent()
                .map_or_else(|| PathBuf::from(&bk_name), |p| p.join(&bk_name));
            fs::rename(dest, &bk)?;
            Some(bk)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    if let Err(err) = fs::rename(src, dest) {
        if let Some(ref bk) = backup {
            let _ = fs::rename(bk, dest);
        }
        return Err(err);
    }
    Ok(backup)
}

fn install_verified_staging_files(
    data_dir: &Path,
    staging_dir: &Path,
    pack_id: &str,
    required_pins: &[RuntimeManifestPin],
) -> io::Result<()> {
    walk_pack_tree(staging_dir, true)?;
    if is_directory_pack(pack_id) {
        let src = staging_dir.join(pack_id);
        if !src.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("extracted directory '{pack_id}' missing from archive"),
            ));
        }
        let root = data_dir.join("runtime-packs");
        reject_symlink_path(&root.join(pack_id))?;
        make_owner_only_dir(&root)?;
        if let Some(bk) = swap_into_place(&src, &root.join(pack_id))? {
            let _ = fs::remove_dir_all(bk);
        }
        return Ok(());
    }
    let mut pairs = Vec::with_capacity(required_pins.len());
    for pin in required_pins {
        let src = staging_dir.join(&pin.path);
        if safe_regular_file_size(&src).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("extracted file '{}' missing from archive", pin.path),
            ));
        }
        let dest = data_dir.join("runtimes").join(&pin.path);
        reject_symlink_path(&dest).map_err(perm_denied)?;
        pairs.push((src, dest));
    }
    let mut swapped: Vec<(PathBuf, Option<PathBuf>)> = Vec::with_capacity(pairs.len());
    for (src, dest) in pairs {
        match dest
            .parent()
            .map_or(Ok(()), make_owner_only_dir)
            .and_then(|()| swap_into_place(&src, &dest))
        {
            Ok(backup) => swapped.push((dest, backup)),
            Err(err) => {
                for (d, bk) in swapped.iter().rev() {
                    let _ = fs::remove_file(d);
                    if let Some(bk) = bk {
                        let _ = fs::rename(bk, d);
                    }
                }
                return Err(err);
            }
        }
    }
    for (_, bk) in swapped {
        if let Some(bk) = bk {
            let _ = fs::remove_file(bk);
        }
    }
    Ok(())
}

fn validate_pack_https_url(raw: &str, title: &str) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("Refused download URL for '{title}': {why}."));
    let trimmed = raw.trim();
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return refuse("invalid characters");
    }
    let Some(after_scheme) = trimmed.strip_prefix("https://") else {
        return Err(format!("Refused non-HTTPS download URL for '{title}'."));
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return refuse("missing host or embedded credentials");
    }
    let (host_raw, port_opt) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return refuse("malformed IPv6 host");
        };
        let port = match tail {
            "" => None,
            t => Some(t.strip_prefix(':').ok_or_else(|| {
                format!("Refused download URL for '{title}': malformed IPv6 authority.")
            })?),
        };
        (ipv6, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };
    if let Some(port) = port_opt
        && (port.is_empty() || port.parse::<u16>().ok().is_none_or(|n| n == 0))
    {
        return refuse("invalid port");
    }
    let host_low = host_raw.trim_end_matches('.').to_ascii_lowercase();
    if host_low.is_empty()
        || host_low == "localhost"
        || host_low.ends_with(".localhost")
        || host_low.ends_with(".local")
        || host_low.ends_with(".internal")
    {
        return Err(format!(
            "Refused internal or loopback HTTPS host for '{title}'."
        ));
    }
    if let Ok(ip) = host_low.parse::<IpAddr>() {
        if cloak_core::is_non_public_ip(ip) {
            return Err(format!(
                "Refused non-public IP download host for '{title}'."
            ));
        }
    } else if host_low
        .split('.')
        .all(|part| match part.strip_prefix("0x") {
            Some(hex) => hex.bytes().all(|b| b.is_ascii_hexdigit()),
            None => part.bytes().all(|b| b.is_ascii_digit()),
        })
    {
        return refuse("use standard dotted decimal IPv4 notation");
    }
    Ok(())
}

async fn verify_installed_parts_offline(
    pack: RuntimePackSpec,
    scan: PackDiskScan,
    cancel: Arc<AtomicBool>,
) -> (RuntimePackStatus, String) {
    let title = pack.title;
    let bytes_on_disk = scan.total_bytes;
    let unverified = RuntimePackStatus::InstalledUnverified { bytes_on_disk };
    let reinstall = move |reason: String| {
        let status = RuntimePackStatus::InstalledNeedsReinstall {
            bytes_on_disk,
            reason: reason.clone(),
            unpublished: false,
        };
        (status, reason)
    };
    if scan.mismatched_kernel_name {
        return reinstall(format!(
            "Installed kernel image for '{title}' does not match the manifest-pinned filename \
             for this host. Use Remove (or Reinstall when available)."
        ));
    }
    if !scan.present_files.iter().all(|(_, _, sha)| sha.is_some()) {
        return (
            unverified,
            format!(
                "Found '{title}' on disk ({}), but no pinned manifest SHA-256 digests are configured in this build.",
                Format::bytes(bytes_on_disk)
            ),
        );
    }
    run_blocking_io(move || {
        let mut first_prefix = String::new();
        for (path, _, expected) in &scan.present_files {
            if cancel.load(Ordering::SeqCst) {
                return (unverified, format!("Cancelled verification for '{title}'."));
            }
            if reject_symlink_path(path).is_err() {
                return reinstall(format!("Refused symlink while verifying '{title}' on disk."));
            }
            let actual = match sha256_file_hex(path) {
                Ok(h) => h.to_ascii_lowercase(),
                Err(e) => {
                    return reinstall(format!("Could not read '{title}' for SHA-256 check: {e}"));
                }
            };
            if !constant_time_eq(actual.as_bytes(), expected.as_deref().unwrap_or("").as_bytes()) {
                return reinstall(format!(
                    "SHA-256 mismatch on installed files for '{title}'. Click Reinstall for a signed release."
                ));
            }
            if first_prefix.is_empty() {
                first_prefix = actual.chars().take(10).collect();
            }
        }
        (
            RuntimePackStatus::InstalledVerified {
                bytes_on_disk,
                sha_prefix: first_prefix.clone(),
            },
            format!(
                "Verified '{title}' on disk ({} · sha256:{first_prefix}… matches pinned manifest).",
                Format::bytes(bytes_on_disk)
            ),
        )
    })
    .await
    .unwrap_or_else(pack_err)
}

fn published_archive(
    pack: RuntimePackSpec,
    manifest: Option<&RuntimeManifestDoc>,
) -> Result<(&RuntimeManifestPack, Vec<RuntimeManifestPin>), String> {
    let title = pack.title;
    let doc = manifest.ok_or_else(|| {
        format!("No signed runtime manifest (`manifest.json`) is configured in this build to download '{title}'.")
    })?;
    if pack.id == "linux_vm" && !pack_supported_on_host(pack.id) {
        return Err(static_linux_vm_pack_availability()
            .unavailable_message()
            .unwrap_or_else(|| {
                format!("Refused downloading '{title}': unsupported on this host.")
            }));
    }
    let mpack = doc.runtime_packs.iter().find(|p| p.id == pack.id).ok_or_else(|| {
        format!("Release archive URL and pinned SHA-256 digest for '{title}' are not configured in this build's manifest yet.")
    })?;
    if pack.id == "linux_vm" && !linux_vm_manifest_target_matches(doc, Some(mpack)) {
        return Err(format!(
            "Refused downloading '{title}': manifest entry does not explicitly match {}/{}.",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }
    let archive_url = mpack.archive_url.trim();
    let expected_archive_sha = mpack.archive_sha256.trim().to_ascii_lowercase();
    validate_pack_https_url(archive_url, title)?;
    if !is_valid_sha256_hex(&expected_archive_sha) {
        return Err(format!(
            "Refused installing '{title}': manifest archive SHA-256 digest must be 64 hex characters."
        ));
    }
    if mpack.archive_size > MAX_PACK_ARCHIVE_BYTES {
        return Err(format!(
            "Refused installing '{title}': manifest archive size exceeds {} safety cap.",
            Format::bytes(MAX_PACK_ARCHIVE_BYTES)
        ));
    }
    let required_pins: Vec<RuntimeManifestPin> = mpack
        .parts
        .iter()
        .filter_map(|part| {
            doc.pins
                .iter()
                .find(|pin| {
                    pin.part == *part
                        && is_safe_rel_path(&pin.path)
                        && is_valid_sha256_hex(&pin.sha256)
                })
                .cloned()
        })
        .collect();
    if mpack.parts.is_empty() || required_pins.len() != mpack.parts.len() {
        return Err(format!(
            "Refused installing '{title}': manifest is missing valid SHA-256 pins for one or more pack files."
        ));
    }
    if pack.id == "linux_vm"
        && required_pins
            .iter()
            .any(|p| is_incompatible_macos_arm64_pin(&p.sha256.trim().to_ascii_lowercase()))
    {
        return Err(format!(
            "Refused downloading '{title}': manifest pins match the macOS arm64 guest image, not {}.",
            std::env::consts::ARCH
        ));
    }

    Ok((mpack, required_pins))
}

async fn run_pack_verify_or_install(
    pack: RuntimePackSpec,
    data_dir: PathBuf,
    service: Weak<DesktopService>,
    force_reinstall: bool,
    download_policy: Option<PackPolicy>,
    cancel: Arc<AtomicBool>,
    tx: smol::channel::Sender<RuntimePackStatus>,
) -> Result<(RuntimePackStatus, String), String> {
    let manifest_pair = load_runtime_manifest_readonly(&data_dir);
    if !force_reinstall {
        let scan = scan_pack_disk_parts(&data_dir, pack.id, manifest_pair.as_ref());
        if scan.total_parts > 0 && scan.present_files.len() == scan.total_parts {
            return Ok(verify_installed_parts_offline(pack, scan, cancel).await);
        }
    }
    let Some(policy) = download_policy else {
        return Ok((
            RuntimePackStatus::NotInstalled,
            format!("'{}' is not installed on disk.", pack.title),
        ));
    };
    let manifest = manifest_pair.as_ref().map(|(_, m)| m);
    let title = pack.title;
    let (mpack, required_pins) = published_archive(pack, manifest)?;
    let expected_archive_sha = mpack.archive_sha256.trim().to_ascii_lowercase();
    let runtimes_dir = data_dir.join("runtimes");
    reject_symlink_path(&runtimes_dir).map_err(|e| e.to_string())?;
    if is_directory_pack(pack.id) {
        reject_symlink_path(&data_dir.join("runtime-packs").join(pack.id))
            .map_err(|e| e.to_string())?;
    } else {
        for pin in &required_pins {
            reject_symlink_path(&runtimes_dir.join(&pin.path)).map_err(|e| e.to_string())?;
        }
    }
    let id = pack.id;
    let part_path = runtimes_dir.join(format!(".{id}-{}.tar.gz.part", Uuid::new_v4().simple()));
    // The window owns the service. Read and drop the short-lived handle off the Tokio runtime.
    run_blocking_io(move || {
        let service = service
            .upgrade()
            .ok_or("The workspace closed before the download.")?;
        let snap = service
            .snapshot()
            .map_err(|_| "Could not verify download settings.")?;
        if snap.locked || service.has_external_readonly_host() {
            return Err("Downloads are unavailable in a locked or read-only workspace.");
        }
        if policy != PackPolicy::from_snapshot(&snap) {
            return Err("Workspace settings changed before the download.");
        }
        Ok(())
    })
    .await?
    .map_err(str::to_owned)?;
    let tor = check_pack_download_policy(pack, &data_dir, policy).map_err(|(msg, _)| msg)?;
    let cancelled = |phase: &str| {
        (
            inspect_single_pack_readonly(&data_dir, pack.id),
            format!("Cancelled {phase} for '{title}'."),
        )
    };
    if cancel.load(Ordering::SeqCst) {
        return Ok(cancelled("download"));
    }
    reject_symlink_path(&part_path).map_err(|e| e.to_string())?;
    make_owner_only_dir(&runtimes_dir)
        .map_err(|e| format!("Could not prepare runtimes directory: {e}"))?;
    let part_file = create_new_owner_only_file(&part_path)
        .map_err(|e| format!("Could not create staging archive file: {e}"))?;
    let part_guard = Arc::new(TempPathGuard(part_path, false));
    #[cfg(windows)]
    set_owner_only_file_permissions(&part_guard.0).map_err(|e| e.to_string())?;
    let Some(bytes_done) = stream_pack_archive(pack, part_file, mpack, tor, &cancel, &tx).await?
    else {
        return Ok(cancelled("download"));
    };

    let staging_dir = runtimes_dir.join(format!(".staging-{id}-{}", Uuid::new_v4().simple()));
    reject_symlink_path(&staging_dir).map_err(|e| e.to_string())?;
    let staging_guard = Arc::new(TempPathGuard(staging_dir, true));
    // Cancelling the async task cannot remove files still in use by the detached worker.
    let part = Arc::clone(&part_guard);
    let staging = Arc::clone(&staging_guard);
    let (data_io, sha_io) = (data_dir.clone(), expected_archive_sha.clone());
    let io_res = run_blocking_io(move || {
        extract_verify_and_install_blocking(
            pack,
            &data_io,
            &part.0,
            &staging.0,
            &sha_io,
            &required_pins,
            &cancel,
        )
    })
    .await?;
    let first_part_sha = match io_res {
        Ok(prefix) => prefix,
        Err(err) if err == "cancelled" => return Ok(cancelled("installation")),
        Err(err) => return Err(err),
    };

    let bytes_on_disk = inspect_single_pack_readonly(&data_dir, pack.id)
        .bytes_on_disk()
        .unwrap_or(bytes_done);
    let sha_prefix = if first_part_sha.is_empty() {
        expected_archive_sha.chars().take(10).collect()
    } else {
        first_part_sha
    };
    Ok((
        RuntimePackStatus::InstalledVerified {
            bytes_on_disk,
            sha_prefix: sha_prefix.clone(),
        },
        format!(
            "Installed and SHA-256 verified '{title}' ({} · sha256:{sha_prefix}…).",
            Format::bytes(bytes_on_disk)
        ),
    ))
}

async fn stream_pack_archive(
    pack: RuntimePackSpec,
    mut part_file: fs::File,
    archive: &RuntimeManifestPack,
    (must_use_tor, tor_proxy): (bool, Option<String>),
    cancel: &AtomicBool,
    tx: &smol::channel::Sender<RuntimePackStatus>,
) -> Result<Option<u64>, String> {
    let title = pack.title;
    let archive_size = archive.archive_size;
    let tor_resolver = TorSocksResolver::new(tor_proxy);
    let client = tor_resolver
        .build_http_client(
            must_use_tor,
            Duration::from_secs(300),
            Some("regents-cloak-runtime-packs/1.0"),
            "Tor proxy is required and unavailable.",
            |e| e,
            |e| e,
        )
        .map_err(|err| format!("Could not initialize download transport for '{title}': {err}"))?;

    let (mut current_url, mut resp) = (archive.archive_url.trim().to_owned(), None);
    for _ in 0..6 {
        if cancel.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let r = client
            .get(&current_url)
            .send()
            .await
            .map_err(|e| format!("Download failed for '{title}': {e}"))?;
        let status = r.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = r
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("Blocked missing redirect while downloading '{title}'."))?;
            validate_pack_https_url(loc, title)?;
            current_url = loc.to_owned();
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!(
                "Download server returned HTTP {status} for '{title}'."
            ));
        }
        resp = Some(r);
        break;
    }
    let mut response =
        resp.ok_or_else(|| format!("Too many redirects while downloading '{title}'."))?;
    let (total_bytes, size_limit) = if archive_size > 0 {
        (archive_size, archive_size.min(MAX_PACK_ARCHIVE_BYTES))
    } else {
        (
            response.content_length().unwrap_or(pack.size_bytes),
            MAX_PACK_ARCHIVE_BYTES,
        )
    };
    if response.content_length().is_some_and(|n| n > size_limit) {
        return Err(format!(
            "Archive size for '{title}' exceeds manifest limit."
        ));
    }
    let mut written = 0u64;
    let progress = |bytes_done| RuntimePackStatus::Downloading {
        bytes_done,
        total_bytes,
        via_tor: must_use_tor,
    };
    let _ = tx.try_send(progress(0));
    let mut last_progress = Instant::now();
    while let Some(chunk) = {
        if cancel.load(Ordering::SeqCst) {
            return Ok(None);
        }
        response
            .chunk()
            .await
            .map_err(|e| format!("Network stream interrupted for '{title}': {e}"))?
    } {
        written = written.saturating_add(chunk.len() as u64);
        if written > size_limit {
            return Err(format!(
                "Archive stream for '{title}' exceeded pinned size cap."
            ));
        }
        part_file
            .write_all(chunk.as_ref())
            .map_err(|e| format!("Failed writing staging archive for '{title}': {e}"))?;
        if last_progress.elapsed() >= Duration::from_millis(100) {
            let _ = tx.try_send(progress(written));
            last_progress = Instant::now();
        }
    }
    part_file
        .flush()
        .map_err(|e| format!("Failed flushing staging archive for '{title}': {e}"))?;
    if archive_size > 0 && written != archive_size {
        return Err(format!(
            "Archive size mismatch for '{title}' (expected {}, got {}).",
            Format::bytes(archive_size),
            Format::bytes(written)
        ));
    }
    let _ = tx.send(progress(written)).await;
    Ok(Some(written))
}

fn extract_verify_and_install_blocking(
    pack: RuntimePackSpec,
    data_dir: &Path,
    part_path: &Path,
    staging_dir: &Path,
    expected_archive_sha: &str,
    required_pins: &[RuntimeManifestPin],
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    let title = pack.title;
    check_cancelled(cancel)?;
    let actual_archive_sha = sha256_file_hex(part_path)
        .map(|h| h.to_ascii_lowercase())
        .map_err(|e| format!("Could not hash downloaded archive for '{title}': {e}"))?;
    if !constant_time_eq(
        actual_archive_sha.as_bytes(),
        expected_archive_sha.as_bytes(),
    ) {
        return Err(format!(
            "Archive SHA-256 verification failed for '{title}' — discarded unverified download."
        ));
    }
    validate_tar_archive_before_extract(part_path, cancel)?;
    reject_symlink_path(staging_dir).map_err(|e| e.to_string())?;
    make_owner_only_dir(staging_dir)
        .map_err(|e| format!("Could not create staging directory: {e}"))?;
    let extract_args: &[&OsStr] = &[
        OsStr::new("-xzf"),
        part_path.as_os_str(),
        OsStr::new("-C"),
        staging_dir.as_os_str(),
        #[cfg(unix)]
        OsStr::new("--no-same-owner"),
        #[cfg(unix)]
        OsStr::new("--no-same-permissions"),
    ];
    run_tar_checked(extract_args, cancel).map_err(|e| {
        if e == "cancelled" {
            e
        } else {
            format!("Could not extract verified archive for '{title}': {e}")
        }
    })?;
    walk_pack_tree(staging_dir, true)
        .map_err(|e| format!("Refused unsafe extracted archive for '{title}': {e}"))?;

    let mut first_part_prefix = String::new();
    for pin in required_pins {
        check_cancelled(cancel)?;
        let staged_file = staging_dir.join(&pin.path);
        if safe_regular_file_size(&staged_file).is_none() {
            return Err(format!(
                "Refused non-regular or symlink entry inside extracted archive for '{title}'."
            ));
        }
        let actual = sha256_file_hex(&staged_file)
            .map(|h| h.to_ascii_lowercase())
            .unwrap_or_default();
        if !constant_time_eq(
            actual.as_bytes(),
            pin.sha256.trim().to_ascii_lowercase().as_bytes(),
        ) {
            return Err(format!(
                "Extracted file '{}' failed pinned SHA-256 verification.",
                pin.part
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = part_install_permissions(&pin.part);
            fs::set_permissions(&staged_file, fs::Permissions::from_mode(mode)).map_err(|e| {
                format!(
                    "Could not apply permissions on extracted file '{}': {e}",
                    pin.part
                )
            })?;
        }
        if first_part_prefix.is_empty() {
            first_part_prefix = actual.chars().take(10).collect();
        }
    }
    check_cancelled(cancel)?;
    install_verified_staging_files(data_dir, staging_dir, pack.id, required_pins)
        .map_err(|e| format!("Could not install verified files for '{title}': {e}"))?;
    Ok(first_part_prefix)
}

impl WorkspaceWindow {
    pub(crate) fn mount_runtime_packs_lifecycle_hook(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ws_weak = cx.weak_entity();
        WindowStore::mount_hook(move |window, cx| {
            let _ = ws_weak.update(cx, |this, cx| {
                let (wid, sess_ent) = (this.window_id.clone(), this.session.clone());
                RuntimePacksGlobal::bind_window_lifecycle(&wid, &sess_ent, window, cx);
            });
        })
    }

    pub(crate) fn render_runtime_pack_notice_banner(
        &self,
        dismiss_id: &'static str,
        msg: String,
        cx: &mut Context<Self>,
    ) -> Div {
        h_flex()
            .w_full()
            .gap_2()
            .items_start()
            .child(
                div().flex_1().min_w_0().child(
                    PostureBanner::new(NoticeTone::InfoBlue, "Pack Activity")
                        .body(msg)
                        .render(cx),
                ),
            )
            .child(Btn::act(
                dismiss_id,
                "Dismiss",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    RuntimePacksGlobal::clear_notice(&this.window_id, cx);
                    cx.notify();
                }),
            ))
    }

    pub(crate) fn is_runtime_pack_ready(
        &self,
        pack_id: &'static str,
        sess: &AppSession,
        cx: &mut App,
    ) -> bool {
        let policy = PackPolicy::from_session(sess);
        let snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        snap.statuses
            .get(pack_id)
            .is_some_and(RuntimePackStatus::is_on_disk)
    }

    pub(crate) fn render_inline_runtime_pack_row(
        &self,
        pack_id: &'static str,
        row_id_prefix: &'static str,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pack) = find_spec(pack_id) else {
            return div().into_any_element();
        };
        let policy = PackPolicy::from_session(sess);
        let snap = RuntimePacksGlobal::sync_and_snapshot(
            &self.window_id,
            &self.service.data_dir(),
            policy,
            cx,
        );
        let st = snap
            .statuses
            .get(pack.id)
            .unwrap_or(&RuntimePackStatus::NotInstalled);
        let view = pack_action_view(pack, st, policy);
        let source_url = snap
            .card_meta
            .get(pack.id)
            .map_or(RELEASES_FALLBACK_URL, |m| m.source_url.as_str())
            .to_owned();
        let controls =
            Self::render_runtime_pack_action_btn(pack, &view, row_id_prefix, Btn::Primary, cx);
        let url_for_dialog = source_url.clone();
        let open_allowed = !sess.locked
            && !sess.offline_session_enforced
            && sess.security_profile != SecurityProfile::LocalOnly
            && !self.is_any_break_ui_active(cx)
            && !self.service.is_fixture_mode();
        let review_link = Btn::of(
            format!("{row_id_prefix}-release-url-btn"),
            "Review Release URL…",
            Btn::Ghost,
            !open_allowed,
            cx.listener(move |this, _, w, cx| {
                let target = url_for_dialog.clone();
                let svc = this.service.clone();
                let wid = this.window_id.clone();
                w.open_dialog(cx, move |dialog, _, cx| {
                    let target_open = target.clone();
                    let svc_open = svc.clone();
                    let wid_open = wid.clone();
                    let open = Btn::act(
                        "pack-release-url-open",
                        "Open Browser",
                        Btn::Primary,
                        move |_, w, cx| {
                            w.close_dialog(cx);
                            let ok = BreakUiHarness::mode_for(&wid_open, cx) == BreakUiMode::Normal
                                && !svc_open.is_fixture_mode()
                                && svc_open.snapshot().is_ok_and(|s| {
                                    !s.locked
                                        && !s.offline_session_enforced
                                        && s.security_profile != SecurityProfile::LocalOnly
                                });
                            if ok && !cfg!(test) {
                                cx.open_url(&target_open);
                            }
                        },
                    );
                    let cancel = Btn::act(
                        "pack-release-url-cancel",
                        "Cancel",
                        Btn::Ghost,
                        |_, w, cx| w.close_dialog(cx),
                    );
                    dialog
                        .title("Open GitHub release link?")
                        .centered()
                        .w(px(440.))
                        .child(UiSurface::quiet(
                            "Your browser will open this GitHub release URL directly outside Cloak.",
                            cx,
                        ))
                        .child(UiSurface::selectable_text(
                            "pack-release-url-val",
                            target.clone(),
                            cx,
                        ))
                        .footer(Btn::pair(cancel, open))
                });
            }),
        );
        let url_row = h_flex()
            .w_full()
            .min_w_0()
            .px_3()
            .pb_2()
            .gap_2()
            .items_center()
            .child(div().flex_1().min_w_0().child(UiSurface::selectable_text(
                format!("{row_id_prefix}-source-url"),
                format!("GitHub Release: {source_url}"),
                cx,
            )))
            .child(review_link);
        v_flex()
            .w_full()
            .min_w_0()
            .child(self.mount_runtime_packs_lifecycle_hook(cx))
            .child(Row::sub(
                format!("{} ({pack_id})", pack.title),
                view.detail,
                controls,
                cx,
            ))
            .child(url_row)
            .into_any_element()
    }

    pub(crate) fn render_runtime_pack_action_btn(
        pack: RuntimePackSpec,
        view: &RuntimePackActionView,
        idle_id_prefix: &'static str,
        idle_style: Btn,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = pack.id;
        if view.is_busy {
            return Btn::of(
                format!("pack-cancel-{id}"),
                Format::pick(view.can_cancel, "Cancel", &view.status_label).to_owned(),
                Btn::Ghost,
                !view.can_cancel,
                cx.listener(move |this, _, _, cx| this.cancel_runtime_pack_operation(pack, cx)),
            )
            .into_any_element();
        }
        let mut buttons = h_flex().gap_1().items_center();
        if !view.unpublished {
            // The main workspace owns pack jobs, even when Settings has its own window.
            let request = PackRequest::CheckOrInstall {
                force_reinstall: view.needs_reinstall,
            };
            buttons = buttons.child(Btn::of(
                format!("{idle_id_prefix}-{id}"),
                view.button_label,
                idle_style,
                !view.can_act,
                cx.listener(move |this, _, _, cx| this.start_pack_job(pack, request, cx)),
            ));
        }
        if view.can_remove {
            buttons = buttons.child(Btn::act(
                format!("{idle_id_prefix}-remove-{id}"),
                "Remove",
                Btn::Ghost,
                cx.listener(move |this, _, _, cx| this.remove_runtime_pack_from_disk(pack, cx)),
            ));
        }
        buttons.into_any_element()
    }

    pub(crate) fn remove_runtime_pack_from_disk(
        &mut self,
        pack: RuntimePackSpec,
        cx: &mut Context<Self>,
    ) {
        self.start_pack_job(pack, PackRequest::Remove, cx);
    }

    fn remove_runtime_pack_files(data_dir: &Path, pack: RuntimePackSpec) -> String {
        let manifest_pair = load_runtime_manifest_readonly(data_dir);
        let mut removed_any = false;
        let mut refused_symlink = false;
        let mut remove_err = None;
        let mut record = |result: io::Result<()>| match result {
            Ok(()) => removed_any = true,
            Err(err) => remove_err = Some(err),
        };
        let doc = manifest_pair.as_ref().map(|(_, doc)| doc);
        for path in removable_pack_paths(data_dir, pack.id, doc) {
            if reject_symlink_path(&path).is_err() {
                refused_symlink = true;
            } else if is_directory_pack(pack.id) && path.is_dir() {
                record(fs::remove_dir_all(&path));
            } else if !is_directory_pack(pack.id) && path.is_file() {
                record(fs::remove_file(&path));
            }
        }
        let title = pack.title;
        match (remove_err, refused_symlink, removed_any) {
            (Some(err), _, _) => format!("Could not remove '{title}' from disk: {err}"),
            (_, true, true) => format!(
                "Removed some files for '{title}', but refused to remove a path containing a symlink."
            ),
            (_, true, false) => {
                format!("Refused to remove '{title}' because the path contains a symlink.")
            }
            (_, false, true) => format!("Removed '{title}' from user data directory."),
            (_, false, false) => {
                format!("'{title}' is bundled with the app or has no removable user files.")
            }
        }
    }

    fn emit_runtime_pack_notice(&mut self, notice: impl Into<String>, cx: &mut Context<Self>) {
        RuntimePacksGlobal::update_win(cx, &self.window_id, |st| {
            st.last_notice = Some(notice.into())
        });
        cx.notify();
    }

    pub(crate) fn rescan_runtime_packs_on_disk(&mut self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let d = self.service.data_dir();
        RuntimePacksGlobal::rescan_idle_packs(&self.window_id, &d, cx);
        let _ = self.service.workspace_refresh_execution_guest();
        self.emit_runtime_pack_notice("Rescanned installed runtime packs on disk (read-only).", cx);
    }

    pub(crate) fn cancel_runtime_pack_operation(
        &mut self,
        pack: RuntimePackSpec,
        cx: &mut Context<Self>,
    ) {
        RuntimePacksGlobal::update_existing(cx, &self.window_id, |st| st.request_cancel(pack.id));
        cx.notify();
    }

    fn start_pack_job(
        &mut self,
        pack: RuntimePackSpec,
        request: PackRequest,
        cx: &mut Context<Self>,
    ) {
        let Ok(snap) = self.service.snapshot() else {
            return self
                .emit_runtime_pack_notice("Could not check workspace settings. Try again.", cx);
        };
        let policy = PackPolicy::from_snapshot(&snap);
        if self.is_any_break_ui_active(cx)
            || policy != PackPolicy::from_session(self.session.read(cx))
        {
            return self.emit_runtime_pack_notice(
                "Check the current workspace before changing packs.",
                cx,
            );
        }
        if snap.locked {
            return self.emit_runtime_pack_notice("Unlock Cloak to manage runtime packs.", cx);
        }
        let data_dir = self.service.data_dir();
        let win_id = self.window_id.clone();
        if RuntimePacksGlobal::pack_in_use(&data_dir, pack.id, cx) {
            return self.emit_runtime_pack_notice(
                format!("An operation for '{}' is already in progress.", pack.title),
                cx,
            );
        }
        let (removing, force_reinstall) = match request {
            PackRequest::Remove => (true, false),
            PackRequest::Dataset(..) => (false, true),
            PackRequest::CheckOrInstall { force_reinstall } => (false, force_reinstall),
        };
        let is_network_download = !removing
            && (force_reinstall || !inspect_single_pack_readonly(&data_dir, pack.id).is_on_disk());
        let writes_disk = removing || is_network_download;
        if writes_disk && self.service.has_external_readonly_host() {
            return self
                .emit_runtime_pack_notice("Runtime packs are read-only in this workspace.", cx);
        }
        if is_network_download && pack.id == "linux_vm" {
            let live_avail = host_isolated_check_availability(&data_dir);
            let blocked_reason = if !pack_supported_on_host(pack.id) {
                (!live_avail.can_download_pack())
                    .then(|| live_avail.unavailable_message())
                    .flatten()
                    .or_else(|| static_linux_vm_pack_availability().unavailable_message())
            } else if !current_host_supports_isolated_checks() && !live_avail.can_download_pack() {
                live_avail.unavailable_message()
            } else {
                None
            };
            if let Some(reason) = blocked_reason {
                return self.emit_runtime_pack_notice(
                    format!("{reason} File review, apply, and undo stay available everywhere."),
                    cx,
                );
            }
        }
        if is_network_download
            && !matches!(request, PackRequest::Dataset(..))
            && let Err((msg, record_error)) = check_pack_download_policy(pack, &data_dir, policy)
        {
            if record_error && !force_reinstall {
                RuntimePacksGlobal::update_win(cx, &win_id, |st| {
                    st.statuses
                        .insert(pack.id, RuntimePackStatus::Error(msg.clone()));
                });
            }
            return self.emit_runtime_pack_notice(msg, cx);
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = smol::channel::bounded(16);
        let cancel_worker = Arc::clone(&cancel);
        let service = Arc::new(self.service.clone());
        let worker_service = Arc::downgrade(&service);
        let data_dir_worker = data_dir.clone();
        let fixture = self.service.is_fixture_mode().then(|| cx.http_client());
        let join = self.service.runtime_bridge().spawn(async move {
            if let PackRequest::Dataset(ds, level) = request {
                return match ds.stage(data_dir_worker, level, fixture, tx).await {
                    Ok(stage) => (None, format!("Downloaded {}.", ds.name), Some(stage)),
                    Err(err) => (None, err.to_string(), None),
                };
            }
            if removing {
                let notice = run_blocking_io(move || {
                    let current = worker_service.upgrade().is_some_and(|svc| {
                        !svc.has_external_readonly_host()
                            && svc
                                .snapshot()
                                .is_ok_and(|live| policy == PackPolicy::from_snapshot(&live))
                    });
                    if current && !cancel_worker.load(Ordering::SeqCst) {
                        Self::remove_runtime_pack_files(&data_dir_worker, pack)
                    } else {
                        "Workspace changed before removal. No files were removed.".into()
                    }
                })
                .await
                .unwrap_or_else(|err| err);
                (None, notice, None)
            } else {
                let (status, notice) = run_pack_verify_or_install(
                    pack,
                    data_dir_worker,
                    worker_service,
                    force_reinstall,
                    is_network_download.then_some(policy),
                    cancel_worker,
                    tx,
                )
                .await
                .unwrap_or_else(pack_err);
                (Some(status), notice, None)
            }
        });
        let abort = join.abort_handle();

        let (policy_gen, pack_gen) = RuntimePacksGlobal::update_win(cx, &win_id, |st| {
            st.next_pack_gen = st.next_pack_gen.saturating_add(1);
            let pack_gen = st.next_pack_gen;
            st.last_notice = None;
            let status = if removing {
                RuntimePackStatus::Removing
            } else {
                RuntimePackStatus::Checking
            };
            st.statuses.insert(pack.id, status);
            let job = ActivePackJob {
                pack_gen,
                cancel,
                abort: Some(Box::new(move || abort.abort())),
            };
            st.active_jobs.insert(pack.id, job);
            (st.policy_gen, pack_gen)
        });
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let live = |this: &Self, cx: &App| {
                service.snapshot().is_ok_and(|snap| {
                    policy == PackPolicy::from_snapshot(&snap)
                        && !this.is_any_break_ui_active(cx)
                        && (!writes_disk || !service.has_external_readonly_host())
                })
            };
            while let Ok(progress) = rx.recv().await {
                let _ = weak.update(cx, |this, cx| {
                    let current = live(this, cx);
                    RuntimePacksGlobal::update_existing(cx, &this.window_id, |st| {
                        if let Some(job) = st.active_jobs.get(pack.id)
                            && job.pack_gen == pack_gen
                            && !job.cancel.load(Ordering::SeqCst)
                        {
                            if current {
                                st.statuses.insert(pack.id, progress);
                            } else {
                                st.request_cancel(pack.id);
                            }
                        }
                    });
                    cx.notify();
                });
            }
            // Only a current dataset job may publish staged files. Runtime archives swap in the worker.
            let (result, notice, stage) = join.await.unwrap_or_else(|_| {
                (
                    None,
                    format!("The worker for '{}' stopped unexpectedly.", pack.title),
                    None,
                )
            });
            let inspected = cx
                .background_executor()
                .spawn(async move {
                    (!matches!(request, PackRequest::Dataset(..)))
                        .then(|| inspect_single_pack_and_meta_readonly(&data_dir, pack.id))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let current = live(this, cx);
                let mut refresh_guest = false;
                RuntimePacksGlobal::update_existing(cx, &this.window_id, |st| {
                    if st
                        .active_jobs
                        .get(pack.id)
                        .is_none_or(|job| job.pack_gen != pack_gen)
                    {
                        return;
                    }
                    st.active_jobs.remove(pack.id);
                    if st
                        .last_scope
                        .is_some_and(|(p, mode)| p.locked || mode != BreakUiMode::Normal)
                    {
                        return;
                    }
                    if let PackRequest::Dataset(ds, _) = request {
                        let root = service.data_dir();
                        if current && st.policy_gen == policy_gen {
                            let result = stage
                                .ok_or_else(|| anyhow::anyhow!(notice.clone()))
                                .and_then(|stage| ds.publish(&root, stage));
                            if result.is_ok() {
                                st.last_notice = Some(notice);
                            }
                            st.finish_dataset(ds, &root, result);
                        } else {
                            st.statuses.remove(ds.id);
                        }
                        return;
                    }
                    let (mut status, meta) = inspected.expect("runtime pack scan");
                    if current && st.policy_gen == policy_gen {
                        st.last_notice = Some(notice);
                        refresh_guest = pack.id == "linux_vm";
                        if let Some(outcome) = result {
                            let keep = match &outcome {
                                RuntimePackStatus::InstalledVerified { .. }
                                | RuntimePackStatus::InstalledNeedsReinstall { .. } => {
                                    status.is_on_disk()
                                }
                                RuntimePackStatus::Error(_) => status.bytes_on_disk().is_none(),
                                _ => false,
                            };
                            if keep {
                                status = outcome;
                            }
                        }
                    }
                    st.statuses.insert(pack.id, status);
                    st.card_meta.insert(pack.id, meta);
                });
                if refresh_guest {
                    let _ = this.service.workspace_refresh_execution_guest();
                }
                cx.notify();
            });
        })
        .detach();
    }
}
