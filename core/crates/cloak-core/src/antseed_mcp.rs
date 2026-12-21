//! Antseed local-agent MCP domain (`cloak_antseed_*`) with Plane A/B financial isolation,
//! human-only security posture enforcement, and `ApprovalBindingV3` proposal staging.
//!
//! # Invariants
//! 1. **Plane A / Plane B Financial Isolation:** `cloak_antseed_health` and `cloak_antseed_job_status`
//!    structurally omit owner wallet addresses, USDC balances, ETH gas, stakes, deposits, and earnings.
//! 2. **Human-Only Security Posture:** Connected agents can NEVER toggle `SecurityProfile`,
//!    `offlineSessionEnforced`, Tor routing, or `SpendPolicy` through `cloak_antseed_*`.
//! 3. **Propose-Only Consequential Actions:** `cloak_antseed_propose_action` never executes
//!    value-moving or serving-lifecycle mutations; it stages an `ApprovalBindingV3`-bound proposal
//!    in an owner-only journal (`0600`) surfaced by `collect_pending_proposals`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration as StdDuration, Instant};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent_home::PolicyEpochStore;
use crate::app_platform::{
    DEFAULT_GUARD_MAX_BYTES, DEFAULT_JOURNAL_MAX_BYTES, DomainMcpCallContext, EgressTransport,
    OwnerOnlyJournal, PendingProposalItem, PendingProposalStatus, compute_posture_hash,
    evaluate_egress_policy, guard_untrusted_text, mcp_tool_def, read_bounded_json,
    reject_symlink_path,
};
use crate::approval_contract::{APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, write_owner_only_atomically,
};

pub const ANTSEED_MCP_READ_TOOLS: &[&str] = &[
    "cloak_antseed_health",
    "cloak_antseed_market_search",
    "cloak_antseed_job_status",
];

pub const ANTSEED_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_antseed_propose_action"];

const ALLOWED_PROPOSAL_ACTIONS: &[&str] = &[
    "authorize_self",
    "buyer_withdraw",
    "seller_register",
    "stake",
    "extend",
    "max_lock",
    "claim_rewards",
    "withdraw",
    "colony_link_payout",
    "colony_start_paid",
    "colony_pause",
    "colony_resume",
    "buyer_start",
    "seller_start",
    "start_downloaded_model",
    "private_funds_reconcile",
    "verifier_repair",
];

pub const ANTSEED_VERIFIER_PACKAGE: &str = "@antseed/antseed-verifier";
pub const MIN_ANTSEED_CLI_VERSION: &str = "0.1.278";
pub const MIN_ANTSEED_NODE_MAJOR: u32 = 20;
const ANTSEED_HOST_PEER_PACKAGE: &str = "@antseed/node";
const MAX_VERIFIER_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_REPAIR_OUTPUT_BYTES: usize = 64 * 1024;

/// Strictly validates a SemVer pin (e.g. `0.1.13` or `0.1.13-rc.1`) with zero shell/path tokens.
pub fn is_valid_strict_semver(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 32 || !raw.is_ascii() || raw != raw.trim() {
        return false;
    }
    let (core, pre) = match raw.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (raw, None),
    };
    let mut parts = core.split('.');
    for _ in 0..3 {
        let Some(seg) = parts.next() else {
            return false;
        };
        if seg.is_empty()
            || !seg.bytes().all(|b| b.is_ascii_digit())
            || (seg.len() > 1 && seg.starts_with('0'))
        {
            return false;
        }
    }
    if parts.next().is_some() {
        return false;
    }
    if let Some(pre) = pre {
        if pre.is_empty() {
            return false;
        }
        for ident in pre.split('.') {
            if ident.is_empty()
                || !ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return false;
            }
        }
    }
    true
}

/// Parses `@antseed/antseed-verifier` version-lock errors emitted by the Antseed buyer proxy,
/// returning `(pinned_version, installed_version)` only when strict SemVer validation passes.
pub fn parse_verifier_mismatch_error(message: &str) -> Option<(String, Option<String>)> {
    if !message.contains(ANTSEED_VERIFIER_PACKAGE) {
        return None;
    }
    let marker = "version-locked to ";
    let idx = message.find(marker)?;
    let rest = &message[idx + marker.len()..];
    let pinned = rest
        .split_whitespace()
        .next()?
        .trim_end_matches(['.', ',', ';', ')', '"', '\'']);
    if !is_valid_strict_semver(pinned) {
        return None;
    }
    let installed = rest.find("but version ").and_then(|pos| {
        let ver = rest[pos + "but version ".len()..]
            .split_whitespace()
            .next()?
            .trim_end_matches(['.', ',', ';', ')', '"', '\'']);
        is_valid_strict_semver(ver).then(|| ver.to_string())
    });
    Some((pinned.to_string(), installed))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedVerifierStatus {
    pub status: String,
    pub package: String,
    pub pinned_version: Option<String>,
    pub installed_version: Option<String>,
    pub host_peer_version: Option<String>,
    pub plugins_dir: String,
    pub repair_command: Option<String>,
    pub detail: Option<String>,
}

fn extract_quoted_field(block: &str, field: &str) -> Option<String> {
    let mut search = block;
    while let Some(pos) = search.find(field) {
        let after = &search[pos + field.len()..];
        let trimmed = after.trim_start();
        let after_quote = trimmed.strip_prefix('"').or(Some(trimmed))?;
        let Some(after_colon) = after_quote.trim_start().strip_prefix(':') else {
            search = after;
            continue;
        };
        let val_start = after_colon.trim_start();
        let quote = val_start.chars().next()?;
        if quote != '\'' && quote != '"' {
            search = after;
            continue;
        }
        let body = &val_start[quote.len_utf8()..];
        let end = body.find(quote)?;
        let candidate = body[..end].trim();
        if is_valid_strict_semver(candidate) {
            return Some(candidate.to_string());
        }
        search = after;
    }
    None
}

fn extract_pinned_verifier_from_registry(registry_js: &str) -> Option<String> {
    let idx = registry_js.find(ANTSEED_VERIFIER_PACKAGE)?;
    let tail = &registry_js[idx..];
    let end = tail.find('}').unwrap_or(tail.len().min(512));
    extract_quoted_field(&tail[..end], "version")
}

fn find_cli_package_root(cli_binary: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(cli_binary).ok()?;
    let mut dir = canonical.parent()?;
    for _ in 0..5 {
        if dir.join("dist").join("plugins").join("registry.js").is_file() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
    None
}

fn read_cli_host_peer_version(cli_root: &Path) -> Option<String> {
    let bundled = cli_root
        .join("node_modules")
        .join("@antseed")
        .join("node")
        .join("package.json");
    if let Ok(Some(bytes)) =
        read_bounded_regular_file_if_present(&bundled, MAX_VERIFIER_MANIFEST_BYTES, "node manifest")
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && let Some(ver) = val.get("version").and_then(Value::as_str)
        && is_valid_strict_semver(ver)
    {
        return Some(ver.to_string());
    }
    let root_pkg = cli_root.join("package.json");
    let bytes = read_bounded_regular_file_if_present(
        &root_pkg,
        MAX_VERIFIER_MANIFEST_BYTES,
        "cli package.json",
    )
    .ok()??;
    let val = serde_json::from_slice::<Value>(&bytes).ok()?;
    let ver = val.pointer("/dependencies/@antseed~1node")?.as_str()?;
    is_valid_strict_semver(ver).then(|| ver.to_string())
}

fn default_antseed_search_dirs(home_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    dirs.push(home_dir.join(".local").join("bin"));
    dirs.push(home_dir.join(".npm-global").join("bin"));
    #[cfg(unix)]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    dirs
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_default_antseed_binary(home_dir: &Path) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["antseed.cmd", "antseed.exe", "antseed"]
    } else {
        &["antseed"]
    };
    for dir in default_antseed_search_dirs(home_dir) {
        for name in names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_default_node_binary(home_dir: &Path) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["node.exe", "node.cmd", "node"]
    } else {
        &["node"]
    };
    for dir in default_antseed_search_dirs(home_dir) {
        for name in names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn parse_semver_triple(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split_whitespace()
        .find(|tok| tok.chars().next().is_some_and(|c| c.is_ascii_digit()))?
        .split(['-', '+'])
        .next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

fn run_version_probe(binary: &Path, arg: &str) -> Option<String> {
    let out = Command::new(binary)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_owned())
    }
}

/// Cross-platform detection of `@antseed/cli` (>= 0.1.278) and Node.js (>= 20).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedCliDetection {
    pub cli_path: Option<String>,
    pub cli_version: Option<String>,
    pub cli_installed: bool,
    pub cli_meets_minimum: bool,
    pub node_path: Option<String>,
    pub node_version: Option<String>,
    pub node_major: Option<u32>,
    pub node_meets_minimum: bool,
    pub install_hint: String,
}

/// Strictly read-only detection of `antseed` CLI and `node` runtime on macOS, Windows, and Linux.
pub fn resolve_antseed_cli_and_node(home_dir: &Path) -> AntseedCliDetection {
    let base_home = std::fs::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());
    let node_bin = resolve_default_node_binary(&base_home);
    let node_version = node_bin
        .as_deref()
        .and_then(|p| run_version_probe(p, "--version"));
    let node_major = node_version
        .as_deref()
        .and_then(parse_semver_triple)
        .map(|(maj, _, _)| maj);
    let node_meets_minimum = node_major.is_some_and(|m| m >= MIN_ANTSEED_NODE_MAJOR);

    let cli_bin = resolve_default_antseed_binary(&base_home);
    let cli_version = cli_bin
        .as_deref()
        .and_then(|p| run_version_probe(p, "--version"));
    let min_cli = parse_semver_triple(MIN_ANTSEED_CLI_VERSION).unwrap_or((0, 1, 278));
    let cli_meets_minimum = cli_version
        .as_deref()
        .and_then(parse_semver_triple)
        .is_some_and(|v| v >= min_cli);

    let install_hint = if !node_meets_minimum {
        format!(
            "Install Node.js {MIN_ANTSEED_NODE_MAJOR}+ (https://nodejs.org), then run `npm install -g @antseed/cli`."
        )
    } else if cli_bin.is_none() {
        "Install `@antseed/cli` with `npm install -g @antseed/cli` (needed for P2P Buyer/Seller; built-in Colony needs no CLI).".into()
    } else if !cli_meets_minimum {
        format!(
            "Update `@antseed/cli` to {MIN_ANTSEED_CLI_VERSION}+ with `npm install -g @antseed/cli@latest`."
        )
    } else {
        "Antseed CLI and Node.js 20+ are ready.".into()
    };

    AntseedCliDetection {
        cli_path: cli_bin.as_ref().map(|p| p.display().to_string()),
        cli_version,
        cli_installed: cli_bin.is_some(),
        cli_meets_minimum,
        node_path: node_bin.as_ref().map(|p| p.display().to_string()),
        node_version,
        node_major,
        node_meets_minimum,
        install_hint,
    }
}

/// Atomically persists `<data_dir>/antseed/runtime-health.json` (`0600`, symlink-checked).
pub fn write_antseed_runtime_health(
    data_dir: &Path,
    health: &AntseedOperationalHealthSnapshot,
) -> Result<(), String> {
    let dir = data_dir.join("antseed");
    let path = dir.join("runtime-health.json");
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink antseed dir: {e}"))?;
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink runtime-health.json: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare antseed dir: {e}"))?;
    let bytes = serde_json::to_vec_pretty(health)
        .map_err(|e| format!("Could not serialize Antseed runtime health: {e}"))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not write Antseed runtime health: {e}"))
}

/// Updates the status of a staged proposal in `<data_dir>/antseed/journal.json` (file-locked).
pub fn mark_antseed_proposal_status(
    data_dir: &Path,
    proposal_id: &str,
    new_status: &str,
) -> Result<bool, String> {
    let journal_path = data_dir.join("antseed").join("journal.json");
    if std::fs::symlink_metadata(&journal_path).is_err() {
        return Ok(false);
    }
    let journal = OwnerOnlyJournal::<AntseedAgentJournal>::new(journal_path);
    let mut updated = false;
    journal
        .mutate(|j| {
            for prop in &mut j.proposals {
                if prop.id == proposal_id {
                    prop.status = new_status.to_owned();
                    updated = true;
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    Ok(updated)
}

fn verifier_repair_cmd(pinned: &str) -> String {
    format!("npm install --ignore-scripts {ANTSEED_VERIFIER_PACKAGE}@{pinned}")
}

/// Purely read-only inspection of `@antseed/antseed-verifier` pin alignment between the installed
/// `@antseed/cli` registry and `<home_dir>/.antseed/plugins`. Never mutates disk.
pub fn inspect_antseed_verifier_drift(
    cli_binary: Option<&Path>,
    home_dir: &Path,
) -> AntseedVerifierStatus {
    let base_home = std::fs::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());
    let plugins_dir = base_home.join(".antseed").join("plugins");
    let plugins_dir_str = plugins_dir.display().to_string();

    let resolved_bin = cli_binary
        .map(Path::to_path_buf)
        .or_else(|| resolve_default_antseed_binary(&base_home));
    let cli_root = resolved_bin.as_deref().and_then(find_cli_package_root);
    let host_peer_version = cli_root.as_deref().and_then(read_cli_host_peer_version);
    let pinned_version = cli_root.as_deref().and_then(|root| {
        let reg = root.join("dist").join("plugins").join("registry.js");
        let bytes = read_bounded_regular_file_if_present(
            &reg,
            MAX_VERIFIER_MANIFEST_BYTES,
            "antseed registry.js",
        )
        .ok()??;
        let text = String::from_utf8(bytes).ok()?;
        extract_pinned_verifier_from_registry(&text)
    });

    let pkg_dir = plugins_dir
        .join("node_modules")
        .join("@antseed")
        .join("antseed-verifier");
    let pkg_json = pkg_dir.join("package.json");
    let entry_js = pkg_dir.join("dist").join("index.js");

    let make_status = |status: &str,
                       pinned: Option<String>,
                       installed: Option<String>,
                       repair: Option<String>,
                       detail: Option<String>| AntseedVerifierStatus {
        status: status.into(),
        package: ANTSEED_VERIFIER_PACKAGE.into(),
        pinned_version: pinned,
        installed_version: installed,
        host_peer_version: host_peer_version.clone(),
        plugins_dir: plugins_dir_str.clone(),
        repair_command: repair,
        detail,
    };

    if reject_symlink_path(&plugins_dir).is_err()
        || reject_symlink_path(&pkg_json).is_err()
        || reject_symlink_path(&entry_js).is_err()
    {
        return make_status(
            "unsafe_path",
            pinned_version,
            None,
            None,
            Some("Refused symlink inside ~/.antseed/plugins. Remove symlinks before repairing.".into()),
        );
    }

    let installed_version = read_bounded_regular_file_if_present(
        &pkg_json,
        MAX_VERIFIER_MANIFEST_BYTES,
        "verifier package.json",
    )
    .ok()
    .flatten()
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .and_then(|val| val.get("version").and_then(Value::as_str).map(str::to_string))
    .filter(|v| is_valid_strict_semver(v));
    let entry_ok = std::fs::symlink_metadata(&entry_js)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false);

    let Some(pin) = pinned_version else {
        return make_status("unknown", None, installed_version, None, None);
    };
    if installed_version.as_deref() == Some(pin.as_str()) && entry_ok {
        return make_status("aligned", Some(pin), installed_version, None, None);
    }

    let repair_command = Some(verifier_repair_cmd(&pin));
    if let Some(inst) = installed_version.as_ref() {
        let detail = if inst == &pin {
            format!("Plugin {ANTSEED_VERIFIER_PACKAGE}@{pin} is incomplete (missing dist/index.js).")
        } else {
            format!("Plugin {ANTSEED_VERIFIER_PACKAGE} is version-locked to {pin}, but {inst} is installed.")
        };
        make_status("drifted", Some(pin), installed_version, repair_command, Some(detail))
    } else {
        let detail = format!("Plugin {ANTSEED_VERIFIER_PACKAGE}@{pin} is not installed yet.");
        make_status("missing", Some(pin), None, repair_command, Some(detail))
    }
}

fn resolve_npm_invocation(
    cli_binary: Option<&Path>,
    home_dir: &Path,
) -> Result<(PathBuf, Vec<String>), String> {
    let mut dirs = Vec::new();
    if let Some(parent) = cli_binary.and_then(Path::parent) {
        dirs.push(parent.to_path_buf());
    }
    dirs.extend(default_antseed_search_dirs(home_dir));

    #[cfg(windows)]
    {
        let mut node_exe: Option<PathBuf> = None;
        let mut npm_cli: Option<PathBuf> = None;
        for dir in &dirs {
            if node_exe.is_none() {
                let candidate = dir.join("node.exe");
                if candidate.is_file() {
                    node_exe = Some(candidate);
                }
            }
            if npm_cli.is_none() {
                let cli = dir
                    .join("node_modules")
                    .join("npm")
                    .join("bin")
                    .join("npm-cli.js");
                if cli.is_file() {
                    npm_cli = Some(cli);
                }
            }
        }
        let node = node_exe.ok_or_else(|| {
            "Node.js was not found. Install Node.js 20+ (with npm), then retry.".to_string()
        })?;
        let cli = npm_cli.ok_or_else(|| {
            "npm-cli.js was not found beside Node or npm. Install Node.js 20+, then retry."
                .to_string()
        })?;
        return Ok((node, vec![cli.to_string_lossy().into_owned()]));
    }

    #[cfg(not(windows))]
    {
        for dir in dirs {
            let candidate = dir.join("npm");
            if is_executable_file(&candidate) {
                return Ok((candidate, Vec::new()));
            }
        }
        Err("npm was not found on PATH. Install Node.js 20+ (with npm), then retry.".into())
    }
}

fn run_npm_bounded(
    program: &Path,
    leading_args: &[String],
    npm_args: &[String],
    cwd: &Path,
    home_dir: &Path,
    timeout: StdDuration,
) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(leading_args)
        .args(npm_args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("NO_UPDATE_NOTIFIER", "1")
        .env("DO_NOT_TRACK", "1")
        .env("ANTSEED_TELEMETRY", "0")
        .env("HOME", home_dir);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start npm: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let drain = |pipe: Option<std::process::ChildStdout>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = pipe {
                let _ = p.take(MAX_REPAIR_OUTPUT_BYTES as u64).read_to_end(&mut buf);
            }
            buf
        })
    };
    let drain_err = |pipe: Option<std::process::ChildStderr>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = pipe {
                let _ = p.take(MAX_REPAIR_OUTPUT_BYTES as u64).read_to_end(&mut buf);
            }
            buf
        })
    };
    let out_h = drain(stdout);
    let err_h = drain_err(stderr);

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_h.join();
                let _ = err_h.join();
                return Err("npm install timed out while repairing @antseed/antseed-verifier.".into());
            }
            Ok(None) => std::thread::sleep(StdDuration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_h.join();
                let _ = err_h.join();
                return Err(format!("Failed while waiting for npm: {e}"));
            }
        }
    };
    let out_bytes = out_h.join().unwrap_or_default();
    let err_bytes = err_h.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    let msg = String::from_utf8_lossy(&err_bytes)
        .lines()
        .chain(String::from_utf8_lossy(&out_bytes).lines())
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("npm exited with a non-zero status.")
        .chars()
        .take(240)
        .collect::<String>();
    Err(format!("Verifier repair failed: {msg}"))
}

/// Owner-approved pinned reinstall of `@antseed/antseed-verifier@<expected_pin>` inside
/// `<home_dir>/.antseed/plugins` with `--ignore-scripts`, zero shell interpolation, symlink
/// rejection, and post-install version verification.
pub fn repair_antseed_verifier_pinned(
    cli_binary: Option<&Path>,
    home_dir: &Path,
    expected_pin: &str,
    timeout: StdDuration,
) -> Result<AntseedVerifierStatus, String> {
    if !is_valid_strict_semver(expected_pin) {
        return Err("Invalid pinned verifier version string.".into());
    }
    let before = inspect_antseed_verifier_drift(cli_binary, home_dir);
    if before.status == "unsafe_path" {
        return Err(before
            .detail
            .unwrap_or_else(|| "Refused symlink inside ~/.antseed/plugins.".into()));
    }
    if let Some(live_pin) = before.pinned_version.as_deref()
        && live_pin != expected_pin
    {
        return Err(format!(
            "Antseed CLI now locks @antseed/antseed-verifier to {live_pin} (was {expected_pin}). Refresh and confirm again."
        ));
    }
    if before.status == "aligned" && before.installed_version.as_deref() == Some(expected_pin) {
        return Ok(before);
    }

    let base_home = std::fs::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());
    let antseed_dir = base_home.join(".antseed");
    let plugins_dir = antseed_dir.join("plugins");
    reject_symlink_path(&antseed_dir).map_err(|e| format!("Unsafe ~/.antseed path: {e}"))?;
    reject_symlink_path(&plugins_dir).map_err(|e| format!("Unsafe plugins path: {e}"))?;
    make_owner_only_dir(&antseed_dir).map_err(|e| format!("Could not create ~/.antseed: {e}"))?;
    make_owner_only_dir(&plugins_dir)
        .map_err(|e| format!("Could not create ~/.antseed/plugins: {e}"))?;

    let plugins_pkg = plugins_dir.join("package.json");
    reject_symlink_path(&plugins_pkg).map_err(|e| format!("Unsafe package.json path: {e}"))?;
    if !plugins_pkg.exists() {
        let initial = br#"{"name":"antseed-plugins","version":"1.0.0","private":true,"dependencies":{}}"#;
        write_owner_only_atomically(&plugins_pkg, initial)
            .map_err(|e| format!("Could not initialize plugins package.json: {e}"))?;
    }

    let (program, leading) = resolve_npm_invocation(cli_binary, &base_home)?;
    let verifier_spec = format!("{ANTSEED_VERIFIER_PACKAGE}@{expected_pin}");
    let mut args_with_host = vec![
        "install".to_string(),
        "--ignore-scripts".to_string(),
        verifier_spec.clone(),
    ];
    if let Some(host) = before.host_peer_version.as_deref()
        && is_valid_strict_semver(host)
    {
        args_with_host.push(format!("{ANTSEED_HOST_PEER_PACKAGE}@{host}"));
    }

    let first = run_npm_bounded(
        &program,
        &leading,
        &args_with_host,
        &plugins_dir,
        &base_home,
        timeout,
    );
    if first.is_err() && args_with_host.len() > 3 {
        let fallback_args = vec![
            "install".to_string(),
            "--ignore-scripts".to_string(),
            verifier_spec,
        ];
        run_npm_bounded(
            &program,
            &leading,
            &fallback_args,
            &plugins_dir,
            &base_home,
            timeout,
        )?;
    } else {
        first?;
    }

    let after = inspect_antseed_verifier_drift(cli_binary, home_dir);
    if after.installed_version.as_deref() != Some(expected_pin) {
        return Err(format!(
            "npm finished, but {ANTSEED_VERIFIER_PACKAGE} is {} instead of {expected_pin}.",
            after.installed_version.as_deref().unwrap_or("missing")
        ));
    }
    if after.status == "unsafe_path" {
        return Err("Refused symlink created inside ~/.antseed/plugins.".into());
    }
    Ok(after)
}

const FORBIDDEN_POSTURE_TOKENS: &[&str] = &[
    "posture",
    "security_profile",
    "securityprofile",
    "toggle_offline",
    "offline_session",
    "toggle_tor",
    "disable_tor",
    "spend_policy",
    "spend_guard",
    "privacy_shield",
    "modify_security",
];

const MAX_STORED_PROPOSALS: usize = 64;
const PROPOSAL_TTL_MINUTES: i64 = 30;

/// Plane A — Operational health only (zero wallet addresses, balances, deposits, stakes, or earnings).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedOperationalHealthSnapshot {
    #[serde(default)]
    pub tool_installed: bool,
    #[serde(default)]
    pub tool_version: Option<String>,
    #[serde(default)]
    pub native_colony_ready: bool,
    #[serde(default = "default_off_state")]
    pub buyer_state: String,
    #[serde(default = "default_off_state")]
    pub seller_state: String,
    #[serde(default = "default_idle_phase")]
    pub colony_phase: String,
    #[serde(default)]
    pub peer_count: Option<u32>,
    #[serde(default)]
    pub available_model_ids: Vec<String>,
    #[serde(default)]
    pub local_model_count: u32,
    #[serde(default)]
    pub downloaded_cloak_model_count: u32,
    #[serde(default)]
    pub colony_memory_lease_bytes: Option<u64>,
    #[serde(default)]
    pub host_on_battery: bool,
    #[serde(default)]
    pub host_high_thermal: bool,
    #[serde(default)]
    pub colony_plan_ready: bool,
    #[serde(default)]
    pub external_colony_running: bool,
    #[serde(default)]
    pub colony_free_limit_needed: bool,
    #[serde(default = "default_yield_state")]
    pub serving_yield_state: String,
    #[serde(default)]
    pub active_device_reservation: bool,
    #[serde(default)]
    pub last_observed_at: Option<String>,
}

fn default_off_state() -> String {
    "off".into()
}
fn default_idle_phase() -> String {
    "idle".into()
}
fn default_yield_state() -> String {
    "inactive".into()
}

/// Plane B — Caller-scoped task allowance summary (invariant to owner wallet balances/gas).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedJobAllowanceRecord {
    pub grant_id: String,
    pub job_id: String,
    pub authorized_allowance_micro_usd: u64,
    #[serde(default)]
    pub reserved_micro_usd: u64,
    #[serde(default)]
    pub observed_spent_micro_usd: u64,
    #[serde(default)]
    pub ambiguous_held_micro_usd: u64,
    #[serde(default)]
    pub items_completed: u32,
    #[serde(default)]
    pub items_remaining: u32,
    #[serde(default = "default_job_status")]
    pub status: String,
    #[serde(default)]
    pub updated_at: String,
}

fn default_job_status() -> String {
    "active".into()
}

impl AntseedJobAllowanceRecord {
    pub fn remaining_allowance_micro_usd(&self) -> u64 {
        let held = self
            .observed_spent_micro_usd
            .saturating_add(self.reserved_micro_usd)
            .saturating_add(self.ambiguous_held_micro_usd);
        self.authorized_allowance_micro_usd.saturating_sub(held)
    }
}

/// Staged Antseed proposal carrying an authoritative `ApprovalBindingV3` exact-effect contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedAgentProposal {
    pub id: String,
    pub action: String,
    pub title: String,
    pub exact_effect: String,
    pub destination: String,
    pub args_sha256: String,
    pub proposed_by: String,
    pub status: String,
    pub created_at: String,
    pub expires_at: String,
    pub policy_epoch: u64,
    pub posture_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usd: Option<u64>,
    pub approval_binding_v3: ApprovalBindingV3,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedAgentJournal {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub health: AntseedOperationalHealthSnapshot,
    #[serde(default)]
    pub jobs: Vec<AntseedJobAllowanceRecord>,
    #[serde(default)]
    pub proposals: Vec<AntseedAgentProposal>,
}

pub fn antseed_mcp_tool_definitions() -> Vec<Value> {
    vec![
        mcp_tool_def(
            "cloak_antseed_health",
            concat!(
                "Read-only Plane A operational health for Antseed buyer, seller, and native Colony worker ",
                "(never exposes owner wallet addresses, balances, stakes, or earnings; cannot alter Security Profile)."
            ),
            json!({}),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_antseed_market_search",
            concat!(
                "Search cached Antseed market offers with explicit plaintext-peer disclosure ",
                "and live Security Profile / Tor posture checks (read-only)."
            ),
            json!({
                "query": {
                    "type": "string",
                    "description": "Optional case-insensitive filter across service name, model ID, or provider label."
                },
                "freeOnly": { "type": "boolean", "description": "Filter to $0 free offers only." },
                "spareCapacityOnly": { "type": "boolean", "description": "Filter to peers reporting spare concurrency." },
                "sortBy": {
                    "type": "string",
                    "enum": ["cost", "reputation", "recent"],
                    "description": "Sort offers by estimated job cost, on-chain reputation, or most recently seen."
                },
                "maxResults": { "type": "integer", "minimum": 1, "maximum": 50 }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_antseed_job_status",
            concat!(
                "Read-only Plane B status of caller-scoped Antseed task allowances and pending ",
                "human-approval proposals (never exposes owner wallet balances or ETH gas)."
            ),
            json!({
                "jobId": { "type": "string", "description": "Optional job identifier filter." },
                "grantId": { "type": "string", "description": "Optional grant identifier filter." }
            }),
            &[],
            true,
        ),
        mcp_tool_def(
            "cloak_antseed_propose_action",
            concat!(
                "Stage a human-reviewable Antseed or Colony action proposal bound to an exact ",
                "ApprovalBindingV3 digest. Never executes funds, signing, or serving changes ",
                "and cannot alter Security Profile, Offline Session, or Tor settings."
            ),
            json!({
                "action": {
                    "type": "string",
                    "description": concat!(
                        "Allowed Antseed action (e.g. authorize_self, buyer_withdraw, seller_register, ",
                        "stake, claim_rewards, withdraw, colony_link_payout, colony_start_paid, ",
                        "colony_pause, colony_resume, buyer_start, seller_start)."
                    )
                },
                "destination": {
                    "type": "string",
                    "description": "Exact target pool URL, service ID, contract, or local buyer/seller endpoint."
                },
                "summary": {
                    "type": "string",
                    "description": "Plain-English summary of why the action is proposed."
                },
                "maxCostMicroUsd": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Maximum micro-USD ceiling for this proposal (0 for non-spend lifecycle proposals)."
                },
                "arguments": {
                    "type": "object",
                    "description": "Exact structured parameters hashed into the ApprovalBindingV3 digest."
                }
            }),
            &["action", "destination", "summary"],
            true,
        ),
    ]
}

fn contains_sensitive_antseed_secret(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("sslip.io/")
        || lower.contains("mal1-")
        || lower.contains("antseed-link:")
        || lower.contains("-----begin")
        || has_64_hex_private_key(&lower)
}

fn has_64_hex_private_key(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 66 <= bytes.len() {
        if bytes[i] == b'0' && bytes[i + 1] == b'x' {
            let mut hex_len = 0;
            while i + 2 + hex_len < bytes.len() && bytes[i + 2 + hex_len].is_ascii_hexdigit() {
                hex_len += 1;
            }
            if hex_len == 64 {
                return true;
            }
            i += 2 + hex_len;
        } else {
            i += 1;
        }
    }
    false
}

fn is_forbidden_posture_action(action: &str) -> bool {
    let lower = action.trim().to_ascii_lowercase().replace('-', "_");
    FORBIDDEN_POSTURE_TOKENS
        .iter()
        .any(|tok| lower.contains(tok))
}

fn approval_stage_for_antseed_action(action: &str) -> ApprovalStage {
    match action {
        "authorize_self" | "buyer_withdraw" | "stake" | "extend" | "max_lock" | "claim_rewards"
        | "withdraw" | "colony_link_payout" | "colony_start_paid" | "private_funds_reconcile" => {
            ApprovalStage::ClaimOrFund
        }
        "seller_register" => ApprovalStage::FinalPublish,
        _ => ApprovalStage::Execute,
    }
}

fn current_epoch_and_hash(
    data_dir: &Path,
    profile: SecurityProfile,
    offline: bool,
    now: DateTime<Utc>,
) -> (u64, String) {
    if let Ok(Some(snap)) = PolicyEpochStore::open(data_dir).current(now) {
        return (snap.policy_epoch, snap.posture_hash);
    }
    (1, compute_posture_hash(profile, offline, 1))
}

fn load_effective_health(
    data_dir: &Path,
    journal: &AntseedAgentJournal,
) -> AntseedOperationalHealthSnapshot {
    let runtime_path = data_dir.join("antseed").join("runtime-health.json");
    if let Ok(Some(live)) = read_bounded_json::<AntseedOperationalHealthSnapshot>(
        &runtime_path,
        DEFAULT_JOURNAL_MAX_BYTES,
    ) {
        return live;
    }
    journal.health.clone()
}

fn action_node(
    status: &str,
    blocked_by: &[&str],
    owner_step: Option<&str>,
    agent_next_action: Option<&str>,
) -> Value {
    json!({
        "status": status,
        "blockedBy": blocked_by,
        "ownerStep": owner_step,
        "agentNextAction": agent_next_action,
    })
}

fn os_capability(native_colony: bool) -> Value {
    if native_colony {
        json!({
            "buyerLoopback": true, "antscanExplorer": true, "nativeColony": true,
            "verifiedLocalWeightReuse": true, "memoryGovernorPreemption": true,
            "privateFundsReconciliation": true
        })
    } else {
        json!({
            "buyerLoopback": true, "antscanExplorer": true, "nativeColony": false,
            "verifiedLocalWeightReuse": false, "memoryGovernorPreemption": false,
            "servingStatus": "gated_pending_sandbox_confinement_and_drain_stop"
        })
    }
}

fn blocked_node(code: &str, owner_step: &str) -> Value {
    action_node("blocked", &[code], Some(owner_step), None)
}

fn guard_antseed_input(
    text: &str,
    ctx: &DomainMcpCallContext,
    secret_msg: &str,
    fallback_msg: &str,
) -> Result<(), (u16, &'static str, String)> {
    if contains_sensitive_antseed_secret(text) {
        return Err((400, "disclosure_guard_blocked", secret_msg.into()));
    }
    let verdict = guard_untrusted_text(
        text, DEFAULT_GUARD_MAX_BYTES, &ctx.private_terms, &ctx.private_corpus,
    );
    if !verdict.allowed {
        let msg = verdict.findings.first().cloned().unwrap_or_else(|| fallback_msg.into());
        return Err((400, "disclosure_guard_blocked", msg));
    }
    Ok(())
}

fn build_antseed_action_graph(
    profile: SecurityProfile,
    offline: bool,
    tor_running: bool,
    health: &AntseedOperationalHealthSnapshot,
    verifier: &AntseedVerifierStatus,
    has_market_cache: bool,
    pending_proposals: usize,
) -> Value {
    let posture_block: Option<&'static str> = if offline {
        Some("offline_session_enforced")
    } else if profile == SecurityProfile::LocalOnly {
        Some("local_only_profile")
    } else if profile == SecurityProfile::AnonCloud {
        Some("anon_only_profile")
    } else {
        None
    };

    let all_modes_step = "Choose All modes with Offline Session off in Cloak Settings.";

    let market_node = if offline {
        blocked_node("offline_session_enforced", "Turn off Offline Session in Cloak Settings to browse Antscan offers.")
    } else if profile == SecurityProfile::LocalOnly {
        blocked_node("local_only_profile", "Choose Anon only (with Tor) or All modes in Cloak Settings.")
    } else if profile == SecurityProfile::AnonCloud && !tor_running {
        blocked_node("tor_required_not_running", "Start Tor in Cloak to browse Antscan offers under Anon only.")
    } else if !has_market_cache {
        action_node(
            "needs_refresh",
            &["market_cache_empty"],
            Some("Open Work → Antseed → Network in Cloak to refresh the Antscan offer snapshot."),
            Some("cloak_antseed_market_search"),
        )
    } else {
        action_node("ready", &[], None, Some("cloak_antseed_market_search"))
    };

    let buy_node = if let Some(pb) = posture_block {
        blocked_node(pb, all_modes_step)
    } else if !health.tool_installed {
        blocked_node(
            "antseed_cli_missing",
            concat!(
                "Install @antseed/cli (Node.js 20+) from Work → Antseed → Use, ",
                "or use built-in Colony without installing Node.js."
            ),
        )
    } else if !matches!(health.buyer_state.as_str(), "on" | "outside") {
        action_node(
            "blocked",
            &["buyer_not_running"],
            Some("Start the Antseed buyer in Work → Antseed → Use (creates the local wallet on first start)."),
            Some("cloak_antseed_propose_action(action=buyer_start)"),
        )
    } else if health.available_model_ids.is_empty() {
        action_node(
            "waiting",
            &["no_buyer_models_discovered"],
            Some("Wait for Antseed buyer peer discovery or refresh models in Work → Antseed → Use."),
            Some("cloak_antseed_health"),
        )
    } else {
        action_node("ready", &[], None, Some("route_via_door_antseed"))
    };

    let colony_node = if let Some(pb) = posture_block {
        blocked_node(pb, all_modes_step)
    } else if !health.native_colony_ready {
        blocked_node(
            "colony_keychain_unavailable",
            "Unlock macOS Keychain and retry built-in Colony identity in Work → Antseed → Colony.",
        )
    } else if health.external_colony_running {
        blocked_node(
            "external_colony_app_collision",
            "Quit the standalone Antseed Colony app from the menu bar before starting Cloak's built-in worker.",
        )
    } else if matches!(health.colony_phase.as_str(), "sharing") {
        action_node("active", &[], None, Some("cloak_antseed_propose_action(action=colony_pause)"))
    } else if matches!(health.colony_phase.as_str(), "paused") {
        action_node("paused", &[], None, Some("cloak_antseed_propose_action(action=colony_resume)"))
    } else if health.local_model_count == 0 && health.downloaded_cloak_model_count > 0 {
        action_node(
            "action_needed",
            &["downloaded_model_not_started"],
            Some(
                "Start one of your already-downloaded Cloak local models (0 extra download) in Work → Antseed → Colony.",
            ),
            Some("cloak_antseed_propose_action(action=start_downloaded_model)"),
        )
    } else if health.local_model_count == 0 {
        blocked_node(
            "local_model_missing",
            concat!(
                "Download or start a local chat model (mlx-serve, llama-server, or Ollama) ",
                "in Cloak Local → Models."
            ),
        )
    } else if health.host_high_thermal {
        blocked_node(
            "host_high_thermal",
            "Device thermal pressure is high; wait for cooling before starting Colony compute.",
        )
    } else if !health.colony_plan_ready {
        blocked_node(
            "colony_plan_incomplete",
            concat!(
                "Import a Colony Join (.command) file or enter pool wss:// address ",
                "and service in Work → Antseed → Colony."
            ),
        )
    } else if health.colony_free_limit_needed {
        blocked_node(
            "colony_free_limit_zero",
            "Raise Free requests/hr above 0 in Work → Antseed → Colony for this Free pool.",
        )
    } else {
        action_node("ready", &[], None, Some("cloak_antseed_propose_action(action=colony_start_paid)"))
    };

    let seller_node = if let Some(pb) = posture_block {
        blocked_node(pb, all_modes_step)
    } else if !health.tool_installed {
        blocked_node(
            "antseed_cli_missing",
            "Install @antseed/cli for direct P2P Serve, or use built-in Colony with zero CLI install.",
        )
    } else if matches!(health.seller_state.as_str(), "on" | "outside") {
        action_node("active", &[], None, None)
    } else if health.local_model_count == 0 {
        blocked_node(
            "local_model_missing",
            "Start a local model server, save a service in Work → Antseed → Serve, then start Seller.",
        )
    } else {
        action_node("ready", &[], None, Some("cloak_antseed_propose_action(action=seller_start)"))
    };

    let propose_node = if let Some(pb) = posture_block {
        blocked_node(
            pb,
            concat!(
                "Agents cannot change Cloak Security Profile or Offline Session; ",
                "ask the owner to adjust Settings."
            ),
        )
    } else {
        json!({
            "status": "ready", "blockedBy": [], "pendingProposalCount": pending_proposals,
            "ownerStep": Value::Null, "agentNextAction": "cloak_antseed_propose_action",
        })
    };

    let verifier_node = match verifier.status.as_str() {
        "aligned" => action_node("ready", &[], None, None),
        "drifted" | "missing" => {
            if let Some(pb) = posture_block {
                blocked_node(pb, all_modes_step)
            } else {
                action_node(
                    "action_needed",
                    &[if verifier.status == "drifted" {
                        "verifier_version_drifted"
                    } else {
                        "verifier_not_installed"
                    }],
                    verifier.detail.as_deref(),
                    Some("cloak_antseed_propose_action(action=verifier_repair)"),
                )
            }
        }
        "unsafe_path" => blocked_node(
            "verifier_unsafe_path",
            verifier
                .detail
                .as_deref()
                .unwrap_or("Remove symlinks inside ~/.antseed/plugins before repairing."),
        ),
        _ => action_node("unknown", &[], None, None),
    };

    json!({
        "browseMarket": market_node,
        "buyInference": buy_node,
        "peerVerifier": verifier_node,
        "serveColony": colony_node,
        "serveP2pSeller": seller_node,
        "proposeOwnerAction": propose_node,
    })
}

pub fn dispatch_antseed_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, (u16, &'static str, String)> {
    let eff_profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let tor_running = ctx.tor_socks_port.is_some()
        || ctx.tor_socks_unix_path.as_deref().is_some_and(|s| !s.trim().is_empty());
    let egress = evaluate_egress_policy(
        eff_profile, ctx.offline_session_enforced, false, tor_running, EgressTransport::DirectPrivateCloudOnly,
    );
    let journal_path = data_dir.join("antseed").join("journal.json");
    let load_journal = || {
        OwnerOnlyJournal::<AntseedAgentJournal>::new(journal_path.clone())
            .load_read_only()
            .map_err(|e| (500u16, "antseed_journal_error", e.to_string()))
    };
    let opt_trimmed = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());

    match name {
        "cloak_antseed_health" => {
            let journal = load_journal()?;
            let health = load_effective_health(data_dir, &journal);
            let pending_proposals = journal.proposals.iter().filter(|p| p.status == "pending").count();
            let has_market_cache = data_dir.join("antseed").join("market-cache.json").is_file();
            let home_dir = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.to_path_buf());
            let verifier = inspect_antseed_verifier_drift(None, &home_dir);
            let action_graph = build_antseed_action_graph(
                eff_profile, ctx.offline_session_enforced, tor_running,
                &health, &verifier, has_market_cache, pending_proposals,
            );
            Ok(json!({
                "domain": "antseed", "plane": "planeA_operational_health",
                "postureSupport": "privateCloudOnly", "securityProfile": eff_profile.as_str(),
                "offlineSessionEnforced": ctx.offline_session_enforced, "egress": egress,
                "buyerLoopbackUrl": "http://127.0.0.1:8377/v1", "health": health,
                "verifier": verifier,
                "pendingProposalCount": pending_proposals, "actionGraph": action_graph,
                "osCapabilities": {
                    "macos": os_capability(true),
                    "windows": os_capability(false),
                    "linux": os_capability(false),
                },
                "disclosures": {
                    "plaintextBoundary": concat!(
                        "Antseed P2P buyer requests are decrypted and read by the serving peer; ",
                        "Cloak Privacy Shield scrubs secrets and PII before prompts leave your device."
                    ),
                    "colonyAttestation": concat!(
                        "Native Colony workers use P-256 E2EE between buyer and worker so the pool ",
                        "routes ciphertext, while engineConfidential remains false (no GPU TEE attestation)."
                    ),
                    "financialIsolation": concat!(
                        "Owner wallet addresses, Base USDC balances, ETH gas, stakes, ",
                        "and earnings are excluded from agent health reads."
                    )
                }
            }))
        }
        "cloak_antseed_market_search" => {
            if ctx.offline_session_enforced || eff_profile == SecurityProfile::LocalOnly {
                return Err((
                    403, "network_gate_blocked",
                    concat!(
                        "Antseed market search is blocked while Local only or Offline Session is active. ",
                        "Ask the owner to change Security Profile in Cloak Settings."
                    ).into(),
                ));
            }
            if eff_profile == SecurityProfile::AnonCloud && !tor_running {
                return Err((
                    503, "tor_required",
                    "Antseed market search under Anon Cloud requires Tor to be running.".into(),
                ));
            }
            let query = opt_trimmed("query").unwrap_or("");
            if !query.is_empty() {
                guard_antseed_input(
                    query, ctx,
                    "Sensitive Antseed tokens or private keys are blocked from MCP search queries.",
                    "Query blocked by Cloak disclosure guard.",
                )?;
            }
            let max_results = args.get("maxResults").and_then(Value::as_u64).unwrap_or(20).clamp(1, 50) as usize;
            let free_only = args.get("freeOnly").and_then(Value::as_bool).unwrap_or(false);
            let spare_only = args.get("spareCapacityOnly").and_then(Value::as_bool).unwrap_or(false);
            let sort_by = opt_trimmed("sortBy").unwrap_or("cost");
            let cache_path = data_dir.join("antseed").join("market-cache.json");
            let cached = read_bounded_json::<Value>(&cache_path, DEFAULT_JOURNAL_MAX_BYTES)
                .map_err(|e| (500, "antseed_market_cache_error", e.to_string()))?;
            let q_lower = query.to_ascii_lowercase();
            let offer_job_cost = |item: &Value| -> f64 {
                let inp = item.get("inputUsdPerMillion").and_then(Value::as_f64);
                let out = item.get("outputUsdPerMillion").and_then(Value::as_f64);
                match (inp, out) {
                    (Some(i), Some(o)) if i.is_finite() && o.is_finite() && i >= 0.0 && o >= 0.0 => {
                        (100_000.0 * i + 10_000.0 * o) / 1_000_000.0
                    }
                    _ => f64::INFINITY,
                }
            };
            let (offers, updated_at, has_cache) = if let Some(val) = cached {
                let raw_offers = val.get("offers").or_else(|| val.get("services"))
                    .and_then(Value::as_array).cloned().unwrap_or_default();
                let mut filtered: Vec<Value> = raw_offers
                    .into_iter()
                    .filter(|item| !free_only || item.get("isFree").and_then(Value::as_bool) == Some(true))
                    .filter(|item| !spare_only || item.get("spareCapacity").and_then(Value::as_bool) == Some(true))
                    .filter(|item| q_lower.is_empty() || item.to_string().to_ascii_lowercase().contains(&q_lower))
                    .collect();
                filtered.sort_by(|a, b| match sort_by {
                    "reputation" => {
                        let ra = a.get("reputationScore").and_then(Value::as_f64).unwrap_or(-1.0);
                        let rb = b.get("reputationScore").and_then(Value::as_f64).unwrap_or(-1.0);
                        rb.total_cmp(&ra)
                    }
                    "recent" => {
                        let ta = a.get("lastSeenAtMs").and_then(Value::as_i64).unwrap_or(0);
                        let tb = b.get("lastSeenAtMs").and_then(Value::as_i64).unwrap_or(0);
                        tb.cmp(&ta)
                    }
                    _ => offer_job_cost(a).total_cmp(&offer_job_cost(b)),
                });
                filtered.truncate(max_results);
                for item in &mut filtered {
                    let est = offer_job_cost(item);
                    if est.is_finite() && let Some(obj) = item.as_object_mut() {
                        obj.insert("estimatedCodingJobUsd".into(), json!((est * 1_000_000.0).round() / 1_000_000.0));
                    }
                }
                let ts = val.get("updatedAt")
                    .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())));
                (filtered, ts, true)
            } else {
                (Vec::new(), None, false)
            };
            let transport = if eff_profile == SecurityProfile::AnonCloud || tor_running {
                "tor_socks5"
            } else {
                "direct_pooled_https"
            };
            Ok(json!({
                "domain": "antseed", "transport": transport, "cached": has_cache, "updatedAt": updated_at,
                "query": query, "offerCount": offers.len(), "offers": offers,
                "plaintextDisclosure": concat!(
                    "Serving peers on Antseed read prompt plaintext. ",
                    "Confirm permitted recipients before routing sensitive prompts."
                )
            }))
        }
        "cloak_antseed_job_status" => {
            let journal = load_journal()?;
            let (job_filter, grant_filter) = (opt_trimmed("jobId"), opt_trimmed("grantId"));
            let jobs: Vec<Value> = journal
                .jobs
                .iter()
                .filter(|j| job_filter.is_none_or(|id| j.job_id == id))
                .filter(|j| grant_filter.is_none_or(|id| j.grant_id == id))
                .map(|j| json!({
                    "grantId": j.grant_id, "jobId": j.job_id,
                    "authorizedAllowanceMicroUsd": j.authorized_allowance_micro_usd,
                    "reservedMicroUsd": j.reserved_micro_usd,
                    "observedSpentMicroUsd": j.observed_spent_micro_usd,
                    "ambiguousHeldMicroUsd": j.ambiguous_held_micro_usd,
                    "remainingAllowanceMicroUsd": j.remaining_allowance_micro_usd(),
                    "itemsCompleted": j.items_completed, "itemsRemaining": j.items_remaining,
                    "status": j.status, "updatedAt": j.updated_at,
                }))
                .collect();
            let pending_proposals: Vec<Value> = journal
                .proposals
                .iter()
                .filter(|p| matches!(p.status.as_str(), "pending" | "stale"))
                .map(|p| json!({
                    "id": p.id, "action": p.action, "title": p.title, "destination": p.destination,
                    "status": p.status, "policyEpoch": p.policy_epoch,
                    "expiresAt": p.expires_at, "stage": p.approval_binding_v3.stage,
                }))
                .collect();
            Ok(json!({
                "domain": "antseed", "plane": "planeB_delegated_task_allowances",
                "jobCount": jobs.len(), "jobs": jobs,
                "pendingProposalCount": pending_proposals.len(), "pendingProposals": pending_proposals,
            }))
        }
        "cloak_antseed_propose_action" => {
            let raw_action = opt_trimmed("action")
                .ok_or_else(|| (400, "invalid_params", "Field 'action' is required.".into()))?;
            if is_forbidden_posture_action(raw_action) {
                return Err((
                    403, "modify_security_posture_forbidden",
                    concat!(
                        "Agents cannot modify Cloak Security Profile, Offline Session, Tor, or Spend Policy. ",
                        "Ask the owner to change posture in Cloak Settings."
                    ).into(),
                ));
            }
            let norm_action = raw_action.to_ascii_lowercase().replace('-', "_");
            if !ALLOWED_PROPOSAL_ACTIONS.contains(&norm_action.as_str()) {
                return Err((
                    400, "unsupported_antseed_action",
                    format!("Unsupported Antseed proposal action '{raw_action}'."),
                ));
            }
            if ctx.offline_session_enforced || eff_profile != SecurityProfile::PrivateCloud {
                return Err((
                    403, "network_gate_blocked",
                    "Antseed proposals require All modes (PrivateCloud) with Offline Session off.".into(),
                ));
            }
            let (Some(destination), Some(summary)) = (opt_trimmed("destination"), opt_trimmed("summary")) else {
                return Err((400, "invalid_params", "Fields 'destination' and 'summary' must be non-empty.".into()));
            };
            let raw_args = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !raw_args.is_object() {
                return Err((400, "invalid_params", "Field 'arguments' must be a JSON object.".into()));
            }
            let serialized_check = format!("{destination}\n{summary}\n{raw_args}");
            guard_antseed_input(
                &serialized_check, ctx,
                "Sensitive Antseed secrets, private pool URLs, or private keys are blocked from proposals.",
                "Proposal blocked by Cloak disclosure guard.",
            )?;

            let max_cost_micro_usd = args.get("maxCostMicroUsd").and_then(Value::as_u64).unwrap_or(0);
            let now = Utc::now();
            let expires_at = now + Duration::minutes(PROPOSAL_TTL_MINUTES);
            let (policy_epoch, posture_hash) =
                current_epoch_and_hash(data_dir, eff_profile, ctx.offline_session_enforced, now);
            let canonical_payload = json!({
                "action": norm_action, "destination": destination,
                "arguments": raw_args, "maxCostMicroUsd": max_cost_micro_usd,
            });
            let args_sha256 = sha256_prefixed_jcs(&canonical_payload)
                .map_err(|e| (500, "jcs_error", e.to_string()))?;
            let approval_id = Uuid::new_v4();
            let stage = approval_stage_for_antseed_action(&norm_action);
            let binding = ApprovalBindingV3 {
                schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
                approval_id,
                operation_kind: "cloak_antseed_propose_action".into(),
                stage,
                destination: destination.to_string(),
                artifact_or_args_sha256: args_sha256.clone(),
                max_cost_micro_usd,
                currency: "USDC".into(),
                expires_at_rfc3339: expires_at.to_rfc3339(),
                policy_epoch,
                posture_hash: posture_hash.clone(),
                challenge_nonce: Uuid::new_v4().simple().to_string(),
                approving_principal_id: Uuid::nil(),
                approving_device_id: "pending-owner-approval".into(),
            };

            let proposed_by = ctx.caller_label.as_deref().map(str::trim)
                .filter(|s| !s.is_empty()).unwrap_or("Connected Agent").to_string();
            let proposal = AntseedAgentProposal {
                id: approval_id.to_string(),
                action: norm_action.clone(),
                title: format!("Antseed · {}", norm_action.replace('_', " ")),
                exact_effect: summary.to_string(),
                destination: destination.to_string(),
                args_sha256: args_sha256.clone(),
                proposed_by,
                status: "pending".into(),
                created_at: now.to_rfc3339(),
                expires_at: expires_at.to_rfc3339(),
                policy_epoch,
                posture_hash: posture_hash.clone(),
                cost_micro_usd: (max_cost_micro_usd > 0).then_some(max_cost_micro_usd),
                approval_binding_v3: binding.clone(),
            };

            let prop_to_store = proposal.clone();
            OwnerOnlyJournal::<AntseedAgentJournal>::new(journal_path)
                .read_or_reconcile(|journal| {
                    journal.schema_version = 1;
                    journal.proposals.insert(0, prop_to_store.clone());
                    if journal.proposals.len() > MAX_STORED_PROPOSALS {
                        journal.proposals.truncate(MAX_STORED_PROPOSALS);
                    }
                    true
                })
                .map_err(|e| (500, "antseed_journal_write_error", e.to_string()))?;

            Ok(json!({
                "status": "pendingOwnerApproval", "executed": false,
                "proposalId": proposal.id, "action": proposal.action,
                "destination": proposal.destination, "argsSha256": proposal.args_sha256,
                "policyEpoch": proposal.policy_epoch, "postureHash": proposal.posture_hash,
                "expiresAt": proposal.expires_at, "approvalBindingV3": binding,
                "note": concat!(
                    "Staged in Cloak Proposals Inbox. Requires explicit owner review and ",
                    "Touch ID / OS authorization before execution."
                )
            }))
        }
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Antseed MCP tool '{name}'."),
        )),
    }
}

/// Durable Colony serving session summary stored in `<data_dir>/antseed/colony-ledger.json`.
/// Read strictly for local desktop cockpit display — never emitted in Plane-A MCP reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedColonySessionRecord {
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub pool_label: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub engine: String,
    #[serde(default = "default_idle_phase")]
    pub phase: String,
    #[serde(default)]
    pub e2ee_active: bool,
    #[serde(default)]
    pub metered_requests: u64,
    #[serde(default)]
    pub free_requests: u64,
    #[serde(default)]
    pub health_checks: u64,
    #[serde(default)]
    pub worker_share_bps: Option<u32>,
    #[serde(default)]
    pub memory_lease_bytes: Option<u64>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

fn default_base_chain_id() -> u64 {
    8453
}

/// Durable desktop wallet earnings & settlement state for Antseed Colony, cleanly separated
/// from clearable UI receipts and structurally excluded from Plane-A agent MCP reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedDurableSettlement {
    #[serde(default)]
    pub settled_claimable_micro_usd: u64,
    #[serde(default)]
    pub pending_channel_micro_usd: u64,
    #[serde(default)]
    pub pool_est_today_micro_usd: u64,
    #[serde(default)]
    pub pool_est_7d_micro_usd: u64,
    #[serde(default)]
    pub pool_est_total_micro_usd: u64,
    #[serde(default = "default_base_chain_id")]
    pub chain_id: u64,
    #[serde(default)]
    pub pool_contract_verified: bool,
    #[serde(default)]
    pub linked_payout_wallet: Option<String>,
    #[serde(default)]
    pub worker_address: Option<String>,
    #[serde(default)]
    pub last_report_at: Option<String>,
}

impl Default for AntseedDurableSettlement {
    fn default() -> Self {
        Self {
            settled_claimable_micro_usd: 0,
            pending_channel_micro_usd: 0,
            pool_est_today_micro_usd: 0,
            pool_est_7d_micro_usd: 0,
            pool_est_total_micro_usd: 0,
            chain_id: default_base_chain_id(),
            pool_contract_verified: false,
            linked_payout_wallet: None,
            worker_address: None,
            last_report_at: None,
        }
    }
}

impl AntseedDurableSettlement {
    pub fn short_payout_wallet(&self) -> Option<String> {
        short_hex_addr(self.linked_payout_wallet.as_deref()?)
    }

    pub fn short_worker_address(&self) -> Option<String> {
        short_hex_addr(self.worker_address.as_deref()?)
    }

    pub fn chain_label(&self) -> &'static str {
        match self.chain_id {
            8453 => "Base (8453)",
            84532 => "Base Sepolia (84532)",
            _ => "Base",
        }
    }
}

fn short_hex_addr(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 12 || !trimmed.is_ascii() {
        return None;
    }
    Some(format!(
        "{}…{}",
        &trimmed[..6],
        &trimmed[trimmed.len() - 4..]
    ))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedDailyUtilization {
    pub date_utc: String,
    #[serde(default)]
    pub requests_served: u32,
    #[serde(default)]
    pub serving_minutes: u32,
    #[serde(default)]
    pub settled_micro_usd: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedColonyLedgerFile {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub ledger_present: bool,
    #[serde(default)]
    pub settlement: AntseedDurableSettlement,
    #[serde(default)]
    pub sessions: Vec<AntseedColonySessionRecord>,
    #[serde(default)]
    pub daily: Vec<AntseedDailyUtilization>,
}

/// Strictly side-effect-free read of `<data_dir>/antseed/colony-ledger.json`.
/// Never creates directories, never mutates disk, and rejects symlinks.
pub fn read_antseed_colony_ledger_readonly(
    data_dir: &Path,
) -> Result<AntseedColonyLedgerFile, String> {
    let dir = data_dir.join("antseed");
    let path = dir.join("colony-ledger.json");
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink antseed dir: {e}"))?;
    }
    if std::fs::symlink_metadata(&path).is_err() {
        return Ok(AntseedColonyLedgerFile::default());
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink colony ledger: {e}"))?;
    let Some(mut ledger) =
        read_bounded_json::<AntseedColonyLedgerFile>(&path, DEFAULT_JOURNAL_MAX_BYTES)
            .map_err(|e| format!("Could not read Antseed Colony ledger: {e}"))?
    else {
        return Ok(AntseedColonyLedgerFile::default());
    };
    ledger.ledger_present = true;
    ledger.sessions.truncate(64);
    ledger.daily.truncate(90);
    Ok(ledger)
}

/// Durable daily activity file for Work providers (`darkbloom/activity.json`, `malibu/activity.json`)
/// aggregated into the `Work -> Overview` 28-day heatmap without fabricating counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkProviderDailyActivity {
    pub date_utc: String,
    #[serde(default)]
    pub events: u32,
    #[serde(default)]
    pub serving_minutes: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkProviderActivityFile {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub last_observed_at: Option<String>,
    #[serde(default)]
    pub daily: Vec<WorkProviderDailyActivity>,
}

/// Atomically records real Antseed Colony serving activity and/or durable settlement updates into
/// `<data_dir>/antseed/colony-ledger.json` (`0600`, symlink-checked, file-locked).
pub fn record_antseed_colony_serving_event(
    data_dir: &Path,
    session_update: Option<AntseedColonySessionRecord>,
    requests_delta: u32,
    serving_minutes_delta: u32,
    settlement_update: Option<AntseedDurableSettlement>,
    now: DateTime<Utc>,
) -> Result<AntseedColonyLedgerFile, String> {
    let dir = data_dir.join("antseed");
    let path = dir.join("colony-ledger.json");
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink antseed dir: {e}"))?;
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink colony ledger: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare antseed dir: {e}"))?;

    crate::storage::with_file_lock::<AntseedColonyLedgerFile, std::io::Error>(&path, || {
        let mut ledger = read_antseed_colony_ledger_readonly(data_dir).unwrap_or_default();
        ledger.schema_version = 1;
        ledger.ledger_present = true;

        if let Some(st) = settlement_update {
            ledger.settlement = st;
        }
        if let Some(sess) = session_update {
            if let Some(existing) = ledger
                .sessions
                .iter_mut()
                .find(|s| s.service == sess.service && s.pool_label == sess.pool_label)
            {
                *existing = sess;
            } else {
                ledger.sessions.insert(0, sess);
                ledger.sessions.truncate(64);
            }
        }
        if requests_delta > 0 || serving_minutes_delta > 0 {
            let today = now.format("%Y-%m-%d").to_string();
            if let Some(day) = ledger.daily.iter_mut().find(|d| d.date_utc == today) {
                day.requests_served = day.requests_served.saturating_add(requests_delta);
                day.serving_minutes = day.serving_minutes.saturating_add(serving_minutes_delta);
                day.settled_micro_usd = ledger.settlement.pool_est_today_micro_usd;
            } else {
                ledger.daily.push(AntseedDailyUtilization {
                    date_utc: today,
                    requests_served: requests_delta,
                    serving_minutes: serving_minutes_delta,
                    settled_micro_usd: ledger.settlement.pool_est_today_micro_usd,
                });
                ledger.daily.sort_by(|a, b| a.date_utc.cmp(&b.date_utc));
                if ledger.daily.len() > 90 {
                    let drop_n = ledger.daily.len() - 90;
                    ledger.daily.drain(..drop_n);
                }
            }
        }
        let bytes = serde_json::to_vec_pretty(&ledger)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        write_owner_only_atomically(&path, &bytes)?;
        Ok(ledger)
    })
    .map_err(|e| format!("Could not update Antseed Colony ledger: {e}"))
}

/// Atomically records real observed activity for `"darkbloom"` or `"malibu"` into
/// `<data_dir>/<provider>/activity.json`. Refuses zero-delta writes so idle reads stay side-effect free.
pub fn record_work_provider_activity(
    data_dir: &Path,
    provider: &str,
    events_delta: u32,
    serving_minutes_delta: u32,
    now: DateTime<Utc>,
) -> Result<(), String> {
    if events_delta == 0 && serving_minutes_delta == 0 {
        return Ok(());
    }
    let clean = match provider {
        "darkbloom" => "darkbloom",
        "malibu" => "malibu",
        other => return Err(format!("Unsupported work activity provider: {other}")),
    };
    let dir = data_dir.join(clean);
    let path = dir.join("activity.json");
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink {clean} dir: {e}"))?;
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink {clean} activity file: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare {clean} dir: {e}"))?;

    crate::storage::with_file_lock::<(), std::io::Error>(&path, || {
        let mut file = read_bounded_json::<WorkProviderActivityFile>(&path, DEFAULT_JOURNAL_MAX_BYTES)
            .ok()
            .flatten()
            .unwrap_or_default();
        file.schema_version = 1;
        file.provider = clean.to_owned();
        file.last_observed_at = Some(now.to_rfc3339());
        let today = now.format("%Y-%m-%d").to_string();
        if let Some(row) = file.daily.iter_mut().find(|d| d.date_utc == today) {
            row.events = row.events.saturating_add(events_delta);
            row.serving_minutes = row.serving_minutes.saturating_add(serving_minutes_delta);
        } else {
            file.daily.push(WorkProviderDailyActivity {
                date_utc: today,
                events: events_delta,
                serving_minutes: serving_minutes_delta,
            });
            file.daily.sort_by(|a, b| a.date_utc.cmp(&b.date_utc));
            if file.daily.len() > 90 {
                let drop_n = file.daily.len() - 90;
                file.daily.drain(..drop_n);
            }
        }
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        write_owner_only_atomically(&path, &bytes)?;
        Ok(())
    })
    .map_err(|e| format!("Could not record {clean} activity: {e}"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkHeatmapDay {
    pub date_utc: String,
    pub antseed_colony: u32,
    pub other_work: u32,
    pub total: u32,
    pub level: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkActivityHeatmapSnapshot {
    pub days: Vec<WorkHeatmapDay>,
    pub active_days: usize,
    pub total_events: u32,
    pub antseed_colony_events: u32,
    pub other_work_events: u32,
    pub max_day_events: u32,
}

fn extract_utc_date_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 {
        let prefix = &trimmed[..10];
        let b = prefix.as_bytes();
        if b[4] == b'-'
            && b[7] == b'-'
            && b[..4].iter().all(u8::is_ascii_digit)
            && b[5..7].iter().all(u8::is_ascii_digit)
            && b[8..10].iter().all(u8::is_ascii_digit)
        {
            return Some(prefix.to_owned());
        }
    }
    None
}

fn read_json_value_readonly(path: &Path) -> Option<Value> {
    if std::fs::symlink_metadata(path).is_err() || reject_symlink_path(path).is_err() {
        return None;
    }
    read_bounded_json::<Value>(path, DEFAULT_JOURNAL_MAX_BYTES)
        .ok()
        .flatten()
}

fn tally_timestamp_array(
    items: Option<&Vec<Value>>,
    keys: &[&str],
    buckets: &mut std::collections::BTreeMap<String, (u32, u32)>,
    is_colony: impl Fn(&Value) -> bool,
) {
    let Some(items) = items else {
        return;
    };
    for item in items.iter().take(512) {
        let date = keys
            .iter()
            .find_map(|k| item.get(*k).and_then(Value::as_str))
            .and_then(extract_utc_date_key);
        let Some(day) = date else {
            continue;
        };
        if let Some(entry) = buckets.get_mut(&day) {
            if is_colony(item) {
                entry.0 = entry.0.saturating_add(1);
            } else {
                entry.1 = entry.1.saturating_add(1);
            }
        }
    }
}

/// Strictly side-effect-free aggregation of durable Work & Antseed Colony activity over the last
/// `day_count` UTC days (clamped to `7..=56`). Never writes disk and never fabricates counts.
pub fn read_work_activity_heatmap_readonly(
    data_dir: &Path,
    now: DateTime<Utc>,
    day_count: usize,
) -> WorkActivityHeatmapSnapshot {
    let span = day_count.clamp(7, 56);
    let today = now.date_naive();
    let mut ordered_keys = Vec::with_capacity(span);
    let mut buckets: std::collections::BTreeMap<String, (u32, u32)> =
        std::collections::BTreeMap::new();
    for offset in (0..span).rev() {
        let date = today - Duration::days(offset as i64);
        let key = date.format("%Y-%m-%d").to_string();
        buckets.insert(key.clone(), (0, 0));
        ordered_keys.push(key);
    }

    if let Ok(ledger) = read_antseed_colony_ledger_readonly(data_dir) {
        let mut saw_daily = false;
        for row in &ledger.daily {
            if let Some(day) = extract_utc_date_key(&row.date_utc)
                && let Some(entry) = buckets.get_mut(&day)
            {
                let count = if row.requests_served > 0 {
                    row.requests_served
                } else {
                    u32::from(row.serving_minutes > 0 || row.settled_micro_usd > 0)
                };
                if count > 0 {
                    entry.0 = entry.0.saturating_add(count);
                    saw_daily = true;
                }
            }
        }
        if !saw_daily {
            for sess in &ledger.sessions {
                if let Some(day) = sess.updated_at.as_deref().and_then(extract_utc_date_key)
                    && let Some(entry) = buckets.get_mut(&day)
                {
                    let reqs = sess
                        .metered_requests
                        .saturating_add(sess.free_requests)
                        .min(u32::MAX as u64) as u32;
                    entry.0 = entry.0.saturating_add(reqs.max(1));
                }
            }
        }
    }

    if let Some(ant_journal) = read_json_value_readonly(&data_dir.join("antseed/journal.json")) {
        tally_timestamp_array(
            ant_journal.get("proposals").and_then(Value::as_array),
            &["createdAt", "created_at"],
            &mut buckets,
            |v| {
                v.get("action")
                    .and_then(Value::as_str)
                    .is_some_and(|a| a.starts_with("colony_") || a.starts_with("seller_"))
            },
        );
        tally_timestamp_array(
            ant_journal.get("jobs").and_then(Value::as_array),
            &["updatedAt", "updated_at"],
            &mut buckets,
            |_| false,
        );
    }

    if let Some(pearl) = read_json_value_readonly(&data_dir.join("pearl/state.json")) {
        let receipts = pearl.get("recentReceipts").and_then(Value::as_array);
        let had_receipts = receipts.is_some_and(|r| !r.is_empty());
        tally_timestamp_array(
            receipts,
            &["timestamp", "createdAt"],
            &mut buckets,
            |_| false,
        );
        if !had_receipts
            && let Some(day) = pearl
                .pointer("/dailySpend/utcDay")
                .and_then(Value::as_str)
                .and_then(extract_utc_date_key)
            && pearl
                .pointer("/dailySpend/spentMicroUsd")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                > 0
            && let Some(entry) = buckets.get_mut(&day)
        {
            entry.1 = entry.1.saturating_add(1);
        }
    }

    for provider_rel in ["darkbloom/activity.json", "malibu/activity.json"] {
        let Some(val) = read_json_value_readonly(&data_dir.join(provider_rel)) else {
            continue;
        };
        if let Ok(file) = serde_json::from_value::<WorkProviderActivityFile>(val) {
            for row in &file.daily {
                if let Some(day) = extract_utc_date_key(&row.date_utc)
                    && let Some(entry) = buckets.get_mut(&day)
                {
                    let count = if row.events > 0 {
                        row.events
                    } else {
                        u32::from(row.serving_minutes > 0)
                    };
                    entry.1 = entry.1.saturating_add(count);
                }
            }
        }
    }

    for (rel, field) in [
        ("arkhai/deals.json", Some("deals")),
        ("poidh/ops.json", None),
        ("imd/proposals.json", Some("proposals")),
        ("science/ops.json", None),
        ("malibu/journal.json", Some("proposals")),
    ] {
        let Some(val) = read_json_value_readonly(&data_dir.join(rel)) else {
            continue;
        };
        let arr = match field {
            Some(k) => val.get(k).and_then(Value::as_array),
            None => val.as_array(),
        };
        tally_timestamp_array(
            arr,
            &[
                "updatedAtUtc",
                "createdAtUtc",
                "updatedAt",
                "createdAt",
                "timestamp",
            ],
            &mut buckets,
            |_| false,
        );
    }

    let max_day_events = buckets
        .values()
        .map(|(a, b)| a.saturating_add(*b))
        .max()
        .unwrap_or(0);
    let mut snap = WorkActivityHeatmapSnapshot {
        days: Vec::with_capacity(ordered_keys.len()),
        max_day_events,
        ..Default::default()
    };
    for key in ordered_keys {
        let (colony, other) = buckets.get(&key).copied().unwrap_or((0, 0));
        let total = colony.saturating_add(other);
        let level = if total == 0 {
            0
        } else if max_day_events <= 1 {
            4
        } else {
            let scaled =
                ((u64::from(total - 1) * 3) / u64::from(max_day_events - 1)).min(3) as u8;
            1 + scaled
        };
        if total > 0 {
            snap.active_days += 1;
        }
        snap.total_events = snap.total_events.saturating_add(total);
        snap.antseed_colony_events = snap.antseed_colony_events.saturating_add(colony);
        snap.other_work_events = snap.other_work_events.saturating_add(other);
        snap.days.push(WorkHeatmapDay {
            date_utc: key,
            antseed_colony: colony,
            other_work: other,
            total,
            level,
        });
    }
    snap
}

/// Projects pending Antseed agent proposals into Cloak's Unified Proposals Inbox.
pub fn collect_antseed_pending_proposals(
    data_dir: &Path,
    private_cloud_blocked: bool,
    policy_epoch: u64,
    now: DateTime<Utc>,
) -> Vec<PendingProposalItem> {
    let path = data_dir.join("antseed").join("journal.json");
    let Ok(Some(journal)) =
        read_bounded_json::<AntseedAgentJournal>(&path, DEFAULT_JOURNAL_MAX_BYTES)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for prop in journal
        .proposals
        .into_iter()
        .filter(|p| matches!(p.status.as_str(), "pending" | "stale"))
    {
        let expired = DateTime::parse_from_rfc3339(&prop.expires_at)
            .ok()
            .is_some_and(|exp| exp.with_timezone(&Utc) <= now);
        let epoch_drifted =
            policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
        let (status, stale_reason) = if expired {
            (
                PendingProposalStatus::Stale,
                Some("Proposal expired — ask the agent to stage a fresh Antseed proposal.".into()),
            )
        } else if private_cloud_blocked {
            (
                PendingProposalStatus::Stale,
                Some("Antseed requires All modes (PrivateCloud) with Offline Session off.".into()),
            )
        } else if prop.status == "stale" || epoch_drifted {
            (
                PendingProposalStatus::Stale,
                Some(
                    "Security posture changed after rehearsal — re-propose before approving."
                        .into(),
                ),
            )
        } else {
            (PendingProposalStatus::Pending, None)
        };
        out.push(PendingProposalItem {
            id: prop.id.clone(),
            domain_id: "antseed".into(),
            domain_title: "Antseed".into(),
            sphere: "localWork".into(),
            tab_id: "antseed".into(),
            target_id: Some(prop.id),
            title: if prop.title.trim().is_empty() {
                format!("Antseed · {}", prop.action)
            } else {
                prop.title
            },
            exact_effect: if prop.exact_effect.trim().is_empty() {
                format!(
                    "Execute Antseed '{}' against {}.",
                    prop.action, prop.destination
                )
            } else {
                prop.exact_effect
            },
            proposed_by: if prop.proposed_by.trim().is_empty() {
                "Connected Agent".into()
            } else {
                prop.proposed_by
            },
            status,
            created_at: prop.created_at,
            cost_micro_usd: prop.cost_micro_usd,
            stale_reason,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_platform::collect_pending_proposals;

    fn ctx(profile: SecurityProfile, offline: bool, tor: bool) -> DomainMcpCallContext {
        DomainMcpCallContext {
            caller_label: Some("Claude Code".into()),
            is_remote: false,
            security_profile: Some(profile),
            offline_session_enforced: offline,
            require_tor: None,
            tor_socks_port: tor.then_some(9050),
            tor_socks_unix_path: None,
            private_terms: Vec::new(),
            private_corpus: Vec::new(),
        }
    }

    #[test]
    fn health_omits_financial_fields_and_blocks_posture_mutations() {
        let dir = tempfile::tempdir().unwrap();
        let res = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_health",
            &json!({}),
            &ctx(SecurityProfile::LocalOnly, false, false),
        )
        .unwrap();
        let text = res.to_string().to_ascii_lowercase();
        assert!(!text.contains("walletaddress"));
        assert!(!text.contains("usdcbalance"));
        assert!(!text.contains("ethgas"));

        for forbidden in [
            "set_security_profile",
            "toggle_offline",
            "disable_tor",
            "modify_security_posture",
        ] {
            let err = dispatch_antseed_mcp_tool(
                dir.path(),
                "cloak_antseed_propose_action",
                &json!({
                    "action": forbidden,
                    "destination": "cloak://settings",
                    "summary": "Switch profile"
                }),
                &ctx(SecurityProfile::PrivateCloud, false, false),
            )
            .unwrap_err();
            assert_eq!(err.0, 403);
            assert_eq!(err.1, "modify_security_posture_forbidden");
        }
    }

    #[test]
    fn propose_action_stages_v3_binding_and_surfaces_in_unified_inbox() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_propose_action",
            &json!({
                "action": "colony_link_payout",
                "destination": "wss://pool.example.com/colony",
                "summary": "Sign payout wallet link for verified Colony pool",
                "maxCostMicroUsd": 0,
                "arguments": { "poolSeller": "0x1111111111111111111111111111111111111111" }
            }),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(staged["status"], "pendingOwnerApproval");
        assert_eq!(staged["executed"], false);
        assert_eq!(staged["approvalBindingV3"]["schemaVersion"], 3);
        assert_eq!(staged["approvalBindingV3"]["stage"], "claimOrFund");

        let inbox = collect_pending_proposals(dir.path(), SecurityProfile::PrivateCloud, false, 1);
        assert!(
            inbox
                .items
                .iter()
                .any(|i| i.domain_id == "antseed" && i.status == PendingProposalStatus::Pending)
        );

        let blocked_inbox =
            collect_pending_proposals(dir.path(), SecurityProfile::LocalOnly, false, 1);
        let item = blocked_inbox
            .items
            .iter()
            .find(|i| i.domain_id == "antseed")
            .unwrap();
        assert_eq!(item.status, PendingProposalStatus::Stale);
    }

    #[test]
    fn blocks_secrets_and_offline_market_search() {
        let dir = tempfile::tempdir().unwrap();
        let err = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_market_search",
            &json!({ "query": "qwen" }),
            &ctx(SecurityProfile::LocalOnly, false, false),
        )
        .unwrap_err();
        assert_eq!(err.1, "network_gate_blocked");

        let secret_err = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_propose_action",
            &json!({
                "action": "colony_start_paid",
                "destination": "https://198-51-100-42.sslip.io/secret-token/",
                "summary": "Join private pool"
            }),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap_err();
        assert_eq!(secret_err.1, "disclosure_guard_blocked");
    }

    #[test]
    fn runtime_health_overlay_drives_action_graph_without_financial_leaks() {
        let dir = tempfile::tempdir().unwrap();
        let antseed_dir = dir.path().join("antseed");
        std::fs::create_dir_all(&antseed_dir).unwrap();
        std::fs::write(
            antseed_dir.join("runtime-health.json"),
            serde_json::to_vec(&json!({
                "toolInstalled": false,
                "nativeColonyReady": true,
                "buyerState": "off",
                "sellerState": "off",
                "colonyPhase": "idle",
                "availableModelIds": [],
                "localModelCount": 0,
                "colonyPlanReady": false,
                "externalColonyRunning": true,
                "colonyFreeLimitNeeded": false,
                "servingYieldState": "inactive",
                "activeDeviceReservation": false
            }))
            .unwrap(),
        )
        .unwrap();

        let res = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_health",
            &json!({}),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(res["actionGraph"]["buyInference"]["status"], "blocked");
        assert_eq!(
            res["actionGraph"]["buyInference"]["blockedBy"][0],
            "antseed_cli_missing"
        );
        assert_eq!(res["actionGraph"]["serveColony"]["status"], "blocked");
        assert_eq!(
            res["actionGraph"]["serveColony"]["blockedBy"][0],
            "external_colony_app_collision"
        );
        assert_eq!(
            res["actionGraph"]["browseMarket"]["status"],
            "needs_refresh"
        );

        // Now mark CLI + buyer + models + market cache ready and verify actionGraph flips to ready.
        std::fs::write(
            antseed_dir.join("runtime-health.json"),
            serde_json::to_vec(&json!({
                "toolInstalled": true,
                "toolVersion": "0.1.278",
                "nativeColonyReady": true,
                "buyerState": "on",
                "sellerState": "off",
                "colonyPhase": "sharing",
                "availableModelIds": ["qwen3.5-9b"],
                "localModelCount": 1,
                "colonyPlanReady": true,
                "externalColonyRunning": false,
                "colonyFreeLimitNeeded": false,
                "servingYieldState": "inactive",
                "activeDeviceReservation": false
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            antseed_dir.join("market-cache.json"),
            serde_json::to_vec(&json!({ "updatedAt": 1_800_000_000_000u64, "offers": [{ "service": "qwen3.5-9b" }] })).unwrap(),
        )
        .unwrap();

        let ready = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_health",
            &json!({}),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(ready["actionGraph"]["browseMarket"]["status"], "ready");
        assert_eq!(ready["actionGraph"]["buyInference"]["status"], "ready");
        assert_eq!(ready["actionGraph"]["serveColony"]["status"], "active");
        let lower = ready.to_string().to_ascii_lowercase();
        assert!(!lower.contains("walletaddress"));
        assert!(!lower.contains("usdcbalance"));
        assert_eq!(ready["osCapabilities"]["macos"]["nativeColony"], true);
        assert_eq!(ready["osCapabilities"]["windows"]["nativeColony"], false);
        assert_eq!(ready["osCapabilities"]["linux"]["nativeColony"], false);
    }

    #[test]
    fn action_graph_guides_downloaded_model_reuse_and_market_search_sorts() {
        let dir = tempfile::tempdir().unwrap();
        let antseed_dir = dir.path().join("antseed");
        std::fs::create_dir_all(&antseed_dir).unwrap();
        std::fs::write(
            antseed_dir.join("runtime-health.json"),
            serde_json::to_vec(&json!({
                "nativeColonyReady": true,
                "localModelCount": 0,
                "downloadedCloakModelCount": 2,
                "colonyPlanReady": true
            }))
            .unwrap(),
        )
        .unwrap();
        let health = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_health",
            &json!({}),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(health["actionGraph"]["serveColony"]["status"], "action_needed");
        assert_eq!(
            health["actionGraph"]["serveColony"]["blockedBy"][0],
            "downloaded_model_not_started"
        );

        std::fs::write(
            antseed_dir.join("market-cache.json"),
            serde_json::to_vec(&json!({
                "updatedAt": 1_800_000_000_000u64,
                "offers": [
                    { "service": "exp", "inputUsdPerMillion": 5.0, "outputUsdPerMillion": 15.0, "isFree": false, "spareCapacity": true, "reputationScore": 95.0 },
                    { "service": "cheap", "inputUsdPerMillion": 0.0, "outputUsdPerMillion": 0.0, "isFree": true, "spareCapacity": true, "reputationScore": 60.0 },
                    { "service": "full", "inputUsdPerMillion": 0.1, "outputUsdPerMillion": 0.2, "isFree": false, "spareCapacity": false, "reputationScore": 99.0 }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let by_cost = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_market_search",
            &json!({ "spareCapacityOnly": true, "sortBy": "cost" }),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(by_cost["offerCount"], 2);
        assert_eq!(by_cost["offers"][0]["service"], "cheap");
        assert_eq!(by_cost["offers"][0]["estimatedCodingJobUsd"], 0.0);

        let by_rep = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_market_search",
            &json!({ "spareCapacityOnly": true, "sortBy": "reputation" }),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(by_rep["offers"][0]["service"], "exp");

        let staged = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_propose_action",
            &json!({
                "action": "private_funds_reconcile",
                "destination": "cloak://private-funds",
                "summary": "Derive fresh staging address for Antseed earnings"
            }),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        assert_eq!(staged["approvalBindingV3"]["stage"], "claimOrFund");
    }

    #[test]
    fn parses_verifier_mismatch_and_validates_strict_semver() {
        assert!(is_valid_strict_semver("0.1.13"));
        assert!(is_valid_strict_semver("1.2.3-rc.1"));
        for bad in [
            "",
            "^0.1.13",
            "0.1",
            "0.1.13;rm -rf /",
            "0.1.13@evil",
            "01.2.3",
            "../0.1.13",
        ] {
            assert!(!is_valid_strict_semver(bad), "should reject {bad}");
        }
        let msg = concat!(
            "Pinned peer 0c90fa28fa0c... failed required verification (verifier not prepared: ",
            "Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13 but version 0.1.14 is installed. ",
            "Reinstall the pinned version: cd /Users/test/.antseed/plugins && npm install --ignore-scripts @antseed/antseed-verifier@0.1.13)."
        );
        assert_eq!(
            parse_verifier_mismatch_error(msg),
            Some(("0.1.13".into(), Some("0.1.14".into())))
        );
        let missing = "Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13 but it is not installed.";
        assert_eq!(
            parse_verifier_mismatch_error(missing),
            Some(("0.1.13".into(), None))
        );
        let injected = "Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13;evil but version 0.1.14 is installed.";
        assert_eq!(parse_verifier_mismatch_error(injected), None);
    }

    #[test]
    fn inspects_verifier_drift_and_rejects_bad_repairs() {
        let dir = tempfile::tempdir().unwrap();
        let cli_root = dir.path().join("cli");
        let bin = cli_root.join("dist").join("cli").join("index.js");
        let reg = cli_root.join("dist").join("plugins").join("registry.js");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::create_dir_all(reg.parent().unwrap()).unwrap();
        std::fs::write(&bin, "#!/usr/bin/env node\n").unwrap();
        std::fs::write(
            &reg,
            "export const TRUSTED_VERIFIER_PLUGINS = [{ name: 'antseed-verifier', package: '@antseed/antseed-verifier', version: '0.1.13' }];",
        )
        .unwrap();

        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();

        let missing = inspect_antseed_verifier_drift(Some(&bin), &home);
        assert_eq!(missing.status, "missing");
        assert_eq!(missing.pinned_version.as_deref(), Some("0.1.13"));
        assert!(!home.join(".antseed").exists(), "read must never mutate disk");

        let pkg_dir = home
            .join(".antseed")
            .join("plugins")
            .join("node_modules")
            .join("@antseed")
            .join("antseed-verifier");
        std::fs::create_dir_all(pkg_dir.join("dist")).unwrap();
        std::fs::write(pkg_dir.join("package.json"), r#"{"version":"0.1.14"}"#).unwrap();
        std::fs::write(pkg_dir.join("dist").join("index.js"), "export default {};").unwrap();

        let drifted = inspect_antseed_verifier_drift(Some(&bin), &home);
        assert_eq!(drifted.status, "drifted");
        assert_eq!(drifted.pinned_version.as_deref(), Some("0.1.13"));
        assert_eq!(drifted.installed_version.as_deref(), Some("0.1.14"));
        assert_eq!(
            drifted.repair_command.as_deref(),
            Some("npm install --ignore-scripts @antseed/antseed-verifier@0.1.13")
        );

        assert!(repair_antseed_verifier_pinned(Some(&bin), &home, "0.1.13;id", StdDuration::from_secs(5)).is_err());
        assert!(repair_antseed_verifier_pinned(Some(&bin), &home, "0.1.12", StdDuration::from_secs(5)).is_err());

        std::fs::write(pkg_dir.join("package.json"), r#"{"version":"0.1.13"}"#).unwrap();
        let aligned = inspect_antseed_verifier_drift(Some(&bin), &home);
        assert_eq!(aligned.status, "aligned");
        let noop = repair_antseed_verifier_pinned(Some(&bin), &home, "0.1.13", StdDuration::from_secs(5)).unwrap();
        assert_eq!(noop.status, "aligned");

        #[cfg(unix)]
        {
            let sym_home = dir.path().join("symhome");
            std::fs::create_dir_all(sym_home.join(".antseed")).unwrap();
            let target = dir.path().join("elsewhere");
            std::fs::create_dir_all(&target).unwrap();
            std::os::unix::fs::symlink(&target, sym_home.join(".antseed").join("plugins")).unwrap();
            let unsafe_st = inspect_antseed_verifier_drift(Some(&bin), &sym_home);
            assert_eq!(unsafe_st.status, "unsafe_path");
            assert!(
                repair_antseed_verifier_pinned(Some(&bin), &sym_home, "0.1.13", StdDuration::from_secs(5)).is_err()
            );
        }
    }

    #[test]
    fn colony_ledger_and_work_heatmap_are_side_effect_free_and_honest() {
        let dir = tempfile::tempdir().unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-20T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let empty_ledger = read_antseed_colony_ledger_readonly(dir.path()).unwrap();
        assert!(!empty_ledger.ledger_present);
        assert!(!dir.path().join("antseed").exists());

        let empty_map = read_work_activity_heatmap_readonly(dir.path(), now, 28);
        assert_eq!(empty_map.days.len(), 28);
        assert_eq!(empty_map.active_days, 0);
        assert_eq!(empty_map.total_events, 0);
        assert!(empty_map.days.iter().all(|d| d.level == 0));

        let ant_dir = dir.path().join("antseed");
        std::fs::create_dir_all(&ant_dir).unwrap();
        std::fs::write(
            ant_dir.join("colony-ledger.json"),
            serde_json::to_vec(&json!({
                "schemaVersion": 1,
                "settlement": {
                    "settledClaimableMicroUsd": 4_250_000,
                    "pendingChannelMicroUsd": 750_000,
                    "poolEstTodayMicroUsd": 1_100_000,
                    "poolEst7dMicroUsd": 5_000_000,
                    "poolEstTotalMicroUsd": 12_500_000,
                    "chainId": 8453,
                    "poolContractVerified": true,
                    "linkedPayoutWallet": "0x111111111111111111111111111111111111abcd"
                },
                "sessions": [{
                    "service": "qwen3.5-9b",
                    "poolLabel": "Base Colony Pool",
                    "modelId": "Qwen3.5-9B-4bit",
                    "engine": "mlx-serve",
                    "phase": "sharing",
                    "e2eeActive": true,
                    "meteredRequests": 12,
                    "freeRequests": 3,
                    "healthChecks": 9,
                    "workerShareBps": 8500,
                    "memoryLeaseBytes": 10_737_418_240u64,
                    "updatedAt": "2026-12-20T17:30:00Z"
                }],
                "daily": [
                    { "dateUtc": "2026-12-20", "requestsServed": 15, "servingMinutes": 90, "settledMicroUsd": 4_250_000 },
                    { "dateUtc": "2026-12-18", "requestsServed": 5, "servingMinutes": 30, "settledMicroUsd": 1_000_000 }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let ledger = read_antseed_colony_ledger_readonly(dir.path()).unwrap();
        assert!(ledger.ledger_present);
        assert_eq!(ledger.settlement.settled_claimable_micro_usd, 4_250_000);
        assert_eq!(
            ledger.settlement.short_payout_wallet().as_deref(),
            Some("0x1111…abcd")
        );
        assert_eq!(ledger.sessions.len(), 1);
        assert_eq!(ledger.sessions[0].service, "qwen3.5-9b");

        let map = read_work_activity_heatmap_readonly(dir.path(), now, 28);
        assert_eq!(map.active_days, 2);
        assert_eq!(map.antseed_colony_events, 20);
        assert_eq!(map.total_events, 20);
        assert_eq!(map.days.last().unwrap().date_utc, "2026-12-20");
        assert_eq!(map.days.last().unwrap().level, 4);

        // Plane A MCP health remains financially isolated and omits banned competitor copy.
        let health = dispatch_antseed_mcp_tool(
            dir.path(),
            "cloak_antseed_health",
            &json!({}),
            &ctx(SecurityProfile::PrivateCloud, false, false),
        )
        .unwrap();
        let text = health.to_string().to_ascii_lowercase();
        assert!(!text.contains("lm studio"));
        assert!(!text.contains("bionic"));
        assert!(!text.contains("settledclaimable"));
        assert!(!text.contains("0x111111111111111111111111111111111111abcd"));

        #[cfg(unix)]
        {
            let sym_dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(sym_dir.path().join("antseed")).unwrap();
            let target = sym_dir.path().join("target.json");
            std::fs::write(&target, "{}").unwrap();
            std::os::unix::fs::symlink(
                &target,
                sym_dir.path().join("antseed").join("colony-ledger.json"),
            )
            .unwrap();
            assert!(read_antseed_colony_ledger_readonly(sym_dir.path()).is_err());
        }
    }
}
