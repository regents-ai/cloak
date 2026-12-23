//! Read-only host projections, single-owner instance lock, deep-link router,
//! tray/menu action model, update policy gate, redacted notifications, and OS RSS probe.
//!
//! Boundary invariant: `inspect_readonly_host_dir` NEVER creates directories, writes files,
//! quarantines host configs, touches keychains, or opens listeners on the inspected host dir.

use chrono::Utc;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::models::scan_all_installed_models;
use cloak_core::provider_catalog::SignedCatalog;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::CloakConfig;
use cloak_core::storage::{
    make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically,
};
use hex::FromHex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

static ACTIVATION_SPOOL_SEQ: AtomicU64 = AtomicU64::new(1);

pub const MAX_DEEP_LINK_BYTES: usize = 2048;
const MAX_ACTIVATION_IPC_BYTES: usize = 8192;
const MAX_PENDING_ACTIVATION_SIGNALS: usize = 512;
const ACTIVATION_SPOOL_BATCH_LIMIT: usize = 64;
const ACTIVATION_IPC_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum HostReadOnlyError {
    #[error("invalid deep link: {0}")]
    InvalidDeepLink(String),
    #[error("another Cloak desktop instance is already active (pid {owner_pid:?})")]
    AlreadyRunning { owner_pid: Option<u32> },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInventoryEntry {
    pub id: String,
    pub display_name: String,
    pub role_title: String,
    pub engine: String,
    pub installed: bool,
    pub installed_bytes: u64,
    pub total_bytes: u64,
    pub has_partials: bool,
    pub memory_gib_tenths: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackStatus {
    pub id: String,
    pub name: String,
    pub searchable: bool,
    pub active_level: u8,
    pub installed_files: usize,
    pub total_files: usize,
    pub installed_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSummary {
    pub id: String,
    pub display_name: String,
    pub model_count: usize,
    pub allowed_in_active_profile: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateChannelProjection {
    pub auto_check_enabled: bool,
    pub check_allowed: bool,
    pub requires_tor: bool,
    pub status_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOnlyHostSnapshot {
    pub host_dir_attached: bool,
    pub config_found: bool,
    pub read_only_enforced: bool,
    pub security_profile: SecurityProfile,
    pub effective_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub door_paused: bool,
    pub door_port: u16,
    pub default_model: String,
    pub quick_bar_shortcut: Option<String>,
    pub catalog_revision: String,
    pub provider_count: usize,
    pub catalog_model_count: usize,
    pub providers: Vec<ProviderSummary>,
    pub local_models: Vec<ModelInventoryEntry>,
    pub offline_packs: Vec<OfflinePackStatus>,
    pub update_channel: UpdateChannelProjection,
    pub redacted_diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayMenuAction {
    ShowChat,
    ShowLocal,
    ShowCloud,
    ShowApps,
    ShowPrivateFunds,
    ShowWork,
    ShowRegents,
    ShowSettings,
    TogglePause,
    LockNow,
    CheckUpdates,
    Quit,
}

impl TrayMenuAction {
    pub(crate) const ALL: [Self; 12] = [
        Self::ShowChat,
        Self::ShowLocal,
        Self::ShowCloud,
        Self::ShowApps,
        Self::ShowPrivateFunds,
        Self::ShowWork,
        Self::ShowRegents,
        Self::ShowSettings,
        Self::TogglePause,
        Self::LockNow,
        Self::CheckUpdates,
        Self::Quit,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayStatusProjection {
    pub profile_label: String,
    pub apps_paused: bool,
    pub locked: bool,
    pub pending_inbox_count: usize,
    pub installed_model_count: usize,
    pub installed_pack_count: usize,
    pub update_check_allowed: bool,
    pub available_actions: Vec<TrayMenuAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationIntent {
    pub id: String,
    pub category: String,
    pub title: String,
    pub body: String,
    pub suppressed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeepLinkAction {
    OpenSphere {
        sphere: String,
        sub_route: Option<String>,
    },
    OAuthCallbackRedacted {
        provider: String,
    },
}

/// In-memory-only OAuth PKCE callback parameters; redacts all query values in `fmt::Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthCallbackParams {
    provider: String,
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

macro_rules! opt_str_getters {
    ($($field:ident),+ $(,)?) => {
        $(
            pub fn $field(&self) -> Option<&str> {
                self.$field.as_deref()
            }
        )+
    };
}

impl OAuthCallbackParams {
    pub fn provider(&self) -> &str {
        &self.provider
    }
    opt_str_getters!(code, state, iss, error, error_description);

    #[cfg(feature = "pack-private-crypto")]
    pub(crate) fn from_loopback(provider: &str, code: String, state: String) -> Self {
        Self {
            provider: provider.to_ascii_lowercase(),
            code: Some(code),
            state: Some(state),
            iss: None,
            error: None,
            error_description: None,
        }
    }
}

impl fmt::Debug for OAuthCallbackParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut ds = f.debug_struct("OAuthCallbackParams");
        ds.field("provider", &self.provider);
        for (k, v) in [
            ("code", &self.code),
            ("state", &self.state),
            ("iss", &self.iss),
            ("error", &self.error),
            ("error_description", &self.error_description),
        ] {
            ds.field(k, &v.as_ref().map(|_| "[REDACTED]"));
        }
        ds.finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessMemorySample {
    pub phys_footprint_mib: Option<f64>,
    pub rss_mib: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationSignal {
    pub requested_url: Option<String>,
    pub requested_sphere: Option<String>,
    pub timestamp_rfc3339: String,
}

/// Exclusive non-blocking OS single-instance lock + owner-only IPC activation handoff.
pub struct SingleInstanceLock {
    lock_file: File,
    lock_dir: PathBuf,
    pid: u32,
    pending_signals: Arc<Mutex<VecDeque<ActivationSignal>>>,
    failed_spool_files: Mutex<BTreeSet<String>>,
    ipc_started: AtomicBool,
    ipc_shutdown: Arc<tokio::sync::Notify>,
    bound_socket_path: Mutex<Option<PathBuf>>,
}

impl SingleInstanceLock {
    pub fn acquire(lock_dir: &Path) -> Result<Self, HostReadOnlyError> {
        make_owner_only_dir(lock_dir)?;
        let path = lock_dir.join("cloak-desktop.instance.lock");
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)?;
        if file.try_lock().is_err() {
            let mut raw = String::new();
            let _ = file.seek(SeekFrom::Start(0));
            let _ = file.read_to_string(&mut raw);
            return Err(HostReadOnlyError::AlreadyRunning {
                owner_pid: raw.trim().parse().ok(),
            });
        }
        let _ = set_owner_only_file_permissions(&path);
        let pid = std::process::id();
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        writeln!(file, "{pid}")?;
        file.flush()?;
        #[cfg(unix)]
        activation_ipc::remove_stale_socket_if_present(lock_dir);
        Ok(Self {
            lock_file: file,
            lock_dir: lock_dir.to_path_buf(),
            pid,
            pending_signals: Arc::new(Mutex::new(VecDeque::new())),
            failed_spool_files: Mutex::new(BTreeSet::new()),
            ipc_started: AtomicBool::new(false),
            ipc_shutdown: Arc::new(tokio::sync::Notify::new()),
            bound_socket_path: Mutex::new(None),
        })
    }

    pub fn owner_pid(&self) -> u32 {
        self.pid
    }

    pub fn start_ipc_listener(
        &self,
        handle: &tokio::runtime::Handle,
        on_signal: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), HostReadOnlyError> {
        if self.ipc_started.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let preloaded = self.drain_spool_batch(ACTIVATION_SPOOL_BATCH_LIMIT);
        let bound = activation_ipc::start_listener(
            &self.lock_dir,
            handle,
            Arc::clone(&self.pending_signals),
            Arc::clone(&self.ipc_shutdown),
            Arc::clone(&on_signal),
        )
        .inspect_err(|_| self.ipc_started.store(false, Ordering::Release))?;
        if let Ok(mut slot) = self.bound_socket_path.lock() {
            *slot = bound;
        }
        if preloaded > 0 {
            on_signal();
        }
        Ok(())
    }

    fn pending_spool_files(&self) -> io::Result<impl Iterator<Item = (String, PathBuf)>> {
        let entries = fs::read_dir(&self.lock_dir)?;
        let failed = self
            .failed_spool_files
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        Ok(entries.flatten().filter_map(move |e| {
            let name = e.file_name().into_string().ok()?;
            let ok = name == "cloak-desktop.activate.json"
                || (name.starts_with("activate-") && name.ends_with(".json"));
            (ok && !failed.contains(&name)).then(|| (name, e.path()))
        }))
    }

    pub fn has_pending_activation_signals(&self) -> bool {
        self.pending_signals.lock().is_ok_and(|q| !q.is_empty())
            || self
                .pending_spool_files()
                .is_ok_and(|mut f| f.next().is_some())
    }

    fn drain_spool_batch(&self, max: usize) -> usize {
        let Ok(entries) = self.pending_spool_files() else {
            return 0;
        };
        let mut files: Vec<_> = entries.collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut added = 0;
        for (name, path) in files.into_iter().take(max) {
            match fs::read(&path).and_then(|b| fs::remove_file(&path).map(|()| b)) {
                Ok(b) => {
                    if let Ok(sig) = serde_json::from_slice(&b)
                        && enqueue_activation(&self.pending_signals, sig)
                    {
                        added += 1;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {
                    if let Ok(mut f) = self.failed_spool_files.lock() {
                        f.insert(name);
                    }
                }
            }
        }
        added
    }

    pub fn take_activation_signal(&self) -> Option<ActivationSignal> {
        let pop = || self.pending_signals.lock().ok()?.pop_front();
        pop().or_else(|| {
            (self.drain_spool_batch(ACTIVATION_SPOOL_BATCH_LIMIT) > 0)
                .then(pop)
                .flatten()
        })
    }

    pub fn post_activation_signal(
        lock_dir: &Path,
        requested_url: Option<String>,
        requested_sphere: Option<String>,
    ) -> Result<(), HostReadOnlyError> {
        let sig = ActivationSignal {
            requested_url,
            requested_sphere,
            timestamp_rfc3339: Utc::now().to_rfc3339(),
        };
        if activation_ipc::try_send(lock_dir, &sig)? {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&sig)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0u128, |d| d.as_nanos());
        let seq = ACTIVATION_SPOOL_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = lock_dir.join(format!(
            "activate-{ts:020}-{seq:08}-{:08}.json",
            std::process::id()
        ));
        write_owner_only_atomically(&path, &bytes)?;
        Ok(())
    }
}

impl Drop for SingleInstanceLock {
    fn drop(&mut self) {
        self.ipc_shutdown.notify_waiters();
        if let Ok(mut slot) = self.bound_socket_path.lock()
            && let Some(p) = slot.take()
        {
            let _ = fs::remove_file(p);
        }
        let _ = self.lock_file.unlock();
    }
}

fn enqueue_activation(q: &Mutex<VecDeque<ActivationSignal>>, sig: ActivationSignal) -> bool {
    if let Ok(mut pending) = q.lock()
        && pending.len() < MAX_PENDING_ACTIVATION_SIGNALS
    {
        pending.push_back(sig);
        true
    } else {
        false
    }
}

#[cfg(any(unix, windows))]
fn send_activation(mut stream: impl Read + Write, sig: &ActivationSignal) -> io::Result<bool> {
    use std::io::BufRead as _;

    let mut payload =
        serde_json::to_vec(sig).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    payload.push(b'\n');
    stream.write_all(&payload)?;
    stream.flush()?;
    let mut ack = String::new();
    io::BufReader::new(stream).read_line(&mut ack)?;
    match ack.trim() {
        "OK" => Ok(true),
        other => Err(io::Error::other(format!(
            "activation handoff rejected by running instance: {other}"
        ))),
    }
}

async fn serve_activation_connection<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    pending: Arc<Mutex<VecDeque<ActivationSignal>>>,
    on_signal: Arc<dyn Fn() + Send + Sync>,
) {
    let (rh, mut wh) = tokio::io::split(stream);
    let mut reader = BufReader::new(rh.take(MAX_ACTIVATION_IPC_BYTES as u64));
    let mut line = String::new();
    let sig = match tokio::time::timeout(ACTIVATION_IPC_TIMEOUT, reader.read_line(&mut line)).await
    {
        Ok(Ok(n)) if n > 0 && line.ends_with('\n') => serde_json::from_str(line.trim()).ok(),
        _ => None,
    };
    let reply: &[u8] = match sig.map(|s| enqueue_activation(&pending, s)) {
        Some(true) => {
            on_signal();
            b"OK\n"
        }
        Some(false) => b"BUSY\n",
        None => b"ERR\n",
    };
    let _ = tokio::time::timeout(ACTIVATION_IPC_TIMEOUT, wh.write_all(reply)).await;
    let _ = tokio::time::timeout(ACTIVATION_IPC_TIMEOUT, wh.flush()).await;
}

fn dir_fingerprint16(dir: &Path) -> String {
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    hex::encode(&Sha256::digest(canon.to_string_lossy().as_bytes())[..8])
}

#[cfg(unix)]
mod activation_ipc {
    use super::{
        ACTIVATION_IPC_TIMEOUT, ActivationSignal, Arc, Mutex, Path, PathBuf, VecDeque,
        dir_fingerprint16, fs, io, make_owner_only_dir, serve_activation_connection,
    };
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::io::{AsRawFd, RawFd};
    use std::os::unix::net::{UnixListener as StdUnixListener, UnixStream as StdUnixStream};
    use tokio::net::UnixListener;

    fn current_euid() -> u32 {
        unsafe { libc::geteuid() }
    }

    pub(super) fn socket_path(lock_dir: &Path) -> PathBuf {
        let canon = fs::canonicalize(lock_dir).unwrap_or_else(|_| lock_dir.to_path_buf());
        let direct = canon.join("activate.sock");
        // Keep `sun_path` safely below macOS's 104-byte `sockaddr_un` limit including `.tmp.<pid>`.
        if direct.as_os_str().len() <= 76 {
            return direct;
        }
        std::env::temp_dir()
            .join(format!("cloak-act-{}", current_euid()))
            .join(format!("a-{}.sock", dir_fingerprint16(&canon)))
    }

    pub(super) fn remove_stale_socket_if_present(lock_dir: &Path) {
        let p = socket_path(lock_dir);
        if let Ok(m) = fs::symlink_metadata(&p)
            && !m.file_type().is_symlink()
            && m.uid() == current_euid()
        {
            let _ = fs::remove_file(&p);
        }
    }

    fn peer_uid(fd: RawFd) -> Option<io::Result<u32>> {
        #[cfg(target_os = "linux")]
        {
            let mut c = libc::ucred {
                pid: 0,
                uid: u32::MAX,
                gid: u32::MAX,
            };
            let mut len = size_of::<libc::ucred>() as libc::socklen_t;
            let rc = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut c as *mut libc::ucred).cast(),
                    &mut len,
                )
            };
            Some(if rc == 0 {
                Ok(c.uid)
            } else {
                Err(io::Error::last_os_error())
            })
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "ios"
        ))]
        {
            let (mut uid, mut gid) = (u32::MAX, u32::MAX);
            let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
            Some(if rc == 0 {
                Ok(uid)
            } else {
                Err(io::Error::last_os_error())
            })
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "ios",
        )))]
        {
            let _ = fd;
            None
        }
    }

    fn verify_peer_uid(stream: &StdUnixStream, expected: u32) -> io::Result<()> {
        if let Some(res) = peer_uid(stream.as_raw_fd())
            && res? != expected
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "activation socket answered by another user account",
            ));
        }
        Ok(())
    }

    pub(super) fn try_send(lock_dir: &Path, sig: &ActivationSignal) -> io::Result<bool> {
        let path = socket_path(lock_dir);
        let expected = current_euid();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        if meta.file_type().is_symlink() || meta.uid() != expected {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "activation socket is not owned by this account",
            ));
        }
        let s = StdUnixStream::connect(&path)?;
        s.set_read_timeout(Some(ACTIVATION_IPC_TIMEOUT))?;
        s.set_write_timeout(Some(ACTIVATION_IPC_TIMEOUT))?;
        verify_peer_uid(&s, expected)?;
        super::send_activation(s, sig)
    }

    pub(super) fn start_listener(
        lock_dir: &Path,
        handle: &tokio::runtime::Handle,
        pending: Arc<Mutex<VecDeque<ActivationSignal>>>,
        shutdown: Arc<tokio::sync::Notify>,
        on_signal: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Option<PathBuf>> {
        let expected = current_euid();
        let path = socket_path(lock_dir);
        if let Some(p) = path.parent()
            && !p.as_os_str().is_empty()
        {
            make_owner_only_dir(p)?;
        }
        let _ = fs::remove_file(&path);
        let tmp = path.with_extension(format!("sock.tmp.{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let std_l = StdUnixListener::bind(&tmp)?;
        if let Err(e) = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .and_then(|()| fs::rename(&tmp, &path))
        {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        std_l.set_nonblocking(true)?;
        let _enter = handle.enter();
        let listener = UnixListener::from_std(std_l)?;
        handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.notified() => break,
                    acc = listener.accept() => {
                        if let Ok((s, _)) = acc && s.peer_cred().is_ok_and(|c| c.uid() == expected) {
                            tokio::spawn(serve_activation_connection(s, Arc::clone(&pending), Arc::clone(&on_signal)));
                        }
                    }
                }
            }
        });
        Ok(Some(path))
    }
}

#[cfg(windows)]
mod activation_ipc {
    use super::{
        ActivationSignal, Arc, Mutex, Path, PathBuf, VecDeque, dir_fingerprint16, io,
        serve_activation_connection,
    };
    use std::ffi::c_void;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::ptr;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, LocalFree},
        Security::Authorization::{
            ConvertSidToStringSidA, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        Security::{
            EqualSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
            TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        System::Pipes::GetNamedPipeServerProcessId,
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    };

    fn win_ok(rc: i32) -> io::Result<()> {
        if rc == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct OwnerOnly(PSECURITY_DESCRIPTOR);
    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }

    struct ProcessUser(Vec<usize>);
    impl ProcessUser {
        fn sid(&self) -> PSID {
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
    }

    fn process_user(process: HANDLE) -> io::Result<ProcessUser> {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            win_ok(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
            let _g = HandleGuard(token);
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
            if needed == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
            win_ok(GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            ))?;
            Ok(ProcessUser(buf))
        }
    }

    fn current_user_sid() -> io::Result<String> {
        let user = process_user(unsafe { GetCurrentProcess() })?;
        unsafe {
            let mut text = ptr::null_mut();
            win_ok(ConvertSidToStringSidA(user.sid(), &mut text))?;
            let sid = std::ffi::CStr::from_ptr(text.cast())
                .to_string_lossy()
                .into_owned();
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    fn runs_as_this_account(pid: u32) -> io::Result<bool> {
        let this = process_user(unsafe { GetCurrentProcess() })?;
        let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if proc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _g = HandleGuard(proc);
        Ok(unsafe { EqualSid(this.sid(), process_user(proc)?.sid()) } != 0)
    }

    fn pipe_name(lock_dir: &Path, sid: &str) -> String {
        format!(
            r"\\.\pipe\sh.regents.cloak.desktop.activate.{sid}.{}",
            dir_fingerprint16(lock_dir)
        )
    }

    fn create_pipe(name: &str, sid: &str, first: bool) -> io::Result<NamedPipeServer> {
        let text: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        win_ok(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        })?;
        let _owned = OwnerOnly(sd);
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    name,
                    (&mut attrs as *mut SECURITY_ATTRIBUTES).cast::<c_void>(),
                )
        }
    }

    pub(super) fn try_send(lock_dir: &Path, sig: &ActivationSignal) -> io::Result<bool> {
        let sid = current_user_sid()?;
        let pipe = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe_name(lock_dir, &sid))
        {
            Ok(p) => p,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let mut pid = 0u32;
        win_ok(unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) })?;
        if !runs_as_this_account(pid)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "activation pipe answered by another user account",
            ));
        }
        super::send_activation(pipe, sig)
    }

    pub(super) fn start_listener(
        lock_dir: &Path,
        handle: &tokio::runtime::Handle,
        pending: Arc<Mutex<VecDeque<ActivationSignal>>>,
        shutdown: Arc<tokio::sync::Notify>,
        on_signal: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Option<PathBuf>> {
        let sid = current_user_sid()?;
        let name = pipe_name(lock_dir, &sid);
        let _enter = handle.enter();
        let mut waiting = create_pipe(&name, &sid, true)?;
        handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.notified() => break,
                    conn = waiting.connect() => {
                        let Ok(next) = create_pipe(&name, &sid, false) else { break };
                        let inst = std::mem::replace(&mut waiting, next);
                        if conn.is_ok() {
                            tokio::spawn(serve_activation_connection(inst, Arc::clone(&pending), Arc::clone(&on_signal)));
                        }
                    }
                }
            }
        });
        Ok(None)
    }
}

#[cfg(not(any(unix, windows)))]
mod activation_ipc {
    use super::{ActivationSignal, Arc, Mutex, Path, PathBuf, VecDeque, io};
    pub(super) fn try_send(_: &Path, _: &ActivationSignal) -> io::Result<bool> {
        Ok(false)
    }
    pub(super) fn start_listener(
        _: &Path,
        _: &tokio::runtime::Handle,
        _: Arc<Mutex<VecDeque<ActivationSignal>>>,
        _: Arc<tokio::sync::Notify>,
        _: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Option<PathBuf>> {
        Ok(None)
    }
}

pub fn parse_deep_link_url(raw: &str) -> Result<DeepLinkAction, HostReadOnlyError> {
    parse_deep_link_with_oauth_params(raw).map(|(a, _)| a)
}

pub fn parse_deep_link_with_oauth_params(
    raw: &str,
) -> Result<(DeepLinkAction, Option<OAuthCallbackParams>), HostReadOnlyError> {
    let bad = |r: &str| HostReadOnlyError::InvalidDeepLink(r.to_owned());
    let s = raw.trim();
    if s.is_empty() || s.len() > MAX_DEEP_LINK_BYTES {
        return Err(bad("empty or oversized deep link URL"));
    }
    if s.chars().any(char::is_control) || s.contains("..") {
        return Err(bad("disallowed characters in deep link URL"));
    }
    let (_, rest) = cloak_platform::split_cloak_url_scheme(s).ok_or_else(|| {
        bad("only cloak://, cloak-dev://, and cloak-dev-<letter>:// schemes are accepted")
    })?;
    let path = rest.split('#').next().unwrap_or_default();
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let mut parts = route.split('/').filter(|p| !p.is_empty());
    let host = parts.next().unwrap_or_default().to_ascii_lowercase();
    let sub = parts.next().map(str::to_ascii_lowercase);
    if host == "oauth"
        && let Some(prov @ ("orbio" | "monerium" | "openrouter")) = sub.as_deref()
        && parts
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case("callback"))
    {
        return Ok((
            DeepLinkAction::OAuthCallbackRedacted {
                provider: prov.into(),
            },
            Some(parse_oauth_query_params(prov, query)),
        ));
    }
    let (sphere, sub_route) = match host.as_str() {
        "" | "chat" => ("chat", None),
        "local" | "cloud" | "apps" | "work" | "regents" | "settings" => (host.as_str(), sub),
        "local-work" => ("work", sub),
        "private-funds" | "privatefunds" | "shieldedwallet" | "private" => ("privateFunds", sub),
        "local-models" | "engines" | "local-engines" | "local-servers" | "studio"
        | "model-studio" | "library" | "profile" | "offline" => ("local", Some(host)),
        "credits" | "zkapi" | "malibu" => ("cloud", Some(host)),
        "agent-home" | "proposals" | "activity" | "permissions" => ("apps", Some(host)),
        "taskmarket" | "arkhai" | "antseed" | "darkbloom" | "yukon" | "pearl" | "poidh" | "imd"
        | "visa" | "visa-cli" => ("work", Some(host)),
        "updates" | "status" => ("settings", Some(host)),
        other => {
            return Err(HostReadOnlyError::InvalidDeepLink(format!(
                "unsupported route '{other}'"
            )));
        }
    };
    Ok((
        DeepLinkAction::OpenSphere {
            sphere: sphere.into(),
            sub_route,
        },
        None,
    ))
}

fn parse_oauth_query_params(provider: &str, query: &str) -> OAuthCallbackParams {
    let mut fields = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (rk, rv) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (
            percent_decode_query(rk).to_ascii_lowercase(),
            percent_decode_query(rv),
        );
        match k.as_str() {
            "code" | "state" | "iss" => {
                fields
                    .entry(k)
                    .and_modify(|x| *x = None)
                    .or_insert((!v.is_empty()).then_some(v));
            }
            "error" | "error_description" if !v.is_empty() => {
                fields.entry(k).or_insert(Some(v));
            }
            _ => {}
        }
    }
    let mut take = |k: &str| fields.remove(k).flatten();
    OAuthCallbackParams {
        provider: provider.to_owned(),
        code: take("code"),
        state: take("state"),
        iss: take("iss"),
        error: take("error"),
        error_description: take("error_description"),
    }
}

fn percent_decode_query(input: &str) -> String {
    let (mut bytes, mut out) = (input.as_bytes(), Vec::with_capacity(input.len()));
    while let Some((&b, rest)) = bytes.split_first() {
        if b == b'%'
            && let Some((pair, tail)) = rest.split_first_chunk::<2>()
            && let Ok([dec]) = <[u8; 1]>::from_hex(pair)
        {
            out.push(dec);
            bytes = tail;
        } else {
            out.push(if b == b'+' { b' ' } else { b });
            bytes = rest;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn evaluate_update_channel(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    auto_check_enabled: bool,
) -> UpdateChannelProjection {
    let summary = match profile {
        _ if offline_session_enforced => {
            "Signed update checks are paused while Offline Session is enabled."
        }
        SecurityProfile::LocalOnly => "Signed update checks are paused under Local only.",
        SecurityProfile::AnonCloud => {
            "Signed update checks use direct clearnet connections and are paused under Anonymous cloud."
        }
        SecurityProfile::PrivateCloud if auto_check_enabled => {
            "Signed update checks enabled (automatic)."
        }
        SecurityProfile::PrivateCloud => "Signed update checks allowed on request.",
    };
    UpdateChannelProjection {
        auto_check_enabled,
        check_allowed: !offline_session_enforced && profile == SecurityProfile::PrivateCloud,
        requires_tor: false,
        status_summary: summary.into(),
    }
}

/// Read the former desktop configuration without rewriting or quarantining it.
/// Missing means first launch. An unreadable file must not select cloud defaults.
pub fn read_legacy_config(dir: &Path) -> Option<CloakConfig> {
    cloak_core::app_platform::read_bounded_json(&dir.join("config.json"), 2 << 20).unwrap_or_else(
        |_| {
            let mut cfg = CloakConfig::fail_closed_default(
                "Couldn’t read config.json. Connected Apps are paused in Local Only.".into(),
                None,
            );
            cfg.door_paused = true;
            cfg.offline_session_enforced = true;
            Some(cfg)
        },
    )
}

/// Inspects an existing Cloak host data directory strictly READ-ONLY (zero writes/sockets).
pub fn inspect_readonly_host_dir(host_dir: Option<&Path>) -> ReadOnlyHostSnapshot {
    let (cfg_opt, diag) = match host_dir {
        Some(dir) => {
            let cfg = read_legacy_config(dir);
            let message = match &cfg {
                Some(c) => c.config_load_error.clone().unwrap_or_else(|| {
                    format!(
                        "Loaded read-only host config from {}",
                        dir.join("config.json").display()
                    )
                }),
                None => format!(
                    "No config.json found in {} (using defaults).",
                    dir.display()
                ),
            };
            (cfg, redact_diagnostic_text(&message))
        }
        None => (
            None,
            "No external host directory attached; showing bundled catalogs.".into(),
        ),
    };
    let config_found = cfg_opt.is_some();
    let cfg = cfg_opt.unwrap_or_default();
    let security_profile = cfg.firewall_snapshot.security_profile;
    let effective_profile = if cfg.offline_session_enforced {
        SecurityProfile::LocalOnly
    } else {
        security_profile
    };

    let catalog = SignedCatalog::bundled();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    catalog
        .models
        .iter()
        .for_each(|m| *counts.entry(m.provider_id.as_str()).or_default() += 1);
    let providers = catalog
        .providers
        .iter()
        .map(|p| ProviderSummary {
            id: p.id.clone(),
            display_name: p.display_name.clone(),
            model_count: counts.get(p.id.as_str()).copied().unwrap_or_default(),
            allowed_in_active_profile: match effective_profile {
                SecurityProfile::LocalOnly => p.id.eq_ignore_ascii_case("local"),
                SecurityProfile::AnonCloud => {
                    p.id.eq_ignore_ascii_case("local") || p.id.eq_ignore_ascii_case("zkapi")
                }
                SecurityProfile::PrivateCloud => true,
            },
        })
        .collect();
    let models_dir = host_dir
        .map(|d| d.join("models"))
        .unwrap_or_else(|| PathBuf::from("/nonexistent-cloak-readonly-models"));
    let local_models = scan_all_installed_models(&models_dir, None)
        .unwrap_or_default()
        .into_iter()
        .map(|st| ModelInventoryEntry {
            id: st.spec.id,
            display_name: st.spec.display_name,
            role_title: st.spec.role_title,
            engine: st.spec.engine,
            installed: st.installed,
            installed_bytes: st.installed_bytes,
            total_bytes: st.spec.total_bytes,
            has_partials: st.has_partials || (!st.installed && st.installed_bytes > 0),
            memory_gib_tenths: (st.spec.memory_gib * 10.0).round().max(0.0) as u32,
        })
        .collect();
    ReadOnlyHostSnapshot {
        host_dir_attached: host_dir.is_some(),
        config_found,
        read_only_enforced: true,
        security_profile,
        effective_profile,
        offline_session_enforced: cfg.offline_session_enforced,
        door_paused: cfg.door_paused,
        door_port: cfg.door_port,
        default_model: cfg.default_model,
        quick_bar_shortcut: cfg.quick_bar_shortcut,
        catalog_revision: catalog.catalog_revision,
        provider_count: catalog.providers.len(),
        catalog_model_count: catalog.models.len(),
        providers,
        local_models,
        offline_packs: scan_offline_packs_readonly(host_dir, &cfg.offline_data_levels),
        update_channel: evaluate_update_channel(
            effective_profile,
            cfg.offline_session_enforced,
            cfg.check_updates_automatically,
        ),
        redacted_diagnostics: vec![diag],
    }
}

pub fn build_redacted_notification(
    id: impl Into<String>,
    category: impl Into<String>,
    raw_title: &str,
    raw_body: &str,
    suppressed: bool,
) -> NotificationIntent {
    NotificationIntent {
        id: id.into(),
        category: category.into(),
        title: redact_diagnostic_text(raw_title),
        body: redact_diagnostic_text(raw_body),
        suppressed,
    }
}

pub fn sample_process_memory_mib() -> ProcessMemorySample {
    let (phys, rss) = read_native_process_memory_mib();
    let r2 = |v: f64| (v * 100.0).round() / 100.0;
    ProcessMemorySample {
        phys_footprint_mib: phys.map(r2),
        rss_mib: rss.map(r2),
    }
}

pub fn current_process_rss_mib() -> Option<f64> {
    let s = sample_process_memory_mib();
    s.rss_mib.or(s.phys_footprint_mib)
}

#[cfg(target_os = "macos")]
fn read_native_process_memory_mib() -> (Option<f64>, Option<f64>) {
    // Matches XNU `task_vm_info_data_t` (376 bytes): resident_size @ 16, phys_footprint @ 144.
    #[repr(C)]
    struct TaskVmInfoData {
        _head: [u64; 2],
        resident_size: u64,
        _mid: [u64; 15],
        phys_footprint: u64,
        _tail: [u64; 28],
    }
    unsafe extern "C" {
        fn mach_task_self() -> u32;
    }
    let mut info: TaskVmInfoData = unsafe { std::mem::zeroed() };
    let mut count = (size_of::<TaskVmInfoData>() / size_of::<u32>()) as u32;
    let kr = unsafe { libc::task_info(mach_task_self(), 22, (&raw mut info).cast(), &mut count) };
    memory_sample(kr == 0, info.phys_footprint, info.resident_size)
}

#[cfg(target_os = "linux")]
fn read_native_process_memory_mib() -> (Option<f64>, Option<f64>) {
    let rss = fs::read_to_string("/proc/self/status").ok().and_then(|s| {
        s.lines().find_map(|l| {
            Some(
                l.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse::<f64>()
                    .ok()?
                    / 1024.0,
            )
        })
    });
    (None, rss)
}

#[cfg(target_os = "windows")]
fn read_native_process_memory_mib() -> (Option<f64>, Option<f64>) {
    #[repr(C)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        _page_fault_count: u32,
        _peak_working_set_size: usize,
        working_set_size: usize,
        _mid: [usize; 6],
        private_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            p: *mut std::ffi::c_void,
            c: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
    }
    let mut c: ProcessMemoryCountersEx = unsafe { std::mem::zeroed() };
    c.cb = size_of::<ProcessMemoryCountersEx>() as u32;
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    memory_sample(ok != 0, c.private_usage as u64, c.working_set_size as u64)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn memory_sample(ok: bool, footprint: u64, resident: u64) -> (Option<f64>, Option<f64>) {
    const MIB: f64 = 1024.0 * 1024.0;
    (
        ok.then_some(footprint as f64 / MIB),
        ok.then_some(resident as f64 / MIB),
    )
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn read_native_process_memory_mib() -> (Option<f64>, Option<f64>) {
    (None, None)
}

fn scan_offline_packs_readonly(
    host_dir: Option<&Path>,
    levels: &BTreeMap<String, u8>,
) -> Vec<OfflinePackStatus> {
    let root = host_dir.map(|d| d.join("offline-data"));
    crate::domains::runtime_packs::DATASETS
        .iter()
        .map(|ds| {
            let dir = root.as_ref().map(|b| b.join(ds.id));
            let (mut files, mut bytes, mut total) = (0, 0u64, 0u64);
            for f in &ds.files {
                total = total.saturating_add(f.bytes);
                if let Some(b) = &dir
                    && let Ok(m) = fs::metadata(b.join(&f.installed_name))
                {
                    files += 1;
                    bytes = bytes.saturating_add(if m.is_file() { m.len() } else { f.bytes });
                }
            }
            OfflinePackStatus {
                active_level: levels.get(ds.id).copied().unwrap_or(0),
                id: ds.id.to_owned(),
                name: ds.name.to_owned(),
                searchable: ds.searchable,
                installed_files: files,
                total_files: ds.files.len(),
                installed_bytes: bytes,
                total_bytes: total,
            }
        })
        .collect()
}
