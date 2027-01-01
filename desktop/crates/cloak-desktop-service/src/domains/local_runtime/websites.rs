//! Offline website importer backend: 3-OS `cloak-web` helper discovery & integrity verification,
//! IPv4/IPv6 + DNS SSRF validation, bounded off-UI capture, owner-only `websites/` library
//! storage, SQLite FTS5 RAG indexing (`websites/index.sqlite3`), offline search, and
//! cleanup-first snapshot deletion.

use crate::domains::host_fs_ops::is_regular_non_symlink;
use chrono::{SecondsFormat, Utc};
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::sidecar_integrity::verify_sidecar_before_spawn;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    spawn_managed_child, with_file_lock, write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv6Addr, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

const MAX_WEBSITE_LIBRARY_BYTES: u64 = 8 << 20;
const MAX_WEBSITE_PAGES_BYTES: u64 = 16 << 20;
const MAX_WEBSITE_STDOUT_BYTES: usize = 16 << 20;
const MAX_WEBSITE_STDERR_BYTES: usize = 256 << 10;
const WEBSITE_IMPORT_TIMEOUT: Duration = Duration::from_secs(60);
const HELPER_MISSING_MSG: &str =
    "Offline website capture helper (cloak-web) is not installed in this build.";
const SSRF_BLOCKED_MSG: &str = "Local and private network addresses cannot be imported.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedWebsiteUrl {
    pub normalized: String,
    pub host: String,
    pub port: u16,
    pub is_ip_literal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsitePageRecord {
    pub url: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsitePreviewRecord {
    pub pages: Vec<WebsitePageRecord>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWebsiteEntry {
    pub id: String,
    pub url: String,
    pub title: String,
    pub page_count: usize,
    pub saved_at: String,
    #[serde(default)]
    pub indexed: bool,
    #[serde(default)]
    pub rag_folder_id: Option<String>,
    #[serde(default)]
    pub index_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebsiteSearchMatch {
    pub record_id: String,
    pub site_title: String,
    pub site_url: String,
    pub page_ix: usize,
    pub citation: String,
    pub snippet: String,
}

fn web_bin_name() -> String {
    cloak_platform::PlatformCapabilities::current().executable_name("cloak-web")
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    if cloak_core::is_non_public_ip(ip) {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => matches!(v4.octets(), [192, 88, 99, _]),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0x2001 && ((s[1] == 2 && s[2] == 0) || (0x0010..=0x002f).contains(&s[1]))
        }
    }
}

/// Validates an http(s) URL for `cloak-web` import, rejecting credentials and all SSRF targets.
pub fn parse_website_import_url(raw: &str) -> Result<ParsedWebsiteUrl, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Enter a full http:// or https:// website address without spaces.".into());
    }
    let (scheme_raw, rest) = trimmed
        .split_once("://")
        .ok_or("Enter a full http:// or https:// website address.")?;
    let scheme = scheme_raw.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80u16,
        "https" => 443u16,
        _ => return Err("Use an http or https website address without login details.".into()),
    };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let bad = || "Enter a valid http:// or https:// website address.".to_owned();
    if auth.is_empty() || auth.contains('\\') {
        return Err(bad());
    }
    if auth.contains('@') {
        return Err("Use an http or https website address without login details.".into());
    }
    let (host_raw, port_raw, bracketed) = if let Some(after) = auth.strip_prefix('[') {
        let (inside, tail) = after.split_once(']').ok_or_else(bad)?;
        let port = match tail {
            "" => None,
            t if t.starts_with(':') => Some(&t[1..]),
            _ => return Err(bad()),
        };
        (inside, port, true)
    } else if let Some((h, p)) = auth.rsplit_once(':') {
        if h.contains(':') {
            return Err(bad());
        }
        (h, Some(p), false)
    } else {
        (auth, None, false)
    };
    let port = match port_raw {
        None => default_port,
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or("Website URL contains an invalid port number.")?,
    };
    let host = host_raw.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err("Enter a full http:// or https:// website address.".into());
    }
    let is_ip_literal = if bracketed {
        let v6 = host
            .parse::<Ipv6Addr>()
            .map_err(|_| "Website URL contains an invalid IPv6 address.")?;
        if is_blocked_ip(IpAddr::V6(v6)) {
            return Err(SSRF_BLOCKED_MSG.into());
        }
        true
    } else if let Ok(ip) = host.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(SSRF_BLOCKED_MSG.into());
        }
        true
    } else {
        let bad_sfx = host == "localhost"
            || [".localhost", ".local", ".internal", ".home.arpa"]
                .iter()
                .any(|s| host.ends_with(s));
        let last = host.rsplit('.').next().unwrap_or("");
        let numeric = !last.is_empty()
            && (last.chars().all(|c| c.is_ascii_digit())
                || last.starts_with("0x")
                || last.starts_with("0X"));
        if bad_sfx || !host.contains('.') || numeric {
            return Err(SSRF_BLOCKED_MSG.into());
        }
        if host.split('.').any(|l| {
            l.is_empty()
                || l.len() > 63
                || l.starts_with('-')
                || l.ends_with('-')
                || !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        }) {
            return Err("Website URL contains an invalid hostname.".into());
        }
        false
    };
    Ok(ParsedWebsiteUrl {
        normalized: format!("{scheme}://{rest}"),
        host,
        port,
        is_ip_literal,
    })
}

fn check_dns_ssrf_safe(parsed: &ParsedWebsiteUrl) -> Result<(), String> {
    if parsed.is_ip_literal {
        return Ok(());
    }
    let (host, port) = (parsed.host.clone(), parsed.port);
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::spawn(move || {
        let _ = tx.send(
            (host.as_str(), port)
                .to_socket_addrs()
                .map(|i| i.collect::<Vec<_>>()),
        );
    });
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(addrs)) if !addrs.is_empty() => {
            if addrs.iter().any(|a| is_blocked_ip(a.ip())) {
                return Err(SSRF_BLOCKED_MSG.into());
            }
            Ok(())
        }
        _ => Err(
            "Cloak could not verify the website address. Check the address and try again.".into(),
        ),
    }
}

fn bundled_cloak_web_candidates() -> Vec<PathBuf> {
    let exe = std::env::current_exe().ok();
    let Some(exe_dir) = exe.as_deref().and_then(Path::parent) else {
        return Vec::new();
    };
    let web_bin = web_bin_name();
    let mut cands = vec![exe_dir.join("web-tools").join(&web_bin)];
    if let Some(p) = exe_dir.parent() {
        for rel in [
            "Resources/web-tools",
            "Helpers/web-tools",
            "Helpers",
            "lib/regents-cloak/web-tools",
            "lib/Regents Cloak/web-tools",
        ] {
            cands.push(p.join(rel).join(&web_bin));
        }
    }
    cands
}

/// Locates `cloak-web` across macOS (`Contents/Resources/web-tools/`), Windows
/// (`$INSTDIR/web-tools/`), and Linux (`usr/lib/regents-cloak/web-tools/`).
pub fn find_cloak_web_helper(data_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = cloak_core::env_override_binary("CLOAK_WEB_HELPER_BIN") {
        return is_regular_non_symlink(&p).then_some(p);
    }
    let bundled = bundled_cloak_web_candidates()
        .into_iter()
        .find(|p| is_regular_non_symlink(p));
    if bundled.is_some() || !cfg!(debug_assertions) {
        return bundled;
    }
    let web_bin = web_bin_name();
    let data_cand = data_dir.join("web-tools").join(&web_bin);
    if is_regular_non_symlink(&data_cand) {
        return Some(data_cand);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|d| d.join(&web_bin))
        .find(|c| is_regular_non_symlink(c))
}

fn verify_bundled_web_tools(helper: &Path) -> Result<(), String> {
    if !is_regular_non_symlink(helper) {
        return Err("Website capture helper must be a regular, non-symlink file.".to_owned());
    }
    verify_sidecar_before_spawn(helper)
        .map_err(|e| format!("Website capture helper integrity check failed: {e}"))?;
    let fc_name =
        cloak_platform::PlatformCapabilities::current().executable_name("firecrawl-local");
    let fc = helper
        .parent()
        .map(|d| d.join(fc_name))
        .ok_or("Website capture helper has no parent directory.")?;
    if !is_regular_non_symlink(&fc) {
        return Err("Bundled firecrawl-local helper is missing or not a regular file.".to_owned());
    }
    verify_sidecar_before_spawn(&fc)
        .map_err(|e| format!("Bundled firecrawl-local integrity check failed: {e}"))
}

fn build_cloak_web_command(helper: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(helper);
    cmd.args(args);
    #[cfg(target_os = "linux")]
    {
        let caps = cloak_core::probe_linux_sandbox_capabilities();
        if caps.bwrap_path.is_some() && caps.unprivileged_userns_allowed != Some(false) {
            let dir = helper.parent().unwrap_or(Path::new("/")).to_path_buf();
            let mut pol =
                cloak_core::LinuxSandboxPolicy::local_inference_worker(dir.clone(), dir, None);
            pol.read_only_paths.clear();
            if Path::new("/run/systemd/resolve").is_dir() {
                pol.read_only_paths
                    .push(PathBuf::from("/run/systemd/resolve"));
            }
            if let Ok(wrapped) = cloak_core::wrap_command_with_bwrap(&pol, helper, args) {
                cmd = wrapped;
            }
        }
    }
    cmd.env_clear().current_dir(std::env::temp_dir());
    for key in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "TMPDIR",
        "TEMP",
        "TMP",
        "SystemRoot",
        "WINDIR",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn terminate_web_child(child: &mut Child, job: Option<&cloak_core::ProcessJobObject>) {
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(b"cancel\n");
    }
    let deadline = Instant::now() + Duration::from_millis(400);
    let mut poll_step = Duration::from_millis(2);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => {
                if let Some(j) = job {
                    j.disarm();
                }
                break;
            }
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    std::thread::sleep(poll_step.min(remaining));
                    poll_step = (poll_step * 2).min(Duration::from_millis(50));
                }
            }
            Err(_) => break,
        }
    }
    #[cfg(unix)]
    {
        let pid = child.id();
        if pid > 1 && pid <= i32::MAX as u32 {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: the helper leads its own group, including any remaining capture workers.
            unsafe {
                let _ = kill(-(pid as i32), 9);
            }
        }
    }
    if let Some(j) = job {
        j.terminate_all();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs `cloak-web` off the UI thread with SSRF checks, bounded output, and cancellation.
/// Keeps `stdin` piped open because `web-tools/cloak_web.py` treats stdin EOF as `"cancel"`.
pub fn run_cloak_web_import(
    data_dir: &Path,
    raw_url: &str,
    scope_cli_arg: &str,
    cancel: Arc<AtomicBool>,
) -> Result<Option<WebsitePreviewRecord>, String> {
    let cancelled = || cancel.load(Ordering::Acquire);
    let parsed = parse_website_import_url(raw_url)?;
    if cancelled() {
        return Ok(None);
    }
    let helper = find_cloak_web_helper(data_dir).ok_or(HELPER_MISSING_MSG)?;
    if !is_regular_non_symlink(&helper) {
        return Err("Website capture helper must be a regular, non-symlink file.".to_owned());
    }
    if !cfg!(debug_assertions) || bundled_cloak_web_candidates().contains(&helper) {
        verify_bundled_web_tools(&helper)?;
    }
    check_dns_ssrf_safe(&parsed)?;
    if cancelled() {
        return Ok(None);
    }
    let args = vec![
        "import".into(),
        "--scope".into(),
        scope_cli_arg.into(),
        "--url".into(),
        parsed.normalized.clone(),
    ];
    let mut cmd = build_cloak_web_command(&helper, &args);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_managed_child(cmd).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            HELPER_MISSING_MSG.to_owned()
        } else {
            format!("Could not start cloak-web helper: {e}")
        }
    })?;
    let job = cloak_core::ProcessJobObject::attach_pid(child.id()).ok();
    let stdout = child
        .stdout
        .take()
        .ok_or("Could not attach cloak-web stdout.")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("Could not attach cloak-web stderr.")?;
    let stdout_eof = Arc::new((Mutex::new(false), Condvar::new()));
    let out_eof_tx = Arc::clone(&stdout_eof);
    let out_t = std::thread::spawn(move || -> Result<Vec<u8>, String> {
        let mut buf = Vec::new();
        let read_res = stdout
            .take((MAX_WEBSITE_STDOUT_BYTES + 1) as u64)
            .read_to_end(&mut buf);
        if let Ok(mut done) = out_eof_tx.0.lock() {
            *done = true;
            out_eof_tx.1.notify_all();
        }
        read_res.map_err(|e| format!("Failed reading cloak-web output: {e}"))?;
        if buf.len() > MAX_WEBSITE_STDOUT_BYTES {
            return Err("Website preview exceeded 16 MB safety limit.".into());
        }
        Ok(buf)
    });
    let err_t = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr
            .take(MAX_WEBSITE_STDERR_BYTES as u64)
            .read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let deadline = Instant::now() + WEBSITE_IMPORT_TIMEOUT;
    let mut poll_step = Duration::from_millis(3);
    let mut saw_eof = false;
    let status = loop {
        if cancelled() {
            terminate_web_child(&mut child, job.as_ref());
            return Ok(None);
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() >= deadline => {
                terminate_web_child(&mut child, job.as_ref());
                return Err(
                    "Website capture timed out before finishing. Check the URL and retry.".into(),
                );
            }
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    let g = stdout_eof.0.lock().unwrap_or_else(|e| e.into_inner());
                    if *g && !saw_eof {
                        saw_eof = true;
                        poll_step = Duration::from_millis(2);
                        drop(g);
                    } else if !*g {
                        let _ = stdout_eof.1.wait_timeout(g, poll_step.min(remaining));
                        poll_step = (poll_step * 2).min(Duration::from_millis(50));
                    } else {
                        drop(g);
                        std::thread::sleep(poll_step.min(remaining));
                        poll_step = (poll_step * 2).min(Duration::from_millis(50));
                    }
                }
            }
            Err(e) => {
                terminate_web_child(&mut child, job.as_ref());
                return Err(format!("Website capture failed while waiting: {e}"));
            }
        }
    };
    drop(child.stdin.take());
    if let Some(j) = &job {
        j.disarm();
    }
    let stdout_bytes = out_t
        .join()
        .map_err(|_| "Website capture reader panicked.")??;
    let stderr_text = err_t.join().unwrap_or_default();
    if !status.success() {
        let msg = stderr_text
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && *l != "READY")
            .unwrap_or("The website could not be read. Check the address and try again.");
        return Err(msg.to_owned());
    }
    let mut preview: WebsitePreviewRecord = serde_json::from_slice(&stdout_bytes)
        .map_err(|_| "The website helper returned an unreadable preview.")?;
    preview.pages.retain(|p| !p.text.trim().is_empty());
    if preview.pages.is_empty() {
        let w = preview.warnings.join(" ");
        return Err(if w.is_empty() {
            "No readable pages were found at this address.".into()
        } else {
            w
        });
    }
    for page in &mut preview.pages {
        if cancelled() {
            return Ok(None);
        }
        if page.url.trim().is_empty() {
            page.url = parsed.normalized.clone();
        } else {
            let returned = parse_website_import_url(&page.url)?;
            check_dns_ssrf_safe(&returned)?;
            page.url = returned.normalized;
        }
        if page.title.trim().is_empty() {
            page.title = page.url.clone();
        }
    }
    Ok(Some(preview))
}

fn is_safe_website_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

struct WebsitePaths {
    root: PathBuf,
    pages: PathBuf,
    library: PathBuf,
    rag_db: PathBuf,
}

impl WebsitePaths {
    fn from(data_dir: &Path) -> Self {
        let root = data_dir.join("websites");
        Self {
            pages: root.join("pages"),
            library: root.join("library.json"),
            rag_db: root.join("index.sqlite3"),
            root,
        }
    }

    fn snapshot_dir(&self, id: &str) -> Result<PathBuf, String> {
        if !is_safe_website_id(id) {
            return Err("Invalid website snapshot identifier.".into());
        }
        Ok(self.pages.join(id))
    }
}

fn read_library_records(lib_path: &Path) -> std::io::Result<Vec<SavedWebsiteEntry>> {
    match read_bounded_regular_file_if_present(
        lib_path,
        MAX_WEBSITE_LIBRARY_BYTES,
        "websites library",
    )? {
        Some(b) => serde_json::from_slice(&b)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        None => Ok(Vec::new()),
    }
}

fn edit_website_library<T>(
    paths: &WebsitePaths,
    edit: impl FnOnce(Vec<SavedWebsiteEntry>) -> Result<T, String>,
) -> Result<T, String> {
    with_file_lock(&paths.library, || {
        let mut records = read_library_records(&paths.library)?;
        records.retain(|r| is_safe_website_id(&r.id));
        edit(records).map_err(std::io::Error::other)
    })
    .map_err(|e| e.to_string())
}

fn write_library_records(path: &Path, records: &[SavedWebsiteEntry]) -> std::io::Result<()> {
    let enc = serde_json::to_vec_pretty(records)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_owner_only_atomically(path, &enc)
}

fn website_index_exists(path: &Path) -> Result<bool, String> {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        reject_symlink_path(Path::new(&file)).map_err(|e| e.to_string())?;
    }
    match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() && m.is_file() => Ok(true),
        Ok(_) => Err("Website search index path is not a regular file.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Could not inspect the website search index: {e}")),
    }
}

/// Strictly side-effect-free, symlink-safe loader for persisted offline website snapshots.
pub fn load_saved_websites_readonly(data_dir: &Path) -> (Vec<SavedWebsiteEntry>, Option<String>) {
    let legacy = is_regular_non_symlink(&data_dir.join("websites.sqlite3")).then(|| {
        "Legacy websites.sqlite3 detected on disk (left untouched). GPUI snapshots persist to \
         websites/library.json and websites/pages/."
            .to_owned()
    });
    match read_library_records(&WebsitePaths::from(data_dir).library) {
        Ok(mut recs) => {
            recs.retain(|r| is_safe_website_id(&r.id));
            recs.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then_with(|| a.id.cmp(&b.id)));
            (recs, legacy)
        }
        Err(e) => {
            let note = if e.get_ref().is_some_and(|c| c.is::<serde_json::Error>()) {
                format!("Saved websites library JSON is unreadable ({e}); left untouched on disk.")
            } else {
                format!("Could not read saved websites library: {e}")
            };
            (Vec::new(), Some(note))
        }
    }
}

/// Persists a confirmed preview to owner-only disk files and indexes via `LocalFolderRagIndex`.
pub fn save_website_snapshot(
    data_dir: &Path,
    source_url: &str,
    preview: &WebsitePreviewRecord,
) -> Result<(SavedWebsiteEntry, Vec<SavedWebsiteEntry>), String> {
    let pages = preview.pages.as_slice();
    let first = pages.first().ok_or("There are no pages to save.")?;
    let paths = WebsitePaths::from(data_dir);
    let pages_json =
        serde_json::to_vec_pretty(pages).map_err(|e| format!("serialize website pages: {e}"))?;
    // Identical pages share a snapshot. A new revision at the same URL gets its own copy.
    let id = cloak_core::trust_bundle::sha256_hex(&pages_json);
    let site_dir = paths.pages.join(&id);
    website_index_exists(&paths.rag_db)?;
    for p in [&paths.root, &paths.pages, &paths.library, &site_dir] {
        reject_symlink_path(p).map_err(|e| e.to_string())?;
    }
    edit_website_library(&paths, |mut records| {
        if let Some(rec) = records.iter().find(|r| r.id == id) {
            if read_saved_website_pages(data_dir, &id)? != pages {
                return Err("The saved pages no longer match this preview.".into());
            }
            return Ok((rec.clone(), records));
        }
        let rec = write_website_snapshot(&paths, id, source_url, first, pages, &pages_json)?;
        records.insert(0, rec.clone());
        write_library_records(&paths.library, &records).map_err(|e| {
            if let Some(fid) = rec.rag_folder_id.as_deref()
                && let Ok(mut idx) = LocalFolderRagIndex::open(&paths.rag_db)
            {
                let _ = idx.remove_folder(fid);
            }
            let _ = fs::remove_dir_all(&site_dir);
            format!("persist websites library: {e}")
        })?;
        Ok((rec, records))
    })
}

fn write_website_snapshot(
    paths: &WebsitePaths,
    id: String,
    source_url: &str,
    first: &WebsitePageRecord,
    pages: &[WebsitePageRecord],
    pages_json: &[u8],
) -> Result<SavedWebsiteEntry, String> {
    let site_dir = paths.pages.join(&id);
    let md_dir = site_dir.join("md");
    for d in [&paths.root, &paths.pages, &site_dir, &md_dir] {
        make_owner_only_dir(d).map_err(|e| format!("create {}: {e}", d.display()))?;
    }
    write_owner_only_atomically(&site_dir.join("pages.json"), pages_json)
        .map_err(|e| format!("write website pages.json: {e}"))?;
    for (ix, p) in pages.iter().enumerate() {
        let md_path = md_dir.join(format!("page-{:03}.md", ix + 1));
        let md = format!(
            "# {}\n\nSource: {}\n\n{}\n",
            p.title.trim(),
            p.url.trim(),
            p.text.trim()
        );
        write_owner_only_atomically(&md_path, md.as_bytes())
            .map_err(|e| format!("write snapshot markdown: {e}"))?;
    }
    let (indexed, rag_folder_id, index_error) = match LocalFolderRagIndex::open(&paths.rag_db)
        .and_then(|mut idx| idx.add_and_index_folder(&md_dir))
    {
        Ok(s) if s.file_count > 0 && s.chunk_count > 0 => (true, Some(s.id), None),
        Ok(_) => (
            false,
            None,
            Some("RAG index produced 0 searchable chunks for captured pages.".into()),
        ),
        Err(e) => (false, None, Some(e.to_string())),
    };
    let or_source = |raw: &str| {
        let v = raw.trim();
        if v.is_empty() {
            source_url.trim().to_owned()
        } else {
            v.to_owned()
        }
    };
    Ok(SavedWebsiteEntry {
        id,
        url: or_source(&first.url),
        title: or_source(&first.title),
        page_count: pages.len(),
        saved_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        indexed,
        rag_folder_id,
        index_error,
    })
}

/// Reopens persisted pages for a saved website snapshot (read-only, symlink-safe).
pub fn read_saved_website_pages(
    data_dir: &Path,
    id: &str,
) -> Result<Vec<WebsitePageRecord>, String> {
    let path = WebsitePaths::from(data_dir)
        .snapshot_dir(id)?
        .join("pages.json");
    let bytes =
        read_bounded_regular_file_if_present(&path, MAX_WEBSITE_PAGES_BYTES, "website pages")
            .map_err(|e| e.to_string())?
            .ok_or("Saved website snapshot pages were not found on disk.")?;
    let pages: Vec<WebsitePageRecord> =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid saved pages JSON: {e}"))?;
    if pages.is_empty() {
        return Err("Saved website snapshot contains no readable pages.".into());
    }
    Ok(pages)
}

/// Strictly side-effect-free offline search across indexed saved websites (`websites/index.sqlite3`).
pub fn search_saved_websites_offline(
    data_dir: &Path,
    records: &[SavedWebsiteEntry],
    query: &str,
) -> Result<Vec<WebsiteSearchMatch>, String> {
    let trimmed = query.trim();
    let paths = WebsitePaths::from(data_dir);
    if trimmed.is_empty() || !website_index_exists(&paths.rag_db)? {
        return Ok(Vec::new());
    }
    let by_fid: BTreeMap<_, _> = records
        .iter()
        .filter_map(|r| r.rag_folder_id.as_deref().map(|fid| (fid, r)))
        .collect();
    let hits = LocalFolderRagIndex::open(&paths.rag_db)
        .map_err(|e| format!("open website search index: {e}"))?
        .scoped_search(None, trimmed, 40)
        .map_err(|e| format!("search website index: {e}"))?;
    Ok(hits
        .into_iter()
        .filter(|h| h.relative_path.to_ascii_lowercase().ends_with(".md"))
        .filter_map(|h| {
            let rec = by_fid.get(h.folder_id.as_str())?;
            let page_ix = Path::new(&h.relative_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix("page-"))
                .and_then(|n| n.parse::<usize>().ok())
                .map_or(0, |n| n.saturating_sub(1));
            Some(WebsiteSearchMatch {
                record_id: rec.id.clone(),
                site_title: rec.title.clone(),
                site_url: rec.url.clone(),
                page_ix,
                citation: h.citation,
                snippet: h.snippet,
            })
        })
        .collect())
}

/// Cleanup-first snapshot deletion: removes its local RAG index entry AND page files FIRST
/// (propagating real SQLite/I/O errors), and only removes the library record once both succeed.
pub fn remove_saved_website(data_dir: &Path, id: &str) -> Result<Vec<SavedWebsiteEntry>, String> {
    let paths = WebsitePaths::from(data_dir);
    let site_dir = paths.snapshot_dir(id)?;
    for p in [&paths.library, &site_dir, &paths.rag_db] {
        reject_symlink_path(p).map_err(|e| e.to_string())?;
    }
    edit_website_library(&paths, |mut records| {
        if let Some(fid) = records
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.rag_folder_id.as_deref())
            && website_index_exists(&paths.rag_db)?
        {
            LocalFolderRagIndex::open(&paths.rag_db)
                .map_err(|e| format!("open website search index for cleanup: {e}"))?
                .remove_folder(fid)
                .map_err(|e| format!("remove indexed website entries ({fid}): {e}"))?;
        }
        match fs::symlink_metadata(&site_dir) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err("Website snapshot directory is a symlink; refused deletion.".into());
            }
            Ok(m) if m.is_dir() => fs::remove_dir_all(&site_dir)
                .map_err(|e| format!("remove saved website pages ({}): {e}", site_dir.display()))?,
            Ok(_) => fs::remove_file(&site_dir)
                .map_err(|e| format!("remove saved website entry ({}): {e}", site_dir.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("inspect saved website pages before removal: {e}")),
        }
        records.retain(|r| r.id != id);
        write_library_records(&paths.library, &records)
            .map_err(|e| format!("update websites library: {e}"))?;
        Ok(records)
    })
}
