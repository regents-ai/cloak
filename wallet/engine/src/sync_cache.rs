//! Dual-signed (Ed25519 + FIPS 204 ML-DSA-65), quorum-anchored `sync-cache-v2` public snapshot store.

use std::{collections::BTreeSet, fs, path::{Path, PathBuf}};

use alloy::primitives::B256;
use aws_lc_rs::signature::{ED25519, ML_DSA_65, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{chain::QuorumRpc, protocol::{Code, Failure}, state::csw2};

pub const SYNC_CACHE_SIGNING_DOMAIN: &[u8] = b"regents-cloak-sync-cache-v2\n";
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_OBJECT_BYTES: u64 = 256 * 1024 * 1024;
const ALLOWED_PREFIXES: &[&str] = &["railgun/", "ppoi/", "privacy-pools/"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedSnapshotKeys {
    pub ed25519_public_key: Vec<u8>,
    pub ml_dsa_65_public_key: Vec<u8>,
}

impl PinnedSnapshotKeys {
    pub fn ed25519_fingerprint_sha256(&self) -> String { sha256_hex(&self.ed25519_public_key) }
    pub fn ml_dsa_65_fingerprint_sha256(&self) -> String { sha256_hex(&self.ml_dsa_65_public_key) }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCacheV2File {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCacheV2Manifest {
    pub version: u32,
    pub release: String,
    pub chain_id: u64,
    pub created_at_unix: i64,
    pub finalized_block_number: u64,
    pub finalized_block_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub railgun_merkle_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ppoi_merkle_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_pools_asp_root: Option<String>,
    pub files: Vec<SyncCacheV2File>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedSyncCacheBundle {
    pub manifest_json: String,
    pub ed25519_signature_hex: String,
    pub ml_dsa_65_signature_hex: String,
    pub ed25519_pubkey_sha256: String,
    pub ml_dsa_65_pubkey_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedSnapshotKeysHex {
    #[serde(alias = "ed25519_public_key_hex")]
    pub ed25519_public_key_hex: String,
    #[serde(alias = "ml_dsa_65_public_key_hex")]
    pub ml_dsa_65_public_key_hex: String,
}

impl PinnedSnapshotKeysHex {
    pub fn decode(&self) -> Result<PinnedSnapshotKeys, Failure> {
        let ed = hex::decode(self.ed25519_public_key_hex.trim()).map_err(|_| Failure::invalid_request("Invalid Ed25519 public key hex.", "sync_cache ed_pubkey"))?;
        let pq = hex::decode(self.ml_dsa_65_public_key_hex.trim()).map_err(|_| Failure::invalid_request("Invalid ML-DSA-65 public key hex.", "sync_cache pq_pubkey"))?;
        Ok(PinnedSnapshotKeys { ed25519_public_key: ed, ml_dsa_65_public_key: pq })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallSyncCacheRequest {
    pub bundle: SignedSyncCacheBundle,
    #[serde(default, alias = "objects_hex")]
    pub objects_hex: std::collections::BTreeMap<String, String>,
    #[serde(default, alias = "test_pinned_keys")]
    pub test_pinned_keys: Option<PinnedSnapshotKeysHex>,
}

pub fn live_pinned_snapshot_keys() -> Option<PinnedSnapshotKeys> { None }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCacheStatusReply {
    pub schema_version: String,
    pub installed: bool,
    pub chain_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalized_block_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalized_block_hash: Option<String>,
    pub verified_file_count: usize,
    pub total_file_count: usize,
    pub dual_signature_required: bool,
    pub quorum_anchor_required: bool,
}

pub fn sha256_hex(bytes: &[u8]) -> String { hex::encode(Sha256::digest(bytes)) }

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn assert_safe_relative_path(path: &str) -> Result<(), Failure> {
    if path.is_empty() || path.starts_with('/') || path.ends_with('/') || path.contains(['\0', '\\'])
        || !path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
    {
        return Err(Failure::invalid_request("Snapshot file path contains unsafe characters.", "sync_cache path"));
    }
    if path.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(Failure::invalid_request("Snapshot file path contains a directory traversal segment.", "sync_cache path_traversal"));
    }
    if !ALLOWED_PREFIXES.iter().any(|p| path.starts_with(p)) {
        return Err(Failure::invalid_request("Snapshot file path is outside allowed protocol prefixes.", "sync_cache path_prefix"));
    }
    Ok(())
}

pub fn parse_manifest(raw: &str, expected_chain_id: u64) -> Result<(SyncCacheV2Manifest, B256), Failure> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(Failure::rejected("Sync-cache v2 manifest exceeds maximum size.", "sync_cache manifest_size"));
    }
    let m: SyncCacheV2Manifest = serde_json::from_str(raw).map_err(|_| Failure::invalid_request("Sync-cache v2 manifest JSON is malformed.", "sync_cache json"))?;
    if m.version != 2 { return Err(Failure::rejected("Unsupported sync-cache manifest version; version 2 is required.", "sync_cache version")); }
    if m.chain_id != expected_chain_id { return Err(Failure::rejected("Sync-cache manifest chain ID does not match the active network.", "sync_cache chain_id")); }
    if m.release.is_empty() || m.release.len() > 128 || !m.release.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return Err(Failure::invalid_request("Sync-cache manifest release ID is invalid.", "sync_cache release"));
    }
    if m.finalized_block_number == 0 { return Err(Failure::rejected("Sync-cache manifest finalized block number must be positive.", "sync_cache finalized_block")); }
    let hash: B256 = m.finalized_block_hash.parse().map_err(|_| Failure::invalid_request("Sync-cache manifest finalized block hash must be a 32-byte 0x hex hash.", "sync_cache finalized_hash"))?;
    if hash == B256::ZERO { return Err(Failure::rejected("Sync-cache manifest finalized block hash cannot be zero.", "sync_cache finalized_hash_zero")); }
    if m.files.is_empty() { return Err(Failure::rejected("Sync-cache manifest lists no snapshot files.", "sync_cache empty_files")); }
    let mut seen = BTreeSet::new();
    for f in &m.files {
        assert_safe_relative_path(&f.path)?;
        if !seen.insert(f.path.clone()) { return Err(Failure::rejected("Sync-cache manifest contains duplicate file paths.", "sync_cache duplicate_file")); }
        if f.bytes == 0 || f.bytes > MAX_OBJECT_BYTES { return Err(Failure::rejected("Sync-cache manifest file size is out of bounds.", "sync_cache file_size")); }
        if !is_valid_sha256_hex(&f.sha256) { return Err(Failure::invalid_request("Sync-cache manifest file SHA-256 digest is malformed.", "sync_cache sha256")); }
    }
    Ok((m, hash))
}

fn signing_message(manifest_json: &str) -> Vec<u8> {
    [SYNC_CACHE_SIGNING_DOMAIN, manifest_json.as_bytes()].concat()
}

pub fn verify_dual_signed_manifest(bundle: &SignedSyncCacheBundle, pinned: &PinnedSnapshotKeys, expected_chain_id: u64) -> Result<(SyncCacheV2Manifest, B256), Failure> {
    if !bundle.ed25519_pubkey_sha256.eq_ignore_ascii_case(&pinned.ed25519_fingerprint_sha256())
        || !bundle.ml_dsa_65_pubkey_sha256.eq_ignore_ascii_case(&pinned.ml_dsa_65_fingerprint_sha256())
    {
        return Err(Failure::rejected("Sync-cache snapshot signing key fingerprint does not match Cloak's pinned release keys.", "sync_cache key_pin_mismatch"));
    }
    let ed_sig = hex::decode(bundle.ed25519_signature_hex.trim()).map_err(|_| Failure::rejected("Sync-cache Ed25519 signature is not valid hex.", "sync_cache ed25519_hex"))?;
    let pq_sig = hex::decode(bundle.ml_dsa_65_signature_hex.trim()).map_err(|_| Failure::rejected("Sync-cache ML-DSA-65 signature is not valid hex.", "sync_cache mldsa65_hex"))?;
    let msg = signing_message(&bundle.manifest_json);
    UnparsedPublicKey::new(&ED25519, &pinned.ed25519_public_key).verify(&msg, &ed_sig)
        .map_err(|_| Failure::rejected("Sync-cache Ed25519 manifest signature failed verification.", "sync_cache ed25519_invalid"))?;
    UnparsedPublicKey::new(&ML_DSA_65, &pinned.ml_dsa_65_public_key).verify(&msg, &pq_sig)
        .map_err(|_| Failure::rejected("Sync-cache ML-DSA-65 post-quantum manifest signature failed verification.", "sync_cache mldsa65_invalid"))?;
    parse_manifest(&bundle.manifest_json, expected_chain_id)
}

pub async fn verify_manifest_quorum_anchor(rpc: &QuorumRpc, manifest: &SyncCacheV2Manifest, expected_block_hash: B256) -> Result<(), Failure> {
    if rpc.block_hash(manifest.finalized_block_number).await? != expected_block_hash {
        return Err(Failure::rejected("Sync-cache snapshot finalized block hash disagrees with on-chain RPC quorum.", "sync_cache quorum_anchor_mismatch"));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct SyncCacheV2Store {
    root: PathBuf,
    objects_dir: PathBuf,
}

impl SyncCacheV2Store {
    pub fn new(state_directory: &Path) -> Result<Self, Failure> {
        let root = state_directory.join("sync-cache-v2");
        let objects_dir = root.join("objects");
        csw2::prepare_owner_dir(&root, "sync_cache dir")?;
        csw2::prepare_owner_dir(&objects_dir, "sync_cache objects")?;
        Ok(Self { root, objects_dir })
    }

    pub fn manifest_path(&self) -> PathBuf { self.root.join("manifest.json") }

    pub fn object_path(&self, sha256: &str) -> Result<PathBuf, Failure> {
        if !is_valid_sha256_hex(sha256) { return Err(Failure::invalid_request("Invalid sync-cache object hash.", "sync_cache object_hash")); }
        Ok(self.objects_dir.join(sha256))
    }

    pub fn install_object(&self, file: &SyncCacheV2File, bytes: &[u8]) -> Result<(), Failure> {
        assert_safe_relative_path(&file.path)?;
        if bytes.len() as u64 != file.bytes { return Err(Failure::rejected("Sync-cache object byte length does not match manifest.", "sync_cache object_size")); }
        if sha256_hex(bytes) != file.sha256 { return Err(Failure::rejected("Sync-cache object SHA-256 digest does not match manifest.", "sync_cache object_sha256")); }
        csw2::write_atomic(&self.object_path(&file.sha256)?, bytes, "sync_cache object_write")
    }

    pub fn read_verified_object(&self, file: &SyncCacheV2File) -> Result<Option<Vec<u8>>, Failure> {
        let Ok(bytes) = fs::read(self.object_path(&file.sha256)?) else { return Ok(None); };
        if bytes.len() as u64 != file.bytes || sha256_hex(&bytes) != file.sha256 {
            return Err(Failure::new(Code::StateUnreadable, "An installed sync-cache object failed SHA-256 verification.", "sync_cache object_corrupt"));
        }
        Ok(Some(bytes))
    }

    pub async fn activate_signed_bundle(&self, bundle: &SignedSyncCacheBundle, pinned: &PinnedSnapshotKeys, rpc: &QuorumRpc, expected_chain_id: u64) -> Result<SyncCacheV2Manifest, Failure> {
        let (manifest, finalized_hash) = verify_dual_signed_manifest(bundle, pinned, expected_chain_id)?;
        verify_manifest_quorum_anchor(rpc, &manifest, finalized_hash).await?;
        self.activate_verified_manifest(&manifest, &bundle.manifest_json)
    }

    pub fn activate_verified_manifest(&self, manifest: &SyncCacheV2Manifest, raw_manifest_json: &str) -> Result<SyncCacheV2Manifest, Failure> {
        for file in &manifest.files {
            if self.read_verified_object(file)?.is_none() {
                return Err(Failure::rejected("Cannot activate an incomplete sync-cache v2 snapshot.", "sync_cache incomplete"));
            }
        }
        csw2::write_atomic(&self.manifest_path(), raw_manifest_json.as_bytes(), "sync_cache manifest_write")?;
        Ok(manifest.clone())
    }

    pub fn read_verified_by_path(&self, expected_chain_id: u64, relative_path: &str) -> Result<Option<Vec<u8>>, Failure> {
        assert_safe_relative_path(relative_path)?;
        let Ok(raw) = fs::read_to_string(self.manifest_path()) else { return Ok(None); };
        let (manifest, _) = parse_manifest(&raw, expected_chain_id)?;
        let Some(entry) = manifest.files.iter().find(|f| f.path == relative_path) else { return Ok(None); };
        self.read_verified_object(entry)
    }

    pub fn status(&self, chain_id: u64) -> SyncCacheStatusReply {
        let empty = SyncCacheStatusReply {
            schema_version: "cloak-wallet/v1".to_owned(), installed: false, chain_id, release: None,
            finalized_block_number: None, finalized_block_hash: None, verified_file_count: 0, total_file_count: 0,
            dual_signature_required: true, quorum_anchor_required: true,
        };
        let Ok(raw) = fs::read_to_string(self.manifest_path()) else { return empty; };
        let Ok((m, _)) = parse_manifest(&raw, chain_id) else { return empty; };
        let verified = m.files.iter().filter(|f| matches!(self.read_verified_object(f), Ok(Some(_)))).count();
        let total = m.files.len();
        SyncCacheStatusReply {
            installed: verified == total && total > 0, release: Some(m.release),
            finalized_block_number: Some(m.finalized_block_number), finalized_block_hash: Some(m.finalized_block_hash),
            verified_file_count: verified, total_file_count: total, ..empty
        }
    }
}

pub fn sign_manifest_dual(
    manifest_json: String,
    ed_kp: &aws_lc_rs::signature::Ed25519KeyPair,
    pq_kp: &aws_lc_rs::signature::PqdsaKeyPair,
) -> Result<(SignedSyncCacheBundle, PinnedSnapshotKeys), Failure> {
    use aws_lc_rs::signature::KeyPair;
    let msg = signing_message(&manifest_json);
    let ed_sig = ed_kp.sign(&msg);
    let mut pq_sig = vec![0u8; pq_kp.algorithm().signature_len()];
    let pq_len = pq_kp.sign(&msg, &mut pq_sig).map_err(|_| Failure::internal("sync_cache mldsa65_sign"))?;
    pq_sig.truncate(pq_len);
    let pinned = PinnedSnapshotKeys { ed25519_public_key: ed_kp.public_key().as_ref().to_vec(), ml_dsa_65_public_key: pq_kp.public_key().as_ref().to_vec() };
    let bundle = SignedSyncCacheBundle {
        manifest_json, ed25519_signature_hex: hex::encode(ed_sig.as_ref()), ml_dsa_65_signature_hex: hex::encode(&pq_sig),
        ed25519_pubkey_sha256: pinned.ed25519_fingerprint_sha256(), ml_dsa_65_pubkey_sha256: pinned.ml_dsa_65_fingerprint_sha256(),
    };
    Ok((bundle, pinned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};

    #[test]
    fn dual_signed_manifest_verifies_and_rejects_tampering_and_traversal() {
        let ed_kp = Ed25519KeyPair::generate().unwrap();
        let pq_kp = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
        let leaf = br#"{"page":0,"leaves":["0x1111"]}"#;
        let manifest = SyncCacheV2Manifest {
            version: 2, release: "2026-12-07-mainnet".into(), chain_id: 1, created_at_unix: 1_765_100_000,
            finalized_block_number: 26_559_011, finalized_block_hash: format!("{:#x}", B256::repeat_byte(0xab)),
            railgun_merkle_root: Some(format!("{:#x}", B256::repeat_byte(0xcd))), ppoi_merkle_root: Some(format!("{:#x}", B256::repeat_byte(0xef))),
            privacy_pools_asp_root: None, files: vec![SyncCacheV2File { path: "ppoi/page-0.json".into(), bytes: leaf.len() as u64, sha256: sha256_hex(leaf) }],
        };
        let (bundle, pinned) = sign_manifest_dual(serde_json::to_string(&manifest).unwrap(), &ed_kp, &pq_kp).unwrap();
        let (parsed, hash) = verify_dual_signed_manifest(&bundle, &pinned, 1).unwrap();
        assert_eq!((parsed.finalized_block_number, hash), (26_559_011, B256::repeat_byte(0xab)));
        assert_eq!(verify_dual_signed_manifest(&bundle, &pinned, 11_155_111).unwrap_err().place, "sync_cache chain_id");

        let mut bad_pq = bundle.clone();
        let mut pb = hex::decode(&bad_pq.ml_dsa_65_signature_hex).unwrap(); pb[0] ^= 0xff;
        bad_pq.ml_dsa_65_signature_hex = hex::encode(pb);
        assert_eq!(verify_dual_signed_manifest(&bad_pq, &pinned, 1).unwrap_err().place, "sync_cache mldsa65_invalid");

        let mut bad_ed = bundle.clone();
        let mut eb = hex::decode(&bad_ed.ed25519_signature_hex).unwrap(); eb[0] ^= 0xff;
        bad_ed.ed25519_signature_hex = hex::encode(eb);
        assert_eq!(verify_dual_signed_manifest(&bad_ed, &pinned, 1).unwrap_err().place, "sync_cache ed25519_invalid");

        let mut wrong_pin = pinned.clone();
        wrong_pin.ed25519_public_key = Ed25519KeyPair::generate().unwrap().public_key().as_ref().to_vec();
        assert_eq!(verify_dual_signed_manifest(&bundle, &wrong_pin, 1).unwrap_err().place, "sync_cache key_pin_mismatch");

        let dir = std::env::temp_dir().join(format!("cloak-sync-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir); fs::create_dir_all(&dir).unwrap();
        let store = SyncCacheV2Store::new(&dir).unwrap();
        assert_eq!(store.activate_verified_manifest(&parsed, &bundle.manifest_json).unwrap_err().place, "sync_cache incomplete");
        store.install_object(&parsed.files[0], leaf).unwrap();
        store.activate_verified_manifest(&parsed, &bundle.manifest_json).unwrap();
        assert!(store.status(1).installed);
        assert_eq!(store.read_verified_by_path(1, "ppoi/page-0.json").unwrap().unwrap(), leaf);
        fs::write(store.object_path(&parsed.files[0].sha256).unwrap(), b"corrupted").unwrap();
        assert_eq!(store.read_verified_by_path(1, "ppoi/page-0.json").unwrap_err().place, "sync_cache object_corrupt");
        let _ = fs::remove_dir_all(&dir);

        let mut bad_m = manifest;
        bad_m.files[0].path = "railgun/../../etc/passwd".into();
        assert_eq!(parse_manifest(&serde_json::to_string(&bad_m).unwrap(), 1).unwrap_err().place, "sync_cache path_traversal");
    }
}
