//! Verified custody sidecar resolution, supervised JSON-RPC process management,
//! lifecycle watchdog, and shared `DesktopService` sidecar RPC helpers.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use chrono::Utc;
#[cfg(unix)]
use cloak_core::TorSocksResolver;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::runtime_pack::private_runtime_pack_roots;
use cloak_core::sidecar_integrity::{
    env_override_binary, locate_bundled_manifest, resolve_sidecar_path,
    verify_sidecar_against_manifest, verify_sidecar_before_spawn,
};
use cloak_core::storage::{
    ProcessJobObject, make_owner_only_dir, reject_symlink_path, spawn_managed_child,
};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;
use wallet_clear_sign_core::{RailKind, sha256_prefixed_jcs};

#[cfg(unix)]
use super::tor_bridge::validate_managed_tor_unix_socket;
use super::tor_bridge::{TorConnectBridge, parse_loopback_socks5, probe_private_funds_tor_socks};
use super::{
    ACTIVE_SIDECAR_COUNT, BLACKHOLE_HTTP_PROXY, BLACKHOLE_SOCKS5_PROXY, CustodyBridgeError,
    CustodySidecarKind, CustodySidecarStatus, DEFAULT_RPC_TIMEOUT, MAX_SIDECAR_LINE_BYTES,
    MAX_STDERR_TAIL_BYTES, NEXT_SIDECAR_INSTANCE_ID, OpenedWalletSession, OpenedZcashSession,
    TOR_UNAVAILABLE_ERR, blocked, clear_opt, io_err, j_str_or, lock_unpoison, normalize_lexical,
    proto_err, tor_err, wipe_bytes, wipe_json_strings, worker_err, write_flush,
};
use crate::domains::types::{PresenceEvidence, ServiceError};
use crate::domains::wallet_review::private_funds_policy::{
    PrivateClearSignPlan, PrivateClearSignRequest,
};
use crate::service::{DesktopService, ServiceInner, wire_to_profile};

// ============================================================================
// Sidecar Resolution & Integrity Verification
// ============================================================================

fn is_safe_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let regular = !meta.file_type().is_symlink() && meta.file_type().is_file() && meta.len() > 0;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        regular && (mode & 0o002) == 0 && (mode & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        regular
    }
}

pub(super) fn verify_resolved_sidecar_path(
    raw_path: PathBuf,
    manifest: Option<&Path>,
    env_override: Option<&Path>,
    exe: Option<&Path>,
) -> Result<PathBuf, CustodyBridgeError> {
    let fail = |msg: String| CustodyBridgeError::IntegrityFailed(msg);
    let path = if env_override == Some(raw_path.as_path()) {
        reject_symlink_path(&raw_path).map_err(|_| {
            fail(format!(
                "{} override contains a symlink or parent traversal.",
                raw_path.display()
            ))
        })?;
        raw_path
    } else {
        if let Some(exe_parent) = exe.and_then(Path::parent)
            && raw_path.starts_with(exe_parent)
            && reject_symlink_path(exe_parent).is_err()
        {
            return Err(fail(format!(
                "Install directory {} contains a symlink.",
                exe_parent.display()
            )));
        }
        let norm = normalize_lexical(&raw_path).ok_or_else(|| {
            fail(format!(
                "{} escapes filesystem root during normalization.",
                raw_path.display()
            ))
        })?;
        reject_symlink_path(&norm)
            .map_err(|_| fail(format!("{} contains a symlink component.", norm.display())))?;
        norm
    };
    if !is_safe_executable_file(&path) {
        return Err(fail(format!(
            "{} is not an owner-safe regular executable file.",
            path.display()
        )));
    }
    if let Some(manifest_path) = manifest {
        verify_sidecar_against_manifest(&path, manifest_path).map_err(|e| {
            fail(format!(
                "SHA-256 manifest pin rejected {}: {e}",
                path.display()
            ))
        })?;
    }
    if manifest.is_none() || cfg!(windows) {
        verify_sidecar_before_spawn(&path).map_err(|e| {
            fail(format!(
                "Pre-spawn verification rejected {}: {e}",
                path.display()
            ))
        })?;
    }
    Ok(path)
}

/// Use the same pinned pack locations as Runtime Packs before looking for a bundled helper.
pub fn resolve_verified_sidecar(
    kind: CustodySidecarKind,
    data_dir: &Path,
) -> Result<PathBuf, CustodyBridgeError> {
    let exe = std::env::current_exe().ok();
    let env_override = env_override_binary(kind.env_var());
    #[cfg(debug_assertions)]
    let cwd = std::env::current_dir().ok();
    #[cfg(not(debug_assertions))]
    let cwd: Option<PathBuf> = None;
    let manifest = locate_bundled_manifest(exe.as_deref());
    if kind == CustodySidecarKind::CloakZcashWallet
        && env_override.is_none()
        && let Some(pin) = manifest.as_deref()
    {
        let mut roots = private_runtime_pack_roots(data_dir, exe.as_deref(), "anon_funds_zcash");
        roots.push(data_dir.join("zcash"));
        for root in roots {
            for name in kind.binary_names() {
                if let Ok(path) =
                    verify_resolved_sidecar_path(root.join(name), Some(pin), None, exe.as_deref())
                {
                    return Ok(path);
                }
            }
        }
    }
    let resolved = resolve_sidecar_path(
        exe.as_deref(),
        env_override.as_deref(),
        cwd.as_deref(),
        None,
        kind.binary_names(),
        kind.install_rel_dirs(),
        kind.dev_cwd_rel_dirs(),
        false,
        !cfg!(debug_assertions),
    )
    .ok_or_else(|| CustodyBridgeError::NotStaged {
        sidecar: kind.binary_stem().to_owned(),
        detail: format!(
            "{} binary not found in staged install directories.",
            kind.binary_stem()
        ),
    })?;
    verify_resolved_sidecar_path(
        resolved,
        manifest.as_deref(),
        env_override.as_deref(),
        exe.as_deref(),
    )
}

// ============================================================================
// Bounded, Deadlock-Free Stdio JSON-RPC Sidecar Process Supervisor
// ============================================================================

struct InFlightWaiter {
    expected_op_id: Option<String>,
    tx: mpsc::SyncSender<Result<Value, CustodyBridgeError>>,
}

pub(super) struct SupervisedSidecar {
    pub(super) instance_id: u64,
    kind: CustodySidecarKind,
    pub(super) binary_path: PathBuf,
    pub(super) tor_proxy_url: String,
    pub(super) tor_online: bool,
    alive: Arc<AtomicBool>,
    counted_active: AtomicBool,
    call_lock: Mutex<()>,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    job: Mutex<Option<ProcessJobObject>>,
    connect_bridge: Mutex<Option<TorConnectBridge>>,
    in_flight: Arc<Mutex<Option<InFlightWaiter>>>,
}

fn read_bounded_line(
    reader: &mut BufReader<impl Read>,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<usize, CustodyBridgeError> {
    out.clear();
    loop {
        let buf = reader
            .fill_buf()
            .map_err(|e| CustodyBridgeError::Io(format!("sidecar stdout read: {e}")))?;
        if buf.is_empty() {
            return Ok(out.len());
        }
        let nl = buf.iter().position(|&b| b == b'\n');
        let take = nl.map_or(buf.len(), |pos| pos + 1);
        if out.len().saturating_add(take) > max_bytes {
            if nl.is_some() {
                reader.consume(take);
            }
            return Err(CustodyBridgeError::Protocol(format!(
                "sidecar line exceeded {max_bytes}-byte safety cap"
            )));
        }
        out.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if nl.is_some() {
            return Ok(out.len());
        }
    }
}

fn finish_waiter(slot: &Mutex<Option<InFlightWaiter>>, result: Result<Value, CustodyBridgeError>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(waiter) = guard.take()
    {
        let _ = waiter.tx.try_send(result);
    }
}

fn parse_sidecar_frame(
    kind: CustodySidecarKind,
    raw: &[u8],
    expected_op_id: Option<&str>,
) -> Result<Option<Value>, CustodyBridgeError> {
    use CustodyBridgeError::{Protocol, SidecarRejected};
    let text = std::str::from_utf8(raw)
        .map_err(|_| Protocol("sidecar emitted non-UTF-8 stdout frame".into()))?
        .trim();
    if text.is_empty() {
        return Ok(None);
    }
    let Value::Object(mut obj) = serde_json::from_str(text)
        .map_err(|e| Protocol(format!("malformed sidecar JSON frame: {e}")))?
    else {
        return Err(Protocol("sidecar JSON frame must be an object".into()));
    };
    let rejected = |err: &Value, code: String, fallback: &str| SidecarRejected {
        code,
        message: j_str_or(err, "message", fallback),
    };
    if obj.contains_key("progress") && obj.len() == 1 {
        return Ok(None);
    }
    if obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0") {
        if let Some(err) = obj.get("error") {
            let code = err
                .get("code")
                .map(ToString::to_string)
                .unwrap_or_else(|| "rpc-error".into());
            return Err(rejected(err, code, "sidecar RPC error"));
        }
        if let Some(res) = obj.remove("result") {
            return Ok(Some(res));
        }
    }
    let zcash = kind == CustodySidecarKind::CloakZcashWallet
        || (obj.contains_key("schemaVersion") && obj.contains_key("opId"));
    let (default_code, default_msg, missing) = if zcash {
        if obj.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
            return Err(Protocol("Zcash sidecar schemaVersion must equal 1".into()));
        }
        if let Some(exp) = expected_op_id
            && obj.get("opId").and_then(Value::as_str) != Some(exp)
        {
            return Err(Protocol("Zcash sidecar opId mismatch".into()));
        }
        if obj.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(Some(obj.remove("result").unwrap_or(Value::Null)));
        }
        (
            "zcash-error",
            "Zcash sidecar rejected request",
            "Zcash sidecar response missing result/error",
        )
    } else {
        if let Some(ok) = obj.remove("ok") {
            return Ok(Some(ok));
        }
        (
            "wallet-error",
            "Wallet sidecar rejected request",
            "Unrecognized custody sidecar response envelope",
        )
    };
    if let Some(err) = obj.get("error") {
        return Err(rejected(
            err,
            j_str_or(err, "code", default_code),
            default_msg,
        ));
    }
    Err(Protocol(missing.into()))
}

fn copy_env_vars(cmd: &mut Command, keys: &[&str]) {
    for key in keys {
        if let Ok(val) = std::env::var(key)
            && !val.is_empty()
        {
            cmd.env(key, val);
        }
    }
}

impl SupervisedSidecar {
    fn spawn(
        kind: CustodySidecarKind,
        binary_path: PathBuf,
        data_dir: &Path,
        tor_proxy_url: String,
        tor_online: bool,
    ) -> Result<Arc<Self>, CustodyBridgeError> {
        let (verified_proxy, bridge, http_proxy_url) = if tor_online {
            let canonical = format!("socks5h://{}", parse_loopback_socks5(&tor_proxy_url)?);
            let b = TorConnectBridge::start(kind, &canonical)?;
            let url = b.http_proxy_url();
            (canonical, Some(b), url)
        } else {
            (
                BLACKHOLE_SOCKS5_PROXY.to_owned(),
                None,
                BLACKHOLE_HTTP_PROXY.to_owned(),
            )
        };
        let zcash_dir = data_dir.join("zcash");
        let _ = make_owner_only_dir(data_dir);
        let _ = make_owner_only_dir(&zcash_dir);

        let mut cmd = Command::new(&binary_path);
        cmd.env_clear()
            .env("ALL_PROXY", &verified_proxy)
            .env("HTTPS_PROXY", &http_proxy_url)
            .env("HTTP_PROXY", &http_proxy_url)
            .env(
                "CLOAK_WALLET_TOR_ACTIVE",
                if tor_online { "1" } else { "0" },
            )
            .env("CLOAK_PRIVATE_FUNDS_TOR_ONLY", "1")
            .env("CLOAK_APP_SUPPORT_DIR", data_dir)
            .env("CLOAK_ZCASH_DATA_DIR", &zcash_dir);
        #[cfg(unix)]
        copy_env_vars(&mut cmd, &["HOME", "TMPDIR", "LANG", "LC_ALL", "PATH"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
            copy_env_vars(
                &mut cmd,
                &["USERPROFILE", "SystemRoot", "TEMP", "TMP", "PATH"],
            );
        }
        #[cfg(debug_assertions)]
        copy_env_vars(
            &mut cmd,
            &[
                "CLOAK_WALLET_MOCK_HID_DEVICES",
                "CLOAK_NODE_BIN",
                "CLOAK_PRIVACY_POOLS_WORKER_DIR",
                "CLOAK_MOCK_SIDECAR_LOG",
            ],
        );
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = spawn_managed_child(cmd)
            .map_err(|e| CustodyBridgeError::Io(format!("spawn {}: {e}", kind.binary_stem())))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CustodyBridgeError::Io("sidecar stdio unavailable".into()));
        };
        let alive = Arc::new(AtomicBool::new(true));
        let in_flight: Arc<Mutex<Option<InFlightWaiter>>> = Arc::new(Mutex::new(None));
        let stderr_tail = Arc::new(Mutex::new(String::new()));

        if let Some(err_pipe) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            let _ = std::thread::Builder::new()
                .name(format!("cloak-{}-stderr", kind.binary_stem()))
                .spawn(move || {
                    let (mut reader, mut buf) = (BufReader::new(err_pipe), [0u8; 512]);
                    while let Ok(n) = reader.read(&mut buf)
                        && n > 0
                    {
                        if let Ok(mut g) = tail_ref.lock() {
                            g.push_str(&String::from_utf8_lossy(&buf[..n]));
                            if g.len() > MAX_STDERR_TAIL_BYTES {
                                let cut = g.ceil_char_boundary(g.len() - MAX_STDERR_TAIL_BYTES);
                                g.drain(..cut);
                            }
                        }
                    }
                });
        }

        ACTIVE_SIDECAR_COUNT.fetch_add(1, Ordering::AcqRel);
        let sup = Arc::new(Self {
            instance_id: NEXT_SIDECAR_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            kind,
            binary_path,
            tor_proxy_url: verified_proxy,
            tor_online,
            alive: Arc::clone(&alive),
            counted_active: AtomicBool::new(true),
            call_lock: Mutex::new(()),
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(child)),
            job: Mutex::new(job),
            connect_bridge: Mutex::new(bridge),
            in_flight: Arc::clone(&in_flight),
        });

        let weak_sup = Arc::downgrade(&sup);
        std::thread::Builder::new()
            .name(format!("cloak-{}-stdout", kind.binary_stem()))
            .spawn(move || {
                let (mut reader, mut line) = (BufReader::new(stdout), Vec::with_capacity(4096));
                let (err, reason) = loop {
                    match read_bounded_line(&mut reader, &mut line, MAX_SIDECAR_LINE_BYTES) {
                        Ok(0) => {
                            let diag = stderr_tail
                                .lock()
                                .ok()
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty());
                            let msg = match diag {
                                Some(d) => format!("{} exited ({d})", kind.binary_stem()),
                                None => {
                                    format!("{} closed stdout unexpectedly", kind.binary_stem())
                                }
                            };
                            break (
                                CustodyBridgeError::ExitedUnexpectedly(msg),
                                "custody sidecar closed stdout",
                            );
                        }
                        Ok(_) => {
                            let expected = in_flight
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().and_then(|w| w.expected_op_id.clone()));
                            let parsed = parse_sidecar_frame(kind, &line, expected.as_deref());
                            wipe_bytes(&mut line);
                            if let Some(res) = parsed.transpose() {
                                finish_waiter(&in_flight, res);
                            }
                        }
                        Err(err) => {
                            wipe_bytes(&mut line);
                            break (err, "stdout framing violation");
                        }
                    }
                };
                alive.store(false, Ordering::Release);
                finish_waiter(&in_flight, Err(err));
                if let Some(s) = weak_sup.upgrade() {
                    s.teardown_hard(reason);
                }
            })
            .map_err(|err| {
                sup.teardown_hard("stdout reader thread spawn failed");
                CustodyBridgeError::Io(format!("spawn {} stdout reader: {err}", kind.binary_stem()))
            })?;
        Ok(sup)
    }

    pub(super) fn is_running(&self) -> bool {
        if !self.alive.load(Ordering::Acquire) {
            return false;
        }
        let mut g = lock_unpoison(&self.child);
        let running = g.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !running {
            *g = None;
            self.alive.store(false, Ordering::Release);
        }
        running
    }

    pub(super) fn call_request(
        &self,
        op: &str,
        mut request: Value,
        expected_op_id: Option<String>,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let bytes = serde_json::to_vec(&request);
        wipe_json_strings(&mut request);
        let bytes = bytes.map_err(|e| {
            let pfx = if expected_op_id.is_some() {
                "zcash "
            } else {
                ""
            };
            proto_err(format!("serialize {pfx}{op}: {e}"))
        })?;
        Ok((
            self.call_line(bytes, expected_op_id, timeout)?,
            self.instance_id,
        ))
    }

    fn call_line(
        &self,
        mut payload: Vec<u8>,
        expected_op_id: Option<String>,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        if !payload.ends_with(b"\n") {
            payload.push(b'\n');
        }
        let _serial = lock_unpoison(&self.call_lock);
        if !self.is_running() {
            wipe_bytes(&mut payload);
            return Err(CustodyBridgeError::ExitedUnexpectedly(format!(
                "{} is not running",
                self.kind.binary_stem()
            )));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        *lock_unpoison(&self.in_flight) = Some(InFlightWaiter { expected_op_id, tx });
        let write_res = match lock_unpoison(&self.stdin).as_mut() {
            Some(pipe) => {
                write_flush(pipe, &payload).map_err(|e| io_err(format!("sidecar stdin write: {e}")))
            }
            None => Err(CustodyBridgeError::TornDown(
                "sidecar stdin closed by teardown".into(),
            )),
        };
        wipe_bytes(&mut payload);
        if let Err(err) = write_res {
            *lock_unpoison(&self.in_flight) = None;
            return Err(err);
        }
        match rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                *lock_unpoison(&self.in_flight) = None;
                self.teardown_hard("request timeout");
                Err(CustodyBridgeError::Timeout(format!(
                    "{} did not reply within {}s",
                    self.kind.binary_stem(),
                    timeout.as_secs()
                )))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CustodyBridgeError::TornDown(
                "custody sidecar reader channel closed".into(),
            )),
        }
    }

    fn teardown_hard(&self, reason: &str) {
        self.alive.store(false, Ordering::Release);
        if self.counted_active.swap(false, Ordering::AcqRel) {
            ACTIVE_SIDECAR_COUNT.fetch_sub(1, Ordering::AcqRel);
        }
        finish_waiter(
            &self.in_flight,
            Err(CustodyBridgeError::TornDown(reason.to_owned())),
        );
        clear_opt(&self.connect_bridge);
        if let Ok(mut g) = self.child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
        clear_opt(&self.job);
        clear_opt(&self.stdin);
    }
}

impl Drop for SupervisedSidecar {
    fn drop(&mut self) {
        self.teardown_hard("custody sidecar dropped");
    }
}

pub(super) struct CustodyPosture {
    pub(super) locked: bool,
    pub(super) offline: bool,
    pub(super) profile: SecurityProfile,
    pub(super) profile_wire: String,
    pub(super) tor_available: bool,
    pub(super) sgen: u64,
    pub(super) epoch: u64,
    pub(super) fixture_mode: bool,
}

impl CustodyPosture {
    fn read(g: &ServiceInner) -> Self {
        Self {
            locked: !g.is_private_unlocked(),
            offline: g.meta.offline_session_enforced,
            profile: wire_to_profile(&g.meta.security_profile),
            profile_wire: g.meta.security_profile.clone(),
            tor_available: g.meta.tor_available,
            sgen: g.meta.service_generation,
            epoch: g.meta.policy_epoch,
            fixture_mode: g.fixture_mode,
        }
    }

    pub(super) fn network_blocked(&self) -> bool {
        self.offline || self.profile == SecurityProfile::LocalOnly
    }

    fn teardown_reason(&self, slot: &ServiceCustodySlot) -> Option<(&'static str, bool)> {
        let sgen = slot.attached_session_gen.load(Ordering::Acquire);
        let ep = slot.attached_policy_epoch.load(Ordering::Acquire);
        if self.offline {
            Some(("Offline Session enforced", false))
        } else if self.profile == SecurityProfile::LocalOnly {
            Some(("Local only security profile active", false))
        } else if self.locked {
            Some(("Private Funds session locked", false))
        } else if sgen != 0 && self.sgen != sgen {
            Some(("Service generation changed", false))
        } else if ep != 0 && self.epoch != ep {
            Some(("Security policy epoch changed", false))
        } else if !self.tor_available && slot.has_running_sidecars(true) {
            Some(("Private Funds Tor circuit dropped", true))
        } else {
            None
        }
    }
}

pub(super) struct ServiceCustodySlot {
    pub(super) data_dir: PathBuf,
    sidecars: [Mutex<Option<Arc<SupervisedSidecar>>>; 2],
    #[cfg(unix)]
    tor_resolver: Mutex<Option<TorSocksResolver>>,
    pub(super) cached_tor_endpoint: Mutex<Option<String>>,
    pub(super) wallet_opened: Mutex<Option<OpenedWalletSession>>,
    pub(super) zcash_opened: Mutex<Option<OpenedZcashSession>>,
    attached_session_gen: AtomicU64,
    attached_policy_epoch: AtomicU64,
    watchdog_running: AtomicBool,
    watchdog_wake_tx: smol::channel::Sender<()>,
    watchdog_wake_rx: smol::channel::Receiver<()>,
}

impl ServiceCustodySlot {
    fn new(data_dir: PathBuf) -> Self {
        let (watchdog_wake_tx, watchdog_wake_rx) = smol::channel::bounded(1);
        Self {
            data_dir,
            sidecars: [Mutex::new(None), Mutex::new(None)],
            #[cfg(unix)]
            tor_resolver: Mutex::new(None),
            cached_tor_endpoint: Mutex::new(None),
            wallet_opened: Mutex::new(None),
            zcash_opened: Mutex::new(None),
            attached_session_gen: AtomicU64::new(0),
            attached_policy_epoch: AtomicU64::new(0),
            watchdog_running: AtomicBool::new(false),
            watchdog_wake_tx,
            watchdog_wake_rx,
        }
    }

    fn holder(&self, kind: CustodySidecarKind) -> &Mutex<Option<Arc<SupervisedSidecar>>> {
        &self.sidecars[kind as usize]
    }

    pub(super) fn running(&self, kind: CustodySidecarKind) -> Option<Arc<SupervisedSidecar>> {
        self.holder(kind)
            .lock()
            .ok()?
            .as_ref()
            .filter(|s| s.is_running())
            .cloned()
    }

    pub(super) fn opened_if_running<T: Clone>(
        &self,
        kind: CustodySidecarKind,
        slot: &Mutex<Option<T>>,
        id_of: impl Fn(&T) -> u64,
    ) -> Option<T> {
        let id = self.running(kind)?.instance_id;
        slot.lock()
            .ok()?
            .as_ref()
            .filter(|o| id_of(o) == id)
            .cloned()
    }

    fn has_running_sidecars(&self, online_only: bool) -> bool {
        CustodySidecarKind::ALL.into_iter().any(|k| {
            self.running(k)
                .is_some_and(|s| !online_only || s.tor_online)
        })
    }

    fn clear_opened(&self, kind: CustodySidecarKind) {
        match kind {
            CustodySidecarKind::CloakWallet => clear_opt(&self.wallet_opened),
            CustodySidecarKind::CloakZcashWallet => clear_opt(&self.zcash_opened),
        }
    }

    fn teardown_hard(&self, reason: &str) {
        for kind in CustodySidecarKind::ALL {
            if let Ok(mut g) = self.holder(kind).lock()
                && let Some(sup) = g.take()
            {
                sup.teardown_hard(reason);
            }
            self.clear_opened(kind);
        }
        #[cfg(unix)]
        clear_opt(&self.tor_resolver);
        let _ = self.watchdog_wake_tx.try_send(());
    }

    fn clear_cached_tor(&self) {
        clear_opt(&self.cached_tor_endpoint);
        #[cfg(unix)]
        clear_opt(&self.tor_resolver);
        let _ = self.watchdog_wake_tx.try_send(());
    }

    pub(super) fn resolve_tor_proxy_url(
        &self,
        require_live_tor: bool,
        service_tor_available: bool,
    ) -> Result<(String, bool), CustodyBridgeError> {
        let raw_ep = service_tor_available
            .then(|| {
                self.cached_tor_endpoint
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .or_else(|| {
                        let probed = probe_private_funds_tor_socks(&self.data_dir);
                        if let Some(ref ep) = probed
                            && let Ok(mut g) = self.cached_tor_endpoint.lock()
                        {
                            *g = Some(ep.clone());
                        }
                        probed
                    })
            })
            .flatten();
        let Some(raw) = raw_ep else {
            return if !require_live_tor {
                Ok((BLACKHOLE_SOCKS5_PROXY.to_owned(), false))
            } else if !service_tor_available {
                Err(tor_err(TOR_UNAVAILABLE_ERR))
            } else {
                Err(tor_err(
                    "No live Private Funds Tor SOCKS5 circuit available; clearnet fallback blocked.",
                ))
            };
        };
        #[cfg(unix)]
        let raw = if let Some(rest) = raw.trim().strip_prefix("unix:") {
            let sock = rest.strip_prefix("//").unwrap_or(rest);
            if sock.is_empty()
                || !sock.starts_with('/')
                || sock.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return Err(tor_err("Tor Unix socket proxy must be an absolute path."));
            }
            validate_managed_tor_unix_socket(Path::new(sock))?;
            let mut g = lock_unpoison(&self.tor_resolver);
            let resolver = g.get_or_insert_with(|| TorSocksResolver::new(None));
            resolver.set(Some(format!("unix://{sock}")));
            resolver
                .resolve_proxy_url("Private Funds Tor Unix socket unavailable")
                .map_err(tor_err)?
        } else {
            raw
        };
        Ok((format!("socks5h://{}", parse_loopback_socks5(&raw)?), true))
    }
}

impl Drop for ServiceCustodySlot {
    fn drop(&mut self) {
        self.teardown_hard("service custody slot dropped");
    }
}

static SERVICE_CUSTODY_SLOTS: crate::service::ServiceSlotMap<Arc<ServiceCustodySlot>> =
    crate::service::ServiceSlotMap::new();

pub(super) fn custody_slot_for_service(svc: &DesktopService) -> Arc<ServiceCustodySlot> {
    SERVICE_CUSTODY_SLOTS.get_or_init(svc, |dir| Arc::new(ServiceCustodySlot::new(dir.to_owned())))
}

fn ensure_custody_watchdog(svc: &DesktopService, slot: &Arc<ServiceCustodySlot>) {
    let claim = |s: &ServiceCustodySlot| {
        s.watchdog_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    };
    if !claim(slot) {
        return;
    }
    let (svc_weak, slot_weak) = (Arc::downgrade(&svc.inner), Arc::downgrade(slot));
    let slot_wake_rx = slot.watchdog_wake_rx.clone();
    let sub = svc.subscribe(8);
    let wakeup_rx = sub.lock().map(|s| s.wakeup_receiver()).ok();
    let spawned = std::thread::Builder::new()
        .name("cloak-custody-watchdog".into())
        .spawn(move || {
            let _keep_sub = sub;
            let mut poll_interval = Duration::from_millis(25);
            loop {
                let woke = smol::block_on(smol::future::race(
                    async {
                        match &wakeup_rx {
                            Some(rx) => {
                                smol::future::race(
                                    async {
                                        let _ = rx.recv().await;
                                    },
                                    async {
                                        let _ = slot_wake_rx.recv().await;
                                    },
                                )
                                .await;
                            }
                            None => {
                                let _ = slot_wake_rx.recv().await;
                            }
                        }
                        true
                    },
                    async {
                        smol::Timer::after(poll_interval).await;
                        false
                    },
                ));
                if let Some(ref rx) = wakeup_rx {
                    while rx.try_recv().is_ok() {}
                }
                while slot_wake_rx.try_recv().is_ok() {}
                poll_interval = if woke {
                    Duration::from_millis(25)
                } else {
                    (poll_interval * 2).min(Duration::from_millis(250))
                };
                let Some(slot_s) = slot_weak.upgrade() else {
                    break;
                };
                if !slot_s.has_running_sidecars(false) {
                    slot_s.watchdog_running.store(false, Ordering::Release);
                    if slot_s.has_running_sidecars(false) && claim(&slot_s) {
                        continue;
                    }
                    break;
                }
                let reason = match svc_weak.upgrade() {
                    None => Some(("DesktopService dropped", false)),
                    Some(inner) => {
                        CustodyPosture::read(&lock_unpoison(&inner)).teardown_reason(&slot_s)
                    }
                };
                if let Some((why, tor_dropped)) = reason {
                    if tor_dropped {
                        slot_s.clear_cached_tor();
                    }
                    slot_s.teardown_hard(why);
                    slot_s.watchdog_running.store(false, Ordering::Release);
                    if svc_weak.strong_count() == 0 {
                        SERVICE_CUSTODY_SLOTS.prune();
                        break;
                    }
                    if slot_s.has_running_sidecars(false) && claim(&slot_s) {
                        continue;
                    }
                    break;
                }
            }
        });
    if spawned.is_err() {
        slot.watchdog_running.store(false, Ordering::Release);
    }
}

impl DesktopService {
    pub(super) fn custody_posture(&self) -> CustodyPosture {
        CustodyPosture::read(&self.wallet_lock())
    }

    pub(super) fn opened_wallet_address(&self) -> Option<String> {
        custody_slot_for_service(self)
            .wallet_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|w| w.public_address.clone()))
    }

    #[cfg(feature = "pack-private-crypto")]
    pub(crate) fn active_evm_wallet_address(&self) -> Option<String> {
        self.opened_wallet_address()
    }

    /// Signs a UTF-8 EIP-191 personal message inside the supervised `cloak-wallet` sidecar
    /// without exposing private keys to the desktop host.
    #[cfg(feature = "pack-private-crypto")]
    pub(crate) fn wallet_personal_sign_message(
        &self,
        message: &str,
        expected_address: Option<&str>,
        purpose: &str,
    ) -> Result<(String, String), ServiceError> {
        let val = self.wallet_rpc(
            "personalSignMessage",
            json!({
                "message": message,
                "expectedAddress": expected_address,
                "purpose": purpose,
            }),
            false,
        )?;
        let addr = super::j_nonempty(&val, "address")
            .ok_or_else(|| {
                ServiceError::Runtime("cloak-wallet reply missing signer address.".into())
            })?
            .to_owned();
        let sig = super::j_nonempty(&val, "signatureHex")
            .ok_or_else(|| {
                ServiceError::Runtime("cloak-wallet reply missing signatureHex.".into())
            })?
            .to_owned();
        Ok((addr, sig))
    }

    /// Builds Ledger/Trezor USB HID personal-message packets and/or verifies a hardware signature
    /// via `cloak-wallet`'s `hardwareSignMessage` op.
    #[cfg(feature = "pack-private-crypto")]
    pub(crate) fn wallet_hardware_sign_message(&self, req: Value) -> Result<Value, ServiceError> {
        self.wallet_rpc("hardwareSignMessage", req, false)
            .map_err(Into::into)
    }

    /// Returns whether `DesktopService` currently tracks an opaque owned-clipboard marker.
    pub fn has_owned_clipboard_secret(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|g| g.meta.owned_clipboard_token.is_some())
    }

    /// Immediately hard-kills and reaps all supervised custody sidecars for this service.
    pub fn teardown_custody_sidecars(&self, reason: &str) {
        if ACTIVE_SIDECAR_COUNT.load(Ordering::Acquire) != 0 {
            custody_slot_for_service(self).teardown_hard(reason);
        }
    }

    /// Clears any cached Private Funds Tor endpoint and Unix bridge for this service if a custody
    /// slot already exists (zero allocation when idle). Must be called after dropping `ServiceInner`.
    pub(crate) fn clear_custody_cached_tor(&self) {
        if let Some(slot) = SERVICE_CUSTODY_SLOTS.get(self) {
            slot.clear_cached_tor();
        }
    }

    /// Records the latest reachable Private Funds Tor SOCKS5 endpoint (or `None` when Tor stops).
    pub fn record_private_funds_tor_endpoint(&self, endpoint: Option<String>) {
        let slot = custody_slot_for_service(self);
        if let Ok(mut g) = slot.cached_tor_endpoint.lock() {
            *g = endpoint.clone();
        }
        if endpoint.is_none() {
            slot.teardown_hard("Private Funds Tor endpoint cleared");
        }
    }

    /// Side-effect-free readiness status for a custody sidecar binary.
    pub fn custody_sidecar_status(&self, kind: CustodySidecarKind) -> CustodySidecarStatus {
        let slot = custody_slot_for_service(self);
        let mk = |staged, running, binary_path, detail| CustodySidecarStatus {
            kind,
            staged,
            verified: staged,
            running,
            binary_path,
            detail,
        };
        if let Some(s) = slot.running(kind) {
            return mk(
                true,
                true,
                Some(s.binary_path.display().to_string()),
                format!("Verified {} custody sidecar attached.", kind.binary_stem()),
            );
        }
        match resolve_verified_sidecar(kind, &slot.data_dir) {
            Ok(p) => mk(
                true,
                false,
                Some(p.display().to_string()),
                format!(
                    "Verified {} staged on disk (standby until needed).",
                    kind.binary_stem()
                ),
            ),
            Err(CustodyBridgeError::NotStaged { detail, .. }) => mk(
                false,
                false,
                None,
                format!("Custody sidecar not staged — {detail}"),
            ),
            Err(err) => mk(false, false, None, err.to_string()),
        }
    }

    pub(crate) fn check_production_custody_ready_for_rail(
        &self,
        rail: RailKind,
    ) -> Result<(), ServiceError> {
        let kind = match rail {
            RailKind::ZcashShielded => CustodySidecarKind::CloakZcashWallet,
            _ => CustodySidecarKind::CloakWallet,
        };
        let p = self.custody_posture();
        if p.locked {
            return Err(ServiceError::Locked(
                "Private Funds is locked; unlock with fresh owner presence.".into(),
            ));
        }
        if p.network_blocked() {
            return Err(blocked(
                "Custody dispatch blocked in Local only or Offline Session.",
            ));
        }
        if !p.tor_available {
            return Err(worker_err(TOR_UNAVAILABLE_ERR));
        }
        resolve_verified_sidecar(kind, &custody_slot_for_service(self).data_dir)?;
        Ok(())
    }

    pub(crate) fn verify_and_consume_presence(
        &self,
        presence: &PresenceEvidence,
        audit_kind: &str,
        audit_msg: &str,
    ) -> Result<(u64, u64), ServiceError> {
        let mut g = self.wallet_lock();
        g.require_wallet_unlocked()?;
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
            g.audit(
                "private_funds",
                0,
                "presence_denied",
                "Rejected Private Funds custody request with stale, replayed, or denied presence.",
            );
            return Err(ServiceError::PresenceFailed(
                presence
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Fresh OS owner presence is required.".into()),
            ));
        }
        g.audit("private_funds", 0, audit_kind, audit_msg);
        Ok((g.meta.service_generation, g.meta.policy_epoch))
    }

    pub(super) fn authorize_recovery(
        &self,
        presence: &PresenceEvidence,
        purpose: &str,
    ) -> Result<(), ServiceError> {
        self.verify_and_consume_presence(
            presence,
            "presence_authorized",
            &format!("Authorized {purpose}."),
        )?;
        Ok(())
    }

    pub(super) fn record_custody_success(&self, action: &str, message: &str) {
        self.wallet_lock()
            .audit("private_funds", 0, action, message);
    }

    pub(super) fn acquire_sidecar(
        &self,
        kind: CustodySidecarKind,
        require_live_tor: bool,
    ) -> Result<Arc<SupervisedSidecar>, CustodyBridgeError> {
        let p = self.custody_posture();
        if p.locked {
            return Err(CustodyBridgeError::PostureBlocked(
                "Private Funds is locked.".into(),
            ));
        }
        if p.network_blocked() {
            return Err(CustodyBridgeError::PostureBlocked(
                "Private Funds custody sidecars are blocked in Local only / Offline Session."
                    .into(),
            ));
        }
        if require_live_tor && !p.tor_available {
            return Err(CustodyBridgeError::TorRequired(TOR_UNAVAILABLE_ERR.into()));
        }
        let slot = custody_slot_for_service(self);
        let (proxy_url, tor_online) =
            slot.resolve_tor_proxy_url(require_live_tor, p.tor_available)?;
        let bin_path = resolve_verified_sidecar(kind, &slot.data_dir)?;

        let mut guard = lock_unpoison(slot.holder(kind));
        if let Some(existing) = guard.as_ref() {
            let same_gen = slot.attached_session_gen.load(Ordering::Acquire) == p.sgen
                && slot.attached_policy_epoch.load(Ordering::Acquire) == p.epoch;
            if existing.is_running()
                && same_gen
                && existing.tor_proxy_url == proxy_url
                && existing.tor_online == tor_online
                && existing.binary_path == bin_path
            {
                return Ok(Arc::clone(existing));
            }
            existing.teardown_hard("restarting custody sidecar for new generation or Tor proxy");
            *guard = None;
            slot.clear_opened(kind);
        }

        let spawned =
            SupervisedSidecar::spawn(kind, bin_path, &slot.data_dir, proxy_url, tor_online)?;
        slot.attached_session_gen.store(p.sgen, Ordering::Release);
        slot.attached_policy_epoch.store(p.epoch, Ordering::Release);
        *guard = Some(Arc::clone(&spawned));
        drop(guard);

        let now = self.custody_posture();
        if now.locked || now.network_blocked() || now.sgen != p.sgen || now.epoch != p.epoch {
            slot.teardown_hard("Posture changed during sidecar spawn");
            return Err(CustodyBridgeError::PostureBlocked(
                "Session posture changed during custody sidecar startup.".into(),
            ));
        }
        if tor_online && !now.tor_available {
            slot.clear_cached_tor();
            slot.teardown_hard("Tor dropped during sidecar spawn");
            return Err(tor_err(
                "Private Funds Tor circuit dropped during sidecar startup.",
            ));
        }
        ensure_custody_watchdog(self, &slot);
        Ok(spawned)
    }

    pub(super) fn wallet_rpc(
        &self,
        op: &str,
        req: Value,
        tor: bool,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_wallet_json(op, req, tor, DEFAULT_RPC_TIMEOUT)
    }

    pub(super) fn zcash_rpc(
        &self,
        op: &str,
        params: Value,
        tor: bool,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_zcash_op(op, params, tor, DEFAULT_RPC_TIMEOUT)
    }

    pub(super) fn call_wallet_json_with_id(
        &self,
        op: &str,
        mut request: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let sidecar = self
            .acquire_sidecar(CustodySidecarKind::CloakWallet, require_live_tor)
            .inspect_err(|_| wipe_json_strings(&mut request))?;
        request["op"] = Value::String(op.to_owned());
        sidecar.call_request(op, request, None, timeout)
    }

    pub(super) fn call_wallet_json(
        &self,
        op: &str,
        request: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_wallet_json_with_id(op, request, require_live_tor, timeout)
            .map(|(v, _)| v)
    }

    pub(super) fn call_zcash_op_with_id(
        &self,
        op: &str,
        mut params: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<(Value, u64), CustodyBridgeError> {
        let sidecar = self
            .acquire_sidecar(CustodySidecarKind::CloakZcashWallet, require_live_tor)
            .inspect_err(|_| wipe_json_strings(&mut params))?;
        let wallet_id = custody_slot_for_service(self)
            .zcash_opened
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|z| z.wallet_id.clone()))
            .unwrap_or_else(|| "default".into());
        let sgen = self.custody_posture().sgen;
        let op_id = Uuid::new_v4().to_string();
        let req = json!({
            "schemaVersion": 1,
            "opId": op_id,
            "walletId": wallet_id,
            "network": "testnet",
            "sessionGeneration": sgen,
            "op": op,
            "params": params,
        });
        sidecar.call_request(op, req, Some(op_id), timeout)
    }

    pub(super) fn call_zcash_op(
        &self,
        op: &str,
        params: Value,
        require_live_tor: bool,
        timeout: Duration,
    ) -> Result<Value, CustodyBridgeError> {
        self.call_zcash_op_with_id(op, params, require_live_tor, timeout)
            .map(|(v, _)| v)
    }

    pub(super) fn build_allowance_revoke(
        &self,
        chain_id: u64,
        token: &str,
        spender: &str,
        sec_profile: &str,
    ) -> Result<(Value, Value), CustodyBridgeError> {
        let built = self.wallet_rpc(
            "allowanceRevokeBuild",
            json!({
                "chainId": chain_id,
                "token": token,
                "spender": spender,
                "populateLiveParams": true,
                "simulate": true,
                "securityProfile": sec_profile,
            }),
            true,
        )?;
        let tx = built
            .get("tx")
            .cloned()
            .ok_or_else(|| proto_err("Sidecar revoke build missing tx."))?;
        let binding = built
            .get("preview")
            .and_then(|p| p.get("binding"))
            .cloned()
            .ok_or_else(|| proto_err("Sidecar revoke build missing review binding."))?;
        Ok((tx, binding))
    }

    pub(super) fn wallet_preview_op(
        &self,
        op: &'static str,
        chain: Option<u64>,
        expected_session: Option<Uuid>,
        fields: Value,
    ) -> Result<(Value, OpenedWalletSession), ServiceError> {
        self.wallet_preview_op_timeout(op, chain, expected_session, fields, DEFAULT_RPC_TIMEOUT)
    }

    pub(super) fn wallet_preview_op_timeout(
        &self,
        op: &'static str,
        chain: Option<u64>,
        expected_session: Option<Uuid>,
        fields: Value,
        timeout: Duration,
    ) -> Result<(Value, OpenedWalletSession), ServiceError> {
        let slot = custody_slot_for_service(self);
        let session = || {
            let p = self.custody_posture();
            if p.locked {
                return Err(ServiceError::Locked("Private Funds".into()));
            }
            if p.fixture_mode || !p.tor_available || p.network_blocked() {
                return Err(blocked("Connect Private Funds through Tor."));
            }
            let opened = slot
                .wallet_opened
                .lock()
                .ok()
                .and_then(|w| w.clone())
                .filter(|w| chain.is_none_or(|id| id == w.chain_id))
                .filter(|w| expected_session.is_none_or(|id| id == w.session))
                .ok_or_else(|| blocked("Open the wallet on the selected network."))?;
            Ok(((p.sgen, p.epoch), opened))
        };
        let (version, wallet) = session()?;
        if !fields.is_object() {
            return Err(worker_err("Invalid wallet request."));
        }
        let (reply, instance) = self.call_wallet_json_with_id(op, fields, true, timeout)?;
        let (current, opened) = session()?;
        if version != current
            || instance != wallet.instance_id
            || wallet != opened
            || reply["routedViaTor"] == false
        {
            return Err(blocked("Wallet connection changed. Refresh and try again."));
        }
        Ok((reply, wallet))
    }

    pub(super) fn bind_prepared_plan<T: Serialize>(
        &self,
        req: &PrivateClearSignRequest,
        prepared: &T,
        wallet: OpenedWalletSession,
        session: Uuid,
        extra_ack: Option<(&str, &str)>,
    ) -> Result<(PrivateClearSignPlan, (OpenedWalletSession, String)), ServiceError> {
        let mut plan = self.build_private_clear_sign_review(req)?;
        if let Some((id, label)) = extra_ack {
            plan.required_acks.push((id.into(), label.into()));
        }
        plan.plan_jcs_sha256 = sha256_prefixed_jcs(&(
            &plan.plan_jcs_sha256,
            prepared,
            wallet.instance_id,
            &wallet.wallet_id,
            &wallet.public_address,
            session,
        ))?;
        plan.approval_binding
            .artifact_or_args_sha256
            .clone_from(&plan.plan_jcs_sha256);
        let digest = sha256_prefixed_jcs(&(&plan, prepared))?;
        Ok((plan, (wallet, digest)))
    }

    pub(super) fn verify_bound_prepared_plan<T: Serialize>(
        plan: &PrivateClearSignPlan,
        prepared: Option<&T>,
        binding: Option<&(OpenedWalletSession, String)>,
        expires_at_unix: Option<i64>,
        acknowledgments: &BTreeSet<String>,
        extra_ack: Option<&str>,
        expired_msg: &str,
    ) -> Result<(), ServiceError> {
        let stale = || blocked("Wallet or plan changed. Prepare a fresh review.");
        let item = prepared.ok_or_else(stale)?;
        let (_, digest) = binding.ok_or_else(stale)?;
        if expires_at_unix.is_some_and(|exp| exp <= Utc::now().timestamp()) {
            return Err(blocked(expired_msg));
        }
        let all_acks = plan
            .required_acks
            .iter()
            .all(|(id, _)| acknowledgments.contains(id));
        if &sha256_prefixed_jcs(&(plan, item))? != digest
            || !all_acks
            || extra_ack.is_some_and(|id| !acknowledgments.contains(id))
        {
            return Err(stale());
        }
        Ok(())
    }

    pub(super) fn acquire_bound_wallet_sidecar(
        &self,
        binding: Option<&(OpenedWalletSession, String)>,
    ) -> Result<Arc<SupervisedSidecar>, ServiceError> {
        let stale = || blocked("Wallet or plan changed. Prepare a fresh review.");
        let sidecar = self
            .acquire_sidecar(CustodySidecarKind::CloakWallet, true)
            .map_err(|_| stale())?;
        let slot = custody_slot_for_service(self);
        let (wallet, _) = binding.ok_or_else(stale)?;
        if !sidecar.is_running()
            || sidecar.instance_id != wallet.instance_id
            || slot.wallet_opened.lock().expect("wallet session").as_ref() != Some(wallet)
        {
            return Err(stale());
        }
        Ok(sidecar)
    }
}
