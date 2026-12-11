//! A signed record of each job the Sealed VM runs.
//!
//! The host fills a [`JobRecord`] while a job runs (the record is "recorded"), then [`seal`]
//! signs it with this computer's record key and writes it to `<data_dir>/job-records/`.
//! [`check`] reads a sealed record back with no key store and no network and says how strong
//! it is. A sealed record never states a strength itself.
//!
//! Digest rule, the same as Uplift Factory's proofs: the signature is Ed25519 over the ASCII
//! bytes of `"sha256:" + hex(SHA-256(RFC 8785 bytes of payload))`, and a key id is
//! `"sha256:" + hex(SHA-256(raw 32-byte public key))`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::jcs::{JcsError, parse_strict_json_no_dups, sha256_prefixed_jcs};
use crate::storage::{SecretStore, StorageError, with_file_lock, write_owner_only_atomically};

const RECORD_KEY_ENTROPY: &[u8] = b"sh.regents.cloak.job-record-key.v1";
const RECORD_KEY_FILE: &str = "job-record-key.sealed";
const RECORDS_DIR: &str = "job-records";
/// The largest sealed record [`check`] reads.
pub const MAX_RECORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobRecordSchema {
    #[serde(rename = "cloak.job-record.v1")]
    V1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureAlgorithm {
    #[serde(rename = "ed25519")]
    Ed25519,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignerKind {
    #[serde(rename = "cloak_record_key")]
    CloakRecordKey,
}

/// One job, as the host saw it. The task, output and error are kept only as SHA-256 hex digests;
/// output and error are hashed as the guest sent them, each line followed by a line feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobRecord {
    pub schema_version: JobRecordSchema,
    pub job_id: Uuid,
    pub session_id: String,
    pub model: String,
    pub task_sha256: String,
    pub output_sha256: String,
    pub error_sha256: String,
    pub exit_status: i32,
    pub signalled: bool,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    /// SHA-256 of each Sealed VM piece the host checked at start, by piece name.
    pub environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedJobRecord {
    pub payload: JobRecordPayload,
    pub payload_digest: String,
    pub signature: EnvelopeSignature,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobRecordPayload {
    pub record: JobRecord,
    pub signer: RecordSigner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordSigner {
    pub kind: SignerKind,
    pub algorithm: SignatureAlgorithm,
    pub key_id: String,
    pub public_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvelopeSignature {
    pub algorithm: SignatureAlgorithm,
    pub key_id: String,
    pub signature: String,
}

#[derive(Debug, Error)]
pub enum JobRecordError {
    #[error(transparent)]
    KeyStore(#[from] StorageError),
    #[error("Cloak couldn't read or save a job record file: {0}")]
    File(#[from] io::Error),
    #[error("Cloak couldn't make or open this computer's record key.")]
    Key,
    #[error("Cloak couldn't encode the job record: {0}")]
    Canonical(#[from] JcsError),
    #[error("Cloak couldn't encode the job record: {0}")]
    Encode(#[from] serde_json::Error),
}

impl JobRecordError {
    /// A short name for logs, which never carry a record's contents.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::KeyStore(_) => "key_store",
            Self::File(_) => "file",
            Self::Key => "key",
            Self::Canonical(_) | Self::Encode(_) => "encode",
        }
    }
}

/// Why [`check_file`] could not check a record.
#[derive(Debug, Error)]
pub enum RecordFileError {
    #[error("Couldn't read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is not a Cloak manifest: {source}", path.display())]
    Manifest { path: PathBuf, source: serde_json::Error },
}

/// How strong a sealed record is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordCheck {
    Unreadable,
    Altered,
    Signed { key_id: String },
    Pinned { key_id: String },
}

impl RecordCheck {
    pub const fn word(&self) -> &'static str {
        match self {
            Self::Unreadable => "Unreadable",
            Self::Altered => "Altered",
            Self::Signed { .. } => "Signed",
            Self::Pinned { .. } => "Pinned",
        }
    }

    pub fn key_id(&self) -> Option<&str> {
        match self {
            Self::Signed { key_id } | Self::Pinned { key_id } => Some(key_id),
            Self::Unreadable | Self::Altered => None,
        }
    }

    pub const fn sentence(&self) -> &'static str {
        match self {
            Self::Unreadable => "This is not a job record Cloak can read.",
            Self::Altered => "The record was changed after it was signed, or its signature does not match its key.",
            Self::Signed { .. } => {
                "Unchanged since this key signed it. Compare the key with `cloak record key` on the computer that ran the job."
            }
            Self::Pinned { .. } => {
                "Unchanged since this key signed it, and every piece the job ran on matches Cloak's pins. Compare the key with `cloak record key` on the computer that ran the job."
            }
        }
    }
}

/// Cloak's pinned SHA-256 for each piece, by name, read from the app's built `manifest.json`
/// (the `pins` the Mac app checks at start).
pub fn manifest_pins(manifest: &[u8]) -> Result<BTreeMap<String, String>, serde_json::Error> {
    #[derive(Deserialize)]
    struct Manifest {
        pins: Vec<Pin>,
    }
    #[derive(Deserialize)]
    struct Pin {
        part: String,
        sha256: String,
    }
    let manifest: Manifest = serde_json::from_slice(manifest)?;
    Ok(manifest.pins.into_iter().map(|pin| (pin.part, pin.sha256)).collect())
}

/// The key id of this computer's record key, or `None` if no record has been sealed yet.
pub fn record_key_id(data_dir: &Path) -> Result<Option<String>, JobRecordError> {
    Ok(load_key(data_dir)?.map(|key| key_id_of(key.public_key().as_ref())))
}

/// Signs `record` with this computer's record key (made on first use), writes it owner-only
/// to `<data_dir>/job-records/<job id>.json` and returns it.
pub fn seal(data_dir: &Path, record: &JobRecord) -> Result<SignedJobRecord, JobRecordError> {
    let key = load_or_make_key(data_dir)?;
    let public_key = key.public_key().as_ref();
    let key_id = key_id_of(public_key);
    let payload = JobRecordPayload {
        record: record.clone(),
        signer: RecordSigner {
            kind: SignerKind::CloakRecordKey,
            algorithm: SignatureAlgorithm::Ed25519,
            key_id: key_id.clone(),
            public_key: B64.encode(public_key),
        },
    };
    let payload_digest = sha256_prefixed_jcs(&payload)?;
    let signature = EnvelopeSignature {
        algorithm: SignatureAlgorithm::Ed25519,
        key_id,
        signature: B64.encode(key.sign(payload_digest.as_bytes())),
    };
    let signed = SignedJobRecord { payload, payload_digest, signature };
    let path = data_dir.join(RECORDS_DIR).join(format!("{}.json", record.job_id));
    write_owner_only_atomically(&path, &serde_json::to_vec_pretty(&signed)?)?;
    Ok(signed)
}

/// Reads a sealed record and says how strong it is. `pins` come from [`manifest_pins`].
pub fn check(bytes: &[u8], pins: &BTreeMap<String, String>) -> RecordCheck {
    if bytes.len() > MAX_RECORD_BYTES {
        return RecordCheck::Unreadable;
    }
    let Ok(value) = parse_strict_json_no_dups(bytes) else { return RecordCheck::Unreadable };
    let Ok(signed) = SignedJobRecord::deserialize(&value) else { return RecordCheck::Unreadable };
    let Some(key_id) = verify_envelope(&value) else { return RecordCheck::Altered };
    let environment = &signed.payload.record.environment;
    if !environment.is_empty() && environment.iter().all(|(piece, sha256)| pins.get(piece) == Some(sha256)) {
        RecordCheck::Pinned { key_id }
    } else {
        RecordCheck::Signed { key_id }
    }
}

/// Reads the record file at `path`, at most [`MAX_RECORD_BYTES`] + 1 bytes so an oversize file is
/// Unreadable without reading it all, and checks it against the pins in `manifest`, or against
/// none when no manifest is given (then a record is at most Signed).
pub fn check_file(path: &Path, manifest: Option<&Path>) -> Result<RecordCheck, RecordFileError> {
    let pins = match manifest {
        Some(manifest) => {
            let bytes = fs::read(manifest).map_err(|source| RecordFileError::Read { path: manifest.to_owned(), source })?;
            manifest_pins(&bytes).map_err(|source| RecordFileError::Manifest { path: manifest.to_owned(), source })?
        }
        None => BTreeMap::new(),
    };
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_RECORD_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|source| RecordFileError::Read { path: path.to_owned(), source })?;
    Ok(check(&bytes, &pins))
}

/// The shared digest rule, read from the envelope exactly as it was written: the digest is
/// recomputed from `payload`, both key ids must name the embedded public key, and the signature
/// must hold over the digest. Returns the key id when all of that holds.
fn verify_envelope(envelope: &Value) -> Option<String> {
    let payload = envelope.get("payload")?;
    let payload_digest = envelope.get("payload_digest")?.as_str()?;
    let signature = envelope.get("signature")?;
    let signer = payload.get("signer")?;
    let text = |object: &Value, field: &str| object.get(field).and_then(Value::as_str).map(str::to_owned);
    if text(signature, "algorithm")? != "ed25519" || sha256_prefixed_jcs(payload).ok()? != payload_digest {
        return None;
    }
    let public_key = B64.decode(text(signer, "public_key")?).ok()?;
    let key_id = key_id_of(&public_key);
    if text(signer, "key_id")? != key_id || text(signature, "key_id")? != key_id {
        return None;
    }
    let signature = B64.decode(text(signature, "signature")?).ok()?;
    UnparsedPublicKey::new(&ED25519, &public_key).verify(payload_digest.as_bytes(), &signature).ok()?;
    Some(key_id)
}

fn key_id_of(public_key: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(public_key)))
}

fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RECORD_KEY_FILE)
}

fn load_key(data_dir: &Path) -> Result<Option<Ed25519KeyPair>, JobRecordError> {
    let sealed = match fs::read(key_path(data_dir)) {
        Ok(sealed) => sealed,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let pkcs8 = Zeroizing::new(SecretStore::new(data_dir).unprotect(&sealed, RECORD_KEY_ENTROPY)?);
    Ed25519KeyPair::from_pkcs8(&pkcs8).map(Some).map_err(|_| JobRecordError::Key)
}

fn load_or_make_key(data_dir: &Path) -> Result<Ed25519KeyPair, JobRecordError> {
    let path = key_path(data_dir);
    with_file_lock(&path, || {
        if let Some(key) = load_key(data_dir)? {
            return Ok(key);
        }
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| JobRecordError::Key)?;
        let pkcs8 = Zeroizing::new(pkcs8.as_ref().to_vec());
        write_owner_only_atomically(&path, &SecretStore::new(data_dir).protect(&pkcs8, RECORD_KEY_ENTROPY)?)?;
        Ed25519KeyPair::from_pkcs8(&pkcs8).map_err(|_| JobRecordError::Key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MANIFEST: &[u8] = br#"{"release":"0.0.0","pins":[{"part":"kernel","path":"vm/kernel","sha256":"aa11"},{"part":"initrd","path":"vm/initrd","sha256":"bb22"}]}"#;

    fn sha256_hex(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn record(environment: &[(&str, &str)]) -> JobRecord {
        JobRecord {
            schema_version: JobRecordSchema::V1,
            job_id: Uuid::new_v4(),
            session_id: Uuid::new_v4().to_string(),
            model: "qwen3".into(),
            task_sha256: sha256_hex(b"list the files"),
            output_sha256: sha256_hex(b"a.txt\nb.txt\n"),
            error_sha256: sha256_hex(b""),
            exit_status: 0,
            signalled: false,
            started_at: Utc::now(),
            ended_at: Utc::now(),
            environment: environment.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn sealed(environment: &[(&str, &str)]) -> (tempfile::TempDir, SignedJobRecord, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let record = record(environment);
        let signed = seal(dir.path(), &record).unwrap();
        let bytes = fs::read(dir.path().join(RECORDS_DIR).join(format!("{}.json", record.job_id))).unwrap();
        (dir, signed, bytes)
    }

    /// Changes the one byte `offset` bytes after the last `marker`.
    fn change_byte(bytes: &[u8], marker: &str, offset: usize) -> Vec<u8> {
        let text = std::str::from_utf8(bytes).unwrap();
        let at = text.rfind(marker).unwrap() + marker.len() + offset;
        let mut changed = bytes.to_vec();
        changed[at] = if changed[at] == b'A' { b'B' } else { b'A' };
        changed
    }

    #[test]
    fn sealed_record_checks_signed_and_any_changed_byte_is_altered() {
        let (_dir, signed, bytes) = sealed(&[]);
        let none = BTreeMap::new();
        assert_eq!(check(&bytes, &none), RecordCheck::Signed { key_id: signed.signature.key_id.clone() });
        assert_eq!(serde_json::from_slice::<SignedJobRecord>(&bytes).unwrap(), signed);
        for (marker, offset) in [
            ("\"taskSha256\": \"", 0),
            ("\"payload_digest\": \"sha256:", 0),
            ("\"key_id\": \"sha256:", 0),
            ("\"signature\": \"", 10),
        ] {
            assert_eq!(check(&change_byte(&bytes, marker, offset), &none), RecordCheck::Altered, "{marker}");
        }
    }

    #[test]
    fn pinned_only_when_every_piece_matches_the_manifest() {
        let pins = manifest_pins(MANIFEST).unwrap();
        let (_dir, signed, bytes) = sealed(&[("kernel", "aa11"), ("initrd", "bb22")]);
        assert_eq!(check(&bytes, &pins), RecordCheck::Pinned { key_id: signed.signature.key_id });
        for environment in [&[("kernel", "aa11"), ("initrd", "cc33")][..], &[("kernel", "aa11"), ("near", "dd44")], &[]] {
            let (_dir, signed, bytes) = sealed(environment);
            assert_eq!(check(&bytes, &pins), RecordCheck::Signed { key_id: signed.signature.key_id });
        }
    }

    #[test]
    fn duplicate_keys_oversize_and_other_shapes_are_unreadable() {
        let (_dir, _signed, bytes) = sealed(&[]);
        let none = BTreeMap::new();
        let mut duplicate = b"{\"payload_digest\": \"x\",".to_vec();
        duplicate.extend_from_slice(&bytes[1..]);
        assert_eq!(check(&duplicate, &none), RecordCheck::Unreadable);
        let mut oversize = bytes.clone();
        oversize.resize(MAX_RECORD_BYTES + 1, b' ');
        assert_eq!(check(&oversize, &none), RecordCheck::Unreadable);
        assert_eq!(check(b"not json", &none), RecordCheck::Unreadable);
    }

    #[test]
    fn record_key_is_made_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(record_key_id(dir.path()).unwrap(), None);
        let first = seal(dir.path(), &record(&[])).unwrap();
        let second = seal(dir.path(), &record(&[])).unwrap();
        assert_eq!(first.signature.key_id, second.signature.key_id);
        assert_eq!(record_key_id(dir.path()).unwrap(), Some(first.signature.key_id));
        assert_eq!(fs::read_dir(dir.path().join(RECORDS_DIR)).unwrap().count(), 2);
    }

    /// An envelope shaped like Uplift Factory's `emit_proof.py` output, with its payload's RFC
    /// 8785 bytes written out by hand, reads under the same digest rule.
    #[test]
    fn uplift_factory_envelope_reads_by_the_same_digest_rule() {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public_key = B64.encode(key.public_key().as_ref());
        let key_id = format!("sha256:{}", sha256_hex(key.public_key().as_ref()));
        let canonical = format!(
            r#"{{"objects":[{{"path":"report.json","sha256":"sha256:00ff"}}],"report":{{"score":7}},"schema_version":"techtree.model-climb.proof.v1alpha1","signer":{{"algorithm":"ed25519","key_id":"{key_id}","kind":"local_ed25519","public_key":"{public_key}"}}}}"#
        );
        let payload_digest = format!("sha256:{}", sha256_hex(canonical.as_bytes()));
        let mut envelope = json!({
            "payload": serde_json::from_str::<Value>(&canonical).unwrap(),
            "payload_digest": payload_digest,
            "signature": {"algorithm": "ed25519", "key_id": key_id, "signature": B64.encode(key.sign(payload_digest.as_bytes()))},
        });
        assert_eq!(verify_envelope(&envelope), Some(key_id));
        envelope["payload"]["report"]["score"] = json!(8);
        assert_eq!(verify_envelope(&envelope), None);
    }
}
