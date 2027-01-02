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
    all(windows, target_arch = "x86_64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub use managed::{
    DetectedMlxBinary, ManagedMlxKind, MlxDetectionReport, MlxOptions,
    detect_mlx_binaries_readonly, spawn_managed_mlx_process,
};

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
mod managed {
    use crate::LocalSpeculativeStrategy;
    #[cfg(target_os = "macos")]
    use crate::domains::local_runtime::engines::host_ram_gib;
    use crate::domains::local_runtime::engines::{ErrCtx, estimate_model_ram_bytes};
    use crate::domains::local_runtime::{ManagedEngineClient, SpawnedLocalProcess, model_id};
    use crate::domains::runtime_packs::{find_spec, is_safe_rel_path, published_archive};
    use cloak_core::app_platform::read_bounded_json;
    use cloak_core::sidecar_integrity::{
        locate_bundled_manifest, runtime_pack::RuntimeManifestDoc,
    };
    use cloak_core::state::constant_time_eq;
    use cloak_core::storage::{
        make_owner_only_dir, reject_symlink_path, spawn_managed_child, user_home_dir,
    };
    use cloak_core::trust_bundle::{sha256_file_hex, sha256_hex};
    use std::collections::BTreeSet;
    use std::fs;
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, Weak};

    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
    const HOMEBREW_CELLAR: &str = "/opt/homebrew/Cellar";

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
    pub enum ManagedMlxKind {
        #[cfg_attr(not(target_os = "linux"), default)]
        MlxServe,
        Omlx,
        #[cfg_attr(target_os = "linux", default)]
        TensorFold,
    }

    impl ManagedMlxKind {
        pub const fn supported_here(self) -> bool {
            match self {
                Self::MlxServe => true,
                Self::TensorFold => !cfg!(windows),
                Self::Omlx => cfg!(target_os = "macos"),
            }
        }

        pub const fn label(self) -> &'static str {
            match self {
                Self::MlxServe => "mlx-serve",
                Self::Omlx => "oMLX",
                Self::TensorFold => "TensorFold",
            }
        }

        pub const fn pack_id(self) -> &'static str {
            match self {
                Self::MlxServe => "mlx_serve",
                Self::Omlx => "omlx",
                Self::TensorFold => "tensorfold",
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
        provenance_digest: Option<String>,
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
        #[cfg(unix)]
        let ok = {
            let mode = tmeta.permissions().mode();
            tmeta.is_file() && (mode & 0o111) != 0 && (mode & 0o002) == 0
        };
        #[cfg(windows)]
        let ok = tmeta.is_file()
            && target
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("exe"));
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
                provenance_digest: None,
            }
        }

        pub fn provenance_digest(&self) -> Option<&str> {
            self.provenance_digest.as_deref()
        }

        pub fn same_provenance(&self, other: &Self) -> bool {
            self.pin_error.is_none()
                && other.pin_error.is_none()
                && self.kind == other.kind
                && self.path == other.path
                && self.provenance_digest.is_some()
                && self.provenance_digest == other.provenance_digest
        }

        fn check_pins(&self) -> Result<(), String> {
            let lbl = self.kind.label();
            if self.pins.is_empty() {
                return self
                    .provenance_digest
                    .as_deref()
                    .map_or(Ok(()), |d| verify_pin(&self.path, d, lbl));
            }
            self.pins
                .iter()
                .try_for_each(|(p, d)| verify_pin(p, d, lbl))
        }

        fn bind_pack(&mut self, doc: &RuntimeManifestDoc, root: &Path) -> Result<(), String> {
            let (exe, companion) = match self.kind {
                ManagedMlxKind::MlxServe if cfg!(target_os = "macos") => {
                    ("mlx_serve_bin", "mlx_serve_metallib")
                }
                ManagedMlxKind::MlxServe => ("mlx_serve_bin", "mlx_serve_libmlx"),
                ManagedMlxKind::TensorFold => ("tensorfold_native", "tensorfold_libtfgrammar"),
                ManagedMlxKind::Omlx => return Err("oMLX is installed separately.".into()),
            };
            let pack = self.kind.pack_id();
            let spec = find_spec(pack).ok_or("This runtime is unavailable on this platform.")?;
            // Older bundles shipped mlx-serve and its Metal library as two individual pins.
            let pins = if cfg!(target_os = "macos")
                && self.kind == ManagedMlxKind::MlxServe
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
            self.pins.sort();
            self.check_pins()?;
            let digest_input: String = self
                .pins
                .iter()
                .map(|(p, d)| format!("{}\0{}\n", p.display(), d.trim().to_ascii_lowercase()))
                .collect();
            self.provenance_digest = Some(sha256_hex(digest_input.as_bytes()));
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
        let doc = match reject_symlink_path(mp)
            .map_err(|_| "Bundled manifest.json is a symlink and was refused.")
            .and_then(|()| {
                read_bounded_json::<RuntimeManifestDoc>(mp, MAX_MANIFEST_BYTES)
                    .ok()
                    .flatten()
                    .ok_or("Cloak couldn’t read its runtime manifest.")
            }) {
            Ok(d) => d,
            Err(err) => {
                for (kind, rel) in [
                    (ManagedMlxKind::MlxServe, "mlx_serve/mlx-serve"),
                    (
                        ManagedMlxKind::TensorFold,
                        "tensorfold/bin/tensorfold-native",
                    ),
                ]
                .into_iter()
                .filter(|(k, _)| k.supported_here())
                {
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
        ]
        .into_iter()
        .filter(|(k, _)| k.supported_here())
        {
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
        if !cfg!(target_os = "macos") {
            return report;
        }
        let home = user_home_dir();
        let (packs, runtimes) = (data_dir.join("runtime-packs"), data_dir.join("runtimes"));
        for (kind, bin) in [
            (ManagedMlxKind::MlxServe, "mlx-serve"),
            (ManagedMlxKind::Omlx, "omlx"),
        ] {
            if seen.contains(&kind) {
                continue;
            }
            let mut cands = Vec::new();
            let mut push = |p: PathBuf, src: &'static str, cellar| cands.push((p, src, cellar));
            if kind != ManagedMlxKind::MlxServe || !blocked_unpinned {
                push(
                    packs.join(kind.pack_id()).join(bin),
                    "Cloak runtime pack (unpinned)",
                    false,
                );
                push(runtimes.join(bin), "Cloak runtimes dir", false);
            }
            push(Path::new("/opt/homebrew/bin").join(bin), "Homebrew", true);
            push(
                Path::new("/usr/local/bin").join(bin),
                "System (/usr/local/bin)",
                false,
            );
            if let Some(h) = home.as_deref() {
                push(h.join(".local/bin").join(bin), "~/.local/bin", false);
                if kind == ManagedMlxKind::MlxServe {
                    push(h.join(".cargo/bin").join(bin), "~/.cargo/bin", false);
                }
            }
            for (path, src, allow_cellar) in cands {
                match resolve_exec(&path, allow_cellar) {
                    Ok(Some((p, cellar))) => {
                        let lbl = if cellar { "Homebrew (Cellar)" } else { src };
                        let mut found = DetectedMlxBinary::candidate(kind, p, lbl);
                        found.provenance_digest = sha256_file_hex(&found.path)
                            .ok()
                            .map(|d| d.trim().to_ascii_lowercase());
                        report.binaries.push(found);
                        break;
                    }
                    Err(true) => report.skipped_symlinks.push(path.display().to_string()),
                    Ok(None) | Err(false) => {}
                }
            }
        }
        report
    }

    fn runtime_path(path: &Path) -> Result<String, String> {
        let resolved = fs::canonicalize(path)
            .map_err(|e| format!("Could not resolve path {}: {e}", path.display()))?;
        let s = resolved.to_str().ok_or("Path contains invalid UTF-8.")?;
        #[cfg(windows)]
        let s = s.strip_prefix(r"\\?\").unwrap_or(s);
        #[cfg(windows)]
        let valid = matches!(Path::new(s).components().next(), Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
            && Path::new(s).is_absolute()
            && !s.chars().any(char::is_control);
        #[cfg(unix)]
        let bad = s
            .bytes()
            .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | b'(' | b')'));
        #[cfg(unix)]
        let valid = s.starts_with('/') && !bad;
        if !valid {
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
        let mut blocked: Vec<String> =
            "Library/Application Support/Regents Cloak|.ssh|Library/Keychains|.aws|.gnupg|.kube|.netrc"
                .split('|')
                .map(|rel| format!("{home}/{rel}"))
                .collect();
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

    #[derive(Clone, Debug, Default)]
    pub struct MlxOptions {
        pub stream_experts: bool,
        pub glp: Option<PathBuf>,
    }

    type ServedKey = (ManagedMlxKind, bool, Option<PathBuf>);
    type ServedClient = (
        Weak<cloak_door::LocalLoopbackClient>,
        u32,
        u64,
        Option<(ServedKey, String)>,
    );

    fn served_cache() -> std::sync::MutexGuard<'static, (u64, Vec<ServedClient>)> {
        static CACHE: OnceLock<Mutex<(u64, Vec<ServedClient>)>> = OnceLock::new();
        let mut c = CACHE
            .get_or_init(|| Mutex::new((0, Vec::new())))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        c.1.retain(|e| e.0.strong_count() > 0);
        c
    }

    impl ManagedEngineClient {
        pub async fn served_model(
            &self,
            kind: ManagedMlxKind,
            options: &MlxOptions,
        ) -> Result<String, String> {
            let client = self.0.upgrade().ok_or("The local engine stopped.")?;
            let key: ServedKey = (kind, options.stream_experts, options.glp.clone());
            let (pid, seq) = match served_cache()
                .1
                .iter()
                .find(|e| Weak::ptr_eq(&e.0, &self.0))
            {
                Some((_, _, _, Some((k, id)))) if k == &key => return Ok(id.clone()),
                Some(e) => (e.1, e.2),
                None => (0, 0),
            };
            let bytes =
                tokio::time::timeout(std::time::Duration::from_secs(5), client.fetch_models())
                    .await
                    .map_err(|_| "The local engine took too long to return its models.")?
                    .map_err(|_| "Could not confirm access to the local engine.")?;
            let models: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| "Could not read local models.")?;
            let rows = models["data"].as_array().ok_or("Missing local models.")?;
            let owner = match kind {
                ManagedMlxKind::MlxServe => "mlx-serve",
                ManagedMlxKind::TensorFold => "tensorfold",
                ManagedMlxKind::Omlx => return Err("Use the oMLX server connection.".into()),
            };
            let loaded = |r: &serde_json::Value| r["owned_by"] == owner && r["loaded"] != false;
            let base = rows
                .iter()
                .find(|r| loaded(r) && model_id(r).is_some_and(|id| !id.ends_with("+glp")))
                .ok_or("The engine did not report a loaded model.")?;
            if options.stream_experts && !base["stream_experts"].is_object() {
                return Err(
                    "This model does not offer expert streaming. Turn it off to load normally."
                        .into(),
                );
            }
            let id = model_id(base).ok_or("Missing local model name.")?;
            let resolved = if options.glp.is_none() {
                id.to_owned()
            } else {
                let variant = format!("{id}+glp");
                rows.iter()
                    .any(|r| loaded(r) && model_id(r) == Some(&variant))
                    .then_some(variant)
                    .ok_or(
                        "This model did not load the GLP vector. Choose a compatible file or clear it.",
                    )?
            };
            if Arc::strong_count(&client) <= 1 {
                return Err("The local engine stopped.".into());
            }
            let mut c = served_cache();
            let entry = Some((key, resolved.clone()));
            if let Some(e) =
                c.1.iter_mut()
                    .find(|e| Weak::ptr_eq(&e.0, &self.0) && e.1 == pid && e.2 == seq)
            {
                e.3 = entry;
            } else {
                c.1.push((self.0.clone(), pid, seq, entry));
            }
            Ok(resolved)
        }
    }

    impl MlxOptions {
        fn args(
            &self,
            model: &str,
            port: u16,
            tmp: &Path,
            strategy: LocalSpeculativeStrategy,
            governor_ceiling_gib: Option<u32>,
        ) -> Result<Vec<String>, String> {
            let mut args: Vec<String> = "--serve --host 127.0.0.1 --strict-model-ids \
                --max-resident-models 1 --log-file off --shutdown-persist-secs 0 \
                --api-key-strict --no-plugins"
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            args.extend([
                "--model".into(),
                model.into(),
                "--port".into(),
                port.to_string(),
            ]);
            #[cfg(unix)]
            args.extend([
                "--api-key-file".into(),
                tmp.join("inference.key").display().to_string(),
            ]);
            #[cfg(windows)]
            args.extend(["--api-key-env".into(), "CLOAK_MLX_SESSION".into()]);
            #[cfg(target_os = "macos")]
            {
                let base = ((host_ram_gib().saturating_mul(3) + 2) / 4).clamp(4, 4096) as u32;
                let ceiling = governor_ceiling_gib.map_or(base, |cap| base.min(cap.max(4)));
                args.extend(["--gpu-ceiling-gib".into(), ceiling.to_string()]);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = governor_ceiling_gib;

            let config = Path::new(model).join("config.json");
            if reject_symlink_path(&config).is_ok()
                && let Ok(Some(meta)) =
                    read_bounded_json::<serde_json::Value>(&config, MAX_MANIFEST_BYTES)
                && matches!(
                    meta["model_type"].as_str(),
                    Some("deepseek_v4" | "deepseek_v41")
                )
            {
                match strategy {
                    LocalSpeculativeStrategy::DflashMtp => args.push("--dspark".into()),
                    LocalSpeculativeStrategy::Off => args.push("--no-mtp".into()),
                    LocalSpeculativeStrategy::ExternalDraft => {}
                }
            }
            if self.stream_experts {
                let settings = tmp.join(".mlx-serve");
                let body = serde_json::json!({(model): {"stream_experts": true}});
                make_owner_only_dir(&settings)
                    .and_then(|_| fs::write(settings.join("model-settings.json"), body.to_string()))
                    .ctx("Could not set up expert streaming")?;
            }
            if let Some(path) = &self.glp {
                // The other engines never see the vector or its source folder. The
                // upstream GLP reader accepts at most 256 MiB and validates the model hook.
                reject_symlink_path(path).map_err(|_| "Choose the original GLP file.")?;
                if !fs::metadata(path)
                    .is_ok_and(|m| m.is_file() && (1..=256 << 20).contains(&m.len()))
                {
                    return Err("Choose a GLP vector up to 256 MB.".into());
                }
                let staged = tmp.join("vector.gguf");
                fs::copy(path, &staged).ctx("Could not read the GLP vector")?;
                args.extend(["--glp".into(), staged.display().to_string()]);
            }
            Ok(args)
        }
    }

    pub fn spawn_managed_mlx_process(
        bin: &DetectedMlxBinary,
        model_path: &Path,
        strategy: LocalSpeculativeStrategy,
        options: &MlxOptions,
        data_dir: &Path,
        cancel: &AtomicBool,
    ) -> Result<(SpawnedLocalProcess, u16), String> {
        let check_cancel = || {
            (!cancel.load(Ordering::Acquire))
                .then_some(())
                .ok_or_else(|| "Cancelled before launch.".to_owned())
        };
        check_cancel()?;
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
        check_cancel()?;
        let (packs, sub) = (data_dir.join("runtime-packs"), bin.kind.pack_id());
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
        let name = model_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("model");
        let mlx_model_id = format!("mlx:{sub}:{name}");
        let glp_b = options
            .glp
            .as_deref()
            .and_then(|p| fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        let est_b = estimate_model_ram_bytes(model_path, glp_b, 0)
            / if options.stream_experts { 3 } else { 1 };
        let mlx_lease =
            crate::domains::door_gateway::mlx_gov::acquire(data_dir, &mlx_model_id, est_b)?;
        let governor_ceiling = mlx_lease.as_ref().and_then(|(_, cap)| *cap);
        check_cancel()?;
        let tmp_dir = run_root.join(format!(".run-{}", &uuid::Uuid::new_v4().to_string()[..8]));
        make_owner_only_dir(&tmp_dir).ctx("Could not create isolated runtime temp dir")?;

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
        let root = if cfg!(target_os = "linux") && !tf {
            // The CUDA binary lives in zig-out/bin, with libraries at the pack root.
            parent.and_then(Path::parent).and_then(Path::parent)
        } else if tf {
            parent.and_then(Path::parent)
        } else {
            parent
        }
        .ok_or_else(|| cleanup(format!("Missing {lbl} runtime directory.")))?;
        let pack_c = canon(root)?;
        let model_c = canon(model_path)?;
        let tmp_c = canon(&tmp_dir)?;
        let mlx = bin.kind == ManagedMlxKind::MlxServe;
        let tmp = Path::new(&tmp_c);
        #[cfg(unix)]
        let port_s = port.to_string();
        #[cfg(unix)]
        let key_path = tmp.join("inference.key");
        #[cfg(unix)]
        let words = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let engine_args = match bin.kind {
            ManagedMlxKind::MlxServe => options
                .args(&model_c, port, tmp, strategy, governor_ceiling)
                .map_err(cleanup)?,
            #[cfg(unix)]
            ManagedMlxKind::TensorFold => {
                let mut a = words("serve --host 127.0.0.1 --require-api-key --confidential");
                a.insert(1, model_c.clone());
                a.extend([
                    "--port".into(),
                    port_s,
                    "--api-key-file".into(),
                    key_path.display().to_string(),
                ]);
                a
            }
            #[cfg(target_os = "macos")]
            ManagedMlxKind::Omlx => {
                let mut a = words("serve --host 127.0.0.1 --no-cache");
                a.extend([
                    "--model-dir".into(),
                    model_c.clone(),
                    "--port".into(),
                    port_s,
                ]);
                a
            }
            #[cfg(not(target_os = "macos"))]
            _ => return Err(cleanup(format!("{lbl} is unavailable on this device."))),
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
            let policy = build_seatbelt_policy(&pack_c, &model_c, &tmp_c, &home_c, &data_c, port);
            let mut cmd = std::process::Command::new(sandbox);
            cmd.args(["-p", &policy, &bin_c]).args(engine_args);
            cmd
        };
        #[cfg(target_os = "linux")]
        let mut cmd = {
            use cloak_core::linux_sandbox::{LinuxSandboxPolicy, wrap_command_with_bwrap};
            let policy = LinuxSandboxPolicy::local_inference_worker(
                &pack_c,
                &model_c,
                Some(PathBuf::from(&tmp_c)),
            );
            let mut args = if tf {
                // Confidential TensorFold rejects even the loader path inherited from AppRun.
                vec!["-u".into(), "LD_LIBRARY_PATH".into()]
            } else {
                vec![format!(
                    "LD_LIBRARY_PATH={pack_c}/lib/mlx/lib:{pack_c}/lib/llama/lib:/usr/local/cuda/lib64"
                )]
            };
            args.extend([
                "HF_HUB_OFFLINE=1".into(),
                "TRANSFORMERS_OFFLINE=1".into(),
                format!("HOME={tmp_c}"),
                bin_c,
            ]);
            args.extend(engine_args);
            wrap_command_with_bwrap(&policy, Path::new("/usr/bin/env"), &args)
                .map_err(|e| cleanup(format!("Could not start the isolated model: {e}")))?
        };
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new(bin_c);
            cmd.creation_flags(0x0800_0000).args(engine_args);
            cmd
        };
        cmd.current_dir(&tmp_dir)
            .env_clear()
            .envs([
                ("HOME", tmp_c.as_str()),
                ("TMPDIR", tmp_c.as_str()),
                ("HF_HUB_OFFLINE", "1"),
                ("TRANSFORMERS_OFFLINE", "1"),
                ("NO_PROXY", "127.0.0.1,::1"),
                ("no_proxy", "127.0.0.1,::1"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        cmd.env("PATH", "/usr/bin:/bin");
        #[cfg(windows)]
        {
            let system = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .ok_or_else(|| cleanup("Windows system directory unavailable.".into()))?;
            let mut paths = vec![PathBuf::from(pack_c), system.join("System32")];
            if let Some(cuda) = std::env::var_os("CUDA_PATH")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
            {
                paths.extend([cuda.join("bin").join("x64"), cuda.join("bin")]);
            }
            cmd.env("SystemRoot", system)
                .env(
                    "PATH",
                    std::env::join_paths(paths).map_err(|e| cleanup(e.to_string()))?,
                )
                .env("USERPROFILE", tmp)
                .env("TEMP", tmp)
                .env("TMP", tmp);
        }
        let client = if tf || mlx {
            let client = cloak_door::LocalLoopbackClient::for_managed_engine(port, |key| {
                #[cfg(unix)]
                {
                    use std::io::Write;
                    let prefix = if tf { "cloak[inference]: " } else { "" };
                    cloak_core::storage::create_new_owner_only_file(&key_path)
                        .and_then(|mut file| writeln!(file, "{prefix}{key}"))
                        .ctx("Cannot create the private inference key")?;
                }
                // The publisher's key-file mode requires POSIX ownership checks.
                #[cfg(windows)]
                cmd.env("CLOAK_MLX_SESSION", key);
                Ok(())
            })
            .map_err(cleanup)?;
            Some(std::sync::Arc::new(client))
        } else {
            None
        };
        let child =
            spawn_managed_child(cmd).map_err(|e| cleanup(format!("Failed to spawn {lbl}: {e}")))?;
        let tmp_for_watch = tmp_dir.clone();
        let mut proc = SpawnedLocalProcess::new(child, Some(tmp_dir));
        if let Some(ref client) = client {
            let mut c = served_cache();
            c.0 = c.0.wrapping_add(1).max(1);
            let seq = c.0;
            c.1.push((Arc::downgrade(client), proc.pid(), seq, None));
        }
        proc.client = client;
        if cancel.load(Ordering::Acquire) {
            drop(proc);
            return Err("Cancelled before launch.".into());
        }
        if let Some((mut guard, _)) = mlx_lease {
            crate::domains::door_gateway::mlx_gov::register(
                data_dir,
                mlx_model_id,
                proc.managed_client().map(|c| c.0),
                tmp_for_watch,
            );
            guard.mark_loaded();
        }
        Ok((proc, port))
    }
}
