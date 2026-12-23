//! Managed native engines. Verify each pack, isolate the process and clean up its session on Stop.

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

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub use managed::{
    DetectedMlxBinary, ManagedMlxKind, MlxDetectionReport, detect_mlx_binaries_readonly,
    spawn_managed_mlx_process,
};

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
mod managed {
    use super::SpawnedLocalProcess;
    use crate::LocalSpeculativeStrategy;
    use crate::domains::runtime_packs::{find_spec, is_safe_rel_path, published_archive};
    use cloak_core::app_platform::read_bounded_json;
    #[cfg(target_os = "macos")]
    use cloak_core::models::detect_system_memory_gib;
    use cloak_core::sidecar_integrity::locate_bundled_manifest;
    use cloak_core::sidecar_integrity::runtime_pack::RuntimeManifestDoc;
    use cloak_core::state::constant_time_eq;
    use cloak_core::storage::{
        make_owner_only_dir, reject_symlink_path, spawn_managed_child, user_home_dir,
    };
    use cloak_core::trust_bundle::sha256_file_hex;
    use std::collections::BTreeSet;
    use std::fs;
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};

    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
    const HOMEBREW_CELLAR: &str = "/opt/homebrew/Cellar";

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
    pub enum ManagedMlxKind {
        #[cfg_attr(target_os = "macos", default)]
        MlxServe,
        Omlx,
        #[cfg_attr(target_os = "linux", default)]
        TensorFold,
    }

    impl ManagedMlxKind {
        pub const fn supported_here(self) -> bool {
            cfg!(target_os = "macos") || matches!(self, Self::TensorFold)
        }

        pub const fn label(self) -> &'static str {
            match self {
                Self::MlxServe => "mlx-serve",
                Self::Omlx => "oMLX",
                Self::TensorFold => "TensorFold",
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct DetectedMlxBinary {
        pub kind: ManagedMlxKind,
        pub path: PathBuf,
        pub source_label: String,
        pub pin_error: Option<String>,
        /// Only the service can bind a managed engine to files from the bundled manifest.
        pins: Vec<(PathBuf, String)>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct MlxDetectionReport {
        pub binaries: Vec<DetectedMlxBinary>,
        pub skipped_symlinks: Vec<String>,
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

    impl DetectedMlxBinary {
        fn candidate(kind: ManagedMlxKind, path: PathBuf, source: &str) -> Self {
            Self {
                kind,
                path,
                source_label: source.into(),
                pin_error: None,
                pins: Vec::new(),
            }
        }

        fn check_pins(&self) -> Result<(), String> {
            for (path, digest) in &self.pins {
                verify_pin(path, digest, self.kind.label())?;
            }
            Ok(())
        }

        fn bind_pack(&mut self, doc: &RuntimeManifestDoc, root: &Path) -> Result<(), String> {
            let (pack, exe, companion) = match self.kind {
                ManagedMlxKind::MlxServe => ("mlx_serve", "mlx_serve_bin", "mlx_serve_metallib"),
                ManagedMlxKind::TensorFold => {
                    ("tensorfold", "tensorfold_native", "tensorfold_libtfgrammar")
                }
                ManagedMlxKind::Omlx => return Err("oMLX is installed separately.".into()),
            };
            let spec = find_spec(pack).ok_or("This runtime is unavailable on this platform.")?;
            // Older bundles shipped mlx-serve and its Metal library as two individual pins.
            let pins = if self.kind == ManagedMlxKind::MlxServe
                && !doc.runtime_packs.iter().any(|p| p.id == pack)
            {
                doc.pins
                    .iter()
                    .filter(|p| p.part == exe || p.part == companion)
                    .cloned()
                    .collect()
            } else {
                published_archive(spec, Some(doc))?.1
            };
            if !pins
                .iter()
                .any(|p| p.part == exe && root.join(&p.path) == self.path)
                || !pins.iter().any(|p| p.part.starts_with(companion))
            {
                return Err(format!(
                    "Incomplete {} runtime manifest.",
                    self.kind.label()
                ));
            }
            for pin in pins {
                if !is_safe_rel_path(&pin.path) || pin.sha256.len() != 64 {
                    return Err("Invalid runtime file in the bundled manifest.".into());
                }
                self.pins.push((root.join(pin.path), pin.sha256));
            }
            self.check_pins()?;
            self.source_label.push_str(" (verified)");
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
            match read_bounded_json::<RuntimeManifestDoc>(mp, MAX_MANIFEST_BYTES) {
                Ok(Some(doc)) => Ok(doc),
                _ => Err("Cloak couldn’t read its runtime manifest."),
            }
        };
        let doc = match doc {
            Ok(d) => d,
            Err(err) => {
                for (kind, rel) in [
                    (ManagedMlxKind::MlxServe, "mlx_serve/mlx-serve"),
                    (
                        ManagedMlxKind::TensorFold,
                        "tensorfold/bin/tensorfold-native",
                    ),
                ] {
                    if !kind.supported_here() {
                        continue;
                    }
                    seen.insert(kind);
                    let found = bundle_dir
                        .map(|d| d.join(rel))
                        .filter(|p| p.exists())
                        .unwrap_or_else(|| data_dir.join("runtime-packs").join(rel));
                    let mut bin = DetectedMlxBinary::candidate(kind, found, "Cloak runtime pack");
                    bin.pin_error = Some(err.into());
                    report.binaries.push(bin);
                }
                return true;
            }
        };
        let pin = |part| {
            doc.pins
                .iter()
                .find(|p| p.part == part && is_safe_rel_path(&p.path))
        };
        let installed = data_dir.join("runtime-packs");
        for (kind, exe) in [
            (ManagedMlxKind::TensorFold, "tensorfold_native"),
            (ManagedMlxKind::MlxServe, "mlx_serve_bin"),
        ] {
            if !kind.supported_here() {
                continue;
            }
            let Some(bin_pin) = pin(exe) else { continue };
            let roots = bundle_dir
                .map(|r| (r, "Bundled Cloak runtime"))
                .into_iter()
                .chain([(installed.as_path(), "Cloak runtime pack")]);
            for (root, source) in roots {
                let mut bin = DetectedMlxBinary::candidate(kind, root.join(&bin_pin.path), source);
                bin.pin_error = match resolve_exec(&bin.path, false) {
                    Ok(Some(_)) => bin.bind_pack(&doc, root).err(),
                    Err(true) => {
                        report.skipped_symlinks.push(bin.path.display().to_string());
                        Some(format!("{} must not be a symbolic link.", kind.label()))
                    }
                    Ok(None) | Err(false) => continue,
                };
                seen.insert(kind);
                report.binaries.push(bin);
                break;
            }
        }
        pin("mlx_serve_bin").is_some()
    }

    pub fn detect_mlx_binaries_readonly(data_dir: &Path) -> MlxDetectionReport {
        let mut report = MlxDetectionReport::default();
        let mut seen = BTreeSet::new();
        let blocked_unpinned = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
            .is_some_and(|mp| inspect_manifest_mlx(data_dir, &mp, &mut seen, &mut report));
        if !ManagedMlxKind::MlxServe.supported_here() {
            return report;
        }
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

    fn runtime_path(path: &Path) -> Result<String, String> {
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

    #[cfg(target_os = "macos")]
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

    fn tensorfold_args(model: &str, port: u16, key: &Path) -> Vec<String> {
        vec![
            "serve".into(),
            model.into(),
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            port.to_string(),
            "--api-key-file".into(),
            key.display().to_string(),
            "--require-api-key".into(),
            "--confidential".into(),
        ]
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
        #[cfg(target_os = "linux")]
        let _ = strategy;
        let lbl = bin.kind.label();
        if let Some(err) = &bin.pin_error {
            return Err(format!("Refusing to launch {lbl}: {err}"));
        }
        if !matches!(resolve_exec(&bin.path, false), Ok(Some(_))) {
            return Err(format!(
                "{lbl} binary is missing, not executable, world-writable, or a symlink."
            ));
        }
        bin.check_pins()
            .map_err(|e| format!("Refusing to launch {lbl}: {e}"))?;
        if cancel.load(Ordering::Acquire) {
            return Err("Cancelled before launch.".into());
        }
        let packs = data_dir.join("runtime-packs");
        let sub = match bin.kind {
            ManagedMlxKind::MlxServe => "mlx_serve",
            ManagedMlxKind::Omlx => "omlx",
            ManagedMlxKind::TensorFold => "tensorfold",
        };
        let run_root = data_dir.join("runtime-sessions").join(sub);
        let run_lbl = format!("{sub} session folder");
        for (p, name) in [
            (model_path, "model folder"),
            (data_dir, "Cloak data directory"),
            (packs.as_path(), "runtime-packs directory"),
            (run_root.as_path(), run_lbl.as_str()),
        ] {
            reject_symlink_path(p).map_err(|_| format!("Refusing symlink {name}."))?;
        }
        if !model_path.is_dir() {
            return Err("Choose a local model folder first.".into());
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
        let canon = |p: &Path| runtime_path(p).map_err(cleanup);
        let bin_c = canon(&bin.path)?;
        let tf = bin.kind == ManagedMlxKind::TensorFold;
        // The verified executable may live in the app bundle or in a downloaded pack.
        let parent = bin.path.parent();
        let root = if tf {
            parent.and_then(Path::parent)
        } else {
            parent
        }
        .ok_or_else(|| cleanup(format!("Missing {lbl} runtime directory.")))?;
        let pack_c = canon(root)?;
        let model_c = canon(model_path)?;
        let tmp_c = canon(&tmp_dir)?;
        let key_path = Path::new(&tmp_c).join("inference.key");
        let client = if tf {
            Some(std::sync::Arc::new(
                cloak_door::LocalLoopbackClient::for_tensorfold(port, &key_path)
                    .map_err(cleanup)?,
            ))
        } else {
            None
        };

        #[cfg(target_os = "macos")]
        let mut cmd = {
            let sandbox = Path::new("/usr/bin/sandbox-exec");
            if reject_symlink_path(sandbox).is_err() || !sandbox.is_file() {
                return Err(cleanup("The macOS app sandbox is unavailable.".into()));
            }
            let data_c = canon(data_dir)?;
            let home_dir = user_home_dir()
                .ok_or_else(|| cleanup("Could not resolve user home for Seatbelt.".into()))?;
            let home_c = canon(&home_dir)?;
            let ram = detect_system_memory_gib().unwrap_or(16);
            let ceiling = ((ram as f64) * 0.75).round().clamp(4.0, 4096.0) as u32;
            let policy = build_seatbelt_policy(&pack_c, &model_c, &tmp_c, &home_c, &data_c, port);
            let port_s = port.to_string();
            let ceil_s = ceiling.to_string();
            let mut cmd = std::process::Command::new(sandbox);
            cmd.args(["-p", &policy, &bin_c]);
            if tf {
                cmd.args(tensorfold_args(&model_c, port, &key_path));
            } else {
                let model_args = if bin.kind == ManagedMlxKind::MlxServe {
                    ["--serve", "--model"]
                } else {
                    ["serve", "--model-dir"]
                };
                cmd.args(model_args).args([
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
            }
            cmd
        };
        #[cfg(target_os = "linux")]
        let mut cmd = {
            use cloak_core::linux_sandbox::{LinuxSandboxPolicy, wrap_command_with_bwrap};
            if !tf {
                return Err(cleanup("Choose the Linux TensorFold runtime.".into()));
            }
            let policy = LinuxSandboxPolicy::local_inference_worker(
                &pack_c,
                &model_c,
                Some(PathBuf::from(&tmp_c)),
            );
            // Bubblewrap clears the parent environment. Set offline mode inside the sandbox.
            let mut args = vec![
                "HF_HUB_OFFLINE=1".into(),
                "TRANSFORMERS_OFFLINE=1".into(),
                format!("LD_LIBRARY_PATH={pack_c}/lib"),
                bin_c,
            ];
            args.extend(tensorfold_args(&model_c, port, &key_path));
            wrap_command_with_bwrap(&policy, Path::new("/usr/bin/env"), &args)
                .map_err(|e| cleanup(format!("Could not start the isolated model: {e}")))?
        };
        cmd.current_dir(&tmp_dir)
            .env_clear()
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
        let mut proc = SpawnedLocalProcess::new(child, Some(tmp_dir));
        proc.client = client;
        if cancel.load(Ordering::Acquire) {
            drop(proc);
            return Err("Cancelled before launch.".into());
        }
        Ok((proc, port))
    }
}
