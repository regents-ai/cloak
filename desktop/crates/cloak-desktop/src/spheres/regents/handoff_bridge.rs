//! `cloak-handoff` Phone Companion sidecar bridge with strict lock separation:
//! `active_child` is NEVER held across blocking stdio I/O, so policy teardown,
//! timeout watchdogs, and `Drop` terminate the child immediately.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use cloak_core::sidecar_integrity::{locate_installed_sidecar, verify_sidecar_before_spawn};
use cloak_core::storage::{
    ProcessJobObject, SecretStore, read_bounded_regular_file_if_present, reject_symlink_path,
    spawn_managed_child, write_owner_only_atomically,
};
use cloak_core::trust_bundle::{encode_standard_base64, sha256_hex};
use cloak_desktop_service::domains::workspace_agent::execution_guest::manifest::resolve_non_symlink_path;
use cloak_desktop_service::domains::workspace_agent::project_commit::ProjectRoot;
use cloak_ui_kit::QrMatrix;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::spheres::shared_integration::{ensure, wipe_bytes};

const HANDOFF_KEY_DOMAIN: &[u8] = b"regents-cloak/phone-handoff/key/v1";
const HANDOFF_KEY_FILE: &str = "phone-handoff.key";
const HANDOFF_STORE_FILE: &str = "phone-handoff.sealed";
const HANDOFF_TAILSCALE_FILE: &str = "phone-handoff-tailscale.txt";
const HANDOFF_TLS_KEY: &str = "phone-handoff.sealed.tls.key";
const HANDOFF_TLS_CERT: &str = "phone-handoff.sealed.tls.crt";
const PAIRING_FILES: [&str; 5] = [
    HANDOFF_STORE_FILE,
    HANDOFF_TAILSCALE_FILE,
    HANDOFF_TLS_KEY,
    HANDOFF_TLS_CERT,
    HANDOFF_KEY_FILE,
];
const MAX_HANDOFF_LINE_BYTES: usize = 4 * 1024 * 1024;
const HANDOFF_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(15);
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

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoCompanionRequest {
    pub ticket: String,
    pub operation: String,
    #[serde(default)]
    pub aztec_session_id: Option<String>,
    #[serde(default)]
    pub raw_payload: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoCompanionDelivery {
    #[serde(default)]
    pub request: Option<GoCompanionRequest>,
}

#[derive(Debug, Clone)]
pub(crate) struct CompanionStatusOutcome {
    pub action: Option<Value>,
    pub lan_origin: Option<String>,
    pub fingerprint: Option<String>,
    pub wire: HandoffWireStatus,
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
            .take(MAX_HANDOFF_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut buf)
            .map_err(tx)?;
        if buf.is_empty() || buf.len() > MAX_HANDOFF_LINE_BYTES {
            return Err(ExchangeError::Transport(
                "Phone Companion helper stopped responding.".into(),
            ));
        }
        let parsed: Value = serde_json::from_slice(&buf).map_err(|_| {
            ExchangeError::Transport("Phone Companion helper returned invalid JSON.".into())
        })?;
        if let Some(reason) = parsed.get("error").and_then(Value::as_str) {
            return Err(ExchangeError::App(reason.to_owned()));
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
            return self.has_peer();
        }
        Self::locate_sidecar().is_some()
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
        locate_installed_sidecar(
            "CLOAK_HANDOFF_BIN",
            &[bin],
            &dirs,
            &["", "binaries"],
            &[
                "windows/src-tauri/target/cloud-binaries",
                "guest/handoff/target/release",
                "guest/handoff/target/debug",
                "handoff",
            ],
            false,
        )
        .and_then(|path| resolve_non_symlink_path(&path).ok())
    }

    pub(crate) fn has_persisted_pairing(&self) -> bool {
        self.data_dir
            .join(HANDOFF_STORE_FILE)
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
            &self.data_dir.join(HANDOFF_TAILSCALE_FILE),
            1024,
            "tailscale-origin",
        )
        .ok()
        .flatten()?;
        let raw = String::from_utf8(bytes).ok()?;
        let trimmed = raw.trim().trim_end_matches('/');
        is_valid_tailscale_origin(trimmed).then(|| trimmed.to_owned())
    }

    fn load_or_create_key(&self, allow_create: bool) -> Result<[u8; 32], String> {
        static KEY_LOCK: Mutex<()> = Mutex::new(());
        let _lock = KEY_LOCK
            .lock()
            .map_err(|_| "Companion key storage is unavailable.")?;
        let key_path = self.data_dir.join(HANDOFF_KEY_FILE);
        let store = SecretStore::new(&self.data_dir);
        if let Some(sealed) =
            read_bounded_regular_file_if_present(&key_path, 4096, HANDOFF_KEY_FILE)
                .map_err(|e| format!("Could not read companion key safely: {e}"))?
        {
            let mut plain = store
                .unprotect(&sealed, HANDOFF_KEY_DOMAIN)
                .map_err(|e| format!("Could not unlock companion storage key: {e}"))?;
            let key = plain
                .as_slice()
                .try_into()
                .map_err(|_| "Companion storage key has unexpected length.".to_owned());
            wipe_bytes(&mut plain);
            return key;
        }
        ensure!(
            !self.data_dir.join(HANDOFF_STORE_FILE).exists(),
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
            .protect(&key, HANDOFF_KEY_DOMAIN)
            .map_err(|e| format!("Could not seal companion storage key: {e}"))
            .and_then(|sealed| {
                write_owner_only_atomically(&key_path, &sealed)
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
        let (done, wait) = mpsc::channel();
        let (bridge, spawn_id) = (Arc::clone(self), io.spawn_id);
        let watchdog = std::thread::Builder::new()
            .name("cloak-gpui-handoff-wd".into())
            .spawn(move || {
                if wait.recv_timeout(HANDOFF_EXCHANGE_TIMEOUT).is_ok() {
                    return false;
                }
                bridge.terminate_child_now(spawn_id);
                true
            })
            .map_err(|e| {
                ExchangeError::Transport(format!("Could not monitor Phone Companion: {e}"))
            })?;
        let res = io.exchange_raw(msg);
        let _ = done.send(());
        if watchdog.join().unwrap_or(true) {
            return Err(ExchangeError::Transport(
                "Phone Companion helper timed out and was stopped.".into(),
            ));
        }
        res
    }

    fn spawn_and_open(self: &Arc<Self>, epoch: u64) -> Result<HandoffIo, String> {
        let binary = Self::locate_sidecar().ok_or(
            "Bundled Phone Companion sidecar (`cloak-handoff`) is not installed in this build.",
        )?;
        let store_path = self.data_dir.join(HANDOFF_STORE_FILE);
        for path in [
            &binary,
            &self.data_dir,
            &store_path,
            &self.data_dir.join(HANDOFF_TLS_KEY),
            &self.data_dir.join(HANDOFF_TLS_CERT),
        ] {
            reject_symlink_path(path)
                .map_err(|e| format!("Cannot use Phone Companion files: {e}"))?;
        }
        #[cfg(not(debug_assertions))]
        {
            use cloak_core::sidecar_integrity::{
                locate_bundled_manifest, verify_sidecar_against_manifest,
            };
            let manifest = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
                .ok_or("Phone Companion requires the bundled app manifest.")?;
            verify_sidecar_against_manifest(&binary, &resolve_non_symlink_path(&manifest)?)
                .map_err(|e| format!("Could not verify Phone Companion: {e}"))?;
        }
        verify_sidecar_before_spawn(&binary)
            .map_err(|e| format!("Phone Companion binary integrity check failed: {e}"))?;
        fs::create_dir_all(&self.data_dir)
            .map_err(|e| format!("Could not prepare Phone Companion storage: {e}"))?;
        let mut key = self.load_or_create_key(true)?;
        if self.is_stale(epoch) {
            wipe_bytes(&mut key);
            return Err(PAUSED_MSG.into());
        }
        let mut cmd = Command::new(&binary);
        cmd.arg(&store_path)
            .arg(host_device_label())
            .env_remove("CLOAK_HANDOFF_INSECURE_HTTP")
            .env_remove("CLOAK_HANDOFF_TLS_CERT")
            .env_remove("CLOAK_HANDOFF_TLS_KEY")
            .env_remove("CLOAK_HANDOFF_BIND")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
        let open_res = self.exchange_io_bounded(&mut io, &open);
        if let Value::String(k) = &mut open["key"] {
            let mut enc = std::mem::take(k).into_bytes();
            wipe_bytes(&mut enc);
        }
        let error = match open_res {
            Err(ExchangeError::App(m) | ExchangeError::Transport(m)) => m,
            Ok(_) if self.is_stale(epoch) => PAUSED_MSG.into(),
            Ok(_) => return Ok(io),
        };
        drop(io);
        self.terminate_child_now(spawn_id);
        Err(error)
    }

    pub(crate) fn exchange_at_epoch(
        self: &Arc<Self>,
        expected_epoch: u64,
        req: &Value,
        spawn_if_missing: bool,
    ) -> Result<Value, String> {
        let mut io_slot = self
            .io
            .lock()
            .map_err(|_| "Phone Companion helper lock poisoned.")?;
        ensure!(!self.is_stale(expected_epoch), PAUSED_MSG);
        if self.fixture_mode {
            #[cfg(feature = "fixture-pilot")]
            if let Some((_, exchange)) = &self.fixture_peer {
                return exchange(req);
            }
            return Err("Phone Companion unavailable".into());
        }
        if io_slot.is_some() && self.child_has_exited() {
            *io_slot = None;
        }
        if io_slot.is_none() {
            ensure!(spawn_if_missing, "Phone Companion helper is stopped.");
            *io_slot = Some(self.spawn_and_open(expected_epoch)?);
        }
        let io = io_slot
            .as_mut()
            .ok_or("Phone Companion helper unavailable.")?;
        let spawn_id = io.spawn_id;
        let stop = |slot: &mut Option<HandoffIo>, msg| {
            *slot = None;
            self.terminate_child_now(spawn_id);
            Err(msg)
        };
        if self.is_stale(expected_epoch) {
            return stop(&mut io_slot, PAUSED_MSG.into());
        }
        let resp = self.exchange_io_bounded(io, req);
        if self.is_stale(expected_epoch) {
            return stop(&mut io_slot, PAUSED_MSG.into());
        }
        match resp {
            Err(ExchangeError::Transport(msg)) => stop(&mut io_slot, msg),
            Err(ExchangeError::App(msg)) => {
                if self.child_has_exited() {
                    *io_slot = None;
                }
                Err(msg)
            }
            Ok(v) => Ok(v),
        }
    }

    pub(super) fn clear_guardian_copy(
        self: &Arc<Self>,
        epoch: u64,
        policy_epoch: u64,
    ) -> Result<(), String> {
        const UNCONFIRMED: &str =
            "Couldn’t confirm removal. Refresh Phone Companion to check the staged backup.";
        self.exchange_at_epoch(epoch, &json!({ "command": "vault-guardian-clear" }), false)
            .map_err(|_| UNCONFIRMED)?;
        let status = self
            .exchange_at_epoch(
                epoch,
                &json!({ "command": "status", "policyEpoch": policy_epoch }),
                false,
            )
            .map_err(|_| UNCONFIRMED)?;
        match status.get("hasGuardianBundle") {
            Some(Value::Bool(false)) => Ok(()),
            None if status["outbox"].is_u64() => Ok(()),
            Some(Value::Bool(true)) => {
                Err("Phone Companion still reports a staged backup. Refresh and try again.".into())
            }
            _ => Err(UNCONFIRMED.into()),
        }
    }

    fn detach_child(&self) -> Option<ActiveChild> {
        let io = self.io.try_lock().ok();
        let active = {
            let mut slot = self.active_child.lock().unwrap_or_else(|e| e.into_inner());
            self.shutdown_epoch.fetch_add(1, Ordering::SeqCst);
            slot.take()
        };
        if let Some(mut slot) = io {
            *slot = None;
        }
        active
    }

    /// Drains up to 16 pending `companion-next` callbacks from `cloak-handoff` and routes
    /// `/v1/wallets/aztec/handoffs*` and `wallets-summary` into `DesktopService`.
    pub(crate) fn drain_companion_callbacks(
        self: &Arc<Self>,
        epoch: u64,
        service: &cloak_desktop_service::DesktopService,
    ) -> usize {
        if !self.has_peer() || self.is_stale(epoch) {
            return 0;
        }
        let fp = self.fingerprint(false).ok();
        let mut handled = 0usize;
        for _ in 0..16 {
            if self.is_stale(epoch) || !self.has_peer() {
                break;
            }
            let Ok(raw) =
                self.exchange_at_epoch(epoch, &json!({ "command": "companion-next" }), false)
            else {
                break;
            };
            let Ok(GoCompanionDelivery { request: Some(req) }) = serde_json::from_value(raw)
            else {
                break;
            };
            let (code, body_bytes): (u16, Option<Vec<u8>>) = match req.operation.as_str() {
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
                "wallets-summary" => {
                    let aztec = service.aztec_companion_summary();
                    let snap = service.snapshot().ok();
                    let sec_prof = match snap.as_ref().map(|s| s.security_profile) {
                        Some(cloak_core::security_profile::SecurityProfile::PrivateCloud) => {
                            "privateCloud"
                        }
                        Some(cloak_core::security_profile::SecurityProfile::AnonCloud) => {
                            "anonCloud"
                        }
                        _ => "localOnly",
                    };
                    let tor_ok = snap.as_ref().is_some_and(|s| s.tor_available);
                    let cloud_status = if sec_prof == "privateCloud" {
                        "not_created"
                    } else {
                        "disabled"
                    };
                    let payload = json!({
                        "version": 1,
                        "generatedAt": chrono::Utc::now().to_rfc3339(),
                        "deviceName": host_device_label(),
                        "securityProfile": sec_prof,
                        "totalSpendableMicroUSD": 0u64,
                        "formattedTotalUSD": "$0.00",
                        "isLowBalance": false,
                        "boundless": {
                            "status": cloud_status,
                            "chainID": 8453u64,
                            "network": "base",
                            "asset": "USDC",
                            "depositAddress": Value::Null,
                            "walletBalanceMicroUSD": 0u64,
                            "activeDepositMicroUSD": 0u64,
                            "totalMicroUSD": 0u64,
                            "canRefill": false
                        },
                        "surplus": {
                            "status": cloud_status,
                            "billingMode": "wallet",
                            "chainID": 8453u64,
                            "network": "base",
                            "asset": "USDC",
                            "depositAddress": Value::Null,
                            "walletBalanceMicroUSD": 0u64,
                            "apiCreditMicroUSD": 0u64,
                            "totalMicroUSD": 0u64,
                            "canRefill": false
                        },
                        "venice": {
                            "status": cloud_status,
                            "billingMode": "wallet",
                            "chainID": 8453u64,
                            "network": "base",
                            "asset": "USDC",
                            "depositAddress": Value::Null,
                            "walletBalanceMicroUSD": 0u64,
                            "usdCreditMicroUSD": 0u64,
                            "diemCreditMicroUSD": 0u64,
                            "totalMicroUSD": 0u64,
                            "canRefill": false
                        },
                        "arc": {
                            "status": if sec_prof == "privateCloud" { "not_created" } else { "disabled" },
                            "chainID": 8453u64,
                            "network": "base",
                            "asset": "USDC",
                            "depositAddress": Value::Null,
                            "erc20BalanceMicroUSD": 0u64,
                            "gatewayBalanceMicroUSD": 0u64,
                            "totalMicroUSD": 0u64,
                            "pendingCCTPBurns": 0,
                            "bridgeAvailable": false,
                            "canRefill": false
                        },
                        "shielded": {
                            "status": if sec_prof == "localOnly" { "disabled" } else { "not_configured" },
                            "network": "base",
                            "chainID": 8453u64,
                            "torPosture": if tor_ok { "connected" } else { "offline" },
                            "noteCount": 0,
                            "shieldedBalanceText": Value::Null,
                            "isAvailable": tor_ok
                        },
                        "aztec": {
                            "status": aztec.status,
                            "network": aztec.network,
                            "isPreviewNetwork": aztec.is_preview_network,
                            "pxeReady": aztec.pxe_ready,
                            "torPosture": aztec.tor_posture,
                            "noteCount": 0,
                            "revolutRailEnabled": aztec.revolut_rail_enabled,
                            "pendingHandoffCount": aztec.pending_handoff_count
                        }
                    });
                    (200, serde_json::to_vec(&payload).ok())
                }
                _ => (
                    501,
                    serde_json::to_vec(&json!({
                        "error": "unsupported_operation",
                        "operation": req.operation
                    }))
                    .ok(),
                ),
            };
            let mut resp = json!({ "code": code });
            if let Some(bytes) = body_bytes {
                resp["body"] = Value::String(encode_standard_base64(&bytes));
            }
            let _ = self.exchange_at_epoch(
                epoch,
                &json!({
                    "command": "companion-reply",
                    "id": req.ticket,
                    "companionResponse": resp,
                }),
                false,
            );
            handled += 1;
        }
        handled
    }

    pub(crate) fn shutdown_async(self: &Arc<Self>) {
        if let Some(active) = self.detach_child() {
            let _ = std::thread::Builder::new()
                .name("cloak-gpui-handoff-stop".into())
                .spawn(move || drop(active));
        }
    }

    pub(crate) fn shutdown_sync(&self) {
        drop(self.detach_child());
    }

    pub(crate) fn clear_persisted_pairing_offline_checked(&self) -> Result<(), String> {
        self.shutdown_sync();
        let epoch = self.current_epoch();
        let mut io = self
            .io
            .lock()
            .map_err(|_| "Phone Companion is unavailable.")?;
        ensure!(
            !self.is_running(),
            "Phone Companion restarted. Stop it and try again."
        );
        *io = None;
        const FOLDER_ERROR: &str =
            "Can’t safely access the Phone Companion folder. Check its permissions and try again.";
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            ensure!(
                !self.data_dir.ancestors().any(|p| {
                    p.symlink_metadata()
                        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
                }),
                FOLDER_ERROR
            );
        }
        let root = ProjectRoot::open(self.data_dir.clone()).map_err(|_| FOLDER_ERROR)?;
        let dir = root.root().map_err(|_| FOLDER_ERROR)?;
        let mut errors = Vec::new();
        for file in PAIRING_FILES {
            ensure!(
                !self.is_stale(epoch),
                "Removal interrupted. Unlock Cloak and choose Unpair All again."
            );
            if let Err(err) = dir.remove_file(file)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                errors.push(format!("{file} ({err})"));
            }
        }
        ensure!(
            errors.is_empty(),
            format!(
                "Some Phone Companion files remain. Check their permissions and choose Unpair All again. {}",
                errors.join(", ")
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
    let fallback = cloak_platform::PlatformCapabilities::current().default_device_label();
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().chars().take(60).collect::<String>())
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\']))
        .unwrap_or_else(|| fallback.into())
}
