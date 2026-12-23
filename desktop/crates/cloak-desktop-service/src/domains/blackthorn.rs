//! Blackthorn loopback discovery and ownership of the local `blackthorn serve` process.

#[cfg(feature = "pack-private-crypto")]
use std::io::{self, Read};
#[cfg(feature = "pack-private-crypto")]
use std::path::Path;
#[cfg(feature = "pack-private-crypto")]
use std::process::{Child, ChildStderr, Command, Stdio};
#[cfg(feature = "pack-private-crypto")]
use std::sync::{Arc, Mutex, MutexGuard};
#[cfg(feature = "pack-private-crypto")]
use std::thread;
#[cfg(feature = "pack-private-crypto")]
use std::time::{Duration, Instant};

#[cfg(feature = "pack-private-crypto")]
use chrono::Utc;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::blackthorn::blackthorn_state_path;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::credentials::WalletSigningKey;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-private-crypto")]
use cloak_core::storage::{
    ProcessJobObject, SecretStore, reject_symlink_path, spawn_managed_child,
};
use cloak_core::{BlackthornCliInfo, BlackthornConnectionMode};
#[cfg(feature = "pack-private-crypto")]
use cloak_core::{BlackthornError, EncryptedCredentialStore};
#[cfg(feature = "pack-private-crypto")]
use cloak_pack_private_crypto::blackthorn::{
    format_bridge_exit_error, format_bridge_timeout_error, format_stderr_hint, unchecked_cli_info,
};

use crate::service::DesktopService;

#[cfg(feature = "pack-private-crypto")]
const CANCELLED: &str = "Blackthorn bridge start was cancelled due to a posture or session change.";
#[cfg(feature = "pack-private-crypto")]
const START_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "pack-private-crypto")]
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

#[cfg(feature = "pack-private-crypto")]
pub(crate) struct ManagedBlackthornBridge {
    inner: Mutex<ManagedBridgeInner>,
}

#[cfg(feature = "pack-private-crypto")]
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

#[cfg(feature = "pack-private-crypto")]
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
        (inner.op_gen == generation)
            .then_some(inner)
            .ok_or_else(|| CANCELLED.into())
    }

    pub(crate) fn stop(&self) {
        let _ = self.stop_current(None, None);
    }

    // A delayed start may clean up its own child, never a later start's replacement.
    fn stop_current(&self, expected: Option<u64>, error: Option<String>) -> Result<u64, String> {
        let (child, job, generation) = {
            let mut inner = match expected {
                Some(g) => self.current(g)?,
                None => self.lock(),
            };
            inner.op_gen = inner.op_gen.saturating_add(1);
            (
                inner.managed_port,
                inner.external_reachable,
                inner.last_error,
            ) = (None, false, error);
            inner.live_models.clear();
            inner.stderr_tail = Arc::default();
            (inner.child.take(), inner.job.take(), inner.op_gen)
        };
        terminate(child, job);
        Ok(generation)
    }
}

#[cfg(feature = "pack-private-crypto")]
impl Drop for ManagedBlackthornBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(feature = "pack-private-crypto")]
fn terminate(child: Option<Child>, job: Option<ProcessJobObject>) {
    if let Some(job) = job {
        job.terminate_all();
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(feature = "pack-private-crypto")]
fn drain_stderr(mut pipe: ChildStderr, tail: Arc<Mutex<String>>) {
    let (mut bytes, mut used) = ([0; 4 * 1024], 0);
    while used < bytes.len() {
        match pipe.read(&mut bytes[used..]) {
            Ok(0) => return,
            Ok(n) => used += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
        *tail.lock().unwrap_or_else(|e| e.into_inner()) =
            format_stderr_hint(&bytes[..used], bytes.len());
    }
    let _ = io::copy(&mut pipe, &mut io::sink());
}

#[cfg(feature = "pack-private-crypto")]
fn read_hint(tail: &Mutex<String>) -> Option<String> {
    let hint = tail.lock().unwrap_or_else(|e| e.into_inner());
    (!hint.is_empty()).then(|| hint.clone())
}

#[cfg(feature = "pack-private-crypto")]
fn reap_if_exited(inner: &mut ManagedBridgeInner) {
    if inner
        .child
        .as_mut()
        .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
    {
        (inner.child, inner.job, inner.managed_port) = (None, None, None);
        if inner.last_error.is_none() {
            inner.last_error = read_hint(&inner.stderr_tail);
        }
    }
}

#[cfg(feature = "pack-private-crypto")]
fn require_child(inner: &mut ManagedBridgeInner) -> Result<(), String> {
    reap_if_exited(inner);
    if inner.child.is_some() {
        return Ok(());
    }
    let hint = read_hint(&inner.stderr_tail).or_else(|| inner.last_error.clone());
    let err = format_bridge_exit_error(hint.as_deref());
    inner.last_error = Some(err.clone());
    Err(err)
}

#[cfg(feature = "pack-private-crypto")]
fn saved_api_key(data_dir: &Path, fixture_mode: bool) -> Option<WalletSigningKey> {
    let cred_path = data_dir.join("credentials.enc");
    if fixture_mode || reject_symlink_path(&cred_path).is_err() || !cred_path.is_file() {
        return None;
    }
    EncryptedCredentialStore::open(cred_path, SecretStore::new(data_dir))
        .ok()?
        .provider_api_key("blackthorn")
        .map(|k| WalletSigningKey::new(k.to_string()))
}

#[cfg(feature = "pack-private-crypto")]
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

#[cfg(feature = "pack-private-crypto")]
impl DesktopService {
    fn blackthorn_bridge(&self) -> Arc<ManagedBlackthornBridge> {
        Arc::clone(&self.lock_inner().blackthorn_bridge)
    }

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
            cli: inner
                .cli_cache
                .clone()
                .unwrap_or_else(|| unchecked_cli_info(cfg!(windows))),
            cli_checked: inner.cli_cache.is_some(),
            live_models: inner.live_models.clone(),
            last_error: inner.last_error.clone(),
        }
    }

    pub fn blackthorn_live_models(&self) -> Vec<String> {
        self.blackthorn_bridge().lock().live_models.clone()
    }

    pub fn refresh_blackthorn_cli_info_blocking(&self) -> BlackthornCliInfo {
        let cli = cloak_core::detect_blackthorn_cli_in(Some(&self.data_dir()));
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
        let (bridge, settings) = (self.blackthorn_bridge(), self.door_route_settings());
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
                if bridge.lock().op_gen != generation
                    || (path.exists() && state.config.bridge_port != port)
                {
                    return Err(BlackthornError::InvalidConfig(CANCELLED.into()));
                }
                if !path.exists() {
                    state.config.bridge_port = port;
                    state.config.via_tor_attestation = settings.blackthorn_tor;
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

    pub fn sync_blackthorn_profile(
        &self,
        connection_mode: BlackthornConnectionMode,
        port: u16,
        via_tor: bool,
    ) -> Result<(), String> {
        cloak_core::validate_blackthorn_port(port).map_err(|e| e.to_string())?;
        let data_dir = self.data_dir();
        reject_symlink_path(&blackthorn_state_path(&data_dir)).map_err(|e| e.to_string())?;
        let mut stop_bridge = false;
        let saved = cloak_core::mutate_blackthorn_state(&data_dir, |state| {
            stop_bridge |=
                cloak_core::apply_blackthorn_connection_mode(state, connection_mode, false);
            if state.config.bridge_port != port {
                stop_bridge = true;
                state.last_bridge_models.clear();
                state.last_bridge_checked_at = None;
            }
            (state.config.bridge_port, state.config.via_tor_attestation) = (port, via_tor);
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        let (rt, mut changed_port) = (self.door_rt(), false);
        let cfg = rt.door_state.update_config(|cfg| {
            changed_port =
                cfg.blackthorn_port != port || cfg.blackthorn_connection_mode != connection_mode;
            cfg.blackthorn_connection_mode = connection_mode;
            (cfg.blackthorn_port, cfg.blackthorn_tor) = (port, via_tor);
            cfg.chat_models.insert(
                cloak_core::DoorRoute::Blackthorn,
                saved.config.selected_model_id.clone(),
            );
        });
        rt.composite.sync_from_config(&cfg);
        if stop_bridge
            || changed_port
            || self
                .blackthorn_bridge()
                .lock()
                .managed_port
                .is_some_and(|p| p != port)
        {
            self.stop_blackthorn_bridge();
        }
        Ok(())
    }

    pub fn start_blackthorn_bridge_blocking(
        &self,
        expected_generation: u64,
        expected_epoch: u64,
    ) -> Result<BlackthornBridgeStatus, String> {
        let bridge = self.blackthorn_bridge();
        let initial_gen = bridge.lock().op_gen;
        let check_posture = || -> Result<(), String> {
            let s = self.snapshot().map_err(|e| e.to_string())?;
            let ok = !s.locked
                && (s.service_generation, s.policy_epoch) == (expected_generation, expected_epoch)
                && !s.offline_session_enforced
                && s.security_profile == SecurityProfile::PrivateCloud;
            ok.then_some(()).ok_or_else(|| CANCELLED.into())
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
            (inner.child, inner.job, inner.managed_port) = (Some(child), job, Some(port));
            inner.stderr_tail = Arc::clone(&tail);
        }
        let check_child = || -> Result<(), String> {
            check_posture()?;
            require_child(&mut *bridge.current(my_gen)?)
        };
        let deadline = Instant::now() + START_TIMEOUT;
        let result = (|| -> Result<BlackthornBridgeStatus, String> {
            let mut next = Instant::now() + POLL_INTERVAL;
            loop {
                thread::sleep(next.min(deadline).saturating_duration_since(Instant::now()));
                check_child()?;
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                next = now + POLL_INTERVAL;
                let Ok(res) = handle
                    .block_on(async { tokio::time::timeout_at(deadline.into(), probe()).await })
                else {
                    break;
                };
                let response = res.map_err(|e| e.to_string())?;
                if response.reachable {
                    check_posture()?;
                    self.apply_blackthorn_probe(port, true, response.models, my_gen, true)?;
                    check_child()?;
                    return Ok(self.blackthorn_bridge_status());
                }
            }
            check_child()?;
            let hint = read_hint(&tail);
            Err(format_bridge_timeout_error(hint.as_deref()))
        })();
        if let Err(error) = &result {
            bridge.stop_current(Some(my_gen), (error != CANCELLED).then(|| error.clone()))?;
        }
        result
    }

    pub fn stop_blackthorn_bridge(&self) {
        self.blackthorn_bridge().stop();
    }
}

#[cfg(not(feature = "pack-private-crypto"))]
fn unavailable_blackthorn_cli() -> BlackthornCliInfo {
    BlackthornCliInfo {
        installed: false,
        path: None,
        version: None,
        supports_full_attestation: false,
        platform_note: "Private Crypto pack is not installed in this build. Enable \
                        `pack-private-crypto` to manage the local Blackthorn bridge."
            .into(),
    }
}

#[cfg(not(feature = "pack-private-crypto"))]
impl DesktopService {
    pub fn blackthorn_bridge_status(&self) -> BlackthornBridgeStatus {
        BlackthornBridgeStatus {
            running: false,
            managed: false,
            port: self.door_route_settings().blackthorn_port,
            pid: None,
            cli: unavailable_blackthorn_cli(),
            cli_checked: false,
            live_models: Vec::new(),
            last_error: Some("Private Crypto pack is not installed in this build.".into()),
        }
    }

    pub fn blackthorn_live_models(&self) -> Vec<String> {
        Vec::new()
    }

    pub fn refresh_blackthorn_cli_info_blocking(&self) -> BlackthornCliInfo {
        unavailable_blackthorn_cli()
    }

    pub fn record_blackthorn_bridge_probe(
        &self,
        _port: u16,
        _reachable: bool,
        _models: Vec<String>,
    ) {
    }

    pub fn sync_blackthorn_profile(
        &self,
        _connection_mode: BlackthornConnectionMode,
        _port: u16,
        _via_tor: bool,
    ) -> Result<(), String> {
        Err(
            "Private Crypto pack is not installed in this build. Enable `pack-private-crypto` \
             to configure Blackthorn."
                .into(),
        )
    }

    pub fn start_blackthorn_bridge_blocking(
        &self,
        _expected_generation: u64,
        _expected_epoch: u64,
    ) -> Result<BlackthornBridgeStatus, String> {
        Err(
            "Private Crypto pack is not installed in this build. Enable `pack-private-crypto` \
             to start the Blackthorn bridge."
                .into(),
        )
    }

    pub fn stop_blackthorn_bridge(&self) {}
}
