use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cloak_core::{GpuBackend, ProcessJobObject, detect_gpu_backend};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const DEFAULT_LLAMA_STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Error)]
pub enum LlamaRuntimeError {
    #[error("llama-server binary was not found. Bundle llama-server / cloak-rewriter-llama or set CLOAK_LLAMA_SERVER_BIN.")]
    BinaryNotFound,
    #[error("model weights file does not exist: {0}")]
    MissingWeights(PathBuf),
    #[error("vision mmproj file does not exist: {0}")]
    MissingMmproj(PathBuf),
    #[error("failed to allocate loopback port for llama-server: {0}")]
    PortAllocation(String),
    #[error("failed to spawn llama-server: {0}")]
    SpawnFailed(String),
    #[error("llama-server exited before becoming healthy ({0})")]
    ExitedEarly(String),
    #[error("llama-server did not answer /health within {0}s")]
    HealthTimeout(u64),
}

/// Locates a bundled or system `llama-server` / `cloak-rewriter-llama` binary.
pub fn locate_llama_server() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CLOAK_LLAMA_SERVER_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &["llama-server.exe", "cloak-rewriter-llama.exe"]
    } else {
        &["llama-server", "cloak-rewriter-llama"]
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for name in names {
            for candidate in [parent.join(name), parent.join("binaries").join(name)] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedLlamaStatus {
    pub running: bool,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub base_url: Option<String>,
    pub gpu_backend: GpuBackend,
    pub has_vision_mmproj: bool,
    pub binary_path: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct ManagedLlamaConfig {
    pub model_id: String,
    pub model_name: String,
    pub weights_path: PathBuf,
    pub mmproj_path: Option<PathBuf>,
    pub ctx_size: u32,
    pub n_gpu_layers: Option<i32>,
    pub startup_timeout: Duration,
    pub binary_override: Option<PathBuf>,
}

impl ManagedLlamaConfig {
    pub fn new(
        model_id: impl Into<String>,
        model_name: impl Into<String>,
        weights_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            model_id: model_id.into(),
            model_name: model_name.into(),
            weights_path: weights_path.into(),
            mmproj_path: None,
            ctx_size: 19_456,
            n_gpu_layers: None,
            startup_timeout: DEFAULT_LLAMA_STARTUP_TIMEOUT,
            binary_override: None,
        }
    }
}

/// Builds loopback-only `llama-server` CLI arguments (`--host 127.0.0.1`).
pub fn build_llama_server_args(
    cfg: &ManagedLlamaConfig,
    port: u16,
    gpu_backend: GpuBackend,
) -> Vec<String> {
    let mut args = vec![
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--model".to_string(),
        cfg.weights_path.to_string_lossy().into_owned(),
        "--ctx-size".to_string(),
        cfg.ctx_size.max(512).to_string(),
    ];
    if let Some(mmproj) = &cfg.mmproj_path {
        args.push("--mmproj".to_string());
        args.push(mmproj.to_string_lossy().into_owned());
    }
    let ngl = cfg
        .n_gpu_layers
        .unwrap_or(if gpu_backend.is_gpu_accelerated() {
            99
        } else {
            0
        });
    if ngl > 0 {
        args.push("--n-gpu-layers".to_string());
        args.push(ngl.to_string());
    }
    args
}

struct ActiveLlamaInner {
    child: Option<Child>,
    #[allow(dead_code)]
    job: Option<ProcessJobObject>,
    model_id: Option<String>,
    model_name: Option<String>,
    base_url: Option<String>,
    has_vision_mmproj: bool,
    binary_path: Option<PathBuf>,
    gpu_backend: GpuBackend,
}

/// Supervised loopback-only (`127.0.0.1`) `llama-server` runtime manager.
///
/// Attaches a Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) to the spawned
/// process so model weights are never left orphaned in VRAM/RAM if Cloak exits unexpectedly.
pub struct ManagedLlamaRuntime {
    inner: Mutex<ActiveLlamaInner>,
}

impl Default for ManagedLlamaRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl ManagedLlamaRuntime {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ActiveLlamaInner {
                child: None,
                job: None,
                model_id: None,
                model_name: None,
                base_url: None,
                has_vision_mmproj: false,
                binary_path: locate_llama_server(),
                gpu_backend: detect_gpu_backend(),
            }),
        }
    }

    /// Starts `llama-server` on an ephemeral `127.0.0.1` port and polls `/health` until ready.
    pub async fn start(
        &self,
        cfg: ManagedLlamaConfig,
    ) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        if !cfg.weights_path.is_file() {
            return Err(LlamaRuntimeError::MissingWeights(cfg.weights_path));
        }
        if let Some(mmproj) = &cfg.mmproj_path
            && !mmproj.is_file()
        {
            return Err(LlamaRuntimeError::MissingMmproj(mmproj.clone()));
        }

        let binary = cfg
            .binary_override
            .clone()
            .filter(|p| p.is_file())
            .or_else(locate_llama_server)
            .ok_or(LlamaRuntimeError::BinaryNotFound)?;

        // Stop any existing model process cleanly so two models never contend for VRAM.
        let _ = self.stop();

        let port = allocate_loopback_port()?;
        let gpu_backend = detect_gpu_backend();
        let args = build_llama_server_args(&cfg, port, gpu_backend);

        let mut cmd = Command::new(&binary);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
        let job = ProcessJobObject::attach_pid(child.id()).ok();

        let base_url = format!("http://127.0.0.1:{port}");
        let health_url = format!("{base_url}/health");

        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.child = Some(child);
            guard.job = job;
            guard.model_id = Some(cfg.model_id.clone());
            guard.model_name = Some(cfg.model_name.clone());
            guard.base_url = Some(base_url.clone());
            guard.has_vision_mmproj = cfg.mmproj_path.is_some();
            guard.binary_path = Some(binary);
            guard.gpu_backend = gpu_backend;
        }

        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;

        let deadline = Instant::now() + cfg.startup_timeout;
        loop {
            // Check whether child crashed before polling HTTP.
            if let Some(exit_desc) = self.check_exited() {
                let _ = self.stop();
                return Err(LlamaRuntimeError::ExitedEarly(exit_desc));
            }
            if let Ok(resp) = client.get(&health_url).send().await
                && resp.status().is_success()
            {
                return Ok(self.status());
            }
            if Instant::now() >= deadline {
                let _ = self.stop();
                return Err(LlamaRuntimeError::HealthTimeout(
                    cfg.startup_timeout.as_secs(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    fn check_exited(&self) -> Option<String> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(child) = guard.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            return Some(status.to_string());
        }
        None
    }

    /// Stops any active managed `llama-server` process cleanly.
    pub fn stop(&self) -> ManagedLlamaStatus {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.job = None;
            guard.model_id = None;
            guard.model_name = None;
            guard.base_url = None;
            guard.has_vision_mmproj = false;
            guard.binary_path = locate_llama_server();
        }
        self.status()
    }

    /// Returns the active loopback `http://127.0.0.1:<port>` base URL when running.
    pub fn base_url(&self) -> Option<String> {
        let st = self.status();
        if st.running { st.base_url } else { None }
    }

    /// Returns current process health and metadata snapshot.
    pub fn status(&self) -> ManagedLlamaStatus {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(child) = guard.child.as_mut()
            && let Ok(Some(_)) = child.try_wait()
        {
            guard.child = None;
            guard.job = None;
            guard.model_id = None;
            guard.model_name = None;
            guard.base_url = None;
            guard.has_vision_mmproj = false;
        }

        let running = guard.child.is_some();
        let summary = if running {
            format!(
                "Running {} on {} ({}{})",
                guard.model_name.as_deref().unwrap_or("local model"),
                guard.base_url.as_deref().unwrap_or("127.0.0.1"),
                guard.gpu_backend.label(),
                if guard.has_vision_mmproj {
                    " + Vision"
                } else {
                    ""
                }
            )
        } else if guard.binary_path.is_some() {
            format!(
                "Managed llama-server stopped ({} ready)",
                guard.gpu_backend.label()
            )
        } else {
            "llama-server binary not found (install llama.cpp or connect an external local server)"
                .to_string()
        };

        ManagedLlamaStatus {
            running,
            model_id: guard.model_id.clone(),
            model_name: guard.model_name.clone(),
            base_url: guard.base_url.clone(),
            gpu_backend: guard.gpu_backend,
            has_vision_mmproj: guard.has_vision_mmproj,
            binary_path: guard
                .binary_path
                .as_ref()
                .map(|p| Path::new(p).to_string_lossy().into_owned()),
            summary,
        }
    }
}

impl Drop for ManagedLlamaRuntime {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn allocate_loopback_port() -> Result<u16, LlamaRuntimeError> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .map_err(|e| LlamaRuntimeError::PortAllocation(e.to_string()))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| LlamaRuntimeError::PortAllocation(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_strict_loopback_llama_server_args_with_mmproj() {
        let mut cfg = ManagedLlamaConfig::new(
            "inkling-2-mini-2.6",
            "Inkling 2 Mini",
            "/tmp/weights.gguf",
        );
        cfg.mmproj_path = Some(PathBuf::from("/tmp/mmproj.gguf"));
        cfg.ctx_size = 19_456;

        let args = build_llama_server_args(&cfg, 18081, GpuBackend::Cuda);
        assert_eq!(args[0], "--host");
        assert_eq!(args[1], "127.0.0.1");
        assert!(args.contains(&"--mmproj".to_string()));
        assert!(args.contains(&"--n-gpu-layers".to_string()));
        assert!(args.contains(&"99".to_string()));

        let cpu_args = build_llama_server_args(&cfg, 18081, GpuBackend::CpuAvx2);
        assert!(!cpu_args.contains(&"--n-gpu-layers".to_string()));
    }

    #[tokio::test]
    async fn fails_closed_when_weights_missing() {
        let rt = ManagedLlamaRuntime::new();
        let cfg = ManagedLlamaConfig::new("missing", "Missing", "/nonexistent/weights.gguf");
        let err = rt.start(cfg).await.unwrap_err();
        assert!(matches!(err, LlamaRuntimeError::MissingWeights(_)));
        assert!(!rt.status().running);
        assert!(rt.base_url().is_none());
    }
}
