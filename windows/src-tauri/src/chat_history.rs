//! Encrypted per-chat SQLite history (`chat-history.sqlite3`) with opt-in `chat_saving`
//! and sealed `continued_from` link metadata.

use std::{collections::HashMap, path::Path, time::Duration};
use cloak_core::SecretStore;
use rusqlite::{Connection, TransactionBehavior, params, params_from_iter};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

#[derive(Serialize)] pub struct SavedChats { saving: bool, chats: Vec<SavedChat> }
camel_struct!(@ser pub struct SavedChat { id: String, created: i64, messages: Vec<Value>, continued_from: Option<ChatLink>, unreadable: bool });
#[derive(Debug, Clone, Serialize, Deserialize)] pub struct ChatLink { id: String, title: String }

const LINK: &str = "continued-from";
fn err_s<T, E: ToString>(r: Result<T, E>) -> Result<T, String> { r.map_err(|e| e.to_string()) }
fn entropy(chat: &str, id: &str) -> Vec<u8> { format!("regents-cloak/chat/v1/{chat}/{id}").into_bytes() }
fn opened<T: DeserializeOwned>(plain: Option<Vec<u8>>) -> Option<T> { serde_json::from_slice(&plain?).ok() }

fn open_db(dir: &Path) -> Result<Connection, String> {
    let mut db = err_s(Connection::open(dir.join("chat-history.sqlite3")))?;
    err_s(db.busy_timeout(Duration::from_secs(5)))?;
    err_s(prepare(&mut db))?;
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
    tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_chat_messages_chat ON chat_messages(chat);")?;
    tx.commit()
}

fn seal_json(dir: &Path, chat: &str, id: &str, val: &impl Serialize) -> Result<Vec<u8>, String> {
    let plain = err_s(serde_json::to_vec(val))?;
    err_s(SecretStore::new(dir).protect(&plain, &entropy(chat, id)))
}

fn read(db: &mut Connection, unseal: impl Fn(&str, &str, &[u8]) -> Option<Vec<u8>>) -> rusqlite::Result<SavedChats> {
    let tx = db.transaction()?;
    let saving = tx.query_row("SELECT EXISTS (SELECT 1 FROM chat_saving)", [], |r| r.get(0))?;
    let chats: Vec<(String, i64, Option<Vec<u8>>)> = tx.prepare("SELECT id, created, continued_from FROM chats ORDER BY created DESC, rowid DESC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut by_chat: HashMap<String, Vec<(String, Vec<u8>)>> = HashMap::new();
    for row in tx.prepare("SELECT chat, id, sealed FROM chat_messages ORDER BY rowid")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)))?
    {
        let (chat, id, blob) = row?;
        by_chat.entry(chat).or_default().push((id, blob));
    }
    let chats = chats.into_iter().map(|(id, created, link)| {
        let messages: Option<Vec<Value>> = by_chat.remove(&id).unwrap_or_default().into_iter()
            .map(|(m, b)| opened(unseal(&id, &m, &b))).collect();
        let continued_from = link.map_or(Some(None), |b| opened(unseal(&id, LINK, &b)).map(Some));
        match messages.zip(continued_from) {
            Some((messages, continued_from)) => SavedChat { id, created, messages, continued_from, unreadable: false },
            None => SavedChat { id, created, messages: Vec::new(), continued_from: None, unreadable: true },
        }
    }).collect();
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
    db.prepare(sql).and_then(|mut s| s.query_map(params_from_iter(chat_id), |r| r.get(0))?.collect()).unwrap_or_default()
}

blocking_rt_cmd!(pub read_chats() -> Result<SavedChats, String>, |rt| {
    let (store, mut db) = (SecretStore::new(&rt.data_dir), open_db(&rt.data_dir)?);
    err_s(read(&mut db, |chat, id, sealed| store.unprotect(sealed, &entropy(chat, id)).ok()))
});
blocking_rt_cmd!(pub create_chat(id: String, created: i64, continued_from: Option<ChatLink>) -> Result<bool, String>, |rt| {
    let sealed_link = continued_from.as_ref().map(|link| seal_json(&rt.data_dir, &id, LINK, link)).transpose()?;
    err_s(create(&open_db(&rt.data_dir)?, &id, created, sealed_link.as_deref()))
});
blocking_rt_cmd!(pub delete_chat(id: String, turn_ids: Option<Vec<String>>) -> Result<(), String>, |rt| {
    rt.forget_chat_identity(&id);
    let db = open_db(&rt.data_dir)?;
    let mut ids = query_ids(&db, "SELECT id FROM chat_messages WHERE chat = ?1", Some(&id));
    if let Some(extra) = turn_ids { ids.extend(extra); }
    err_s(delete(&db, &id))?;
    crate::near_traces::remove_exported_trace_if_present(&rt.data_dir, &id);
    rt.trust_state.remove_receipts_by_str(&ids);
    let _ = rt.shred_kv_cache_internal();
    Ok(())
});
blocking_rt_cmd!(pub set_chat_saving(saving: bool, turn_ids: Option<Vec<String>>) -> Result<(), String>, |rt| {
    let mut db = open_db(&rt.data_dir)?;
    let mut saved_ids = if !saving { query_ids(&db, "SELECT id FROM chat_messages", None) } else { Vec::new() };
    if !saving && let Some(extra) = turn_ids { saved_ids.extend(extra); }
    err_s(set_saving(&mut db, saving))?;
    if !saving {
        crate::near_traces::remove_all_exported_traces_if_present(&rt.data_dir);
        rt.trust_state.remove_receipts_by_str(&saved_ids);
        let _ = rt.shred_kv_cache_internal();
    }
    Ok(())
});
blocking_rt_cmd!(pub save_chat_message(chat: String, message: Value) -> Result<(), String>, |rt| {
    let id = message["id"].as_str().ok_or("Missing message ID")?;
    let sealed = seal_json(&rt.data_dir, &chat, id, &message)?;
    err_s(insert_message(&open_db(&rt.data_dir)?, &chat, id, &sealed))
});

#[cfg(test)]
mod tests {
    use super::*;

    fn saving_db() -> Connection { let mut db = Connection::open_in_memory().unwrap(); prepare(&mut db).unwrap(); set_saving(&mut db, true).unwrap(); db }
    fn rows(db: &Connection, tbl: &str) -> Vec<String> { query_ids(db, &format!("SELECT id FROM {tbl} ORDER BY id"), None) }

    #[test]
    fn chat_history_respects_deletions_and_saving_toggle() {
        let db = saving_db();
        assert!(create(&db, "a", 1, None).unwrap());
        delete(&db, "a").unwrap();
        insert_message(&db, "a", "late reply", b"sealed").unwrap();
        assert!(rows(&db, "chats").is_empty() && rows(&db, "chat_messages").is_empty());

        let mut db2 = saving_db();
        let idx: String = db2.query_row("SELECT name FROM sqlite_master WHERE type='index' AND name='idx_chat_messages_chat'", [], |r| r.get(0)).unwrap();
        assert_eq!(idx, "idx_chat_messages_chat");
        for (c, m) in [("a", "a1"), ("b", "b1"), ("c", "c1")] { assert!(create(&db2, c, 1, None).unwrap()); insert_message(&db2, c, m, b"{\"id\":1}").unwrap(); }
        delete(&db2, "b").unwrap();
        assert_eq!((rows(&db2, "chats"), rows(&db2, "chat_messages")), (vec!["a".into(), "c".into()], vec!["a1".into(), "c1".into()]));
        let loaded = read(&mut db2, |_, _, b| Some(b.to_vec())).unwrap();
        assert_eq!(loaded.chats.iter().map(|c| (c.id.as_str(), c.messages.len())).collect::<Vec<_>>(), vec![("c", 1), ("a", 1)]);

        let mut db3 = saving_db();
        assert!(create(&db3, "a", 1, None).unwrap());
        insert_message(&db3, "a", "a1", b"sealed").unwrap();
        set_saving(&mut db3, false).unwrap();
        assert!(rows(&db3, "chats").is_empty() && rows(&db3, "chat_messages").is_empty());
        assert!(!create(&db3, "b", 2, None).unwrap());
        insert_message(&db3, "b", "b1", b"sealed").unwrap();
        assert!(rows(&db3, "chat_messages").is_empty());
    }
}
