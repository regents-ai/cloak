//! The database sees only ordering, opaque identifiers and sealed payload sizes.
use super::{Event, Record};
use crate::domains::host_fs_ops::{open_owner_sqlite, with_immediate_tx};
use cloak_core::storage::SecretStore;
use rusqlite::{Connection, params};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;
use uuid::Uuid;
use zeroize::Zeroizing;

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

// SQLite needs write access to recover an interrupted transaction. Keep the
// source check and cleanup in one transaction so a concurrent save can't slip in.
pub(super) fn reconcile(
    root: &Path,
    mut keep: impl FnMut(&Record) -> bool,
) -> Result<Vec<Record>, String> {
    let path = root.join(DB);
    if !path.try_exists().map_err(fail)? {
        return Ok(Vec::new());
    }
    with_immediate_tx(&path, INIT, fail, |tx| {
        let mut records = read(tx, root)?;
        for record in records.extract_if(.., |r| !keep(r)) {
            erase(tx, record.id)?;
        }
        Ok(records)
    })
}

fn read(db: &Connection, root: &Path) -> Result<Vec<Record>, String> {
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
        let clear = Zeroizing::new(
            store
                .unprotect(&bytes, purpose(&id, &stream).as_bytes())
                .map_err(fail)?,
        );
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
    check_source: impl FnOnce() -> Result<(), String>,
) -> Result<Uuid, String> {
    let stream = key.to_string();
    let op = Uuid::new_v4();
    let id = op.to_string();
    let clear = Zeroizing::new(serde_json::to_vec(event).map_err(fail)?);
    let sealed = SecretStore::new(root)
        .protect(&clear, purpose(&id, &stream).as_bytes())
        .map_err(|_| "Quill couldn’t protect this forecast. Nothing was saved.")?;
    drop(clear);
    with_immediate_tx(&root.join(DB), INIT, fail, |tx| {
        // Check the chat after acquiring the write lock, in order with source cleanup.
        check_source()?;
        check_revision(tx, &stream, prior)?;
        tx.execute(
            "INSERT INTO quill_events(id,stream,sealed) VALUES (?1,?2,?3)",
            params![id, stream, sealed],
        )
        .map_err(fail)?;
        Ok(op)
    })
}

fn erase(db: &Connection, key: Uuid) -> Result<(), String> {
    db.execute(
        "DELETE FROM quill_events WHERE stream=?1",
        [key.to_string()],
    )
    .map_err(fail)?;
    Ok(())
}

pub(super) fn forget(root: &Path, key: Uuid, prior: Uuid) -> Result<(), String> {
    with_immediate_tx(&root.join(DB), INIT, fail, |tx| {
        check_revision(tx, &key.to_string(), Some(prior))?;
        erase(tx, key)
    })
}

// data_version is comparable only on the same connection. No plaintext or
// read transaction is retained between views, and writers use separate connections.
pub(super) struct Watch {
    db: Connection,
    version: Option<i64>,
}

impl Watch {
    pub(super) fn open(root: &Path) -> Result<Self, String> {
        let db = open_owner_sqlite(&root.join(DB), false, INIT, TABLE)
            .map_err(fail)?
            .ok_or(ERROR)?;
        db.busy_timeout(Duration::ZERO).map_err(fail)?;
        Ok(Self { db, version: None })
    }

    pub(super) fn live_ids_if_changed(&mut self) -> Result<Option<BTreeSet<Uuid>>, String> {
        let version = self
            .db
            .prepare_cached("PRAGMA data_version")
            .map_err(fail)?
            .query_row([], |r| r.get(0))
            .map_err(fail)?;
        if self.version == Some(version) {
            return Ok(None);
        }
        let mut query = self
            .db
            .prepare("SELECT DISTINCT stream FROM quill_events")
            .map_err(fail)?;
        let mut rows = query.query([]).map_err(fail)?;
        let mut live = BTreeSet::new();
        while let Some(row) = rows.next().map_err(fail)? {
            let stream: String = row.get(0).map_err(fail)?;
            live.insert(Uuid::parse_str(&stream).map_err(fail)?);
        }
        self.version = Some(version);
        Ok(Some(live))
    }
}
