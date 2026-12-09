//! AEAD-encrypted KV prompt prefix cache (`XChaCha20-Poly1305`) with ephemeral session key,
//! keyed HMAC-SHA256 filenames (zero prompt leakage), `0600` perms, LRU budget, and `shred_all()`.

use std::fs;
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

use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

type HmacSha256 = Hmac<Sha256>;
pub const DEFAULT_KV_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAGIC_V1: &[u8; 4] = b"CKV1";

#[derive(Debug, Error)]
pub enum KvCacheError {
    #[error("KV cache I/O error: {0}")] Io(#[from] std::io::Error),
    #[error("KV cache AEAD encryption failed.")] Encrypt,
    #[error("KV cache AEAD authentication failed.")] Decrypt,
    #[error("KV cache blob exceeds disk budget.")] OversizedBlob,
}

#[derive(Clone)]
pub enum KvCacheKeyMode { Ephemeral, Sealed([u8; 32]) }
impl Drop for KvCacheKeyMode {
    fn drop(&mut self) { if let Self::Sealed(k) = self { k.zeroize(); } }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedKvCacheStatus {
    pub directory: String, pub mode: String, pub entry_count: usize, pub used_bytes: u64, pub max_bytes: u64,
}

struct KeyMaterial { ephemeral: bool, key: [u8; 32] }
impl Drop for KeyMaterial { fn drop(&mut self) { self.key.zeroize(); } }

pub struct EncryptedKvCache { dir: PathBuf, max_bytes: u64, key: Mutex<KeyMaterial> }

impl EncryptedKvCache {
    pub fn default_dir(data_dir: &Path) -> PathBuf { data_dir.join("kv-cache") }

    pub fn open(dir: impl Into<PathBuf>, max_bytes: u64, mode: KvCacheKeyMode) -> Result<Self, KvCacheError> {
        let dir = dir.into();
        make_owner_only_dir(&dir)?;
        let (ephemeral, key) = match &mode {
            KvCacheKeyMode::Ephemeral => (true, random_key()),
            KvCacheKeyMode::Sealed(k) => (false, *k),
        };
        Ok(Self { dir, max_bytes: max_bytes.max(4096), key: Mutex::new(KeyMaterial { ephemeral, key }) })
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

    pub fn put(&self, model_sha: &str, prefix_key: &[u8], plaintext: &[u8]) -> Result<String, KvCacheError> {
        if (plaintext.len() as u64).saturating_add(64) > self.max_bytes { return Err(KvCacheError::OversizedBlob); }
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let hash = Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key);
        let aad = format!("cloak-kv-cache-v1:{model_sha}:{hash}");
        let ct = XChaCha20Poly1305::new((&km.key).into())
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad: aad.as_bytes() })
            .map_err(|_| KvCacheError::Encrypt)?;
        let blob = [MAGIC_V1.as_slice(), &nonce, &ct].concat();
        self.evict_lru_for(blob.len() as u64)?;
        write_owner_only_atomically(&self.dir.join(format!("{hash}.ekv")), &blob)?;
        Ok(hash)
    }

    pub fn get(&self, model_sha: &str, prefix_key: &[u8]) -> Result<Option<Vec<u8>>, KvCacheError> {
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let hash = Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key);
        let path = self.dir.join(format!("{hash}.ekv"));
        if !path.is_file() { return Ok(None); }
        let blob = fs::read(&path)?;
        if blob.len() < 44 || &blob[..4] != MAGIC_V1 { return Err(KvCacheError::Decrypt); }
        let aad = format!("cloak-kv-cache-v1:{model_sha}:{hash}");
        XChaCha20Poly1305::new((&km.key).into())
            .decrypt(XNonce::from_slice(&blob[4..28]), Payload { msg: &blob[28..], aad: aad.as_bytes() })
            .map(Some)
            .map_err(|_| KvCacheError::Decrypt)
    }

    pub fn delete(&self, model_sha: &str, prefix_key: &[u8]) -> Result<bool, KvCacheError> {
        let km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.dir.join(format!("{}.ekv", Self::prefix_hash_hex_with_key(&km.key, model_sha, prefix_key)));
        if !path.is_file() { return Ok(false); }
        shred_file(&path)?;
        Ok(true)
    }

    pub fn shred_all(&self) -> Result<usize, KvCacheError> {
        let mut km = self.key.lock().unwrap_or_else(|e| e.into_inner());
        let mut removed = 0;
        for (p, _, _) in self.ekv_entries() {
            let _ = shred_file(&p);
            removed += 1;
        }
        km.key.zeroize();
        km.key = random_key();
        km.ephemeral = true;
        Ok(removed)
    }

    pub fn status(&self) -> EncryptedKvCacheStatus {
        let entries = self.ekv_entries();
        let used_bytes = entries.iter().map(|(_, l, _)| *l).sum();
        let ephemeral = self.key.lock().unwrap_or_else(|e| e.into_inner()).ephemeral;
        EncryptedKvCacheStatus {
            directory: self.dir.to_string_lossy().into_owned(),
            mode: if ephemeral { "ephemeral" } else { "sealed" }.into(),
            entry_count: entries.len(), used_bytes, max_bytes: self.max_bytes,
        }
    }

    fn ekv_entries(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        fs::read_dir(&self.dir).ok().into_iter().flatten().flatten().filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("ekv") { return None; }
            let m = e.metadata().ok()?;
            m.is_file().then(|| (p, m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
        }).collect()
    }

    fn evict_lru_for(&self, incoming: u64) -> Result<(), KvCacheError> {
        let mut items = self.ekv_entries();
        let mut total: u64 = items.iter().map(|(_, l, _)| *l).sum();
        if total.saturating_add(incoming) <= self.max_bytes { return Ok(()); }
        items.sort_by_key(|(_, _, t)| *t);
        for (path, len, _) in items {
            if total.saturating_add(incoming) <= self.max_bytes { break; }
            let _ = shred_file(&path);
            total = total.saturating_sub(len);
        }
        Ok(())
    }
}

fn random_key() -> [u8; 32] { let mut k = [0u8; 32]; OsRng.fill_bytes(&mut k); k }

fn shred_file(path: &Path) -> std::io::Result<()> {
    if let Ok(m) = fs::metadata(path) {
        let n = (m.len() as usize).min(64 * 1024);
        if n > 0 { let _ = fs::write(path, vec![0u8; n]); }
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
        assert_eq!(cache.get("model-1", b"sys-1").unwrap().as_deref(), Some(secret.as_slice()));
        let mut bad = disk.clone();
        *bad.last_mut().unwrap() ^= 0xff;
        fs::write(&path, &bad).unwrap();
        assert!(matches!(cache.get("model-1", b"sys-1"), Err(KvCacheError::Decrypt)));
        for k in [b"k1", b"k2", b"k3"] { cache.put("m", k, &vec![0x42u8; 4000]).unwrap(); }
        assert!(cache.status().used_bytes <= 8192);
        let prev = cache.prefix_hash_hex("m", b"k3");
        assert!(cache.shred_all().unwrap() >= 1 && cache.status().entry_count == 0 && cache.prefix_hash_hex("m", b"k3") != prev);

        let sealed_dir = tempfile::tempdir().unwrap();
        let sealed = EncryptedKvCache::open(sealed_dir.path(), 8192, KvCacheKeyMode::Sealed([7u8; 32])).unwrap();
        assert_eq!(sealed.status().mode, "sealed");
        sealed.put("m", b"p", b"payload").unwrap();
        sealed.shred_all().unwrap();
        assert_eq!(sealed.status().mode, "ephemeral", "rotating a sealed key to random memory key must report ephemeral");
    }
}
