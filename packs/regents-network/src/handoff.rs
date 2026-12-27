//! `cloak-handoff` Phone Companion sidecar bridge & wire protocol with strict lock separation:
//! `active_child` is NEVER held across blocking stdio I/O, so policy teardown, timeout watchdogs,
//! and `Drop` terminate the child immediately.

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
use cloak_pack_sdk::path_safety::{open_non_symlink_dir, resolve_non_symlink_path, wipe_bytes};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::directory::{CLOAK_HANDOFF_DEFAULT_PORT, nonblank};

use cloak_core::storage::HANDOFF_KEY_DOMAIN as KEY_DOMAIN;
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
pub struct CompanionPairedDevice {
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
pub struct HandoffWireStatus {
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
pub struct CompanionItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct CompanionInviteData {
    pub url: String,
    pub spki_pin: Option<String>,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
    pub expires_at_unix: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionCallbackRequest {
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
    request: Option<CompanionCallbackRequest>,
}

#[derive(Debug, Clone)]
pub struct CompanionStatusOutcome {
    pub action: Option<Value>,
    pub lan_origin: Option<String>,
    pub fingerprint: Option<String>,
    pub wire: HandoffWireStatus,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum GuardianStatus {
    #[default]
    Unknown,
    Empty,
    Staged,
    ConfirmClear,
}

#[derive(Debug, Clone)]
pub struct AztecSummaryInput {
    pub status: String,
    pub network: String,
    pub is_preview_network: bool,
    pub pxe_ready: bool,
    pub tor_posture: String,
    pub revolut_rail_enabled: bool,
    pub pending_handoff_count: usize,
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
pub type FixtureExchange = dyn Fn(&Value) -> Result<Value, String> + Send + Sync;

pub struct HandoffBridge {
    data_dir: PathBuf,
    fixture_mode: bool,
    #[cfg(feature = "fixture-pilot")]
    pub fixture_peer: Option<(String, Box<FixtureExchange>)>,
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

pub fn wallets_summary_payload(
    profile: Option<SecurityProfile>,
    tor: bool,
    aztec: &AztecSummaryInput,
) -> Value {
    let prof = match profile {
        Some(SecurityProfile::PrivateCloud) => "privateCloud",
        Some(SecurityProfile::AnonCloud) => "anonCloud",
        _ => "localOnly",
    };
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
    pub fn new(data_dir: PathBuf, fixture_mode: bool) -> Arc<Self> {
        let data_dir = if fixture_mode {
            data_dir
        } else {
            cloak_core::storage::phone_pairing_dir(&data_dir)
        };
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

    pub fn available(&self) -> bool {
        if self.fixture_mode {
            self.has_peer()
        } else {
            Self::locate_sidecar().is_some()
        }
    }

    pub fn has_peer(&self) -> bool {
        #[cfg(feature = "fixture-pilot")]
        if self.fixture_mode {
            return self.fixture_peer.is_some();
        }
        self.is_running()
    }

    pub fn lan_origin(&self, port: u16) -> Option<String> {
        (!self.fixture_mode)
            .then(|| detect_primary_lan_origin(port))
            .flatten()
    }

    pub fn locate_sidecar() -> Option<PathBuf> {
        let (bin, dirs) = if cfg!(windows) {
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

    pub fn has_persisted_pairing(&self) -> bool {
        self.data_dir
            .join(STORE_FILE)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    }

    pub fn has_local_pairing_files(&self) -> bool {
        PAIRING_FILES
            .iter()
            .any(|f| self.data_dir.join(f).symlink_metadata().is_ok())
    }

    pub fn is_running(&self) -> bool {
        self.active_child.lock().ok().is_some_and(|g| g.is_some())
    }

    pub fn current_epoch(&self) -> u64 {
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

    pub fn saved_tailscale_origin(&self) -> Option<String> {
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
        if self.data_dir.join(STORE_FILE).exists() {
            if self.data_dir.ends_with("conversations") {
                return Err(
                    "Restore your previous phone in Local → Archive, then reopen Companion.".into(),
                );
            }
            return Err(
                "The pairing key is missing. Restore the original key before reconnecting.".into(),
            );
        }
        if !allow_create {
            return Err("Companion key not initialized yet.".into());
        }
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

    pub fn fingerprint(&self, allow_create: bool) -> Result<String, String> {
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

    pub fn exchange_at_epoch(
        self: &Arc<Self>,
        ep: u64,
        req: &Value,
        spawn: bool,
    ) -> Result<Value, String> {
        let mut io_slot = self
            .io
            .lock()
            .map_err(|_| "Phone Companion helper lock poisoned.")?;
        if self.is_stale(ep) {
            return Err(PAUSED_MSG.into());
        }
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
            if !spawn {
                return Err("Phone Companion helper is stopped.".into());
            }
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

    pub fn run_status_command(
        self: &Arc<Self>,
        ep: u64,
        pre: Option<Value>,
        spawn: bool,
        policy_epoch: u64,
    ) -> Result<CompanionStatusOutcome, String> {
        if let Some(cmd) = &pre {
            self.exchange_at_epoch(ep, cmd, spawn)?;
        }
        let (lan, fp) = (
            self.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT),
            self.fingerprint(false).ok(),
        );
        let wire = if spawn || self.has_peer() {
            let raw = self.exchange_at_epoch(
                ep,
                &json!({ "command": "status", "policyEpoch": policy_epoch }),
                spawn,
            )?;
            serde_json::from_value(raw)
                .map_err(|e| format!("Invalid companion status payload: {e}"))?
        } else {
            HandoffWireStatus::default()
        };
        Ok(CompanionStatusOutcome {
            action: pre,
            lan_origin: lan,
            fingerprint: fp,
            wire,
        })
    }

    pub fn create_pairing_invite(
        self: &Arc<Self>,
        ep: u64,
        saved_ts: Option<String>,
    ) -> Result<(CompanionInviteData, String), String> {
        let lan = self.lan_origin(CLOAK_HANDOFF_DEFAULT_PORT);
        let ts = saved_ts.or_else(|| self.saved_tailscale_origin());
        if lan.is_none() && ts.is_none() {
            return Err(
                "Connect to Wi-Fi / LAN (or configure an HTTPS Tailscale address) before generating a pairing QR."
                    .into(),
            );
        }
        if self.current_epoch() != ep {
            return Err("Phone Companion session changed before generating pairing QR.".into());
        }
        let fp = self.fingerprint(true)?;
        let mut cmd = json!({ "command": "invite", "fingerprint": fp });
        if let Some(ref u) = lan {
            cmd["lan"] = Value::String(u.clone());
        }
        if let Some(ref u) = ts {
            cmd["server"] = Value::String(u.clone());
        }
        let raw = self.exchange_at_epoch(ep, &cmd, true)?;
        let sf = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_owned);
        let url = nonblank(raw.get("url").and_then(Value::as_str))
            .map(str::to_owned)
            .ok_or("Pairing URL missing from `cloak-handoff` response.")?;
        let exp = raw
            .get("expiresAt")
            .and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp())
            .ok_or("Pairing invitation has no valid expiration. Generate a new QR.")?;
        Ok((
            CompanionInviteData {
                url,
                spki_pin: sf("spkiPin"),
                lan_origin: sf("lan").or(lan),
                tailscale_origin: sf("server").or(ts),
                expires_at_unix: exp,
            },
            fp,
        ))
    }

    pub fn clear_guardian_copy(self: &Arc<Self>, ep: u64, policy_epoch: u64) -> Result<(), String> {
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

    pub fn drain_companion_callbacks<F>(self: &Arc<Self>, ep: u64, mut handler: F) -> usize
    where
        F: FnMut(&CompanionCallbackRequest, Option<&str>) -> (u16, Option<Vec<u8>>),
    {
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
            let (code, body) = handler(&req, fp.as_deref());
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

    pub fn shutdown_async(self: &Arc<Self>) {
        if let Some(a) = self.detach_child() {
            let _ = std::thread::Builder::new()
                .name("cloak-gpui-handoff-stop".into())
                .spawn(move || drop(a));
        }
    }

    pub fn shutdown_sync(&self) {
        drop(self.detach_child());
    }

    pub fn clear_persisted_pairing_offline_checked(&self) -> Result<(), String> {
        self.shutdown_sync();
        let ep = self.current_epoch();
        let mut io = self
            .io
            .lock()
            .map_err(|_| "Phone Companion is unavailable.")?;
        if self.is_running() {
            return Err("Phone Companion restarted. Stop it and try again.".into());
        }
        *io = None;
        const DIR_ERR: &str =
            "Can’t safely access the Phone Companion folder. Check its permissions and try again.";
        let dir = open_non_symlink_dir(&self.data_dir, DIR_ERR)?;
        let mut errs = Vec::new();
        for f in PAIRING_FILES {
            if self.is_stale(ep) {
                return Err(
                    "Removal interrupted. Unlock Cloak and choose Unpair All again.".into(),
                );
            }
            if let Err(e) = dir.remove_file(f)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                errs.push(format!("{f} ({e})"));
            }
        }
        if !errs.is_empty() {
            return Err(format!(
                "Some Phone Companion files remain. Check their permissions and choose Unpair All again. {}",
                errs.join(", ")
            ));
        }
        Ok(())
    }
}

pub fn detect_primary_lan_origin(port: u16) -> Option<String> {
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
    let fb = if cfg!(windows) {
        "Cloak on Windows"
    } else if cfg!(target_os = "linux") {
        "Cloak on Linux"
    } else {
        "Cloak Desktop"
    };
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().chars().take(60).collect::<String>())
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\']))
        .unwrap_or_else(|| fb.into())
}
