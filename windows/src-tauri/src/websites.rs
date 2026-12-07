//! Explicit website imports and on-device snapshots for the Windows desktop.
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, Url, ipc::Channel};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::{CloakRuntime, noted, require_clearnet_allowed, session_log};

const TOOLS_MISSING: &str = "The website tools are missing. Reinstall Cloak to use website import.";
const TOOLS_UNOPENED: &str = "Cloak couldn't open the website tools. Restart Cloak, then try again.";
const TOOLS_STOPPED: &str = "The website tools stopped before they finished. Try again.";
const RESTART: &str = "Cloak needs to restart. Quit Cloak, then open it again.";
const INTERRUPTED: &str = "Cloak was interrupted. Try again.";
const SHELF_UNREADABLE: &str = "Cloak couldn't read your saved websites. Restart Cloak, then try again.";
const UNSAVED: &str = "Cloak couldn't save this website. Try again.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportMode { Page, Site, Browse }

#[derive(Deserialize, Serialize)]
pub struct Page { url: String, title: String, text: String }

#[derive(Deserialize, Serialize)]
pub struct Preview { pages: Vec<Page>, warnings: Vec<String> }

camel_struct!(@ser pub struct SavedWebsite { id: String, url: String, title: String, page_count: usize, saved_at: String });

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImportEvent { Ready, Preview { preview: Preview }, Failed { message: String } }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportAction { Capture, Cancel }

#[derive(Default)]
pub struct ActiveImport(Mutex<Option<(String, mpsc::UnboundedSender<ImportAction>)>>);
impl ActiveImport {
    pub fn cancel_all(&self) {
        if let Ok(mut slot) = self.0.lock() && let Some((_, tx)) = slot.take() { let _ = tx.send(ImportAction::Cancel); }
    }
}

const SSRF_BLOCKED: &str = "Local and private network addresses cannot be imported.";

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() { return is_blocked_ipv4(v4); }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00
        || (seg0 & 0xffc0) == 0xfe80
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip { IpAddr::V4(v4) => is_blocked_ipv4(v4), IpAddr::V6(v6) => is_blocked_ipv6(v6) }
}

fn import_url(input: &str) -> Result<Url, String> {
    let url = Url::parse(input.trim()).map_err(|_| "Enter a full website address.")?;
    let Some(raw_host) = url.host_str() else {
        return Err("Use an http or https website address without login details.".into());
    };
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return Err("Use an http or https website address without login details.".into());
    }
    let trimmed = raw_host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed == "localhost"
        || trimmed.ends_with(".localhost")
        || trimmed.ends_with(".local")
        || trimmed.ends_with(".internal")
        || trimmed.ends_with(".home.arpa")
        || trimmed.parse::<IpAddr>().is_ok_and(is_blocked_ip)
    {
        return Err(SSRF_BLOCKED.into());
    }
    Ok(url)
}

#[cfg(windows)] const WEB_HELPER_BIN: &str = "cloak-web.exe";
#[cfg(not(windows))] const WEB_HELPER_BIN: &str = "cloak-web";

fn build_web_command(helper: &Path, args: &[String], headed_browse: bool) -> Command {
    #[cfg(target_os = "linux")]
    {
        if !headed_browse {
            let caps = cloak_core::probe_linux_sandbox_capabilities();
            if caps.bwrap_path.is_some() && caps.unprivileged_userns_allowed != Some(false) {
                let helper_dir = helper.parent().unwrap_or_else(|| Path::new("/")).to_path_buf();
                let mut policy = cloak_core::LinuxSandboxPolicy::local_inference_worker(helper_dir, std::path::PathBuf::from("/etc"), None);
                policy.read_only_paths.clear();
                if let Ok(std_cmd) = cloak_core::wrap_command_with_bwrap(&policy, helper, args) {
                    session_log::note("sandbox", "wrapping cloak-web with bubblewrap");
                    return Command::from(std_cmd);
                }
            }
            session_log::note("sandbox", format!("cloak-web running without bubblewrap: {}", caps.summary));
        }
        let mut cmd = Command::new(helper);
        cmd.args(args);
        cloak_core::configure_child_death_signal(cmd.as_std_mut());
        cmd
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = headed_browse;
        let mut cmd = Command::new(helper);
        cmd.args(args);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cloak_core::configure_child_death_signal(cmd.as_std_mut());
        cmd
    }
}

#[tauri::command]
pub async fn start_website_import(
    app: AppHandle, url: String, mode: ImportMode, events: Channel<ImportEvent>,
    active: State<'_, ActiveImport>, runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<String, String> {
    require_clearnet_allowed(runtime.door_state.config().security_profile(), "Website import")
        .map_err(|e| e.to_string())?;
    let url = import_url(&url)?;
    if let Some(host) = url.host_str() && let Some(port) = url.port_or_known_default()
        && let Ok(Ok(addrs)) = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host, port))).await
        && addrs.into_iter().any(|addr| is_blocked_ip(addr.ip()))
    {
        return Err(SSRF_BLOCKED.into());
    }
    let helper = app.path().resource_dir().map_err(noted("websites", TOOLS_MISSING))?.join("web-tools").join(WEB_HELPER_BIN);
    let mut args: Vec<String> = match mode {
        ImportMode::Page => vec!["import".into(), "--scope".into(), "page".into()],
        ImportMode::Site => vec!["import".into(), "--scope".into(), "site".into()],
        ImportMode::Browse => vec!["browse".into()],
    };
    args.extend(["--url".into(), url.as_str().to_string()]);
    let mut command = build_web_command(&helper, &args, matches!(mode, ImportMode::Browse));
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .kill_on_drop(true).spawn().map_err(|err| {
            session_log::note("websites", format!("starting cloak-web: {err:?}"));
            if err.kind() == ErrorKind::NotFound { TOOLS_MISSING } else { TOOLS_UNOPENED }
        })?;
    let job = child.id().and_then(|pid| cloak_core::ProcessJobObject::attach_pid(pid).ok());
    let (tx, rx) = mpsc::unbounded_channel();
    let id = Uuid::new_v4().to_string();
    *active.0.lock().map_err(noted("websites", RESTART))? = Some((id.clone(), tx));
    let task_id = id.clone();
    tauri::async_runtime::spawn(async move {
        let _job = job;
        let result = read_preview(child, rx, &events).await;
        if let Ok(mut slot) = app.state::<ActiveImport>().0.lock() && slot.as_ref().is_some_and(|(cur, _)| cur == &task_id) {
            slot.take();
        }
        match result {
            Ok(Some(preview)) => { let _ = events.send(ImportEvent::Preview { preview }); }
            Ok(None) => (),
            Err(message) => { let _ = events.send(ImportEvent::Failed { message }); }
        }
    });
    Ok(id)
}

async fn read_preview(mut child: Child, mut actions: mpsc::UnboundedReceiver<ImportAction>, events: &Channel<ImportEvent>) -> Result<Option<Preview>, String> {
    let unopened = |p: &str| { session_log::note("websites", format!("no {p} pipe to cloak-web")); TOOLS_UNOPENED };
    let mut input = child.stdin.take().ok_or_else(|| unopened("stdin"))?;
    let mut output = child.stdout.take().ok_or_else(|| unopened("stdout"))?;
    let errors = child.stderr.take().ok_or_else(|| unopened("stderr"))?;
    let read_output = async { let mut bytes = Vec::new(); output.read_to_end(&mut bytes).await?; Ok(bytes) };
    let read_errors = async {
        let (mut lines, mut last) = (BufReader::new(errors).lines(), String::new());
        while let Some(line) = lines.next_line().await? {
            if line == "READY" { let _ = events.send(ImportEvent::Ready); }
            else if !line.trim().is_empty() { last = line; }
        }
        Ok(last)
    };
    let wait = async {
        loop {
            tokio::select! {
                status = child.wait() => return status.map(Some),
                action = actions.recv() => match action {
                    Some(ImportAction::Capture) => input.write_all(b"save\n").await?,
                    Some(ImportAction::Cancel) | None => {
                        drop(input);
                        if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_err() { child.kill().await?; }
                        return Ok(None);
                    }
                }
            }
        }
    };
    let (bytes, error, status) = tokio::try_join!(read_output, read_errors, wait).map_err(noted::<std::io::Error>("websites", TOOLS_STOPPED))?;
    let Some(status) = status else { return Ok(None); };
    if !status.success() {
        return Err(if error.is_empty() { "The website could not be read. Check the address and try again.".into() } else { error });
    }
    let preview: Preview = serde_json::from_slice(&bytes).map_err(|_| "The website tools returned an unreadable preview.")?;
    if preview.pages.is_empty() {
        let w = preview.warnings.join(" ");
        return Err(if w.is_empty() { "No readable pages were found at this address.".into() } else { w });
    }
    Ok(Some(preview))
}

#[tauri::command]
pub fn control_website_import(active: State<'_, ActiveImport>, id: String, action: ImportAction) -> Result<(), String> {
    let slot = active.0.lock().map_err(noted("websites", RESTART))?;
    if let Some((current, tx)) = slot.as_ref() && current == &id {
        return tx.send(action).map_err(|_| "The website session has ended.".into());
    }
    match action { ImportAction::Cancel => Ok(()), ImportAction::Capture => Err("The website session has ended.".into()) }
}

fn library(data_dir: &Path) -> Result<Connection, String> {
    let db = Connection::open(data_dir.join("websites.sqlite3")).map_err(noted("websites", SHELF_UNREADABLE))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS websites (id TEXT PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, page_count INTEGER NOT NULL, saved_at TEXT NOT NULL, pages TEXT NOT NULL)")
        .map_err(noted("websites", SHELF_UNREADABLE))?;
    Ok(db)
}

async fn run_db<T: Send + 'static>(runtime: &CloakRuntime, f: impl FnOnce(&Path) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let dir = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || f(&dir)).await.map_err(noted("websites", INTERRUPTED))?
}

#[tauri::command]
pub async fn list_websites(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Vec<SavedWebsite>, String> {
    run_db(&runtime, |dir| {
        let db = library(dir)?;
        let mut q = db.prepare("SELECT id,url,title,page_count,saved_at FROM websites ORDER BY saved_at DESC,id").map_err(noted("websites", SHELF_UNREADABLE))?;
        q.query_map([], |r| Ok(SavedWebsite { id: r.get(0)?, url: r.get(1)?, title: r.get(2)?, page_count: r.get(3)?, saved_at: r.get(4)? }))
            .map_err(noted("websites", SHELF_UNREADABLE))?.collect::<rusqlite::Result<Vec<_>>>().map_err(noted("websites", SHELF_UNREADABLE))
    }).await
}

#[tauri::command]
pub async fn save_website(runtime: State<'_, Arc<CloakRuntime>>, id: String, preview: Preview) -> Result<(), String> {
    run_db(&runtime, move |dir| {
        let first = preview.pages.first().ok_or("There are no pages to save.")?;
        let pages = serde_json::to_string(&preview.pages).map_err(noted("websites", UNSAVED))?;
        library(dir)?.execute(
            "INSERT INTO websites (id,url,title,page_count,saved_at,pages) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO NOTHING",
            params![id, first.url, first.title, preview.pages.len(), Utc::now().to_rfc3339(), pages],
        ).map(|_| ()).map_err(noted("websites", UNSAVED))
    }).await
}

#[tauri::command]
pub async fn read_website(runtime: State<'_, Arc<CloakRuntime>>, id: String) -> Result<Vec<Page>, String> {
    run_db(&runtime, move |dir| {
        let pages: String = library(dir)?.query_row("SELECT pages FROM websites WHERE id=?1", [id], |r| r.get(0)).map_err(noted("websites", SHELF_UNREADABLE))?;
        serde_json::from_str(&pages).map_err(noted("websites", SHELF_UNREADABLE))
    }).await
}

#[tauri::command]
pub async fn remove_website(runtime: State<'_, Arc<CloakRuntime>>, id: String) -> Result<(), String> {
    run_db(&runtime, move |dir| {
        library(dir)?.execute("DELETE FROM websites WHERE id=?1", [id]).map(|_| ())
            .map_err(noted("websites", "Cloak couldn't remove this website. Try again."))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_url_rejects_ssrf_loopback_private_and_link_local_targets() {
        for blocked in [
            "http://127.0.0.1:8742/v1/models",
            "http://localhost:8080/",
            "https://sub.localhost/secret",
            "http://10.0.0.1/admin",
            "http://172.16.5.4/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]:8742/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "https://printer.local/",
            "http://metadata.google.internal/",
            "file:///etc/passwd",
            "https://user:pass@example.com/",
        ] {
            assert!(import_url(blocked).is_err(), "expected SSRF rejection for {blocked}");
        }
        assert!(import_url("https://example.com/docs").is_ok());
        assert!(import_url("http://93.184.216.34/page").is_ok());
    }
}
