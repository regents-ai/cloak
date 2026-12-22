use std::ffi::{OsStr, OsString};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use cloak_core::control::Reason;
use cloak_core::models::{
    MISTRAL_5_NEMOCHONK_MXFP4, MISTRAL_5_NEMOCHONK_UD_Q4, MUSE_GLIMMER_15, MUSE_GLIMMER_15_COMPACT,
    MUSE_GLIMMER_15_Q4_XL, MUSE_GLIMMER_15_UNCENSORED_IQ4_XS, MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
};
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

/// Locates the `llama-server` the installer carries (and in debug builds, dev overrides or PATH).
pub fn locate_llama_server() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["llama-server.exe"]
    } else {
        &["llama-server", "cloak-rewriter-llama"]
    };
    #[cfg(target_os = "macos")]
    let install_dirs: &[&str] = &[
        "../Helpers",
        "../Helpers/llama-runtime",
        "llama-runtime",
        "",
        "binaries",
    ];
    #[cfg(not(target_os = "macos"))]
    let install_dirs: &[&str] = &["llama-runtime", "", "binaries"];
    cloak_core::sidecar_integrity::locate_installed_sidecar(
        "CLOAK_LLAMA_SERVER_BIN",
        names,
        install_dirs,
        &["llama-runtime", ""],
        &[],
        true,
    )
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
    #[serde(default)]
    pub active_spec_type: Option<String>,
    #[serde(default)]
    pub spec_fallback_triggered: bool,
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
    pub sleep_idle: Option<Duration>,
    pub lora_path: Option<PathBuf>,
    pub lora_scale: Option<f32>,
    pub chat_template: Option<ChatTemplate>,
    pub kv_cache_type: Option<String>,
    pub flash_attn: bool,
    pub parallel_slots: u32,
    pub kv_unified: bool,
    pub fit_target_mib: Option<u32>,
    pub router_mode_memory_margin_mib: Option<u32>,
    pub draft_model_path: Option<PathBuf>,
    pub draft_max: Option<u32>,
    pub spec_type: Option<String>,
    pub ngram_simple_size_n: Option<u32>,
    pub ngram_simple_size_m: Option<u32>,
    pub slot_save_path: Option<PathBuf>,
    pub native_speculation_active: bool,
    pub vocab_fingerprint: Option<u64>,
    pub tensor_override: Option<String>,
    pub reasoning_effort: Option<String>,
    pub engram_ssd_streaming: bool,
}

#[derive(Debug, Clone)]
pub struct ChatTemplate { pub file: PathBuf, pub kwargs: String }

impl ManagedLlamaConfig {
    pub fn new(model_id: impl Into<String>, model_name: impl Into<String>, weights_path: impl Into<PathBuf>) -> Self {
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
            lora_scale: None,
            chat_template: None,
            kv_cache_type: Some("q8_0".to_string()),
            flash_attn: true,
            parallel_slots: 4,
            kv_unified: true,
            fit_target_mib: None,
            router_mode_memory_margin_mib: None,
            draft_model_path: None,
            draft_max: None,
            spec_type: None,
            ngram_simple_size_n: None,
            ngram_simple_size_m: None,
            slot_save_path: None,
            native_speculation_active: false,
            vocab_fingerprint: None,
            tensor_override: None,
            reasoning_effort: None,
            engram_ssd_streaming: false,
        }
    }
}

/// Builds loopback-only `llama-server` CLI arguments (`--host 127.0.0.1`).
pub fn build_llama_server_args(cfg: &ManagedLlamaConfig, port: u16, gpu_backend: GpuBackend) -> Vec<String> {
    let mut args = vec![
        "--host".into(), "127.0.0.1".into(),
        "--port".into(), port.to_string(),
        "--model".into(), cfg.weights_path.to_string_lossy().into_owned(),
        "--alias".into(), cfg.model_name.clone(),
        "--ctx-size".into(), cfg.ctx_size.max(512).to_string(),
    ];
    if let Some(p) = &cfg.mmproj_path {
        args.extend(["--mmproj".into(), p.to_string_lossy().into_owned()]);
    }
    if let Some(p) = &cfg.lora_path {
        let path_str = p.to_string_lossy().into_owned();
        if let Some(scale) = cfg.lora_scale.filter(|s| s.is_finite() && *s > 0.0) {
            args.extend(["--lora-scaled".into(), path_str, format!("{scale:.2}")]);
        } else {
            args.extend(["--lora".into(), path_str]);
        }
    }
    let is_glimmer = matches!(
        cfg.model_id.as_str(),
        MUSE_GLIMMER_15
            | MUSE_GLIMMER_15_COMPACT
            | MUSE_GLIMMER_15_Q4_XL
            | MUSE_GLIMMER_15_UNCENSORED_IQ4_XS
            | MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2
    );
    let is_nemochonk = matches!(
        cfg.model_id.as_str(),
        MISTRAL_5_NEMOCHONK_MXFP4 | MISTRAL_5_NEMOCHONK_UD_Q4
    );
    let full_offload = gpu_backend.is_gpu_accelerated()
        && (!(is_glimmer || is_nemochonk) || gpu_backend == GpuBackend::Metal);
    let ngl = cfg.n_gpu_layers.unwrap_or(if full_offload { 99 } else { 0 });
    if ngl > 0 {
        args.extend(["--n-gpu-layers".into(), ngl.to_string()]);
    }
    args.extend(["--parallel".into(), cfg.parallel_slots.max(1).to_string()]);
    if cfg.kv_unified {
        args.push("--kv-unified".into());
    }
    if cfg.flash_attn {
        args.extend(["--flash-attn".into(), "on".into()]);
    }
    if let Some(kv) = &cfg.kv_cache_type {
        args.extend([
            "--cache-type-k".into(),
            kv.clone(),
            "--cache-type-v".into(),
            kv.clone(),
        ]);
    }
    if let Some(fit_mib) = cfg.fit_target_mib {
        args.extend(["--fit-target".into(), fit_mib.to_string()]);
    }
    if let Some(margin_mib) = cfg.router_mode_memory_margin_mib {
        args.extend([
            "--models-max".into(),
            "0".into(),
            "--models-memory-margin".into(),
            margin_mib.to_string(),
        ]);
    }
    let spec_disabled = cfg.native_speculation_active
        || cfg.draft_max == Some(0)
        || cfg
            .spec_type
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("none"));
    if !spec_disabled {
        if let Some(draft) = &cfg.draft_model_path {
            args.extend(["--model-draft".into(), draft.to_string_lossy().into_owned()]);
        }
        if let Some(dmax) = cfg.draft_max {
            args.extend(["--spec-draft-n-max".into(), dmax.max(1).to_string()]);
        }
        if let Some(spec) = &cfg.spec_type {
            args.extend(["--spec-type".into(), spec.clone()]);
            if spec == "ngram-simple" {
                if let Some(n) = cfg.ngram_simple_size_n {
                    args.extend(["--spec-ngram-simple-size-n".into(), n.max(1).to_string()]);
                }
                if let Some(m) = cfg.ngram_simple_size_m {
                    args.extend(["--spec-ngram-simple-size-m".into(), m.max(1).to_string()]);
                }
                args.extend(["--spec-ngram-simple-min-hits".into(), "1".into()]);
            }
        }
    }
    if let Some(slot_dir) = &cfg.slot_save_path {
        args.extend(["--slot-save-path".into(), slot_dir.to_string_lossy().into_owned()]);
    }
    if let Some(ot) = &cfg.tensor_override {
        args.extend(["-ot".into(), ot.clone()]);
    }
    if let Some(effort) = cfg
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.extend(["--reasoning-effort".into(), effort.to_owned()]);
    } else if is_glimmer && cfg.chat_template.is_none() {
        args.extend([
            "--chat-template-kwargs".into(),
            r#"{"reasoning_effort":"low"}"#.into(),
        ]);
    }
    if cfg.engram_ssd_streaming {
        args.extend([
            "--load-mode".into(), "mmap".into(),
            "--lazy-mode".into(), "on".into(),
            "--override-tensor".into(), "per_layer_token_embd.weight=CPU".into(),
            "--temp".into(), "1.0".into(), "--top-p".into(), "1.0".into(), "--top-k".into(), "0".into(), "--min-p".into(), "0.0".into(),
        ]);
        if cfg.chat_template.is_none() { args.extend(["--chat-template-kwargs".into(), r#"{"reasoning_effort":75}"#.into()]); }
        if !gpu_backend.is_gpu_accelerated() { args.push("--no-repack".into()); }
    }
    if let Some(idle) = cfg.sleep_idle { args.extend(["--sleep-idle-seconds".into(), idle.as_secs().max(1).to_string()]); }
    if let Some(t) = &cfg.chat_template {
        args.extend([
            "--jinja".into(),
            "--chat-template-file".into(), t.file.to_string_lossy().into_owned(),
            "--chat-template-kwargs".into(), t.kwargs.clone(),
            "--reasoning-format".into(), "none".into(),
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

/// Composes a clean `LD_LIBRARY_PATH` prepending `binary`'s parent and optional Vulkan plugin dir.
pub fn build_linux_ld_library_path(binary: &Path, vulkan_plugin: Option<&Path>, existing: Option<&OsStr>) -> Option<OsString> {
    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !dirs.iter().any(|d| d == &p) { dirs.push(p); }
    };
    if let Some(p) = binary.parent() { push_unique(p.to_path_buf()); }
    if let Some(p) = vulkan_plugin.and_then(Path::parent) { push_unique(p.to_path_buf()); }
    if let Some(prev) = existing {
        for entry in std::env::split_paths(prev) { push_unique(entry); }
    }
    (!dirs.is_empty()).then(|| std::env::join_paths(dirs).ok()).flatten()
}

fn engine_command(binary: &Path, vulkan_plugin: Option<&Path>, arm_death_signal: bool) -> Command {
    let mut cmd = Command::new(binary);
    if let Some(parent) = binary.parent().filter(|p| !p.as_os_str().is_empty()) { cmd.current_dir(parent); }
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }
    #[cfg(target_os = "linux")]
    if let Some(ld) = build_linux_ld_library_path(binary, vulkan_plugin, std::env::var_os("LD_LIBRARY_PATH").as_deref()) {
        cmd.env("LD_LIBRARY_PATH", ld);
    }
    if arm_death_signal { configure_child_death_signal(&mut cmd); }
    cmd.env_remove("GGML_BACKEND_PATH");
    if let Some(plugin) = vulkan_plugin { cmd.env("GGML_BACKEND_PATH", plugin); }
    cmd.stdin(Stdio::null());
    cmd
}

/// Resolves packaged GPU ggml backends inside a bundled `llama-runtime` directory: CUDA -> ROCm -> Vulkan.
pub fn bundled_gpu_candidates(bundle_dir: &Path) -> Vec<(GpuBackend, Option<PathBuf>)> {
    let has = |names: &[&str]| names.iter().any(|n| bundle_dir.join(n).is_file());
    #[cfg(windows)]
    let (cuda, rocm): (&[&str], &[&str]) = (&["ggml-cuda.dll"], &["ggml-hip.dll"]);
    #[cfg(not(windows))]
    let (cuda, rocm): (&[&str], &[&str]) = (&["libggml-cuda.so", "libggml-cuda.so.0"], &["libggml-hip.so", "libggml-hip.so.0"]);
    let mut out = Vec::new();
    if has(cuda) { out.push((GpuBackend::Cuda, None)); }
    if has(rocm) { out.push((GpuBackend::Rocm, None)); }
    let vk = bundled_vulkan_plugin_path(bundle_dir);
    if vk.is_file() { out.push((GpuBackend::Vulkan, Some(vk))); }
    out
}

/// Parses `llama-server --list-devices` output and returns the first real hardware device matching `backend`.
pub fn parse_listed_device(stdout: &str, backend: GpuBackend) -> Option<String> {
    const SOFTWARE: [&str; 5] = ["llvmpipe", "lavapipe", "swiftshader", "basic render", "software rasterizer"];
    let prefixes: &[&str] = match backend {
        GpuBackend::Cuda => &["CUDA"],
        GpuBackend::Rocm => &["ROCm", "HIP"],
        GpuBackend::Vulkan => &["Vulkan"],
        _ => return None,
    };
    stdout.lines().find_map(|line| {
        let (name, desc) = line.trim().split_once(':')?;
        let idx = prefixes.iter().find_map(|p| name.strip_prefix(p))?;
        let sw = backend == GpuBackend::Vulkan && SOFTWARE.iter().any(|s| desc.to_ascii_lowercase().contains(s));
        (!idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit()) && !sw).then(|| name.to_owned())
    })
}

async fn probe_bundled_device(binary: &Path, backend: GpuBackend, plugin: Option<&Path>) -> Option<String> {
    if cloak_core::verify_sidecar_before_spawn(binary).is_err() { return None; }
    if plugin.is_some_and(|p| !p.is_file()) { return None; }
    let mut probe = tokio::process::Command::from(engine_command(binary, plugin, true));
    let res = tokio::time::timeout(Duration::from_secs(8), probe.arg("--list-devices").kill_on_drop(true).output()).await.ok()?.ok()?;
    res.status.success().then(|| parse_listed_device(&String::from_utf8_lossy(&res.stdout), backend)).flatten()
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
    active_spec_type: Option<String>,
    spec_fallback_triggered: bool,
    slot_save_dir: Option<PathBuf>,
    command: Option<Vec<String>>,
}

impl ActiveLlamaInner {
    fn clear(&mut self) {
        self.job = None;
        if let Some(mut child) = self.child.take() { let _ = child.kill(); let _ = child.wait(); }
        self.ready = false;
        self.model_id = None;
        self.model_name = None;
        self.base_url = None;
        self.has_vision_mmproj = false;
        self.active_spec_type = None;
        self.spec_fallback_triggered = false;
        self.slot_save_dir = None;
    }
    fn status(&self) -> ManagedLlamaStatus {
        let summary = if self.ready {
            format!(
                "Running {} on {} ({}{})",
                self.model_name.as_deref().unwrap_or("local model"),
                self.base_url.as_deref().unwrap_or("127.0.0.1"),
                self.gpu_backend.label(),
                if self.has_vision_mmproj { " + Vision" } else { "" }
            )
        } else if self.child.is_some() {
            format!(
                "Starting {} ({})...",
                self.model_name.as_deref().unwrap_or("local model"),
                self.gpu_backend.label()
            )
        } else if self.binary_path.is_some() {
            "Local engine ready. Start a downloaded model to chat offline.".to_owned()
        } else { "The local engine is missing. Reinstall Cloak, or connect a local server.".to_owned() };
        ManagedLlamaStatus {
            running: self.ready,
            model_id: self.model_id.clone(),
            model_name: self.model_name.clone(),
            base_url: self.base_url.clone(),
            gpu_backend: self.gpu_backend,
            has_vision_mmproj: self.has_vision_mmproj,
            binary_path: self.binary_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            active_spec_type: self.active_spec_type.clone(),
            spec_fallback_triggered: self.spec_fallback_triggered,
            summary,
        }
    }
}

/// Supervised loopback-only (`127.0.0.1`) `llama-server` runtime manager.
pub struct ManagedLlamaRuntime { inner: Mutex<ActiveLlamaInner> }

impl Default for ManagedLlamaRuntime {
    fn default() -> Self { Self::new() }
}

impl ManagedLlamaRuntime {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ActiveLlamaInner {
                generation: 0, ready: false, child: None, job: None,
                model_id: None, model_name: None, base_url: None, has_vision_mmproj: false,
                binary_path: locate_llama_server(), gpu_backend: default_cpu_backend(),
                active_spec_type: None, spec_fallback_triggered: false, slot_save_dir: None,
                command: None,
            }),
        }
    }
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, ActiveLlamaInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub async fn start(&self, cfg: ManagedLlamaConfig) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        if !cfg.weights_path.is_file() { return Err(LlamaRuntimeError::MissingWeights(cfg.weights_path)); }
        if let Some(m) = &cfg.mmproj_path && !m.is_file() { return Err(LlamaRuntimeError::MissingMmproj(m.clone())); }
        let binary = cfg.binary_override.clone().filter(|p| p.is_file())
            .or_else(locate_llama_server).ok_or(LlamaRuntimeError::BinaryNotFound)?;
        let generation = {
            let mut s = self.lock_inner();
            s.generation = s.generation.wrapping_add(1);
            s.clear();
            s.generation
        };
        let res = self.start_with_backends(&cfg, &binary, generation).await;
        match res {
            Ok(st) => Ok(st),
            Err(LlamaRuntimeError::Cancelled) => Err(LlamaRuntimeError::Cancelled),
            Err(err) if cfg.spec_type.as_deref() == Some("ngram-simple") => {
                // Automatic safe fallback if a local llama-server binary does not support
                // `--spec-type ngram-simple`; retries once cleanly without speculation.
                let mut fallback_cfg = cfg.clone();
                fallback_cfg.spec_type = None;
                fallback_cfg.ngram_simple_size_n = None;
                fallback_cfg.ngram_simple_size_m = None;
                match self.start_with_backends(&fallback_cfg, &binary, generation).await {
                    Ok(mut st) => {
                        self.lock_inner().spec_fallback_triggered = true;
                        st.spec_fallback_triggered = true;
                        Ok(st)
                    }
                    Err(_) => Err(err),
                }
            }
            Err(err) => Err(err),
        }
    }
    async fn start_with_backends(
        &self, cfg: &ManagedLlamaConfig, binary: &Path, generation: u64,
    ) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        // LNX-10: When `binary` is a sandbox wrapper script outside `llama-runtime/`, fall back to bundled `llama-runtime/` for GPU backend discovery.
        let bundle_dir = binary.parent().filter(|p| p.ends_with("llama-runtime")).map(Path::to_path_buf)
            .or_else(|| locate_llama_server().and_then(|p| p.parent().filter(|d| d.ends_with("llama-runtime")).map(Path::to_path_buf)));
        if let Some(dir) = bundle_dir {
            for (backend, plugin) in bundled_gpu_candidates(&dir) {
                if let Some(dev) = probe_bundled_device(binary, backend, plugin.as_deref()).await {
                    match self.launch(cfg, binary, generation, backend, Some(&dev), plugin.as_deref()).await {
                        Ok(st) => return Ok(st),
                        Err(LlamaRuntimeError::Cancelled) => return Err(LlamaRuntimeError::Cancelled),
                        Err(_) => {}
                    }
                }
            }
            self.launch(cfg, binary, generation, default_cpu_backend(), Some("none"), None).await
        } else { self.launch(cfg, binary, generation, detect_gpu_backend(), None, None).await }
    }
    async fn launch(
        &self, cfg: &ManagedLlamaConfig, binary: &Path, generation: u64,
        backend: GpuBackend, device: Option<&str>, plugin: Option<&Path>,
    ) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        cloak_core::verify_sidecar_before_spawn(binary)
            .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
        let port = allocate_loopback_port()?;
        let base_url = format!("http://127.0.0.1:{port}");
        let health_url = format!("{base_url}/health");
        let client = cloak_core::build_strict_loopback_client(
            Some(Duration::from_millis(500)),
            Duration::from_secs(2),
        ).map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
        {
            let mut s = self.lock_inner();
            if s.generation != generation { return Err(LlamaRuntimeError::Cancelled); }
            let mut cmd = engine_command(binary, plugin, false);
            cmd.args(build_llama_server_args(cfg, port, backend));
            cmd.args(["--offline", "--no-webui"]);
            if let Some(dev) = device {
                cmd.args(["--device", dev]);
                if !backend.is_gpu_accelerated() {
                    cmd.args(["--n-gpu-layers", "0"]);
                }
            }
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
            let cmd_line = command_line(&cmd);
            let child = cloak_core::spawn_managed_child(cmd)
                .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
            s.command = Some(cmd_line);
            s.job = ProcessJobObject::attach_pid(child.id()).ok();
            s.child = Some(child);
            s.model_id = Some(cfg.model_id.clone());
            s.model_name = Some(cfg.model_name.clone());
            s.base_url = Some(base_url);
            s.has_vision_mmproj = cfg.mmproj_path.is_some();
            s.binary_path = Some(binary.to_path_buf());
            s.gpu_backend = backend;
            s.active_spec_type = cfg.spec_type.clone();
            s.spec_fallback_triggered = false;
            s.slot_save_dir = cfg.slot_save_path.clone();
        }
        struct LaunchGuard<'a> {
            inner: &'a Mutex<ActiveLlamaInner>,
            generation: u64,
            armed: bool,
        }
        impl Drop for LaunchGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if s.generation == self.generation && !s.ready {
                        s.clear();
                    }
                }
            }
        }
        let mut launch_guard = LaunchGuard { inner: &self.inner, generation, armed: true };
        let deadline = Instant::now() + cfg.startup_timeout;
        loop {
            let healthy = client.get(&health_url).send().await.is_ok_and(|r| r.status().is_success());
            let outcome = {
                let mut s = self.lock_inner();
                if s.generation != generation {
                    Some(Err(LlamaRuntimeError::Cancelled))
                } else if let Some(c) = s.child.as_mut() {
                    if let Ok(Some(exit)) = c.try_wait() {
                        s.clear();
                        Some(Err(LlamaRuntimeError::ExitedEarly(exit.to_string())))
                    } else if healthy {
                        s.ready = true;
                        Some(Ok(s.status()))
                    } else if Instant::now() >= deadline {
                        s.clear();
                        Some(Err(LlamaRuntimeError::HealthTimeout(cfg.startup_timeout.as_secs())))
                    } else {
                        None
                    }
                } else {
                    Some(Err(LlamaRuntimeError::ExitedEarly("process stopped".into())))
                }
            };
            if let Some(res) = outcome {
                launch_guard.armed = false;
                return res;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    pub fn stop(&self) -> ManagedLlamaStatus {
        let mut s = self.lock_inner();
        s.generation = s.generation.wrapping_add(1);
        s.clear();
        s.status()
    }
    pub fn command(&self) -> Option<Vec<String>> { self.lock_inner().command.clone() }
    pub fn pid(&self) -> Option<u32> { self.lock_inner().child.as_ref().map(Child::id) }
    pub fn active_spec_type(&self) -> Option<String> {
        let g = self.lock_inner();
        g.ready.then(|| g.active_spec_type.clone()).flatten()
    }
    pub fn slot_save_dir(&self) -> Option<PathBuf> {
        let g = self.lock_inner();
        g.ready.then(|| g.slot_save_dir.clone()).flatten()
    }
    pub fn base_url(&self) -> Option<String> { let st = self.status(); st.running.then_some(st.base_url).flatten() }
    pub fn status(&self) -> ManagedLlamaStatus {
        let mut g = self.lock_inner();
        if g.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(Some(_)))) { g.clear(); }
        g.status()
    }
}

impl Drop for ManagedLlamaRuntime {
    fn drop(&mut self) { let _ = self.stop(); }
}

fn allocate_loopback_port() -> Result<u16, LlamaRuntimeError> {
    TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .and_then(|l| l.local_addr().map(|a| a.port())).map_err(|e| LlamaRuntimeError::PortAllocation(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds_strict_loopback_llama_server_args_with_mmproj() {
        let mut cfg = ManagedLlamaConfig::new("inkling-2-mini-2.6", "Inkling 2 Mini", "/tmp/weights.gguf");
        cfg.mmproj_path = Some(PathBuf::from("/tmp/mmproj.gguf"));
        cfg.ctx_size = 19_456;
        cfg.fit_target_mib = Some(1024);
        cfg.router_mode_memory_margin_mib = Some(2048);
        cfg.draft_model_path = Some(PathBuf::from("/tmp/draft.gguf"));
        cfg.draft_max = Some(8);
        cfg.spec_type = Some("draft-dspark".into());
        cfg.tensor_override = Some(r"blk\.(16|17)\.ffn_.*_exps\.=CPU".into());
        let args = build_llama_server_args(&cfg, 18081, GpuBackend::Cuda);
        assert_eq!((args[0].as_str(), args[1].as_str()), ("--host", "127.0.0.1"));
        for flag in [
            "--mmproj", "--n-gpu-layers", "99", "--parallel", "4", "--kv-unified", "--flash-attn",
            "--cache-type-k", "q8_0", "--fit-target", "--models-max", "--models-memory-margin",
            "--model-draft", "--spec-draft-n-max", "--spec-type", "draft-dspark", "-ot", "--sleep-idle-seconds",
        ] {
            assert!(args.iter().any(|a| a == flag), "missing {flag}");
        }
        for cpu in [GpuBackend::CpuAvx2, GpuBackend::CpuArm64] {
            let a = build_llama_server_args(&cfg, 18081, cpu);
            assert!(!a.iter().any(|x| x == "--n-gpu-layers" || x == "--jinja"));
        }
    }
    #[test]
    fn a_pinned_chat_template_replaces_the_models_own() {
        let mut cfg = ManagedLlamaConfig::new("rewords", "Rewords", "/tmp/weights.gguf");
        cfg.chat_template = Some(ChatTemplate { file: PathBuf::from("/tmp/chat_template.jinja"), kwargs: r#"{"enable_thinking":false}"#.into() });
        let args = build_llama_server_args(&cfg, 18081, GpuBackend::CpuAvx2);
        assert_eq!(&args[args.len() - 7..], ["--jinja", "--chat-template-file", "/tmp/chat_template.jinja", "--chat-template-kwargs", r#"{"enable_thinking":false}"#, "--reasoning-format", "none"]);
    }
    #[test]
    fn composes_linux_ld_library_path_without_duplicates() {
        let bin = Path::new("/opt/regents-cloak/llama-runtime/llama-server");
        let plugin = Path::new("/opt/regents-cloak/llama-runtime/vulkan/libggml-vulkan.so");
        let existing = std::env::join_paths([Path::new("/usr/local/lib"), Path::new("/opt/regents-cloak/llama-runtime")]).unwrap();
        let parts: Vec<PathBuf> = std::env::split_paths(&build_linux_ld_library_path(bin, Some(plugin), Some(&existing)).unwrap()).collect();
        assert_eq!(parts, vec![PathBuf::from("/opt/regents-cloak/llama-runtime"), PathBuf::from("/opt/regents-cloak/llama-runtime/vulkan"), PathBuf::from("/usr/local/lib")]);
    }
    #[test]
    fn parses_cuda_rocm_and_hardware_vulkan_devices_and_skips_software_vulkan() {
        assert_eq!(parse_listed_device("Available devices:\n  CUDA0: NVIDIA RTX 4090\n", GpuBackend::Cuda).as_deref(), Some("CUDA0"));
        assert_eq!(parse_listed_device("Available devices:\n  ROCm0: AMD RX 7900\n", GpuBackend::Rocm).as_deref(), Some("ROCm0"));
        assert_eq!(parse_listed_device("Available devices:\n  HIP0: AMD MI300X\n", GpuBackend::Rocm).as_deref(), Some("HIP0"));
        assert_eq!(parse_listed_device("  Vulkan0: llvmpipe\n  Vulkan1: lavapipe\n", GpuBackend::Vulkan), None);
        assert_eq!(parse_listed_device("  Vulkan0: llvmpipe\n  Vulkan1: AMD RX 7800 XT\n", GpuBackend::Vulkan).as_deref(), Some("Vulkan1"));
    }
    #[test]
    fn builds_engram_ssd_streaming_args_for_gpu_and_cpu() {
        let mut cfg = ManagedLlamaConfig::new("deepseek-v41-flash-1214-iq1m", "DeepSeek V4.1 Flash 1214 (64 GB+ · 1-bit)", "/tmp/DeepSeek-V4.1-Flash-1214-UD-IQ1_M-00001-of-00005.gguf");
        cfg.engram_ssd_streaming = true;
        let has_pair = |args: &[String], k: &str, v: &str| args.windows(2).any(|w| w[0] == k && w[1] == v);
        let gpu_args = build_llama_server_args(&cfg, 18082, GpuBackend::Cuda);
        for (k, v) in [
            ("--load-mode", "mmap"), ("--lazy-mode", "on"), ("--override-tensor", "per_layer_token_embd.weight=CPU"),
            ("--temp", "1.0"), ("--top-p", "1.0"), ("--top-k", "0"), ("--min-p", "0.0"),
            ("--chat-template-kwargs", r#"{"reasoning_effort":75}"#),
        ] {
            assert!(has_pair(&gpu_args, k, v), "missing {k} {v}");
        }
        assert!(!gpu_args.iter().any(|a| a == "--no-repack"));
        for cpu in [GpuBackend::CpuAvx2, GpuBackend::CpuArm64] {
            let cpu_args = build_llama_server_args(&cfg, 18082, cpu);
            assert!(has_pair(&cpu_args, "--load-mode", "mmap") && has_pair(&cpu_args, "--lazy-mode", "on"));
            assert!(has_pair(&cpu_args, "--override-tensor", "per_layer_token_embd.weight=CPU"));
            assert!(has_pair(&cpu_args, "--chat-template-kwargs", r#"{"reasoning_effort":75}"#));
            assert!(cpu_args.iter().any(|a| a == "--no-repack"));
        }
    }
    #[tokio::test]
    async fn fails_closed_when_weights_missing() {
        let rt = ManagedLlamaRuntime::new();
        let err = rt.start(ManagedLlamaConfig::new("missing", "Missing", "/nonexistent/weights.gguf")).await.unwrap_err();
        assert!(matches!(err, LlamaRuntimeError::MissingWeights(_)));
        assert!(!rt.status().running && rt.base_url().is_none());
    }
}
