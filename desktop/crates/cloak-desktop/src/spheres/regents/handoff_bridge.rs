//! `cloak-handoff` Phone Companion sidecar bridge & session state with strict lock separation:
//! `active_child` is NEVER held across blocking stdio I/O, so policy teardown, timeout watchdogs,
//! and `Drop` terminate the child immediately.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use cloak_core::security_profile::SecurityProfile;
use cloak_core::sidecar_integrity::{locate_installed_sidecar, verify_sidecar_before_spawn};
use cloak_core::storage::{
    ProcessJobObject, SecretStore, read_bounded_regular_file_if_present, reject_symlink_path,
    spawn_managed_child, write_owner_only_atomically,
};
use cloak_core::trust_bundle::{encode_standard_base64, sha256_hex};
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::workspace_agent::execution_guest::manifest::resolve_non_symlink_path;
use cloak_desktop_service::domains::workspace_agent::project_commit::ProjectRoot;
use cloak_ui_kit::QrMatrix;
use gpui_kit::Task;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::spheres::shared_integration::{ensure, wipe_bytes};

const KEY_DOMAIN: &[u8] = b"regents-cloak/phone-handoff/key/v1";
const KEY_FILE: &str = "phone-handoff.key";
const STORE_FILE: &str = "phone-handoff.sealed";
const TAILSCALE_FILE: &str = "phone-handoff-tailscale.txt";
const TLS_KEY: &str = "phone-handoff.sealed.tls.key";
const TLS_CERT: &str = "phone-handoff.sealed.tls.crt";
const PAIRING_FILES: [&str; 5] = [STORE_FILE, TAILSCALE_FILE, TLS_KEY, TLS_CERT, KEY_FILE];
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(15);
const PAUSED_MSG: &str = "Phone Companion paused by privacy policy.";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompanionPairedDevice {
    pub name: String,
    pub id: String,
    #[serde(default)]
    pub device_kind: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub has_public_key: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct HandoffWireStatus {
    pub name: Option<String>,
    pub pending: Option<String>,
    #[serde(rename = "requestID")]
    pub request_id: Option<String>,
    pub devices: Vec<CompanionPairedDevice>,
    pub inbox: Vec<CompanionItem>,
    pub approvals: Vec<CompanionItem>,
    pub inviting: bool,
    pub has_guardian_bundle: bool,
    pub tailscale_origin: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CompanionItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone)]
pub(crate) struct CompanionInvite {
    pub url: String,
    pub qr_matrix: Option<Arc<QrMatrix>>,
    pub spki_pin: Option<String>,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
    pub expires_at_unix: i64,
}

impl CompanionInvite {
    pub fn refresh_expiry(&mut self, now: i64) -> bool {
        let live = now < self.expires_at_unix;
        if !live {
            self.qr_matrix = None;
        }
        live
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoCompanionRequest {
    ticket: String,
    operation: String,
    #[serde(default)]
    aztec_session_id: Option<String>,
    #[serde(default)]
    raw_payload: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoCompanionDelivery {
    #[serde(default)]
    request: Option<GoCompanionRequest>,
}

#[derive(Debug, Clone)]
pub(crate) struct CompanionStatusOutcome {
    pub action: Option<Value>,
    pub lan_origin: Option<String>,
    pub fingerprint: Option<String>,
    pub wire: HandoffWireStatus,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum GuardianStatus {
    #[default]
    Unknown,
    Empty,
    Staged,
    ConfirmClear,
}

#[derive(Default)]
pub(crate) struct CompanionSession {
    pub fingerprint: Option<String>,
    pub paired_device: Option<String>,
    pub devices: Vec<CompanionPairedDevice>,
    pub inbox: Vec<CompanionItem>,
    pub approvals: Vec<CompanionItem>,
    pub guardian: GuardianStatus,
    pub pending_device: Option<String>,
    pub pending_request_id: Option<String>,
    pub invite: Option<CompanionInvite>,
    pub invite_deadline: Option<i64>,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
}

pub(crate) struct CompanionUiState {
    pub bridge: Arc<HandoffBridge>,
    pub gen_id: u64,
    pub available: bool,
    pub data: CompanionSession,
    pub revoked: BTreeSet<String>,
    pub cancelled: BTreeSet<String>,
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    pub task: Option<Task<()>>,
    pub task_requires_online: bool,
    pub poll_task: Option<Task<()>>,
    pub callback_task: Option<Task<()>>,
}

impl CompanionUiState {
    pub fn new(service: &DesktopService) -> Self {
        let bridge = HandoffBridge::new(service.data_dir(), service.is_fixture_mode());
        Self {
            available: bridge.available(),
            bridge,
            gen_id: 1,
            data: CompanionSession::default(),
            revoked: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            busy: None,
            error: None,
            task: None,
            task_requires_online: false,
            poll_task: None,
            callback_task: None,
        }
    }

    pub fn clear_invite(&mut self) {
        self.poll_task = None;
        self.data.invite = None;
    }

    pub fn needs_teardown(&self, locked: bool) -> bool {
        self.data.invite.is_some()
            || self.data.pending_device.is_some()
            || ((locked || self.task_requires_online)
                && (self.busy.is_some() || self.task.is_some()))
            || self.poll_task.is_some()
            || self.callback_task.is_some()
            || self.bridge.is_running()
    }

    pub fn cancel_guardian_clear(&mut self) {
        if self.data.guardian == GuardianStatus::ConfirmClear {
            self.data.guardian = GuardianStatus::Staged;
        }
    }

    pub fn pause(&mut self) {
        self.cancel_guardian_clear();
        self.gen_id = self.gen_id.saturating_add(1);
        self.task = None;
        self.poll_task = None;
        self.callback_task = None;
        self.busy = None;
    }

    pub fn teardown(&mut self) {
        self.pause();
        self.data = CompanionSession::default();
        self.bridge.shutdown_async();
    }

    pub fn apply_wire(&mut self, mut wire: HandoffWireStatus) {
        let id = wire.request_id.as_deref().unwrap_or_default();
        let legacy = wire
            .name
            .filter(|_| wire.devices.is_empty() && !self.revoked.contains(id));
        wire.devices.retain(|d| !self.revoked.contains(&d.id));
        self.data.paired_device = wire.devices.first().map(|d| d.name.clone()).or(legacy);
        self.data.devices = wire.devices;
        self.data.inbox = wire.inbox;
        wire.approvals
            .retain(|a| a.status == "pending" && !self.cancelled.contains(&a.id));
        self.data.approvals = wire.approvals;
        self.data.pending_device = wire.pending.filter(|_| {
            self.data
                .invite_deadline
                .is_none_or(|end| chrono::Utc::now().timestamp() < end)
        });
        self.data.pending_request_id = self.data.pending_device.as_ref().and(wire.request_id);
        if let Some(ts) = wire.tailscale_origin.filter(|s| !s.trim().is_empty()) {
            self.data.tailscale_origin = Some(ts);
        }
        if !wire.has_guardian_bundle {
            self.data.guardian = GuardianStatus::Empty;
        } else if self.data.guardian != GuardianStatus::ConfirmClear {
            self.data.guardian = GuardianStatus::Staged;
        }
    }
}

struct ActiveChild {
    spawn_id: u64,
    child: Child,
    _job: Option<ProcessJobObject>,
}
impl Drop for ActiveChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct HandoffIo {
    spawn_id: u64,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

enum ExchangeError {
    App(String),
    Transport(String),
}

impl HandoffIo {
    fn exchange_raw(&mut self, msg: &Value) -> Result<Value, ExchangeError> {
        let tx = |e: std::io::Error| ExchangeError::Transport(e.to_string());
        serde_json::to_writer(&mut self.input, msg)
            .map_err(|e| ExchangeError::Transport(e.to_string()))?;
        self.input
            .write_all(b"\n")
            .and_then(|_| self.input.flush())
            .map_err(tx)?;
        let mut buf = Vec::new();
        (&mut self.output)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut buf)
            .map_err(tx)?;
        if buf.is_empty() || buf.len() > MAX_LINE_BYTES {
            return Err(ExchangeError::Transport(
                "Phone Companion helper stopped responding.".into(),
            ));
        }
        let parsed: Value = serde_json::from_slice(&buf).map_err(|_| {
            ExchangeError::Transport("Phone Companion helper returned invalid JSON.".into())
        })?;
        if let Some(r) = parsed.get("error").and_then(Value::as_str) {
            return Err(ExchangeError::App(r.to_owned()));
        }
        Ok(parsed)
    }
}

#[cfg(feature = "fixture-pilot")]
type FixtureExchange = dyn Fn(&Value) -> Result<Value, String> + Send + Sync;

pub(crate) struct HandoffBridge {
    data_dir: PathBuf,
    fixture_mode: bool,
    #[cfg(feature = "fixture-pilot")]
    pub(super) fixture_peer: Option<(String, Box<FixtureExchange>)>,
    active_child: Mutex<Option<ActiveChild>>,
    io: Mutex<Option<HandoffIo>>,
    shutdown_epoch: AtomicU64,
    next_spawn_id: AtomicU64,
}

fn empty_rail(status: &str, extras: &[(&str, Value)]) -> Value {
    let mut map = serde_json::Map::from_iter([
        ("status".into(), json!(status)),
        ("chainID".into(), json!(8453u64)),
        ("network".into(), json!("base")),
        ("asset".into(), json!("USDC")),
        ("depositAddress".into(), Value::Null),
        ("totalMicroUSD".into(), json!(0u64)),
        ("canRefill".into(), json!(false)),
    ]);
    for (k, v) in extras {
        map.insert((*k).into(), v.clone());
    }
    Value::Object(map)
}

fn wallets_summary_payload(service: &DesktopService) -> Value {
    let (aztec, snap) = (service.aztec_companion_summary(), service.snapshot().ok());
    let prof = match snap.as_ref().map(|s| s.security_profile) {
        Some(SecurityProfile::PrivateCloud) => "privateCloud",
        Some(SecurityProfile::AnonCloud) => "anonCloud",
        _ => "localOnly",
    };
    let tor = snap.as_ref().is_some_and(|s| s.tor_available);
    let st = if prof == "privateCloud" {
        "not_created"
    } else {
        "disabled"
    };
    let bnd = empty_rail(
        st,
        &[
            ("walletBalanceMicroUSD", json!(0u64)),
            ("activeDepositMicroUSD", json!(0u64)),
        ],
    );
    let sur = empty_rail(
        st,
        &[
            ("billingMode", json!("wallet")),
            ("walletBalanceMicroUSD", json!(0u64)),
            ("apiCreditMicroUSD", json!(0u64)),
        ],
    );
    let ven = empty_rail(
        st,
        &[
            ("billingMode", json!("wallet")),
            ("walletBalanceMicroUSD", json!(0u64)),
            ("usdCreditMicroUSD", json!(0u64)),
            ("diemCreditMicroUSD", json!(0u64)),
        ],
    );
    let arc = empty_rail(
        st,
        &[
            ("erc20BalanceMicroUSD", json!(0u64)),
            ("gatewayBalanceMicroUSD", json!(0u64)),
            ("pendingCCTPBurns", json!(0)),
            ("bridgeAvailable", json!(false)),
        ],
    );
    json!({
        "version": 1,
        "generatedAt": chrono::Utc::now().to_rfc3339(),
        "deviceName": host_device_label(),
        "securityProfile": prof,
        "totalSpendableMicroUSD": 0u64,
        "formattedTotalUSD": "$0.00",
        "isLowBalance": false,
        "boundless": bnd,
        "surplus": sur,
        "venice": ven,
        "arc": arc,
        "shielded": {
            "status": if prof == "localOnly" { "disabled" } else { "not_configured" },
            "network": "base", "chainID": 8453u64,
            "torPosture": if tor { "connected" } else { "offline" },
            "noteCount": 0, "shieldedBalanceText": Value::Null, "isAvailable": tor
        },
        "aztec": {
            "status": aztec.status, "network": aztec.network,
            "isPreviewNetwork": aztec.is_preview_network, "pxeReady": aztec.pxe_ready,
            "torPosture": aztec.tor_posture, "noteCount": 0,
            "revolutRailEnabled": aztec.revolut_rail_enabled,
            "pendingHandoffCount": aztec.pending_handoff_count
        }
    })
}

impl HandoffBridge {
    pub(crate) fn new(data_dir: PathBuf, fixture_mode: bool) -> Arc<Self> {
        Arc::new(Self {
            data_dir,
            fixture_mode,
            #[cfg(feature = "fixture-pilot")]
            fixture_peer: None,
            active_child: Mutex::new(None),
            io: Mutex::new(None),
            shutdown_epoch: AtomicU64::new(1),
            next_spawn_id: AtomicU64::new(1),
        })
    }

    pub(super) fn available(&self) -> bool {
        if self.fixture_mode {
            self.has_peer()
        } else {
            Self::locate_sidecar().is_some()
        }
    }

    pub(super) fn has_peer(&self) -> bool {
        #[cfg(feature = "fixture-pilot")]
        if self.fixture_mode {
            return self.fixture_peer.is_some();
        }
        self.is_running()
    }

    pub(super) fn lan_origin(&self, port: u16) -> Option<String> {
        (!self.fixture_mode)
            .then(|| detect_primary_lan_origin(port))
            .flatten()
    }

    pub(crate) fn locate_sidecar() -> Option<PathBuf> {
        let (bin, dirs) = if cloak_platform::PlatformCapabilities::current().is_windows() {
            ("cloak-handoff.exe", ["binaries", ""])
        } else {
            ("cloak-handoff", ["", "binaries"])
        };
        let dev = [
            "windows/src-tauri/target/cloud-binaries",
            "guest/handoff/target/release",
            "guest/handoff/target/debug",
            "handoff",
        ];
        locate_installed_sidecar(
            "CLOAK_HANDOFF_BIN",
            &[bin],
            &dirs,
            &["", "binaries"],
            &dev,
            false,
        )
        .and_then(|p| resolve_non_symlink_path(&p).ok())
    }

    pub(crate) fn has_persisted_pairing(&self) -> bool {
        self.data_dir
            .join(STORE_FILE)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    }

    pub(super) fn has_local_pairing_files(&self) -> bool {
        PAIRING_FILES
            .iter()
            .any(|f| self.data_dir.join(f).symlink_metadata().is_ok())
    }

    pub(crate) fn is_running(&self) -> bool {
        self.active_child.lock().ok().is_some_and(|g| g.is_some())
    }

    pub(crate) fn current_epoch(&self) -> u64 {
        self.shutdown_epoch.load(Ordering::SeqCst)
    }

    fn is_stale(&self, epoch: u64) -> bool {
        self.current_epoch() != epoch
    }

    fn terminate_child_now(&self, spawn_id: u64) {
        let child = self
            .active_child
            .lock()
            .ok()
            .and_then(|mut s| s.take_if(|c| c.spawn_id == spawn_id));
        drop(child);
    }

    fn child_has_exited(&self) -> bool {
        let Ok(mut slot) = self.active_child.lock() else {
            return true;
        };
        drop(slot.take_if(|a| !matches!(a.child.try_wait(), Ok(None))));
        slot.is_none()
    }

    pub(crate) fn saved_tailscale_origin(&self) -> Option<String> {
        let bytes = read_bounded_regular_file_if_present(
            &self.data_dir.join(TAILSCALE_FILE),
            1024,
            "tailscale-origin",
        )
        .ok()??;
        let raw = String::from_utf8(bytes).ok()?;
        let t = raw.trim().trim_end_matches('/');
        is_valid_tailscale_origin(t).then(|| t.to_owned())
    }

    fn load_or_create_key(&self, allow_create: bool) -> Result<[u8; 32], String> {
        static KEY_LOCK: Mutex<()> = Mutex::new(());
        let _lock = KEY_LOCK
            .lock()
            .map_err(|_| "Companion key storage is unavailable.")?;
        let (path, store) = (
            self.data_dir.join(KEY_FILE),
            SecretStore::new(&self.data_dir),
        );
        if let Some(sealed) = read_bounded_regular_file_if_present(&path, 4096, KEY_FILE)
            .map_err(|e| format!("Could not read companion key safely: {e}"))?
        {
            let mut plain = store
                .unprotect(&sealed, KEY_DOMAIN)
                .map_err(|e| format!("Could not unlock companion storage key: {e}"))?;
            let key = plain
                .as_slice()
                .try_into()
                .map_err(|_| "Companion storage key has unexpected length.".to_owned());
            wipe_bytes(&mut plain);
            return key;
        }
        ensure!(
            !self.data_dir.join(STORE_FILE).exists(),
            "Companion pairing store exists but its sealed key is missing — refusing to overwrite."
        );
        ensure!(allow_create, "Companion key not initialized yet.");
        let mut seed = [0u8; 64];
        for chunk in seed.as_chunks_mut::<16>().0 {
            chunk.copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        }
        let mut key = cloak_core::state::sha256(&seed);
        wipe_bytes(&mut seed);
        store
            .protect(&key, KEY_DOMAIN)
            .map_err(|e| format!("Could not seal companion storage key: {e}"))
            .and_then(|s| {
                write_owner_only_atomically(&path, &s)
                    .map_err(|e| format!("Could not save companion storage key: {e}"))
            })
            .inspect_err(|_| wipe_bytes(&mut key))?;
        Ok(key)
    }

    pub(crate) fn fingerprint(&self, allow_create: bool) -> Result<String, String> {
        if self.fixture_mode {
            #[cfg(feature = "fixture-pilot")]
            if let Some((fp, _)) = &self.fixture_peer {
                return Ok(fp.clone());
            }
            return Err("Phone Companion unavailable".into());
        }
        let mut key = self.load_or_create_key(allow_create)?;
        let mut pre = Vec::with_capacity(29 + key.len());
        pre.extend_from_slice(b"cloak-companion-public-fp-v1:");
        pre.extend_from_slice(&key);
        let hex = sha256_hex(&pre);
        wipe_bytes(&mut pre);
        wipe_bytes(&mut key);
        Ok(hex.chars().take(16).collect())
    }

    fn exchange_io_bounded(
        self: &Arc<Self>,
        io: &mut HandoffIo,
        msg: &Value,
    ) -> Result<Value, ExchangeError> {
        let ((done, wait), (bridge, sid)) = (mpsc::channel(), (Arc::clone(self), io.spawn_id));
        let wd = std::thread::Builder::new()
            .name("cloak-gpui-handoff-wd".into())
            .spawn(move || {
                if wait.recv_timeout(EXCHANGE_TIMEOUT).is_ok() {
                    return false;
                }
                bridge.terminate_child_now(sid);
                true
            })
            .map_err(|e| {
                ExchangeError::Transport(format!("Could not monitor Phone Companion: {e}"))
            })?;
        let res = io.exchange_raw(msg);
        let _ = done.send(());
        if wd.join().unwrap_or(true) {
            return Err(ExchangeError::Transport(
                "Phone Companion helper timed out and was stopped.".into(),
            ));
        }
        res
    }

    fn spawn_and_open(self: &Arc<Self>, epoch: u64) -> Result<HandoffIo, String> {
        let bin = Self::locate_sidecar().ok_or(
            "Bundled Phone Companion sidecar (`cloak-handoff`) is not installed in this build.",
        )?;
        let store = self.data_dir.join(STORE_FILE);
        for p in [
            &bin,
            &self.data_dir,
            &store,
            &self.data_dir.join(TLS_KEY),
            &self.data_dir.join(TLS_CERT),
        ] {
            reject_symlink_path(p).map_err(|e| format!("Cannot use Phone Companion files: {e}"))?;
        }
        #[cfg(not(debug_assertions))]
        {
            use cloak_core::sidecar_integrity::{
                locate_bundled_manifest, verify_sidecar_against_manifest,
            };
            let manifest = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
                .ok_or("Phone Companion requires the bundled app manifest.")?;
            verify_sidecar_against_manifest(&bin, &resolve_non_symlink_path(&manifest)?)
                .map_err(|e| format!("Could not verify Phone Companion: {e}"))?;
        }
        verify_sidecar_before_spawn(&bin)
            .map_err(|e| format!("Phone Companion binary integrity check failed: {e}"))?;
        fs::create_dir_all(&self.data_dir)
            .map_err(|e| format!("Could not prepare Phone Companion storage: {e}"))?;
        let mut key = self.load_or_create_key(true)?;
        if self.is_stale(epoch) {
            wipe_bytes(&mut key);
            return Err(PAUSED_MSG.into());
        }
        let mut cmd = Command::new(&bin);
        cmd.arg(&store)
            .arg(host_device_label())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for k in [
            "CLOAK_HANDOFF_INSECURE_HTTP",
            "CLOAK_HANDOFF_TLS_CERT",
            "CLOAK_HANDOFF_TLS_KEY",
            "CLOAK_HANDOFF_BIND",
        ] {
            cmd.env_remove(k);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = spawn_managed_child(cmd).map_err(|e| {
            wipe_bytes(&mut key);
            format!("Could not start `cloak-handoff`: {e}")
        })?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();
        let mut abort = |c: &mut Child, msg: &str| {
            wipe_bytes(&mut key);
            let _ = c.kill();
            let _ = c.wait();
            msg.to_owned()
        };
        let (Some(input), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(abort(&mut child, "Phone Companion stdio unavailable."));
        };
        if let Some(mut stderr) = child.stderr.take() {
            let _ = std::thread::Builder::new()
                .name("cloak-gpui-handoff-stderr".into())
                .spawn(move || {
                    let mut sink = [0u8; 256];
                    while matches!(stderr.read(&mut sink), Ok(n) if n > 0) {}
                });
        }
        let spawn_id = self.next_spawn_id.fetch_add(1, Ordering::Relaxed);
        {
            let Ok(mut active) = self.active_child.lock() else {
                return Err(abort(&mut child, "Phone Companion process lock poisoned."));
            };
            if self.is_stale(epoch) {
                drop(active);
                return Err(abort(&mut child, PAUSED_MSG));
            }
            *active = Some(ActiveChild {
                spawn_id,
                child,
                _job: job,
            });
        }
        let mut io = HandoffIo {
            spawn_id,
            input,
            output: BufReader::new(stdout),
        };
        let mut open = json!({ "command": "open", "key": encode_standard_base64(&key) });
        wipe_bytes(&mut key);
        let res = self.exchange_io_bounded(&mut io, &open);
        if let Value::String(k) = &mut open["key"] {
            let mut enc = std::mem::take(k).into_bytes();
            wipe_bytes(&mut enc);
        }
        let err = match res {
            Err(ExchangeError::App(m) | ExchangeError::Transport(m)) => m,
            Ok(_) if self.is_stale(epoch) => PAUSED_MSG.into(),
            Ok(_) => return Ok(io),
        };
        drop(io);
        self.terminate_child_now(spawn_id);
        Err(err)
    }

    pub(crate) fn exchange_at_epoch(
        self: &Arc<Self>,
        ep: u64,
        req: &Value,
        spawn: bool,
    ) -> Result<Value, String> {
        let mut io_slot = self
            .io
            .lock()
            .map_err(|_| "Phone Companion helper lock poisoned.")?;
        ensure!(!self.is_stale(ep), PAUSED_MSG);
        if self.fixture_mode {
            #[cfg(feature = "fixture-pilot")]
            if let Some((_, ex)) = &self.fixture_peer {
                return ex(req);
            }
            return Err("Phone Companion unavailable".into());
        }
        if io_slot.is_some() && self.child_has_exited() {
            *io_slot = None;
        }
        if io_slot.is_none() {
            ensure!(spawn, "Phone Companion helper is stopped.");
            *io_slot = Some(self.spawn_and_open(ep)?);
        }
        let io = io_slot
            .as_mut()
            .ok_or("Phone Companion helper unavailable.")?;
        let sid = io.spawn_id;
        let stop = |slot: &mut Option<HandoffIo>, msg| {
            *slot = None;
            self.terminate_child_now(sid);
            Err(msg)
        };
        if self.is_stale(ep) {
            return stop(&mut io_slot, PAUSED_MSG.into());
        }
        let resp = self.exchange_io_bounded(io, req);
        if self.is_stale(ep) {
            return stop(&mut io_slot, PAUSED_MSG.into());
        }
        match resp {
            Err(ExchangeError::Transport(m)) => stop(&mut io_slot, m),
            Err(ExchangeError::App(m)) => {
                if self.child_has_exited() {
                    *io_slot = None;
                }
                Err(m)
            }
            Ok(v) => Ok(v),
        }
    }

    pub(super) fn clear_guardian_copy(
        self: &Arc<Self>,
        ep: u64,
        policy_epoch: u64,
    ) -> Result<(), String> {
        const UNCONF: &str =
            "Couldn’t confirm removal. Refresh Phone Companion to check the staged backup.";
        self.exchange_at_epoch(ep, &json!({ "command": "vault-guardian-clear" }), false)
            .map_err(|_| UNCONF)?;
        let st = self
            .exchange_at_epoch(
                ep,
                &json!({ "command": "status", "policyEpoch": policy_epoch }),
                false,
            )
            .map_err(|_| UNCONF)?;
        match st.get("hasGuardianBundle") {
            Some(Value::Bool(false)) => Ok(()),
            None if st["outbox"].is_u64() => Ok(()),
            Some(Value::Bool(true)) => {
                Err("Phone Companion still reports a staged backup. Refresh and try again.".into())
            }
            _ => Err(UNCONF.into()),
        }
    }

    fn detach_child(&self) -> Option<ActiveChild> {
        let io = self.io.try_lock().ok();
        let active = {
            let mut slot = self.active_child.lock().unwrap_or_else(|e| e.into_inner());
            self.shutdown_epoch.fetch_add(1, Ordering::SeqCst);
            slot.take()
        };
        if let Some(mut s) = io {
            *s = None;
        }
        active
    }

    pub(crate) fn drain_companion_callbacks(
        self: &Arc<Self>,
        ep: u64,
        service: &DesktopService,
    ) -> usize {
        if !self.has_peer() || self.is_stale(ep) {
            return 0;
        }
        let fp = self.fingerprint(false).ok();
        let mut handled = 0;
        for _ in 0..16 {
            if self.is_stale(ep) || !self.has_peer() {
                break;
            }
            let Ok(raw) =
                self.exchange_at_epoch(ep, &json!({ "command": "companion-next" }), false)
            else {
                break;
            };
            let Ok(GoCompanionDelivery { request: Some(req) }) = serde_json::from_value(raw) else {
                break;
            };
            let (code, body): (u16, Option<Vec<u8>>) = match req.operation.as_str() {
                "aztec-handoffs-list"
                | "aztec-handoff-get"
                | "aztec-handoff-create"
                | "aztec-handoff-proof" => {
                    let (c, b) = service.handle_companion_aztec_request(
                        &req.operation,
                        req.aztec_session_id.as_deref(),
                        req.raw_payload.as_ref(),
                        fp.as_deref(),
                    );
                    (c, Some(b))
                }
                "wallets-summary" => (
                    200,
                    serde_json::to_vec(&wallets_summary_payload(service)).ok(),
                ),
                _ => (
                    501,
                    serde_json::to_vec(
                        &json!({ "error": "unsupported_operation", "operation": req.operation }),
                    )
                    .ok(),
                ),
            };
            let mut resp = json!({ "code": code });
            if let Some(b) = body {
                resp["body"] = Value::String(encode_standard_base64(&b));
            }
            let reply = json!({
                "command": "companion-reply",
                "id": req.ticket,
                "companionResponse": resp,
            });
            let _ = self.exchange_at_epoch(ep, &reply, false);
            handled += 1;
        }
        handled
    }

    pub(crate) fn shutdown_async(self: &Arc<Self>) {
        if let Some(a) = self.detach_child() {
            let _ = std::thread::Builder::new()
                .name("cloak-gpui-handoff-stop".into())
                .spawn(move || drop(a));
        }
    }

    pub(crate) fn shutdown_sync(&self) {
        drop(self.detach_child());
    }

    pub(crate) fn clear_persisted_pairing_offline_checked(&self) -> Result<(), String> {
        self.shutdown_sync();
        let ep = self.current_epoch();
        let mut io = self
            .io
            .lock()
            .map_err(|_| "Phone Companion is unavailable.")?;
        ensure!(
            !self.is_running(),
            "Phone Companion restarted. Stop it and try again."
        );
        *io = None;
        const DIR_ERR: &str =
            "Can’t safely access the Phone Companion folder. Check its permissions and try again.";
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                !self.data_dir.ancestors().any(|p| p
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_attributes() & 0x400 != 0)),
                DIR_ERR
            );
        }
        let root = ProjectRoot::open(self.data_dir.clone()).map_err(|_| DIR_ERR)?;
        let dir = root.root().map_err(|_| DIR_ERR)?;
        let mut errs = Vec::new();
        for f in PAIRING_FILES {
            ensure!(
                !self.is_stale(ep),
                "Removal interrupted. Unlock Cloak and choose Unpair All again."
            );
            if let Err(e) = dir.remove_file(f)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                errs.push(format!("{f} ({e})"));
            }
        }
        ensure!(
            errs.is_empty(),
            format!(
                "Some Phone Companion files remain. Check their permissions and choose Unpair All again. {}",
                errs.join(", ")
            )
        );
        Ok(())
    }
}

pub(crate) fn detect_primary_lan_origin(port: u16) -> Option<String> {
    [
        "192.168.0.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
        "1.1.1.1:80",
    ]
    .into_iter()
    .find_map(|probe| {
        let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
        sock.connect(probe).ok()?;
        let SocketAddr::V4(addr) = sock.local_addr().ok()? else {
            return None;
        };
        let ip = addr.ip();
        (ip.is_private() || matches!(ip.octets(), [100, 64..=127, ..]))
            .then(|| format!("https://{ip}:{port}"))
    })
}

fn is_valid_tailscale_origin(raw: &str) -> bool {
    let t = raw.trim();
    let Some(rest) = (!t.is_empty() && t.len() <= 512)
        .then(|| t.strip_prefix("https://"))
        .flatten()
    else {
        return false;
    };
    let auth = rest.trim_end_matches('/');
    if auth.contains(['/', '?', '#', '@']) || auth.contains(char::is_whitespace) {
        return false;
    }
    let host = auth.split(':').next().unwrap_or("").to_ascii_lowercase();
    host.ends_with(".ts.net")
        && host.len() > ".ts.net".len()
        && !host.starts_with('.')
        && !host.contains("..")
}

fn host_device_label() -> String {
    let fb = cloak_platform::PlatformCapabilities::current().default_device_label();
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().chars().take(60).collect::<String>())
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\']))
        .unwrap_or_else(|| fb.into())
}
