use std::ffi::{OsStr, OsString};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cloak_core::control::Reason;
use cloak_core::{
    GpuBackend, ProcessJobObject, command_line, configure_child_death_signal, default_cpu_backend,
    detect_gpu_backend,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const DEFAULT_LLAMA_STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Error)]
pub enum LlamaRuntimeError {
    #[error("{}", Reason::PartMissing)]
    BinaryNotFound,
    #[error("This model's file is missing. Download the model again.")]
    MissingWeights(PathBuf),
    #[error("This model's vision file is missing. Download the model again.")]
    MissingMmproj(PathBuf),
    #[error("Cloak couldn't start the model. Try again.")]
    PortAllocation(String),
    #[error("Cloak couldn't start the model. Try again.")]
    SpawnFailed(String),
    #[error("The model stopped while loading. This PC may be short of memory. Try a smaller model.")]
    ExitedEarly(String),
    #[error("Model startup was stopped.")]
    Cancelled,
    #[error("The model took too long to load. Try again, or pick a smaller model.")]
    HealthTimeout(u64),
}

/// Locates the `llama-server` the installer carries, or one on this PC's path.
pub fn locate_llama_server() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CLOAK_LLAMA_SERVER_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &["llama-server.exe"]
    } else {
        &["llama-server", "cloak-rewriter-llama"]
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for name in names {
            #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
            let mut candidates = vec![
                parent.join("llama-runtime").join(name),
                parent.join(name),
                parent.join("binaries").join(name),
            ];
            #[cfg(target_os = "linux")]
            {
                candidates.push(parent.join("../lib/Regents Cloak/llama-runtime").join(name));
                candidates.push(parent.join("../lib/Regents Cloak").join(name));
                candidates.push(parent.join("../lib/regents-cloak/llama-runtime").join(name));
                candidates.push(parent.join("../lib/regents-cloak").join(name));
            }
            for candidate in candidates {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        for name in names {
            for standard in [
                PathBuf::from("/usr/lib/Regents Cloak/llama-runtime").join(name),
                PathBuf::from("/usr/lib/Regents Cloak").join(name),
                PathBuf::from("/usr/lib/regents-cloak/llama-runtime").join(name),
                PathBuf::from("/usr/lib/regents-cloak").join(name),
            ] {
                if standard.is_file() {
                    return Some(standard);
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
    /// Unused this long, llama-server lets the model go from memory and loads it again for the
    /// next request (`--sleep-idle-seconds`); `None` keeps it loaded.
    pub sleep_idle: Option<Duration>,
    /// A LoRA adapter loaded over the model (`--lora`), such as the Unfiltered one.
    pub lora_path: Option<PathBuf>,
    /// A pinned chat template in place of the one in the model's file.
    pub chat_template: Option<ChatTemplate>,
    /// Optional KV-cache quantization format (`q8_0` default, halving KV VRAM/RAM with
    /// negligible perplexity loss when FlashAttention is enabled).
    pub kv_cache_type: Option<String>,
    /// Enable FlashAttention (`--flash-attn on`) so quantized KV cache stays fast and compact.
    pub flash_attn: bool,
    /// Single concurrent decode slot (`--parallel 1`) prevents llama-server from multiplying KV memory.
    pub parallel_slots: u32,
}

/// A model's pinned chat template file and its frozen settings, as the Mac's worker loads them
/// (`Engine.init`, `llama-worker/Sources/LlamaEngine/Engine.swift`).
#[derive(Debug, Clone)]
pub struct ChatTemplate {
    pub file: PathBuf,
    /// The settings as one JSON object, such as `{"enable_thinking":false}`.
    pub kwargs: String,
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
            ctx_size: 4_096,
            n_gpu_layers: None,
            startup_timeout: DEFAULT_LLAMA_STARTUP_TIMEOUT,
            binary_override: None,
            sleep_idle: Some(Duration::from_secs(120)),
            lora_path: None,
            chat_template: None,
            kv_cache_type: Some("q8_0".to_string()),
            flash_attn: true,
            parallel_slots: 1,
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
        "--alias".to_string(),
        cfg.model_name.clone(),
        "--ctx-size".to_string(),
        cfg.ctx_size.max(512).to_string(),
    ];
    if let Some(mmproj) = &cfg.mmproj_path {
        args.push("--mmproj".to_string());
        args.push(mmproj.to_string_lossy().into_owned());
    }
    if let Some(lora) = &cfg.lora_path {
        args.push("--lora".to_string());
        args.push(lora.to_string_lossy().into_owned());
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
    args.push("--parallel".to_string());
    args.push(cfg.parallel_slots.max(1).to_string());
    if cfg.flash_attn {
        args.push("--flash-attn".to_string());
        args.push("on".to_string());
    }
    if let Some(kv) = &cfg.kv_cache_type {
        args.push("--cache-type-k".to_string());
        args.push(kv.clone());
        args.push("--cache-type-v".to_string());
        args.push(kv.clone());
    }
    if let Some(idle) = cfg.sleep_idle {
        args.push("--sleep-idle-seconds".to_string());
        args.push(idle.as_secs().max(1).to_string());
    }
    if let Some(template) = &cfg.chat_template {
        // The reply is read as it came, with no thinking split out of it.
        args.extend([
            "--jinja".to_string(),
            "--chat-template-file".to_string(),
            template.file.to_string_lossy().into_owned(),
            "--chat-template-kwargs".to_string(),
            template.kwargs.clone(),
            "--reasoning-format".to_string(),
            "none".to_string(),
        ]);
    }
    args
}

/// Resolves the packaged Vulkan ggml plugin shared library path inside a bundled `llama-runtime` directory.
pub fn bundled_vulkan_plugin_path(bundle_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    let name = "ggml-vulkan.dll";
    #[cfg(target_os = "macos")]
    let name = "libggml-vulkan.dylib";
    #[cfg(all(unix, not(target_os = "macos")))]
    let name = "libggml-vulkan.so";

    bundle_dir.join("vulkan").join(name)
}

/// Composes a clean `LD_LIBRARY_PATH` prepending `binary`'s parent directory (and optional
/// Vulkan plugin parent directory) ahead of any existing entries so bundled `libllama.so` /
/// `libggml*.so` resolve cleanly across `.deb`, `.rpm`, and `AppImage` mount points.
pub fn build_linux_ld_library_path(
    binary: &Path,
    vulkan_plugin: Option<&Path>,
    existing: Option<&OsStr>,
) -> Option<OsString> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = binary.parent().filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(parent.to_path_buf());
    }
    if let Some(plugin_dir) = vulkan_plugin
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        && !dirs.iter().any(|d| d == plugin_dir)
    {
        dirs.push(plugin_dir.to_path_buf());
    }
    if let Some(prev) = existing {
        for entry in std::env::split_paths(prev) {
            if !entry.as_os_str().is_empty() && !dirs.iter().any(|d| d == &entry) {
                dirs.push(entry);
            }
        }
    }
    if dirs.is_empty() {
        return None;
    }
    std::env::join_paths(dirs).ok()
}

fn engine_command(binary: &Path, vulkan_plugin: Option<&Path>) -> Command {
    let mut cmd = Command::new(binary);
    if let Some(parent) = binary.parent().filter(|p| !p.as_os_str().is_empty()) {
        cmd.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    #[cfg(target_os = "linux")]
    {
        let existing = std::env::var_os("LD_LIBRARY_PATH");
        if let Some(ld_path) =
            build_linux_ld_library_path(binary, vulkan_plugin, existing.as_deref())
        {
            cmd.env("LD_LIBRARY_PATH", ld_path);
        }
    }
    configure_child_death_signal(&mut cmd);
    cmd.env_remove("GGML_BACKEND_PATH");
    if let Some(plugin) = vulkan_plugin {
        cmd.env("GGML_BACKEND_PATH", plugin);
    }
    cmd.stdin(Stdio::null());
    cmd
}

/// Resolves packaged GPU ggml backends inside a bundled `llama-runtime` directory, in
/// preference order: CUDA -> ROCm/HIP -> isolated Vulkan.
///
/// The second tuple element is `Some(plugin_path)` only when the backend plugin is isolated
/// into a subdirectory (such as `vulkan/libggml-vulkan.so`) and requires `GGML_BACKEND_PATH`;
/// CUDA/ROCm libraries placed beside `llama-server` are auto-loaded via `LD_LIBRARY_PATH`.
pub fn bundled_gpu_candidates(bundle_dir: &Path) -> Vec<(GpuBackend, Option<PathBuf>)> {
    let mut candidates = Vec::new();
    let has_any = |names: &[&str]| names.iter().any(|n| bundle_dir.join(n).is_file());

    #[cfg(windows)]
    let (cuda_names, rocm_names): (&[&str], &[&str]) = (&["ggml-cuda.dll"], &["ggml-hip.dll"]);
    #[cfg(not(windows))]
    let (cuda_names, rocm_names): (&[&str], &[&str]) = (
        &["libggml-cuda.so", "libggml-cuda.so.0"],
        &["libggml-hip.so", "libggml-hip.so.0"],
    );

    if has_any(cuda_names) {
        candidates.push((GpuBackend::Cuda, None));
    }
    if has_any(rocm_names) {
        candidates.push((GpuBackend::Rocm, None));
    }
    let vulkan_plugin = bundled_vulkan_plugin_path(bundle_dir);
    if vulkan_plugin.is_file() {
        candidates.push((GpuBackend::Vulkan, Some(vulkan_plugin)));
    }
    candidates
}

/// Parses `llama-server --list-devices` output and returns the first real hardware device
/// matching `backend`, excluding software Vulkan rasterizers so CPU handles those PCs.
pub fn parse_listed_device(stdout: &str, backend: GpuBackend) -> Option<String> {
    const SOFTWARE: [&str; 5] = [
        "llvmpipe",
        "lavapipe",
        "swiftshader",
        "basic render",
        "software rasterizer",
    ];
    let prefixes: &[&str] = match backend {
        GpuBackend::Cuda => &["CUDA"],
        GpuBackend::Rocm => &["ROCm", "HIP"],
        GpuBackend::Vulkan => &["Vulkan"],
        _ => return None,
    };
    stdout.lines().find_map(|line| {
        let (name, description) = line.trim().split_once(':')?;
        let index = prefixes.iter().find_map(|prefix| name.strip_prefix(prefix))?;
        let is_software = backend == GpuBackend::Vulkan
            && SOFTWARE
                .iter()
                .any(|s| description.to_ascii_lowercase().contains(s));
        (!index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) && !is_software)
            .then(|| name.to_owned())
    })
}

/// Only select a device actually enumerated by the packaged GPU backend.
/// Exclude software Vulkan implementations so the optimized CPU backend handles those PCs.
async fn probe_bundled_device(
    binary: &Path,
    backend: GpuBackend,
    plugin: Option<&Path>,
) -> Option<String> {
    if let Some(path) = plugin
        && !path.is_file()
    {
        return None;
    }
    let mut probe = tokio::process::Command::from(engine_command(binary, plugin));
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        probe.arg("--list-devices").kill_on_drop(true).output(),
    )
    .await
    .ok()?
    .ok()?;
    if !result.status.success() {
        return None;
    }
    parse_listed_device(&String::from_utf8_lossy(&result.stdout), backend)
}

struct ActiveLlamaInner {
    generation: u64,
    ready: bool,
    child: Option<Child>,
    #[allow(dead_code)]
    job: Option<ProcessJobObject>,
    model_id: Option<String>,
    model_name: Option<String>,
    base_url: Option<String>,
    has_vision_mmproj: bool,
    binary_path: Option<PathBuf>,
    gpu_backend: GpuBackend,
    /// The program and arguments of the last start, kept after the server stops.
    command: Option<Vec<String>>,
}

impl ActiveLlamaInner {
    fn clear(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.ready = false;
        self.job = None;
        self.model_id = None;
        self.model_name = None;
        self.base_url = None;
        self.has_vision_mmproj = false;
    }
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
                generation: 0,
                ready: false,
                child: None,
                job: None,
                model_id: None,
                model_name: None,
                base_url: None,
                has_vision_mmproj: false,
                binary_path: locate_llama_server(),
                gpu_backend: default_cpu_backend(),
                command: None,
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

        let generation = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.generation = state.generation.wrapping_add(1);
            state.clear();
            state.generation
        };
        let bundle = binary.parent().filter(|p| p.ends_with("llama-runtime"));
        if let Some(dir) = bundle {
            for (backend, plugin) in bundled_gpu_candidates(dir) {
                if let Some(device) =
                    probe_bundled_device(&binary, backend, plugin.as_deref()).await
                {
                    match self
                        .launch(
                            &cfg,
                            &binary,
                            generation,
                            backend,
                            Some(&device),
                            plugin.as_deref(),
                        )
                        .await
                    {
                        Ok(status) => return Ok(status),
                        Err(LlamaRuntimeError::Cancelled) => {
                            return Err(LlamaRuntimeError::Cancelled);
                        }
                        Err(_) => {} // A driver can enumerate but fail to load this model. Try next backend / CPU.
                    }
                }
            }
            self.launch(
                &cfg,
                &binary,
                generation,
                default_cpu_backend(),
                Some("none"),
                None,
            )
            .await
        } else {
            self.launch(&cfg, &binary, generation, detect_gpu_backend(), None, None)
                .await
        }
    }

    async fn launch(
        &self,
        cfg: &ManagedLlamaConfig,
        binary: &Path,
        generation: u64,
        backend: GpuBackend,
        device: Option<&str>,
        plugin: Option<&Path>,
    ) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        let port = allocate_loopback_port()?;
        let base_url = format!("http://127.0.0.1:{port}");
        let health_url = format!("{base_url}/health");
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if state.generation != generation {
                return Err(LlamaRuntimeError::Cancelled);
            }
            let mut cmd = engine_command(binary, plugin);
            cmd.args(build_llama_server_args(cfg, port, backend));
            if let Some(device) = device {
                cmd.args([
                    "--device",
                    device,
                    "--offline",
                    "--no-webui",
                    "--parallel",
                    "1",
                ]);
                if !backend.is_gpu_accelerated() {
                    cmd.args(["--n-gpu-layers", "0"]);
                }
            }
            let child = cmd
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
            state.command = Some(command_line(&cmd));
            state.job = ProcessJobObject::attach_pid(child.id()).ok();
            state.child = Some(child);
            state.model_id = Some(cfg.model_id.clone());
            state.model_name = Some(cfg.model_name.clone());
            state.base_url = Some(base_url);
            state.has_vision_mmproj = cfg.mmproj_path.is_some();
            state.binary_path = Some(binary.to_path_buf());
            state.gpu_backend = backend;
        }
        let deadline = Instant::now() + cfg.startup_timeout;
        loop {
            let healthy = client
                .get(&health_url)
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());
            {
                let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if state.generation != generation {
                    return Err(LlamaRuntimeError::Cancelled);
                }
                if let Some(child) = state.child.as_mut() {
                    if let Ok(Some(exit)) = child.try_wait() {
                        state.clear();
                        return Err(LlamaRuntimeError::ExitedEarly(exit.to_string()));
                    }
                } else {
                    return Err(LlamaRuntimeError::ExitedEarly("process stopped".to_owned()));
                }
                if healthy {
                    state.ready = true;
                    return Ok(state.status());
                }
                if Instant::now() >= deadline {
                    state.clear();
                    return Err(LlamaRuntimeError::HealthTimeout(
                        cfg.startup_timeout.as_secs(),
                    ));
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    pub fn stop(&self) -> ManagedLlamaStatus {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.generation = state.generation.wrapping_add(1);
        state.clear();
        state.status()
    }

    /// The program and arguments the server was last started with, if it was started since Cloak opened.
    pub fn command(&self) -> Option<Vec<String>> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .command
            .clone()
    }

    /// The process id of the server Cloak started, while it has one.
    pub fn pid(&self) -> Option<u32> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .child
            .as_ref()
            .map(Child::id)
    }

    /// Returns the active loopback `http://127.0.0.1:<port>` base URL when running.
    pub fn base_url(&self) -> Option<String> {
        let st = self.status();
        if st.running { st.base_url } else { None }
    }

    /// Returns current process health and metadata snapshot.
    pub fn status(&self) -> ManagedLlamaStatus {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
        {
            guard.clear();
        }
        guard.status()
    }
}

impl ActiveLlamaInner {
    fn status(&self) -> ManagedLlamaStatus {
        let running = self.ready;
        let summary = if running {
            format!(
                "Running {} on {} ({}{})",
                self.model_name.as_deref().unwrap_or("local model"),
                self.base_url.as_deref().unwrap_or("127.0.0.1"),
                self.gpu_backend.label(),
                if self.has_vision_mmproj {
                    " + Vision"
                } else {
                    ""
                }
            )
        } else if self.binary_path.is_some() {
            "Local engine ready. Start a downloaded model to chat offline.".to_owned()
        } else {
            "The local engine is missing. Reinstall Cloak, or connect a local server.".to_string()
        };

        ManagedLlamaStatus {
            running,
            model_id: self.model_id.clone(),
            model_name: self.model_name.clone(),
            base_url: self.base_url.clone(),
            gpu_backend: self.gpu_backend,
            has_vision_mmproj: self.has_vision_mmproj,
            binary_path: self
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
        let mut cfg =
            ManagedLlamaConfig::new("inkling-2-mini-2.6", "Inkling 2 Mini", "/tmp/weights.gguf");
        cfg.mmproj_path = Some(PathBuf::from("/tmp/mmproj.gguf"));
        cfg.ctx_size = 19_456;

        let args = build_llama_server_args(&cfg, 18081, GpuBackend::Cuda);
        assert_eq!(args[0], "--host");
        assert_eq!(args[1], "127.0.0.1");
        assert!(args.contains(&"--mmproj".to_string()));
        assert!(args.contains(&"--n-gpu-layers".to_string()));
        assert!(args.contains(&"99".to_string()));
        assert!(args.contains(&"--parallel".to_string()));
        assert!(args.contains(&"--flash-attn".to_string()));
        assert!(args.contains(&"--cache-type-k".to_string()));
        assert!(args.contains(&"q8_0".to_string()));
        assert!(args.contains(&"--sleep-idle-seconds".to_string()));

        let cpu_args = build_llama_server_args(&cfg, 18081, GpuBackend::CpuAvx2);
        assert!(!cpu_args.contains(&"--n-gpu-layers".to_string()));
        assert!(!cpu_args.contains(&"--jinja".to_string()));

        let arm_args = build_llama_server_args(&cfg, 18081, GpuBackend::CpuArm64);
        assert!(!arm_args.contains(&"--n-gpu-layers".to_string()));
    }

    #[test]
    fn a_pinned_chat_template_replaces_the_models_own() {
        let mut cfg = ManagedLlamaConfig::new("rewords", "Rewords", "/tmp/weights.gguf");
        cfg.chat_template = Some(ChatTemplate {
            file: PathBuf::from("/tmp/chat_template.jinja"),
            kwargs: r#"{"enable_thinking":false}"#.to_string(),
        });

        let args = build_llama_server_args(&cfg, 18081, GpuBackend::CpuAvx2);
        let tail = &args[args.len() - 7..];
        assert_eq!(
            tail,
            [
                "--jinja",
                "--chat-template-file",
                "/tmp/chat_template.jinja",
                "--chat-template-kwargs",
                r#"{"enable_thinking":false}"#,
                "--reasoning-format",
                "none",
            ]
        );
    }

    #[test]
    fn composes_linux_ld_library_path_without_duplicates() {
        let bin = Path::new("/opt/regents-cloak/llama-runtime/llama-server");
        let plugin = Path::new("/opt/regents-cloak/llama-runtime/vulkan/libggml-vulkan.so");
        let existing = std::env::join_paths([
            Path::new("/usr/local/lib"),
            Path::new("/opt/regents-cloak/llama-runtime"),
        ])
        .unwrap();
        let combined = build_linux_ld_library_path(bin, Some(plugin), Some(&existing)).unwrap();
        let parts: Vec<PathBuf> = std::env::split_paths(&combined).collect();
        assert_eq!(
            parts,
            vec![
                PathBuf::from("/opt/regents-cloak/llama-runtime"),
                PathBuf::from("/opt/regents-cloak/llama-runtime/vulkan"),
                PathBuf::from("/usr/local/lib"),
            ]
        );
    }

    #[test]
    fn parses_cuda_rocm_and_hardware_vulkan_devices_and_skips_software_vulkan() {
        let cuda_out = "Available devices:\n  CUDA0: NVIDIA GeForce RTX 4090 (24564 MiB)\n";
        assert_eq!(
            parse_listed_device(cuda_out, GpuBackend::Cuda).as_deref(),
            Some("CUDA0")
        );
        let rocm_out = "Available devices:\n  ROCm0: AMD Radeon RX 7900 XTX (24576 MiB)\n";
        assert_eq!(
            parse_listed_device(rocm_out, GpuBackend::Rocm).as_deref(),
            Some("ROCm0")
        );
        let hip_out = "Available devices:\n  HIP0: AMD Instinct MI300X\n";
        assert_eq!(
            parse_listed_device(hip_out, GpuBackend::Rocm).as_deref(),
            Some("HIP0")
        );
        let sw_vk = "Available devices:\n  Vulkan0: llvmpipe (LLVM 18.1.3, 256 bits)\n  Vulkan1: lavapipe\n";
        assert_eq!(parse_listed_device(sw_vk, GpuBackend::Vulkan), None);
        let hw_vk = "Available devices:\n  Vulkan0: llvmpipe\n  Vulkan1: AMD Radeon RX 7800 XT (RADV NAVI32)\n";
        assert_eq!(
            parse_listed_device(hw_vk, GpuBackend::Vulkan).as_deref(),
            Some("Vulkan1")
        );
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
