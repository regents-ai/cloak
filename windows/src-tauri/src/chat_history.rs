//! The Windows Chat tab keeps several chats. The one row in `chat_saving` is
//! the "Save chat history" opt-in; turning it off deletes every saved chat.
//! A chat is written with its first saved message, each message is sealed for
//! its chat, and a message for a chat that is gone inserts nothing. A chat
//! continued from a local chat keeps a sealed link to it.
use cloak_core::SecretStore;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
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

/// A chat with any message or link Windows can't open is unreadable and
/// carries neither.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedChat {
    id: String,
    created: i64,
    messages: Vec<Value>,
    continued_from: Option<ChatLink>,
    unreadable: bool,
}

/// The local chat a cloud chat was continued from, as it was titled then.
#[derive(Serialize, Deserialize)]
pub struct ChatLink {
    id: String,
    title: String,
}

/// Seals a chat's link apart from its messages, whose ids are UUIDs.
const LINK: &str = "continued-from";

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
                 created INTEGER NOT NULL,
                 continued_from BLOB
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

/// Reads unsealed JSON, or `None` when it could not be unsealed or read.
fn opened<T: DeserializeOwned>(plain: Option<Vec<u8>>) -> Option<T> {
    serde_json::from_slice(&plain?).ok()
}

/// Newest chat first, each chat's messages in the order they were saved.
/// `unseal` gives the plain bytes sealed for a chat and an id.
fn read(
    db: &mut Connection,
    unseal: impl Fn(&str, &str, &[u8]) -> Option<Vec<u8>>,
) -> rusqlite::Result<SavedChats> {
    let tx = db.transaction()?;
    let saving = tx.query_row("SELECT EXISTS (SELECT 1 FROM chat_saving)", [], |row| {
        row.get(0)
    })?;
    let chats = tx
        .prepare("SELECT id, created, continued_from FROM chats ORDER BY created DESC, rowid DESC")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(String, i64, Option<Vec<u8>>)>>>()?;
    let mut sealed =
        tx.prepare("SELECT id, sealed FROM chat_messages WHERE chat = ? ORDER BY rowid")?;
    let chats = chats
        .into_iter()
        .map(|(id, created, link)| {
            let messages: Option<Vec<Value>> = sealed
                .query_map([&id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                })?
                .map(|row| row.map(|(message, bytes)| opened(unseal(&id, &message, &bytes))))
                .collect::<rusqlite::Result<_>>()?;
            let continued_from = link.map_or(Some(None), |bytes| {
                opened(unseal(&id, LINK, &bytes)).map(Some)
            });
            Ok(match messages.zip(continued_from) {
                Some((messages, continued_from)) => SavedChat {
                    id,
                    created,
                    messages,
                    continued_from,
                    unreadable: false,
                },
                None => SavedChat {
                    id,
                    created,
                    messages: Vec::new(),
                    continued_from: None,
                    unreadable: true,
                },
            })
        })
        .collect::<rusqlite::Result<_>>()?;
    Ok(SavedChats { saving, chats })
}

/// Writes the chat only while saving is on, and says whether it did.
fn create(
    db: &Connection,
    id: &str,
    created: i64,
    sealed_link: Option<&[u8]>,
) -> rusqlite::Result<bool> {
    let inserted = db.execute(
        "INSERT INTO chats(id, created, continued_from)
         SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_saving)",
        params![id, created, sealed_link],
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
        store.unprotect(sealed, &entropy(chat, id)).ok()
    })
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_chat(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: String,
    created: i64,
    continued_from: Option<ChatLink>,
) -> Result<bool> {
    let sealed_link = continued_from
        .map(|link| {
            let plain = serde_json::to_vec(&link).map_err(|e| e.to_string())?;
            SecretStore::new(&runtime.data_dir)
                .protect(&plain, &entropy(&id, LINK))
                .map_err(|e| e.to_string())
        })
        .transpose()?;
    let db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    create(&db, &id, created, sealed_link.as_deref()).map_err(|e| e.to_string())
}

fn message_ids_for_chat(db: &Connection, chat_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT id FROM chat_messages WHERE chat = ?1")?;
    let rows = stmt.query_map([chat_id], |row| row.get(0))?;
    rows.collect()
}

fn all_saved_message_ids(db: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT id FROM chat_messages")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect()
}

#[tauri::command]
pub async fn delete_chat(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: String,
    turn_ids: Option<Vec<String>>,
) -> Result<()> {
    runtime.forget_chat_identity(&id);
    let db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    let mut ids = message_ids_for_chat(&db, &id).unwrap_or_default();
    if let Some(extra) = turn_ids {
        ids.extend(extra);
    }
    delete(&db, &id).map_err(|e| e.to_string())?;
    runtime.trust_state.remove_receipts_by_str(&ids);
    let _ = runtime.shred_kv_cache_internal();
    Ok(())
}

#[tauri::command]
pub async fn set_chat_saving(
    runtime: State<'_, Arc<CloakRuntime>>,
    saving: bool,
    turn_ids: Option<Vec<String>>,
) -> Result<()> {
    let mut db = open(&runtime.data_dir).map_err(|e| e.to_string())?;
    let mut saved_ids = if !saving {
        all_saved_message_ids(&db).unwrap_or_default()
    } else {
        Vec::new()
    };
    if !saving
        && let Some(extra) = turn_ids
    {
        saved_ids.extend(extra);
    }
    set_saving(&mut db, saving).map_err(|e| e.to_string())?;
    if !saving {
        runtime.trust_state.remove_receipts_by_str(&saved_ids);
        let _ = runtime.shred_kv_cache_internal();
    }
    Ok(())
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
        assert!(create(&db, "a", 1, None).unwrap());
        delete(&db, "a").unwrap();
        insert_message(&db, "a", "late reply", b"sealed").unwrap();
        assert!(ids(&db, "SELECT id FROM chats").is_empty());
        assert!(ids(&db, "SELECT id FROM chat_messages").is_empty());
    }

    #[test]
    fn deleting_a_chat_keeps_the_others() {
        let db = saving_db();
        for (chat, message) in [("a", "a1"), ("b", "b1"), ("c", "c1")] {
            assert!(create(&db, chat, 1, None).unwrap());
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
        assert!(create(&db, "a", 1, None).unwrap());
        insert_message(&db, "a", "a1", b"sealed").unwrap();
        set_saving(&mut db, false).unwrap();
        assert!(ids(&db, "SELECT id FROM chats").is_empty());
        assert!(ids(&db, "SELECT id FROM chat_messages").is_empty());
        assert!(!create(&db, "b", 2, None).unwrap());
        insert_message(&db, "b", "b1", b"sealed").unwrap();
        assert!(ids(&db, "SELECT id FROM chat_messages").is_empty());
    }
}
