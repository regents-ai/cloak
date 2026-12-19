//! Only the installed, reviewed stdio server may be started. No shell or public MCP proxy.
use super::{Command, Request, invalid, tasks};
use crate::storage::reject_symlink_path;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::watch,
    time::timeout,
};

const VERSION: &str = "5.0.1";
const ENTRY: &str = "dist/mcp-server/index.js";
const ENTRY_SHA: &str = "9fd7aaa759624244bf94b4f4b9f03008b0b26a83c7f04c6de4176fb6e3b3c35b";
const MODERN: &str = "2026-07-28";
const LIMIT: usize = 1024 * 1024;
const TARGET: &str = "https://auth.visacli.sh";
static CANCEL: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);
static SESSION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// macOS arm64, scripts disabled. Hash schemas with JCS.
const PACKAGES: &[&str] = &[
    // npm global layout (`@sentry/node` 10.75.x)
    "da346261879ab580640b0b79010299ebaba13f18540578b661ffdc058ac04baa",
    // npm global layout (`@sentry/node` 10.78.2)
    "584cd28f4ff1e64c62823aa46f76029f6b0513002c9d1346e0bd956d525e00d7",
];
// Locked `npm ci --ignore-scripts --omit=dev` `node_modules` tree (excluding `.package-lock.json`).
const LOCKED_NODE_MODULES: &str =
    "1ebb7fdc617392a7c159bb126c1992af9da0e961cb3562ce62e19e932452fc2f";
const LOCKED_PACKAGE_JSON: &str = include_str!("package.json");
const LOCKED_PACKAGE_LOCK: &str = include_str!("package-lock.json");
const NODES: &[&str] = &[
    "ebd2d552c7bebde593dd0390530963ad28de56bccde6ce387cdbe55fb0b6fb8e",
    "9bd9754f5300bd7910f280d8e413f13bb1460b30457243aa366d253677e893f3",
];
const SCHEMAS: &[(&str, &str)] = &[
    (
        "status",
        "c77e4c35566956dfb43b129a885e578f7c0ff5c6605730ebfa9582b35d628c71",
    ),
    (
        "connect",
        "e401880fb0fa540dd16562b56dee2c840adccd9ea7fd92bb90b194757a84a625",
    ),
    (
        "read",
        "c78e63b73cf3b988cd986b5a14ba3a57a0f811207eb3954d9e9a3af5031092c6",
    ),
    (
        "discover",
        "ec0e995af7cca395cb00b5e4d83e6ccbcc2b8113aa1b059c4ee40455d9b3dcab",
    ),
    (
        "act",
        "9941df7d5fab14c9a5d11c662cea30af5bc8c81e28315a1bc7c1dd51dc3bda7a",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeState {
    Ready,
    NotInstalled,
    NodeMissing,
    NodeUnverified,
    WrongVersion,
    EntryMismatch,
    DependenciesDrifted,
    UnsupportedPlatform,
    Error,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub state: RuntimeState,
    pub version: Option<String>,
    pub expected_version: String,
    pub fingerprint: Option<String>,
    pub node_verified: bool,
    pub entry_verified: bool,
    pub dependencies_verified: bool,
    pub can_install: bool,
    pub ready: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub agent: String,
    pub name: String,
    pub wallet: String,
    pub directory: String,
    pub balance: Option<u64>,
    pub allowance: Option<u64>,
    pub refreshed: i64,
}

#[derive(Default)]
pub(crate) struct Response {
    pub account: Option<Account>,
    pub search: Option<tasks::Search>,
    pub link: Option<String>,
    pub message: Option<String>,
}

struct Installation {
    node: PathBuf,
    entry: PathBuf,
    fingerprint: String,
    node_verified: bool,
    dependencies_verified: bool,
}

pub fn epoch() -> u64 {
    *CANCEL.borrow()
}

pub fn stop() {
    CANCEL.send_modify(|epoch| *epoch = epoch.wrapping_add(1));
}

/// Validates a transient Visa owner approval/setup URL (`https://app.visacli.sh/...`).
pub fn valid_handoff_url(raw: &str, agent_connected: bool) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    if url.scheme() != "https"
        || url.host_str() != Some("app.visacli.sh")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    let first = url
        .path_segments()
        .and_then(|mut s| s.next())
        .unwrap_or_default();
    matches!(
        first,
        "connect" | "setup" | "approve" | "approvals" | "agents"
    ) || (!agent_connected && url.path() == "/protected-agent")
}

fn hash_tree(
    root: &Path,
    relative: &Path,
    hasher: &mut Sha256,
    left: &mut u64,
    skip_package_lock: bool,
) -> io::Result<()> {
    let path = if relative.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    };
    let meta = path.symlink_metadata()?;
    if meta.is_dir() {
        let mut names = fs::read_dir(&path)?
            .map(|e| e.map(|f| f.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort();
        for name in names {
            if name == ".bin"
                || name == ".env"
                || name == ".env.local"
                || name == ".envrc"
                || (skip_package_lock && name == ".package-lock.json")
            {
                continue;
            }
            hash_tree(root, &relative.join(name), hasher, left, skip_package_lock)?;
        }
    } else if meta.is_file() && meta.len() <= *left {
        *left -= meta.len();
        let name = relative.as_os_str().as_encoded_bytes();
        hasher.update((name.len() as u64).to_be_bytes());
        hasher.update(name);
        hasher.update(meta.len().to_be_bytes());
        io::copy(&mut fs::File::open(&path)?, hasher)?;
    } else {
        return Err(invalid(
            "Unexpected package file. Check the Visa CLI installation.",
        ));
    }
    Ok(())
}

fn env_visa_cli_prefix() -> Option<PathBuf> {
    let raw = std::env::var_os("CLOAK_VISA_CLI_PREFIX")?;
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

fn candidate_prefixes() -> Vec<PathBuf> {
    if let Some(override_prefix) = env_visa_cli_prefix() {
        return vec![override_prefix];
    }
    let mut prefixes = Vec::new();
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            prefixes.push(PathBuf::from(local).join("cloak/visa-cli"));
        }
        if let Ok(roaming) = std::env::var("APPDATA") {
            prefixes.push(PathBuf::from(roaming).join("npm"));
        }
        if let Some(home) = crate::storage::user_home_dir() {
            prefixes.push(home.join(".local/share/cloak/visa-cli"));
            prefixes.push(home.join(".npm-global"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = crate::storage::user_home_dir() {
            prefixes.push(home.join(".local/share/cloak/visa-cli"));
            prefixes.push(home.join(".local"));
        }
        prefixes.push(PathBuf::from("/opt/homebrew"));
        prefixes.push(PathBuf::from("/usr/local"));
        #[cfg(target_os = "linux")]
        prefixes.push(PathBuf::from("/usr"));
        if let Some(home) = crate::storage::user_home_dir() {
            prefixes.push(home.join(".npm-global"));
        }
    }
    prefixes
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallLayout {
    Locked,
    Global,
}

fn candidate_installs(prefix: &Path) -> Vec<(InstallLayout, PathBuf)> {
    let mut found = Vec::new();
    let flat_layout = prefix.join("node_modules/@visa/cli");
    if flat_layout.is_dir() {
        found.push((InstallLayout::Locked, flat_layout));
    }
    let unix_layout = prefix.join("lib/node_modules/@visa/cli");
    if unix_layout.is_dir() {
        found.push((InstallLayout::Global, unix_layout));
    }
    found
}

fn node_candidates_for(prefix: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        vec![
            prefix.join("node.exe"),
            prefix.join("bin/node.exe"),
            PathBuf::from("C:\\Program Files\\nodejs\\node.exe"),
        ]
    }
    #[cfg(not(windows))]
    {
        let mut list = vec![prefix.join("bin/node")];
        if managed_prefix().ok().as_deref() == Some(prefix) {
            if let Some(home) = crate::storage::user_home_dir() {
                list.push(home.join(".local/bin/node"));
            }
            list.push(PathBuf::from("/opt/homebrew/bin/node"));
            list.push(PathBuf::from("/usr/local/bin/node"));
            list.push(PathBuf::from("/usr/bin/node"));
        }
        list
    }
}

fn is_verified_node(path: &Path) -> bool {
    let limit = 512 * 1024 * 1024;
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() > limit {
        return false;
    }
    fs::read(path).is_ok_and(|bytes| NODES.contains(&hex::encode(Sha256::digest(&bytes)).as_str()))
}

fn resolve_node_binary(prefix: &Path) -> Option<(PathBuf, bool)> {
    let mut fallback = None;
    for candidate in node_candidates_for(prefix) {
        if let Ok(canon) = candidate.canonicalize()
            && canon.is_file()
        {
            if is_verified_node(&canon) {
                return Some((canon, true));
            }
            if fallback.is_none() {
                fallback = Some((canon, false));
            }
        }
    }
    fallback
}

fn managed_prefix() -> io::Result<PathBuf> {
    if let Some(override_prefix) = env_visa_cli_prefix() {
        return Ok(override_prefix);
    }
    let home = crate::storage::user_home_dir()
        .ok_or_else(|| invalid("Could not locate your home folder."))?;
    Ok(home.join(".local/share/cloak/visa-cli"))
}

fn resolve_verified_node_and_npm() -> Option<(PathBuf, PathBuf)> {
    let prefix = managed_prefix().ok()?;
    let (node, verified) = resolve_node_binary(&prefix)?;
    if !verified {
        return None;
    }
    let prefixes = [
        Some(node.parent()?.join("..")),
        #[cfg(target_os = "macos")]
        ["/opt/homebrew/", "/usr/local/"]
            .into_iter()
            .find(|prefix| node.starts_with(prefix))
            .map(PathBuf::from),
    ];
    for root in prefixes.into_iter().flatten() {
        if let Ok(canon) = root
            .join("lib/node_modules/npm/bin/npm-cli.js")
            .canonicalize()
            && canon.is_file()
        {
            return Some((node, canon));
        }
    }
    None
}

fn verify_tree_hash(
    layout: InstallLayout,
    prefix: &Path,
    pkg_root: &Path,
) -> io::Result<(String, bool)> {
    let mut digest = Sha256::new();
    let mut left = 512 * 1024 * 1024;
    let (hash_root, skip_lock) = match layout {
        InstallLayout::Locked => (prefix.join("node_modules").canonicalize()?, true),
        InstallLayout::Global => (pkg_root.to_owned(), false),
    };
    hash_tree(&hash_root, Path::new(""), &mut digest, &mut left, skip_lock)?;
    let fp = format!("{:x}", digest.finalize());
    let ok = match layout {
        InstallLayout::Locked => fp == LOCKED_NODE_MODULES,
        InstallLayout::Global => PACKAGES.contains(&fp.as_str()),
    };
    Ok((fp, ok))
}

fn make_inspection(
    state: RuntimeState,
    version: Option<String>,
    fingerprint: Option<String>,
    checks: (bool, bool, bool),
    can_install: bool,
    detail: impl Into<String>,
) -> Inspection {
    Inspection {
        ready: state == RuntimeState::Ready,
        state,
        version,
        expected_version: VERSION.into(),
        fingerprint,
        node_verified: checks.0,
        entry_verified: checks.1,
        dependencies_verified: checks.2,
        can_install,
        detail: detail.into(),
    }
}

fn is_verified_entry(pkg_root: &Path) -> bool {
    let entry = pkg_root.join(ENTRY);
    entry
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
        && fs::read(&entry).is_ok_and(|bytes| format!("{:x}", Sha256::digest(&bytes)) == ENTRY_SHA)
}

fn evaluate_candidate(
    prefix: &Path,
    layout: InstallLayout,
    pkg_dir: &Path,
    can_install: bool,
) -> (Option<Installation>, Inspection) {
    let fail = |state, ver, checks, msg: &str| {
        (
            None,
            make_inspection(state, ver, None, checks, can_install, msg),
        )
    };
    let macos_arm64 = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let Ok(root) = pkg_dir.canonicalize() else {
        return fail(
            RuntimeState::Error,
            None,
            (false, false, false),
            "Could not open the Visa CLI folder. Check its files and permissions.",
        );
    };
    let Some((node, node_verified)) = resolve_node_binary(prefix) else {
        return fail(
            RuntimeState::NodeMissing,
            None,
            (false, false, false),
            "Install Node.js 26.8.1 or Homebrew Node.js 25.8.0 beside Visa CLI, then check again.",
        );
    };
    let manifest_path = root.join("package.json");
    let manifest = manifest_path
        .symlink_metadata()
        .ok()
        .filter(|m| m.is_file() && m.len() <= LIMIT as u64)
        .and_then(|_| fs::File::open(&manifest_path).ok())
        .and_then(|f| serde_json::from_reader::<_, Value>(f).ok());
    let Some(manifest) = manifest else {
        return fail(
            RuntimeState::Error,
            None,
            (node_verified, false, false),
            "Could not read or verify the Visa CLI package manifest.",
        );
    };
    let found_version = manifest["version"].as_str().map(str::to_owned);
    if manifest["name"] != "@visa/cli" || found_version.as_deref() != Some(VERSION) {
        let msg = format!(
            "Found Visa CLI {}. Cloak requires version {VERSION}.",
            found_version.as_deref().unwrap_or("unknown")
        );
        return fail(
            RuntimeState::WrongVersion,
            found_version,
            (node_verified, false, false),
            &msg,
        );
    }
    if !is_verified_entry(&root) {
        return fail(
            RuntimeState::EntryMismatch,
            found_version,
            (node_verified, false, false),
            "Visa CLI server files do not match the verified 5.0.1 release. Reinstall to continue.",
        );
    }
    let entry = root.join(ENTRY);
    let Ok((fingerprint, deps_ok)) = verify_tree_hash(layout, prefix, &root) else {
        return fail(
            RuntimeState::Error,
            found_version,
            (node_verified, true, false),
            "Could not verify the Visa CLI dependency folder. Reinstall or check permissions.",
        );
    };
    let (state, detail) = if !macos_arm64 {
        (
            RuntimeState::UnsupportedPlatform,
            "Visa CLI 5.0.1 is verified, and connecting currently requires an Apple silicon Mac. You can still draft and review here.",
        )
    } else if !node_verified {
        (
            RuntimeState::NodeUnverified,
            "Visa CLI 5.0.1 is installed, and Cloak needs Node.js 26.8.1 or Homebrew Node.js 25.8.0.",
        )
    } else if !deps_ok {
        (
            RuntimeState::DependenciesDrifted,
            "Visa CLI 5.0.1 is installed, and its dependencies differ from Cloak’s verified build. Sync Visa CLI to continue.",
        )
    } else {
        (
            RuntimeState::Ready,
            "Visa CLI 5.0.1 is verified and ready to connect.",
        )
    };
    let inspection = make_inspection(
        state,
        found_version,
        Some(fingerprint.clone()),
        (node_verified, true, deps_ok),
        can_install,
        detail,
    );
    let install = (state == RuntimeState::Ready).then_some(Installation {
        node,
        entry,
        fingerprint,
        node_verified,
        dependencies_verified: deps_ok,
    });
    (install, inspection)
}

fn scan() -> (Option<Installation>, Inspection) {
    let macos_arm64 = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let can_install = macos_arm64 && resolve_verified_node_and_npm().is_some();
    let mut best: Option<Inspection> = None;
    for prefix in candidate_prefixes() {
        for (layout, pkg_dir) in candidate_installs(&prefix) {
            let (install, report) = evaluate_candidate(&prefix, layout, &pkg_dir, can_install);
            if install.is_some() {
                return (install, report);
            }
            if best.is_none() {
                best = Some(report);
            }
        }
    }
    if let Some(report) = best {
        return (None, report);
    }
    let host_node = managed_prefix().ok().and_then(|p| resolve_node_binary(&p));
    let node_verified = host_node.as_ref().is_some_and(|(_, ok)| *ok);
    let (state, detail) = if !macos_arm64 {
        (
            RuntimeState::UnsupportedPlatform,
            "Connecting requires an Apple silicon Mac. You can still draft and review tasks locally here.",
        )
    } else if can_install {
        (
            RuntimeState::NotInstalled,
            "Install Visa CLI 5.0.1 to verify your Visa card and connect.",
        )
    } else if host_node.is_none() {
        (
            RuntimeState::NodeMissing,
            "Install Node.js 26.8.1 or Homebrew Node.js 25.8.0, then check again to install Visa CLI.",
        )
    } else if !node_verified {
        (
            RuntimeState::NodeUnverified,
            "Cloak needs Node.js 26.8.1 or Homebrew Node.js 25.8.0 before installing Visa CLI.",
        )
    } else {
        (
            RuntimeState::NotInstalled,
            "Visa CLI was not found. Install Visa CLI 5.0.1 using the guide below, then check again.",
        )
    };
    (
        None,
        make_inspection(
            state,
            None,
            None,
            (node_verified, false, false),
            can_install,
            detail,
        ),
    )
}

fn locate() -> io::Result<Installation> {
    let (install, report) = scan();
    install.ok_or_else(|| io::Error::other(report.detail))
}

pub fn inspect() -> Inspection {
    scan().1
}

/// Installs the exact SHA-512-locked `@visa/cli@5.0.1` dependency tree with scripts disabled
/// into `$HOME/.local/share/cloak/visa-cli` and verifies its SHA-256 before swapping it in.
pub(crate) async fn install(
    request: &Request,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<Inspection> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err(invalid(
            "One-click Visa CLI install is currently available on Apple silicon Macs.",
        ));
    }
    let current = || allowed() && request.epoch == Some(epoch());
    if !current() {
        return Err(invalid(
            "Visa needs Cloud allowed with Strict Offline Session off to install.",
        ));
    }
    let mut cancel = CANCEL.subscribe();
    let _session = SESSION
        .try_lock()
        .map_err(|_| invalid("Another Visa request is still active."))?;
    let (node, npm_cli) = resolve_verified_node_and_npm().ok_or_else(|| {
        invalid("Install Node.js 26.8.1 or Homebrew Node.js 25.8.0 with npm, then try again.")
    })?;
    let target = managed_prefix()?;
    let parent = target
        .parent()
        .ok_or_else(|| invalid("Could not locate Cloak’s local share folder."))?;
    reject_symlink_path(parent)?;
    reject_symlink_path(&target)?;
    crate::storage::make_owner_only_dir(parent)?;

    let run_id = uuid::Uuid::new_v4();
    // Keep both directories scoped to this attempt, including when its future is dropped.
    let stage_dir = tempfile::Builder::new()
        .prefix(".visa-cli-staging-")
        .tempdir_in(parent)?;
    let home_dir = tempfile::Builder::new()
        .prefix(".visa-cli-npm-home-")
        .tempdir_in(parent)?;
    let staging = stage_dir.path();
    let npm_home = home_dir.path();
    crate::storage::make_owner_only_dir(staging)?;
    crate::storage::make_owner_only_dir(npm_home)?;
    fs::write(staging.join("package.json"), LOCKED_PACKAGE_JSON)?;
    fs::write(staging.join("package-lock.json"), LOCKED_PACKAGE_LOCK)?;

    let mut cmd = tokio::process::Command::new(&node);
    cmd.arg(&npm_cli)
        .args([
            "ci",
            "--ignore-scripts",
            "--omit=dev",
            "--no-audit",
            "--no-fund",
            "--silent",
        ])
        .current_dir(staging)
        .env_clear()
        .env("HOME", npm_home)
        .env("npm_config_cache", npm_home.join(".npm"))
        .env("npm_config_globalconfig", "/dev/null")
        .env("npm_config_ignore_scripts", "true")
        .env("npm_config_audit", "false")
        .env("npm_config_fund", "false")
        .env("npm_config_update_notifier", "false")
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if !current() || cancel.has_changed().unwrap_or(true) {
        return Err(invalid("Visa CLI installation was stopped."));
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| invalid("Could not start npm to install Visa CLI."))?;
    let wait_res = tokio::select! {
        _ = cancel.changed() => {
            let _ = child.kill().await;
            Err(invalid("Visa CLI installation was stopped."))
        }
        done = timeout(Duration::from_secs(90), child.wait()) => {
            match done {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(_)) => Err(invalid("npm could not download Visa CLI 5.0.1. Check your internet connection and try again.")),
                Ok(Err(_)) => Err(invalid("Could not finish installing Visa CLI.")),
                Err(_) => {
                    let _ = child.kill().await;
                    Err(invalid("Installing Visa CLI timed out. Check your connection and try again."))
                }
            }
        }
    };
    wait_res?;
    let pkg_root = staging.join("node_modules/@visa/cli");
    let tree_ok =
        verify_tree_hash(InstallLayout::Locked, staging, &pkg_root).is_ok_and(|(_, ok)| ok);
    if !is_verified_entry(&pkg_root) || !tree_ok {
        return Err(invalid(
            "Downloaded Visa CLI files did not match Cloak’s verified checksum. Nothing was changed.",
        ));
    }
    if !current() || cancel.has_changed().unwrap_or(true) {
        return Err(invalid(
            "Connection settings changed. Visa CLI was not replaced.",
        ));
    }
    let backup = parent.join(format!(".visa-cli-backup-{run_id}"));
    let had_target = target.exists();
    if had_target && fs::rename(&target, &backup).is_err() {
        return Err(invalid("Could not replace the existing Visa CLI folder."));
    }
    if fs::rename(staging, &target).is_err() {
        if had_target {
            let _ = fs::rename(&backup, &target);
        }
        return Err(invalid("Could not finalize the Visa CLI installation."));
    }
    let report = inspect();
    if !report.ready {
        if fs::rename(&target, staging).is_err()
            || (had_target && fs::rename(&backup, &target).is_err())
        {
            return Err(invalid(
                "Visa CLI verification failed. Check the installation folder before trying again.",
            ));
        }
        return Err(invalid(
            "Visa CLI verification failed. The previous setup was kept.",
        ));
    }
    if had_target {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(report)
}

pub(crate) fn protocol_error() -> io::Error {
    invalid("Visa returned an unrecognized response. No request was retried.")
}

pub(crate) struct Client<'a> {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    tools: BTreeMap<String, String>,
    allowed: &'a (dyn Fn() -> bool + Send + Sync),
}

impl Client<'_> {
    async fn rpc(&mut self, method: &str, mut params: Value) -> io::Result<Value> {
        if !(self.allowed)() {
            return Err(invalid("Connection settings changed."));
        }
        self.next += 1;

        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": MODERN,
            "io.modelcontextprotocol/clientInfo": {"name": "Cloak", "version": "1"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let frame = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
            "id": self.next
        });
        let mut bytes = serde_json::to_vec(&frame)?;
        // At most 8 MiB of staged bytes plus base64 framing. Replies stay capped at 1 MiB.
        if bytes.len() >= 12 * LIMIT {
            return Err(protocol_error());
        }
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        loop {
            let mut line = Vec::new();
            (&mut self.output)
                .take(LIMIT as u64)
                .read_until(b'\n', &mut line)
                .await?;
            if line.last() != Some(&b'\n') {
                return Err(protocol_error());
            }
            let reply: Value = serde_json::from_slice(&line)?;
            if reply["jsonrpc"] != "2.0" {
                return Err(protocol_error());
            }
            if let Some(name) = reply["method"].as_str() {
                if reply.get("id").is_some()
                    || !name.starts_with("notifications/")
                    || name == "notifications/tools/list_changed"
                {
                    return Err(protocol_error());
                }
                continue;
            }
            if reply["id"] != self.next {
                return Err(protocol_error());
            }
            if reply.get("error").is_some() {
                return Err(protocol_error());
            }
            return reply.get("result").cloned().ok_or_else(protocol_error);
        }
    }

    async fn negotiate(&mut self) -> io::Result<()> {
        let discovery = self.rpc("server/discover", json!({})).await?;
        if !discovery.is_object()
            || !discovery["supportedVersions"]
                .as_array()
                .is_some_and(|versions| versions.iter().any(|v| v == MODERN))
        {
            return Err(protocol_error());
        }
        let mut params = json!({});
        for _ in 0..8 {
            let page = self.rpc("tools/list", params).await?;
            for tool in page["tools"].as_array().ok_or_else(protocol_error)? {
                let name = tool["name"].as_str().ok_or_else(protocol_error)?;
                let schemas = (&tool["inputSchema"], &tool["outputSchema"]);
                let hash = format!(
                    "{:x}",
                    Sha256::digest(
                        crate::jcs::canonical_jcs_bytes(&schemas).map_err(|_| protocol_error())?
                    )
                );
                if self.tools.insert(name.into(), hash).is_some() {
                    return Err(protocol_error());
                }
            }
            let Some(cursor) = page["nextCursor"].as_str() else {
                return Ok(());
            };
            params = json!({"cursor": cursor});
        }
        Err(protocol_error())
    }

    pub(crate) fn require_tool(&self, name: &str) -> io::Result<()> {
        if !SCHEMAS
            .iter()
            .any(|(tool, hash)| *tool == name && self.tools.get(name).is_some_and(|v| v == hash))
        {
            return Err(invalid("This Visa tool has changed or is unavailable."));
        }
        Ok(())
    }

    pub(crate) async fn tool(&mut self, name: &str, args: Value) -> io::Result<Value> {
        self.require_tool(name)?;
        let response = self
            .rpc("tools/call", json!({"name": name, "arguments": args}))
            .await?;
        let data = &response["structuredContent"];
        if matches!(name, "status" | "act")
            && args
                .get("idempotency_key")
                .or(args.get("operation"))
                .is_some()
            && data["code"] == "owner_declined"
            && data["next"] == "stop"
        {
            return Ok(data.clone());
        }
        if response["isError"] == true
            || data["ok"] == false
            || data.get("code").is_some()
            || data.get("error").is_some()
        {
            return Err(invalid(match data["code"].as_str().unwrap_or("") {
                "owner_declined" => "You declined the request in Visa.",
                "agent_inactive" | "setup_required" => {
                    "Check your original agent in Visa before continuing."
                }
                "expired" => "The Visa request expired. Check its status.",
                "over_max" | "wallet_funds_insufficient" => {
                    "Visa requires a fee. Cloak only submits free entries."
                }
                "rate_limited" => "Visa is limiting requests. Try again later.",
                "local_keystore" => "Visa could not access the system keychain.",
                _ => "Visa could not complete this step. Check its status before continuing.",
            }));
        }
        if !data["next"].is_string() || !data["turn"].is_string() {
            return Err(protocol_error());
        }
        Ok(data.clone())
    }
}

// The owner link is transient. Do not persist it in a draft, journal or diagnostic.
pub(crate) fn owner_link(data: &Value) -> Option<String> {
    [
        "/approval_url",
        "/setup_url",
        "/owner_url",
        "/owner/url",
        "/setup/owner_url",
        "/connect_url",
        "/approval/url",
        "/connection/url",
        "/setup/url",
        "/connection/approval_url",
        "/waiting_on/approval_url",
        "/waiting_on/url",
        "/url",
    ]
    .iter()
    .find_map(|key| data.pointer(key)?.as_str().map(str::to_owned))
}

fn account(data: &Value, prior: Option<&Account>) -> io::Result<Account> {
    let agent = &data["agent"];
    let id = agent["id"]
        .as_str()
        .or(agent["agent_id"].as_str())
        .or(agent["tap_agent_id"].as_str())
        .ok_or_else(protocol_error)?;
    let context = &data["wallet_context"];
    let wallet = match context["chain_id"].as_u64() {
        Some(4217) => context["account_address"].as_str(),
        _ => None,
    }
    .unwrap_or_default();
    let micros = |key: &str| {
        data["money"][key]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
    };
    if data["connected"] != true
        || id.is_empty()
        || id.len() > 128
        || agent["lifecycle"]
            .as_str()
            .is_some_and(|state| state != "active")
        || prior.is_some_and(|b| {
            // A setup reply can precede creation of the Tempo address. Never replace a bound wallet.
            b.agent != id
                || (b.wallet != wallet
                    && (!b.wallet.is_empty() || !crate::vault::is_valid_evm_address(wallet)))
        })
    {
        return Err(invalid(
            "Could not verify the original Visa agent and wallet.",
        ));
    }
    Ok(Account {
        agent: id.into(),
        name: agent["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id)
            .into(),
        wallet: wallet.into(),
        directory: agent["directory"]
            .as_str()
            .or(agent["directory_origin"].as_str())
            .map(str::to_owned)
            .or_else(|| {
                agent["tap_agent_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(|id| format!("ID {id} · Environment unverified"))
            })
            .unwrap_or_else(|| "Unverified".into()),
        balance: micros("balance_micros"),
        allowance: micros("authorization_remaining_micros"),
        refreshed: chrono::Utc::now().timestamp(),
    })
}

pub(crate) async fn read(
    data_dir: &Path,
    request: &Request,
    binding: Option<&Account>,
    query: &str,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<Response> {
    let command = &request.command;
    let current = || allowed() && request.epoch == Some(epoch());
    let allowed = &current;
    let mut cancel = CANCEL.subscribe();
    let _session = SESSION
        .try_lock()
        .map_err(|_| invalid("Another Visa request is still active."))?;
    let install = locate()?;
    if !cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || !install.node_verified
        || !install.dependencies_verified
        || install.fingerprint.is_empty()
    {
        return Err(invalid(
            "This Visa CLI installation has not been verified for live launch on this device.",
        ));
    }
    if !allowed()
        || cancel.has_changed().unwrap_or(true)
        || (binding.is_none() && *command != Command::Connect)
    {
        return Err(invalid("Review the connection before continuing."));
    }
    let home = data_dir.join("visa/runtime");
    reject_symlink_path(&home)?;
    crate::storage::make_owner_only_dir(&home)?;
    let mut cmd = tokio::process::Command::new(install.node);
    cmd.arg(install.entry)
        .current_dir(&home)
        .env_clear()
        .env("HOME", &home)
        .env("VISA_CLI_HOME", home.join("visa"))
        .env("VISA_CLI_RUNTIME", "Cloak")
        .env("VISA_SUPPRESS_BROWSER", "1")
        .env("VISA_RUNTIME_CUSTODY_PROFILE", "os")
        .env("VISA_AUTO_UPDATE", "off")
        .env("VISA_TEMPO_NETWORK", "mainnet")
        .env("VISA_AUTH_URL", TARGET)
        .env("VISA_CLI_NO_CRASH_REPORTS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(not(windows))]
    cmd.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    let mut client = Client {
        input: child.stdin.take().ok_or_else(protocol_error)?,
        output: BufReader::new(child.stdout.take().ok_or_else(protocol_error)?),
        next: 0,
        tools: BTreeMap::new(),
        allowed,
    };
    let call = async {
        client.negotiate().await?;
        // Confined to Cloak's own HOME; never query a default agent in the owner's CLI.
        let args = binding
            .map(|b| json!({"agent": b.agent}))
            .unwrap_or_else(|| json!({}));
        let mut status = client.tool("status", args.clone()).await?;
        if *command == Command::Connect && binding.is_none() && status["connected"] != true {
            if status["turn"] == "owner" {
                return Ok(Response {
                    link: owner_link(&status),
                    message: Some(
                        "Finish the existing setup in Visa, then choose Continue setup.".into(),
                    ),
                    ..Response::default()
                });
            }
            if status["next"] != "connect" && status["next"] != "call_again" {
                return Err(invalid(
                    match status.pointer("/setup/reason").and_then(Value::as_str) {
                        Some("expired") => "Setup expired. Open Visa to restart setup.",
                        Some("declined") => "Setup was declined in Visa. No new request was sent.",
                        _ => "Check the pending setup in Visa.",
                    },
                ));
            }
            let setup = client.tool("connect", json!({})).await?;
            if setup["state"] != "connected"
                && (setup["turn"] == "owner" || setup["next"] == "call_again")
            {
                let link = owner_link(&setup);
                let message = if link.is_some() {
                    "Review Cloak in Visa. After approval, return here and choose Continue setup."
                } else {
                    "Visa is still waiting. Check your Visa Console, then choose Continue setup."
                };
                return Ok(Response {
                    link,
                    message: Some(message.into()),
                    ..Response::default()
                });
            }
            status = client.tool("status", args).await?;
        }
        let mut active = account(&status, binding)?;
        if binding.is_none() {
            let verified = client
                .tool("status", json!({"agent": active.agent}))
                .await?;
            active = account(&verified, Some(&active))?;
        }
        let mut result = Response::default();
        match command {
            Command::Find | Command::IncludeAll => {
                result.search = Some(
                    tasks::find(
                        &mut client,
                        &active.agent,
                        query,
                        *command == Command::IncludeAll,
                    )
                    .await?,
                );
            }
            Command::Submit | Command::Check => {
                result = tasks::worker(data_dir, &mut client, request, &active, allowed).await?;
            }
            _ => {}
        }
        result.account = Some(active);
        Ok(result)
    };
    let result = tokio::select! {
        _ = cancel.changed() => Err(invalid("Visa stopped. Check status before continuing.")),
        outcome = timeout(Duration::from_secs(30), call) => outcome.unwrap_or_else(|_| {
            Err(invalid("Visa did not respond. Check status before continuing."))
        }),
    };
    drop(client);
    if timeout(Duration::from_millis(300), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_handoff_url_enforces_origin_and_paths() {
        assert!(valid_handoff_url(
            "https://app.visacli.sh/connect/abc",
            false
        ));
        assert!(valid_handoff_url(
            "https://app.visacli.sh/approve/op-1",
            true
        ));
        assert!(valid_handoff_url(
            "https://app.visacli.sh/protected-agent",
            false
        ));
        assert!(!valid_handoff_url(
            "https://app.visacli.sh/protected-agent",
            true
        ));
        assert!(!valid_handoff_url(
            "http://app.visacli.sh/connect/abc",
            false
        ));
        assert!(!valid_handoff_url(
            "https://evil.example/connect/abc",
            false
        ));
        assert!(!valid_handoff_url(
            "https://user@app.visacli.sh/connect/abc",
            false
        ));
        assert!(!valid_handoff_url(
            "https://app.visacli.sh:8443/connect/abc",
            false
        ));
        assert!(!valid_handoff_url("https://app.visacli.sh/wallet", true));
    }

    #[test]
    fn runtime_state_serializes_as_expected() {
        assert_eq!(
            serde_json::to_value(RuntimeState::DependenciesDrifted).unwrap(),
            json!("dependenciesDrifted")
        );
        assert_eq!(
            serde_json::to_value(RuntimeState::NotInstalled).unwrap(),
            json!("notInstalled")
        );
        assert_eq!(
            serde_json::to_value(RuntimeState::Ready).unwrap(),
            json!("ready")
        );
        let report = make_inspection(
            RuntimeState::DependenciesDrifted,
            Some("5.0.1".into()),
            Some("abc".into()),
            (true, true, false),
            true,
            "Sync needed",
        );
        assert!(!report.ready);
        assert!(report.can_install);
        assert_eq!(report.expected_version, "5.0.1");
    }

    #[test]
    fn locked_manifest_pins_exact_version() {
        let pkg: Value = serde_json::from_str(LOCKED_PACKAGE_JSON).unwrap();
        assert_eq!(pkg["dependencies"]["@visa/cli"], VERSION);
        let lock: Value = serde_json::from_str(LOCKED_PACKAGE_LOCK).unwrap();
        assert_eq!(lock["lockfileVersion"], 3);
        assert!(
            lock["packages"]["node_modules/@visa/cli"]["integrity"]
                .as_str()
                .is_some_and(|s| s.starts_with("sha512-"))
        );
    }

    #[test]
    fn epoch_advances_monotonically_on_stop() {
        let before = epoch();
        stop();
        assert_eq!(epoch(), before.wrapping_add(1));
    }

    #[test]
    fn account_validation_rejects_mismatch_and_inactive() {
        let valid = json!({
            "connected": true,
            "agent": {
                "id": "agent-1",
                "name": "Cloak Worker",
                "lifecycle": "active",
                "directory": "production"
            },
            "wallet_context": {
                "chain_id": 4217,
                "account_address": "0x1111111111111111111111111111111111111111"
            },
            "money": {
                "balance_micros": "1500000",
                "authorization_remaining_micros": "0"
            }
        });
        let first = account(&valid, None).unwrap();
        assert_eq!(first.balance, Some(1_500_000));
        assert_eq!(first.directory, "production");

        let mut drifted = valid.clone();
        drifted["agent"]["id"] = json!("agent-2");
        assert!(account(&drifted, Some(&first)).is_err());

        let mut paused = valid;
        paused["agent"]["lifecycle"] = json!("paused");
        assert!(account(&paused, None).is_err());
    }
}
