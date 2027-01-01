use std::ffi::{OsStr, OsString};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use cloak_core::control::Reason;
use cloak_core::models::{
    MISTRAL_5_NEMOCHONK_DMIX_Q3, MISTRAL_5_NEMOCHONK_FLASH_MXFP4, MISTRAL_5_NEMOCHONK_FLASH_Q2_K,
    MISTRAL_5_NEMOCHONK_MXFP4, MISTRAL_5_NEMOCHONK_UD_Q4, MUSE_GLIMMER_15,
    MUSE_GLIMMER_15_COMPACT, MUSE_GLIMMER_15_ORA_2_5BPW, MUSE_GLIMMER_15_ORA_3_1BPW,
    MUSE_GLIMMER_15_Q4_XL, MUSE_GLIMMER_15_UNCENSORED_IQ4_XS, MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2,
    QWEN4_35B_ORA_2_6BPW, QWEN4_35B_ORA_3_5BPW,
};
use cloak_core::{
    GpuBackend, ProcessJobObject, command_line, configure_child_death_signal, default_cpu_backend,
    detect_gpu_backend,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const DEFAULT_LLAMA_STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Shardio's hardened Muse Glimmer 1.5 coding template (`llama.cpp b13595` unified Muse parser).
pub const MUSE_GLIMMER_CODING_TEMPLATE: &str =
    include_str!("../templates/muse-glimmer-1.5-coding.jinja");
const MUSE_GLIMMER_TEMPLATE_FILENAME: &str = "muse-glimmer-1.5-coding.jinja";

/// Stages [`MUSE_GLIMMER_CODING_TEMPLATE`] owner-only (`0600` / owner DACL, symlink-safe) so
/// `llama-server --jinja --chat-template-file` launches Muse Glimmer 1.5 with hardened escaping,
/// `none`/`minimal -> low` reasoning fallback, and ATEM tool-call formatting.
pub fn ensure_muse_glimmer_coding_template_file() -> Option<PathBuf> {
    let primary = cloak_core::storage::default_runtime_dir()
        .join("templates")
        .join(MUSE_GLIMMER_TEMPLATE_FILENAME);
    if stage_template_owner_only(&primary).is_ok() {
        return Some(primary);
    }
    let fallback = std::env::temp_dir()
        .join(format!("cloak-templates-{}", std::process::id()))
        .join(MUSE_GLIMMER_TEMPLATE_FILENAME);
    stage_template_owner_only(&fallback).ok().map(|()| fallback)
}

fn stage_template_owner_only(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        cloak_core::storage::reject_symlink_path(parent)?;
    }
    cloak_core::storage::reject_symlink_path(path)?;
    let expected = MUSE_GLIMMER_CODING_TEMPLATE.as_bytes();
    let max_bytes = (expected.len() as u64).saturating_add(1024);
    if let Ok(Some(existing)) =
        cloak_core::storage::read_bounded_regular_file_if_present(path, max_bytes, "chat template")
        && existing == expected
    {
        cloak_core::storage::set_owner_only_file_permissions(path)?;
        return Ok(());
    }
    cloak_core::storage::write_owner_only_atomically(path, expected)
}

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
    let names: &[&str] = if cfg!(windows) { &["llama-server.exe"] } else { &["llama-server", "cloak-rewriter-llama"] };
    #[cfg(target_os = "macos")]
    let install_dirs: &[&str] = &["../Helpers", "../Helpers/llama-runtime", "llama-runtime", "", "binaries"];
    #[cfg(not(target_os = "macos"))]
    let install_dirs: &[&str] = &["llama-runtime", "", "binaries"];
    cloak_core::sidecar_integrity::locate_installed_sidecar(
        "CLOAK_LLAMA_SERVER_BIN", names, install_dirs, &["llama-runtime", ""], &[], true,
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
    pub draft_min: Option<u32>,
    pub spec_type: Option<String>,
    pub native_speculation_active: bool,
    pub vocab_fingerprint: Option<u64>,
    pub slot_save_path: Option<PathBuf>,
    pub cache_reuse: Option<u32>,
    pub tensor_override: Option<String>,
    pub reasoning_effort: Option<String>,
    pub engram_ssd_streaming: bool,
    /// Explicit `--device` selector (e.g. `"CUDA1"`, `"CUDA0,CUDA1"`, or `"all"` for multi-GPU).
    pub preferred_device: Option<String>,
    /// Optional multi-GPU `--split-mode` (`"layer"` or `"row"`).
    pub split_mode: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChatTemplate { pub file: PathBuf, pub kwargs: String }

impl ManagedLlamaConfig {
    pub fn new(model_id: impl Into<String>, model_name: impl Into<String>, weights_path: impl Into<PathBuf>) -> Self {
        Self {
            model_id: model_id.into(), model_name: model_name.into(), weights_path: weights_path.into(),
            mmproj_path: None, ctx_size: 4_096, n_gpu_layers: None, startup_timeout: DEFAULT_LLAMA_STARTUP_TIMEOUT,
            binary_override: None, sleep_idle: Some(Duration::from_secs(120)), lora_path: None, lora_scale: None,
            chat_template: None, kv_cache_type: Some("q8_0".into()), flash_attn: true, parallel_slots: 4,
            kv_unified: true, fit_target_mib: None, router_mode_memory_margin_mib: None, draft_model_path: None,
            draft_max: None, draft_min: None, spec_type: None, native_speculation_active: false,
            vocab_fingerprint: None, slot_save_path: None, cache_reuse: None,
            tensor_override: None, reasoning_effort: None, engram_ssd_streaming: false,
            preferred_device: None, split_mode: None,
        }
    }
}

const ALLOWED_SPEC_TYPES: &[&str] = &[
    "none",
    "draft-simple",
    "draft-eagle3",
    "draft-mtp",
    "draft-dflash",
    "draft-dspark",
    "draft-dflash2",
    "draft-lilicorr",
    "ngram-simple",
    "ngram-map-k",
    "ngram-map-k4v",
    "ngram-mod",
    "ngram-cache",
];

fn is_safe_cli_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    !s.is_empty() && !s.starts_with('-') && !s.bytes().any(|b| matches!(b, 0 | b'\n' | b'\r'))
}

fn validate_canonical_regular_file(path: &Path) -> std::io::Result<PathBuf> {
    cloak_core::storage::reject_symlink_path(path)?;
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "path must be a regular non-symlink file",
        ));
    }
    let canon = std::fs::canonicalize(path)?;
    if !is_safe_cli_path(&canon) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains unsafe CLI characters",
        ));
    }
    Ok(canon)
}

fn prepare_canonical_slot_dir(dir: &Path) -> std::io::Result<PathBuf> {
    cloak_core::storage::reject_symlink_path(dir)?;
    cloak_core::storage::make_owner_only_dir(dir)?;
    let canon = std::fs::canonicalize(dir)?;
    if !is_safe_cli_path(&canon) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "slot directory contains unsafe CLI characters",
        ));
    }
    Ok(canon)
}

fn wipe_slot_staging_files(dir: &Path) {
    if cloak_core::storage::reject_symlink_path(dir).is_err() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let zeros = vec![0u8; 64 * 1024];
    for entry in rd.flatten().take(256) {
        let path = entry.path();
        let Ok(Some(mut file)) = cloak_core::storage::open_verified_regular_file(
            &path,
            cloak_core::storage::FileAccess::WriteForRemoval,
            "KV slot staging file",
        ) else {
            continue;
        };
        if let Ok(meta) = file.metadata() {
            let mut rem = meta.len().min(256 * 1024 * 1024);
            while rem > 0 {
                let n = (rem as usize).min(zeros.len());
                if std::io::Write::write_all(&mut file, &zeros[..n]).is_err() {
                    break;
                }
                rem -= n as u64;
            }
            let _ = std::io::Write::flush(&mut file);
        }
        let _ = cloak_core::storage::remove_verified_file(&path, file);
    }
}

pub fn is_muse_glimmer_model(model_id: &str) -> bool {
    matches!(
        model_id,
        MUSE_GLIMMER_15
            | MUSE_GLIMMER_15_COMPACT
            | MUSE_GLIMMER_15_ORA_3_1BPW
            | MUSE_GLIMMER_15_ORA_2_5BPW
            | MUSE_GLIMMER_15_Q4_XL
            | MUSE_GLIMMER_15_UNCENSORED_IQ4_XS
            | MUSE_GLIMMER_15_UNCENSORED_RCO_IQ2
    )
}

/// Builds loopback-only `llama-server` CLI arguments (`--host 127.0.0.1`).
pub fn build_llama_server_args(cfg: &ManagedLlamaConfig, port: u16, gpu_backend: GpuBackend) -> Vec<String> {
    let mut args = Vec::with_capacity(28);
    fn flag(args: &mut Vec<String>, k: &str, v: String) { args.extend([k.to_owned(), v]); }
    flag(&mut args, "--host", "127.0.0.1".into());
    flag(&mut args, "--port", port.to_string());
    flag(&mut args, "--model", cfg.weights_path.to_string_lossy().into_owned());
    flag(&mut args, "--alias", cfg.model_name.clone());
    flag(&mut args, "--ctx-size", cfg.ctx_size.max(512).to_string());
    if let Some(p) = &cfg.mmproj_path { flag(&mut args, "--mmproj", p.to_string_lossy().into_owned()); }
    if let Some(p) = &cfg.lora_path {
        let path_str = p.to_string_lossy().into_owned();
        if let Some(scale) = cfg.lora_scale.filter(|s| s.is_finite() && *s > 0.0) {
            args.extend(["--lora-scaled".into(), path_str, format!("{scale:.2}")]);
        } else {
            flag(&mut args, "--lora", path_str);
        }
    }
    let is_glimmer = is_muse_glimmer_model(&cfg.model_id);
    let is_nemochonk = matches!(
        cfg.model_id.as_str(),
        MISTRAL_5_NEMOCHONK_MXFP4
            | MISTRAL_5_NEMOCHONK_UD_Q4
            | MISTRAL_5_NEMOCHONK_DMIX_Q3
            | MISTRAL_5_NEMOCHONK_FLASH_Q2_K
            | MISTRAL_5_NEMOCHONK_FLASH_MXFP4
    );
    let is_ora_qwen4 = matches!(
        cfg.model_id.as_str(),
        QWEN4_35B_ORA_2_6BPW | QWEN4_35B_ORA_3_5BPW
    );
    // Let llama.cpp fit large frontier checkpoints across discrete GPU VRAM and host RAM;
    // Apple Silicon unified memory uses full Metal offload.
    let full_offload = gpu_backend.is_gpu_accelerated()
        && (!(is_glimmer || is_nemochonk || is_ora_qwen4) || gpu_backend == GpuBackend::Metal);
    let ngl = cfg.n_gpu_layers.unwrap_or(if full_offload { 99 } else { 0 });
    if ngl > 0 { flag(&mut args, "--n-gpu-layers", ngl.to_string()); }
    if let Some(split) = cfg
        .split_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| matches!(*s, "none" | "layer" | "row"))
    {
        flag(&mut args, "--split-mode", split.to_owned());
    }
    flag(&mut args, "--parallel", cfg.parallel_slots.max(1).to_string());
    if cfg.kv_unified { args.push("--kv-unified".into()); }
    if cfg.flash_attn { flag(&mut args, "--flash-attn", "on".into()); }
    if let Some(kv) = &cfg.kv_cache_type {
        flag(&mut args, "--cache-type-k", kv.clone());
        flag(&mut args, "--cache-type-v", kv.clone());
    }
    if let Some(fit_mib) = cfg.fit_target_mib { flag(&mut args, "--fit-target", fit_mib.to_string()); }
    if let Some(margin_mib) = cfg.router_mode_memory_margin_mib {
        flag(&mut args, "--models-max", "0".into());
        flag(&mut args, "--models-memory-margin", margin_mib.to_string());
    }
    // Keep CUDA speculation disabled by default for NemoChonk until greedy/tool parity passes.
    let spec_disabled = cfg.native_speculation_active
        || cfg.draft_max == Some(0)
        || cfg
            .spec_type
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("none"))
        || (is_nemochonk && gpu_backend == GpuBackend::Cuda);
    if !spec_disabled {
        if let Some(draft) = &cfg.draft_model_path
            && is_safe_cli_path(draft)
        {
            flag(&mut args, "--model-draft", draft.to_string_lossy().into_owned());
        }
        if let Some(dmax) = cfg.draft_max {
            flag(&mut args, "--spec-draft-n-max", dmax.max(1).to_string());
        }
        if let Some(dmin) = cfg.draft_min.filter(|&m| m > 0) {
            let bounded = cfg.draft_max.map_or(dmin, |mx| dmin.min(mx.max(1)));
            flag(&mut args, "--spec-draft-n-min", bounded.to_string());
        }
        if let Some(spec) = cfg
            .spec_type
            .as_deref()
            .map(str::trim)
            .filter(|s| ALLOWED_SPEC_TYPES.contains(s))
        {
            flag(&mut args, "--spec-type", spec.to_owned());
        }
    }
    if let Some(slot_dir) = &cfg.slot_save_path
        && is_safe_cli_path(slot_dir)
    {
        flag(&mut args, "--slot-save-path", slot_dir.to_string_lossy().into_owned());
    }
    if let Some(reuse) = cfg.cache_reuse.filter(|&n| n > 0) {
        flag(&mut args, "--cache-reuse", reuse.to_string());
    }
    if let Some(ot) = &cfg.tensor_override { flag(&mut args, "-ot", ot.clone()); }
    if let Some(effort) = cfg.reasoning_effort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        flag(&mut args, "--reasoning-effort", effort.to_owned());
    } else if is_glimmer && cfg.chat_template.is_none() {
        // Glimmer 1.5's template defaults to xhigh; use low by default for snappy chat/coding.
        flag(&mut args, "--chat-template-kwargs", r#"{"reasoning_effort":"low"}"#.into());
    }
    if cfg.engram_ssd_streaming {
        for (k, v) in [
            ("--load-mode", "mmap"), ("--lazy-mode", "on"),
            ("--override-tensor", "per_layer_token_embd.weight=CPU"),
            ("--temp", "1.0"), ("--top-p", "1.0"), ("--top-k", "0"), ("--min-p", "0.0"),
        ] { flag(&mut args, k, v.into()); }
        if cfg.chat_template.is_none() { flag(&mut args, "--chat-template-kwargs", r#"{"reasoning_effort":75}"#.into()); }
        if !gpu_backend.is_gpu_accelerated() { args.push("--no-repack".into()); }
    }
    if let Some(idle) = cfg.sleep_idle { flag(&mut args, "--sleep-idle-seconds", idle.as_secs().max(1).to_string()); }
    if let Some(t) = &cfg.chat_template {
        args.push("--jinja".into());
        flag(&mut args, "--chat-template-file", t.file.to_string_lossy().into_owned());
        flag(&mut args, "--chat-template-kwargs", t.kwargs.clone());
        // Qwen can prepend empty thought markers even with thinking off. Keep the rewriter's JSON separate.
        flag(&mut args, "--reasoning-format", "deepseek".into());
    } else if is_glimmer {
        args.push("--jinja".into());
        if let Some(template_path) = ensure_muse_glimmer_coding_template_file() {
            flag(&mut args, "--chat-template-file", template_path.to_string_lossy().into_owned());
        }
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
    if let Some(prev) = existing { for entry in std::env::split_paths(prev) { push_unique(entry); } }
    (!dirs.is_empty()).then(|| std::env::join_paths(dirs).ok()).flatten()
}

fn should_scrub_llama_env(key: &OsStr) -> bool {
    let upper = key.to_string_lossy().to_ascii_uppercase();
    upper.starts_with("LLAMA_ARG_")
        || upper.starts_with("LLAMA_")
        || matches!(
            upper.as_str(),
            "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "FTP_PROXY"
                | "NO_PROXY"
                | "HF_TOKEN"
                | "HUGGING_FACE_HUB_TOKEN"
                | "HF_ENDPOINT"
                | "HF_HOME"
        )
}

/// Scrubs inherited `LLAMA_ARG_*` / `LLAMA_*` cache/service/network vars and proxy/HF hub
/// credentials so RAM-only managed `llama-server` launches cannot be silently flipped into
/// unencrypted disk prompt caching (`LLAMA_ARG_CACHE_DISK`) or redirected by parent env.
fn sanitize_llama_env(cmd: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if should_scrub_llama_env(&key) {
            cmd.env_remove(&key);
        }
    }
    cmd.env("HF_HUB_OFFLINE", "1")
        .env("NO_PROXY", "127.0.0.1,::1")
        .env("no_proxy", "127.0.0.1,::1");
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
    sanitize_llama_env(&mut cmd);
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

/// Hardware device reported by `llama-server --list-devices`, ranked discrete/high-VRAM first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedGpuDevice {
    pub name: String,
    pub description: String,
    pub total_mib: Option<u64>,
    pub integrated: bool,
}

fn parse_device_mib(desc: &str) -> Option<u64> {
    let (_, rest) = desc.rsplit_once('(')?;
    let num = rest.split_whitespace().next()?;
    let val = num.parse::<u64>().ok()?;
    (val > 0 && rest.contains("MiB")).then_some(val)
}

fn is_integrated_adapter(desc_lower: &str) -> bool {
    const IGPU_HINTS: [&str; 6] = [
        "intel(r) uhd",
        "intel uhd",
        "intel(r) iris",
        "intel iris",
        "intel(r) hd graphics",
        "radeon(tm) graphics",
    ];
    IGPU_HINTS.iter().any(|h| desc_lower.contains(h))
}

/// Parses `llama-server --list-devices` output, filters software rasterizers, and ranks discrete
/// and highest-VRAM adapters ahead of integrated graphics (fixing hybrid-laptop selection).
pub fn parse_listed_devices(stdout: &str, backend: GpuBackend) -> Vec<ListedGpuDevice> {
    const SOFTWARE: [&str; 5] = ["llvmpipe", "lavapipe", "swiftshader", "basic render", "software rasterizer"];
    let prefixes: &[&str] = match backend {
        GpuBackend::Cuda => &["CUDA"],
        GpuBackend::Rocm => &["ROCm", "HIP"],
        GpuBackend::Vulkan => &["Vulkan"],
        _ => return Vec::new(),
    };
    let mut devices: Vec<ListedGpuDevice> = stdout
        .lines()
        .filter_map(|line| {
            let (name, desc) = line.trim().split_once(':')?;
            let idx = prefixes.iter().find_map(|p| name.strip_prefix(p))?;
            let desc = desc.trim();
            let desc_lower = desc.to_ascii_lowercase();
            let sw = backend == GpuBackend::Vulkan
                && SOFTWARE.iter().any(|s| desc_lower.contains(s));
            (!idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit()) && !sw).then(|| {
                ListedGpuDevice {
                    name: name.to_owned(),
                    description: desc.to_owned(),
                    total_mib: parse_device_mib(desc),
                    integrated: is_integrated_adapter(&desc_lower),
                }
            })
        })
        .collect();
    devices.sort_by(|a, b| {
        a.integrated
            .cmp(&b.integrated)
            .then_with(|| b.total_mib.unwrap_or(0).cmp(&a.total_mib.unwrap_or(0)))
    });
    devices
}

/// Parses `llama-server --list-devices` output and returns the best hardware device matching
/// `backend` (discrete / highest-VRAM first, skipping software rasterizers).
pub fn parse_listed_device(stdout: &str, backend: GpuBackend) -> Option<String> {
    parse_listed_devices(stdout, backend)
        .into_iter()
        .next()
        .map(|d| d.name)
}

async fn probe_bundled_devices(
    binary: &Path,
    backend: GpuBackend,
    plugin: Option<&Path>,
) -> Vec<ListedGpuDevice> {
    if cloak_core::verify_sidecar_before_spawn(binary).is_err()
        || plugin.is_some_and(|p| !p.is_file())
    {
        return Vec::new();
    }
    let mut probe = tokio::process::Command::from(engine_command(binary, plugin, true));
    let Ok(Ok(res)) = tokio::time::timeout(
        Duration::from_secs(8),
        probe.arg("--list-devices").kill_on_drop(true).output(),
    )
    .await
    else {
        return Vec::new();
    };
    if res.status.success() {
        parse_listed_devices(&String::from_utf8_lossy(&res.stdout), backend)
    } else {
        Vec::new()
    }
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
    command: Option<Vec<String>>,
    slot_save_path: Option<PathBuf>,
}

impl ActiveLlamaInner {
    fn clear(&mut self) {
        self.job = None;
        if let Some(mut child) = self.child.take() { let _ = child.kill(); let _ = child.wait(); }
        if let Some(dir) = self.slot_save_path.take() { wipe_slot_staging_files(&dir); }
        (self.ready, self.model_id, self.model_name, self.base_url, self.has_vision_mmproj) = (false, None, None, None, false);
    }
    fn status(&self) -> ManagedLlamaStatus {
        let name = self.model_name.as_deref().unwrap_or("local model");
        let summary = if self.ready {
            let url = self.base_url.as_deref().unwrap_or("127.0.0.1");
            let vis = if self.has_vision_mmproj { " + Vision" } else { "" };
            format!("Running {name} on {url} ({}{vis})", self.gpu_backend.label())
        } else if self.child.is_some() {
            format!("Starting {name} ({})...", self.gpu_backend.label())
        } else if self.binary_path.is_some() {
            "Local engine ready. Start a downloaded model to chat offline.".to_owned()
        } else {
            "The local engine is missing. Reinstall Cloak, or connect a local server.".to_owned()
        };
        ManagedLlamaStatus {
            running: self.ready, model_id: self.model_id.clone(), model_name: self.model_name.clone(),
            base_url: self.base_url.clone(), gpu_backend: self.gpu_backend, has_vision_mmproj: self.has_vision_mmproj,
            binary_path: self.binary_path.as_ref().map(|p| p.to_string_lossy().into_owned()), summary,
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
                generation: 0, ready: false, child: None, job: None, model_id: None, model_name: None, base_url: None,
                has_vision_mmproj: false, binary_path: locate_llama_server(), gpu_backend: default_cpu_backend(), command: None,
                slot_save_path: None,
            }),
        }
    }
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, ActiveLlamaInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub async fn start(&self, mut cfg: ManagedLlamaConfig) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        if !cfg.weights_path.is_file() { return Err(LlamaRuntimeError::MissingWeights(cfg.weights_path)); }
        if let Some(m) = &cfg.mmproj_path && !m.is_file() { return Err(LlamaRuntimeError::MissingMmproj(m.clone())); }
        let spec_disabled = cfg.native_speculation_active
            || cfg.draft_max == Some(0)
            || cfg
                .spec_type
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("none"));
        if spec_disabled {
            cfg.draft_model_path = None;
        } else if let Some(draft) = cfg.draft_model_path.take() {
            let canon = validate_canonical_regular_file(&draft)
                .map_err(|e| LlamaRuntimeError::SpawnFailed(format!("Invalid draft model path: {e}")))?;
            cfg.draft_model_path = Some(canon);
        }
        if let Some(dir) = cfg.slot_save_path.take() {
            let canon = prepare_canonical_slot_dir(&dir)
                .map_err(|e| LlamaRuntimeError::SpawnFailed(format!("Invalid KV slot directory: {e}")))?;
            wipe_slot_staging_files(&canon);
            cfg.slot_save_path = Some(canon);
        }
        let binary = cfg.binary_override.clone().filter(|p| p.is_file())
            .or_else(locate_llama_server).ok_or(LlamaRuntimeError::BinaryNotFound)?;
        let generation = {
            let mut s = self.lock_inner();
            s.generation = s.generation.wrapping_add(1);
            s.clear();
            s.generation
        };
        // LNX-10: When `binary` is a sandbox wrapper script outside `llama-runtime/`, fall back to bundled `llama-runtime/` for GPU backend discovery.
        let bundle_dir = binary.parent().filter(|p| p.ends_with("llama-runtime")).map(Path::to_path_buf)
            .or_else(|| locate_llama_server().and_then(|p| p.parent().filter(|d| d.ends_with("llama-runtime")).map(Path::to_path_buf)));
        if let Some(dir) = bundle_dir {
            for (backend, plugin) in bundled_gpu_candidates(&dir) {
                let devices = probe_bundled_devices(&binary, backend, plugin.as_deref()).await;
                if devices.is_empty() {
                    continue;
                }
                let mut launch_cfg = cfg.clone();
                let selected = match cfg.preferred_device.as_deref().map(str::trim) {
                    Some(pref) if pref.eq_ignore_ascii_case("all") => {
                        if devices.len() > 1 && launch_cfg.split_mode.is_none() {
                            launch_cfg.split_mode = Some("layer".into());
                        }
                        devices
                            .iter()
                            .map(|d| d.name.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    }
                    Some(pref) if !pref.is_empty() => {
                        if pref.contains(',') && launch_cfg.split_mode.is_none() {
                            launch_cfg.split_mode = Some("layer".into());
                        }
                        pref.to_owned()
                    }
                    _ => devices[0].name.clone(),
                };
                match self
                    .launch(&launch_cfg, &binary, generation, backend, Some(&selected), plugin.as_deref())
                    .await
                {
                    Ok(st) => return Ok(st),
                    Err(LlamaRuntimeError::Cancelled) => return Err(LlamaRuntimeError::Cancelled),
                    Err(_) => {}
                }
            }
            self.launch(&cfg, &binary, generation, default_cpu_backend(), Some("none"), None).await
        } else {
            self.launch(&cfg, &binary, generation, detect_gpu_backend(), cfg.preferred_device.as_deref(), None).await
        }
    }
    async fn launch(
        &self, cfg: &ManagedLlamaConfig, binary: &Path, generation: u64,
        backend: GpuBackend, device: Option<&str>, plugin: Option<&Path>,
    ) -> Result<ManagedLlamaStatus, LlamaRuntimeError> {
        cloak_core::verify_sidecar_before_spawn(binary).map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
        let port = allocate_loopback_port()?;
        let base_url = format!("http://127.0.0.1:{port}");
        let health_url = format!("{base_url}/health");
        let client = cloak_core::build_strict_loopback_client(Some(Duration::from_millis(500)), Duration::from_secs(2))
            .map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
        {
            let mut s = self.lock_inner();
            if s.generation != generation { return Err(LlamaRuntimeError::Cancelled); }
            let mut cmd = engine_command(binary, plugin, false);
            cmd.args(build_llama_server_args(cfg, port, backend)).args(["--offline", "--no-webui"]);
            if let Some(dev) = device {
                cmd.args(["--device", dev]);
                if !backend.is_gpu_accelerated() { cmd.args(["--n-gpu-layers", "0"]); }
            }
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
            let cmd_line = command_line(&cmd);
            let child = cloak_core::spawn_managed_child(cmd).map_err(|e| LlamaRuntimeError::SpawnFailed(e.to_string()))?;
            s.command = Some(cmd_line);
            s.job = ProcessJobObject::attach_pid(child.id()).ok();
            s.child = Some(child);
            s.model_id = Some(cfg.model_id.clone());
            s.model_name = Some(cfg.model_name.clone());
            s.base_url = Some(base_url);
            s.has_vision_mmproj = cfg.mmproj_path.is_some();
            s.binary_path = Some(binary.to_path_buf());
            s.gpu_backend = backend;
            s.slot_save_path = cfg.slot_save_path.clone();
        }
        struct LaunchGuard<'a> { inner: &'a Mutex<ActiveLlamaInner>, generation: u64, armed: bool }
        impl Drop for LaunchGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut s = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if s.generation == self.generation && !s.ready { s.clear(); }
                }
            }
        }
        let mut launch_guard = LaunchGuard { inner: &self.inner, generation, armed: true };
        let deadline = Instant::now() + cfg.startup_timeout;
        let mut poll_step = Duration::from_millis(4);
        loop {
            let healthy = client.get(&health_url).send().await.is_ok_and(|r| r.status().is_success());
            let outcome = {
                let mut s = self.lock_inner();
                if s.generation != generation { Some(Err(LlamaRuntimeError::Cancelled)) }
                else if let Some(c) = s.child.as_mut() {
                    if let Ok(Some(exit)) = c.try_wait() { s.clear(); Some(Err(LlamaRuntimeError::ExitedEarly(exit.to_string()))) }
                    else if healthy { s.ready = true; Some(Ok(s.status())) }
                    else if Instant::now() >= deadline {
                        s.clear();
                        Some(Err(LlamaRuntimeError::HealthTimeout(cfg.startup_timeout.as_secs())))
                    }
                    else { None }
                } else { Some(Err(LlamaRuntimeError::ExitedEarly("process stopped".into()))) }
            };
            if let Some(res) = outcome { launch_guard.armed = false; return res; }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                tokio::time::sleep(poll_step.min(remaining)).await;
                poll_step = (poll_step * 2).min(Duration::from_millis(50));
            }
        }
    }
    pub fn stop(&self) -> ManagedLlamaStatus {
        let mut s = self.lock_inner();
        s.generation = s.generation.wrapping_add(1);
        s.clear();
        s.status()
    }
    pub fn slot_save_path(&self) -> Option<PathBuf> {
        let g = self.lock_inner();
        g.ready.then(|| g.slot_save_path.clone()).flatten()
    }
    pub fn command(&self) -> Option<Vec<String>> { self.lock_inner().command.clone() }
    pub fn pid(&self) -> Option<u32> { self.lock_inner().child.as_ref().map(Child::id) }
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
            "--mmproj",
            "--n-gpu-layers",
            "99",
            "--parallel",
            "4",
            "--kv-unified",
            "--flash-attn",
            "--cache-type-k",
            "q8_0",
            "--fit-target",
            "--models-max",
            "--models-memory-margin",
            "--model-draft",
            "--spec-draft-n-max",
            "--spec-type",
            "draft-dspark",
            "-ot",
            "--sleep-idle-seconds",
        ] {
            assert!(args.iter().any(|a| a == flag), "missing {flag}");
        }
        assert!(!args.iter().any(|a| a == "--draft-max"));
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
        assert_eq!(
            &args[args.len() - 7..],
            [
                "--jinja",
                "--chat-template-file",
                "/tmp/chat_template.jinja",
                "--chat-template-kwargs",
                r#"{"enable_thinking":false}"#,
                "--reasoning-format",
                "deepseek",
            ]
        );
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
    #[test]
    fn builds_b13468_glimmer_nemochonk_dflash2_and_reasoning_effort_args() {
        let has_pair = |args: &[String], k: &str, v: &str| args.windows(2).any(|w| w[0] == k && w[1] == v);
        let mut glimmer = ManagedLlamaConfig::new(
            MUSE_GLIMMER_15_Q4_XL,
            "Muse Glimmer 1.5 30B",
            "/tmp/Muse-Glimmer-1.5-30B-UD-Q4_K_XL.gguf",
        );
        glimmer.draft_model_path = Some(PathBuf::from("/tmp/dflash-Muse-Glimmer-1.5-30B-Q4_K_M.gguf"));
        glimmer.draft_max = Some(7);
        glimmer.spec_type = Some("draft-dflash2".into());
        let metal_args = build_llama_server_args(&glimmer, 18083, GpuBackend::Metal);
        assert!(has_pair(&metal_args, "--n-gpu-layers", "99"));
        assert!(has_pair(&metal_args, "--spec-draft-n-max", "7"));
        assert!(has_pair(&metal_args, "--spec-type", "draft-dflash2"));
        assert!(has_pair(&metal_args, "--chat-template-kwargs", r#"{"reasoning_effort":"low"}"#));
        assert!(!metal_args.iter().any(|a| a == "--draft-max"));
        let cuda_args = build_llama_server_args(&glimmer, 18083, GpuBackend::Cuda);
        assert!(!cuda_args.iter().any(|a| a == "--n-gpu-layers"));

        let mut chonk = ManagedLlamaConfig::new(
            MISTRAL_5_NEMOCHONK_MXFP4,
            "Mistral 5 NemoChonk-Nano 95B-A7B",
            "/tmp/NemoChonk-Nano-95B-A7B-Preview-MXFP4.gguf",
        );
        chonk.reasoning_effort = Some("high".into());
        chonk.draft_max = Some(4);
        chonk.spec_type = Some("draft-mtp".into());
        let chonk_args = build_llama_server_args(&chonk, 18084, GpuBackend::Metal);
        assert!(has_pair(&chonk_args, "--n-gpu-layers", "99"));
        assert!(has_pair(&chonk_args, "--reasoning-effort", "high"));
        assert!(has_pair(&chonk_args, "--spec-draft-n-max", "4"));
        assert!(!chonk_args.iter().any(|a| a == "--chat-template-kwargs"));

        // Parity rollback (draft_max=0) and external native speculation emit zero draft flags.
        let mut rolled_back = glimmer.clone();
        rolled_back.draft_max = Some(0);
        let rb_args = build_llama_server_args(&rolled_back, 18085, GpuBackend::Metal);
        assert!(!rb_args.iter().any(|a| {
            matches!(a.as_str(), "--model-draft" | "--spec-draft-n-max" | "--spec-type")
        }));
        let mut native_spec = glimmer;
        native_spec.native_speculation_active = true;
        let ns_args = build_llama_server_args(&native_spec, 18086, GpuBackend::Metal);
        assert!(!ns_args.iter().any(|a| {
            matches!(a.as_str(), "--model-draft" | "--spec-draft-n-max" | "--spec-type")
        }));
    }
}
