//! Managed Apple Silicon MLX (`mlx-serve` / `oMLX`) binary verification, Seatbelt
//! confinement, and unified `SpawnedLocalProcess` launchers for both MLX and Muse.

use super::SpawnedLocalProcess;
use crate::domains::muse_inference::{
    MuseInferenceBinary, MuseInferenceLaunchOptions, spawn_managed_muse_inference,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Metadata returned when launching a managed `muse-inference` process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuseSpawnMeta {
    pub pid: u32,
    pub port: u16,
    pub base_url: String,
    pub model_label: String,
    pub export_has_vision: Option<bool>,
}

/// Launches a confined `muse-inference` server and wraps its process/temp-dir into an opaque
/// `SpawnedLocalProcess` so GPUI never touches `Child`, `ProcessJobObject`, or `std::fs`.
pub fn spawn_managed_muse_process(
    bin: &MuseInferenceBinary,
    opts: &MuseInferenceLaunchOptions,
    data_dir: &Path,
    cancel: &AtomicBool,
) -> Result<(SpawnedLocalProcess, MuseSpawnMeta), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Cancelled before launch.".into());
    }
    let spawned = spawn_managed_muse_inference(bin, opts, data_dir)?;
    let proc = SpawnedLocalProcess::new(spawned.child, Some(spawned.tmp_dir));
    if cancel.load(Ordering::Acquire) {
        drop(proc);
        return Err("Cancelled before launch.".into());
    }
    let meta = MuseSpawnMeta {
        pid: proc.pid(),
        port: spawned.port,
        base_url: spawned.base_url,
        model_label: spawned.model_label,
        export_has_vision: spawned.export_has_vision,
    };
    Ok((proc, meta))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use macos_mlx::{
    DetectedMlxBinary, ManagedMlxKind, MlxDetectionReport, detect_mlx_binaries_readonly,
    spawn_managed_mlx_process,
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod macos_mlx {
    use super::SpawnedLocalProcess;
    use crate::LocalSpeculativeStrategy;
    use crate::domains::runtime_packs::is_safe_rel_path;
    use cloak_core::app_platform::read_bounded_json;
    use cloak_core::models::detect_system_memory_gib;
    use cloak_core::sidecar_integrity::locate_bundled_manifest;
    use cloak_core::state::constant_time_eq;
    use cloak_core::storage::{
        make_owner_only_dir, reject_symlink_path, spawn_managed_child, user_home_dir,
    };
    use cloak_core::trust_bundle::sha256_file_hex;
    use serde::Deserialize;
    use std::collections::BTreeSet;
    use std::fs;
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
    const HOMEBREW_CELLAR: &str = "/opt/homebrew/Cellar";

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
    pub enum ManagedMlxKind {
        #[default]
        MlxServe,
        Omlx,
    }

    impl ManagedMlxKind {
        pub const fn label(self) -> &'static str {
            match self {
                Self::MlxServe => "mlx-serve",
                Self::Omlx => "oMLX",
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct DetectedMlxBinary {
        pub kind: ManagedMlxKind,
        pub path: PathBuf,
        pub source_label: String,
        pub pin_error: Option<String>,
        /// Verified `(bin_sha256, metallib_path, metallib_sha256)` when manifest-pinned.
        pub pinned: Option<(String, PathBuf, String)>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct MlxDetectionReport {
        pub binaries: Vec<DetectedMlxBinary>,
        pub skipped_symlinks: Vec<String>,
    }

    #[derive(Debug, Deserialize)]
    struct MiniManifest {
        #[serde(default)]
        pins: Vec<MiniPin>,
    }

    #[derive(Debug, Deserialize)]
    struct MiniPin {
        part: String,
        path: String,
        sha256: String,
    }

    fn resolve_exec(path: &Path, allow_cellar: bool) -> Result<Option<(PathBuf, bool)>, bool> {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Ok(None);
        };
        let (target, via_cellar) = if meta.file_type().is_symlink() {
            if !allow_cellar {
                return Err(true);
            }
            let cellar = fs::canonicalize(HOMEBREW_CELLAR).map_err(|_| true)?;
            let resolved = fs::canonicalize(path).map_err(|_| true)?;
            if !resolved.starts_with(&cellar) || resolved == cellar {
                return Err(true);
            }
            (resolved, true)
        } else {
            (path.to_owned(), false)
        };
        let Ok(tmeta) = fs::symlink_metadata(&target) else {
            return Ok(None);
        };
        if tmeta.file_type().is_symlink() || reject_symlink_path(&target).is_err() {
            return Err(true);
        }
        let mode = tmeta.permissions().mode();
        let ok = tmeta.file_type().is_file() && (mode & 0o111) != 0 && (mode & 0o002) == 0;
        Ok(ok.then_some((target, via_cellar)))
    }

    fn verify_pin(path: &Path, expected_hex: &str, label: &str) -> Result<(), String> {
        reject_symlink_path(path).map_err(|_| format!("{label} must not traverse symlinks."))?;
        let meta =
            fs::symlink_metadata(path).map_err(|_| format!("{label} is missing or unreadable."))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(format!("{label} must be a regular non-symlink file."));
        }
        let actual = sha256_file_hex(path)
            .map_err(|_| format!("Could not compute SHA-256 for {label}."))?
            .trim()
            .to_ascii_lowercase();
        let exp = expected_hex.trim().to_ascii_lowercase();
        if !constant_time_eq(actual.as_bytes(), exp.as_bytes()) {
            return Err(format!(
                "{label} SHA-256 mismatch against bundled manifest."
            ));
        }
        Ok(())
    }

    fn check_pin_digest(raw: &str, part: &str) -> Result<String, String> {
        let clean = raw.trim().to_ascii_lowercase();
        if clean.len() == 64 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(clean)
        } else {
            Err(format!(
                "Bundled manifest {part} pin has an invalid SHA-256."
            ))
        }
    }

    impl DetectedMlxBinary {
        fn candidate(kind: ManagedMlxKind, path: PathBuf, source: &str) -> Self {
            Self {
                kind,
                path,
                source_label: source.into(),
                pin_error: None,
                pinned: None,
            }
        }

        fn verify_pinned_pair(
            &mut self,
            bin: &MiniPin,
            lib: Option<&MiniPin>,
            root: &Path,
        ) -> Result<(), String> {
            let bin_sha = check_pin_digest(&bin.sha256, "mlx_serve_bin")?;
            verify_pin(&self.path, &bin_sha, "mlx-serve")?;
            let lib = lib.ok_or("Bundled manifest is missing a valid mlx_serve_metallib pin.")?;
            let lib_sha = check_pin_digest(&lib.sha256, "mlx_serve_metallib")?;
            let lib_path = root.join(&lib.path);
            verify_pin(&lib_path, &lib_sha, "mlx.metallib")?;
            self.pinned = Some((bin_sha, lib_path, lib_sha));
            self.source_label.push_str(" (SHA-256 verified)");
            Ok(())
        }
    }

    fn inspect_manifest_mlx(
        data_dir: &Path,
        mp: &Path,
        seen: &mut BTreeSet<ManagedMlxKind>,
        report: &mut MlxDetectionReport,
    ) -> bool {
        let bundle_dir = mp.parent();
        let doc = if reject_symlink_path(mp).is_err() {
            Err("Bundled manifest.json is a symlink and was refused.")
        } else {
            match read_bounded_json::<MiniManifest>(mp, MAX_MANIFEST_BYTES) {
                Ok(Some(doc)) => Ok(doc),
                _ => {
                    Err("Bundled manifest.json could not be parsed; refusing unverified mlx-serve.")
                }
            }
        };
        let doc = match doc {
            Ok(d) => d,
            Err(err) => {
                seen.insert(ManagedMlxKind::MlxServe);
                let found = bundle_dir
                    .map(|d| d.join("mlx_serve/mlx-serve"))
                    .filter(|p| p.exists())
                    .unwrap_or_else(|| data_dir.join("runtime-packs/mlx_serve/mlx-serve"));
                let mut bin = DetectedMlxBinary::candidate(
                    ManagedMlxKind::MlxServe,
                    found,
                    "Cloak runtime pack",
                );
                bin.pin_error = Some(err.into());
                report.binaries.push(bin);
                return true;
            }
        };
        let pin = |part| {
            doc.pins
                .iter()
                .find(|p| p.part == part && is_safe_rel_path(&p.path))
        };
        let Some(bin_pin) = pin("mlx_serve_bin") else {
            return false;
        };
        let lib_pin = pin("mlx_serve_metallib");
        let installed = data_dir.join("runtime-packs");
        let roots = bundle_dir
            .map(|r| (r, "Bundled Cloak runtime"))
            .into_iter()
            .chain([(installed.as_path(), "Cloak runtime pack")]);
        for (root, source) in roots {
            let p = root.join(&bin_pin.path);
            let mut bin = DetectedMlxBinary::candidate(ManagedMlxKind::MlxServe, p, source);
            bin.pin_error = match resolve_exec(&bin.path, false) {
                Ok(Some(_)) => bin.verify_pinned_pair(bin_pin, lib_pin, root).err(),
                Err(true) => {
                    report.skipped_symlinks.push(bin.path.display().to_string());
                    Some("Pinned mlx-serve binary is a symlink and was refused.".into())
                }
                Ok(None) | Err(false) => continue,
            };
            seen.insert(ManagedMlxKind::MlxServe);
            report.binaries.push(bin);
            break;
        }
        true
    }

    pub fn detect_mlx_binaries_readonly(data_dir: &Path) -> MlxDetectionReport {
        let mut report = MlxDetectionReport::default();
        let mut seen = BTreeSet::new();
        let blocked_unpinned = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
            .is_some_and(|mp| inspect_manifest_mlx(data_dir, &mp, &mut seen, &mut report));
        let runtimes = [
            (ManagedMlxKind::MlxServe, "mlx_serve", "mlx-serve"),
            (ManagedMlxKind::Omlx, "omlx", "omlx"),
        ];
        let mut cands = Vec::new();
        let mut add = |k, p: PathBuf, src: &'static str, cellar| cands.push((k, p, src, cellar));
        for (kind, pack, bin) in runtimes {
            if kind != ManagedMlxKind::MlxServe || !blocked_unpinned {
                add(
                    kind,
                    data_dir.join("runtime-packs").join(pack).join(bin),
                    "Cloak runtime pack (unpinned)",
                    false,
                );
                add(
                    kind,
                    data_dir.join("runtimes").join(bin),
                    "Cloak runtimes dir",
                    false,
                );
            }
            add(
                kind,
                Path::new("/opt/homebrew/bin").join(bin),
                "Homebrew",
                true,
            );
            add(
                kind,
                Path::new("/usr/local/bin").join(bin),
                "System (/usr/local/bin)",
                false,
            );
        }
        if let Some(home) = user_home_dir() {
            for (kind, _, bin) in runtimes {
                add(
                    kind,
                    home.join(".local/bin").join(bin),
                    "~/.local/bin",
                    false,
                );
                if kind == ManagedMlxKind::MlxServe {
                    add(
                        kind,
                        home.join(".cargo/bin").join(bin),
                        "~/.cargo/bin",
                        false,
                    );
                }
            }
        }
        for (kind, path, src, allow_cellar) in cands {
            if seen.contains(&kind) {
                continue;
            }
            match resolve_exec(&path, allow_cellar) {
                Ok(Some((p, cellar))) => {
                    seen.insert(kind);
                    let lbl = if cellar { "Homebrew (Cellar)" } else { src };
                    report
                        .binaries
                        .push(DetectedMlxBinary::candidate(kind, p, lbl));
                }
                Err(true) => report.skipped_symlinks.push(path.display().to_string()),
                Ok(None) | Err(false) => {}
            }
        }
        report
    }

    fn safe_seatbelt_path(path: &Path) -> Result<String, String> {
        let resolved = fs::canonicalize(path)
            .map_err(|e| format!("Could not resolve path {}: {e}", path.display()))?;
        let s = resolved.to_str().ok_or("Path contains invalid UTF-8.")?;
        let bad = s
            .bytes()
            .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | b'(' | b')'));
        if !s.starts_with('/') || s.starts_with('-') || bad {
            return Err(format!("Refusing unsafe path: {s}"));
        }
        Ok(s.to_owned())
    }

    fn build_seatbelt_policy(
        pack: &str,
        model: &str,
        tmp: &str,
        home: &str,
        data: &str,
        port: u16,
    ) -> String {
        let mut blocked: Vec<String> = [
            "Library/Application Support/Regents Cloak",
            ".ssh",
            "Library/Keychains",
            ".aws",
            ".gnupg",
            ".kube",
            ".netrc",
        ]
        .map(|rel| format!("{home}/{rel}"))
        .into();
        if !blocked.iter().any(|b| b == data) {
            blocked.push(data.to_owned());
        }
        let denies: String = blocked
            .iter()
            .map(|s| format!("(deny file-read* (subpath \"{s}\"))"))
            .collect();
        format!(
            "(version 1)(allow default)(deny network*)\
             (allow network-bind (local tcp \"localhost:{port}\"))\
             (allow network-inbound (local tcp \"localhost:{port}\"))\
             (allow network-outbound (remote tcp \"localhost:{port}\"))\
             (deny file-write*)(allow file-write* (literal \"/dev/null\") (subpath \"{tmp}\"))\
             {denies}(allow file-read* (subpath \"{pack}\") (subpath \"{model}\") (subpath \"{tmp}\"))"
        )
    }

    pub fn spawn_managed_mlx_process(
        bin: &DetectedMlxBinary,
        model_path: &Path,
        strategy: LocalSpeculativeStrategy,
        data_dir: &Path,
        cancel: &AtomicBool,
    ) -> Result<(SpawnedLocalProcess, u16), String> {
        if cancel.load(Ordering::Acquire) {
            return Err("Cancelled before launch.".into());
        }
        let lbl = bin.kind.label();
        if let Some(err) = &bin.pin_error {
            return Err(format!("Refusing to launch {lbl}: {err}"));
        }
        let sandbox = Path::new("/usr/bin/sandbox-exec");
        if reject_symlink_path(sandbox).is_err() || !sandbox.is_file() {
            return Err("/usr/bin/sandbox-exec is required for Seatbelt confinement.".into());
        }
        if !matches!(resolve_exec(&bin.path, false), Ok(Some(_))) {
            return Err(format!(
                "{lbl} binary is missing, not executable, world-writable, or a symlink."
            ));
        }
        if let Some((bin_sha, lib_path, lib_sha)) = &bin.pinned {
            verify_pin(&bin.path, bin_sha, lbl)
                .and_then(|()| verify_pin(lib_path, lib_sha, "mlx.metallib"))
                .map_err(|e| format!("Refusing to launch {lbl}: {e}"))?;
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Cancelled before launch.".into());
        }
        let packs = data_dir.join("runtime-packs");
        let sub = match bin.kind {
            ManagedMlxKind::MlxServe => "mlx_serve",
            ManagedMlxKind::Omlx => "omlx",
        };
        let run_root = packs.join(sub);
        let run_lbl = format!("runtime-packs/{sub} directory");
        for (p, name) in [
            (model_path, "MLX model folder"),
            (data_dir, "Cloak data directory"),
            (packs.as_path(), "runtime-packs directory"),
            (run_root.as_path(), run_lbl.as_str()),
        ] {
            reject_symlink_path(p).map_err(|_| format!("Refusing symlink {name}."))?;
        }
        if !model_path.is_dir() {
            return Err("Select an existing local MLX model directory before starting.".into());
        }
        let tmp_dir = run_root.join(format!(".run-{}", &uuid::Uuid::new_v4().to_string()[..8]));
        make_owner_only_dir(&tmp_dir)
            .map_err(|e| format!("Could not create isolated runtime temp dir: {e}"))?;

        let cleanup = |msg: String| {
            let _ = fs::remove_dir_all(&tmp_dir);
            msg
        };
        let port = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .and_then(|l| l.local_addr())
            .ok()
            .map(|a| a.port())
            .filter(|&p| p > 0)
            .ok_or_else(|| cleanup("Could not reserve an ephemeral 127.0.0.1 port.".into()))?;
        let canon = |p: &Path| safe_seatbelt_path(p).map_err(cleanup);
        let bin_c = canon(&bin.path)?;
        let pack_c = canon(bin.path.parent().unwrap_or(data_dir))?;
        let model_c = canon(model_path)?;
        let tmp_c = canon(&tmp_dir)?;
        let data_c = canon(data_dir)?;
        let home_dir = user_home_dir()
            .ok_or_else(|| cleanup("Could not resolve user home for Seatbelt.".into()))?;
        let home_c = canon(&home_dir)?;
        let ram = detect_system_memory_gib().unwrap_or(16);
        let ceiling = ((ram as f64) * 0.75).round().clamp(4.0, 4096.0) as u32;
        let model_args = match bin.kind {
            ManagedMlxKind::MlxServe => ["--serve", "--model"],
            ManagedMlxKind::Omlx => ["serve", "--model-dir"],
        };
        let policy = build_seatbelt_policy(&pack_c, &model_c, &tmp_c, &home_c, &data_c, port);
        let port_s = port.to_string();
        let ceil_s = ceiling.to_string();
        let mut cmd = Command::new(sandbox);
        cmd.args(["-p", &policy, &bin_c]).args(model_args).args([
            model_c.as_str(),
            "--host",
            "127.0.0.1",
            "--port",
            &port_s,
        ]);
        if bin.kind == ManagedMlxKind::MlxServe {
            cmd.args([
                "--strict-model-ids",
                "--gpu-ceiling-gib",
                &ceil_s,
                "--max-resident-models",
                "1",
                "--log-file",
                "off",
                "--shutdown-persist-secs",
                "0",
            ]);
            let config = model_path.join("config.json");
            if reject_symlink_path(&config).is_ok()
                && let Ok(Some(meta)) =
                    read_bounded_json::<serde_json::Value>(&config, MAX_MANIFEST_BYTES)
                && matches!(
                    meta["model_type"].as_str(),
                    Some("deepseek_v4" | "deepseek_v41")
                )
            {
                match strategy {
                    LocalSpeculativeStrategy::DflashMtp => {
                        cmd.arg("--dspark");
                    }
                    LocalSpeculativeStrategy::Off => {
                        cmd.arg("--no-mtp");
                    }
                    LocalSpeculativeStrategy::ExternalDraft => {}
                }
            }
        } else {
            // A private temporary home alone still lets long prompts fill the disk during a run.
            cmd.arg("--no-cache");
        }
        cmd.env_clear()
            .envs([
                ("HOME", tmp_c.as_str()),
                ("TMPDIR", tmp_c.as_str()),
                ("PATH", "/usr/bin:/bin"),
                ("HF_HUB_OFFLINE", "1"),
                ("TRANSFORMERS_OFFLINE", "1"),
                ("NO_PROXY", "127.0.0.1,::1"),
                ("no_proxy", "127.0.0.1,::1"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child =
            spawn_managed_child(cmd).map_err(|e| cleanup(format!("Failed to spawn {lbl}: {e}")))?;
        let proc = SpawnedLocalProcess::new(child, Some(tmp_dir));
        if cancel.load(Ordering::Acquire) {
            drop(proc);
            return Err("Cancelled before launch.".into());
        }
        Ok((proc, port))
    }
}
