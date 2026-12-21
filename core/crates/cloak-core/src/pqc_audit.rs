//! Deterministic offline-first Post-Quantum Cryptography (PQC) auditor for Regents Cloak.
//!
//! Inspired by `https://github.com/disler/post-quantum-cryptography-migrator`
//! (MIT License, Copyright (c) 2026 IndyDevDan) and Regents Patchbay ECC/PQC guidance.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use regex::Regex;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, NamedGroup, ProtocolVersion, RootCertStore, StreamOwned};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::app_platform::{EgressTransport, evaluate_egress_policy_with_proxy};
use crate::poidh::is_private_or_loopback_host;
use crate::security_profile::SecurityProfile;
use crate::storage::reject_symlink_path;

pub const PQC_AUDIT_SCHEMA_VERSION: &str = "cloak.pqc-audit.v1";
const CATALOG_JSON: &str = include_str!("../../../../reference/pqc-audit-catalog.v1.json");
const MAX_SCAN_DEPTH: usize = 6;
const MAX_FILES_SCANNED: usize = 2_000;
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_CMD_BYTES: usize = 64 * 1024;
const MAX_FINDINGS: usize = 200;
const CMD_TIMEOUT: Duration = Duration::from_secs(4);
const TLS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum PqcAuditError {
    #[error("{0}")]
    UnsafePath(String),
    #[error("{0}")]
    InvalidTarget(String),
    #[error("{code}: {message}")]
    PolicyBlocked { code: String, message: String },
    #[error("{0}")]
    Io(String),
}

impl PqcAuditError {
    pub fn code(&self) -> &str {
        match self {
            Self::UnsafePath(_) => "unsafe_path",
            Self::InvalidTarget(_) => "invalid_target",
            Self::PolicyBlocked { code, .. } => code.as_str(),
            Self::Io(_) => "io_error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PqcStatus {
    UpgradeRecommended,
    ManualCheck,
    QuantumReady,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PqcAuditMode {
    OfflineMachine,
    OfflineRepo,
    LiveTlsProbe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqcCookbookEntry {
    pub technology: String,
    pub title: String,
    pub bucket: String,
    pub urgency: String,
    pub owner: String,
    pub summary: String,
    pub problem_algorithm: String,
    pub solution_algorithm: String,
    pub steps: Vec<String>,
    pub verify_command: String,
    pub quiet_failures: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqcFinding {
    pub id: String,
    pub technology: String,
    pub title: String,
    pub source: String,
    pub evidence: String,
    pub status: PqcStatus,
    pub urgency: String,
    pub owner: String,
    pub summary: String,
    pub verify_command: String,
    pub cookbook_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqcAuditSummary {
    pub quantum_ready: usize,
    pub upgrade_recommended: usize,
    pub manual_check: usize,
    pub not_in_use_count: usize,
    pub files_scanned: usize,
    pub symlinks_skipped: usize,
    pub bytes_sent: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqcAuditReport {
    pub schema_version: String,
    pub mode: PqcAuditMode,
    pub offline_only: bool,
    pub target_label: String,
    pub scanned_at: String,
    pub platform: String,
    pub summary: PqcAuditSummary,
    pub findings: Vec<PqcFinding>,
    pub not_in_use: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqcTlsProbeRequest {
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub security_profile: SecurityProfile,
    #[serde(default)]
    pub offline_session_enforced: bool,
    #[serde(default)]
    pub via_tor: bool,
    #[serde(default)]
    pub tor_socks_proxy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedTlsProbeTarget {
    pub host: String,
    pub port: u16,
    pub use_tor: bool,
    pub tor_socks_proxy: Option<String>,
    pub route_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqcTlsProbeResult {
    pub host: String,
    pub port: u16,
    pub status: PqcStatus,
    pub negotiated_tls_version: Option<String>,
    pub negotiated_group: Option<String>,
    pub hybrid_pq_supported: Option<bool>,
    pub route_label: String,
    pub summary: String,
    pub verify_command: String,
    pub openssl_tool: Option<String>,
    pub finding: PqcFinding,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogData {
    attribution: CatalogAttr,
    pruned_dirs: Vec<String>,
    skipped_exts: Vec<String>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    macos_openssl_paths: Vec<String>,
    wireguard_dirs: Vec<String>,
    tool_version_rules: Vec<ToolRule>,
    repo_file_rules: Vec<FileRule>,
    repo_pattern_rules: Vec<PatternRule>,
    cookbooks: Vec<PqcCookbookEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogAttr {
    inspired_by: String,
    license: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolRule {
    technology: String,
    bin: String,
    args: Vec<String>,
    #[serde(default)]
    min_pq_version: Option<(u32, u32, u32)>,
    #[serde(default)]
    min_version_manual_only: bool,
    #[serde(default)]
    ready_summary: Option<String>,
    #[serde(default)]
    upgrade_summary: Option<String>,
    #[serde(default)]
    manual_summary: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRule {
    technology: String,
    patterns: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatternRule {
    technology: String,
    #[serde(default)]
    file_names: Vec<String>,
    regex: String,
    status: PqcStatus,
    label: String,
}

enum BoundedRead {
    Bytes(Vec<u8>),
    Missing,
    Symlink,
    Unreadable,
}

fn catalog() -> &'static CatalogData {
    static CAT: OnceLock<CatalogData> = OnceLock::new();
    CAT.get_or_init(|| serde_json::from_str(CATALOG_JSON).expect("valid pqc catalog"))
}

pub fn catalog_attribution() -> (&'static str, &'static str) {
    (
        &catalog().attribution.inspired_by,
        &catalog().attribution.license,
    )
}

pub fn lookup_cookbook(tech: &str) -> Option<PqcCookbookEntry> {
    let key = tech.trim().to_ascii_lowercase();
    catalog()
        .cookbooks
        .iter()
        .find(|c| c.technology == key)
        .cloned()
}

pub fn list_cookbooks() -> Vec<PqcCookbookEntry> {
    catalog().cookbooks.clone()
}

fn compiled_patterns() -> &'static [(PatternRule, Regex)] {
    static RULES: OnceLock<Vec<(PatternRule, Regex)>> = OnceLock::new();
    RULES.get_or_init(|| {
        catalog()
            .repo_pattern_rules
            .iter()
            .filter_map(|r| Regex::new(&r.regex).ok().map(|re| (r.clone(), re)))
            .collect()
    })
}

fn make_finding(tech: &str, id: &str, src: &str, ev: &str, status: PqcStatus) -> PqcFinding {
    let cb = lookup_cookbook(tech);
    let clean_ev: String = ev
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(240)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let get = |f: fn(&PqcCookbookEntry) -> &str, fallback: &str| {
        cb.as_ref().map_or(fallback, f).to_owned()
    };
    PqcFinding {
        id: format!("{tech}:{id}"),
        technology: tech.to_owned(),
        title: get(|c| &c.title, tech),
        source: src.to_owned(),
        evidence: clean_ev,
        status,
        urgency: get(|c| &c.urgency, "prepare_soon"),
        owner: get(|c| &c.owner, "you"),
        summary: get(|c| &c.summary, "Review cryptographic settings."),
        verify_command: get(|c| &c.verify_command, ""),
        cookbook_id: tech.to_owned(),
    }
}

fn glob_match(pat: &str, name: &str) -> bool {
    match pat.split_once('*') {
        Some((a, b)) => name.starts_with(a) && name.ends_with(b) && name.len() >= a.len() + b.len(),
        None => name == pat,
    }
}

fn parse_ver(text: &str) -> Option<(u32, u32, u32)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+)\.(\d+)(?:\.(\d+))?").expect("ver"));
    let caps = re.captures(text)?;
    let a = caps.get(1)?.as_str().parse().ok()?;
    let b = caps.get(2)?.as_str().parse().ok()?;
    let c = caps
        .get(3)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    Some((a, b, c))
}

fn first_ver_line(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && l.chars().any(|c| c.is_ascii_digit()))
        .or_else(|| raw.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("")
        .to_owned()
}

fn openssl_ge_35(lower: &str) -> Option<bool> {
    parse_ver(lower.split("openssl").nth(1)?).map(|v| v >= (3, 5, 0))
}

fn extra_tool_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    dirs.extend([
        "/opt/homebrew/bin", "/opt/homebrew/sbin", "/opt/homebrew/opt/openssl@3/bin",
        "/opt/homebrew/opt/curl/bin", "/usr/local/bin", "/usr/local/sbin", "/usr/local/go/bin",
    ].map(PathBuf::from));
    #[cfg(all(unix, not(target_os = "macos")))]
    dirs.extend(["/usr/local/bin", "/usr/local/go/bin", "/snap/bin"].map(PathBuf::from));
    if let Some(home) = crate::storage::user_home_dir() {
        #[cfg(unix)]
        dirs.extend([".cargo/bin", ".local/bin", "go/bin"].map(|p| home.join(p)));
        #[cfg(target_os = "macos")]
        dirs.extend([".volta/bin", ".pyenv/shims", ".asdf/shims", ".local/share/mise/shims"].map(|p| home.join(p)));
        #[cfg(windows)]
        dirs.extend([r".cargo\bin", r"scoop\shims"].map(|p| home.join(p)));
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("ProgramFiles").filter(|p| !p.is_empty()) {
        let root = PathBuf::from(root);
        dirs.extend([
            r"Git\usr\bin", r"Git\cmd", "OpenSSH", r"OpenSSL-Win64\bin", "Tailscale",
            r"Docker\Docker\resources\bin", "nodejs", r"Go\bin",
        ].map(|p| root.join(p)));
    }
    dirs
}

fn tool_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = std::env::var_os("PATH").iter().flat_map(std::env::split_paths).collect();
    // Finder and Spotlight usually supply only the system directories.
    if cfg!(target_os = "macos") && !dirs.iter().any(|d| d == Path::new("/opt/homebrew/bin")) {
        dirs.splice(..0, extra_tool_dirs());
    } else {
        dirs.extend(extra_tool_dirs());
    }
    let mut seen = BTreeSet::new();
    dirs.retain(|dir| seen.insert(dir.clone()));
    dirs
}

fn resolve_program(program: &str) -> PathBuf {
    if program.contains(['/', '\\']) {
        return PathBuf::from(program);
    }
    for dir in tool_dirs() {
        let path = dir.join(program);
        if path.is_file() {
            return path;
        }
        #[cfg(windows)]
        if !program.to_ascii_lowercase().ends_with(".exe") {
            let exe = dir.join(format!("{program}.exe"));
            if exe.is_file() {
                return exe;
            }
        }
    }
    PathBuf::from(program)
}

fn run_cmd(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    fn read_output(pipe: impl Read) -> Vec<u8> {
        let mut buf = Vec::new();
        let _ = pipe.take(MAX_CMD_BYTES as u64).read_to_end(&mut buf);
        buf
    }

    let mut cmd = Command::new(resolve_program(program));
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;
    let oh = std::thread::spawn(move || read_output(stdout));
    let eh = std::thread::spawn(move || read_output(stderr));
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = (child.kill(), child.wait(), oh.join(), eh.join());
                return None;
            }
        }
    }
    let mut out = String::from_utf8_lossy(&oh.join().unwrap_or_default()).into_owned();
    let err = eh.join().unwrap_or_default();
    if !err.is_empty() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&String::from_utf8_lossy(&err));
    }
    Some(out)
}

pub fn classify_ssh_kex_output(ssh_g_output: &str) -> Option<PqcFinding> {
    let kex = ssh_g_output.lines().find_map(|line| {
        let mut p = line.split_whitespace();
        p.next()?
            .eq_ignore_ascii_case("kexalgorithms")
            .then(|| p.next())
            .flatten()
    })?;
    let first = kex.split(',').next()?.trim();
    if first.is_empty() {
        return None;
    }
    let low = first.to_ascii_lowercase();
    let (tech, id, ev, st) = if low.starts_with("mlkem") || low.starts_with("sntrup") {
        (
            "openssh",
            "ssh-kex",
            format!("effective SSH KexAlgorithms prefers {first}"),
            PqcStatus::QuantumReady,
        )
    } else {
        (
            "pins",
            "ssh-kex-pin",
            format!("effective SSH KexAlgorithms starts with {first} (classical)"),
            PqcStatus::UpgradeRecommended,
        )
    };
    Some(make_finding(tech, id, "machine", &ev, st))
}

pub fn classify_openssl_version(path_label: &str, ver_line: &str) -> PqcFinding {
    let low = ver_line.to_ascii_lowercase();
    let ev = format!("{path_label}: {}", ver_line.trim());
    let id: String = path_label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let st = if low.contains("libressl") || openssl_ge_35(&low) == Some(false) {
        PqcStatus::UpgradeRecommended
    } else if openssl_ge_35(&low) == Some(true) {
        PqcStatus::QuantumReady
    } else {
        PqcStatus::ManualCheck
    };
    make_finding("openssl", &id, "machine", &ev, st)
}

pub fn classify_tool_version(tech: &str, raw_line: &str) -> Option<PqcFinding> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let low = trimmed.to_ascii_lowercase();
    let ver = parse_ver(trimmed);
    let rule = catalog()
        .tool_version_rules
        .iter()
        .find(|r| r.technology == tech);
    let (st, note) = match tech {
        "nodejs" => {
            let ok = matches!(ver, Some((a, b, _)) if a > 24 || (a == 24 && b >= 5) || (a == 22 && b >= 20))
                || openssl_ge_35(&low) == Some(true);
            let s = if ok {
                PqcStatus::QuantumReady
            } else {
                PqcStatus::UpgradeRecommended
            };
            let n = rule.and_then(|r| {
                if ok {
                    r.ready_summary.as_deref()
                } else {
                    r.upgrade_summary.as_deref()
                }
            });
            (s, n)
        }
        "python" => {
            if low.contains("libressl") || openssl_ge_35(&low) == Some(false) {
                (
                    PqcStatus::UpgradeRecommended,
                    rule.and_then(|r| r.upgrade_summary.as_deref()),
                )
            } else if openssl_ge_35(&low) == Some(true) {
                (
                    PqcStatus::QuantumReady,
                    rule.and_then(|r| r.ready_summary.as_deref()),
                )
            } else {
                (PqcStatus::ManualCheck, None)
            }
        }
        "curl-git-https" => {
            if low.contains("libressl")
                || low.contains("securetransport")
                || openssl_ge_35(&low) == Some(false)
            {
                (
                    PqcStatus::UpgradeRecommended,
                    rule.and_then(|r| r.upgrade_summary.as_deref()),
                )
            } else if openssl_ge_35(&low) == Some(true) || low.contains("boringssl") {
                (
                    PqcStatus::QuantumReady,
                    rule.and_then(|r| r.ready_summary.as_deref()),
                )
            } else {
                (PqcStatus::ManualCheck, None)
            }
        }
        _ => match rule {
            Some(r) => match (r.min_pq_version, ver) {
                (Some(min_v), Some(v)) if v >= min_v => (
                    if r.min_version_manual_only {
                        PqcStatus::ManualCheck
                    } else {
                        PqcStatus::QuantumReady
                    },
                    r.ready_summary.as_deref(),
                ),
                (Some(_), Some(_)) => (PqcStatus::UpgradeRecommended, r.upgrade_summary.as_deref()),
                _ => (PqcStatus::ManualCheck, r.manual_summary.as_deref()),
            },
            None => (PqcStatus::ManualCheck, None),
        },
    };
    let mut f = make_finding(tech, "version", "machine", trimmed, st);
    if let Some(n) = note {
        f.summary = n.to_owned();
    }
    Some(f)
}

fn read_regular_bounded(path: &Path, max_bytes: u64) -> BoundedRead {
    let (file, meta) = match crate::storage::open_regular_file_no_follow(path, "audit file") {
        Ok(Some(pair)) => pair,
        Ok(None) => return BoundedRead::Missing,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && e.to_string().contains("symlink") => {
            return BoundedRead::Symlink;
        }
        Err(e) => {
            #[cfg(unix)]
            if e.raw_os_error() == Some(libc::ELOOP) {
                return BoundedRead::Symlink;
            }
            let _ = e;
            return BoundedRead::Unreadable;
        }
    };
    let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    match file.take(max_bytes).read_to_end(&mut buf) {
        Ok(_) => BoundedRead::Bytes(buf),
        Err(_) => BoundedRead::Unreadable,
    }
}

fn candidate_openssl_bins() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push = |p: PathBuf| {
        if p.is_file() && seen.insert(fs::canonicalize(&p).unwrap_or_else(|_| p.clone())) {
            out.push(p);
        }
    };
    #[cfg(target_os = "macos")]
    for p in &catalog().macos_openssl_paths {
        push(PathBuf::from(p));
    }
    for dir in tool_dirs() {
        push(dir.join("openssl"));
        #[cfg(windows)]
        push(dir.join("openssl.exe"));
    }
    out
}

fn finalize_report(
    mode: PqcAuditMode,
    target_label: String,
    mut findings: Vec<PqcFinding>,
    not_in_use: Vec<String>,
    notes: Vec<String>,
    files_scanned: usize,
    symlinks_skipped: usize,
) -> PqcAuditReport {
    let rank = |u: &str| match u {
        "fix_now" => 0u8,
        "prepare_soon" => 1,
        _ => 2,
    };
    findings.sort_by(|a, b| {
        a.status
            .cmp(&b.status)
            .then_with(|| rank(&a.urgency).cmp(&rank(&b.urgency)))
            .then_with(|| a.technology.cmp(&b.technology))
            .then_with(|| a.id.cmp(&b.id))
    });
    findings.truncate(MAX_FINDINGS);
    let mut summary = PqcAuditSummary {
        not_in_use_count: not_in_use.len(),
        files_scanned,
        symlinks_skipped,
        ..Default::default()
    };
    for f in &findings {
        match f.status {
            PqcStatus::QuantumReady => summary.quantum_ready += 1,
            PqcStatus::UpgradeRecommended => summary.upgrade_recommended += 1,
            PqcStatus::ManualCheck => summary.manual_check += 1,
        }
    }
    #[cfg(target_os = "macos")]
    let platform = format!(
        "macOS {} ({})",
        run_cmd("sw_vers", &["-productVersion"], CMD_TIMEOUT)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_owned()),
        std::env::consts::ARCH
    );
    #[cfg(not(target_os = "macos"))]
    let platform = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);
    PqcAuditReport {
        schema_version: PQC_AUDIT_SCHEMA_VERSION.to_owned(),
        mode,
        offline_only: true,
        target_label,
        scanned_at: Utc::now().to_rfc3339(),
        platform,
        summary,
        findings,
        not_in_use,
        notes,
    }
}

/// Strictly offline, read-only PQC audit of this machine (0 bytes sent).
pub fn scan_machine() -> PqcAuditReport {
    let mut findings = Vec::new();
    let mut not_in_use = Vec::new();
    let notes = vec![
        "Offline local audit — 0 bytes sent and no files or keys modified.".to_owned(),
        "Live website checks stay opt-in and off in Local-only and Offline Session.".to_owned(),
    ];
    for r in &catalog().tool_version_rules {
        if r.technology == "os-defaults" && !cfg!(target_os = "macos") {
            continue;
        }
        let args: Vec<&str> = r.args.iter().map(String::as_str).collect();
        if let Some(out) = run_cmd(&r.bin, &args, CMD_TIMEOUT) {
            let line = first_ver_line(&out);
            if !line.is_empty() {
                let ev = match r.technology.as_str() {
                    "os-defaults" => format!("macOS {line}"),
                    "nodejs" | "python" => line,
                    _ => format!("{}: {line}", r.bin),
                };
                findings.extend(classify_tool_version(&r.technology, &ev));
            }
            if r.technology == "openssh" {
                let ssh_g = run_cmd("ssh", &["-G", "pqc-audit.invalid"], CMD_TIMEOUT);
                findings.extend(ssh_g.and_then(|s| classify_ssh_kex_output(&s)));
            }
        } else {
            not_in_use.push(format!("{} ({} not found)", r.technology, r.bin));
        }
    }
    let extra_cfgs: Vec<(PathBuf, &str)> = if cfg!(target_os = "macos") {
        vec![
            (
                PathBuf::from("/private/etc/ssh/ssh_config"),
                "/etc/ssh/ssh_config",
            ),
            (
                PathBuf::from("/private/etc/ssh/crypto/apple.conf"),
                "/etc/ssh/crypto/apple.conf",
            ),
        ]
    } else if cfg!(unix) {
        vec![(PathBuf::from("/etc/ssh/ssh_config"), "/etc/ssh/ssh_config")]
    } else {
        Vec::new()
    };
    let ssh_cfgs: Vec<(PathBuf, &str)> = crate::storage::user_home_dir()
        .map(|h| (h.join(".ssh").join("config"), "~/.ssh/config"))
        .into_iter()
        .chain(extra_cfgs)
        .collect();
    for (p, label) in ssh_cfgs {
        if let BoundedRead::Bytes(bytes) = read_regular_bounded(&p, 64 * 1024) {
            let lns: Vec<String> = String::from_utf8_lossy(&bytes)
                .lines()
                .enumerate()
                .filter_map(|(i, l)| {
                    let t = l.trim_start();
                    let head = t.split_whitespace().next()?;
                    (!t.starts_with('#') && head.eq_ignore_ascii_case("kexalgorithms"))
                        .then(|| (i + 1).to_string())
                })
                .take(3)
                .collect();
            if !lns.is_empty() {
                let id: String = label
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                let ev = format!("KexAlgorithms in {label} line {}", lns.join(","));
                findings.push(make_finding(
                    "pins",
                    &format!("ssh-{id}"),
                    "machine",
                    &ev,
                    PqcStatus::ManualCheck,
                ));
            }
        }
    }
    let ssl_bins = candidate_openssl_bins();
    if ssl_bins.is_empty() {
        not_in_use.push("openssl (not found)".to_owned());
    } else {
        for bin in ssl_bins.into_iter().take(4) {
            let label = bin.to_string_lossy().into_owned();
            if let Some(out) = run_cmd(&label, &["version"], CMD_TIMEOUT) {
                let line = first_ver_line(&out);
                if !line.is_empty() {
                    findings.push(classify_openssl_version(&label, &line));
                }
            }
        }
    }
    if let Some(dir) = catalog()
        .wireguard_dirs
        .iter()
        .find(|d| fs::symlink_metadata(d).is_ok_and(|m| m.file_type().is_dir()))
    {
        let ev = format!("WireGuard dir at {dir} (files never read)");
        findings.push(make_finding(
            "wireguard",
            "wg-dir",
            "machine",
            &ev,
            PqcStatus::ManualCheck,
        ));
    }
    #[cfg(target_os = "macos")]
    if !findings.iter().any(|f| f.technology == "tailscale") {
        let app_bin = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
        if Path::new(app_bin).is_file() {
            if let Some(out) = run_cmd(app_bin, &["version"], CMD_TIMEOUT) {
                let ev = format!("Tailscale.app {}", first_ver_line(&out));
                findings.extend(classify_tool_version("tailscale", &ev));
            }
        }
    }
    finalize_report(
        PqcAuditMode::OfflineMachine,
        if cfg!(target_os = "macos") { "This Mac" } else { "This Device" }.to_owned(),
        findings,
        not_in_use,
        notes,
        0,
        0,
    )
}

fn inspect_cargo_toml(rel: &str, text: &str, out: &mut Vec<PqcFinding>) {
    let low = text.to_ascii_lowercase();
    if !low.contains("rustls") {
        return;
    }
    let src = format!("repo:{rel}");
    let aws = low.contains("aws-lc-rs") || low.contains("aws_lc_rs");
    let ring = low.contains("\"ring\"") || low.contains("ring =");
    if aws && !ring {
        let ev = format!("{rel}: rustls with aws-lc-rs");
        out.push(make_finding(
            "rust",
            &format!("cargo-pq:{rel}"),
            &src,
            &ev,
            PqcStatus::QuantumReady,
        ));
    } else if ring {
        let ev = format!("{rel}: rustls with classical ring");
        out.push(make_finding(
            "rust",
            &format!("cargo-ring:{rel}"),
            &src,
            &ev,
            PqcStatus::UpgradeRecommended,
        ));
    }
}

/// Strictly offline, symlink-refusing, bounded PQC audit over a local project directory.
pub fn scan_repo(root: &Path) -> Result<PqcAuditReport, PqcAuditError> {
    reject_symlink_path(root).map_err(|e| PqcAuditError::UnsafePath(e.to_string()))?;
    let meta = fs::symlink_metadata(root).map_err(|e| PqcAuditError::UnsafePath(e.to_string()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(PqcAuditError::UnsafePath(
            "Path must be a real directory (symlinks refused).".to_owned(),
        ));
    }
    let cat = catalog();
    let pats = compiled_patterns();
    let mut findings = Vec::new();
    let mut notes = vec![
        "Offline folder scan — 0 bytes sent, symlinks refused, file contents never printed."
            .to_owned(),
    ];
    let mut file_hits: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut pat_hits: BTreeMap<(String, usize), Vec<String>> = BTreeMap::new();
    let (mut files_scanned, mut symlinks_skipped, mut truncated) = (0usize, 0usize, false);
    let mut stack = vec![(root.to_path_buf(), 0usize)];

    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut sorted: Vec<_> = entries.filter_map(Result::ok).collect();
        sorted.sort_by_key(|e| e.file_name());
        for entry in sorted {
            if files_scanned >= MAX_FILES_SCANNED {
                truncated = true;
                break;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                symlinks_skipped += 1;
                continue;
            }
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy();
            let full = entry.path();
            if ft.is_dir() {
                if depth < MAX_SCAN_DEPTH && !cat.pruned_dirs.iter().any(|d| d == name.as_ref()) {
                    stack.push((full, depth + 1));
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let rel = full
                .strip_prefix(root)
                .unwrap_or(&full)
                .to_string_lossy()
                .replace('\\', "/");
            for r in &cat.repo_file_rules {
                if r.patterns.iter().any(|p| glob_match(p, &name)) {
                    let list = file_hits.entry(r.technology.clone()).or_default();
                    if list.len() < 3 {
                        list.push(rel.clone());
                    }
                }
            }
            let low = name.to_ascii_lowercase();
            let ext_skip = Path::new(&low)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| cat.skipped_exts.iter().any(|s| s == e));
            if low.ends_with(".min.js") || low.ends_with(".min.css") || ext_skip {
                continue;
            }
            let bytes = match read_regular_bounded(&full, MAX_FILE_BYTES) {
                BoundedRead::Bytes(b) => b,
                BoundedRead::Symlink => {
                    symlinks_skipped += 1;
                    continue;
                }
                BoundedRead::Missing | BoundedRead::Unreadable => continue,
            };
            files_scanned += 1;
            if bytes.iter().take(4096).any(|&b| b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            if name == "Cargo.toml" {
                inspect_cargo_toml(&rel, &text, &mut findings);
            }
            for (idx, (rule, re)) in pats.iter().enumerate() {
                if !rule.file_names.is_empty()
                    && !rule.file_names.iter().any(|p| glob_match(p, &name))
                {
                    continue;
                }
                let key = (rule.technology.clone(), idx);
                if pat_hits.get(&key).is_none_or(|v| v.len() < 3) {
                    if let Some((ln, _)) = text.lines().enumerate().find(|(_, l)| re.is_match(l)) {
                        pat_hits
                            .entry(key)
                            .or_default()
                            .push(format!("{rel}:{}", ln + 1));
                    }
                }
            }
        }
        if truncated {
            break;
        }
    }

    let label = root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("folder")
        .to_owned();
    let repo_src = format!("repo:{label}");
    for ((tech, idx), locs) in pat_hits {
        let r = &pats[idx].0;
        let ev = format!("{} at {}", r.label, locs.join(", "));
        findings.push(make_finding(
            &tech,
            &format!("pat-{idx}"),
            &repo_src,
            &ev,
            r.status,
        ));
    }
    for (tech, files) in file_hits {
        if !findings.iter().any(|f| f.technology == tech) {
            let ev = format!("detected {}", files.join(", "));
            findings.push(make_finding(
                &tech,
                "manifest",
                &repo_src,
                &ev,
                PqcStatus::ManualCheck,
            ));
        }
    }
    if symlinks_skipped > 0 {
        notes.push(format!(
            "Skipped {symlinks_skipped} symlink(s) (O_NOFOLLOW enforced)."
        ));
    }
    if truncated {
        notes.push(format!("Stopped after scanning {MAX_FILES_SCANNED} files."));
    }
    Ok(finalize_report(
        PqcAuditMode::OfflineRepo,
        label,
        findings,
        Vec::new(),
        notes,
        files_scanned,
        symlinks_skipped,
    ))
}

/// Check network policy, Tor routing and the public domain before a live TLS probe.
pub fn evaluate_tls_probe_gate(
    req: &PqcTlsProbeRequest,
) -> Result<ValidatedTlsProbeTarget, PqcAuditError> {
    let dec = evaluate_egress_policy_with_proxy(
        req.security_profile,
        req.offline_session_enforced,
        req.via_tor,
        req.tor_socks_proxy.as_deref(),
        EgressTransport::HttpsTorCapable,
    );
    if !dec.allowed {
        return Err(PqcAuditError::PolicyBlocked {
            code: dec.code,
            message: dec
                .reason
                .unwrap_or_else(|| "Live TLS probes are disabled by Security Profile.".to_owned()),
        });
    }
    let port = req.port.unwrap_or(443);
    let host = req.host.trim().to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let bad = port == 0
        || host.is_empty()
        || host.len() > 253
        || host.starts_with(['-', '.'])
        || host.ends_with('.')
        || host.contains("..")
        || !host.contains('.')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        || host.parse::<IpAddr>().is_ok()
        || is_private_or_loopback_host(&host)
        || labels
            .iter()
            .any(|l| l.is_empty() || l.len() > 63 || l.starts_with('-') || l.ends_with('-'))
        || labels
            .last()
            .is_some_and(|tld| tld.chars().all(|c| c.is_ascii_digit()));
    if bad {
        return Err(PqcAuditError::InvalidTarget(
            "Enter a plain public domain (private, loopback, IP literal, and flag inputs are blocked)."
                .to_owned(),
        ));
    }
    Ok(ValidatedTlsProbeTarget {
        host,
        port,
        use_tor: dec.use_tor,
        tor_socks_proxy: dec.use_tor.then(|| req.tor_socks_proxy.clone()).flatten(),
        route_label: if dec.use_tor { "Tor" } else { "Direct HTTPS" }.to_owned(),
    })
}

pub fn parse_tls_probe_outputs(
    host: &str,
    port: u16,
    route_label: &str,
    openssl_tool: &str,
    control_out: &str,
    pq_only_out: &str,
    mixed_out: &str,
) -> PqcTlsProbeResult {
    let verify = format!(
        concat!(
            "openssl s_client -connect {host}:{port} -servername {host} ",
            "-tls1_3 -groups X25519MLKEM768 </dev/null 2>&1 ",
            "| grep -E 'New, |Negotiated TLS1.3 group|alert'"
        ),
        host = host,
        port = port,
    );
    let grp = |out: &str| {
        out.lines().find_map(|l| {
            let g = l.split_once("Negotiated TLS1.3 group:")?.1.trim();
            (!g.is_empty() && g != "<NULL>" && !g.eq_ignore_ascii_case("none"))
                .then(|| g.to_owned())
        })
    };
    let tls_ver = control_out.lines().find_map(|l| {
        let v = l.trim().strip_prefix("New,")?.split(',').next()?.trim();
        (!v.is_empty() && v != "(NONE)").then(|| v.to_owned())
    });
    let (pq_g, mix_g) = (grp(pq_only_out), grp(mixed_out));
    let rejected = pq_only_out
        .to_ascii_lowercase()
        .contains("handshake failure")
        || pq_only_out.contains("group: <NULL>")
        || pq_only_out.contains("group NID: 0");
    let is_pq = |g: &Option<String>| {
        g.as_deref()
            .is_some_and(|x| x.eq_ignore_ascii_case("X25519MLKEM768"))
    };
    let (status, hybrid_pq_supported, negotiated_group, summary) = if tls_ver.is_none() {
        let msg = format!("Baseline TLS handshake failed for {host}:{port} ({route_label}).");
        (PqcStatus::ManualCheck, None, None, msg)
    } else if is_pq(&pq_g) && is_pq(&mix_g) {
        let msg =
            format!("{host}:{port} negotiated TLS 1.3 hybrid X25519MLKEM768 ({route_label}).");
        (
            PqcStatus::QuantumReady,
            Some(true),
            Some("X25519MLKEM768".to_owned()),
            msg,
        )
    } else if tls_ver.as_deref().is_some_and(|v| v.contains("1.2")) {
        let msg =
            format!("{host}:{port} negotiated TLS 1.2 only — hybrid ML-KEM requires TLS 1.3.");
        (PqcStatus::UpgradeRecommended, Some(false), None, msg)
    } else if rejected || mix_g.is_some() {
        let g = mix_g.or(pq_g);
        let msg = format!(
            "{host}:{port} negotiated classical {} instead of X25519MLKEM768.",
            g.as_deref().unwrap_or("key exchange")
        );
        (PqcStatus::UpgradeRecommended, Some(false), g, msg)
    } else {
        let msg = format!("TLS probe to {host}:{port} was inconclusive; verify with OpenSSL 3.5+.");
        (PqcStatus::ManualCheck, None, mix_g.or(pq_g), msg)
    };
    let ev = format!(
        "{host}:{port} ({route_label}): {} / {}",
        tls_ver.as_deref().unwrap_or("no handshake"),
        negotiated_group.as_deref().unwrap_or("no hybrid group")
    );
    let mut finding = make_finding(
        "tls-endpoint",
        &format!("tls-{host}-{port}"),
        &format!("tls:{host}:{port}"),
        &ev,
        status,
    );
    finding.summary = summary.clone();
    finding.verify_command = verify.clone();
    PqcTlsProbeResult {
        host: host.to_owned(),
        port,
        status,
        negotiated_tls_version: tls_ver,
        negotiated_group,
        hybrid_pq_supported,
        route_label: route_label.to_owned(),
        summary,
        verify_command: verify,
        openssl_tool: Some(openssl_tool.to_owned()),
        finding,
    }
}

fn socks5_handshake(s: &mut (impl Read + Write), host: &str, port: u16) -> io::Result<()> {
    let hb = host.as_bytes();
    s.write_all(&[0x05, 0x01, 0x00])?;
    let mut g = [0u8; 2];
    s.read_exact(&mut g)?;
    if g != [0x05, 0x00] || hb.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SOCKS5 rejected",
        ));
    }
    let mut req = Vec::with_capacity(7 + hb.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, hb.len() as u8]);
    req.extend_from_slice(hb);
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req)?;
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr)?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 {}", hdr[1]),
        ));
    }
    let skip = match hdr[3] {
        0x01 => 6,
        0x04 => 18,
        0x03 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n)?;
            usize::from(n[0]) + 2
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad atyp")),
    };
    s.read_exact(&mut vec![0u8; skip])
}

fn probe_config(roots: Arc<RootCertStore>, hybrid: bool) -> Result<Arc<ClientConfig>, PqcAuditError> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if !hybrid {
        provider.kx_groups.retain(|g| {
            matches!(g.name(), NamedGroup::X25519 | NamedGroup::secp256r1 | NamedGroup::secp384r1)
        });
    } else if let Some(pos) = provider.kx_groups.iter().position(|g| g.name() == NamedGroup::X25519MLKEM768) {
        let pq = provider.kx_groups.remove(pos);
        provider.kx_groups.insert(0, pq);
    }
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| PqcAuditError::Io(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

fn format_named_group(group: NamedGroup) -> String {
    match group {
        NamedGroup::secp256r1MLKEM768 => "SecP256r1MLKEM768".to_owned(),
        other => format!("{other:?}"),
    }
}

type TlsHandshake = Result<(Option<ProtocolVersion>, Option<String>), String>;

fn tls_handshake<S: Read + Write>(stream: S, host: &str, cfg: Arc<ClientConfig>) -> TlsHandshake {
    let name = ServerName::try_from(host.to_owned()).map_err(|e| e.to_string())?;
    let conn = ClientConnection::new(cfg, name).map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, stream);
    while tls.conn.is_handshaking() {
        match tls.conn.complete_io(&mut tls.sock) {
            Ok((0, 0)) => return Err("connection closed during TLS handshake".to_owned()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    let proto = tls.conn.protocol_version();
    let group = tls.conn.negotiated_key_exchange_group().map(|g| format_named_group(g.name()));
    tls.conn.send_close_notify();
    let _ = tls.conn.complete_io(&mut tls.sock);
    Ok((proto, group))
}

// Only a TLS handshake error warrants a classical control, never a routing or connection error.
fn probe_once(
    target: &ValidatedTlsProbeTarget,
    addrs: &[SocketAddr],
    cfg: Arc<ClientConfig>,
) -> Result<TlsHandshake, PqcAuditError> {
    let io_err = |e: io::Error| PqcAuditError::Io(e.to_string());
    let mut stream = if target.use_tor {
        let proxy = target.tor_socks_proxy.as_deref().ok_or_else(|| PqcAuditError::PolicyBlocked {
            code: "tor_not_running".to_owned(),
            message: "Start Tor before checking a live website.".to_owned(),
        })?.trim();
        if proxy.starts_with("unix:") || proxy.starts_with('/') {
            #[cfg(unix)]
            {
                let sock = proxy.strip_prefix("unix:").unwrap_or(proxy);
                reject_symlink_path(Path::new(sock)).map_err(|e| PqcAuditError::UnsafePath(e.to_string()))?;
                let mut stream = std::os::unix::net::UnixStream::connect(sock).map_err(io_err)?;
                stream.set_read_timeout(Some(TLS_TIMEOUT)).map_err(io_err)?;
                stream.set_write_timeout(Some(TLS_TIMEOUT)).map_err(io_err)?;
                socks5_handshake(&mut stream, &target.host, target.port).map_err(io_err)?;
                return Ok(tls_handshake(stream, &target.host, cfg));
            }
            #[cfg(not(unix))]
            return Err(PqcAuditError::InvalidTarget("Unix Tor sockets unsupported on this OS.".to_owned()));
        }
        let url = reqwest::Url::parse(proxy)
            .map_err(|_| PqcAuditError::InvalidTarget("Invalid Tor SOCKS5 URL.".to_owned()))?;
        let ip = match url.host_str() {
            Some("127.0.0.1") => IpAddr::from([127, 0, 0, 1]),
            Some("::1" | "[::1]") => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            _ => return Err(PqcAuditError::InvalidTarget("Use a loopback address for Tor.".to_owned())),
        };
        let addr = SocketAddr::new(ip, url.port().unwrap_or(9050));
        TcpStream::connect_timeout(&addr, Duration::from_secs(4)).map_err(io_err)?
    } else {
        addrs.iter()
            .take(4)
            .find_map(|addr| TcpStream::connect_timeout(addr, TLS_TIMEOUT).ok())
            .ok_or_else(|| PqcAuditError::Io(format!("Could not connect to {}:{}.", target.host, target.port)))?
    };
    stream.set_read_timeout(Some(TLS_TIMEOUT)).map_err(io_err)?;
    stream.set_write_timeout(Some(TLS_TIMEOUT)).map_err(io_err)?;
    if target.use_tor {
        socks5_handshake(&mut stream, &target.host, target.port).map_err(io_err)?;
    }
    let result = tls_handshake(&mut stream, &target.host, cfg);
    let _ = stream.shutdown(Shutdown::Write);
    Ok(result)
}

fn verify_cmd(host: &str, port: u16) -> String {
    if port == 443 {
        format!("cloak pqc probe {host}")
    } else {
        format!("cloak pqc probe {host} --port {port}")
    }
}

/// Check the negotiated key exchange without sending any application data.
pub fn probe_tls_endpoint(req: &PqcTlsProbeRequest) -> Result<PqcTlsProbeResult, PqcAuditError> {
    let target = evaluate_tls_probe_gate(req)?;
    let (host, port, route_label) = (&target.host, target.port, &target.route_label);
    // Pin all direct connections to one validated DNS answer. Tor resolves the name remotely.
    let mut addrs = Vec::<SocketAddr>::new();
    if !target.use_tor {
        let resolved = (host.as_str(), port).to_socket_addrs().map_err(|e| PqcAuditError::Io(e.to_string()))?;
        addrs.extend(resolved);
        if addrs.is_empty() || addrs.iter().any(|a| is_private_or_loopback_host(&a.ip().to_string())) {
            return Err(PqcAuditError::InvalidTarget(
                "Domain resolved to an empty, private, or loopback IP (blocked).".to_owned(),
            ));
        }
    }
    let roots = Arc::new(RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()));
    let hybrid = probe_config(roots.clone(), true)?;
    let (proto, group, hybrid_error) = match probe_once(&target, &addrs, hybrid)? {
        Ok((proto, group)) => (proto, group, None),
        Err(err) => match probe_once(&target, &addrs, probe_config(roots, false)?) {
            Ok(Ok((proto, group))) => (proto, group, Some(err)),
            Ok(Err(_)) | Err(PqcAuditError::Io(_)) => (None, None, Some(err)),
            Err(e) => return Err(e),
        },
    };
    let version = proto.map(|v| match v {
        ProtocolVersion::TLSv1_3 => "TLSv1.3".to_owned(),
        ProtocolVersion::TLSv1_2 => "TLSv1.2".to_owned(),
        other => format!("{other:?}"),
    });
    let (supported, summary) = match (hybrid_error, proto, group.as_deref()) {
        (Some(err), None, _) => {
            let err: String = err.chars().filter(|c| !c.is_control()).take(240).collect();
            (None, format!("TLS handshake failed for {host}:{port} ({route_label}): {err}"))
        }
        (Some(_), Some(_), g) => {
            let proto_label = version.as_deref().unwrap_or("TLS");
            let group_label = g.unwrap_or("unknown group");
            let msg = format!(
                "{host}:{port} rejected the hybrid X25519MLKEM768 ClientHello \
                 and succeeded only with classical {proto_label} ({group_label})."
            );
            (Some(false), msg)
        }
        (None, Some(ProtocolVersion::TLSv1_3), Some(g)) if g.contains("MLKEM") => {
            (Some(true), format!("{host}:{port} negotiated TLS 1.3 hybrid {g} ({route_label})."))
        }
        (None, Some(ProtocolVersion::TLSv1_2), _) => {
            (Some(false), format!("{host}:{port} negotiated TLS 1.2 only — hybrid ML-KEM requires TLS 1.3."))
        }
        (None, Some(ProtocolVersion::TLSv1_3), Some(g)) => {
            (Some(false), format!("{host}:{port} negotiated classical {g} instead of X25519MLKEM768."))
        }
        _ => (None, format!("TLS probe to {host}:{port} was inconclusive.")),
    };
    let status = match supported {
        Some(true) => PqcStatus::QuantumReady,
        Some(false) => PqcStatus::UpgradeRecommended,
        None => PqcStatus::ManualCheck,
    };
    let verify_command = verify_cmd(host, port);
    let id = format!("tls-{host}-{port}");
    let source = format!("tls:{host}:{port}");
    let mut finding = make_finding("tls-endpoint", &id, &source, &summary, status);
    finding.summary = summary.clone();
    finding.verify_command = verify_command.clone();
    Ok(PqcTlsProbeResult {
        host: target.host,
        port,
        status,
        negotiated_tls_version: version,
        negotiated_group: group,
        hybrid_pq_supported: supported,
        route_label: target.route_label,
        summary,
        verify_command,
        openssl_tool: Some("built-in rustls (aws-lc-rs)".to_owned()),
        finding,
    })
}
