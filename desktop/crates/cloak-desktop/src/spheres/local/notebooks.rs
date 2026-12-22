//! `Local -> Notebooks (marimo)` renderer backed by `cloak_core::notebooks::NotebookService`,
//! inline GPUI Diff cell-edit review, inline cell editing, symlink-safe `.ipynb`/`.py` import,
//! off-UI-thread runtime/port probing, and managed loopback `127.0.0.1` `marimo` sessions.
//!
//! Per-window managed runtime state lives in a GPUI `Global` (`NotebookRuntimeGlobal`) so
//! `local/state.rs` and `local.rs` stay untouched while enforcing unconditional child teardown
//! on Stop, Lock, `SystemSleep` (hard lock / `service_generation` bump), `BreakUiMode != Normal`,
//! sphere leave, window close, app quit, and `Drop`.

use crate::integration_shell::{
    scrub_clipboard_if_digest_matches, spawn_await_apply, spawn_bg_apply, spawn_bg_guarded,
    wipe_clipboard_digest, wipe_opt_secret, wipe_secret_string,
};
use crate::spheres::local::content_tools::{
    bordered_alert_card, is_regular_non_symlink, read_input_trimmed, reject_windows_reparse_points,
};
use crate::spheres::local::registry::LocalPage;
use crate::spheres::local::state::{LocalUiState, local_ui_entity};
use crate::state::{AppSession, CloakSphere, GuardToken};
use crate::workspace::WorkspaceWindow;
use cloak_core::notebooks::{
    MARIMO_SANDBOX_HONESTY_NOTICE, MarimoExportFormat, MarimoServerLaunchSpec, NotebookDocument,
    NotebookLibrarySnapshot, NotebookNetworkPolicy, NotebookRuntimeKind, NotebookService,
    NotebookTemplateKind, NotebookTrustLevel, PINNED_MARIMO_VERSION, PINNED_PYTHON_VERSION,
    notebook_template_catalog, trust_allows_runtime,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path, user_home_dir,
};
use cloak_core::{ProcessJobObject, TorSocksResolver, spawn_managed_child};
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    OWNED_CLIPBOARD_MARKER, random_clipboard_salt, salted_clipboard_digest,
};
use cloak_platform::PlatformCapabilities;
use cloak_ui_kit::{
    ActionBar, BreakUiHarness, BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, InputCap,
    NoticeTone, PageHeader, PostureBanner, Row, SectionTabs, StatusPill, TextareaCapGuard,
    ThemeTokens, UiSurface, WindowStore,
};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    diff::{Diff, DiffChangeIndicator, DiffMode},
    h_flex,
    input::{Textarea, TextareaState},
    link::Link,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const MAX_NOTEBOOK_IMPORT_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_MARIMO_LOOPBACK_PORT: u16 = 2718;
const PROBE_IO_TIMEOUT: Duration = Duration::from_millis(180);
const MARIMO_START_TIMEOUT: Duration = Duration::from_secs(20);
const MARIMO_POLL_INTERVAL: Duration = Duration::from_millis(160);
const MARIMO_MONITOR_INTERVAL: Duration = Duration::from_millis(260);
const MAX_SESSION_LOG_LINES: usize = 120;
const MAX_LOG_LINE_BYTES: usize = 4_096;
const TOKEN_CLIPBOARD_TTL: Duration = Duration::from_secs(30);
const CELL_CAP_NOTICE: &str =
    "Cell is at the 262,144-character limit; extra text was not inserted.";
const INSTALL_OFFLINE: &str =
    "Switch out of Local Only or Offline mode in Settings to install marimo.";
const INSTALL_TOR: &str = "Start Tor in Settings before installing marimo in Anonymous Cloud mode.";
const PROXY_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];
const INLINE_EXEC_HONESTY_NOTE: &str = "Interactive Python cell execution runs in the local \
    loopback marimo session opened in your default browser (GPUI is a pure-GPU native interface \
    with no embedded webview engine). Source inspection, inline cell edits, diff review, and \
    template creation work directly here.";

type ClipboardDigest = ([u8; 16], [u8; 32]);
type NotebookSessionKey = (String, u64);
type NotebookMutation = Result<(NotebookLibrarySnapshot, Option<String>, String), String>;
type ChildProc = (Option<Child>, Option<ProcessJobObject>);
type ShutdownOut = (bool, Option<NotebookSessionKey>, Option<ClipboardDigest>);

fn lock_unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_utc_hms() -> String {
    chrono::Utc::now().format("%H:%M:%S UTC").to_string()
}

fn scrub_clipboard_if_matching(
    digest: Option<ClipboardDigest>,
    service: &DesktopService,
    cx: &mut App,
) {
    if let Some(target) = digest
        && scrub_clipboard_if_digest_matches(cx, target)
    {
        let _ = service.set_owned_clipboard_secret(None);
    }
}

/// Session authentication token kept strictly in memory; never formatted or persisted.
struct EphemeralSessionToken(String);

impl EphemeralSessionToken {
    fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for EphemeralSessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for EphemeralSessionToken {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.0);
    }
}

#[derive(Default)]
struct RuntimeProbeSnapshot {
    marimo_bin: Option<PathBuf>,
    python_bin: Option<PathBuf>,
    uv_bin: Option<PathBuf>,
    configured_port: u16,
    external_port_ready: bool,
    checked_at_utc: String,
}

impl RuntimeProbeSnapshot {
    fn with_default_port() -> Self {
        Self {
            configured_port: DEFAULT_MARIMO_LOOPBACK_PORT,
            ..Self::default()
        }
    }
}

#[derive(Default)]
enum MarimoInstallPhase {
    #[default]
    Idle,
    Installing {
        stage: String,
    },
    Failed {
        reason: String,
    },
}

#[derive(Clone)]
struct SessionMeta {
    doc_id: String,
    doc_title: String,
    port: u16,
    read_only: bool,
    network_policy: NotebookNetworkPolicy,
}

impl SessionMeta {
    fn for_doc(doc: &NotebookDocument, port: u16, read_only: bool) -> Self {
        Self {
            doc_id: doc.document_id.clone(),
            doc_title: doc.title.clone(),
            port,
            read_only,
            network_policy: doc.network_policy.clone(),
        }
    }
}

#[derive(Default)]
enum MarimoSessionPhase {
    #[default]
    Idle,
    Starting {
        meta: SessionMeta,
        stage: String,
    },
    Running {
        meta: SessionMeta,
        pid: u32,
        started_at: String,
        binary_label: String,
    },
    Failed {
        reason: String,
    },
}

struct ManagedMarimoHandle(Arc<MarimoSpawnSlots>);

#[derive(Default)]
struct MarimoSpawnSlots {
    cancel: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
    job: Mutex<Option<ProcessJobObject>>,
}

impl MarimoSpawnSlots {
    fn take_for_shutdown(&self) -> ChildProc {
        self.cancel.store(true, Ordering::SeqCst);
        (
            lock_unpoison(&self.child).take(),
            lock_unpoison(&self.job).take(),
        )
    }
}

impl Drop for ManagedMarimoHandle {
    fn drop(&mut self) {
        let (child, job) = self.0.take_for_shutdown();
        terminate_child(child, job, false);
    }
}

fn kill_child_now(child: &mut Option<Child>, job: Option<&ProcessJobObject>) {
    if let Some(j) = job {
        j.terminate_all();
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if job.is_none()
        && let Some(c) = child.as_ref()
    {
        let pid = c.id();
        if pid > 1 && pid <= i32::MAX as u32 && pid != std::process::id() {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: managed child owns its process group on macOS/Linux; `pid` is validated.
            unsafe {
                let _ = kill(-(pid as i32), 9);
            }
        }
    }
    if let Some(c) = child.as_mut() {
        let _ = c.kill();
    }
}

fn terminate_child(mut child: Option<Child>, job: Option<ProcessJobObject>, blocking: bool) {
    kill_child_now(&mut child, job.as_ref());
    let Some(mut c) = child else { return };
    if blocking {
        let _ = c.wait();
    } else if c.try_wait().ok().flatten().is_none() {
        let _ = std::thread::Builder::new()
            .name("cloak-marimo-reap".into())
            .spawn(move || {
                let _ = c.wait();
            });
    }
}

struct CellDraft {
    text: String,
    saved_code: String,
    base_revision: u64,
}

impl Drop for CellDraft {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.text);
        wipe_secret_string(&mut self.saved_code);
    }
}

#[derive(Default)]
struct NotebookRuntimeState {
    bound_window_id: Option<WindowId>,
    observers_attached: bool,
    last_service_gen: Option<u64>,
    last_security_profile: Option<SecurityProfile>,
    last_offline_enforced: bool,
    last_mode: BreakUiMode,
    _subs: Vec<Subscription>,
    _window_subs: Vec<Subscription>,

    probe_gen: u64,
    probe_busy: bool,
    probe_loaded: bool,
    probe_cancel: Option<Arc<AtomicBool>>,
    probe_task: Option<Task<()>>,
    probe: RuntimeProbeSnapshot,

    install_gen: u64,
    install_phase: MarimoInstallPhase,
    install_handle: Option<ManagedMarimoHandle>,
    install_task: Option<Task<()>>,
    install_notice: Option<String>,

    session_gen: u64,
    session_gen_atomic: Arc<AtomicU64>,
    session_read_only: bool,
    session_phase: MarimoSessionPhase,
    session_handle: Option<ManagedMarimoHandle>,
    session_token: Option<EphemeralSessionToken>,
    token_clipboard_digest: Option<ClipboardDigest>,
    token_clipboard_seq: u64,
    token_clipboard_task: Option<Task<()>>,
    session_logs: VecDeque<String>,
    session_task: Option<Task<()>>,
    session_notice: Option<String>,
    token_copied_at: Option<String>,

    edit_key: Option<(String, String)>,
    edit_saved_code: Option<String>,
    edit_base_revision: Option<u64>,
    edit_drafts: BTreeMap<(String, String), CellDraft>,
    edit_cell_textarea: Option<Entity<TextareaState>>,
    edit_cell_cap_guard: Option<TextareaCapGuard>,
    edit_pending_sync: Option<String>,
    edit_save_gen: u64,
    edit_status: Option<String>,
}

impl Drop for NotebookRuntimeState {
    fn drop(&mut self) {
        if let Some(mut digest) = self.stop_all(true, None).2 {
            wipe_clipboard_digest(&mut digest);
        }
    }
}

impl NotebookRuntimeState {
    fn new() -> Self {
        let mut st = Self::default();
        st.probe_gen = 1;
        st.edit_save_gen = 1;
        st.probe = RuntimeProbeSnapshot::with_default_port();
        st.bump_session_gen();
        st
    }

    fn cancel_probe(&mut self) -> bool {
        let was_busy = self.probe_busy || self.probe_task.is_some();
        if let Some(flag) = self.probe_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.probe_task = None;
        self.probe_busy = false;
        self.probe_gen = self.probe_gen.saturating_add(1);
        was_busy
    }

    fn install_busy(&self) -> bool {
        matches!(self.install_phase, MarimoInstallPhase::Installing { .. })
    }

    fn cancel_install(&mut self) -> bool {
        let changed = !matches!(self.install_phase, MarimoInstallPhase::Idle)
            || self.install_notice.is_some();
        self.install_gen = self.install_gen.saturating_add(1);
        self.install_handle = None;
        self.install_task = None;
        self.install_phase = MarimoInstallPhase::Idle;
        self.install_notice = None;
        changed
    }

    fn bump_session_gen(&mut self) -> u64 {
        // A document may be opened in more than one window.
        static NEXT_SESSION_GEN: AtomicU64 = AtomicU64::new(1);
        self.session_gen = NEXT_SESSION_GEN.fetch_add(1, Ordering::Relaxed);
        self.session_gen_atomic
            .store(self.session_gen, Ordering::Release);
        self.session_gen
    }

    fn editing_cell(&self, doc_id: &str) -> Option<&str> {
        self.edit_key
            .as_ref()
            .and_then(|(doc, cell)| (doc == doc_id).then_some(cell.as_str()))
    }

    fn editor_text(&self, cx: &App) -> Option<String> {
        self.edit_pending_sync.clone().or_else(|| {
            self.edit_cell_textarea
                .as_ref()
                .map(|ta| ta.read(cx).value().to_string())
        })
    }

    fn stash_active_editor_draft(&mut self, cx: &App) {
        let Some(key) = self.edit_key.clone() else {
            return;
        };
        if let (Some(text), Some(saved_code), Some(base_revision)) = (
            self.editor_text(cx),
            self.edit_saved_code.take(),
            self.edit_base_revision.take(),
        ) && text != saved_code
        {
            self.edit_drafts.insert(
                key,
                CellDraft {
                    text,
                    saved_code,
                    base_revision,
                },
            );
        }
    }

    fn clear_editor(&mut self) {
        self.edit_key = None;
        self.edit_base_revision = None;
        self.edit_cell_textarea = None;
        wipe_opt_secret(&mut self.edit_saved_code);
        wipe_opt_secret(&mut self.edit_pending_sync);
        self.edit_status = None;
        self.edit_save_gen = self.edit_save_gen.saturating_add(1);
        if let Some(guard) = self.edit_cell_cap_guard.take() {
            wipe_secret_string(&mut guard.sync(""));
        }
    }

    fn take_clipboard_digest(&mut self, expected_seq: Option<u64>) -> Option<ClipboardDigest> {
        if expected_seq.is_some_and(|exp| self.token_clipboard_seq != exp) {
            return None;
        }
        self.token_clipboard_task = None;
        self.token_clipboard_digest.take()
    }

    fn finish_session(
        &mut self,
        phase: MarimoSessionPhase,
        notice: Option<String>,
    ) -> Option<ClipboardDigest> {
        self.session_handle = None;
        self.session_token = None;
        self.token_copied_at = None;
        self.session_phase = phase;
        if notice.is_some() {
            self.session_notice = notice;
        }
        self.take_clipboard_digest(None)
    }

    fn take_session_for_shutdown(
        &mut self,
        notice: Option<String>,
        kill_async: bool,
    ) -> (ShutdownOut, ChildProc) {
        let stopped_doc = self
            .active_session()
            .map(|m| (m.doc_id.clone(), self.session_gen));
        let had_active =
            self.session_handle.is_some() || self.session_task.is_some() || stopped_doc.is_some();
        self.bump_session_gen();
        self.session_task = None;
        let (mut child, job) = self
            .session_handle
            .take()
            .map_or((None, None), |h| h.0.take_for_shutdown());
        self.session_token = None;
        self.token_copied_at = None;
        let digest = self.take_clipboard_digest(None);
        if had_active {
            self.session_phase = MarimoSessionPhase::Idle;
            self.session_notice = notice;
        }
        let proc = if kill_async {
            terminate_child(child, job, false);
            (None, None)
        } else {
            kill_child_now(&mut child, job.as_ref());
            (child, job)
        };
        ((had_active, stopped_doc, digest), proc)
    }

    fn has_runtime_state(&self) -> bool {
        self.probe_loaded
            || self.probe_busy
            || self.probe_task.is_some()
            || !matches!(self.install_phase, MarimoInstallPhase::Idle)
            || self.install_handle.is_some()
            || self.install_task.is_some()
            || self.install_notice.is_some()
            || !matches!(self.session_phase, MarimoSessionPhase::Idle)
            || self.session_handle.is_some()
            || self.session_task.is_some()
            || self.token_clipboard_digest.is_some()
            || !self.session_logs.is_empty()
            || self.session_notice.is_some()
            || self.edit_cell_textarea.is_some()
            || self.edit_key.is_some()
            || !self.edit_drafts.is_empty()
    }

    fn stop_all(&mut self, wipe_sensitive: bool, notice: Option<String>) -> ShutdownOut {
        let (p, install) = (self.cancel_probe(), self.cancel_install());
        let ((s, stopped_doc, digest), _) = self.take_session_for_shutdown(notice, true);
        let wiped = wipe_sensitive && {
            let had = self.has_runtime_state();
            self.session_phase = MarimoSessionPhase::Idle;
            self.session_logs.clear();
            self.session_notice = None;
            self.probe_loaded = false;
            self.probe = RuntimeProbeSnapshot::with_default_port();
            self.edit_drafts.clear();
            self.clear_editor();
            had
        };
        (p || install || s || wiped, stopped_doc, digest)
    }

    fn active_session(&self) -> Option<&SessionMeta> {
        match &self.session_phase {
            MarimoSessionPhase::Starting { meta, .. }
            | MarimoSessionPhase::Running { meta, .. } => Some(meta),
            _ => None,
        }
    }

    fn exit_failure(&self, when: &str, status: ExitStatus) -> MarimoSessionPhase {
        let reason = match self.session_logs.back().filter(|l| !l.is_empty()) {
            Some(hint) => format!("marimo exited {when} ({status}): {hint}"),
            None => format!("marimo exited {when} ({status})."),
        };
        MarimoSessionPhase::Failed { reason }
    }

    fn push_log_line(&mut self, line: String) {
        if self.session_logs.len() >= MAX_SESSION_LOG_LINES {
            self.session_logs.pop_front();
        }
        self.session_logs.push_back(line);
    }

    fn running_port_for(&self, doc_id: &str) -> Option<u16> {
        match &self.session_phase {
            MarimoSessionPhase::Running { meta, .. } if meta.doc_id == doc_id => Some(meta.port),
            _ => None,
        }
    }
}

#[derive(Default)]
struct NotebookRuntimeGlobal {
    windows: BTreeMap<String, Entity<NotebookRuntimeState>>,
}

impl Global for NotebookRuntimeGlobal {}

fn notebook_rt_entity(window_id: &str, cx: &mut App) -> Entity<NotebookRuntimeState> {
    if let Some(ent) = cx
        .default_global::<NotebookRuntimeGlobal>()
        .windows
        .get(window_id)
    {
        return ent.clone();
    }
    let created = cx.new(|_| NotebookRuntimeState::new());
    cx.default_global::<NotebookRuntimeGlobal>()
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

fn sync_cell_textarea(ent: &Entity<NotebookRuntimeState>, window: &mut Window, cx: &mut App) {
    if ent.read(cx).edit_pending_sync.is_none() {
        return;
    }
    let Some((ta, guard, text)) = ent.update(cx, |st, _| {
        Some((
            st.edit_cell_textarea.clone()?,
            st.edit_cell_cap_guard.clone(),
            st.edit_pending_sync.take()?,
        ))
    }) else {
        return;
    };
    if let Some(guard) = guard {
        wipe_secret_string(&mut guard.set_value(&ta, text, window, cx));
    } else {
        ta.update(cx, |s, cx| s.set_value(text, window, cx));
    }
}

fn ensure_notebook_rt_window_bound(
    window_id: &str,
    service: &DesktopService,
    window: &mut Window,
    cx: &mut App,
) {
    let live_id = window.window_handle().window_id();
    let ent = notebook_rt_entity(window_id, cx);
    let prev_win = ent.read(cx).bound_window_id;
    if prev_win == Some(live_id) && ent.read(cx).edit_cell_textarea.is_some() {
        return sync_cell_textarea(&ent, window, cx);
    }
    if prev_win.is_some_and(|p| p != live_id) {
        let digest = ent.update(cx, |st, _| {
            st._window_subs.clear();
            st.stop_all(true, None).2
        });
        scrub_clipboard_if_matching(digest, service, cx);
    }
    let ta = cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder("Edit Python or Markdown cell code, then stage in Diff or save to disk…")
            .soft_wrap(true)
    });
    let cap_ent = ent.downgrade();
    let (ta_cap_sub, ta_cap_guard) =
        InputCap::cap_textarea(&ta, 262_144, window, cx, move |rejected, cx| {
            let _ = cap_ent.update(cx, |st, cx| {
                let next = if rejected {
                    Some(CELL_CAP_NOTICE.to_owned())
                } else if st.edit_status.as_deref() == Some(CELL_CAP_NOTICE) {
                    None
                } else {
                    return;
                };
                st.edit_status = next;
                cx.notify();
            });
        });
    let (close_key, close_svc) = (window_id.to_owned(), service.clone());
    let close_sub = cx.on_window_closed(move |cx, closed_id| {
        let owned = closed_id == live_id
            && cx
                .try_global::<NotebookRuntimeGlobal>()
                .and_then(|g| g.windows.get(&close_key))
                .is_some_and(|e| e.read(cx).bound_window_id == Some(closed_id));
        if owned
            && let Some(removed) = cx
                .global_mut::<NotebookRuntimeGlobal>()
                .windows
                .remove(&close_key)
        {
            let digest = removed.update(cx, |st, _| st.stop_all(true, None).2);
            scrub_clipboard_if_matching(digest, &close_svc, cx);
        }
    });
    let weak_rt = ent.downgrade();
    let visibility_sub = window.observe_window_visibility(move |vis, _, cx| {
        if !vis.is_visible() {
            let _ = weak_rt.update(cx, |st, cx| {
                if st.cancel_install() {
                    cx.notify();
                }
            });
        }
    });
    let (quit_key, quit_svc) = (window_id.to_owned(), service.clone());
    let quit_sub = cx.on_app_quit(move |cx| {
        let mut digest = None;
        let to_wait = cx
            .try_global::<NotebookRuntimeGlobal>()
            .and_then(|g| g.windows.get(&quit_key).cloned())
            .map(|e| {
                e.update(cx, |st, _| {
                    st.cancel_probe();
                    st.cancel_install();
                    let ((_, _, d), proc) = st.take_session_for_shutdown(None, false);
                    digest = d;
                    proc
                })
            });
        scrub_clipboard_if_matching(digest, &quit_svc, cx);
        let bg = cx.background_executor().clone();
        async move {
            if let Some((child, job)) = to_wait
                && (child.is_some() || job.is_some())
            {
                bg.spawn(async move { terminate_child(child, job, true) })
                    .await;
            }
        }
    });
    ent.update(cx, |st, cx| {
        st.bound_window_id = Some(live_id);
        st.edit_cell_textarea = Some(ta);
        st.edit_cell_cap_guard = Some(ta_cap_guard);
        st._window_subs = vec![close_sub, quit_sub, ta_cap_sub, visibility_sub];
        cx.notify();
    });
    sync_cell_textarea(&ent, window, cx);
}

pub(crate) fn runtime_kind_label(kind: NotebookRuntimeKind) -> &'static str {
    match kind {
        NotebookRuntimeKind::LocalPython => "Local Python",
        NotebookRuntimeKind::SealedVm => "Sealed VM",
        NotebookRuntimeKind::Wasm => "WASM",
    }
}

fn notebook_network_label(policy: &NotebookNetworkPolicy) -> String {
    match policy {
        NotebookNetworkPolicy::Off => "Off. Local Python sets loopback proxy environment variables \
            and HF_HUB_OFFLINE=1. These settings are advisory and provide no OS-level network sandbox."
            .into(),
        NotebookNetworkPolicy::ApprovedDomains(d) => format!("Approved domains ({})", d.len()),
        NotebookNetworkPolicy::UserApproved => "User-approved outbound access".into(),
    }
}

pub(crate) fn notebook_trust_label(trust: NotebookTrustLevel) -> &'static str {
    match trust {
        NotebookTrustLevel::SourceOnly => "Source only",
        NotebookTrustLevel::Wasm => "WebAssembly",
        NotebookTrustLevel::Sealed => "Sealed VM",
        NotebookTrustLevel::LocalTrusted => "Local trusted",
    }
}

impl LocalUiState {
    pub(super) fn invalidate_notebook_library(&mut self) {
        self.notebook_load_gen = self.notebook_load_gen.saturating_add(1);
        self.notebook_library_loading = false;
        self.notebook_library_loaded = false;
    }
}

fn apply_notebook_snapshot(
    state: &mut LocalUiState,
    snap: NotebookLibrarySnapshot,
    select_doc_id: Option<String>,
    cx: &mut App,
) {
    let document = |id: &str| snap.notebooks.iter().find(|doc| doc.document_id == id);
    let pending = state.notebook_pending_target_doc_id.take();
    let selected = if let Some(req_id) = select_doc_id.or(pending) {
        document(&req_id).or_else(|| {
            state.notebook_error_notice = Some(format!(
                "Notebook '{req_id}' is no longer available in the local library."
            ));
            None
        })
    } else {
        state.notebook_selected_doc_id.as_deref().and_then(document)
    };
    state.notebook_selected_revision = selected.map_or(0, |d| d.local_document_revision);
    state.notebook_selected_doc_id = selected.map(|d| d.document_id.clone());
    let rts: Vec<_> = cx
        .try_global::<NotebookRuntimeGlobal>()
        .map(|g| g.windows.values().cloned().collect())
        .unwrap_or_default();
    for rt_ent in rts {
        rt_ent.update(cx, |rt, cx| {
            if let Some((doc_id, cell_id)) = &rt.edit_key
                && let Some(doc) = document(doc_id)
                && let Some(cell) = doc.cells.iter().find(|c| &c.cell_id == cell_id)
                && rt.editor_text(cx) == rt.edit_saved_code
            {
                if rt.edit_saved_code.as_ref() != Some(&cell.code) {
                    rt.edit_pending_sync = Some(cell.code.clone());
                    rt.edit_saved_code = Some(cell.code.clone());
                }
                rt.edit_base_revision = Some(doc.local_document_revision);
                cx.notify();
            }
        });
    }
    state.notebook_library_snapshot = Some(snap);
    state.rebuild_notebook_diff(cx);
}

fn apply_notebook_mutation(state: &mut LocalUiState, result: NotebookMutation, cx: &mut App) {
    match result {
        Ok((snap, select_doc_id, notice)) => {
            state.notebook_library_loaded = true;
            state.notebook_error_notice = None;
            state.notebook_launch_notice = Some(notice);
            apply_notebook_snapshot(state, snap, select_doc_id, cx);
        }
        Err(e) => state.notebook_error_notice = Some(e),
    }
}

fn open_checked_notebook(
    data_dir: &Path,
    doc_id: &str,
    expected_rev: u64,
    verb: &str,
) -> Result<NotebookService, String> {
    let svc = NotebookService::open_live(data_dir).map_err(|e| e.to_string())?;
    let cur = svc.get(doc_id).map_err(|e| e.to_string())?;
    if cur.local_document_revision != expected_rev {
        return Err(format!(
            "Notebook changed to revision {} {verb}; reload first.",
            cur.local_document_revision
        ));
    }
    Ok(svc)
}

pub(crate) fn import_local_notebook_file(
    data_dir: &Path,
    path: &Path,
) -> Result<(NotebookLibrarySnapshot, NotebookDocument), String> {
    if !path.is_absolute() {
        return Err("Enter an absolute local path to a .ipynb or .py file.".into());
    }
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    if ext != "ipynb" && ext != "py" {
        return Err("Only .ipynb and .py files can be imported as local notebooks.".into());
    }
    reject_windows_reparse_points(path, "Reparse points are refused for notebook import.")?;
    let bytes =
        read_bounded_regular_file_if_present(path, MAX_NOTEBOOK_IMPORT_BYTES, "notebook import")
            .map_err(|e| {
                if e.kind() != std::io::ErrorKind::PermissionDenied {
                    return format!("Could not read notebook file: {e}");
                }
                let msg = e.to_string();
                Format::pick(
                    msg.contains("symlink") || msg.contains("parent traversal"),
                    "Symbolic links and parent traversal paths are refused for notebook import.",
                    "Permission denied while reading notebook file.",
                )
                .to_owned()
            })?
            .ok_or_else(|| format!("File not found ({}).", path.display()))?;
    if bytes.is_empty() {
        return Err("Notebook import file must be non-empty and under 4 MB.".into());
    }
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Imported Notebook");
    let mut svc = NotebookService::open_live(data_dir).map_err(|e| e.to_string())?;
    let doc = if ext == "ipynb" {
        svc.import_ipynb(title, &bytes)
    } else {
        svc.import_python_script(title, &bytes)
    }
    .map_err(|e| e.to_string())?;
    Ok((svc.snapshot(), doc))
}

fn is_executable_file(path: &Path, strict_no_symlink: bool) -> bool {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let (m, canon_parent) = if strict_no_symlink {
        if reject_symlink_path(path).is_err()
            || reject_windows_reparse_points(path, "reparse").is_err()
        {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        (meta, None)
    } else {
        let Ok(canon) = fs::canonicalize(path) else {
            return false;
        };
        let Ok(meta) = fs::metadata(&canon) else {
            return false;
        };
        (meta, canon.parent().map(Path::to_path_buf))
    };
    let is_regular = !(strict_no_symlink && m.file_type().is_symlink()) && m.is_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = m.permissions().mode();
        is_regular
            && (mode & 0o111) != 0
            && (mode & 0o002) == 0
            && !canon_parent.is_some_and(|parent| {
                fs::metadata(&parent).is_ok_and(|pm| (pm.permissions().mode() & 0o002) != 0)
            })
    }
    #[cfg(not(unix))]
    {
        let _ = canon_parent;
        is_regular
    }
}

#[derive(Clone, Copy)]
enum LocalBin {
    Marimo,
    Python,
    Uv,
}

fn find_local_bin(bin: LocalBin, data_dir: &Path) -> Option<PathBuf> {
    let win = PlatformCapabilities::current().is_windows();
    let names: &[&str] = match (bin, win) {
        (LocalBin::Marimo, true) => &["marimo.exe", "marimo.cmd"],
        (LocalBin::Marimo, false) => &["marimo"],
        (LocalBin::Python, true) => &["python.exe", "python3.exe"],
        (LocalBin::Python, false) => &["python3", "python"],
        (LocalBin::Uv, true) => &["uv.exe"],
        (LocalBin::Uv, false) => &["uv"],
    };
    find_local_executable(names, data_dir)
}

fn marimo_install_command(has_uv: bool, has_python: bool) -> String {
    let installer = Format::pick(has_uv || !has_python, "uv tool", "python3 -m pip");
    format!("{installer} install marimo=={PINNED_MARIMO_VERSION}")
}

fn find_local_executable(bin_names: &[&str], data_dir: &Path) -> Option<PathBuf> {
    const PACK_DIRS: &[&str] = &[
        "packs/notebooks/bin",
        "packs/notebooks/Scripts",
        "packs/notebooks/.venv/bin",
        "packs/notebooks/.venv/Scripts",
        "packs/notebooks",
        "runtime/notebooks/bin",
        "runtime/notebooks/Scripts",
        "runtime/notebooks/.venv/bin",
        "runtime/notebooks/.venv/Scripts",
    ];
    let find_in = |dir: &Path, strict| {
        bin_names
            .iter()
            .map(|n| dir.join(n))
            .find(|p| is_executable_file(p, strict))
    };
    if let Some(f) = PACK_DIRS
        .iter()
        .find_map(|rel| find_in(&data_dir.join(rel), true))
    {
        return Some(f);
    }
    let caps = PlatformCapabilities::current();
    let sub = caps.venv_bin_dir();
    let abs_env = |k: &str| {
        std::env::var_os(k)
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
    };
    let mut dirs = Vec::new();
    if let Some(r) = abs_env("VIRTUAL_ENV") {
        dirs.push(r.join(sub));
    }
    if caps.is_windows()
        && let Some(r) = abs_env("APPDATA")
    {
        dirs.push(r.join("uv").join("tools").join("marimo").join("Scripts"));
    }
    if let Some(home) = user_home_dir() {
        dirs.extend([
            home.join(".local/share/uv/tools/marimo").join(sub),
            home.join(".local/bin"),
        ]);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var).filter(|d| d.is_absolute()));
    }
    if caps.is_macos() {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    dirs.iter().find_map(|dir| find_in(dir, false))
}

fn configured_marimo_env_port() -> Option<u16> {
    std::env::var("CLOAK_MARIMO_LOOPBACK_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
}

fn configured_marimo_loopback_port() -> u16 {
    configured_marimo_env_port().unwrap_or(DEFAULT_MARIMO_LOOPBACK_PORT)
}

fn choose_managed_loopback_port() -> Result<u16, String> {
    if let Some(port) = configured_marimo_env_port() {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map(|_| port)
            .map_err(|_| {
                format!(
                    "Configured CLOAK_MARIMO_LOOPBACK_PORT ({port}) is already in use on 127.0.0.1."
                )
            });
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("Could not reserve an ephemeral 127.0.0.1 port: {e}"))?
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("Could not inspect reserved 127.0.0.1 port: {e}"))
}

fn probe_loopback_http_path(port: u16, path: &str, timeout: Duration) -> Option<bool> {
    use cloak_core::darkbloom_mcp::{
        LoopbackHttpError, LoopbackHttpLimits, loopback_http_request_raw,
    };
    let limits = LoopbackHttpLimits {
        max_header_bytes: 16 * 1024,
        max_body_bytes: 64 * 1024,
        connect_timeout: timeout,
        read_slice: timeout,
        reject_redirects: false,
        deadline: Instant::now() + timeout,
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    match loopback_http_request_raw(addr, "GET", path, &[], &[], limits, None) {
        Ok(resp) if (200..400).contains(&resp.status) => Some(true),
        Err(LoopbackHttpError::Unreachable) => None,
        _ => Some(false),
    }
}

fn probe_loopback_marimo_ready(port: u16) -> bool {
    port > 0
        && match probe_loopback_http_path(port, "/health", PROBE_IO_TIMEOUT) {
            Some(ready) => {
                ready || probe_loopback_http_path(port, "/", PROBE_IO_TIMEOUT) == Some(true)
            }
            None => false,
        }
}

fn run_runtime_probe_blocking(
    data_dir: &Path,
    skip_port: Option<u16>,
    cancel: &AtomicBool,
) -> RuntimeProbeSnapshot {
    let mut probe = RuntimeProbeSnapshot {
        configured_port: configured_marimo_loopback_port(),
        ..RuntimeProbeSnapshot::default()
    };
    if cancel.load(Ordering::Acquire) {
        return probe;
    }
    probe.marimo_bin = find_local_bin(LocalBin::Marimo, data_dir);
    probe.python_bin = find_local_bin(LocalBin::Python, data_dir);
    probe.uv_bin = find_local_bin(LocalBin::Uv, data_dir);
    if !cancel.load(Ordering::Acquire) {
        probe.external_port_ready = skip_port != Some(probe.configured_port)
            && probe_loopback_marimo_ready(probe.configured_port);
        probe.checked_at_utc = now_utc_hms();
    }
    probe
}

fn has_non_symlink_pack(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && reject_windows_reparse_points(path, "reparse").is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink())
}

fn build_clean_child_path(bin: &Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = bin.parent().map(Path::to_path_buf).into_iter().collect();
    if PlatformCapabilities::current().is_windows() {
        let root = std::env::var_os("SYSTEMROOT")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        dirs.extend([root.join("System32"), root]);
    } else {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn apply_windows_child_env(cmd: &mut Command, profile: &Path, tmp: &Path, extra_keys: &[&str]) {
    if !PlatformCapabilities::current().is_windows() {
        return;
    }
    for key in extra_keys {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.envs([
        ("USERPROFILE", profile.as_os_str()),
        ("TEMP", tmp.as_os_str()),
        ("TMP", tmp.as_os_str()),
    ]);
}

fn validate_loopback_host_args(spec: &MarimoServerLaunchSpec) -> bool {
    if spec.host != "127.0.0.1" {
        return false;
    }
    let (mut saw_host, mut args) = (false, spec.args.iter().map(String::as_str));
    while let Some(arg) = args.next() {
        match arg {
            "0.0.0.0" | "::" | "[::]" | "0:0:0:0:0:0:0:0" => return false,
            "--host" if args.next() != Some("127.0.0.1") => return false,
            "--host" | "--host=127.0.0.1" => saw_host = true,
            _ if arg.starts_with("--host=") => return false,
            _ => {}
        }
    }
    saw_host
}

fn build_marimo_command(
    marimo_bin: &Path,
    spec: &MarimoServerLaunchSpec,
    network_policy: &NotebookNetworkPolicy,
) -> Result<Command, String> {
    if !validate_loopback_host_args(spec) {
        return Err("Refused launch: marimo must bind strictly to 127.0.0.1.".into());
    }
    if spec.has_forbidden_secret_env() {
        return Err("Refused launch: forbidden secret environment key detected.".into());
    }
    let mut cmd = Command::new(marimo_bin);
    cmd.args(&spec.args)
        .current_dir(&spec.workspace_dir)
        .env_clear();
    for (k, v) in &spec.env {
        if !matches!(
            k.to_ascii_uppercase().as_str(),
            "PATH" | "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY"
        ) {
            cmd.env(k, v);
        }
    }
    for key in PROXY_ENV_KEYS {
        cmd.env_remove(key);
    }
    cmd.env("PATH", build_clean_child_path(marimo_bin));
    let tmp = spec.workspace_dir.join("tmp");
    apply_windows_child_env(
        &mut cmd,
        &spec.workspace_dir,
        &tmp,
        &["SYSTEMROOT", "SystemDrive", "COMSPEC", "PATHEXT", "WINDIR"],
    );
    if let Some(venv_root) = marimo_bin.parent().and_then(Path::parent)
        && venv_root.join("pyvenv.cfg").is_file()
    {
        cmd.env("VIRTUAL_ENV", venv_root);
    }
    cmd.envs([
        ("PYTHONUNBUFFERED", "1"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("PYTHONUTF8", "1"),
        ("MARIMO_SKIP_UPDATE_CHECK", "1"),
        ("DO_NOT_TRACK", "1"),
    ]);
    if *network_policy == NotebookNetworkPolicy::Off {
        // `env_clear()` already stripped host proxies; preserve loopback blackhole & bypass.
        let blackhole = |k: &str, fb: &str| {
            spec.env
                .get(k)
                .map(String::as_str)
                .filter(|v| matches!(*v, "http://127.0.0.1:0" | "http://127.0.0.1:9"))
                .unwrap_or(fb)
                .to_owned()
        };
        let http_p = blackhole("HTTP_PROXY", "http://127.0.0.1:0");
        let https_p = blackhole("HTTPS_PROXY", &http_p);
        let no_proxy = spec
            .env
            .get("NO_PROXY")
            .map(String::as_str)
            .filter(|v| {
                let hosts: Vec<_> = v.split(',').map(str::trim).collect();
                hosts.contains(&"127.0.0.1")
                    && hosts.iter().any(|h| h.eq_ignore_ascii_case("localhost"))
                    && hosts.iter().all(|h| {
                        matches!(*h, "127.0.0.1" | "::1") || h.eq_ignore_ascii_case("localhost")
                    })
            })
            .unwrap_or("127.0.0.1,localhost");
        cmd.envs([
            ("HF_HUB_OFFLINE", "1"),
            ("HTTP_PROXY", &http_p),
            ("HTTPS_PROXY", &https_p),
            ("http_proxy", &http_p),
            ("https_proxy", &https_p),
            ("NO_PROXY", no_proxy),
            ("no_proxy", no_proxy),
        ]);
    }
    Ok(cmd)
}

fn configure_marimo_stdio(cmd: &mut Command) {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
}

fn secret_value_end(value: &str, delimiter: u8) -> Option<usize> {
    if delimiter == 0 {
        value.find(|c: char| {
            c.is_whitespace() || matches!(c, '&' | '#' | '"' | '\'' | ')' | ']' | ',' | ';')
        })
    } else {
        value.find(delimiter as char)
    }
}

fn redact_query_secret(input: &str, key: &str, require_delim_before: bool) -> (String, Option<u8>) {
    const MARKER: &str = "[REDACTED]";
    let (key_low, input_low) = (key.to_ascii_lowercase(), input.to_ascii_lowercase());
    let (mut out, mut rest, mut unterminated) = (String::with_capacity(input.len()), input, None);
    // ASCII case folding preserves byte offsets, so only the original slice needs advancing.
    while let Some(pos) = input_low[input.len() - rest.len()..].find(&key_low) {
        out.push_str(&rest[..pos]);
        let before = out.as_bytes().last().copied();
        out.push_str(&rest[pos..pos + key.len()]);
        let after = &rest[pos + key.len()..];
        let boundary_ok = !require_delim_before
            || before.is_none_or(|b| {
                b.is_ascii_whitespace() || matches!(b, b'?' | b'&' | b';' | b'(' | b'[' | b',')
            });
        if !boundary_ok {
            rest = after;
            continue;
        }
        let quote = after.bytes().next().filter(|&b| b == b'"' || b == b'\'');
        let val = quote.map_or(after, |q| {
            out.push(q as char);
            &after[1..]
        });
        if let Some(tail) = val.strip_prefix(MARKER) {
            out.push_str(MARKER);
            rest = tail;
            continue;
        }
        if quote.is_none() && val.is_empty() {
            // Defer empty trailing `key=` so the next chunk's overlap captures even a quoted value.
            rest = "";
            break;
        }
        let delim = quote.unwrap_or(0);
        let end = secret_value_end(val, delim).unwrap_or(val.len());
        out.push_str(MARKER);
        unterminated = (end == val.len()).then_some(delim);
        rest = &val[end..];
    }
    out.push_str(rest);
    (out, unterminated)
}

fn replace_ascii_case_insensitive(input: String, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input;
    }
    let (input_low, needle_low) = (input.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let (mut out, mut last) = (String::with_capacity(input.len()), 0);
    for (offset, _) in input_low.match_indices(&needle_low) {
        out.push_str(&input[last..offset]);
        out.push_str(replacement);
        last = offset + needle.len();
    }
    out.push_str(&input[last..]);
    out
}

fn redact_session_log_raw(raw: &str, token: &str) -> (String, Option<u8>) {
    const KEYS: &[(&str, bool)] = &[
        ("access_token=", false),
        ("token_password=", false),
        ("token-password=", false),
        ("token-password ", false),
        ("token_password ", false),
        ("token=", true),
        ("bearer ", true),
    ];
    let (mut cleaned, mut unterminated) = (raw.to_owned(), None);
    for &(key, delim) in KEYS {
        let (next, open_quote) = redact_query_secret(&cleaned, key, delim);
        cleaned = next;
        unterminated = open_quote.or(unterminated);
    }
    let safe = replace_ascii_case_insensitive(cleaned, token, "[REDACTED]")
        .chars()
        .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
        .collect();
    (safe, unterminated)
}

fn spawn_log_reader(
    stream: Box<dyn std::io::Read + Send>,
    prefix: &'static str,
    token: EphemeralSessionToken,
    cancel: Arc<AtomicBool>,
    tx: smol::channel::Sender<String>,
) {
    let _ = std::thread::Builder::new()
        .name("cloak-marimo-log".into())
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            let (mut buf, mut carry, mut unterm) = (Vec::new(), String::new(), None);
            let overlap = token
                .as_str()
                .len()
                .saturating_add(1)
                .clamp(128, MAX_LOG_LINE_BYTES / 2);
            let emit = |raw: &str| {
                let chunk = Format::end_truncate(raw.trim_end(), 480);
                if !chunk.is_empty() {
                    let msg = if prefix.is_empty() {
                        chunk
                    } else {
                        format!("{prefix}{chunk}")
                    };
                    let _ = tx.try_send(msg);
                }
            };
            while !cancel.load(Ordering::Acquire) {
                buf.fill(0);
                buf.clear();
                let n = reader
                    .by_ref()
                    .take(MAX_LOG_LINE_BYTES as u64)
                    .read_until(b'\n', &mut buf)
                    .unwrap_or(0);
                if n == 0 {
                    if !carry.is_empty() {
                        let (mut redacted, _) = redact_session_log_raw(&carry, token.as_str());
                        emit(&redacted);
                        wipe_secret_string(&mut redacted);
                        wipe_secret_string(&mut carry);
                    }
                    break;
                }
                let ended_nl = buf.last() == Some(&b'\n');
                let mut chunk = String::from_utf8_lossy(&buf).into_owned();
                let mut slice: &str = &chunk;
                if let Some(delim) = unterm {
                    if let Some(pos) = secret_value_end(slice, delim) {
                        slice = &slice[pos..];
                        unterm = None;
                    } else {
                        slice = "";
                        if ended_nl {
                            unterm = None;
                        }
                    }
                }
                let mut combined = String::with_capacity(carry.len() + slice.len());
                combined.push_str(&carry);
                combined.push_str(slice);
                wipe_secret_string(&mut chunk);
                wipe_secret_string(&mut carry);
                let (mut redacted, new_unterm) = redact_session_log_raw(&combined, token.as_str());
                wipe_secret_string(&mut combined);
                if ended_nl {
                    unterm = None;
                    emit(&redacted);
                } else {
                    unterm = new_unterm.or(unterm);
                    let split =
                        redacted.floor_char_boundary(redacted.len().saturating_sub(overlap));
                    if split > 0 {
                        emit(&redacted[..split]);
                    }
                    carry.push_str(&redacted[split..]);
                }
                wipe_secret_string(&mut redacted);
            }
            buf.fill(0);
            wipe_secret_string(&mut carry);
            drop(token);
        });
}

fn spawn_marimo_log_pipes(
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    token: Option<&EphemeralSessionToken>,
    cancel: &Arc<AtomicBool>,
    tx: smol::channel::Sender<String>,
) {
    let mk_tok =
        || EphemeralSessionToken(token.map_or_else(String::new, |t| t.as_str().to_owned()));
    if let Some(out) = stdout {
        spawn_log_reader(Box::new(out), "", mk_tok(), Arc::clone(cancel), tx.clone());
    }
    if let Some(err) = stderr {
        spawn_log_reader(Box::new(err), "[err] ", mk_tok(), Arc::clone(cancel), tx);
    }
}

async fn wait_for_log_drain(
    rx: &smol::channel::Receiver<String>,
    cancel: Option<&AtomicBool>,
    attempts: usize,
    cx: &AsyncApp,
) {
    for _ in 0..attempts {
        if rx.is_closed() || cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            break;
        }
        cx.background_executor()
            .timer(Duration::from_millis(15))
            .await;
    }
}

fn check_notebook_source(path: &Path) -> Result<(), String> {
    if is_regular_non_symlink(path) {
        return Ok(());
    }
    Err(format!(
        "Notebook source file is missing or not a regular file ({}).",
        path.display()
    ))
}

fn validate_notebook_launch(
    data_dir: &Path,
    reviewed: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
    require_local_python: bool,
) -> Result<(NotebookService, NotebookDocument), String> {
    if reviewed.trust_state == NotebookTrustLevel::SourceOnly {
        return Err(format!(
            "'{}' is in SourceOnly read-only preview. Approve a runtime ({}) first.",
            reviewed.title,
            runtime_kind_label(reviewed.runtime_kind)
        ));
    }
    if !trust_allows_runtime(reviewed.trust_state, reviewed.runtime_kind) {
        return Err(format!(
            "Notebook trust level ({}) does not allow runtime {}.",
            notebook_trust_label(reviewed.trust_state),
            runtime_kind_label(reviewed.runtime_kind)
        ));
    }
    if require_local_python && reviewed.runtime_kind != NotebookRuntimeKind::LocalPython {
        return Err(format!(
            "Managed loopback sessions launch the Local Python runtime; '{}' is configured for {}. \
             Switch runtime to Local Python to start a local marimo server.",
            reviewed.title,
            runtime_kind_label(reviewed.runtime_kind)
        ));
    }
    reviewed
        .network_policy
        .validate_for_profile(profile, offline)
        .map_err(|e| e.to_string())?;
    let svc = NotebookService::open_live(data_dir)
        .map_err(|e| format!("Could not verify saved notebook library on disk: {e}"))?;
    let live = svc.get(&reviewed.document_id).map_err(|_| {
        format!(
            "Saved notebook '{}' no longer exists on disk. Reload the notebook library.",
            reviewed.title
        )
    })?;
    if live.local_document_revision != reviewed.local_document_revision
        || live.trust_state != reviewed.trust_state
        || live.runtime_kind != reviewed.runtime_kind
        || live.network_policy != reviewed.network_policy
    {
        return Err(
            "The notebook or its settings changed. Reload and review before launching.".into(),
        );
    }
    let live = live.clone();
    reject_windows_reparse_points(
        &live.source_path,
        "Refused launch: notebook source path contains a reparse point.",
    )?;
    check_notebook_source(&live.source_path)?;
    Ok((svc, live))
}

/// HTTP 2xx/3xx indicates a response on loopback, without authenticating the server.
pub(crate) fn check_notebook_external_launch_readiness(
    data_dir: &Path,
    doc: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
) -> Result<String, String> {
    validate_notebook_launch(data_dir, doc, profile, offline, false)?;
    let port = configured_marimo_loopback_port();
    let local_bin = match doc.runtime_kind {
        NotebookRuntimeKind::SealedVm | NotebookRuntimeKind::Wasm => {
            let (rel, name) = if doc.runtime_kind == NotebookRuntimeKind::SealedVm {
                ("packs/notebooks/sealed-vm", "Sealed VM notebook runtime")
            } else {
                ("packs/notebooks/wasm", "Offline marimo WASM viewer")
            };
            if !has_non_symlink_pack(&data_dir.join(rel)) {
                return Err(format!(
                    "{name} pack is not installed on disk. Install it before opening in an external browser."
                ));
            }
            None
        }
        NotebookRuntimeKind::LocalPython => {
            let Some(bin) = find_local_bin(LocalBin::Marimo, data_dir) else {
                let has_py = find_local_bin(LocalBin::Python, data_dir).is_some()
                    || find_local_bin(LocalBin::Uv, data_dir).is_some();
                let note = Format::pick(
                    has_py,
                    "Local Python/uv is present, but marimo is not installed",
                    "Neither Python 3.12 nor marimo 0.26.1 runtime pack is installed",
                );
                return Err(format!(
                    "External browser not opened: {note}. Install marimo {PINNED_MARIMO_VERSION} \
                     (e.g. `uv tool install marimo=={PINNED_MARIMO_VERSION}`) and start a managed \
                     loopback session."
                ));
            };
            Some(bin.display().to_string())
        }
    };
    if probe_loopback_marimo_ready(port) {
        return Ok(format!("http://127.0.0.1:{port}/"));
    }
    Err(match local_bin {
        Some(bin) => format!(
            "Found local marimo ({bin}), but no healthy loopback session is listening on \
             http://127.0.0.1:{port} for '{}'. Click Start Session first.",
            doc.title
        ),
        None => format!(
            "No healthy loopback marimo session is listening on http://127.0.0.1:{port} for '{}'.",
            doc.title
        ),
    })
}

fn next_new_cell_id(doc: &NotebookDocument) -> String {
    (doc.cells.len() + 1..)
        .map(|n| format!("cell-{n}"))
        .find(|cand| !doc.cells.iter().any(|c| &c.cell_id == cand))
        .unwrap_or_else(|| "cell-1".into())
}

struct SpawnedMarimo {
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    port: u16,
    pid: u32,
    token: EphemeralSessionToken,
    network_policy: NotebookNetworkPolicy,
    binary_label: String,
    doc_title: String,
}

fn spawn_managed_marimo_blocking(
    data_dir: &Path,
    reviewed: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
    read_only: bool,
    slots: &MarimoSpawnSlots,
) -> Result<SpawnedMarimo, String> {
    if slots.cancel.load(Ordering::Acquire) {
        return Err("Session launch cancelled.".into());
    }
    let Some(marimo_bin) = find_local_bin(LocalBin::Marimo, data_dir) else {
        let (has_uv, has_py) = (
            find_local_bin(LocalBin::Uv, data_dir).is_some(),
            find_local_bin(LocalBin::Python, data_dir).is_some(),
        );
        let cmd_str = marimo_install_command(has_uv, has_py);
        let hint = if has_uv || has_py {
            cmd_str
        } else {
            format!("Install Python {PINNED_PYTHON_VERSION} or uv, then `{cmd_str}`")
        };
        return Err(format!(
            "marimo is not installed on this machine (checked Cloak packs, venv, and PATH). \
             Install it first: {hint}"
        ));
    };
    let (svc, live) = validate_notebook_launch(data_dir, reviewed, profile, offline, true)?;
    if slots.cancel.load(Ordering::Acquire) {
        return Err("Session launch cancelled.".into());
    }
    let port = choose_managed_loopback_port()?;
    let mut spec = svc
        .prepare_launch_spec(&live.document_id, profile, offline, port, read_only)
        .map_err(|e| format!("Could not prepare marimo launch spec: {e}"))?;
    let cmd_res = build_marimo_command(&marimo_bin, &spec, &live.network_policy);
    // Wrap immediately so any early return (including `spawn_managed_child` error) wipes the token.
    let token = EphemeralSessionToken(std::mem::take(&mut spec.ephemeral_token));
    wipe_secret_string(&mut spec.loopback_url);
    let mut wipe_next = false;
    for arg in &mut spec.args {
        if wipe_next {
            wipe_secret_string(arg);
            wipe_next = false;
        } else if arg == "--token-password" {
            wipe_next = true;
        } else if arg.starts_with("--token-password=") {
            wipe_secret_string(arg);
        }
    }
    let (pid, stdout, stderr) = spawn_marimo_child(cmd_res?, slots)?;
    Ok(SpawnedMarimo {
        stdout,
        stderr,
        port: spec.port,
        pid,
        token,
        network_policy: live.network_policy,
        binary_label: Format::middle_truncate(&marimo_bin.display().to_string(), 64),
        doc_title: live.title,
    })
}

fn spawn_marimo_child(
    mut cmd: Command,
    slots: &MarimoSpawnSlots,
) -> Result<(u32, Option<ChildStdout>, Option<ChildStderr>), String> {
    configure_marimo_stdio(&mut cmd);
    let program = cmd.get_program().to_string_lossy().into_owned();
    if slots.cancel.load(Ordering::SeqCst) {
        return Err("Launch cancelled.".into());
    }
    let mut child =
        spawn_managed_child(cmd).map_err(|e| format!("Could not start {program}. {e}"))?;
    let (pid, stdout, stderr) = (child.id(), child.stdout.take(), child.stderr.take());
    #[cfg(any(windows, target_os = "linux"))]
    let job = match ProcessJobObject::attach_pid(pid) {
        Ok(job) => Some(job),
        Err(e) => {
            terminate_child(Some(child), None, true);
            return Err(format!(
                "Could not supervise the marimo process tree. Startup stopped. {e}"
            ));
        }
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let job = None;
    // Publish `child` and `job` atomically (same lock order as `take_for_shutdown`) and re-check
    // `cancel` so dropping either task mid-spawn cannot leave an orphan child process behind.
    {
        let (mut cg, mut jg) = (lock_unpoison(&slots.child), lock_unpoison(&slots.job));
        if !slots.cancel.load(Ordering::SeqCst) {
            *cg = Some(child);
            *jg = job;
            return Ok((pid, stdout, stderr));
        }
    }
    drop(stdout);
    drop(stderr);
    terminate_child(Some(child), job, true);
    Err("Launch cancelled.".into())
}

fn marimo_install_blocker(s: &AppSession, probe: &RuntimeProbeSnapshot) -> Option<String> {
    if s.offline_session_enforced || s.security_profile == SecurityProfile::LocalOnly {
        Some(INSTALL_OFFLINE.into())
    } else if s.security_profile.enforces_tor_and_cover() && !s.tor_available {
        Some(INSTALL_TOR.into())
    } else if probe.uv_bin.is_none() && probe.python_bin.is_none() {
        Some(format!(
            "Install uv or Python {PINNED_PYTHON_VERSION}, then click Recheck Runtime."
        ))
    } else {
        None
    }
}

fn check_install_path(path: &Path) -> Result<(), String> {
    reject_symlink_path(path).map_err(|e| format!("Cannot use this runtime folder. {e}"))?;
    reject_windows_reparse_points(
        path,
        "Cloak cannot install marimo through a Windows folder link.",
    )
}

fn install_command(program: &Path, home: &Path) -> Command {
    let win = PlatformCapabilities::current().is_windows();
    let mut cmd = Command::new(program);
    cmd.current_dir(home)
        .env_clear()
        .env("PATH", build_clean_child_path(program))
        .envs([("HOME", home.as_os_str()), ("TMPDIR", home.as_os_str())])
        .envs([
            ("UV_NO_CONFIG", "1"),
            ("PIP_CONFIG_FILE", Format::pick(win, "NUL", "/dev/null")),
        ]);
    apply_windows_child_env(&mut cmd, home, home, &["SYSTEMROOT"]);
    cmd
}

async fn run_install_command(
    cmd: Command,
    slots: &MarimoSpawnSlots,
    logs: &smol::channel::Sender<String>,
) -> Result<(), String> {
    let (_, stdout, stderr) = spawn_marimo_child(cmd, slots)?;
    spawn_marimo_log_pipes(stdout, stderr, None, &slots.cancel, logs.clone());
    loop {
        {
            let mut child = lock_unpoison(&slots.child);
            let proc = child.as_mut().ok_or("Installation cancelled.")?;
            if let Some(status) = proc
                .try_wait()
                .map_err(|e| format!("Could not check installation. {e}"))?
            {
                *child = None;
                if let Some(job) = lock_unpoison(&slots.job).take() {
                    job.disarm();
                }
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "Installation stopped ({status}). Check the log below and try again."
                    ))
                };
            }
        }
        smol::Timer::after(MARIMO_POLL_INTERVAL).await;
    }
}

async fn install_marimo(
    service: DesktopService,
    guard: GuardToken,
    uv_bin: Option<PathBuf>,
    python_bin: Option<PathBuf>,
    slots: Arc<MarimoSpawnSlots>,
    stages: smol::channel::Sender<String>,
    logs: smol::channel::Sender<String>,
) -> Result<(), String> {
    let packs = service.data_dir().join("packs");
    let notebooks = packs.join("notebooks");
    let venv = notebooks.join(".venv");
    let caps = PlatformCapabilities::current();
    let bin = venv.join(caps.venv_bin_dir());
    let (python, marimo) = (
        bin.join(caps.executable_name("python")),
        bin.join(caps.executable_name("marimo")),
    );
    for dir in [&packs, &notebooks, &venv] {
        check_install_path(dir)?;
        make_owner_only_dir(dir)
            .map_err(|e| format!("Could not prepare {}. {e}", dir.display()))?;
    }
    let home = tempfile::tempdir_in(&notebooks)
        .map_err(|e| format!("Could not prepare the installer folder. {e}"))?;
    let (mut create, mut install) = if let Some(uv) = uv_bin {
        let interpreters = notebooks.join(".uv-python");
        check_install_path(&interpreters)?;
        let (mut c, mut i) = (
            install_command(&uv, home.path()),
            install_command(&uv, home.path()),
        );
        c.env("UV_PYTHON_INSTALL_DIR", &interpreters).arg("venv");
        if fs::read_dir(&venv)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
        {
            c.arg("--allow-existing");
        }
        i.env("UV_PYTHON_INSTALL_DIR", &interpreters)
            .args(["pip", "install", "--python"])
            .arg(&python);
        (c, i)
    } else if let Some(exe) = python_bin {
        let (mut c, mut i) = (
            install_command(&exe, home.path()),
            install_command(&python, home.path()),
        );
        c.args(["-m", "venv"]);
        i.args(["-m", "pip", "install", "--disable-pip-version-check"]);
        (c, i)
    } else {
        return Err(format!(
            "Install uv or Python {PINNED_PYTHON_VERSION}, then click Recheck Runtime."
        ));
    };
    create.arg(&venv);
    install.arg(format!("marimo=={PINNED_MARIMO_VERSION}"));
    let config = venv.join("pyvenv.cfg");
    for (index, mut cmd) in [create, install].into_iter().enumerate() {
        check_install_path(&config)?;
        check_install_path(&marimo)?;
        let stage = if index == 0 {
            "Creating the isolated Python environment…".to_owned()
        } else {
            if !config.is_file() || !is_executable_file(&python, false) {
                return Err(
                    "Could not verify the isolated Python environment. Check the installation log."
                        .into(),
                );
            }
            format!("Installing marimo {PINNED_MARIMO_VERSION}…")
        };
        let live = AppSession::from_snapshot(&service.snapshot().map_err(|e| e.to_string())?);
        if GuardToken::from_session(&live, guard.domain_gen, None, guard.via_tor) != Some(guard)
            || service.is_fixture_mode()
            || slots.cancel.load(Ordering::Acquire)
        {
            return Err("Installation stopped because the session changed.".into());
        }
        // Keep the Unix socket relay alive for the full lifetime of this child.
        let _resolver = if guard.via_tor {
            let r =
                TorSocksResolver::new(service.discover_managed_tor_endpoint(live.tor_available));
            let proxy = {
                let handle = service.runtime_bridge().handle();
                let _entered = handle.enter();
                r.resolve_proxy_url(INSTALL_TOR)?
            };
            for key in PROXY_ENV_KEYS {
                cmd.env(key, &proxy);
            }
            cmd.env("NO_PROXY", "127.0.0.1,localhost");
            Some(r)
        } else {
            None
        };
        let _ = stages.try_send(stage);
        run_install_command(cmd, &slots, &logs).await?;
    }
    if !is_executable_file(&marimo, true) {
        return Err(format!(
            "Could not verify {}. Try installing marimo again.",
            marimo.display()
        ));
    }
    Ok(())
}

// Hold the lock through each journal write so an older stop cannot race a newer start.
fn notebook_session_records() -> MutexGuard<'static, HashMap<String, u64>> {
    static RECORDS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    lock_unpoison(RECORDS.get_or_init(Mutex::default))
}

fn interrupt_notebook_session(data_dir: &Path, doc_id: &str, generation: u64) {
    let records = notebook_session_records();
    if records.get(doc_id) == Some(&generation)
        && let Ok(mut svc) = NotebookService::open_live(data_dir)
    {
        let _ = svc.interrupt(doc_id);
    }
}

/// Apply a change only to the session that scheduled it and notify on a real update.
fn update_marimo_session(
    runtime: &WeakEntity<NotebookRuntimeState>,
    generation: u64,
    cx: &mut AsyncApp,
    update: impl FnOnce(&mut NotebookRuntimeState) -> bool,
) -> bool {
    runtime
        .update(cx, |st, cx| {
            if st.session_gen != generation || !update(st) {
                return false;
            }
            cx.notify();
            true
        })
        .unwrap_or(false)
}

fn drain_log_rx(rt: &mut NotebookRuntimeState, rx: &smol::channel::Receiver<String>) -> bool {
    let mut any = false;
    while let Ok(line) = rx.try_recv() {
        rt.push_log_line(line);
        any = true;
    }
    any
}

fn persist_inline_cell_edit(
    data_dir: &Path,
    key: &(String, String),
    code: &str,
    expected_rev: u64,
    commit_now: bool,
    running_here: bool,
) -> NotebookMutation {
    let (doc_id, cell_id) = key;
    let mut svc = open_checked_notebook(data_dir, doc_id, expected_rev, "before saving cell edit")?;
    let rationale = Format::pick(
        commit_now,
        "Saved inline edit from Cloak Notebooks",
        "Staged inline edit from Cloak Notebooks",
    );
    let prop = svc
        .propose_cell_edit(doc_id, cell_id, code, rationale, "user", false)
        .map_err(|e| format!("Could not stage cell edit: {e}"))?;
    let msg = if commit_now {
        let doc = svc
            .commit_cell_edits(doc_id, &prop.proposal_id, false)
            .map_err(|e| format!("Could not commit cell edit: {e}"))?;
        let hint = Format::pick(
            running_here,
            " Reload the browser tab or restart the session to pick up disk edits.",
            "",
        );
        format!(
            "Saved cell '{cell_id}' to '{}' (rev {}).{hint}",
            doc.title, doc.local_document_revision
        )
    } else {
        let doc = svc.get(doc_id).map_err(|e| e.to_string())?;
        format!(
            "Staged cell '{cell_id}' edit in the diff gutter for '{}'. Review and click Commit Edit to save.",
            doc.title
        )
    };
    Ok((svc.snapshot(), None, msg))
}

struct SessionRunner {
    weak_ws: WeakEntity<WorkspaceWindow>,
    weak_rt: WeakEntity<NotebookRuntimeState>,
    weak_ui: WeakEntity<LocalUiState>,
    slots: Arc<MarimoSpawnSlots>,
    svc: DesktopService,
    data_dir: PathBuf,
    doc_id: String,
    captured_gen: u64,
    session_gen_atomic: Arc<AtomicU64>,
    profile: SecurityProfile,
    offline: bool,
    expected_svc_gen: u64,
    expected_policy_epoch: u64,
}

impl SessionRunner {
    fn cancelled(&self) -> bool {
        self.slots.cancel.load(Ordering::Acquire)
    }

    fn posture_ok(&self, policy: &NotebookNetworkPolicy, cx: &mut AsyncApp) -> bool {
        !self.cancelled()
            && self
                .weak_ws
                .read_with(cx, |this, cx| {
                    let live = this.session.read(cx);
                    !live.locked
                        && live.service_generation == self.expected_svc_gen
                        && live.policy_epoch == self.expected_policy_epoch
                        && policy
                            .validate_for_profile(
                                live.security_profile,
                                live.offline_session_enforced,
                            )
                            .is_ok()
                        && this.active_sphere == CloakSphere::Local
                        && !this.is_any_break_ui_active(cx)
                })
                .unwrap_or(false)
            && self.weak_ui.upgrade().is_some()
    }

    fn finish(&self, phase: MarimoSessionPhase, cx: &mut AsyncApp) -> bool {
        update_marimo_session(&self.weak_rt, self.captured_gen, cx, |st| {
            let _ = st.finish_session(phase, None);
            true
        })
    }

    fn abort(&self, cx: &mut AsyncApp) -> bool {
        let (child, job) = self.slots.take_for_shutdown();
        terminate_child(child, job, false);
        self.finish(MarimoSessionPhase::Idle, cx)
    }

    async fn poll(
        &self,
        port: u16,
        check_health: bool,
        cx: &mut AsyncApp,
    ) -> Option<(Option<ExitStatus>, bool)> {
        if self.cancelled() {
            return None;
        }
        let slots = Arc::clone(&self.slots);
        let res = cx
            .background_spawn(async move {
                let exited = {
                    let mut g = lock_unpoison(&slots.child);
                    let status = g.as_mut().and_then(|c| c.try_wait().ok().flatten());
                    if status.is_some() {
                        *g = None;
                    }
                    status
                };
                (
                    exited,
                    check_health && exited.is_none() && probe_loopback_marimo_ready(port),
                )
            })
            .await;
        (!self.cancelled()).then_some(res)
    }

    async fn interrupt(&self, cx: &mut AsyncApp) {
        if self.session_gen_atomic.load(Ordering::Acquire) != self.captured_gen {
            return;
        }
        let (dir, id, atom, g) = (
            self.data_dir.clone(),
            self.doc_id.clone(),
            Arc::clone(&self.session_gen_atomic),
            self.captured_gen,
        );
        cx.background_spawn(async move {
            if atom.load(Ordering::Acquire) == g {
                interrupt_notebook_session(&dir, &id, g);
            }
        })
        .await;
    }
}

async fn run_managed_marimo_lifecycle(
    run: SessionRunner,
    doc: NotebookDocument,
    mut meta: SessionMeta,
    cx: &mut AsyncApp,
) {
    let (dir, slots, profile, offline, ro) = (
        run.data_dir.clone(),
        Arc::clone(&run.slots),
        run.profile,
        run.offline,
        meta.read_only,
    );
    let spawned = cx
        .background_spawn(async move {
            spawn_managed_marimo_blocking(&dir, &doc, profile, offline, ro, &slots)
        })
        .await;
    let SpawnedMarimo {
        stdout,
        stderr,
        port,
        pid,
        doc_title,
        binary_label,
        network_policy,
        token,
    } = match spawned {
        Ok(s) => s,
        Err(reason) => {
            run.finish(MarimoSessionPhase::Failed { reason }, cx);
            return;
        }
    };
    meta.port = port;
    meta.doc_title = doc_title.clone();
    meta.network_policy = network_policy;
    let pipe_token = EphemeralSessionToken(token.as_str().to_owned());
    let still_ok = run.posture_ok(&meta.network_policy, cx)
        && update_marimo_session(&run.weak_rt, run.captured_gen, cx, |st| {
            if st.session_handle.is_none() {
                return false;
            }
            st.session_token = Some(token);
            st.session_phase = MarimoSessionPhase::Starting {
                meta: meta.clone(),
                stage: format!("Waiting for http://127.0.0.1:{port}/health…"),
            };
            true
        });
    if !still_ok {
        run.abort(cx);
        return;
    }
    let (log_tx, log_rx) = smol::channel::bounded::<String>(256);
    spawn_marimo_log_pipes(stdout, stderr, Some(&pipe_token), &run.slots.cancel, log_tx);
    drop(pipe_token);

    let deadline = Instant::now() + MARIMO_START_TIMEOUT;
    loop {
        if Instant::now() >= deadline {
            let reason = format!(
                "Timed out waiting for http://127.0.0.1:{port}/health after {} s.",
                MARIMO_START_TIMEOUT.as_secs()
            );
            run.finish(MarimoSessionPhase::Failed { reason }, cx);
            return;
        }
        let Some((exited, healthy)) = run.poll(port, true, cx).await else {
            return;
        };
        update_marimo_session(&run.weak_rt, run.captured_gen, cx, |st| {
            drain_log_rx(st, &log_rx)
        });
        if let Some(code) = exited {
            wait_for_log_drain(&log_rx, Some(&run.slots.cancel), 10, cx).await;
            update_marimo_session(&run.weak_rt, run.captured_gen, cx, |st| {
                drain_log_rx(st, &log_rx);
                let phase = st.exit_failure("before becoming ready", code);
                let _ = st.finish_session(phase, None);
                true
            });
            return;
        }
        if healthy {
            break;
        }
        cx.background_executor().timer(MARIMO_POLL_INTERVAL).await;
    }
    if !run.posture_ok(&meta.network_policy, cx) {
        run.abort(cx);
        return;
    }
    let (dir_rec, id_rec, cancel_rec, g_rec) = (
        run.data_dir.clone(),
        run.doc_id.clone(),
        Arc::clone(&run.slots.cancel),
        run.captured_gen,
    );
    cx.background_spawn(async move {
        let mut records = notebook_session_records();
        if !cancel_rec.load(Ordering::Acquire)
            && records.get(&id_rec).is_none_or(|&prev| prev < g_rec)
            && let Ok(mut svc) = NotebookService::open_live(&dir_rec)
            && svc
                .record_local_session_started(&id_rec, profile, offline)
                .is_ok()
        {
            records.insert(id_rec, g_rec);
        }
    })
    .await;
    if run.cancelled() {
        return;
    }
    let started_at = now_utc_hms();
    let became_running = run.posture_ok(&meta.network_policy, cx)
        && update_marimo_session(&run.weak_rt, run.captured_gen, cx, |st| {
            if st.session_handle.is_none() {
                return false;
            }
            drain_log_rx(st, &log_rx);
            st.session_phase = MarimoSessionPhase::Running {
                meta,
                pid,
                started_at,
                binary_label,
            };
            st.session_notice = Some(format!(
                "http://127.0.0.1:{port}/ responded to the HTTP readiness check. \
                 The session token stays in memory."
            ));
            true
        });
    if !became_running {
        let was_cancelled = run.cancelled();
        if run.abort(cx) && !was_cancelled {
            run.interrupt(cx).await;
        }
        return;
    }
    loop {
        cx.background_executor()
            .timer(MARIMO_MONITOR_INTERVAL)
            .await;
        let Some((exited, _)) = run.poll(port, false, cx).await else {
            return;
        };
        if exited.is_some() {
            wait_for_log_drain(&log_rx, Some(&run.slots.cancel), 8, cx).await;
        }
        let (mut exit_digest, mut should_interrupt) = (None, false);
        let keep_going = run
            .weak_rt
            .update(cx, |st, rt_cx| {
                if st.session_gen != run.captured_gen {
                    return false;
                }
                let notify = drain_log_rx(st, &log_rx);
                if let Some(status) = exited {
                    // Capture `!cancel` before dropping `session_handle`, whose `Drop` sets cancel.
                    should_interrupt = !run.cancelled();
                    let (phase, notice) = if status.success() {
                        (
                            MarimoSessionPhase::Idle,
                            Some(format!("marimo session for '{doc_title}' exited cleanly.")),
                        )
                    } else {
                        (st.exit_failure("unexpectedly", status), None)
                    };
                    exit_digest = st.finish_session(phase, notice);
                    rt_cx.notify();
                    return false;
                }
                if notify {
                    rt_cx.notify();
                }
                true
            })
            .unwrap_or(false);
        if exit_digest.is_some() {
            cx.update(|cx| scrub_clipboard_if_matching(exit_digest.take(), &run.svc, cx));
        }
        if !keep_going {
            if exited.is_some() && should_interrupt {
                run.interrupt(cx).await;
            }
            return;
        }
    }
}

impl WorkspaceWindow {
    fn notebook_rt(&self, cx: &mut App) -> Entity<NotebookRuntimeState> {
        notebook_rt_entity(&self.window_id, cx)
    }

    fn update_notebook_rt<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut NotebookRuntimeState, &mut Context<NotebookRuntimeState>) -> R,
    ) -> R {
        self.notebook_rt(cx).update(cx, f)
    }

    fn finish_rt_shutdown(
        &self,
        stopped_doc: Option<NotebookSessionKey>,
        digest: Option<ClipboardDigest>,
        cx: &mut Context<Self>,
    ) {
        scrub_clipboard_if_matching(digest, &self.service, cx);
        if let Some(doc_id) = stopped_doc {
            self.record_notebook_interrupt_bg(doc_id, cx);
        }
    }

    fn notebook_live_ready(&self, cx: &App) -> bool {
        !self.session.read(cx).locked
            && !self.service.is_fixture_mode()
            && !self.is_any_break_ui_active(cx)
    }

    fn ensure_notebook_runtime_observers(&self, cx: &mut Context<Self>) {
        let rt_ent = self.notebook_rt(cx);
        if rt_ent.read(cx).observers_attached {
            return;
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let init_gen = self.session.read(cx).service_generation;
        let rt_notify_sub = cx.observe(&rt_ent, |_, _, cx| cx.notify());
        let sess_sub = cx.observe(&self.session, |this, session, cx| {
            let live = session.read(cx).clone();
            if this.sync_notebook_rt_posture(&live, this.break_ui_mode(cx), cx) {
                cx.notify();
            }
        });
        let self_sub = cx.observe_self(|this, cx| {
            // Keep a live marimo session running when opening F1 Help inside the Local sphere.
            if this.active_sphere == CloakSphere::Local {
                if this.help_open {
                    this.update_notebook_rt(cx, |st, _| {
                        if st.install_busy() {
                            st.cancel_install();
                        }
                    });
                }
                return;
            }
            let (changed, stopped_doc, digest) = this.update_notebook_rt(cx, |st, _| {
                st.stop_all(
                    false,
                    Some("Stopped managed marimo session when leaving the Local sphere.".into()),
                )
            });
            this.finish_rt_shutdown(stopped_doc, digest, cx);
            if changed {
                cx.notify();
            }
        });
        let ui_sub = cx.observe(&ui_ent, |this, ui, cx| {
            let mode = this.break_ui_mode(cx);
            let changed = if mode != BreakUiMode::Normal {
                let live = this.session.read(cx).clone();
                this.sync_notebook_rt_posture(&live, mode, cx)
            } else {
                ui.read(cx).active_page != LocalPage::Notebooks
                    && this.update_notebook_rt(cx, |st, _| st.cancel_probe() | st.cancel_install())
            };
            if changed {
                cx.notify();
            }
        });
        rt_ent.update(cx, |st, _| {
            st.observers_attached = true;
            st.last_service_gen = Some(init_gen);
            st._subs = vec![rt_notify_sub, sess_sub, self_sub, ui_sub];
        });
    }

    fn sync_notebook_rt_posture(
        &self,
        live: &AppSession,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> bool {
        let (changed, stopped_doc, digest) = self.update_notebook_rt(cx, |st, _| {
            let gen_bumped = st
                .last_service_gen
                .is_some_and(|g| g != live.service_generation);
            let entered_restricted = (live.offline_session_enforced && !st.last_offline_enforced)
                || (live.security_profile == SecurityProfile::LocalOnly
                    && st.last_security_profile != Some(SecurityProfile::LocalOnly));
            let entered_preview = mode != BreakUiMode::Normal && mode != st.last_mode;
            let profile_changed = st.last_security_profile != Some(live.security_profile);
            st.last_service_gen = Some(live.service_generation);
            st.last_security_profile = Some(live.security_profile);
            st.last_offline_enforced = live.offline_session_enforced;
            st.last_mode = mode;
            if live.locked || gen_bumped || mode != BreakUiMode::Normal {
                return if entered_preview || st.has_runtime_state() {
                    let (changed, _, digest) = st.stop_all(true, None);
                    (changed, None, digest)
                } else {
                    (false, None, None)
                };
            }
            if let Some(meta) = st.active_session()
                && (entered_restricted
                    || meta
                        .network_policy
                        .validate_for_profile(live.security_profile, live.offline_session_enforced)
                        .is_err())
            {
                return st.stop_all(
                    false,
                    Some("Stopped marimo session due to privacy policy change.".into()),
                );
            }
            if entered_restricted
                || profile_changed
                || (st.install_busy()
                    && live.security_profile.enforces_tor_and_cover()
                    && !live.tor_available)
            {
                return (st.cancel_install(), None, None);
            }
            (false, None, None)
        });
        self.finish_rt_shutdown(stopped_doc, digest, cx);
        changed
    }

    fn refresh_notebook_runtime_probe(&self, force: bool, cx: &mut Context<Self>) {
        if !self.notebook_live_ready(cx) {
            return;
        }
        let (ui_ent, rt_ent) = (local_ui_entity(&self.window_id, cx), self.notebook_rt(cx));
        let skip_port = {
            let st = rt_ent.read(cx);
            if st.install_busy() || (!force && (st.probe_loaded || st.probe_busy)) {
                return;
            }
            st.active_session().map(|m| m.port).filter(|&p| p > 0)
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let expected_gen = rt_ent.update(cx, |st, _| {
            st.cancel_probe();
            st.probe_busy = true;
            st.probe_cancel = Some(Arc::clone(&cancel));
            st.probe_gen
        });
        let expected_svc_gen = self.session.read(cx).service_generation;
        let (data_dir, weak_rt, weak_ui, cancel_bg) = (
            self.service.data_dir(),
            rt_ent.downgrade(),
            ui_ent.downgrade(),
            Arc::clone(&cancel),
        );
        let task = cx.spawn(async move |weak, cx| {
            let snap = cx
                .background_spawn(async move {
                    run_runtime_probe_blocking(&data_dir, skip_port, &cancel_bg)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !this.notebook_session_current(expected_svc_gen, cx)
                    || this.is_any_break_ui_active(cx)
                    || weak_ui.upgrade().is_none()
                    || cancel.load(Ordering::Acquire)
                {
                    return;
                }
                let _ = weak_rt.update(cx, |st, rt_cx| {
                    if st.probe_gen == expected_gen {
                        st.probe_busy = false;
                        st.probe_loaded = true;
                        st.probe_cancel = None;
                        st.probe_task = None;
                        st.probe = snap;
                        rt_cx.notify();
                    }
                });
            });
        });
        rt_ent.update(cx, |st, _| st.probe_task = Some(task));
    }

    fn start_marimo_install(&self, cx: &mut Context<Self>) {
        let (rt, ui) = (self.notebook_rt(cx), local_ui_entity(&self.window_id, cx));
        let (s, state) = (self.session.read(cx), rt.read(cx));
        if !self.notebook_live_ready(cx)
            || self.active_sphere != CloakSphere::Local
            || self.help_open
            || ui.read(cx).active_page != LocalPage::Notebooks
            || !state.probe_loaded
            || state.probe_busy
            || state.probe.marimo_bin.is_some()
            || state.install_busy()
            || state.active_session().is_some()
        {
            return;
        }
        if let Some(reason) = marimo_install_blocker(s, &state.probe) {
            return self.notebook_error(&reason, cx);
        }
        if cx
            .global::<NotebookRuntimeGlobal>()
            .windows
            .values()
            .any(|r| r.read(cx).install_busy())
        {
            return self.notebook_error("Another window is already installing marimo.", cx);
        }
        let via_tor = s.security_profile.enforces_tor_and_cover();
        let Some(guard) =
            GuardToken::from_session(s, state.install_gen.saturating_add(1), None, via_tor)
        else {
            return;
        };
        let (uv_bin, python_bin) = (state.probe.uv_bin.clone(), state.probe.python_bin.clone());
        let slots = Arc::new(MarimoSpawnSlots::default());
        rt.update(cx, |st, cx| {
            st.install_gen = guard.domain_gen;
            st.install_notice = None;
            st.session_logs.clear();
            st.install_phase = MarimoInstallPhase::Installing {
                stage: "Preparing the marimo installer…".into(),
            };
            st.install_handle = Some(ManagedMarimoHandle(slots.clone()));
            cx.notify();
        });
        let (weak_rt, weak_ui, service) = (rt.downgrade(), ui.downgrade(), self.service.clone());
        let task = cx.spawn(async move |weak, cx| {
            let ((stage_tx, stage_rx), (log_tx, log_rx)) =
                (smol::channel::bounded(2), smol::channel::bounded(256));
            let mut work = cx.background_spawn(install_marimo(
                service, guard, uv_bin, python_bin, slots, stage_tx, log_tx,
            ));
            loop {
                let result = smol::future::poll_once(&mut work).await;
                let finished = result.is_some();
                if finished {
                    wait_for_log_drain(&log_rx, None, 4, cx).await;
                }
                let _ = weak.update(cx, |this, cx| {
                    let current =
                        GuardToken::from_session(this.session.read(cx), guard.domain_gen, None, via_tor)
                            == Some(guard)
                            && !this.is_any_break_ui_active(cx)
                            && !this.help_open
                            && this.active_sphere == CloakSphere::Local
                            && weak_ui
                                .upgrade()
                                .is_some_and(|u| u.read(cx).active_page == LocalPage::Notebooks);
                    let installed = weak_rt.update(cx, |st, cx| {
                        if st.install_gen != guard.domain_gen {
                            return false;
                        }
                        if !current {
                            st.cancel_install();
                            cx.notify();
                            return false;
                        }
                        if drain_log_rx(st, &log_rx) {
                            cx.notify();
                        }
                        while let Ok(stage) = stage_rx.try_recv() {
                            st.install_phase = MarimoInstallPhase::Installing { stage };
                            cx.notify();
                        }
                        let Some(res) = result else { return false };
                        st.install_handle = None;
                        st.install_task = None;
                        cx.notify();
                        if let Err(reason) = res {
                            st.install_phase = MarimoInstallPhase::Failed { reason };
                            return false;
                        }
                        st.install_phase = MarimoInstallPhase::Idle;
                        st.probe_loaded = false;
                        st.install_notice = Some(format!(
                            "Installed marimo {PINNED_MARIMO_VERSION} into Cloak's isolated runtime. \
                             Ready to start a session."
                        ));
                        true
                    });
                    if installed.unwrap_or(false) {
                        this.refresh_notebook_runtime_probe(true, cx);
                    }
                });
                if finished {
                    break;
                }
                cx.background_executor().timer(MARIMO_POLL_INTERVAL).await;
            }
        });
        rt.update(cx, |st, _| st.install_task = Some(task));
    }

    fn nb_btn(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        spec: (Btn, bool),
        f: impl Fn(&Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        Btn::of(
            id,
            label,
            spec.0,
            spec.1,
            cx.listener(move |w, _, _, cx| f(w, cx)),
        )
    }

    fn diff_choice(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        select: impl Fn(&mut LocalUiState) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        Btn::choice(
            id,
            label,
            active,
            cx.listener(move |this, _, _, cx| {
                local_ui_entity(&this.window_id, cx).update(cx, |s, cx| {
                    select(s);
                    s.rebuild_notebook_diff(cx);
                    cx.notify();
                });
                cx.notify();
            }),
        )
    }

    /// Records a requested notebook document ID from cross-domain navigation (e.g. Agent Home)
    /// and clears the cached-loaded flag so Notebooks reloads the exact target instead of keeping
    /// a stale previous selection open.
    pub(crate) fn stage_pending_notebook_target(&self, doc_id: Option<String>, cx: &mut App) {
        let Some(req_id) = doc_id.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            s.notebook_pending_target_doc_id = Some(req_id);
            s.notebook_selected_doc_id = None;
            s.notebook_selected_revision = 0;
            s.notebook_error_notice = None;
            s.notebook_library_loaded = false;
            cx.notify();
        });
    }

    pub(super) fn sync_notebooks_readonly(&self, force: bool, cx: &mut Context<Self>) {
        let st = local_ui_entity(&self.window_id, cx).read(cx);
        if !force && (st.notebook_library_loaded || st.notebook_library_loading) {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.notebook_load_gen,
            |s| s.notebook_library_loading = true,
            |dir| {
                NotebookService::open_live(&dir)
                    .map(|s| s.snapshot())
                    .map_err(|e| e.to_string())
            },
            |s, loaded, cx| {
                s.notebook_library_loading = false;
                s.notebook_library_loaded = true;
                match loaded {
                    Ok(snap) => {
                        s.notebook_error_notice = None;
                        apply_notebook_snapshot(s, snap, None, cx);
                    }
                    Err(e) => {
                        s.notebook_error_notice =
                            Some(format!("Could not read local notebook library: {e}"));
                    }
                }
            },
            cx,
        );
    }

    fn notebook_error(&self, message: &str, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| s.notebook_error_notice = Some(message.into()));
    }

    fn run_notebook_mutation(
        &self,
        locked_msg: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(PathBuf) -> NotebookMutation + Send + 'static,
    ) {
        if self.is_any_break_ui_active(cx) {
            return self.notebook_error("Exit preview mode before modifying notebooks.", cx);
        }
        if self.session.read(cx).locked {
            return self.notebook_error(locked_msg, cx);
        }
        let window_id = self.window_id.clone();
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.notebook_mutate_gen,
            |s| {
                s.notebook_error_notice = None;
                s.notebook_launch_notice = None;
            },
            work,
            move |s, result, cx| {
                if BreakUiHarness::mode_for(&window_id, cx) == BreakUiMode::Normal {
                    apply_notebook_mutation(s, result, cx);
                }
            },
            cx,
        );
    }

    fn run_doc_mutation(
        &self,
        doc_id: String,
        expected_rev: u64,
        msgs: (&'static str, &'static str),
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut NotebookService, &str) -> Result<String, String> + Send + 'static,
    ) {
        self.run_notebook_mutation(msgs.0, cx, move |dir| {
            let mut svc = open_checked_notebook(&dir, &doc_id, expected_rev, msgs.1)?;
            let notice = work(&mut svc, &doc_id)?;
            Ok((svc.snapshot(), Some(doc_id), notice))
        });
    }

    fn create_notebook_from_selected_template(&self, cx: &mut Context<Self>) {
        let slug = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .notebook_selected_id
            .clone();
        let kind = NotebookTemplateKind::parse(&slug).unwrap_or(NotebookTemplateKind::BioEmu2Mlx);
        self.run_notebook_mutation(
            "Unlock Cloak before creating a local notebook.",
            cx,
            move |dir| {
                let mut svc = NotebookService::open_live(&dir).map_err(|e| e.to_string())?;
                let doc = svc
                    .create_from_template(kind, None)
                    .map_err(|e| format!("Could not create notebook from template: {e}"))?;
                let msg = format!(
                    "Created saved marimo notebook '{}' ({} · rev {}).",
                    doc.title, doc.document_id, doc.local_document_revision
                );
                Ok((svc.snapshot(), Some(doc.document_id), msg))
            },
        );
    }

    fn import_notebook_path(&self, path: PathBuf, cx: &mut Context<Self>) {
        if path.as_os_str().is_empty() {
            return self.notebook_error("Enter a local .ipynb or .py file path to import.", cx);
        }
        self.run_notebook_mutation(
            "Unlock Cloak before importing a local notebook.",
            cx,
            move |dir| {
                let (snap, doc) = import_local_notebook_file(&dir, &path)?;
                let warn = if doc.conversion_warnings.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", doc.conversion_warnings.join("; "))
                };
                let msg = format!(
                    "Imported '{}' ({} · SourceOnly read-only preview){warn}.",
                    doc.title, doc.document_id
                );
                Ok((snap, Some(doc.document_id), msg))
            },
        );
    }

    fn import_notebook_from_input(&self, cx: &mut Context<Self>) {
        let raw = read_input_trimmed(
            &local_ui_entity(&self.window_id, cx)
                .read(cx)
                .notebook_import_path_input,
            cx,
        );
        self.import_notebook_path(PathBuf::from(raw), cx);
    }

    fn notebook_session_current(&self, generation: u64, cx: &App) -> bool {
        let live = self.session.read(cx);
        !live.locked && live.service_generation == generation
    }

    fn browse_notebook_file(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (locked, expected_svc_gen) = {
            let sess = self.session.read(cx);
            (sess.locked, sess.service_generation)
        };
        if locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let inp = ui_ent.read(cx).notebook_import_path_input.clone();
        let (win_h, weak_ui) = (window.window_handle(), ui_ent.downgrade());
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a local .py or .ipynb notebook".into()),
        });
        spawn_await_apply(cx, rx, move |this, res, cx| {
            let Ok(Ok(Some(mut paths))) = res else { return };
            let Some(path) = paths.pop() else { return };
            if !this.notebook_session_current(expected_svc_gen, cx)
                || this.is_any_break_ui_active(cx)
                || weak_ui.upgrade().is_none()
            {
                return;
            }
            let display = path.to_string_lossy().into_owned();
            let _ = win_h.update(cx, |_, w, cx| {
                if let Some(slot) = inp.as_ref() {
                    slot.update(cx, |st, cx| st.set_value(display.clone(), w, cx));
                }
            });
            this.import_notebook_path(path, cx);
        });
    }

    fn update_selected_notebook_runtime(
        &self,
        doc_id: String,
        expected_rev: u64,
        rk: NotebookRuntimeKind,
        trust: NotebookTrustLevel,
        cx: &mut Context<Self>,
    ) {
        let s = self.session.read(cx);
        let (profile, offline) = (s.security_profile, s.offline_session_enforced);
        if (rk != NotebookRuntimeKind::LocalPython
            || !trust_allows_runtime(trust, NotebookRuntimeKind::LocalPython))
            && self
                .notebook_rt(cx)
                .read(cx)
                .active_session()
                .is_some_and(|m| m.doc_id == doc_id)
        {
            self.stop_managed_marimo_session(
                "Stopped managed marimo session because runtime/trust changed.",
                cx,
            );
        }
        self.run_doc_mutation(
            doc_id,
            expected_rev,
            (
                "Unlock Cloak before changing notebook runtime settings.",
                "while updating",
            ),
            cx,
            move |svc, id| {
                let doc = svc
                    .set_trust_and_runtime(
                        id,
                        trust,
                        rk,
                        NotebookNetworkPolicy::Off,
                        profile,
                        offline,
                    )
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "Updated '{}' runtime to {} ({}).",
                    doc.title,
                    runtime_kind_label(doc.runtime_kind),
                    notebook_trust_label(doc.trust_state)
                ))
            },
        );
    }

    fn resolve_notebook_proposal(
        &self,
        doc_id: String,
        expected_rev: u64,
        prop_id: Option<String>,
        commit: bool,
        cx: &mut Context<Self>,
    ) {
        self.run_doc_mutation(
            doc_id,
            expected_rev,
            (
                "Unlock Cloak before reviewing proposed cell edits.",
                "before review completed",
            ),
            cx,
            move |svc, id| {
                let doc = match (prop_id.as_deref(), commit) {
                    (Some(pid), true) => svc.commit_cell_edits(id, pid, false),
                    (Some(pid), false) => svc.dismiss_cell_edit(id, pid),
                    (None, true) => svc.commit_all_cell_edits(id),
                    (None, false) => svc.dismiss_all_cell_edits(id),
                }
                .map_err(|e| e.to_string())?;
                Ok(format!(
                    "{} {} on '{}' (rev {}).",
                    Format::pick(commit, "Committed", "Dismissed"),
                    Format::pick(
                        prop_id.is_some(),
                        "proposed cell edit",
                        "all pending cell edits"
                    ),
                    doc.title,
                    doc.local_document_revision
                ))
            },
        );
    }

    fn export_notebook(
        &self,
        doc_id: String,
        expected_rev: u64,
        format: MarimoExportFormat,
        cx: &mut Context<Self>,
    ) {
        self.run_doc_mutation(
            doc_id,
            expected_rev,
            ("Unlock Cloak before exporting a notebook.", "before export"),
            cx,
            move |svc, id| {
                let doc = svc.get(id).map_err(|e| e.to_string())?;
                reject_windows_reparse_points(
                    &doc.source_path,
                    "Cannot export a linked notebook.",
                )?;
                check_notebook_source(&doc.source_path)?;
                let outcome = svc.export(id, format).map_err(|e| e.to_string())?;
                Ok(format!(
                    "Exported notebook to {}",
                    outcome.output_path.display()
                ))
            },
        );
    }

    fn open_inline_cell_editor(
        &self,
        doc_id: String,
        cell_id: String,
        initial_code: String,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rt_ent = self.notebook_rt(cx);
        let switched = rt_ent.update(cx, |st, rt_cx| {
            let key = (doc_id, cell_id);
            if st.edit_key.as_ref() == Some(&key) {
                return false;
            }
            st.stash_active_editor_draft(rt_cx);
            if let Some(mut d) = st
                .edit_drafts
                .remove(&key)
                .filter(|d| d.text != initial_code)
            {
                st.edit_pending_sync = Some(std::mem::take(&mut d.text));
                st.edit_saved_code = Some(std::mem::take(&mut d.saved_code));
                st.edit_base_revision = Some(d.base_revision);
            } else {
                st.edit_pending_sync = Some(initial_code.clone());
                st.edit_saved_code = Some(initial_code);
                st.edit_base_revision = Some(revision);
            }
            st.edit_key = Some(key);
            st.edit_status = None;
            rt_cx.notify();
            true
        });
        if switched {
            sync_cell_textarea(&rt_ent, window, cx);
        }
    }

    fn save_inline_cell_edit(
        &self,
        doc_id: String,
        expected_rev: u64,
        commit_now: bool,
        cx: &mut Context<Self>,
    ) {
        let sess = self.session.read(cx);
        if sess.locked {
            return self.notebook_error("Unlock Cloak before saving notebook cell edits.", cx);
        }
        let expected_svc_gen = sess.service_generation;
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let (ui_ent, rt_ent) = (local_ui_entity(&self.window_id, cx), self.notebook_rt(cx));
        let (cell_id, code, running_here) = {
            let st = rt_ent.read(cx);
            let Some(cid) = st.editing_cell(&doc_id) else {
                return;
            };
            (
                cid.to_owned(),
                st.editor_text(cx).unwrap_or_default(),
                st.running_port_for(&doc_id).is_some(),
            )
        };
        let (rt_done, saved_key, saved_code) =
            (rt_ent.downgrade(), (doc_id, cell_id.clone()), code.clone());
        let save_gen = rt_ent.update(cx, |st, rt_cx| {
            st.edit_save_gen = st.edit_save_gen.saturating_add(1);
            st.edit_status = Some(format!(
                "{} cell '{cell_id}'{}…",
                Format::pick(commit_now, "Saving", "Staging"),
                Format::pick(commit_now, "", " in diff")
            ));
            rt_cx.notify();
            st.edit_save_gen
        });
        let expected_mut_gen = ui_ent.update(cx, |s, _| {
            s.notebook_error_notice = None;
            s.notebook_mutate_gen = s.notebook_mutate_gen.saturating_add(1);
            s.notebook_mutate_gen
        });
        let (data_dir, bg_key) = (self.service.data_dir(), saved_key.clone());
        spawn_bg_apply(
            cx,
            move || {
                persist_inline_cell_edit(
                    &data_dir,
                    &bg_key,
                    &code,
                    expected_rev,
                    commit_now,
                    running_here,
                )
            },
            move |this, res, cx| {
                let same_session = this.notebook_session_current(expected_svc_gen, cx);
                let _ = rt_done.update(cx, |st, rt_cx| {
                    if res.is_ok()
                        && same_session
                        && st.last_service_gen.is_none_or(|g| g == expected_svc_gen)
                    {
                        if st
                            .edit_drafts
                            .get(&saved_key)
                            .is_some_and(|d| d.text == saved_code)
                        {
                            st.edit_drafts.remove(&saved_key);
                        }
                        if st.edit_key.as_ref() == Some(&saved_key)
                            && commit_now
                            && st.edit_save_gen == save_gen
                        {
                            st.edit_saved_code = Some(saved_code);
                            st.edit_base_revision = res.as_ref().ok().and_then(|(snap, _, _)| {
                                snap.notebooks
                                    .iter()
                                    .find(|d| d.document_id == saved_key.0)
                                    .map(|d| d.local_document_revision)
                            });
                        }
                    }
                    if st.edit_save_gen == save_gen {
                        st.edit_status = None;
                        rt_cx.notify();
                    }
                });
                if !same_session {
                    return;
                }
                let in_break = this.is_any_break_ui_active(cx);
                ui_ent.update(cx, |s, ui_cx| {
                    if s.notebook_mutate_gen == expected_mut_gen && !in_break {
                        apply_notebook_mutation(s, res, ui_cx);
                        ui_cx.notify();
                    }
                });
                cx.notify();
            },
        );
    }

    fn start_managed_marimo_session(&self, cx: &mut Context<Self>) {
        let rt_ent = self.notebook_rt(cx);
        if rt_ent.read(cx).install_busy() {
            return;
        }
        let sess = self.session.read(cx).clone();
        if self.service.is_fixture_mode() {
            return self.notebook_error(
                "Managed marimo sessions are disabled in offline fixture mode (zero live \
                 subprocesses or loopback probes).",
                cx,
            );
        }
        if sess.locked {
            return self
                .notebook_error("Unlock Cloak before starting a managed marimo session.", cx);
        }
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let Some(doc) = ui_ent.read(cx).selected_notebook_doc().cloned() else {
            return self.notebook_error(
                "Select a saved local notebook first (templates are unsaved previews).",
                cx,
            );
        };
        self.update_local_ui(cx, |s| s.notebook_error_notice = None);
        let slots = Arc::new(MarimoSpawnSlots::default());
        let (captured_gen, session_gen_atomic, meta, prev_digest) =
            rt_ent.update(cx, |st, rt_cx| {
                let (_, _, d) = st.stop_all(false, None);
                let meta = SessionMeta::for_doc(&doc, 0, st.session_read_only);
                st.bump_session_gen();
                st.session_logs.clear();
                st.session_notice = None;
                st.token_copied_at = None;
                st.session_phase = MarimoSessionPhase::Starting {
                    meta: meta.clone(),
                    stage: "Checking marimo runtime and launch policy…".into(),
                };
                st.session_handle = Some(ManagedMarimoHandle(Arc::clone(&slots)));
                rt_cx.notify();
                (st.session_gen, Arc::clone(&st.session_gen_atomic), meta, d)
            });
        scrub_clipboard_if_matching(prev_digest, &self.service, cx);
        let runner = SessionRunner {
            weak_ws: cx.weak_entity(),
            weak_rt: rt_ent.downgrade(),
            weak_ui: ui_ent.downgrade(),
            slots,
            svc: self.service.clone(),
            data_dir: self.service.data_dir(),
            doc_id: doc.document_id.clone(),
            captured_gen,
            session_gen_atomic,
            profile: sess.security_profile,
            offline: sess.offline_session_enforced,
            expected_svc_gen: sess.service_generation,
            expected_policy_epoch: sess.policy_epoch,
        };
        let task = cx.spawn(async move |_, cx| {
            run_managed_marimo_lifecycle(runner, doc, meta, cx).await;
        });
        rt_ent.update(cx, |st, _| st.session_task = Some(task));
    }

    fn record_notebook_interrupt_bg(
        &self,
        (doc_id, generation): NotebookSessionKey,
        cx: &mut Context<Self>,
    ) {
        if self.service.is_fixture_mode() || self.session.read(cx).locked {
            return;
        }
        let data_dir = self.service.data_dir();
        cx.background_spawn(
            async move { interrupt_notebook_session(&data_dir, &doc_id, generation) },
        )
        .detach();
    }

    fn stop_managed_marimo_session(&self, notice: &str, cx: &mut Context<Self>) {
        let ((stopped, stopped_doc, digest), _) = self.update_notebook_rt(cx, |st, rt_cx| {
            let res = st.take_session_for_shutdown(Some(notice.into()), true);
            if res.0.0 {
                rt_cx.notify();
            }
            res
        });
        self.finish_rt_shutdown(stopped.then_some(stopped_doc).flatten(), digest, cx);
        cx.notify();
    }

    fn open_managed_marimo_session(&self, cx: &mut Context<Self>) {
        if !self.notebook_live_ready(cx) {
            return;
        }
        let rt_ent = self.notebook_rt(cx);
        let (port, expected_gen) = {
            let st = rt_ent.read(cx);
            let MarimoSessionPhase::Running { meta, .. } = &st.session_phase else {
                return;
            };
            (meta.port, st.session_gen)
        };
        let (expected_svc_gen, weak_rt) =
            (self.session.read(cx).service_generation, rt_ent.downgrade());
        spawn_bg_guarded(
            cx,
            move || probe_loopback_marimo_ready(port),
            move |this, cx| this.notebook_session_current(expected_svc_gen, cx),
            move |_, healthy, cx| {
                let url = format!("http://127.0.0.1:{port}/");
                let should_open = weak_rt
                    .update(cx, |st, rt_cx| {
                        if st.session_gen != expected_gen {
                            return false;
                        }
                        st.session_notice = Some(if healthy {
                            format!(
                                "Opened {url} in your default browser. Click Copy Token if prompted \
                                 for the session password (never persisted or added to URL history)."
                            )
                        } else {
                            format!(
                                "Did not open {url}: loopback server did not respond to health check."
                            )
                        });
                        rt_cx.notify();
                        healthy
                    })
                    .unwrap_or(false);
                if should_open && url.starts_with("http://127.0.0.1:") {
                    cx.open_url(&url);
                }
            },
        );
    }

    fn copy_managed_session_token(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let rt_ent = self.notebook_rt(cx);
        let (tok, seq) = rt_ent.update(cx, |st, rt_cx| {
            let Some(val) = st.session_token.as_ref().map(|t| t.as_str().to_owned()) else {
                return (None, 0);
            };
            let salt = random_clipboard_salt();
            let digest = salted_clipboard_digest(&salt, &val);
            if let Some(ref mut old) = st.token_clipboard_digest {
                wipe_clipboard_digest(old);
            }
            st.token_clipboard_seq = st.token_clipboard_seq.saturating_add(1);
            st.token_clipboard_digest = Some((salt, digest));
            st.token_copied_at = Some(now_utc_hms());
            rt_cx.notify();
            (Some(val), st.token_clipboard_seq)
        });
        let Some(secret) = tok else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(secret));
        let _ = self
            .service
            .set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
        let (weak_rt, svc_clip) = (rt_ent.downgrade(), self.service.clone());
        let clear_task = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(TOKEN_CLIPBOARD_TTL).await;
            cx.update(|cx| {
                let digest = weak_rt
                    .update(cx, |st, _| st.take_clipboard_digest(Some(seq)))
                    .ok()
                    .flatten();
                scrub_clipboard_if_matching(digest, &svc_clip, cx);
            });
        });
        rt_ent.update(cx, |st, _| {
            if st.token_clipboard_seq == seq {
                st.token_clipboard_task = Some(clear_task);
            }
        });
    }

    fn open_notebook_in_external_browser_checked(&self, cx: &mut Context<Self>) {
        if self.service.is_fixture_mode() {
            return self.notebook_error(
                "External browser launch and loopback probing are disabled in offline fixture mode.",
                cx,
            );
        }
        if self.session.read(cx).locked {
            return self
                .notebook_error("Unlock Cloak before opening a local notebook session.", cx);
        }
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let launch_error = |msg, cx: &mut Context<Self>| {
            self.update_local_ui(cx, |s| {
                s.notebook_launch_notice = None;
                s.notebook_error_notice = Some(msg);
            })
        };
        let Some(doc) = ui_ent.read(cx).selected_notebook_doc().cloned() else {
            return launch_error(
                "Templates are unsaved read-only previews. Create or select a saved local \
                 notebook first."
                    .into(),
                cx,
            );
        };
        let rt_ent = self.notebook_rt(cx);
        let rt = rt_ent.read(cx);
        if rt.running_port_for(&doc.document_id).is_some() {
            return self.open_managed_marimo_session(cx);
        }
        let cfg_port = configured_marimo_loopback_port();
        if rt.active_session().map(|m| m.port) == Some(cfg_port) {
            return launch_error(
                format!(
                    "Port 127.0.0.1:{cfg_port} is currently serving a different managed notebook \
                     session. Stop that session first or click Open Session on it."
                ),
                cx,
            );
        }
        let s = self.session.read(cx);
        let (profile, offline) = (s.security_profile, s.offline_session_enforced);
        let exp_gen = ui_ent.update(cx, |s, _| {
            s.notebook_launch_gen = s.notebook_launch_gen.saturating_add(1);
            s.notebook_error_notice = None;
            s.notebook_launch_gen
        });
        self.spawn_local_bg_guarded(
            (|s| &mut s.notebook_launch_gen, exp_gen),
            |s| !s.locked,
            move |dir| check_notebook_external_launch_readiness(&dir, &doc, profile, offline),
            |s, check, _| match check {
                Ok(url) => {
                    s.notebook_error_notice = None;
                    s.notebook_launch_notice = Some(format!(
                        "The loopback server at {url} responded to the HTTP readiness check. \
                         Cloak opened it in your external browser. Verify the session and token prompt there."
                    ));
                    Some(url)
                }
                Err(reason) => {
                    s.notebook_launch_notice = None;
                    s.notebook_error_notice = Some(reason);
                    None
                }
            },
            |_, open_url, cx| {
                if let Some(url) = open_url
                    && url.starts_with("http://127.0.0.1:")
                {
                    cx.open_url(&url);
                }
            },
            cx,
        );
    }

    fn render_managed_session_card(
        &self,
        rt: &NotebookRuntimeState,
        sel_doc: Option<&NotebookDocument>,
        locked: bool,
        mode: BreakUiMode,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (fixture, is_normal, install_busy) = (
            self.service.is_fixture_mode(),
            mode == BreakUiMode::Normal,
            rt.install_busy(),
        );
        let live = !locked && !fixture && is_normal;
        let needs_install = live && rt.probe_loaded && rt.probe.marimo_bin.is_none();
        let blocked = marimo_install_blocker(self.session.read(cx), &rt.probe);
        let runtime_summary = match (
            fixture,
            is_normal,
            locked,
            rt.probe_busy,
            &rt.probe.marimo_bin,
        ) {
            (true, ..) => {
                "Offline fixture mode — live binary & loopback port probing disabled.".into()
            }
            (_, false, ..) => {
                "BreakUI preview mode — live binary & loopback port probing disabled.".into()
            }
            (_, _, true, ..) => "Locked — unlock Cloak to check local marimo runtime.".into(),
            (_, _, _, true, _) => "Checking Cloak packs, venv, and PATH off the UI thread…".into(),
            (_, _, _, false, Some(bin)) => {
                let ext = if rt.probe.external_port_ready {
                    format!(
                        " · HTTP response from 127.0.0.1:{}",
                        rt.probe.configured_port
                    )
                } else {
                    String::new()
                };
                format!(
                    "marimo found: {}{ext} (checked {})",
                    Format::middle_truncate(&bin.display().to_string(), 58),
                    rt.probe.checked_at_utc
                )
            }
            (_, _, _, false, None) if rt.probe_loaded => blocked.clone().unwrap_or_else(|| {
                let tool = Format::pick(rt.probe.uv_bin.is_some(), "uv", "Python");
                format!("Cloak will use {tool} to install marimo in an isolated environment.")
            }),
            _ => "Runtime check queued…".into(),
        };
        let (pill_lbl, pill_tone, detail_line) = match &rt.session_phase {
            MarimoSessionPhase::Idle => (
                "Stopped",
                NoticeTone::Neutral,
                "No managed loopback session running. Select a saved Local Python notebook and \
                 click Start Session."
                    .to_owned(),
            ),
            MarimoSessionPhase::Starting { meta, stage } => (
                "Starting…",
                NoticeTone::InfoBlue,
                format!(
                    "'{}' ({}) · {stage}",
                    meta.doc_title,
                    Format::pick(meta.read_only, "Run", "Edit")
                ),
            ),
            MarimoSessionPhase::Running {
                meta,
                pid,
                started_at,
                binary_label,
            } => (
                "Running",
                NoticeTone::LiveGreen,
                format!(
                    "'{}' · {} · http://127.0.0.1:{}/ · PID {pid} · started {started_at} · {binary_label}",
                    meta.doc_title,
                    Format::pick(meta.read_only, "Run (read-only)", "Edit"),
                    meta.port,
                ),
            ),
            MarimoSessionPhase::Failed { reason } => {
                ("Not Running", NoticeTone::ErrorRed, reason.clone())
            }
        };

        let is_running = matches!(rt.session_phase, MarimoSessionPhase::Running { .. });
        let mode_locked = rt.active_session().is_some();
        let can_start = live
            && !install_busy
            && !mode_locked
            && rt.probe.marimo_bin.is_some()
            && sel_doc.is_some();
        let act = |id, lbl: &str, kind, dis, f: fn(&Self, &mut Context<Self>)| {
            Self::nb_btn(id, lbl.to_owned(), (kind, dis), f, cx)
        };
        let mode_toggle = h_flex().gap_1().children(
            [
                ("nb-session-mode-edit", "Edit", false),
                ("nb-session-mode-run", "Run (Read-Only)", true),
            ]
            .map(|(id, lbl, ro)| {
                let kind = if rt.session_read_only == ro {
                    Btn::Primary
                } else {
                    Btn::Ghost
                };
                Self::nb_btn(
                    id,
                    lbl,
                    (kind, mode_locked),
                    move |w, cx| {
                        w.update_notebook_rt(cx, |s, cx| {
                            s.session_read_only = ro;
                            cx.notify();
                        });
                    },
                    cx,
                )
            }),
        );
        let heading = UiSurface::row_wrap()
            .gap_2()
            .child(UiSurface::heading_xs(
                "Managed Loopback marimo Session (127.0.0.1)",
            ))
            .child(StatusPill::label(pill_lbl, pill_tone, cx));
        let start = act(
            "nb-session-start-btn",
            "Start Session",
            Btn::Primary,
            !can_start,
            Self::start_managed_marimo_session,
        );
        let copy_lbl = match &rt.token_copied_at {
            Some(ts) => format!("Copy Token (copied {ts})"),
            None => "Copy Token".to_owned(),
        };
        let mut bar = ActionBar::new("nb-session-bar")
            .leading(heading)
            .secondary(mode_toggle)
            .secondary(Self::nb_btn(
                "nb-runtime-recheck-btn",
                "Recheck Runtime",
                (Btn::Ghost, !live || rt.probe_busy || install_busy),
                |w, cx| w.refresh_notebook_runtime_probe(true, cx),
                cx,
            ));
        bar = if is_running {
            bar.secondary(start)
                .secondary(act(
                    "nb-session-copy-token-btn",
                    &copy_lbl,
                    Btn::Ghost,
                    locked || rt.session_token.is_none(),
                    Self::copy_managed_session_token,
                ))
                .primary(act(
                    "nb-session-open-btn",
                    "Open Session",
                    Btn::Primary,
                    locked,
                    Self::open_managed_marimo_session,
                ))
        } else {
            bar.primary(start)
        };
        if mode_locked {
            bar = bar.danger(Self::nb_btn(
                "nb-session-stop-btn",
                "Stop Session",
                (Btn::Danger, false),
                |w, cx| w.stop_managed_marimo_session("Stopped managed marimo session.", cx),
                cx,
            ));
        }

        let mut card = UiSurface::card("notebooks-managed-session-card", cx)
            .child(bar.render(cx))
            .child(UiSurface::quiet(detail_line, cx))
            .child(UiSurface::selectable_mono(
                "nb-runtime-probe-summary",
                runtime_summary,
                cx,
            ))
            .when_some(rt.session_notice.clone(), |c, note| {
                c.child(
                    PostureBanner::new(NoticeTone::InfoBlue, "Session Status")
                        .body(note)
                        .render(cx),
                )
            });

        if needs_install {
            let generation = rt.install_gen;
            let copy = |text: String, notice: &'static str| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !this.notebook_live_ready(cx) {
                        return;
                    }
                    this.update_notebook_rt(cx, |st, cx| {
                        if st.install_gen == generation && st.probe.marimo_bin.is_none() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            st.install_notice = Some(notice.into());
                            cx.notify();
                        }
                    });
                })
            };
            let cmd =
                marimo_install_command(rt.probe.uv_bin.is_some(), rt.probe.python_bin.is_some());
            let controls = UiSurface::row_wrap()
                .child(act(
                    "nb-install-marimo",
                    &format!("Install marimo {PINNED_MARIMO_VERSION}"),
                    Btn::Primary,
                    install_busy || blocked.is_some() || rt.probe_busy || mode_locked,
                    Self::start_marimo_install,
                ))
                .child(Btn::act(
                    "nb-copy-install-command",
                    "Copy Install Command",
                    Btn::Ghost,
                    copy(cmd, "Copied the marimo install command."),
                ))
                .when(install_busy, |row| {
                    row.child(Self::nb_btn(
                        "nb-cancel-install",
                        "Cancel Install",
                        (Btn::Danger, false),
                        move |w, cx| {
                            w.update_notebook_rt(cx, |st, cx| {
                                if st.install_gen == generation && st.install_busy() {
                                    st.cancel_install();
                                    st.install_notice = Some("Installation cancelled.".into());
                                    cx.notify();
                                }
                            });
                        },
                        cx,
                    ))
                });
            let url = format!("https://pypi.org/project/marimo/{PINNED_MARIMO_VERSION}/");
            let s = self.session.read(cx);
            let source = Link::new("nb-marimo-source").text_xs().child(url.clone());
            let source = if s.offline_session_enforced
                || s.security_profile != SecurityProfile::PrivateCloud
            {
                source.on_click(copy(url, "Copied the marimo package URL."))
            } else {
                source.href(url)
            };
            card = card.child(controls).child(source);
            let phase_banner = match &rt.install_phase {
                MarimoInstallPhase::Installing { stage } => {
                    Some((NoticeTone::InfoBlue, "Installing marimo", stage.clone()))
                }
                MarimoInstallPhase::Failed { reason } => {
                    Some((NoticeTone::ErrorRed, "Installation stopped", reason.clone()))
                }
                MarimoInstallPhase::Idle => None,
            };
            if let Some((tone, title, body)) = phase_banner {
                card = card.child(PostureBanner::new(tone, title).body(body).render(cx));
            }
        }
        if live && let Some(note) = &rt.install_notice {
            let dismiss = Self::nb_btn(
                "nb-dismiss-install-notice",
                "Dismiss",
                (Btn::Ghost, false),
                |w, cx| {
                    w.update_notebook_rt(cx, |st, cx| {
                        st.install_notice = None;
                        cx.notify();
                    });
                },
                cx,
            );
            card = card.child(bordered_alert_card(
                None,
                NoticeTone::InfoBlue,
                "marimo Setup",
                "nb-install-notice-text",
                note.clone(),
                Some(dismiss.into_any_element()),
                cx,
            ));
        }
        if !rt.session_logs.is_empty() && !locked {
            let tail = rt
                .session_logs
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            card = card.child(
                UiSurface::rounded("nb-session-log-tail-box", cx)
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(ThemeTokens::RADIUS_ROW))
                    .bg(cx.theme().background)
                    .child(UiSurface::quiet(
                        "Live stdout / stderr (session token redacted)",
                        cx,
                    ))
                    .child(UiSurface::selectable_mono("nb-session-log-tail", tail, cx)),
            );
        }
        card
    }

    fn render_inline_cell_editor(
        &self,
        rt: &NotebookRuntimeState,
        doc: &NotebookDocument,
        locked: bool,
        is_normal: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let edit_disabled = locked || !is_normal;
        let (active_cid, rev) = (
            rt.editing_cell(&doc.document_id),
            doc.local_document_revision,
        );
        let open_cell = |cid: String, code: String| {
            let did = doc.document_id.clone();
            cx.listener(move |w, _, win, cx| {
                w.open_inline_cell_editor(did.clone(), cid.clone(), code.clone(), rev, win, cx);
            })
        };
        let chips = UiSurface::row_wrap()
            .children(doc.cells.iter().enumerate().map(|(ix, cell)| {
                Btn::choice(
                    format!("nb-edit-cell-chip-{ix}"),
                    format!(
                        "{} · {}",
                        cell.cell_id,
                        Format::end_truncate(&cell.name, 20)
                    ),
                    active_cid == Some(cell.cell_id.as_str()),
                    open_cell(cell.cell_id.clone(), cell.code.clone()),
                )
            }))
            .child(Btn::of(
                "nb-edit-cell-new-btn",
                "+ New Cell",
                Btn::Ghost,
                edit_disabled,
                open_cell(next_new_cell_id(doc), "# New Python cell\n".into()),
            ));

        let mut card = UiSurface::titled_card(
            "nb-inline-cell-editor-card",
            format!(
                "Inline Cell Editor · {} ({})",
                doc.title,
                Format::plural(doc.cells.len(), "cell", "cells")
            ),
            Some(
                "Select a cell to edit inline, stage a diff for review, or save directly to disk."
                    .into(),
            ),
            None,
            cx,
        )
        .child(chips);

        if let (Some(cid), Some(ta)) = (active_cid, rt.edit_cell_textarea.as_ref()) {
            let rev = rt.edit_base_revision.unwrap_or(rev);
            let save_btn = |id, lbl, commit| {
                let did = doc.document_id.clone();
                let kind = if commit { Btn::Primary } else { Btn::Ghost };
                Self::nb_btn(
                    id,
                    lbl,
                    (kind, edit_disabled),
                    move |w, cx| w.save_inline_cell_edit(did.clone(), rev, commit, cx),
                    cx,
                )
            };
            let bar = ActionBar::new("nb-edit-cell-bar")
                .leading(UiSurface::quiet(format!("Editing {cid} (rev {rev})"), cx))
                .secondary(save_btn(
                    "nb-edit-cell-stage-btn",
                    "Stage Edit in Diff",
                    false,
                ))
                .secondary(Self::nb_btn(
                    "nb-edit-cell-close-btn",
                    "Close Editor",
                    (Btn::Ghost, false),
                    |w, cx| {
                        w.update_notebook_rt(cx, |s, cx| {
                            s.stash_active_editor_draft(cx);
                            s.clear_editor();
                            cx.notify();
                        });
                    },
                    cx,
                ))
                .primary(save_btn("nb-edit-cell-save-btn", "Save Cell to Disk", true))
                .render(cx);
            card = card
                .child(bar)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(Textarea::new(ta).h(px(160.)).disabled(locked)),
                )
                .when_some(rt.edit_status.clone(), |c, s| {
                    c.child(UiSurface::quiet(s, cx))
                });
        }
        card
    }

    fn render_selected_notebook_panel(
        &self,
        doc: &NotebookDocument,
        locked: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        use MarimoExportFormat as Fmt;
        use NotebookRuntimeKind as Rk;
        use NotebookTrustLevel as Tr;

        let (rev, disabled) = (
            doc.local_document_revision,
            locked || self.is_any_break_ui_active(cx),
        );
        let active_rk =
            trust_allows_runtime(doc.trust_state, doc.runtime_kind).then_some(doc.runtime_kind);
        let (weak_ws, id_rt) = (cx.weak_entity(), doc.document_id.clone());
        let rt_btns = SectionTabs::choices(
            "nb-runtime-opt",
            &[
                (Some(Rk::LocalPython), "Local Python"),
                (Some(Rk::SealedVm), "Sealed VM"),
                (Some(Rk::Wasm), "WASM"),
            ],
            active_rk,
            move |opt, _, cx| {
                if let Some(rk) = opt {
                    let trust = match rk {
                        Rk::LocalPython => Tr::LocalTrusted,
                        Rk::SealedVm => Tr::Sealed,
                        Rk::Wasm => Tr::Wasm,
                    };
                    let _ = weak_ws.update(cx, |w, cx| {
                        w.update_selected_notebook_runtime(id_rt.clone(), rev, rk, trust, cx);
                    });
                }
            },
        );
        let mut rows = vec![
            Row::selectable(
                "nb-selected-source-meta",
                "Saved Source Path & SHA-256",
                format!(
                    "{}\nsha256:{}",
                    doc.source_path.display(),
                    doc.source_sha256
                ),
                true,
                UiSurface::quiet(format!("rev {rev}"), cx),
                cx,
            ),
            Row::sub(
                "Runtime & Trust Boundary",
                format!(
                    "{} / {} · Network policy — {}",
                    notebook_trust_label(doc.trust_state),
                    runtime_kind_label(doc.runtime_kind),
                    notebook_network_label(&doc.network_policy)
                ),
                rt_btns,
                cx,
            ),
        ];
        let pending_count = doc.proposed_edits.iter().filter(|p| !p.committed).count();
        if let Some(prop) = doc.proposed_edits.iter().find(|p| !p.committed) {
            let rev_btn = |id, lbl: String, prop_id: Option<&str>, commit| {
                let (did, pid) = (doc.document_id.clone(), prop_id.map(str::to_owned));
                let kind = if commit && pid.is_some() {
                    Btn::Primary
                } else {
                    Btn::Ghost
                };
                Self::nb_btn(
                    id,
                    lbl,
                    (kind, disabled),
                    move |w, cx| {
                        w.resolve_notebook_proposal(did.clone(), rev, pid.clone(), commit, cx)
                    },
                    cx,
                )
            };
            let first = Some(prop.proposal_id.as_str());
            let acts = UiSurface::row_wrap()
                .child(rev_btn(
                    "nb-commit-proposal-btn",
                    "Commit Edit".into(),
                    first,
                    true,
                ))
                .child(rev_btn(
                    "nb-dismiss-proposal-btn",
                    "Dismiss".into(),
                    first,
                    false,
                ))
                .when(pending_count > 1, |r| {
                    r.child(rev_btn(
                        "nb-commit-all",
                        format!("Commit All ({pending_count})"),
                        None,
                        true,
                    ))
                    .child(rev_btn(
                        "nb-dismiss-all",
                        "Dismiss All".into(),
                        None,
                        false,
                    ))
                });
            rows.push(Row::sub(
                format!(
                    "Pending Cell Edit · {} ({})",
                    prop.cell_id, prop.proposed_by
                ),
                prop.rationale.clone(),
                acts,
                cx,
            ));
        }
        let exports = UiSurface::row_wrap().children(
            [
                ("nb-export-py", "Script (.py)", Fmt::Script),
                ("nb-export-md", "Markdown (.md)", Fmt::Markdown),
                ("nb-export-wasm", "Offline WASM HTML", Fmt::WasmHtml),
            ]
            .map(|(id, lbl, fmt)| {
                let did = doc.document_id.clone();
                Self::nb_btn(
                    id,
                    lbl,
                    (Btn::Ghost, disabled),
                    move |w, cx| w.export_notebook(did.clone(), rev, fmt, cx),
                    cx,
                )
            }),
        );
        rows.push(Row::sub(
            "Export Notebook",
            "Exports the saved version. Offline HTML checks WASM compatibility and shows the source without running cells.",
            exports,
            cx,
        ));
        UiSurface::group_rows("notebooks-selected-meta-group", rows, cx)
    }

    pub(crate) fn render_local_notebooks_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_content_tools_observers(cx);
        self.ensure_notebook_runtime_observers(cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let mode = self.break_ui_mode(cx);
        let sess_snap = self.session.read(cx).clone();
        let (locked, is_normal) = (sess_snap.locked, mode == BreakUiMode::Normal);
        let editor_active = is_normal && !locked && self.active_sphere == CloakSphere::Local;
        self.sync_notebook_rt_posture(&sess_snap, mode, cx);
        if is_normal {
            self.sync_notebooks_readonly(false, cx);
            if !locked && !self.service.is_fixture_mode() {
                self.refresh_notebook_runtime_probe(false, cx);
            }
        }
        let diff_state = ui_ent.update(cx, |st, cx| st.ensure_notebook_diff(cx));
        let hdr_actions = ActionBar::new("notebook-header-actions")
            .secondary(Btn::view(
                "notebook-reload-btn",
                "Reload Library",
                Btn::Ghost,
                locked,
                |w, cx| w.sync_notebooks_readonly(true, cx),
                cx,
            ))
            .secondary(Btn::view(
                "notebook-create-template-btn",
                "Save Template to Library",
                Btn::Ghost,
                locked,
                |w, cx| w.create_notebook_from_selected_template(cx),
                cx,
            ))
            .primary(Btn::v_primary(
                "notebook-launch-external-btn",
                "Open in External Browser",
                locked,
                |w, cx| w.open_notebook_in_external_browser_checked(cx),
                cx,
            ))
            .render(cx);
        let import_actions = Btn::pair(
            Btn::of(
                "notebook-browse-btn",
                "Browse Notebook (.py / .ipynb)…",
                Btn::Ghost,
                locked || !is_normal,
                cx.listener(|w, _, win, cx| w.browse_notebook_file(win, cx)),
            ),
            Btn::view(
                "notebook-import-btn",
                "Import .ipynb / .py",
                Btn::Ghost,
                locked,
                |w, cx| w.import_notebook_from_input(cx),
                cx,
            ),
        );

        let rt_ent = self.notebook_rt(cx);
        let (runtime, state) = (rt_ent.read(cx), ui_ent.read(cx));
        let (saved_docs, sel_doc) = match &state.notebook_library_snapshot {
            Some(lib) if mode != BreakUiMode::Empty => {
                (lib.notebooks.as_slice(), state.selected_notebook_doc())
            }
            _ => (&[][..], None),
        };
        let sel_tpl = state.notebook_selected_id.as_str();
        let session_card = self.render_managed_session_card(runtime, sel_doc, locked, mode, cx);
        let cell_editor = sel_doc
            .filter(|_| editor_active)
            .map(|doc| self.render_inline_cell_editor(runtime, doc, locked, is_normal, cx));
        let diff_toggle = h_flex().flex_shrink_0().gap_1().children(
            [
                (DiffMode::Unified, "nb-diff-unified", "Unified"),
                (DiffMode::Split, "nb-diff-split", "Split"),
            ]
            .map(|(m, id, lbl)| {
                Self::diff_choice(
                    id,
                    lbl,
                    state.notebook_diff_mode == m,
                    move |s| s.notebook_diff_mode = m,
                    cx,
                )
            }),
        );
        let saved_title = format!(
            "Saved Local Notebooks ({})",
            Format::plural(saved_docs.len(), "notebook", "notebooks")
        );
        let saved_sub = "Read-only snapshot from NotebookService; zero fabricated notebooks when disk is empty.";
        let active_id = sel_doc.map(|d| d.document_id.as_str());
        let saved_rows: Vec<AnyElement> = saved_docs
            .iter()
            .map(|doc| {
                let is_sel = active_id == Some(doc.document_id.as_str());
                let (did, rev) = (doc.document_id.clone(), doc.local_document_revision);
                let pend = doc.proposed_edits.iter().filter(|p| !p.committed).count();
                let p_tag = if pend > 0 {
                    format!(" · {} pending", Format::plural(pend, "edit", "edits"))
                } else {
                    String::new()
                };
                let select = Self::diff_choice(
                    format!("nb-select-doc-{}", doc.document_id),
                    Format::pick(is_sel, "Selected", "Inspect"),
                    is_sel,
                    move |s| {
                        s.notebook_selected_doc_id = Some(did.clone());
                        s.notebook_selected_revision = rev;
                    },
                    cx,
                );
                Row::selectable(
                    format!("nb-doc-meta-{}", doc.document_id),
                    format!("{} (rev {rev}{p_tag})", doc.title),
                    format!(
                        "{} · {} · {} · {}",
                        doc.document_id,
                        notebook_trust_label(doc.trust_state),
                        runtime_kind_label(doc.runtime_kind),
                        Format::plural(doc.cells.len(), "cell", "cells")
                    ),
                    true,
                    select,
                    cx,
                )
            })
            .collect();
        let tpl_bar =
            UiSurface::bar()
                .gap_1p5()
                .children(notebook_template_catalog().into_iter().map(|tpl| {
                    let slug = tpl.id.to_ascii_lowercase();
                    Self::diff_choice(
                        format!("notebook-tpl-{slug}"),
                        tpl.title,
                        sel_doc.is_none() && sel_tpl == slug,
                        move |s| {
                            s.notebook_selected_doc_id = None;
                            s.notebook_selected_id = slug.clone();
                        },
                        cx,
                    )
                }));
        let diff_title = if state.notebook_diff_label.is_empty() {
            format!("Template Preview (unsaved) · {sel_tpl}.py")
        } else {
            state.notebook_diff_label.clone()
        };
        let diff_gutter = div()
            .id("notebook-inline-diff-gutter")
            .w_full()
            .min_w_0()
            .h(px(260.))
            .rounded(px(ThemeTokens::RADIUS_CARD))
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(
                Diff::new(&diff_state)
                    .line_number(true)
                    .change_indicator(DiffChangeIndicator::Bars)
                    .soft_wrap(true)
                    .w_full()
                    .h(px(260.)),
            );
        let alert =
            |tone, title, tid, msg| bordered_alert_card(None, tone, title, tid, msg, None, cx);
        let (win_hook_id, win_hook_svc) = (self.window_id.clone(), self.service.clone());
        let mut page = FormPageBuilder::new("local-notebooks-page")
            .gap(12.0)
            .when(editor_active, |b| {
                b.standalone(
                    WindowStore::mount_hook(move |w, cx| {
                        ensure_notebook_rt_window_bound(&win_hook_id, &win_hook_svc, w, cx);
                    }),
                    cx,
                )
            })
            .standalone(
                PageHeader::new(format!(
                    "Notebooks · marimo {PINNED_MARIMO_VERSION} (Python {PINNED_PYTHON_VERSION})"
                ))
                .subtitle(INLINE_EXEC_HONESTY_NOTE)
                .right(hdr_actions)
                .render(cx),
                cx,
            )
            .banner(
                NoticeTone::Neutral,
                "External Browser Execution Boundary",
                Some(MARIMO_SANDBOX_HONESTY_NOTICE.into()),
                cx,
            )
            .standalone(session_card, cx)
            .when_some(state.notebook_error_notice.clone(), |b, msg| {
                b.standalone(
                    alert(
                        NoticeTone::SecurityOrange,
                        "Notebook Runtime / Action Notice",
                        "notebook-error-notice-text",
                        msg,
                    ),
                    cx,
                )
            })
            .when_some(state.notebook_launch_notice.clone(), |b, msg| {
                b.standalone(
                    alert(
                        NoticeTone::InfoBlue,
                        "Notebook Library",
                        "notebook-library-notice-text",
                        msg,
                    ),
                    cx,
                )
            })
            .standalone(
                UiSurface::input_bar(
                    "notebook-import-path-input",
                    state.notebook_import_path_input.as_ref(),
                    import_actions,
                ),
                cx,
            );
        page = if saved_rows.is_empty() {
            page.standalone(UiSurface::section_header(saved_title, Some(saved_sub.into()), cx), cx)
                .standalone(
                    EmptyState::new(
                        "notebooks-saved-empty",
                        "No saved local notebooks on disk yet",
                        "Preview a template below and click Save Template to Library, or import an existing .ipynb / .py file.",
                    )
                    .render(cx),
                    cx,
                )
        } else {
            page.section_sub("notebooks-saved-group", saved_title, saved_sub, cx)
                .rows(saved_rows)
        };
        page.when_some(sel_doc, |b, doc| {
            b.standalone(self.render_selected_notebook_panel(doc, locked, cx), cx)
        })
        .when_some(cell_editor, |b, ed| b.standalone(ed, cx))
        .standalone(
            UiSurface::section_header(
                "Template Previews (Unsaved — Read-Only)",
                Some(
                    "Select a template to preview its real generated marimo source before saving to your library."
                        .into(),
                ),
                cx,
            ),
            cx,
        )
        .standalone(tpl_bar, cx)
        .standalone(
            PageHeader::new(diff_title)
                .compact()
                .subtitle("Authoritative marimo source & cell-edit diff powered by cloak_core::notebooks.")
                .right(diff_toggle)
                .render(cx),
            cx,
        )
        .standalone(diff_gutter, cx)
        .finish_scroll(cx)
    }
}
