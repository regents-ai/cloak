//! Shared desktop settings file. Each reader decodes only the fields it uses.
use cloak_core::storage::{
    read_bounded_regular_file_if_present, reject_symlink_path, with_file_lock,
    write_owner_only_atomically,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::{io, path::Path};

pub const FILE_NAME: &str = "settings-prefs.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
pub struct SettingsFile {
    #[serde(
        rename = "saveChatHistory",
        default,
        deserialize_with = "present_bool",
        skip_serializing_if = "Option::is_none"
    )]
    pub save_chat_history: Option<bool>,
    #[serde(
        rename = "save_chat_history",
        default,
        deserialize_with = "present_bool",
        skip_serializing
    )]
    legacy: Option<bool>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl SettingsFile {
    /// Keep each untouched field as stored, including values unknown to this app version.
    pub fn patch_fields<T: Serialize>(&mut self, previous: &T, next: &T) -> io::Result<()> {
        let before = serde_json::to_value(previous)?;
        let Value::Object(mut fields) = serde_json::to_value(next)? else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        fields.retain(|key, value| before.get(key) != Some(value));
        self.other.extend(fields);
        Ok(())
    }
}

// Only an absent key can be seeded by import. A JSON null is invalid.
fn present_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}

pub fn read_fields<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    reject_symlink_path(path)?;
    let Some(bytes) = read_bounded_regular_file_if_present(path, MAX_BYTES, FILE_NAME)? else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_slice(&bytes)?))
}

pub fn read(path: &Path) -> io::Result<SettingsFile> {
    let mut prefs = read_fields::<SettingsFile>(path)?.unwrap_or_default();
    if let (Some(current), Some(old)) = (prefs.save_chat_history, prefs.legacy)
        && current != old
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Conflicting chat history settings",
        ));
    }
    prefs.save_chat_history = prefs.save_chat_history.or(prefs.legacy);
    Ok(prefs)
}

pub fn update(
    path: &Path,
    edit: impl FnOnce(&mut SettingsFile) -> io::Result<bool>,
) -> io::Result<bool> {
    reject_symlink_path(path)?;
    with_file_lock(path, || {
        let mut prefs = read(path)?;
        if !edit(&mut prefs)? {
            return Ok(false);
        }
        let bytes = serde_json::to_vec_pretty(&prefs)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Settings file is too large",
            ));
        }
        write_owner_only_atomically(path, &bytes)?;
        Ok(true)
    })
}
