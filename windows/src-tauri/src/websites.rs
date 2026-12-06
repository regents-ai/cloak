//! Explicit website imports and on-device snapshots for the Windows desktop.
use std::io::ErrorKind;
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

use super::{CloakRuntime, noted, session_log};

const TOOLS_MISSING: &str = "The website tools are missing. Reinstall Cloak to use website import.";
const TOOLS_UNOPENED: &str =
    "Cloak couldn't open the website tools. Restart Cloak, then try again.";
const TOOLS_STOPPED: &str = "The website tools stopped before they finished. Try again.";
const RESTART: &str = "Cloak needs to restart. Quit Cloak, then open it again.";
const INTERRUPTED: &str = "Cloak was interrupted. Try again.";
const SHELF_UNREADABLE: &str =
    "Cloak couldn't read your saved websites. Restart Cloak, then try again.";
const UNSAVED: &str = "Cloak couldn't save this website. Try again.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportMode {
    Page,
    Site,
    Browse,
}

#[derive(Deserialize, Serialize)]
pub struct Page {
    url: String,
    title: String,
    text: String,
}

#[derive(Deserialize, Serialize)]
pub struct Preview {
    pages: Vec<Page>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedWebsite {
    id: String,
    url: String,
    title: String,
    page_count: usize,
    saved_at: String,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImportEvent {
    Ready,
    Preview { preview: Preview },
    Failed { message: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportAction {
    Capture,
    Cancel,
}

#[derive(Default)]
pub struct ActiveImport(Mutex<Option<(String, mpsc::UnboundedSender<ImportAction>)>>);

impl ActiveImport {
    pub fn cancel_all(&self) {
        if let Ok(mut slot) = self.0.lock()
            && let Some((_, tx)) = slot.take()
        {
            let _ = tx.send(ImportAction::Cancel);
        }
    }
}

fn import_url(input: &str) -> Result<Url, String> {
    let url = Url::parse(input.trim()).map_err(|_| "Enter a full website address.")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Use an http or https website address without login details.".into());
    }
    Ok(url)
}

#[cfg(windows)]
const WEB_HELPER_BIN: &str = "cloak-web.exe";
#[cfg(not(windows))]
const WEB_HELPER_BIN: &str = "cloak-web";

#[tauri::command]
pub async fn start_website_import(
    app: AppHandle,
    url: String,
    mode: ImportMode,
    events: Channel<ImportEvent>,
    active: State<'_, ActiveImport>,
) -> Result<String, String> {
    let url = import_url(&url)?;
    let helper = app
        .path()
        .resource_dir()
        .map_err(noted("websites", TOOLS_MISSING))?
        .join("web-tools")
        .join(WEB_HELPER_BIN);
    let mut command = Command::new(helper);
    match mode {
        ImportMode::Page => command.args(["import", "--scope", "page"]),
        ImportMode::Site => command.args(["import", "--scope", "site"]),
        ImportMode::Browse => command.arg("browse"),
    };
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW for this console helper.
    cloak_core::configure_child_death_signal(command.as_std_mut());
    let child = command
        .args(["--url", url.as_str()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            session_log::note("websites", format!("starting cloak-web: {err:?}"));
            if err.kind() == ErrorKind::NotFound {
                TOOLS_MISSING
            } else {
                TOOLS_UNOPENED
            }
        })?;
    let job = child
        .id()
        .and_then(|pid| cloak_core::ProcessJobObject::attach_pid(pid).ok());
    let (tx, rx) = mpsc::unbounded_channel();
    let id = Uuid::new_v4().to_string();
    *active.0.lock().map_err(noted("websites", RESTART))? = Some((id.clone(), tx));
    let task_id = id.clone();
    tauri::async_runtime::spawn(async move {
        let _job = job;
        let result = read_preview(child, rx, &events).await;
        if let Ok(mut slot) = app.state::<ActiveImport>().0.lock()
            && slot
                .as_ref()
                .is_some_and(|(current, _)| current == &task_id)
        {
            slot.take();
        }
        match result {
            Ok(Some(preview)) => {
                let _ = events.send(ImportEvent::Preview { preview });
            }
            Ok(None) => (),
            Err(message) => {
                let _ = events.send(ImportEvent::Failed { message });
            }
        }
    });
    Ok(id)
}

async fn read_preview(
    mut child: Child,
    mut actions: mpsc::UnboundedReceiver<ImportAction>,
    events: &Channel<ImportEvent>,
) -> Result<Option<Preview>, String> {
    let unopened = |pipe: &str| {
        session_log::note("websites", format!("no {pipe} pipe to cloak-web"));
        TOOLS_UNOPENED
    };
    let mut input = child.stdin.take().ok_or_else(|| unopened("stdin"))?;
    let mut output = child.stdout.take().ok_or_else(|| unopened("stdout"))?;
    let errors = child.stderr.take().ok_or_else(|| unopened("stderr"))?;
    let read_output = async {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).await?;
        Ok(bytes)
    };
    let read_errors = async {
        let mut lines = BufReader::new(errors).lines();
        let mut last = String::new();
        while let Some(line) = lines.next_line().await? {
            if line == "READY" {
                let _ = events.send(ImportEvent::Ready);
            } else if !line.trim().is_empty() {
                last = line;
            }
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
                        if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_err() {
                            child.kill().await?;
                        }
                        return Ok(None);
                    }
                }
            }
        }
    };
    let (bytes, error, status) = tokio::try_join!(read_output, read_errors, wait)
        .map_err(noted::<std::io::Error>("websites", TOOLS_STOPPED))?;
    let Some(status) = status else {
        return Ok(None);
    };
    if !status.success() {
        return Err(if error.is_empty() {
            "The website could not be read. Check the address and try again.".into()
        } else {
            error
        });
    }
    let preview: Preview = serde_json::from_slice(&bytes)
        .map_err(|_| "The website tools returned an unreadable preview.")?;
    if preview.pages.is_empty() {
        let warning = preview.warnings.join(" ");
        return Err(if warning.is_empty() {
            "No readable pages were found at this address.".into()
        } else {
            warning
        });
    }
    Ok(Some(preview))
}

#[tauri::command]
pub fn control_website_import(
    active: State<'_, ActiveImport>,
    id: String,
    action: ImportAction,
) -> Result<(), String> {
    let slot = active.0.lock().map_err(noted("websites", RESTART))?;
    if let Some((current, tx)) = slot.as_ref()
        && current == &id
    {
        return tx
            .send(action)
            .map_err(|_| "The website session has ended.".into());
    }
    match action {
        ImportAction::Cancel => Ok(()),
        ImportAction::Capture => Err("The website session has ended.".into()),
    }
}

fn library(data_dir: &Path) -> Result<Connection, String> {
    let db = Connection::open(data_dir.join("websites.sqlite3"))
        .map_err(noted("websites", SHELF_UNREADABLE))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS websites (
        id TEXT PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL,
        page_count INTEGER NOT NULL, saved_at TEXT NOT NULL, pages TEXT NOT NULL
    )",
    )
    .map_err(noted("websites", SHELF_UNREADABLE))?;
    Ok(db)
}

#[tauri::command]
pub async fn list_websites(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<SavedWebsite>, String> {
    let dir = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let db = library(&dir)?;
        let mut query = db
            .prepare(
                "SELECT id,url,title,page_count,saved_at FROM websites ORDER BY saved_at DESC,id",
            )
            .map_err(noted("websites", SHELF_UNREADABLE))?;
        query
            .query_map([], |r| {
                Ok(SavedWebsite {
                    id: r.get(0)?,
                    url: r.get(1)?,
                    title: r.get(2)?,
                    page_count: r.get(3)?,
                    saved_at: r.get(4)?,
                })
            })
            .map_err(noted("websites", SHELF_UNREADABLE))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(noted("websites", SHELF_UNREADABLE))
    })
    .await
    .map_err(noted("websites", INTERRUPTED))?
}

#[tauri::command]
pub async fn save_website(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: String,
    preview: Preview,
) -> Result<(), String> {
    let dir = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let first = preview.pages.first().ok_or("There are no pages to save.")?;
        let pages = serde_json::to_string(&preview.pages).map_err(noted("websites", UNSAVED))?;
        library(&dir)?
            .execute(
                "INSERT INTO websites (id,url,title,page_count,saved_at,pages)
            VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO NOTHING",
                params![
                    id,
                    first.url,
                    first.title,
                    preview.pages.len(),
                    Utc::now().to_rfc3339(),
                    pages
                ],
            )
            .map(|_| ())
            .map_err(noted("websites", UNSAVED))
    })
    .await
    .map_err(noted("websites", INTERRUPTED))?
}

#[tauri::command]
pub async fn read_website(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: String,
) -> Result<Vec<Page>, String> {
    let dir = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let pages: String = library(&dir)?
            .query_row("SELECT pages FROM websites WHERE id=?1", [id], |r| r.get(0))
            .map_err(noted("websites", SHELF_UNREADABLE))?;
        serde_json::from_str(&pages).map_err(noted("websites", SHELF_UNREADABLE))
    })
    .await
    .map_err(noted("websites", INTERRUPTED))?
}

#[tauri::command]
pub async fn remove_website(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: String,
) -> Result<(), String> {
    let dir = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        library(&dir)?
            .execute("DELETE FROM websites WHERE id=?1", [id])
            .map(|_| ())
            .map_err(noted(
                "websites",
                "Cloak couldn't remove this website. Try again.",
            ))
    })
    .await
    .map_err(noted("websites", INTERRUPTED))?
}
