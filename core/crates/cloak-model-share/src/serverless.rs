//! Sprint 3 serverless OpenFace `v0.4.3` discovery verifiers:
//! 1. **BEP-44 Signed DHT Pointers** (`openface/pkg/dhtkeep/dhtkeep.go`) — canonical salt derivation,
//!    strict Ed25519 pubkey & `R` point validation (defeating `ring 0.17.14` torsion acceptance),
//!    `+24h` clock-skew guard, and bencoded payload decoding (`i1`, `i2`, `r`, `sc`, `sz`, `ts`, `v`).
//! 2. **Nostr NIP-35 `kind:2003` Dual-Crypto Trust Bridge** (`openface/pkg/syndicate/nostr.go`) —
//!    verifies canonical NIP-01 event ID AND verifies the embedded `["openface_witness", pubkey, base64(bep44)]`
//!    Ed25519 witness proof against OpenFace's pinned witness keys with zero Nostr key trust required.
//! 3. **NostrFace** — verifies BIP-340 signatures and file inventories from the indexer.

use std::collections::{BTreeMap, BTreeSet};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use chrono::Utc;
use k256::schnorr::{Signature, VerifyingKey};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bencode;
use crate::openface::{
    OFFICIAL_OPENFACE_WITNESS_KEYS, OpenFaceError, OpenFaceSecurityAudit, is_canonical_ed25519_point,
    parse_canonical_ed25519_pubkey,
};
use crate::snapshot::{VerifiedSnapshotManifest, snapshot_match_for_files};

pub const BEP44_MAX_VALUE_BYTES: usize = 1_000;
pub const BEP44_MAX_FUTURE_SKEW_SECS: i64 = 24 * 3600;
pub const NOSTR_KIND_TORRENT: u64 = 2003;
pub const NOSTRFACE_OFFICIAL_PUBKEY_HEX: &str = "abab7fb1838a7aa61cedb1398107651aba219b79c5835eb0c70b58a676d46742";
pub const NOSTRFACE_MAX_FILES: usize = 4_096;
pub const MAX_WITNESS_TAG_B64_BYTES: usize = 8 * 1024;
pub const SEC_FLAG_PICKLE: u64 = 1 << 0;
pub const SEC_FLAG_PYTHON: u64 = 1 << 1;

/// Raw BEP-44 record JSON matching `openface/pkg/dhtkeep/dhtkeep.go::Record`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bep44Record {
    pub k: String,
    pub salt: String,
    pub seq: i64,
    pub sig: String,
    pub v_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedBep44Pointer {
    pub pubkey_hex: String,
    pub trusted_official_witness: bool,
    pub salt_hex: String,
    pub seq: i64,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub revision: String,
    pub size_bytes: u64,
    pub timestamp_unix: i64,
    pub version: u64,
    pub has_pickle_files: bool,
    pub has_python_code: bool,
    pub magnet_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NostrEventRaw {
    pub id: String,
    pub pubkey: String,
    pub created_at: i64,
    pub kind: u64,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    #[serde(default)]
    pub sig: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedNostrTorrentEvent {
    pub event_id: String,
    pub nostr_pubkey: String,
    pub created_at: i64,
    pub repo_type: String,
    pub repo_id: String,
    pub subset: String,
    pub revision: String,
    pub title: Option<String>,
    pub trackers: Vec<String>,
    pub witness_pointer: VerifiedBep44Pointer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NostrFaceFileEntry {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pieces_root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedNostrFaceEvent {
    pub event_id: String,
    pub pubkey: String,
    pub trusted_official_indexer: bool,
    pub created_at: i64,
    pub repo_id: String,
    pub repo_type: String,
    pub revision: String,
    pub upstream_url: String,
    pub license: Option<String>,
    pub seeding_eligible: bool,
    pub formats: Vec<String>,
    pub total_size_bytes: u64,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub oap_tree_sha256: Option<String>,
    pub trackers: Vec<String>,
    pub webseeds: Vec<String>,
    pub files: Vec<NostrFaceFileEntry>,
    pub has_python_code: bool,
    pub python_warning_files: Vec<String>,
    pub pickle_warning_files: Vec<String>,
    pub typosquat_of: Option<String>,
    pub magnet_uri: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VerifiedServerlessPointer {
    Bep44(VerifiedBep44Pointer),
    NostrNip35(VerifiedNostrTorrentEvent),
    NostrFace(VerifiedNostrFaceEvent),
}

/// Computes OpenFace `v0.4.3` `SaltForRepo(repoType, repoID, subset)`:
/// `"of1:" || sha256("openface-bep44-v1:" || canonical_key)[..20]` (exact 24 bytes).
pub fn bep44_salt_for_repo(repo_type: &str, repo_id: &str, subset: &str) -> [u8; 24] {
    let rt = match repo_type.trim().to_ascii_lowercase().as_str() {
        "dataset" => "dataset",
        _ => "model",
    };
    let mut canonical = format!("{rt}:{}", repo_id.trim().to_ascii_lowercase());
    let sub = subset.trim().to_ascii_lowercase();
    if !sub.is_empty() {
        canonical.push_str("::");
        canonical.push_str(&sub);
    }
    let digest = Sha256::new().chain_update(b"openface-bep44-v1:").chain_update(canonical).finalize();
    let mut out = [0u8; 24];
    out[..4].copy_from_slice(b"of1:");
    out[4..24].copy_from_slice(&digest[..20]);
    out
}

/// Constructs the exact BEP-44 signing buffer:
/// `4:salt<salt_len>:<salt_bytes>3:seqi<seq>e1:v<raw_v>`
pub fn bep44_signing_buffer(salt: &[u8], seq: i64, raw_v: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(salt.len() + raw_v.len() + 48);
    if !salt.is_empty() {
        buf.extend_from_slice(b"4:salt");
        bencode::enc_bytes(&mut buf, salt);
    }
    buf.extend_from_slice(format!("3:seqi{seq}e1:v").as_bytes());
    buf.extend_from_slice(raw_v);
    buf
}

pub(crate) fn invalid(reason: impl ToString) -> OpenFaceError {
    OpenFaceError::VerificationFailed(reason.to_string())
}

pub(crate) fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn checked_hex(value: Option<&str>, len: usize) -> Result<String, OpenFaceError> {
    value.filter(|s| is_hex(s, len)).map(str::to_ascii_lowercase)
        .ok_or_else(|| invalid(format!("Expected a {len}-character hexadecimal hash")))
}

/// Verify the signed BEP-44 record before decoding any of its fields.
pub fn verify_bep44_record(
    rec: &Bep44Record,
    expected_repo: Option<(&str, &str, &str)>,
    approved_keys: &[&str],
    now_unix: i64,
) -> Result<VerifiedBep44Pointer, OpenFaceError> {
    let latest = now_unix.saturating_add(BEP44_MAX_FUTURE_SKEW_SECS);
    if rec.seq <= 0 || rec.seq > latest {
        return Err(invalid(format!("BEP-44 sequence {} is invalid or >24h in the future", rec.seq)));
    }
    let pub_bytes = parse_canonical_ed25519_pubkey(&rec.k)
        .ok_or_else(|| invalid("BEP-44 public key is non-canonical, small-order, or invalid"))?;
    let sig_bytes = hex::decode(rec.sig.trim()).map_err(|_| invalid("BEP-44 signature is not valid hex"))?;
    if sig_bytes.len() != 64 || !is_canonical_ed25519_point(&sig_bytes[..32]) {
        return Err(invalid("BEP-44 Ed25519 signature has invalid length or non-canonical R point"));
    }
    let salt_bytes = hex::decode(rec.salt.trim()).map_err(|_| invalid("BEP-44 salt is not valid hex"))?;
    if salt_bytes.len() > 64 {
        return Err(invalid("BEP-44 salt exceeds 64-byte limit"));
    }
    if let Some((rt, repo_id, subset)) = expected_repo
        && salt_bytes != bep44_salt_for_repo(rt, repo_id, subset)
    {
        return Err(invalid("BEP-44 salt does not match expected repository identity"));
    }
    let raw_v = hex::decode(rec.v_hex.trim()).map_err(|_| invalid("BEP-44 v_hex is not valid hex"))?;
    if raw_v.is_empty() || raw_v.len() > BEP44_MAX_VALUE_BYTES {
        return Err(invalid(format!("BEP-44 value length {} outside 1..={BEP44_MAX_VALUE_BYTES} bytes", raw_v.len())));
    }
    let sign_buf = bep44_signing_buffer(&salt_bytes, rec.seq, &raw_v);
    UnparsedPublicKey::new(&ED25519, pub_bytes).verify(&sign_buf, &sig_bytes)
        .map_err(|_| invalid("BEP-44 Ed25519 signature verification failed"))?;

    let fields = bencode::decode_dict(&raw_v, 16).map_err(invalid)?;
    let field = |key: &[u8]| bencode::dict_get(&fields, key).map(|(v, _)| v);
    let number = |key: &[u8]| field(key).map_or(Ok(0), bencode::as_u64).map_err(invalid);
    let text = |key: &[u8]| field(key).map(bencode::as_utf8).transpose().map_err(invalid);
    let version = number(b"v")?;
    if version != 1 {
        return Err(invalid(format!("unsupported BEP-44 payload version {version}")));
    }
    let infohash_v1 = checked_hex(text(b"i1")?.as_deref(), 40)?;
    let infohash_v2 = checked_hex(text(b"i2")?.as_deref(), 64)?;
    let revision = text(b"r")?.unwrap_or_default().to_ascii_lowercase();
    if !revision.is_empty() && !is_hex(&revision, 40) {
        return Err(invalid("BEP-44 payload revision must be a 40-hex commit SHA"));
    }
    let timestamp_unix = i64::try_from(number(b"ts")?).map_err(invalid)?;
    if timestamp_unix > latest {
        return Err(invalid("BEP-44 payload timestamp is >24h in the future"));
    }
    let flags = number(b"sc")?;
    Ok(VerifiedBep44Pointer {
        pubkey_hex: hex::encode(pub_bytes),
        trusted_official_witness: approved_keys.iter().any(|k| parse_canonical_ed25519_pubkey(k) == Some(pub_bytes)),
        salt_hex: hex::encode(salt_bytes),
        seq: rec.seq,
        magnet_uri: format!("magnet:?xt=urn:btih:{infohash_v1}&xt=urn:btmh:1220{infohash_v2}"),
        infohash_v1,
        infohash_v2,
        revision,
        size_bytes: number(b"sz")?,
        timestamp_unix,
        version,
        has_pickle_files: flags & SEC_FLAG_PICKLE != 0,
        has_python_code: flags & SEC_FLAG_PYTHON != 0,
    })
}

/// Computes canonical NIP-01 event ID: `sha256([0,"<pubkey>",<created_at>,<kind>,<tags>,<content>])`.
pub fn compute_nostr_event_id(ev: &NostrEventRaw) -> Result<String, OpenFaceError> {
    let canonical = serde_json::to_vec(&(0u8, &ev.pubkey, ev.created_at, ev.kind, &ev.tags, &ev.content))
        .map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    Ok(hex::encode(Sha256::digest(canonical)))
}

impl NostrEventRaw {
    fn fields(&self, name: &'static str) -> impl DoubleEndedIterator<Item = &[String]> {
        self.tags.iter().filter_map(move |tag| {
            let (key, fields) = tag.split_first()?;
            (key == name).then_some(fields)
        })
    }

    pub(crate) fn verified_health(&self, now: i64) -> Option<(String, (u64, u64))> {
        if self.kind != 2005 || !self.pubkey.eq_ignore_ascii_case(NOSTRFACE_OFFICIAL_PUBKEY_HEX) {
            return None;
        }
        verify_bip340_nostr_event(self, now).ok()?;
        let hash = checked_hex(self.tag("x"), 40).ok()?;
        let count = |key| self.tag(key).unwrap_or("0").parse::<u64>().ok();
        Some((hash, (count("seeders")?, count("leechers")?)))
    }

    fn tag(&self, name: &'static str) -> Option<&str> {
        self.fields(name).rev().find_map(|t| t.first()).map(String::as_str)
    }

    fn identifier(&self, prefix: &str) -> Option<&str> {
        self.fields("i").rev().find_map(|t| t.first()?.trim().strip_prefix(prefix))
    }

    fn verify_id(&self) -> Result<(), OpenFaceError> {
        if !is_hex(&self.pubkey, 64) || !is_hex(&self.id, 64) || !compute_nostr_event_id(self)?.eq_ignore_ascii_case(&self.id) {
            return Err(invalid("Invalid Nostr public key or event ID"));
        }
        Ok(())
    }
}

fn parse_event(raw: &str) -> Result<NostrEventRaw, OpenFaceError> {
    serde_json::from_str(raw).map_err(|e| OpenFaceError::InvalidPayload(format!("Invalid Nostr event JSON: {e}")))
}

pub fn verify_bip340_nostr_event(ev: &NostrEventRaw, now_unix: i64) -> Result<(), OpenFaceError> {
    if ev.created_at <= 0 || ev.created_at > now_unix.saturating_add(BEP44_MAX_FUTURE_SKEW_SECS) {
        return Err(invalid("Invalid Nostr event timestamp"));
    }
    ev.verify_id()?;
    if !is_hex(&ev.sig, 128) {
        return Err(invalid("Invalid Nostr signature length or encoding"));
    }
    let pk_bytes = hex::decode(&ev.pubkey).map_err(invalid)?;
    let id_bytes = hex::decode(&ev.id).map_err(invalid)?;
    let sig_bytes = hex::decode(&ev.sig).map_err(invalid)?;
    let vk = VerifyingKey::from_bytes(&pk_bytes).map_err(invalid)?;
    let sig = Signature::try_from(sig_bytes.as_slice()).map_err(invalid)?;
    vk.verify_raw(&id_bytes, &sig).map_err(|_| invalid("Nostr signature verification failed"))
}

pub fn compute_oap_tree_sha256(files: &[NostrFaceFileEntry]) -> Option<String> {
    let mut sorted: Vec<_> = files.iter().collect();
    sorted.sort_unstable_by(|a, b| bencode::compare_canonical_paths(&a.path, &b.path));
    if sorted.is_empty() || sorted.windows(2).any(|pair| pair[0].path == pair[1].path) {
        return None;
    }
    let mut level = Vec::with_capacity(files.len());
    for f in sorted {
        if f.path.is_empty() || !is_hex(&f.sha256, 64) {
            return None;
        }
        let leaf = Sha256::new().chain_update(b"OAP-TREE-LEAF-v0.5\0").chain_update(&f.path)
            .chain_update([0]).chain_update(f.size_bytes.to_string()).chain_update([0]);
        level.push(leaf.chain_update(hex::decode(&f.sha256).ok()?).finalize());
    }
    while level.len() > 1 {
        level = level.chunks(2).map(|pair| match pair {
            [left, right] => Sha256::new().chain_update(b"OAP-TREE-NODE-v0.5\0").chain_update(left).chain_update(right).finalize(),
            _ => pair[0],
        }).collect();
    }
    Some(format!("oap:tree:sha256:{}", hex::encode(level[0])))
}

impl VerifiedNostrFaceEvent {
    pub(crate) fn witness<'a>(&self, manifests: &'a [VerifiedSnapshotManifest]) -> Option<&'a VerifiedSnapshotManifest> {
        let pairs: Vec<_> = self.files.iter().map(|f| (f.path.as_str(), f.sha256.as_str())).collect();
        snapshot_match_for_files(manifests, &self.repo_id, &self.revision, Some(&self.infohash_v1), &pairs)
    }
}

pub fn verify_nostrface_kind2003_event(
    raw_json: &str, approved_pubkeys: &[&str], now_unix: i64,
) -> Result<VerifiedNostrFaceEvent, OpenFaceError> {
    verify_nostrface_event_struct(&parse_event(raw_json)?, approved_pubkeys, now_unix)
}

pub fn verify_nostrface_event_struct(
    ev: &NostrEventRaw, approved_pubkeys: &[&str], now_unix: i64,
) -> Result<VerifiedNostrFaceEvent, OpenFaceError> {
    if ev.kind != NOSTR_KIND_TORRENT {
        return Err(invalid("Expected a Nostr torrent event"));
    }
    verify_bip340_nostr_event(ev, now_unix)?;
    let repo_id = ["d", "title", "t"].into_iter().find_map(|key| ev.tag(key)).unwrap_or_default();
    if repo_id.trim().is_empty() || repo_id.contains("..") || repo_id.contains(char::is_control) {
        return Err(invalid("Invalid NostrFace repository name"));
    }
    let repo_id = repo_id.trim();
    let repo_type = ev.tag("type").unwrap_or("model");
    let prefix = match repo_type {
        "dataset" => "datasets/",
        "model" => "",
        _ => return Err(invalid("Unknown NostrFace repository type")),
    };
    let upstream_url = ev.tag("upstream").map(str::to_owned).unwrap_or_else(|| format!("https://huggingface.co/{prefix}{repo_id}"));
    if !url::Url::parse(&upstream_url).is_ok_and(|url| url.scheme() == "https") {
        return Err(invalid("Expected an HTTPS repository URL"));
    }
    let revision = ev.tag("revision").filter(|s| is_lower_hex(s, 40))
        .ok_or_else(|| invalid("Expected a lowercase 40-character revision"))?.to_owned();
    let infohash_v1 = checked_hex(ev.tag("x"), 40)?;
    let infohash_v2 = checked_hex(ev.identifier("btmh:1220"), 64)?;
    let oap_tree_sha256 = ev.identifier("oap:tree:sha256:").map(|hash| format!("oap:tree:sha256:{}", hash.to_ascii_lowercase()));
    let license = ev.tag("license").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let seeding_eligible = license.as_deref().is_some_and(crate::contracts::is_permissive_spdx_for_seeding);
    let mut hashes = BTreeMap::new();
    for fields in ev.fields("sha256") {
        let [path, digest, ..] = fields else {
            return Err(invalid("Incomplete SHA-256 tag"));
        };
        let sha = checked_hex(Some(digest), 64)?;
        if hashes.insert(path, sha).is_some_and(|prev: String| !prev.eq_ignore_ascii_case(digest)) {
            return Err(invalid("Conflicting file hashes"));
        }
    }
    let mut files = Vec::new();
    let mut total_size_bytes = 0u64;
    for fields in ev.fields("file") {
        let [path, size, ..] = fields else {
            return Err(invalid("Incomplete file tag"));
        };
        if files.len() == NOSTRFACE_MAX_FILES {
            return Err(invalid("Too many files in NostrFace listing"));
        }
        bencode::validate_safe_relative_path(path).map_err(invalid)?;
        let size_bytes = size.parse::<u64>().map_err(invalid)?;
        let sha256 = hashes.remove(path).ok_or_else(|| invalid("Duplicate file or missing SHA-256"))?;
        let pieces_root = fields.get(2).cloned().unwrap_or_default();
        if !pieces_root.is_empty() && (!is_lower_hex(&pieces_root, 64)
            || (1..=16_384).contains(&size_bytes) && pieces_root != sha256) {
            return Err(invalid("Invalid file pieces root"));
        }
        total_size_bytes = total_size_bytes.checked_add(size_bytes).ok_or_else(|| invalid("Total file size overflow"))?;
        files.push(NostrFaceFileEntry { path: path.clone(), size_bytes, sha256, pieces_root });
    }
    if files.is_empty() || oap_tree_sha256.as_ref().is_some_and(|h| compute_oap_tree_sha256(&files).as_ref() != Some(h)) {
        return Err(invalid("Missing or mismatched NostrFace file tree"));
    }
    let values = |name| {
        let mut seen = BTreeSet::new();
        ev.fields(name).filter_map(|t| t.first()).map(|s| s.trim()).filter(|s| !s.is_empty() && seen.insert(*s))
            .take(16).map(str::to_owned).collect::<Vec<_>>()
    };
    let trackers = values("tracker");
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    params.append_pair("dn", repo_id).extend_pairs(trackers.iter().map(|t| ("tr", t)));
    let magnet_uri = format!("magnet:?xt=urn:btmh:1220{infohash_v2}&xt=urn:btih:{infohash_v1}&{}", params.finish());
    let audit = OpenFaceSecurityAudit::for_local_paths(files.iter().map(|f| f.path.as_str()));
    Ok(VerifiedNostrFaceEvent {
        event_id: ev.id.to_ascii_lowercase(),
        pubkey: ev.pubkey.to_ascii_lowercase(),
        trusted_official_indexer: approved_pubkeys.iter().any(|key| ev.pubkey.eq_ignore_ascii_case(key)),
        created_at: ev.created_at,
        repo_id: repo_id.into(),
        repo_type: repo_type.into(),
        revision,
        upstream_url,
        license,
        seeding_eligible,
        formats: values("format"),
        total_size_bytes,
        infohash_v1,
        infohash_v2,
        oap_tree_sha256,
        trackers,
        webseeds: values("webseed"),
        files,
        has_python_code: audit.has_python_code,
        python_warning_files: audit.python_files,
        pickle_warning_files: audit.pickle_files,
        typosquat_of: crate::orgs::typosquat_target(repo_id),
        magnet_uri,
    })
}

/// NIP-35 authenticates the embedded BEP-44 witness independently of the Nostr signer.
pub fn verify_nostr_nip35_event(
    raw_json: &str, approved_keys: &[&str], now_unix: i64,
) -> Result<VerifiedNostrTorrentEvent, OpenFaceError> {
    let ev = parse_event(raw_json)?;
    if ev.kind != NOSTR_KIND_TORRENT {
        return Err(invalid("Expected a Nostr torrent event"));
    }
    ev.verify_id()?;
    let [repo_type, repo_id, subset, revision] = ev.fields("openface_repo").rev().find_map(|t| t.first_chunk::<4>())
        .ok_or_else(|| invalid("Nostr NIP-35 event missing required openface_repo tag"))?;
    let [witness_pk, proof] = ev.fields("openface_witness").rev().find_map(|t| t.first_chunk::<2>())
        .ok_or_else(|| invalid("Nostr NIP-35 event lacks openface_witness tag"))?;
    if proof.trim().len() > MAX_WITNESS_TAG_B64_BYTES {
        return Err(invalid("openface_witness payload exceeds 8 KiB limit"));
    }
    let decoded = BASE64_STD.decode(proof.trim()).map_err(|_| invalid("openface_witness base64 decode failed"))?;
    let bep44: Bep44Record = serde_json::from_slice(&decoded).map_err(|e| invalid(format!("Invalid embedded BEP-44 record: {e}")))?;
    if !bep44.k.trim().eq_ignore_ascii_case(witness_pk.trim()) {
        return Err(invalid("openface_witness tag pubkey disagrees with embedded BEP-44 key"));
    }
    let pointer = verify_bep44_record(&bep44, Some((repo_type, repo_id, subset)), approved_keys, now_unix)?;
    if ev.tag("x").is_some_and(|v| !v.trim().eq_ignore_ascii_case(&pointer.infohash_v1))
        || ev.identifier("btmh:1220").is_some_and(|v| !v.eq_ignore_ascii_case(&pointer.infohash_v2))
        || (!pointer.revision.is_empty() && !revision.eq_ignore_ascii_case(&pointer.revision))
    {
        return Err(invalid("Nostr torrent or revision disagrees with the signed BEP-44 witness payload"));
    }
    Ok(VerifiedNostrTorrentEvent {
        event_id: ev.id.to_ascii_lowercase(),
        nostr_pubkey: ev.pubkey.to_ascii_lowercase(),
        created_at: ev.created_at,
        repo_type: repo_type.clone(),
        repo_id: repo_id.clone(),
        subset: subset.clone(),
        revision: revision.to_ascii_lowercase(),
        title: ev.tag("title").map(str::to_owned),
        trackers: ev.fields("tracker").filter_map(|t| t.first().cloned()).collect(),
        witness_pointer: pointer,
    })
}

pub use verify_serverless_pointer_json as verify_serverless_record_json;

/// An embedded OpenFace witness always selects the witness verifier, even if malformed.
pub fn verify_serverless_pointer_json(
    raw_json: &str,
    expected_repo: Option<(&str, &str, &str)>,
) -> Result<VerifiedServerlessPointer, OpenFaceError> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() || trimmed.len() > 64 * 1024 {
        return Err(OpenFaceError::InvalidPayload("Provide a BEP-44 record or Nostr torrent event (max 64 KiB).".into()));
    }
    let now = Utc::now().timestamp();
    let val: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    if val.get("kind").and_then(serde_json::Value::as_u64) == Some(NOSTR_KIND_TORRENT) {
        let ev = parse_event(trimmed)?;
        if ev.fields("openface_witness").next().is_some() {
            return verify_nostr_nip35_event(trimmed, OFFICIAL_OPENFACE_WITNESS_KEYS, now).map(VerifiedServerlessPointer::NostrNip35);
        }
        return verify_nostrface_event_struct(&ev, &[NOSTRFACE_OFFICIAL_PUBKEY_HEX], now).map(VerifiedServerlessPointer::NostrFace);
    }
    let rec = serde_json::from_value(val).map_err(|e| OpenFaceError::InvalidPayload(format!("Invalid BEP-44 record: {e}")))?;
    verify_bep44_record(&rec, expected_repo, OFFICIAL_OPENFACE_WITNESS_KEYS, now).map(VerifiedServerlessPointer::Bep44)
}
