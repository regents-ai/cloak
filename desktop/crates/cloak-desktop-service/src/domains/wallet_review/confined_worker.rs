//! Sealed secrets and application JSON framing for isolated private workers.

use super::worker_err;
use crate::domains::types::ServiceError;
pub(crate) use cloak_core::confined_worker::{
    ConfinedStdioChild, ConfinedWorkerSpec, spawn_confined_prover, spawn_confined_zero_net_worker,
};
use cloak_core::storage::{
    SecretStore, make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) fn load_sealed_secret_string(
    data_dir: &Path,
    rel_path: &str,
    aad: &[u8],
    label: &str,
) -> Result<Option<String>, ServiceError> {
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label} path: {e}")))?;
    let Some(sealed) = read_bounded_regular_file_if_present(&path, 4096, label)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not read {label}: {e}")))?
    else {
        return Ok(None);
    };
    let mut plain = SecretStore::new(data_dir)
        .unprotect(&sealed, aad)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not unseal {label}: {e}")))?;
    let text = String::from_utf8(plain.clone())
        .map_err(|_| ServiceError::ExecutionBlocked(format!("Corrupt UTF-8 in {label}.")))?;
    plain.fill(0);
    Ok(Some(text))
}

pub(crate) fn seal_secret_string(
    data_dir: &Path,
    dir_name: &str,
    rel_path: &str,
    aad: &[u8],
    secret: &str,
    label: &str,
) -> Result<(), ServiceError> {
    make_owner_only_dir(&data_dir.join(dir_name)).map_err(|e| {
        ServiceError::ExecutionBlocked(format!("Could not prepare {dir_name} dir: {e}"))
    })?;
    let path = data_dir.join(rel_path);
    reject_symlink_path(&path)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Unsafe {label} path: {e}")))?;
    let sealed = SecretStore::new(data_dir)
        .protect(secret.as_bytes(), aad)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not seal {label}: {e}")))?;
    write_owner_only_atomically(&path, &sealed)
        .map_err(|e| ServiceError::ExecutionBlocked(format!("Could not save {label}: {e}")))
}

pub(crate) fn parse_broker_headers(frame: &Value) -> BTreeMap<String, String> {
    frame
        .get("headers")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) enum WorkerFrameAction {
    Done(Result<Value, ServiceError>),
    Reply(Value),
    Ignore,
    TeardownErr(String),
}

pub(crate) fn worker_reply_err(kind: &str, id: u64, code: &str, msg: impl Into<String>) -> Value {
    serde_json::json!({ "type": kind, "id": id, "error": { "code": code, "message": msg.into() } })
}

pub(crate) fn run_confined_json_rpc(
    child: &mut ConfinedStdioChild,
    label: &str,
    max_bytes: usize,
    req: &Value,
    mut on_frame: impl FnMut(&Value) -> WorkerFrameAction,
) -> Result<Value, (bool, ServiceError)> {
    let write_json = |child: &mut ConfinedStdioChild, val: &Value, kind: &str| {
        let bytes = serde_json::to_vec(val).map_err(|e| {
            (
                false,
                worker_err(format!("Failed encoding {label} {kind}: {e}")),
            )
        })?;
        child
            .write_line(&bytes, label)
            .map_err(|e| (true, worker_err(e)))
    };
    write_json(child, req, "request")?;
    loop {
        let raw = child
            .read_line_bounded(max_bytes, label)
            .map_err(|e| (true, worker_err(e)))?;
        let frame: Value = serde_json::from_slice(&raw).map_err(|_| {
            (
                false,
                worker_err(format!("{label} returned malformed JSON.")),
            )
        })?;
        match on_frame(&frame) {
            WorkerFrameAction::Done(res) => return res.map_err(|e| (false, e)),
            WorkerFrameAction::TeardownErr(msg) => return Err((true, worker_err(msg))),
            WorkerFrameAction::Ignore => continue,
            WorkerFrameAction::Reply(val) => write_json(child, &val, "reply")?,
        }
    }
}
