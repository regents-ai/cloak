//! UI-agnostic local runtime backend for Regents Cloak Desktop.
//!
//! Centralizes loopback HTTP probing, managed child-process lifecycles (MLX, Muse, LoRA),
//! curated SHA-256 model downloads, local server discovery/persistence, and offline website
//! capture/indexing so GPUI spheres stay pure UI state + rendering.

pub mod engines;
pub mod mlx;
pub mod model_download;
pub mod websites;

pub const MANAGED_TENSORFOLD_KIND: &str = "TensorFold (managed)";

use cloak_core::darkbloom_mcp::{
    LoopbackHttpLimits, LoopbackHttpResponse, loopback_http_request_raw,
};
use cloak_core::local_models_studio::is_strict_loopback_endpoint;
use cloak_core::storage::{ProcessJobObject, reject_symlink_path};
use cloak_door::local_server::{HealthProbeInfo, classify_server_tag};
use serde_json::Value;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
pub(crate) const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
pub(crate) const MAX_META_BODY_BYTES: usize = 512 * 1024;
pub(crate) const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_millis(180);
pub(crate) const PROBE_IO_TIMEOUT: Duration = Duration::from_millis(900);
pub(crate) const PROBE_READ_SLICE: Duration = Duration::from_millis(120);

/// Parses plain HTTP loopback (`127.0.0.1`, `localhost`, `[::1]`) with explicit port and zero
/// userinfo/query/fragment/subpath into `(SocketAddr, canonical_numeric_url)` without DNS.
pub fn parse_numeric_loopback(raw_url: &str) -> Option<(SocketAddr, String)> {
    let t = raw_url.trim();
    if t.is_empty()
        || t.bytes()
            .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'@' | b'?' | b'#' | b'\\'))
    {
        return None;
    }
    let (scheme, rest) = t.split_at_checked(7)?;
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let auth = match rest.split_once('/') {
        Some((a, "")) => a,
        Some(_) => return None,
        None => rest,
    };
    let (ip, port_s) = if let Some(v6) = auth.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        let ip: Ipv6Addr = h.parse().ok()?;
        (ip == Ipv6Addr::LOCALHOST).then_some((IpAddr::V6(ip), after.strip_prefix(':')?))?
    } else {
        let (h, p) = auth.split_once(':')?;
        if h.eq_ignore_ascii_case("localhost") {
            (IpAddr::V4(Ipv4Addr::LOCALHOST), p)
        } else {
            let ip: Ipv4Addr = h.parse().ok()?;
            (ip == Ipv4Addr::LOCALHOST).then_some((IpAddr::V4(ip), p))?
        }
    };
    if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let addr = SocketAddr::new(ip, port_s.parse::<u16>().ok().filter(|&p| p > 0)?);
    let canonical = format!("http://{addr}");
    is_strict_loopback_endpoint(&canonical).then_some((addr, canonical))
}

pub fn canonicalize_loopback_to_numeric(raw_url: &str) -> Option<String> {
    parse_numeric_loopback(raw_url).map(|(_, canon)| canon)
}

pub fn server_base(url: &str) -> &str {
    let t = url.trim_end_matches('/');
    t.strip_suffix("/v1").unwrap_or(t)
}

pub(crate) fn model_id(item: &Value) -> Option<&str> {
    item.get("id")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn response_json(resp: &LoopbackHttpResponse) -> Option<Value> {
    (200..300)
        .contains(&resp.status)
        .then(|| serde_json::from_slice(&resp.body).ok())
        .flatten()
}

/// Bounded, cancellable, zero-redirect loopback HTTP/1.1 probe shared across engine discovery
/// and managed MLX / Muse health polling.
pub(crate) struct LoopbackProbe<'a> {
    pub addr: SocketAddr,
    pub cancel: &'a AtomicBool,
    pub deadline: Instant,
}

impl LoopbackProbe<'_> {
    pub(crate) fn managed(addr: SocketAddr, cancel: &AtomicBool) -> LoopbackProbe<'_> {
        LoopbackProbe {
            addr,
            cancel,
            deadline: Instant::now() + PROBE_IO_TIMEOUT,
        }
    }

    pub(crate) fn request(
        &self,
        path: &str,
        body: Option<&[u8]>,
        max_body: usize,
    ) -> Option<LoopbackHttpResponse> {
        let limits = LoopbackHttpLimits {
            max_header_bytes: MAX_HTTP_HEADER_BYTES,
            max_body_bytes: max_body,
            connect_timeout: PROBE_CONNECT_TIMEOUT,
            read_slice: PROBE_READ_SLICE,
            reject_redirects: true,
            deadline: self.deadline.min(Instant::now() + PROBE_IO_TIMEOUT),
        };
        let method = if body.is_some() { "POST" } else { "GET" };
        loopback_http_request_raw(
            self.addr,
            method,
            path,
            &[("Accept", "application/json")],
            body.unwrap_or(&[]),
            limits,
            Some(self.cancel),
        )
        .ok()
    }

    pub(crate) fn json(&self, path: &str, max_bytes: usize) -> Option<Value> {
        response_json(&self.request(path, None, max_bytes)?)
    }

    pub(crate) fn health(&self) -> HealthProbeInfo {
        let Some(resp) = self.request("/health", None, MAX_HEALTH_BODY_BYTES) else {
            return HealthProbeInfo::default();
        };
        let hdr_ver = resp.mlx_version_header.or(resp.server_header);
        let body_json = serde_json::from_slice::<Value>(&resp.body).ok();
        let low = String::from_utf8_lossy(&resp.body).to_ascii_lowercase();
        let status = match resp.status {
            200 => Some("ready"),
            503 if low.contains("loading") => Some("loading"),
            503 if low.contains("warming") => Some("warming"),
            503 => Some("unavailable"),
            _ => None,
        }
        .map(str::to_owned);
        let version = body_json
            .as_ref()
            .and_then(|v| v.get("version").or_else(|| v.get("server_version")))
            .and_then(Value::as_str)
            .or_else(|| hdr_ver.as_deref()?.split('/').nth(1))
            .map(str::to_owned);
        HealthProbeInfo {
            status,
            version,
            body_json,
        }
    }

    pub(crate) fn identify(
        &self,
        hint: &'static str,
        models: &Value,
    ) -> (&'static str, Option<Value>) {
        let Some(rows) = models["data"].as_array().filter(|r| !r.is_empty()) else {
            return (hint, None);
        };
        let mut owners = rows
            .iter()
            .map(|r| r["owned_by"].as_str().unwrap_or_default());
        let owner = owners.next().unwrap_or_default().to_ascii_lowercase();
        if owners.any(|other| !other.eq_ignore_ascii_case(&owner)) {
            return (hint, None);
        }
        match owner.as_str() {
            "basalt" => {
                let props = self.json("/props", MAX_META_BODY_BYTES);
                if props.as_ref().is_some_and(|p| {
                    p["basalt"]["capabilities"].is_array()
                        && p["model_alias"].is_string()
                        && p["is_sleeping"].is_boolean()
                }) {
                    return ("Basalt CUDA", props);
                }
                if let Some(r) = self.json("/health/ready", MAX_HEALTH_BODY_BYTES)
                    && r["status"] == "ready"
                    && r["waiting"].is_array()
                {
                    return ("Basalt Mac", None);
                }
                ("Basalt", None)
            }
            "llamacpp" | "llama.cpp" | "llama-server" => {
                ("llama-server", self.json("/props", MAX_META_BODY_BYTES))
            }
            other => (classify_server_tag(other).unwrap_or(hint), None),
        }
    }
}

/// Probes `/health` on `127.0.0.1:<port>` with cancellation and bounded response limits.
pub fn probe_loopback_health(port: u16, cancel: &AtomicBool) -> HealthProbeInfo {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    LoopbackProbe::managed(addr, cancel).health()
}

/// Queries `/v1/models` (and optionally `/api/status` for oMLX version) on `127.0.0.1:<port>`.
pub fn discover_loopback_model_id(
    port: u16,
    fallback: &str,
    probe_omlx_version: bool,
    cancel: &AtomicBool,
) -> (String, Option<String>) {
    let probe = LoopbackProbe::managed(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), cancel);
    let served = probe
        .json("/v1/models", MAX_HEALTH_BODY_BYTES)
        .and_then(|r| {
            r["data"]
                .as_array()?
                .iter()
                .find_map(model_id)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| fallback.to_owned());
    let ver = probe_omlx_version
        .then(|| {
            probe
                .json("/api/status", MAX_HEALTH_BODY_BYTES)
                .and_then(|st| st["version"].as_str().map(str::to_owned))
        })
        .flatten();
    (served, ver)
}

pub(crate) fn terminate_child_async(
    child_slot: &Arc<Mutex<Option<Child>>>,
    cleanup_dir: Option<PathBuf>,
) {
    let mut child = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(c) = child.as_mut() {
        let _ = c.kill();
    }
    if child.is_some() || cleanup_dir.is_some() {
        let _ = std::thread::Builder::new()
            .name("cloak-child-reap".into())
            .spawn(move || {
                if let Some(mut c) = child {
                    let _ = c.wait();
                }
                if let Some(dir) = cleanup_dir
                    && reject_symlink_path(&dir).is_ok()
                {
                    let _ = fs::remove_dir_all(&dir);
                }
            });
    }
}

/// Only the owning process handle keeps this connection alive. Task snapshots do not prolong it.
#[derive(Clone, Debug)]
pub struct ManagedEngineClient(pub(crate) std::sync::Weak<cloak_door::LocalLoopbackClient>);

impl PartialEq for ManagedEngineClient {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}
impl Eq for ManagedEngineClient {}

impl ManagedEngineClient {
    pub async fn served_model(&self) -> Result<String, String> {
        let client = self.0.upgrade().ok_or("The local engine stopped.")?;
        let bytes = tokio::time::timeout(Duration::from_secs(5), client.fetch_models())
            .await
            .map_err(|_| "TensorFold took too long to return its models.")?
            .map_err(|_| "Could not confirm access to this TensorFold session.")?;
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| {
                v["data"]
                    .as_array()?
                    .iter()
                    .filter(|m| m["owned_by"] == "tensorfold")
                    .find_map(model_id)
                    .map(str::to_owned)
            })
            .ok_or_else(|| "TensorFold did not report a loaded model.".into())
    }
}

/// Newly spawned local runtime process not yet attached to a `ManagedLocalProcessHandle`.
/// Dropping without attaching automatically kills the child and cleans its isolated temp dir.
pub struct SpawnedLocalProcess {
    pid: u32,
    child: Option<Child>,
    job: Option<ProcessJobObject>,
    tmp_dir: Option<PathBuf>,
    client: Option<Arc<cloak_door::LocalLoopbackClient>>,
}

impl SpawnedLocalProcess {
    pub(crate) fn new(child: Child, tmp_dir: Option<PathBuf>) -> Self {
        let pid = child.id();
        let job = ProcessJobObject::attach_pid(pid).ok();
        Self {
            pid,
            child: Some(child),
            job,
            tmp_dir,
            client: None,
        }
    }

    pub fn managed_client(&self) -> Option<ManagedEngineClient> {
        self.client
            .as_ref()
            .map(|c| ManagedEngineClient(Arc::downgrade(c)))
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for SpawnedLocalProcess {
    fn drop(&mut self) {
        let slot = Arc::new(Mutex::new(self.child.take()));
        terminate_child_async(&slot, self.tmp_dir.take());
    }
}

/// Lightweight cloneable handle for off-UI polling of a managed process + loopback `/health`.
#[derive(Clone)]
pub struct ManagedProcessPollRef {
    cancel: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl ManagedProcessPollRef {
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn poll_child_and_health(
        &self,
        port: u16,
        check_health: bool,
    ) -> (Option<String>, Option<HealthProbeInfo>) {
        let mut g = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ex) = g.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
            *g = None;
            return (Some(ex.to_string()), None);
        }
        drop(g);
        let health = check_health.then(|| probe_loopback_health(port, &self.cancel));
        (None, health)
    }
}

/// Opaque owning handle for managed local runtime processes (MLX, Muse).
/// Dropping cancels health probes, kills the child process, and removes its temp dir.
pub struct ManagedLocalProcessHandle {
    cancel: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    _job: Option<ProcessJobObject>,
    tmp_dir: Option<PathBuf>,
    client: Option<Arc<cloak_door::LocalLoopbackClient>>,
}

impl ManagedLocalProcessHandle {
    pub fn pending() -> (Self, ManagedProcessPollRef) {
        let cancel = Arc::new(AtomicBool::new(false));
        let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let poll = ManagedProcessPollRef {
            cancel: Arc::clone(&cancel),
            child: Arc::clone(&child),
        };
        let handle = Self {
            cancel,
            child,
            _job: None,
            tmp_dir: None,
            client: None,
        };
        (handle, poll)
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    /// Transfers ownership of `spawned` into this handle so Drop will reap it on stop/lock.
    pub fn attach(&mut self, mut spawned: SpawnedLocalProcess) {
        *self.child.lock().unwrap_or_else(|e| e.into_inner()) = spawned.child.take();
        self._job = spawned.job.take();
        self.tmp_dir = spawned.tmp_dir.take();
        self.client = spawned.client.take();
    }
}

impl Drop for ManagedLocalProcessHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.client = None;
        terminate_child_async(&self.child, self.tmp_dir.take());
    }
}
