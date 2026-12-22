//! Process-wide supervision of the local `blackthorn serve` bridge.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::time;

use crate::credentials::WalletSigningKey;
use crate::diagnostics::redact_diagnostic_text;
use crate::security_profile::SecurityProfile;
use crate::storage::{ProcessJobObject, spawn_managed_child};

use super::{
    BlackthornBridgeProbe, BlackthornError, detect_blackthorn_cli_in, mutate_blackthorn_state,
    probe_blackthorn_bridge, validate_blackthorn_port,
};

const START_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(200);
const STDERR_LIMIT: usize = 4 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornBridgeStatus {
    pub running: bool,
    pub managed: bool,
    pub port: u16,
    pub pid: Option<u32>,
    pub live_models: Vec<String>,
    pub last_error: Option<String>,
}

struct ManagedChild {
    child: Child,
    job: Option<ProcessJobObject>,
    port: u16,
    stderr_tail: Arc<Mutex<String>>,
}

impl ManagedChild {
    fn terminate(mut self) {
        if let Some(job) = self.job.take() {
            job.terminate_all();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn hint(&self) -> Option<String> {
        let text = self.stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
        text.lines().next().map(str::to_owned)
    }
}

#[derive(Default)]
struct Bridge {
    op_gen: u64,
    managed: Option<ManagedChild>,
    external: Option<(PathBuf, u16)>,
    live_models: Vec<String>,
    last_error: Option<String>,
}

impl Bridge {
    /// Returns true only if the managed child is still running.
    fn reap_if_exited(&mut self) -> bool {
        let Some(process) = self.managed.as_mut() else {
            return false;
        };
        match process.child.try_wait() {
            Ok(None) => return true,
            Ok(Some(_)) => {
                self.last_error = Some(match process.hint() {
                    Some(hint) => format!("Blackthorn bridge exited: {hint}"),
                    None => "Blackthorn bridge exited.".into(),
                });
                self.managed = None;
                self.live_models.clear();
            }
            Err(e) => {
                // Retain ownership so startup cleanup or an explicit stop can still kill it.
                self.last_error = Some(format!("Could not check the Blackthorn bridge: {e}"));
            }
        }
        false
    }

    fn require_child(&mut self) -> Result<(), BlackthornError> {
        if !self.reap_if_exited() {
            return Err(BlackthornError::IoError(
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "Blackthorn bridge exited before it was ready.".into()),
            ));
        }
        Ok(())
    }

    fn status(&self, data_dir: &Path, port: u16) -> BlackthornBridgeStatus {
        let managed = self.managed.as_ref();
        let external_reachable = self
            .external
            .as_ref()
            .is_some_and(|(dir, p)| dir == data_dir && *p == port);
        let running = managed.is_some() || external_reachable;
        BlackthornBridgeStatus {
            running,
            managed: managed.is_some(),
            port: managed.map_or(port, |process| process.port),
            pid: managed.map(|process| process.child.id()),
            live_models: if running {
                self.live_models.clone()
            } else {
                Vec::new()
            },
            last_error: self.last_error.clone(),
        }
    }

    fn record(&mut self, data_dir: &Path, port: u16, reachable: bool, models: Vec<String>) {
        if let Some(process) = &self.managed {
            if process.port != port {
                return;
            }
        } else {
            self.external = reachable.then(|| (data_dir.to_path_buf(), port));
        }
        if reachable {
            self.live_models = models;
            self.last_error = None;
        } else {
            self.live_models.clear();
        }
    }
}

fn bridge() -> MutexGuard<'static, Bridge> {
    static BRIDGE: LazyLock<Mutex<Bridge>> = LazyLock::new(Mutex::default);
    BRIDGE.lock().unwrap_or_else(|e| e.into_inner())
}

fn cancelled() -> BlackthornError {
    BlackthornError::ProfileBlocked(
        "Blackthorn bridge start was cancelled after a posture change.".into(),
    )
}

fn current(generation: u64) -> Result<MutexGuard<'static, Bridge>, BlackthornError> {
    let inner = bridge();
    if inner.op_gen != generation {
        return Err(cancelled());
    }
    Ok(inner)
}

/// No disk, network, CLI discovery or blocking process wait on the status path.
pub fn blackthorn_bridge_status(data_dir: &Path, port: u16) -> BlackthornBridgeStatus {
    let mut inner = bridge();
    inner.reap_if_exited();
    inner.status(data_dir, port)
}

pub fn record_blackthorn_bridge_probe(
    data_dir: &Path,
    port: u16,
    reachable: bool,
    models: Vec<String>,
) {
    let mut inner = bridge();
    inner.reap_if_exited();
    inner.record(data_dir, port, reachable, models);
}

// Detach under the lock. A delayed startup must never kill a newer replacement.
fn stop_current(expected: Option<u64>, error: Option<String>) -> Result<u64, BlackthornError> {
    let (process, generation) = {
        let mut inner = match expected {
            Some(generation) => current(generation)?,
            None => bridge(),
        };
        inner.op_gen = inner.op_gen.wrapping_add(1);
        inner.external = None;
        inner.live_models.clear();
        inner.last_error = error;
        (inner.managed.take(), inner.op_gen)
    };
    if let Some(process) = process {
        process.terminate();
    }
    Ok(generation)
}

pub fn stop_managed_blackthorn_bridge() {
    let _ = stop_current(None, None);
}

fn truncate_hint(text: &mut String) {
    let mut end = text.len().min(STDERR_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

fn stderr_hint(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if ["login", "token", "unauthorized"]
        .iter()
        .any(|word| lower.contains(*word))
    {
        return "save your API key above or run `blackthorn login`.".into();
    }
    let mut hint = redact_diagnostic_text(text);
    truncate_hint(&mut hint);
    hint
}

fn drain_stderr(mut pipe: ChildStderr, tail: Arc<Mutex<String>>) {
    let mut bytes = [0; STDERR_LIMIT];
    let mut used = 0;
    while used < bytes.len() {
        match pipe.read(&mut bytes[used..]) {
            Ok(0) => return,
            Ok(n) => used += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
        let hint = stderr_hint(String::from_utf8_lossy(&bytes[..used]).trim());
        *tail.lock().unwrap_or_else(|e| e.into_inner()) = hint;
    }
    // Keep draining even after the diagnostic buffer fills so the child cannot stall.
    let _ = io::copy(&mut pipe, &mut io::sink());
}

fn spawn_bridge(
    cli_path: &str,
    port: u16,
    api_key: Option<WalletSigningKey>,
) -> Result<ManagedChild, BlackthornError> {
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
    let child = spawned.map_err(|e| {
        BlackthornError::IoError(format!("Could not start the Blackthorn bridge: {e}"))
    })?;
    let job = ProcessJobObject::attach_pid(child.id()).ok();
    let mut process = ManagedChild {
        child,
        job,
        port,
        stderr_tail: Arc::default(),
    };
    let tail = Arc::clone(&process.stderr_tail);
    if let Some(pipe) = process.child.stderr.take()
        && let Err(e) = thread::Builder::new()
            .name("blackthorn-stderr".into())
            .spawn(move || drain_stderr(pipe, tail))
    {
        process.terminate();
        return Err(BlackthornError::IoError(format!(
            "Could not read Blackthorn diagnostics: {e}"
        )));
    }
    Ok(process)
}

fn probe_runtime() -> Result<Handle, BlackthornError> {
    if let Ok(handle) = Handle::try_current() {
        return Ok(handle);
    }
    static RT: OnceLock<io::Result<Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
    })
    .as_ref()
    .map(|rt| rt.handle().clone())
    .map_err(|e| BlackthornError::IoError(format!("Could not start Blackthorn checks: {e}")))
}

async fn wait_for_bridge(
    port: u16,
    generation: u64,
    check_allowed: &impl Fn() -> Result<(), BlackthornError>,
) -> Result<BlackthornBridgeProbe, BlackthornError> {
    let poll = async {
        loop {
            time::sleep(POLL_INTERVAL).await;
            let probe = probe_blackthorn_bridge(SecurityProfile::PrivateCloud, false, port).await?;
            if probe.reachable {
                return Ok(probe);
            }
        }
    };
    // Keep checking for cancellation and early exit even during a slow HTTP response.
    let mut ticks = time::interval_at(time::Instant::now() + POLL_INTERVAL, POLL_INTERVAL);
    let ready = time::timeout(START_TIMEOUT, poll);
    tokio::pin!(ready);
    loop {
        tokio::select! {
            biased;
            _ = ticks.tick() => {
                check_allowed()?;
                current(generation)?.require_child()?;
            }
            result = &mut ready => {
                if let Ok(probe) = result {
                    return probe;
                }
                let mut message = "Blackthorn bridge did not respond within 10 seconds.".to_string();
                if let Some(hint) = current(generation)?.managed.as_ref().and_then(ManagedChild::hint) {
                    message.push(' ');
                    message.push_str(&hint);
                }
                return Err(BlackthornError::NetworkError(message));
            }
        }
    }
}

/// Call from a blocking thread, including a Tokio `spawn_blocking` worker.
pub fn start_managed_blackthorn_bridge<F>(
    data_dir: &Path,
    port: u16,
    api_key: Option<WalletSigningKey>,
    check_allowed: F,
) -> Result<BlackthornBridgeStatus, BlackthornError>
where
    F: Fn() -> Result<(), BlackthornError>,
{
    let (mut generation, existing_port) = {
        let mut inner = bridge();
        inner.reap_if_exited();
        (inner.op_gen, inner.managed.as_ref().map(|p| p.port))
    };
    let mut starting = false;
    let result = (|| {
        check_allowed()?;
        validate_blackthorn_port(port)?;
        let handle = probe_runtime()?;
        let mut probe = handle.block_on(probe_blackthorn_bridge(
            SecurityProfile::PrivateCloud,
            false,
            port,
        ))?;
        check_allowed()?;
        if probe.reachable {
            // A port override may select an external bridge while we own a different port.
            if existing_port.is_some_and(|p| p != port) {
                generation = stop_current(Some(generation), None)?;
            }
        } else {
            current(generation)?.record(data_dir, port, false, Vec::new());
            let cli = detect_blackthorn_cli_in(Some(data_dir));
            check_allowed()?;
            let Some(path) = cli.path.filter(|_| cli.installed) else {
                return Err(BlackthornError::InvalidConfig(
                    "Install the Blackthorn CLI first (or run `blackthorn serve` inside WSL2 on Windows).".into(),
                ));
            };
            generation = stop_current(Some(generation), None)?;
            starting = true;
            check_allowed()?;
            drop(current(generation)?);
            let process = spawn_bridge(&path, port, api_key)?;
            let allowed = check_allowed().is_ok();
            {
                let mut inner = bridge();
                if inner.op_gen != generation || !allowed {
                    drop(inner);
                    process.terminate();
                    return Err(cancelled());
                }
                inner.external = None;
                inner.managed = Some(process);
            }
            probe = handle.block_on(wait_for_bridge(port, generation, &check_allowed))?;
        }

        // A reused managed process can exit between the probe and publication, too.
        let require_child = starting || existing_port == Some(port);
        check_allowed()?;
        drop(current(generation)?);
        mutate_blackthorn_state(data_dir, |state| {
            // Recheck after acquiring the disk lock, without holding the process lock over I/O.
            let mut inner = current(generation)?;
            if require_child {
                inner.require_child()?;
            }
            drop(inner);
            state.last_bridge_models.clone_from(&probe.models);
            state.last_bridge_checked_at = Some(probe.checked_at);
            Ok(())
        })?;
        check_allowed()?;
        let mut inner = current(generation)?;
        if require_child {
            inner.require_child()?;
        }
        inner.record(data_dir, port, true, probe.models);
        Ok(inner.status(data_dir, port))
    })();
    if let Err(error) = &result {
        let mut hint = redact_diagnostic_text(&error.to_string());
        truncate_hint(&mut hint);
        if starting {
            stop_current(Some(generation), Some(hint))?;
        } else {
            current(generation)?.last_error = Some(hint);
        }
    }
    result
}
