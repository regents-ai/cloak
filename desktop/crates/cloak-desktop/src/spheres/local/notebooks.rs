//! `Local -> Notebooks (marimo)` renderer backed by `cloak_core::notebooks::NotebookService`,
//! inline GPUI Diff cell-edit review, inline cell editing, symlink-safe `.ipynb`/`.py` import,
//! off-UI-thread runtime/port probing, and managed loopback `127.0.0.1` `marimo` sessions.
//!
//! Per-window managed runtime state lives in a GPUI `Global` (`NotebookRuntimeGlobal`) so
//! `local/state.rs` and `local.rs` stay untouched while enforcing unconditional child teardown
//! on Stop, Lock, `SystemSleep` (hard lock / `service_generation` bump), `BreakUiMode != Normal`,
//! sphere leave, window close, app quit, and `Drop`.

use crate::spheres::local::content_tools::{
    bordered_alert_card, is_regular_non_symlink, read_input_trimmed, reject_windows_reparse_points,
};
use crate::spheres::local::registry::{LocalPage, local_page_shell, render_empty_state};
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
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, banner, btn, btn_pair, card_box, choice_btn,
    end_truncate, grouped_rows, header_bar, human_plural, input_bar, middle_truncate, page_header,
    pick, quiet_value, row_sub, row_wrap, section_heading_xs, section_sub, selectable_mono,
    selectable_row, status_pill, v_btn, v_primary, window_mount_hook, wrap_bar,
};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    diff::{Diff, DiffChangeIndicator, DiffMode},
    h_flex,
    input::{Textarea, TextareaState},
    link::Link,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_NOTEBOOK_IMPORT_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_MARIMO_LOOPBACK_PORT: u16 = 2718;
const PROBE_IO_TIMEOUT: Duration = Duration::from_millis(180);
const MARIMO_START_TIMEOUT: Duration = Duration::from_secs(20);
const MARIMO_POLL_INTERVAL: Duration = Duration::from_millis(160);
const MARIMO_MONITOR_INTERVAL: Duration = Duration::from_millis(260);
const MAX_SESSION_LOG_LINES: usize = 120;
const MAX_LOG_LINE_BYTES: usize = 4_096;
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

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TOKEN_CLIPBOARD_TTL: Duration = Duration::from_secs(30);

type ClipboardDigest = ([u8; 16], [u8; 32]);
type NotebookSessionKey = (String, u64);

use crate::integration_shell::{
    scrub_clipboard_if_digest_matches, wipe_clipboard_digest, wipe_secret_string,
};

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

#[derive(Default)]
enum MarimoSessionPhase {
    #[default]
    Idle,
    Starting {
        doc_id: String,
        doc_title: String,
        port: u16,
        read_only: bool,
        network_policy: NotebookNetworkPolicy,
        stage: String,
    },
    Running {
        doc_id: String,
        doc_title: String,
        port: u16,
        pid: u32,
        read_only: bool,
        network_policy: NotebookNetworkPolicy,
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
    fn take_for_shutdown(&self) -> (Option<Child>, Option<ProcessJobObject>) {
        self.cancel.store(true, Ordering::SeqCst);
        let mut child_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let mut job_guard = self.job.lock().unwrap_or_else(|e| e.into_inner());
        (child_guard.take(), job_guard.take())
    }
}

impl Drop for ManagedMarimoHandle {
    fn drop(&mut self) {
        let (child, job) = self.0.take_for_shutdown();
        terminate_child_async(child, job);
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
            // SAFETY: the managed child has its own process group on macOS and Linux,
            // and `pid` is validated to be > 1, <= i32::MAX, and != our own PID.
            unsafe {
                let _ = kill(-(pid as i32), 9);
            }
        }
    }
    if let Some(c) = child.as_mut() {
        let _ = c.kill();
    }
}

fn terminate_child_async(mut child: Option<Child>, job: Option<ProcessJobObject>) {
    kill_child_now(&mut child, job.as_ref());
    if let Some(mut c) = child
        && c.try_wait().ok().flatten().is_none()
    {
        let _ = std::thread::Builder::new()
            .name("cloak-marimo-reap".into())
            .spawn(move || {
                let _ = c.wait();
            });
    }
}

fn terminate_child_blocking(mut child: Option<Child>, job: Option<ProcessJobObject>) {
    kill_child_now(&mut child, job.as_ref());
    if let Some(mut c) = child {
        let _ = c.wait();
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
    edit_cell_cap_guard: Option<cloak_ui_kit::TextareaCapGuard>,
    edit_pending_sync: Option<String>,
    edit_save_gen: u64,
    edit_status: Option<String>,
}

impl Drop for NotebookRuntimeState {
    fn drop(&mut self) {
        let (_, _, mut digest) = self.stop_all(true, None);
        if let Some(ref mut d) = digest {
            wipe_clipboard_digest(d);
        }
    }
}

impl NotebookRuntimeState {
    fn new() -> Self {
        let mut state = Self::default();
        state.bump_session_gen();
        state.probe_gen = 1;
        state.edit_save_gen = 1;
        state.probe.configured_port = DEFAULT_MARIMO_LOOPBACK_PORT;
        state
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
        let (document, cell) = self.edit_key.as_ref()?;
        (document == doc_id).then_some(cell.as_str())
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
        ) {
            let draft = CellDraft {
                text,
                saved_code,
                base_revision,
            };
            if draft.text != draft.saved_code {
                self.edit_drafts.insert(key, draft);
            }
        }
    }

    fn clear_editor(&mut self) {
        self.edit_key = None;
        self.edit_base_revision = None;
        self.edit_cell_textarea = None;
        if let Some(mut saved) = self.edit_saved_code.take() {
            wipe_secret_string(&mut saved);
        }
        self.edit_status = None;
        self.edit_save_gen = self.edit_save_gen.saturating_add(1);
        if let Some(guard) = self.edit_cell_cap_guard.take() {
            wipe_secret_string(&mut guard.sync(""));
        }
        if let Some(mut old) = self.edit_pending_sync.take() {
            wipe_secret_string(&mut old);
        }
    }

    fn take_clipboard_digest(&mut self, expected_seq: Option<u64>) -> Option<ClipboardDigest> {
        if let Some(exp) = expected_seq
            && self.token_clipboard_seq != exp
        {
            return None;
        }
        self.token_clipboard_task = None;
        self.token_clipboard_digest.take()
    }

    fn take_session_for_shutdown(
        &mut self,
        notice: Option<String>,
    ) -> (
        bool,
        Option<NotebookSessionKey>,
        Option<Child>,
        Option<ProcessJobObject>,
        Option<ClipboardDigest>,
    ) {
        let stopped_doc = self
            .active_doc_id()
            .map(|id| (id.to_owned(), self.session_gen));
        let had_active =
            self.session_handle.is_some() || self.session_task.is_some() || stopped_doc.is_some();
        self.bump_session_gen();
        self.session_task = None;
        let (child, job) = match self.session_handle.take() {
            Some(handle) => handle.0.take_for_shutdown(),
            None => (None, None),
        };
        self.session_token = None;
        self.token_copied_at = None;
        let digest = self.take_clipboard_digest(None);
        if had_active {
            self.session_phase = MarimoSessionPhase::Idle;
            self.session_notice = notice;
        }
        (had_active, stopped_doc, child, job, digest)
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

    fn stop_all(
        &mut self,
        wipe_sensitive: bool,
        notice: Option<String>,
    ) -> (bool, Option<NotebookSessionKey>, Option<ClipboardDigest>) {
        let p = self.cancel_probe();
        let install = self.cancel_install();
        let (s, stopped_doc, child, job, digest) = self.take_session_for_shutdown(notice);
        terminate_child_async(child, job);
        let mut wiped = false;
        if wipe_sensitive {
            wiped = self.has_runtime_state();
            self.session_phase = MarimoSessionPhase::Idle;
            self.session_logs.clear();
            self.session_notice = None;
            self.probe_loaded = false;
            self.probe = RuntimeProbeSnapshot {
                configured_port: DEFAULT_MARIMO_LOOPBACK_PORT,
                ..RuntimeProbeSnapshot::default()
            };
            self.edit_drafts.clear();
            self.clear_editor();
        }
        (p || install || s || wiped, stopped_doc, digest)
    }

    fn active_session(&self) -> Option<(&str, u16, &NotebookNetworkPolicy)> {
        match &self.session_phase {
            MarimoSessionPhase::Running {
                doc_id,
                port,
                network_policy,
                ..
            }
            | MarimoSessionPhase::Starting {
                doc_id,
                port,
                network_policy,
                ..
            } => Some((doc_id, *port, network_policy)),
            _ => None,
        }
    }

    fn active_doc_id(&self) -> Option<&str> {
        self.active_session().map(|(id, _, _)| id)
    }

    fn active_port(&self) -> Option<u16> {
        self.active_session()
            .map(|(_, port, _)| port)
            .filter(|&port| port > 0)
    }

    fn exit_failure(&self, when: &str, status: std::process::ExitStatus) -> MarimoSessionPhase {
        let reason = match self.session_logs.back().filter(|line| !line.is_empty()) {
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
            MarimoSessionPhase::Running {
                doc_id: active,
                port,
                ..
            } if active == doc_id => Some(*port),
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
    if !cx.has_global::<NotebookRuntimeGlobal>() {
        cx.set_global(NotebookRuntimeGlobal::default());
    }
    let runtime = cx.global::<NotebookRuntimeGlobal>();
    if let Some(existing) = runtime.windows.get(window_id) {
        return existing.clone();
    }
    let created = cx.new(|_| NotebookRuntimeState::new());
    cx.global_mut::<NotebookRuntimeGlobal>()
        .windows
        .insert(window_id.to_owned(), created.clone());
    created
}

fn sync_cell_textarea(ent: &Entity<NotebookRuntimeState>, window: &mut Window, cx: &mut App) {
    if ent.read(cx).edit_pending_sync.is_none() {
        return;
    }
    let pending = ent.update(cx, |st, _| {
        let ta = st.edit_cell_textarea.clone()?;
        Some((
            ta,
            st.edit_cell_cap_guard.clone(),
            st.edit_pending_sync.take()?,
        ))
    });
    if let Some((ta, guard, text)) = pending {
        if let Some(guard) = guard {
            wipe_secret_string(&mut guard.set_value(&ta, text, window, cx));
        } else {
            ta.update(cx, |s, cx| s.set_value(text, window, cx));
        }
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
    if prev_win.is_some() && prev_win != Some(live_id) {
        let digest = ent.update(cx, |st, _| {
            let (_, _, d) = st.stop_all(true, None);
            st._window_subs.clear();
            d
        });
        scrub_clipboard_if_matching(digest, service, cx);
    }
    let ta = cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder("Edit Python or Markdown cell code, then stage in Diff or save to disk…")
            .soft_wrap(true)
    });
    const CELL_CAP_NOTICE: &str =
        "Cell is at the 262,144-character limit; extra text was not inserted.";
    let cap_ent = ent.downgrade();
    let (ta_cap_sub, ta_cap_guard) =
        cloak_ui_kit::cap_textarea_entity(&ta, 262_144, window, cx, move |rejected, cx| {
            let _ = cap_ent.update(cx, |st, cx| {
                if rejected {
                    st.edit_status = Some(CELL_CAP_NOTICE.to_owned());
                    cx.notify();
                } else if st.edit_status.as_deref() == Some(CELL_CAP_NOTICE) {
                    st.edit_status = None;
                    cx.notify();
                }
            });
        });
    let close_key = window_id.to_owned();
    let close_svc = service.clone();
    let close_sub = cx.on_window_closed(move |cx, closed_id| {
        if closed_id == live_id
            && cx.has_global::<NotebookRuntimeGlobal>()
            && cx
                .global::<NotebookRuntimeGlobal>()
                .windows
                .get(&close_key)
                .is_some_and(|e| e.read(cx).bound_window_id == Some(closed_id))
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
    let visibility_sub = window.observe_window_visibility(move |visibility, _, cx| {
        if !visibility.is_visible() {
            let _ = weak_rt.update(cx, |st, cx| {
                if st.cancel_install() {
                    cx.notify();
                }
            });
        }
    });
    let quit_key = window_id.to_owned();
    let quit_svc = service.clone();
    let quit_sub = cx.on_app_quit(move |cx| {
        let mut digest = None;
        let to_wait = cx
            .try_global::<NotebookRuntimeGlobal>()
            .and_then(|g| g.windows.get(&quit_key).cloned())
            .map(|e| {
                e.update(cx, |st, _| {
                    st.cancel_probe();
                    st.cancel_install();
                    let (_, _, mut child, job, d) = st.take_session_for_shutdown(None);
                    digest = d;
                    kill_child_now(&mut child, job.as_ref());
                    (child, job)
                })
            });
        scrub_clipboard_if_matching(digest, &quit_svc, cx);
        let bg = cx.background_executor().clone();
        async move {
            if let Some((child, job)) = to_wait
                && (child.is_some() || job.is_some())
            {
                bg.spawn(async move { terminate_child_blocking(child, job) })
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
        NotebookNetworkPolicy::ApprovedDomains(domains) => {
            format!("Approved domains ({})", domains.len())
        }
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
    state.notebook_selected_revision = selected.map_or(0, |doc| doc.local_document_revision);
    state.notebook_selected_doc_id = selected.map(|doc| doc.document_id.clone());
    if let Some(rt_map) = cx
        .try_global::<NotebookRuntimeGlobal>()
        .map(|g| g.windows.values().cloned().collect::<Vec<_>>())
    {
        for rt_ent in rt_map {
            rt_ent.update(cx, |rt, cx| {
                if let Some((doc_id, cell_id)) = &rt.edit_key
                    && let Some(doc) = document(doc_id)
                    && let Some(cell) = doc.cells.iter().find(|cell| &cell.cell_id == cell_id)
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
    }
    state.notebook_library_snapshot = Some(snap);
    state.rebuild_notebook_diff(cx);
}

type NotebookMutation = Result<(NotebookLibrarySnapshot, Option<String>, String), String>;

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
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    let msg = e.to_string();
                    if msg.contains("symlink") || msg.contains("parent traversal") {
                        "Symbolic links and parent traversal paths are refused for notebook import."
                            .to_owned()
                    } else {
                        "Permission denied while reading notebook file.".to_owned()
                    }
                } else {
                    format!("Could not read notebook file: {e}")
                }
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
    if strict_no_symlink
        && (reject_symlink_path(path).is_err()
            || reject_windows_reparse_points(path, "reparse").is_err())
    {
        return false;
    }
    let (m, canon_parent) = if strict_no_symlink {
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
        if !is_regular {
            return false;
        }
        let mode = m.permissions().mode();
        if (mode & 0o111) == 0 || (mode & 0o002) != 0 {
            return false;
        }
        !canon_parent.is_some_and(|parent| {
            fs::metadata(&parent).is_ok_and(|pm| (pm.permissions().mode() & 0o002) != 0)
        })
    }
    #[cfg(not(unix))]
    {
        let _ = canon_parent;
        is_regular
    }
}

fn marimo_bin_names() -> &'static [&'static str] {
    if cloak_platform::PlatformCapabilities::current().is_windows() {
        &["marimo.exe", "marimo.cmd"]
    } else {
        &["marimo"]
    }
}

fn python_bin_names() -> &'static [&'static str] {
    if cloak_platform::PlatformCapabilities::current().is_windows() {
        &["python.exe", "python3.exe"]
    } else {
        &["python3", "python"]
    }
}

fn uv_bin_names() -> &'static [&'static str] {
    if cloak_platform::PlatformCapabilities::current().is_windows() {
        &["uv.exe"]
    } else {
        &["uv"]
    }
}

fn marimo_install_command(has_uv: bool, has_python: bool) -> String {
    let installer = pick(has_uv || !has_python, "uv tool", "python3 -m pip");
    format!("{installer} install marimo=={PINNED_MARIMO_VERSION}")
}

fn find_local_executable(bin_names: &[&str], data_dir: &Path) -> Option<PathBuf> {
    let find_in = |dir: &Path, strict| {
        bin_names
            .iter()
            .map(|name| dir.join(name))
            .find(|path| is_executable_file(path, strict))
    };
    for rel in [
        "packs/notebooks/bin",
        "packs/notebooks/Scripts",
        "packs/notebooks/.venv/bin",
        "packs/notebooks/.venv/Scripts",
        "packs/notebooks",
        "runtime/notebooks/bin",
        "runtime/notebooks/Scripts",
        "runtime/notebooks/.venv/bin",
        "runtime/notebooks/.venv/Scripts",
    ] {
        if let Some(f) = find_in(&data_dir.join(rel), true) {
            return Some(f);
        }
    }
    let caps = cloak_platform::PlatformCapabilities::current();
    let mut user_dirs = Vec::new();
    let sub = caps.venv_bin_dir();
    let absolute_dir = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    if let Some(root) = absolute_dir("VIRTUAL_ENV") {
        user_dirs.push(root.join(sub));
    }
    if caps.is_windows()
        && let Some(root) = absolute_dir("APPDATA")
    {
        user_dirs.push(root.join("uv").join("tools").join("marimo").join("Scripts"));
    }
    if let Some(home) = user_home_dir() {
        user_dirs.push(home.join(".local/share/uv/tools/marimo").join(sub));
        user_dirs.push(home.join(".local/bin"));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        user_dirs.extend(std::env::split_paths(&path_var).filter(|d| d.is_absolute()));
    }
    if caps.is_macos() {
        user_dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    user_dirs.iter().find_map(|dir| find_in(dir, false))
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
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return Ok(port);
        }
        return Err(format!(
            "Configured CLOAK_MARIMO_LOOPBACK_PORT ({port}) is already in use on 127.0.0.1."
        ));
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("Could not reserve an ephemeral 127.0.0.1 port: {e}"))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("Could not inspect reserved 127.0.0.1 port: {e}"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpProbeOutcome {
    Ready,
    NotReady,
    Unreachable,
}

fn probe_loopback_http_path(port: u16, path: &str, timeout: Duration) -> HttpProbeOutcome {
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
    match loopback_http_request_raw(
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        "GET",
        path,
        &[],
        &[],
        limits,
        None,
    ) {
        Ok(resp) if (200..400).contains(&resp.status) => HttpProbeOutcome::Ready,
        Err(LoopbackHttpError::Unreachable) => HttpProbeOutcome::Unreachable,
        _ => HttpProbeOutcome::NotReady,
    }
}

fn probe_loopback_marimo_ready(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    match probe_loopback_http_path(port, "/health", PROBE_IO_TIMEOUT) {
        HttpProbeOutcome::Ready => true,
        HttpProbeOutcome::Unreachable => false,
        HttpProbeOutcome::NotReady => {
            probe_loopback_http_path(port, "/", PROBE_IO_TIMEOUT) == HttpProbeOutcome::Ready
        }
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
    probe.marimo_bin = find_local_executable(marimo_bin_names(), data_dir);
    probe.python_bin = find_local_executable(python_bin_names(), data_dir);
    probe.uv_bin = find_local_executable(uv_bin_names(), data_dir);
    if !cancel.load(Ordering::Acquire) {
        probe.external_port_ready = skip_port != Some(probe.configured_port)
            && probe_loopback_marimo_ready(probe.configured_port);
        probe.checked_at_utc = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
    }
    probe
}

fn has_non_symlink_pack(path: &Path) -> bool {
    reject_symlink_path(path).is_ok()
        && reject_windows_reparse_points(path, "reparse").is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink())
}

fn build_clean_child_path(marimo_bin: &Path) -> std::ffi::OsString {
    let mut dirs = Vec::new();
    if let Some(parent) = marimo_bin.parent() {
        dirs.push(parent.to_path_buf());
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SYSTEMROOT")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        dirs.extend([root.join("System32"), root]);
    }
    #[cfg(not(windows))]
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    std::env::join_paths(dirs).unwrap_or_default()
}

fn validate_loopback_host_args(spec: &MarimoServerLaunchSpec) -> bool {
    if spec.host != "127.0.0.1" {
        return false;
    }
    let mut saw_host = false;
    let mut args = spec.args.iter().map(String::as_str);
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
        let up = k.to_ascii_uppercase();
        if matches!(
            up.as_str(),
            "PATH" | "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY"
        ) {
            continue;
        }
        cmd.env(k, v);
    }
    for key in PROXY_ENV_KEYS {
        cmd.env_remove(key);
    }
    cmd.env("PATH", build_clean_child_path(marimo_bin));
    #[cfg(windows)]
    {
        for key in ["SYSTEMROOT", "SystemDrive", "COMSPEC", "PATHEXT", "WINDIR"] {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        let tmp = spec.workspace_dir.join("tmp");
        cmd.env("USERPROFILE", &spec.workspace_dir)
            .env("TEMP", &tmp)
            .env("TMP", &tmp);
    }
    if let Some(venv_root) = marimo_bin.parent().and_then(Path::parent)
        && venv_root.join("pyvenv.cfg").is_file()
    {
        cmd.env("VIRTUAL_ENV", venv_root);
    }
    cmd.env("PYTHONUNBUFFERED", "1")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONUTF8", "1")
        .env("MARIMO_SKIP_UPDATE_CHECK", "1")
        .env("DO_NOT_TRACK", "1");
    if *network_policy == NotebookNetworkPolicy::Off {
        // `env_clear()` above already stripped inherited host proxies. Preserve `runtime.rs`'s
        // loopback proxy blackhole (only accepting explicit loopback blackhole values) and bypass
        // loopback so the local `127.0.0.1` marimo server remains reachable.
        let blackhole = |key: &str, fallback: &str| {
            spec.env
                .get(key)
                .map(String::as_str)
                .filter(|v| matches!(*v, "http://127.0.0.1:0" | "http://127.0.0.1:9"))
                .unwrap_or(fallback)
                .to_owned()
        };
        let http_proxy = blackhole("HTTP_PROXY", "http://127.0.0.1:0");
        let https_proxy = blackhole("HTTPS_PROXY", &http_proxy);
        let no_proxy = spec
            .env
            .get("NO_PROXY")
            .map(String::as_str)
            .filter(|v| {
                let mut has_ip = false;
                let mut has_lh = false;
                for host in v.split(',').map(str::trim) {
                    match host {
                        "127.0.0.1" => has_ip = true,
                        "::1" => {}
                        _ if host.eq_ignore_ascii_case("localhost") => has_lh = true,
                        _ => return false,
                    }
                }
                has_ip && has_lh
            })
            .unwrap_or("127.0.0.1,localhost");
        cmd.env("HF_HUB_OFFLINE", "1")
            .env("HTTP_PROXY", &http_proxy)
            .env("HTTPS_PROXY", &https_proxy)
            .env("http_proxy", &http_proxy)
            .env("https_proxy", &https_proxy)
            .env("NO_PROXY", no_proxy)
            .env("no_proxy", no_proxy);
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
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

fn is_query_secret_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, '&' | '#' | '"' | '\'' | ')' | ']' | ',' | ';')
}

fn secret_value_end(value: &str, delimiter: u8) -> Option<usize> {
    if delimiter == 0 {
        value.find(is_query_secret_delim)
    } else {
        value.find(delimiter as char)
    }
}

fn redact_query_secret(input: &str, key: &str, require_delim_before: bool) -> (String, Option<u8>) {
    const MARKER: &str = "[REDACTED]";
    let key_low = key.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let input_low = input.to_ascii_lowercase();
    let mut unterminated: Option<u8> = None;
    // ASCII case folding preserves byte offsets, so only the original slice needs advancing.
    while let Some(pos) = input_low[input.len() - rest.len()..].find(&key_low) {
        out.push_str(&rest[..pos]);
        let before_byte = out.as_bytes().last().copied();
        out.push_str(&rest[pos..pos + key.len()]);
        let boundary_ok = !require_delim_before
            || before_byte.is_none_or(|b| {
                b.is_ascii_whitespace() || matches!(b, b'?' | b'&' | b';' | b'(' | b'[' | b',')
            });
        let after = &rest[pos + key.len()..];
        if !boundary_ok {
            rest = after;
            continue;
        }
        let quote = after.bytes().next().filter(|&b| b == b'"' || b == b'\'');
        let val_slice = if let Some(q) = quote {
            out.push(q as char);
            &after[1..]
        } else {
            after
        };
        if let Some(tail) = val_slice.strip_prefix(MARKER) {
            out.push_str(MARKER);
            rest = tail;
            continue;
        }
        if quote.is_none() && val_slice.is_empty() {
            // Defer empty trailing `key=` so the next chunk's overlap captures even a quoted value.
            rest = "";
            break;
        }
        let delimiter = quote.unwrap_or(0);
        let val_end = secret_value_end(val_slice, delimiter).unwrap_or(val_slice.len());
        out.push_str(MARKER);
        unterminated = (val_end == val_slice.len()).then_some(delimiter);
        rest = &val_slice[val_end..];
    }
    out.push_str(rest);
    (out, unterminated)
}

fn replace_ascii_case_insensitive(input: String, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input;
    }
    let input_low = input.to_ascii_lowercase();
    let needle_low = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    for (offset, _) in input_low.match_indices(&needle_low) {
        out.push_str(&input[last..offset]);
        out.push_str(replacement);
        last = offset + needle.len();
    }
    out.push_str(&input[last..]);
    out
}

fn redact_session_log_raw(raw: &str, token: &str) -> (String, Option<u8>) {
    let mut cleaned = raw.to_owned();
    let mut unterminated: Option<u8> = None;
    for (key, delim) in [
        ("access_token=", false),
        ("token_password=", false),
        ("token-password=", false),
        ("token-password ", false),
        ("token_password ", false),
        ("token=", true),
        ("bearer ", true),
    ] {
        let (next, open_quote) = redact_query_secret(&cleaned, key, delim);
        cleaned = next;
        unterminated = open_quote.or(unterminated);
    }
    let safe: String = replace_ascii_case_insensitive(cleaned, token, "[REDACTED]")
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
            let mut buf = Vec::new();
            let mut carry = String::new();
            let mut unterminated_delim: Option<u8> = None;
            let overlap = token
                .as_str()
                .len()
                .saturating_add(1)
                .clamp(128, MAX_LOG_LINE_BYTES / 2);
            let emit = |raw_piece: &str| {
                let chunk = end_truncate(raw_piece.trim_end(), 480);
                if chunk.is_empty() {
                    return;
                }
                let _ = tx.try_send(if prefix.is_empty() {
                    chunk
                } else {
                    format!("{prefix}{chunk}")
                });
            };
            loop {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                buf.fill(0);
                buf.clear();
                match reader
                    .by_ref()
                    .take(MAX_LOG_LINE_BYTES as u64)
                    .read_until(b'\n', &mut buf)
                {
                    Ok(0) | Err(_) => {
                        if !carry.is_empty() {
                            let (mut redacted, _) = redact_session_log_raw(&carry, token.as_str());
                            emit(&redacted);
                            wipe_secret_string(&mut redacted);
                            wipe_secret_string(&mut carry);
                        }
                        break;
                    }
                    Ok(_) => {
                        let ended_newline = buf.last() == Some(&b'\n');
                        let mut chunk = String::from_utf8_lossy(&buf).into_owned();
                        let mut slice: &str = &chunk;
                        if let Some(delim) = unterminated_delim {
                            if let Some(pos) = secret_value_end(slice, delim) {
                                slice = &slice[pos..];
                                unterminated_delim = None;
                            } else {
                                slice = "";
                                if ended_newline {
                                    unterminated_delim = None;
                                }
                            }
                        }
                        let mut combined = String::with_capacity(carry.len() + slice.len());
                        combined.push_str(&carry);
                        combined.push_str(slice);
                        wipe_secret_string(&mut chunk);
                        wipe_secret_string(&mut carry);
                        let (mut redacted, new_unterm) =
                            redact_session_log_raw(&combined, token.as_str());
                        wipe_secret_string(&mut combined);
                        if ended_newline {
                            unterminated_delim = None;
                            emit(&redacted);
                        } else {
                            if let Some(d) = new_unterm {
                                unterminated_delim = Some(d);
                            }
                            let target = redacted.len().saturating_sub(overlap);
                            let split = redacted.floor_char_boundary(target);
                            if split > 0 {
                                emit(&redacted[..split]);
                            }
                            carry.push_str(&redacted[split..]);
                        }
                        wipe_secret_string(&mut redacted);
                    }
                }
            }
            buf.fill(0);
            wipe_secret_string(&mut carry);
            drop(token);
        });
}

fn check_notebook_source(path: &Path) -> Result<(), String> {
    if !is_regular_non_symlink(path) {
        return Err(format!(
            "Notebook source file is missing or not a regular file ({}).",
            path.display()
        ));
    }
    Ok(())
}

fn reviewed_launch_document<'a>(
    svc: &'a NotebookService,
    reviewed: &NotebookDocument,
) -> Result<&'a NotebookDocument, String> {
    let live = svc.get(&reviewed.document_id).map_err(|_| {
        format!(
            "Saved notebook '{}' no longer exists on disk. Reload the notebook library.",
            reviewed.title
        )
    })?;
    let expected_revision = reviewed.local_document_revision;
    if live.local_document_revision != expected_revision
        || live.trust_state != reviewed.trust_state
        || live.runtime_kind != reviewed.runtime_kind
        || live.network_policy != reviewed.network_policy
    {
        return Err(
            "The notebook or its settings changed. Reload and review before launching.".into(),
        );
    }
    Ok(live)
}

/// HTTP 2xx/3xx indicates a response on loopback, without authenticating the server.
pub(crate) fn check_notebook_external_launch_readiness(
    data_dir: &Path,
    doc: &NotebookDocument,
    profile: SecurityProfile,
    offline: bool,
) -> Result<String, String> {
    if doc.trust_state == NotebookTrustLevel::SourceOnly {
        return Err(format!(
            "'{}' is in SourceOnly read-only preview. Approve a runtime ({}) first.",
            doc.title,
            runtime_kind_label(doc.runtime_kind)
        ));
    }
    if !trust_allows_runtime(doc.trust_state, doc.runtime_kind) {
        return Err(format!(
            "Notebook trust level ({}) does not allow runtime {}.",
            notebook_trust_label(doc.trust_state),
            runtime_kind_label(doc.runtime_kind)
        ));
    }
    doc.network_policy
        .validate_for_profile(profile, offline)
        .map_err(|e| e.to_string())?;
    let svc = NotebookService::open_live(data_dir)
        .map_err(|e| format!("Could not verify saved notebook library on disk: {e}"))?;
    let live = reviewed_launch_document(&svc, doc)?;
    check_notebook_source(&live.source_path)?;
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
            let Some(bin) = find_local_executable(marimo_bin_names(), data_dir) else {
                let has_py = find_local_executable(python_bin_names(), data_dir).is_some()
                    || find_local_executable(uv_bin_names(), data_dir).is_some();
                let note = pick(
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
    let mut n = doc.cells.len() + 1;
    loop {
        let cand = format!("cell-{n}");
        if !doc.cells.iter().any(|c| c.cell_id == cand) {
            return cand;
        }
        n += 1;
    }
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
    let cancel = &slots.cancel;
    if cancel.load(Ordering::Acquire) {
        return Err("Session launch cancelled.".into());
    }
    let Some(marimo_bin) = find_local_executable(marimo_bin_names(), data_dir) else {
        let has_uv = find_local_executable(uv_bin_names(), data_dir).is_some();
        let has_py = find_local_executable(python_bin_names(), data_dir).is_some();
        let command = marimo_install_command(has_uv, has_py);
        let hint = if has_uv || has_py {
            command
        } else {
            format!("Install Python {PINNED_PYTHON_VERSION} or uv, then `{command}`")
        };
        return Err(format!(
            "marimo is not installed on this machine (checked Cloak packs, venv, and PATH). \
             Install it first: {hint}"
        ));
    };
    let svc = NotebookService::open_live(data_dir)
        .map_err(|e| format!("Could not read notebook library: {e}"))?;
    let live = reviewed_launch_document(&svc, reviewed)?;
    if live.trust_state == NotebookTrustLevel::SourceOnly {
        return Err(format!(
            "'{}' is SourceOnly (read-only). Approve Local Python trust before starting.",
            live.title
        ));
    }
    if !trust_allows_runtime(live.trust_state, live.runtime_kind) {
        return Err(format!(
            "Trust level {} does not allow runtime {}.",
            notebook_trust_label(live.trust_state),
            runtime_kind_label(live.runtime_kind)
        ));
    }
    if live.runtime_kind != NotebookRuntimeKind::LocalPython {
        return Err(format!(
            "Managed loopback sessions launch the Local Python runtime; '{}' is configured for {}. \
             Switch runtime to Local Python to start a local marimo server.",
            live.title,
            runtime_kind_label(live.runtime_kind)
        ));
    }
    live.network_policy
        .validate_for_profile(profile, offline)
        .map_err(|e| e.to_string())?;
    reject_windows_reparse_points(
        &live.source_path,
        "Refused launch: notebook source path contains a reparse point.",
    )?;
    check_notebook_source(&live.source_path)?;
    if cancel.load(Ordering::Acquire) {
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
        network_policy: live.network_policy.clone(),
        binary_label: middle_truncate(&marimo_bin.display().to_string(), 64),
        doc_title: live.title.clone(),
    })
}

fn spawn_marimo_child(
    mut cmd: Command,
    slots: &MarimoSpawnSlots,
) -> Result<(u32, Option<ChildStdout>, Option<ChildStderr>), String> {
    let MarimoSpawnSlots {
        cancel,
        child: child_slot,
        job: job_slot,
    } = slots;
    configure_marimo_stdio(&mut cmd);
    let program = cmd.get_program().to_string_lossy().into_owned();
    if cancel.load(Ordering::SeqCst) {
        return Err("Launch cancelled.".into());
    }
    let mut child =
        spawn_managed_child(cmd).map_err(|e| format!("Could not start {program}. {e}"))?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    #[cfg(any(windows, target_os = "linux"))]
    let job = match ProcessJobObject::attach_pid(pid) {
        Ok(job) => Some(job),
        Err(e) => {
            terminate_child_blocking(Some(child), None);
            return Err(format!(
                "Could not supervise the marimo process tree. Startup stopped. {e}"
            ));
        }
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let job = None;
    // Publish `child` and `job` atomically (same `child_slot` -> `job_slot` lock order as
    // `MarimoSpawnSlots::take_for_shutdown`) and re-check `cancel` so dropping either task
    // mid-spawn cannot leave an orphan child process behind.
    {
        let mut cg = child_slot.lock().unwrap_or_else(|e| e.into_inner());
        let mut jg = job_slot.lock().unwrap_or_else(|e| e.into_inner());
        if !cancel.load(Ordering::SeqCst) {
            *cg = Some(child);
            *jg = job;
            return Ok((pid, stdout, stderr));
        }
    }
    drop(stdout);
    drop(stderr);
    terminate_child_blocking(Some(child), job);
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
    let is_windows = cloak_platform::PlatformCapabilities::current().is_windows();
    let mut cmd = Command::new(program);
    cmd.current_dir(home)
        .env_clear()
        .env("PATH", build_clean_child_path(program))
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("UV_NO_CONFIG", "1")
        .env(
            "PIP_CONFIG_FILE",
            if is_windows { "NUL" } else { "/dev/null" },
        );
    if is_windows {
        if let Some(root) = std::env::var_os("SYSTEMROOT") {
            cmd.env("SYSTEMROOT", root);
        }
        cmd.env("USERPROFILE", home)
            .env("TEMP", home)
            .env("TMP", home);
    }
    cmd
}

async fn run_install_command(
    cmd: Command,
    slots: &MarimoSpawnSlots,
    logs: &smol::channel::Sender<String>,
) -> Result<(), String> {
    let (_, stdout, stderr) = spawn_marimo_child(cmd, slots)?;
    let read = |pipe: Box<dyn std::io::Read + Send>, prefix: &'static str| {
        spawn_log_reader(
            pipe,
            prefix,
            EphemeralSessionToken(String::new()),
            slots.cancel.clone(),
            logs.clone(),
        );
    };
    if let Some(out) = stdout {
        read(Box::new(out), "");
    }
    if let Some(err) = stderr {
        read(Box::new(err), "[err] ");
    }
    loop {
        {
            let mut child = slots.child.lock().unwrap_or_else(|e| e.into_inner());
            let process = child.as_mut().ok_or("Installation cancelled.")?;
            if let Some(status) = process
                .try_wait()
                .map_err(|e| format!("Could not check installation. {e}"))?
            {
                *child = None;
                if let Some(job) = slots.job.lock().unwrap_or_else(|e| e.into_inner()).take() {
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
    let caps = cloak_platform::PlatformCapabilities::current();
    let bin = venv.join(caps.venv_bin_dir());
    let python = bin.join(caps.executable_name("python"));
    let marimo = bin.join(caps.executable_name("marimo"));
    for dir in [&packs, &notebooks, &venv] {
        check_install_path(dir)?;
        make_owner_only_dir(dir)
            .map_err(|e| format!("Could not prepare {}. {e}", dir.display()))?;
    }
    let home = tempfile::tempdir_in(&notebooks)
        .map_err(|e| format!("Could not prepare the installer folder. {e}"))?;
    let (mut create, mut install) = if let Some(uv) = uv_bin {
        // A uv-managed interpreter must outlive the temporary installer home.
        let interpreters = notebooks.join(".uv-python");
        check_install_path(&interpreters)?;
        let mut create = install_command(&uv, home.path());
        create
            .env("UV_PYTHON_INSTALL_DIR", &interpreters)
            .arg("venv");
        if fs::read_dir(&venv)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
        {
            // Retry a partial install without clearing any existing files.
            create.arg("--allow-existing");
        }
        let mut install = install_command(&uv, home.path());
        install.env("UV_PYTHON_INSTALL_DIR", &interpreters);
        install.args(["pip", "install", "--python"]).arg(&python);
        (create, install)
    } else if let Some(exe) = python_bin {
        let mut create = install_command(&exe, home.path());
        create.args(["-m", "venv"]);
        let mut install = install_command(&python, home.path());
        install.args(["-m", "pip", "install", "--disable-pip-version-check"]);
        (create, install)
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
            // Unix environments normally link bin/python to the base interpreter.
            if !config.is_file() || !is_executable_file(&python, false) {
                return Err(
                    "Could not verify the isolated Python environment. Check the installation log."
                        .into(),
                );
            }
            format!("Installing marimo {PINNED_MARIMO_VERSION}…")
        };
        let snap = service.snapshot().map_err(|e| e.to_string())?;
        let live = AppSession::from_snapshot(&snap);
        if GuardToken::from_session(&live, guard.domain_gen, None, guard.via_tor) != Some(guard)
            || service.is_fixture_mode()
            || slots.cancel.load(Ordering::Acquire)
        {
            return Err("Installation stopped because the session changed.".into());
        }
        // Keep the Unix socket relay alive for the full lifetime of this child.
        let resolver;
        if guard.via_tor {
            resolver =
                TorSocksResolver::new(service.discover_managed_tor_endpoint(live.tor_available));
            let proxy = {
                let handle = service.runtime_bridge().handle();
                let _entered = handle.enter();
                resolver.resolve_proxy_url(INSTALL_TOR)?
            };
            for key in PROXY_ENV_KEYS {
                cmd.env(key, &proxy);
            }
            cmd.env("NO_PROXY", "127.0.0.1,localhost");
        }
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
fn notebook_session_records() -> std::sync::MutexGuard<'static, HashMap<String, u64>> {
    static RECORDS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    RECORDS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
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
        .update(cx, |state, cx| {
            if state.session_gen != generation || !update(state) {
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

impl WorkspaceWindow {
    fn ensure_notebook_runtime_observers(&self, cx: &mut Context<Self>) {
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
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
                    notebook_rt_entity(&this.window_id, cx).update(cx, |st, _| {
                        if st.install_busy() {
                            st.cancel_install();
                        }
                    });
                }
                return;
            }
            let rt = notebook_rt_entity(&this.window_id, cx);
            let (changed, stopped_doc, digest) = rt.update(cx, |st, _| {
                st.stop_all(
                    false,
                    Some("Stopped managed marimo session when leaving the Local sphere.".into()),
                )
            });
            scrub_clipboard_if_matching(digest, &this.service, cx);
            if let Some(doc_id) = stopped_doc {
                this.record_notebook_interrupt_bg(doc_id, cx);
            }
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
                    && notebook_rt_entity(&this.window_id, cx).update(cx, |st, _| {
                        let probe = st.cancel_probe();
                        st.cancel_install() || probe
                    })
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
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let (changed, stopped_doc, digest) = rt_ent.update(cx, |st, _| {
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
                if entered_preview || st.has_runtime_state() {
                    let (changed, _, digest) = st.stop_all(true, None);
                    return (changed, None, digest);
                }
                return (false, None, None);
            }
            if let Some((_, _, policy)) = st.active_session()
                && (entered_restricted
                    || policy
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
        scrub_clipboard_if_matching(digest, &self.service, cx);
        if let Some(doc_id) = stopped_doc {
            self.record_notebook_interrupt_bg(doc_id, cx);
        }
        changed
    }

    fn refresh_notebook_runtime_probe(&self, force: bool, cx: &mut Context<Self>) {
        if self.service.is_fixture_mode() || self.session.read(cx).locked {
            return;
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let skip_port = {
            let st = rt_ent.read(cx);
            if st.install_busy() || (!force && (st.probe_loaded || st.probe_busy)) {
                return;
            }
            st.active_port()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let expected_gen = rt_ent.update(cx, |st, _| {
            st.cancel_probe();
            st.probe_busy = true;
            st.probe_cancel = Some(Arc::clone(&cancel));
            st.probe_gen
        });
        let expected_svc_gen = self.session.read(cx).service_generation;
        let data_dir = self.service.data_dir();
        let weak_rt = rt_ent.downgrade();
        let weak_ui = ui_ent.downgrade();
        let cancel_bg = Arc::clone(&cancel);
        let task = cx.spawn(async move |weak, cx| {
            let snap = cx
                .background_spawn(async move {
                    run_runtime_probe_blocking(&data_dir, skip_port, &cancel_bg)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let current = this.notebook_session_current(expected_svc_gen, cx);
                let normal = !this.is_any_break_ui_active(cx) && weak_ui.upgrade().is_some();
                if !current || !normal || cancel.load(Ordering::Acquire) {
                    return;
                }
                let _ = weak_rt.update(cx, |st, rt_cx| {
                    if st.probe_gen != expected_gen {
                        return;
                    }
                    st.probe_busy = false;
                    st.probe_loaded = true;
                    st.probe_cancel = None;
                    st.probe_task = None;
                    st.probe = snap;
                    rt_cx.notify();
                });
            });
        });
        rt_ent.update(cx, |st, _| st.probe_task = Some(task));
    }

    fn start_marimo_install(&self, cx: &mut Context<Self>) {
        let rt = notebook_rt_entity(&self.window_id, cx);
        let ui = local_ui_entity(&self.window_id, cx);
        let s = self.session.read(cx);
        let state = rt.read(cx);
        if s.locked
            || self.service.is_fixture_mode()
            || self.is_any_break_ui_active(cx)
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
        let uv_bin = state.probe.uv_bin.clone();
        let python_bin = state.probe.python_bin.clone();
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
        let weak_rt = rt.downgrade();
        let weak_ui = ui.downgrade();
        let service = self.service.clone();
        let task = cx.spawn(async move |weak, cx| {
            let (stage_tx, stage_rx) = smol::channel::bounded(2);
            let (log_tx, log_rx) = smol::channel::bounded(256);
            let mut work = cx.background_spawn(install_marimo(
                service, guard, uv_bin, python_bin, slots, stage_tx, log_tx,
            ));
            loop {
                let result = smol::future::poll_once(&mut work).await;
                let finished = result.is_some();
                if finished {
                    // Give both pipe readers a bounded chance to post their final diagnostics.
                    for _ in 0..4 {
                        if log_rx.is_closed() {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_millis(15)).await;
                    }
                }
                let _ = weak.update(cx, |this, cx| {
                    let live = this.session.read(cx);
                    let token = GuardToken::from_session(live, guard.domain_gen, None, via_tor);
                    let current = token == Some(guard)
                        && !this.is_any_break_ui_active(cx)
                        && !this.help_open
                        && this.active_sphere == CloakSphere::Local
                        && weak_ui.upgrade().is_some_and(|ui| {
                            ui.read(cx).active_page == LocalPage::Notebooks
                        });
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
                        let Some(result) = result else {
                            return false;
                        };
                        st.install_handle = None;
                        st.install_task = None;
                        cx.notify();
                        if let Err(reason) = result {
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

    fn diff_choice(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        select: impl Fn(&mut LocalUiState) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        choice_btn(
            id,
            label,
            active,
            cx.listener(move |this, _, _, cx| {
                local_ui_entity(&this.window_id, cx).update(cx, |state, cx| {
                    select(state);
                    state.rebuild_notebook_diff(cx);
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
                    .map(|svc| svc.snapshot())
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
                            Some(format!("Could not read local notebook library: {e}"))
                    }
                }
            },
            cx,
        );
    }

    fn notebook_error(&self, message: &str, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |state| {
            state.notebook_error_notice = Some(message.into())
        });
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
                if cloak_ui_kit::break_ui_mode_for(&window_id, cx) == BreakUiMode::Normal {
                    apply_notebook_mutation(s, result, cx);
                }
            },
            cx,
        );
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
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let inp = ui_ent.read(cx).notebook_import_path_input.clone();
        let win_h = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a local .py or .ipynb notebook".into()),
        });
        let weak_ui = ui_ent.downgrade();
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(mut paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let display = path.to_string_lossy().into_owned();
            let valid = weak
                .read_with(cx, |this, cx| {
                    this.notebook_session_current(expected_svc_gen, cx)
                        && !this.is_any_break_ui_active(cx)
                })
                .unwrap_or(false)
                && weak_ui.upgrade().is_some();
            if !valid {
                return;
            }
            let _ = win_h.update(cx, |_, w, cx| {
                if let Some(slot) = inp.as_ref() {
                    slot.update(cx, |st, cx| st.set_value(display.clone(), w, cx));
                }
            });
            let _ = weak.update(cx, |this, cx| {
                this.import_notebook_path(path, cx);
            });
        })
        .detach();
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
        if rk != NotebookRuntimeKind::LocalPython
            || !trust_allows_runtime(trust, NotebookRuntimeKind::LocalPython)
        {
            let rt_ent = notebook_rt_entity(&self.window_id, cx);
            if rt_ent.read(cx).active_doc_id() == Some(doc_id.as_str()) {
                self.stop_managed_marimo_session(
                    "Stopped managed marimo session because runtime/trust changed.",
                    cx,
                );
            }
        }
        self.run_notebook_mutation(
            "Unlock Cloak before changing notebook runtime settings.",
            cx,
            move |dir| {
                let mut svc = open_checked_notebook(&dir, &doc_id, expected_rev, "while updating")?;
                let doc = svc
                    .set_trust_and_runtime(
                        &doc_id,
                        trust,
                        rk,
                        NotebookNetworkPolicy::Off,
                        profile,
                        offline,
                    )
                    .map_err(|e| e.to_string())?;
                let msg = format!(
                    "Updated '{}' runtime to {} ({}).",
                    doc.title,
                    runtime_kind_label(doc.runtime_kind),
                    notebook_trust_label(doc.trust_state)
                );
                Ok((svc.snapshot(), Some(doc.document_id), msg))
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
        self.run_notebook_mutation(
            "Unlock Cloak before reviewing proposed cell edits.",
            cx,
            move |dir| {
                let mut svc =
                    open_checked_notebook(&dir, &doc_id, expected_rev, "before review completed")?;
                let doc = match (prop_id.as_deref(), commit) {
                    (Some(id), true) => svc.commit_cell_edits(&doc_id, id, false),
                    (Some(id), false) => svc.dismiss_cell_edit(&doc_id, id),
                    (None, true) => svc.commit_all_cell_edits(&doc_id),
                    (None, false) => svc.dismiss_all_cell_edits(&doc_id),
                }
                .map_err(|e| e.to_string())?;
                let msg = format!(
                    "{} {} on '{}' (rev {}).",
                    pick(commit, "Committed", "Dismissed"),
                    pick(
                        prop_id.is_some(),
                        "proposed cell edit",
                        "all pending cell edits"
                    ),
                    doc.title,
                    doc.local_document_revision
                );
                Ok((svc.snapshot(), Some(doc.document_id), msg))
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
        self.run_notebook_mutation(
            "Unlock Cloak before exporting a notebook.",
            cx,
            move |dir| {
                let svc = open_checked_notebook(&dir, &doc_id, expected_rev, "before export")?;
                let doc = svc.get(&doc_id).map_err(|e| e.to_string())?;
                reject_windows_reparse_points(
                    &doc.source_path,
                    "Cannot export a linked notebook.",
                )?;
                check_notebook_source(&doc.source_path)?;
                let outcome = svc.export(&doc_id, format).map_err(|e| e.to_string())?;
                let notice = format!("Exported notebook to {}", outcome.output_path.display());
                Ok((svc.snapshot(), Some(doc_id), notice))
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
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let switched = rt_ent.update(cx, |st, rt_cx| {
            let key = (doc_id, cell_id);
            if st.edit_key.as_ref() == Some(&key) {
                return false;
            }
            st.stash_active_editor_draft(rt_cx);
            if let Some(mut draft) = st
                .edit_drafts
                .remove(&key)
                .filter(|d| d.text != initial_code)
            {
                st.edit_pending_sync = Some(std::mem::take(&mut draft.text));
                st.edit_saved_code = Some(std::mem::take(&mut draft.saved_code));
                st.edit_base_revision = Some(draft.base_revision);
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
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let (cell_id, code, running_here) = {
            let st = rt_ent.read(cx);
            let Some(cid) = st.editing_cell(&doc_id) else {
                return;
            };
            let code = st.editor_text(cx).unwrap_or_default();
            (cid.to_owned(), code, st.running_port_for(&doc_id).is_some())
        };
        let rt_done = rt_ent.downgrade();
        let saved_key = (doc_id.clone(), cell_id.clone());
        let saved_code = code.clone();
        let save_gen = rt_ent.update(cx, |st, rt_cx| {
            st.edit_save_gen = st.edit_save_gen.saturating_add(1);
            st.edit_status = Some(if commit_now {
                format!("Saving cell '{cell_id}'…")
            } else {
                format!("Staging cell '{cell_id}' in diff…")
            });
            rt_cx.notify();
            st.edit_save_gen
        });
        let expected_mut_gen = ui_ent.update(cx, |s, _| {
            s.notebook_error_notice = None;
            s.notebook_mutate_gen = s.notebook_mutate_gen.saturating_add(1);
            s.notebook_mutate_gen
        });
        let data_dir = self.service.data_dir();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_spawn(async move {
                    let mut svc = open_checked_notebook(
                        &data_dir,
                        &doc_id,
                        expected_rev,
                        "before saving cell edit",
                    )?;
                    let prop = svc
                        .propose_cell_edit(
                            &doc_id,
                            &cell_id,
                            &code,
                            if commit_now {
                                "Saved inline edit from Cloak Notebooks"
                            } else {
                                "Staged inline edit from Cloak Notebooks"
                            },
                            "user",
                            false,
                        )
                        .map_err(|e| format!("Could not stage cell edit: {e}"))?;
                    let msg = if commit_now {
                        let doc = svc
                            .commit_cell_edits(&doc_id, &prop.proposal_id, false)
                            .map_err(|e| format!("Could not commit cell edit: {e}"))?;
                        let reload_hint = if running_here {
                            " Reload the browser tab or restart the session to pick up disk edits."
                        } else {
                            ""
                        };
                        format!(
                            "Saved cell '{}' to '{}' (rev {}).{reload_hint}",
                            cell_id, doc.title, doc.local_document_revision
                        )
                    } else {
                        let doc = svc.get(&doc_id).map_err(|e| e.to_string())?;
                        format!(
                            "Staged cell '{}' edit in the diff gutter for '{}'. Review and click \
                             Commit Edit to save.",
                            cell_id, doc.title
                        )
                    };
                    Ok::<_, String>((svc.snapshot(), None, msg))
                })
                .await;
            let save_ok = res.is_ok();
            let same_session = weak
                .read_with(cx, |this, cx| {
                    this.notebook_session_current(expected_svc_gen, cx)
                })
                .unwrap_or(false);
            let _ = rt_done.update(cx, |st, rt_cx| {
                if save_ok
                    && same_session
                    && st.last_service_gen.is_none_or(|g| g == expected_svc_gen)
                {
                    let is_active = st.edit_key.as_ref() == Some(&saved_key);
                    if st
                        .edit_drafts
                        .get(&saved_key)
                        .is_some_and(|d| d.text == saved_code)
                    {
                        st.edit_drafts.remove(&saved_key);
                    }
                    if is_active && commit_now && st.edit_save_gen == save_gen {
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
            let _ = weak.update(cx, |this, cx| {
                if !this.notebook_session_current(expected_svc_gen, cx) {
                    return;
                }
                let in_break = this.is_any_break_ui_active(cx);
                ui_ent.update(cx, |s, ui_cx| {
                    if s.notebook_mutate_gen != expected_mut_gen || in_break {
                        return;
                    }
                    apply_notebook_mutation(s, res, ui_cx);
                    ui_cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn start_managed_marimo_session(&self, cx: &mut Context<Self>) {
        if notebook_rt_entity(&self.window_id, cx)
            .read(cx)
            .install_busy()
        {
            return;
        }
        let sess = self.session.read(cx).clone();
        let ui_ent = local_ui_entity(&self.window_id, cx);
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
        let mode = self.break_ui_mode(cx);
        let sel_doc = ui_ent.read(cx).selected_notebook_doc().cloned();
        if mode != BreakUiMode::Normal {
            return;
        }
        let Some(doc) = sel_doc else {
            return self.notebook_error(
                "Select a saved local notebook first (templates are unsaved previews).",
                cx,
            );
        };
        self.update_local_ui(cx, |s| s.notebook_error_notice = None);

        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let slots = Arc::new(MarimoSpawnSlots::default());
        let cancel = Arc::clone(&slots.cancel);
        let (captured_gen, session_gen_atomic, read_only, prev_digest) =
            rt_ent.update(cx, |st, rt_cx| {
                let (_, _, d) = st.stop_all(false, None);
                let ro = st.session_read_only;
                st.bump_session_gen();
                st.session_logs.clear();
                st.session_notice = None;
                st.token_copied_at = None;
                st.session_phase = MarimoSessionPhase::Starting {
                    doc_id: doc.document_id.clone(),
                    doc_title: doc.title.clone(),
                    port: 0,
                    read_only: ro,
                    network_policy: doc.network_policy.clone(),
                    stage: "Checking marimo runtime and launch policy…".into(),
                };
                st.session_handle = Some(ManagedMarimoHandle(Arc::clone(&slots)));
                rt_cx.notify();
                (st.session_gen, Arc::clone(&st.session_gen_atomic), ro, d)
            });
        scrub_clipboard_if_matching(prev_digest, &self.service, cx);

        let data_dir = self.service.data_dir();
        let svc_clip = self.service.clone();
        let doc_id = doc.document_id.clone();
        let profile = sess.security_profile;
        let offline = sess.offline_session_enforced;
        let expected_svc_gen = sess.service_generation;
        let expected_policy_epoch = sess.policy_epoch;
        let weak_rt = rt_ent.downgrade();
        let weak_ui = ui_ent.downgrade();
        let spawn_slots = Arc::clone(&slots);
        let data_dir_spawn = data_dir.clone();

        let task = cx.spawn(async move |weak, cx| {
            let finish_startup = |phase, cx: &mut AsyncApp| {
                update_marimo_session(&weak_rt, captured_gen, cx, |st| {
                    st.session_handle = None;
                    st.session_token = None;
                    st.session_phase = phase;
                    true
                })
            };
            let spawned = cx
                .background_spawn(async move {
                    spawn_managed_marimo_blocking(
                        &data_dir_spawn,
                        &doc,
                        profile,
                        offline,
                        read_only,
                        &spawn_slots,
                    )
                })
                .await;
            let SpawnedMarimo {
                stdout,
                stderr,
                port,
                pid,
                doc_title,
                binary_label,
                network_policy: net_policy,
                token,
            } = match spawned {
                Ok(spawned) => spawned,
                Err(reason) => {
                    finish_startup(MarimoSessionPhase::Failed { reason }, cx);
                    return;
                }
            };
            let tok_out = EphemeralSessionToken(token.as_str().to_owned());
            let tok_err = EphemeralSessionToken(token.as_str().to_owned());

            let posture_ok = |policy: &NotebookNetworkPolicy, cx: &mut AsyncApp| -> bool {
                !cancel.load(Ordering::Acquire)
                    && weak
                        .read_with(cx, |this, cx| {
                            let live = this.session.read(cx);
                            !live.locked
                                && live.service_generation == expected_svc_gen
                                && live.policy_epoch == expected_policy_epoch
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
                    && weak_ui.upgrade().is_some()
            };
            let abort_spawned = |cx: &mut AsyncApp| {
                let (child, job) = slots.take_for_shutdown();
                terminate_child_async(child, job);
                finish_startup(MarimoSessionPhase::Idle, cx)
            };

            let still_ok = posture_ok(&net_policy, cx)
                && update_marimo_session(&weak_rt, captured_gen, cx, |st| {
                    if st.session_handle.is_none() {
                        return false;
                    }
                    st.session_token = Some(token);
                    st.session_phase = MarimoSessionPhase::Starting {
                        doc_id: doc_id.clone(),
                        doc_title: doc_title.clone(),
                        port,
                        read_only,
                        network_policy: net_policy.clone(),
                        stage: format!("Waiting for http://127.0.0.1:{port}/health…"),
                    };
                    true
                });

            if !still_ok {
                abort_spawned(cx);
                return;
            }

            let (log_tx, log_rx) = smol::channel::bounded::<String>(256);
            if let Some(out) = stdout {
                spawn_log_reader(Box::new(out), "", tok_out, cancel.clone(), log_tx.clone());
            }
            if let Some(err) = stderr {
                spawn_log_reader(Box::new(err), "[err] ", tok_err, cancel.clone(), log_tx);
            }

            let poll_session = async |check_health: bool, cx: &mut AsyncApp| {
                if cancel.load(Ordering::Acquire) {
                    return None;
                }
                let slots = Arc::clone(&slots);
                let result = cx
                    .background_spawn(async move {
                        let exited = {
                            let mut guard = slots.child.lock().unwrap_or_else(|e| e.into_inner());
                            let status = guard.as_mut().and_then(|c| c.try_wait().ok().flatten());
                            if status.is_some() {
                                *guard = None;
                            }
                            status
                        };
                        let healthy =
                            check_health && exited.is_none() && probe_loopback_marimo_ready(port);
                        (exited, healthy)
                    })
                    .await;
                (!cancel.load(Ordering::Acquire)).then_some(result)
            };
            let wait_for_logs = async |attempts: usize, cx: &mut AsyncApp| {
                for _ in 0..attempts {
                    if log_rx.is_closed() || cancel.load(Ordering::Acquire) {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(15))
                        .await;
                }
            };
            let deadline = Instant::now() + MARIMO_START_TIMEOUT;
            loop {
                if Instant::now() >= deadline {
                    let reason = format!(
                        "Timed out waiting for http://127.0.0.1:{port}/health after {} s.",
                        MARIMO_START_TIMEOUT.as_secs()
                    );
                    finish_startup(MarimoSessionPhase::Failed { reason }, cx);
                    return;
                }
                let Some((exited, healthy)) = poll_session(true, cx).await else {
                    return;
                };
                update_marimo_session(&weak_rt, captured_gen, cx, |st| drain_log_rx(st, &log_rx));
                if let Some(code) = exited {
                    wait_for_logs(10, cx).await;
                    update_marimo_session(&weak_rt, captured_gen, cx, |st| {
                        drain_log_rx(st, &log_rx);
                        st.session_handle = None;
                        st.session_token = None;
                        st.session_phase = st.exit_failure("before becoming ready", code);
                        true
                    });
                    return;
                }
                if healthy {
                    break;
                }
                cx.background_executor().timer(MARIMO_POLL_INTERVAL).await;
            }

            if !posture_ok(&net_policy, cx) {
                abort_spawned(cx);
                return;
            }
            let dd_rec = data_dir.clone();
            let did_rec = doc_id.clone();
            let cancel_rec = Arc::clone(&cancel);
            cx.background_spawn(async move {
                let mut records = notebook_session_records();
                if !cancel_rec.load(Ordering::Acquire)
                    && records
                        .get(&did_rec)
                        .is_none_or(|&prev| prev < captured_gen)
                    && let Ok(mut svc) = NotebookService::open_live(&dd_rec)
                    && svc
                        .record_local_session_started(&did_rec, profile, offline)
                        .is_ok()
                {
                    records.insert(did_rec, captured_gen);
                }
            })
            .await;
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let started_at = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
            let became_running = posture_ok(&net_policy, cx)
                && update_marimo_session(&weak_rt, captured_gen, cx, |st| {
                    if st.session_handle.is_none() {
                        return false;
                    }
                    drain_log_rx(st, &log_rx);
                    st.session_phase = MarimoSessionPhase::Running {
                        doc_id: doc_id.clone(),
                        doc_title: doc_title.clone(),
                        port,
                        pid,
                        read_only,
                        network_policy: net_policy,
                        started_at,
                        binary_label,
                    };
                    st.session_notice = Some(format!(
                        "http://127.0.0.1:{port}/ responded to the HTTP readiness check. \
                         The session token stays in memory."
                    ));
                    true
                });
            let interrupt_session = async |cx: &mut AsyncApp| {
                if session_gen_atomic.load(Ordering::Acquire) != captured_gen {
                    return;
                }
                let dir = data_dir.clone();
                let id = doc_id.clone();
                let generation = Arc::clone(&session_gen_atomic);
                cx.background_spawn(async move {
                    if generation.load(Ordering::Acquire) == captured_gen {
                        interrupt_notebook_session(&dir, &id, captured_gen);
                    }
                })
                .await;
            };
            if !became_running {
                let was_cancelled = cancel.load(Ordering::Acquire);
                let owned = abort_spawned(cx);
                if owned && !was_cancelled {
                    interrupt_session(cx).await;
                }
                return;
            }

            loop {
                cx.background_executor()
                    .timer(MARIMO_MONITOR_INTERVAL)
                    .await;
                let Some((exited, _)) = poll_session(false, cx).await else {
                    return;
                };
                if exited.is_some() {
                    wait_for_logs(8, cx).await;
                }
                let mut exit_digest = None;
                let mut should_interrupt = false;
                let keep_going = weak_rt
                    .update(cx, |st, rt_cx| {
                        if st.session_gen != captured_gen {
                            return false;
                        }
                        let notify = drain_log_rx(st, &log_rx);
                        if let Some(status) = exited {
                            // Capture `!cancel` before dropping `session_handle`, whose `Drop`
                            // impl calls `take_for_shutdown()` and sets `cancel = true`.
                            should_interrupt = !cancel.load(Ordering::Acquire);
                            st.session_handle = None;
                            st.session_token = None;
                            st.token_copied_at = None;
                            exit_digest = st.take_clipboard_digest(None);
                            if status.success() {
                                st.session_phase = MarimoSessionPhase::Idle;
                                st.session_notice = Some(format!(
                                    "marimo session for '{doc_title}' exited cleanly."
                                ));
                            } else {
                                st.session_phase = st.exit_failure("unexpectedly", status);
                            }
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
                    cx.update(|cx| scrub_clipboard_if_matching(exit_digest.take(), &svc_clip, cx));
                }
                if !keep_going {
                    if exited.is_some() && should_interrupt {
                        interrupt_session(cx).await;
                    }
                    return;
                }
            }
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
        cx.background_spawn(async move {
            interrupt_notebook_session(&data_dir, &doc_id, generation);
        })
        .detach();
    }

    fn stop_managed_marimo_session(&self, notice: &str, cx: &mut Context<Self>) {
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let (stopped, stopped_doc, child, job, digest) = rt_ent.update(cx, |st, rt_cx| {
            let res = st.take_session_for_shutdown(Some(notice.into()));
            if res.0 {
                rt_cx.notify();
            }
            res
        });
        terminate_child_async(child, job);
        scrub_clipboard_if_matching(digest, &self.service, cx);
        if stopped && let Some(doc_id) = stopped_doc {
            self.record_notebook_interrupt_bg(doc_id, cx);
        }
        cx.notify();
    }

    fn open_managed_marimo_session(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.service.is_fixture_mode() {
            return;
        }
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let (port, expected_gen) = {
            let st = rt_ent.read(cx);
            let MarimoSessionPhase::Running { port, .. } = &st.session_phase else {
                return;
            };
            (*port, st.session_gen)
        };
        let expected_svc_gen = self.session.read(cx).service_generation;
        let weak_rt = rt_ent.downgrade();
        cx.spawn(async move |weak, cx| {
            let healthy = cx.background_spawn(async move { probe_loopback_marimo_ready(port) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !this.notebook_session_current(expected_svc_gen, cx) {
                    return;
                }
                let url = format!("http://127.0.0.1:{port}/");
                let should_open = weak_rt.update(cx, |st, rt_cx| {
                    if st.session_gen != expected_gen {
                        return false;
                    }
                    st.session_notice = Some(if healthy {
                        format!(
                            "Opened {url} in your default browser. Click Copy Token if prompted \
                             for the session password (never persisted or added to URL history)."
                        )
                    } else {
                        format!("Did not open {url}: loopback server did not respond to health check.")
                    });
                    rt_cx.notify();
                    healthy
                }).unwrap_or(false);
                if should_open {
                    cx.open_url(&url);
                }
            });
        })
        .detach();
    }

    fn copy_managed_session_token(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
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
            st.token_copied_at = Some(chrono::Utc::now().format("%H:%M:%S UTC").to_string());
            rt_cx.notify();
            (Some(val), st.token_clipboard_seq)
        });
        let Some(secret) = tok else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(secret));
        let _ = self
            .service
            .set_owned_clipboard_secret(Some(OWNED_CLIPBOARD_MARKER.to_owned()));
        let weak_rt = rt_ent.downgrade();
        let svc_clip = self.service.clone();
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
            return self.notebook_error("External browser launch and loopback probing are disabled in offline fixture mode.", cx);
        }
        if self.session.read(cx).locked {
            return self
                .notebook_error("Unlock Cloak before opening a local notebook session.", cx);
        }
        let ui_ent = local_ui_entity(&self.window_id, cx);
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let launch_error = |message, cx: &mut Context<Self>| {
            self.update_local_ui(cx, |s| {
                s.notebook_launch_notice = None;
                s.notebook_error_notice = Some(message);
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
        let rt_ent = notebook_rt_entity(&self.window_id, cx);
        let rt = rt_ent.read(cx);
        if rt.running_port_for(&doc.document_id).is_some() {
            return self.open_managed_marimo_session(cx);
        }
        let cfg_port = configured_marimo_loopback_port();
        if rt.active_port() == Some(cfg_port) {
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
                if let Some(url) = open_url {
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
        let fixture = self.service.is_fixture_mode();
        let is_normal = mode == BreakUiMode::Normal;
        let live = !locked && !fixture && is_normal;
        let install_busy = rt.install_busy();
        let needs_install = live && rt.probe_loaded && rt.probe.marimo_bin.is_none();
        let blocked = marimo_install_blocker(self.session.read(cx), &rt.probe);
        let runtime_summary = if fixture {
            "Offline fixture mode — live binary & loopback port probing disabled.".to_owned()
        } else if !is_normal {
            "BreakUI preview mode — live binary & loopback port probing disabled.".to_owned()
        } else if locked {
            "Locked — unlock Cloak to check local marimo runtime.".to_owned()
        } else if rt.probe_busy {
            "Checking Cloak packs, venv, and PATH off the UI thread…".to_owned()
        } else if let Some(bin) = &rt.probe.marimo_bin {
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
                middle_truncate(&bin.display().to_string(), 58),
                rt.probe.checked_at_utc
            )
        } else if rt.probe_loaded {
            blocked.clone().unwrap_or_else(|| {
                let tool = pick(rt.probe.uv_bin.is_some(), "uv", "Python");
                format!("Cloak will use {tool} to install marimo in an isolated environment.")
            })
        } else {
            "Runtime check queued…".to_owned()
        };

        let (pill_lbl, pill_tone, detail_line) = match &rt.session_phase {
            MarimoSessionPhase::Idle => (
                "Stopped",
                NoticeTone::Neutral,
                "No managed loopback session running. Select a saved Local Python notebook and \
                 click Start Session."
                    .to_owned(),
            ),
            MarimoSessionPhase::Starting {
                doc_title,
                read_only,
                stage,
                ..
            } => (
                "Starting…",
                NoticeTone::InfoBlue,
                format!(
                    "'{doc_title}' ({}) · {stage}",
                    pick(*read_only, "Run", "Edit")
                ),
            ),
            MarimoSessionPhase::Running {
                doc_title,
                port,
                pid,
                read_only,
                started_at,
                binary_label,
                ..
            } => (
                "Running",
                NoticeTone::LiveGreen,
                format!(
                    "'{doc_title}' · {} · http://127.0.0.1:{port}/ · PID {pid} · started \
                     {started_at} · {binary_label}",
                    pick(*read_only, "Run (read-only)", "Edit"),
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
        let modes = [
            ("nb-session-mode-edit", "Edit", false),
            ("nb-session-mode-run", "Run (Read-Only)", true),
        ];
        let mode_toggle = h_flex()
            .gap_1()
            .children(modes.map(|(id, label, read_only)| {
                let active = rt.session_read_only == read_only;
                btn(
                    id,
                    label,
                    if active { Btn::Primary } else { Btn::Ghost },
                    mode_locked,
                    cx.listener(move |this, _, _, cx| {
                        notebook_rt_entity(&this.window_id, cx).update(cx, |s, cx| {
                            s.session_read_only = read_only;
                            cx.notify();
                        });
                    }),
                )
            }));

        let actions = row_wrap()
            .child(mode_toggle)
            .child(btn(
                "nb-session-start-btn",
                "Start Session",
                Btn::Primary,
                !can_start,
                cx.listener(|this, _, _, cx| this.start_managed_marimo_session(cx)),
            ))
            .when(mode_locked, |bar| {
                bar.child(act_btn(
                    "nb-session-stop-btn",
                    "Stop Session",
                    Btn::Danger,
                    cx.listener(|this, _, _, cx| {
                        this.stop_managed_marimo_session("Stopped managed marimo session.", cx)
                    }),
                ))
            })
            .when(is_running, |bar| {
                let copy_lbl = match &rt.token_copied_at {
                    Some(ts) => format!("Copy Token (copied {ts})"),
                    None => "Copy Token".to_owned(),
                };
                bar.child(btn(
                    "nb-session-open-btn",
                    "Open Session",
                    Btn::Primary,
                    locked,
                    cx.listener(|this, _, _, cx| this.open_managed_marimo_session(cx)),
                ))
                .child(btn(
                    "nb-session-copy-token-btn",
                    copy_lbl,
                    Btn::Ghost,
                    locked || rt.session_token.is_none(),
                    cx.listener(|this, _, _, cx| this.copy_managed_session_token(cx)),
                ))
            })
            .child(btn(
                "nb-runtime-recheck-btn",
                "Recheck Runtime",
                Btn::Ghost,
                !live || rt.probe_busy || install_busy,
                cx.listener(|this, _, _, cx| this.refresh_notebook_runtime_probe(true, cx)),
            ));

        let heading = row_wrap()
            .gap_2()
            .child(section_heading_xs(
                "Managed Loopback marimo Session (127.0.0.1)",
            ))
            .child(status_pill(pill_lbl, pill_tone, cx));
        let mut card = card_box("notebooks-managed-session-card", cx)
            .child(wrap_bar().justify_between().child(heading).child(actions))
            .child(quiet_value(detail_line, cx))
            .child(selectable_mono(
                "nb-runtime-probe-summary",
                runtime_summary,
                cx,
            ))
            .when_some(rt.session_notice.clone(), |card, note| {
                card.child(banner(NoticeTone::InfoBlue, "Session Status", note, cx))
            });

        if needs_install {
            let generation = rt.install_gen;
            let copy = |text: String, notice: &'static str| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.session.read(cx).locked
                        || this.service.is_fixture_mode()
                        || this.is_any_break_ui_active(cx)
                    {
                        return;
                    }
                    notebook_rt_entity(&this.window_id, cx).update(cx, |st, cx| {
                        if st.install_gen == generation && st.probe.marimo_bin.is_none() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            st.install_notice = Some(notice.into());
                            cx.notify();
                        }
                    });
                })
            };
            let command =
                marimo_install_command(rt.probe.uv_bin.is_some(), rt.probe.python_bin.is_some());
            let controls = row_wrap()
                .child(btn(
                    "nb-install-marimo",
                    format!("Install marimo {PINNED_MARIMO_VERSION}"),
                    Btn::Primary,
                    install_busy || blocked.is_some() || rt.probe_busy || mode_locked,
                    cx.listener(|this, _, _, cx| this.start_marimo_install(cx)),
                ))
                .child(act_btn(
                    "nb-copy-install-command",
                    "Copy Install Command",
                    Btn::Ghost,
                    copy(command, "Copied the marimo install command."),
                ))
                .when(install_busy, |row| {
                    row.child(act_btn(
                        "nb-cancel-install",
                        "Cancel Install",
                        Btn::Danger,
                        cx.listener(move |this, _, _, cx| {
                            notebook_rt_entity(&this.window_id, cx).update(cx, |st, cx| {
                                if st.install_gen == generation && st.install_busy() {
                                    st.cancel_install();
                                    st.install_notice = Some("Installation cancelled.".into());
                                    cx.notify();
                                }
                            });
                        }),
                    ))
                });
            let url = format!("https://pypi.org/project/marimo/{PINNED_MARIMO_VERSION}/");
            let s = self.session.read(cx);
            let source = Link::new("nb-marimo-source").text_xs().child(url.clone());
            card = card.child(controls).child(
                if s.offline_session_enforced || s.security_profile != SecurityProfile::PrivateCloud
                {
                    source.on_click(copy(url, "Copied the marimo package URL."))
                } else {
                    source.href(url)
                },
            );
            card = match &rt.install_phase {
                MarimoInstallPhase::Installing { stage } => card.child(banner(
                    NoticeTone::InfoBlue,
                    "Installing marimo",
                    stage.clone(),
                    cx,
                )),
                MarimoInstallPhase::Failed { reason } => card.child(banner(
                    NoticeTone::ErrorRed,
                    "Installation stopped",
                    reason.clone(),
                    cx,
                )),
                MarimoInstallPhase::Idle => card,
            };
        }
        if live && let Some(note) = &rt.install_notice {
            let dismiss = act_btn(
                "nb-dismiss-install-notice",
                "Dismiss",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    notebook_rt_entity(&this.window_id, cx).update(cx, |st, cx| {
                        st.install_notice = None;
                        cx.notify();
                    });
                }),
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
                v_flex()
                    .id("nb-session-log-tail-box")
                    .w_full()
                    .min_w_0()
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(8.))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(quiet_value(
                        "Live stdout / stderr (session token redacted)",
                        cx,
                    ))
                    .child(selectable_mono("nb-session-log-tail", tail, cx)),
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
        let active_cid = rt.editing_cell(&doc.document_id);
        let rev = doc.local_document_revision;
        let open_cell = |cell_id: String, code: String| {
            let doc_id = doc.document_id.clone();
            cx.listener(move |this, _, w, cx| {
                this.open_inline_cell_editor(
                    doc_id.clone(),
                    cell_id.clone(),
                    code.clone(),
                    rev,
                    w,
                    cx,
                );
            })
        };
        let chips = row_wrap()
            .children(doc.cells.iter().enumerate().map(|(ix, cell)| {
                choice_btn(
                    format!("nb-edit-cell-chip-{ix}"),
                    format!("{} · {}", cell.cell_id, end_truncate(&cell.name, 20)),
                    active_cid == Some(cell.cell_id.as_str()),
                    open_cell(cell.cell_id.clone(), cell.code.clone()),
                )
            }))
            .child(btn(
                "nb-edit-cell-new-btn",
                "+ New Cell",
                Btn::Ghost,
                edit_disabled,
                open_cell(next_new_cell_id(doc), "# New Python cell\n".into()),
            ));

        let mut card = card_box("nb-inline-cell-editor-card", cx)
            .child(section_heading_xs(format!(
                "Inline Cell Editor · {} ({})",
                doc.title,
                human_plural(doc.cells.len(), "cell", "cells")
            )))
            .child(quiet_value(
                "Select a cell to edit inline, stage a diff for review, or save directly to disk.",
                cx,
            ))
            .child(chips);

        if let (Some(cid), Some(ta)) = (active_cid, rt.edit_cell_textarea.as_ref()) {
            let rev = rt.edit_base_revision.unwrap_or(rev);
            let saves = [
                ("nb-edit-cell-stage-btn", "Stage Edit in Diff", false),
                ("nb-edit-cell-save-btn", "Save Cell to Disk", true),
            ];
            let acts = row_wrap()
                .children(saves.map(|(id, label, commit)| {
                    let did = doc.document_id.clone();
                    btn(
                        id,
                        label,
                        if commit { Btn::Primary } else { Btn::Ghost },
                        edit_disabled,
                        cx.listener(move |this, _, _, cx| {
                            this.save_inline_cell_edit(did.clone(), rev, commit, cx)
                        }),
                    )
                }))
                .child(act_btn(
                    "nb-edit-cell-close-btn",
                    "Close Editor",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        notebook_rt_entity(&this.window_id, cx).update(cx, |s, cx| {
                            s.stash_active_editor_draft(cx);
                            s.clear_editor();
                            cx.notify();
                        });
                    }),
                ));
            card = card
                .child(
                    wrap_bar()
                        .justify_between()
                        .child(quiet_value(format!("Editing {cid} (rev {rev})"), cx))
                        .child(acts),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(Textarea::new(ta).h(px(160.)).disabled(locked)),
                );
            if let Some(status) = &rt.edit_status {
                card = card.child(quiet_value(status.clone(), cx));
            }
        }
        card
    }

    fn render_selected_notebook_panel(
        &self,
        doc: &NotebookDocument,
        locked: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let rev = doc.local_document_revision;
        let disabled = locked || self.is_any_break_ui_active(cx);
        let rts = [
            (
                NotebookRuntimeKind::LocalPython,
                NotebookTrustLevel::LocalTrusted,
            ),
            (NotebookRuntimeKind::SealedVm, NotebookTrustLevel::Sealed),
            (NotebookRuntimeKind::Wasm, NotebookTrustLevel::Wasm),
        ];
        let rt_btns = row_wrap().children(rts.into_iter().enumerate().map(|(ix, (rk, trust))| {
            let id_c = doc.document_id.clone();
            let active = doc.runtime_kind == rk && trust_allows_runtime(doc.trust_state, rk);
            choice_btn(
                format!("nb-runtime-opt-{ix}"),
                runtime_kind_label(rk),
                active,
                cx.listener(move |this, _, _, cx| {
                    this.update_selected_notebook_runtime(id_c.clone(), rev, rk, trust, cx)
                }),
            )
        }));
        let mut rows = vec![
            selectable_row(
                "nb-selected-source-meta",
                "Saved Source Path & SHA-256",
                format!(
                    "{}\nsha256:{}",
                    doc.source_path.display(),
                    doc.source_sha256
                ),
                true,
                quiet_value(format!("rev {rev}"), cx),
                cx,
            ),
            row_sub(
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
            let review = |id: &'static str, label: &str, proposal: Option<&str>, commit| {
                let did = doc.document_id.clone();
                let pid = proposal.map(str::to_owned);
                btn(
                    id,
                    label.to_owned(),
                    if commit && pid.is_some() {
                        Btn::Primary
                    } else {
                        Btn::Ghost
                    },
                    disabled,
                    cx.listener(move |this, _, _, cx| {
                        this.resolve_notebook_proposal(did.clone(), rev, pid.clone(), commit, cx)
                    }),
                )
            };
            let first = Some(prop.proposal_id.as_str());
            let acts = row_wrap()
                .child(review("nb-commit-proposal-btn", "Commit Edit", first, true))
                .child(review("nb-dismiss-proposal-btn", "Dismiss", first, false))
                .when(pending_count > 1, |row| {
                    let label = format!("Commit All ({pending_count})");
                    row.child(review("nb-commit-all", &label, None, true))
                        .child(review("nb-dismiss-all", "Dismiss All", None, false))
                });
            rows.push(row_sub(
                format!(
                    "Pending Cell Edit · {} ({})",
                    prop.cell_id, prop.proposed_by
                ),
                prop.rationale.clone(),
                acts,
                cx,
            ));
        }
        let formats = [
            ("nb-export-py", "Script (.py)", MarimoExportFormat::Script),
            (
                "nb-export-md",
                "Markdown (.md)",
                MarimoExportFormat::Markdown,
            ),
            (
                "nb-export-wasm",
                "Offline WASM HTML",
                MarimoExportFormat::WasmHtml,
            ),
        ];
        let exports = row_wrap().children(formats.map(|(id, label, format)| {
            let doc_id = doc.document_id.clone();
            btn(
                id,
                label,
                Btn::Ghost,
                disabled,
                cx.listener(move |this, _, _, cx| {
                    this.export_notebook(doc_id.clone(), rev, format, cx)
                }),
            )
        }));
        rows.push(row_sub(
            "Export Notebook",
            "Exports the saved version. Offline HTML checks WASM compatibility and shows the source without running cells.",
            exports,
            cx,
        ));
        grouped_rows("notebooks-selected-meta-group", rows, cx)
    }

    pub(crate) fn render_local_notebooks_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_content_tools_observers(cx);
        self.ensure_notebook_runtime_observers(cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let mode = self.break_ui_mode(cx);
        let sess_snap = self.session.read(cx).clone();
        let locked = sess_snap.locked;
        let is_normal = mode == BreakUiMode::Normal;
        let editor_active = is_normal && !locked && self.active_sphere == CloakSphere::Local;
        self.sync_notebook_rt_posture(&sess_snap, mode, cx);
        if is_normal {
            self.sync_notebooks_readonly(false, cx);
            if !locked && !self.service.is_fixture_mode() {
                self.refresh_notebook_runtime_probe(false, cx);
            }
        }
        let diff_state = ui_ent.update(cx, |st, cx| st.ensure_notebook_diff(cx));
        let hdr_actions = row_wrap()
            .child(v_btn(
                "notebook-reload-btn",
                "Reload Library",
                Btn::Ghost,
                locked,
                |this, cx| this.sync_notebooks_readonly(true, cx),
                cx,
            ))
            .child(v_btn(
                "notebook-create-template-btn",
                "Save Template to Library",
                Btn::Ghost,
                locked,
                |this, cx| this.create_notebook_from_selected_template(cx),
                cx,
            ))
            .child(v_primary(
                "notebook-launch-external-btn",
                "Open in External Browser",
                locked,
                |this, cx| this.open_notebook_in_external_browser_checked(cx),
                cx,
            ))
            .into_any_element();

        let import_actions = btn_pair(
            btn(
                "notebook-browse-btn",
                "Browse Notebook (.py / .ipynb)…",
                Btn::Ghost,
                locked || !is_normal,
                cx.listener(|this, _, w, cx| this.browse_notebook_file(w, cx)),
            ),
            v_btn(
                "notebook-import-btn",
                "Import .ipynb / .py",
                Btn::Ghost,
                locked,
                |this, cx| this.import_notebook_from_input(cx),
                cx,
            ),
        );

        let runtime = notebook_rt_entity(&self.window_id, cx);
        let runtime = runtime.read(cx);
        let state = ui_ent.read(cx);
        let (saved_docs, sel_doc) = match &state.notebook_library_snapshot {
            Some(library) if mode != BreakUiMode::Empty => {
                (library.notebooks.as_slice(), state.selected_notebook_doc())
            }
            _ => (&[][..], None),
        };
        let sel_tpl = state.notebook_selected_id.as_str();
        let session_card = self.render_managed_session_card(runtime, sel_doc, locked, mode, cx);
        let cell_editor = sel_doc
            .filter(|_| editor_active)
            .map(|doc| self.render_inline_cell_editor(runtime, doc, locked, is_normal, cx));

        let modes = [
            (DiffMode::Unified, "nb-diff-unified", "Unified"),
            (DiffMode::Split, "nb-diff-split", "Split"),
        ];
        let diff_toggle = h_flex()
            .flex_shrink_0()
            .gap_1()
            .children(modes.map(|(mode, id, label)| {
                Self::diff_choice(
                    id,
                    label,
                    state.notebook_diff_mode == mode,
                    move |state| state.notebook_diff_mode = mode,
                    cx,
                )
            }))
            .into_any_element();
        let saved_list = if saved_docs.is_empty() {
            render_empty_state(
                "notebooks-saved-empty",
                "No saved local notebooks on disk yet",
                "Preview a template below and click Save Template to Library, or import an existing .ipynb / .py file.",
                None,
                cx,
            )
            .into_any_element()
        } else {
            let active_id = sel_doc.map(|doc| doc.document_id.as_str());
            let rows = saved_docs.iter().map(|doc| {
                let is_sel = active_id == Some(doc.document_id.as_str());
                let (did, rev) = (doc.document_id.clone(), doc.local_document_revision);
                let pend = doc.proposed_edits.iter().filter(|p| !p.committed).count();
                let p_tag = if pend > 0 {
                    format!(" · {} pending", human_plural(pend, "edit", "edits"))
                } else {
                    String::new()
                };
                let select = Self::diff_choice(
                    format!("nb-select-doc-{}", doc.document_id),
                    pick(is_sel, "Selected", "Inspect"),
                    is_sel,
                    move |state| {
                        state.notebook_selected_doc_id = Some(did.clone());
                        state.notebook_selected_revision = rev;
                    },
                    cx,
                );
                selectable_row(
                    format!("nb-doc-meta-{}", doc.document_id),
                    format!("{} (rev {rev}{p_tag})", doc.title),
                    format!(
                        "{} · {} · {} · {}",
                        doc.document_id,
                        notebook_trust_label(doc.trust_state),
                        runtime_kind_label(doc.runtime_kind),
                        human_plural(doc.cells.len(), "cell", "cells")
                    ),
                    true,
                    select,
                    cx,
                )
            });
            grouped_rows("notebooks-saved-group", rows, cx).into_any_element()
        };

        let win_hook_id = self.window_id.clone();
        let win_hook_svc = self.service.clone();
        local_page_shell("local-notebooks-page")
            .when(editor_active, |el| {
                el.child(window_mount_hook(move |window, cx| {
                    ensure_notebook_rt_window_bound(&win_hook_id, &win_hook_svc, window, cx);
                }))
            })
            .child(page_header(
                format!(
                    "Notebooks · marimo {PINNED_MARIMO_VERSION} (Python {PINNED_PYTHON_VERSION})"
                ),
                Some(INLINE_EXEC_HONESTY_NOTE.into()),
                Some(hdr_actions),
                cx,
            ))
            .child(banner(
                NoticeTone::Neutral,
                "External Browser Execution Boundary",
                MARIMO_SANDBOX_HONESTY_NOTICE,
                cx,
            ))
            .child(session_card)
            .when_some(state.notebook_error_notice.clone(), |el, msg| {
                el.child(bordered_alert_card(
                    None,
                    NoticeTone::SecurityOrange,
                    "Notebook Runtime / Action Notice",
                    "notebook-error-notice-text",
                    msg,
                    None,
                    cx,
                ))
            })
            .when_some(state.notebook_launch_notice.clone(), |el, msg| {
                el.child(bordered_alert_card(
                    None,
                    NoticeTone::InfoBlue,
                    "Notebook Library",
                    "notebook-library-notice-text",
                    msg,
                    None,
                    cx,
                ))
            })
            .child(input_bar(
                "notebook-import-path-input",
                state.notebook_import_path_input.as_ref(),
                import_actions,
            ))
            .child(section_sub(
                format!(
                    "Saved Local Notebooks ({})",
                    human_plural(saved_docs.len(), "notebook", "notebooks")
                ),
                "Read-only snapshot from NotebookService; zero fabricated notebooks when disk is empty.",
                cx,
            ))
            .child(saved_list)
            .when_some(sel_doc, |el, doc| {
                el.child(self.render_selected_notebook_panel(doc, locked, cx))
            })
            .when_some(cell_editor, |el, ed| el.child(ed))
            .child(section_sub(
                "Template Previews (Unsaved — Read-Only)",
                "Select a template to preview its real generated marimo source before saving to \
                 your library.",
                cx,
            ))
            .child(wrap_bar().gap_1p5().children(
                notebook_template_catalog().into_iter().map(|tpl| {
                    let slug = tpl.id.to_ascii_lowercase();
                    let active = sel_doc.is_none() && sel_tpl == slug;
                    Self::diff_choice(
                        format!("notebook-tpl-{slug}"),
                        tpl.title,
                        active,
                        move |state| {
                            state.notebook_selected_doc_id = None;
                            state.notebook_selected_id = slug.clone();
                        },
                        cx,
                    )
                }),
            ))
            .child(header_bar(
                if state.notebook_diff_label.is_empty() {
                    format!("Template Preview (unsaved) · {sel_tpl}.py")
                } else {
                    state.notebook_diff_label.clone()
                },
                Some(
                    "Authoritative marimo source & cell-edit diff powered by cloak_core::notebooks."
                        .into(),
                ),
                Some(diff_toggle),
                cx,
            ))
            .child(
                div()
                    .id("notebook-inline-diff-gutter")
                    .w_full()
                    .min_w_0()
                    .h(px(260.))
                    .rounded(px(10.))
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
                    ),
            )
    }
}
