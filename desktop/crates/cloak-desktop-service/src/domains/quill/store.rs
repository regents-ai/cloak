//! The database sees only ordering, opaque identifiers and sealed payload sizes.
use super::{Event, Record};
use crate::domains::host_fs_ops::{open_owner_sqlite, with_immediate_tx};
use cloak_core::storage::SecretStore;
use rusqlite::{Connection, params};
use std::path::Path;
use uuid::Uuid;

const TABLE: &str = "quill_events";
const INIT: &str = "PRAGMA secure_delete=ON;
PRAGMA journal_mode=DELETE;
CREATE TABLE IF NOT EXISTS quill_events(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE, stream TEXT NOT NULL, sealed BLOB NOT NULL
);";
const ERROR: &str = "Quill couldn’t open this device’s memory. Check local storage and try again.";
const DB: &str = "quill-predict.sqlite3";
fn fail<T>(_: T) -> String {
    ERROR.into()
}

fn purpose(id: &str, stream: &str) -> String {
    format!("regents-cloak/quill/predict/v1/{stream}/{id}")
}

pub(super) fn read(root: &Path) -> Result<Vec<Record>, String> {
    let Some(db) = open_owner_sqlite(&root.join(DB), false, INIT, TABLE).map_err(fail)? else {
        return Ok(Vec::new());
    };
    let store = SecretStore::new(root);
    let mut q = db
        .prepare("SELECT id,stream,sealed FROM quill_events ORDER BY seq")
        .map_err(fail)?;
    let mut rows = q.query([]).map_err(fail)?;
    let mut records = Vec::new();
    let mut index = std::collections::HashMap::new();
    while let Some(row) = rows.next().map_err(fail)? {
        let id: String = row.get(0).map_err(fail)?;
        let stream: String = row.get(1).map_err(fail)?;
        let bytes: Vec<u8> = row.get(2).map_err(fail)?;
        let clear = store
            .unprotect(&bytes, purpose(&id, &stream).as_bytes())
            .map_err(fail)?;
        let event: Event = serde_json::from_slice(&clear).map_err(fail)?;
        let key = Uuid::parse_str(&stream).map_err(fail)?;
        let op = Uuid::parse_str(&id).map_err(fail)?;
        match event {
            Event::Saved { source, call } => {
                if index.insert(key, records.len()).is_some() {
                    return Err(ERROR.into());
                }
                records.push(Record::new(key, op, source, call));
            }
            update => {
                let pos = index.get(&key).ok_or(ERROR)?;
                records[*pos].apply(op, update)?;
            }
        }
    }
    Ok(records)
}

fn check_revision(db: &Connection, key: &str, prior: Option<Uuid>) -> Result<(), String> {
    use rusqlite::OptionalExtension;
    let latest: Option<String> = db
        .query_row(
            "SELECT id FROM quill_events WHERE stream=?1 ORDER BY seq DESC LIMIT 1",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(fail)?;
    if latest != prior.map(|id| id.to_string()) {
        return Err("This forecast changed. Reopen the journal to review it.".into());
    }
    Ok(())
}

pub(super) fn write(
    root: &Path,
    key: Uuid,
    prior: Option<Uuid>,
    event: &Event,
) -> Result<Uuid, String> {
    let stream = key.to_string();
    let op = Uuid::new_v4();
    let id = op.to_string();
    let sealed = SecretStore::new(root)
        .protect(
            &serde_json::to_vec(event).map_err(fail)?,
            purpose(&id, &stream).as_bytes(),
        )
        .map_err(|_| "Quill couldn’t protect this forecast. Nothing was saved.")?;
    with_immediate_tx(&root.join(DB), INIT, fail, |tx| {
        check_revision(tx, &stream, prior)?;
        tx.execute(
            "INSERT INTO quill_events(id,stream,sealed) VALUES (?1,?2,?3)",
            params![id, stream, sealed],
        )
        .map_err(fail)?;
        Ok(op)
    })
}

pub(super) fn forget(root: &Path, keys: &[(Uuid, Uuid)]) -> Result<(), String> {
    if keys.is_empty() {
        return Ok(());
    }
    with_immediate_tx(&root.join(DB), INIT, fail, |tx| {
        for (key, prior) in keys {
            let stream = key.to_string();
            check_revision(tx, &stream, Some(*prior))?;
            tx.execute("DELETE FROM quill_events WHERE stream=?1", [stream])
                .map_err(fail)?;
        }
        Ok(())
    })
}
