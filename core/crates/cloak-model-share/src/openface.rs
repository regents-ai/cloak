//! OpenFace (`openface-ai/openface`, MIT) protocol interoperability, catalog mirror client,
//! Go-compatible Ed25519 multi-witness verification, and deterministic BEP-52 Hybrid v1+v2
//! canonical packing (`CANONICAL_PACKING.md` v1) unified with ModelTorrent & Cloak contracts.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::{ModelFileSpec, ModelTransferSource, SecurityProfile, check_model_transfer_allowed};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::bencode::{ParsedTorrentV1, parse_v1_torrent_bytes, sha1_hex, validate_safe_relative_path};
use crate::contracts::{
    ArtifactContentV1, ArtifactFilePin, ArtifactSourcePin, DiscoveryPolicy, ModelTorrentCompatFile,
    ModelTorrentCompatManifest, OriginPolicy, RedistributionRightsDecision, RedistributionScope,
    RuntimeGroupSpec, TorrentPathMappingEntry, TransportBindingV1, TrustBadge, audit_pickle_paths,
    is_permissive_spdx_for_seeding, validate_binding_against_torrent,
};

pub const DEFAULT_OPENFACE_MIRROR: &str = "https://openface.co";
pub const OPENFACE_SCHEMA_VERSION: &str = "openface.manifest.v1";
pub const OPENFACE_DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
];
const BEP52_BLOCK_SIZE: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OpenFaceError {
    #[error("policy denied: {0}")]
    PolicyDenied(String),
    #[error("invalid mirror URL: {0}")]
    InvalidMirror(String),
    #[error("This listing changed or is no longer available. Browse again to review the current files.")]
    CatalogChanged,
    #[error("Stopped.")]
    Stopped,
    #[error("{0}")]
    Transfer(String),
    #[error("network request failed: {0}")]
    Network(String),
    #[error("invalid OpenFace payload: {0}")]
    InvalidPayload(String),
    #[error("torrent/manifest verification failed: {0}")]
    VerificationFailed(String),
    #[error("I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceStats {
    #[serde(default)] pub total_repos: u64,
    #[serde(default)] pub verified_repos: u64,
    #[serde(default)] pub pending_targets: u64,
    #[serde(default)] pub total_models: u64,
    #[serde(default)] pub total_datasets: u64,
    #[serde(default)] pub total_bytes: u64,
    #[serde(default)] pub verified_bytes: u64,
    #[serde(default)] pub endangered_count: u64,
    #[serde(default)] pub vulnerable_count: u64,
    #[serde(default)] pub immortal_count: u64,
    #[serde(default)] pub active_seed_nodes: u64,
    #[serde(default)] pub active_swarm_seeders: u64,
    #[serde(default)] pub active_swarm_leechers: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceFileEntry {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pieces_root: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub format: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceSecurityAudit {
    pub status: String,
    pub has_pickle_files: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pickle_files: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_python_code: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_files: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

impl OpenFaceSecurityAudit {
    /// Audits a locally packed file set by upstream `AuditSecurity`'s rule (`pkg/manifest/manifest.go`,
    /// openface-ai/openface @ 288572384da8): pickle files (`audit_pickle_paths`) and Python code
    /// (`.py`, `.pyc`, `.pyo`), extensions compared case-insensitively, both lists sorted.
    pub fn for_local_paths<'a>(paths: impl IntoIterator<Item = &'a str> + Clone) -> Self {
        let pickle_files = audit_pickle_paths(paths.clone());
        let mut python_files: Vec<String> = paths.into_iter()
            .filter(|p| {
                let lower = p.to_ascii_lowercase();
                [".py", ".pyc", ".pyo"].iter().any(|ext| lower.ends_with(ext))
            })
            .map(str::to_string)
            .collect();
        python_files.sort();
        let status = match (pickle_files.is_empty(), python_files.is_empty()) {
            (false, false) => "caution_pickle_and_code",
            (false, true) => "caution_pickle",
            (true, false) => "caution_python_code",
            (true, true) => "safe",
        };
        Self {
            status: status.into(),
            has_pickle_files: !pickle_files.is_empty(),
            pickle_files,
            has_python_code: !python_files.is_empty(),
            python_files,
            notes: "Local audit".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceAttestation {
    pub witness_id: String,
    pub public_key_hex: String,
    pub signature_hex: String,
    pub signed_at: DateTime<Utc>,
}

/// Exact OpenFace Manifest v1 struct preserving Go `pkg/manifest/manifest.go` field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceManifest {
    pub schema_version: String,
    pub repo_id: String,
    pub repo_type: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subset: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub part_index: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub part_total: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub upstream_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub license: String,
    #[serde(default)]
    pub tier: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub total_size_bytes: u64,
    pub piece_length: u64,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub magnet_uri: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webseeds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trackers: Vec<String>,
    #[serde(default, deserialize_with = "read_inventory")]
    pub files: Vec<OpenFaceFileEntry>,
    pub security: OpenFaceSecurityAudit,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attestations: Vec<OpenFaceAttestation>,
    pub created_at: DateTime<Utc>,
}

// Search results can omit files, return null, or omit a field on one file.
// An incomplete inventory is never usable, even if some of its files were valid.
fn read_inventory<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<OpenFaceFileEntry>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Inventory { Complete(Vec<OpenFaceFileEntry>), Incomplete(serde::de::IgnoredAny) }
    Ok(match Inventory::deserialize(d)? {
        Inventory::Complete(files) => files,
        Inventory::Incomplete(_) => Vec::new(),
    })
}

fn is_zero_i64(v: &i64) -> bool { *v == 0 }
fn is_false(v: &bool) -> bool { !*v }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceCatalogEntry {
    pub manifest: OpenFaceManifest,
    #[serde(default)] pub seeder_count: u64,
    #[serde(default)] pub tracker_seeders: u64,
    #[serde(default)] pub tracker_leechers: u64,
    #[serde(default)] pub health: String,
    #[serde(default)] pub verified_witnesses: u64,
    #[serde(default)] pub has_torrent_blob: bool,
}

#[derive(Deserialize)]
struct OpenFaceSearchPage<'a> {
    #[serde(borrow, default)] items: Vec<&'a RawValue>,
    #[serde(default)] total: u64,
}

/// The raw digest includes the entire file inventory, editorial fields and attestations.
/// Dynamic catalog statistics live outside the manifest and do not invalidate the choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceSelection {
    pub id: String,
    pub mirror_url: String,
    pub repo_type: String,
    pub repo_id: String,
    pub revision: String,
    pub subset: String,
    pub part_index: i64,
    pub part_total: i64,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub manifest_sha256: String,
    pub signed_payload_sha256: String,
    pub archive_only: bool,
    pub trust_policy_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceBrowseRow {
    #[serde(flatten)]
    pub item: OpenFaceAuditedItem,
    pub selection: OpenFaceSelection,
    pub files: Vec<OpenFaceDownloadFile>,
    pub download_issue: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenFaceDownloadFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub url: String,
}

/// Locally audited & trust-graded catalog row exposed to Cloak UI / CLI / FFI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceAuditedItem {
    pub repo_id: String,
    pub repo_type: String,
    pub revision: String,
    pub upstream_url: String,
    pub license: Option<String>,
    pub total_size_bytes: u64,
    pub file_count: usize,
    pub formats: Vec<String>,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub magnet_uri: String,
    pub seeder_count: u64,
    pub tracker_seeders: u64,
    pub tracker_leechers: u64,
    pub health: String,
    pub has_torrent_blob: bool,
    /// Approved witnesses whose Ed25519 signature verified locally (never trusts the mirror's count).
    pub locally_verified_witnesses: usize,
    /// Unique keys with a locally valid Ed25519 signature, approved as witnesses or not.
    pub valid_signature_count: usize,
    pub trust_badge: TrustBadge,
    pub pickle_warning_files: Vec<String>,
    pub seeding_eligible: bool,
    pub seeding_denial_reason: Option<String>,
    pub summary: String,
    pub torrent_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceBrowseQuery {
    #[serde(default)] pub mirror_url: Option<String>,
    #[serde(default)] pub query: String,
    #[serde(default)] pub repo_type: Option<String>,
    #[serde(default)] pub health: Option<String>,
    #[serde(default)] pub sort_by: Option<String>,
    #[serde(default)] pub limit: Option<u32>,
    #[serde(default)] pub offset: Option<u32>,
    #[serde(default)] pub max_size_bytes: Option<u64>,
    #[serde(default)] pub safe_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceBrowseResponse {
    pub mirror_url: String,
    pub stats: Option<OpenFaceStats>,
    pub total: u64,
    pub items: Vec<OpenFaceBrowseRow>,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct OpenFaceVerifiedPackage {
    pub mirror_url: String,
    pub entry: OpenFaceCatalogEntry,
    pub audited: OpenFaceAuditedItem,
    pub torrent_bytes: Vec<u8>,
    pub parsed_torrent: ParsedTorrentV1,
    pub artifact: ArtifactContentV1,
    pub binding: TransportBindingV1,
    pub rights: RedistributionRightsDecision,
    pub compat_manifest: ModelTorrentCompatManifest,
}

/// Validates that an OpenFace mirror URL uses `https://` (or loopback `http://127.0.0.1` / `localhost` for local mirrors/tests).
pub fn validate_openface_mirror_url(raw: Option<&str>) -> Result<String, OpenFaceError> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_OPENFACE_MIRROR);
    let parsed = Url::parse(trimmed).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let host = parsed.host_str().ok_or_else(|| OpenFaceError::InvalidMirror("missing host".into()))?;
    let is_loopback = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]" || host == "::1";
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        other => return Err(OpenFaceError::InvalidMirror(format!("mirror must use https:// (got '{other}://')"))),
    }
    if parsed.username() != "" || parsed.password().is_some() {
        return Err(OpenFaceError::InvalidMirror("credentials in mirror URL are forbidden".into()));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(OpenFaceError::InvalidMirror("Use the mirror base URL without a query or fragment.".into()));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

/// Applies the escaping Go `json.Marshal` adds over serde_json output (`<`, `>`, `&`, U+2028 and
/// U+2029 -> `\u003c`, `\u003e`, `\u0026`, `\u2028`, `\u2029`), as signed by
/// `openface/pkg/manifest/manifest.go::CanonicalDigest()`.
fn go_json_marshal_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 32);
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// Computes the exact SHA-256 canonical digest signed by OpenFace Ed25519 witnesses.
/// Matches `openface/pkg/manifest/manifest.go::CanonicalDigest()` byte-for-byte.
pub fn canonical_openface_manifest_digest(manifest: &OpenFaceManifest) -> Result<[u8; 32], OpenFaceError> {
    #[derive(Serialize)]
    struct CanonicalPayload<'a> {
        schema_version: &'a str,
        repo_id: &'a str,
        repo_type: &'a str,
        revision: &'a str,
        #[serde(skip_serializing_if = "str::is_empty")]
        subset: &'a str,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        include_prefixes: &'a Vec<String>,
        #[serde(skip_serializing_if = "is_zero_i64")]
        part_index: i64,
        #[serde(skip_serializing_if = "is_zero_i64")]
        part_total: i64,
        #[serde(skip_serializing_if = "str::is_empty")]
        upstream_url: &'a str,
        #[serde(skip_serializing_if = "str::is_empty")]
        license: &'a str,
        tier: i64,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tags: &'a Vec<String>,
        #[serde(skip_serializing_if = "str::is_empty")]
        summary: &'a str,
        total_size_bytes: u64,
        piece_length: u64,
        infohash_v1: &'a str,
        infohash_v2: &'a str,
        magnet_uri: &'a str,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        webseeds: &'a Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        trackers: &'a Vec<String>,
        files: &'a Vec<OpenFaceFileEntry>,
        security: &'a OpenFaceSecurityAudit,
        created_at: String,
    }
    // Truncate nanoseconds to UTC whole seconds, matching Go's `UTC().Truncate(time.Second)` + RFC3339.
    let truncated_ts = DateTime::<Utc>::from_timestamp(manifest.created_at.timestamp(), 0)
        .unwrap_or(manifest.created_at)
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let payload = CanonicalPayload {
        schema_version: &manifest.schema_version,
        repo_id: &manifest.repo_id,
        repo_type: &manifest.repo_type,
        revision: &manifest.revision,
        subset: &manifest.subset,
        include_prefixes: &manifest.include_prefixes,
        part_index: manifest.part_index,
        part_total: manifest.part_total,
        upstream_url: &manifest.upstream_url,
        license: &manifest.license,
        tier: 0,
        tags: &manifest.tags,
        summary: "",
        total_size_bytes: manifest.total_size_bytes,
        piece_length: manifest.piece_length,
        infohash_v1: &manifest.infohash_v1,
        infohash_v2: &manifest.infohash_v2,
        magnet_uri: &manifest.magnet_uri,
        webseeds: &manifest.webseeds,
        trackers: &manifest.trackers,
        files: &manifest.files,
        security: &manifest.security,
        created_at: truncated_ts,
    };
    let json = serde_json::to_string(&payload).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let escaped = go_json_marshal_escape(&json);
    let digest = Sha256::digest(escaped.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

/// Cryptographically verifies a single Ed25519 OpenFace witness attestation.
pub fn verify_openface_attestation(manifest: &OpenFaceManifest, att: &OpenFaceAttestation) -> bool {
    let Ok(pub_bytes) = hex::decode(att.public_key_hex.trim()) else { return false; };
    let Ok(sig_bytes) = hex::decode(att.signature_hex.trim()) else { return false; };
    if pub_bytes.len() != 32 || sig_bytes.len() != 64 { return false; }
    // Reject the retired all-zero-seed public key unconditionally (`TR-01`).
    if pub_bytes.as_slice() == cloak_core::RETIRED_ZERO_SEED_PUBKEY_ED25519.as_slice() { return false; }
    let Ok(digest) = canonical_openface_manifest_digest(manifest) else { return false; };
    UnparsedPublicKey::new(&ED25519, &pub_bytes).verify(&digest, &sig_bytes).is_ok()
}

/// Upstream `DefaultTrustedWitnessKeys` (`pkg/manifest/witness.go`, openface-ai/openface @
/// 288572384da83aba39640b539aba6b6def189008), trusted only for the official gateway.
const OFFICIAL_OPENFACE_WITNESS_KEYS: &[&str] = &[
    // openface-epyc-datasets (primary witness)
    "1040fc46439a75614f4efeda20008ee3774a859080b1646e64fa0580fd636e71",
    // openface-witness-1 (Helsinki witness)
    "61c4c7ba48d414f6a3b191271d2e08e8ab2bfb9a7b22bc3e12c047838c0c0837",
];

/// Witness keys approved for `mirror_url`: the pinned upstream keys when it is the official
/// `https://` gateway (`openface.co` or a subdomain, upstream `IsOfficialGatewayURL`), else none.
pub fn approved_openface_witness_keys(mirror_url: &str) -> &'static [&'static str] {
    let official = Url::parse(mirror_url.trim()).is_ok_and(|u| {
        u.scheme() == "https" && u.host_str().is_some_and(|host| {
            let host = host.to_ascii_lowercase();
            host == "openface.co" || host.ends_with(".openface.co")
        })
    });
    if official { OFFICIAL_OPENFACE_WITNESS_KEYS } else { &[] }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenFaceWitnessCounts {
    /// Unique keys whose Ed25519 signature over the canonical digest verified.
    pub valid_signatures: usize,
    /// Those of `valid_signatures` whose key is an approved witness.
    pub trusted_witnesses: usize,
}

/// Counts unique valid signers over `manifest` and how many are in `approved_keys`. A manifest of
/// any other schema version never verifies.
pub fn count_openface_witnesses(manifest: &OpenFaceManifest, approved_keys: &[&str]) -> OpenFaceWitnessCounts {
    if manifest.schema_version != OPENFACE_SCHEMA_VERSION { return OpenFaceWitnessCounts::default(); }
    let mut valid = std::collections::BTreeSet::new();
    for att in &manifest.attestations {
        let key = att.public_key_hex.trim().to_ascii_lowercase();
        if !valid.contains(&key) && verify_openface_attestation(manifest, att) {
            valid.insert(key);
        }
    }
    let trusted_witnesses = valid.iter()
        .filter(|key| approved_keys.iter().any(|approved| approved.trim().eq_ignore_ascii_case(key)))
        .count();
    OpenFaceWitnessCounts { valid_signatures: valid.len(), trusted_witnesses }
}

pub fn audit_openface_entry(mirror_url: &str, entry: &OpenFaceCatalogEntry) -> OpenFaceAuditedItem {
    let m = &entry.manifest;
    let witnesses = count_openface_witnesses(m, approved_openface_witness_keys(mirror_url));
    let pickle_warning_files = audit_pickle_paths(m.files.iter().map(|f| f.path.as_str()));
    let raw_lic = m.license.trim();
    let license = (!raw_lic.is_empty()).then(|| raw_lic.to_string());
    let (seeding_eligible, seeding_denial_reason) = if !entry.has_torrent_blob {
        (false, Some("No canonical .torrent blob indexed yet".into()))
    } else if raw_lic.is_empty() || !is_permissive_spdx_for_seeding(raw_lic) {
        (false, Some(format!("License '{}' is not in Cloak's permissive redistribution SPDX allowlist (download-only)", if raw_lic.is_empty() { "missing" } else { raw_lic })))
    } else {
        (true, None)
    };
    let mut fmts: Vec<String> = m.files.iter()
        .map(|f| {
            if !f.format.is_empty() { f.format.to_ascii_lowercase() }
            else { Path::new(&f.path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase() }
        })
        .filter(|ext| matches!(ext.as_str(), "gguf" | "safetensors" | "onnx" | "parquet" | "bin" | "pt" | "mlx"))
        .collect();
    fmts.sort();
    fmts.dedup();
    let trust_badge = if witnesses.trusted_witnesses > 0 {
        TrustBadge::OpenFaceWitnessAttested
    } else {
        TrustBadge::UnknownExternalInspectOnly
    };
    let torrent_url = format!("{}/api/v1/torrents/{}.torrent", mirror_url.trim_end_matches('/'), m.infohash_v2);
    OpenFaceAuditedItem {
        repo_id: m.repo_id.clone(),
        repo_type: m.repo_type.clone(),
        revision: m.revision.clone(),
        upstream_url: if m.upstream_url.is_empty() { format!("https://huggingface.co/{}", m.repo_id) } else { m.upstream_url.clone() },
        license,
        total_size_bytes: m.total_size_bytes,
        file_count: m.files.len(),
        formats: fmts,
        infohash_v1: m.infohash_v1.clone(),
        infohash_v2: m.infohash_v2.clone(),
        magnet_uri: m.magnet_uri.clone(),
        seeder_count: entry.seeder_count,
        tracker_seeders: entry.tracker_seeders,
        tracker_leechers: entry.tracker_leechers,
        health: entry.health.clone(),
        has_torrent_blob: entry.has_torrent_blob,
        locally_verified_witnesses: witnesses.trusted_witnesses,
        valid_signature_count: witnesses.valid_signatures,
        trust_badge,
        pickle_warning_files,
        seeding_eligible,
        seeding_denial_reason,
        summary: m.summary.clone(),
        torrent_url,
    }
}

impl OpenFaceManifest {
    pub(crate) fn https_base(&self) -> &'static str {
        if self.repo_type == "dataset" { "https://huggingface.co/datasets" }
        else { cloak_core::models::DEFAULT_HUGGINGFACE_BASE_URL }
    }

    /// Both preview links and the HTTPS worker use the same revision and encoded paths.
    pub(crate) fn file_spec(&self, f: &OpenFaceFileEntry) -> ModelFileSpec {
        let mut url = Url::parse(cloak_core::models::DEFAULT_HUGGINGFACE_BASE_URL).expect("constant HTTPS origin");
        url.path_segments_mut().expect("HTTPS path").extend(f.path.split('/'));
        ModelFileSpec {
            path: f.path.clone(),
            remote_path: url.path()[1..].to_owned(),
            source_repo: self.repo_id.clone(),
            source_revision: self.revision.clone(),
            sha256: f.sha256.to_ascii_lowercase(),
            size: f.size_bytes,
        }
    }
}

impl OpenFaceSelection {
    fn fingerprint(&self) -> String {
        // A selection identifies a choice, never permission to transfer or a trust decision.
        let mut hash = Sha256::new();
        hash.update(b"openface-snapshot/v1\0");
        hash.update(self.trust_policy_version.as_bytes());
        hash.update([u8::from(self.archive_only)]);
        hash.update(self.mirror_url.as_bytes());
        hash.update([0]);
        for key in approved_openface_witness_keys(&self.mirror_url) { hash.update(key); }
        hash.update(self.manifest_sha256.as_bytes());
        hex::encode(hash.finalize())
    }

    fn lookup_url(&self) -> Result<Url, OpenFaceError> {
        let mirror = validate_openface_mirror_url(Some(&self.mirror_url))?;
        let mut parts = self.repo_id.split('/');
        if self.mirror_url != mirror || self.id != self.fingerprint()
            || !matches!(self.repo_type.as_str(), "model" | "dataset")
            || !matches!((parts.next(), parts.next(), parts.next()), (Some(org), Some(repo), None)
                if !org.is_empty() && !repo.is_empty())
            || self.repo_id.contains("..") || self.repo_id.split('/').any(|s| s == ".")
            || !self.repo_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
        {
            return Err(OpenFaceError::CatalogChanged);
        }
        let mut url = Url::parse(&format!("{mirror}/api/v1/repos/{}/{}", self.repo_type, self.repo_id))
            .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
        if !self.subset.is_empty() { url.query_pairs_mut().append_pair("subset", &self.subset); }
        Ok(url)
    }
}

fn download_issue(entry: &OpenFaceCatalogEntry, selection: &OpenFaceSelection, count: Option<usize>) -> Option<&'static str> {
    let m = &entry.manifest;
    let hex = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    if m.schema_version != OPENFACE_SCHEMA_VERSION || selection.lookup_url().is_err() {
        return Some("Choose a supported OpenFace model or dataset.");
    }
    if !hex(&m.revision, 40) { return Some("Choose a listing with a full 40-character commit ID."); }
    if (m.part_index, m.part_total) != (0, 0) && !(1..=m.part_total).contains(&m.part_index) {
        return Some("Choose a listing with a valid part number and total.");
    }
    if m.files.is_empty() || count.is_some_and(|n| n != m.files.len()) {
        return Some("This mirror omitted file details. Browse a mirror with every path, size and SHA-256.");
    }
    if m.files.len() > crate::MAX_TORRENT_FILES { return Some("Choose a smaller subset with at most 4,096 files."); }
    let mut paths = BTreeSet::new();
    for file in &m.files {
        if validate_safe_relative_path(&file.path).is_err() || !paths.insert(file.path.nfc().collect::<String>().to_ascii_lowercase()) || !hex(&file.sha256, 64) {
            return Some("Choose a listing with distinct file paths and a SHA-256 for every file.");
        }
    }
    if m.files.iter().try_fold(0u64, |n, f| n.checked_add(f.size_bytes)) != Some(m.total_size_bytes) {
        return Some("The file sizes disagree with the archive size. Browse another mirror.");
    }
    if !entry.has_torrent_blob || m.piece_length == 0 || !hex(&m.infohash_v1, 40) || !hex(&m.infohash_v2, 64) {
        return Some("Choose a listing with complete torrent metadata.");
    }
    None
}

struct Listing<'a> {
    entry: OpenFaceCatalogEntry,
    selection: OpenFaceSelection,
    download_issue: Option<&'static str>,
    manifest: &'a RawValue,
}

/// Stored next to the torrent, outside the files made available to a runtime.
/// This is provenance only. It confers no permission to run or share anything.
#[derive(Serialize)]
pub struct OpenFaceSourceRecord {
    pub selection: OpenFaceSelection,
    pub manifest: Box<RawValue>,
}

/// Preserve the original manifest bytes. A slim or incomplete file list can still
/// be displayed, but cannot supply a signature, file preview or download.
fn read_listing<'a>(mirror: &str, raw: &'a [u8]) -> Result<Listing<'a>, OpenFaceError> {
    #[derive(Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)] manifest: &'a RawValue,
        file_count: Option<usize>,
    }
    let invalid = |e: serde_json::Error| OpenFaceError::InvalidPayload(e.to_string());
    let envelope: Envelope = serde_json::from_slice(raw).map_err(invalid)?;
    let mut entry: OpenFaceCatalogEntry = serde_json::from_slice(raw).map_err(invalid)?;
    let m = &entry.manifest;
    let mut selection = OpenFaceSelection {
        id: String::new(), mirror_url: mirror.into(), repo_type: m.repo_type.clone(), repo_id: m.repo_id.clone(),
        revision: m.revision.clone(), subset: m.subset.clone(), part_index: m.part_index, part_total: m.part_total,
        infohash_v1: m.infohash_v1.clone(), infohash_v2: m.infohash_v2.clone(),
        manifest_sha256: hex::encode(Sha256::digest(envelope.manifest.get().as_bytes())),
        signed_payload_sha256: hex::encode(canonical_openface_manifest_digest(m)?),
        archive_only: true, trust_policy_version: "openface-witness-v1".into(),
    };
    selection.id = selection.fingerprint();
    let issue = download_issue(&entry, &selection, envelope.file_count);
    if m.files.is_empty() { entry.manifest.attestations.clear(); }
    Ok(Listing { entry, selection, download_issue: issue, manifest: envelope.manifest })
}

const MAX_OPENFACE_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_OPENFACE_TORRENT_BYTES: usize = crate::bencode::MAX_METAINFO_BYTES;

fn http_client() -> Result<reqwest::Client, OpenFaceError> {
    // Disallow automatic HTTP redirects to prevent custom-mirror SSRF into localhost/LAN (`SM-14`).
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("RegentsCloak-OpenFace/0.10")
        .build()
        .map_err(|e| OpenFaceError::Network(e.to_string()))
}

async fn read_bounded_bytes(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, OpenFaceError> {
    if let Some(len) = resp.content_length() && len > max_bytes as u64 {
        return Err(OpenFaceError::InvalidPayload(format!("response exceeded {max_bytes}-byte cap")));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| OpenFaceError::Network(e.to_string()))? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(OpenFaceError::InvalidPayload(format!("response exceeded {max_bytes}-byte cap")));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Searches and locally audits an OpenFace catalog mirror (policy-gated under `HttpsOrigin`).
pub async fn fetch_openface_browse(
    query: &OpenFaceBrowseQuery,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
    check_model_transfer_allowed(profile, offline_session_enforced, ModelTransferSource::HttpsProvisioning, "OpenFace catalog & package access")
        .map_err(OpenFaceError::PolicyDenied)?;
    let mirror = validate_openface_mirror_url(query.mirror_url.as_deref())?;
    let client = http_client()?;

    let stats: Option<OpenFaceStats> = match client.get(format!("{mirror}/api/v1/stats")).send().await {
        Ok(r) if r.status().is_success() => read_bounded_bytes(r, 1024 * 1024).await.ok().and_then(|b| serde_json::from_slice(&b).ok()),
        _ => None,
    };

    let mut url = Url::parse(&format!("{mirror}/api/v1/repos")).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("verified", "true");
        let rtype = query.repo_type.as_deref().unwrap_or("model");
        if !rtype.is_empty() && rtype != "all" { qp.append_pair("type", rtype); }
        if !query.query.trim().is_empty() { qp.append_pair("q", query.query.trim()); }
        if let Some(h) = query.health.as_deref().filter(|s| !s.is_empty() && *s != "all") { qp.append_pair("health", h); }
        let sort = query.sort_by.as_deref().unwrap_or("seeders_desc");
        qp.append_pair("sort", sort);
        let lim = query.limit.unwrap_or(20).clamp(1, 50);
        qp.append_pair("limit", &lim.to_string());
        if let Some(off) = query.offset { qp.append_pair("offset", &off.to_string()); }
    }

    let resp = client.get(url).send().await.map_err(|e| OpenFaceError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("mirror returned HTTP {}", resp.status())));
    }
    let body = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
    let page: OpenFaceSearchPage = serde_json::from_slice(&body).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in page.items {
        let Listing { entry, selection, download_issue, .. } = read_listing(&mirror, raw.get().as_bytes())?;
        if !seen.insert(selection.id.clone()) || query.max_size_bytes.is_some_and(|limit| entry.manifest.total_size_bytes > limit) { continue; }
        let item = audit_openface_entry(&mirror, &entry);
        if query.safe_only && (!item.pickle_warning_files.is_empty() || entry.manifest.security.has_pickle_files) { continue; }
        let files = if download_issue.is_some() { Vec::new() } else {
            entry.manifest.files.iter().map(|f| {
                let spec = entry.manifest.file_spec(f);
                OpenFaceDownloadFile { url: spec.download_url(entry.manifest.https_base()), path: spec.path, size: spec.size, sha256: spec.sha256 }
            }).collect()
        };
        items.push(OpenFaceBrowseRow { item, selection, files, download_issue: download_issue.map(str::to_owned) });
    }
    Ok(OpenFaceBrowseResponse {
        mirror_url: mirror,
        stats,
        total: page.total,
        items,
        note: "Cloak checks each file against the listing’s SHA-256. Downloading an archive does not enable it for chat or sharing.".into(),
    })
}

/// Fetches an OpenFace repo manifest + its canonical hybrid `.torrent`, verifies parity locally,
/// and translates it into Cloak's unified `ArtifactContentV1` + `TransportBindingV1` + `RedistributionRightsDecision`.
pub async fn fetch_openface_verified_package(
    selected: &OpenFaceSelection,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<(OpenFaceVerifiedPackage, OpenFaceSourceRecord), OpenFaceError> {
    check_model_transfer_allowed(profile, offline_session_enforced, ModelTransferSource::HttpsProvisioning, "OpenFace catalog & package access")
        .map_err(OpenFaceError::PolicyDenied)?;
    let mirror = &selected.mirror_url;
    let client = http_client()?;
    let resp = client.get(selected.lookup_url()?).send().await.map_err(|e| OpenFaceError::Network(e.to_string()))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND { return Err(OpenFaceError::CatalogChanged); }
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("OpenFace repo lookup failed (HTTP {})", resp.status())));
    }
    let entry_bytes = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
    let Listing { entry, selection: current, download_issue: issue, manifest } = read_listing(mirror, &entry_bytes)
        .map_err(|_| OpenFaceError::CatalogChanged)?;
    if selected != &current || issue.is_some() { return Err(OpenFaceError::CatalogChanged); }
    let turl = format!("{mirror}/api/v1/torrents/{}.torrent", selected.infohash_v2.to_ascii_lowercase());
    let tresp = client.get(&turl).send().await.map_err(|e| OpenFaceError::Network(e.to_string()))?;
    if !tresp.status().is_success() {
        return Err(OpenFaceError::Network(format!("OpenFace torrent download failed (HTTP {})", tresp.status())));
    }
    let tbytes = read_bounded_bytes(tresp, MAX_OPENFACE_TORRENT_BYTES).await?;
    let package = build_verified_package_from_parts(mirror, entry, tbytes)?;
    Ok((package, OpenFaceSourceRecord { selection: current, manifest: manifest.to_owned() }))
}

pub fn build_verified_package_from_parts(
    mirror_url: &str,
    entry: OpenFaceCatalogEntry,
    torrent_bytes: Vec<u8>,
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    let parsed = parse_v1_torrent_bytes(&torrent_bytes)
        .map_err(|e| OpenFaceError::VerificationFailed(format!("invalid hybrid .torrent: {e}")))?;
    let m = &entry.manifest;
    if !parsed.infohash_v1.eq_ignore_ascii_case(&m.infohash_v1) {
        return Err(OpenFaceError::VerificationFailed(format!("torrent infohash_v1 {} != manifest {}", parsed.infohash_v1, m.infohash_v1)));
    }
    let v2 = parsed.infohash_v2.as_ref().ok_or_else(|| OpenFaceError::VerificationFailed("Missing OpenFace hybrid infohash".into()))?;
    if !v2.eq_ignore_ascii_case(&m.infohash_v2) {
        return Err(OpenFaceError::VerificationFailed(format!("torrent infohash_v2 {v2} != manifest {}", m.infohash_v2)));
    }
    if parsed.piece_length != m.piece_length {
        return Err(OpenFaceError::VerificationFailed(format!("piece_length {} != manifest {}", parsed.piece_length, m.piece_length)));
    }

    // Cross-check every non-padding file in the torrent against the manifest's SHA-256 inventory.
    let manifest_map: BTreeMap<&str, &OpenFaceFileEntry> = m.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let real_files = parsed.real_files();
    if real_files.len() != m.files.len() {
        return Err(OpenFaceError::VerificationFailed(format!("torrent real file count {} != manifest {}", real_files.len(), m.files.len())));
    }
    let mut art_files = Vec::with_capacity(real_files.len());
    let mut mappings = Vec::with_capacity(real_files.len());
    let mut compat_files = Vec::with_capacity(real_files.len());
    let mut required_paths = Vec::new();
    let mut notice_paths = Vec::new();
    for tf in &real_files {
        let mf = manifest_map.get(tf.relative_path.as_str())
            .ok_or_else(|| OpenFaceError::VerificationFailed(format!("torrent file '{}' missing from OpenFace manifest", tf.relative_path)))?;
        if mf.size_bytes != tf.length {
            return Err(OpenFaceError::VerificationFailed(format!("size mismatch on '{}': torrent {} != manifest {}", tf.relative_path, tf.length, mf.size_bytes)));
        }
        let lower = tf.relative_path.to_ascii_lowercase();
        let is_notice = lower == "license" || lower.starts_with("license.") || lower == "notice" || lower == "readme.md";
        if is_notice { notice_paths.push(tf.relative_path.clone()); }
        let role = if lower.ends_with(".gguf") || lower.ends_with(".safetensors") || lower.ends_with(".onnx") { "weights" }
            else if is_notice { "notice" }
            else { "config" };
        required_paths.push(tf.relative_path.clone());
        art_files.push(ArtifactFilePin {
            path: tf.relative_path.clone(),
            size_decimal: tf.length.to_string(),
            sha256: mf.sha256.to_ascii_lowercase(),
            role: role.into(),
        });
        mappings.push(TorrentPathMappingEntry {
            torrent_path: tf.relative_path.clone(),
            artifact_path: tf.relative_path.clone(),
            length_decimal: tf.length.to_string(),
        });
        compat_files.push(ModelTorrentCompatFile {
            path: tf.relative_path.clone(),
            size: tf.length,
            sha256: mf.sha256.to_ascii_lowercase(),
        });
    }
    if notice_paths.is_empty() && let Some(first) = required_paths.first() {
        notice_paths.push(first.clone());
    }

    let artifact = ArtifactContentV1 {
        schema_version: 1,
        immutable_sources: vec![ArtifactSourcePin {
            kind: "huggingface".into(),
            repo_id: m.repo_id.clone(),
            revision_sha: m.revision.to_ascii_lowercase(),
        }],
        files: art_files,
        runtime_groups: vec![RuntimeGroupSpec { id: "openface-snapshot".into(), required_paths }],
        declared_license_and_notice_paths: notice_paths.clone(),
    };
    let artifact_id = artifact.artifact_id().map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
    let audited = audit_openface_entry(mirror_url, &entry);
    let trackers = if !parsed.announce_urls.is_empty() { parsed.announce_urls.clone() } else { m.trackers.clone() };
    let binding = TransportBindingV1 {
        schema_version: 1,
        artifact_id: artifact_id.clone(),
        group_id: "openface-snapshot".into(),
        metainfo_sha256: parsed.metainfo_sha256.clone(),
        metainfo_length_decimal: parsed.metainfo_length.to_string(),
        raw_info_sha256: parsed.raw_info_sha256.clone(),
        raw_info_length_decimal: parsed.raw_info_length.to_string(),
        infohash_v1: parsed.infohash_v1.clone(),
        torrent_to_artifact_path_mapping: mappings,
        approved_metadata_urls: vec![audited.torrent_url.clone()],
        approved_origin_policy: OriginPolicy {
            allowed_https_origins: vec!["https://huggingface.co".into(), mirror_url.to_string()],
            allow_approved_cdn_redirects: true,
        },
        allowed_discovery_policy: DiscoveryPolicy {
            approved_trackers: trackers,
            allow_dht: true,
            allow_pex: true,
            allow_lsd: false,
            allow_port_mapping: false,
        },
    };
    validate_binding_against_torrent(&binding, &artifact, &parsed)
        .map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;

    let scope = if audited.seeding_eligible { RedistributionScope::CuratedPublicSwarm } else { RedistributionScope::DownloadOnlyNoSeeding };
    let rights = RedistributionRightsDecision {
        schema_version: 1,
        artifact_id,
        spdx_expression: audited.license.clone().unwrap_or_else(|| "other".into()),
        source_gated: false,
        evidence_urls_and_revisions: vec![format!("{}/commit/{}", audited.upstream_url.trim_end_matches('/'), m.revision)],
        required_notice_paths: notice_paths,
        allowed_scope: scope,
        reviewer: format!("openface-local-audit({}w)", audited.locally_verified_witnesses),
        decision_revision: 1,
    };
    let compat_manifest = ModelTorrentCompatManifest {
        version: 1,
        name: parsed.name.clone(),
        repo: Some(m.repo_id.clone()),
        revision: Some(m.revision.clone()),
        license: audited.license.clone(),
        files: compat_files,
    };
    Ok(OpenFaceVerifiedPackage {
        mirror_url: mirror_url.to_string(),
        entry,
        audited,
        torrent_bytes,
        parsed_torrent: parsed,
        artifact,
        binding,
        rights,
        compat_manifest,
    })
}

// ---------------------------------------------------------------------------
// Pure-Rust OpenFace Canonical Hybrid v1+v2 Packer (`CANONICAL_PACKING.md` v1)
// ---------------------------------------------------------------------------

/// Deterministic OpenFace Spec v1 §3 piece length formula.
pub fn canonical_openface_piece_length(total_bytes: u64) -> u64 {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    if total_bytes <= 64 * MIB { 256 * 1024 }
    else if total_bytes <= 512 * MIB { MIB }
    else if total_bytes <= 4 * GIB { 4 * MIB }
    else if total_bytes <= 32 * GIB { 8 * MIB }
    else { 16 * MIB }
}

fn sha256_pair(left: [u8; 32], right: [u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(left);
    h.update(right);
    h.finalize().into()
}

fn fold_balanced_merkle(nodes: &[[u8; 32]], pad_hash: [u8; 32]) -> [u8; 32] {
    if nodes.is_empty() { return pad_hash; }
    if nodes.len() == 1 { return nodes[0]; }
    let target = nodes.len().next_power_of_two();
    let mut layer = Vec::with_capacity(target);
    layer.extend_from_slice(nodes);
    layer.resize(target, pad_hash);
    while layer.len() > 1 {
        let mut next = Vec::with_capacity(layer.len() / 2);
        for pair in layer.chunks_exact(2) {
            next.push(sha256_pair(pair[0], pair[1]));
        }
        layer = next;
    }
    layer[0]
}

struct FileHashOutput {
    sha256_hex: String,
    pieces_root: Option<[u8; 32]>,
    piece_layer: Option<Vec<u8>>,
    v1_pieces: Vec<u8>,
}

fn hash_file_bep52_and_v1(data: &[u8], piece_length: u64, pad_final_piece: bool) -> FileHashOutput {
    let sha256_hex = hex::encode(Sha256::digest(data));
    let pl = piece_length as usize;
    let blocks_per_piece = pl / BEP52_BLOCK_SIZE;
    let zero = [0u8; 32];

    // BEP-52 Merkle tree
    let (pieces_root, piece_layer) = if data.is_empty() {
        (None, None)
    } else if data.len() <= pl {
        let leaves: Vec<[u8; 32]> = data.chunks(BEP52_BLOCK_SIZE).map(|b| Sha256::digest(b).into()).collect();
        (Some(fold_balanced_merkle(&leaves, zero)), None)
    } else {
        let mut piece_hashes = Vec::new();
        for piece in data.chunks(pl) {
            let mut leaves: Vec<[u8; 32]> = piece.chunks(BEP52_BLOCK_SIZE).map(|b| Sha256::digest(b).into()).collect();
            leaves.resize(blocks_per_piece, zero);
            piece_hashes.push(fold_balanced_merkle(&leaves, zero));
        }
        let mut layer_bytes = Vec::with_capacity(piece_hashes.len() * 32);
        for ph in &piece_hashes { layer_bytes.extend_from_slice(ph); }
        let mut piece_pad = zero;
        let mut stride = 1usize;
        while stride < blocks_per_piece {
            piece_pad = sha256_pair(piece_pad, piece_pad);
            stride <<= 1;
        }
        (Some(fold_balanced_merkle(&piece_hashes, piece_pad)), Some(layer_bytes))
    };

    // Hybrid v1 SHA-1 pieces (zero-padded to piece_length if pad_final_piece)
    let mut v1_pieces = Vec::new();
    for piece in data.chunks(pl) {
        if pad_final_piece && piece.len() < pl {
            let mut buf = vec![0u8; pl];
            buf[..piece.len()].copy_from_slice(piece);
            v1_pieces.extend_from_slice(&hex::decode(sha1_hex(&buf)).expect("valid sha1"));
        } else {
            v1_pieces.extend_from_slice(&hex::decode(sha1_hex(piece)).expect("valid sha1"));
        }
    }
    FileHashOutput { sha256_hex, pieces_root, piece_layer, v1_pieces }
}

fn benc_bytes(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(b.len().to_string().as_bytes());
    out.push(b':');
    out.extend_from_slice(b);
}
fn benc_int(out: &mut Vec<u8>, n: u64) {
    out.push(b'i');
    out.extend_from_slice(n.to_string().as_bytes());
    out.push(b'e');
}

enum FileTreeNode {
    Dir(BTreeMap<String, FileTreeNode>),
    File { length: u64, pieces_root: Option<[u8; 32]> },
}

fn insert_file_tree(root: &mut BTreeMap<String, FileTreeNode>, segs: &[&str], length: u64, pieces_root: Option<[u8; 32]>) {
    if segs.len() == 1 {
        root.insert(segs[0].to_string(), FileTreeNode::File { length, pieces_root });
    } else if let Some((first, rest)) = segs.split_first() {
        let entry = root.entry((*first).to_string()).or_insert_with(|| FileTreeNode::Dir(BTreeMap::new()));
        if let FileTreeNode::Dir(map) = entry {
            insert_file_tree(map, rest, length, pieces_root);
        }
    }
}

fn encode_file_tree(out: &mut Vec<u8>, map: &BTreeMap<String, FileTreeNode>) {
    out.push(b'd');
    for (k, v) in map {
        benc_bytes(out, k.as_bytes());
        match v {
            FileTreeNode::Dir(sub) => encode_file_tree(out, sub),
            FileTreeNode::File { length, pieces_root } => {
                out.push(b'd');
                benc_bytes(out, b"");
                out.push(b'd');
                benc_bytes(out, b"length");
                benc_int(out, *length);
                if let Some(root) = pieces_root {
                    benc_bytes(out, b"pieces root");
                    benc_bytes(out, root);
                }
                out.push(b'e');
                out.push(b'e');
            }
        }
    }
    out.push(b'e');
}

/// BEP-47 pad length after each file of `sizes` (pack order), mirroring upstream `pkg/torrentpack/pack.go`
/// (openface-ai/openface @ 288572384da8): a file off the piece boundary is padded only when a later
/// file is non-empty. Zero-length files are never padded. A padded file's final v1 piece is zero-filled.
fn bep47_pad_lengths(sizes: &[u64], piece_length: u64) -> Vec<u64> {
    let last_non_empty = sizes.iter().rposition(|&size| size > 0);
    sizes.iter().enumerate().map(|(idx, &size)| {
        let has_later_non_empty = last_non_empty.is_some_and(|last| idx < last);
        let rem = size % piece_length;
        if has_later_non_empty && rem != 0 { piece_length - rem } else { 0 }
    }).collect()
}

#[derive(Debug, Clone)]
pub struct PackedOpenFaceHybrid {
    pub name: String,
    pub piece_length: u64,
    pub total_bytes: u64,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub magnet_uri: String,
    pub torrent_bytes: Vec<u8>,
    pub files: Vec<OpenFaceFileEntry>,
}

/// Packs `(relative_path, bytes)` into a deterministic OpenFace Spec v1 Hybrid BitTorrent v1+v2
/// `.torrent` with BEP-52 SHA-256 Merkle roots and BEP-47 `.pad/<len>` alignment.
pub fn pack_openface_hybrid_bytes(
    name: &str,
    entries: &[(&str, &[u8])],
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    validate_safe_relative_path(name).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    if entries.is_empty() { return Err(OpenFaceError::InvalidPayload("cannot pack empty file set".into())); }
    let mut sorted: Vec<(&str, &[u8])> = entries.to_vec();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let total_bytes: u64 = sorted.iter().map(|(_, d)| d.len() as u64).sum();
    let piece_length = piece_length_override.unwrap_or_else(|| canonical_openface_piece_length(total_bytes));
    if piece_length < BEP52_BLOCK_SIZE as u64 || !piece_length.is_power_of_two() {
        return Err(OpenFaceError::InvalidPayload("piece_length must be a power of 2 >= 16384".into()));
    }

    let mut file_tree: BTreeMap<String, FileTreeNode> = BTreeMap::new();
    let mut piece_layers: BTreeMap<[u8; 32], Vec<u8>> = BTreeMap::new();
    let mut v1_pieces = Vec::new();
    let mut v1_files_enc = vec![b'l'];
    let mut out_files = Vec::with_capacity(sorted.len());
    let sizes: Vec<u64> = sorted.iter().map(|(_, d)| d.len() as u64).collect();

    for ((rel, data), pad_len) in sorted.iter().zip(bep47_pad_lengths(&sizes, piece_length)) {
        validate_safe_relative_path(rel).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
        let len = data.len() as u64;
        let FileHashOutput { sha256_hex, pieces_root: root, piece_layer: layer, v1_pieces: f_v1 } = hash_file_bep52_and_v1(data, piece_length, pad_len > 0);
        v1_pieces.extend_from_slice(&f_v1);
        if let (Some(r), Some(l)) = (root, layer) { piece_layers.insert(r, l); }
        let segs: Vec<&str> = rel.split('/').collect();
        insert_file_tree(&mut file_tree, &segs, len, root);

        // Emit real file entry in v1 `files` list.
        v1_files_enc.push(b'd');
        benc_bytes(&mut v1_files_enc, b"length"); benc_int(&mut v1_files_enc, len);
        benc_bytes(&mut v1_files_enc, b"path"); v1_files_enc.push(b'l');
        for seg in &segs { benc_bytes(&mut v1_files_enc, seg.as_bytes()); }
        v1_files_enc.push(b'e'); v1_files_enc.push(b'e');

        // Emit BEP-47 virtual alignment padding entry when needed.
        if pad_len > 0 {
            let pad_name = pad_len.to_string();
            v1_files_enc.push(b'd');
            benc_bytes(&mut v1_files_enc, b"attr"); benc_bytes(&mut v1_files_enc, b"p");
            benc_bytes(&mut v1_files_enc, b"length"); benc_int(&mut v1_files_enc, pad_len);
            benc_bytes(&mut v1_files_enc, b"path"); v1_files_enc.push(b'l');
            benc_bytes(&mut v1_files_enc, b".pad"); benc_bytes(&mut v1_files_enc, pad_name.as_bytes());
            v1_files_enc.push(b'e'); v1_files_enc.push(b'e');
        }

        let fmt = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("raw").to_ascii_lowercase();
        out_files.push(OpenFaceFileEntry {
            path: (*rel).to_string(),
            size_bytes: len,
            sha256: sha256_hex,
            pieces_root: root.map(hex::encode).unwrap_or_default(),
            format: fmt,
        });
    }
    v1_files_enc.push(b'e');

    // Encode strictly key-sorted `info` dict: file tree, files, meta version, name, piece length, pieces.
    let mut info_enc = vec![b'd'];
    benc_bytes(&mut info_enc, b"file tree"); encode_file_tree(&mut info_enc, &file_tree);
    benc_bytes(&mut info_enc, b"files"); info_enc.extend_from_slice(&v1_files_enc);
    benc_bytes(&mut info_enc, b"meta version"); benc_int(&mut info_enc, 2);
    benc_bytes(&mut info_enc, b"name"); benc_bytes(&mut info_enc, name.as_bytes());
    benc_bytes(&mut info_enc, b"piece length"); benc_int(&mut info_enc, piece_length);
    benc_bytes(&mut info_enc, b"pieces"); benc_bytes(&mut info_enc, &v1_pieces);
    info_enc.push(b'e');

    let infohash_v1 = sha1_hex(&info_enc);
    let infohash_v2 = hex::encode(Sha256::digest(&info_enc));

    let mut root_map: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    if let Some(first) = trackers.first() {
        let mut v = Vec::new(); benc_bytes(&mut v, first.as_bytes()); root_map.insert(b"announce".to_vec(), v);
    }
    if !trackers.is_empty() {
        let mut al = vec![b'l'];
        for t in trackers { al.push(b'l'); benc_bytes(&mut al, t.as_bytes()); al.push(b'e'); }
        al.push(b'e');
        root_map.insert(b"announce-list".to_vec(), al);
    }
    let mut cb = Vec::new(); benc_bytes(&mut cb, b"RegentsCloak-OpenFace/0.10");
    root_map.insert(b"created by".to_vec(), cb);
    root_map.insert(b"info".to_vec(), info_enc);
    let mut pl_dict = vec![b'd'];
    for (root_h, layer) in piece_layers {
        benc_bytes(&mut pl_dict, &root_h);
        benc_bytes(&mut pl_dict, &layer);
    }
    pl_dict.push(b'e');
    root_map.insert(b"piece layers".to_vec(), pl_dict);
    if !webseeds.is_empty() {
        let mut ws = vec![b'l'];
        for u in webseeds { benc_bytes(&mut ws, u.as_bytes()); }
        ws.push(b'e');
        root_map.insert(b"url-list".to_vec(), ws);
    }

    let mut torrent_bytes = vec![b'd'];
    for (k, v) in root_map { benc_bytes(&mut torrent_bytes, &k); torrent_bytes.extend_from_slice(&v); }
    torrent_bytes.push(b'e');

    let mut magnet = format!("magnet:?xt=urn:btmh:1220{infohash_v2}&xt=urn:btih:{infohash_v1}&dn={name}");
    for t in trackers { magnet.push_str("&tr="); magnet.push_str(t); }
    for w in webseeds { magnet.push_str("&ws="); magnet.push_str(w); }

    Ok(PackedOpenFaceHybrid {
        name: name.to_string(),
        piece_length,
        total_bytes,
        infohash_v1,
        infohash_v2,
        magnet_uri: magnet,
        torrent_bytes,
        files: out_files,
    })
}

/// Streaming single-pass BEP-52 Merkle + SHA-256 + Hybrid v1 SHA-1 file hasher (`O(numPieces)` RAM, `SM-10`).
fn hash_file_streaming(path: &Path, piece_length: u64, pad_final_piece: bool) -> Result<(u64, FileHashOutput), OpenFaceError> {
    let mut file = fs::File::open(path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let pl = piece_length as usize;
    let blocks_per_piece = pl / BEP52_BLOCK_SIZE;
    let zero = [0u8; 32];

    let mut file_sha = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut piece_buf = Vec::with_capacity(pl.min(1024 * 1024));
    let mut piece_hashes: Vec<[u8; 32]> = Vec::new();
    let mut single_piece_leaves: Vec<[u8; 32]> = Vec::new();
    let mut v1_pieces = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];

    loop {
        let n = file.read(&mut chunk).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        if n == 0 { break; }
        let mut slice = &chunk[..n];
        file_sha.update(slice);
        total_bytes = total_bytes.saturating_add(n as u64);
        while !slice.is_empty() {
            let need = pl - piece_buf.len();
            let take = slice.len().min(need);
            piece_buf.extend_from_slice(&slice[..take]);
            slice = &slice[take..];
            if piece_buf.len() == pl {
                let leaves: Vec<[u8; 32]> = piece_buf.chunks(BEP52_BLOCK_SIZE).map(|b| Sha256::digest(b).into()).collect();
                piece_hashes.push(fold_balanced_merkle(&leaves, zero));
                v1_pieces.extend_from_slice(&hex::decode(sha1_hex(&piece_buf)).expect("valid sha1"));
                piece_buf.clear();
            }
        }
    }

    if !piece_buf.is_empty() {
        let mut leaves: Vec<[u8; 32]> = piece_buf.chunks(BEP52_BLOCK_SIZE).map(|b| Sha256::digest(b).into()).collect();
        if total_bytes <= piece_length {
            single_piece_leaves = leaves;
        } else {
            leaves.resize(blocks_per_piece, zero);
            piece_hashes.push(fold_balanced_merkle(&leaves, zero));
        }
        if pad_final_piece && piece_buf.len() < pl {
            piece_buf.resize(pl, 0);
        }
        v1_pieces.extend_from_slice(&hex::decode(sha1_hex(&piece_buf)).expect("valid sha1"));
    }

    let (pieces_root, piece_layer) = if total_bytes == 0 {
        (None, None)
    } else if total_bytes <= piece_length {
        if piece_hashes.len() == 1 {
            (Some(piece_hashes[0]), None)
        } else {
            (Some(fold_balanced_merkle(&single_piece_leaves, zero)), None)
        }
    } else {
        let mut layer_bytes = Vec::with_capacity(piece_hashes.len() * 32);
        for ph in &piece_hashes { layer_bytes.extend_from_slice(ph); }
        let mut piece_pad = zero;
        let mut stride = 1usize;
        while stride < blocks_per_piece {
            piece_pad = sha256_pair(piece_pad, piece_pad);
            stride <<= 1;
        }
        (Some(fold_balanced_merkle(&piece_hashes, piece_pad)), Some(layer_bytes))
    };

    Ok((total_bytes, FileHashOutput {
        sha256_hex: hex::encode(file_sha.finalize()),
        pieces_root,
        piece_layer,
        v1_pieces,
    }))
}

/// Streams files from disk in fixed RAM (`<= 16 MiB` buffer) to build a deterministic OpenFace
/// Spec v1 Hybrid BitTorrent v1+v2 `.torrent` (`SM-10`).
pub fn pack_openface_hybrid_files(
    name: &str,
    entries: &[(String, PathBuf, u64)],
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    validate_safe_relative_path(name).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    if entries.is_empty() { return Err(OpenFaceError::InvalidPayload("cannot pack empty file set".into())); }
    let mut sorted: Vec<&(String, PathBuf, u64)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let total_bytes: u64 = sorted.iter().map(|(_, _, len)| *len).sum();
    let piece_length = piece_length_override.unwrap_or_else(|| canonical_openface_piece_length(total_bytes));
    if piece_length < BEP52_BLOCK_SIZE as u64 || !piece_length.is_power_of_two() {
        return Err(OpenFaceError::InvalidPayload("piece_length must be a power of 2 >= 16384".into()));
    }

    let mut file_tree: BTreeMap<String, FileTreeNode> = BTreeMap::new();
    let mut piece_layers: BTreeMap<[u8; 32], Vec<u8>> = BTreeMap::new();
    let mut v1_pieces = Vec::new();
    let mut v1_files_enc = vec![b'l'];
    let mut out_files = Vec::with_capacity(sorted.len());
    let mut actual_total: u64 = 0;
    let sizes: Vec<u64> = sorted.iter()
        .map(|(_, path, _)| fs::metadata(path).map(|m| m.len()))
        .collect::<Result<_, _>>()
        .map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let pad_lens = bep47_pad_lengths(&sizes, piece_length);

    for (idx, (rel, path, _)) in sorted.iter().enumerate() {
        validate_safe_relative_path(rel).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
        let (meta_len, pad_len) = (sizes[idx], pad_lens[idx]);
        let (len, FileHashOutput { sha256_hex, pieces_root: root, piece_layer: layer, v1_pieces: f_v1 }) =
            hash_file_streaming(path, piece_length, pad_len > 0)?;
        if len != meta_len {
            return Err(OpenFaceError::InvalidPayload(format!("file '{rel}' changed size during packing")));
        }
        actual_total = actual_total.saturating_add(len);
        v1_pieces.extend_from_slice(&f_v1);
        if let (Some(r), Some(l)) = (root, layer) { piece_layers.insert(r, l); }
        let segs: Vec<&str> = rel.split('/').collect();
        insert_file_tree(&mut file_tree, &segs, len, root);

        v1_files_enc.push(b'd');
        benc_bytes(&mut v1_files_enc, b"length"); benc_int(&mut v1_files_enc, len);
        benc_bytes(&mut v1_files_enc, b"path"); v1_files_enc.push(b'l');
        for seg in &segs { benc_bytes(&mut v1_files_enc, seg.as_bytes()); }
        v1_files_enc.push(b'e'); v1_files_enc.push(b'e');

        if pad_len > 0 {
            let pad_name = pad_len.to_string();
            v1_files_enc.push(b'd');
            benc_bytes(&mut v1_files_enc, b"attr"); benc_bytes(&mut v1_files_enc, b"p");
            benc_bytes(&mut v1_files_enc, b"length"); benc_int(&mut v1_files_enc, pad_len);
            benc_bytes(&mut v1_files_enc, b"path"); v1_files_enc.push(b'l');
            benc_bytes(&mut v1_files_enc, b".pad"); benc_bytes(&mut v1_files_enc, pad_name.as_bytes());
            v1_files_enc.push(b'e'); v1_files_enc.push(b'e');
        }

        let fmt = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("raw").to_ascii_lowercase();
        out_files.push(OpenFaceFileEntry {
            path: rel.clone(),
            size_bytes: len,
            sha256: sha256_hex,
            pieces_root: root.map(hex::encode).unwrap_or_default(),
            format: fmt,
        });
    }
    v1_files_enc.push(b'e');

    let mut info_enc = vec![b'd'];
    benc_bytes(&mut info_enc, b"file tree"); encode_file_tree(&mut info_enc, &file_tree);
    benc_bytes(&mut info_enc, b"files"); info_enc.extend_from_slice(&v1_files_enc);
    benc_bytes(&mut info_enc, b"meta version"); benc_int(&mut info_enc, 2);
    benc_bytes(&mut info_enc, b"name"); benc_bytes(&mut info_enc, name.as_bytes());
    benc_bytes(&mut info_enc, b"piece length"); benc_int(&mut info_enc, piece_length);
    benc_bytes(&mut info_enc, b"pieces"); benc_bytes(&mut info_enc, &v1_pieces);
    info_enc.push(b'e');

    let infohash_v1 = sha1_hex(&info_enc);
    let infohash_v2 = hex::encode(Sha256::digest(&info_enc));

    let mut root_map: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    if let Some(first) = trackers.first() {
        let mut v = Vec::new(); benc_bytes(&mut v, first.as_bytes()); root_map.insert(b"announce".to_vec(), v);
    }
    if !trackers.is_empty() {
        let mut al = vec![b'l'];
        for t in trackers { al.push(b'l'); benc_bytes(&mut al, t.as_bytes()); al.push(b'e'); }
        al.push(b'e');
        root_map.insert(b"announce-list".to_vec(), al);
    }
    let mut cb = Vec::new(); benc_bytes(&mut cb, b"RegentsCloak-OpenFace/0.10");
    root_map.insert(b"created by".to_vec(), cb);
    root_map.insert(b"info".to_vec(), info_enc);
    let mut pl_dict = vec![b'd'];
    for (root_h, layer) in piece_layers {
        benc_bytes(&mut pl_dict, &root_h);
        benc_bytes(&mut pl_dict, &layer);
    }
    pl_dict.push(b'e');
    root_map.insert(b"piece layers".to_vec(), pl_dict);
    if !webseeds.is_empty() {
        let mut ws = vec![b'l'];
        for u in webseeds { benc_bytes(&mut ws, u.as_bytes()); }
        ws.push(b'e');
        root_map.insert(b"url-list".to_vec(), ws);
    }

    let mut torrent_bytes = vec![b'd'];
    for (k, v) in root_map { benc_bytes(&mut torrent_bytes, &k); torrent_bytes.extend_from_slice(&v); }
    torrent_bytes.push(b'e');

    let mut magnet = format!("magnet:?xt=urn:btmh:1220{infohash_v2}&xt=urn:btih:{infohash_v1}&dn={name}");
    for t in trackers { magnet.push_str("&tr="); magnet.push_str(t); }
    for w in webseeds { magnet.push_str("&ws="); magnet.push_str(w); }

    Ok(PackedOpenFaceHybrid {
        name: name.to_string(),
        piece_length,
        total_bytes: actual_total,
        infohash_v1,
        infohash_v2,
        magnet_uri: magnet,
        torrent_bytes,
        files: out_files,
    })
}

/// Mirrors upstream `shouldExcludePath` (`pkg/torrentpack/pack.go`, openface-ai/openface @ 288572384da8)
/// for `norm_path`, relative to the packed directory with `/` separators: the root `.git`, `.huggingface`
/// and `.no_exist` trees, plus any entry whose name is a listed name or ends with a listed suffix.
fn should_exclude_from_pack(norm_path: &str) -> bool {
    const ROOT_DIRS: [&str; 3] = [".git", ".huggingface", ".no_exist"];
    const NAMES: [&str; 3] = [".DS_Store", "Thumbs.db", "openface.manifest.v1.json"];
    const SUFFIXES: [&str; 6] = [".tmp", ".part", ".incomplete", ".lock", ".metadata", ".openface.torrent"];
    let base = norm_path.rsplit_once('/').map_or(norm_path, |(_, name)| name);
    ROOT_DIRS.iter().any(|dir| norm_path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
        || NAMES.contains(&base)
        || SUFFIXES.iter().any(|suffix| base.ends_with(suffix))
}

/// Collects regular file paths and sizes from a local model directory safely (zero bulk RAM reads, `SM-10`),
/// skipping exactly what upstream excludes (`should_exclude_from_pack`).
pub fn collect_local_dir_for_packing(dir: &Path) -> Result<Vec<(String, PathBuf, u64)>, OpenFaceError> {
    let mut out = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    fn walk(root: &Path, cur: &Path, visited: &mut std::collections::BTreeSet<PathBuf>, out: &mut Vec<(String, PathBuf, u64)>) -> Result<(), OpenFaceError> {
        let canon = fs::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
        if !visited.insert(canon) { return Ok(()); }
        let mut entries: Vec<_> = fs::read_dir(cur).map_err(|e| OpenFaceError::Io(e.to_string()))?
            .collect::<Result<_, _>>().map_err(|e| OpenFaceError::Io(e.to_string()))?;
        entries.sort_by_key(|e| e.file_name());
        for ent in entries {
            let path = ent.path();
            let rel = path.strip_prefix(root).map_err(|e| OpenFaceError::Io(e.to_string()))?
                .to_string_lossy().replace('\\', "/");
            if should_exclude_from_pack(&rel) { continue; }
            let meta = fs::metadata(&path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
            if meta.is_dir() {
                walk(root, &path, visited, out)?;
            } else if meta.is_file() {
                validate_safe_relative_path(&rel).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
                out.push((rel, path, meta.len()));
            }
        }
        Ok(())
    }
    walk(dir, dir, &mut visited, &mut out)?;
    out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{RqbitTransport, TransferMode, TransferSessionSpec};
    use std::net::Ipv4Addr;

    /// Real live OpenFace manifest (`Cactus-Compute/mirage`) with `openface-wave-c` Ed25519 witness attestation.
    const LIVE_MIRAGE_MANIFEST_JSON: &str = r#"{
      "schema_version":"openface.manifest.v1",
      "repo_id":"Cactus-Compute/mirage",
      "repo_type":"model",
      "revision":"3d03cee88c0acbe4e71b94b567ab14e6e55f40c9",
      "upstream_url":"https://huggingface.co/Cactus-Compute/mirage",
      "license":"apache-2.0",
      "tier":1,
      "tags":["cactus-compute","mirage","image-to-text","object-detection","zero-shot-object-detection","image-segmentation","image-classification","zero-shot-image-classification","visual-question-answering","document-question-answering","image-text-to-text","en","de","fr","es","it","nl","pl","license:apache-2.0","region:us"],
      "total_size_bytes":238610263,
      "piece_length":1048576,
      "infohash_v1":"608fdd0b397e864e61fb2699aba99db8471a259b",
      "infohash_v2":"f5bea8f2839d9aa03b69a31381e753f701db1ba854834591a6706717695c6f15",
      "magnet_uri":"magnet:?xt=urn:btmh:1220f5bea8f2839d9aa03b69a31381e753f701db1ba854834591a6706717695c6f15&xt=urn:btih:608fdd0b397e864e61fb2699aba99db8471a259b&dn=Cactus-Compute--mirage%403d03cee88c0a&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&tr=udp%3A%2F%2Fexodus.desync.com%3A6969%2Fannounce&ws=https%3A%2F%2Fopenface.co%2Fws%2Fmodel%2FCactus-Compute%2Fmirage%2F3d03cee88c0acbe4e71b94b567ab14e6e55f40c9%2F&ws=https%3A%2F%2Fhuggingface.co%2FCactus-Compute%2Fmirage%2Fresolve%2F3d03cee88c0acbe4e71b94b567ab14e6e55f40c9%2F",
      "webseeds":["https://openface.co/ws/model/Cactus-Compute/mirage/3d03cee88c0acbe4e71b94b567ab14e6e55f40c9/","https://huggingface.co/Cactus-Compute/mirage/resolve/3d03cee88c0acbe4e71b94b567ab14e6e55f40c9/"],
      "trackers":["udp://tracker.opentrackr.org:1337/announce","udp://open.stealth.si:80/announce","udp://tracker.torrent.eu.org:451/announce","udp://exodus.desync.com:6969/announce"],
      "files":[
        {"path":".gitattributes","size_bytes":1623,"sha256":"eadddf6003f74264435f29690c171b5f489eea51c3eccf0e4e417186dd3108f4","pieces_root":"eadddf6003f74264435f29690c171b5f489eea51c3eccf0e4e417186dd3108f4","format":"gitattributes"},
        {"path":"README.md","size_bytes":1263,"sha256":"9c69381d336583e6b4069663f4028aeee9c0512d5abc6781c63d96ff54554d4f","pieces_root":"9c69381d336583e6b4069663f4028aeee9c0512d5abc6781c63d96ff54554d4f","format":"md"},
        {"path":"assets/overview.png","size_bytes":624400,"sha256":"e679dc7b7dc0f5966d8b035fb5b1fc89f0ac842156dff5e8f18287a06e7dd743","pieces_root":"4352e298db6368311882fdd44b36c2dc3f6dbf9dbffa02fcc88b790edd754673","format":"png"},
        {"path":"config.json","size_bytes":1430,"sha256":"f7a3c37642086f954b1000fe80edb544a153c76fe68fb1b8173ddb97d465e915","pieces_root":"f7a3c37642086f954b1000fe80edb544a153c76fe68fb1b8173ddb97d465e915","format":"json"},
        {"path":"mirage.cact","size_bytes":21611043,"sha256":"4249a0f7515272ff76b9414bec17d7e7daf84b15b66c7fb4f17fce1e66f9f237","pieces_root":"1ff4459176f758067db8f6b665714397f250e14228297c3c8e5bedfce0446f72","format":"cact"},
        {"path":"mirage.safetensors","size_bytes":216370504,"sha256":"6ba97c5c1bef661c9b0c80782135682b38b4312fb33e0b645c93c10604bb16cd","pieces_root":"cff2ab35eb24c1ad63dbbb8c960518f0c528de7c96eb76e5f9d2f4cb53dd9bfd","format":"safetensors"}
      ],
      "security":{"status":"safe","has_pickle_files":false,"notes":"No pickle-based executable weight files detected."},
      "attestations":[{"witness_id":"openface-wave-c","public_key_hex":"1040fc46439a75614f4efeda20008ee3774a859080b1646e64fa0580fd636e71","signature_hex":"9ca08ed80cb58d16439f6c66a8f9485aee36452e9adb0ee9f9eff4f68a8eda7725b9aac83b21ca82e275cce863ba7310aaf382d6254280901376fa728dce2d02","signed_at":"2026-12-11T05:39:01Z"}],
      "created_at":"2026-12-11T05:39:01Z"
    }"#;

    fn catalog_entry(manifest: OpenFaceManifest) -> OpenFaceCatalogEntry {
        OpenFaceCatalogEntry {
            manifest, seeder_count: 3, tracker_seeders: 3, tracker_leechers: 0,
            health: "vulnerable".into(), verified_witnesses: 1, has_torrent_blob: true,
        }
    }

    #[test]
    fn verifies_real_openface_ed25519_witness_signature_and_rejects_tamper() {
        let mut manifest: OpenFaceManifest = serde_json::from_str(LIVE_MIRAGE_MANIFEST_JSON).unwrap();
        let official = approved_openface_witness_keys(DEFAULT_OPENFACE_MIRROR);
        assert_eq!(
            count_openface_witnesses(&manifest, official),
            OpenFaceWitnessCounts { valid_signatures: 1, trusted_witnesses: 1 },
            "must match Go OpenFace CanonicalDigest byte-for-byte"
        );
        let entry = catalog_entry(manifest.clone());
        let audited = audit_openface_entry(DEFAULT_OPENFACE_MIRROR, &entry);
        assert_eq!((audited.valid_signature_count, audited.locally_verified_witnesses), (1, 1));
        assert_eq!(audited.trust_badge, TrustBadge::OpenFaceWitnessAttested);
        assert!(audited.seeding_eligible);
        assert!(audited.pickle_warning_files.is_empty());

        // Tampering any signed field invalidates Ed25519 verification immediately.
        manifest.total_size_bytes += 1;
        assert_eq!(count_openface_witnesses(&manifest, official), OpenFaceWitnessCounts::default());

        // License `other` fails closed for seeding.
        let mut restricted = entry.clone();
        restricted.manifest.license = "other".into();
        let restricted_audit = audit_openface_entry(DEFAULT_OPENFACE_MIRROR, &restricted);
        assert!(!restricted_audit.seeding_eligible);
    }

    #[test]
    fn genuine_witness_is_not_trusted_through_a_non_official_mirror() {
        let manifest: OpenFaceManifest = serde_json::from_str(LIVE_MIRAGE_MANIFEST_JSON).unwrap();
        let audited = audit_openface_entry("https://mirror.example.org", &catalog_entry(manifest));
        assert_eq!((audited.valid_signature_count, audited.locally_verified_witnesses), (1, 0));
        assert_eq!(audited.trust_badge, TrustBadge::UnknownExternalInspectOnly);

        assert_eq!(approved_openface_witness_keys("https://mirror.OpenFace.co/"), OFFICIAL_OPENFACE_WITNESS_KEYS);
        for other in ["http://openface.co", "https://openface.co.example.org", "https://notopenface.co", "openface.co"] {
            assert!(approved_openface_witness_keys(other).is_empty(), "{other}");
        }
    }

    #[test]
    fn signature_by_an_unapproved_key_never_attests() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let key = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap();
        let sign = |mut manifest: OpenFaceManifest| {
            let digest = canonical_openface_manifest_digest(&manifest).unwrap();
            manifest.attestations = vec![OpenFaceAttestation {
                witness_id: "openface-epyc-datasets".into(),
                public_key_hex: hex::encode(key.public_key().as_ref()),
                signature_hex: hex::encode(key.sign(&digest).as_ref()),
                signed_at: manifest.created_at,
            }];
            manifest
        };
        let forged = sign(serde_json::from_str(LIVE_MIRAGE_MANIFEST_JSON).unwrap());
        let audited = audit_openface_entry(DEFAULT_OPENFACE_MIRROR, &catalog_entry(forged.clone()));
        assert_eq!((audited.valid_signature_count, audited.locally_verified_witnesses), (1, 0));
        assert_eq!(audited.trust_badge, TrustBadge::UnknownExternalInspectOnly);

        // A validly signed manifest of an unknown schema version counts nothing at all.
        let other_schema = sign(OpenFaceManifest { schema_version: "openface.manifest.v2".into(), ..forged });
        assert_eq!(count_openface_witnesses(&other_schema, &[]), OpenFaceWitnessCounts::default());
    }

    #[test]
    fn security_audit_statuses_and_python_fields_are_signed_in_upstream_order() {
        let cases: [(&[&str], &str); 4] = [
            (&["config.json", "model.safetensors"], "safe"),
            (&["w.BIN", "a.pt"], "caution_pickle"),
            (&["tok.py", "B.PYC"], "caution_python_code"),
            (&["src/x.pyo", "model.bin", "a.Py"], "caution_pickle_and_code"),
        ];
        let audits = cases.map(|(paths, status)| {
            let audit = OpenFaceSecurityAudit::for_local_paths(paths.iter().copied());
            assert_eq!(audit.status, status);
            assert_eq!(audit.has_pickle_files, !audit.pickle_files.is_empty());
            assert_eq!(audit.has_python_code, !audit.python_files.is_empty());
            audit
        });
        assert_eq!(audits[1].pickle_files, ["a.pt", "w.BIN"]);
        assert_eq!(audits[2].python_files, ["B.PYC", "tok.py"]);

        let both = &audits[3];
        let json = serde_json::to_string(both).unwrap();
        assert_eq!(json, r#"{"status":"caution_pickle_and_code","has_pickle_files":true,"pickle_files":["model.bin"],"has_python_code":true,"python_files":["a.Py","src/x.pyo"],"notes":"Local audit"}"#);
        assert_eq!(&serde_json::from_str::<OpenFaceSecurityAudit>(&json).unwrap(), both);
        assert!(!serde_json::to_string(&audits[1]).unwrap().contains("python"));

        let mut manifest: OpenFaceManifest = serde_json::from_str(LIVE_MIRAGE_MANIFEST_JSON).unwrap();
        manifest.security = both.clone();
        let with_code = canonical_openface_manifest_digest(&manifest).unwrap();
        manifest.security = OpenFaceSecurityAudit { has_python_code: false, python_files: vec![], ..both.clone() };
        assert_ne!(canonical_openface_manifest_digest(&manifest).unwrap(), with_code);
    }

    #[test]
    fn canonical_digest_escapes_like_go_json_marshal() {
        let manifest: OpenFaceManifest = serde_json::from_str(r#"{"schema_version":"openface.manifest.v1","repo_id":"o/m","repo_type":"model","revision":"r","tier":2,"tags":["a<b>&c\u2028d\u2029e\"é"],"summary":"dropped","total_size_bytes":1,"piece_length":16384,"infohash_v1":"1","infohash_v2":"2","magnet_uri":"m","files":[{"path":"a.bin","size_bytes":1,"sha256":"00","pieces_root":"11","format":"bin"}],"security":{"status":"safe","has_pickle_files":false},"created_at":"2026-12-11T05:39:01.5Z"}"#).unwrap();
        let expected = r#"{"schema_version":"openface.manifest.v1","repo_id":"o/m","repo_type":"model","revision":"r","tier":0,"tags":["a\u003cb\u003e\u0026c\u2028d\u2029e\"é"],"total_size_bytes":1,"piece_length":16384,"infohash_v1":"1","infohash_v2":"2","magnet_uri":"m","files":[{"path":"a.bin","size_bytes":1,"sha256":"00","pieces_root":"11","format":"bin"}],"security":{"status":"safe","has_pickle_files":false},"created_at":"2026-12-11T05:39:01Z"}"#;
        assert_eq!(canonical_openface_manifest_digest(&manifest).unwrap(), <[u8; 32]>::from(Sha256::digest(expected.as_bytes())));
    }

    #[test]
    fn packers_pad_only_before_a_later_non_empty_file_and_agree() {
        let a: Vec<u8> = (0..20_000usize).map(|i| (i % 251) as u8 + 1).collect();
        let z: Vec<u8> = (0..5_000usize).map(|i| (i % 13) as u8 + 1).collect();
        let dir = tempfile::tempdir().unwrap();
        let sets = [
            (vec![("a.bin", &a[..]), ("z.empty", &[][..])], 0),
            (vec![("a.bin", &a[..]), ("m.empty", &[][..]), ("z.bin", &z[..])], 1),
        ];
        for (set, pads) in sets {
            let bytes = pack_openface_hybrid_bytes("demo", &set, Some(16_384), &[], &[]).unwrap();
            let parsed = parse_v1_torrent_bytes(&bytes.torrent_bytes).unwrap();
            assert_eq!((parsed.padding_file_count, parsed.real_files().len()), (pads, set.len()));
            let entries: Vec<(String, PathBuf, u64)> = set.iter().map(|(rel, data)| {
                let path = dir.path().join(rel);
                fs::write(&path, data).unwrap();
                (rel.to_string(), path, data.len() as u64)
            }).collect();
            let streamed = pack_openface_hybrid_files("demo", &entries, Some(16_384), &[], &[]).unwrap();
            assert_eq!((streamed.infohash_v1, streamed.infohash_v2), (bytes.infohash_v1, bytes.infohash_v2));
        }
    }

    #[test]
    fn local_dir_collection_excludes_exactly_upstream_paths() {
        let dir = tempfile::tempdir().unwrap();
        let excluded = [
            ".git/HEAD", ".huggingface/x", ".no_exist/x", ".DS_Store", "sub/Thumbs.db", "a.lock", "b.metadata",
            "c.incomplete", "d.tmp", "e.part", "f.openface.torrent", "sub/openface.manifest.v1.json",
        ];
        let kept = ["config.json", "model.safetensors", "modeltorrent.json", "notes.DS_Store", "sub/.git/config", "sub/w.bin"];
        for rel in excluded.iter().chain(&kept) {
            let path = dir.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, rel).unwrap();
        }
        let collected: Vec<String> = collect_local_dir_for_packing(dir.path()).unwrap().into_iter().map(|(rel, _, _)| rel).collect();
        assert_eq!(collected, kept);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hybrid_openface_packer_interops_with_librqbit_zero_upload_and_no_pad_files_on_disk() {
        let cfg = br#"{"architectures":["Qwen3ForCausalLM"]}"#.to_vec();
        let weights: Vec<u8> = (0..40_000usize).map(|i| ((i * 31) % 251) as u8).collect();
        let lic = b"Apache-2.0".to_vec();
        let packed = pack_openface_hybrid_bytes(
            "org--demo-qwen@111111111111",
            &[("config.json", &cfg), ("LICENSE", &lic), ("model.gguf", &weights)],
            Some(16_384),
            &[],
            &[],
        ).unwrap();
        let parsed = parse_v1_torrent_bytes(&packed.torrent_bytes).unwrap();
        assert!(parsed.is_hybrid_v2);
        assert_eq!(parsed.infohash_v1, packed.infohash_v1);
        assert_eq!(parsed.infohash_v2.as_deref(), Some(packed.infohash_v2.as_str()));
        assert!(parsed.padding_file_count >= 2, "BEP-47 padding files must align non-final files");
        assert_eq!(parsed.real_files().len(), 3);
        assert_eq!(parsed.total_length, (cfg.len() + lic.len() + weights.len()) as u64);

        // Live loopback transfer through librqbit 9.1.0 with disable_upload=true proves real hybrid interop!
        let seed_dir = tempfile::tempdir().unwrap();
        fs::write(seed_dir.path().join("config.json"), &cfg).unwrap();
        fs::write(seed_dir.path().join("LICENSE"), &lic).unwrap();
        fs::write(seed_dir.path().join("model.gguf"), &weights).unwrap();
        let seeder = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::ReadOnlySeed, torrent_bytes: packed.torrent_bytes.clone(),
            target_dir: seed_dir.path().to_path_buf(), initial_peers: vec![], approved_trackers: vec![],
            allow_dht: false, upload_limit_bps: None, download_limit_bps: None,
            seed_listen_addr: Some((Ipv4Addr::LOCALHOST, 0).into()), allow_loopback_peers_for_test: true,
        }).await.unwrap();
        for _ in 0..80 { if seeder.stats().finished { break; } tokio::time::sleep(Duration::from_millis(50)).await; }
        let dl_dir = tempfile::tempdir().unwrap();
        let dl = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::DownloadNoUpload, torrent_bytes: packed.torrent_bytes.clone(),
            target_dir: dl_dir.path().to_path_buf(), initial_peers: vec![seeder.listen_addr().unwrap()],
            approved_trackers: vec![], allow_dht: false, upload_limit_bps: None, download_limit_bps: None,
            seed_listen_addr: None, allow_loopback_peers_for_test: true,
        }).await.unwrap();
        let stats = dl.wait_until_completed(Duration::from_secs(20)).await.unwrap();
        assert!(stats.finished && stats.uploaded_bytes == 0);
        assert_eq!(fs::read(dl_dir.path().join("model.gguf")).unwrap(), weights);
        assert_eq!(fs::read(dl_dir.path().join("config.json")).unwrap(), cfg);
        assert!(!dl_dir.path().join(".pad").exists(), "BEP-47 .pad directory must never materialize on disk");
        dl.stop().await;
        seeder.stop().await;
    }
}
