//! Bring forward the old Mac transcript file once, without modifying the source.
//! The database version and the encrypted notes commit together. Deleting an
//! imported note must not make it return when another window opens.
use super::*;

const MAC_NOTES_IMPORTED: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewState {
    Pending,
    Saved,
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedAction {
    pub id: String,
    pub text: String,
    pub state: ReviewState,
}

impl VoiceNote {
    pub fn visible_actions(&self) -> Vec<(&str, ReviewState)> {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        for action in &self.action_items {
            let key = action
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            match self.reviews.get(&key) {
                Some(s) if s.state == ReviewState::Dismissed => {}
                Some(s) => items.push((s.text.as_str(), s.state)),
                None => items.push((action.as_str(), ReviewState::Pending)),
            }
        }
        for (id, s) in &self.reviews {
            if s.state == ReviewState::Saved && !seen.contains(id) {
                items.push((s.text.as_str(), s.state));
            }
        }
        items
    }
}

fn imported(db: &Connection) -> Result<bool, String> {
    db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
        .map(|version| version >= MAC_NOTES_IMPORTED)
        .map_err(|_| NOTES_UNREADABLE_MSG.to_owned())
}

impl DesktopService {
    // Called on entry to Voice Notes, never by a read-only list operation.
    pub fn voice_prepare_notes(&self) -> smol::channel::Receiver<Result<(), String>> {
        let service = OffRuntimeServiceHandle::new(self.clone());
        let generation = self.lock_inner().meta.service_generation;
        self.spawn_channel(async move {
            tokio::task::spawn_blocking(move || service.get().restore_mac_notes(generation))
                .await
                .unwrap_or_else(|_| Err("Open Voice Notes again to finish restoring.".into()))
        })
    }

    fn restore_mac_notes(&self, generation: u64) -> Result<(), String> {
        let root = self.data_dir();
        let source = root.join("voice-notes/notes.json");
        if self.is_fixture_mode() || self.has_external_readonly_host() || !source.exists() {
            return Ok(());
        }
        let check = || {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != generation {
                return Err("Reopen Voice Notes after unlocking Cloak.".to_owned());
            }
            Ok(())
        };
        check()?;
        if let Some(db) = open_voice_notes_db_readonly(&root)?
            && imported(&db)?
        {
            return Ok(());
        }
        reject_symlink_path(&source).map_err(|_| NOTES_UNREADABLE_MSG)?;
        let Some(bytes) = cloak_core::storage::read_bounded_regular_file_if_present(
            &source,
            64 << 20,
            "Voice Notes",
        )
        .map_err(|_| NOTES_UNREADABLE_MSG)?
        else {
            return Ok(());
        };
        let old: Vec<VoiceNote> = serde_json::from_slice(&bytes)
            .map_err(|_| "Couldn’t read your earlier Voice Notes. The original is unchanged.")?;
        let mut encrypted = Vec::with_capacity(old.len());
        for note in old.into_iter().rev() {
            check()?;
            encrypted.push((note.id.to_string(), seal_voice_note(&root, &note)?));
        }
        check()?;
        let changed = with_voice_tx(&root, NOTE_UNSAVED_MSG, |tx| {
            if imported(tx)? {
                return Ok(false);
            }
            for (id, sealed) in encrypted {
                tx.execute(
                    "INSERT INTO voice_notes (id, sealed) VALUES (?1, ?2) ON CONFLICT(id) DO NOTHING",
                    params![id, sealed],
                ).map_err(|_| NOTE_UNSAVED_MSG)?;
            }
            tx.pragma_update(None, "user_version", MAC_NOTES_IMPORTED)
                .map_err(|_| NOTE_UNSAVED_MSG)?;
            check()?;
            Ok(true)
        })?;
        if changed {
            self.notify_voice_notes_changed();
        }
        Ok(())
    }
}
