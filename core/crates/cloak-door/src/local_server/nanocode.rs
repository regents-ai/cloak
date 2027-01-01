//! Join the server supervised by `nanocode --model offline`. Nanocode owns the
//! process, weights and idle policy. Discovery never starts it or creates files.
use super::probe::{LoopbackProbe, MAX_HEALTH_BODY_BYTES, MAX_MODELS_BODY_BYTES};
use crate::{LocalLoopbackClient, LocalServerError, LoopbackUpstreamAdapter};
use cloak_core::app_platform::read_bounded_json;
use cloak_core::local_models_studio::is_apple_silicon_host;
use cloak_core::storage::{open_regular_file_no_follow, reject_symlink_path, user_home_dir};
use serde_json::{Value, json};
use std::fs::{File, TryLockError};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use tempfile::{NamedTempFile, TempPath};

pub const KIND: &str = "Nanocode Offline";
pub const MODEL: &str = "offline";
/// Persist the explicit choice separately from any other server's default model.
pub const PICKER_ID: &str = "nanocode:offline";

fn run_dir() -> Option<PathBuf> {
    if !is_apple_silicon_host() {
        return None;
    }
    let root = match std::env::var("NANOCODE_OFFLINE_DIR") {
        Ok(path) if !path.trim().is_empty() => PathBuf::from(path.trim()),
        _ => user_home_dir()?.join(".cache/nanocode/offline"),
    };
    root.is_absolute().then(|| root.join("run"))
}

fn lock_file(run: &Path, name: &str) -> Option<File> {
    let path = run.join(name);
    reject_symlink_path(&path).ok()?;
    Some(open_regular_file_no_follow(&path, name).ok()??.0)
}

fn running_server(run: &Path) -> Option<(SocketAddr, String)> {
    let path = run.join("server.json");
    reject_symlink_path(&path).ok()?;
    let record: Value = read_bounded_json(&path, 16 * 1024).ok()??;
    let port = u16::try_from(record["port"].as_u64()?).ok()?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let base = format!("http://{addr}");
    if port == 0 || !record["engine"].is_object() || record["base_url"] != format!("{base}/v1") {
        return None;
    }
    // A crash can leave server.json behind, and a different service can reuse the port.
    for name in ["engine.lock", "supervisor.lock"] {
        if !matches!(
            lock_file(run, name)?.try_lock_shared(),
            Err(TryLockError::WouldBlock)
        ) {
            return None;
        }
    }
    Some((addr, base))
}

pub fn discover() -> Option<(SocketAddr, String)> {
    running_server(&run_dir()?)
}

/// Read exactly the model exposed by Nanocode, including its reported context limit.
pub fn ready_model(probe: &LoopbackProbe<'_>) -> Option<Value> {
    if probe.json("/ready", MAX_HEALTH_BODY_BYTES)?["ready"] != true {
        return None;
    }
    let models = probe.json("/v1/models", MAX_MODELS_BODY_BYTES)?;
    let mut entry = models["data"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == MODEL)?
        .clone();
    if entry["context_window"].is_u64() {
        entry["context_length"] = entry["context_window"].take();
    }
    Some(json!({"data": [entry]}))
}

pub fn join(approved: &str, cancel: &AtomicBool) -> Result<LoopbackUpstreamAdapter, &'static str> {
    let stopped =
        "Start `nanocode --model offline`, then refresh servers in Local → Models → Engines.";
    let run = run_dir().ok_or(stopped)?;
    let (lease, addr, base) = {
        // Match upstream's server.lock protocol. Publish only locked leases.
        // Release the startup lock before any network I/O or inference.
        let lock = lock_file(&run, "server.lock").ok_or(stopped)?;
        lock.try_lock_shared()
            .map_err(|_| "Nanocode is starting. Try again shortly.")?;
        let (addr, base) = running_server(&run).ok_or(stopped)?;
        if approved != base {
            return Err(
                "Nanocode changed ports. In Local → Models → Engines, refresh and approve its new address.",
            );
        }
        let dir = run.join("leases");
        let lease_error = "Couldn’t join the shared Nanocode server. Check its run folder.";
        reject_symlink_path(&dir).map_err(|_| lease_error)?;
        let temp = NamedTempFile::new_in(dir).map_err(|_| lease_error)?;
        temp.as_file().try_lock().map_err(|_| lease_error)?;
        let path = temp.path().with_extension("lease");
        let file = temp.persist_noclobber(&path).map_err(|_| lease_error)?;
        let lease = NamedTempFile::from_parts(
            file,
            TempPath::try_from_path(path).map_err(|_| lease_error)?,
        );
        (lease, addr, base)
    };
    let probe = LoopbackProbe::discovery(addr, cancel);
    ready_model(&probe)
        .ok_or("Nanocode Offline isn’t ready. Wait for it to load, then try again.")?;
    let mut client = LocalLoopbackClient::new(&base).map_err(|_| stopped)?;
    client.chat_format = super::ChatFormat::Nanocode;
    Ok(LoopbackUpstreamAdapter::from_resolver(move || {
        // Hold one lease across every tool round, including pauses between requests.
        let _keep_alive = &lease;
        if running_server(&run).is_none_or(|(current, _)| current != addr) {
            return Err(LocalServerError::NotConnected);
        }
        Ok(client.clone())
    }))
}
