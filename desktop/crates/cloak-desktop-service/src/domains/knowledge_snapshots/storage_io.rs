//! Safe path checks, raw-file rollback, and atomic memory I/O shared by Knowledge Snapshots
//! and `.cloaklibrary` backup/restore.

use std::path::Path;

use cloak_core::storage::{
    file_stamp, make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    with_file_lock, write_owner_only_atomically,
};
use sha2::{Digest, Sha256};

use crate::domains::host_fs_ops::reject_windows_reparse_points;

const USER_MEMORY_LIMIT: usize = 1_375;
const NOTES_MEMORY_LIMIT: usize = 2_200;

pub(in crate::domains) struct RawMemoryPair {
    user: Option<Vec<u8>>,
    notes: Option<Vec<u8>>,
    hermes: Vec<crate::domains::memory::HermesChange>,
    modified: [Option<std::time::SystemTime>; 2],
}

pub(in crate::domains) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(super) fn sha256_prefixed(text: &str) -> String {
    format!("sha256:{}", sha256_hex(text.as_bytes()))
}

pub(super) fn clamp_chars(raw: &str, max_chars: usize) -> String {
    raw.replace("\r\n", "\n").chars().take(max_chars).collect()
}

pub(super) fn check_safe_path(path: &Path, label: &str) -> Result<(), String> {
    reject_symlink_path(path).map_err(|e| format!("Refusing unsafe {label}: {e}"))?;
    reject_windows_reparse_points(path, &format!("Refusing redirected {label}."))
}

pub(in crate::domains) fn read_memory_pair_readonly(
    data_dir: &Path,
    sync: bool,
) -> Result<(String, String), String> {
    let dir = data_dir.join("memories");
    check_safe_path(&dir, "memory folder")?;
    let read = |file: &str, limit| {
        let path = dir.join(file);
        check_safe_path(&path, "memory path")?;
        let res = crate::domains::memory::read_memory_note(&path, limit, sync).or_else(|err| {
            if sync {
                // Broken or unsafe external Hermes files must not break local snapshots/exports.
                crate::domains::memory::read_memory_note(&path, limit, false)
            } else {
                Err(err)
            }
        });
        res.map_err(|e| format!("Could not read {file}: {e}"))
    };
    Ok((
        read("USER.md", USER_MEMORY_LIMIT)?,
        read("MEMORY.md", NOTES_MEMORY_LIMIT)?,
    ))
}

pub(in crate::domains) fn read_raw_file_if_present(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Option<Vec<u8>>, String> {
    check_safe_path(path, label)?;
    read_bounded_regular_file_if_present(path, max_bytes, label)
        .map_err(|e| format!("Could not read {label}: {e}"))
}

pub(in crate::domains) fn restore_raw_file_or_remove(
    path: &Path,
    prev: Option<&[u8]>,
    label: &str,
) -> Result<(), String> {
    check_safe_path(path, label)?;
    match prev {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                make_owner_only_dir(parent)
                    .map_err(|e| format!("Could not prepare directory for {label}: {e}"))?;
            }
            write_owner_only_atomically(path, bytes)
                .map_err(|e| format!("Could not restore {label}: {e}"))
        }
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Could not remove newly created {label}: {e}")),
        },
    }
}

pub(in crate::domains) fn read_memory_raw_pair(data_dir: &Path) -> Result<RawMemoryPair, String> {
    let dir = data_dir.join("memories");
    check_safe_path(&dir, "memory folder")?;
    let user = read_raw_file_if_present(
        &dir.join("USER.md"),
        (USER_MEMORY_LIMIT * 4) as u64,
        "USER.md",
    )?;
    let notes = read_raw_file_if_present(
        &dir.join("MEMORY.md"),
        (NOTES_MEMORY_LIMIT * 4) as u64,
        "MEMORY.md",
    )?;
    Ok(RawMemoryPair {
        user,
        notes,
        hermes: Vec::new(),
        modified: ["USER.md", "MEMORY.md"].map(|f| file_stamp(&dir.join(f)).map(|s| s.0)),
    })
}

fn undo_hermes(prev: &RawMemoryPair) -> Vec<String> {
    prev.hermes
        .iter()
        .rev()
        .filter_map(|edit| edit.undo().err())
        .map(|e| format!("Couldn’t restore the previous Hermes note ({e})."))
        .collect()
}

pub(in crate::domains) fn rollback_memory_raw_pair(
    data_dir: &Path,
    prev: &RawMemoryPair,
) -> Vec<String> {
    with_file_lock(
        &data_dir.join("config.json"),
        || -> std::io::Result<Vec<String>> {
            let mut errors = if prev.hermes.is_empty() || hermes_linked(data_dir) {
                undo_hermes(prev)
            } else {
                vec!["Hermes was disconnected during restore. Review the linked notes.".to_owned()]
            };
            let dir = data_dir.join("memories");
            for i in 0..2 {
                if let Err(e) = restore_local_note(&dir, prev, i) {
                    errors.push(e);
                }
            }
            Ok(errors)
        },
    )
    .unwrap_or_else(|e| vec![format!("Couldn’t restore Memory ({e}).")])
}

fn restore_local_note(dir: &Path, prev: &RawMemoryPair, i: usize) -> Result<(), String> {
    let (file, bytes) = [("USER.md", &prev.user), ("MEMORY.md", &prev.notes)][i];
    let path = dir.join(file);
    restore_raw_file_or_remove(&path, bytes.as_deref(), file)?;
    if bytes.is_some()
        && let Some(stamp) = prev.modified[i]
    {
        crate::domains::memory::restore_note_time(&path, stamp).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn hermes_linked(data_dir: &Path) -> bool {
    crate::domains::door_gateway::load_readonly_cloak_config(data_dir, None)
        .local_sync_hermes_memory
}

pub(in crate::domains) fn write_memory_pair_atomic(
    data_dir: &Path,
    user: &str,
    notes: &str,
    sync_hermes: bool,
    prev: &mut RawMemoryPair,
) -> Result<(), String> {
    with_file_lock(&data_dir.join("config.json"), || -> std::io::Result<_> {
        // A note may have changed since archive preflight. Undo must restore the last saved copy.
        *prev = read_memory_raw_pair(data_dir).map_err(std::io::Error::other)?;
        let linked = sync_hermes && hermes_linked(data_dir);
        Ok(write_pair(data_dir, user, notes, linked, prev))
    })
    .map_err(|e| e.to_string())?
}

fn write_pair(
    data_dir: &Path,
    user: &str,
    notes: &str,
    sync_hermes: bool,
    prev: &mut RawMemoryPair,
) -> Result<(), String> {
    let dir = data_dir.join("memories");
    check_safe_path(&dir, "memory folder")?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare memories folder: {e}"))?;
    let user_path = dir.join("USER.md");
    let notes_path = dir.join("MEMORY.md");
    check_safe_path(&user_path, "USER.md")?;
    check_safe_path(&notes_path, "MEMORY.md")?;
    let user_text = clamp_chars(user, USER_MEMORY_LIMIT);
    let notes_text = clamp_chars(notes, NOTES_MEMORY_LIMIT);
    // Update linked Hermes files before local writes so local mtime stays >= Hermes mtime
    // and stale Hermes sections cannot resurface after restore or undo.
    if sync_hermes {
        for (file, text) in [(&user_path, &user_text), (&notes_path, &notes_text)] {
            match crate::domains::memory::update_hermes(file, text) {
                Ok(Some(edit)) => prev.hermes.push(edit),
                Ok(None) => (),
                Err(err) => {
                    let mut failures = vec![format!("Couldn’t update Hermes ({err}).")];
                    failures.extend(undo_hermes(prev));
                    return Err(failures.join(" "));
                }
            }
        }
    }
    if let Err(err) = write_owner_only_atomically(&user_path, user_text.as_bytes()) {
        let mut failures = vec![format!("Could not save USER.md: {err}")];
        failures.extend(undo_hermes(prev));
        return Err(failures.join(" "));
    }
    if let Err(err) = write_owner_only_atomically(&notes_path, notes_text.as_bytes()) {
        let mut failures = vec![format!("Could not save MEMORY.md: {err}")];
        failures.extend(undo_hermes(prev));
        if let Err(e) = restore_local_note(&dir, prev, 0) {
            failures.push(e);
        }
        return Err(failures.join(" "));
    }
    Ok(())
}
