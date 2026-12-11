//! TUF-style metadata verification (`TR-01`..`TR-05`):
//! threshold Ed25519 Root/Timestamp/Snapshot/Targets verification, key rotation,
//! retired zero-seed key denylist, durable atomic version floors, and separate revocation policy.
//! The roles follow TUF, but the encoding and signing domain are Cloak's own: this is not
//! wire-compatible with the TUF specification and has not been run against its conformance suite.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, Utc};
use cloak_core::{is_production_accepted_pubkey, storage::{make_owner_only_dir, write_owner_only_atomically}};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::jcs::canonical_jcs_bytes;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TufError {
    #[error("metadata exceeds size limit")]
    TooLarge,
    #[error("retired or invalid public key rejected ({0})")]
    InvalidKey(String),
    #[error("insufficient valid signatures for {role}: got {valid}, need threshold {threshold}")]
    ThresholdNotMet { role: &'static str, valid: usize, threshold: usize },
    #[error("metadata '{role}' expired at '{expires}'")]
    Expired { role: &'static str, expires: String },
    #[error("rollback rejected for '{role}': incoming v{incoming} < required v{min_version}")]
    Rollback { role: &'static str, incoming: u64, min_version: u64 },
    #[error("snapshot/timestamp version mismatch for '{0}'")]
    InconsistentSnapshot(String),
    #[error("target '{0}' not found in verified targets metadata")]
    TargetNotFound(String),
    #[error("target '{0}' SHA-256 or byte length mismatch")]
    TargetIntegrityMismatch(String),
    #[error("invalid TUF metadata: {0}")]
    Malformed(String),
    #[error("TUF store I/O error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufKey {
    pub key_id: String,
    pub pubkey_ed25519_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufRoleSpec {
    pub key_ids: Vec<String>,
    pub threshold: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufSignature {
    pub key_id: String,
    pub sig_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufSignedEnvelope<T> {
    pub signed: T,
    pub signatures: Vec<TufSignature>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufRootMetadata {
    pub spec_version: String,
    pub version: u64,
    pub expires: String,
    pub keys: BTreeMap<String, TufKey>,
    pub roles: BTreeMap<String, TufRoleSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufMetaVersionRef {
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufTimestampMetadata {
    pub spec_version: String,
    pub version: u64,
    pub expires: String,
    pub snapshot: TufMetaVersionRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufSnapshotMetadata {
    pub spec_version: String,
    pub version: u64,
    pub expires: String,
    pub meta: BTreeMap<String, TufMetaVersionRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufTargetHash {
    pub sha256: String,
    pub length_decimal: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TufTargetsMetadata {
    pub spec_version: String,
    pub version: u64,
    pub expires: String,
    pub targets: BTreeMap<String, TufTargetHash>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TufVerifiedTarget {
    pub path: String,
    pub sha256: String,
    pub length: u64,
    pub targets_version: u64,
    pub fresh: bool,
}

/// Separately authenticated revocation/blocklist policy (`TR-05`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationPolicyV1 {
    pub schema_version: u32,
    pub version: u64,
    pub expires: String,
    #[serde(default)] pub disabled_binding_ids: Vec<String>,
    #[serde(default)] pub prohibited_redistribution_artifact_ids: Vec<String>,
    #[serde(default)] pub blocked_execution_artifact_ids: Vec<String>,
}

impl RevocationPolicyV1 {
    pub fn is_binding_disabled(&self, binding_id: &str) -> bool { self.disabled_binding_ids.iter().any(|b| b == binding_id) }
    pub fn is_redistribution_prohibited(&self, artifact_id: &str) -> bool { self.prohibited_redistribution_artifact_ids.iter().any(|a| a == artifact_id) }
    pub fn is_execution_blocked(&self, artifact_id: &str) -> bool { self.blocked_execution_artifact_ids.iter().any(|a| a == artifact_id) }
}

/// Abstract public catalog verification surface (`TR-01`).
pub trait MetadataVerifier {
    fn verify_target_bytes(&self, target_path: &str, raw: &[u8], now: DateTime<Utc>) -> Result<TufVerifiedTarget, TufError>;
    fn current_revocations(&self) -> Option<&RevocationPolicyV1>;
}

fn decode_ed25519_pubkey(key: &TufKey) -> Result<[u8; 32], TufError> {
    let bytes = hex::decode(key.pubkey_ed25519_hex.trim()).map_err(|_| TufError::InvalidKey(key.key_id.clone()))?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| TufError::InvalidKey(key.key_id.clone()))?;
    if !is_production_accepted_pubkey(&arr) {
        return Err(TufError::InvalidKey(format!("retired or all-zero pubkey '{}'", key.key_id)));
    }
    Ok(arr)
}

fn check_expires(role: &'static str, expires: &str, now: DateTime<Utc>) -> Result<(), TufError> {
    let dt = DateTime::parse_from_rfc3339(expires.trim()).map_err(|_| TufError::Malformed(format!("bad expires '{expires}'")))?.with_timezone(&Utc);
    if dt <= now { return Err(TufError::Expired { role, expires: expires.into() }); }
    Ok(())
}

fn verify_threshold<T: Serialize>(
    role: &'static str,
    env: &TufSignedEnvelope<T>,
    root: &TufRootMetadata,
) -> Result<(), TufError> {
    let spec = root.roles.get(role).ok_or_else(|| TufError::Malformed(format!("missing role '{role}' in root")))?;
    if spec.threshold == 0 { return Err(TufError::Malformed(format!("zero threshold for '{role}'"))); }
    let canonical = canonical_jcs_bytes(&env.signed).map_err(|e| TufError::Malformed(e.to_string()))?;
    let domain_msg = [format!("regents-cloak-tuf-{role}-v1\n").as_bytes(), &canonical].concat();
    let mut counted = HashSet::new();
    for sig in &env.signatures {
        if !spec.key_ids.iter().any(|k| k == &sig.key_id) || !counted.insert(sig.key_id.clone()) { continue; }
        let Some(key) = root.keys.get(&sig.key_id) else { continue };
        let pk = decode_ed25519_pubkey(key)?;
        let Ok(raw_sig) = B64.decode(sig.sig_b64.trim()) else { continue };
        if raw_sig.len() == 64 && UnparsedPublicKey::new(&ED25519, &pk).verify(&domain_msg, &raw_sig).is_ok() {
            // valid unique key signature
        } else {
            counted.remove(&sig.key_id);
        }
    }
    if counted.len() < spec.threshold {
        return Err(TufError::ThresholdNotMet { role, valid: counted.len(), threshold: spec.threshold });
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTufState {
    trust_generation: u32,
    root: TufSignedEnvelope<TufRootMetadata>,
    timestamp: Option<TufSignedEnvelope<TufTimestampMetadata>>,
    snapshot: Option<TufSignedEnvelope<TufSnapshotMetadata>>,
    targets: Option<TufSignedEnvelope<TufTargetsMetadata>>,
    revocations: Option<RevocationPolicyV1>,
    root_floor: u64,
    timestamp_floor: u64,
    snapshot_floor: u64,
    targets_floor: u64,
}

/// Durable atomic TUF metadata repository enforcing `TR-01`..`TR-05`.
pub struct TufMetadataStore {
    state_path: PathBuf,
    state: PersistedTufState,
}

impl TufMetadataStore {
    pub fn bootstrap_or_open(dir: &Path, trusted_root: TufSignedEnvelope<TufRootMetadata>, now: DateTime<Utc>) -> Result<Self, TufError> {
        verify_threshold("root", &trusted_root, &trusted_root.signed)?;
        check_expires("root", &trusted_root.signed.expires, now)?;
        let state_path = dir.join("tuf-state.gen2.json");
        if state_path.is_file() {
            let bytes = fs::read(&state_path).map_err(|e| TufError::Storage(e.to_string()))?;
            let persisted: PersistedTufState = serde_json::from_slice(&bytes).map_err(|e| TufError::Malformed(format!("corrupt TUF state: {e}")))?;
            if persisted.trust_generation < cloak_core::CATALOG_TRUST_GENERATION {
                return Err(TufError::Malformed("retired trust generation rejected".into()));
            }
            verify_threshold("root", &persisted.root, &persisted.root.signed)?;
            if persisted.root.signed.version < persisted.root_floor {
                return Err(TufError::Rollback { role: "root", incoming: persisted.root.signed.version, min_version: persisted.root_floor });
            }
            if let Some(ts) = &persisted.timestamp {
                verify_threshold("timestamp", ts, &persisted.root.signed)?;
                if ts.signed.version < persisted.timestamp_floor {
                    return Err(TufError::Rollback { role: "timestamp", incoming: ts.signed.version, min_version: persisted.timestamp_floor });
                }
            }
            if let Some(sn) = &persisted.snapshot {
                verify_threshold("snapshot", sn, &persisted.root.signed)?;
                if sn.signed.version < persisted.snapshot_floor {
                    return Err(TufError::Rollback { role: "snapshot", incoming: sn.signed.version, min_version: persisted.snapshot_floor });
                }
            }
            if let Some(tg) = &persisted.targets {
                verify_threshold("targets", tg, &persisted.root.signed)?;
                if tg.signed.version < persisted.targets_floor {
                    return Err(TufError::Rollback { role: "targets", incoming: tg.signed.version, min_version: persisted.targets_floor });
                }
            }
            return Ok(Self { state_path, state: persisted });
        }
        make_owner_only_dir(dir).map_err(|e| TufError::Storage(e.to_string()))?;
        let root_ver = trusted_root.signed.version;
        let state = PersistedTufState {
            trust_generation: cloak_core::CATALOG_TRUST_GENERATION,
            root: trusted_root, timestamp: None, snapshot: None, targets: None, revocations: None,
            root_floor: root_ver, timestamp_floor: 0, snapshot_floor: 0, targets_floor: 0,
        };
        let store = Self { state_path, state };
        store.commit_atomic()?;
        Ok(store)
    }

    fn commit_atomic(&self) -> Result<(), TufError> {
        let bytes = serde_json::to_vec(&self.state).map_err(|e| TufError::Storage(e.to_string()))?;
        write_owner_only_atomically(&self.state_path, &bytes).map_err(|e| TufError::Storage(e.to_string()))
    }

    /// Rotates Root `v(N) -> v(N+1)` requiring threshold signatures from BOTH old root AND new root (`TR-01`, `TR-02`).
    pub fn rotate_root(&mut self, next_root: TufSignedEnvelope<TufRootMetadata>, now: DateTime<Utc>) -> Result<(), TufError> {
        let expected = self.state.root.signed.version + 1;
        if next_root.signed.version != expected {
            return Err(TufError::Rollback { role: "root", incoming: next_root.signed.version, min_version: expected });
        }
        verify_threshold("root", &next_root, &self.state.root.signed)?;
        verify_threshold("root", &next_root, &next_root.signed)?;
        check_expires("root", &next_root.signed.expires, now)?;
        self.state.root = next_root;
        self.state.root_floor = expected;
        self.commit_atomic()
    }

    /// Atomically verifies and commits a consistent `(timestamp, snapshot, targets)` update plus optional revocations (`TR-04`, `TR-05`).
    pub fn update_metadata(
        &mut self,
        timestamp: TufSignedEnvelope<TufTimestampMetadata>,
        snapshot: TufSignedEnvelope<TufSnapshotMetadata>,
        targets: TufSignedEnvelope<TufTargetsMetadata>,
        revocations_bytes: Option<&[u8]>,
        now: DateTime<Utc>,
    ) -> Result<(), TufError> {
        check_expires("root", &self.state.root.signed.expires, now)?;
        verify_threshold("timestamp", &timestamp, &self.state.root.signed)?;
        check_expires("timestamp", &timestamp.signed.expires, now)?;
        if timestamp.signed.version < self.state.timestamp_floor {
            return Err(TufError::Rollback { role: "timestamp", incoming: timestamp.signed.version, min_version: self.state.timestamp_floor });
        }

        verify_threshold("snapshot", &snapshot, &self.state.root.signed)?;
        check_expires("snapshot", &snapshot.signed.expires, now)?;
        if snapshot.signed.version < self.state.snapshot_floor {
            return Err(TufError::Rollback { role: "snapshot", incoming: snapshot.signed.version, min_version: self.state.snapshot_floor });
        }
        if snapshot.signed.version != timestamp.signed.snapshot.version {
            return Err(TufError::InconsistentSnapshot("snapshot version != timestamp.snapshot.version".into()));
        }

        verify_threshold("targets", &targets, &self.state.root.signed)?;
        check_expires("targets", &targets.signed.expires, now)?;
        if targets.signed.version < self.state.targets_floor {
            return Err(TufError::Rollback { role: "targets", incoming: targets.signed.version, min_version: self.state.targets_floor });
        }
        let Some(tref) = snapshot.signed.meta.get("targets.json") else {
            return Err(TufError::InconsistentSnapshot("snapshot missing targets.json".into()));
        };
        if tref.version != targets.signed.version {
            return Err(TufError::InconsistentSnapshot("targets version != snapshot.meta[targets.json].version".into()));
        }

        let revocations = if let Some(rbytes) = revocations_bytes {
            let rref = targets.signed.targets.get("revocations.v1.json").ok_or_else(|| TufError::TargetNotFound("revocations.v1.json".into()))?;
            let actual_sha = hex::encode(Sha256::digest(rbytes));
            let exp_len = crate::jcs::parse_uint64_decimal(&rref.length_decimal).map_err(|e| TufError::Malformed(e.to_string()))?;
            if actual_sha != rref.sha256 || rbytes.len() as u64 != exp_len {
                return Err(TufError::TargetIntegrityMismatch("revocations.v1.json".into()));
            }
            let pol: RevocationPolicyV1 = serde_json::from_slice(rbytes).map_err(|e| TufError::Malformed(e.to_string()))?;
            check_expires("revocations", &pol.expires, now)?;
            Some(pol)
        } else {
            self.state.revocations.clone()
        };

        self.state.timestamp_floor = timestamp.signed.version;
        self.state.snapshot_floor = snapshot.signed.version;
        self.state.targets_floor = targets.signed.version;
        self.state.timestamp = Some(timestamp);
        self.state.snapshot = Some(snapshot);
        self.state.targets = Some(targets);
        self.state.revocations = revocations;
        self.commit_atomic()
    }
}

impl MetadataVerifier for TufMetadataStore {
    fn verify_target_bytes(&self, target_path: &str, raw: &[u8], now: DateTime<Utc>) -> Result<TufVerifiedTarget, TufError> {
        let targets = self.state.targets.as_ref().ok_or_else(|| TufError::TargetNotFound(target_path.into()))?;
        let fresh = check_expires("targets", &targets.signed.expires, now).is_ok();
        if !fresh { return Err(TufError::Expired { role: "targets", expires: targets.signed.expires.clone() }); }
        let entry = targets.signed.targets.get(target_path).ok_or_else(|| TufError::TargetNotFound(target_path.into()))?;
        let exp_len = crate::jcs::parse_uint64_decimal(&entry.length_decimal).map_err(|e| TufError::Malformed(e.to_string()))?;
        let actual_sha = hex::encode(Sha256::digest(raw));
        if actual_sha != entry.sha256 || raw.len() as u64 != exp_len {
            return Err(TufError::TargetIntegrityMismatch(target_path.into()));
        }
        Ok(TufVerifiedTarget { path: target_path.into(), sha256: actual_sha, length: exp_len, targets_version: targets.signed.version, fresh })
    }
    fn current_revocations(&self) -> Option<&RevocationPolicyV1> { self.state.revocations.as_ref() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn kp(seed: u8) -> (Ed25519KeyPair, TufKey) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let pk_hex = hex::encode(pair.public_key().as_ref());
        (pair, TufKey { key_id: format!("key-{seed}"), pubkey_ed25519_hex: pk_hex })
    }
    fn sign_env<T: Serialize>(role: &str, signed: T, signers: &[(&str, &Ed25519KeyPair)]) -> TufSignedEnvelope<T> {
        let canon = canonical_jcs_bytes(&signed).unwrap();
        let msg = [format!("regents-cloak-tuf-{role}-v1\n").as_bytes(), &canon].concat();
        let sigs = signers.iter().map(|(id, p)| TufSignature { key_id: (*id).into(), sig_b64: B64.encode(p.sign(&msg).as_ref()) }).collect();
        TufSignedEnvelope { signed, signatures: sigs }
    }

    #[test]
    fn tuf_threshold_rotation_rollback_expiry_revocation_and_retired_key_rejection() {
        let tmp = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let future = (now + chrono::Duration::days(30)).to_rfc3339();
        let (r1, rk1) = kp(1); let (r2, rk2) = kp(2); let (r3, rk3) = kp(3); let (op, opk) = kp(4);
        let (zk, zpk) = kp(0);
        // Retired zero-seed key MUST be rejected even with valid signature (`TR-03`).
        let mut bad_keys = BTreeMap::new(); bad_keys.insert(zpk.key_id.clone(), zpk.clone());
        let mut bad_roles = BTreeMap::new(); bad_roles.insert("root".into(), TufRoleSpec { key_ids: vec![zpk.key_id.clone()], threshold: 1 });
        let bad_root = sign_env("root", TufRootMetadata { spec_version: "1.0".into(), version: 1, expires: future.clone(), keys: bad_keys, roles: bad_roles }, &[(&zpk.key_id, &zk)]);
        assert!(matches!(TufMetadataStore::bootstrap_or_open(tmp.path(), bad_root, now), Err(TufError::InvalidKey(_))));

        // Valid 2-of-2 root + delegated operational key.
        let mut keys = BTreeMap::new();
        for k in [&rk1, &rk2, &opk] { keys.insert(k.key_id.clone(), k.clone()); }
        let mut roles = BTreeMap::new();
        roles.insert("root".into(), TufRoleSpec { key_ids: vec![rk1.key_id.clone(), rk2.key_id.clone()], threshold: 2 });
        for r in ["timestamp", "snapshot", "targets"] { roles.insert(r.into(), TufRoleSpec { key_ids: vec![opk.key_id.clone()], threshold: 1 }); }
        let root1 = sign_env("root", TufRootMetadata { spec_version: "1.0".into(), version: 1, expires: future.clone(), keys: keys.clone(), roles: roles.clone() }, &[(&rk1.key_id, &r1), (&rk2.key_id, &r2)]);
        let mut store = TufMetadataStore::bootstrap_or_open(tmp.path(), root1, now).unwrap();

        // Rotate root v1 -> v2 (requires old 2-of-2 AND new 2-of-2).
        let mut keys2 = keys.clone(); keys2.insert(rk3.key_id.clone(), rk3.clone());
        let mut roles2 = roles.clone(); roles2.insert("root".into(), TufRoleSpec { key_ids: vec![rk2.key_id.clone(), rk3.key_id.clone()], threshold: 2 });
        let root2_only_old = sign_env("root", TufRootMetadata { spec_version: "1.0".into(), version: 2, expires: future.clone(), keys: keys2.clone(), roles: roles2.clone() }, &[(&rk1.key_id, &r1), (&rk2.key_id, &r2)]);
        assert!(matches!(store.rotate_root(root2_only_old, now), Err(TufError::ThresholdNotMet { .. })));
        let root2_both = sign_env("root", TufRootMetadata { spec_version: "1.0".into(), version: 2, expires: future.clone(), keys: keys2, roles: roles2 }, &[(&rk1.key_id, &r1), (&rk2.key_id, &r2), (&rk3.key_id, &r3)]);
        store.rotate_root(root2_both, now).unwrap();

        // Publish consistent timestamp + snapshot + targets + revocations.
        let target_payload = b"{\"schemaVersion\":1}";
        let rev_payload = serde_json::to_vec(&RevocationPolicyV1 {
            schema_version: 1, version: 1, expires: future.clone(),
            disabled_binding_ids: vec!["sha256:badbinding".into()],
            prohibited_redistribution_artifact_ids: vec![], blocked_execution_artifact_ids: vec![],
        }).unwrap();
        let mut tmap = BTreeMap::new();
        tmap.insert("artifacts/demo.json".into(), TufTargetHash { sha256: hex::encode(Sha256::digest(target_payload)), length_decimal: target_payload.len().to_string() });
        tmap.insert("revocations.v1.json".into(), TufTargetHash { sha256: hex::encode(Sha256::digest(&rev_payload)), length_decimal: rev_payload.len().to_string() });
        let tg = sign_env("targets", TufTargetsMetadata { spec_version: "1.0".into(), version: 2, expires: future.clone(), targets: tmap }, &[(&opk.key_id, &op)]);
        let mut smeta = BTreeMap::new(); smeta.insert("targets.json".into(), TufMetaVersionRef { version: 2, sha256: None, length: None });
        let sn = sign_env("snapshot", TufSnapshotMetadata { spec_version: "1.0".into(), version: 2, expires: future.clone(), meta: smeta }, &[(&opk.key_id, &op)]);
        let ts = sign_env("timestamp", TufTimestampMetadata { spec_version: "1.0".into(), version: 2, expires: future.clone(), snapshot: TufMetaVersionRef { version: 2, sha256: None, length: None } }, &[(&opk.key_id, &op)]);
        store.update_metadata(ts.clone(), sn.clone(), tg.clone(), Some(&rev_payload), now).unwrap();
        assert!(store.verify_target_bytes("artifacts/demo.json", target_payload, now).is_ok());
        assert!(store.verify_target_bytes("artifacts/demo.json", b"tampered", now).is_err());
        assert!(store.current_revocations().unwrap().is_binding_disabled("sha256:badbinding"));

        // Rollback to v1 rejected even after reopening store from disk (`TR-04`).
        let mut reopened = TufMetadataStore::bootstrap_or_open(tmp.path(), store.state.root.clone(), now).unwrap();
        let ts_old = sign_env("timestamp", TufTimestampMetadata { spec_version: "1.0".into(), version: 1, expires: future, snapshot: TufMetaVersionRef { version: 2, sha256: None, length: None } }, &[(&opk.key_id, &op)]);
        assert!(matches!(reopened.update_metadata(ts_old, sn, tg, None, now), Err(TufError::Rollback { role: "timestamp", .. })));
    }
}
