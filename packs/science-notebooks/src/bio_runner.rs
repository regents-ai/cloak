//! BioEmu2-MLX Seatbelt/subprocess runner, local workspace snapshot loader, and file
//! safety helpers for the `science-notebooks` pack.
//!
//! All direct filesystem checks, Seatbelt `sandbox-exec` process invocations, SHA-256 weight
//! verification, and managed child process reaping live here so the GPUI Bio panel stays a
//! pure presentation view.

use anyhow::{Context as _, Result as BioResult, bail, ensure};
use cloak_core::app_platform::{OwnerOnlyJournal, read_bounded_json};
use cloak_core::notebooks::{
    MarimoHubConfig, NotebookDocument, NotebookService, NotebookTemplateKind, load_hub_config,
};
use cloak_core::science::{
    COMPILED_SCIENCE_CONTRACTS, DisclosurePreview, EvidenceState, FileVisibility, LabFileEntry,
    LabRoleAssignment, MOLECULE_LOCAL_CONFIDENTIAL_LABEL, MOLECULE_PRIVATE_ENCRYPTED_LABEL,
    MOLECULE_PRIVATE_UNENCRYPTED_LABEL, MOLECULE_PUBLIC_LABEL, ScienceController, ScienceOpKind,
    ScienceOpPhase, ScienceRuntimeConfig, ScienceWorkspaceSnapshot, StagedSciencePayload,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    FileAccess, open_verified_regular_file, read_bounded_regular_file_if_present,
    write_owner_only_atomically,
};
use cloak_core::{TorSocksResolver, spawn_managed_child};
use cloak_pack_sdk::path_safety::{check_safe_path, ensure_owner_dir, verify_regular_file};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const MOLECULE_SITE: &str = "https://app.molecule.xyz";
// The checked-out code and the large-file download must refer to the same revision.
pub const BIOEMU2_MODEL_URL: &str = "https://huggingface.co/bios-labs/BioEmu2-MLX";
pub const BIOEMU2_REVISION: &str = "798fe717fd5e7592d4fe4b2e6f77c6169927e73f";
pub const BIOEMU2_WEIGHTS: &str = "bioemu2-preview-float32.safetensors";
pub const BIOEMU2_WEIGHTS_SHA256: &str =
    "bdd559d0976546c78418940ccd02d4a87070573f761c3db62ee94008c28ca9d0";
pub const TOR_NEEDED: &str = "Start managed Tor before installing BioEmu2-MLX.";

const TOOL_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";
const SANDBOX: &str = "/usr/bin/sandbox-exec";
const REPARSE_ERR: &str = "Choose a file outside linked folders.";
// Only take the local-file path advertised by the installed command. Omitting
// the alignment lets upstream start a remote lookup, even for a single sequence.
const LOCAL_MSA_FLAGS: &[&str] = &["--msa", "--msa-file", "--msa-path", "--a3m"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BioRunnerAction {
    Install,
    Sample,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BioRunnerPosture {
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_available: bool,
    pub locked: bool,
}

impl BioRunnerPosture {
    pub fn links_allowed(self) -> bool {
        !self.locked && !self.offline && self.profile != SecurityProfile::LocalOnly
    }
}

/// Host context supplied by Core Cloak when running Bio workspace reads or runner tasks.
pub struct BioRunEnv<'a> {
    pub data_dir: &'a Path,
    pub posture: BioRunnerPosture,
    pub fixture_mode: bool,
    pub tor_endpoint: Option<String>,
    pub tokio_handle: tokio::runtime::Handle,
    pub check_alive: &'a (dyn Fn() -> BioResult<()> + Send + Sync),
}

impl BioRunEnv<'_> {
    pub fn check(&self) -> BioResult<()> {
        (self.check_alive)()
    }
}

#[derive(Clone, Debug)]
pub struct BioRunnerProbe {
    pub git: Option<PathBuf>,
    pub uv: Option<PathBuf>,
    pub python: Option<PathBuf>,
    pub installed: bool,
    pub local_alignment: bool,
    pub problem: Option<String>,
}

/// Read-only snapshot bundle returned to the Bio workbench view.
pub struct BioWorkspaceData {
    pub notebooks: Vec<NotebookDocument>,
    pub hub_config: MarimoHubConfig,
    pub require_tor: bool,
    pub clean_uploads: BTreeMap<String, String>,
    pub snapshot: ScienceWorkspaceSnapshot,
    pub lab_files: BTreeMap<String, Vec<LabFileEntry>>,
    pub lab_roles: BTreeMap<String, Vec<LabRoleAssignment>>,
    pub runner: Option<BioRunnerProbe>,
}

pub fn check_bio_path(path: &Path) -> BioResult<()> {
    check_safe_path(path, REPARSE_ERR).map_err(anyhow::Error::msg)
}

pub fn validate_bio_regular_file(path: &Path) -> BioResult<()> {
    verify_regular_file(path, REPARSE_ERR).map_err(anyhow::Error::msg)
}

fn owner_dir(path: &Path) -> BioResult<()> {
    ensure_owner_dir(path, REPARSE_ERR).map_err(anyhow::Error::msg)
}

pub fn is_apple_silicon() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

pub fn count_compiled_contracts(ev: EvidenceState) -> usize {
    COMPILED_SCIENCE_CONTRACTS
        .iter()
        .filter(|e| e.evidence_state == ev)
        .count()
}

pub fn scan_is_clean(p: &DisclosurePreview) -> bool {
    let s = &p.leak_scan;
    s.passed && !s.binary_unscanned && s.corpus_overlap_hits.is_empty()
}

pub fn lab_file_visibility_label(f: &LabFileEntry) -> &'static str {
    match f.visibility {
        FileVisibility::Public => MOLECULE_PUBLIC_LABEL,
        FileVisibility::PrivateEncryptedLocally if f.encrypted_locally => {
            MOLECULE_PRIVATE_ENCRYPTED_LABEL
        }
        FileVisibility::PrivateEncryptedLocally => MOLECULE_PRIVATE_UNENCRYPTED_LABEL,
        FileVisibility::LocalConfidential
            if f.encryption_label == MOLECULE_PRIVATE_UNENCRYPTED_LABEL =>
        {
            MOLECULE_PRIVATE_UNENCRYPTED_LABEL
        }
        FileVisibility::LocalConfidential => MOLECULE_LOCAL_CONFIDENTIAL_LABEL,
    }
}

pub fn validate_bio_sequence_ext(path: &Path) -> BioResult<()> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        matches!(ext.as_str(), "a3m" | "fasta" | "fa"),
        "Choose a local .a3m, .fasta or .fa file."
    );
    Ok(())
}

fn tool(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    std::env::split_paths(TOOL_PATH)
        .chain(home)
        .filter_map(|d| fs::canonicalize(d.join(name)).ok())
        .find(|p| p.is_absolute() && p.is_file())
}

fn local_alignment_flag(pack: &Path) -> BioResult<Option<&'static str>> {
    let path = pack.join("local-alignment");
    check_bio_path(&path)?;
    let flag = read_bounded_regular_file_if_present(&path, 48, "Local alignment option")?;
    Ok(LOCAL_MSA_FLAGS
        .iter()
        .copied()
        .find(|n| Some(n.as_bytes()) == flag.as_deref()))
}

impl BioRunnerProbe {
    pub fn read(dir: &Path) -> Self {
        let pack = dir.join("packs/bioemu2-mlx");
        let ready = Self::installed(&pack);
        Self {
            git: tool("git"),
            uv: tool("uv"),
            python: tool("python3"),
            installed: matches!(ready, Ok(true)),
            local_alignment: local_alignment_flag(&pack).is_ok_and(|f| f.is_some()),
            problem: ready.err().map(|e| e.to_string()),
        }
    }

    fn installed(pack: &Path) -> BioResult<bool> {
        let extra = [
            "repo",
            ".venv",
            ".venv/bin/python3",
            "source-revision",
            "local-alignment",
            "revision",
            "python",
        ];
        let req = [
            "repo/pyproject.toml",
            ".venv/pyvenv.cfg",
            ".venv/bin/python",
            ".venv/bin/mdconvert",
            ".venv/bin/bioemu2-mlx",
        ];
        for n in extra.iter().chain(&req) {
            check_bio_path(&pack.join(n))?;
        }
        let weights = pack.join("repo").join(BIOEMU2_WEIGHTS);
        check_bio_path(&weights)?;
        let rev =
            read_bounded_regular_file_if_present(&pack.join("revision"), 128, "BioEmu2 revision")?;
        let ok = weights.is_file() && req.iter().all(|n| pack.join(n).is_file());
        Ok(rev.as_deref() == Some(BIOEMU2_REVISION.as_bytes()) && ok)
    }

    pub fn install_blocker(&self, p: BioRunnerPosture, tor: bool) -> Option<&str> {
        if let Some(e) = &self.problem {
            Some(e)
        } else if !p.links_allowed() {
            Some(
                "Installation needs network access. Turn off Offline and leave Local Only to download the pack.",
            )
        } else if tor && !p.tor_available {
            Some(TOR_NEEDED)
        } else if self.git.is_none() || (self.uv.is_none() && self.python.is_none()) {
            Some("Install Git and either uv or Python 3.12 or newer, then refresh Local.")
        } else {
            None
        }
    }
}

pub fn open_science_controller(
    data_dir: &Path,
    posture: BioRunnerPosture,
    tor_endpoint: Option<&str>,
) -> BioResult<ScienceController> {
    let cfg_p = data_dir.join("science/config.json");
    check_bio_path(&cfg_p)?;
    let cfg = read_bounded_json::<ScienceRuntimeConfig>(&cfg_p, 1024 * 1024)?.unwrap_or_default();
    let mut ctrl = ScienceController::open(data_dir)?;
    ctrl.config = cfg;
    let (port, unix) = match tor_endpoint {
        Some(u)
            if u.starts_with("socks5h://127.0.0.1:") || u.starts_with("socks5://127.0.0.1:") =>
        {
            (u.rsplit(':').next().and_then(|v| v.parse().ok()), None)
        }
        Some(u) => (None, Some(u.trim_start_matches("unix://").to_owned())),
        None => (None, None),
    };
    ctrl.sync_runtime_gate(posture.profile, posture.offline, port, unix);
    Ok(ctrl)
}

pub fn read_science_workspace(env: &BioRunEnv<'_>) -> BioResult<BioWorkspaceData> {
    let ep = env
        .tor_endpoint
        .as_deref()
        .filter(|_| env.posture.tor_available && env.posture.links_allowed());
    let ctrl = open_science_controller(env.data_dir, env.posture, ep)?;
    let snapshot = ctrl.snapshot()?;
    // Proposals can also arrive from an agent. Check the frozen scan, not just ready_for_review.
    let mut clean_uploads = BTreeMap::new();
    let has_staged = snapshot.operations.iter().any(|op| {
        op.kind == ScienceOpKind::MoleculeStageUpload && op.phase == ScienceOpPhase::Prepared
    });
    if has_staged {
        let path = env.data_dir.join("science/staged-uploads.json");
        check_bio_path(&path)?;
        for st in OwnerOnlyJournal::<Vec<StagedSciencePayload>>::new(path).load_read_only()? {
            if st.ready_for_review && scan_is_clean(&st.disclosure) {
                clean_uploads.insert(st.stage_id, st.frozen_sha256);
            }
        }
    }
    let (mut lab_files, mut lab_roles) = (BTreeMap::new(), BTreeMap::new());
    for lab in &snapshot.labs {
        env.check()?;
        lab_files.insert(lab.lab_id.clone(), ctrl.list_files(&lab.lab_id)?);
        lab_roles.insert(lab.lab_id.clone(), ctrl.list_roles(&lab.lab_id)?);
    }
    env.check()?;
    Ok(BioWorkspaceData {
        notebooks: NotebookService::open_live(env.data_dir)?.list().to_vec(),
        hub_config: load_hub_config(env.data_dir),
        require_tor: ctrl.config.require_tor,
        clean_uploads,
        snapshot,
        lab_files,
        lab_roles,
        runner: is_apple_silicon().then(|| BioRunnerProbe::read(env.data_dir)),
    })
}

pub fn create_bioemu2_studio_notebook(env: &BioRunEnv<'_>, path: &Path) -> BioResult<String> {
    validate_bio_regular_file(path)?;
    let mut nbs = NotebookService::open_live(env.data_dir)?;
    env.check()?;
    let doc = nbs.create_from_template(NotebookTemplateKind::BioEmu2Mlx, None)?;
    env.check()?;
    nbs.attach_file(
        &doc.document_id,
        path,
        "BioEmu2 samples",
        true,
        false,
        false,
    )?;
    Ok(doc.document_id)
}

pub fn run_bioemu2_pack(
    env: &BioRunEnv<'_>,
    action: BioRunnerAction,
    input: Option<PathBuf>,
    samples: u8,
    progress: smol::channel::Sender<String>,
) -> BioResult<Option<PathBuf>> {
    let ok_host = is_apple_silicon() && !env.fixture_mode;
    ensure!(ok_host, "This runner requires an Apple Silicon Mac.");
    let (pack, tools) = (
        env.data_dir.join("packs/bioemu2-mlx"),
        BioRunnerProbe::read(env.data_dir),
    );
    if let Some(err) = &tools.problem {
        bail!("{err}");
    }
    let ep = env
        .tor_endpoint
        .as_deref()
        .filter(|_| env.posture.tor_available && env.posture.links_allowed());
    let req_tor = env.posture.profile == SecurityProfile::AnonCloud
        || open_science_controller(env.data_dir, env.posture, ep)?
            .config
            .require_tor;
    if action == BioRunnerAction::Install {
        if let Some(r) = tools.install_blocker(env.posture, req_tor) {
            bail!("{r}");
        }
        env.check()?;
        owner_dir(&env.data_dir.join("packs"))?;
        owner_dir(&pack)?;
    } else {
        env.check()?;
        ensure!(tools.installed, "Install BioEmu2-MLX before sampling.");
    }
    // One installer or sampler per pack, including other windows and a still-reaping child.
    let lock_p = pack.join("runner.lock");
    check_bio_path(&lock_p)?;
    let lock = open_verified_regular_file(&lock_p, FileAccess::Lock, "BioEmu2 runner")?
        .context("Cannot acquire the BioEmu2 runner lock.")?;
    lock.try_lock()
        .map_err(|_| anyhow::anyhow!("The local runner is busy. Wait a moment and retry."))?;
    env.check()?;
    let home = tempfile::tempdir_in(&pack)?;
    let resolver;
    let proxy = if action == BioRunnerAction::Install && req_tor {
        resolver = TorSocksResolver::new(env.tor_endpoint.clone());
        let _entered = env.tokio_handle.enter();
        Some(
            resolver
                .resolve_proxy_url(TOR_NEEDED)
                .map_err(anyhow::Error::msg)?,
        )
    } else {
        None
    };
    let runner = Runner {
        env,
        progress,
        home: home.path(),
        proxy,
    };
    match action {
        BioRunnerAction::Install => runner.install(&pack, &tools).map(|()| None),
        BioRunnerAction::Sample => {
            let f = input.context("Choose a local alignment or sequence file.")?;
            runner.sample(&pack, &f, samples).map(Some)
        }
    }
}

struct Runner<'a> {
    env: &'a BioRunEnv<'a>,
    progress: smol::channel::Sender<String>,
    home: &'a Path,
    proxy: Option<String>,
}

impl Runner<'_> {
    fn command(&self, program: &Path, offline: bool) -> BioResult<Command> {
        let mut cmd = if offline || self.proxy.is_some() {
            let mut prof = "(version 1)(allow default)(deny network*)".to_owned();
            if !offline {
                let port = self
                    .proxy
                    .as_deref()
                    .and_then(|s| s.strip_prefix("socks5h://127.0.0.1:")?.parse::<u16>().ok())
                    .filter(|p| *p != 0)
                    .context(TOR_NEEDED)?;
                prof += &format!("(allow network-outbound (remote ip \"127.0.0.1:{port}\"))");
            }
            let mut sb = Command::new(SANDBOX);
            sb.args(["-p", &prof]).arg(program);
            sb
        } else {
            Command::new(program)
        };
        const BASE_ENV: [(&str, &str); 9] = [
            ("PATH", TOOL_PATH),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_LFS_SKIP_SMUDGE", "1"),
            ("UV_NO_CONFIG", "1"),
            ("PIP_CONFIG_FILE", "/dev/null"),
            ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
            ("HF_HUB_DISABLE_TELEMETRY", "1"),
        ];
        cmd.env_clear()
            .current_dir(self.home)
            .env("HOME", self.home)
            .env("TMPDIR", self.home)
            .envs(BASE_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if offline {
            let off = [
                "HF_HUB_OFFLINE",
                "BIOEMU2_MLX_NO_SERVER",
                "UV_OFFLINE",
                "PIP_NO_INDEX",
            ];
            cmd.envs(off.map(|k| (k, "1")));
        } else if let Some(p) = &self.proxy {
            let prx = [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ];
            cmd.envs(prx.map(|k| (k, p)));
        }
        Ok(cmd)
    }

    fn run(&self, mut cmd: Command, phase: &str, download: Option<&Path>) -> BioResult<()> {
        self.env.check()?;
        let _ = self.progress.try_send(phase.to_owned());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        let mut child =
            spawn_managed_child(cmd).with_context(|| format!("Could not start {phase}"))?;
        let mut last_mb = 0;
        loop {
            match self
                .env
                .check()
                .and_then(|_| child.try_wait().map_err(Into::into))
            {
                Ok(Some(exit)) => {
                    ensure!(
                        exit.success(),
                        "{phase} stopped ({exit}). Check the runtime and try again."
                    );
                    return Ok(());
                }
                Ok(None) => {
                    if let Some(p) = download
                        && let Ok(m) = fs::symlink_metadata(p)
                        && m.len() / 1_000_000 != last_mb
                    {
                        last_mb = m.len() / 1_000_000;
                        let _ = self.progress.try_send(format!("{phase} · {last_mb} MB"));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(error) => {
                    // Kill process-group helpers before reaping leader while PID cannot be recycled.
                    #[cfg(unix)]
                    if let Ok(pid) = i32::try_from(child.id())
                        && pid > 1
                    {
                        unsafe extern "C" {
                            fn kill(pid: i32, signal: i32) -> i32;
                        }
                        // SAFETY: process_group(0) above makes this child's PID its group ID.
                        unsafe {
                            let _ = kill(-pid, 9);
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            }
        }
    }

    fn install(&self, pack: &Path, tools: &BioRunnerProbe) -> BioResult<()> {
        let git = tools
            .git
            .as_deref()
            .context("Install Git and refresh Local.")?;
        let (repo, venv, marker) = (
            pack.join("repo"),
            pack.join(".venv"),
            pack.join("source-revision"),
        );
        let (python, weights) = (venv.join("bin/python"), repo.join(BIOEMU2_WEIGHTS));
        check_bio_path(&marker)?;
        if !repo.try_exists()? {
            let co = self.home.join("repo");
            let mut c = self.command(git, false)?;
            c.args(["clone", "--no-checkout", "--", BIOEMU2_MODEL_URL])
                .arg(&co);
            self.run(c, "Downloading BioEmu2-MLX", None)?;
            let mut c = self.command(git, true)?;
            let co_args = [
                "-c",
                "core.symlinks=false",
                "checkout",
                "--detach",
                BIOEMU2_REVISION,
            ];
            c.arg("-C").arg(&co).args(co_args);
            self.run(c, "Checking out the pinned release", None)?;
            self.env.check()?;
            validate_bio_regular_file(&co.join("pyproject.toml"))?;
            write_owner_only_atomically(&marker, BIOEMU2_REVISION.as_bytes())?;
            fs::rename(co, &repo)?;
        }
        let ver = read_bounded_regular_file_if_present(&marker, 128, "BioEmu2 source revision")?;
        ensure!(
            ver.as_deref() == Some(BIOEMU2_REVISION.as_bytes()),
            "The existing BioEmu2 folder has an unknown revision."
        );
        validate_bio_regular_file(&repo.join("pyproject.toml"))?;
        validate_bio_regular_file(&weights)?;
        self.env.check()?;
        owner_dir(&venv)?;
        check_bio_path(&python)?;
        let mut cr = if let Some(uv) = &tools.uv {
            let mut c = self.command(uv, false)?;
            c.env("UV_PYTHON_INSTALL_DIR", pack.join("python"));
            c.args(["run", "--no-project", "--python", "3.12", "python"]);
            c
        } else {
            let py = tools
                .python
                .as_deref()
                .context("Install Python 3.12 or uv.")?;
            self.command(py, false)?
        };
        cr.args(["-I", "-m", "venv", "--copies"]).arg(&venv);
        self.run(cr, "Creating the isolated Python environment", None)?;
        validate_bio_regular_file(&python)?;
        validate_bio_regular_file(&venv.join("pyvenv.cfg"))?;
        let mut inst = if let Some(uv) = &tools.uv {
            let mut c = self.command(uv, false)?;
            c.args(["pip", "install", "--python"]).arg(&python);
            c
        } else {
            let mut c = self.command(&python, false)?;
            c.args(["-I", "-m", "pip", "install"]);
            c
        };
        inst.args(["mdtraj", "-e"]).arg(&repo);
        self.run(inst, "Installing BioEmu2-MLX and its dependencies", None)?;
        self.inspect_sampler(pack)?;
        self.env.check()?;
        let sha = cloak_core::trust_bundle::sha256_file_hex;
        if sha(&weights)? != BIOEMU2_WEIGHTS_SHA256 {
            let (tmp, url) = (
                self.home.join(BIOEMU2_WEIGHTS),
                format!("{BIOEMU2_MODEL_URL}/resolve/{BIOEMU2_REVISION}/{BIOEMU2_WEIGHTS}"),
            );
            let mut fetch = self.command(Path::new("/usr/bin/curl"), false)?;
            let args = [
                "--disable",
                "--fail",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--output",
            ];
            fetch.args(args).arg(&tmp).arg(url);
            self.run(fetch, "Downloading weights", Some(&tmp))?;
            validate_bio_regular_file(&tmp)?;
            let _ = self.progress.try_send("Verifying SHA-256…".into());
            ensure!(
                sha(&tmp)? == BIOEMU2_WEIGHTS_SHA256,
                "The weight checksum did not match. Retry the download."
            );
            self.env.check()?;
            check_bio_path(&weights)?;
            fs::rename(tmp, &weights)?;
        }
        self.env.check()?;
        write_owner_only_atomically(&pack.join("revision"), BIOEMU2_REVISION.as_bytes())?;
        Ok(())
    }

    fn inspect_sampler(&self, pack: &Path) -> BioResult<()> {
        let (help_p, bin) = (
            self.home.join("sample-help"),
            pack.join(".venv/bin/bioemu2-mlx"),
        );
        validate_bio_regular_file(&bin)?;
        validate_bio_regular_file(&pack.join(".venv/bin/mdconvert"))?;
        let mut cmd = self.command(&bin, true)?;
        cmd.args(["sample", "--help"])
            .stdout(fs::File::create_new(&help_p)?);
        self.run(cmd, "Checking offline alignment support", None)?;
        let raw = read_bounded_regular_file_if_present(&help_p, 256 * 1024, "Sampler options")?
            .unwrap_or_default();
        let opts = std::str::from_utf8(&raw)?;
        let flag = LOCAL_MSA_FLAGS.iter().copied().find(|n| {
            opts.split_ascii_whitespace()
                .any(|w| w.trim_matches(['[', ']', ',']) == *n)
        });
        self.env.check()?;
        let flag = flag.context(
            "This sampler does not advertise local alignment input. \
             Installation stopped before downloading weights.",
        )?;
        let path = pack.join("local-alignment");
        check_bio_path(&path)?;
        write_owner_only_atomically(&path, flag.as_bytes())?;
        Ok(())
    }

    fn sample(&self, pack: &Path, file: &Path, count: u8) -> BioResult<PathBuf> {
        let flag = local_alignment_flag(pack)?
            .context("The installed sampler has no local alignment option.")?;
        validate_bio_sequence_ext(file)?;
        validate_bio_regular_file(file)?;
        let raw = read_bounded_regular_file_if_present(file, 16 * 1024 * 1024, "Alignment")?
            .context("The alignment file is no longer available.")?;
        let text = std::str::from_utf8(&raw).context("Choose a text alignment or FASTA file.")?;
        let mut lines = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'));
        ensure!(
            lines.next().is_some_and(|h| h.starts_with('>')),
            "The file needs a FASTA header."
        );
        let query: String = lines.take_while(|l| !l.starts_with('>')).collect();
        let ok_q = !query.is_empty() && query.bytes().all(|b| b.is_ascii_alphabetic());
        ensure!(ok_q, "Choose a single ungapped protein query.");
        let aln = self.home.join("input.a3m");
        self.env.check()?;
        write_owner_only_atomically(&aln, &raw)?;
        let bin = pack.join(".venv/bin/bioemu2-mlx");
        validate_bio_regular_file(&bin)?;
        let _ = self.progress.try_send("Verifying local weights…".into());
        let w_sha =
            cloak_core::trust_bundle::sha256_file_hex(&pack.join("repo").join(BIOEMU2_WEIGHTS))?;
        ensure!(
            w_sha == BIOEMU2_WEIGHTS_SHA256,
            "The local weights changed. Reinstall the pack before sampling."
        );
        let out = self.home.join("output");
        let mut cmd = self.command(&bin, true)?;
        let seq = query.to_ascii_uppercase();
        cmd.args(["sample", "--sequence", &seq, "--no-server", flag])
            .arg(&aln)
            .args(["--num-samples", &count.to_string(), "--out"])
            .arg(&out);
        self.run(cmd, "Sampling with network access off", None)?;
        let pdb = out.join("samples.pdb");
        check_bio_path(&pdb)?;
        if !pdb.try_exists()? {
            let (traj, topo, conv) = (
                out.join("samples.xtc"),
                out.join("topology.cif"),
                pack.join(".venv/bin/mdconvert"),
            );
            for p in [&traj, &topo, &conv] {
                validate_bio_regular_file(p)?;
            }
            let mut cmd = self.command(&conv, true)?;
            cmd.arg("-t").arg(topo).arg("-o").arg(&pdb).arg(traj);
            self.run(cmd, "Converting local samples to PDB", None)?;
        }
        validate_bio_regular_file(&pdb)?;
        let bytes = read_bounded_regular_file_if_present(&pdb, 16 * 1024 * 1024, "Sample PDB")?
            .context("The sampler did not produce a PDB file.")?;
        let has_atoms = bytes
            .split(|b| *b == b'\n')
            .any(|l| l.starts_with(b"ATOM  "));
        ensure!(has_atoms, "The sample has no readable atoms.");
        self.env.check()?;
        let runs = self.env.data_dir.join("science/bioemu2-runs");
        owner_dir(&runs)?;
        let run = runs.join(chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ").to_string());
        fs::create_dir(&run)?;
        let final_p = run.join("samples.pdb");
        check_bio_path(&final_p)?;
        self.env.check()?;
        write_owner_only_atomically(&final_p, &bytes)?;
        Ok(final_p)
    }
}
