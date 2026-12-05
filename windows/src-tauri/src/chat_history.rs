//! The Windows Chat tab keeps several chats. The one row in `chat_saving` is
//! the "Save chat history" opt-in; turning it off deletes every saved chat.
//! A chat is written with its first saved message, each message is sealed for
//! its chat, and a message for a chat that is gone inserts nothing.
use cloak_core::SecretStore;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use tauri::State;

use super::CloakRuntime;

type Result<T> = std::result::Result<T, String>;

#[derive(Serialize)]
pub struct SavedChats {
    saving: bool,
    chats: Vec<SavedChat>,
}

/// A chat with any message Windows can't open is unreadable and carries none.
#[derive(Serialize)]
pub struct SavedChat {
    id: String,
    created: i64,
    messages: Vec<Value>,
    unreadable: bool,
}

fn open(dir: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(dir.join("chat-history.sqlite3"))?;
    prepare(&mut db)?;
    Ok(db)
}

/// The single-chat tables never shipped, so the first open drops them.
fn prepare(db: &mut Connection) -> rusqlite::Result<()> {
    db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        tx.execute_batch(
            "DROP TABLE IF EXISTS chat_messages;
             DROP TABLE IF EXISTS chat_session;
             CREATE TABLE chat_saving (
                 singleton INTEGER PRIMARY KEY CHECK (singleton = 1)
             );
             CREATE TABLE chats (
                 id TEXT PRIMARY KEY NOT NULL,
                 created INTEGER NOT NULL
             );
             CREATE TABLE chat_messages (
                 id TEXT PRIMARY KEY NOT NULL,
                 chat TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                 sealed BLOB NOT NULL
             );
             PRAGMA user_version = 1;",
        )?;
    }
    tx.commit()
}

fn entropy(chat: &str, id: &str) -> Vec<u8> {
    format!("regents-cloak/chat/v1/{chat}/{id}").into_bytes()
}

/// Newest chat first, each chat's messages in the order they were saved.
fn read(
    db: &mut Connection,
    unseal: impl Fn(&str, &str, &[u8]) -> Option<Value>,
) -> rusqlite::Result<SavedChats> {
    let tx = db.transaction()?;
    let saving = tx.query_row("SELECT EXISTS (SELECT 1 FROM chat_saving)", [], |row| {
        row.get(0)
    })?;
    let chats = tx
        .prepare("SELECT id, created FROM chats ORDER BY created DESC, rowid DESC")?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, i64)>>>()?;
    let mut sealed =
        tx.prepare("SELECT id, sealed FROM chat_messages WHERE chat = ? ORDER BY rowid")?;
    let chats = chats
        .into_iter()
        .map(|(id, created)| {
            let messages: Option<Vec<Value>> = sealed
                .query_map([&id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                })?
                .map(|row| row.map(|(message, bytes)| unseal(&id, &message, &bytes)))
                .collect::<rusqlite::Result<_>>()?;
            Ok(SavedChat {
                unreadable: messages.is_none(),
                messages: messages.unwrap_or_default(),
                id,
                created,
            })
        })
        .collect::<rusqlite::Result<_>>()?;
    Ok(SavedChats { saving, chats })
}

/// Writes the chat only while saving is on, and says whether it did.
fn create(db: &Connection, id: &str, created: i64) -> rusqlite::Result<bool> {
    let inserted = db.execute(
        "INSERT INTO chats(id, created) SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM chat_saving)",
        params![id, created],
    )?;
    Ok(inserted == 1)
}

fn delete(db: &Connection, id: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM chats WHERE id = ?1", [id])
        .map(drop)
}

fn set_saving(db: &mut Connection, saving: bool) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if saving {
        tx.execute(
            "INSERT OR IGNORE INTO chat_saving(singleton) VALUES (1)",
            [],
        )?;
    } else {
        tx.execute("DELETE FROM chats", [])?;
        tx.execute("DELETE FROM chat_saving", [])?;
    }
    tx.commit()
}

fn insert_message(db: &Connection, chat: &str, id: &str, sealed: &[u8]) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO chat_messages(id, chat, sealed)
         SELECT ?1, id, ?3 FROM chats WHERE id = ?2 ON CONFLICT(id) DO NOTHING",
        params![id, chat, sealed],
    )
    .map(drop)
}

#[tauri::command]
pub async fn read_chats(runtime: State<'_, Arc<CloakRuntime>>) -> Result<SavedChats> {
    let store = SecretStore::new(&runtime.data_dir);
    let mut db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    read(&mut db, |chat, id, sealed| {
        let plain = store.unprotect(sealed, &entropy(chat, id)).ok()?;
        serde_json::from_slice(&plain).ok()
    })
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_chat(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: String,
    created: i64,
) -> Result<bool> {
    let db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    create(&db, &id, created).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_chat(runtime: State<'_, Arc<CloakRuntime>>, id: String) -> Result<()> {
    let db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    delete(&db, &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_chat_saving(runtime: State<'_, Arc<CloakRuntime>>, saving: bool) -> Result<()> {
    let mut db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    set_saving(&mut db, saving).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_chat_message(
    runtime: State<'_, Arc<CloakRuntime>>,
    chat: String,
    message: Value,
) -> Result<()> {
    let id = message["id"].as_str().ok_or("Missing message ID")?;
    let plain = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
    let sealed = SecretStore::new(&runtime.data_dir)
        .protect(&plain, &entropy(&chat, id))
        .map_err(|e| e.to_string())?;
    let db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    insert_message(&db, &chat, id, &sealed).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saving_db() -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db).unwrap();
        set_saving(&mut db, true).unwrap();
        db
    }

    fn ids(db: &Connection, sql: &str) -> Vec<String> {
        db.prepare(sql)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_message_for_a_deleted_chat_is_not_written() {
        let db = saving_db();
        assert!(create(&db, "a", 1).unwrap());
        delete(&db, "a").unwrap();
        insert_message(&db, "a", "late reply", b"sealed").unwrap();
        assert!(ids(&db, "SELECT id FROM chats").is_empty());
        assert!(ids(&db, "SELECT id FROM chat_messages").is_empty());
    }

    #[test]
    fn deleting_a_chat_keeps_the_others() {
        let db = saving_db();
        for (chat, message) in [("a", "a1"), ("b", "b1"), ("c", "c1")] {
            assert!(create(&db, chat, 1).unwrap());
            insert_message(&db, chat, message, b"sealed").unwrap();
        }
        delete(&db, "b").unwrap();
        assert_eq!(ids(&db, "SELECT id FROM chats ORDER BY id"), ["a", "c"]);
        assert_eq!(
            ids(&db, "SELECT id FROM chat_messages ORDER BY id"),
            ["a1", "c1"]
        );
    }

    #[test]
    fn nothing_is_written_while_saving_is_off() {
        let mut db = saving_db();
        assert!(create(&db, "a", 1).unwrap());
        insert_message(&db, "a", "a1", b"sealed").unwrap();
        set_saving(&mut db, false).unwrap();
        assert!(ids(&db, "SELECT id FROM chats").is_empty());
        assert!(ids(&db, "SELECT id FROM chat_messages").is_empty());
        assert!(!create(&db, "b", 2).unwrap());
        insert_message(&db, "b", "b1", b"sealed").unwrap();
        assert!(ids(&db, "SELECT id FROM chat_messages").is_empty());
    }
}
