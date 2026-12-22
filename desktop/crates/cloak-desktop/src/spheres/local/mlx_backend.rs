//! Cohesive Apple Silicon managed MLX (`mlx-serve` / `oMLX`) hardware backend.
//!
//! Apple Silicon (`macos && aarch64`) runtime discovery, Seatbelt confinement,
//! health monitoring, and UI controls live behind this bounded seam with a
//! cross-OS stub elsewhere.

use super::*;

pub(super) use imp::MlxBackendState;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod imp {
    use super::*;
    use crate::runtime_packs::is_safe_rel_path;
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
        pub pin_error: Option<String>,
        /// Verified `(bin_sha256, metallib_path, metallib_sha256)` when manifest-pinned.
        pub pinned: Option<(String, PathBuf, String)>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) struct MlxDetectionReport {
        pub binaries: Vec<DetectedMlxBinary>,
        pub skipped_symlinks: Vec<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct RunningMlx {
        pub kind: ManagedMlxKind,
        pub port: u16,
        pub pid: u32,
        pub served_model_id: String,
        pub server_version: Option<String>,
        pub health: String,
        pub last_checked: String,
    }

    impl RunningMlx {
        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) enum ManagedMlxPhase {
        #[default]
        Stopped,
        Starting(ManagedMlxKind, String, String),
        Running(Box<RunningMlx>),
        Failed(String),
    }

    impl ManagedMlxPhase {
        fn is_busy(&self) -> bool {
            matches!(self, Self::Starting(..) | Self::Running(_))
        }

        fn running_endpoint(&self) -> Option<(String, String)> {
            match self {
                Self::Running(r) => Some((r.kind.label().to_owned(), r.base_url())),
                _ => None,
            }
        }

        fn status_summary(&self) -> (&'static str, NoticeTone, String) {
            match self {
                Self::Stopped => (
                    "Stopped",
                    NoticeTone::Neutral,
                    "Strictly bound to an ephemeral 127.0.0.1 port with offline env and Seatbelt \
                     confinement. Stops automatically on Lock, Sleep, or window close."
                        .into(),
                ),
                Self::Starting(kind, model, stage) => (
                    "Starting",
                    NoticeTone::SecurityOrange,
                    format!("{} · {model} · {stage}", kind.label()),
                ),
                Self::Running(r) => {
                    let ver = match (r.kind, r.server_version.as_deref()) {
                        (ManagedMlxKind::Omlx, Some(v)) if omlx_supports_v088(Some(v)) => {
                            format!(" · v{v} (video · per-request LoRA · /v1/systemone cache)")
                        }
                        (ManagedMlxKind::Omlx, Some(v)) => {
                            format!(" · v{v} (upgrade to v0.8.8+ for video & LoRA switching)")
                        }
                        (_, Some(v)) => format!(" · v{v}"),
                        _ => String::new(),
                    };
                    let ok = r.health == "ready";
                    let tone = if ok {
                        NoticeTone::LiveGreen
                    } else {
                        NoticeTone::SecurityOrange
                    };
                    (
                        Format::pick(ok, "Running", "Degraded"),
                        tone,
                        format!(
                            "{} (PID {}){ver} · {} · model {} · health: {} (checked {})",
                            r.kind.label(),
                            r.pid,
                            r.base_url(),
                            r.served_model_id,
                            r.health,
                            r.last_checked,
                        ),
                    )
                }
                Self::Failed(msg) => ("Failed", NoticeTone::ErrorRed, msg.clone()),
            }
        }
    }

    #[derive(Default)]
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

    impl MlxBackendState {
        pub(crate) fn init_input(window: &mut Window, cx: &mut App) -> Option<Entity<InputState>> {
            Some(cx.new(|cx| {
                InputCap::capped_input(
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
            self.phase.is_busy()
        }

        pub(crate) fn needs_probe(&self) -> bool {
            !self.probed && !self.probing
        }

        pub(crate) fn record_health(&mut self, probe: HealthProbeInfo) {
            if let ManagedMlxPhase::Running(r) = &mut self.phase {
                r.health = probe.status.unwrap_or_else(|| "unresponsive".into());
                r.last_checked = chrono::Utc::now().format("%H:%M:%S UTC").to_string();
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

    fn detect_mlx_binaries_readonly(data_dir: &Path) -> MlxDetectionReport {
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
                    let lbl = Format::pick(cellar, "Homebrew (Cellar)", src);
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

    fn spawn_managed_mlx(
        bin: &DetectedMlxBinary,
        model_path: &Path,
        data_dir: &Path,
    ) -> Result<(Child, u16, PathBuf), String> {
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
        Ok((child, port, tmp_dir))
    }

    fn discover_served_model_id(
        kind: ManagedMlxKind,
        port: u16,
        fallback: &str,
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
            .unwrap_or_else(|| fallback.to_string());
        let ver = (kind == ManagedMlxKind::Omlx)
            .then(|| {
                probe
                    .json("/api/status", MAX_HEALTH_BODY_BYTES)
                    .and_then(|st| st["version"].as_str().map(str::to_owned))
            })
            .flatten();
        (served, ver)
    }

    fn poll_child_and_health(
        child: &Arc<Mutex<Option<Child>>>,
        addr: SocketAddr,
        cancel: &AtomicBool,
        check_health: bool,
    ) -> (Option<String>, Option<HealthProbeInfo>) {
        let mut g = child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ex) = g.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
            *g = None;
            return (Some(ex.to_string()), None);
        }
        drop(g);
        let health = check_health.then(|| LoopbackProbe::managed(addr, cancel).health());
        (None, health)
    }

    async fn poll_mlx_bg(
        child: &Arc<Mutex<Option<Child>>>,
        addr: SocketAddr,
        cancel: &Arc<AtomicBool>,
        check_health: bool,
        cx: &AsyncApp,
    ) -> (Option<String>, Option<HealthProbeInfo>) {
        let (ch, cn) = (Arc::clone(child), Arc::clone(cancel));
        cx.background_executor()
            .spawn(async move { poll_child_and_health(&ch, addr, &cn, check_health) })
            .await
    }

    impl WorkspaceWindow {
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
                |dir| detect_mlx_binaries_readonly(&dir),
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
            if sess.locked
                || self.service.is_fixture_mode()
                || self.break_ui_mode(cx) != BreakUiMode::Normal
            {
                return;
            }
            let ent = local_ui_entity(&self.window_id, cx);
            let (kind, bin, model_raw) = {
                let e = &ent.read(cx).engines;
                let k = e.mlx.selected_kind;
                (
                    k,
                    e.mlx
                        .detection
                        .binaries
                        .iter()
                        .find(|b| b.kind == k)
                        .cloned(),
                    read_input_trimmed(&e.inputs.mlx_model_path, cx),
                )
            };
            let Some(bin) = bin else {
                let msg = format!(
                    "{} binary is not installed. Detect runtimes after installing.",
                    kind.label()
                );
                return self.update_local_ui(cx, |s| s.engines.mlx.error = Some(msg));
            };
            if model_raw.is_empty() {
                return self.update_local_ui(cx, |s| {
                    s.engines.mlx.error =
                        Some("Choose a local MLX model folder before starting.".into());
                });
            }
            let model_path = expand_tilde(&model_raw);
            let label = model_path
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
                s.engines.mlx.phase =
                    ManagedMlxPhase::Starting(kind, label.clone(), "Launching…".into());
                s.engines.mlx.handle = Some(ManagedMlxHandle {
                    cancel: Arc::clone(&cancel),
                    child: Arc::clone(&child_slot),
                    _job: None,
                    tmp_dir: None,
                });
                cx.notify();
                s.engines.capture_run(&ent, |e| e.mlx.runtime_gen)
            });
            let svc_gen = sess.service_generation;
            let cancel_bg = Arc::clone(&cancel);
            cx.spawn(async move |weak, cx| {
                let fail = |msg: String, cx: &mut AsyncApp| {
                    run.update(cx, |e| {
                        e.mlx.handle = None;
                        e.mlx.phase = ManagedMlxPhase::Failed(msg.clone());
                        e.mlx.error = Some(msg);
                    });
                    let _ = weak.update(cx, |this, cx| {
                        this.service.set_managed_mlx_endpoint(None);
                        cx.notify();
                    });
                };
                let spawned = cx
                    .background_executor()
                    .spawn(async move {
                        if cancel_bg.load(Ordering::Acquire) {
                            return Err("Cancelled before launch.".into());
                        }
                        spawn_managed_mlx(&bin, &model_path, &data_dir)
                    })
                    .await;
                let (child, port, tmp_dir) = match spawned {
                    Ok(t) => t,
                    Err(e) => return fail(e, cx),
                };
                let pid = child.id();
                let job = ProcessJobObject::attach_pid(pid).ok();
                *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                let ok = run.install(&weak, svc_gen, &cancel, cx, |e| {
                    let h = e.mlx.handle.as_mut()?;
                    h._job = job;
                    h.tmp_dir = Some(tmp_dir.clone());
                    let stage = format!("Waiting for 127.0.0.1:{port}/health…");
                    e.mlx.phase = ManagedMlxPhase::Starting(kind, label.clone(), stage);
                    Some(())
                });
                if !ok {
                    terminate_child_async(&child_slot, Some(tmp_dir));
                    return;
                }
                let _ = weak.update(cx, |_, cx| cx.notify());

                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                let deadline = Instant::now() + MLX_START_TIMEOUT;
                let mut ready = false;
                while Instant::now() < deadline {
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let (exited, health) = poll_mlx_bg(&child_slot, addr, &cancel, true, cx).await;
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(code) = exited {
                        return fail(
                            format!("{} exited before becoming ready ({code}).", kind.label()),
                            cx,
                        );
                    }
                    let health = health.unwrap_or_default();
                    match health.status.as_deref() {
                        Some("ready") => {
                            let (ml, cn) = (label.clone(), Arc::clone(&cancel));
                            let (served, ver) = cx
                                .background_executor()
                                .spawn(
                                    async move { discover_served_model_id(kind, port, &ml, &cn) },
                                )
                                .await;
                            let info = RunningMlx {
                                kind,
                                port,
                                pid,
                                served_model_id: served.clone(),
                                server_version: ver.or(health.version),
                                health: "ready".into(),
                                last_checked: chrono::Utc::now().format("%H:%M:%S UTC").to_string(),
                            };
                            let ep = cloak_desktop_service::ManagedLoopbackEndpoint {
                                base_url: info.base_url(),
                                kind_label: kind.label().to_owned(),
                                model_label: label.clone(),
                                served_model_id: served,
                            };
                            run.update(cx, |e| {
                                e.mlx.phase = ManagedMlxPhase::Running(Box::new(info))
                            });
                            let _ = weak.update(cx, |this, cx| {
                                this.service.set_managed_mlx_endpoint(Some(ep));
                                cx.notify();
                            });
                            ready = true;
                            break;
                        }
                        Some(st @ ("loading" | "warming")) => {
                            let stage = Format::pick(
                                st == "loading",
                                "Loading weights (HTTP 503)…",
                                "Warming KV cache (HTTP 503)…",
                            );
                            run.update(cx, |e| {
                                e.mlx.phase =
                                    ManagedMlxPhase::Starting(kind, label.clone(), stage.into());
                            });
                        }
                        _ => {}
                    }
                    cx.background_executor().timer(MLX_POLL_INTERVAL).await;
                }
                if !ready {
                    return fail(
                        format!("Timed out waiting for {} /health 200 ready.", kind.label()),
                        cx,
                    );
                }
                loop {
                    cx.background_executor().timer(MLX_HEALTH_INTERVAL).await;
                    if cancel.load(Ordering::Acquire) || !run.active(cx, |e| e.mlx.handle.is_some())
                    {
                        return;
                    }
                    let vis = weak
                        .read_with(cx, |t, cx| t.is_local_servers_visible(cx))
                        .unwrap_or(false);
                    let (exited, health) = poll_mlx_bg(&child_slot, addr, &cancel, vis, cx).await;
                    if let Some(code) = exited {
                        return fail(
                            format!("{} exited unexpectedly ({code}).", kind.label()),
                            cx,
                        );
                    }
                    if let Some(h) = health {
                        run.update(cx, |e| e.mlx.record_health(h));
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    }
                }
            })
            .detach();
        }

        fn check_managed_mlx_health_now(&self, cx: &mut Context<Self>) {
            let svc_gen = {
                let sess = self.session.read(cx);
                if sess.locked || self.service.is_fixture_mode() || self.is_any_break_ui_active(cx)
                {
                    return;
                }
                sess.service_generation
            };
            let ent = local_ui_entity(&self.window_id, cx);
            let (addr, cancel, run) = {
                let e = &ent.read(cx).engines;
                let (Some(h), ManagedMlxPhase::Running(r)) = (&e.mlx.handle, &e.mlx.phase) else {
                    return;
                };
                (
                    SocketAddr::from((Ipv4Addr::LOCALHOST, r.port)),
                    Arc::clone(&h.cancel),
                    e.capture_run(&ent, |e| e.mlx.runtime_gen),
                )
            };
            self.spawn_engine_probe(
                svc_gen,
                cancel,
                run,
                move |_, cn| LoopbackProbe::managed(addr, cn).health(),
                |e, probe| e.mlx.record_health(probe),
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
            let probing = live.is_some_and(|s| s.mlx.probing);
            let det = live.map(|s| s.mlx.detection.clone()).unwrap_or_default();
            let selected = ui.engines.mlx.selected_kind;
            let phase = live.map(|s| s.mlx.phase.clone()).unwrap_or_default();
            let model_inp = ui.engines.inputs.mlx_model_path.clone();
            let picks = Self::collect_mlx_model_picks(ui, break_mode);
            let active_bin = det.binaries.iter().find(|b| b.kind == selected);
            let is_running = phase.is_busy();
            let ctrl_dis = locked || fixture || live.is_none();
            let sel_dis = locked || is_running || live.is_none();
            let can_start =
                !ctrl_dis && !is_running && active_bin.is_some_and(|b| b.pin_error.is_none());
            let (badge, tone, detail) = phase.status_summary();
            let engine_sub = if fixture && break_mode == BreakUiMode::Normal {
                "Offline fixture mode active — host runtime detection is skipped.".into()
            } else if let Some(b) = active_bin {
                match &b.pin_error {
                    Some(pe) => format!("{} — blocked: {pe}", b.path.display()),
                    None => format!("Installed · {} · {}", b.source_label, b.path.display()),
                }
            } else if ui.engines.mlx.probed && break_mode == BreakUiMode::Normal {
                format!(
                    "{} not installed (checked Cloak runtime-packs, runtimes, Homebrew, and \
                     ~/.local/bin; unverified symlinks skipped).",
                    selected.label()
                )
            } else {
                "Not checked yet (click Detect Runtimes).".into()
            };
            let running_ep = phase.running_endpoint();
            let stop_url = running_ep.as_ref().map(|(_, u)| u.clone());
            let is_routed = running_ep.as_ref().is_some_and(|(_, u)| {
                ui.engines.config.approved_server_url.as_deref() == Some(u.as_str())
                    && ui.engines.config.routing_enabled
            });
            let mlx_err = live.and_then(|s| s.mlx.error.clone());

            let kind_strip = UiSurface::row_wrap()
                .child(StatusPill::label(badge, tone, cx))
                .children(
                    [
                        ("mlx-kind-serve", ManagedMlxKind::MlxServe),
                        ("mlx-kind-omlx", ManagedMlxKind::Omlx),
                    ]
                    .map(|(id, kind)| {
                        Btn::view(
                            id,
                            kind.label(),
                            choice_kind(selected == kind),
                            sel_dis,
                            move |this, cx| {
                                this.update_local_ui(cx, |s| {
                                    s.engines.mlx.selected_kind = kind;
                                    s.engines.mlx.error = None;
                                });
                            },
                            cx,
                        )
                    }),
                );

            let controls = UiSurface::row_wrap()
                .child(Self::path_button(
                    "mlx-model-browse-btn",
                    "Choose Folder…",
                    EnginePath::Mlx,
                    sel_dis,
                    cx,
                ))
                .child(Btn::v_primary(
                    "mlx-runtime-start-btn",
                    "Start",
                    !can_start,
                    |t, cx| t.start_managed_mlx_runtime(cx),
                    cx,
                ))
                .child(Btn::view(
                    "mlx-runtime-stop-btn",
                    "Stop",
                    Btn::Danger,
                    !is_running,
                    move |t, cx| {
                        t.update_local_ui(cx, |s| s.engines.mlx.stop());
                        t.service.set_managed_mlx_endpoint(None);
                        t.clear_approved_route_if_matching(
                            stop_url.clone(),
                            "Stopped managed MLX runtime and cleared its ephemeral route.",
                            cx,
                        );
                    },
                    cx,
                ))
                .when_some(running_ep, |bar, (kind_lbl, url)| {
                    bar.child(Btn::view(
                        "mlx-runtime-health-btn",
                        "Check Health",
                        Btn::Ghost,
                        ctrl_dis,
                        |t, cx| t.check_managed_mlx_health_now(cx),
                        cx,
                    ))
                    .child(Self::config_button(
                        "mlx-runtime-route-btn",
                        Format::pick(is_routed, "Active in Local Chat", "Use in Local Chat"),
                        choice_kind(!is_routed),
                        is_routed || ctrl_dis,
                        move |c| {
                            let canon = canonicalize_loopback_to_numeric(&url)
                                .ok_or("Refused non-loopback URL.")?;
                            c.approved_server_url = Some(canon.clone());
                            c.approved_server_kind = Some(kind_lbl.clone());
                            c.routing_enabled = true;
                            Ok(format!("Activated {kind_lbl} ({canon}) for local chat."))
                        },
                        cx,
                    ))
                });

            FormPageBuilder::new("studio-mlx-managed-root")
                .bare_section("studio-mlx-managed-group", cx)
                .view_action(
                    "Managed Apple Silicon Runtime (mlx-serve / oMLX)",
                    detail,
                    (
                        "mlx-runtime-detect-btn",
                        Format::pick(probing, "Detecting…", "Detect Runtimes"),
                        Btn::Ghost,
                        probing || ctrl_dis,
                    ),
                    |t, cx| t.trigger_mlx_detection(cx),
                    cx,
                )
                .sub(
                    "Runtime Engine & Installation Status",
                    engine_sub,
                    kind_strip,
                    cx,
                )
                .when(!det.skipped_symlinks.is_empty(), |f| {
                    f.row(UiSurface::quiet(
                        format!(
                            "Skipped symlinked runtime paths: {}",
                            det.skipped_symlinks.join(", ")
                        ),
                        cx,
                    ))
                })
                .rows(engine_notice(
                    "mlx-runtime-err",
                    NoticeTone::ErrorRed,
                    "Managed Runtime Error",
                    mlx_err,
                    cx,
                ))
                .row(UiSurface::input_bar(
                    "mlx-model-path-input",
                    model_inp.as_ref(),
                    controls,
                ))
                .rows(
                    Self::model_quick_picks("mlx-quick-pick", 30, picks, &model_inp, sel_dis, cx)
                        .map(IntoElement::into_any_element),
                )
                .finish(cx)
                .into_any_element()
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct MlxBackendState;

    impl MlxBackendState {
        pub(crate) fn init_input(_w: &mut Window, _cx: &mut App) -> Option<Entity<InputState>> {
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

    async fn poll_mlx_bg(
        child: &Arc<Mutex<Option<Child>>>,
        addr: SocketAddr,
        cancel: &Arc<AtomicBool>,
        check_health: bool,
        cx: &AsyncApp,
    ) -> (Option<String>, Option<HealthProbeInfo>) {
        let (ch, cn) = (Arc::clone(child), Arc::clone(cancel));
        cx.background_executor()
            .spawn(async move { poll_child_and_health(&ch, addr, &cn, check_health) })
            .await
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
