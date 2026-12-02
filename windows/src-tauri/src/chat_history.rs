//! The Windows Chat tab owns one conversation. The presence of a saved session
//! is the opt-in. Its ID changes on clear so a late reply cannot restore it.
use cloak_core::SecretStore;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;

use super::CloakRuntime;

type Result<T> = std::result::Result<T, String>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    session_id: Option<String>,
    messages: Vec<Value>,
    unreadable: bool,
}

fn open(dir: &Path) -> Result<Connection> {
    let db = Connection::open(dir.join("chat-history.sqlite3")).map_err(|e| e.to_string())?;
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS chat_session (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             id TEXT NOT NULL UNIQUE
         );
         CREATE TABLE IF NOT EXISTS chat_messages (
             id TEXT PRIMARY KEY NOT NULL,
             session TEXT NOT NULL REFERENCES chat_session(id) ON DELETE CASCADE,
             sealed BLOB NOT NULL
         );",
    )
    .map_err(|e| e.to_string())?;
    Ok(db)
}

fn active(db: &Connection) -> Result<Option<String>> {
    db.query_row("SELECT id FROM chat_session", [], |row| row.get(0))
        .optional()
        .map_err(|e| e.to_string())
}

fn entropy(session: &str, id: &str) -> Vec<u8> {
    format!("regents-cloak/chat/v1/{session}/{id}").into_bytes()
}

#[tauri::command]
pub async fn read_chat_history(runtime: State<'_, Arc<CloakRuntime>>) -> Result<History> {
    let mut db = open(&runtime.data_dir)?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    let session_id = active(&tx)?;
    let mut messages = Vec::new();
    let mut unreadable = false;
    if let Some(session) = &session_id {
        let store = SecretStore::new(&runtime.data_dir);
        let mut q = tx
            .prepare("SELECT id, sealed FROM chat_messages WHERE session = ? ORDER BY rowid")
            .map_err(|e| e.to_string())?;
        let mut rows = q.query([session]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id: String = row.get(0).map_err(|e| e.to_string())?;
            let sealed: Vec<u8> = row.get(1).map_err(|e| e.to_string())?;
            let message = store
                .unprotect(&sealed, &entropy(session, &id))
                .ok()
                .and_then(|plain| serde_json::from_slice(&plain).ok());
            match message {
                Some(message) => messages.push(message),
                None => unreadable = true,
            }
        }
    }
    Ok(History {
        session_id,
        messages,
        unreadable,
    })
}

#[tauri::command]
pub async fn change_chat_history(
    runtime: State<'_, Arc<CloakRuntime>>,
    saving: Option<bool>,
) -> Result<Option<String>> {
    let mut db = open(&runtime.data_dir)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let previous = active(&tx)?;
    let keep_saving = saving.unwrap_or(previous.is_some());
    if saving.is_some() && keep_saving == previous.is_some() {
        return Ok(previous);
    }
    tx.execute("DELETE FROM chat_session", [])
        .map_err(|e| e.to_string())?;
    let session = keep_saving.then(|| Uuid::new_v4().to_string());
    if let Some(id) = &session {
        tx.execute("INSERT INTO chat_session(singleton, id) VALUES(1, ?)", [id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(session)
}

#[tauri::command]
pub async fn save_chat_message(
    runtime: State<'_, Arc<CloakRuntime>>,
    session_id: String,
    message: Value,
) -> Result<()> {
    let id = message["id"].as_str().ok_or("Missing message ID")?;
    let plain = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
    let sealed = SecretStore::new(&runtime.data_dir)
        .protect(&plain, &entropy(&session_id, id))
        .map_err(|e| e.to_string())?;
    open(&runtime.data_dir)?
        .execute(
            "INSERT INTO chat_messages(id, session, sealed)
         SELECT ?1, id, ?3 FROM chat_session WHERE id = ?2 ON CONFLICT(id) DO NOTHING",
            params![id, session_id, sealed],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}
