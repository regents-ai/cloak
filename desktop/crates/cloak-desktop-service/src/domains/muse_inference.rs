//! Managed 3-OS Meta `muse-inference` (ExecuTorch) runtime detection & confined launcher.
//!
//! Supports:
//! - macOS Apple Silicon (`darwin-arm64`, macOS 26.2+): ExecuTorch Metal/MLX `.pte` with native
//!   Apple AVFoundation MP4 video decoding (`H.264`/`HEVC`, up to 2 FPS / 600 frames, ≤20 MiB),
//!   confined inside `/usr/bin/sandbox-exec` Seatbelt policy (`127.0.0.1:<port>` only, offline env,
//!   owner-only isolated `TMPDIR` for temporary decoded MP4 slices).
//! - Linux x86_64 (`linux-x86_64`, glibc 2.34+): ExecuTorch CUDA `.pte` (private FFmpeg H.264 MP4)
//!   or ROCm `.ptn` native vision, spawned with `spawn_managed_child` + offline env + isolated
//!   `TMPDIR` strictly bound to `127.0.0.1:<port>`.
//! - Windows & other targets: capability-gated via `PlatformCapabilities::muse_inference_backend`
//!   so shared UI shows an honest unavailable notice without raw `#[cfg(target_os)]` forks.

#[cfg(unix)]
use cloak_core::storage::{
    make_owner_only_dir, reject_symlink_path, spawn_managed_child, user_home_dir,
};
use cloak_platform::{MuseInferenceBackend, PlatformCapabilities};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Child;
#[cfg(unix)]
use std::process::{Command, Stdio};

#[cfg(target_os = "macos")]
const HOMEBREW_CELLAR: &str = "/opt/homebrew/Cellar";

/// Detected local `muse-inference` CLI executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuseInferenceBinary {
    pub path: PathBuf,
    pub source_label: String,
}

/// Side-effect-free host detection snapshot for `muse-inference`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuseInferenceDetectionReport {
    pub backend: MuseInferenceBackend,
    pub binary: Option<MuseInferenceBinary>,
    pub skipped_symlinks: Vec<String>,
    pub pipeline_summary: String,
    pub install_hint: String,
}

impl Default for MuseInferenceDetectionReport {
    fn default() -> Self {
        let caps = PlatformCapabilities::current();
        Self {
            backend: caps.muse_inference_backend,
            binary: None,
            skipped_symlinks: Vec::new(),
            pipeline_summary: caps.muse_inference_video_pipeline_label().to_owned(),
            install_hint: caps.muse_inference_install_hint().to_owned(),
        }
    }
}

/// Launch configuration for a managed loopback `muse-inference serve` process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MuseInferenceLaunchOptions {
    /// Optional explicit `.pte`/`.ptn` file or export directory (`None` uses default pulled model).
    pub model_path: Option<PathBuf>,
    /// Passes `--no-dflash` when `true` for deterministic greedy output or lower RAM use.
    pub disable_dflash: bool,
}

/// Live spawned `muse-inference` process metadata owned by the caller's lifecycle state machine.
pub struct SpawnedMuseInference {
    pub child: Child,
    pub port: u16,
    pub base_url: String,
    pub tmp_dir: PathBuf,
    pub model_label: String,
    pub export_has_vision: Option<bool>,
}

/// Checks whether a local `.pte` or `.ptn` export path carries its matching vision sidecar
/// (`pos_embed.bin` beside `.pte` for macOS Metal / Linux CUDA video+vision, or `vision/vision.ptn`
/// beside `.ptn` for Linux ROCm). Returns `None` if no export file could be inspected.
pub fn export_supports_vision_video(model_path: &Path) -> Option<bool> {
    let dir = if model_path.is_dir() {
        model_path
    } else {
        model_path.parent()?
    };
    let is_pte = model_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pte"))
        || dir.join("model.pte").is_file();
    if is_pte {
        return Some(dir.join("pos_embed.bin").is_file());
    }
    let is_ptn = model_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ptn"))
        || dir.join("model.ptn").is_file();
    if is_ptn {
        return Some(dir.join("vision").join("vision.ptn").is_file());
    }
    None
}

/// Side-effect-free probe for an installed `muse-inference` CLI on supported platforms.
pub fn detect_muse_inference_readonly(data_dir: &Path) -> MuseInferenceDetectionReport {
    let caps = PlatformCapabilities::current();
    let mut report = MuseInferenceDetectionReport {
        backend: caps.muse_inference_backend,
        binary: None,
        skipped_symlinks: Vec::new(),
        pipeline_summary: caps.muse_inference_video_pipeline_label().to_owned(),
        install_hint: caps.muse_inference_install_hint().to_owned(),
    };
    if !caps.supports_muse_inference() {
        return report;
    }

    #[cfg(unix)]
    {
        detect_unix_muse_binary(data_dir, &mut report);
    }
    #[cfg(not(unix))]
    {
        let _ = data_dir;
    }
    report
}

#[cfg(unix)]
fn is_non_symlink_executable(path: &Path) -> Result<bool, bool> {
    use std::os::unix::fs::PermissionsExt;

    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(false);
    };
    if meta.file_type().is_symlink() || reject_symlink_path(path).is_err() {
        return Err(true);
    }
    let mode = meta.permissions().mode();
    Ok(meta.file_type().is_file() && (mode & 0o111) != 0 && (mode & 0o002) == 0)
}

#[cfg(unix)]
fn resolve_trusted_symlink_executable(
    path: &Path,
    allowed_roots: &[PathBuf],
) -> Result<Option<(PathBuf, bool)>, bool> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !meta.file_type().is_symlink() {
        return Ok(is_non_symlink_executable(path)?.then(|| (path.to_owned(), false)));
    }
    let resolved = fs::canonicalize(path).map_err(|_| true)?;
    let inside_trusted = allowed_roots.iter().any(|root| {
        fs::canonicalize(root)
            .ok()
            .is_some_and(|canon| resolved.starts_with(&canon) && resolved != canon)
    });
    if !inside_trusted {
        return Err(true);
    }
    Ok(is_non_symlink_executable(&resolved)?.then_some((resolved, true)))
}

#[cfg(unix)]
fn detect_unix_muse_binary(data_dir: &Path, report: &mut MuseInferenceDetectionReport) {
    let home = user_home_dir();
    let mut trusted_roots: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    trusted_roots.push(PathBuf::from(HOMEBREW_CELLAR));
    if let Some(ref h) = home {
        trusted_roots.push(h.join(".local/share/uv/tools/muse-inference"));
        trusted_roots.push(h.join(".local/pipx/venvs/muse-inference"));
    }

    let mut candidates: Vec<(PathBuf, &'static str, bool)> = vec![
        (
            data_dir.join("runtime-packs/muse_inference/bin/muse-inference"),
            "Cloak runtime pack",
            false,
        ),
        (
            data_dir.join("runtimes/muse-inference"),
            "Cloak runtimes dir",
            false,
        ),
        (
            PathBuf::from("/opt/homebrew/bin/muse-inference"),
            "Homebrew",
            true,
        ),
        (
            PathBuf::from("/usr/local/bin/muse-inference"),
            "System (/usr/local/bin)",
            false,
        ),
    ];
    if let Some(ref h) = home {
        candidates.push((
            h.join(".local/bin/muse-inference"),
            "uv / ~/.local/bin",
            true,
        ));
        candidates.push((
            h.join(".local/share/uv/tools/muse-inference/bin/muse-inference"),
            "uv tool (muse-inference)",
            false,
        ));
    }

    for (path, src, allow_trusted_symlink) in candidates {
        let resolved = if allow_trusted_symlink {
            resolve_trusted_symlink_executable(&path, &trusted_roots)
        } else {
            is_non_symlink_executable(&path).map(|ok| ok.then(|| (path.clone(), false)))
        };
        match resolved {
            Ok(Some((resolved_path, via_link))) => {
                let source_label = if via_link {
                    format!("{src} (verified link)")
                } else {
                    src.to_owned()
                };
                report.binary = Some(MuseInferenceBinary {
                    path: resolved_path,
                    source_label,
                });
                return;
            }
            Err(true) => report.skipped_symlinks.push(path.display().to_string()),
            Ok(None) | Err(false) => {}
        }
    }
}

#[cfg(unix)]
fn validate_model_export(path: &Path) -> Result<(PathBuf, String, Option<bool>), String> {
    reject_symlink_path(path)
        .map_err(|_| "Refusing symlinked muse-inference model path.".to_owned())?;
    let canon = fs::canonicalize(path)
        .map_err(|e| format!("Could not resolve muse-inference model path: {e}"))?;
    if canon.is_file() {
        let ext = canon
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ext != "pte" && ext != "ptn" {
            return Err("Select a .pte / .ptn export file or an export directory.".into());
        }
    } else if canon.is_dir() {
        let has_export = fs::read_dir(&canon)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let p = entry.path();
                p.is_file()
                    && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                        e.eq_ignore_ascii_case("pte") || e.eq_ignore_ascii_case("ptn")
                    })
            });
        if !has_export {
            return Err(format!(
                "No .pte or .ptn export found directly in {}.",
                canon.display()
            ));
        }
    } else {
        return Err("Selected muse-inference model path does not exist.".into());
    }
    let label = canon
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("glimmer_1_5")
        .to_owned();
    let has_vision = export_supports_vision_video(&canon);
    Ok((canon, label, has_vision))
}

#[cfg(target_os = "macos")]
fn canonical_safe_seatbelt_path(path: &Path) -> Result<String, String> {
    let resolved = fs::canonicalize(path)
        .map_err(|e| format!("Could not resolve path {}: {e}", path.display()))?;
    let s = resolved
        .to_str()
        .ok_or_else(|| "Path contains invalid UTF-8.".to_owned())?;
    let unsafe_char = s
        .bytes()
        .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | b'(' | b')'));
    if !s.starts_with('/') || s.starts_with('-') || unsafe_char {
        return Err(format!(
            "Refusing unsafe path for Seatbelt confinement: {s}"
        ));
    }
    Ok(s.to_owned())
}

#[cfg(target_os = "macos")]
fn build_muse_seatbelt_policy(
    install_root: &str,
    model_root: Option<&str>,
    cache_roots: &[String],
    tmp_dir: &str,
    home_dir: &str,
    data_dir: &str,
    port: u16,
) -> String {
    let mut blocked = vec![
        format!("{home_dir}/Library/Application Support/Regents Cloak"),
        format!("{home_dir}/.ssh"),
        format!("{home_dir}/Library/Keychains"),
        format!("{home_dir}/.aws"),
        format!("{home_dir}/.gnupg"),
        format!("{home_dir}/.kube"),
        format!("{home_dir}/.netrc"),
    ];
    if !blocked.iter().any(|b| b == data_dir) {
        blocked.push(data_dir.to_owned());
    }
    let mut p = format!(
        "(version 1)(allow default)(deny network*)\
         (allow network-bind (local tcp \"localhost:{port}\"))\
         (allow network-inbound (local tcp \"localhost:{port}\"))\
         (allow network-outbound (remote tcp \"localhost:{port}\"))\
         (deny file-write*)\
         (allow file-write* (literal \"/dev/null\") (subpath \"{tmp_dir}\"))"
    );
    for sensitive in blocked {
        p.push_str(&format!("(deny file-read* (subpath \"{sensitive}\"))"));
    }
    p.push_str(&format!(
        "(allow file-read* (subpath \"{install_root}\") (subpath \"{tmp_dir}\")"
    ));
    if let Some(model) = model_root {
        p.push_str(&format!(" (subpath \"{model}\")"));
    }
    for cache in cache_roots {
        p.push_str(&format!(" (subpath \"{cache}\")"));
    }
    p.push(')');
    p
}

/// Spawns a confined, loopback-only (`127.0.0.1:<ephemeral>`) `muse-inference serve` subprocess.
pub fn spawn_managed_muse_inference(
    bin: &MuseInferenceBinary,
    opts: &MuseInferenceLaunchOptions,
    data_dir: &Path,
) -> Result<SpawnedMuseInference, String> {
    let caps = PlatformCapabilities::current();
    if !caps.supports_muse_inference() {
        return Err(caps.muse_inference_install_hint().to_owned());
    }

    #[cfg(not(unix))]
    {
        let _ = (bin, opts, data_dir);
        Err(caps.muse_inference_install_hint().to_owned())
    }

    #[cfg(unix)]
    {
        match is_non_symlink_executable(&bin.path) {
            Ok(true) => {}
            _ => {
                return Err(
                    "muse-inference binary is missing, not executable, world-writable, or a symlink."
                        .into(),
                );
            }
        }
        let validated_model = match opts.model_path.as_deref() {
            Some(path) => Some(validate_model_export(path)?),
            None => None,
        };
        reject_symlink_path(data_dir)
            .map_err(|_| "Refusing symlinked Cloak data directory.".to_owned())?;
        let packs_root = data_dir.join("runtime-packs");
        reject_symlink_path(&packs_root)
            .map_err(|_| "Refusing symlinked runtime-packs directory.".to_owned())?;
        let run_root = packs_root.join("muse_inference");
        reject_symlink_path(&run_root)
            .map_err(|_| "Refusing symlinked runtime-packs/muse_inference directory.".to_owned())?;
        let tag = &uuid::Uuid::new_v4().to_string()[..8];
        let tmp_dir = run_root.join(format!(".run-{tag}"));
        make_owner_only_dir(&tmp_dir)
            .map_err(|e| format!("Could not create isolated muse-inference temp dir: {e}"))?;
        let cleanup_on_err = |msg: String| {
            let _ = fs::remove_dir_all(&tmp_dir);
            msg
        };
        let port = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .and_then(|listener| listener.local_addr())
            .ok()
            .map(|addr| addr.port())
            .filter(|&port| port > 0)
            .ok_or_else(|| {
                cleanup_on_err("Could not reserve an ephemeral 127.0.0.1 loopback port.".into())
            })?;

        let (model_arg, model_label, export_has_vision) = match validated_model {
            Some((canon, label, has_vis)) => (Some(canon), label, has_vis),
            None => (None, "glimmer_1_5 (default export)".to_owned(), None),
        };

        let mut serve_args: Vec<String> = vec![
            "serve".into(),
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            port.to_string(),
        ];
        if let Some(ref model_canon) = model_arg {
            serve_args.push("--model".into());
            serve_args.push(model_canon.to_string_lossy().into_owned());
        }
        if opts.disable_dflash {
            serve_args.push("--no-dflash".into());
        }

        let mut cmd = build_confined_command(
            &bin.path,
            model_arg.as_deref(),
            &tmp_dir,
            data_dir,
            port,
            &serve_args,
        )
        .map_err(cleanup_on_err)?;

        cmd.env("TMPDIR", &tmp_dir)
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("NO_PROXY", "127.0.0.1,::1")
            .env("no_proxy", "127.0.0.1,::1")
            .env("NO_COLOR", "1")
            .env("PYTHON_COLORS", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = spawn_managed_child(cmd)
            .map_err(|err| cleanup_on_err(format!("Failed to spawn muse-inference: {err}")))?;
        Ok(SpawnedMuseInference {
            child,
            port,
            base_url: format!("http://127.0.0.1:{port}"),
            tmp_dir,
            model_label,
            export_has_vision,
        })
    }
}

#[cfg(target_os = "macos")]
fn build_confined_command(
    bin_path: &Path,
    model_canon: Option<&Path>,
    tmp_dir: &Path,
    data_dir: &Path,
    port: u16,
    serve_args: &[String],
) -> Result<Command, String> {
    let sandbox_exec = Path::new("/usr/bin/sandbox-exec");
    if reject_symlink_path(sandbox_exec).is_err() || !sandbox_exec.is_file() {
        return Err(
            "/usr/bin/sandbox-exec is required to launch managed muse-inference with Seatbelt confinement."
                .into(),
        );
    }
    let bin_canon = canonical_safe_seatbelt_path(bin_path)?;
    let install_root_path = bin_path
        .parent()
        .and_then(Path::parent)
        .or_else(|| bin_path.parent())
        .unwrap_or(data_dir);
    let install_root = canonical_safe_seatbelt_path(install_root_path)?;
    let tmp_canon = canonical_safe_seatbelt_path(tmp_dir)?;
    let data_canon = canonical_safe_seatbelt_path(data_dir)?;
    let home_dir = user_home_dir().ok_or_else(|| {
        "Could not resolve user home directory for Seatbelt confinement.".to_owned()
    })?;
    let home_canon = canonical_safe_seatbelt_path(&home_dir)?;
    let model_root = match model_canon {
        Some(path) => {
            let dir = if path.is_dir() {
                path
            } else {
                path.parent().unwrap_or(path)
            };
            Some(canonical_safe_seatbelt_path(dir)?)
        }
        None => None,
    };
    let mut cache_roots: Vec<String> = Vec::new();
    if model_root.is_none() {
        for rel in [
            ".cache/muse-inference",
            ".cache/huggingface",
            "Library/Caches/muse-inference",
        ] {
            let candidate = home_dir.join(rel);
            if candidate.exists()
                && let Ok(canon) = canonical_safe_seatbelt_path(&candidate)
            {
                cache_roots.push(canon);
            }
        }
    }
    let policy = build_muse_seatbelt_policy(
        &install_root,
        model_root.as_deref(),
        &cache_roots,
        &tmp_canon,
        &home_canon,
        &data_canon,
        port,
    );
    let mut cmd = Command::new(sandbox_exec);
    cmd.arg("-p").arg(policy).arg(&bin_canon).args(serve_args);
    cmd.env_clear().env("PATH", "/usr/bin:/bin");
    if model_root.is_none() {
        // Default pulled exports live under `$HOME/.cache/muse-inference` (read-only in Seatbelt).
        cmd.env("HOME", &home_canon);
    } else {
        cmd.env("HOME", &tmp_canon);
    }
    Ok(cmd)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn build_confined_command(
    bin_path: &Path,
    model_canon: Option<&Path>,
    tmp_dir: &Path,
    _data_dir: &Path,
    _port: u16,
    serve_args: &[String],
) -> Result<Command, String> {
    let mut cmd = Command::new(bin_path);
    cmd.args(serve_args);
    if model_canon.is_some() {
        cmd.env("HOME", tmp_dir);
    }
    Ok(cmd)
}
