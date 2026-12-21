//! Tauri v2 IPC bridge for Bio Protocol, Molecule Labs, and marimo Notebooks
//! on Windows and Linux. Delegates policy, IP X-Ray disclosure, op journal,
//! and notebook persistence to `cloak_core::science` and `cloak_core::notebooks`.

use std::env::{self, consts::EXE_SUFFIX};
use std::io::{self, Error};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cloak_core::{
    PINNED_MARIMO_VERSION, ProcessJobObject, ScienceActionPolicy, ScienceError, SecurityProfile,
    TorSocksResolver, dispatch_notebooks_action, dispatch_science_action, storage,
};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::{AppError, CloakRuntime, platform_io};

fn map_science_err(err: ScienceError) -> AppError {
    let msg = format!("{}: {err}", err.code());
    match err {
        ScienceError::NetworkGateBlocked(_)
        | ScienceError::TorRequired(_)
        | ScienceError::LegalNonDelegable(_)
        | ScienceError::ApprovalRequired(_)
        | ScienceError::ScientificSafetyBoundaryViolation(_) => {
            AppError::SecurityProfileBlocked(msg)
        }
        ScienceError::JournalPersistence(_) => AppError::Storage(msg),
        _ => AppError::InvalidInput(msg),
    }
}

fn build_policy(
    rt: &CloakRuntime,
    need_corpus: bool,
    human_confirmed: Option<bool>,
) -> ScienceActionPolicy {
    let cfg = rt.door_state.config();
    let profile = cfg.effective_security_profile();
    let offline = cfg.offline_session_enforced;
    let require_tor =
        (profile != SecurityProfile::PrivateCloud) || offline || cfg.firewall_snapshot.token_tor;
    let tor_port = rt.tor_manager.socks_addr().map(|a| a.port());
    let tor_unix = rt.tor_manager.status().unix_socks_path;
    let private_corpus = if need_corpus {
        crate::build_taskmarket_local_corpus(rt, &cfg)
    } else {
        Vec::new()
    };
    ScienceActionPolicy {
        security_profile: profile,
        offline_session_enforced: offline,
        require_tor: Some(require_tor),
        allow_anon_public_reads: Some(!offline && profile != SecurityProfile::LocalOnly),
        tor_socks_port: tor_port,
        tor_socks_unix_path: tor_unix,
        private_terms: cloak_core::PrivacyShieldPolicy::parse_private_terms(
            &cfg.effective_private_words(None),
        ),
        private_corpus,
        allow_param_gate: false,
        allow_param_corpus: false,
        human_confirmed_override: human_confirmed,
    }
}

const PACK: &str = "runtime-packs/python-notebook";
const BIN: &str = if cfg!(windows) { "Scripts" } else { "bin" };
const PYTHON: &[&str] = if cfg!(windows) {
    &["python", "python3", "py"]
} else {
    &["python3", "python"]
};

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .map(|path| path.with_extension(env::consts::EXE_EXTENSION))
        .find(|path| path.is_file())
}

fn install_route(rt: &CloakRuntime) -> Result<Option<String>, &'static str> {
    let cfg = rt.door_state.config();
    let profile = cfg.effective_security_profile();
    if cfg.offline_session_enforced || profile == SecurityProfile::LocalOnly {
        return Err("Offline Session and local-only mode block marimo downloads.");
    }
    if profile == SecurityProfile::PrivateCloud && !cfg.firewall_snapshot.token_tor {
        return Ok(None);
    }
    let tor = rt.tor_manager.status();
    let endpoint = tor.unix_socks_path.or(tor.socks_addr);
    endpoint.map(Some).ok_or("Start Tor to install marimo.")
}

fn probe_local_env(rt: &CloakRuntime) -> Value {
    let py_ready = find_on_path(PYTHON).is_some();
    let uv_ready = find_on_path(&["uv"]).is_some();
    let marimo = format!("{BIN}/marimo{EXE_SUFFIX}");
    let marimo_ready = [PACK, "packs/notebooks/.venv"]
        .iter()
        .any(|dir| rt.data_dir.join(dir).join(&marimo).is_file())
        || find_on_path(&["marimo"]).is_some();
    let bioemu2_mlx = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let install_cmd = if uv_ready {
        "uv tool install".to_owned()
    } else {
        format!("{} -m pip install", PYTHON[0])
    };
    json!({
        "platform": platform_io::platform_wire_name(),
        "arch": env::consts::ARCH,
        "bioemu2MlxSupported": bioemu2_mlx,
        "bioemu2EngineNote": if bioemu2_mlx {
            "Apple Silicon Metal acceleration available for BioEmu2-MLX."
        } else {
            concat!(
                "BioEmu2-MLX requires Apple Silicon (macOS). On this computer, local ",
                "Python/marimo notebooks, CUDA/CPU bio models, OpenLabs, Molecule IP X-Ray, ",
                "and Cloak Agent MCP workflows run natively."
            )
        },
        "pinnedMarimoVersion": PINNED_MARIMO_VERSION,
        "installCommand": format!("{install_cmd} marimo=={PINNED_MARIMO_VERSION}"),
        "canInstallMarimo": (uv_ready || py_ready) && !marimo_ready,
        "installBlockedReason": install_route(rt).err(),
        "checks": [
            {
                "name": "Python 3",
                "ready": py_ready,
                "detail": if py_ready { "Executable found on PATH" } else { "Install Python 3.12+ for local marimo execution" }
            },
            {
                "name": "uv",
                "ready": uv_ready,
                "detail": if uv_ready { "PEP 723 fast resolver ready" } else { "Optional fast Python package manager" }
            },
            {
                "name": "marimo",
                "ready": marimo_ready,
                "detail": if marimo_ready { "Local marimo ready" } else { "Install marimo to run notebooks interactively" }
            },
            {
                "name": "BioEmu2-MLX",
                "ready": bioemu2_mlx,
                "detail": if bioemu2_mlx { "Apple Silicon Metal ready" } else { "Apple Silicon Mac only (non-Mac host)" }
            }
        ]
    })
}

struct Installer {
    cancelled: AtomicBool,
    job: ProcessJobObject,
}
static INSTALL: Mutex<Weak<Installer>> = Mutex::new(Weak::new());

#[tauri::command]
pub async fn cancel_marimo_runtime_install() -> Result<bool, AppError> {
    let Some(active) = crate::lock_state(&INSTALL)?.upgrade() else {
        return Ok(false);
    };
    active.cancelled.store(true, Ordering::Release);
    Ok(true)
}

#[tauri::command]
pub async fn install_marimo_runtime(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    let rt = Arc::clone(&runtime);
    let installer = {
        let mut slot = crate::lock_state(&INSTALL)?;
        if slot.upgrade().is_some() {
            return Err(AppError::Runtime("marimo is already installing.".into()));
        }
        let active = Arc::new(Installer {
            cancelled: AtomicBool::new(false),
            job: ProcessJobObject::new_kill_on_close().map_err(install_error)?,
        });
        *slot = Arc::downgrade(&active);
        active
    };
    tokio::task::spawn_blocking(move || install(&rt, &installer))
        .await?
        .map_err(install_error)?;
    let _ = app.emit("cloak://notebooks-updated", ());
    let _ = app.emit("cloak://science-updated", ());
    Ok(probe_local_env(&runtime))
}

fn install_error(e: Error) -> AppError {
    AppError::Runtime(format!("Couldn’t install marimo. {e}"))
}

fn install(rt: &CloakRuntime, installer: &Installer) -> io::Result<()> {
    let route = install_route(rt).map_err(Error::other)?;
    let resolver = TorSocksResolver::new(route.clone());
    let pack = rt.data_dir.join(PACK);
    let bin = pack.join(BIN);
    let marimo = bin.join(format!("marimo{EXE_SUFFIX}"));
    let uv_python = pack.join("uv-python");
    for path in [&marimo, &uv_python] {
        storage::reject_symlink_path(path)?;
        #[cfg(windows)]
        for dir in path.ancestors().take_while(|d| d.starts_with(&rt.data_dir)) {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if let Ok(meta) = dir.symlink_metadata()
                && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                return Err(Error::other("The notebook folder contains a link."));
            }
        }
    }
    storage::make_owner_only_dir(&pack)?;
    let venv_python = bin.join(format!("python{EXE_SUFFIX}"));
    let uv = find_on_path(&["uv"]);
    let Some(tool) = uv.clone().or_else(|| find_on_path(PYTHON)) else {
        return Err(Error::other("Install uv or Python 3 first."));
    };
    let mut create = Command::new(tool);
    let mut pip = Command::new(uv.as_ref().unwrap_or(&venv_python));
    if uv.is_some() {
        create.args(["venv", "--allow-existing"]);
        pip.args(["pip", "install", "--python"]).arg(venv_python);
    } else {
        create.args(["-m", "venv"]);
        pip.args(["-m", "pip", "install", "--disable-pip-version-check"]);
    }
    create.arg(&pack);
    pip.arg(format!("marimo=={PINNED_MARIMO_VERSION}"));
    let check = || {
        if installer.cancelled.load(Ordering::Acquire) {
            return Err(Error::other("Installation canceled."));
        }
        if install_route(rt).map_err(Error::other)? != route {
            return Err(Error::other("Network settings changed. Try again."));
        }
        Ok(())
    };
    for mut cmd in [create, pip] {
        cmd.env_clear().current_dir(&pack).stdin(Stdio::null());
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(unix)]
        cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(platform_io::CREATE_NO_WINDOW);
            if let Some(root) = env::var_os("SYSTEMROOT") {
                cmd.env("SYSTEMROOT", &root)
                    .env("PATH", PathBuf::from(root).join("System32"));
            }
        }
        for key in ["HOME", "USERPROFILE", "TMPDIR", "TEMP", "TMP"] {
            cmd.env(key, &pack);
        }
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        cmd.env("PIP_CONFIG_FILE", null)
            .env("UV_NO_CONFIG", "1")
            .env("UV_PYTHON_INSTALL_DIR", &uv_python);
        if route.is_some() {
            let url = resolver
                .resolve_proxy_url("Start Tor first.")
                .map_err(Error::other)?;
            for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
                cmd.env(key, &url).env(key.to_ascii_lowercase(), &url);
            }
            cmd.env("NO_PROXY", "127.0.0.1,localhost")
                .env("no_proxy", "127.0.0.1,localhost");
        }
        check()?;
        let mut child = cloak_core::spawn_managed_child(cmd)?;
        let job = &installer.job;
        let status = job.assign_pid(child.id()).and_then(|_| {
            loop {
                check()?;
                if let Some(exit) = child.try_wait()? {
                    job.disarm();
                    return Ok(exit);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let exit = status.inspect_err(|_| {
            job.terminate_all();
            let _ = child.kill();
            let _ = child.wait();
        })?;
        if !exit.success() {
            return Err(Error::other("Check Python and your connection."));
        }
    }
    if !marimo.is_file() {
        return Err(Error::other("The marimo executable is missing. Try again."));
    }
    Ok(())
}

fn canonical_science_op(raw: &str) -> String {
    if raw.contains('.') {
        raw.to_string()
    } else {
        format!("science.{raw}")
    }
}

fn canonical_notebooks_op(raw: &str) -> String {
    if raw.contains('.') {
        raw.to_string()
    } else {
        format!("notebooks.{raw}")
    }
}

fn science_owner_prompt(op: &str, params: &Value) -> Option<(&'static str, String)> {
    match op {
        "science.approve_op" => {
            let id = params.get("opId").and_then(Value::as_str).unwrap_or("op");
            Some((
                "Owner verification was canceled, so the science operation was not approved.",
                format!("Confirm it's you to approve Bio/Molecule operation {id}."),
            ))
        }
        "science.reconcile_op" => {
            let id = params.get("opId").and_then(Value::as_str).unwrap_or("op");
            Some((
                "Owner verification was canceled, so the operation was not reconciled.",
                format!("Confirm it's you to reconcile Bio/Molecule operation {id}."),
            ))
        }
        "science.configure_identity" | "science.clear_identity" => {
            let kind = params
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("identity");
            Some((
                "Owner verification was canceled, so the science credential was not changed.",
                format!("Confirm it's you to update isolated Bio/Molecule credential ({kind})."),
            ))
        }
        _ => None,
    }
}

fn notebook_owner_prompt(op: &str, params: &Value) -> Option<(&'static str, String)> {
    match op {
        "notebooks.hub_configure" | "notebooks.hub_clear_token" => Some((
            "Owner verification was canceled, so the marimoHub configuration was not changed.",
            "Confirm it's you to update self-hosted marimoHub settings.".into(),
        )),
        "notebooks.hub_approve_publish" => {
            let id = params
                .get("proposalId")
                .and_then(Value::as_str)
                .unwrap_or("proposal");
            Some((
                "Owner verification was canceled, so the notebook publish proposal was not approved.",
                format!("Confirm it's you to approve marimoHub publish proposal {id}."),
            ))
        }
        _ => None,
    }
}

fn should_emit_science_updated(op: &str) -> bool {
    !matches!(
        op,
        "science.snapshot"
            | "science.update_config"
            | "science.local_env"
            | "bio.preview_research"
            | "molecule.list_files"
            | "molecule.get_provenance"
            | "molecule.get_tokenization"
            | "science.mcp_tools"
            | "science.verify_contract"
    )
}

fn should_emit_notebooks_updated(op: &str) -> bool {
    !matches!(
        op,
        "notebooks.snapshot"
            | "notebooks.templates"
            | "notebooks.safe_source_probe"
            | "notebooks.check_wasm"
            | "notebooks.mcp_tools"
    )
}

#[tauri::command]
pub async fn science_action(
    action: String,
    params: Option<Value>,
    window: WebviewWindow,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::SecurityProfileBlocked(
            "Open Bio & Molecule in the main Cloak window.".into(),
        ));
    }
    let rt = Arc::clone(&runtime);
    let op = canonical_science_op(&action);
    let p = params.unwrap_or_else(|| json!({}));
    if op == "science.local_env" {
        return Ok(probe_local_env(&rt));
    }
    let mut human_confirmed = Some(false);
    if let Some((cancel_msg, prompt)) = science_owner_prompt(&op, &p) {
        crate::funds::require_owner(&app, &prompt, cancel_msg).await?;
        human_confirmed = Some(true);
    }
    let need_corpus = matches!(
        op.as_str(),
        "bio.stage_openlabs_post" | "molecule.stage_upload"
    );
    let policy = build_policy(&rt, need_corpus, human_confirmed);
    let data_dir: PathBuf = rt.data_dir.clone();
    let op_owned = op.clone();
    let out = tokio::task::spawn_blocking(move || {
        dispatch_science_action(&data_dir, &op_owned, &p, &policy)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("science worker join error: {e}")))?
    .map_err(map_science_err)?;
    if should_emit_science_updated(&op) {
        let _ = app.emit("cloak://science-updated", ());
    }
    Ok(out)
}

#[tauri::command]
pub async fn notebooks_action(
    action: String,
    params: Option<Value>,
    window: WebviewWindow,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::SecurityProfileBlocked(
            "Open Notebooks in the main Cloak window.".into(),
        ));
    }
    let rt = Arc::clone(&runtime);
    let op = canonical_notebooks_op(&action);
    let p = params.unwrap_or_else(|| json!({}));
    let mut human_confirmed = Some(false);
    if let Some((cancel_msg, prompt)) = notebook_owner_prompt(&op, &p) {
        crate::funds::require_owner(&app, &prompt, cancel_msg).await?;
        human_confirmed = Some(true);
    }
    let need_corpus = matches!(
        op.as_str(),
        "notebooks.hub_preview_publish"
            | "notebooks.hub_propose_publish"
            | "notebooks.hub_approve_publish"
    );
    let policy = build_policy(&rt, need_corpus, human_confirmed);
    let data_dir: PathBuf = rt.data_dir.clone();
    let op_owned = op.clone();
    let out = tokio::task::spawn_blocking(move || {
        dispatch_notebooks_action(&data_dir, &op_owned, &p, &policy)
    })
    .await
    .map_err(|e| AppError::Runtime(format!("notebooks worker join error: {e}")))?
    .map_err(map_science_err)?;
    if should_emit_notebooks_updated(&op) {
        let _ = app.emit("cloak://science-updated", ());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{should_emit_notebooks_updated, should_emit_science_updated};

    #[test]
    fn update_config_and_reads_never_emit_science_updated() {
        for op in [
            "science.snapshot",
            "science.update_config",
            "science.local_env",
            "bio.preview_research",
            "molecule.list_files",
            "molecule.get_provenance",
            "molecule.get_tokenization",
            "science.mcp_tools",
            "science.verify_contract",
        ] {
            assert!(!should_emit_science_updated(op), "unexpected emit for {op}");
        }
        for op in [
            "science.approve_op",
            "science.cancel_op",
            "science.reconcile_op",
            "molecule.create_local_lab",
            "molecule.propose_upload",
            "bio.save_research_note",
            "bio.stage_openlabs_post",
        ] {
            assert!(should_emit_science_updated(op), "expected emit for {op}");
        }
        assert!(!should_emit_notebooks_updated("notebooks.snapshot"));
        assert!(should_emit_notebooks_updated("notebooks.commit_all_edits"));
    }
}
