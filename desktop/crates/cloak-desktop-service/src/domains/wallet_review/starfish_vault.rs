//! One authenticated record for the Starfish root, spend reservations and recovery calls.
//! Hold the vault from load through durable reservation, before releasing any prepared bytes.
use cloak_core::state::{constant_time_eq, sha256};
use cloak_core::storage::{
    FileAccess, SecretStore, make_owner_only_dir, open_verified_regular_file,
    read_bounded_regular_file_if_present, reject_symlink_path, set_owner_only_file_permissions,
};
use cloak_starfish_native::spend::Reservations;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const LIMIT: usize = 8 << 20;
const INVALID: &str = "The Starfish wallet or its saved history is unreadable. Keep the original.";
const CHANGED: &str = "The Starfish wallet changed. Reopen it and check pending activity.";
const LOCKED: &str = "Unlock the system key store to use the Starfish wallet.";
const SAVE: &str = "Could not confirm the save. Check pending activity before trying again.";
type Contents = (Zeroizing<[u8; 32]>, Reservations, Vec<String>);

fn safe_path(path: &Path) -> io::Result<()> {
    reject_symlink_path(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        for part in path.ancestors().filter(|p| p.file_name().is_some()) {
            match part.symlink_metadata() {
                Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

trait Envelope: Send {
    fn seal(&self, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>, String>;
    fn unseal(&self, bytes: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, String>;
}

fn require_os_envelope(bytes: &[u8]) -> Result<(), String> {
    if SecretStore::envelope_backing(bytes).is_some_and(|b| b.is_os_managed()) {
        Ok(())
    } else {
        Err(INVALID.into())
    }
}

impl Envelope for SecretStore {
    fn seal(&self, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
        if !self.backing().is_os_managed() {
            return Err(LOCKED.into());
        }
        let bytes = self.protect(plain, aad).map_err(|_| LOCKED)?;
        require_os_envelope(&bytes)?;
        Ok(bytes)
    }

    fn unseal(&self, bytes: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        require_os_envelope(bytes)?;
        self.unprotect(bytes, aad)
            .map(Zeroizing::new)
            .map_err(|_| "Unlock the system key store and verify the original wallet.".into())
    }
}

pub(super) struct Vault {
    dir: PathBuf,
    path: PathBuf,
    // Never unlink or replace the lock file. Renaming the wallet must not release this lock.
    lock: File,
    store: Box<dyn Envelope>,
    aad: [u8; 32],
    loaded: Cell<Option<[u8; 32]>>,
}

impl Vault {
    pub(super) fn open(data_dir: &Path) -> Result<Self, String> {
        let dir = data_dir.join("tacit");
        let path = dir.join("starfish-wallet.seal");
        let lock_path = dir.join(".starfish-wallet.seal.lock");
        safe_path(&path).map_err(|_| INVALID)?;
        safe_path(&lock_path).map_err(|_| INVALID)?;
        make_owner_only_dir(&dir).map_err(|_| "Could not prepare the Starfish wallet folder.")?;
        let lock = open_verified_regular_file(&lock_path, FileAccess::Lock, "Starfish lock")
            .map_err(|_| INVALID)?
            .ok_or(INVALID)?;
        lock.try_lock()
            .map_err(|_| "Starfish is busy. Finish the other wallet action first.")?;
        // Use a dedicated OS key namespace. Match SecretStore's profile identity on Windows too.
        let profile = dir.canonicalize().map_err(|_| INVALID)?;
        let aad = Sha256::new()
            .chain_update(b"cloak.starfish.beta.wallet.v1\0")
            .chain_update(profile.as_os_str().as_encoded_bytes())
            .finalize()
            .into();
        #[cfg(target_os = "linux")]
        let store = SecretStore::with_required_secret_service(profile);
        #[cfg(not(target_os = "linux"))]
        let store = SecretStore::new(profile);
        Ok(Self {
            dir,
            path,
            lock,
            store: Box::new(store),
            aad,
            loaded: Cell::new(None),
        })
    }

    fn read(&self) -> Result<Option<Vec<u8>>, String> {
        safe_path(&self.path).map_err(|_| INVALID)?;
        // This key namespace has no legacy key files. Never import a key from disk.
        let legacy = self.dir.join(".cloak-secret-key");
        if !matches!(legacy.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(LOCKED.into());
        }
        let handle = self.lock.metadata().map_err(|_| CHANGED)?;
        if !handle.is_file() {
            return Err(CHANGED.into());
        }
        #[cfg(unix)]
        {
            use cloak_core::storage::unix_socket_owned_by_self;
            use std::os::unix::fs::MetadataExt;
            let current = self.dir.join(".starfish-wallet.seal.lock");
            let meta = current.symlink_metadata().map_err(|_| CHANGED)?;
            if handle.nlink() != 1
                || (meta.dev(), meta.ino()) != (handle.dev(), handle.ino())
                || !unix_socket_owned_by_self(&self.dir)
                || !unix_socket_owned_by_self(&current)
            {
                return Err(CHANGED.into());
            }
            if let Ok(m) = self.path.symlink_metadata()
                && (m.mode() & 0o077 != 0 || !unix_socket_owned_by_self(&self.path))
            {
                return Err(INVALID.into());
            }
        }
        let data = read_bounded_regular_file_if_present(&self.path, LIMIT as u64, "Starfish")
            .map_err(|_| INVALID)?;
        if let Some(expected) = self.loaded.get()
            && data.as_deref().map(sha256) != Some(expected)
        {
            return Err(CHANGED.into());
        }
        Ok(data)
    }

    pub(super) fn exists(&self) -> Result<bool, String> {
        Ok(self.read()?.is_some())
    }

    pub(super) fn create(&self, root: &[u8; 32]) -> Result<(), String> {
        if self.exists()? {
            return Err("A Starfish wallet already exists in this profile.".into());
        }
        self.persist(root, &Reservations::default(), &[])
    }

    pub(super) fn load(&self) -> Result<Contents, String> {
        let sealed = self
            .read()?
            .ok_or("Create or restore a Starfish wallet first.")?;
        let plain = self.store.unseal(&sealed, &self.aad)?;
        let (secret, journal) = plain.split_at_checked(32).ok_or(INVALID)?;
        let (reservations, hashes): (Reservations, Vec<String>) =
            serde_json::from_slice(journal).map_err(|_| INVALID)?;
        validate(secret, &hashes)?;
        let mut root = Zeroizing::new([0; 32]);
        root.copy_from_slice(secret);
        self.loaded.set(Some(sha256(&sealed)));
        Ok((root, reservations, hashes))
    }

    pub(super) fn update(
        &self,
        root: &[u8; 32],
        reservations: &Reservations,
        recovery_hashes: &[String],
    ) -> Result<(), String> {
        if self.loaded.get().is_none() {
            return Err(CHANGED.into());
        }
        let (saved_root, _, saved_hashes) = self.load()?;
        if !constant_time_eq(saved_root.as_slice(), root)
            || !recovery_hashes.starts_with(&saved_hashes)
        {
            return Err(CHANGED.into());
        }
        self.persist(root, reservations, recovery_hashes)
    }

    fn persist(
        &self,
        root: &[u8; 32],
        reservations: &Reservations,
        hashes: &[String],
    ) -> Result<(), String> {
        validate(root, hashes)?;
        // Write into a bounded, non-growing buffer. Root bytes never enter a JSON string.
        let mut plain = Zeroizing::new(vec![0u8; LIMIT]);
        plain[..32].copy_from_slice(root);
        let mut remaining = &mut plain[32..];
        serde_json::to_writer(&mut remaining, &(reservations, hashes)).map_err(|_| SAVE)?;
        let len = LIMIT - remaining.len();
        let sealed = self.store.seal(&plain[..len], &self.aad)?;
        drop(plain);
        if sealed.len() > LIMIT {
            return Err(SAVE.into());
        }
        safe_path(&self.path).map_err(|_| CHANGED)?;
        let mut stage = tempfile::NamedTempFile::new_in(&self.dir).map_err(|_| SAVE)?;
        set_owner_only_file_permissions(stage.path()).map_err(|_| SAVE)?;
        stage.write_all(&sealed).map_err(|_| SAVE)?;
        stage.as_file().sync_all().map_err(|_| SAVE)?;
        // Recheck the original after any OS prompts, immediately before publishing.
        let replacing = self.loaded.get().is_some();
        if self.exists()? != replacing {
            return Err(CHANGED.into());
        }
        if replacing {
            stage.persist(&self.path).map_err(|_| SAVE)?;
        } else {
            stage.persist_noclobber(&self.path).map_err(|_| SAVE)?;
        }
        #[cfg(unix)]
        File::open(&self.dir)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| SAVE)?;
        self.loaded.set(Some(sha256(&sealed)));
        Ok(())
    }
}

fn validate(root: &[u8], hashes: &[String]) -> Result<(), String> {
    if constant_time_eq(root, &[0; 32]) || hashes.len() > LIMIT / 67 {
        return Err(INVALID.into());
    }
    let mut seen = HashSet::new();
    let lower_hex = |b: u8| b.is_ascii_hexdigit() && !b.is_ascii_uppercase();
    for hash in hashes {
        if hash.len() != 64 || !hash.bytes().all(lower_hex) || !seen.insert(hash) {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chacha20poly1305::{
        ChaCha20Poly1305, KeyInit,
        aead::{Aead, Payload},
    };
    use cloak_core::storage::{FINANCIAL_STATE_REL_PATHS, purge_non_financial_app_data};
    use std::fs;

    // No keyring, production profiles or persistent test keys.
    struct TestEnvelope(ChaCha20Poly1305);

    impl Envelope for TestEnvelope {
        fn seal(&self, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
            let nonce = rand::random::<[u8; 12]>();
            let body = Payload { msg: plain, aad };
            let encrypted = self.0.encrypt(&nonce.into(), body).map_err(|_| INVALID)?;
            let mut sealed = nonce.to_vec();
            sealed.extend(encrypted);
            Ok(sealed)
        }

        fn unseal(&self, bytes: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
            let (nonce, msg) = bytes.split_at_checked(12).ok_or(INVALID)?;
            let nonce: [u8; 12] = nonce.try_into().map_err(|_| INVALID)?;
            self.0
                .decrypt(&nonce.into(), Payload { msg, aad })
                .map(Zeroizing::new)
                .map_err(|_| INVALID.into())
        }
    }

    fn open(dir: &Path) -> Vault {
        let mut vault = Vault::open(dir).unwrap();
        let cipher = ChaCha20Poly1305::new_from_slice(&[8; 32]).unwrap();
        vault.store = Box::new(TestEnvelope(cipher));
        vault
    }

    #[test]
    fn root_and_journal_reopen_together_and_survive_a_settings_reset() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let root = [17; 32];
        let hashes = vec!["a1".repeat(32)];
        let vault = open(dir);
        assert!(!vault.exists().unwrap());
        assert!(Vault::open(dir).is_err());
        assert!(vault.create(&[0; 32]).is_err());
        vault.create(&root).unwrap();
        let initial = fs::read(&vault.path).unwrap();
        assert!(vault.create(&[44; 32]).is_err());
        assert_eq!(fs::read(&vault.path).unwrap(), initial);
        let (loaded, history, calls) = vault.load().unwrap();
        assert_eq!(*loaded, root);
        assert!(calls.is_empty());
        vault.update(&root, &history, &hashes).unwrap();
        let updated = fs::read(&vault.path).unwrap();
        assert_ne!(initial, updated);
        assert!(!updated.windows(32).any(|w| w == root));
        assert!(!updated.windows(64).any(|w| w == hashes[0].as_bytes()));
        assert!(Vault::open(dir).is_err());
        drop(vault);

        assert!(FINANCIAL_STATE_REL_PATHS.contains(&"tacit/starfish-wallet.seal"));
        purge_non_financial_app_data(dir).unwrap();
        let vault = open(dir);
        assert!(vault.exists().unwrap());
        assert!(vault.update(&root, &history, &hashes).is_err());
        let (loaded, saved, calls) = vault.load().unwrap();
        assert_eq!(*loaded, root);
        assert_eq!(calls, hashes);
        assert!(vault.update(&[37; 32], &saved, &calls).is_err());
        assert!(vault.update(&root, &saved, &[]).is_err());
        for bad in ["A".repeat(64), "1".repeat(63), hashes[0].clone()] {
            let mut next = hashes.clone();
            next.push(bad);
            assert!(vault.update(&root, &saved, &next).is_err());
        }
        assert_eq!(fs::read(&vault.path).unwrap(), updated);
        // Even another valid envelope for this wallet cannot replace a loaded snapshot.
        fs::write(&vault.path, &initial).unwrap();
        assert!(vault.update(&root, &saved, &hashes).is_err());
        assert_eq!(fs::read(&vault.path).unwrap(), initial);
    }

    #[test]
    fn tampering_corruption_and_profile_swaps_never_become_an_empty_wallet() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let root = [42; 32];
        let source = open(a.path());
        source.create(&root).unwrap();
        let dest = open(b.path());
        fs::copy(&source.path, &dest.path).unwrap();
        assert!(dest.load().is_err());
        assert!(dest.create(&root).is_err());

        let mut flipped = fs::read(&source.path).unwrap();
        flipped[15] ^= 1;
        let mut malformed = root.to_vec();
        malformed.extend_from_slice(b"{}");
        let bad_history = source.store.seal(&malformed, &source.aad).unwrap();
        let path = source.path.clone();
        drop(source);
        for bytes in [flipped, bad_history, vec![]] {
            fs::write(&path, &bytes).unwrap();
            let vault = open(a.path());
            assert!(vault.exists().unwrap());
            assert!(vault.load().is_err());
            assert!(vault.create(&root).is_err());
            assert!(vault.update(&root, &Reservations::default(), &[]).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        File::create(&path)
            .unwrap()
            .set_len(LIMIT as u64 + 1)
            .unwrap();
        let vault = open(a.path());
        assert!(vault.load().is_err());
        assert!(vault.create(&root).is_err());
        assert_eq!(fs::metadata(path).unwrap().len(), LIMIT as u64 + 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirected_paths_duplicate_links_and_replaced_locks() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let target = tempfile::tempdir().unwrap();
        symlink(target.path(), dir.join("tacit")).unwrap();
        assert!(Vault::open(dir).is_err());
        fs::remove_file(dir.join("tacit")).unwrap();

        let vault = open(dir);
        let lock = vault.dir.join(".starfish-wallet.seal.lock");
        let path = vault.path.clone();
        let root = [33; 32];
        vault.create(&root).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let bytes = fs::read(&path).unwrap();
        let duplicate = dir.join("duplicate");
        fs::hard_link(&path, &duplicate).unwrap();
        assert!(vault.load().is_err());
        fs::remove_file(duplicate).unwrap();
        vault.load().unwrap();
        fs::remove_file(&lock).unwrap();
        File::create(&lock).unwrap();
        assert!(vault.update(&root, &Reservations::default(), &[]).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        drop(vault);

        fs::remove_file(&lock).unwrap();
        symlink(&path, &lock).unwrap();
        assert!(Vault::open(dir).is_err());
        fs::remove_file(&lock).unwrap();
        fs::rename(&path, &lock).unwrap();
        symlink(&lock, &path).unwrap();
        assert!(Vault::open(dir).is_err());
        assert_eq!(fs::read(&lock).unwrap(), bytes);
    }
}
