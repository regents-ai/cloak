//! `Local -> Websites` offline importer: 3-OS `cloak-web` helper discovery, IPv4/IPv6 + DNS
//! SSRF validation, bounded off-UI-thread capture, SQLite FTS5 offline search
//! (`websites/index.sqlite3`), cleanup-first deletion, reader, and `"Ask Local AI"`.

use crate::spheres::local::break_ui::websites_for_mode;
use crate::spheres::local::content_tools::{
    ClampedPreviewCard, bordered_alert_card, is_regular_non_symlink, read_input_raw,
    read_input_trimmed, ws_cb,
};
use crate::spheres::local::registry::{
    direct_downloads_allowed, render_inline_mode_switch_bar, render_virtual_or_empty, vrow_line,
};
use crate::spheres::local::state::{
    ActiveWebsiteImportHandle, LocalUiState, OpenedWebsiteView, SavedWebsiteRecord,
    WebsiteImportPhase, WebsiteImportScope, WebsitePage, WebsitePreview, WebsiteSearchHit,
    local_ui_entity,
};
use crate::workspace::WorkspaceWindow;
use chrono::{SecondsFormat, Utc};
use cloak_core::rag::LocalFolderRagIndex;
use cloak_core::sidecar_integrity::verify_sidecar_before_spawn;
use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    spawn_managed_child, with_file_lock, write_owner_only_atomically,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, Format, NoticeTone, PageHeader, PostureBanner, PrivacyBadgeTone, Row,
    SearchInput, UiSurface,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const MAX_WEBSITE_LIBRARY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_WEBSITE_PAGES_BYTES: u64 = 16 * 1024 * 1024;
const MAX_WEBSITE_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_WEBSITE_STDERR_BYTES: usize = 256 * 1024;
const WEBSITE_IMPORT_TIMEOUT: Duration = Duration::from_secs(60);
fn web_bin_name() -> String {
    cloak_platform::PlatformCapabilities::current().executable_name("cloak-web")
}
const HELPER_MISSING_MSG: &str =
    "Offline website capture helper (cloak-web) is not installed in this build.";
const SSRF_BLOCKED_MSG: &str = "Local and private network addresses cannot be imported.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedWebsiteUrl {
    pub normalized: String,
    pub host: String,
    pub port: u16,
    pub is_ip_literal: bool,
}

fn page_count_label(count: usize) -> String {
    Format::plural(count, "page", "pages")
}

fn website_record_meta(rec: &SavedWebsiteRecord) -> String {
    let pages = page_count_label(rec.page_count);
    let status = match (rec.indexed, &rec.index_error) {
        (true, _) => "searchable".into(),
        (false, Some(err)) => format!("not indexed ({})", Format::end_truncate(err, 48)),
        (false, None) => "not indexed".into(),
    };
    format!("Saved offline · {pages} · {status}")
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || matches!((a, b, c), (192, 0, 0) | (192, 88, 99))
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && matches!(b, 18 | 19))
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let s = ip.segments();
    let emb = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
    if ((s[0..6] == [0; 6] && ip != Ipv6Addr::LOCALHOST && ip != Ipv6Addr::UNSPECIFIED)
        || (s[0] == 0x0064 && s[1] == 0xff9b && s[2..6] == [0; 4]))
        && is_blocked_ipv4(emb)
    {
        return true;
    }
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        || (s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001)
        || (s[0] == 0x0100 && s[1..4] == [0; 3])
        || s[0] == 0x2002
        || (s[0] == 0x2001
            && (s[1] == 0
                || (s[1] == 2 && s[2] == 0)
                || (0x0010..=0x002f).contains(&s[1])
                || s[1] == 0x0db8))
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

/// Validates an http(s) URL for `cloak-web` import, rejecting credentials and all SSRF targets.
pub(crate) fn parse_website_import_url(raw: &str) -> Result<ParsedWebsiteUrl, String> {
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
        if is_blocked_ipv6(v6) {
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
pub(crate) fn find_cloak_web_helper(data_dir: &Path) -> Option<PathBuf> {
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
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => {
                if let Some(j) = job {
                    j.disarm();
                }
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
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
pub(crate) fn run_cloak_web_import(
    data_dir: &Path,
    raw_url: &str,
    scope: WebsiteImportScope,
    cancel: Arc<AtomicBool>,
) -> Result<Option<WebsitePreview>, String> {
    let parsed = parse_website_import_url(raw_url)?;
    if cancel.load(Ordering::Acquire) {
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
    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    let args = vec![
        "import".into(),
        "--scope".into(),
        scope.cli_arg().into(),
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
    let out_t = std::thread::spawn(move || -> Result<Vec<u8>, String> {
        let mut buf = Vec::new();
        stdout
            .take((MAX_WEBSITE_STDOUT_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Failed reading cloak-web output: {e}"))?;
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
    let status = loop {
        if cancel.load(Ordering::Acquire) {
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
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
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
    let mut preview: WebsitePreview = serde_json::from_slice(&stdout_bytes)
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
        if cancel.load(Ordering::Acquire) {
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

fn read_library_records(lib_path: &Path) -> std::io::Result<Vec<SavedWebsiteRecord>> {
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
    edit: impl FnOnce(Vec<SavedWebsiteRecord>) -> Result<T, String>,
) -> Result<T, String> {
    with_file_lock(&paths.library, || {
        let mut records = read_library_records(&paths.library)?;
        records.retain(|r| is_safe_website_id(&r.id));
        edit(records).map_err(std::io::Error::other)
    })
    .map_err(|e| e.to_string())
}

fn write_library_records(path: &Path, records: &[SavedWebsiteRecord]) -> std::io::Result<()> {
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
pub(crate) fn load_saved_websites_readonly(
    data_dir: &Path,
) -> (Vec<SavedWebsiteRecord>, Option<String>) {
    let legacy = is_regular_non_symlink(&data_dir.join("websites.sqlite3")).then(|| {
        "Legacy websites.sqlite3 detected on disk (left untouched). GPUI snapshots persist to \
         websites/library.json and websites/pages/."
            .to_owned()
    });
    let paths = WebsitePaths::from(data_dir);
    match read_library_records(&paths.library) {
        Ok(mut recs) => {
            recs.retain(|r| is_safe_website_id(&r.id));
            recs.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then_with(|| a.id.cmp(&b.id)));
            (recs, legacy)
        }
        Err(e) => {
            let note = if e
                .get_ref()
                .is_some_and(|cause| cause.is::<serde_json::Error>())
            {
                format!("Saved websites library JSON is unreadable ({e}); left untouched on disk.")
            } else {
                format!("Could not read saved websites library: {e}")
            };
            (Vec::new(), Some(note))
        }
    }
}

/// Persists a confirmed preview to owner-only disk files and indexes via `LocalFolderRagIndex`.
pub(crate) fn save_website_snapshot(
    data_dir: &Path,
    source_url: &str,
    preview: &WebsitePreview,
) -> Result<(SavedWebsiteRecord, Vec<SavedWebsiteRecord>), String> {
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
    first: &WebsitePage,
    pages: &[WebsitePage],
    pages_json: &[u8],
) -> Result<SavedWebsiteRecord, String> {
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
        let value = raw.trim();
        Format::pick(value.is_empty(), source_url.trim(), value).to_owned()
    };
    Ok(SavedWebsiteRecord {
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
pub(crate) fn read_saved_website_pages(
    data_dir: &Path,
    id: &str,
) -> Result<Vec<WebsitePage>, String> {
    let path = WebsitePaths::from(data_dir)
        .snapshot_dir(id)?
        .join("pages.json");
    let bytes =
        read_bounded_regular_file_if_present(&path, MAX_WEBSITE_PAGES_BYTES, "website pages")
            .map_err(|e| e.to_string())?
            .ok_or("Saved website snapshot pages were not found on disk.")?;
    let pages: Vec<WebsitePage> =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid saved pages JSON: {e}"))?;
    if pages.is_empty() {
        return Err("Saved website snapshot contains no readable pages.".into());
    }
    Ok(pages)
}

fn parse_website_page_ix(rel: &str) -> usize {
    Path::new(rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("page-"))
        .and_then(|n| n.parse::<usize>().ok())
        .map_or(0, |n| n.saturating_sub(1))
}

/// Strictly side-effect-free offline search across indexed saved websites (`websites/index.sqlite3`).
pub(crate) fn search_saved_websites_offline(
    data_dir: &Path,
    records: &[SavedWebsiteRecord],
    query: &str,
) -> Result<Vec<WebsiteSearchHit>, String> {
    let trimmed = query.trim();
    let paths = WebsitePaths::from(data_dir);
    if trimmed.is_empty() || !website_index_exists(&paths.rag_db)? {
        return Ok(Vec::new());
    }
    let by_fid: BTreeMap<&str, &SavedWebsiteRecord> = records
        .iter()
        .filter_map(|r| r.rag_folder_id.as_deref().map(|fid| (fid, r)))
        .collect();
    let idx = LocalFolderRagIndex::open(&paths.rag_db)
        .map_err(|e| format!("open website search index: {e}"))?;
    let hits = idx
        .scoped_search(None, trimmed, 40)
        .map_err(|e| format!("search website index: {e}"))?;
    Ok(hits
        .into_iter()
        .filter(|h| h.relative_path.to_ascii_lowercase().ends_with(".md"))
        .filter_map(|h| {
            let rec = by_fid.get(h.folder_id.as_str())?;
            Some(WebsiteSearchHit {
                record_id: rec.id.clone(),
                site_title: rec.title.clone(),
                site_url: rec.url.clone(),
                page_ix: parse_website_page_ix(&h.relative_path),
                citation: h.citation,
                snippet: h.snippet,
            })
        })
        .collect())
}

/// Cleanup-first snapshot deletion: removes its local RAG index entry AND page files FIRST
/// (propagating real SQLite/I/O errors), and only removes the library record once both succeed.
pub(crate) fn remove_saved_website(
    data_dir: &Path,
    id: &str,
) -> Result<Vec<SavedWebsiteRecord>, String> {
    let paths = WebsitePaths::from(data_dir);
    let site_dir = paths.snapshot_dir(id)?;
    for p in [&paths.library, &site_dir, &paths.rag_db] {
        reject_symlink_path(p).map_err(|e| e.to_string())?;
    }
    edit_website_library(&paths, |mut records| {
        remove_website_files(&paths, &site_dir, id, &records)?;
        records.retain(|r| r.id != id);
        write_library_records(&paths.library, &records)
            .map_err(|e| format!("update websites library: {e}"))?;
        Ok(records)
    })
}

fn remove_website_files(
    paths: &WebsitePaths,
    site_dir: &Path,
    id: &str,
    existing: &[SavedWebsiteRecord],
) -> Result<(), String> {
    if let Some(fid) = existing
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
    match fs::symlink_metadata(site_dir) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err("Website snapshot directory is a symlink; refused deletion.".into());
        }
        Ok(m) if m.is_dir() => fs::remove_dir_all(site_dir)
            .map_err(|e| format!("remove saved website pages ({}): {e}", site_dir.display()))?,
        Ok(_) => fs::remove_file(site_dir)
            .map_err(|e| format!("remove saved website entry ({}): {e}", site_dir.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("inspect saved website pages before removal: {e}")),
    }
    Ok(())
}

enum SiteRowItem {
    Live(SavedWebsiteRecord),
    Preview((String, String, String)),
}

impl WebsiteImportPhase {
    fn is_saving(&self) -> bool {
        matches!(self, Self::Preview { saving: true, .. })
    }
}

fn advance_generation(counter: &mut u64) -> u64 {
    *counter = counter.saturating_add(1);
    *counter
}

impl LocalUiState {
    fn set_website_library(&mut self, records: Vec<SavedWebsiteRecord>, notice: Option<String>) {
        self.website_library_loading = false;
        self.website_library_loaded = true;
        self.website_records = records;
        self.website_store_notice = notice;
    }

    fn fail_website_import(&mut self, url: String, scope: WebsiteImportScope, message: String) {
        self.status_notice = Some(message.clone());
        self.website_import_phase = WebsiteImportPhase::Failed {
            url,
            scope,
            message,
        };
    }

    fn show_website_preview(
        &mut self,
        url: String,
        scope: WebsiteImportScope,
        preview: WebsitePreview,
    ) {
        let pages = page_count_label(preview.pages.len());
        self.website_import_phase = WebsiteImportPhase::Preview {
            url,
            scope,
            preview,
            saving: false,
        };
        self.status_notice = Some(format!(
            "Preview ready ({pages}). Review and click Save Snapshot to store on disk."
        ));
    }

    fn discard_website_preview(&mut self) {
        if let WebsiteImportPhase::Preview { saving: false, .. } = self.website_import_phase {
            advance_generation(&mut self.website_save_gen);
            self.website_import_phase = WebsiteImportPhase::Idle;
            self.status_notice = Some("Discarded website preview without saving.".into());
        }
    }

    fn apply_website_change(
        &mut self,
        records: Vec<SavedWebsiteRecord>,
        removed: Option<&str>,
        notice: String,
    ) -> Option<String> {
        advance_generation(&mut self.website_load_gen);
        self.set_website_library(records, None);
        let close_reader = if let Some(id) = removed {
            self.website_search_hits.retain(|h| h.record_id != id);
            self.website_opened
                .as_ref()
                .is_some_and(|v| v.record.id == id)
        } else {
            self.website_import_phase = WebsiteImportPhase::Idle;
            true
        };
        if close_reader {
            advance_generation(&mut self.website_open_gen);
            self.website_opened = None;
        }
        self.status_notice = Some(notice);
        (!self.website_search_query.trim().is_empty()).then(|| self.website_search_query.clone())
    }
}

impl WorkspaceWindow {
    /// Supplies the completed capture without running the website helper or resolving DNS.
    #[cfg(feature = "fixture-pilot")]
    pub fn stage_website_preview_fixture(
        &self,
        url: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> serde_json::Result<()> {
        let preview = serde_json::from_value(payload)?;
        self.update_local_ui(cx, |s| {
            s.show_website_preview(url.to_owned(), s.website_scope, preview)
        });
        Ok(())
    }

    #[cfg(feature = "fixture-pilot")]
    pub fn stage_active_import_fixture(
        &self,
        cx: &mut Context<Self>,
    ) -> (Arc<AtomicBool>, smol::channel::Sender<()>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (done, finished) = smol::channel::bounded(1);
        self.update_local_ui(cx, |s| {
            s.website_import_phase = WebsiteImportPhase::InProgress {
                handle: ActiveWebsiteImportHandle {
                    url: "https://capture.invalid/".into(),
                    scope: s.website_scope,
                    cancel: Arc::clone(&cancel),
                    finished,
                },
            };
        });
        (cancel, done)
    }

    fn websites_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn sync_websites_readonly(&self, force: bool, cx: &mut Context<Self>) {
        let st = local_ui_entity(&self.window_id, cx).read(cx);
        if (!force && (st.website_library_loaded || st.website_library_loading))
            || self.websites_locked(cx)
        {
            return;
        }
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.website_load_gen,
            |s| s.website_library_loading = true,
            |dir| load_saved_websites_readonly(&dir),
            |s, (records, notice), _| s.set_website_library(records, notice),
            cx,
        );
    }

    fn start_website_import(
        &mut self,
        raw_url: String,
        scope: WebsiteImportScope,
        cx: &mut Context<Self>,
    ) {
        self.ensure_content_tools_observers(cx);
        let ui = local_ui_entity(&self.window_id, cx);
        if ui.read(cx).website_import_phase.is_saving() || !self.require_local_downloads_allowed(cx)
        {
            return;
        }
        let trimmed = raw_url.trim().to_owned();
        if let Err(msg) = parse_website_import_url(&trimmed) {
            return self.update_local_ui(cx, |s| s.fail_website_import(trimmed, scope, msg));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (done, finished) = smol::channel::bounded(1);
        let exp_gen = ui.update(cx, |s, _| {
            let generation = advance_generation(&mut s.website_import_gen);
            advance_generation(&mut s.website_save_gen);
            s.website_import_phase = WebsiteImportPhase::InProgress {
                handle: ActiveWebsiteImportHandle {
                    url: trimmed.clone(),
                    scope,
                    cancel: Arc::clone(&cancel),
                    finished,
                },
            };
            s.status_notice = Some(format!(
                "Capturing {} preview via cloak-web…",
                Format::middle_truncate(&trimmed, 52)
            ));
            generation
        });
        cx.notify();
        let url_bg = trimmed.clone();
        let cancel_chk = Arc::clone(&cancel);
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_import_gen, exp_gen),
            move |sess| {
                !sess.locked
                    && direct_downloads_allowed(
                        sess.security_profile,
                        sess.offline_session_enforced,
                    )
                    && !cancel_chk.load(Ordering::Acquire)
            },
            move |dir| {
                let _done = done;
                run_cloak_web_import(&dir, &url_bg, scope, cancel)
            },
            move |s, outcome, _| match outcome {
                Ok(Some(preview)) => s.show_website_preview(trimmed, scope, preview),
                Ok(None) => s.website_import_phase = WebsiteImportPhase::Idle,
                Err(msg) => s.fail_website_import(trimmed, scope, msg),
            },
            |_, (), _| {},
            cx,
        );
    }

    fn cancel_website_import(&self, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            advance_generation(&mut s.website_import_gen);
            s.website_import_phase = WebsiteImportPhase::Idle;
            s.status_notice = Some("Cancelled website capture.".into());
        });
    }

    fn requery_websites_if_needed(&mut self, query: Option<String>, cx: &mut Context<Self>) {
        if let Some(q) = query {
            self.launch_website_search(q, cx);
        }
    }

    fn website_edit_blocked(&self, action: &str, cx: &mut Context<Self>) -> bool {
        let blocked = self.websites_locked(cx) || self.is_any_break_ui_active(cx);
        if blocked {
            let notice = format!("Unlock Cloak and exit preview mode before {action}.");
            self.update_local_ui(cx, |s| s.status_notice = Some(notice));
        }
        blocked
    }

    fn commit_website_preview(&self, cx: &mut Context<Self>) {
        if self.website_edit_blocked("saving a website snapshot", cx) {
            return;
        }
        let pending = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            let WebsiteImportPhase::Preview {
                url,
                preview,
                saving,
                ..
            } = &mut s.website_import_phase
            else {
                return None;
            };
            if *saving {
                return None;
            }
            *saving = true;
            let generation = advance_generation(&mut s.website_save_gen);
            Some((generation, url.clone(), preview.clone()))
        });
        let Some((exp_gen, url, preview)) = pending else {
            return;
        };
        cx.notify();
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_save_gen, exp_gen),
            |sess| !sess.locked,
            move |dir| save_website_snapshot(&dir, &url, &preview),
            |s, saved, _| match saved {
                Ok((rec, all)) => {
                    let lbl = Format::pick(
                        rec.indexed,
                        "indexed and searchable offline",
                        "stored offline (search indexing failed)",
                    );
                    let pages = page_count_label(rec.page_count);
                    let notice = format!("Saved '{}' ({pages}, {lbl}).", rec.title);
                    s.apply_website_change(all, None, notice)
                }
                Err(e) => {
                    if let WebsiteImportPhase::Preview { saving, .. } = &mut s.website_import_phase
                    {
                        *saving = false;
                    }
                    s.status_notice = Some(format!("Could not save website snapshot: {e}"));
                    None
                }
            },
            Self::requery_websites_if_needed,
            cx,
        );
    }

    fn open_saved_website(&self, rec: SavedWebsiteRecord, page_ix: usize, cx: &mut Context<Self>) {
        if self.websites_locked(cx) {
            return;
        }
        let id = rec.id.clone();
        self.bump_and_spawn_local_bg(
            true,
            |s| &mut s.website_open_gen,
            |_| {},
            move |dir| read_saved_website_pages(&dir, &id),
            move |s, loaded, _| match loaded {
                Ok(_) if !s.website_records.iter().any(|r| r.id == rec.id) => {}
                Ok(pages) => {
                    let selected_page_ix = page_ix.min(pages.len().saturating_sub(1));
                    s.website_opened = Some(OpenedWebsiteView {
                        record: rec,
                        pages,
                        selected_page_ix,
                    });
                }
                Err(e) => s.status_notice = Some(format!("Could not reopen saved website: {e}")),
            },
            cx,
        );
    }

    fn delete_saved_website(&self, id: String, cx: &mut Context<Self>) {
        if self.website_edit_blocked("removing a saved website", cx) {
            return;
        }
        let exp_gen = local_ui_entity(&self.window_id, cx)
            .update(cx, |s, _| advance_generation(&mut s.website_delete_gen));
        let id_bg = id.clone();
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_delete_gen, exp_gen),
            |sess| !sess.locked,
            move |dir| remove_saved_website(&dir, &id_bg),
            move |s, removed, _| match removed {
                Ok(all) => s.apply_website_change(
                    all,
                    Some(&id),
                    "Removed saved offline website from disk and index.".into(),
                ),
                Err(e) => {
                    s.status_notice = Some(format!(
                        "Could not fully remove saved website (kept so you can retry): {e}"
                    ));
                    None
                }
            },
            Self::requery_websites_if_needed,
            cx,
        );
    }

    fn launch_website_search(&self, query: String, cx: &mut Context<Self>) {
        if self.websites_locked(cx) {
            return;
        }
        let trimmed = query.trim().to_owned();
        let search = local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            s.website_search_query = query;
            let generation = advance_generation(&mut s.website_search_gen);
            s.website_searching = !trimmed.is_empty();
            if !s.website_searching {
                s.website_search_hits.clear();
                return None;
            }
            Some((generation, s.website_records.clone()))
        });
        let Some((exp_gen, records)) = search else {
            return;
        };
        self.spawn_local_bg_guarded(
            (|s| &mut s.website_search_gen, exp_gen),
            |sess| !sess.locked,
            move |dir| search_saved_websites_offline(&dir, &records, &trimmed),
            |s, res, _| {
                s.website_searching = false;
                match res {
                    Ok(hits) => s.website_search_hits = hits,
                    Err(e) => {
                        s.website_search_hits.clear();
                        s.status_notice = Some(format!("Offline website search failed: {e}"));
                    }
                }
            },
            |_, (), _| {},
            cx,
        );
    }

    fn ask_local_ai_about_website_page(
        &mut self,
        page: &WebsitePage,
        question: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) || self.websites_locked(cx) {
            return;
        }
        let ask = Format::pick(
            question.trim().is_empty(),
            "Summarize the key points from this saved page.",
            question.trim(),
        );
        let title = &page.title;
        let url = &page.url;
        let prompt = format!(
            "Answer the question using this saved page as reference material.\n\nQuestion: {ask}\n\nSaved page: {title} ({url})\n{}",
            Format::end_truncate(page.text.trim(), 12_000)
        );
        if self.start_new_local_chat(Some(&Format::end_truncate(title, 64)), window, cx) {
            self.set_chat_draft(prompt, window, cx);
        }
    }

    fn website_row_buttons(rec: &SavedWebsiteRecord, locked: bool, cx: &mut Context<Self>) -> Div {
        let (ro, rid) = (rec.clone(), rec.id.clone());
        Btn::pair(
            Btn::view(
                format!("website-open-{}", rec.id),
                "Open",
                Btn::Ghost,
                locked,
                move |t, cx| t.open_saved_website(ro.clone(), 0, cx),
                cx,
            ),
            Btn::view(
                format!("website-remove-{}", rec.id),
                "Remove",
                Btn::Ghost,
                locked,
                move |t, cx| t.delete_saved_website(rid.clone(), cx),
                cx,
            ),
        )
    }

    fn render_website_phase_card(
        &self,
        online_ok: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use WebsiteImportPhase as Phase;
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let card = match &ui.website_import_phase {
            Phase::Idle => return None,
            Phase::InProgress { handle } => {
                let msg = format!(
                    "Running cloak-web ({}) for {}… Nothing is saved until you review and confirm.",
                    handle.scope.label(),
                    Format::middle_truncate(&handle.url, 64)
                );
                PostureBanner::new(NoticeTone::InfoBlue, "Capturing Website Preview")
                    .body(msg)
                    .render(cx)
                    .into_any_element()
            }
            Phase::Preview { saving: true, .. } => {
                UiSurface::quiet("Saving and indexing the website…", cx).into_any_element()
            }
            Phase::Failed {
                url,
                scope,
                message,
            } => {
                let (retry_url, sc, msg) = (url.clone(), *scope, message.clone());
                let acts = Btn::pair(
                    Btn::v_primary(
                        "website-retry-btn",
                        "Retry",
                        !online_ok || locked || retry_url.trim().is_empty(),
                        move |t, cx| t.start_website_import(retry_url.clone(), sc, cx),
                        cx,
                    ),
                    Btn::v_ghost(
                        "website-failed-dismiss-btn",
                        "Dismiss",
                        |t, cx| t.update_local_ui(cx, |s| s.website_import_phase = Phase::Idle),
                        cx,
                    ),
                );
                bordered_alert_card(
                    Some("website-import-failed-card"),
                    NoticeTone::ErrorRed,
                    "Website Capture Failed — Draft Preserved",
                    "website-failed-msg",
                    msg,
                    Some(acts.into_any_element()),
                    cx,
                )
            }
            Phase::Preview {
                url,
                scope,
                preview,
                ..
            } => {
                let first = preview.pages.first();
                let title = first.filter(|p| !p.title.trim().is_empty()).map_or_else(
                    || Format::middle_truncate(url, 48),
                    |p| Format::end_truncate(&p.title, 48),
                );
                let excerpt = first
                    .map(|p| Format::end_truncate(p.text.trim(), 1_400))
                    .unwrap_or_default();
                let warn = if preview.warnings.is_empty() {
                    String::new()
                } else {
                    format!(" Warnings: {}", preview.warnings.join(" "))
                };
                let pages = page_count_label(preview.pages.len());
                let scope = scope.label();
                let url = url.clone();
                let save_btn = Btn::v_primary(
                    "website-save-preview-btn",
                    "Save Snapshot",
                    locked,
                    |t, cx| t.commit_website_preview(cx),
                    cx,
                );
                let discard_cb = ws_cb(
                    |t, cx| t.update_local_ui(cx, LocalUiState::discard_website_preview),
                    cx,
                );
                ClampedPreviewCard::new(
                    "website-preview",
                    (
                        format!("Preview Ready ({pages}) · {title}"),
                        format!("Scope: {scope} · Review below and click Save Snapshot to persist & index.{warn}"),
                        url,
                        excerpt,
                    ),
                    ("Discard Preview", "Discard", discard_cb),
                )
                .primary(Some(save_btn))
                .into_any_element()
            }
        };
        Some(card)
    }

    fn render_website_reader(&self, locked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let view = ui.website_opened.as_ref()?;
        let q_in = ui.website_question_input.clone();
        let total = view.pages.len();
        let ix = view.selected_page_ix.min(total.saturating_sub(1));
        let mut page = view.pages.get(ix).cloned().unwrap_or_else(|| WebsitePage {
            title: view.record.title.clone(),
            url: view.record.url.clone(),
            text: String::new(),
        });
        if page.title.trim().is_empty() {
            page.title.clone_from(&view.record.title);
        }
        let subtitle = format!(
            "{} · Saved {}",
            website_record_meta(&view.record),
            view.record.saved_at
        );
        let copy_md = page.text.clone();
        let (position, limit) = if total > 1 {
            (format!(" ({}/{total})", ix + 1), 44)
        } else {
            (String::new(), 48)
        };
        let name = Format::end_truncate(&view.record.title, limit);
        let heading = format!("Saved Snapshot{position} · {name}");
        let next_btn = (total > 1).then(|| {
            let next_ix = (ix + 1) % total;
            Btn::v_primary(
                "website-reader-next-page-btn",
                "Next Page",
                false,
                move |t, cx| {
                    t.update_local_ui(cx, |s| {
                        if let Some(open) = &mut s.website_opened {
                            open.selected_page_ix = next_ix;
                        }
                    });
                },
                cx,
            )
        });
        let copy_btn = Btn::view(
            "website-reader-copy-btn",
            "Copy Markdown",
            Btn::Ghost,
            locked,
            move |t, cx| {
                if t.websites_locked(cx) {
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(copy_md.clone()));
                t.set_local_status_notice("Copied saved website Markdown to clipboard.".into(), cx);
            },
            cx,
        );
        let close_cb = ws_cb(
            |t, cx| t.update_local_ui(cx, |s| s.website_opened = None),
            cx,
        );
        let q_click = q_in.clone();
        let reader = ClampedPreviewCard::new(
            "website-reader",
            (heading, subtitle, page.url.clone(), page.text.clone()),
            ("Close Reader", "Close", close_cb),
        )
        .primary(next_btn)
        .secondary(Some(copy_btn));
        let ask = cx.listener(move |this, _, window, cx| {
            let q = read_input_raw(&q_click, cx);
            this.ask_local_ai_about_website_page(&page, q, window, cx);
        });
        let ask_btn = Btn::of(
            "website-ask-ai-btn",
            "Ask Local AI",
            Btn::Primary,
            locked,
            ask,
        );
        let question = UiSurface::input_bar("website-ask-ai-input", q_in.as_ref(), ask_btn);
        Some(
            UiSurface::col()
                .gap_1p5()
                .child(reader)
                .child(question)
                .into_any_element(),
        )
    }

    fn render_website_search_results(
        ui: &LocalUiState,
        query: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if ui.website_searching {
            return Some(
                UiSurface::quiet("Searching indexed offline websites…", cx).into_any_element(),
            );
        }
        if ui.website_search_hits.is_empty() {
            let msg = format!(
                "No indexed offline pages matched '{}'.",
                Format::end_truncate(q, 48)
            );
            return Some(
                PostureBanner::new(NoticeTone::Neutral, "No Offline Website Matches")
                    .body(msg)
                    .render(cx)
                    .into_any_element(),
            );
        }
        let by_id: BTreeMap<_, _> = ui.website_records.iter().map(|r| (&r.id, r)).collect();
        let rows = ui.website_search_hits.iter().enumerate().map(|(ix, hit)| {
            let rec = by_id.get(&hit.record_id).copied().cloned();
            let page = hit.page_ix;
            let open = Btn::of(
                format!("website-search-open-{ix}"),
                "Open Page",
                Btn::Ghost,
                rec.is_none(),
                cx.listener(move |t, _, _, cx| {
                    if let Some(r) = &rec {
                        t.open_saved_website(r.clone(), page, cx);
                    }
                }),
            );
            let title = Format::end_truncate(&hit.site_title, 44);
            let snippet = Format::end_truncate(&hit.snippet.replace('\n', " "), 220);
            Row::selectable(
                format!("website-search-hit-{ix}"),
                format!("{title} · page {} [{}]", page + 1, hit.citation),
                format!("{}\n{snippet}", hit.site_url),
                false,
                open,
                cx,
            )
        });
        Some(UiSurface::group_rows("websites-search-hits-group", rows, cx).into_any_element())
    }

    pub(crate) fn render_local_websites_page(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.websites_locked(cx) {
            return UiSurface::scroll_pane("local-websites-page")
                .child(UiSurface::quiet("Unlock Cloak to view saved websites.", cx));
        }
        self.ensure_content_tools_observers(cx);
        let sess = self.session.read(cx).clone();
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let mode = self.break_ui_mode(cx);
        let live = mode == BreakUiMode::Normal;
        if live {
            self.sync_websites_readonly(false, cx);
        }
        let ui = ui_ent.read(cx);
        let raw_q = read_input_raw(&ui.website_search_input, cx);
        if live && ui.website_library_loaded && ui.website_search_query != raw_q {
            self.launch_website_search(raw_q.clone(), cx);
        }
        let ui = ui_ent.read(cx);
        let scroll = ui.websites_scroll.clone();
        let scope = ui.website_scope;
        let scopes = [WebsiteImportScope::Page, WebsiteImportScope::Site].map(|s| (s, s.label()));
        let url_in = ui.website_url_input.clone();
        let search_in = ui.website_search_input.clone();
        let store_note = ui.website_store_notice.clone();
        let online_ok =
            direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let saving = ui.website_import_phase.is_saving();
        let importing = matches!(
            ui.website_import_phase,
            WebsiteImportPhase::InProgress { .. }
        );
        let locked = sess.locked || !live;
        let records = &ui.website_records;
        let (search_card, items): (_, Vec<_>) = if live {
            let search = Self::render_website_search_results(ui, &raw_q, cx);
            (
                search,
                records.iter().cloned().map(SiteRowItem::Live).collect(),
            )
        } else {
            let first = records
                .first()
                .map(|r| (r.url.clone(), r.title.clone(), website_record_meta(r)));
            let previews = websites_for_mode(first.as_slice(), mode)
                .into_iter()
                .map(SiteRowItem::Preview)
                .collect();
            (None, previews)
        };
        let phase_card = self.render_website_phase_card(online_ok, locked, cx);
        let reader_card = self.render_website_reader(locked, cx);
        let count = items.len();
        let row = move |item: &SiteRowItem, ix: usize, cap, cx: &mut Context<Self>| {
            let summary =
                |url: &str, meta: &str| format!("{} · {meta}", Format::middle_truncate(url, cap));
            match item {
                SiteRowItem::Live(r) => (
                    format!("website-row-{}", r.id),
                    Format::end_truncate(&r.title, 64),
                    summary(&r.url, &website_record_meta(r)),
                    Self::website_row_buttons(r, locked, cx),
                ),
                SiteRowItem::Preview((url, title, meta)) => (
                    format!("website-row-{ix}"),
                    Format::end_truncate(title, 64),
                    summary(url, meta),
                    UiSurface::quiet("BreakUI preview", cx),
                ),
            }
        };
        let list_body = if (1..=12).contains(&count) && mode != BreakUiMode::Huge {
            let rows: Vec<_> = items
                .iter()
                .enumerate()
                .map(|(ix, item)| {
                    let (_, title, sub, actions) = row(item, ix, 64, cx);
                    Row::sub(title, sub, actions, cx)
                })
                .collect();
            UiSurface::group_rows("websites-saved-group", rows, cx).into_any_element()
        } else {
            render_virtual_or_empty(
                items,
                (
                    "websites-empty",
                    "No offline websites saved yet",
                    "Import a public http(s) documentation URL via cloak-web when Private cloud is \
                     active, review the preview, and click Save Snapshot.",
                    None,
                ),
                "websites-saved-virtual",
                (if narrow { 126.0 } else { 92.0 }, 320.0),
                &scroll,
                cx,
                move |_, item, ix, _, cx| {
                    let (id, title, sub, actions) = row(item, ix, if narrow { 28 } else { 56 }, cx);
                    vrow_line(id, title, sub, actions, cx)
                },
            )
        };

        let url_c = url_in.clone();
        let cap_btn = if importing {
            Btn::v_ghost(
                "website-cancel-btn",
                "Cancel Capture",
                |t, cx| t.cancel_website_import(cx),
                cx,
            )
        } else {
            Btn::v_primary(
                "website-capture-btn",
                "Import Preview",
                !online_ok || saving || locked,
                move |t, cx| {
                    let raw = read_input_trimmed(&url_c, cx);
                    let sc = local_ui_entity(&t.window_id, cx).read(cx).website_scope;
                    t.start_website_import(raw, sc, cx);
                },
                cx,
            )
        };
        let (status, tone) = if online_ok {
            ("Import ready", PrivacyBadgeTone::PrivateCloud)
        } else {
            ("Offline read-only", PrivacyBadgeTone::LocalOnly)
        };

        UiSurface::scroll_pane("local-websites-page")
            .child(
                PageHeader::new("Websites · Offline Importer")
                    .subtitle(
                        "Capture clean readable Markdown copies of documentation pages via \
                         cloak-web, preview before saving, and index locally for offline search.",
                    )
                    .posture(status, tone)
                    .right(Btn::v_ghost(
                        "websites-reload-btn",
                        "Reload",
                        |t, cx| t.sync_websites_readonly(true, cx),
                        cx,
                    ))
                    .render(cx),
            )
            .when(!online_ok, |el| {
                el.child(render_inline_mode_switch_bar(
                    "websites-mode-switch",
                    "Website snapshot capture",
                    sess.security_profile,
                    sess.offline_session_enforced,
                    cx,
                ))
            })
            .when_some(store_note, |el, n| {
                el.child(
                    PostureBanner::new(NoticeTone::InfoBlue, "Website Library Notice")
                        .body(n)
                        .render(cx),
                )
            })
            .child(UiSurface::group_rows(
                "websites-scope-group",
                [self.local_choice_row(
                    "Capture Scope",
                    "Uses the local cloak-web helper to preview Markdown pages before saving to disk.",
                    ("website-scope", &scopes, scope),
                    |s, scope| s.website_scope = scope,
                    cx,
                )],
                cx,
            ))
            .child(UiSurface::input_bar(
                "website-capture-url-input",
                url_in.as_ref(),
                cap_btn,
            ))
            .when_some(phase_card, |el, c| el.child(c))
            .when_some(reader_card, |el, c| el.child(c))
            .when_some(search_in, |el, inp| {
                el.child(SearchInput::field(
                    "websites-offline-search-input",
                    &inp,
                    None,
                    cx,
                ))
            })
            .when_some(search_card, |el, c| el.child(c))
            .child(UiSurface::section_header(
                format!(
                    "Saved Offline Websites ({})",
                    Format::plural(count, "site", "sites")
                ),
                Some(
                    "Persisted snapshots stay readable offline even in Strict Offline; only \
                     indexed snapshots are searchable."
                        .into(),
                ),
                cx,
            ))
            .child(list_body)
    }
}
