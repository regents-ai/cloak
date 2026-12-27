//! Phase 4B headless `cloakd` local IPC server for [`DesktopService`].
//!
//! Security boundaries:
//! - Owner-only local transport: Unix domain socket (`0o700` dir, `0o600` atomic socket bind,
//!   symlink rejection, `SO_PEERCRED` / `getpeereid` UID check on every connection) on macOS/Linux;
//!   owner-DACL Named Pipe (`D:P(A;;GA;;;{sid})`, `reject_remote_clients(true)`) on Windows.
//! - Disabled in `fixture-pilot` and external `--readonly-host-dir` sessions.
//! - Bounded 64 KiB JSON-line frames (`version: 1`, `#[serde(deny_unknown_fields)]`), 5s I/O cap.
//! - Zero raw prompts, zero API keys, zero private keys, and zero secret material over IPC.
//! - Non-owning [`WeakDesktopService`] handle prevents `Arc` cycles so dropping `DesktopService`
//!   triggers [`LocalIpcServer::drop`] and removes the socket cleanly.

use crate::domains::types::{LifecycleEvent, ServiceError};
use crate::service::{DesktopService, ServiceInner, wire_to_profile};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage;
use cloak_core::trust_bundle::sha256_hex;
use cloak_platform::{OwnerPresenceAuth, PlatformCapabilities};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const MAX_IPC_FRAME_BYTES: usize = 64 * 1024;
pub const IPC_SOCKET_ENV: &str = "CLOAK_IPC_SOCKET";
pub const IPC_ENDPOINT_FILE: &str = "cloakd.endpoint";
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_IPC_REQUESTS: usize = 16;

/// Non-owning handle upgraded transiently per IPC request so the server task never keeps
/// `ServiceInner` alive after the last `DesktopService` drops.
#[derive(Clone)]
pub(crate) struct WeakDesktopService {
    pub(crate) inner: Weak<Mutex<ServiceInner>>,
    pub(crate) dispatch_invalidation_gate: Arc<Mutex<()>>,
    pub(crate) agent_home_gate: Arc<Mutex<()>>,
    pub(crate) runtime_bridge: crate::runtime_bridge::RuntimeBridge,
    pub(crate) platform_caps: PlatformCapabilities,
    pub(crate) owner_presence_auth: Arc<dyn OwnerPresenceAuth>,
    pub(crate) owner_principal_id: Uuid,
    pub(crate) device_id: String,
    pub(crate) aztec_runtime: Arc<Mutex<crate::domains::aztec::AztecRuntimeSlot>>,
    pub(crate) zama_runtime: Arc<Mutex<crate::domains::zama::ZamaRuntimeSlot>>,
}

impl WeakDesktopService {
    fn upgrade(&self) -> Option<DesktopService> {
        let inner = self.inner.upgrade()?;
        Some(DesktopService::from_ipc_parts(inner, self))
    }
}

pub(crate) struct LocalIpcServer {
    endpoint: String,
    shutdown: Arc<Notify>,
    task: JoinHandle<()>,
    cleanup_paths: Vec<PathBuf>,
    #[cfg(unix)]
    bound_socket_id: Option<(PathBuf, u64, u64)>,
}

impl LocalIpcServer {
    pub(crate) fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(crate) fn start(
        data_dir: &Path,
        handle: &tokio::runtime::Handle,
        weak_svc: WeakDesktopService,
    ) -> io::Result<Self> {
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_IPC_REQUESTS));
        platform_ipc::start_listener(data_dir, handle, weak_svc, Arc::new(Notify::new()), permits)
    }
}

impl Drop for LocalIpcServer {
    fn drop(&mut self) {
        self.shutdown.notify_waiters();
        self.task.abort();
        #[cfg(unix)]
        if let Some((ref path, dev, ino)) = self.bound_socket_id {
            use std::os::unix::fs::MetadataExt as _;
            if let Ok(meta) = fs::symlink_metadata(path)
                && !meta.file_type().is_symlink()
                && meta.dev() == dev
                && meta.ino() == ino
            {
                let _ = fs::remove_file(path);
            }
        }
        for path in &self.cleanup_paths {
            if let Ok(meta) = fs::symlink_metadata(path)
                && !meta.file_type().is_symlink()
            {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IpcRequest {
    version: u32,
    command: String,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    expected_policy_epoch: Option<u64>,
    #[serde(default)]
    expected_generation: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct IpcResponse {
    version: u32,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

impl IpcResponse {
    fn ok(data: Value) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            ok: true,
            data: Some(data),
            ..Default::default()
        }
    }

    fn err(code: &'static str, error: impl Into<String>) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            code: Some(code),
            error: Some(error.into()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct IpcStatusPayload {
    pid: u32,
    locked: bool,
    lock_reason: Option<String>,
    security_profile: SecurityProfile,
    apps_paused: bool,
    offline_session_enforced: bool,
    tor_available: bool,
    token_tor: Option<bool>,
    paranoid_mode: Option<bool>,
    save_new_chats: Option<bool>,
    cover_traffic: Option<cloak_core::paranoid::CoverLiveState>,
    rewriter_enabled: Option<bool>,
    rewriter_ready: Option<bool>,
    pause_save_pending: Option<bool>,
    managed_engine_state: &'static str,
    managed_engine_kind: Option<&'static str>,
    service_generation: u64,
    policy_epoch: u64,
    accounting_revision: u64,
    door_running: bool,
    door_paused: bool,
    door_suspended: bool,
    door_port: Option<u16>,
    configured_door_port: u16,
    data_dir: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RedactedConnectedApp {
    id: Uuid,
    name: String,
    added_at: String,
    requests: u64,
    last_used: Option<String>,
    paused: bool,
    local_only: bool,
    route: Option<String>,
    daily_limit_micro_usd: Option<u64>,
    monthly_limit_micro_usd: Option<u64>,
    per_request_limit_micro_usd: Option<u64>,
    revision: Uuid,
    pending_unwire: bool,
    pending_sync: bool,
}

pub(crate) fn dir_fingerprint16(dir: &Path) -> String {
    let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    sha256_hex(canon.to_string_lossy().as_bytes())[..16].to_owned()
}

fn write_endpoint_descriptor(data_dir: &Path, endpoint: &str) -> io::Result<PathBuf> {
    let path = data_dir.join(IPC_ENDPOINT_FILE);
    let payload = serde_json::to_vec(&json!({
        "version": IPC_PROTOCOL_VERSION,
        "pid": std::process::id(),
        "endpoint": endpoint,
    }))
    .map_err(|e| io::Error::other(e.to_string()))?;
    storage::write_owner_only_atomically(&path, &payload)?;
    Ok(path)
}

fn parse_security_profile(raw: &str) -> Option<SecurityProfile> {
    let normalized = raw.trim().to_ascii_lowercase().replace(['-', '_'], "");
    SecurityProfile::ALL
        .into_iter()
        .find(|p| p.as_str().to_ascii_lowercase() == normalized)
}

fn build_status_payload(svc: &DesktopService) -> IpcStatusPayload {
    let door = svc.door_gateway_snapshot();
    let data_dir = svc.data_dir().display().to_string();
    let g = svc.inner.lock().unwrap_or_else(|e| e.into_inner());
    let unlocked = !g.meta.locked;
    let running = unlocked && door.running;
    let agent = &g.workspace_agent;
    let (managed_engine_state, managed_engine_kind) = if g.meta.locked {
        ("locked", None)
    } else if let Some(ep) = &agent.managed_mlx_endpoint {
        let kind = match ep.kind_label.as_str() {
            "TensorFold" => "tensorfold",
            "oMLX" => "omlx",
            "mlx-serve" => "mlx-serve",
            _ => "managed",
        };
        (
            if ep.live_identity().is_some() {
                "running"
            } else {
                "stopped"
            },
            Some(kind),
        )
    } else if agent.managed_llama.status().running {
        ("running", Some("llama"))
    } else if agent.managed_llama.pid().is_some() {
        ("starting", Some("llama"))
    } else {
        ("stopped", None)
    };
    IpcStatusPayload {
        pid: std::process::id(),
        locked: g.meta.locked,
        lock_reason: g.meta.lock_reason.clone(),
        security_profile: wire_to_profile(&g.meta.security_profile),
        apps_paused: g.meta.apps_paused,
        offline_session_enforced: g.meta.offline_session_enforced,
        tor_available: unlocked && door.cover_traffic.tor_available,
        token_tor: g.live_token_tor().filter(|_| unlocked),
        paranoid_mode: unlocked.then_some(door.paranoid.enabled),
        save_new_chats: unlocked.then(|| agent.default_saved()),
        cover_traffic: unlocked.then_some(door.cover_traffic.live_state),
        rewriter_enabled: unlocked.then_some(door.rewrite.enabled),
        rewriter_ready: unlocked.then_some(door.rewrite.ready),
        pause_save_pending: unlocked.then_some(door.pause_save_pending),
        managed_engine_state,
        managed_engine_kind,
        service_generation: g.meta.service_generation,
        policy_epoch: g.meta.policy_epoch,
        accounting_revision: g.meta.accounting_revision,
        door_running: running,
        door_paused: door.paused,
        door_suspended: door.suspended || g.meta.locked,
        door_port: door.bound_port.filter(|_| running),
        configured_door_port: door.configured_port,
        data_dir,
    }
}

fn handle_request(weak_svc: &WeakDesktopService, raw_line: &str) -> IpcResponse {
    let req: IpcRequest = match serde_json::from_str(raw_line) {
        Ok(r) => r,
        Err(_) => return IpcResponse::err("invalid_request", "Malformed IPC request."),
    };
    if req.version != IPC_PROTOCOL_VERSION {
        return IpcResponse::err(
            "unsupported_version",
            format!("Unsupported IPC protocol version {}.", req.version),
        );
    }
    let Some(svc) = weak_svc.upgrade() else {
        return IpcResponse::err("shutting_down", "Cloak service is shutting down.");
    };
    dispatch_command(&svc, req)
}

fn dispatch_command(svc: &DesktopService, req: IpcRequest) -> IpcResponse {
    let snapshot = match req.command.as_str() {
        "status" => return json_ok(build_status_payload(svc)),
        "door_status" => json_ok(svc.door_gateway_snapshot()),
        "spend_snapshot" => json_ok(svc.door_spend_snapshot()),
        "connected_apps" => {
            let (rows, load_error) = svc.connected_app_rules();
            let apps: Vec<RedactedConnectedApp> = rows
                .into_iter()
                .map(|row| {
                    let pending_unwire = row.effective.is_none();
                    let pending_sync = row
                        .effective
                        .as_ref()
                        .is_none_or(|eff| eff != &row.saved.policy);
                    let pol = row.effective.as_ref().unwrap_or(&row.saved.policy);
                    RedactedConnectedApp {
                        id: row.saved.id,
                        name: row.saved.name,
                        added_at: row.saved.added_at.to_rfc3339(),
                        requests: row.saved.requests,
                        last_used: row.saved.last_used.map(|t| t.to_rfc3339()),
                        paused: pol.is_paused,
                        local_only: pol.local_only,
                        route: pol.route.map(|r| r.as_str().to_owned()),
                        daily_limit_micro_usd: pol.daily_limit_micro_usd,
                        monthly_limit_micro_usd: pol.monthly_limit_micro_usd,
                        per_request_limit_micro_usd: pol.per_request_limit_micro_usd,
                        revision: row.revision,
                        pending_unwire,
                        pending_sync,
                    }
                })
                .collect();
            IpcResponse::ok(json!({ "apps": apps, "loadError": load_error }))
        }
        "provider_cooldowns" => json_ok(svc.door_provider_cooldowns()),
        "routing_map" => {
            let live_gen = svc
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .meta
                .service_generation;
            let expected = req.expected_generation.unwrap_or(live_gen);
            match svc.door_routing_map_snapshot(expected) {
                Ok(snap) => json_ok(snap),
                Err(ServiceError::Locked(reason)) => IpcResponse::err("locked", reason),
                Err(err) => IpcResponse::err("routing_map_error", err.to_string()),
            }
        }
        "lock" => {
            if let Err(resp) = check_session_guards(
                svc,
                req.expected_generation,
                req.expected_policy_epoch,
                false,
            ) {
                return resp;
            }
            return match svc.handle_lifecycle_event(LifecycleEvent::SessionLock) {
                Ok(_) => json_ok(build_status_payload(svc)),
                Err(err) => IpcResponse::err("lock_failed", err.to_string()),
            };
        }
        "set_security_profile" => return handle_set_security_profile(svc, &req),
        _ => return IpcResponse::err("unknown_command", "Unknown IPC command."),
    };
    // Check the lock and the caller’s requested revisions after collecting the snapshot.
    match check_session_guards(
        svc,
        req.expected_generation,
        req.expected_policy_epoch,
        true,
    ) {
        Ok(()) => snapshot,
        Err(response) => response,
    }
}

fn check_session_guards(
    svc: &DesktopService,
    expected_gen: Option<u64>,
    expected_epoch: Option<u64>,
    require_unlocked: bool,
) -> Result<(), IpcResponse> {
    let g = svc.inner.lock().unwrap_or_else(|e| e.into_inner());
    if require_unlocked && g.meta.locked {
        return Err(IpcResponse::err("locked", "Unlock Cloak to continue."));
    }
    if let Some(gen_val) = expected_gen
        && g.meta.service_generation != gen_val
    {
        return Err(IpcResponse::err(
            "stale_generation",
            "Service generation changed. Refresh status and try again.",
        ));
    }
    if let Some(epoch) = expected_epoch
        && g.meta.policy_epoch != epoch
    {
        return Err(IpcResponse::err(
            "stale_policy_epoch",
            "Policy epoch changed. Refresh status and try again.",
        ));
    }
    Ok(())
}

fn handle_set_security_profile(svc: &DesktopService, req: &IpcRequest) -> IpcResponse {
    let Some(raw_profile) = req.profile.as_deref() else {
        return IpcResponse::err("missing_profile", "Missing required 'profile' field.");
    };
    let Some(profile) = parse_security_profile(raw_profile) else {
        return IpcResponse::err(
            "invalid_profile",
            "Expected profile: localOnly, anonCloud, or privateCloud.",
        );
    };
    let (Some(expected_gen), Some(expected_epoch)) =
        (req.expected_generation, req.expected_policy_epoch)
    else {
        return IpcResponse::err(
            "missing_epoch_guard",
            "set_security_profile requires expectedGeneration and expectedPolicyEpoch.",
        );
    };
    if let Err(resp) = check_session_guards(svc, Some(expected_gen), Some(expected_epoch), true) {
        return resp;
    }
    match svc.handle_lifecycle_event(LifecycleEvent::SecurityProfileChanged(profile)) {
        Ok(_) => json_ok(build_status_payload(svc)),
        Err(err) => IpcResponse::err("profile_change_failed", err.to_string()),
    }
}

fn json_ok<T: Serialize>(value: T) -> IpcResponse {
    match serde_json::to_value(value) {
        Ok(v) => IpcResponse::ok(v),
        Err(err) => IpcResponse::err("encode_error", err.to_string()),
    }
}

async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    weak_svc: WeakDesktopService,
    permits: Arc<Semaphore>,
) {
    let _ = tokio::time::timeout(IPC_IO_TIMEOUT, async move {
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        let read_res = (&mut reader)
            .take((MAX_IPC_FRAME_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .await;
        let resp = match read_res {
            Ok(0) | Err(_) => return,
            Ok(n) if n > MAX_IPC_FRAME_BYTES => {
                IpcResponse::err("frame_too_large", "IPC request exceeds 64 KiB limit.")
            }
            Ok(_) => match std::str::from_utf8(&line) {
                Ok(text) => {
                    let trimmed = text.trim().to_owned();
                    match permits.acquire_owned().await {
                        Ok(permit) => tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            handle_request(&weak_svc, &trimmed)
                        })
                        .await
                        .unwrap_or_else(|_| {
                            IpcResponse::err("internal_error", "IPC request handler aborted.")
                        }),
                        Err(_) => {
                            IpcResponse::err("shutting_down", "Cloak service is shutting down.")
                        }
                    }
                }
                Err(_) => IpcResponse::err("invalid_utf8", "IPC request must be valid UTF-8."),
            },
        };
        let Ok(mut out) = serde_json::to_vec(&resp) else {
            return;
        };
        if out.len() + 1 > MAX_IPC_FRAME_BYTES {
            let Ok(encoded) = serde_json::to_vec(&IpcResponse::err(
                "response_too_large",
                "IPC response exceeded 64 KiB limit.",
            )) else {
                return;
            };
            out = encoded;
        }
        out.push(b'\n');
        let mut stream = reader.into_inner();
        let _ = stream.write_all(&out).await;
        let _ = stream.flush().await;
    })
    .await;
}

#[cfg(unix)]
mod platform_ipc {
    use super::*;
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
    use std::os::unix::net::UnixStream as StdUnixStream;
    use tokio::net::UnixListener;

    const MAX_DIRECT_SOCKET_BYTES: usize = 76;

    fn socket_path(data_dir: &Path) -> (PathBuf, bool) {
        if let Some(raw) = std::env::var_os(IPC_SOCKET_ENV).filter(|v| !v.is_empty()) {
            return (PathBuf::from(raw), false);
        }
        let direct = data_dir.join("cloakd.sock");
        if direct.as_os_str().len() <= MAX_DIRECT_SOCKET_BYTES {
            return (direct, false);
        }
        let euid = unsafe { libc::geteuid() };
        let path = std::env::temp_dir()
            .join(format!("cloak-ipc-{euid}"))
            .join(format!("d-{}.sock", dir_fingerprint16(data_dir)));
        (path, true)
    }

    pub(super) fn start_listener(
        data_dir: &Path,
        handle: &tokio::runtime::Handle,
        weak_svc: WeakDesktopService,
        shutdown: Arc<Notify>,
        permits: Arc<Semaphore>,
    ) -> io::Result<LocalIpcServer> {
        let (path, write_descriptor) = socket_path(data_dir);
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("invalid IPC socket path"))?;
        storage::reject_symlink_path(parent)?;
        storage::make_owner_only_dir(parent)?;
        let owner_uid = unsafe { libc::geteuid() };
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink()
                || !meta.file_type().is_socket()
                || meta.uid() != owner_uid
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "refusing non-socket, symlink, or unowned path at IPC socket",
                ));
            }
            match StdUnixStream::connect(&path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "another cloakd IPC server is already listening on this profile",
                    ));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = fs::remove_file(&path);
                }
                Err(e) => return Err(e),
            }
        }
        let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
        storage::reject_symlink_path(&tmp)?;
        let _ = fs::remove_file(&tmp);
        let _enter = handle.enter();
        let listener = UnixListener::bind(&tmp)?;
        if let Err(err) = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .and_then(|()| fs::rename(&tmp, &path))
        {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        let bound_socket_id = fs::symlink_metadata(&path)
            .ok()
            .map(|m| (path.clone(), m.dev(), m.ino()));
        let mut cleanup_paths = Vec::new();
        let endpoint = path.display().to_string();
        if write_descriptor && let Ok(desc_path) = write_endpoint_descriptor(data_dir, &endpoint) {
            cleanup_paths.push(desc_path);
        }
        let task_shutdown = Arc::clone(&shutdown);
        let task = handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = task_shutdown.notified() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue };
                        let ok = stream.peer_cred().map(|c| c.uid() == owner_uid).unwrap_or(false);
                        if ok {
                            tokio::spawn(serve_connection(
                                stream,
                                weak_svc.clone(),
                                Arc::clone(&permits),
                            ));
                        }
                    }
                }
            }
        });
        Ok(LocalIpcServer {
            endpoint,
            shutdown,
            task,
            cleanup_paths,
            bound_socket_id,
        })
    }
}

#[cfg(windows)]
mod platform_ipc {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidA, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn win_ok(ok: i32) -> io::Result<()> {
        if ok == 0 {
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

    fn current_user_sid() -> io::Result<String> {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            win_ok(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY,
                &mut token,
            ))?;
            let _guard = HandleGuard(token);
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
            let sid: PSID = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let mut text = ptr::null_mut();
            win_ok(ConvertSidToStringSidA(sid, &mut text))?;
            let sid_str = std::ffi::CStr::from_ptr(text.cast())
                .to_string_lossy()
                .into_owned();
            LocalFree(text.cast());
            Ok(sid_str)
        }
    }

    fn create_pipe(name: &str, sid: &str, first: bool) -> io::Result<NamedPipeServer> {
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        win_ok(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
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

    pub(super) fn start_listener(
        data_dir: &Path,
        handle: &tokio::runtime::Handle,
        weak_svc: WeakDesktopService,
        shutdown: Arc<Notify>,
        permits: Arc<Semaphore>,
    ) -> io::Result<LocalIpcServer> {
        let sid = current_user_sid()?;
        let name = format!(
            r"\\.\pipe\sh.regents.cloak.desktop.daemon.{sid}.{}",
            dir_fingerprint16(data_dir)
        );
        let _enter = handle.enter();
        let mut waiting = create_pipe(&name, &sid, true)?;
        let mut cleanup_paths = Vec::new();
        if let Ok(desc_path) = write_endpoint_descriptor(data_dir, &name) {
            cleanup_paths.push(desc_path);
        }
        let pipe_name = name.clone();
        let task_shutdown = Arc::clone(&shutdown);
        let task = handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = task_shutdown.notified() => break,
                    conn = waiting.connect() => {
                        let Ok(next) = create_pipe(&pipe_name, &sid, false) else { break };
                        let inst = std::mem::replace(&mut waiting, next);
                        if conn.is_ok() {
                            tokio::spawn(serve_connection(
                                inst,
                                weak_svc.clone(),
                                Arc::clone(&permits),
                            ));
                        }
                    }
                }
            }
        });
        Ok(LocalIpcServer {
            endpoint: name,
            shutdown,
            task,
            cleanup_paths,
        })
    }
}

#[cfg(not(any(unix, windows)))]
mod platform_ipc {
    use super::*;

    pub(super) fn start_listener(
        _: &Path,
        _: &tokio::runtime::Handle,
        _: WeakDesktopService,
        _: Arc<Notify>,
        _: Arc<Semaphore>,
    ) -> io::Result<LocalIpcServer> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "local IPC is unsupported on this platform",
        ))
    }
}
