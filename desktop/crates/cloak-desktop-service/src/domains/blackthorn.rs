//! Blackthorn loopback discovery and ownership of the local `blackthorn serve` process.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::blackthorn::blackthorn_state_path;
use cloak_core::credentials::WalletSigningKey;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    ProcessJobObject, SecretStore, reject_symlink_path, spawn_managed_child,
};
use cloak_core::{BlackthornCliInfo, BlackthornError, EncryptedCredentialStore};

use crate::service::DesktopService;

const CANCELLED: &str = "Blackthorn bridge start was cancelled due to a posture or session change.";
const START_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlackthornBridgeStatus {
    pub running: bool,
    pub managed: bool,
    pub port: u16,
    pub pid: Option<u32>,
    pub cli: BlackthornCliInfo,
    pub cli_checked: bool,
    pub live_models: Vec<String>,
    pub last_error: Option<String>,
}

pub(crate) struct ManagedBlackthornBridge {
    inner: Mutex<ManagedBridgeInner>,
}

#[derive(Default)]
struct ManagedBridgeInner {
    child: Option<Child>,
    job: Option<ProcessJobObject>,
    managed_port: Option<u16>,
    external_reachable: bool,
    cli_cache: Option<BlackthornCliInfo>,
    live_models: Vec<String>,
    last_error: Option<String>,
    op_gen: u64,
    stderr_tail: Arc<Mutex<String>>,
}

impl ManagedBlackthornBridge {
    pub(crate) fn new_for_dir(data_dir: &Path) -> Self {
        let path = blackthorn_state_path(data_dir);
        let live_models = if reject_symlink_path(&path).is_ok() && path.is_file() {
            cloak_core::load_blackthorn_state(data_dir).last_bridge_models
        } else {
            Vec::new()
        };
        Self {
            inner: Mutex::new(ManagedBridgeInner {
                live_models,
                ..Default::default()
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ManagedBridgeInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn current(&self, generation: u64) -> Result<MutexGuard<'_, ManagedBridgeInner>, String> {
        let inner = self.lock();
        if inner.op_gen != generation {
            return Err(CANCELLED.into());
        }
        Ok(inner)
    }

    pub(crate) fn stop(&self) {
        let _ = self.stop_current(None, None);
    }

    // A delayed start may clean up its own child, never a later start's replacement.
    fn stop_current(&self, expected: Option<u64>, error: Option<String>) -> Result<u64, String> {
        let (child, job, generation) = {
            let mut inner = match expected {
                Some(generation) => self.current(generation)?,
                None => self.lock(),
            };
            inner.op_gen = inner.op_gen.saturating_add(1);
            inner.managed_port = None;
            inner.external_reachable = false;
            inner.live_models.clear();
            inner.last_error = error;
            inner.stderr_tail = Arc::default();
            (inner.child.take(), inner.job.take(), inner.op_gen)
        };
        terminate(child, job);
        Ok(generation)
    }
}

impl Drop for ManagedBlackthornBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

fn terminate(child: Option<Child>, job: Option<ProcessJobObject>) {
    if let Some(job) = job {
        job.terminate_all();
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn drain_stderr(mut pipe: ChildStderr, tail: Arc<Mutex<String>>) {
    let mut bytes = [0; 4 * 1024];
    let mut used = 0;
    while used < bytes.len() {
        match pipe.read(&mut bytes[used..]) {
            Ok(0) => return,
            Ok(n) => used += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
        // Keep diagnostic scrubbing off the status/render path. Publish before EOF so a
        // bridge that hangs during startup still has a useful timeout message.
        let raw = String::from_utf8_lossy(&bytes[..used]);
        let mut hint = stderr_hint(raw.trim());
        hint.truncate(hint.floor_char_boundary(bytes.len()));
        *tail.lock().unwrap_or_else(|e| e.into_inner()) = hint;
    }
    let _ = io::copy(&mut pipe, &mut io::sink());
}

fn stderr_hint(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if ["login", "token", "unauthorized"]
        .into_iter()
        .any(|s| lower.contains(s))
    {
        return "save your API key above or run `blackthorn login`.".into();
    }
    redact_diagnostic_text(text)
}

fn read_hint(tail: &Mutex<String>) -> Option<String> {
    let hint = tail.lock().unwrap_or_else(|e| e.into_inner());
    (!hint.is_empty()).then(|| hint.clone())
}

fn reap_if_exited(inner: &mut ManagedBridgeInner) {
    if let Some(child) = inner.child.as_mut()
        && let Ok(Some(_)) = child.try_wait()
    {
        inner.child = None;
        inner.job = None;
        inner.managed_port = None;
        if inner.last_error.is_none() {
            inner.last_error = read_hint(&inner.stderr_tail);
        }
    }
}

fn require_child(inner: &mut ManagedBridgeInner) -> Result<(), String> {
    reap_if_exited(inner);
    if inner.child.is_some() {
        return Ok(());
    }
    let hint = read_hint(&inner.stderr_tail).or_else(|| inner.last_error.clone());
    let error = match hint.as_deref().and_then(|s| s.lines().next()) {
        Some(line) => format!("Blackthorn bridge exited: {line}"),
        None => "Blackthorn bridge exited before it was ready.".into(),
    };
    inner.last_error = Some(error.clone());
    Err(error)
}

fn unchecked_cli() -> BlackthornCliInfo {
    BlackthornCliInfo {
        installed: false,
        path: None,
        version: None,
        supports_full_attestation: false,
        platform_note: if cfg!(windows) {
            "On Windows, run `blackthorn serve` inside WSL2."
        } else {
            "Arcium provides the Blackthorn CLI for macOS and Linux."
        }
        .into(),
    }
}

fn saved_api_key(data_dir: &Path, fixture_mode: bool) -> Option<WalletSigningKey> {
    let cred_path = data_dir.join("credentials.enc");
    if fixture_mode || reject_symlink_path(&cred_path).is_err() || !cred_path.is_file() {
        return None;
    }
    let store = EncryptedCredentialStore::open(cred_path, SecretStore::new(data_dir)).ok()?;
    store
        .provider_api_key("blackthorn")
        .map(|key| WalletSigningKey::new(key.to_string()))
}

fn spawn_bridge(
    cli_path: &str,
    port: u16,
    api_key: Option<WalletSigningKey>,
    tail: Arc<Mutex<String>>,
) -> Result<(Child, Option<ProcessJobObject>), String> {
    let mut cmd = Command::new(cli_path);
    cmd.args(["serve", "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(key) = &api_key {
        cmd.env("BLACKTHORN_TOKEN", key.as_str());
        cmd.env_remove("BLLM_TOKEN");
    }
    let spawned = spawn_managed_child(cmd);
    drop(api_key);
    let mut child = spawned.map_err(|e| format!("Could not start the Blackthorn bridge: {e}"))?;
    let job = ProcessJobObject::attach_pid(child.id()).ok();
    if let Some(pipe) = child.stderr.take()
        && let Err(e) = thread::Builder::new()
            .name("blackthorn-stderr".into())
            .spawn(move || drain_stderr(pipe, tail))
    {
        terminate(Some(child), job);
        return Err(format!("Could not read Blackthorn diagnostics: {e}"));
    }
    Ok((child, job))
}

impl DesktopService {
    fn blackthorn_bridge(&self) -> Arc<ManagedBlackthornBridge> {
        Arc::clone(&self.lock_inner().blackthorn_bridge)
    }

    /// Uses only the in-memory configuration, process handle and cached discovery results.
    pub fn blackthorn_bridge_status(&self) -> BlackthornBridgeStatus {
        let port = self.door_route_settings().blackthorn_port;
        let bridge = self.blackthorn_bridge();
        let mut inner = bridge.lock();
        reap_if_exited(&mut inner);
        let managed = inner.child.is_some();
        BlackthornBridgeStatus {
            running: managed || inner.external_reachable,
            managed,
            port,
            pid: inner.child.as_ref().map(Child::id),
            cli: inner.cli_cache.clone().unwrap_or_else(unchecked_cli),
            cli_checked: inner.cli_cache.is_some(),
            live_models: inner.live_models.clone(),
            last_error: inner.last_error.clone(),
        }
    }

    pub fn blackthorn_live_models(&self) -> Vec<String> {
        self.blackthorn_bridge().lock().live_models.clone()
    }

    pub fn refresh_blackthorn_cli_info_blocking(&self) -> BlackthornCliInfo {
        let data_dir = self.data_dir();
        let cli = cloak_core::detect_blackthorn_cli_in(Some(&data_dir));
        self.blackthorn_bridge().lock().cli_cache = Some(cli.clone());
        cli
    }

    pub fn record_blackthorn_bridge_probe(&self, port: u16, reachable: bool, models: Vec<String>) {
        let generation = self.blackthorn_bridge().lock().op_gen;
        let _ = self.apply_blackthorn_probe(port, reachable, models, generation, false);
    }

    fn apply_blackthorn_probe(
        &self,
        port: u16,
        reachable: bool,
        models: Vec<String>,
        generation: u64,
        managed_start: bool,
    ) -> Result<(), String> {
        let bridge = self.blackthorn_bridge();
        let settings = self.door_route_settings();
        if settings.blackthorn_port != port {
            return Err(CANCELLED.into());
        }
        {
            let mut inner = bridge.current(generation)?;
            if managed_start {
                require_child(&mut inner)?;
            } else {
                reap_if_exited(&mut inner);
            }
            if inner.child.is_none() {
                inner.external_reachable = reachable;
            }
            if !reachable {
                if inner.child.is_none() {
                    inner.live_models.clear();
                }
                return Ok(());
            }
            inner.live_models.clone_from(&models);
            inner.last_error = None;
        }

        let data_dir = self.data_dir();
        let path = blackthorn_state_path(&data_dir);
        let saved = reject_symlink_path(&path).is_ok()
            && cloak_core::mutate_blackthorn_state(&data_dir, |state| {
                // A profile save may have won the disk lock while this probe was in flight.
                if bridge.lock().op_gen != generation {
                    return Err(BlackthornError::InvalidConfig(CANCELLED.into()));
                }
                if !path.exists() {
                    state.config.bridge_port = port;
                    state.config.via_tor_attestation = settings.blackthorn_tor;
                } else if state.config.bridge_port != port {
                    return Err(BlackthornError::InvalidConfig(CANCELLED.into()));
                }
                state.last_bridge_models = models;
                state.last_bridge_checked_at = Some(Utc::now().to_rfc3339());
                Ok(())
            })
            .is_ok();
        let mut inner = bridge.current(generation)?;
        if !saved {
            inner.last_error = Some("Could not save the Blackthorn model list.".into());
        }
        Ok(())
    }

    pub fn sync_blackthorn_profile(&self, port: u16, via_tor: bool) -> Result<(), String> {
        cloak_core::validate_blackthorn_port(port).map_err(|e| e.to_string())?;
        let data_dir = self.data_dir();
        reject_symlink_path(&blackthorn_state_path(&data_dir)).map_err(|e| e.to_string())?;
        cloak_core::mutate_blackthorn_state(&data_dir, |state| {
            if state.config.bridge_port != port {
                state.last_bridge_models.clear();
                state.last_bridge_checked_at = None;
            }
            state.config.bridge_port = port;
            state.config.via_tor_attestation = via_tor;
            Ok(())
        })
        .map_err(|e| e.to_string())?;

        let rt = self.door_rt();
        let mut changed_port = false;
        let cfg = rt.door_state.update_config(|cfg| {
            changed_port = cfg.blackthorn_port != port;
            cfg.blackthorn_port = port;
            cfg.blackthorn_tor = via_tor;
        });
        rt.composite.sync_from_config(&cfg);
        let managed_port = self.blackthorn_bridge().lock().managed_port;
        if changed_port || managed_port.is_some_and(|p| p != port) {
            self.stop_blackthorn_bridge();
        }
        Ok(())
    }

    /// Run on a blocking worker. Discovery, credential access and readiness checks can take seconds.
    pub fn start_blackthorn_bridge_blocking(
        &self,
        expected_generation: u64,
        expected_epoch: u64,
    ) -> Result<BlackthornBridgeStatus, String> {
        let bridge = self.blackthorn_bridge();
        let initial_gen = bridge.lock().op_gen;
        let check_posture = || -> Result<(), String> {
            let s = self.snapshot().map_err(|e| e.to_string())?;
            if s.locked
                || s.service_generation != expected_generation
                || s.policy_epoch != expected_epoch
                || s.offline_session_enforced
                || s.security_profile != SecurityProfile::PrivateCloud
            {
                return Err(CANCELLED.into());
            }
            Ok(())
        };
        check_posture()?;
        let port = self.door_route_settings().blackthorn_port;
        cloak_core::validate_blackthorn_port(port).map_err(|e| e.to_string())?;
        let handle = self.runtime_bridge().handle();
        let probe =
            || cloak_core::probe_blackthorn_bridge(SecurityProfile::PrivateCloud, false, port);
        let initial = handle.block_on(probe()).map_err(|e| e.to_string())?;
        check_posture()?;
        drop(bridge.current(initial_gen)?);
        let cli = self.refresh_blackthorn_cli_info_blocking();
        check_posture()?;
        self.apply_blackthorn_probe(port, initial.reachable, initial.models, initial_gen, false)?;
        if initial.reachable {
            let status = self.blackthorn_bridge_status();
            drop(bridge.current(initial_gen)?);
            return Ok(status);
        }
        let Some(cli_path) = cli.path.filter(|_| cli.installed) else {
            return Err("Install the Blackthorn CLI first (or run `blackthorn serve` inside WSL2 on Windows).".into());
        };

        let api_key = saved_api_key(&self.data_dir(), self.is_fixture_mode());
        check_posture()?;
        let stopped_gen = bridge.stop_current(Some(initial_gen), None)?;
        check_posture()?;
        let my_gen = {
            let mut inner = bridge.current(stopped_gen)?;
            inner.op_gen = inner.op_gen.saturating_add(1);
            inner.op_gen
        };
        let tail = Arc::default();
        let (child, job) = spawn_bridge(&cli_path, port, api_key, Arc::clone(&tail))?;
        let allowed = check_posture().is_ok();
        {
            let mut inner = bridge.lock();
            if inner.op_gen != my_gen || !allowed {
                drop(inner);
                terminate(Some(child), job);
                return Err(CANCELLED.into());
            }
            inner.child = Some(child);
            inner.job = job;
            inner.managed_port = Some(port);
            inner.stderr_tail = Arc::clone(&tail);
        }

        let deadline = Instant::now() + START_TIMEOUT;
        let wait_for_bridge = || -> Result<BlackthornBridgeStatus, String> {
            let mut next = Instant::now() + POLL_INTERVAL;
            loop {
                thread::sleep(next.min(deadline).saturating_duration_since(Instant::now()));
                check_posture()?;
                require_child(&mut *bridge.current(my_gen)?)?;
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                next = now + POLL_INTERVAL;
                let reply = handle
                    .block_on(async { tokio::time::timeout_at(deadline.into(), probe()).await });
                let Ok(result) = reply else {
                    break;
                };
                let response = result.map_err(|e| e.to_string())?;
                if response.reachable {
                    check_posture()?;
                    self.apply_blackthorn_probe(port, true, response.models, my_gen, true)?;
                    check_posture()?;
                    let status = self.blackthorn_bridge_status();
                    require_child(&mut *bridge.current(my_gen)?)?;
                    return Ok(status);
                }
            }
            check_posture()?;
            require_child(&mut *bridge.current(my_gen)?)?;
            let mut error = "Blackthorn bridge did not respond within 10 seconds.".to_string();
            if let Some(hint) = read_hint(&tail)
                && let Some(line) = hint.lines().next()
            {
                error.push(' ');
                error.push_str(line);
            }
            Err(error)
        };
        let result = wait_for_bridge();
        if let Err(error) = &result {
            let hint = (error != CANCELLED).then(|| error.clone());
            bridge.stop_current(Some(my_gen), hint)?;
        }
        result
    }

    pub fn stop_blackthorn_bridge(&self) {
        let bridge = self.blackthorn_bridge();
        bridge.stop();
    }
}
