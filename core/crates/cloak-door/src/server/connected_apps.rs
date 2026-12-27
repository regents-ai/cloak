use super::{
    ConnectedAppPolicy, ConnectedAppRecord, DoorFailure, DoorInner, DoorState, Uuid, watch,
};
use cloak_core::{DEFAULT_JOURNAL_MAX_BYTES, storage};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io,
};

#[derive(Debug, Clone)]
pub struct FileAppState {
    pub saved: ConnectedAppRecord,
    pub effective: Option<ConnectedAppPolicy>,
    pub revision: Uuid,
}

fn stale_edit() -> io::Error {
    io::Error::other("This app changed. Refresh Connected Apps before editing it again.")
}

impl DoorInner {
    pub(super) fn check_available(&self, id: Uuid) -> Result<(), DoorFailure> {
        if self.apps_unavailable && self.saved_apps.iter().any(|app| app.id == id) {
            return Err(DoorFailure::unavailable(
                "app_store_unavailable",
                "Could not read Connected Apps. Restore the registration file and try again.",
            ));
        }
        Ok(())
    }
    pub(super) fn current_app(
        &mut self,
        id: Uuid,
        revision: Option<Uuid>,
    ) -> Result<(), DoorFailure> {
        if revision.is_none() || self.saved_apps.iter().any(|app| app.id == id) {
            let _ = self.refresh_apps();
        }
        self.check_available(id)?;
        if self.config.door_paused {
            return Err(DoorFailure::connected_apps_paused());
        }
        let app = self
            .apps
            .iter()
            .find(|app| app.id == id)
            .ok_or_else(DoorFailure::unauthorized)?;
        if app.policy.is_paused {
            return Err(DoorFailure::app_paused(&app.name));
        }
        if revision.is_some_and(|exp| {
            self.app_revisions
                .get(&id)
                .is_none_or(|tx| *tx.borrow() != exp)
        }) {
            return Err(if app.policy.local_only {
                super::cloud_switched_off()
            } else {
                DoorFailure::forbidden(
                    "app_changed",
                    "Connected App access changed. Start a new request.",
                )
            });
        }
        Ok(())
    }
    pub(super) fn invalidate_app(&mut self, id: Uuid) {
        self.app_revisions.remove(&id);
        self.redaction_maps.remove_app(id);
        self.memories.remove_app(id);
        self.backup_sessions.remove_app(id);
    }
    pub(super) fn revision(&mut self, id: Uuid) -> Uuid {
        *self
            .app_revisions
            .entry(id)
            .or_insert_with(|| watch::channel(Uuid::new_v4()).0)
            .borrow()
    }
    pub(super) fn refresh_apps(&mut self) -> io::Result<()> {
        let Some(path) = self.apps_path.as_ref() else {
            return Ok(());
        };
        let read = storage::read_bounded_regular_file_if_present(
            path,
            DEFAULT_JOURNAL_MAX_BYTES,
            "Connected Apps",
        )
        .and_then(|bytes| {
            let digest = bytes.as_deref().map(|data| Sha256::digest(data).into());
            if digest == self.saved_apps_digest {
                return Ok(());
            }
            let records: Vec<ConnectedAppRecord> = bytes
                .as_deref()
                .map(serde_json::from_slice)
                .transpose()?
                .unwrap_or_default();
            if records != self.saved_apps {
                self.validate_apps(&records)?;
                self.replace_file_apps(records, None);
            }
            self.saved_apps_digest = digest;
            Ok(())
        });
        if read.is_err() && !self.apps_unavailable {
            for id in self.saved_apps.iter().map(|a| a.id).collect::<Vec<_>>() {
                self.invalidate_app(id);
            }
        }
        self.apps_unavailable = read.is_err();
        read
    }
    fn validate_apps(&self, records: &[ConnectedAppRecord]) -> io::Result<()> {
        let file_ids: HashSet<_> = self.saved_apps.iter().map(|a| a.id).collect();
        let (mut ids, mut keys) = (HashSet::new(), HashSet::new());
        for app in self
            .apps
            .iter()
            .filter(|a| !file_ids.contains(&a.id))
            .chain(records)
        {
            if !ids.insert(app.id) || !keys.insert(app.key_sha256_hex.to_ascii_lowercase()) {
                return Err(io::Error::other("Conflicting Connected App registrations."));
            }
        }
        Ok(())
    }
    fn replace_file_apps(&mut self, disk: Vec<ConnectedAppRecord>, saved_edit: Option<Uuid>) {
        let old = std::mem::replace(&mut self.saved_apps, disk);
        let previous: HashMap<_, _> = old.iter().map(|r| (r.id, r)).collect();
        let ids: HashSet<_> = self.saved_apps.iter().map(|r| r.id).collect();
        let replaced: HashMap<_, _> = old
            .iter()
            .filter(|r| !ids.contains(&r.id))
            .map(|r| (r.name.as_str(), r))
            .collect();
        let live: HashMap<_, _> = self
            .apps
            .extract_if(.., |r| previous.contains_key(&r.id))
            .map(|r| (r.id, r))
            .collect();
        let mut changed: HashSet<_> = previous.keys().copied().collect();
        for record in &self.saved_apps {
            let mut app = record.clone();
            if let Some(before) = previous
                .get(&app.id)
                .or_else(|| replaced.get(app.name.as_str()))
                .copied()
            {
                let active = live.get(&before.id);
                let same_key = before.id == app.id
                    && before.added_at == app.added_at
                    && before.key_sha256_hex == app.key_sha256_hex;
                if same_key && before.name == app.name {
                    if before.policy == app.policy && saved_edit != Some(app.id) {
                        changed.remove(&app.id);
                    }
                    if let Some(a) = active {
                        app.requests = app.requests.max(a.requests);
                        app.last_used = app.last_used.max(a.last_used);
                    }
                }
                if saved_edit != Some(app.id) {
                    let Some(a) = active else { continue };
                    app.policy.is_paused |=
                        a.policy.is_paused && (!same_key || !before.policy.is_paused);
                    app.policy.local_only |=
                        a.policy.local_only && (!same_key || !before.policy.local_only);
                }
            }
            self.apps.push(app);
        }
        for id in changed {
            self.invalidate_app(id);
        }
    }
}

impl DoorState {
    pub fn file_app_states(&self) -> (Vec<FileAppState>, Option<String>) {
        let mut g = self.lock_inner();
        let error = g.refresh_apps().err().map(|e| e.to_string());
        (Self::app_rows(&mut g), error)
    }

    /// Display the effective rules without reading the registration file on a UI render.
    pub fn live_file_app_states(&self) -> (Vec<FileAppState>, Option<String>) {
        let mut g = self.lock_inner();
        let error = g
            .apps_unavailable
            .then(|| "Unable to read Connected Apps. Refresh to try again.".into());
        (Self::app_rows(&mut g), error)
    }

    fn app_rows(g: &mut DoorInner) -> Vec<FileAppState> {
        g.saved_apps
            .clone()
            .into_iter()
            .map(|saved| FileAppState {
                effective: g
                    .apps
                    .iter()
                    .find(|a| a.id == saved.id)
                    .map(|a| a.policy.clone()),
                revision: g.revision(saved.id),
                saved,
            })
            .collect()
    }
    fn write_file_apps(
        &self,
        edited: Option<Uuid>,
        update: impl FnOnce(&mut DoorInner, &mut Vec<ConnectedAppRecord>) -> io::Result<()>,
    ) -> Result<(), String> {
        let path = self
            .lock_inner()
            .apps_path
            .clone()
            .ok_or("Connected Apps storage unavailable.")?;
        storage::reject_symlink_path(&path).map_err(|e| e.to_string())?;
        storage::with_file_lock::<_, io::Error>(&path, || {
            let mut g = self.lock_inner();
            g.refresh_apps()?;
            let mut disk = g.saved_apps.clone();
            update(&mut g, &mut disk)?;
            if edited.is_none() && disk == g.saved_apps {
                return Ok(());
            }
            g.validate_apps(&disk)?;
            let mut bytes = serde_json::to_vec_pretty(&disk)?;
            bytes.push(b'\n');
            if bytes.len() as u64 > DEFAULT_JOURNAL_MAX_BYTES {
                return Err(io::Error::other("Connected Apps file is too large."));
            }
            storage::reject_symlink_path(&path)?;
            storage::write_owner_only_atomically(&path, &bytes)?;
            g.replace_file_apps(disk, edited);
            g.saved_apps_digest = Some(Sha256::digest(&bytes).into());
            Ok(())
        })
        .map_err(|e| e.to_string())
    }
    /// A new list, even an empty one after revocation, supersedes the old Mac list.
    pub fn restore_paused_apps(&self, records: Vec<ConnectedAppRecord>) -> Result<(), String> {
        self.write_file_apps(None, |g, disk| {
            if g.saved_apps_digest.is_none() && disk.is_empty() {
                for mut app in records {
                    app.policy.is_paused = true;
                    disk.push(app);
                }
            }
            Ok(())
        })
    }

    pub fn edit_file_app(
        &self,
        id: Uuid,
        expected_revision: Uuid,
        desired: Option<ConnectedAppPolicy>,
    ) -> Result<(), String> {
        let revision = {
            let mut g = self.lock_inner();
            if !g.saved_apps.iter().any(|a| a.id == id) || g.revision(id) != expected_revision {
                return Err(stale_edit().to_string());
            }
            let read = g.refresh_apps();
            if read.is_ok() && g.revision(id) != expected_revision {
                return Err(stale_edit().to_string());
            }
            if let Some(policy) = &desired {
                let app = g
                    .apps
                    .iter_mut()
                    .find(|a| a.id == id)
                    .ok_or_else(|| stale_edit().to_string())?;
                app.policy.is_paused |= policy.is_paused;
                app.policy.local_only |= policy.local_only;
            } else {
                g.apps.retain(|a| a.id != id);
            }
            g.invalidate_app(id);
            read.map_err(|e| e.to_string())?;
            g.revision(id)
        };
        self.write_file_apps(Some(id), |g, disk| {
            if g.revision(id) != revision {
                return Err(stale_edit());
            }
            if let Some(policy) = desired {
                disk.iter_mut()
                    .find(|a| a.id == id)
                    .ok_or_else(stale_edit)?
                    .policy = policy;
            } else {
                disk.retain(|a| a.id != id);
            }
            Ok(())
        })
    }
    /// Manual clients get a fresh identity and cannot inherit a cloud route or another app's grants.
    pub fn add_local_file_app(&self, name: &str, raw_key: &str) -> Result<Uuid, String> {
        let mut record = ConnectedAppRecord::new(name, raw_key);
        record.policy.local_only = true;
        let id = record.id;
        self.write_file_apps(None, |_, disk| {
            if disk.iter().any(|a| a.name.eq_ignore_ascii_case(name)) {
                return Err(io::Error::other(
                    "An app already uses that name. Choose a different name.",
                ));
            }
            disk.push(record);
            Ok(())
        })?;
        Ok(id)
    }
    pub fn register_file_app(&self, name: &str, raw_key: &str) -> Result<(), String> {
        self.write_file_apps(None, |g, disk| {
            let mut record = ConnectedAppRecord::new(name.to_owned(), raw_key);
            if let Some(prev) = disk.iter().find(|a| a.name == name) {
                record.policy = g
                    .apps
                    .iter()
                    .find(|a| a.id == prev.id)
                    .ok_or_else(|| {
                        io::Error::other("Save the pending app removal before wiring again.")
                    })?
                    .policy
                    .clone();
            }
            if !disk.iter().any(|a| a.matches_key(raw_key)) {
                disk.retain(|a| a.name != name);
                disk.push(record);
            }
            Ok(())
        })
    }
}
