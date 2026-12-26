//! Pure GPUI state, window lifecycle observer, and UI rendering for Runtime Packs &
//! Offline Datasets. All manifest resolution, disk inspection, tar extraction, HTTPS
//! streaming, and SHA-256 verification live in `cloak_desktop_service::domains::runtime_packs`.

pub(crate) mod offline_data;

use crate::spheres::settings::SettingsAnchor;
use crate::state::{AppSession, MissingPack, Readiness, ReadinessChecks, readiness};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::runtime_packs::{
    Dataset, DatasetDisk, PackDiskCatalogScan as ServiceDiskScan, PackDiskStatus,
    PackPolicy as ServicePackPolicy, check_pack_download_policy,
    inspect_single_pack_and_meta_readonly as svc_inspect_with_meta,
    inspect_single_pack_readonly as svc_inspect_pack, pack_err as svc_pack_err, run_pack_remove,
    run_pack_verify_or_install, scan_all_packs_and_datasets_readonly as svc_scan_all,
};
pub(crate) use cloak_desktop_service::domains::runtime_packs::{
    PackCardMeta, RELEASES_FALLBACK_URL, RuntimePackGroup, RuntimePackSpec, catalog, find_spec,
    pack_supported_on_host,
};
use cloak_desktop_service::domains::workspace_agent::execution_guest::{
    HostIsolatedCheckAvailability, current_host_supports_isolated_checks,
    host_isolated_check_availability, static_linux_vm_pack_availability,
};
use cloak_ui_kit::{
    BreakUiHarness, BreakUiMode, Btn, Format, NoticeTone, PostureBanner, Row, UiSurface,
    WindowStore,
};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PackPolicy {
    pub service_generation: u64,
    pub policy_epoch: u64,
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

    pub(crate) fn from_snapshot(s: &cloak_desktop_service::ServiceSnapshot) -> Self {
        Self {
            service_generation: s.service_generation,
            policy_epoch: s.policy_epoch,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
        }
    }

    fn to_service(self) -> ServicePackPolicy {
        ServicePackPolicy {
            service_generation: self.service_generation,
            policy_epoch: self.policy_epoch,
            profile: self.profile,
            offline: self.offline,
            tor_available: self.tor_available,
            locked: self.locked,
        }
    }

    pub(crate) fn downloads_allowed(self) -> bool {
        self.to_service().downloads_allowed()
    }

    pub(crate) fn requires_tor_for(self, pack: RuntimePackSpec) -> bool {
        self.to_service().requires_tor_for(pack)
    }

    // Keep the session policy intact for in-progress jobs. Only the download controls
    // need to distinguish an allowed Tor connection from a running proxy.
    pub(crate) fn for_display(mut self, tor_connected: bool) -> Self {
        self.tor_available &= tor_connected;
        self
    }
}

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

impl From<PackDiskStatus> for RuntimePackStatus {
    fn from(s: PackDiskStatus) -> Self {
        match s {
            PackDiskStatus::Unpublished => Self::Unpublished,
            PackDiskStatus::NotInstalled => Self::NotInstalled,
            PackDiskStatus::InstalledUnverified { bytes_on_disk } => {
                Self::InstalledUnverified { bytes_on_disk }
            }
            PackDiskStatus::InstalledVerified {
                bytes_on_disk,
                sha_prefix,
            } => Self::InstalledVerified {
                bytes_on_disk,
                sha_prefix,
            },
            PackDiskStatus::InstalledNeedsReinstall {
                bytes_on_disk,
                reason,
                unpublished,
            } => Self::InstalledNeedsReinstall {
                bytes_on_disk,
                reason,
                unpublished,
            },
            PackDiskStatus::Checking => Self::Checking,
            PackDiskStatus::Cancelling => Self::Cancelling,
            PackDiskStatus::Removing => Self::Removing,
            PackDiskStatus::Downloading {
                bytes_done,
                total_bytes,
                via_tor,
            } => Self::Downloading {
                bytes_done,
                total_bytes,
                via_tor,
            },
            PackDiskStatus::Error(err) => Self::Error(err),
        }
    }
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

    pub(crate) fn unpublished(&self) -> bool {
        matches!(
            self,
            Self::Unpublished
                | Self::InstalledNeedsReinstall {
                    unpublished: true,
                    ..
                }
        )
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
            Self::InstalledNeedsReinstall {
                bytes_on_disk,
                unpublished,
                ..
            } => {
                let state = Format::pick(
                    *unpublished,
                    "Unavailable for this build",
                    "Needs Reinstall",
                );
                format!("{state} ({})", Format::bytes(*bytes_on_disk))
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

pub(crate) fn inspect_single_pack_readonly(data_dir: &Path, pack_id: &str) -> RuntimePackStatus {
    svc_inspect_pack(data_dir, pack_id).into()
}

pub(crate) struct RuntimePacksSnapshot {
    pub statuses: BTreeMap<&'static str, RuntimePackStatus>,
    pub card_meta: BTreeMap<&'static str, PackCardMeta>,
    pub dataset_installed: BTreeMap<&'static str, DatasetDisk>,
    pub cancelled_any: bool,
}

pub(crate) struct RuntimePackActionView {
    unpublished: bool,
    settings: Option<SettingsAnchor>,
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
    let unpublished = st.unpublished()
        || (!on_disk
            && matches!(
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
    let idle = !policy.locked && mode == BreakUiMode::Normal && !checking && !st.is_busy();
    let can_remove = idle && has_disk_files;
    let supported = !unpublished && blocked_avail.is_none();
    let can_act = idle
        && (on_disk
            || (supported
                && policy.downloads_allowed()
                && (!needs_tor_now || policy.tor_available)));
    let (settings, state) = if idle && supported && !can_act {
        let (anchor, reason, link) = if policy.offline {
            (
                SettingsAnchor::OfflineSession,
                "Downloads paused",
                "Offline Session…",
            )
        } else if !policy.downloads_allowed() {
            (SettingsAnchor::Connections, "Local only", "Connections…")
        } else {
            (SettingsAnchor::Tor, "Requires Tor", "Tor Settings…")
        };
        (Some(anchor), Readiness::Blocked(reason, Some(link)))
    } else {
        let state = readiness(ReadinessChecks {
            locked: policy.locked,
            mode,
            missing_pack: needs_download.then_some(if unpublished {
                MissingPack::Unpublished
            } else {
                MissingPack::Installable
            }),
            ..Default::default()
        });
        (None, state)
    };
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
        && (!idle || settings.is_some())
    {
        action
    } else if on_disk {
        "Verify Disk"
    } else if let Some(tag) = blocked_tag {
        tag
    } else if needs_reinstall {
        "Reinstall"
    } else if needs_tor_now {
        "Install over Tor"
    } else {
        "Verify / Install"
    };
    RuntimePackActionView {
        unpublished,
        settings,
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

    fn apply_scan(&mut self, mut fresh: ServiceDiskScan) {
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
                self.statuses.insert(id, RuntimePackStatus::from(status));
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
                        .spawn(async move { svc_scan_all(&dir) })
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
        let fresh = svc_scan_all(data_dir);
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

    pub(crate) fn runtime_pack_status(&self, id: &str, cx: &mut App) -> Option<RuntimePackStatus> {
        let policy = PackPolicy::from_session(self.session.read(cx));
        RuntimePacksGlobal::sync_and_snapshot(&self.window_id, &self.service.data_dir(), policy, cx)
            .statuses
            .remove(id)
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
        let display = if policy.requires_tor_for(pack) && !st.is_on_disk() && !st.unpublished() {
            policy.for_display(self.service.door_tor_ready())
        } else {
            policy
        };
        let view = pack_action_view(pack, st, display);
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
                w.open_dialog(cx, move |dialog, w, cx| {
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
                    let link = UiSurface::selectable_text("pack-release-url-val", target.clone(), cx);
                    dialog
                        .title("Open GitHub release link?")
                        .centered()
                        .width(px(440.).min(w.viewport_size().width - px(32.)))
                        .child(UiSurface::quiet(
                            "Your browser will open this GitHub release URL directly outside Cloak.",
                            cx,
                        ))
                        .child(cloak_ui_kit::ConfirmSheet::clamped_scroll("pack-release-url-scroll", w).child(link))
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
        if let Some(anchor) = view.settings {
            buttons = buttons.child(Btn::act(
                format!("{idle_id_prefix}-settings-{id}"),
                view.button_label,
                Btn::Ghost,
                cx.listener(move |this, _, window, cx| {
                    this.open_settings_at(anchor, window, cx);
                }),
            ));
        } else if !view.unpublished {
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
            && let Err((msg, record_error)) =
                check_pack_download_policy(pack, &data_dir, policy.to_service())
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
                let fixture_bodies = match fixture {
                    Some(client) => match offline_data::fetch_fixture_dataset_bodies(
                        ds,
                        &data_dir_worker,
                        level,
                        client,
                    )
                    .await
                    {
                        Ok(map) => Some(map),
                        Err(err) => return (None, err, None),
                    },
                    None => None,
                };
                return match ds.stage(data_dir_worker, level, fixture_bodies, tx).await {
                    Ok(stage) => (None, format!("Downloaded {}.", ds.name), Some(stage)),
                    Err(err) => (None, err, None),
                };
            }
            let svc_policy = policy.to_service();
            if removing {
                let notice = run_pack_remove(
                    pack,
                    data_dir_worker,
                    worker_service,
                    svc_policy,
                    cancel_worker,
                )
                .await;
                (None, notice, None)
            } else {
                let (status, notice) = run_pack_verify_or_install(
                    pack,
                    data_dir_worker,
                    worker_service,
                    force_reinstall,
                    is_network_download.then_some(svc_policy),
                    cancel_worker,
                    tx,
                )
                .await
                .unwrap_or_else(svc_pack_err);
                (Some(RuntimePackStatus::from(status)), notice, None)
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
                let ui_progress = RuntimePackStatus::from(progress);
                let _ = weak.update(cx, |this, cx| {
                    let current = live(this, cx);
                    RuntimePacksGlobal::update_existing(cx, &this.window_id, |st| {
                        if let Some(job) = st.active_jobs.get(pack.id)
                            && job.pack_gen == pack_gen
                            && !job.cancel.load(Ordering::SeqCst)
                        {
                            if current {
                                st.statuses.insert(pack.id, ui_progress);
                            } else {
                                st.request_cancel(pack.id);
                            }
                        }
                    });
                    cx.notify();
                });
            }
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
                    (!matches!(request, PackRequest::Dataset(..))).then(|| {
                        let (st, meta) = svc_inspect_with_meta(&data_dir, pack.id);
                        (RuntimePackStatus::from(st), meta)
                    })
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let current = live(this, cx);
                let mut refresh_guest = false;
                let mut refresh_engine = false;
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
                                .ok_or_else(|| notice.clone())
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
                        refresh_engine =
                            writes_disk && matches!(pack.id, "tensorfold" | "mlx_serve");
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
                if refresh_engine {
                    this.trigger_mlx_detection(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
