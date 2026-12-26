//! The editor and local context use the same opt-in view of Hermes notes.
use crate::DesktopService;
use cloak_core::state::CloakConfig;
use cloak_core::storage::{
    file_stamp, make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    user_home_dir, with_file_lock, write_owner_only_atomically, write_private_file_at_user_path,
};
use std::{
    io,
    path::{Path, PathBuf},
};

const START: &str = "<!-- cloak-memory:start -->";
const END: &str = "<!-- cloak-memory:end -->";
const MAX_BYTES: u64 = 65536;

fn hermes_note(file: &Path) -> io::Result<PathBuf> {
    let home = user_home_dir().ok_or(io::ErrorKind::NotFound)?;
    let name = file.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let path = home.join(".hermes/memories").join(name);
    reject_symlink_path(&path)?;
    Ok(path)
}

fn read_text(path: &Path) -> io::Result<String> {
    reject_symlink_path(path)?;
    let raw = read_bounded_regular_file_if_present(path, MAX_BYTES, "memory")?.unwrap_or_default();
    String::from_utf8(raw).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn parts(raw: &str) -> io::Result<(&str, &str, &str)> {
    let Some((before, rest)) = raw.split_once(START) else {
        return Ok((raw, "", ""));
    };
    let (body, after) = rest.split_once(END).ok_or(io::ErrorKind::InvalidData)?;
    if body.contains(START) || after.contains(START) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((before, body.trim(), after))
}

/// Show the newer copy. Reading never replaces either file.
pub fn read_memory_note(file: &Path, limit: usize, sync: bool) -> io::Result<String> {
    let local = read_text(file)?;
    if sync {
        let path = hermes_note(file)?;
        let newer = file_stamp(&path).map(|s| s.0) > file_stamp(file).map(|s| s.0);
        if newer {
            let text = read_text(&path)?;
            let (before, managed, after) = parts(&text)?;
            // Never feed marked-up text back into the editor, even on repeated saves.
            let base = format!("{before}{after}");
            let merged = match (base.trim(), managed) {
                (base, "") => base.to_owned(),
                ("", managed) => managed.to_owned(),
                (base, managed) if managed.contains(base) => managed.to_owned(),
                (base, managed) => format!("{base}\n§\n{managed}"),
            };
            if !merged.is_empty() {
                let mut visible: String = merged.chars().take(limit).collect();
                if visible.len() < merged.len()
                    && let Some(pos) = visible.rfind("\n§\n")
                {
                    visible.truncate(pos);
                }
                return Ok(visible);
            }
        }
    }
    if local.chars().count() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(local)
}

pub(super) struct HermesChange {
    path: PathBuf,
    before: Option<(String, std::time::SystemTime)>,
    written: String,
}

impl HermesChange {
    pub(super) fn undo(&self) -> io::Result<()> {
        if read_text(&self.path)? != self.written {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if let Some((previous, modified)) = &self.before {
            write_private_file_at_user_path(&self.path, previous.as_bytes())?;
            restore_note_time(&self.path, *modified)
        } else {
            std::fs::remove_file(&self.path)
        }
    }
}

/// Note selection compares modification times. Failed restores must preserve that order.
pub(super) fn restore_note_time(path: &Path, stamp: std::time::SystemTime) -> io::Result<()> {
    reject_symlink_path(path)?;
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(stamp)
}

/// An empty draft removes our section without touching Hermes' own text.
pub(super) fn update_hermes(file: &Path, draft: &str) -> io::Result<Option<HermesChange>> {
    if draft.contains(START) || draft.contains(END) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = hermes_note(file)?;
    let modified = file_stamp(&path).map(|s| s.0);
    let original = read_text(&path)?;
    let (before, _, after) = parts(&original)?;
    let base = format!("{before}{after}");
    let text = if draft.trim().is_empty() || base.contains(draft.trim()) {
        ""
    } else {
        draft
            .trim()
            .strip_prefix(base.trim())
            .and_then(|s| s.strip_prefix("\n§\n"))
            .unwrap_or(draft.trim())
    };
    let merged = if text.is_empty() {
        base
    } else {
        let sep = if before.is_empty() || before.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!("{before}{sep}{START}\n{text}\n{END}{after}")
    };
    if merged == original {
        return Ok(None);
    }
    if merged.len() > MAX_BYTES as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !path.try_exists()?
        && let Some(dir) = path.parent()
        && !dir.try_exists()?
    {
        make_owner_only_dir(dir)?;
    }
    if file_stamp(&path).map(|s| s.0) != modified || read_text(&path)? != original {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    write_private_file_at_user_path(&path, merged.as_bytes())?;
    Ok(Some(HermesChange {
        path,
        before: modified.map(|stamp| (original, stamp)),
        written: merged,
    }))
}

impl DesktopService {
    pub fn hermes_memory_sync(&self) -> bool {
        self.readonly_cloak_config_if_unlocked()
            .is_some_and(|cfg| cfg.local_sync_hermes_memory)
    }

    pub fn set_hermes_memory_sync(
        &self,
        generation: u64,
        enabled: bool,
    ) -> Result<(), &'static str> {
        let (current, root) = self
            .guard_writable_library_session("changing Hermes sync")
            .map_err(|_| "Open an unlocked profile to change Hermes sync.")?;
        if current != generation {
            return Err("Reopen Memory to change Hermes sync.");
        }
        let path = root.join("config.json");
        with_file_lock(&path, || -> io::Result<()> {
            let g = self.lock_inner();
            if g.meta.locked || g.fixture_mode || g.meta.service_generation != generation {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let gateway = g.door_gateway.get();
            drop(g);
            let mut obj = match read_bounded_regular_file_if_present(&path, 2 << 20, "config")? {
                Some(data) => serde_json::from_slice::<serde_json::Value>(&data)?,
                None => serde_json::to_value(CloakConfig::default())?,
            };
            if !enabled && obj["localSyncHermesMemory"] == true {
                let dir = self.data_dir().join("memories");
                for (name, limit) in [("USER.md", 1375), ("MEMORY.md", 2200)] {
                    let file = dir.join(name);
                    // Keep the visible copy. A missing or broken external file must not prevent disconnect.
                    if let Ok(note) = read_memory_note(&file, limit, true)
                        && read_text(&file).is_ok_and(|saved| saved != note)
                    {
                        write_owner_only_atomically(&file, note.as_bytes())?;
                    }
                }
            }
            obj.as_object_mut()
                .ok_or(io::ErrorKind::InvalidData)?
                .insert("localSyncHermesMemory".into(), enabled.into());
            write_owner_only_atomically(&path, &serde_json::to_vec_pretty(&obj)?)?;
            if let Some(rt) = gateway {
                rt.door_state
                    .update_config(|cfg| cfg.local_sync_hermes_memory = enabled);
            }
            Ok(())
        })
        .map_err(|_| "Couldn’t save the Hermes setting.")
    }

    pub fn save_memory_note(
        &self,
        file_name: &str,
        expected: &str,
        draft: &str,
        sync: bool,
    ) -> Result<bool, &'static str> {
        let limit = match file_name {
            "USER.md" => 1375,
            "MEMORY.md" => 2200,
            _ => return Err("Select a memory note."),
        };
        if draft.chars().count() > limit {
            return Err("Shorten the note to save.");
        }
        let (generation, dir) = self
            .guard_writable_library_session("saving memory")
            .map_err(|_| "Open an unlocked profile to save memory.")?;
        let file = dir.join("memories").join(file_name);
        let config_path = dir.join("config.json");
        with_file_lock(&config_path, || -> io::Result<bool> {
            let cfg = self
                .readonly_cloak_config_if_unlocked()
                .ok_or(io::ErrorKind::PermissionDenied)?;
            if cfg.local_sync_hermes_memory != sync
                || read_memory_note(&file, limit, sync)? != expected
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            // Finish locally so Hermes' own unmarked notes don't replace a just-cleared draft.
            self.require_writable_same_gen(generation)
                .map_err(io::Error::other)?;
            let linked = if sync {
                update_hermes(&file, draft)
            } else {
                Ok(None)
            };
            if let Err(e) = write_owner_only_atomically(&file, draft.as_bytes()) {
                if let Ok(Some(change)) = linked {
                    change.undo()?;
                }
                return Err(e);
            }
            Ok(linked.is_ok())
        })
        .map_err(|e| match e.kind() {
            io::ErrorKind::WouldBlock => "Memory changed. Copy your draft and reopen to compare.",
            _ => "Couldn’t save. Check the file and folder permissions, then try again.",
        })
    }
}
