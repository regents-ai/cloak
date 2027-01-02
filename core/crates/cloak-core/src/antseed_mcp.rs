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

use crate::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, DomainMcpCallContext, EgressTransport, OwnerOnlyJournal,
    PendingProposalItem, PendingProposalStatus, evaluate_egress_policy, read_bounded_json,
    reject_symlink_path,
};
use crate::approval_contract::{ApprovalBindingV3, ApprovalStage};
use crate::integration_kit::{
    ApprovalBindingDraft, McpArgs, McpErr, McpProp, McpToolSpec, TypedStore, action_graph_node,
    blocked_action_graph_node, build_mcp_tools, current_policy_epoch_and_hash, guard_mcp_text,
    mcp_caller_label, mcp_has_tor, mint_pending_approval_binding,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, write_owner_only_atomically,
};

pub const ANTSEED_MCP_READ_TOOLS: &[&str] = &[
    "cloak_antseed_health", "cloak_antseed_market_search", "cloak_antseed_job_status",
];
pub const ANTSEED_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_antseed_propose_action"];

const ALLOWED_PROPOSAL_ACTIONS: &[&str] = &[
    "authorize_self", "buyer_withdraw", "seller_register", "stake", "extend", "max_lock",
    "claim_rewards", "withdraw", "colony_link_payout", "colony_start_paid", "colony_pause",
    "colony_resume", "buyer_start", "seller_start", "gateway_start", "gateway_key_setup",
    "x402_topup", "start_downloaded_model", "private_funds_reconcile", "verifier_repair",
];

pub const ANTSEED_VERIFIER_PACKAGE: &str = "@antseed/antseed-verifier";
pub const MIN_ANTSEED_CLI_VERSION: &str = "0.1.289";
pub const MIN_ANTSEED_NODE_MAJOR: u32 = 20;
const ANTSEED_HOST_PEER_PACKAGE: &str = "@antseed/node";
const MAX_VERIFIER_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_REPAIR_OUTPUT_BYTES: usize = 64 * 1024;
const SORT_ENUM: &[&str] = &["cost", "reputation", "recent"];

/// Strictly validates a SemVer pin (e.g. `0.1.13` or `0.1.13-rc.1`) with zero shell/path tokens.
pub fn is_valid_strict_semver(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 32 || !raw.is_ascii() || raw != raw.trim() {
        return false;
    }
    let (core, pre) = raw.split_once('-').map_or((raw, None), |(c, p)| (c, Some(p)));
    let mut parts = core.split('.');
    for _ in 0..3 {
        let Some(seg) = parts.next() else { return false; };
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) || (seg.len() > 1 && seg.starts_with('0')) {
            return false;
        }
    }
    if parts.next().is_some() { return false; }
    pre.is_none_or(|p| {
        !p.is_empty()
            && p.split('.').all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    })
}

/// Parses `@antseed/antseed-verifier` version-lock errors emitted by the Antseed buyer proxy,
/// returning `(pinned_version, installed_version)` only when strict SemVer validation passes.
pub fn parse_verifier_mismatch_error(message: &str) -> Option<(String, Option<String>)> {
    if !message.contains(ANTSEED_VERIFIER_PACKAGE) { return None; }
    let rest = &message[message.find("version-locked to ")? + "version-locked to ".len()..];
    let pick_ver = |s: &str| {
        let tok = s.split_whitespace().next()?.trim_end_matches(['.', ',', ';', ')', '"', '\'']);
        is_valid_strict_semver(tok).then(|| tok.to_string())
    };
    let pinned = pick_ver(rest)?;
    let installed = rest.find("but version ").and_then(|pos| pick_ver(&rest[pos + "but version ".len()..]));
    Some((pinned, installed))
}

pub fn format_verifier_mismatch_detail(pinned: &str, installed: Option<&str>) -> String {
    match installed {
        Some(i) => format!("Verifier version conflict: {i} installed, {pinned} required by @antseed/cli."),
        None => format!("Pinned verifier @antseed/antseed-verifier@{pinned} is not prepared yet."),
    }
}

pub fn extract_antseed_error_message(parsed: Option<&Value>, bytes: &[u8], cap: usize) -> String {
    parsed
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(cap)])
                .trim()
                .to_owned()
        })
}

pub fn is_antseed_clock_skew_error(low: &str) -> bool {
    (low.contains("clock") && (low.contains("sync") || low.contains("skew") || low.contains("time")))
        || (low.contains("timestamp")
            && (low.contains("clock") || low.contains("sync") || low.contains("skew") || low.contains("metadata")))
}

/// Classifies Antseed `0.1.295+` buyer-side signed usage receipt and worker proof-challenge
/// rejections into `(error_code, plain_english_message)`.
pub fn classify_antseed_proof_or_receipt_error(low: &str) -> Option<(&'static str, &'static str)> {
    const RECEIPT_TERMS: &[&str] = &[
        "spark_receipt", "usage receipt", "missing receipt", "invalid receipt",
        "receipt signature", "receipt mismatch", "receipt digest", "replayed receipt",
    ];
    if RECEIPT_TERMS.iter().any(|k| low.contains(k)) {
        return Some((
            "antseed_receipt_verification_failed",
            concat!(
                "Antseed buyer blocked settlement because the seller's signed usage receipt was ",
                "missing or invalid. Pick another verified offer.",
            ),
        ));
    }
    const PROOF_TERMS: &[&str] = &[
        "failed required verification", "proof challenge", "proof expired", "not proven",
        "not_proven", "untrusted spark", "sealed spark", "unrecognized worker",
        "apple device attestation",
    ];
    PROOF_TERMS.iter().any(|k| low.contains(k)).then_some((
        "antseed_verification_failed",
        "Antseed couldn’t verify the selected seller or worker proof. Pick another verified offer.",
    ))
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
        let after_quote = trimmed.strip_prefix('"').unwrap_or(trimmed);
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
        let candidate = body[..body.find(quote)?].trim();
        if is_valid_strict_semver(candidate) { return Some(candidate.to_string()); }
        search = after;
    }
    None
}

fn extract_pinned_verifier_from_registry(registry_js: &str) -> Option<String> {
    let tail = &registry_js[registry_js.find(ANTSEED_VERIFIER_PACKAGE)?..];
    extract_quoted_field(&tail[..tail.find('}').unwrap_or(tail.len().min(512))], "version")
}

fn find_cli_package_root(cli_binary: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(cli_binary).ok()?;
    let mut dir = canonical.parent()?;
    for _ in 0..5 {
        if dir.join("dist/plugins/registry.js").is_file() { return Some(dir.to_path_buf()); }
        dir = dir.parent()?;
    }
    None
}

fn read_manifest_semver(path: &Path, label: &'static str, ptr: &str) -> Option<String> {
    let bytes = read_bounded_regular_file_if_present(path, MAX_VERIFIER_MANIFEST_BYTES, label).ok()??;
    let ver = serde_json::from_slice::<Value>(&bytes).ok()?.pointer(ptr)?.as_str()?.to_string();
    is_valid_strict_semver(&ver).then_some(ver)
}

fn read_cli_host_peer_version(cli_root: &Path) -> Option<String> {
    read_manifest_semver(&cli_root.join("node_modules/@antseed/node/package.json"), "node manifest", "/version")
        .or_else(|| read_manifest_semver(&cli_root.join("package.json"), "cli package.json", "/dependencies/@antseed~1node"))
}

fn default_antseed_search_dirs(home_dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend([home_dir.join(".local/bin"), home_dir.join(".npm-global/bin")]);
    #[cfg(unix)]
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    dirs
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false; };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    { meta.is_file() }
}

fn resolve_default_binary(home_dir: &Path, win_names: &[&str], unix_name: &str) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { win_names } else { &[unix_name] };
    for dir in default_antseed_search_dirs(home_dir) {
        for name in names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) { return Some(candidate); }
        }
    }
    None
}

fn parse_semver_triple(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw
        .trim().trim_start_matches(['v', 'V'])
        .split_whitespace().find(|tok| tok.chars().next().is_some_and(|c| c.is_ascii_digit()))?
        .split(['-', '+']).next()?;
    let mut parts = clean.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ))
}

fn run_version_probe(binary: &Path, arg: &str) -> Option<String> {
    let out = Command::new(binary)
        .arg(arg).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .output().ok()?;
    if !out.status.success() { return None; }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next().unwrap_or("").trim();
    (!line.is_empty()).then(|| line.to_owned())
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
    let node_bin = resolve_default_binary(&base_home, &["node.exe", "node.cmd", "node"], "node");
    let node_version = node_bin.as_deref().and_then(|p| run_version_probe(p, "--version"));
    let node_major = node_version.as_deref().and_then(parse_semver_triple).map(|(maj, _, _)| maj);
    let node_meets_minimum = node_major.is_some_and(|m| m >= MIN_ANTSEED_NODE_MAJOR);

    let cli_bin = resolve_default_binary(&base_home, &["antseed.cmd", "antseed.exe", "antseed"], "antseed");
    let cli_version = cli_bin.as_deref().and_then(|p| run_version_probe(p, "--version"));
    let min_cli = parse_semver_triple(MIN_ANTSEED_CLI_VERSION).unwrap_or((0, 1, 278));
    let cli_meets_minimum = cli_version.as_deref().and_then(parse_semver_triple).is_some_and(|v| v >= min_cli);

    let install_hint = if !node_meets_minimum {
        format!("Install Node.js {MIN_ANTSEED_NODE_MAJOR}+ (https://nodejs.org), then run `npm install -g @antseed/cli`.")
    } else if cli_bin.is_none() {
        "Install `@antseed/cli` with `npm install -g @antseed/cli` (needed for P2P Buyer/Seller; built-in Colony needs no CLI).".into()
    } else if !cli_meets_minimum {
        format!("Update `@antseed/cli` to {MIN_ANTSEED_CLI_VERSION}+ with `npm install -g @antseed/cli@latest`.")
    } else {
        "Antseed CLI and Node.js 20+ are ready.".into()
    };

    AntseedCliDetection {
        cli_path: cli_bin.as_ref().map(|p| p.display().to_string()),
        cli_version, cli_installed: cli_bin.is_some(), cli_meets_minimum,
        node_path: node_bin.as_ref().map(|p| p.display().to_string()),
        node_version, node_major, node_meets_minimum, install_hint,
    }
}

fn prepare_checked_subdir(data_dir: &Path, subdir: &str, file: &str, label: &str) -> Result<PathBuf, String> {
    let dir = data_dir.join(subdir);
    let path = dir.join(file);
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink {subdir} dir: {e}"))?;
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink {label}: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare {subdir} dir: {e}"))?;
    Ok(path)
}

/// Atomically persists `<data_dir>/antseed/runtime-health.json` (`0600`, symlink-checked).
pub fn write_antseed_runtime_health(data_dir: &Path, health: &AntseedOperationalHealthSnapshot) -> Result<(), String> {
    let path = prepare_checked_subdir(data_dir, "antseed", "runtime-health.json", "runtime-health.json")?;
    TypedStore::new(path)
        .save_atomic(health)
        .map_err(|e| format!("Could not write Antseed runtime health: {e}"))
}

/// Updates the status of a staged proposal in `<data_dir>/antseed/journal.json` (file-locked).
pub fn mark_antseed_proposal_status(data_dir: &Path, proposal_id: &str, new_status: &str) -> Result<bool, String> {
    let journal_path = data_dir.join("antseed").join("journal.json");
    if std::fs::symlink_metadata(&journal_path).is_err() { return Ok(false); }
    let mut updated = false;
    OwnerOnlyJournal::<AntseedAgentJournal>::new(journal_path)
        .mutate(|j| {
            for prop in j.proposals.iter_mut().filter(|p| p.id == proposal_id) {
                prop.status = new_status.to_owned();
                updated = true;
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
pub fn inspect_antseed_verifier_drift(cli_binary: Option<&Path>, home_dir: &Path) -> AntseedVerifierStatus {
    let base_home = std::fs::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());
    let plugins_dir = base_home.join(".antseed/plugins");
    let resolved_bin = cli_binary.map(Path::to_path_buf)
        .or_else(|| resolve_default_binary(&base_home, &["antseed.cmd", "antseed.exe", "antseed"], "antseed"));
    let cli_root = resolved_bin.as_deref().and_then(find_cli_package_root);
    let host_peer_version = cli_root.as_deref().and_then(read_cli_host_peer_version);
    let pinned_version = cli_root.as_deref().and_then(|root| {
        let bytes = read_bounded_regular_file_if_present(
            &root.join("dist/plugins/registry.js"), MAX_VERIFIER_MANIFEST_BYTES, "antseed registry.js",
        ).ok()??;
        extract_pinned_verifier_from_registry(&String::from_utf8(bytes).ok()?)
    });

    let pkg_dir = plugins_dir.join("node_modules/@antseed/antseed-verifier");
    let (pkg_json, entry_js) = (pkg_dir.join("package.json"), pkg_dir.join("dist/index.js"));
    let plugins_dir_str = plugins_dir.display().to_string();
    let make = |status: &str, pinned, installed, repair, detail| AntseedVerifierStatus {
        status: status.into(), package: ANTSEED_VERIFIER_PACKAGE.into(),
        pinned_version: pinned, installed_version: installed,
        host_peer_version: host_peer_version.clone(), plugins_dir: plugins_dir_str.clone(),
        repair_command: repair, detail,
    };

    if [&plugins_dir, &pkg_json, &entry_js].iter().any(|p| reject_symlink_path(p).is_err()) {
        return make(
            "unsafe_path", pinned_version, None, None,
            Some("Refused symlink inside ~/.antseed/plugins. Remove symlinks before repairing.".into()),
        );
    }

    let installed_version = read_manifest_semver(&pkg_json, "verifier package.json", "/version");
    let entry_ok = std::fs::symlink_metadata(&entry_js).is_ok_and(|m| m.file_type().is_file());
    let Some(pin) = pinned_version else {
        return make("unknown", None, installed_version, None, None);
    };
    if installed_version.as_deref() == Some(pin.as_str()) && entry_ok {
        return make("aligned", Some(pin), installed_version, None, None);
    }
    let repair = Some(verifier_repair_cmd(&pin));
    if let Some(inst) = installed_version.as_ref() {
        let detail = if inst == &pin {
            format!("Plugin {ANTSEED_VERIFIER_PACKAGE}@{pin} is incomplete (missing dist/index.js).")
        } else {
            format!("Plugin {ANTSEED_VERIFIER_PACKAGE} is version-locked to {pin}, but {inst} is installed.")
        };
        make("drifted", Some(pin), installed_version, repair, Some(detail))
    } else {
        let detail = format!("Plugin {ANTSEED_VERIFIER_PACKAGE}@{pin} is not installed yet.");
        make("missing", Some(pin), None, repair, Some(detail))
    }
}

fn resolve_npm_invocation(cli_binary: Option<&Path>, home_dir: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let mut dirs: Vec<PathBuf> = cli_binary.and_then(Path::parent).map(Path::to_path_buf).into_iter().collect();
    dirs.extend(default_antseed_search_dirs(home_dir));
    #[cfg(windows)]
    {
        let node = dirs.iter().map(|d| d.join("node.exe")).find(|p| p.is_file())
            .ok_or_else(|| "Node.js was not found. Install Node.js 20+ (with npm), then retry.".to_string())?;
        let cli = dirs.iter().map(|d| d.join("node_modules/npm/bin/npm-cli.js")).find(|p| p.is_file())
            .ok_or_else(|| "npm-cli.js was not found beside Node or npm. Install Node.js 20+, then retry.".to_string())?;
        Ok((node, vec![cli.to_string_lossy().into_owned()]))
    }
    #[cfg(not(windows))]
    {
        dirs.into_iter().map(|d| d.join("npm")).find(|p| is_executable_file(p))
            .map(|p| (p, Vec::new()))
            .ok_or_else(|| "npm was not found on PATH. Install Node.js 20+ (with npm), then retry.".into())
    }
}

fn spawn_pipe_drain<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = pipe {
            let _ = p.take(MAX_REPAIR_OUTPUT_BYTES as u64).read_to_end(&mut buf);
        }
        buf
    })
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
    cmd.args(leading_args).args(npm_args).current_dir(cwd)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .envs([
            ("NO_COLOR", "1"), ("FORCE_COLOR", "0"), ("NO_UPDATE_NOTIFIER", "1"),
            ("DO_NOT_TRACK", "1"), ("ANTSEED_TELEMETRY", "0"),
        ])
        .env("HOME", home_dir);

    let mut child = cmd.spawn().map_err(|e| format!("Failed to start npm: {e}"))?;
    let (out_h, err_h) = (spawn_pipe_drain(child.stdout.take()), spawn_pipe_drain(child.stderr.take()));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                let _ = (child.kill(), child.wait(), out_h.join(), err_h.join());
                return Err("npm install timed out while repairing @antseed/antseed-verifier.".into());
            }
            Ok(None) => std::thread::sleep(StdDuration::from_millis(50)),
            Err(e) => {
                let _ = (child.kill(), child.wait(), out_h.join(), err_h.join());
                return Err(format!("Failed while waiting for npm: {e}"));
            }
        }
    };
    let (out_bytes, err_bytes) = (out_h.join().unwrap_or_default(), err_h.join().unwrap_or_default());
    if status.success() { return Ok(()); }
    let msg: String = String::from_utf8_lossy(&err_bytes).lines()
        .chain(String::from_utf8_lossy(&out_bytes).lines())
        .map(str::trim).rfind(|l| !l.is_empty())
        .unwrap_or("npm exited with a non-zero status.")
        .chars().take(240).collect();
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
        return Err(before.detail.unwrap_or_else(|| "Refused symlink inside ~/.antseed/plugins.".into()));
    }
    if let Some(live_pin) = before.pinned_version.as_deref() && live_pin != expected_pin {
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
    make_owner_only_dir(&plugins_dir).map_err(|e| format!("Could not create ~/.antseed/plugins: {e}"))?;

    let plugins_pkg = plugins_dir.join("package.json");
    reject_symlink_path(&plugins_pkg).map_err(|e| format!("Unsafe package.json path: {e}"))?;
    if !plugins_pkg.exists() {
        let initial = br#"{"name":"antseed-plugins","version":"1.0.0","private":true,"dependencies":{}}"#;
        write_owner_only_atomically(&plugins_pkg, initial)
            .map_err(|e| format!("Could not initialize plugins package.json: {e}"))?;
    }

    let (program, leading) = resolve_npm_invocation(cli_binary, &base_home)?;
    let verifier_spec = format!("{ANTSEED_VERIFIER_PACKAGE}@{expected_pin}");
    let mut args = vec!["install".to_string(), "--ignore-scripts".to_string(), verifier_spec.clone()];
    if let Some(host) = before.host_peer_version.as_deref().filter(|h| is_valid_strict_semver(h)) {
        args.push(format!("{ANTSEED_HOST_PEER_PACKAGE}@{host}"));
    }
    let first = run_npm_bounded(&program, &leading, &args, &plugins_dir, &base_home, timeout);
    if first.is_err() && args.len() > 3 {
        args.truncate(3);
        run_npm_bounded(&program, &leading, &args, &plugins_dir, &base_home, timeout)?;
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
    #[serde(default = "default_off_state")]
    pub gateway_state: String,
    #[serde(default)]
    pub gateway_topup_enabled: bool,
    #[serde(default)]
    pub x402_pending_topup: bool,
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
    build_mcp_tools(&[
        McpToolSpec::no_args(
            "cloak_antseed_health",
            concat!(
                "Read-only Plane A operational health for Antseed buyer, seller, and native Colony worker ",
                "(never exposes owner wallet addresses, balances, stakes, or earnings; cannot alter Security Profile)."
            ),
        ),
        McpToolSpec::strict(
            "cloak_antseed_market_search",
            concat!(
                "Search cached Antseed market offers with explicit plaintext-peer disclosure ",
                "and live Security Profile / Tor posture checks (read-only)."
            ),
            &[
                McpProp::str("query", "Optional case-insensitive filter across service name, model ID, or provider label."),
                McpProp::bool("freeOnly", "Filter to $0 free offers only."),
                McpProp::bool("spareCapacityOnly", "Filter to peers reporting spare concurrency."),
                McpProp::enum_str(
                    "sortBy",
                    SORT_ENUM,
                    Some("Sort offers by estimated job cost, on-chain reputation, or most recently seen."),
                ),
                McpProp::int_range("maxResults", 1, 50, None),
            ], &[],
        ),
        McpToolSpec::strict(
            "cloak_antseed_job_status",
            concat!(
                "Read-only Plane B status of caller-scoped Antseed task allowances and pending ",
                "human-approval proposals (never exposes owner wallet balances or ETH gas)."
            ),
            &[
                McpProp::str("jobId", "Optional job identifier filter."),
                McpProp::str("grantId", "Optional grant identifier filter."),
            ], &[],
        ),
        McpToolSpec::strict(
            "cloak_antseed_propose_action",
            concat!(
                "Stage a human-reviewable Antseed or Colony action proposal bound to an exact ",
                "ApprovalBindingV3 digest. Never executes funds, signing, or serving changes ",
                "and cannot alter Security Profile, Offline Session, or Tor settings."
            ),
            &[
                McpProp::str("action", concat!(
                    "Allowed Antseed action (e.g. authorize_self, buyer_withdraw, seller_register, ",
                    "stake, claim_rewards, withdraw, colony_link_payout, colony_start_paid, ",
                    "colony_pause, colony_resume, buyer_start, seller_start, gateway_start, ",
                    "gateway_key_setup, x402_topup)."
                )),
                McpProp::str("destination", "Exact target pool URL, service ID, contract, or local buyer/seller endpoint."),
                McpProp::str("summary", "Plain-English summary of why the action is proposed."),
                McpProp::int_min(
                    "maxCostMicroUsd",
                    0,
                    Some("Maximum micro-USD ceiling for this proposal (0 for non-spend lifecycle proposals)."),
                ),
                McpProp::obj("arguments", "Exact structured parameters hashed into the ApprovalBindingV3 digest."),
            ],
            &["action", "destination", "summary"],
        ),
    ])
}

fn contains_sensitive_antseed_secret(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    [
        "sslip.io/",
        "mal1-",
        "antseed-link:",
        "console/setup",
        "console/recover",
        "-----begin",
    ]
    .iter()
    .any(|tok| lower.contains(tok))
        || has_antseed_api_key_token(&lower)
        || has_64_hex_private_key(&lower)
}

fn has_antseed_api_key_token(lower: &str) -> bool {
    const PREFIX: &str = "antseed_";
    const KNOWN_MCP: [&str; 4] = ["health", "market_search", "job_status", "propose_action"];
    let bytes = lower.as_bytes();
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(PREFIX) {
        let idx = offset + rel;
        let after = &lower[idx + PREFIX.len()..];
        let is_known_mcp = idx >= 6
            && &bytes[idx - 6..idx] == b"cloak_"
            && (idx == 6 || !(bytes[idx - 7].is_ascii_alphanumeric() || bytes[idx - 7] == b'_'))
            && KNOWN_MCP.iter().any(|suffix| {
                after.starts_with(suffix)
                    && !after
                        .as_bytes()
                        .get(suffix.len())
                        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            });
        if !is_known_mcp {
            return true;
        }
        offset = idx + PREFIX.len();
    }
    false
}

fn has_64_hex_private_key(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 66 <= bytes.len() {
        if bytes[i] == b'0' && bytes[i + 1] == b'x' {
            let hex_len = bytes[i + 2..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
            if hex_len == 64 { return true; }
            i += 2 + hex_len;
        } else {
            i += 1;
        }
    }
    false
}

fn is_forbidden_posture_action(action: &str) -> bool {
    let lower = action.trim().to_ascii_lowercase().replace('-', "_");
    FORBIDDEN_POSTURE_TOKENS.iter().any(|tok| lower.contains(tok))
}

fn approval_stage_for_antseed_action(action: &str) -> ApprovalStage {
    match action {
        "authorize_self" | "buyer_withdraw" | "stake" | "extend" | "max_lock" | "claim_rewards"
        | "withdraw" | "colony_link_payout" | "colony_start_paid" | "private_funds_reconcile"
        | "x402_topup" => ApprovalStage::ClaimOrFund,
        "seller_register" => ApprovalStage::FinalPublish,
        _ => ApprovalStage::Execute,
    }
}

fn load_effective_health(data_dir: &Path, journal: &AntseedAgentJournal) -> AntseedOperationalHealthSnapshot {
    read_bounded_json(&data_dir.join("antseed/runtime-health.json"), DEFAULT_JOURNAL_MAX_BYTES)
        .ok().flatten().unwrap_or_else(|| journal.health.clone())
}

fn os_capability(native_colony: bool) -> Value {
    if native_colony {
        json!({
            "buyerLoopback": true, "antscanExplorer": true, "nativeColony": true,
            "verifiedLocalWeightReuse": true, "memoryGovernorPreemption": true, "privateFundsReconciliation": true
        })
    } else {
        json!({
            "buyerLoopback": true, "antscanExplorer": true, "nativeColony": false,
            "verifiedLocalWeightReuse": false, "memoryGovernorPreemption": false,
            "servingStatus": "gated_pending_sandbox_confinement_and_drain_stop"
        })
    }
}

fn guard_antseed_input(
    text: &str,
    ctx: &DomainMcpCallContext,
    secret_msg: &str,
    fallback_msg: &str,
) -> Result<(), McpErr> {
    if contains_sensitive_antseed_secret(text) {
        return Err((400, "disclosure_guard_blocked", secret_msg.into()));
    }
    guard_mcp_text(text, ctx, fallback_msg)
}

fn build_antseed_action_graph(
    ctx: &DomainMcpCallContext,
    health: &AntseedOperationalHealthSnapshot,
    verifier: &AntseedVerifierStatus,
    has_market_cache: bool,
    worker_key_ready: bool,
    pending_proposals: usize,
) -> Value {
    let offline = ctx.offline_session_enforced;
    let profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let tor_running = mcp_has_tor(ctx);
    let posture_block = if offline {
        Some("offline_session_enforced")
    } else if profile == SecurityProfile::LocalOnly {
        Some("local_only_profile")
    } else if profile == SecurityProfile::AnonCloud {
        Some("anon_only_profile")
    } else {
        None
    };
    let all_modes = "Choose All modes with Offline Session off in Cloak Settings.";
    let market = if offline {
        blocked_action_graph_node("offline_session_enforced", "Turn off Offline Session in Cloak Settings to browse Antscan offers.")
    } else if profile == SecurityProfile::LocalOnly {
        blocked_action_graph_node("local_only_profile", "Choose Anon only (with Tor) or All modes in Cloak Settings.")
    } else if profile == SecurityProfile::AnonCloud && !tor_running {
        blocked_action_graph_node("tor_required_not_running", "Start Tor in Cloak to browse Antscan offers under Anon only.")
    } else if !has_market_cache {
        action_graph_node(
            "needs_refresh", &["market_cache_empty"],
            Some("Open Work → Antseed → Network in Cloak to refresh the Antscan offer snapshot."),
            Some("cloak_antseed_market_search"),
        )
    } else {
        action_graph_node("ready", &[], None, Some("cloak_antseed_market_search"))
    };

    let buy = if let Some(pb) = posture_block {
        blocked_action_graph_node(pb, all_modes)
    } else if !health.tool_installed {
        blocked_action_graph_node(
            "antseed_cli_missing",
            "Install @antseed/cli (Node.js 20+) from Work → Antseed → Use, or use built-in Colony without installing Node.js.",
        )
    } else if !matches!(health.buyer_state.as_str(), "on" | "outside") {
        action_graph_node(
            "blocked", &["buyer_not_running"],
            Some("Start the Antseed buyer in Work → Antseed → Use (creates the local wallet on first start)."),
            Some("cloak_antseed_propose_action(action=buyer_start)"),
        )
    } else if health.available_model_ids.is_empty() {
        action_graph_node(
            "waiting", &["no_buyer_models_discovered"],
            Some("Wait for Antseed buyer peer discovery or refresh models in Work → Antseed → Use."),
            Some("cloak_antseed_health"),
        )
    } else {
        action_graph_node("ready", &[], None, Some("route_via_door_antseed"))
    };

    let colony = if let Some(pb) = posture_block {
        blocked_action_graph_node(pb, all_modes)
    } else if !health.native_colony_ready {
        blocked_action_graph_node(
            "colony_keychain_unavailable",
            "Unlock macOS Keychain and retry built-in Colony identity in Work → Antseed → Colony.",
        )
    } else if health.external_colony_running {
        blocked_action_graph_node(
            "external_colony_app_collision",
            "Quit the standalone Antseed Colony app from the menu bar before starting Cloak's built-in worker.",
        )
    } else if health.colony_phase == "sharing" {
        action_graph_node("active", &[], None, Some("cloak_antseed_propose_action(action=colony_pause)"))
    } else if health.colony_phase == "paused" {
        action_graph_node("paused", &[], None, Some("cloak_antseed_propose_action(action=colony_resume)"))
    } else if health.local_model_count == 0 && health.downloaded_cloak_model_count > 0 {
        action_graph_node(
            "action_needed", &["downloaded_model_not_started"],
            Some("Start one of your already-downloaded Cloak local models (0 extra download) in Work → Antseed → Colony."),
            Some("cloak_antseed_propose_action(action=start_downloaded_model)"),
        )
    } else if health.local_model_count == 0 {
        blocked_action_graph_node(
            "local_model_missing",
            "Download or start a local chat model (mlx-serve, llama-server, or Ollama) in Cloak Local → Models.",
        )
    } else if health.host_high_thermal {
        blocked_action_graph_node(
            "host_high_thermal",
            "Device thermal pressure is high; wait for cooling before starting Colony compute.",
        )
    } else if !health.colony_plan_ready {
        blocked_action_graph_node(
            "colony_plan_incomplete",
            "Import a Colony Join (.command) file or enter pool wss:// address and service in Work → Antseed → Colony.",
        )
    } else if health.colony_free_limit_needed {
        blocked_action_graph_node(
            "colony_free_limit_zero",
            "Raise Free requests/hr above 0 in Work → Antseed → Colony for this Free pool.",
        )
    } else if !worker_key_ready {
        blocked_action_graph_node(
            "colony_worker_backup_needed",
            "Create and back up the Colony worker key in Work → Antseed → Colony before starting paid Colony serving.",
        )
    } else {
        action_graph_node("ready", &[], None, Some("cloak_antseed_propose_action(action=colony_start_paid)"))
    };

    let seller = if let Some(pb) = posture_block {
        blocked_action_graph_node(pb, all_modes)
    } else if !health.tool_installed {
        blocked_action_graph_node(
            "antseed_cli_missing",
            "Install @antseed/cli for direct P2P Serve, or use built-in Colony with zero CLI install.",
        )
    } else if matches!(health.seller_state.as_str(), "on" | "outside") {
        action_graph_node("active", &[], None, None)
    } else if health.local_model_count == 0 {
        blocked_action_graph_node(
            "local_model_missing",
            "Start a local model server, save a service in Work → Antseed → Serve, then start Seller.",
        )
    } else {
        action_graph_node("ready", &[], None, Some("cloak_antseed_propose_action(action=seller_start)"))
    };

    let propose = if let Some(pb) = posture_block {
        blocked_action_graph_node(
            pb,
            "Agents cannot change Cloak Security Profile or Offline Session; ask the owner to adjust Settings.",
        )
    } else {
        json!({
            "status": "ready", "blockedBy": [], "pendingProposalCount": pending_proposals,
            "ownerStep": Value::Null, "agentNextAction": "cloak_antseed_propose_action",
        })
    };

    let verifier_node = match verifier.status.as_str() {
        "aligned" => action_graph_node("ready", &[], None, None),
        "drifted" | "missing" => {
            if let Some(pb) = posture_block {
                blocked_action_graph_node(pb, all_modes)
            } else {
                let code = if verifier.status == "drifted" { "verifier_version_drifted" } else { "verifier_not_installed" };
                action_graph_node(
                    "action_needed", &[code], verifier.detail.as_deref(),
                    Some("cloak_antseed_propose_action(action=verifier_repair)"),
                )
            }
        }
        "unsafe_path" => blocked_action_graph_node(
            "verifier_unsafe_path",
            verifier.detail.as_deref().unwrap_or("Remove symlinks inside ~/.antseed/plugins before repairing."),
        ),
        _ => action_graph_node("unknown", &[], None, None),
    };

    json!({
        "browseMarket": market, "buyInference": buy, "peerVerifier": verifier_node,
        "serveColony": colony, "serveP2pSeller": seller, "proposeOwnerAction": propose,
    })
}

pub fn dispatch_antseed_mcp_tool(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &DomainMcpCallContext,
) -> Result<Value, McpErr> {
    let eff = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let tor_running = mcp_has_tor(ctx);
    let egress = evaluate_egress_policy(
        eff, ctx.offline_session_enforced, false, tor_running, EgressTransport::DirectPrivateCloudOnly,
    );
    let journal_path = data_dir.join("antseed/journal.json");
    let load_journal = || {
        OwnerOnlyJournal::<AntseedAgentJournal>::new(journal_path.clone())
            .load_read_only()
            .map_err(|e| (500u16, "antseed_journal_error", e.to_string()))
    };
    let a = McpArgs(args);

    match name {
        "cloak_antseed_health" => {
            let journal = load_journal()?;
            let health = load_effective_health(data_dir, &journal);
            let pending = journal.proposals.iter().filter(|p| p.status == "pending").count();
            let has_cache = data_dir.join("antseed/market-cache.json").is_file();
            let home_dir = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| data_dir.to_path_buf());
            let verifier = inspect_antseed_verifier_drift(None, &home_dir);
            let worker_key_ready = crate::colony_e2e::colony_worker_key_exists(data_dir).unwrap_or(false);
            let graph = build_antseed_action_graph(
                ctx,
                &health,
                &verifier,
                has_cache,
                worker_key_ready,
                pending,
            );
            Ok(json!({
                "domain": "antseed", "plane": "planeA_operational_health", "postureSupport": "privateCloudOnly",
                "securityProfile": eff.as_str(), "offlineSessionEnforced": ctx.offline_session_enforced,
                "egress": egress, "buyerLoopbackUrl": "http://127.0.0.1:8377/v1",
                "gatewayLoopbackUrl": "http://127.0.0.1:8379/v1",
                "x402Topup": {
                    "endpoint": crate::antseed_x402::ANTSEED_GATEWAY_TOPUP_URL,
                    "settlement": "antseed_network_relayers",
                    "facilitatorRequired": false,
                    "minUsd": 2,
                    "maxUsd": 500,
                    "raisesSpendLimits": false,
                    "idempotentRetries": true,
                    "skillUrl": "https://antseed.com/skill.md",
                },
                "health": health,
                "verifier": verifier, "pendingProposalCount": pending, "actionGraph": graph,
                "osCapabilities": { "macos": os_capability(true), "windows": os_capability(false), "linux": os_capability(false) },
                "disclosures": {
                    "plaintextBoundary": concat!(
                        "Antseed P2P buyer requests are decrypted and read by the serving peer; ",
                        "Cloak Privacy Shield scrubs secrets and PII before prompts leave your device."
                    ),
                    "colonyAttestation": concat!(
                        "Colony encrypts buyer requests end-to-end to your local model so the pool ",
                        "only routes ciphertext (runs on your Mac GPU without a hardware enclave)."
                    ),
                    "financialIsolation": concat!(
                        "Owner wallet addresses, Base USDC balances, ETH gas, stakes, ",
                        "and earnings are excluded from agent health reads."
                    )
                }
            }))
        }
        "cloak_antseed_market_search" => {
            if ctx.offline_session_enforced || eff == SecurityProfile::LocalOnly {
                return Err((403, "network_gate_blocked", concat!(
                    "Antseed market search is blocked while Local only or Offline Session is active. ",
                    "Ask the owner to change Security Profile in Cloak Settings."
                ).into()));
            }
            if eff == SecurityProfile::AnonCloud && !tor_running {
                return Err((503, "tor_required", "Antseed market search under Anon Cloud requires Tor to be running.".into()));
            }
            let query = a.str_or("query", "");
            if !query.is_empty() {
                guard_antseed_input(
                    query, ctx,
                    "Sensitive Antseed tokens or private keys are blocked from MCP search queries.",
                    "Query blocked by Cloak disclosure guard.",
                )?;
            }
            let (max_results, free_only, spare_only, sort_by) = (
                a.clamped_usize("maxResults", 20, 1, 50), a.bool_or("freeOnly", false),
                a.bool_or("spareCapacityOnly", false), a.str_or("sortBy", "cost"),
            );
            let cached = read_bounded_json::<Value>(&data_dir.join("antseed/market-cache.json"), DEFAULT_JOURNAL_MAX_BYTES)
                .map_err(|e| (500, "antseed_market_cache_error", e.to_string()))?;
            let q_lower = query.to_ascii_lowercase();
            let offer_cost = |item: &Value| {
                match (item["inputUsdPerMillion"].as_f64(), item["outputUsdPerMillion"].as_f64()) {
                    (Some(i), Some(o)) if i.is_finite() && o.is_finite() && i >= 0.0 && o >= 0.0 => {
                        (100_000.0 * i + 10_000.0 * o) / 1_000_000.0
                    }
                    _ => f64::INFINITY,
                }
            };
            let (offers, updated_at, has_cache) = if let Some(val) = cached {
                let raw = val.get("offers").or_else(|| val.get("services")).and_then(Value::as_array).cloned().unwrap_or_default();
                let mut filtered: Vec<Value> = raw.into_iter()
                    .filter(|it| !free_only || it["isFree"].as_bool() == Some(true))
                    .filter(|it| !spare_only || it["spareCapacity"].as_bool() == Some(true))
                    .filter(|it| q_lower.is_empty() || it.to_string().to_ascii_lowercase().contains(&q_lower))
                    .collect();
                filtered.sort_by(|x, y| match sort_by {
                    "reputation" => {
                        let rep = |v: &Value| v["reputationScore"].as_f64().unwrap_or(-1.0);
                        rep(y).total_cmp(&rep(x))
                    }
                    "recent" => y["lastSeenAtMs"].as_i64().unwrap_or(0).cmp(&x["lastSeenAtMs"].as_i64().unwrap_or(0)),
                    _ => offer_cost(x).total_cmp(&offer_cost(y)),
                });
                filtered.truncate(max_results);
                for it in &mut filtered {
                    let est = offer_cost(it);
                    if est.is_finite() && let Some(obj) = it.as_object_mut() {
                        obj.insert("estimatedCodingJobUsd".into(), json!((est * 1_000_000.0).round() / 1_000_000.0));
                    }
                }
                let ts = val.get("updatedAt")
                    .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())));
                (filtered, ts, true)
            } else {
                (Vec::new(), None, false)
            };
            let transport = if eff == SecurityProfile::AnonCloud || tor_running { "tor_socks5" } else { "direct_pooled_https" };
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
            let (job_f, grant_f) = (a.opt_str("jobId"), a.opt_str("grantId"));
            let jobs: Vec<Value> = journal.jobs.iter()
                .filter(|j| job_f.is_none_or(|id| j.job_id == id) && grant_f.is_none_or(|id| j.grant_id == id))
                .map(|j| json!({
                    "grantId": j.grant_id, "jobId": j.job_id,
                    "authorizedAllowanceMicroUsd": j.authorized_allowance_micro_usd,
                    "reservedMicroUsd": j.reserved_micro_usd, "observedSpentMicroUsd": j.observed_spent_micro_usd,
                    "ambiguousHeldMicroUsd": j.ambiguous_held_micro_usd,
                    "remainingAllowanceMicroUsd": j.remaining_allowance_micro_usd(),
                    "itemsCompleted": j.items_completed, "itemsRemaining": j.items_remaining,
                    "status": j.status, "updatedAt": j.updated_at,
                })).collect();
            let pending: Vec<Value> = journal.proposals.iter()
                .filter(|p| matches!(p.status.as_str(), "pending" | "stale"))
                .map(|p| json!({
                    "id": p.id, "action": p.action, "title": p.title, "destination": p.destination,
                    "status": p.status, "policyEpoch": p.policy_epoch,
                    "expiresAt": p.expires_at, "stage": p.approval_binding_v3.stage,
                })).collect();
            Ok(json!({
                "domain": "antseed", "plane": "planeB_delegated_task_allowances",
                "jobCount": jobs.len(), "jobs": jobs,
                "pendingProposalCount": pending.len(), "pendingProposals": pending,
            }))
        }
        "cloak_antseed_propose_action" => {
            let raw_action = a.req_str("action")?;
            if is_forbidden_posture_action(raw_action) {
                return Err((403, "modify_security_posture_forbidden", concat!(
                    "Agents cannot modify Cloak Security Profile, Offline Session, Tor, or Spend Policy. ",
                    "Ask the owner to change posture in Cloak Settings."
                ).into()));
            }
            let norm_action = raw_action.to_ascii_lowercase().replace('-', "_");
            if !ALLOWED_PROPOSAL_ACTIONS.contains(&norm_action.as_str()) {
                return Err((400, "unsupported_antseed_action", format!("Unsupported Antseed proposal action '{raw_action}'.")));
            }
            if ctx.offline_session_enforced || eff != SecurityProfile::PrivateCloud {
                return Err((
                    403, "network_gate_blocked",
                    "Antseed proposals require All modes (PrivateCloud) with Offline Session off.".into(),
                ));
            }
            let (Some(destination), Some(summary)) = (a.opt_str("destination"), a.opt_str("summary")) else {
                return Err((400, "invalid_params", "Fields 'destination' and 'summary' must be non-empty.".into()));
            };
            let raw_args = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !raw_args.is_object() {
                return Err((400, "invalid_params", "Field 'arguments' must be a JSON object.".into()));
            }
            guard_antseed_input(
                &format!("{destination}\n{summary}\n{raw_args}"), ctx,
                "Sensitive Antseed secrets, private pool URLs, or private keys are blocked from proposals.",
                "Proposal blocked by Cloak disclosure guard.",
            )?;
            let mut max_cost_micro_usd = a.opt_u64("maxCostMicroUsd").unwrap_or(0);
            if norm_action == "x402_topup" {
                if destination != crate::antseed_x402::ANTSEED_GATEWAY_TOPUP_URL {
                    return Err((
                        400,
                        "invalid_x402_destination",
                        format!(
                            "x402_topup destination must be {}.",
                            crate::antseed_x402::ANTSEED_GATEWAY_TOPUP_URL
                        ),
                    ));
                }
                let raw_amt = raw_args
                    .get("amountUsd")
                    .or_else(|| raw_args.get("amount_usd"))
                    .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
                    .unwrap_or_default();
                let (amt_micro, _) = crate::antseed_x402::parse_antseed_topup_usd(&raw_amt)
                    .map_err(|e| (400, "invalid_x402_amount", e))?;
                if max_cost_micro_usd == 0 {
                    max_cost_micro_usd = amt_micro;
                } else if max_cost_micro_usd < amt_micro {
                    return Err((
                        400,
                        "invalid_x402_amount",
                        "maxCostMicroUsd must be at least the requested amountUsd.".into(),
                    ));
                }
            }
            let now = Utc::now();
            let expires_at = now + Duration::minutes(PROPOSAL_TTL_MINUTES);
            let (policy_epoch, posture_hash) =
                current_policy_epoch_and_hash(data_dir, eff, ctx.offline_session_enforced, now);
            let args_sha256 = sha256_prefixed_jcs(&json!({
                "action": norm_action, "destination": destination,
                "arguments": raw_args, "maxCostMicroUsd": max_cost_micro_usd,
            })).map_err(|e| (500, "jcs_error", e.to_string()))?;
            let approval_id = Uuid::new_v4();
            let binding = mint_pending_approval_binding(ApprovalBindingDraft {
                approval_id, operation_kind: "cloak_antseed_propose_action",
                stage: approval_stage_for_antseed_action(&norm_action), destination,
                artifact_or_args_sha256: &args_sha256, max_cost_micro_usd, currency: "USDC",
                expires_at, policy_epoch, posture_hash: &posture_hash,
            });
            let proposal = AntseedAgentProposal {
                id: approval_id.to_string(), action: norm_action.clone(),
                title: format!("Antseed · {}", norm_action.replace('_', " ")),
                exact_effect: summary.to_string(), destination: destination.to_string(),
                args_sha256: args_sha256.clone(), proposed_by: mcp_caller_label(ctx).to_string(),
                status: "pending".into(), created_at: now.to_rfc3339(), expires_at: expires_at.to_rfc3339(),
                policy_epoch, posture_hash: posture_hash.clone(),
                cost_micro_usd: (max_cost_micro_usd > 0).then_some(max_cost_micro_usd),
                approval_binding_v3: binding.clone(),
            };
            let prop_to_store = proposal.clone();
            OwnerOnlyJournal::<AntseedAgentJournal>::new(journal_path)
                .read_or_reconcile(|journal| {
                    journal.schema_version = 1;
                    journal.proposals.insert(0, prop_to_store.clone());
                    journal.proposals.truncate(MAX_STORED_PROPOSALS);
                    true
                })
                .map_err(|e| (500, "antseed_journal_write_error", e.to_string()))?;
            Ok(json!({
                "status": "pendingOwnerApproval", "executed": false, "proposalId": proposal.id,
                "action": proposal.action, "destination": proposal.destination, "argsSha256": proposal.args_sha256,
                "policyEpoch": proposal.policy_epoch, "postureHash": proposal.posture_hash,
                "expiresAt": proposal.expires_at, "approvalBindingV3": binding,
                "note": concat!(
                    "Staged in Cloak Proposals Inbox. Requires explicit owner review and ",
                    "Touch ID / OS authorization before execution."
                )
            }))
        }
        _ => Err((404, "unknown_tool", format!("Unknown Antseed MCP tool '{name}'."))),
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
pub fn read_antseed_colony_ledger_readonly(data_dir: &Path) -> Result<AntseedColonyLedgerFile, String> {
    let path = data_dir.join("antseed/colony-ledger.json");
    reject_symlink_path(&path).map_err(|e| format!("Invalid Colony ledger path: {e}"))?;
    let Some(mut ledger) = read_bounded_json::<AntseedColonyLedgerFile>(&path, DEFAULT_JOURNAL_MAX_BYTES)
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
    let path = prepare_checked_subdir(data_dir, "antseed", "colony-ledger.json", "colony ledger")?;
    let store = TypedStore::<AntseedColonyLedgerFile>::new(path);
    crate::storage::with_file_lock::<AntseedColonyLedgerFile, std::io::Error>(store.path(), || {
        let mut ledger = read_antseed_colony_ledger_readonly(data_dir).unwrap_or_default();
        ledger.schema_version = 1;
        ledger.ledger_present = true;
        if let Some(st) = settlement_update { ledger.settlement = st; }
        if let Some(sess) = session_update {
            if let Some(ex) = ledger.sessions.iter_mut().find(|s| s.service == sess.service && s.pool_label == sess.pool_label) {
                *ex = sess;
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
                    date_utc: today, requests_served: requests_delta,
                    serving_minutes: serving_minutes_delta,
                    settled_micro_usd: ledger.settlement.pool_est_today_micro_usd,
                });
                ledger.daily.sort_by(|a, b| a.date_utc.cmp(&b.date_utc));
                if ledger.daily.len() > 90 { ledger.daily.drain(..ledger.daily.len() - 90); }
            }
        }
        store.save_atomic(&ledger)?;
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
    if events_delta == 0 && serving_minutes_delta == 0 { return Ok(()); }
    let clean = match provider {
        "darkbloom" => "darkbloom",
        "malibu" => "malibu",
        other => return Err(format!("Unsupported work activity provider: {other}")),
    };
    let path = prepare_checked_subdir(data_dir, clean, "activity.json", &format!("{clean} activity file"))?;
    let store = TypedStore::<WorkProviderActivityFile>::new(path);
    crate::storage::with_file_lock::<(), std::io::Error>(store.path(), || {
        let mut file = read_bounded_json::<WorkProviderActivityFile>(store.path(), DEFAULT_JOURNAL_MAX_BYTES)
            .ok().flatten().unwrap_or_default();
        file.schema_version = 1;
        file.provider = clean.to_owned();
        file.last_observed_at = Some(now.to_rfc3339());
        let today = now.format("%Y-%m-%d").to_string();
        if let Some(row) = file.daily.iter_mut().find(|d| d.date_utc == today) {
            row.events = row.events.saturating_add(events_delta);
            row.serving_minutes = row.serving_minutes.saturating_add(serving_minutes_delta);
        } else {
            file.daily.push(WorkProviderDailyActivity {
                date_utc: today, events: events_delta, serving_minutes: serving_minutes_delta,
            });
            file.daily.sort_by(|a, b| a.date_utc.cmp(&b.date_utc));
            if file.daily.len() > 90 { file.daily.drain(..file.daily.len() - 90); }
        }
        store.save_atomic(&file)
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
    let t = raw.trim();
    let b = t.as_bytes().get(..10)?;
    (b[4] == b'-' && b[7] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit))
    .then(|| t[..10].to_owned())
}

fn read_json_value_readonly(path: &Path) -> Option<Value> {
    if std::fs::symlink_metadata(path).is_err() || reject_symlink_path(path).is_err() { return None; }
    read_bounded_json::<Value>(path, DEFAULT_JOURNAL_MAX_BYTES).ok().flatten()
}

fn tally_timestamp_array(
    items: Option<&Vec<Value>>,
    keys: &[&str],
    buckets: &mut std::collections::BTreeMap<String, (u32, u32)>,
    is_colony: impl Fn(&Value) -> bool,
) {
    let Some(items) = items else { return; };
    for item in items.iter().take(512) {
        let Some(day) = keys.iter().find_map(|k| item.get(*k).and_then(Value::as_str)).and_then(extract_utc_date_key) else {
            continue;
        };
        if let Some(entry) = buckets.get_mut(&day) {
            if is_colony(item) { entry.0 = entry.0.saturating_add(1); } else { entry.1 = entry.1.saturating_add(1); }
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
    let mut buckets: std::collections::BTreeMap<String, (u32, u32)> = std::collections::BTreeMap::new();
    for offset in (0..span).rev() {
        let key = (today - Duration::days(offset as i64)).format("%Y-%m-%d").to_string();
        buckets.insert(key.clone(), (0, 0));
        ordered_keys.push(key);
    }

    if let Ok(ledger) = read_antseed_colony_ledger_readonly(data_dir) {
        let mut saw_daily = false;
        for row in &ledger.daily {
            if let Some(day) = extract_utc_date_key(&row.date_utc) && let Some(entry) = buckets.get_mut(&day) {
                let count = if row.requests_served > 0 {
                    row.requests_served
                } else {
                    u32::from(row.serving_minutes > 0 || row.settled_micro_usd > 0)
                };
                if count > 0 { entry.0 = entry.0.saturating_add(count); saw_daily = true; }
            }
        }
        if !saw_daily {
            for sess in &ledger.sessions {
                if let Some(day) = sess.updated_at.as_deref().and_then(extract_utc_date_key)
                    && let Some(entry) = buckets.get_mut(&day)
                {
                    let reqs = sess.metered_requests.saturating_add(sess.free_requests).min(u32::MAX as u64) as u32;
                    entry.0 = entry.0.saturating_add(reqs.max(1));
                }
            }
        }
    }

    if let Some(ant) = read_json_value_readonly(&data_dir.join("antseed/journal.json")) {
        tally_timestamp_array(ant["proposals"].as_array(), &["createdAt", "created_at"], &mut buckets, |v| {
            v["action"].as_str().is_some_and(|a| a.starts_with("colony_") || a.starts_with("seller_"))
        });
        tally_timestamp_array(ant["jobs"].as_array(), &["updatedAt", "updated_at"], &mut buckets, |_| false);
    }

    if let Some(pearl) = read_json_value_readonly(&data_dir.join("pearl/state.json")) {
        let receipts = pearl["recentReceipts"].as_array();
        tally_timestamp_array(receipts, &["timestamp", "createdAt"], &mut buckets, |_| false);
        if receipts.is_none_or(|r| r.is_empty())
            && let Some(day) = pearl.pointer("/dailySpend/utcDay").and_then(Value::as_str).and_then(extract_utc_date_key)
            && pearl.pointer("/dailySpend/spentMicroUsd").and_then(Value::as_u64).unwrap_or(0) > 0
            && let Some(entry) = buckets.get_mut(&day)
        {
            entry.1 = entry.1.saturating_add(1);
        }
    }

    for rel in ["darkbloom/activity.json", "malibu/activity.json"] {
        if let Some(val) = read_json_value_readonly(&data_dir.join(rel))
            && let Ok(file) = serde_json::from_value::<WorkProviderActivityFile>(val)
        {
            for row in &file.daily {
                if let Some(day) = extract_utc_date_key(&row.date_utc) && let Some(entry) = buckets.get_mut(&day) {
                    let count = if row.events > 0 { row.events } else { u32::from(row.serving_minutes > 0) };
                    entry.1 = entry.1.saturating_add(count);
                }
            }
        }
    }

    for (rel, field) in [
        ("arkhai/deals.json", Some("deals")), ("poidh/ops.json", None),
        ("imd/proposals.json", Some("proposals")), ("science/ops.json", None),
        ("malibu/journal.json", Some("proposals")),
    ] {
        let Some(val) = read_json_value_readonly(&data_dir.join(rel)) else { continue; };
        let arr = field.map_or_else(|| val.as_array(), |k| val.get(k).and_then(Value::as_array));
        tally_timestamp_array(
            arr, &["updatedAtUtc", "createdAtUtc", "updatedAt", "createdAt", "timestamp"], &mut buckets, |_| false,
        );
    }

    let max_day_events = buckets.values().map(|(a, b)| a.saturating_add(*b)).max().unwrap_or(0);
    let mut snap = WorkActivityHeatmapSnapshot {
        days: Vec::with_capacity(ordered_keys.len()), max_day_events, ..Default::default()
    };
    for key in ordered_keys {
        let (colony, other) = buckets.get(&key).copied().unwrap_or((0, 0));
        let total = colony.saturating_add(other);
        let level = if total == 0 {
            0
        } else if max_day_events <= 1 {
            4
        } else {
            1 + (((u64::from(total - 1) * 3) / u64::from(max_day_events - 1)).min(3) as u8)
        };
        if total > 0 { snap.active_days += 1; }
        snap.total_events = snap.total_events.saturating_add(total);
        snap.antseed_colony_events = snap.antseed_colony_events.saturating_add(colony);
        snap.other_work_events = snap.other_work_events.saturating_add(other);
        snap.days.push(WorkHeatmapDay { date_utc: key, antseed_colony: colony, other_work: other, total, level });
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
    let Ok(Some(journal)) = read_bounded_json::<AntseedAgentJournal>(&data_dir.join("antseed/journal.json"), DEFAULT_JOURNAL_MAX_BYTES)
    else {
        return Vec::new();
    };
    journal.proposals.into_iter().filter(|p| matches!(p.status.as_str(), "pending" | "stale")).map(|prop| {
        let expired = DateTime::parse_from_rfc3339(&prop.expires_at).ok().is_some_and(|e| e.with_timezone(&Utc) <= now);
        let epoch_drifted = policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
        let (status, stale_reason) = if expired {
            (PendingProposalStatus::Stale, Some("Proposal expired — ask the agent to stage a fresh Antseed proposal.".into()))
        } else if private_cloud_blocked {
            (PendingProposalStatus::Stale, Some("Antseed requires All modes (PrivateCloud) with Offline Session off.".into()))
        } else if prop.status == "stale" || epoch_drifted {
            (PendingProposalStatus::Stale, Some("Security posture changed after rehearsal — re-propose before approving.".into()))
        } else {
            (PendingProposalStatus::Pending, None)
        };
        PendingProposalItem {
            id: prop.id.clone(), domain_id: "antseed".into(), domain_title: "Antseed".into(),
            sphere: "localWork".into(), tab_id: "antseed".into(), target_id: Some(prop.id),
            title: if prop.title.trim().is_empty() { format!("Antseed · {}", prop.action) } else { prop.title },
            exact_effect: if prop.exact_effect.trim().is_empty() {
                format!("Execute Antseed '{}' against {}.", prop.action, prop.destination)
            } else {
                prop.exact_effect
            },
            proposed_by: if prop.proposed_by.trim().is_empty() { "Connected Agent".into() } else { prop.proposed_by },
            status, created_at: prop.created_at, cost_micro_usd: prop.cost_micro_usd, stale_reason,
        }
    }).collect()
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
