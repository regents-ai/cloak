//! Portable encrypted Library collections, shared with the native macOS app.
use crate::rag::{LocalFolderRagIndex, is_allowed_rag_file, read_source};
use base64::{Engine, engine::general_purpose::STANDARD};
use cap_std::fs::Dir;
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;
use zeroize::Zeroizing;

const FORMAT: &str = "sh.regents.cloak.library";
const AAD: &[u8] = b"sh.regents.cloak.library/1";
const BYTE_LIMIT: usize = 64 * 1024 * 1024;
const ARCHIVE_LIMIT: usize = BYTE_LIMIT * 2;
const CONFLICT: &str = "The collection contains conflicting source paths.";

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u8,
    salt: String,
    nonce: String,
    ciphertext: String,
}
#[derive(Serialize, Deserialize)]
struct Payload {
    files: Vec<StoredFile>,
}
#[derive(Serialize, Deserialize)]
struct StoredFile {
    path: String,
    data: String,
}
pub struct Collection {
    files: Vec<(String, Vec<u8>)>,
}

fn acceptable_name(path: &str) -> bool {
    is_allowed_rag_file(Path::new(path))
        && !path.to_ascii_lowercase().ends_with(".ps1")
        && path.split('/').all(|name| {
            let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
            let reserved = matches!(
                stem.as_str(),
                "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
            ) || ["COM", "LPT"].iter().any(|p| {
                stem.strip_prefix(p)
                    .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
            });
            !name.is_empty()
                && !name.starts_with('.')
                && !name.ends_with(['.', ' '])
                && !reserved
                && !name.chars().any(|c| {
                    c.is_control()
                        || matches!(
                            c,
                            '\\' | ':'
                                | '*'
                                | '?'
                                | '"'
                                | '<'
                                | '>'
                                | '|'
                                | '\u{2028}'
                                | '\u{2029}'
                        )
                })
        })
}

impl Collection {
    fn validated(files: Vec<(String, Vec<u8>)>) -> Result<Self, String> {
        if !(1..=4000).contains(&files.len()) {
            return Err("Select a collection with 1 to 4,000 indexed source files.".into());
        }
        let mut seen = HashSet::new();
        let mut directories = HashSet::new();
        let mut total = 0;
        for (path, data) in &files {
            if !acceptable_name(path) {
                return Err(
                    "This source name or type cannot be restored safely on both platforms.".into(),
                );
            }
            let key = path.nfc().collect::<String>().to_lowercase();
            if directories.contains(&key) || !seen.insert(key.clone()) {
                return Err(CONFLICT.into());
            }
            for (end, _) in key.match_indices('/') {
                if seen.contains(&key[..end]) {
                    return Err(CONFLICT.into());
                }
                directories.insert(key[..end].to_string());
            }
            if data.len() > BYTE_LIMIT - total {
                return Err("The collection exceeds 64 MiB.".into());
            }
            total += data.len();
        }
        Ok(Self { files })
    }

    pub fn from_folder(index: &mut LocalFolderRagIndex, folder_id: &str) -> Result<Self, String> {
        let folder = index.reindex_folder(folder_id).map_err(|e| e.to_string())?;
        let dir = Dir::open_ambient_dir(folder.path, cap_std::ambient_authority())
            .map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        let mut total = 0;
        for doc in index
            .library_documents(folder_id)
            .map_err(|e| e.to_string())?
        {
            let data = read_source(&dir, &doc.relative_path).map_err(|e| e.to_string())?;
            if data.len() > BYTE_LIMIT - total {
                return Err("The collection exceeds 64 MiB.".into());
            }
            total += data.len();
            files.push((doc.relative_path, data));
        }
        Self::validated(files)
    }

    pub fn seal(self, password: &str) -> Result<Vec<u8>, String> {
        if password.graphemes(true).count() < 12 {
            return Err("Use a passphrase of at least 12 characters.".into());
        }
        let rng = SystemRandom::new();
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        rng.fill(&mut salt)
            .and_then(|_| rng.fill(&mut nonce))
            .map_err(|_| "Secure randomness unavailable.")?;
        let payload = Payload {
            files: self
                .files
                .into_iter()
                .map(|(path, data)| StoredFile {
                    path,
                    data: STANDARD.encode(data),
                })
                .collect(),
        };
        let mut ciphertext = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        cipher(password, &salt)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut ciphertext,
            )
            .map_err(|_| "Could not encrypt collection.")?;
        serde_json::to_vec(&Envelope {
            format: FORMAT.into(),
            version: 1,
            salt: STANDARD.encode(salt),
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        })
        .map_err(|e| e.to_string())
    }

    pub fn open(path: &Path, password: &str) -> Result<Self, String> {
        let error = "Unsupported or damaged Library archive.";
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(ARCHIVE_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > ARCHIVE_LIMIT {
            return Err(error.into());
        }
        let env: Envelope = serde_json::from_slice(&bytes).map_err(|_| error)?;
        if env.format != FORMAT || env.version != 1 {
            return Err(error.into());
        }
        let salt: [u8; 16] = STANDARD
            .decode(env.salt)
            .map_err(|_| error)?
            .try_into()
            .map_err(|_| error)?;
        let nonce: [u8; 12] = STANDARD
            .decode(env.nonce)
            .map_err(|_| error)?
            .try_into()
            .map_err(|_| error)?;
        let mut data = STANDARD.decode(env.ciphertext).map_err(|_| error)?;
        let plaintext = cipher(password, &salt)?
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut data,
            )
            .map_err(|_| "The passphrase is incorrect or the archive was changed.")?;
        let payload: Payload = serde_json::from_slice(plaintext).map_err(|_| error)?;
        let mut files = Vec::new();
        for file in payload.files {
            files.push((file.path, STANDARD.decode(file.data).map_err(|_| error)?));
        }
        Self::validated(files)
    }

    pub fn restore(self, parent: &Path) -> Result<PathBuf, String> {
        let stage = tempfile::Builder::new()
            .prefix(".cloak-restore-")
            .tempdir_in(parent)
            .map_err(|e| e.to_string())?;
        for (path, bytes) in self.files {
            let destination = stage.path().join(path);
            fs::create_dir_all(destination.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| e.to_string())?;
        }
        let result = parent.join(format!(
            "Cloak Library {}",
            &Uuid::new_v4().simple().to_string()[..8]
        ));
        if result.try_exists().map_err(|e| e.to_string())? {
            return Err("The restore destination already exists. Try again.".into());
        }
        fs::rename(stage.path(), &result).map_err(|e| e.to_string())?;
        Ok(result)
    }
}

fn cipher(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        password.as_bytes(),
        &mut *key,
    );
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, &*key)
            .map_err(|_| "Could not create archive key.")?,
    ))
}

pub fn save_archive(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut staging =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("Choose a destination file.")?)
            .map_err(|e| e.to_string())?;
    staging
        .write_all(bytes)
        .and_then(|_| staging.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    staging
        .persist_noclobber(path)
        .map_err(|e| format!("Choose a new filename for the archive. {e}"))?;
    Ok(())
}
