//! AEAD-encrypted KV prompt prefix cache (`XChaCha20-Poly1305`) with ephemeral session key,
//! keyed HMAC-SHA256 filenames (zero prompt leakage), `0600` perms, LRU budget, and `shred_all()`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use thiserror::Error;
use zeroize::Zeroize;

use crate::storage::{
    make_owner_only_dir, open_regular_file_no_follow, reject_symlink_path,
    write_owner_only_atomically,
};

type HmacSha256 = Hmac<Sha256>;
type EkvScanOutput = (Vec<(PathBuf, u64, SystemTime)>, Vec<String>);
pub const DEFAULT_KV_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAGIC_V1: &[u8; 4] = b"CKV1";

#[derive(Debug, Error)]
pub enum KvCacheError {
    #[error("KV cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("KV cache AEAD encryption failed.")]
    Encrypt,
    #[error("KV cache AEAD authentication failed.")]
    Decrypt,
    #[error("KV cache blob exceeds disk budget.")]
    OversizedBlob,
}

#[derive(Clone)]
pub enum KvCacheKeyMode {
    Ephemeral,
    Sealed([u8; 32]),
}
impl Drop for KvCacheKeyMode {
    fn drop(&mut self) {
        if let Self::Sealed(k) = self {
            k.zeroize();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedKvCacheStatus {
    pub directory: String,
    pub mode: String,
    pub entry_count: usize,
    pub used_bytes: u64,
    pub max_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShredReport {
    pub removed: usize,
    pub failed: usize,
    pub remaining_entries: usize,
    pub remaining_bytes: u64,
    pub first_error: Option<String>,
}

struct KeyMaterial {
    ephemeral: bool,
    key: [u8; 32],
}
impl Drop for KeyMaterial {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

pub struct EncryptedKvCache {
    dir: PathBuf,
    max_bytes: u64,
    key: Mutex<KeyMaterial>,
}

impl EncryptedKvCache {
    pub fn default_dir(data_dir: &Path) -> PathBuf {
        data_dir.join("kv-cache")
    }

    pub fn open(
        dir: impl Into<PathBuf>,
        max_bytes: u64,
        mode: KvCacheKeyMode,
    ) -> Result<Self, KvCacheError> {
        let dir = dir.into();
        reject_symlink_path(&dir)?;
        make_owner_only_dir(&dir)?;
        let (ephemeral, key) = match &mode {
            KvCacheKeyMode::Ephemeral => (true, random_key()),
            KvCacheKeyMode::Sealed(k) => (false, *k),
        };
        Ok(Self {
            dir,
            max_bytes: max_bytes.max(4096),
            key: Mutex::new(KeyMaterial { ephemeral, key }),
        })
    }

    fn prefix_hash_hex_with_key(key: &[u8; 32], model_sha: &str, prefix_key: &[u8]) -> String {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("32-byte key");
        mac.update(b"cloak-kv-name-v1:");
        mac.update(model_sha.as_bytes());
        mac.update(b":");
        mac.update(prefix_key);
        hex::encode(mac.finalize().into_bytes())
    }

    pub fn prefix_hash_hex(&self, model_sha: &str, prefix_key: &[u8]) -> String {
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key)
    }

    pub fn put(
        &self,
        model_sha: &str,
        prefix_key: &[u8],
        plaintext: &[u8],
    ) -> Result<String, KvCacheError> {
        if (plaintext.len() as u64).saturating_add(64) > self.max_bytes {
            return Err(KvCacheError::OversizedBlob);
        }
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let hash = Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key);
        let aad = format!("cloak-kv-cache-v1:{model_sha}:{hash}");
        let ct = XChaCha20Poly1305::new((&km.key).into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| KvCacheError::Encrypt)?;
        let blob = [MAGIC_V1.as_slice(), &nonce, &ct].concat();
        reject_symlink_path(&self.dir)?;
        self.evict_lru_for(blob.len() as u64)?;
        let target = self.dir.join(format!("{hash}.ekv"));
        reject_symlink_path(&target)?;
        write_owner_only_atomically(&target, &blob)?;
        Ok(hash)
    }

    pub fn get(&self, model_sha: &str, prefix_key: &[u8]) -> Result<Option<Vec<u8>>, KvCacheError> {
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let hash = Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key);
        let path = self.dir.join(format!("{hash}.ekv"));
        let Some((mut file, _)) = open_regular_file_no_follow(&path, "KV cache entry")? else {
            return Ok(None);
        };
        let mut blob = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut blob)?;
        if blob.len() < 44 || &blob[..4] != MAGIC_V1 {
            return Err(KvCacheError::Decrypt);
        }
        let aad = format!("cloak-kv-cache-v1:{model_sha}:{hash}");
        XChaCha20Poly1305::new((&km.key).into())
            .decrypt(
                XNonce::from_slice(&blob[4..28]),
                Payload {
                    msg: &blob[28..],
                    aad: aad.as_bytes(),
                },
            )
            .map(Some)
            .map_err(|_| KvCacheError::Decrypt)
    }

    pub fn delete(&self, model_sha: &str, prefix_key: &[u8]) -> Result<bool, KvCacheError> {
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.dir.join(format!(
            "{}.ekv",
            Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key)
        ));
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(KvCacheError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "refusing to delete symlinked KV cache entry",
                )));
            }
            Ok(meta) if !meta.is_file() => return Ok(false),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(KvCacheError::Io(err)),
        }
        shred_file(&path)?;
        Ok(true)
    }

    pub fn shred_all_detailed(&self) -> ShredReport {
        let mut km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let mut removed = 0usize;
        let mut failed = 0usize;
        let mut first_error = None;
        let mut record_err = |msg: String| {
            failed += 1;
            if first_error.is_none() {
                first_error = Some(msg);
            }
        };

        if let Err(err) = reject_symlink_path(&self.dir) {
            record_err(format!("kv-cache directory: {err}"));
        } else {
            match self.scan_ekv_entries_checked() {
                Ok((entries, scan_errors)) => {
                    for err in scan_errors {
                        record_err(err);
                    }
                    for (p, _, _) in entries {
                        match shred_file(&p) {
                            Ok(()) => removed += 1,
                            Err(err) => {
                                let name =
                                    p.file_name().and_then(|n| n.to_str()).unwrap_or("kv-entry");
                                record_err(format!("{name}: {err}"));
                            }
                        }
                    }
                }
                Err(err) => record_err(format!("kv-cache read_dir: {err}")),
            }
        }
        let _ = record_err;
        km.key.zeroize();
        km.key = random_key();
        km.ephemeral = true;
        let (remaining_entries, remaining_bytes) = match self.scan_ekv_entries_checked() {
            Ok((remaining, _)) => (
                remaining.len(),
                remaining.iter().map(|(_, len, _)| *len).sum(),
            ),
            Err(err) => {
                if first_error.is_none() {
                    failed += 1;
                    first_error = Some(format!("kv-cache post-shred verify: {err}"));
                }
                (0, 0)
            }
        };
        ShredReport {
            removed,
            failed,
            remaining_entries,
            remaining_bytes,
            first_error,
        }
    }

    pub fn shred_all(&self) -> Result<usize, KvCacheError> {
        let report = self.shred_all_detailed();
        if report.failed > 0 {
            let detail = report
                .first_error
                .unwrap_or_else(|| "file removal failed".into());
            return Err(KvCacheError::Io(std::io::Error::other(format!(
                "failed to shred {} KV cache entry(s) ({} removed, {} remaining): {detail}",
                report.failed, report.removed, report.remaining_entries
            ))));
        }
        Ok(report.removed)
    }

    pub fn status(&self) -> EncryptedKvCacheStatus {
        let entries = self.ekv_entries();
        let used_bytes = entries.iter().map(|(_, l, _)| *l).sum();
        let ephemeral = self.key.lock().unwrap_or_else(|e| e.into_inner()).ephemeral;
        EncryptedKvCacheStatus {
            directory: self.dir.to_string_lossy().into_owned(),
            mode: if ephemeral { "ephemeral" } else { "sealed" }.into(),
            entry_count: entries.len(),
            used_bytes,
            max_bytes: self.max_bytes,
        }
    }

    fn scan_ekv_entries_checked(&self) -> std::io::Result<EkvScanOutput> {
        let rd = match fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Vec::new(), Vec::new()));
            }
            Err(err) => return Err(err),
        };
        let mut entries = Vec::new();
        let mut errors = Vec::new();
        for item in rd {
            let entry = match item {
                Ok(e) => e,
                Err(err) => {
                    errors.push(format!("kv-cache entry: {err}"));
                    continue;
                }
            };
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("ekv") {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("kv-entry");
            match fs::symlink_metadata(&p) {
                Ok(m) if m.file_type().is_symlink() => {
                    errors.push(format!("{name}: refusing symlinked KV cache entry"));
                }
                Ok(m) if m.is_file() => {
                    entries.push((p, m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
                }
                Ok(_) => {}
                Err(err) => errors.push(format!("{name}: {err}")),
            }
        }
        Ok((entries, errors))
    }

    fn ekv_entries(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        self.scan_ekv_entries_checked()
            .map(|(entries, _)| entries)
            .unwrap_or_default()
    }

    fn evict_lru_for(&self, incoming: u64) -> Result<(), KvCacheError> {
        let mut items = self.ekv_entries();
        let mut total: u64 = items.iter().map(|(_, l, _)| *l).sum();
        if total.saturating_add(incoming) <= self.max_bytes {
            return Ok(());
        }
        items.sort_by_key(|(_, _, t)| *t);
        for (path, len, _) in items {
            if total.saturating_add(incoming) <= self.max_bytes {
                break;
            }
            if shred_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
        Ok(())
    }
}

fn random_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    OsRng.fill_bytes(&mut k);
    k
}

fn shred_file(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to shred symbolic link",
        ));
    }
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "KV cache entry is not a regular file",
        ));
    }
    let n = (meta.len() as usize).min(64 * 1024);
    if n > 0 {
        let mut opts = OpenOptions::new();
        opts.write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW);
        }
        if let Ok(mut f) = opts.open(path) {
            let _ = f.write_all(&vec![0u8; n]);
            let _ = f.flush();
        }
    }
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_aead_detects_tamper_enforces_budget_and_shreds() {
        let dir = tempfile::tempdir().unwrap();
        let cache = EncryptedKvCache::open(dir.path(), 8192, KvCacheKeyMode::Ephemeral).unwrap();
        let secret = b"SECRET_SYSTEM_PROMPT_KV_TENSOR_BYTES";
        let hash = cache.put("model-1", b"sys-1", secret).unwrap();
        let path = dir.path().join(format!("{hash}.ekv"));
        let disk = fs::read(&path).unwrap();
        assert!(!disk.windows(secret.len()).any(|w| w == secret));
        assert_eq!(
            cache.get("model-1", b"sys-1").unwrap().as_deref(),
            Some(secret.as_slice())
        );
        let mut bad = disk.clone();
        *bad.last_mut().unwrap() ^= 0xff;
        fs::write(&path, &bad).unwrap();
        assert!(matches!(
            cache.get("model-1", b"sys-1"),
            Err(KvCacheError::Decrypt)
        ));
        for k in [b"k1", b"k2", b"k3"] {
            cache.put("m", k, &vec![0x42u8; 4000]).unwrap();
        }
        assert!(cache.status().used_bytes <= 8192);
        let prev = cache.prefix_hash_hex("m", b"k3");
        assert!(
            cache.shred_all().unwrap() >= 1
                && cache.status().entry_count == 0
                && cache.prefix_hash_hex("m", b"k3") != prev
        );

        let sealed_dir = tempfile::tempdir().unwrap();
        let sealed =
            EncryptedKvCache::open(sealed_dir.path(), 8192, KvCacheKeyMode::Sealed([7u8; 32]))
                .unwrap();
        assert_eq!(sealed.status().mode, "sealed");
        sealed.put("m", b"p", b"payload").unwrap();
        sealed.shred_all().unwrap();
        assert_eq!(
            sealed.status().mode,
            "ephemeral",
            "rotating a sealed key to random memory key must report ephemeral"
        );
    }
}
