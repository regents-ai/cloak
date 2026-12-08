//! Encrypted per-chat SQLite history (`chat-history.sqlite3`) with opt-in `chat_saving`
//! and sealed `continued_from` link metadata.

use std::path::Path;

use cloak_core::SecretStore;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize)] pub struct SavedChats { saving: bool, chats: Vec<SavedChat> }
camel_struct!(@ser pub struct SavedChat { id: String, created: i64, messages: Vec<Value>, continued_from: Option<ChatLink>, unreadable: bool });
#[derive(Debug, Clone, Serialize, Deserialize)] pub struct ChatLink { id: String, title: String }

const LINK: &str = "continued-from";

fn open(dir: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(dir.join("chat-history.sqlite3"))?;
    prepare(&mut db)?;
    Ok(db)
}

fn prepare(db: &mut Connection) -> rusqlite::Result<()> {
    db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.query_row::<i64, _, _>("PRAGMA user_version", [], |r| r.get(0))? == 0 {
        tx.execute_batch(
            "DROP TABLE IF EXISTS chat_messages; DROP TABLE IF EXISTS chat_session;
             CREATE TABLE chat_saving (singleton INTEGER PRIMARY KEY CHECK (singleton = 1));
             CREATE TABLE chats (id TEXT PRIMARY KEY NOT NULL, created INTEGER NOT NULL, continued_from BLOB);
             CREATE TABLE chat_messages (id TEXT PRIMARY KEY NOT NULL, chat TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE, sealed BLOB NOT NULL);
             PRAGMA user_version = 1;",
        )?;
    }
    tx.commit()
}

fn entropy(chat: &str, id: &str) -> Vec<u8> { format!("regents-cloak/chat/v1/{chat}/{id}").into_bytes() }
fn opened<T: DeserializeOwned>(plain: Option<Vec<u8>>) -> Option<T> { serde_json::from_slice(&plain?).ok() }

fn read(db: &mut Connection, unseal: impl Fn(&str, &str, &[u8]) -> Option<Vec<u8>>) -> rusqlite::Result<SavedChats> {
    let tx = db.transaction()?;
    let saving = tx.query_row("SELECT EXISTS (SELECT 1 FROM chat_saving)", [], |r| r.get(0))?;
    let chats: Vec<(String, i64, Option<Vec<u8>>)> = tx
        .prepare("SELECT id, created, continued_from FROM chats ORDER BY created DESC, rowid DESC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut sealed = tx.prepare("SELECT id, sealed FROM chat_messages WHERE chat = ? ORDER BY rowid")?;
    let chats = chats.into_iter().map(|(id, created, link)| {
        let messages: Option<Vec<Value>> = sealed.query_map([&id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?
            .map(|row| row.map(|(m, b)| opened(unseal(&id, &m, &b)))).collect::<rusqlite::Result<_>>()?;
        let continued_from = link.map_or(Some(None), |b| opened(unseal(&id, LINK, &b)).map(Some));
        Ok(match messages.zip(continued_from) {
            Some((messages, continued_from)) => SavedChat { id, created, messages, continued_from, unreadable: false },
            None => SavedChat { id, created, messages: Vec::new(), continued_from: None, unreadable: true },
        })
    }).collect::<rusqlite::Result<_>>()?;
    Ok(SavedChats { saving, chats })
}

fn create(db: &Connection, id: &str, created: i64, sealed_link: Option<&[u8]>) -> rusqlite::Result<bool> {
    Ok(db.execute("INSERT INTO chats(id, created, continued_from) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_saving)", params![id, created, sealed_link])? == 1)
}
fn delete(db: &Connection, id: &str) -> rusqlite::Result<()> { db.execute("DELETE FROM chats WHERE id = ?1", [id]).map(drop) }
fn set_saving(db: &mut Connection, saving: bool) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if saving { tx.execute("INSERT OR IGNORE INTO chat_saving(singleton) VALUES (1)", [])?; }
    else { tx.execute("DELETE FROM chats", [])?; tx.execute("DELETE FROM chat_saving", [])?; }
    tx.commit()
}
fn insert_message(db: &Connection, chat: &str, id: &str, sealed: &[u8]) -> rusqlite::Result<()> {
    db.execute("INSERT INTO chat_messages(id, chat, sealed) SELECT ?1, id, ?3 FROM chats WHERE id = ?2 ON CONFLICT(id) DO NOTHING", params![id, chat, sealed]).map(drop)
}

fn query_ids(db: &Connection, sql: &str, chat_id: Option<&str>) -> Vec<String> {
    let Ok(mut stmt) = db.prepare(sql) else { return Vec::new(); };
    match chat_id {
        Some(c) => stmt.query_map([c], |r| r.get(0)).and_then(|rows| rows.collect()).unwrap_or_default(),
        None => stmt.query_map([], |r| r.get(0)).and_then(|rows| rows.collect()).unwrap_or_default(),
    }
}

tauri_rt_cmd!(pub read_chats() -> Result<SavedChats, String>, |rt| {
    let (store, mut db) = (SecretStore::new(&rt.data_dir), open(&rt.data_dir).map_err(|e| e.to_string())?);
    read(&mut db, |chat, id, sealed| store.unprotect(sealed, &entropy(chat, id)).ok()).map_err(|e| e.to_string())
});

tauri_rt_cmd!(pub create_chat(id: String, created: i64, continued_from: Option<ChatLink>) -> Result<bool, String>, |rt| {
    let sealed_link = continued_from.map(|link| {
        let plain = serde_json::to_vec(&link).map_err(|e| e.to_string())?;
        SecretStore::new(&rt.data_dir).protect(&plain, &entropy(&id, LINK)).map_err(|e| e.to_string())
    }).transpose()?;
    create(&open(&rt.data_dir).map_err(|e| e.to_string())?, &id, created, sealed_link.as_deref()).map_err(|e| e.to_string())
});

tauri_rt_cmd!(pub delete_chat(id: String, turn_ids: Option<Vec<String>>) -> Result<(), String>, |rt| {
    rt.forget_chat_identity(&id);
    let db = open(&rt.data_dir).map_err(|e| e.to_string())?;
    let mut ids = query_ids(&db, "SELECT id FROM chat_messages WHERE chat = ?1", Some(&id));
    if let Some(extra) = turn_ids { ids.extend(extra); }
    delete(&db, &id).map_err(|e| e.to_string())?;
    rt.trust_state.remove_receipts_by_str(&ids);
    let _ = rt.shred_kv_cache_internal();
    Ok(())
});

tauri_rt_cmd!(pub set_chat_saving(saving: bool, turn_ids: Option<Vec<String>>) -> Result<(), String>, |rt| {
    let mut db = open(&rt.data_dir).map_err(|e| e.to_string())?;
    let mut saved_ids = if !saving { query_ids(&db, "SELECT id FROM chat_messages", None) } else { Vec::new() };
    if !saving && let Some(extra) = turn_ids { saved_ids.extend(extra); }
    set_saving(&mut db, saving).map_err(|e| e.to_string())?;
    if !saving {
        rt.trust_state.remove_receipts_by_str(&saved_ids);
        let _ = rt.shred_kv_cache_internal();
    }
    Ok(())
});

tauri_rt_cmd!(pub save_chat_message(chat: String, message: Value) -> Result<(), String>, |rt| {
    let id = message["id"].as_str().ok_or("Missing message ID")?;
    let plain = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
    let sealed = SecretStore::new(&rt.data_dir).protect(&plain, &entropy(&chat, id)).map_err(|e| e.to_string())?;
    insert_message(&open(&rt.data_dir).map_err(|e| e.to_string())?, &chat, id, &sealed).map_err(|e| e.to_string())
});

#[cfg(test)]
mod tests {
    use super::*;

    fn saving_db() -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db).unwrap();
        set_saving(&mut db, true).unwrap();
        db
    }

    #[test]
    fn a_message_for_a_deleted_chat_is_not_written() {
        let db = saving_db();
        assert!(create(&db, "a", 1, None).unwrap());
        delete(&db, "a").unwrap();
        insert_message(&db, "a", "late reply", b"sealed").unwrap();
        assert!(query_ids(&db, "SELECT id FROM chats", None).is_empty() && query_ids(&db, "SELECT id FROM chat_messages", None).is_empty());
    }

    #[test]
    fn deleting_a_chat_keeps_the_others() {
        let db = saving_db();
        for (chat, msg) in [("a", "a1"), ("b", "b1"), ("c", "c1")] {
            assert!(create(&db, chat, 1, None).unwrap());
            insert_message(&db, chat, msg, b"sealed").unwrap();
        }
        delete(&db, "b").unwrap();
        assert_eq!(query_ids(&db, "SELECT id FROM chats ORDER BY id", None), ["a", "c"]);
        assert_eq!(query_ids(&db, "SELECT id FROM chat_messages ORDER BY id", None), ["a1", "c1"]);
    }

    #[test]
    fn nothing_is_written_while_saving_is_off() {
        let mut db = saving_db();
        assert!(create(&db, "a", 1, None).unwrap());
        insert_message(&db, "a", "a1", b"sealed").unwrap();
        set_saving(&mut db, false).unwrap();
        assert!(query_ids(&db, "SELECT id FROM chats", None).is_empty() && query_ids(&db, "SELECT id FROM chat_messages", None).is_empty());
        assert!(!create(&db, "b", 2, None).unwrap());
        insert_message(&db, "b", "b1", b"sealed").unwrap();
        assert!(query_ids(&db, "SELECT id FROM chat_messages", None).is_empty());
    }
}
