//! Safe path checks, raw-file rollback, and atomic memory I/O shared by Knowledge Snapshots
//! and `.cloaklibrary` backup/restore.

use std::path::Path;

use cloak_core::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use sha2::{Digest, Sha256};

use crate::domains::host_fs_ops::reject_windows_reparse_points;

const USER_MEMORY_LIMIT: usize = 1_375;
const NOTES_MEMORY_LIMIT: usize = 2_200;

pub(in crate::domains) struct RawMemoryPair {
    user: Option<Vec<u8>>,
    notes: Option<Vec<u8>>,
    hermes: Vec<crate::domains::memory::HermesChange>,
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
    let dir = data_dir.join("memories");
    let mut errs = undo_hermes(prev);
    for (file, bytes) in [
        ("USER.md", prev.user.as_deref()),
        ("MEMORY.md", prev.notes.as_deref()),
    ] {
        if let Err(e) = restore_raw_file_or_remove(&dir.join(file), bytes, file) {
            errs.push(e);
        }
    }
    errs
}

pub(in crate::domains) fn write_memory_pair_atomic(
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
        if let Err(e) = restore_raw_file_or_remove(&user_path, prev.user.as_deref(), "USER.md") {
            failures.push(e);
        }
        return Err(failures.join(" "));
    }
    Ok(())
}
