//! Cohesive Apple Silicon managed MLX (`mlx-serve` / `oMLX`) hardware backend.
//!
//! All Apple Silicon (`macos && aarch64`) runtime discovery, Seatbelt confinement,
//! health monitoring, and UI controls live behind this single bounded module seam
//! with a uniform cross-OS stub elsewhere, establishing the clean template for
//! future optional hardware backends (CUDA / Vulkan / ROCm runtime packs).

use super::*;
use cloak_ui_kit::pick;

pub(super) use imp::MlxBackendState;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod imp {
    use super::*;
    use crate::runtime_packs::is_safe_rel_path;
    use crate::state::CloakSphere;
    use cloak_core::state::constant_time_eq;
    use cloak_core::trust_bundle::sha256_file_hex;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
    const MLX_START_TIMEOUT: Duration = Duration::from_secs(90);
    const MLX_POLL_INTERVAL: Duration = Duration::from_millis(350);
    const MLX_HEALTH_INTERVAL: Duration = Duration::from_secs(5);
    const HOMEBREW_CELLAR: &str = "/opt/homebrew/Cellar";

    pub(crate) struct ManagedMlxHandle {
        cancel: Arc<AtomicBool>,
        child: Arc<Mutex<Option<Child>>>,
        _job: Option<ProcessJobObject>,
        tmp_dir: Option<PathBuf>,
    }

    impl Drop for ManagedMlxHandle {
        fn drop(&mut self) {
            self.cancel.store(true, Ordering::Release);
            terminate_child_async(&self.child, self.tmp_dir.take());
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
    pub(crate) enum ManagedMlxKind {
        #[default]
        MlxServe,
        Omlx,
    }

    impl ManagedMlxKind {
        pub(crate) const fn label(self) -> &'static str {
            match self {
                Self::MlxServe => "mlx-serve",
                Self::Omlx => "oMLX",
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct DetectedMlxBinary {
        pub kind: ManagedMlxKind,
        pub path: PathBuf,
        pub source_label: String,
        pub pin_verified: bool,
        pub pin_error: Option<String>,
        pub expected_bin_sha256: Option<String>,
        pub expected_metallib: Option<(PathBuf, String)>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) struct MlxDetectionReport {
        pub binaries: Vec<DetectedMlxBinary>,
        pub skipped_symlinks: Vec<String>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) enum ManagedMlxPhase {
        #[default]
        Stopped,
        Starting {
            kind: ManagedMlxKind,
            port: u16,
            model_label: String,
            stage: String,
        },
        Running {
            kind: ManagedMlxKind,
            port: u16,
            base_url: String,
            pid: u32,
            model_label: String,
            served_model_id: String,
            server_version: Option<String>,
            health: String,
            last_checked: String,
        },
        Failed(String),
    }

    pub(crate) struct MlxBackendState {
        pub probe_gen: u64,
        pub runtime_gen: u64,
        pub probed: bool,
        pub probing: bool,
        pub detection: MlxDetectionReport,
        pub selected_kind: ManagedMlxKind,
        pub phase: ManagedMlxPhase,
        pub handle: Option<ManagedMlxHandle>,
        pub error: Option<String>,
    }

    impl Default for MlxBackendState {
        fn default() -> Self {
            Self {
                probe_gen: 1,
                runtime_gen: 1,
                probed: false,
                probing: false,
                detection: MlxDetectionReport::default(),
                selected_kind: ManagedMlxKind::MlxServe,
                phase: ManagedMlxPhase::Stopped,
                handle: None,
                error: None,
            }
        }
    }

    impl MlxBackendState {
        pub(crate) fn init_input(window: &mut Window, cx: &mut App) -> Option<Entity<InputState>> {
            Some(cx.new(|cx| {
                cloak_ui_kit::InputCap::capped_input(
                    window,
                    cx,
                    "Absolute path to local MLX snapshot folder (or choose below)...",
                    4_096,
                )
            }))
        }

        pub(crate) fn runtime_gen(&self) -> u64 {
            self.runtime_gen
        }

        pub(crate) fn is_busy(&self) -> bool {
            matches!(
                self.phase,
                ManagedMlxPhase::Starting { .. } | ManagedMlxPhase::Running { .. }
            )
        }

        pub(crate) fn needs_probe(&self) -> bool {
            !self.probed && !self.probing
        }

        pub(crate) fn record_health(&mut self, probe: HealthProbeInfo) {
            if let ManagedMlxPhase::Running {
                health,
                last_checked,
                ..
            } = &mut self.phase
            {
                *health = probe.status.unwrap_or_else(|| "unresponsive".into());
                *last_checked = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
            }
        }

        pub(crate) fn stop(&mut self) {
            self.runtime_gen = self.runtime_gen.saturating_add(1);
            self.handle = None;
            self.phase = ManagedMlxPhase::Stopped;
        }

        pub(crate) fn cancel_all(&mut self) {
            self.probe_gen = self.probe_gen.saturating_add(1);
            self.probing = false;
            self.stop();
        }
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

    fn is_valid_sha256(raw: &str) -> bool {
        let t = raw.trim();
        t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
    }

    fn is_non_symlink_executable(path: &Path) -> Result<bool, bool> {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Ok(false);
        };
        if meta.file_type().is_symlink() || reject_symlink_path(path).is_err() {
            return Err(true);
        }
        let mode = meta.permissions().mode();
        Ok(meta.file_type().is_file() && (mode & 0o111) != 0 && (mode & 0o002) == 0)
    }

    fn resolve_homebrew_executable(path: &Path) -> Result<Option<(PathBuf, bool)>, bool> {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Ok(None);
        };
        if !meta.file_type().is_symlink() {
            return Ok(is_non_symlink_executable(path)?.then(|| (path.to_owned(), false)));
        }
        let cellar_root = fs::canonicalize(HOMEBREW_CELLAR).map_err(|_| true)?;
        let resolved = fs::canonicalize(path).map_err(|_| true)?;
        if !resolved.starts_with(&cellar_root) || resolved == cellar_root {
            return Err(true);
        }
        Ok(is_non_symlink_executable(&resolved)?.then_some((resolved, true)))
    }

    fn verify_pin(path: &Path, expected_hex: &str, label: &str) -> Result<(), String> {
        reject_symlink_path(path).map_err(|_| format!("{label} must not traverse symlinks."))?;
        let meta =
            fs::symlink_metadata(path).map_err(|_| format!("{label} is missing or unreadable."))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(format!("{label} must be a regular non-symlink file."));
        }
        let actual =
            sha256_file_hex(path).map_err(|_| format!("Could not compute SHA-256 for {label}."))?;
        let exp = expected_hex.trim().to_ascii_lowercase();
        let act = actual.trim().to_ascii_lowercase();
        if !constant_time_eq(act.as_bytes(), exp.as_bytes()) {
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
                pin_verified: false,
                pin_error: None,
                expected_bin_sha256: None,
                expected_metallib: None,
            }
        }

        fn verify_pinned_pair(
            &mut self,
            bin: &MiniPin,
            lib_pin: Option<&MiniPin>,
            pack_root: &Path,
        ) -> Result<(), String> {
            if !is_valid_sha256(&bin.sha256) {
                return Err("Bundled manifest mlx_serve_bin pin has an invalid SHA-256.".into());
            }
            let digest = self
                .expected_bin_sha256
                .insert(bin.sha256.trim().to_ascii_lowercase());
            verify_pin(&self.path, digest, "mlx-serve")?;
            let Some(lib) = lib_pin else {
                return Err("Bundled manifest is missing a valid mlx_serve_metallib pin.".into());
            };
            if !is_valid_sha256(&lib.sha256) {
                return Err(
                    "Bundled manifest mlx_serve_metallib pin has an invalid SHA-256.".into(),
                );
            }
            let (path, digest) = self.expected_metallib.insert((
                pack_root.join(&lib.path),
                lib.sha256.trim().to_ascii_lowercase(),
            ));
            verify_pin(path, digest, "mlx.metallib")?;
            self.pin_verified = true;
            self.source_label.push_str(" (SHA-256 verified)");
            Ok(())
        }
    }

    fn detect_mlx_binaries_readonly(data_dir: &Path) -> MlxDetectionReport {
        let mp = locate_bundled_manifest(std::env::current_exe().ok().as_deref());
        detect_mlx_binaries_with_manifest(data_dir, mp.as_deref())
    }

    fn detect_mlx_binaries_with_manifest(
        data_dir: &Path,
        manifest_path: Option<&Path>,
    ) -> MlxDetectionReport {
        let mut report = MlxDetectionReport::default();
        let mut seen_kinds = BTreeSet::new();
        let mut manifest_blocks_unpinned_pack = false;

        if let Some(mp) = manifest_path {
            let bundle_dir = mp.parent();
            let parsed = if reject_symlink_path(mp).is_err() {
                Err("Bundled manifest.json is a symlink and was refused.".to_string())
            } else {
                match read_bounded_json::<MiniManifest>(mp, MAX_MANIFEST_BYTES) {
                    Ok(Some(doc)) => Ok(doc),
                    Ok(None) | Err(_) => Err(
                        "Bundled manifest.json could not be parsed; refusing unverified mlx-serve."
                            .to_string(),
                    ),
                }
            };
            match parsed {
                Err(err) => {
                    manifest_blocks_unpinned_pack = true;
                    seen_kinds.insert(ManagedMlxKind::MlxServe);
                    let fallback = data_dir.join("runtime-packs/mlx_serve/mlx-serve");
                    let found = bundle_dir
                        .map(|d| d.join("mlx_serve/mlx-serve"))
                        .filter(|p| p.exists())
                        .unwrap_or(fallback);
                    let mut binary = DetectedMlxBinary::candidate(
                        ManagedMlxKind::MlxServe,
                        found,
                        "Cloak runtime pack",
                    );
                    binary.pin_error = Some(err);
                    report.binaries.push(binary);
                }
                Ok(doc) => {
                    let pin = |part: &str| {
                        doc.pins
                            .iter()
                            .find(|pin| pin.part == part && is_safe_rel_path(&pin.path))
                    };
                    if let Some(bin) = pin("mlx_serve_bin") {
                        manifest_blocks_unpinned_pack = true;
                        let lib = pin("mlx_serve_metallib");
                        let installed = data_dir.join("runtime-packs");
                        let roots = bundle_dir
                            .map(|root| (root, "Bundled Cloak runtime"))
                            .into_iter()
                            .chain([(installed.as_path(), "Cloak runtime pack")]);
                        for (root, source) in roots {
                            let mut binary = DetectedMlxBinary::candidate(
                                ManagedMlxKind::MlxServe,
                                root.join(&bin.path),
                                source,
                            );
                            binary.pin_error = match is_non_symlink_executable(&binary.path) {
                                Ok(true) => binary.verify_pinned_pair(bin, lib, root).err(),
                                Err(true) => {
                                    report
                                        .skipped_symlinks
                                        .push(binary.path.display().to_string());
                                    Some(
                                        "Pinned mlx-serve binary is a symlink and was refused."
                                            .into(),
                                    )
                                }
                                Ok(false) | Err(false) => continue,
                            };
                            seen_kinds.insert(ManagedMlxKind::MlxServe);
                            report.binaries.push(binary);
                            break;
                        }
                    }
                }
            }
        }

        let home = user_home_dir();
        let runtimes = [
            (ManagedMlxKind::MlxServe, "mlx_serve", "mlx-serve"),
            (ManagedMlxKind::Omlx, "omlx", "omlx"),
        ];
        let mut candidates = Vec::new();
        for (kind, pack, bin) in runtimes {
            if kind != ManagedMlxKind::MlxServe || !manifest_blocks_unpinned_pack {
                let pack_path = data_dir.join("runtime-packs").join(pack).join(bin);
                candidates.push((kind, pack_path, "Cloak runtime pack (unpinned)", false));
                let runtime = data_dir.join("runtimes").join(bin);
                candidates.push((kind, runtime, "Cloak runtimes dir", false));
            }
            let brew = Path::new("/opt/homebrew/bin").join(bin);
            let system = Path::new("/usr/local/bin").join(bin);
            candidates.push((kind, brew, "Homebrew", true));
            candidates.push((kind, system, "System (/usr/local/bin)", false));
        }
        if let Some(home) = home {
            for (kind, _, bin) in runtimes {
                let local = home.join(".local/bin").join(bin);
                candidates.push((kind, local, "~/.local/bin", false));
                if kind == ManagedMlxKind::MlxServe {
                    let cargo = home.join(".cargo/bin").join(bin);
                    candidates.push((kind, cargo, "~/.cargo/bin", false));
                }
            }
        }
        for (kind, path, src, allow_homebrew_cellar) in candidates {
            if seen_kinds.contains(&kind) {
                continue;
            }
            let resolved = if allow_homebrew_cellar {
                resolve_homebrew_executable(&path)
            } else {
                is_non_symlink_executable(&path).map(|ok| ok.then(|| (path.clone(), false)))
            };
            match resolved {
                Ok(Some((path, via_cellar))) => {
                    seen_kinds.insert(kind);
                    let source = Format::pick(via_cellar, "Homebrew (Cellar)", src);
                    report
                        .binaries
                        .push(DetectedMlxBinary::candidate(kind, path, source));
                }
                Err(true) => report.skipped_symlinks.push(path.display().to_string()),
                Ok(None) | Err(false) => {}
            }
        }
        report
    }

    fn canonical_safe_seatbelt_path(path: &Path) -> Result<String, String> {
        let resolved = fs::canonicalize(path)
            .map_err(|e| format!("Could not resolve path {}: {e}", path.display()))?;
        let s = resolved
            .to_str()
            .ok_or_else(|| "Path contains invalid UTF-8.".to_string())?;
        let unsafe_char = s
            .bytes()
            .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | b'(' | b')'));
        if !s.starts_with('/') || s.starts_with('-') || unsafe_char {
            return Err(format!("Refusing unsafe path: {s}"));
        }
        Ok(s.to_owned())
    }

    fn build_seatbelt_policy(
        pack_dir: &str,
        model_dir: &str,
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
            "(allow file-read* (subpath \"{pack_dir}\") (subpath \"{model_dir}\") \
             (subpath \"{tmp_dir}\"))"
        ));
        p
    }

    fn spawn_managed_mlx(
        bin: &DetectedMlxBinary,
        model_path: &Path,
        data_dir: &Path,
    ) -> Result<(Child, u16, PathBuf), String> {
        if let Some(err) = &bin.pin_error {
            return Err(format!("Refusing to launch {}: {err}", bin.kind.label()));
        }
        let sandbox_exec = Path::new("/usr/bin/sandbox-exec");
        if reject_symlink_path(sandbox_exec).is_err() || !sandbox_exec.is_file() {
            return Err(
                "/usr/bin/sandbox-exec is required to launch managed runtimes with Seatbelt \
                 confinement."
                    .into(),
            );
        }
        match is_non_symlink_executable(&bin.path) {
            Ok(true) => {}
            _ => {
                return Err(format!(
                    "{} binary is missing, not executable, world-writable, or a symlink.",
                    bin.kind.label()
                ));
            }
        }
        if let Some(ref exp_bin) = bin.expected_bin_sha256 {
            verify_pin(&bin.path, exp_bin, bin.kind.label())
                .map_err(|e| format!("Refusing to launch {}: {e}", bin.kind.label()))?;
        }
        if let Some((ref lib_path, ref exp_lib)) = bin.expected_metallib {
            verify_pin(lib_path, exp_lib, "mlx.metallib")
                .map_err(|e| format!("Refusing to launch {}: {e}", bin.kind.label()))?;
        }
        if bin.pin_verified
            && (bin.expected_bin_sha256.is_none() || bin.expected_metallib.is_none())
        {
            return Err(format!(
                "Refusing to launch {}: missing pinned digest metadata.",
                bin.kind.label()
            ));
        }
        reject_symlink_path(model_path)
            .map_err(|_| "Refusing symlink MLX model folder.".to_string())?;
        if !model_path.is_dir() {
            return Err("Select an existing local MLX model directory before starting.".into());
        }
        reject_symlink_path(data_dir)
            .map_err(|_| "Refusing symlink Cloak data directory.".to_string())?;
        let packs_root = data_dir.join("runtime-packs");
        reject_symlink_path(&packs_root)
            .map_err(|_| "Refusing symlink runtime-packs directory.".to_string())?;
        let pack_subdir = match bin.kind {
            ManagedMlxKind::MlxServe => "mlx_serve",
            ManagedMlxKind::Omlx => "omlx",
        };
        let run_root = packs_root.join(pack_subdir);
        reject_symlink_path(&run_root)
            .map_err(|_| format!("Refusing symlink runtime-packs/{pack_subdir} directory."))?;
        let tag = &uuid::Uuid::new_v4().to_string()[..8];
        let tmp_dir = run_root.join(format!(".run-{tag}"));
        make_owner_only_dir(&tmp_dir)
            .map_err(|e| format!("Could not create isolated runtime temp dir: {e}"))?;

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
        let canonical = |path: &Path| canonical_safe_seatbelt_path(path).map_err(cleanup_on_err);
        let bin_canon = canonical(&bin.path)?;
        let pack_canon = canonical(bin.path.parent().unwrap_or(data_dir))?;
        let model_canon = canonical(model_path)?;
        let tmp_canon = canonical(&tmp_dir)?;
        let data_canon = canonical(data_dir)?;
        let home_dir = user_home_dir().ok_or_else(|| {
            cleanup_on_err("Could not resolve user home directory for Seatbelt confinement.".into())
        })?;
        let home_canon = canonical(&home_dir)?;
        let ram_gib = detect_system_memory_gib().unwrap_or(16);
        let ceiling_gib = ((ram_gib as f64) * 0.75).round().clamp(4.0, 4096.0) as u32;
        let model_args = match bin.kind {
            ManagedMlxKind::MlxServe => ["--serve", "--model"],
            ManagedMlxKind::Omlx => ["serve", "--model-dir"],
        };
        let policy = build_seatbelt_policy(
            &pack_canon,
            &model_canon,
            &tmp_canon,
            &home_canon,
            &data_canon,
            port,
        );
        let mut cmd = Command::new(sandbox_exec);
        cmd.arg("-p")
            .arg(policy)
            .arg(&bin_canon)
            .args(model_args)
            .arg(&model_canon)
            .args(["--host", "127.0.0.1", "--port"])
            .arg(port.to_string());
        if bin.kind == ManagedMlxKind::MlxServe {
            cmd.args(["--strict-model-ids", "--gpu-ceiling-gib"])
                .arg(ceiling_gib.to_string())
                .args(["--max-resident-models", "1", "--log-file", "off"])
                .args(["--shutdown-persist-secs", "0"]);
        }
        cmd.env_clear()
            .env("HOME", &tmp_canon)
            .env("TMPDIR", &tmp_canon)
            .env("PATH", "/usr/bin:/bin")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("NO_PROXY", "127.0.0.1,::1")
            .env("no_proxy", "127.0.0.1,::1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = spawn_managed_child(cmd).map_err(|err| {
            cleanup_on_err(format!("Failed to spawn {}: {err}", bin.kind.label()))
        })?;
        Ok((child, port, tmp_dir))
    }

    fn discover_served_model_id(
        kind: ManagedMlxKind,
        port: u16,
        fallback: &str,
        cancel: &AtomicBool,
    ) -> (String, Option<String>) {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let probe = LoopbackProbe::managed(addr, cancel);
        let served = probe
            .json("/v1/models", MAX_HEALTH_BODY_BYTES)
            .and_then(|root| {
                root["data"]
                    .as_array()?
                    .iter()
                    .find_map(model_id)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| fallback.to_string());
        let version = (kind == ManagedMlxKind::Omlx)
            .then(|| {
                probe
                    .json("/api/status", MAX_HEALTH_BODY_BYTES)
                    .and_then(|st| st["version"].as_str().map(str::to_owned))
            })
            .flatten();
        (served, version)
    }

    impl WorkspaceWindow {
        fn is_local_servers_visible(&self, cx: &App) -> bool {
            self.active_sphere == CloakSphere::Local
                && cx
                    .try_global::<crate::spheres::local::state::LocalWorkspaceGlobal>()
                    .and_then(|g| g.windows.get(&self.window_id))
                    .is_some_and(|e| {
                        let s = e.read(cx);
                        s.active_page == crate::spheres::local::registry::LocalPage::Models
                            && s.studio_tab == StudioToolTab::LocalServers
                    })
        }

        pub(in crate::spheres::local::engines) fn trigger_mlx_detection(
            &self,
            cx: &mut Context<Self>,
        ) {
            if self.session.read(cx).locked
                || self.service.is_fixture_mode()
                || self.is_any_break_ui_active(cx)
            {
                return;
            }
            self.bump_and_spawn_local_bg(
                true,
                |s| &mut s.engines.mlx.probe_gen,
                |s| {
                    s.engines.mlx.probing = true;
                    s.engines.mlx.error = None;
                },
                |data_dir| detect_mlx_binaries_readonly(&data_dir),
                |s, rep, _| {
                    s.engines.mlx.probed = true;
                    s.engines.mlx.probing = false;
                    if !rep
                        .binaries
                        .iter()
                        .any(|b| b.kind == s.engines.mlx.selected_kind)
                        && let Some(first) = rep.binaries.first()
                    {
                        s.engines.mlx.selected_kind = first.kind;
                    }
                    s.engines.mlx.detection = rep;
                },
                cx,
            );
        }

        fn start_managed_mlx_runtime(&self, cx: &mut Context<Self>) {
            self.ensure_local_session_policy_observer(cx);
            let sess = self.session.read(cx).clone();
            let ent = local_ui_entity(&self.window_id, cx);
            if sess.locked || self.service.is_fixture_mode() {
                return;
            }
            let engines = &ent.read(cx).engines;
            let kind = engines.mlx.selected_kind;
            let bin = engines
                .mlx
                .detection
                .binaries
                .iter()
                .find(|b| b.kind == kind);
            let model_raw = read_input_trimmed(&engines.inputs.mlx_model_path, cx);
            if self.break_ui_mode(cx) != BreakUiMode::Normal {
                return;
            }
            let report_error = |message: String, cx: &mut Context<Self>| {
                ent.update(cx, |s, cx| {
                    s.engines.mlx.error = Some(message);
                    cx.notify();
                });
            };
            let Some(bin) = bin.cloned() else {
                let name = kind.label();
                return report_error(
                    format!("{name} binary is not installed. Detect runtimes after installing."),
                    cx,
                );
            };
            if model_raw.is_empty() {
                return report_error(
                    "Choose a local MLX model folder before starting.".into(),
                    cx,
                );
            }
            let model_path = expand_tilde(&model_raw);
            let model_label = model_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&model_raw)
                .to_owned();
            let data_dir = self.service.data_dir();
            self.service.set_managed_mlx_endpoint(None);
            let cancel = Arc::new(AtomicBool::new(false));
            let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
            let run = ent.update(cx, |s, cx| {
                s.engines.mlx.stop();
                s.engines.mlx.runtime_gen = s.engines.mlx.runtime_gen.saturating_add(1);
                s.engines.mlx.error = None;
                s.engines.mlx.phase = ManagedMlxPhase::Starting {
                    kind,
                    port: 0,
                    model_label: model_label.clone(),
                    stage: "Launching…".into(),
                };
                s.engines.mlx.handle = Some(ManagedMlxHandle {
                    cancel: Arc::clone(&cancel),
                    child: Arc::clone(&child_slot),
                    _job: None,
                    tmp_dir: None,
                });
                cx.notify();
                s.engines.capture_run(&ent, |e| e.mlx.runtime_gen)
            });
            let expected_svc_gen = sess.service_generation;
            let cancel_spawn = Arc::clone(&cancel);
            cx.spawn(async move |weak_self, cx| {
                let fail_mlx = |msg: String, cx: &mut AsyncApp| {
                    run.update(cx, |engines| {
                        engines.mlx.handle = None;
                        engines.mlx.phase = ManagedMlxPhase::Failed(msg.clone());
                        engines.mlx.error = Some(msg);
                    });
                    let _ = weak_self.update(cx, |this, cx| {
                        this.service.set_managed_mlx_endpoint(None);
                        cx.notify();
                    });
                };
                let spawn_res = cx
                    .background_executor()
                    .spawn(async move {
                        if cancel_spawn.load(Ordering::Acquire) {
                            return Err("Cancelled before launch.".into());
                        }
                        spawn_managed_mlx(&bin, &model_path, &data_dir)
                    })
                    .await;
                let (child, port, tmp_dir) = match spawn_res {
                    Ok(triple) => triple,
                    Err(err) => return fail_mlx(err, cx),
                };
                let pid = child.id();
                let job = ProcessJobObject::attach_pid(pid).ok();
                *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                let installed = run.install(&weak_self, expected_svc_gen, &cancel, cx, |engines| {
                    let handle = engines.mlx.handle.as_mut()?;
                    handle._job = job;
                    handle.tmp_dir = Some(tmp_dir.clone());
                    engines.mlx.phase = ManagedMlxPhase::Starting {
                        kind,
                        port,
                        model_label: model_label.clone(),
                        stage: format!("Waiting for 127.0.0.1:{port}/health…"),
                    };
                    Some(())
                });
                if !installed {
                    terminate_child_async(&child_slot, Some(tmp_dir));
                    return;
                }
                let _ = weak_self.update(cx, |_, cx| cx.notify());

                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                let base_url = format!("http://127.0.0.1:{port}");
                let deadline = Instant::now() + MLX_START_TIMEOUT;
                let poll_child = |check_health: bool, cx: &AsyncApp| {
                    let child = Arc::clone(&child_slot);
                    let cancel = Arc::clone(&cancel);
                    cx.background_executor().spawn(async move {
                        let mut guard = child.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(exit) = guard.as_mut().and_then(|c| c.try_wait().ok().flatten())
                        {
                            *guard = None;
                            return (Some(exit.to_string()), None);
                        }
                        drop(guard);
                        let health =
                            check_health.then(|| LoopbackProbe::managed(addr, &cancel).health());
                        (None, health)
                    })
                };
                let mut ready = false;
                while Instant::now() < deadline {
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let (exited, health) = poll_child(true, cx).await;
                    let health = health.unwrap_or_default();
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(code) = exited {
                        fail_mlx(
                            format!("{} exited before becoming ready ({code}).", kind.label()),
                            cx,
                        );
                        return;
                    }
                    match health.status.as_deref() {
                        Some("ready") => {
                            let ml = model_label.clone();
                            let cn = Arc::clone(&cancel);
                            let (served, status_ver) = cx
                                .background_executor()
                                .spawn(
                                    async move { discover_served_model_id(kind, port, &ml, &cn) },
                                )
                                .await;
                            let server_version = status_ver.or(health.version);
                            let ts = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
                            let endpoint = cloak_desktop_service::ManagedLoopbackEndpoint {
                                base_url: base_url.clone(),
                                kind_label: kind.label().to_owned(),
                                model_label: model_label.clone(),
                                served_model_id: served.clone(),
                            };
                            run.update(cx, |engines| {
                                engines.mlx.phase = ManagedMlxPhase::Running {
                                    kind,
                                    port,
                                    base_url: base_url.clone(),
                                    pid,
                                    model_label: model_label.clone(),
                                    served_model_id: served,
                                    server_version,
                                    health: "ready".into(),
                                    last_checked: ts,
                                };
                            });
                            let _ = weak_self.update(cx, |this, cx| {
                                this.service.set_managed_mlx_endpoint(Some(endpoint));
                                cx.notify();
                            });
                            ready = true;
                            break;
                        }
                        Some(status @ ("loading" | "warming")) => {
                            let stage = Format::pick(
                                status == "loading",
                                "Loading weights (HTTP 503)…",
                                "Warming KV cache (HTTP 503)…",
                            );
                            run.update(cx, |engines| {
                                engines.mlx.phase = ManagedMlxPhase::Starting {
                                    kind,
                                    port,
                                    model_label: model_label.clone(),
                                    stage: stage.into(),
                                };
                            });
                        }
                        _ => {}
                    }
                    cx.background_executor().timer(MLX_POLL_INTERVAL).await;
                }
                if !ready {
                    let msg = format!("Timed out waiting for {} /health 200 ready.", kind.label());
                    return fail_mlx(msg, cx);
                }

                loop {
                    cx.background_executor().timer(MLX_HEALTH_INTERVAL).await;
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    if !run.active(cx, |e| e.mlx.handle.is_some()) {
                        return;
                    }
                    let visible = weak_self
                        .read_with(cx, |this, cx| this.is_local_servers_visible(cx))
                        .unwrap_or(false);
                    let (exited, health) = poll_child(visible, cx).await;
                    if let Some(code) = exited {
                        fail_mlx(
                            format!("{} exited unexpectedly ({code}).", kind.label()),
                            cx,
                        );
                        return;
                    }
                    if let Some(h) = health {
                        run.update(cx, |e| e.mlx.record_health(h));
                        let _ = weak_self.update(cx, |_, cx| cx.notify());
                    }
                }
            })
            .detach();
        }

        fn check_managed_mlx_health_now(&self, cx: &mut Context<Self>) {
            let sess = self.session.read(cx);
            if sess.locked || self.service.is_fixture_mode() {
                return;
            }
            let expected_svc_gen = sess.service_generation;
            if self.is_any_break_ui_active(cx) {
                return;
            }
            let ent = local_ui_entity(&self.window_id, cx);
            let engines = &ent.read(cx).engines;
            let (Some(handle), ManagedMlxPhase::Running { port, .. }) =
                (&engines.mlx.handle, &engines.mlx.phase)
            else {
                return;
            };
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, *port));
            self.spawn_engine_probe(
                expected_svc_gen,
                Arc::clone(&handle.cancel),
                engines.capture_run(&ent, |e| e.mlx.runtime_gen),
                move |_, cancel| LoopbackProbe::managed(addr, cancel).health(),
                |engines, probe| engines.mlx.record_health(probe),
                cx,
            );
        }

        pub(in crate::spheres::local::engines) fn render_managed_mlx_section(
            &self,
            locked: bool,
            fixture: bool,
            break_mode: BreakUiMode,
            cx: &mut Context<Self>,
        ) -> AnyElement {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            let live = (break_mode == BreakUiMode::Normal).then_some(&ui.engines);
            let probing = live.is_some_and(|state| state.mlx.probing);
            let det = live
                .map(|state| state.mlx.detection.clone())
                .unwrap_or_default();
            let selected_kind = ui.engines.mlx.selected_kind;
            let phase = live
                .map(|state| state.mlx.phase.clone())
                .unwrap_or_default();
            let model_inp = ui.engines.inputs.mlx_model_path.clone();
            let mlx_picks = Self::collect_mlx_model_picks(ui, break_mode);
            let active_bin = det.binaries.iter().find(|b| b.kind == selected_kind);
            let is_running = matches!(
                phase,
                ManagedMlxPhase::Starting { .. } | ManagedMlxPhase::Running { .. }
            );
            let controls_disabled = locked || fixture || live.is_none();
            let selection_disabled = locked || is_running || live.is_none();
            let can_start = !controls_disabled
                && !is_running
                && active_bin.is_some_and(|bin| bin.pin_error.is_none());

            let (status_badge, status_tone, status_detail) = match &phase {
                ManagedMlxPhase::Stopped => (
                    "Stopped",
                    NoticeTone::Neutral,
                    "Strictly bound to an ephemeral 127.0.0.1 port with offline env and Seatbelt \
                     confinement. Stops automatically on Lock, Sleep, or window close."
                        .to_string(),
                ),
                ManagedMlxPhase::Starting {
                    kind,
                    model_label,
                    stage,
                    ..
                } => (
                    "Starting",
                    NoticeTone::SecurityOrange,
                    format!("{} · {model_label} · {stage}", kind.label()),
                ),
                ManagedMlxPhase::Running {
                    kind,
                    base_url,
                    pid,
                    served_model_id,
                    server_version,
                    health,
                    last_checked,
                    ..
                } => {
                    let ver_note = match (kind, server_version.as_deref()) {
                        (ManagedMlxKind::Omlx, Some(v)) if omlx_supports_v088(Some(v)) => {
                            format!(" · v{v} (video · per-request LoRA · /v1/systemone cache)")
                        }
                        (ManagedMlxKind::Omlx, Some(v)) => {
                            format!(" · v{v} (upgrade to v0.8.8+ for video & LoRA switching)")
                        }
                        (_, Some(v)) => format!(" · v{v}"),
                        _ => String::new(),
                    };
                    (
                        Format::pick(health == "ready", "Running", "Degraded"),
                        if health == "ready" {
                            NoticeTone::LiveGreen
                        } else {
                            NoticeTone::SecurityOrange
                        },
                        format!(
                            "{} (PID {pid}){ver_note} · {base_url} · model {served_model_id} · \
                             health: {health} (checked {last_checked})",
                            kind.label()
                        ),
                    )
                }
                ManagedMlxPhase::Failed(msg) => ("Failed", NoticeTone::ErrorRed, msg.clone()),
            };

            let engine_sub: String = if fixture && break_mode == BreakUiMode::Normal {
                "Offline fixture mode active — host runtime detection is skipped.".into()
            } else if let Some(b) = active_bin {
                if let Some(pe) = &b.pin_error {
                    format!("{} — blocked: {pe}", b.path.display())
                } else {
                    format!("Installed · {} · {}", b.source_label, b.path.display())
                }
            } else if ui.engines.mlx.probed && break_mode == BreakUiMode::Normal {
                format!(
                    "{} not installed (checked Cloak runtime-packs, runtimes, Homebrew, and \
                     ~/.local/bin; unverified symlinks skipped).",
                    selected_kind.label()
                )
            } else {
                "Not checked yet (click Detect Runtimes).".into()
            };
            let mut rows = vec![
                Row::action(
                    "Managed Apple Silicon Runtime (mlx-serve / oMLX)",
                    status_detail,
                    (
                        "mlx-runtime-detect-btn",
                        Format::pick(probing, "Detecting…", "Detect Runtimes"),
                        Btn::Ghost,
                        probing || controls_disabled,
                    ),
                    cx.listener(|this, _, _, cx| this.trigger_mlx_detection(cx)),
                    cx,
                ),
                Row::sub(
                    "Runtime Engine & Installation Status",
                    engine_sub,
                    UiSurface::row_wrap()
                        .child(StatusPill::label(status_badge, status_tone, cx))
                        .children(
                            [
                                ("mlx-kind-serve", ManagedMlxKind::MlxServe),
                                ("mlx-kind-omlx", ManagedMlxKind::Omlx),
                            ]
                            .map(|(id, kind)| {
                                Btn::of(
                                    id,
                                    kind.label(),
                                    if selected_kind == kind {
                                        Btn::Primary
                                    } else {
                                        Btn::Ghost
                                    },
                                    selection_disabled,
                                    cx.listener(move |this, _, _, cx| {
                                        this.update_local_ui(cx, |s| {
                                            s.engines.mlx.selected_kind = kind;
                                            s.engines.mlx.error = None;
                                        });
                                    }),
                                )
                            }),
                        ),
                    cx,
                ),
            ];
            if !det.skipped_symlinks.is_empty() {
                rows.push(
                    UiSurface::quiet(
                        format!(
                            "Skipped symlinked runtime paths: {}",
                            det.skipped_symlinks.join(", ")
                        ),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            rows.extend(engine_notice(
                "mlx-runtime-err",
                NoticeTone::ErrorRed,
                "Managed Runtime Error",
                live.and_then(|state| state.mlx.error.clone()),
                cx,
            ));
            let running_endpoint = match &phase {
                ManagedMlxPhase::Running { kind, base_url, .. } => {
                    Some((kind.label().to_owned(), base_url.clone()))
                }
                _ => None,
            };
            let stop_clear_url = running_endpoint.as_ref().map(|(_, u)| u.clone());
            let is_routed = running_endpoint.as_ref().is_some_and(|(_, u)| {
                ui.engines.config.approved_server_url.as_deref() == Some(u.as_str())
                    && ui.engines.config.routing_enabled
            });
            let controls = UiSurface::row_wrap()
                .child(Self::path_button(
                    "mlx-model-browse-btn",
                    "Choose Folder…",
                    EnginePath::Mlx,
                    selection_disabled,
                    cx,
                ))
                .child(Btn::of(
                    "mlx-runtime-start-btn",
                    "Start",
                    Btn::Primary,
                    !can_start,
                    cx.listener(|this, _, _, cx| this.start_managed_mlx_runtime(cx)),
                ))
                .child(Btn::of(
                    "mlx-runtime-stop-btn",
                    "Stop",
                    Btn::Danger,
                    !is_running,
                    cx.listener(move |this, _, _, cx| {
                        this.update_local_ui(cx, |s| s.engines.mlx.stop());
                        this.service.set_managed_mlx_endpoint(None);
                        if let Some(stopped_url) = stop_clear_url.clone() {
                            let matches = local_ui_entity(&this.window_id, cx)
                                .read(cx)
                                .engines
                                .config
                                .approved_server_url
                                .as_deref()
                                == Some(stopped_url.as_str());
                            if matches {
                                this.mutate_engines_config_async(
                                    move |config| {
                                        if config.approved_server_url.as_deref()
                                            == Some(stopped_url.as_str())
                                        {
                                            config.approved_server_url = None;
                                            config.approved_server_kind = None;
                                            config.routing_enabled = false;
                                        }
                                        Ok("Stopped managed MLX runtime and cleared its ephemeral route.".into())
                                    },
                                    cx,
                                );
                            }
                        }
                    }),
                ))
                .when_some(running_endpoint, |bar, (kind_lbl, url)| {
                    bar.child(Btn::of(
                        "mlx-runtime-health-btn",
                        "Check Health",
                        Btn::Ghost,
                        controls_disabled,
                        cx.listener(|this, _, _, cx| this.check_managed_mlx_health_now(cx)),
                    ))
                    .child(Self::config_button(
                        "mlx-runtime-route-btn",
                        pick(is_routed, "Active in Local Chat", "Use in Local Chat"),
                        choice_kind(!is_routed),
                        is_routed || controls_disabled,
                        move |config| {
                            let Some(canon) = canonicalize_loopback_to_numeric(&url) else {
                                return Err("Refused non-loopback URL.".into());
                            };
                            config.approved_server_url = Some(canon.clone());
                            config.approved_server_kind = Some(kind_lbl.clone());
                            config.routing_enabled = true;
                            Ok(format!("Activated {kind_lbl} ({canon}) for local chat."))
                        },
                        cx,
                    ))
                });
            rows.push(
                UiSurface::input_bar("mlx-model-path-input", model_inp.as_ref(), controls)
                    .into_any_element(),
            );
            rows.extend(
                Self::model_quick_picks(
                    "mlx-quick-pick",
                    30,
                    mlx_picks,
                    &model_inp,
                    selection_disabled,
                    cx,
                )
                .map(IntoElement::into_any_element),
            );
            UiSurface::group_rows("studio-mlx-managed-group", rows, cx).into_any_element()
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
mod imp {
    use super::*;
use cloak_ui_kit::pick;

    #[derive(Default)]
    pub(crate) struct MlxBackendState;

    impl MlxBackendState {
        pub(crate) fn init_input(
            _window: &mut Window,
            _cx: &mut App,
        ) -> Option<Entity<InputState>> {
            None
        }

        pub(crate) fn runtime_gen(&self) -> u64 {
            0
        }

        pub(crate) fn is_busy(&self) -> bool {
            false
        }

        pub(crate) fn needs_probe(&self) -> bool {
            false
        }

        pub(crate) fn cancel_all(&mut self) {}
    }

    impl WorkspaceWindow {
        pub(in crate::spheres::local::engines) fn trigger_mlx_detection(
            &self,
            _cx: &mut Context<Self>,
        ) {
        }

        pub(in crate::spheres::local::engines) fn render_managed_mlx_section(
            &self,
            _locked: bool,
            _fixture: bool,
            _break_mode: BreakUiMode,
            cx: &mut Context<Self>,
        ) -> AnyElement {
            UiSurface::group_rows(
                "studio-mlx-managed-group",
                [Row::kv_sub(
                    "Managed Runtime (mlx-serve / oMLX)",
                    "Managed mlx-serve and oMLX runtimes require Apple Silicon macOS (arm64). \
                     Use Ollama, llama-server, vLLM, or SGLang above on this host.",
                    "Apple Silicon macOS only",
                    cx,
                )],
                cx,
            )
            .into_any_element()
        }
    }
}
