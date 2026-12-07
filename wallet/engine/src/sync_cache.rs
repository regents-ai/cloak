//! Dual-signed, quorum-anchored `sync-cache-v2` public snapshot store for fast Tor sync.
//!
//! Strictly safer than unsigned HTTP manifests (e.g. `kohaku-cli`):
//! 1. Every `manifest.json` MUST verify **both** a pinned `Ed25519` signature AND a
//!    pinned FIPS 204 `ML-DSA-65` post-quantum signature over a domain-separated payload.
//! 2. Before activation, `manifest.finalized_block_hash` MUST match the on-chain block
//!    hash returned by `QuorumRpc` (requiring >= 2 agreeing RPCs when quorum is active).
//! 3. All objects are stored content-addressed under `<state_dir>/sync-cache-v2/objects/<sha256>`
//!    with `0o700`/`0o600` atomic writes (`csw2`) and re-hashed on every read.
//! 4. Growing chain tips, PPOI root freshness checks, and spend proof submissions ALWAYS
//!    stay live over isolated Tor circuits.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use alloy::primitives::B256;
use aws_lc_rs::signature::{ED25519, ML_DSA_65, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    chain::QuorumRpc,
    protocol::{Code, Failure},
    state::csw2,
};

/// Domain prefix signed by both Ed25519 and FIPS 204 ML-DSA-65 snapshot release keys.
pub const SYNC_CACHE_SIGNING_DOMAIN: &[u8] = b"regents-cloak-sync-cache-v2\n";

/// Maximum manifest size accepted (2 MiB).
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
/// Maximum single snapshot object size (256 MiB).
pub const MAX_OBJECT_BYTES: u64 = 256 * 1024 * 1024;

const ALLOWED_PREFIXES: &[&str] = &["railgun/", "ppoi/", "privacy-pools/"];

/// Pinned public keys (raw bytes) required to verify a signed `sync-cache-v2` manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedSnapshotKeys {
    pub ed25519_public_key: Vec<u8>,
    pub ml_dsa_65_public_key: Vec<u8>,
}

impl PinnedSnapshotKeys {
    pub fn ed25519_fingerprint_sha256(&self) -> String {
        sha256_hex(&self.ed25519_public_key)
    }

    pub fn ml_dsa_65_fingerprint_sha256(&self) -> String {
        sha256_hex(&self.ml_dsa_65_public_key)
    }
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
        let ed = hex::decode(self.ed25519_public_key_hex.trim()).map_err(|_| {
            Failure::invalid_request("Invalid Ed25519 public key hex.", "sync_cache ed_pubkey")
        })?;
        let pq = hex::decode(self.ml_dsa_65_public_key_hex.trim()).map_err(|_| {
            Failure::invalid_request("Invalid ML-DSA-65 public key hex.", "sync_cache pq_pubkey")
        })?;
        Ok(PinnedSnapshotKeys {
            ed25519_public_key: ed,
            ml_dsa_65_public_key: pq,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallSyncCacheRequest {
    pub bundle: SignedSyncCacheBundle,
    /// Map of manifest relative path -> lowercase hex-encoded object bytes.
    #[serde(default, alias = "objects_hex")]
    pub objects_hex: std::collections::BTreeMap<String, String>,
    /// Allowed ONLY on local test chains (`network.is_test() == true`); live networks
    /// strictly reject caller-supplied keys and require Cloak's compiled-in release keys.
    #[serde(default, alias = "test_pinned_keys")]
    pub test_pinned_keys: Option<PinnedSnapshotKeysHex>,
}

/// Returns Cloak's compiled-in production release public keys once provisioned for mainnet.
/// Fails closed (`None`) until official hardware-backed release keys are pinned.
pub fn live_pinned_snapshot_keys() -> Option<PinnedSnapshotKeys> {
    None
}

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

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn assert_safe_relative_path(path: &str) -> Result<(), Failure> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\0')
        || path.contains('\\')
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
    {
        return Err(Failure::invalid_request(
            "Snapshot file path contains unsafe characters.",
            "sync_cache path",
        ));
    }
    if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(Failure::invalid_request(
            "Snapshot file path contains a directory traversal segment.",
            "sync_cache path_traversal",
        ));
    }
    if !ALLOWED_PREFIXES.iter().any(|p| path.starts_with(p)) {
        return Err(Failure::invalid_request(
            "Snapshot file path is outside allowed protocol prefixes.",
            "sync_cache path_prefix",
        ));
    }
    Ok(())
}

/// Parses and structurally validates a `sync-cache-v2` manifest JSON string.
pub fn parse_manifest(
    raw: &str,
    expected_chain_id: u64,
) -> Result<(SyncCacheV2Manifest, B256), Failure> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(Failure::rejected(
            "Sync-cache v2 manifest exceeds maximum size.",
            "sync_cache manifest_size",
        ));
    }
    let manifest: SyncCacheV2Manifest = serde_json::from_str(raw).map_err(|_| {
        Failure::invalid_request(
            "Sync-cache v2 manifest JSON is malformed.",
            "sync_cache json",
        )
    })?;
    if manifest.version != 2 {
        return Err(Failure::rejected(
            "Unsupported sync-cache manifest version; version 2 is required.",
            "sync_cache version",
        ));
    }
    if manifest.chain_id != expected_chain_id {
        return Err(Failure::rejected(
            "Sync-cache manifest chain ID does not match the active network.",
            "sync_cache chain_id",
        ));
    }
    if manifest.release.is_empty()
        || manifest.release.len() > 128
        || !manifest
            .release
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(Failure::invalid_request(
            "Sync-cache manifest release ID is invalid.",
            "sync_cache release",
        ));
    }
    if manifest.finalized_block_number == 0 {
        return Err(Failure::rejected(
            "Sync-cache manifest finalized block number must be positive.",
            "sync_cache finalized_block",
        ));
    }
    let finalized_hash: B256 = manifest.finalized_block_hash.parse().map_err(|_| {
        Failure::invalid_request(
            "Sync-cache manifest finalized block hash must be a 32-byte 0x hex hash.",
            "sync_cache finalized_hash",
        )
    })?;
    if finalized_hash == B256::ZERO {
        return Err(Failure::rejected(
            "Sync-cache manifest finalized block hash cannot be zero.",
            "sync_cache finalized_hash_zero",
        ));
    }
    if manifest.files.is_empty() {
        return Err(Failure::rejected(
            "Sync-cache manifest lists no snapshot files.",
            "sync_cache empty_files",
        ));
    }
    let mut seen = BTreeSet::new();
    for file in &manifest.files {
        assert_safe_relative_path(&file.path)?;
        if !seen.insert(file.path.clone()) {
            return Err(Failure::rejected(
                "Sync-cache manifest contains duplicate file paths.",
                "sync_cache duplicate_file",
            ));
        }
        if file.bytes == 0 || file.bytes > MAX_OBJECT_BYTES {
            return Err(Failure::rejected(
                "Sync-cache manifest file size is out of bounds.",
                "sync_cache file_size",
            ));
        }
        if !is_valid_sha256_hex(&file.sha256) {
            return Err(Failure::invalid_request(
                "Sync-cache manifest file SHA-256 digest is malformed.",
                "sync_cache sha256",
            ));
        }
    }
    Ok((manifest, finalized_hash))
}

fn signing_message(manifest_json: &str) -> Vec<u8> {
    let mut msg = Vec::with_capacity(SYNC_CACHE_SIGNING_DOMAIN.len() + manifest_json.len());
    msg.extend_from_slice(SYNC_CACHE_SIGNING_DOMAIN);
    msg.extend_from_slice(manifest_json.as_bytes());
    msg
}

/// Verifies BOTH the pinned Ed25519 signature AND the pinned FIPS 204 ML-DSA-65
/// signature over `SYNC_CACHE_SIGNING_DOMAIN || manifest_json`. Fails closed if
/// either key fingerprint or either signature fails verification.
pub fn verify_dual_signed_manifest(
    bundle: &SignedSyncCacheBundle,
    pinned: &PinnedSnapshotKeys,
    expected_chain_id: u64,
) -> Result<(SyncCacheV2Manifest, B256), Failure> {
    let expected_ed_fp = pinned.ed25519_fingerprint_sha256();
    let expected_pq_fp = pinned.ml_dsa_65_fingerprint_sha256();
    if !bundle
        .ed25519_pubkey_sha256
        .eq_ignore_ascii_case(&expected_ed_fp)
        || !bundle
            .ml_dsa_65_pubkey_sha256
            .eq_ignore_ascii_case(&expected_pq_fp)
    {
        return Err(Failure::rejected(
            "Sync-cache snapshot signing key fingerprint does not match Cloak's pinned release keys.",
            "sync_cache key_pin_mismatch",
        ));
    }

    let ed_sig = hex::decode(bundle.ed25519_signature_hex.trim()).map_err(|_| {
        Failure::rejected(
            "Sync-cache Ed25519 signature is not valid hex.",
            "sync_cache ed25519_hex",
        )
    })?;
    let pq_sig = hex::decode(bundle.ml_dsa_65_signature_hex.trim()).map_err(|_| {
        Failure::rejected(
            "Sync-cache ML-DSA-65 signature is not valid hex.",
            "sync_cache mldsa65_hex",
        )
    })?;

    let msg = signing_message(&bundle.manifest_json);

    let ed_pub = UnparsedPublicKey::new(&ED25519, &pinned.ed25519_public_key);
    ed_pub.verify(&msg, &ed_sig).map_err(|_| {
        Failure::rejected(
            "Sync-cache Ed25519 manifest signature failed verification.",
            "sync_cache ed25519_invalid",
        )
    })?;

    let pq_pub = UnparsedPublicKey::new(&ML_DSA_65, &pinned.ml_dsa_65_public_key);
    pq_pub.verify(&msg, &pq_sig).map_err(|_| {
        Failure::rejected(
            "Sync-cache ML-DSA-65 post-quantum manifest signature failed verification.",
            "sync_cache mldsa65_invalid",
        )
    })?;

    parse_manifest(&bundle.manifest_json, expected_chain_id)
}

/// Verifies that the signed snapshot's `finalized_block_hash` matches the live
/// on-chain block hash from `QuorumRpc` (requiring quorum agreement when >= 2 RPCs exist).
pub async fn verify_manifest_quorum_anchor(
    rpc: &QuorumRpc,
    manifest: &SyncCacheV2Manifest,
    expected_block_hash: B256,
) -> Result<(), Failure> {
    let live_hash = rpc.block_hash(manifest.finalized_block_number).await?;
    if live_hash != expected_block_hash {
        return Err(Failure::rejected(
            "Sync-cache snapshot finalized block hash disagrees with on-chain RPC quorum.",
            "sync_cache quorum_anchor_mismatch",
        ));
    }
    Ok(())
}

/// Owner-only content-addressed `sync-cache-v2` store under `<state_dir>/sync-cache-v2`.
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

    pub fn manifest_path(&self) -> PathBuf {
        self.root.join("manifest.json")
    }

    pub fn object_path(&self, sha256: &str) -> Result<PathBuf, Failure> {
        if !is_valid_sha256_hex(sha256) {
            return Err(Failure::invalid_request(
                "Invalid sync-cache object hash.",
                "sync_cache object_hash",
            ));
        }
        Ok(self.objects_dir.join(sha256))
    }

    /// Writes and verifies one content-addressed snapshot object with `0o600` atomic rename.
    pub fn install_object(&self, file: &SyncCacheV2File, bytes: &[u8]) -> Result<(), Failure> {
        assert_safe_relative_path(&file.path)?;
        if bytes.len() as u64 != file.bytes {
            return Err(Failure::rejected(
                "Sync-cache object byte length does not match manifest.",
                "sync_cache object_size",
            ));
        }
        let actual = sha256_hex(bytes);
        if actual != file.sha256 {
            return Err(Failure::rejected(
                "Sync-cache object SHA-256 digest does not match manifest.",
                "sync_cache object_sha256",
            ));
        }
        let dest = self.object_path(&file.sha256)?;
        csw2::write_atomic(&dest, bytes, "sync_cache object_write")
    }

    /// Re-verifies an installed object on disk against its exact manifest length + SHA-256.
    pub fn read_verified_object(&self, file: &SyncCacheV2File) -> Result<Option<Vec<u8>>, Failure> {
        let path = self.object_path(&file.sha256)?;
        let Ok(bytes) = fs::read(&path) else {
            return Ok(None);
        };
        if bytes.len() as u64 != file.bytes || sha256_hex(&bytes) != file.sha256 {
            return Err(Failure::new(
                Code::StateUnreadable,
                "An installed sync-cache object failed SHA-256 verification.",
                "sync_cache object_corrupt",
            ));
        }
        Ok(Some(bytes))
    }

    /// Verifies dual signatures (Ed25519 + ML-DSA-65), verifies the quorum block-hash
    /// anchor on-chain, confirms every listed object is present and verified on disk,
    /// and atomically activates `manifest.json`.
    pub async fn activate_signed_bundle(
        &self,
        bundle: &SignedSyncCacheBundle,
        pinned: &PinnedSnapshotKeys,
        rpc: &QuorumRpc,
        expected_chain_id: u64,
    ) -> Result<SyncCacheV2Manifest, Failure> {
        let (manifest, finalized_hash) =
            verify_dual_signed_manifest(bundle, pinned, expected_chain_id)?;
        verify_manifest_quorum_anchor(rpc, &manifest, finalized_hash).await?;
        self.activate_verified_manifest(&manifest, &bundle.manifest_json)
    }

    /// Activates an already signature- and quorum-verified manifest only if every
    /// object listed in `manifest.files` exists on disk and passes SHA-256 verification.
    pub fn activate_verified_manifest(
        &self,
        manifest: &SyncCacheV2Manifest,
        raw_manifest_json: &str,
    ) -> Result<SyncCacheV2Manifest, Failure> {
        for file in &manifest.files {
            if self.read_verified_object(file)?.is_none() {
                return Err(Failure::rejected(
                    "Cannot activate an incomplete sync-cache v2 snapshot.",
                    "sync_cache incomplete",
                ));
            }
        }
        csw2::write_atomic(
            &self.manifest_path(),
            raw_manifest_json.as_bytes(),
            "sync_cache manifest_write",
        )?;
        Ok(manifest.clone())
    }

    /// Loads the active manifest (if installed) and looks up one verified file by relative path.
    pub fn read_verified_by_path(
        &self,
        expected_chain_id: u64,
        relative_path: &str,
    ) -> Result<Option<Vec<u8>>, Failure> {
        assert_safe_relative_path(relative_path)?;
        let Ok(raw) = fs::read_to_string(self.manifest_path()) else {
            return Ok(None);
        };
        let (manifest, _) = parse_manifest(&raw, expected_chain_id)?;
        let Some(entry) = manifest.files.iter().find(|f| f.path == relative_path) else {
            return Ok(None);
        };
        self.read_verified_object(entry)
    }

    /// Reports current local `sync-cache-v2` installation status.
    pub fn status(&self, chain_id: u64) -> SyncCacheStatusReply {
        let Ok(raw) = fs::read_to_string(self.manifest_path()) else {
            return SyncCacheStatusReply {
                schema_version: "cloak-wallet/v1".to_owned(),
                installed: false,
                chain_id,
                release: None,
                finalized_block_number: None,
                finalized_block_hash: None,
                verified_file_count: 0,
                total_file_count: 0,
                dual_signature_required: true,
                quorum_anchor_required: true,
            };
        };
        let Ok((manifest, _)) = parse_manifest(&raw, chain_id) else {
            return SyncCacheStatusReply {
                schema_version: "cloak-wallet/v1".to_owned(),
                installed: false,
                chain_id,
                release: None,
                finalized_block_number: None,
                finalized_block_hash: None,
                verified_file_count: 0,
                total_file_count: 0,
                dual_signature_required: true,
                quorum_anchor_required: true,
            };
        };
        let verified_file_count = manifest
            .files
            .iter()
            .filter(|f| matches!(self.read_verified_object(f), Ok(Some(_))))
            .count();
        let total = manifest.files.len();
        SyncCacheStatusReply {
            schema_version: "cloak-wallet/v1".to_owned(),
            installed: verified_file_count == total && total > 0,
            chain_id,
            release: Some(manifest.release),
            finalized_block_number: Some(manifest.finalized_block_number),
            finalized_block_hash: Some(manifest.finalized_block_hash),
            verified_file_count,
            total_file_count: total,
            dual_signature_required: true,
            quorum_anchor_required: true,
        }
    }
}

/// Signs a manifest JSON string with BOTH an Ed25519 keypair and a FIPS 204 ML-DSA-65
/// keypair (used by snapshot publisher tooling and end-to-end verification tests).
pub fn sign_manifest_dual(
    manifest_json: String,
    ed_kp: &aws_lc_rs::signature::Ed25519KeyPair,
    pq_kp: &aws_lc_rs::signature::PqdsaKeyPair,
) -> Result<(SignedSyncCacheBundle, PinnedSnapshotKeys), Failure> {
    use aws_lc_rs::signature::KeyPair;

    let msg = signing_message(&manifest_json);
    let ed_sig = ed_kp.sign(&msg);
    let mut pq_sig = vec![0u8; pq_kp.algorithm().signature_len()];
    let pq_len = pq_kp
        .sign(&msg, &mut pq_sig)
        .map_err(|_| Failure::internal("sync_cache mldsa65_sign"))?;
    pq_sig.truncate(pq_len);

    let pinned = PinnedSnapshotKeys {
        ed25519_public_key: ed_kp.public_key().as_ref().to_vec(),
        ml_dsa_65_public_key: pq_kp.public_key().as_ref().to_vec(),
    };
    let bundle = SignedSyncCacheBundle {
        manifest_json,
        ed25519_signature_hex: hex::encode(ed_sig.as_ref()),
        ml_dsa_65_signature_hex: hex::encode(&pq_sig),
        ed25519_pubkey_sha256: pinned.ed25519_fingerprint_sha256(),
        ml_dsa_65_pubkey_sha256: pinned.ml_dsa_65_fingerprint_sha256(),
    };
    Ok((bundle, pinned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cloak-sync-cache-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dual_signed_ed25519_and_mldsa65_manifest_verifies_and_rejects_tampering() {
        let ed_kp = Ed25519KeyPair::generate().expect("ed25519 keygen");
        let pq_kp = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).expect("ml-dsa-65 keygen");

        let leaf_bytes = br#"{"page":0,"leaves":["0x1111"]}"#;
        let manifest = SyncCacheV2Manifest {
            version: 2,
            release: "2026-12-07-mainnet".to_owned(),
            chain_id: 1,
            created_at_unix: 1_765_100_000,
            finalized_block_number: 26_559_011,
            finalized_block_hash: format!("{:#x}", B256::repeat_byte(0xab)),
            railgun_merkle_root: Some(format!("{:#x}", B256::repeat_byte(0xcd))),
            ppoi_merkle_root: Some(format!("{:#x}", B256::repeat_byte(0xef))),
            privacy_pools_asp_root: None,
            files: vec![SyncCacheV2File {
                path: "ppoi/page-0.json".to_owned(),
                bytes: leaf_bytes.len() as u64,
                sha256: sha256_hex(leaf_bytes),
            }],
        };
        let raw = serde_json::to_string(&manifest).unwrap();
        let (bundle, pinned) = sign_manifest_dual(raw, &ed_kp, &pq_kp).unwrap();

        let (parsed, hash) = verify_dual_signed_manifest(&bundle, &pinned, 1)
            .expect("valid dual-signed manifest must verify");
        assert_eq!(parsed.finalized_block_number, 26_559_011);
        assert_eq!(hash, B256::repeat_byte(0xab));

        // Chain mismatch fails closed.
        assert_eq!(
            verify_dual_signed_manifest(&bundle, &pinned, 11_155_111)
                .unwrap_err()
                .place,
            "sync_cache chain_id"
        );

        // Tampered ML-DSA-65 signature fails closed even when Ed25519 is valid!
        let mut bad_pq = bundle.clone();
        let mut pq_bytes = hex::decode(&bad_pq.ml_dsa_65_signature_hex).unwrap();
        pq_bytes[0] ^= 0xff;
        bad_pq.ml_dsa_65_signature_hex = hex::encode(pq_bytes);
        assert_eq!(
            verify_dual_signed_manifest(&bad_pq, &pinned, 1)
                .unwrap_err()
                .place,
            "sync_cache mldsa65_invalid"
        );

        // Tampered Ed25519 signature fails closed even when ML-DSA-65 is valid!
        let mut bad_ed = bundle.clone();
        let mut ed_bytes = hex::decode(&bad_ed.ed25519_signature_hex).unwrap();
        ed_bytes[0] ^= 0xff;
        bad_ed.ed25519_signature_hex = hex::encode(ed_bytes);
        assert_eq!(
            verify_dual_signed_manifest(&bad_ed, &pinned, 1)
                .unwrap_err()
                .place,
            "sync_cache ed25519_invalid"
        );

        // Wrong pinned key fails closed.
        let other_ed = Ed25519KeyPair::generate().unwrap();
        let mut wrong_pin = pinned.clone();
        wrong_pin.ed25519_public_key = other_ed.public_key().as_ref().to_vec();
        assert_eq!(
            verify_dual_signed_manifest(&bundle, &wrong_pin, 1)
                .unwrap_err()
                .place,
            "sync_cache key_pin_mismatch"
        );

        // Store installs object, activates manifest, and catches on-disk tampering.
        let dir = test_dir("store");
        let store = SyncCacheV2Store::new(&dir).unwrap();
        assert_eq!(
            store
                .activate_verified_manifest(&parsed, &bundle.manifest_json)
                .unwrap_err()
                .place,
            "sync_cache incomplete"
        );
        store.install_object(&parsed.files[0], leaf_bytes).unwrap();
        store
            .activate_verified_manifest(&parsed, &bundle.manifest_json)
            .unwrap();
        let status = store.status(1);
        assert!(status.installed);
        assert_eq!(status.verified_file_count, 1);
        assert_eq!(
            store
                .read_verified_by_path(1, "ppoi/page-0.json")
                .unwrap()
                .unwrap(),
            leaf_bytes
        );

        // Tampering the object on disk fails closed on read.
        let obj_path = store.object_path(&parsed.files[0].sha256).unwrap();
        fs::write(&obj_path, b"corrupted").unwrap();
        assert_eq!(
            store
                .read_verified_by_path(1, "ppoi/page-0.json")
                .unwrap_err()
                .place,
            "sync_cache object_corrupt"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_rejects_path_traversal_and_unknown_prefixes() {
        let manifest = SyncCacheV2Manifest {
            version: 2,
            release: "bad".to_owned(),
            chain_id: 1,
            created_at_unix: 1_765_100_000,
            finalized_block_number: 100,
            finalized_block_hash: format!("{:#x}", B256::repeat_byte(0x01)),
            railgun_merkle_root: None,
            ppoi_merkle_root: None,
            privacy_pools_asp_root: None,
            files: vec![SyncCacheV2File {
                path: "railgun/../../etc/passwd".to_owned(),
                bytes: 10,
                sha256: "a".repeat(64),
            }],
        };
        let raw = serde_json::to_string(&manifest).unwrap();
        assert_eq!(
            parse_manifest(&raw, 1).unwrap_err().place,
            "sync_cache path_traversal"
        );
    }
}
