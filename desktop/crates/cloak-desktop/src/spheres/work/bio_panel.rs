//! Local, human-operated science workspace. The snapshot, edits, picker and managed
//! runner share one invalidatable slot so a stale read cannot replace an edit.

use super::panels::snapshot_prompt;
use super::pick;
use super::schema::WorkTabId;
use super::shell::app_shell::{WorkPosture, choice_set, spawn_blocking_guarded, spawn_path_picker};
use super::state::{BioLocalReadout, Cx, WorkWorkbenchView};
use crate::integration_shell::wipe_secret_string;
use crate::spheres::local::reject_windows_reparse_points;
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use crate::state::{AppSession, GuardToken};
use anyhow::{Context as _, Result as BioResult, bail, ensure};
use cloak_core::app_platform::{OwnerOnlyJournal, read_bounded_json};
use cloak_core::notebooks::{
    NotebookService, NotebookTemplateKind, load_hub_config, notebook_template_catalog,
};
use cloak_core::science::{
    BioResearchRequest, COMPILED_SCIENCE_CONTRACTS, DisclosurePreview, EvidenceState,
    FileVisibility, LEGAL_OWNERSHIP_WARNING, MOLECULE_LOCAL_CONFIDENTIAL_LABEL,
    MOLECULE_PRIVATE_ENCRYPTED_LABEL, MOLECULE_PRIVATE_UNENCRYPTED_LABEL, MOLECULE_PUBLIC_LABEL,
    MoleculeLab, MoleculeRole, OpenLabsProject, RIGHTS_INTERPRETATION_NOT_COMPUTED,
    ScienceController, ScienceError, ScienceIdentityKind, ScienceOpKind, ScienceOpPhase,
    ScienceOperation, SciencePrivacyProfile, ScienceRuntimeConfig, ScienceWorkspaceSnapshot,
    StagedSciencePayload, validate_scientific_safety_request,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    FileAccess, make_owner_only_dir, open_verified_regular_file,
    read_bounded_regular_file_if_present, reject_symlink_path, write_owner_only_atomically,
};
use cloak_core::{TorSocksResolver, spawn_managed_child};
use cloak_desktop_service::DesktopService;
use cloak_platform::PlatformCapabilities;
use cloak_platform::chrome::{CloakDestination, LocalSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, ConfirmSheet, EmptyState, FormPageBuilder as Fpb, Format,
    InputCap, MetricStrip, NoticeTone as NT, PostureBanner, Row, UiSurface as Ui,
};
use gpui_kit::component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState, TextareaState},
};
use gpui_kit::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MOLECULE_SITE: &str = "https://app.molecule.xyz";
// The checked-out code and the large-file download must refer to the same revision.
const MODEL_URL: &str = "https://huggingface.co/bios-labs/BioEmu2-MLX";
const REVISION: &str = "798fe717fd5e7592d4fe4b2e6f77c6169927e73f";
const WEIGHTS: &str = "bioemu2-preview-float32.safetensors";
const WEIGHTS_SHA256: &str = "bdd559d0976546c78418940ccd02d4a87070573f761c3db62ee94008c28ca9d0";
const TOOL_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";
const TOR_NEEDED: &str = "Start managed Tor before installing BioEmu2-MLX.";
const SANDBOX: &str = "/usr/bin/sandbox-exec";
// Only take the local-file path advertised by the installed command. Omitting
// the alignment lets upstream start a remote lookup, even for a single sequence.
const LOCAL_MSA_FLAGS: &[&str] = &["--msa", "--msa-file", "--msa-path", "--a3m"];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum BioTab {
    #[default]
    Explore,
    Research,
    Labs,
    Funding,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunnerAction {
    Install,
    Sample,
}

struct BioInputs {
    fields: [Entity<InputState>; 5], // 0: query, 1: title, 2: lab, 3: file_name, 4: terms
    areas: [Entity<TextareaState>; 2], // 0: note, 1: text
    window: AnyWindowHandle,
}

struct Secret(String);
impl Drop for Secret {
    fn drop(&mut self) {
        wipe_secret_string(&mut self.0);
    }
}

#[derive(Default)]
pub(crate) struct BioPanelState {
    tab: BioTab,
    inputs: Option<BioInputs>,
    key: Option<(ScienceIdentityKind, Entity<InputState>)>,
    results: Option<Vec<OpenLabsProject>>,
    disclosure: Option<DisclosurePreview>,
    selected_lab_id: Option<String>,
    source: Option<PathBuf>,
    stage: Option<StagedSciencePayload>,
    sequence: Option<PathBuf>,
    samples: Option<u8>,
    output: Option<PathBuf>,
    running: Option<RunnerAction>,
    progress: Option<String>,
    retry: Option<RunnerAction>,
    confirm_delete: Option<String>,
}

impl BioPanelState {
    fn clear_key(&mut self, cx: &mut App) {
        if let Some((_, f)) = self.key.take()
            && let Some(i) = &self.inputs
        {
            let win = i.window;
            // Window updates must happen outside the active render.
            cx.defer(move |cx| {
                let _ = cx.update_window(win, |_, w, cx| {
                    f.update(cx, |s, cx| s.set_value("", w, cx));
                });
            });
        }
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        self.clear_key(cx);
        if let Some(i) = self.inputs.take() {
            cx.defer(move |cx| {
                let _ = cx.update_window(i.window, |_, w, cx| {
                    for f in i.fields {
                        f.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                    for a in i.areas {
                        a.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                });
            });
        }
        *self = Self::default();
    }

    fn selected_lab<'a>(&self, snap: &'a ScienceWorkspaceSnapshot) -> Option<&'a MoleculeLab> {
        snap.labs
            .iter()
            .find(|l| Some(l.lab_id.as_str()) == self.selected_lab_id.as_deref())
            .or_else(|| snap.labs.first())
    }
}

fn check_path(path: &Path) -> BioResult<()> {
    reject_symlink_path(path)?;
    reject_windows_reparse_points(path, "Choose a file outside linked folders.")
        .map_err(anyhow::Error::msg)
}

fn regular_file(path: &Path) -> BioResult<()> {
    check_path(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "Choose a regular file."
    );
    Ok(())
}

fn owner_dir(path: &Path) -> BioResult<()> {
    check_path(path)?;
    make_owner_only_dir(path)?;
    Ok(())
}

fn apple_silicon() -> bool {
    PlatformCapabilities::current().is_macos() && cfg!(target_arch = "aarch64")
}

fn count_contracts(ev: EvidenceState) -> usize {
    COMPILED_SCIENCE_CONTRACTS
        .iter()
        .filter(|e| e.evidence_state == ev)
        .count()
}

fn scan_clean(p: &DisclosurePreview) -> bool {
    let s = &p.leak_scan;
    s.passed && !s.binary_unscanned && s.corpus_overlap_hits.is_empty()
}

fn file_label(f: &cloak_core::science::LabFileEntry) -> &'static str {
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

fn check_seq_ext(path: &Path) -> BioResult<()> {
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
    check_path(&path)?;
    let flag = read_bounded_regular_file_if_present(&path, 48, "Local alignment option")?;
    Ok(LOCAL_MSA_FLAGS
        .iter()
        .copied()
        .find(|n| Some(n.as_bytes()) == flag.as_deref()))
}

fn pnote(p: Fpb, s: impl Into<SharedString>, cx: &App) -> Fpb {
    p.row(EmptyState::padded_quiet(s, cx))
}

fn psel(p: Fpb, id: impl Into<SharedString>, t: &str, v: String, m: bool, cx: &App) -> Fpb {
    p.selectable(id, t.to_owned(), v, m, div(), cx)
}

#[derive(Clone, Debug)]
pub(crate) struct RunnerProbe {
    git: Option<PathBuf>,
    uv: Option<PathBuf>,
    python: Option<PathBuf>,
    installed: bool,
    local_alignment: bool,
    problem: Option<String>,
}

impl RunnerProbe {
    fn read(dir: &Path) -> Self {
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
            check_path(&pack.join(n))?;
        }
        let weights = pack.join("repo").join(WEIGHTS);
        check_path(&weights)?;
        let rev =
            read_bounded_regular_file_if_present(&pack.join("revision"), 128, "BioEmu2 revision")?;
        let ok = weights.is_file() && req.iter().all(|n| pack.join(n).is_file());
        Ok(rev.as_deref() == Some(REVISION.as_bytes()) && ok)
    }

    fn install_blocker(&self, p: WorkPosture, tor: bool) -> Option<&str> {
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

pub(super) struct BioJob {
    pub(super) dir: PathBuf,
    service: DesktopService,
    posture: WorkPosture,
    cancelled: Arc<AtomicBool>,
}

impl BioJob {
    pub(super) fn check(&self) -> BioResult<()> {
        let same = self
            .service
            .snapshot()
            .is_ok_and(|s| WorkPosture::from_snapshot(&s) == self.posture);
        let ok = !self.cancelled.load(Ordering::Acquire) && !self.posture.locked && same;
        ensure!(ok, "The session changed. Try again.");
        Ok(())
    }

    fn controller(&self) -> BioResult<ScienceController> {
        let cfg_p = self.dir.join("science/config.json");
        check_path(&cfg_p)?;
        let cfg =
            read_bounded_json::<ScienceRuntimeConfig>(&cfg_p, 1024 * 1024)?.unwrap_or_default();
        let mut ctrl = ScienceController::open(&self.dir)?;
        ctrl.config = cfg;
        let p = self.posture;
        let ep = self
            .service
            .discover_managed_tor_endpoint(p.tor_available && p.links_allowed());
        let (port, unix) = match ep.as_deref() {
            Some(u)
                if u.starts_with("socks5h://127.0.0.1:")
                    || u.starts_with("socks5://127.0.0.1:") =>
            {
                (u.rsplit(':').next().and_then(|v| v.parse().ok()), None)
            }
            Some(u) => (None, Some(u.trim_start_matches("unix://").to_owned())),
            None => (None, None),
        };
        ctrl.sync_runtime_gate(p.profile, p.offline, port, unix);
        Ok(ctrl)
    }

    pub(super) fn read_workspace(&self) -> BioResult<BioLocalReadout> {
        let ctrl = self.controller()?;
        let snapshot = ctrl.snapshot()?;
        // Proposals can also arrive from an agent. Check the frozen scan, not just ready_for_review.
        let mut clean_uploads = BTreeMap::new();
        let has_staged = snapshot.operations.iter().any(|op| {
            op.kind == ScienceOpKind::MoleculeStageUpload && op.phase == ScienceOpPhase::Prepared
        });
        if has_staged {
            let path = self.dir.join("science/staged-uploads.json");
            check_path(&path)?;
            for st in OwnerOnlyJournal::<Vec<StagedSciencePayload>>::new(path).load_read_only()? {
                if st.ready_for_review && scan_clean(&st.disclosure) {
                    clean_uploads.insert(st.stage_id, st.frozen_sha256);
                }
            }
        }
        let (mut lab_files, mut lab_roles) = (BTreeMap::new(), BTreeMap::new());
        for lab in &snapshot.labs {
            self.check()?;
            lab_files.insert(lab.lab_id.clone(), ctrl.list_files(&lab.lab_id)?);
            lab_roles.insert(lab.lab_id.clone(), ctrl.list_roles(&lab.lab_id)?);
        }
        self.check()?;
        Ok(BioLocalReadout {
            notebooks: NotebookService::open_live(&self.dir)?.list().to_vec(),
            hub_config: load_hub_config(&self.dir),
            require_tor: ctrl.config.require_tor,
            clean_uploads,
            snapshot,
            lab_files,
            lab_roles,
            runner: apple_silicon().then(|| RunnerProbe::read(&self.dir)),
        })
    }

    fn run_pack(
        &self,
        action: RunnerAction,
        input: Option<PathBuf>,
        samples: u8,
        progress: smol::channel::Sender<String>,
    ) -> BioResult<Option<PathBuf>> {
        let ok_host = apple_silicon() && !self.service.is_fixture_mode();
        ensure!(ok_host, "This runner requires an Apple Silicon Mac.");
        let (pack, tools) = (
            self.dir.join("packs/bioemu2-mlx"),
            RunnerProbe::read(&self.dir),
        );
        if let Some(err) = &tools.problem {
            bail!("{err}");
        }
        let req_tor = self.posture.profile == SecurityProfile::AnonCloud
            || self.controller()?.config.require_tor;
        if action == RunnerAction::Install {
            if let Some(r) = tools.install_blocker(self.posture, req_tor) {
                bail!("{r}");
            }
            self.check()?;
            owner_dir(&self.dir.join("packs"))?;
            owner_dir(&pack)?;
        } else {
            self.check()?;
            ensure!(tools.installed, "Install BioEmu2-MLX before sampling.");
        }
        // One installer or sampler per pack, including other windows and a still-reaping child.
        let lock_p = pack.join("runner.lock");
        check_path(&lock_p)?;
        let lock = open_verified_regular_file(&lock_p, FileAccess::Lock, "BioEmu2 runner")?
            .context("Cannot acquire the BioEmu2 runner lock.")?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("The local runner is busy. Wait a moment and retry."))?;
        self.check()?;
        let home = tempfile::tempdir_in(&pack)?;
        let resolver;
        let proxy = if action == RunnerAction::Install && req_tor {
            let ep = self
                .service
                .discover_managed_tor_endpoint(self.posture.tor_available);
            resolver = TorSocksResolver::new(ep);
            let _entered = self.service.runtime_bridge().handle().enter();
            Some(
                resolver
                    .resolve_proxy_url(TOR_NEEDED)
                    .map_err(anyhow::Error::msg)?,
            )
        } else {
            None
        };
        let runner = Runner {
            job: self,
            progress,
            home: home.path(),
            proxy,
        };
        match action {
            RunnerAction::Install => runner.install(&pack, &tools).map(|()| None),
            RunnerAction::Sample => {
                let f = input.context("Choose a local alignment or sequence file.")?;
                runner.sample(&pack, &f, samples).map(Some)
            }
        }
    }
}

struct Runner<'a> {
    job: &'a BioJob,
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
        self.job.check()?;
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
                .job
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

    fn install(&self, pack: &Path, tools: &RunnerProbe) -> BioResult<()> {
        let git = tools
            .git
            .as_deref()
            .context("Install Git and refresh Local.")?;
        let (repo, venv, marker) = (
            pack.join("repo"),
            pack.join(".venv"),
            pack.join("source-revision"),
        );
        let (python, weights) = (venv.join("bin/python"), repo.join(WEIGHTS));
        check_path(&marker)?;
        if !repo.try_exists()? {
            let co = self.home.join("repo");
            let mut c = self.command(git, false)?;
            c.args(["clone", "--no-checkout", "--", MODEL_URL]).arg(&co);
            self.run(c, "Downloading BioEmu2-MLX", None)?;
            let mut c = self.command(git, true)?;
            let co_args = [
                "-c",
                "core.symlinks=false",
                "checkout",
                "--detach",
                REVISION,
            ];
            c.arg("-C").arg(&co).args(co_args);
            self.run(c, "Checking out the pinned release", None)?;
            self.job.check()?;
            regular_file(&co.join("pyproject.toml"))?;
            write_owner_only_atomically(&marker, REVISION.as_bytes())?;
            fs::rename(co, &repo)?;
        }
        let ver = read_bounded_regular_file_if_present(&marker, 128, "BioEmu2 source revision")?;
        ensure!(
            ver.as_deref() == Some(REVISION.as_bytes()),
            "The existing BioEmu2 folder has an unknown revision."
        );
        regular_file(&repo.join("pyproject.toml"))?;
        regular_file(&weights)?;
        self.job.check()?;
        owner_dir(&venv)?;
        check_path(&python)?;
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
        regular_file(&python)?;
        regular_file(&venv.join("pyvenv.cfg"))?;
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
        self.job.check()?;
        let sha = cloak_core::trust_bundle::sha256_file_hex;
        if sha(&weights)? != WEIGHTS_SHA256 {
            let (tmp, url) = (
                self.home.join(WEIGHTS),
                format!("{MODEL_URL}/resolve/{REVISION}/{WEIGHTS}"),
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
            regular_file(&tmp)?;
            let _ = self.progress.try_send("Verifying SHA-256…".into());
            ensure!(
                sha(&tmp)? == WEIGHTS_SHA256,
                "The weight checksum did not match. Retry the download."
            );
            self.job.check()?;
            check_path(&weights)?;
            fs::rename(tmp, &weights)?;
        }
        self.job.check()?;
        write_owner_only_atomically(&pack.join("revision"), REVISION.as_bytes())?;
        Ok(())
    }

    fn inspect_sampler(&self, pack: &Path) -> BioResult<()> {
        let (help_p, bin) = (
            self.home.join("sample-help"),
            pack.join(".venv/bin/bioemu2-mlx"),
        );
        regular_file(&bin)?;
        regular_file(&pack.join(".venv/bin/mdconvert"))?;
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
        self.job.check()?;
        let flag = flag.context(
            "This sampler does not advertise local alignment input. \
             Installation stopped before downloading weights.",
        )?;
        let path = pack.join("local-alignment");
        check_path(&path)?;
        write_owner_only_atomically(&path, flag.as_bytes())?;
        Ok(())
    }

    fn sample(&self, pack: &Path, file: &Path, count: u8) -> BioResult<PathBuf> {
        let flag = local_alignment_flag(pack)?
            .context("The installed sampler has no local alignment option.")?;
        check_seq_ext(file)?;
        regular_file(file)?;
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
        self.job.check()?;
        write_owner_only_atomically(&aln, &raw)?;
        let bin = pack.join(".venv/bin/bioemu2-mlx");
        regular_file(&bin)?;
        let _ = self.progress.try_send("Verifying local weights…".into());
        let w_sha = cloak_core::trust_bundle::sha256_file_hex(&pack.join("repo").join(WEIGHTS))?;
        ensure!(
            w_sha == WEIGHTS_SHA256,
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
        check_path(&pdb)?;
        if !pdb.try_exists()? {
            let (traj, topo, conv) = (
                out.join("samples.xtc"),
                out.join("topology.cif"),
                pack.join(".venv/bin/mdconvert"),
            );
            for p in [&traj, &topo, &conv] {
                regular_file(p)?;
            }
            let mut cmd = self.command(&conv, true)?;
            cmd.arg("-t").arg(topo).arg("-o").arg(&pdb).arg(traj);
            self.run(cmd, "Converting local samples to PDB", None)?;
        }
        regular_file(&pdb)?;
        let bytes = read_bounded_regular_file_if_present(&pdb, 16 * 1024 * 1024, "Sample PDB")?
            .context("The sampler did not produce a PDB file.")?;
        let has_atoms = bytes
            .split(|b| *b == b'\n')
            .any(|l| l.starts_with(b"ATOM  "));
        ensure!(has_atoms, "The sample has no readable atoms.");
        self.job.check()?;
        let runs = self.job.dir.join("science/bioemu2-runs");
        owner_dir(&runs)?;
        let run = runs.join(chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ").to_string());
        fs::create_dir(&run)?;
        let final_p = run.join("samples.pdb");
        check_path(&final_p)?;
        self.job.check()?;
        write_owner_only_atomically(&final_p, &bytes)?;
        Ok(final_p)
    }
}

fn scan_report(id: &str, p: &DisclosurePreview, cx: &App) -> Div {
    let s = &p.leak_scan;
    let status = if s.binary_unscanned {
        "Binary content could not be scanned. Keep this file local."
    } else if scan_clean(p) {
        "No matches found. Review the contents before sharing."
    } else {
        "Remove flagged content and scan again."
    };
    let counts = format!(
        "{} bytes · {} secrets · {} personal details · {} private term matches",
        p.byte_len,
        s.secret_count,
        s.pii_count,
        s.private_term_hits.len()
    );
    let sha = Ui::selectable_mono(
        format!("bio-sha-{id}"),
        format!("SHA-256  {}", p.payload_sha256),
        cx,
    );
    let mut r = Ui::col()
        .child(Ui::quiet(status, cx))
        .child(Ui::quiet(counts, cx))
        .child(sha);
    if !s.private_term_hits.is_empty() {
        let hits = s.private_term_hits.join(", ");
        r = r.child(Ui::selectable_text(format!("bio-hits-{id}"), hits, cx));
    }
    if let Some(m) = &p.metadata_scrubbed {
        let msg = if let Some(w) = &m.warning {
            w.clone()
        } else if m.scrubbed {
            format!("Removed metadata · {}", m.removed_fields.join(", "))
        } else {
            format!("No metadata removed · {}", m.format)
        };
        r = r.child(Ui::quiet(msg, cx));
    }
    r
}

impl WorkWorkbenchView {
    fn bio_token(&self, cx: &App) -> Option<GuardToken> {
        (self.active_tab == WorkTabId::Bio)
            .then(|| self.work_guard(self.local.bio_slot.gen_id, false, cx))
            .flatten()
    }

    fn bio_active(&self, cx: &App) -> bool {
        self.bio_token(cx).is_some()
            && self.service.snapshot().is_ok_and(|s| {
                WorkPosture::from_snapshot(&s) == WorkPosture::from_session(self.session.read(cx))
            })
    }

    fn bio_guard_ok(&self, tab: BioTab, tok: Option<GuardToken>, cx: &App) -> bool {
        !self.local.bio_slot.busy
            && self.local.bio_panel.tab == tab
            && self.bio_token(cx) == tok
            && self.bio_active(cx)
    }

    pub(super) fn mount_bio_inputs(&mut self, w: &mut Window, cx: &mut Cx) {
        let skip = self.local.bio_panel.inputs.is_some()
            || self.local.bio.loaded().is_none()
            || !self.bio_active(cx);
        if skip {
            return;
        }
        let specs = [
            ("Literature or evidence", 2048),
            ("Research question", 1024),
            ("Lab name", 120),
            ("notes.txt", 180),
            ("Project name, internal identifier", 4096),
        ];
        let fields = specs.map(|(ph, cap)| cx.new(|cx| InputCap::capped_input(w, cx, ph, cap)));
        let areas = [0, 1].map(|_| cx.new(|cx| TextareaState::new(w, cx).rows(4).soft_wrap(true)));
        for (ix, f) in fields.iter().enumerate() {
            cx.subscribe(f, move |v, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let p = &mut v.local.bio_panel;
                    if ix == 0 {
                        (p.disclosure, p.results) = (None, None);
                    } else if ix == 3 || ix == 4 {
                        p.stage = None;
                    }
                    cx.notify();
                }
            })
            .detach();
        }
        for (ix, a) in areas.iter().enumerate() {
            cx.subscribe(a, move |v, _, ev: &InputEvent, cx| {
                if ix == 1 && matches!(ev, InputEvent::Change) {
                    v.local.bio_panel.stage = None;
                }
                cx.notify();
            })
            .detach();
        }
        self.local.bio_panel.inputs = Some(BioInputs {
            fields,
            areas,
            window: w.window_handle(),
        });
    }

    pub(super) fn run_bio_task<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&BioJob) -> BioResult<T> + Send + 'static,
        apply: impl FnOnce(&mut Self, Result<T, String>, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.local.bio_slot.busy || !self.bio_active(cx) {
            return;
        }
        self.local.bio_slot.cancel();
        let (service, dir) = (self.service.clone(), self.data_dir());
        let posture = WorkPosture::from_session(self.session.read(cx));
        let abort = &self.local.bio_slot.abort;
        let run = move |cancelled| {
            let dir = dir.context("Profile data directory is unavailable.")?;
            let job = BioJob {
                dir,
                service,
                posture,
                cancelled,
            };
            job.check()?;
            work(&job)
        };
        let done = move |v: &mut Self, res: Option<BioResult<T>>, cx: &mut Cx| {
            v.local.bio_slot.finish();
            let res =
                res.unwrap_or_else(|| Err(anyhow::anyhow!("Bio task interrupted. Try again.")));
            apply(v, res.map_err(|e| format!("{e:#}")), cx);
            cx.notify();
        };
        self.local.bio_slot.busy =
            spawn_blocking_guarded(self, cx, &self.service, abort, Self::bio_token, run, done);
        cx.notify();
    }

    fn with_science<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut ScienceController) -> BioResult<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        self.run_bio_task(
            move |job| {
                let mut ctrl = job.controller()?;
                job.check()?;
                work(&mut ctrl)
            },
            move |v, res, cx| match res {
                Ok(data) => done(v, data, cx),
                Err(e) => v.fail(e, cx),
            },
            cx,
        );
    }

    fn change_science<T>(
        &mut self,
        work: impl FnOnce(&ScienceController) -> Result<T, ScienceError> + Send + 'static,
        cx: &mut Cx,
    ) {
        self.with_science(
            move |c| work(c).map(|_| ()).map_err(Into::into),
            |v, (), cx| v.load_bio_state(cx),
            cx,
        );
    }

    fn bio_btn(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        dis: bool,
        act: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
        cx: &Cx,
    ) -> Button {
        let (tok, tab) = (self.bio_token(cx), self.local.bio_panel.tab);
        let cb = cx.listener(move |v, _, w, cx| {
            if v.bio_guard_ok(tab, tok, cx) {
                act(v, w, cx);
            }
        });
        Btn::of(
            id,
            label,
            Btn::Ghost,
            dis || self.local.bio_slot.busy || tok.is_none(),
            cb,
        )
    }

    fn bio_ghost(
        &self,
        id: impl Into<ElementId>,
        lbl: &'static str,
        act: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
        cx: &Cx,
    ) -> Button {
        self.bio_btn(id, lbl, false, act, cx)
    }

    fn sci_btn<T>(
        &self,
        id: impl Into<ElementId>,
        lbl: &'static str,
        dis: bool,
        f: impl Fn(&ScienceController) -> Result<T, ScienceError> + Clone + Send + 'static,
        cx: &Cx,
    ) -> Button {
        self.bio_btn(
            id,
            lbl,
            dis,
            move |v, _, cx| {
                let f = f.clone();
                v.change_science(move |c| f(c), cx);
            },
            cx,
        )
    }

    fn bio_browser(
        &self,
        id: impl Into<ElementId>,
        lbl: &'static str,
        url: String,
        cx: &Cx,
    ) -> Button {
        let ok = |v: &Self, cx: &App| {
            WorkPosture::from_session(v.session.read(cx)).is_online()
                && v.local.bio.loaded().is_some_and(|r| !r.require_tor)
        };
        let dis = !ok(self, cx);
        self.bio_btn(
            id,
            lbl,
            dis,
            move |v, w, cx| {
                if ok(v, cx) {
                    let win = v.window_id.clone();
                    open_external_url_confirm_dialog(
                        &v.service,
                        win,
                        "bio-ext-link",
                        url.clone(),
                        w,
                        cx,
                    );
                }
            },
            cx,
        )
    }

    fn bio_navigate(&self, sub: LocalSubRoute, doc: Option<String>, w: &mut Window, cx: &mut App) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                if doc.is_some() {
                    ws.stage_pending_notebook_target(doc, cx);
                }
                let back = CloakDestination::Work {
                    sub: WorkSubRoute::Bio,
                    item_id: None,
                };
                let to = CloakDestination::Local { sub };
                ws.navigate_with_return("Work → Bio & Molecule", back, to, w, cx);
            });
        }
    }

    fn select_bio_tab(&mut self, tab: BioTab, cx: &mut Cx) {
        if !self.bio_active(cx) || tab == self.local.bio_panel.tab {
            return;
        }
        self.local.bio_panel.clear_key(cx);
        self.local.bio_panel.confirm_delete = None;
        self.local.bio_panel.tab = tab;
        self.local.bio_viewer.cancel_in_flight();
        self.reset_scroll();
        cx.notify();
    }

    fn search_bio(&mut self, preview: bool, cx: &mut Cx) {
        let Some(i) = &self.local.bio_panel.inputs else {
            return;
        };
        let req = BioResearchRequest {
            question: i.fields[0].read(cx).value().trim().to_owned(),
            query_kind: "papers".into(),
            raw_capability_override: None,
        };
        if preview {
            self.with_science(
                move |c| {
                    let v = c.preview_literature_research(&req)?["disclosurePreview"].take();
                    Ok(serde_json::from_value(v)?)
                },
                |v, r, _| v.local.bio_panel.disclosure = Some(r),
                cx,
            );
        } else {
            self.with_science(
                move |c| {
                    validate_scientific_safety_request(&req)?;
                    Ok(c.search_research(&req.question, 20)?)
                },
                |v, r, _| v.local.bio_panel.results = Some(r),
                cx,
            );
        }
    }

    fn save_bio_note(&mut self, draft: bool, cx: &mut Cx) {
        let Some(i) = &self.local.bio_panel.inputs else {
            return;
        };
        let t = i.fields[1].read(cx).value().to_string();
        let b = i.areas[0].read(cx).value().to_string();
        if draft {
            self.change_science(move |c| c.stage_openlabs_post(&t, &b, vec![], &[]), cx);
        } else {
            self.change_science(
                move |c| c.save_research_note(&t, "papers", &b, vec![], None),
                cx,
            );
        }
    }

    fn pick_bio_file(&mut self, seq: bool, cx: &mut Cx) {
        if !self.bio_active(cx) || self.local.bio_slot.busy {
            return;
        }
        self.local.bio_slot.cancel();
        let prompt = pick(
            seq,
            "Choose a local .a3m, .fasta or .fa file",
            "Choose a file to scan",
        );
        let opts = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        };
        let abort = &self.local.bio_slot.abort;
        let on_pick = move |v: &mut Self, picked: Result<Option<PathBuf>, ()>, cx: &mut Cx| {
            v.local.bio_slot.finish();
            match picked {
                Ok(Some(path)) => v.run_bio_task(
                    move |_| {
                        regular_file(&path)?;
                        if seq {
                            check_seq_ext(&path)?;
                        }
                        Ok(path)
                    },
                    move |v, res, cx| match res {
                        Ok(p) if seq => {
                            (v.local.bio_panel.sequence, v.local.bio_panel.output) = (Some(p), None)
                        }
                        Ok(p) => {
                            (v.local.bio_panel.source, v.local.bio_panel.stage) = (Some(p), None)
                        }
                        Err(e) => v.fail(e, cx),
                    },
                    cx,
                ),
                Ok(None) => {}
                Err(()) => v.fail("Could not open the file picker. Try again.", cx),
            }
            cx.notify();
        };
        self.local.bio_slot.busy = spawn_path_picker(
            self,
            cx,
            &self.service,
            abort,
            opts,
            Self::bio_token,
            on_pick,
        );
        cx.notify();
    }

    fn scan_bio_file(&mut self, lab: String, cx: &mut Cx) {
        let p = &mut self.local.bio_panel;
        let Some(i) = &p.inputs else { return };
        let (src, terms) = (
            p.source.clone(),
            Secret(i.fields[4].read(cx).text().to_string()),
        );
        let (name, inline, mime) = if let Some(path) = &src {
            let Some(n) = path.file_name().and_then(|s| s.to_str()) else {
                return self.fail("Choose a file with a readable file name.", cx);
            };
            (n.to_owned(), None, "application/octet-stream")
        } else {
            let fname = i.fields[3].read(cx).value().trim().to_owned();
            let txt = Secret(i.areas[1].read(cx).text().to_string());
            (fname, Some(txt), "text/plain")
        };
        p.stage = None;
        self.with_science(
            move |ctrl| {
                if let Some(path) = &src {
                    regular_file(path)?;
                }
                ensure!(
                    !name.contains(['/', '\\']) && name != "." && name != "..",
                    "Use a file name without a folder."
                );
                for t in terms.0.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    ensure!(
                        t.chars().count() >= 3,
                        "Private terms need at least three characters."
                    );
                    ctrl.config.private_terms.push(t.to_owned());
                }
                let bytes = inline.as_ref().map(|s| s.0.as_bytes());
                Ok(ctrl.stage_upload(&lab, &name, mime, src.as_deref(), bytes, false, &[])?)
            },
            |v, stage, _| v.local.bio_panel.stage = Some(stage),
            cx,
        );
    }

    fn start_bio_runner(&mut self, action: RunnerAction, cx: &mut Cx) {
        if self.local.bio_slot.busy || !self.bio_active(cx) || !apple_silicon() {
            return;
        }
        let samples = self.local.bio_panel.samples.unwrap_or(10);
        let input = self.local.bio_panel.sequence.clone();
        let (tx, rx) = smol::channel::unbounded();
        self.run_bio_task(
            move |job| job.run_pack(action, input, samples, tx),
            move |v, res, cx| {
                let p = &mut v.local.bio_panel;
                p.running = None;
                match res {
                    Ok(Some(path)) => {
                        p.progress = Some("Sampling complete. Network stayed off.".into());
                        p.output = Some(path);
                    }
                    Ok(None) => {
                        p.progress = Some("Installation complete. Model weights verified.".into());
                        v.load_bio_state(cx);
                    }
                    Err(e) => (p.retry, p.progress) = (Some(action), Some(e)),
                }
            },
            cx,
        );
        if !self.local.bio_slot.busy {
            return;
        }
        let p = &mut self.local.bio_panel;
        (p.retry, p.running, p.progress) = (
            None,
            Some(action),
            Some("Preparing the local runner…".into()),
        );
        let tok = self.bio_token(cx);
        self.local.bio_slot.task = Some(cx.spawn(async move |weak, cx| {
            while let Ok(msg) = rx.recv().await {
                let keep = weak.update(cx, |v, cx| {
                    if v.bio_token(cx) != tok
                        || !v.bio_active(cx)
                        || v.local.bio_panel.running != Some(action)
                    {
                        return false;
                    }
                    v.local.bio_panel.progress = Some(msg);
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn open_bio_studio(&mut self, path: PathBuf, window: &mut Window, cx: &mut Cx) {
        let handle = window.window_handle();
        self.run_bio_task(
            move |job| {
                regular_file(&path)?;
                let mut nbs = NotebookService::open_live(&job.dir)?;
                job.check()?;
                let doc = nbs.create_from_template(NotebookTemplateKind::BioEmu2Mlx, None)?;
                job.check()?;
                nbs.attach_file(
                    &doc.document_id,
                    &path,
                    "BioEmu2 samples",
                    true,
                    false,
                    false,
                )?;
                Ok(doc.document_id)
            },
            move |v, res, cx| match res {
                Ok(id) => {
                    let _ = cx.update_window(handle, |_, w, cx| {
                        v.bio_navigate(LocalSubRoute::Notebooks, Some(id), w, cx)
                    });
                }
                Err(e) => v.fail(e, cx),
            },
            cx,
        );
    }

    fn can_review_disclosure(&self, op: &ScienceOperation) -> bool {
        let Some(ro) = self.local.bio.loaded() else {
            return false;
        };
        match op.kind {
            ScienceOpKind::MoleculeStageUpload => {
                let vis = op.target_visibility.as_deref().is_some_and(|v| {
                    v.eq_ignore_ascii_case("localConfidential") || v.eq_ignore_ascii_case("public")
                });
                op.stage_id.as_ref().and_then(|id| ro.clean_uploads.get(id))
                    == Some(&op.payload_sha256)
                    && vis
            }
            ScienceOpKind::StageOpenLabsPost => ro.snapshot.openlabs_drafts.iter().any(|d| {
                op.stage_id.as_ref() == Some(&d.draft_id)
                    && d.frozen_sha256 == op.payload_sha256
                    && d.ready_for_review
                    && scan_clean(&d.disclosure)
            }),
            _ => true,
        }
    }

    pub(super) fn render_bio_workbench(&self, s: &AppSession, cx: &mut Cx) -> Div {
        use BioTab::*;
        let panel = &self.local.bio_panel;
        let warn = format!(
            "{LEGAL_OWNERSHIP_WARNING} {MOLECULE_PRIVATE_ENCRYPTED_LABEL} \
             (not zero-knowledge). Unscanned files stay Local Confidential."
        );
        let ban = PostureBanner::new(NT::SecurityOrange, RIGHTS_INTERPRETATION_NOT_COMPUTED)
            .body(warn)
            .render(cx);
        let mut top = Ui::col().child(ban);
        let preview = self.break_ui_mode(cx) != BreakUiMode::Normal;
        if !s.locked && !preview {
            let tabs = [
                (Explore, "Explore"),
                (Research, "Research"),
                (Labs, "Labs"),
                (Funding, "Funding & IP"),
            ];
            top = top.child(choice_set(
                "bio-tab",
                &tabs,
                panel.tab,
                Self::select_bio_tab,
                cx,
            ));
        }
        if panel.tab == Explore || preview || s.locked {
            top = top.child(self.render_bio_molecule_viewer(s, cx));
        }
        if s.locked || preview || (self.local.bio_slot.busy && self.local.bio.loaded().is_none()) {
            let lbl = match (s.locked, preview) {
                (true, _) => "Unlock to load",
                (_, true) => "Load unavailable in preview",
                _ => "Loading workspace…",
            };
            return top.child(Btn::v_primary(
                "bio-load-btn",
                lbl,
                true,
                Self::load_bio_state,
                cx,
            ));
        }
        let Some(ro) = self.local.bio.loaded() else {
            let sub = "Load local notebooks, labs, research and pending reviews.";
            return snapshot_prompt(
                top,
                &self.local.bio,
                ("bio", "Bio & Molecule local state error"),
                ("Bio & Molecule workspace", sub),
                (None, None),
                Self::load_bio_state,
                cx,
            );
        };
        let mut page = Fpb::new("bio-page");
        if !WorkPosture::from_session(s).is_online() || ro.require_tor {
            let m = "Browser links need direct network access. Local work stays available.";
            page = page.standalone(Ui::quiet(m, cx), cx);
        }
        if panel.running.is_some() && panel.tab != Explore {
            page = page.standalone(self.runner_progress(cx), cx);
        }
        page = match (panel.tab, &panel.inputs) {
            (Explore, _) => self.bio_explore(page, ro, cx),
            (Research, Some(i)) => self.bio_research(page, ro, i, cx),
            (Labs, Some(i)) => self.bio_labs(page, ro, i, cx),
            (Funding, _) => self.bio_funding(page, &ro.snapshot, cx),
            _ => page,
        };
        top.child(page.finish(cx))
    }

    fn bio_explore(&self, mut page: Fpb, ro: &BioLocalReadout, cx: &Cx) -> Fpb {
        let (data, gate) = (&ro.snapshot, &ro.snapshot.network_gate);
        let net = if gate.allowed {
            pick(gate.via_tor, "Allowed via Tor", "Allowed")
        } else {
            "Local only"
        };
        let labs = data
            .labs
            .iter()
            .filter(|l| l.category == "localDraft")
            .count();
        let dr = Format::plural(data.openlabs_drafts.len(), "draft", "drafts");
        let nb = Format::plural(ro.notebooks.len(), "notebook", "notebooks");
        let rn = Format::plural(
            data.cached_research.len(),
            "research note",
            "research notes",
        );
        let op = Format::plural(data.operations.len(), "operation", "operations");
        let live_c = format!(
            "{} of {} LiveVerified",
            count_contracts(EvidenceState::LiveVerified),
            COMPILED_SCIENCE_CONTRACTS.len()
        );
        let ms = [
            ("Local labs", labs.to_string(), dr.clone()),
            (
                "Research notes",
                data.cached_research.len().to_string(),
                nb.clone(),
            ),
            (
                "Operations",
                data.operations.len().to_string(),
                live_c.clone(),
            ),
        ];
        let summary = format!(
            "{} · {dr} · {rn} · {nb} · {op}",
            Format::plural(labs, "local lab", "local labs")
        );
        let refresh = self.bio_ghost(
            "bio-refresh-local",
            "Refresh Local",
            |v, _, cx| v.load_bio_state(cx),
            cx,
        );
        let open_nb = self.bio_ghost(
            "bio-local",
            "Open Local Notebooks",
            |v, w, cx| v.bio_navigate(LocalSubRoute::Notebooks, None, w, cx),
            cx,
        );
        let gate_s = gate
            .reason
            .as_deref()
            .unwrap_or("Search uses the local OpenLabs catalog.");
        let hub_s = pick(
            ro.hub_config.configured,
            "Hub configured",
            "Local workspace",
        );
        page = page
            .standalone(MetricStrip::tuples(ms, cx), cx)
            .bare_section("bio-workspace", cx)
            .kv("Science Network Gate", gate_s, net, cx)
            .kv("Contract evidence", "Read-only registry", live_c, cx)
            .sub("Local workspace", summary, refresh, cx)
            .sub("marimo notebooks", hub_s, open_nb, cx);
        page = self.bio_runner(page, ro, cx);
        if let Some(p) = &self.local.bio_preview {
            let kind = pick(p.wasm_compatible, "WebAssembly", "Native Python");
            let sub = format!(
                "{} cells · {} bytes · {kind} · {}",
                p.cell_count, p.byte_len, p.wasm_note
            );
            page = page.section_sub("bio-template-preview", p.title.clone(), sub, cx);
            page = psel(
                page,
                "bio-source",
                "Source excerpt",
                p.source_excerpt.clone(),
                true,
                cx,
            );
        }
        let mut tpls = Vec::new();
        for t in notebook_template_catalog() {
            if let Some(k) = NotebookTemplateKind::parse(&t.id) {
                let pr_id = format!("bio-preview-tpl-{}", t.id);
                let st_id = format!("bio-stage-tpl-{}", t.id);
                let pr = self.bio_ghost(
                    pr_id,
                    "Preview",
                    move |v, _, cx| v.preview_bio_template(k, cx),
                    cx,
                );
                let st = self.bio_ghost(
                    st_id,
                    "Stage Notebook",
                    move |v, _, cx| v.stage_bio_template_notebook(k, cx),
                    cx,
                );
                tpls.push(Row::sub(
                    t.title.clone(),
                    t.subtitle.clone(),
                    Btn::pair(pr, st),
                    cx,
                ));
            }
        }
        for doc in &ro.notebooks {
            let id = doc.document_id.clone();
            let oid = format!("bio-open-{id}");
            let open = self.bio_ghost(
                oid,
                "Open in Notebooks",
                move |v, w, cx| {
                    v.bio_navigate(LocalSubRoute::Notebooks, Some(id.clone()), w, cx);
                },
                cx,
            );
            tpls.push(Row::sub(doc.title.clone(), "Local notebook", open, cx));
        }
        page.bare_section("bio-templates", cx).rows(tpls)
    }

    fn bio_research(&self, mut page: Fpb, ro: &BioLocalReadout, i: &BioInputs, cx: &Cx) -> Fpb {
        let (data, panel, busy) = (
            &ro.snapshot,
            &self.local.bio_panel,
            self.local.bio_slot.busy,
        );
        let empty = i.fields[0].read(cx).value().trim().is_empty();
        let search = self
            .bio_btn(
                "bio-search",
                "Search OpenLabs",
                empty,
                |v, _, cx| v.search_bio(false, cx),
                cx,
            )
            .primary();
        let pdis = empty || !data.network_gate.allowed;
        let prev = self.bio_btn(
            "bio-disclose",
            "Preview Disclosure",
            pdis,
            |v, _, cx| v.search_bio(true, cx),
            cx,
        );
        let sbar = ActionBar::new("bio-search-bar")
            .secondary(prev)
            .primary(search);
        let csub = "Search the local literature and evidence catalog. No query is sent.";
        page = page
            .section_sub("bio-catalog", "OpenLabs", csub, cx)
            .input(
                "Literature query",
                "",
                "bio-query-inp",
                &i.fields[0],
                busy,
                cx,
            )
            .action_bar(sbar, cx);
        if !data.network_gate.allowed {
            let m = "Disclosure preview needs science network access. See Explore for details.";
            page = pnote(page, m, cx);
        }
        if let Some(d) = &panel.disclosure {
            page = pnote(page, d.destination.clone(), cx);
            page = psel(
                page,
                "bio-exact",
                "Disclosure preview",
                d.exact_preview.clone(),
                false,
                cx,
            );
            page = page.row(scan_report("query", d, cx));
        }
        let projs = panel.results.as_ref().unwrap_or(&data.openlabs);
        if projs.is_empty() {
            page = pnote(page, "No matching projects. Try another term.", cx);
        }
        for p in projs {
            let pid = format!("bio-project-{}", p.project_id);
            let link = self.bio_browser(pid, "Open openlabs.bio", p.browser_url.clone(), cx);
            let sub = format!("{} · {} citations", p.hypothesis_summary, p.citation_count);
            page = page.sub(p.title.clone(), sub, link, cx);
        }
        let no_t = i.fields[1].read(cx).value().trim().is_empty();
        let no_b = i.areas[0].read(cx).value().trim().is_empty();
        let save = self
            .bio_btn(
                "bio-save-note",
                "Save Local Note",
                no_t,
                |v, _, cx| v.save_bio_note(false, cx),
                cx,
            )
            .primary();
        let draft = self.bio_btn(
            "bio-stage-post",
            "Stage OpenLabs Draft",
            no_t || no_b,
            |v, _, cx| {
                v.save_bio_note(true, cx);
            },
            cx,
        );
        let nsub = "Staging scans a separate copy with your configured private terms.";
        let nbar = ActionBar::new("bio-note-bar")
            .secondary(draft)
            .primary(save);
        page = page
            .section_sub("bio-notes", "Local research notes", nsub, cx)
            .input(
                "Question or title",
                "",
                "bio-title-inp",
                &i.fields[1],
                busy,
                cx,
            )
            .textarea(
                "Evidence synthesis",
                "",
                ("bio-note-area", 96., busy),
                &i.areas[0],
                cx,
            )
            .action_bar(nbar, cx);
        for note in &data.cached_research {
            let id = note.research_id.clone();
            if panel.confirm_delete.as_ref() == Some(&id) {
                let (tok, tab, did) = (self.bio_token(cx), panel.tab, id.clone());
                let keep_cb = cx.listener(move |v, _, _, cx| {
                    if v.bio_guard_ok(tab, tok, cx) {
                        v.local.bio_panel.confirm_delete = None;
                        cx.notify();
                    }
                });
                let del_cb = cx.listener(move |v, _, _, cx| {
                    if v.bio_guard_ok(tab, tok, cx) {
                        let k = did.clone();
                        v.local.bio_panel.confirm_delete = None;
                        v.change_science(move |c| c.delete_research_note(&k), cx);
                    }
                });
                let det = Some("Removes this local research note from this device.".into());
                let ok = (
                    format!("bio-delete-{id}"),
                    "Delete Note",
                    Btn::Danger,
                    busy || tok.is_none(),
                    del_cb,
                );
                let sheet = ConfirmSheet::inline(
                    format!("bio-del-confirm-{id}"),
                    NT::SecurityOrange,
                    format!("Delete '{}'?", note.question),
                    det,
                    ("bio-keep-note", "Keep Note", keep_cb),
                    ok,
                    cx,
                );
                page = page.row(sheet);
            } else {
                let (did, bid) = (id.clone(), format!("bio-delete-{id}"));
                let del = self.bio_ghost(
                    bid,
                    "Delete",
                    move |v, _, cx| {
                        v.local.bio_panel.confirm_delete = Some(did.clone());
                        cx.notify();
                    },
                    cx,
                );
                page = page.sub(
                    note.question.clone(),
                    note.peer_review_status.clone(),
                    del,
                    cx,
                );
            }
            let nid = format!("bio-note-{id}");
            page = psel(
                page,
                nid,
                "Synthesis",
                note.synthesis_markdown.clone(),
                false,
                cx,
            );
        }
        for d in &data.openlabs_drafts {
            let id = d.draft_id.clone();
            page = page
                .section_sub(
                    format!("bio-post-{id}"),
                    d.title.clone(),
                    "OpenLabs draft · Local copy",
                    cx,
                )
                .row(scan_report(&id, &d.disclosure, cx));
            if d.ready_for_review && scan_clean(&d.disclosure) {
                let queued = data.operations.iter().any(|op| {
                    op.stage_id.as_ref() == Some(&id)
                        && !matches!(op.phase, ScienceOpPhase::Cancelled | ScienceOpPhase::Failed)
                });
                let (qid, pid) = (id.clone(), format!("bio-propose-{id}"));
                let qbtn = self.sci_btn(
                    pid,
                    "Queue Review Op",
                    queued,
                    move |c| c.propose_openlabs_post(&qid, None),
                    cx,
                );
                let did = format!("bio-draft-{id}");
                page = page.selectable(did, "Draft body", d.body.clone(), false, qbtn, cx);
                if queued {
                    page = pnote(page, "Review this draft in Funding & IP.", cx);
                }
            }
        }
        page
    }

    fn bio_labs(&self, mut page: Fpb, ro: &BioLocalReadout, i: &BioInputs, cx: &Cx) -> Fpb {
        let (panel, busy) = (&self.local.bio_panel, self.local.bio_slot.busy);
        let sel = panel.selected_lab(&ro.snapshot);
        let mut choices = Ui::row_wrap();
        for l in &ro.snapshot.labs {
            let (id, active) = (l.lab_id.clone(), sel.is_some_and(|s| s.lab_id == l.lab_id));
            let cb = cx.listener(move |v, _, _, cx| {
                if v.bio_active(cx) && !v.local.bio_slot.busy {
                    (v.local.bio_panel.selected_lab_id, v.local.bio_panel.stage) =
                        (Some(id.clone()), None);
                    cx.notify();
                }
            });
            let c = Btn::choice(format!("bio-lab-{}", l.lab_id), l.name.clone(), active, cb)
                .disabled(busy);
            choices = choices.child(c);
        }
        let no_lab = i.fields[2].read(cx).value().trim().is_empty();
        let create = self
            .bio_btn(
                "bio-new-lab",
                "Create Local Lab",
                no_lab,
                |v, _, cx| {
                    let Some(i) = &v.local.bio_panel.inputs else {
                        return;
                    };
                    let name = i.fields[2].read(cx).value().to_string();
                    v.with_science(
                        move |c| {
                            Ok(
                                c.create_local_lab(
                                    &name,
                                    "Local confidential research workspace.",
                                )?,
                            )
                        },
                        |v, l, cx| {
                            (v.local.bio_panel.selected_lab_id, v.local.bio_panel.stage) =
                                (Some(l.lab_id), None);
                            v.load_bio_state(cx);
                        },
                        cx,
                    );
                },
                cx,
            )
            .primary();
        let inp_w = div()
            .w(px(180.))
            .child(Input::new(&i.fields[2]).disabled(busy));
        let lsub = "Select a room to review its members and files.";
        page = page
            .section_sub("bio-labs", "Molecule Labs", lsub, cx)
            .row(choices)
            .sub(
                "New Local Lab",
                "Stored on this device",
                Btn::pair(inp_w, create),
                cx,
            );
        let Some(lab) = sel else { return page };
        let rsub = format!(
            "{} — {:?} · Read-only contract. {}",
            lab.summary, lab.evidence_state, lab.privacy_note
        );
        page = page.section_sub("bio-room", lab.name.clone(), rsub, cx);
        for m in ro.lab_roles.get(&lab.lab_id).into_iter().flatten() {
            let role = match m.role {
                MoleculeRole::Owner => "Human Owner",
                MoleculeRole::AgentContributor => "Agent Contributor",
                MoleculeRole::Contributor => "Contributor",
                MoleculeRole::Viewer => "Viewer",
            };
            page = page.kv(m.member_id.clone(), m.assigned_by.clone(), role, cx);
        }
        for f in ro.lab_files.get(&lab.lab_id).into_iter().flatten() {
            let v = format!("v{} · {} bytes", f.version, f.size_bytes);
            page = page.kv(f.path.clone(), file_label(f), v, cx);
        }
        if lab.category != "localDraft" {
            let m = "Select a local lab to scan and stage files. Watched contracts are read-only.";
            return page.standalone(Ui::quiet(m, cx), cx);
        }
        let pick_b = self.bio_ghost(
            "bio-choose-scan",
            "Choose File to Scan…",
            |v, _, cx| v.pick_bio_file(false, cx),
            cx,
        );
        let asub = "Scan a local copy before sharing. Staging does not upload the file.";
        page = page
            .section_sub("bio-airlock", "IP X-Ray Airlock", asub, cx)
            .action_bar(ActionBar::new("bio-airlock-pick").leading(pick_b), cx);
        if let Some(path) = &panel.source {
            let clr = self.bio_ghost(
                "bio-use-paste",
                "Use Pasted Text",
                |v, _, cx| {
                    (v.local.bio_panel.source, v.local.bio_panel.stage) = (None, None);
                    cx.notify();
                },
                cx,
            );
            page = page.sub("Selected file", path.display().to_string(), clr, cx);
        } else {
            page = page
                .input("File name", "", "bio-fname-inp", &i.fields[3], busy, cx)
                .textarea(
                    "Text to scan",
                    "",
                    ("bio-scan-area", 96., busy),
                    &i.areas[1],
                    cx,
                );
        }
        let miss = panel.source.is_none()
            && (i.fields[3].read(cx).value().trim().is_empty()
                || i.areas[1].read(cx).value().trim().is_empty());
        let lid = lab.lab_id.clone();
        let scan_b = self
            .bio_btn(
                "bio-scan",
                "Run IP X-Ray Scan & Stage",
                miss,
                move |v, _, cx| {
                    v.scan_bio_file(lid.clone(), cx);
                },
                cx,
            )
            .primary();
        page = page
            .input(
                "Private terms for this scan",
                "Separate with commas",
                "bio-terms-inp",
                &i.fields[4],
                busy,
                cx,
            )
            .action_bar(ActionBar::new("bio-scan-bar").primary(scan_b), cx);
        if let Some(st) = panel
            .stage
            .as_ref()
            .filter(|p| p.lab_id.as_ref() == Some(&lab.lab_id))
        {
            page = pnote(page, format!("Frozen copy · {}", st.file_name), cx).row(scan_report(
                &st.stage_id,
                &st.disclosure,
                cx,
            ));
            if st.ready_for_review && scan_clean(&st.disclosure) {
                let mut bar = ActionBar::new("bio-stage-bar");
                for (vis, lbl) in [
                    ("localConfidential", "Queue Local Confidential Proposal"),
                    ("public", "Queue Public Proposal"),
                ] {
                    let (sid, room, bid) = (
                        st.stage_id.clone(),
                        lab.lab_id.clone(),
                        format!("bio-queue-{vis}"),
                    );
                    let b = self.bio_ghost(
                        bid,
                        lbl,
                        move |v, _, cx| {
                            let (r, s) = (room.clone(), sid.clone());
                            v.with_science(
                                move |c| Ok(c.propose_upload(&r, &s, vis)?),
                                |v, _, cx| {
                                    v.local.bio_panel.stage = None;
                                    v.load_bio_state(cx);
                                },
                                cx,
                            );
                        },
                        cx,
                    );
                    bar = bar.secondary(b);
                }
                page = page.action_bar(bar, cx);
            }
        }
        let enc = Btn::of(
            "bio-encrypted",
            "Private · Encrypted locally",
            Btn::Ghost,
            true,
            |_, _, _| {},
        );
        let esub = "Cloak needs verified MoleculeEnvelope specifications before it can share encrypted files.";
        page.sub("Encrypted cloud sync unavailable", esub, enc, cx)
    }

    fn bio_funding(&self, mut page: Fpb, data: &ScienceWorkspaceSnapshot, cx: &Cx) -> Fpb {
        use EvidenceState::*;
        let reg = [
            (LiveVerified, "Base USDC"),
            (Documented, "Legacy IP-NFT"),
            (SourceObserved, "Base Labs and BIOS x402"),
        ];
        let rsub =
            "Read-only. Observed contracts still need confirmation from an official registry.";
        let rows = reg.map(|(st, g)| (g, format!("{st:?}"), count_contracts(st).to_string()));
        page = page
            .section_sub("bio-registry", "Contract evidence", rsub, cx)
            .kv_rows(rows, cx)
            .section_sub(
                "bio-launches",
                "Bio Launchpad",
                "Watchlist changes stay on this device.",
                cx,
            );
        for item in &data.launches {
            let (id, wid, vid) = (
                item.launch_id.clone(),
                format!("bio-watch-{}", item.launch_id),
                format!("bio-visit-{}", item.launch_id),
            );
            let wlbl = pick(item.watched, "Unwatch", "Watch");
            let w = self.sci_btn(
                wid,
                wlbl,
                false,
                move |c| c.toggle_launch_watchlist(&id),
                cx,
            );
            let vis = self.bio_browser(vid, "Open in Browser", item.browser_url.clone(), cx);
            let sub = format!("{} · {}", item.thesis_summary, item.funding_status);
            page = page.sub(item.name.clone(), sub, Btn::pair(w, vis), cx);
        }
        page = page.section_sub(
            "bio-rights",
            "Tokenization",
            RIGHTS_INTERPRETATION_NOT_COMPUTED,
            cx,
        );
        for it in &data.tokenization {
            let st = &it.onchain_state;
            page = page.kv(
                it.title.clone(),
                st.observed_summary.clone(),
                format!("{:?}", st.evidence_state),
                cx,
            );
        }
        if let Some(lab) = self.local.bio_panel.selected_lab(data) {
            let (id, sum) = (
                lab.lab_id.clone(),
                format!("Review legal documents for {}", lab.name),
            );
            let prop = self.sci_btn(
                "bio-handoff",
                "Queue Browser Handoff Proposal",
                false,
                move |c| c.propose_tokenization(&id, &sum, false, None),
                cx,
            );
            page = page.sub(
                lab.name.clone(),
                "Change the room in Labs. No legal terms are accepted.",
                prop,
                cx,
            );
        }
        let open = self.bio_browser(
            "bio-molecule",
            "Open app.molecule.xyz",
            MOLECULE_SITE.into(),
            cx,
        );
        page = page.action_bar(ActionBar::new("bio-mol-bar").leading(open), cx);
        page = self.bio_identities(page, data, cx);
        let osub = "Review the exact effect and file hash before approving.";
        page = page
            .section_sub("bio-ops-sec", "Science operations", osub, cx)
            .empty_fallback("No operations queued.");
        for op in &data.operations {
            page = self.bio_operation(page, op, cx);
        }
        page
    }

    fn bio_identities(&self, mut page: Fpb, data: &ScienceWorkspaceSnapshot, cx: &Cx) -> Fpb {
        let isub = "Each credential has a separate purpose.";
        page = page.section_sub("bio-identities", "Science identities", isub, cx);
        for id in &data.identities {
            let kind = id.kind;
            let det = format!(
                "{} · {} · {}",
                pick(id.configured, "Configured", "Not configured"),
                pick(id.isolated, "Isolated", "Shared"),
                pick(id.agent_accessible, "Agent access", "No agent access"),
            );
            let mut ctrl = Ui::row_wrap();
            if id.configurable_in_gui && kind.configurable_in_gui() {
                let editing = self
                    .local
                    .bio_panel
                    .key
                    .as_ref()
                    .is_some_and(|(k, _)| *k == kind);
                let (eid, el) = (
                    format!("bio-edit-{kind:?}"),
                    pick(editing, "Cancel", "Set Key"),
                );
                let eb = self.bio_ghost(
                    eid,
                    el,
                    move |v, w, cx| {
                        v.local.bio_panel.clear_key(cx);
                        if !editing {
                            let inp = cx.new(|cx| {
                                InputCap::capped_input(w, cx, "Secret key", 4096).masked(true)
                            });
                            cx.subscribe(&inp, |_, _, _: &InputEvent, cx| cx.notify())
                                .detach();
                            w.focus(&inp.focus_handle(cx), cx);
                            v.local.bio_panel.key = Some((kind, inp));
                        }
                        cx.notify();
                    },
                    cx,
                );
                ctrl = ctrl.child(eb);
                if id.configured {
                    let cid = format!("bio-clear-{kind:?}");
                    let cb = self.bio_ghost(
                        cid,
                        "Clear",
                        move |v, _, cx| {
                            v.local.bio_panel.clear_key(cx);
                            v.change_science(move |c| c.clear_identity(kind), cx);
                        },
                        cx,
                    );
                    ctrl = ctrl.child(cb);
                }
            }
            let lbl = if kind == ScienceIdentityKind::CloakUser {
                "Cloak user".into()
            } else {
                id.label.clone()
            };
            page = page.sub(lbl, det, ctrl, cx);
            if let Some((_, inp)) = self
                .local
                .bio_panel
                .key
                .as_ref()
                .filter(|(k, _)| *k == kind)
            {
                let empty = inp.read(cx).value().trim().is_empty();
                let save = self
                    .bio_btn(
                        "bio-save-key",
                        "Save Key",
                        empty,
                        move |v, w, cx| {
                            let Some((cur, inp)) = v.local.bio_panel.key.take() else {
                                return;
                            };
                            let secret = Secret(inp.read(cx).text().to_string());
                            inp.update(cx, |s, cx| s.set_value("", w, cx));
                            if cur == kind {
                                v.change_science(
                                    move |c| c.configure_identity(kind, &secret.0),
                                    cx,
                                );
                            }
                        },
                        cx,
                    )
                    .primary();
                let sp = (format!("bio-key-inp-{kind:?}"), self.local.bio_slot.busy);
                page = page.secret_input("Secret key", "", sp, inp, save, cx);
            }
        }
        page
    }

    fn bio_operation(&self, mut page: Fpb, op: &ScienceOperation, cx: &Cx) -> Fpb {
        use ScienceOpPhase::*;
        let id = op.op_id;
        let who = op
            .proposed_by
            .as_deref()
            .unwrap_or_else(|| op.actor_identity.display_label());
        let sha16: String = op.payload_sha256.chars().take(16).collect();
        let det = format!("{:?} · Proposed by {who} · SHA-256 {sha16}", op.phase);
        let mut bar = ActionBar::new(format!("bio-op-act-{id}"));
        let mut notes = Vec::new();
        if op.phase == Prepared {
            if op.privacy_profile == SciencePrivacyProfile::Legal {
                let b = self.bio_browser(
                    format!("bio-legal-{id}"),
                    "Open app.molecule.xyz",
                    MOLECULE_SITE.into(),
                    cx,
                );
                bar = bar.secondary(b);
            } else if !self.can_review_disclosure(op) {
                notes.push("This copy has no matching clean scan. Stage it again before approval.");
            } else {
                let (sha, aid) = (op.payload_sha256.clone(), format!("bio-apply-{id}"));
                let ab = self
                    .sci_btn(
                        aid,
                        "Approve & Apply",
                        false,
                        move |c| c.approve_and_apply_op(id, &sha, true, false),
                        cx,
                    )
                    .primary();
                bar = bar.primary(ab);
            }
        }
        if matches!(
            op.phase,
            ChallengeRequested | PaymentSigned | Dispatched | Reconciling
        ) {
            // The desktop has no remote receipt. Never guess completion or release a reservation.
            let rid = format!("bio-reconcile-{id}");
            let rb = self.sci_btn(
                rid,
                "Reconcile",
                false,
                move |c| c.reconcile_op_with_ledger(id, None, None, false),
                cx,
            );
            bar = bar.secondary(rb);
            notes.push("Reconciliation records an uncertain outcome until a receipt is available.");
        }
        if !matches!(op.phase, Completed | Cancelled | Failed) {
            let in_flight = matches!(op.phase, PaymentSigned | Dispatched);
            let cid = format!("bio-cancel-{id}");
            let cb = self.sci_btn(
                cid,
                "Cancel",
                in_flight,
                move |c| c.cancel_op_with_ledger(id),
                cx,
            );
            bar = bar.secondary(cb);
            if in_flight {
                notes.push("Reconcile this in-flight operation before cancelling.");
            }
        }
        page = page.section_sub(format!("bio-op-{id}"), op.summary.clone(), det, cx);
        let eid = format!("bio-effect-{id}");
        page = psel(page, eid, "Effect", op.exact_effect.clone(), false, cx);
        for n in notes {
            page = pnote(page, n, cx);
        }
        page.action_bar(bar, cx)
    }

    fn runner_progress(&self, cx: &Cx) -> Div {
        let (panel, tok) = (&self.local.bio_panel, self.bio_token(cx));
        let lbl = match panel.running {
            Some(RunnerAction::Install) => "Cancel Install",
            Some(RunnerAction::Sample) => "Cancel Run",
            None => "Dismiss",
        };
        let cb = cx.listener(move |v, _, _, cx| {
            if v.bio_token(cx) != tok || !v.bio_active(cx) {
                return;
            }
            if v.local.bio_panel.running.take().is_some() {
                v.local.bio_slot.cancel();
                v.local.bio_panel.progress = Some("Cancellation requested.".into());
            } else {
                v.local.bio_panel.progress = None;
            }
            cx.notify();
        });
        Ui::bar()
            .children(panel.progress.clone().map(|m| Ui::quiet(m, cx)))
            .child(Btn::ghost("bio-stop", lbl, cb))
    }

    fn bio_runner(&self, mut page: Fpb, ro: &BioLocalReadout, cx: &Cx) -> Fpb {
        let panel = &self.local.bio_panel;
        let Some(probe) = &ro.runner else {
            let note = "BioEmu2-MLX requires Apple Silicon and Metal. Use the 3D viewer, marimo \
                        notebooks, IP X-Ray, Molecule Labs and local GGUF models such as \
                        BioMistral 7B on this computer.";
            let m = self.bio_ghost(
                "bio-models",
                "Open Local Models",
                |v, w, cx| {
                    v.bio_navigate(LocalSubRoute::Models, None, w, cx);
                },
                cx,
            );
            return page
                .bare_section("bio-host", cx)
                .sub("BioEmu2-MLX", note, m, cx);
        };
        let state = WorkPosture::from_session(self.session.read(cx));
        let tor = state.profile == SecurityProfile::AnonCloud || ro.require_tor;
        let rsub = "Local conformational sampling · Apple Silicon · Metal";
        page = page.section_sub("bio-runner", "BioEmu2-MLX", rsub, cx);
        if panel.progress.is_some() {
            page = page.row(self.runner_progress(cx));
        }
        if !probe.installed {
            let reason = probe.install_blocker(state, tor);
            let dl_note = "Installation downloads the runtime, dependencies and about 2 GB of \
                           MIT-licensed weights. Sampling runs offline.";
            page = pnote(page, dl_note, cx);
            let w_url = format!("{MODEL_URL}/resolve/{REVISION}/{WEIGHTS}");
            for (id, url) in [
                ("bio-source-link", MODEL_URL.to_owned()),
                ("bio-weight-link", w_url),
            ] {
                let (tok, u) = (self.bio_token(cx), url.clone());
                let click = cx.listener(move |v, _, w, cx| {
                    if v.bio_token(cx) == tok && v.bio_active(cx) {
                        let live = WorkPosture::from_session(v.session.read(cx));
                        let ltor = live.profile == SecurityProfile::AnonCloud
                            || v.local.bio.loaded().is_some_and(|r| r.require_tor);
                        if live.is_online() && !ltor {
                            let win = v.window_id.clone();
                            open_external_url_confirm_dialog(
                                &v.service,
                                win,
                                "bio-runner-link",
                                u.clone(),
                                w,
                                cx,
                            );
                        } else {
                            cx.write_to_clipboard(ClipboardItem::new_string(u.clone()));
                            v.succeed("Copied the download URL.", cx);
                        }
                    }
                });
                let link = gpui_kit::component::link::Link::new(id)
                    .text_xs()
                    .child(url)
                    .on_click(click);
                page = page.row(div().px_3().py_1().child(link));
            }
            if let Some(r) = reason {
                page = pnote(page, r.to_owned(), cx);
            }
            if panel.running.is_none() {
                let lbl = pick(
                    panel.retry == Some(RunnerAction::Install),
                    "Retry Install",
                    "Install BioEmu2-MLX",
                );
                let inst = self
                    .bio_btn(
                        "bio-install",
                        lbl,
                        reason.is_some(),
                        |v, _, cx| {
                            v.start_bio_runner(RunnerAction::Install, cx);
                        },
                        cx,
                    )
                    .primary();
                page = page.action_bar(ActionBar::new("bio-install-bar").primary(inst), cx);
            }
        } else if !probe.local_alignment {
            let msg = "This build has no local alignment option. Sampling is unavailable because \
                       remote sequence lookup is blocked.";
            page = pnote(page, msg, cx);
        } else {
            let path = panel
                .sequence
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Choose an .a3m, .fasta or .fa file from this Mac.".into());
            let choose = self.bio_ghost(
                "bio-sequence",
                "Choose Sequence…",
                |v, _, cx| v.pick_bio_file(true, cx),
                cx,
            );
            let counts = [(5, "5"), (10, "10"), (20, "20"), (50, "50")];
            let set_n = |v: &mut Self, n, cx: &mut Cx| {
                if v.bio_active(cx) && !v.local.bio_slot.busy {
                    v.local.bio_panel.samples = Some(n);
                    cx.notify();
                }
            };
            let samples = choice_set(
                "bio-sample-count",
                &counts,
                panel.samples.unwrap_or(10),
                set_n,
                cx,
            );
            page = page.sub("Network off", path, choose, cx).sub(
                "Samples",
                "Saved as a local PDB file",
                samples,
                cx,
            );
            if panel.running.is_none() {
                let lbl = pick(
                    panel.retry == Some(RunnerAction::Sample),
                    "Retry Run",
                    "Run Sampling",
                );
                let run = self
                    .bio_btn(
                        "bio-sample",
                        lbl,
                        panel.sequence.is_none(),
                        |v, _, cx| {
                            v.start_bio_runner(RunnerAction::Sample, cx);
                        },
                        cx,
                    )
                    .primary();
                page = page.action_bar(ActionBar::new("bio-sample-bar").primary(run), cx);
            }
            if let Some(pdb) = &panel.output {
                let (p1, p2) = (pdb.clone(), pdb.clone());
                let load = self.bio_ghost(
                    "bio-show-pdb",
                    "Load in 3D Viewer",
                    move |v, _, cx| {
                        v.load_bio_structure_path(p1.clone(), cx);
                    },
                    cx,
                );
                let open = self.bio_ghost(
                    "bio-studio",
                    "Open BioEmu2 Studio Notebook",
                    move |v, w, cx| {
                        v.open_bio_studio(p2.clone(), w, cx);
                    },
                    cx,
                );
                let out_s = pdb.display().to_string();
                page = page.selectable(
                    "bio-output",
                    "Output PDB",
                    out_s,
                    false,
                    Btn::pair(load, open),
                    cx,
                );
            }
        }
        page
    }
}
