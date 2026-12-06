//! The encrypted state file: Kohaku's checkpoint, the last Snapshot and token details.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use alloy::primitives::Address;
use kohaku_railgun::crypto::keys::{ByteKey, ViewingKey};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    network::Checkpoint,
    protocol::{Failure, Snapshot},
};

const NONCE_LENGTH: usize = 12;

#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    pub symbol: String,
    pub decimals: u8,
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub checkpoint: Checkpoint,
    pub snapshot: Snapshot,
    pub tokens: BTreeMap<Address, Token>,
}

pub struct StateFile {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl StateFile {
    /// The key is SHA-256 over a fixed label and the viewing private key.
    pub fn new(path: PathBuf, viewing: &ViewingKey) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"cloak shielded wallet state v1");
        hash.update(viewing.as_bytes());
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&hash.finalize());
        Self { path, key }
    }

    /// The saved state, or `None` when this wallet has never been saved on this network.
    pub fn load(&self) -> Result<Option<Saved>, Failure> {
        let sealed = match fs::read(&self.path) {
            Ok(sealed) => sealed,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Failure::state_unreadable("state read")),
        };
        if sealed.len() < NONCE_LENGTH {
            return Err(Failure::state_unreadable("state length"));
        }
        let (nonce, ciphertext) = sealed.split_at(NONCE_LENGTH);
        let nonce: [u8; NONCE_LENGTH] = nonce.try_into().expect("split at the nonce length");
        let plain = Zeroizing::new(
            self.cipher()
                .decrypt(&Nonce::from(nonce), ciphertext)
                .map_err(|_| Failure::state_unreadable("state decrypt"))?,
        );
        rmp_serde::from_slice(&plain)
            .map(Some)
            .map_err(|_| Failure::state_unreadable("state decode"))
    }

    /// Writes a temporary file in the same folder, flushes it to disk and renames it over the
    /// state file, so a killed process leaves the previous state intact.
    pub fn save(&self, saved: &Saved) -> Result<(), Failure> {
        let unsaved = |_| Failure::internal("state write");
        let plain = Zeroizing::new(
            rmp_serde::to_vec_named(saved).map_err(|_| Failure::internal("state encode"))?,
        );
        let mut nonce = [0u8; NONCE_LENGTH];
        SysRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Failure::internal("random"))?;
        let ciphertext = self
            .cipher()
            .encrypt(&Nonce::from(nonce), plain.as_slice())
            .map_err(|_| Failure::internal("state encrypt"))?;

        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(unsaved)?;
        file.write_all(&nonce).map_err(unsaved)?;
        file.write_all(&ciphertext).map_err(unsaved)?;
        file.sync_all().map_err(unsaved)?;
        fs::rename(&temporary, &self.path).map_err(unsaved)?;
        if let Some(folder) = self.path.parent() {
            File::open(folder)
                .and_then(|folder| folder.sync_all())
                .map_err(unsaved)?;
        }
        Ok(())
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(self.key.as_slice()).expect("the key is 32 bytes")
    }
}

/// Creates the folder, readable only by this user, when it does not exist yet.
pub fn prepare_folder(folder: &Path) -> Result<(), Failure> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|_| {
            Failure::new(
                crate::protocol::Code::Internal,
                "The wallet folder could not be created.",
                "state folder",
            )
        })
}

/// Removes the state files this wallet left for earlier test-chain instances.
pub fn remove_other_instances(folder: &Path, prefix: &str, keep: &str) -> Result<(), Failure> {
    let entries = fs::read_dir(folder).map_err(|_| Failure::internal("state folder"))?;
    for entry in entries {
        let name = entry
            .map_err(|_| Failure::internal("state folder"))?
            .file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(prefix) && name.ends_with(".state") && name != keep {
            fs::remove_file(folder.join(name)).map_err(|_| Failure::internal("old state"))?;
        }
    }
    Ok(())
}
