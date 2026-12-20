//! OpenFace (`openface-ai/openface`, MIT) protocol interoperability, catalog mirror client,
//! Go-compatible Ed25519 multi-witness verification, and deterministic BEP-52 Hybrid v1+v2
//! canonical packing (`CANONICAL_PACKING.md` v1) unified with ModelTorrent & Cloak contracts.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use cloak_core::{
    ModelFileSpec, ModelTransferSource, SafePinnedDnsResolver, SecurityProfile,
    check_model_transfer_allowed, is_always_blocked_metadata_host, is_non_public_ip,
};
pub use cloak_core::{
    is_auxiliary_gguf_path, is_mmproj_gguf_path, is_runnable_gguf_weight_path,
};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::bencode::{
    ParsedTorrentV1, compare_canonical_paths, enc_bytes as benc_bytes, enc_int as benc_int,
    parse_v1_torrent_bytes, sha1_hex, validate_safe_relative_path,
};
use crate::contracts::{
    ArtifactContentV1, ArtifactFilePin, ArtifactSourcePin, DiscoveryPolicy, ModelTorrentCompatFile,
    ModelTorrentCompatManifest, OriginPolicy, RedistributionRightsDecision, RedistributionScope,
    RuntimeGroupSpec, TorrentPathMappingEntry, TransportBindingV1, TrustBadge, audit_pickle_paths,
    is_permissive_spdx_for_seeding, validate_binding_against_torrent,
};

pub const DEFAULT_OPENFACE_MIRROR: &str = "https://openface.co";
pub const OPENFACE_TOR_ONION_HOST: &str = "khhesi4kbuidv7rxsrvxhzfltwpfycnfhqu6ss2tlml347o7xlu5krid.onion";
pub const OPENFACE_TOR_ONION_MIRROR: &str = "http://khhesi4kbuidv7rxsrvxhzfltwpfycnfhqu6ss2tlml347o7xlu5krid.onion";
pub const OPENFACE_HTTPS_MIRRORS: &[&str] = &[
    "https://openface.co",
    "https://openface.fi",
    "https://openface.cx",
    "https://us.mirror.openface.co",
    "https://nl.mirror.openface.co",
    "https://se.mirror.openface.co",
];
pub const OPENFACE_SCHEMA_VERSION: &str = "openface.manifest.v1";
pub const PACKING_VERSION_V1_0: &str = "1.0";
pub const PACKING_VERSION_V1_1: &str = "1.1";
pub const MAX_PACKING_PIECE_LENGTH: u64 = 256 * 1024 * 1024;
pub const OPENFACE_DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.openface.co:6969/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://open.demonii.com:1337/announce",
];
pub const MAX_OPENFACE_ATTESTATIONS: usize = 32;
const BEP52_BLOCK_SIZE: usize = 16_384;

/// Canonical packing profile (`CANONICAL_PACKING.md` v1.1 & legacy OpenFace Spec v1.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PackingProfile {
    #[serde(rename = "1.0")]
    V1_0,
    #[default]
    #[serde(rename = "1.1")]
    V1_1,
}

impl PackingProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V1_0 => PACKING_VERSION_V1_0,
            Self::V1_1 => PACKING_VERSION_V1_1,
        }
    }

    /// Parses a user-supplied packing profile (`""`/`"1"`/`"1.0"`/`"v1.0"` -> `V1_0`,
    /// `"1.1"`/`"v1.1"` -> `V1_1`), matching upstream `torrentpack.NormalizePackProfile`.
    pub fn parse(raw: &str) -> Result<Self, OpenFaceError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "1" | "1.0" | "v1" | "v1.0" => Ok(Self::V1_0),
            "1.1" | "v1.1" => Ok(Self::V1_1),
            other => Err(OpenFaceError::InvalidPayload(format!(
                "unsupported packing profile '{other}' (expected '1.0' or '1.1')"
            ))),
        }
    }

    /// Strictly parses an exact canonical manifest `packing_version` (`""`, `"1.0"`, or `"1.1"`).
    pub fn from_manifest_version(raw: &str) -> Result<Self, OpenFaceError> {
        match raw {
            "" | PACKING_VERSION_V1_0 => Ok(Self::V1_0),
            PACKING_VERSION_V1_1 => Ok(Self::V1_1),
            other => Err(OpenFaceError::InvalidPayload(format!(
                "non-canonical manifest packing_version '{other}' (expected '', '1.0', or '1.1')"
            ))),
        }
    }
}

/// Returns true iff `raw` is an exact canonical manifest `packing_version` (`""`, `"1.0"`, `"1.1"`).
pub fn is_canonical_manifest_packing_version(raw: &str) -> bool {
    raw.is_empty() || raw == PACKING_VERSION_V1_0 || raw == PACKING_VERSION_V1_1
}

pub(crate) fn is_official_openface_https_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    matches!(h.as_str(), "openface.co" | "openface.fi" | "openface.cx")
        || h.ends_with(".openface.co")
        || h.ends_with(".openface.fi")
        || h.ends_with(".openface.cx")
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_v2_hex: Option<String>,
    pub signed_at: DateTime<Utc>,
}

/// Exact OpenFace Manifest v1 struct preserving Go `pkg/manifest/manifest.go` field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFaceManifest {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub packing_version: String,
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
    #[serde(default)]
    pub has_python_code: bool,
    #[serde(default)]
    pub python_warning_files: Vec<String>,
    #[serde(default)]
    pub verified_witness_labels: Vec<String>,
    #[serde(default)]
    pub is_official_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typosquat_of: Option<String>,
    pub seeding_eligible: bool,
    pub seeding_denial_reason: Option<String>,
    pub summary: String,
    pub torrent_url: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub packing_version: String,
    #[serde(default)]
    pub runnable_weight_count: usize,
    #[serde(default)]
    pub auxiliary_gguf_filtered_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceBrowseQuery {
    #[serde(default)] pub mirror_url: Option<String>,
    #[serde(default)] pub query: String,
    #[serde(default)] pub repo_type: Option<String>,
    #[serde(default)] pub category: Option<String>,
    #[serde(default)] pub health: Option<String>,
    #[serde(default)] pub sort_by: Option<String>,
    #[serde(default)] pub limit: Option<u32>,
    #[serde(default)] pub offset: Option<u32>,
    #[serde(default)] pub max_size_bytes: Option<u64>,
    #[serde(default)] pub safe_only: bool,
    #[serde(default)] pub official_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceBrowseResponse {
    pub mirror_url: String,
    pub stats: Option<OpenFaceStats>,
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    #[serde(default)]
    pub has_more: bool,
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
    /// Optional 0-based `librqbit` file indices when selective `--include` quant filtering is active.
    pub selected_file_indices: Option<Vec<usize>>,
}

/// Validates a Tor v3 onion hostname (exact 56-character lowercase RFC 4648 base32 label + `.onion`).
pub fn is_valid_tor_v3_onion_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    let Some(label) = lower.strip_suffix(".onion") else {
        return false;
    };
    label.len() == 56 && label.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'))
}

/// Returns true if `raw` parses as a URL whose host is a valid Tor v3 `.onion` address.
pub fn mirror_url_is_tor_onion(raw: Option<&str>) -> bool {
    raw.and_then(|s| Url::parse(s.trim()).ok())
        .and_then(|u| u.host_str().map(is_valid_tor_v3_onion_host))
        .unwrap_or(false)
}

/// Returns true when an IPv4 address is non-public (delegates to hardened `cloak_core::is_non_public_ip`).
fn is_non_public_ipv4(ip: std::net::Ipv4Addr) -> bool {
    is_non_public_ip(IpAddr::V4(ip))
}

/// Returns true when an IPv6 address is non-public (delegates to hardened `cloak_core::is_non_public_ip`).
fn is_non_public_ipv6(ip: std::net::Ipv6Addr) -> bool {
    is_non_public_ip(IpAddr::V6(ip))
}

/// Shared SSRF-hardened validator for control-plane mirror / API base URLs.
/// - Permits public `https://` hosts (rejecting private/loopback/link-local/CGNAT/ULA/IPv4-mapped IPs
///   and `.local`/`.internal`/`localhost.` domains).
/// - Permits clearnet loopback `http://127.0.0.1` / `http://[::1]` / `http://localhost` ONLY when
///   `tor_routed == false` (local dev/tests).
/// - Permits `http://<56-char-v3>.onion` ONLY when `allow_onion && tor_routed`.
pub(crate) fn validate_control_plane_base_url(
    raw: Option<&str>,
    default_url: &str,
    tor_routed: bool,
    allow_onion: bool,
    label: &str,
) -> Result<String, OpenFaceError> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(default_url);
    let parsed = Url::parse(trimmed).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    if parsed.username() != "" || parsed.password().is_some() {
        return Err(OpenFaceError::InvalidMirror(format!("credentials in {label} URL are forbidden")));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(OpenFaceError::InvalidMirror(format!(
            "Use the {label} base URL without a query or fragment."
        )));
    }
    let scheme = parsed.scheme();
    match parsed.host() {
        Some(url::Host::Ipv4(v4)) => {
            if v4.is_loopback() {
                if scheme == "http" && !tor_routed {
                    // Permitted only for clearnet local loopback dev/tests.
                } else {
                    return Err(OpenFaceError::InvalidMirror(format!(
                        "{label} loopback URLs are forbidden over https:// or Tor"
                    )));
                }
            } else if is_non_public_ipv4(v4) {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} URL must not target a private, link-local, CGNAT, or reserved IP ({v4})"
                )));
            } else if scheme != "https" {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} must use https:// (got '{scheme}://')"
                )));
            }
        }
        Some(url::Host::Ipv6(v6)) => {
            if v6.is_loopback() {
                if scheme == "http" && !tor_routed {
                    // Permitted only for clearnet local loopback dev/tests.
                } else {
                    return Err(OpenFaceError::InvalidMirror(format!(
                        "{label} loopback URLs are forbidden over https:// or Tor"
                    )));
                }
            } else if is_non_public_ipv6(v6) {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} URL must not target a private, link-local, ULA, or IPv4-mapped non-public IPv6 address"
                )));
            } else if scheme != "https" {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} must use https:// (got '{scheme}://')"
                )));
            }
        }
        Some(url::Host::Domain(dom)) => {
            let bare = dom.trim_end_matches('.').to_ascii_lowercase();
            if is_always_blocked_metadata_host(&bare) {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} URL must not target cloud metadata host '{dom}'"
                )));
            }
            if bare == "localhost" || bare.ends_with(".localhost") {
                if scheme == "http" && !tor_routed && dom.eq_ignore_ascii_case("localhost") {
                    // Permitted only for clearnet local loopback dev/tests.
                } else {
                    return Err(OpenFaceError::InvalidMirror(format!(
                        "{label} localhost URLs are forbidden over https://, trailing-dot hosts, or Tor"
                    )));
                }
            } else if bare.ends_with(".local")
                || bare.ends_with(".internal")
                || bare.ends_with(".lan")
                || bare.ends_with(".home.arpa")
                || !bare.contains('.')
            {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} URL must not target local or single-label host '{dom}'"
                )));
            } else if bare.ends_with(".onion") {
                if !allow_onion {
                    return Err(OpenFaceError::InvalidMirror(format!(
                        "{label} does not support .onion base URLs"
                    )));
                }
                if scheme != "http" || dom.ends_with('.') || !is_valid_tor_v3_onion_host(&bare) {
                    return Err(OpenFaceError::InvalidMirror(
                        "Invalid Tor v3 .onion mirror URL (expected http://<56-char-base32>.onion).".into(),
                    ));
                }
                if !tor_routed {
                    return Err(OpenFaceError::InvalidMirror(
                        "Tor .onion mirrors require Cloak Tor routing (socks5h://) with zero clearnet fallback.".into(),
                    ));
                }
            } else if scheme != "https" {
                return Err(OpenFaceError::InvalidMirror(format!(
                    "{label} must use https:// (got '{scheme}://')"
                )));
            }
        }
        None => return Err(OpenFaceError::InvalidMirror("missing host".into())),
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

/// Validates an OpenFace mirror URL. Clearnet calls permit public `https://` and loopback `http://`;
/// `http://<56-char-v3>.onion` is permitted ONLY when `tor_routed == true` (fail-closed otherwise).
pub fn validate_openface_mirror_url_with_tor(raw: Option<&str>, tor_routed: bool) -> Result<String, OpenFaceError> {
    validate_control_plane_base_url(raw, DEFAULT_OPENFACE_MIRROR, tor_routed, true, "OpenFace mirror")
}

/// Validates that an OpenFace mirror URL uses `https://` (or loopback `http://127.0.0.1` / `localhost` for local mirrors/tests).
pub fn validate_openface_mirror_url(raw: Option<&str>) -> Result<String, OpenFaceError> {
    validate_openface_mirror_url_with_tor(raw, false)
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
        #[serde(skip_serializing_if = "str::is_empty")]
        packing_version: &'a str,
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
        packing_version: &manifest.packing_version,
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

/// Exact 8 Edwards25519 torsion points in `E[8]` plus the 2 non-canonical `x = 0` sign-bit
/// encodings (`GHSA-fcjf-85w2-g7qf`, upstream `pkg/manifest/manifest.go`).
const SMALL_ORDER_ED25519_POINTS: [[u8; 32]; 10] = [
    [0x01,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0x00],
    [0x01,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0x80],
    [0xec,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0x7f],
    [0xec,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff],
    [0x00,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0x00],
    [0x00,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0x80],
    [0xc7,0x17,0x6a,0x70,0x3d,0x4d,0xd8,0x4f,0xba,0x3c,0x0b,0x76,0x0d,0x10,0x67,0x0f,0x2a,0x20,0x53,0xfa,0x2c,0x39,0xcc,0xc6,0x4e,0xc7,0xfd,0x77,0x92,0xac,0x03,0x7a],
    [0xc7,0x17,0x6a,0x70,0x3d,0x4d,0xd8,0x4f,0xba,0x3c,0x0b,0x76,0x0d,0x10,0x67,0x0f,0x2a,0x20,0x53,0xfa,0x2c,0x39,0xcc,0xc6,0x4e,0xc7,0xfd,0x77,0x92,0xac,0x03,0xfa],
    [0x26,0xe8,0x95,0x8f,0xc2,0xb2,0x27,0xb0,0x45,0xc3,0xf4,0x89,0xf2,0xef,0x98,0xf0,0xd5,0xdf,0xac,0x05,0xd3,0xc6,0x33,0x39,0xb1,0x38,0x02,0x88,0x6d,0x53,0xfc,0x05],
    [0x26,0xe8,0x95,0x8f,0xc2,0xb2,0x27,0xb0,0x45,0xc3,0xf4,0x89,0xf2,0xef,0x98,0xf0,0xd5,0xdf,0xac,0x05,0xd3,0xc6,0x33,0x39,0xb1,0x38,0x02,0x88,0x6d,0x53,0xfc,0x85],
];

/// Checks canonical Edwards25519 encoding (`y < 2^255 - 19`) and rejects all 8 small-order points.
pub fn is_canonical_ed25519_point(pt: &[u8]) -> bool {
    if pt.len() != 32 { return false; }
    let y_ge_p = (pt[31] & 0x7f) == 0x7f && pt[1..31].iter().all(|&b| b == 0xff) && pt[0] >= 0xed;
    !y_ge_p && !SMALL_ORDER_ED25519_POINTS.iter().any(|bad| bad.as_slice() == pt)
}

/// Decodes a 64-char hex Ed25519 public key rejecting non-canonical, torsion, and retired zero-seed keys.
pub fn parse_canonical_ed25519_pubkey(hex_str: &str) -> Option<[u8; 32]> {
    let s = hex_str.trim();
    if s.len() != 64 { return None; }
    let raw = hex::decode(s).ok()?;
    let pt: [u8; 32] = raw.try_into().ok()?;
    if !is_canonical_ed25519_point(&pt) || pt == cloak_core::RETIRED_ZERO_SEED_PUBKEY_ED25519 { return None; }
    Some(pt)
}

fn verify_openface_attestation_with_digest(att: &OpenFaceAttestation, digest: &[u8; 32]) -> bool {
    let Some(pub_bytes) = parse_canonical_ed25519_pubkey(&att.public_key_hex) else { return false; };
    let Ok(sig_bytes) = hex::decode(att.signature_hex.trim()) else { return false; };
    if sig_bytes.len() != 64 || !is_canonical_ed25519_point(&sig_bytes[..32]) { return false; }
    let verifier = UnparsedPublicKey::new(&ED25519, &pub_bytes);
    if verifier.verify(digest, &sig_bytes).is_err() { return false; }
    if let Some(v2_hex) = att.signature_v2_hex.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(sig_v2) = hex::decode(v2_hex) else { return false; };
        if sig_v2.len() != 64 || !is_canonical_ed25519_point(&sig_v2[..32]) { return false; }
        if att.witness_id.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) || att.signed_at.timestamp() <= 0 { return false; }
        let ts = DateTime::<Utc>::from_timestamp(att.signed_at.timestamp(), 0)
            .unwrap_or(att.signed_at)
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let msg_v2 = format!("openface-witness-v2\n{}\n{ts}\n{}", att.witness_id, hex::encode(digest));
        if verifier.verify(msg_v2.as_bytes(), &sig_v2).is_err() { return false; }
    }
    true
}

/// Cryptographically verifies a single Ed25519 OpenFace witness attestation (v1 + optional v2 label binding).
pub fn verify_openface_attestation(manifest: &OpenFaceManifest, att: &OpenFaceAttestation) -> bool {
    canonical_openface_manifest_digest(manifest).is_ok_and(|digest| verify_openface_attestation_with_digest(att, &digest))
}

/// Upstream `DefaultTrustedWitnessKeys` (`pkg/manifest/witness.go`, openface-ai/openface @ v0.3.7).
pub const OFFICIAL_OPENFACE_WITNESS_KEYS: &[&str] = &[
    "1040fc46439a75614f4efeda20008ee3774a859080b1646e64fa0580fd636e71", // openface-epyc-datasets
    "61c4c7ba48d414f6a3b191271d2e08e8ab2bfb9a7b22bc3e12c047838c0c0837", // openface-witness-1
];

fn pinned_witness_name(pk_hex: &str) -> Option<&'static str> {
    match pk_hex {
        "1040fc46439a75614f4efeda20008ee3774a859080b1646e64fa0580fd636e71" => Some("openface-epyc-datasets"),
        "61c4c7ba48d414f6a3b191271d2e08e8ab2bfb9a7b22bc3e12c047838c0c0837" => Some("openface-witness-1"),
        _ => None,
    }
}

/// Spoof-resistant human label matching upstream `DisplayWitnessLabel` (`pkg/manifest/witness.go:37-56`).
pub fn display_witness_label(att: &OpenFaceAttestation) -> String {
    let Some(pk) = parse_canonical_ed25519_pubkey(&att.public_key_hex) else { return "invalid-key".into(); };
    let pk_hex = hex::encode(pk);
    let has_v2 = att.signature_v2_hex.as_deref().is_some_and(|s| !s.trim().is_empty());
    if has_v2 {
        let id = att.witness_id.trim();
        if !id.is_empty() { return id.to_string(); }
        if let Some(pinned) = pinned_witness_name(&pk_hex) { return pinned.into(); }
        return format!("key:{}", &pk_hex[..12]);
    }
    if let Some(pinned) = pinned_witness_name(&pk_hex) { return pinned.into(); }
    format!("key:{} (unverified v1 label)", &pk_hex[..12])
}

/// Returns true if `manifest` exceeds `MAX_OPENFACE_ATTESTATIONS` or carries any invalid attestation.
pub fn has_invalid_attestation(manifest: &OpenFaceManifest) -> bool {
    if manifest.attestations.is_empty() { return false; }
    if manifest.attestations.len() > MAX_OPENFACE_ATTESTATIONS { return true; }
    let Ok(digest) = canonical_openface_manifest_digest(manifest) else { return true; };
    manifest.attestations.iter().any(|att| !verify_openface_attestation_with_digest(att, &digest))
}

/// Witness keys approved for `mirror_url`: pins official OpenFace Ed25519 keys for `https://*.openface.co`
/// and for the official EU Tor v3 `.onion` host ONLY when routed through Cloak Tor (`tor_routed == true`).
pub fn approved_openface_witness_keys_for_transport(mirror_url: &str, tor_routed: bool) -> &'static [&'static str] {
    let official = Url::parse(mirror_url.trim()).is_ok_and(|u| {
        let Some(host) = u.host_str() else {
            return false;
        };
        let host = host.to_ascii_lowercase();
        let https_official = u.scheme() == "https" && is_official_openface_https_host(&host);
        let onion_official = tor_routed && u.scheme() == "http" && host == OPENFACE_TOR_ONION_HOST;
        https_official || onion_official
    });
    if official { OFFICIAL_OPENFACE_WITNESS_KEYS } else { &[] }
}

/// Witness keys approved for `mirror_url` on clearnet HTTPS (`openface.co` or a subdomain).
pub fn approved_openface_witness_keys(mirror_url: &str) -> &'static [&'static str] {
    approved_openface_witness_keys_for_transport(mirror_url, false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenFaceWitnessCounts {
    /// Unique canonical keys whose Ed25519 signature over the canonical digest verified.
    pub valid_signatures: usize,
    /// Those of `valid_signatures` whose key is an approved witness.
    pub trusted_witnesses: usize,
}

/// Counts unique canonical valid signers over `manifest` and how many are in `approved_keys`.
/// Fails closed on unknown schema versions, >32 attestations, or any invalid attestation.
pub fn count_openface_witnesses(manifest: &OpenFaceManifest, approved_keys: &[&str]) -> OpenFaceWitnessCounts {
    if manifest.schema_version != OPENFACE_SCHEMA_VERSION || manifest.attestations.is_empty() || has_invalid_attestation(manifest) {
        return OpenFaceWitnessCounts::default();
    }
    let approved: BTreeSet<[u8; 32]> = approved_keys.iter().filter_map(|k| parse_canonical_ed25519_pubkey(k)).collect();
    let mut valid = BTreeSet::new();
    for att in manifest.attestations.iter().take(MAX_OPENFACE_ATTESTATIONS) {
        if let Some(pk) = parse_canonical_ed25519_pubkey(&att.public_key_hex) {
            valid.insert(pk);
        }
    }
    let trusted_witnesses = valid.iter().filter(|pk| approved.contains(*pk)).count();
    OpenFaceWitnessCounts { valid_signatures: valid.len(), trusted_witnesses }
}

pub fn audit_openface_entry(mirror_url: &str, entry: &OpenFaceCatalogEntry) -> OpenFaceAuditedItem {
    audit_openface_entry_for_transport(mirror_url, entry, false)
}

pub fn audit_openface_entry_for_transport(
    mirror_url: &str,
    entry: &OpenFaceCatalogEntry,
    tor_routed: bool,
) -> OpenFaceAuditedItem {
    let m = &entry.manifest;
    let approved = approved_openface_witness_keys_for_transport(mirror_url, tor_routed);
    let witnesses = count_openface_witnesses(m, approved);
    let approved_set: BTreeSet<[u8; 32]> = approved.iter().filter_map(|k| parse_canonical_ed25519_pubkey(k)).collect();
    let mut seen_labels = BTreeSet::new();
    let verified_witness_labels: Vec<String> = if witnesses.trusted_witnesses > 0 {
        m.attestations.iter().filter_map(|att| {
            let pk = parse_canonical_ed25519_pubkey(&att.public_key_hex)?;
            (approved_set.contains(&pk) && seen_labels.insert(pk)).then(|| display_witness_label(att))
        }).collect()
    } else {
        Vec::new()
    };
    let scanned = OpenFaceSecurityAudit::for_local_paths(m.files.iter().map(|f| f.path.as_str()));
    let pickle_warning_files = scanned.pickle_files;
    let python_warning_files = if !scanned.python_files.is_empty() { scanned.python_files } else { m.security.python_files.clone() };
    let has_python_code = scanned.has_python_code || m.security.has_python_code || !python_warning_files.is_empty();
    let raw_lic = m.license.trim();
    let license = (!raw_lic.is_empty()).then(|| raw_lic.to_string());
    let (seeding_eligible, seeding_denial_reason) = if !entry.has_torrent_blob {
        (false, Some("No canonical .torrent blob indexed yet".into()))
    } else if raw_lic.is_empty() || !is_permissive_spdx_for_seeding(raw_lic) {
        (false, Some(format!("License '{}' is not in Cloak's permissive redistribution SPDX allowlist (download-only)", if raw_lic.is_empty() { "missing" } else { raw_lic })))
    } else {
        (true, None)
    };
    let mut auxiliary_gguf_filtered_count = 0usize;
    let mut runnable_weight_count = 0usize;
    for f in &m.files {
        let lower = f.path.to_ascii_lowercase();
        if is_auxiliary_gguf_path(&f.path) {
            auxiliary_gguf_filtered_count = auxiliary_gguf_filtered_count.saturating_add(1);
        } else if is_runnable_gguf_weight_path(&f.path)
            || lower.ends_with(".safetensors")
            || lower.ends_with(".onnx")
            || lower.ends_with(".mlx")
        {
            runnable_weight_count = runnable_weight_count.saturating_add(1);
        }
    }
    let packing_version = PackingProfile::from_manifest_version(&m.packing_version)
        .unwrap_or(PackingProfile::V1_0)
        .as_str()
        .to_string();
    let mut fmts: Vec<String> = m.files.iter()
        .filter(|f| !is_auxiliary_gguf_path(&f.path))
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
        has_python_code,
        python_warning_files,
        verified_witness_labels,
        is_official_org: crate::orgs::is_official_org(&m.repo_id),
        typosquat_of: crate::orgs::typosquat_target(&m.repo_id),
        seeding_eligible,
        seeding_denial_reason,
        summary: m.summary.clone(),
        torrent_url,
        tags: m.tags.clone(),
        category: classify_repo_category(&m.repo_type, &m.repo_id, &m.summary, &m.tags).into(),
        created_at: m.created_at.to_rfc3339_opts(SecondsFormat::Secs, true),
        packing_version,
        runnable_weight_count,
        auxiliary_gguf_filtered_count,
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
    fn fingerprint_for_transport(&self, tor_routed: bool) -> String {
        // A selection identifies a choice, never permission to transfer or a trust decision.
        let mut hash = Sha256::new();
        hash.update(b"openface-snapshot/v1\0");
        hash.update(self.trust_policy_version.as_bytes());
        hash.update([u8::from(self.archive_only)]);
        hash.update(self.mirror_url.as_bytes());
        hash.update([0]);
        for key in approved_openface_witness_keys_for_transport(&self.mirror_url, tor_routed) {
            hash.update(key);
        }
        hash.update(self.manifest_sha256.as_bytes());
        hex::encode(hash.finalize())
    }

    fn lookup_url_for_transport(&self, tor_routed: bool) -> Result<Url, OpenFaceError> {
        let mirror = validate_openface_mirror_url_with_tor(Some(&self.mirror_url), tor_routed)?;
        let mut parts = self.repo_id.split('/');
        if self.mirror_url != mirror || self.id != self.fingerprint_for_transport(tor_routed)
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

fn download_issue(
    entry: &OpenFaceCatalogEntry,
    selection: &OpenFaceSelection,
    count: Option<usize>,
    tor_routed: bool,
) -> Option<&'static str> {
    let m = &entry.manifest;
    let hex = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    if m.schema_version != OPENFACE_SCHEMA_VERSION
        || !is_canonical_manifest_packing_version(&m.packing_version)
        || selection.lookup_url_for_transport(tor_routed).is_err()
    {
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
    let valid_piece_len = m.piece_length >= BEP52_BLOCK_SIZE as u64
        && m.piece_length <= MAX_PACKING_PIECE_LENGTH
        && m.piece_length.is_power_of_two();
    if !entry.has_torrent_blob || !valid_piece_len || !hex(&m.infohash_v1, 40) || !hex(&m.infohash_v2, 64) {
        return Some("Choose a listing with complete torrent metadata.");
    }
    None
}

pub(crate) struct Listing<'a> {
    pub(crate) entry: OpenFaceCatalogEntry,
    pub(crate) selection: OpenFaceSelection,
    pub(crate) download_issue: Option<&'static str>,
    pub(crate) manifest: &'a RawValue,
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
pub(crate) fn read_listing_for_transport<'a>(
    mirror: &str,
    raw: &'a [u8],
    tor_routed: bool,
) -> Result<Listing<'a>, OpenFaceError> {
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
        archive_only: true, trust_policy_version: "openface-witness-v2".into(),
    };
    selection.id = selection.fingerprint_for_transport(tor_routed);
    let issue = download_issue(&entry, &selection, envelope.file_count, tor_routed);
    if m.files.is_empty() { entry.manifest.attestations.clear(); }
    Ok(Listing { entry, selection, download_issue: issue, manifest: envelope.manifest })
}

pub(crate) const MAX_OPENFACE_JSON_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_OPENFACE_TORRENT_BYTES: usize = crate::bencode::MAX_METAINFO_BYTES;

/// Shared policy and Tor transport context for catalog/snapshot/Spotlight control-plane calls.
#[derive(Debug, Clone, Copy)]
pub struct ControlPlaneContext<'a> {
    pub tor_socks_proxy: Option<&'a str>,
    pub via_tor: bool,
    pub profile: SecurityProfile,
    pub offline_session_enforced: bool,
}

/// Enforces Cloak's control-plane privacy split:
/// - `OfflineSession` blocks all network requests (local snapshot search remains usable).
/// - Tor-routed control-plane catalog/snapshot queries are allowed under `AnonCloud` and
///   `PrivateCloud` (strictly via Cloak's `TorSocksResolver` `socks5h://`, zero clearnet fallback),
///   and REJECTED under `LocalOnly` (where Tor is disabled and flagged as `.localOnlyLeak`).
/// - Clearnet HTTPS catalog queries follow `ModelTransferSource::HttpsProvisioning` (allowed only in
///   `PrivateCloud`, blocked in `LocalOnly` zero-egress and `AnonCloud` Tor-only).
pub fn check_control_plane_policy(
    profile: SecurityProfile,
    offline_session_enforced: bool,
    via_tor: bool,
    label: &str,
) -> Result<(), OpenFaceError> {
    if offline_session_enforced {
        return Err(OpenFaceError::PolicyDenied(format!(
            "{label} is blocked while Strict Offline Session is enabled."
        )));
    }
    if via_tor {
        if matches!(profile, SecurityProfile::LocalOnly) {
            return Err(OpenFaceError::PolicyDenied(format!(
                "{label} over Tor is blocked in Local-Only mode. Switch to Anon Net or All Modes to use Tor."
            )));
        }
        return Ok(());
    }
    check_model_transfer_allowed(profile, offline_session_enforced, ModelTransferSource::HttpsProvisioning, label)
        .map_err(OpenFaceError::PolicyDenied)
}

/// Owns a control-plane `reqwest::Client` alongside its `TorSocksResolver` so any
/// macOS/Linux loopback-to-Unix `UnixTorBridge` stays alive for the lifetime of the requests.
/// Direct clearnet calls resolve DNS and pin validated public IPs on every connection
/// (`TorSocksResolver::build_pinned_http_client_for_url` + `SafePinnedDnsResolver`).
pub(crate) struct ControlPlaneClient {
    client: reqwest::Client,
    via_tor: bool,
    timeout: Duration,
    _tor_resolver: Option<cloak_core::TorSocksResolver>,
}

impl ControlPlaneClient {
    async fn pinned_client_for_url(&self, url: &Url) -> Result<reqwest::Client, OpenFaceError> {
        if self.via_tor {
            return Ok(self.client.clone());
        }
        let allow_loopback = url.scheme() == "http"
            && url
                .host_str()
                .is_some_and(cloak_core::is_explicit_loopback_host);
        let resolver = cloak_core::TorSocksResolver::new(None);
        resolver
            .build_pinned_http_client_for_url(
                url,
                cloak_core::PinnedHttpClientOptions {
                    via_tor: false,
                    allow_explicit_loopback: allow_loopback,
                    timeout: self.timeout,
                    user_agent: Some("RegentsCloak-Swarm/0.12"),
                    missing_tor_msg: "Tor proxy unavailable",
                },
                OpenFaceError::PolicyDenied,
                OpenFaceError::InvalidMirror,
            )
            .await
    }

    pub(crate) async fn get_pinned(
        &self,
        url: &Url,
        headers: &[(&str, &str)],
    ) -> Result<reqwest::Response, OpenFaceError> {
        let client = self.pinned_client_for_url(url).await?;
        let mut req = client.get(url.clone());
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        req.send()
            .await
            .map_err(|e| OpenFaceError::Network(e.to_string()))
    }

    pub(crate) async fn post_json_pinned<T: Serialize + ?Sized>(
        &self,
        url: &Url,
        body: &T,
    ) -> Result<reqwest::Response, OpenFaceError> {
        let client = self.pinned_client_for_url(url).await?;
        client
            .post(url.clone())
            .json(body)
            .send()
            .await
            .map_err(|e| OpenFaceError::Network(e.to_string()))
    }
}

fn pooled_direct_control_plane_client() -> Result<reqwest::Client, OpenFaceError> {
    static DIRECT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    let res = DIRECT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(45))
            .dns_resolver(Arc::new(SafePinnedDnsResolver::new(true)))
            .user_agent("RegentsCloak-Swarm/0.12")
            .build()
            .map_err(|e| e.to_string())
    });
    res.as_ref().cloned().map_err(|e| OpenFaceError::Network(e.clone()))
}

/// Builds a no-redirect, post-DNS IP-pinned HTTP client for catalog/snapshot control-plane requests:
/// - Direct clearnet calls pin validated public `SocketAddr`s per URL via `TorSocksResolver` and
///   `SafePinnedDnsResolver` (closing DNS-rebinding TOCTOU windows).
/// - Tor calls (`via_tor == true`) always route strictly via isolated `socks5h://` with remote DNS.
pub(crate) fn build_control_plane_client(
    tor_socks_proxy: Option<&str>,
    via_tor: bool,
    timeout: Duration,
) -> Result<ControlPlaneClient, OpenFaceError> {
    if !via_tor {
        let client = pooled_direct_control_plane_client()?;
        return Ok(ControlPlaneClient {
            client,
            via_tor: false,
            timeout,
            _tor_resolver: None,
        });
    }
    let resolver = cloak_core::TorSocksResolver::new(tor_socks_proxy.map(str::to_owned));
    let client = resolver.build_http_client(
        true,
        timeout,
        Some("RegentsCloak-Swarm/0.12"),
        "Cloak Tor is not running. Start Tor before querying .onion or Tor-routed catalog mirrors.",
        OpenFaceError::PolicyDenied,
        OpenFaceError::Network,
    )?;
    Ok(ControlPlaneClient {
        client,
        via_tor: true,
        timeout,
        _tor_resolver: Some(resolver),
    })
}

pub(crate) fn mirror_candidates(primary: &str, via_tor: bool) -> Vec<String> {
    let norm = primary.trim_end_matches('/').to_string();
    if via_tor || !norm.eq_ignore_ascii_case(DEFAULT_OPENFACE_MIRROR) {
        return vec![norm];
    }
    OPENFACE_HTTPS_MIRRORS.iter().map(|m| (*m).to_string()).collect()
}

/// Sends a GET request across candidate mirrors in order (using post-DNS IP pinning on clearnet
/// and `socks5h://` over Tor), failing over on transport errors, 5xx, 429, 403, or 451.
pub(crate) async fn get_with_mirror_failover(
    client: &ControlPlaneClient,
    candidates: &[String],
    path_and_query: &str,
    headers: &[(&str, &str)],
) -> Result<(reqwest::Response, String), OpenFaceError> {
    let mut last_err = None;
    for (idx, base) in candidates.iter().enumerate() {
        let raw_url = format!("{}{}", base.trim_end_matches('/'), path_and_query);
        let parsed = Url::parse(&raw_url).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
        match client.get_pinned(&parsed, headers).await {
            Ok(resp) => {
                let st = resp.status();
                let retryable = st.is_server_error()
                    || st == reqwest::StatusCode::TOO_MANY_REQUESTS
                    || st == reqwest::StatusCode::FORBIDDEN
                    || st == reqwest::StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS;
                if !retryable || idx + 1 == candidates.len() {
                    return Ok((resp, base.clone()));
                }
                last_err = Some(format!("mirror {base} returned HTTP {st}"));
            }
            Err(e) => {
                if matches!(e, OpenFaceError::InvalidMirror(_)) && idx + 1 == candidates.len() {
                    return Err(e);
                }
                last_err = Some(e.to_string());
            }
        }
    }
    Err(OpenFaceError::Network(
        last_err.unwrap_or_else(|| "no OpenFace mirror reachable".into()),
    ))
}

pub(crate) async fn read_bounded_bytes(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, OpenFaceError> {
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

/// Case-insensitive glob matcher supporting `*` and `?` for selective quant `--include` patterns.
pub fn match_glob_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.trim().to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    if p.is_empty() {
        return false;
    }
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn is_required_companion_or_notice(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    base == "license"
        || base.starts_with("license.")
        || base == "notice"
        || base.starts_with("notice.")
        || base == "readme.md"
        || base.ends_with(".json")
        || base.ends_with(".txt")
        || base == "tokenizer.model"
        || base.ends_with(".tiktoken")
        || base.starts_with("mmproj") && base.ends_with(".gguf")
}

/// Parses a split GGUF shard path (`<prefix>-NNNNN-of-MMMMM.gguf`, case-insensitive) into
/// `(canonical_family_prefix_lower, shard_index, shard_total)`.
/// Returns `None` for non-GGUF files, `mmproj` projectors, auxiliary calibration/draft GGUFs
/// (`*-imatrix.gguf`, `MTP/dflash-*`, `draft-*`), single-file GGUFs, or out-of-range indices.
/// Preserves quantized imatrix split shards (`*-Q4_K_M-imatrix-00001-of-00003.gguf`).
pub fn parse_gguf_shard_family(path: &str) -> Option<(String, usize, usize)> {
    let lower = path.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".gguf")?;
    if is_mmproj_gguf_path(path) || is_auxiliary_gguf_path(path) {
        return None;
    }
    let (left, total_str) = stem.rsplit_once("-of-")?;
    if total_str.is_empty() || total_str.len() > 6 || !total_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (prefix, index_str) = left.rsplit_once('-')?;
    let prefix_base = prefix.rsplit('/').next().unwrap_or(prefix);
    if prefix_base.is_empty() || index_str.is_empty() || index_str.len() > 6 || !index_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index: usize = index_str.parse().ok()?;
    let total: usize = total_str.parse().ok()?;
    if total < 2 || !(1..=total).contains(&index) {
        return None;
    }
    Some((prefix.to_string(), index, total))
}

fn pattern_explicitly_targets_auxiliary(pat: &str) -> bool {
    let low = pat.to_ascii_lowercase();
    ["imatrix", "mtp", "dflash", "draft", "vocab", "control"]
        .iter()
        .any(|tok| low.contains(tok))
}

/// Selects a complete runnable file subset for selective quant `--include` patterns, always
/// excluding auxiliary `-imatrix.gguf` / draft / MTP sidecars unless explicitly named, expanding
/// split GGUF shard families (`*-NNNNN-of-MMMMM.gguf`) to all required sibling shards (failing
/// closed if any shard is missing), and retaining companion config/tokenizer/mmproj and
/// required `LICENSE`/`NOTICE` files.
pub fn select_files_for_include_patterns(
    paths: &[String],
    include_patterns: &[String],
) -> Result<BTreeSet<String>, OpenFaceError> {
    let patterns: Vec<&str> = include_patterns
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if patterns.is_empty() {
        return Ok(paths.iter().cloned().collect());
    }
    let mut matched = BTreeSet::new();
    for path in paths {
        let base = path.rsplit('/').next().unwrap_or(path.as_str());
        let is_aux = is_auxiliary_gguf_path(path);
        if patterns.iter().any(|pat| {
            (!is_aux || pattern_explicitly_targets_auxiliary(pat))
                && (match_glob_ci(pat, path) || match_glob_ci(pat, base))
        }) {
            matched.insert(path.clone());
        }
    }
    if matched.is_empty() {
        return Err(OpenFaceError::InvalidPayload(format!(
            "No files matched selective quant filter ({})",
            patterns.join(", ")
        )));
    }
    let shard_families: BTreeSet<(String, usize)> = matched
        .iter()
        .filter_map(|p| parse_gguf_shard_family(p).map(|(prefix, _, total)| (prefix, total)))
        .collect();
    for (family_prefix, expected_total) in shard_families {
        let mut seen_indices = BTreeSet::new();
        for path in paths {
            if let Some((prefix, idx, total)) = parse_gguf_shard_family(path)
                && prefix == family_prefix
                && total == expected_total
            {
                seen_indices.insert(idx);
                matched.insert(path.clone());
            }
        }
        for required_idx in 1..=expected_total {
            if !seen_indices.contains(&required_idx) {
                return Err(OpenFaceError::VerificationFailed(format!(
                    "Split GGUF quant '{family_prefix}' is incomplete in manifest (missing shard {required_idx} of {expected_total})."
                )));
            }
        }
    }
    for path in paths {
        if is_required_companion_or_notice(path) {
            matched.insert(path.clone());
        }
    }
    Ok(matched)
}

/// Searches and locally audits an OpenFace catalog mirror (supports multi-mirror failover and
/// fail-closed Tor `.onion` control-plane routing).
pub async fn fetch_openface_browse_with_options(
    query: &OpenFaceBrowseQuery,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    tor_socks_proxy: Option<&str>,
    via_tor: bool,
) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
    let requested_onion = query
        .mirror_url
        .as_deref()
        .and_then(|raw| Url::parse(raw.trim()).ok())
        .and_then(|u| u.host_str().map(is_valid_tor_v3_onion_host))
        .unwrap_or(false);
    let tor_routed = via_tor || requested_onion;
    check_control_plane_policy(profile, offline_session_enforced, tor_routed, "OpenFace catalog & package access")?;
    let mirror = validate_openface_mirror_url_with_tor(query.mirror_url.as_deref(), tor_routed)?;
    let client = build_control_plane_client(tor_socks_proxy, tor_routed, Duration::from_secs(if tor_routed { 40 } else { 20 }))?;
    let candidates = mirror_candidates(&mirror, tor_routed);

    let stats: Option<OpenFaceStats> = match get_with_mirror_failover(&client, &candidates, "/api/v1/stats", &[]).await {
        Ok((r, _)) if r.status().is_success() => read_bounded_bytes(r, 1024 * 1024)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok()),
        _ => None,
    };

    let mut path_url = Url::parse("https://placeholder.invalid/api/v1/repos").expect("constant URL");
    {
        let mut qp = path_url.query_pairs_mut();
        qp.append_pair("verified", "true");
        let rtype = query.repo_type.as_deref().unwrap_or("model");
        if !rtype.is_empty() && rtype != "all" { qp.append_pair("type", rtype); }
        if !query.query.trim().is_empty() { qp.append_pair("q", query.query.trim()); }
        if let Some(h) = query.health.as_deref().filter(|s| !s.is_empty() && *s != "all") { qp.append_pair("health", h); }
        if query.official_only { qp.append_pair("official", "1"); }
        let sort = query.sort_by.as_deref().unwrap_or("seeders_desc");
        qp.append_pair("sort", sort);
        let lim = query.limit.unwrap_or(20).clamp(1, 50);
        qp.append_pair("limit", &lim.to_string());
        if let Some(off) = query.offset { qp.append_pair("offset", &off.to_string()); }
    }
    let path_and_query = match path_url.query() {
        Some(q) => format!("/api/v1/repos?{q}"),
        None => "/api/v1/repos".into(),
    };

    let (resp, winner) = get_with_mirror_failover(&client, &candidates, &path_and_query, &[]).await?;
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("mirror {winner} returned HTTP {}", resp.status())));
    }
    let body = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
    let page: OpenFaceSearchPage = serde_json::from_slice(&body).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let raw_count = page.items.len() as u64;
    let current_offset = query.offset.unwrap_or(0) as u64;
    let next_offset = current_offset.saturating_add(raw_count);
    let has_more = raw_count > 0 && next_offset < page.total;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in page.items {
        let Listing { entry, selection, download_issue, .. } = read_listing_for_transport(&winner, raw.get().as_bytes(), tor_routed)?;
        if !seen.insert(selection.id.clone()) || query.max_size_bytes.is_some_and(|limit| entry.manifest.total_size_bytes > limit) { continue; }
        let item = audit_openface_entry_for_transport(&winner, &entry, tor_routed);
        if query.safe_only && (!item.pickle_warning_files.is_empty() || entry.manifest.security.has_pickle_files || item.has_python_code) { continue; }
        if query.official_only && !item.is_official_org { continue; }
        if let Some(cat) = query.category.as_deref().map(str::trim).filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("all"))
            && !item.category.eq_ignore_ascii_case(cat)
        {
            continue;
        }
        let files = if download_issue.is_some() { Vec::new() } else {
            entry.manifest.files.iter().map(|f| {
                let spec = entry.manifest.file_spec(f);
                OpenFaceDownloadFile { url: spec.download_url(entry.manifest.https_base()), path: spec.path, size: spec.size, sha256: spec.sha256 }
            }).collect()
        };
        items.push(OpenFaceBrowseRow { item, selection, files, download_issue: download_issue.map(str::to_owned) });
    }
    Ok(OpenFaceBrowseResponse {
        mirror_url: winner,
        stats,
        total: page.total,
        next_offset: Some(next_offset),
        has_more,
        items,
        note: if tor_routed {
            "Catalog fetched via Cloak Tor (socks5h://). Weight downloads still require explicit mode allowance and SHA-256 verification.".into()
        } else {
            "Cloak checks each file against the listing’s SHA-256. Downloading an archive does not enable it for chat or sharing.".into()
        },
    })
}

/// Searches and locally audits an OpenFace catalog mirror (policy-gated under `HttpsOrigin`).
pub async fn fetch_openface_browse(
    query: &OpenFaceBrowseQuery,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
    fetch_openface_browse_with_options(query, profile, offline_session_enforced, None, false).await
}

/// Fetches an OpenFace repo manifest + its canonical hybrid `.torrent`, verifies parity locally,
/// optionally narrows to selective quant `--include` patterns, and translates into Cloak contracts.
pub async fn fetch_openface_verified_package_with_options(
    selected: &OpenFaceSelection,
    include_patterns: &[String],
    profile: SecurityProfile,
    offline_session_enforced: bool,
    tor_socks_proxy: Option<&str>,
    via_tor: bool,
) -> Result<(OpenFaceVerifiedPackage, OpenFaceSourceRecord), OpenFaceError> {
    let requested_onion = Url::parse(selected.mirror_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(is_valid_tor_v3_onion_host))
        .unwrap_or(false);
    let tor_routed = via_tor || requested_onion;
    check_control_plane_policy(profile, offline_session_enforced, tor_routed, "OpenFace catalog & package access")?;
    let mirror = &selected.mirror_url;
    let client = build_control_plane_client(tor_socks_proxy, tor_routed, Duration::from_secs(if tor_routed { 45 } else { 25 }))?;
    let lookup_url = selected.lookup_url_for_transport(tor_routed)?;
    let resp = client.get_pinned(&lookup_url, &[]).await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND { return Err(OpenFaceError::CatalogChanged); }
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("OpenFace repo lookup failed (HTTP {})", resp.status())));
    }
    let entry_bytes = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
    let Listing { entry, selection: current, download_issue: issue, manifest } =
        read_listing_for_transport(mirror, &entry_bytes, tor_routed).map_err(|_| OpenFaceError::CatalogChanged)?;
    if selected != &current || issue.is_some() { return Err(OpenFaceError::CatalogChanged); }
    let turl = Url::parse(&format!(
        "{mirror}/api/v1/torrents/{}.torrent",
        selected.infohash_v2.to_ascii_lowercase()
    ))
    .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let tresp = client.get_pinned(&turl, &[]).await?;
    if !tresp.status().is_success() {
        return Err(OpenFaceError::Network(format!("OpenFace torrent download failed (HTTP {})", tresp.status())));
    }
    let tbytes = read_bounded_bytes(tresp, MAX_OPENFACE_TORRENT_BYTES).await?;
    let package = build_verified_package_with_includes(mirror, entry, tbytes, include_patterns, tor_routed)?;
    Ok((package, OpenFaceSourceRecord { selection: current, manifest: manifest.to_owned() }))
}

/// Fetches an OpenFace repo manifest + its canonical hybrid `.torrent`, verifies parity locally,
/// and translates it into Cloak's unified `ArtifactContentV1` + `TransportBindingV1` + `RedistributionRightsDecision`.
pub async fn fetch_openface_verified_package(
    selected: &OpenFaceSelection,
    profile: SecurityProfile,
    offline_session_enforced: bool,
) -> Result<(OpenFaceVerifiedPackage, OpenFaceSourceRecord), OpenFaceError> {
    fetch_openface_verified_package_with_options(selected, &[], profile, offline_session_enforced, None, false).await
}

pub fn build_verified_package_from_parts(
    mirror_url: &str,
    entry: OpenFaceCatalogEntry,
    torrent_bytes: Vec<u8>,
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    build_verified_package_with_includes(mirror_url, entry, torrent_bytes, &[], false)
}

pub(crate) struct VerifiedTorrentArtifacts {
    pub is_partial: bool,
    pub selected_indices: Vec<usize>,
    pub notice_paths: Vec<String>,
    pub artifact: ArtifactContentV1,
    pub artifact_id: String,
    pub binding: TransportBindingV1,
    pub compat_files: Vec<ModelTorrentCompatFile>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_verified_torrent_artifacts(
    parsed: &crate::bencode::ParsedTorrentV1,
    real_files: &[&crate::bencode::TorrentFileInfo],
    sha_for_path: impl Fn(&str) -> String,
    include_patterns: &[String],
    group_prefix: &str,
    repo_id: &str,
    revision: &str,
    origin_url: &str,
    torrent_url: &str,
    fallback_trackers: Vec<String>,
) -> Result<VerifiedTorrentArtifacts, OpenFaceError> {
    let all_paths: Vec<String> = real_files.iter().map(|tf| tf.relative_path.clone()).collect();
    let selected_paths = select_files_for_include_patterns(&all_paths, include_patterns)?;
    let is_partial = selected_paths.len() < real_files.len();

    let mut art_files = Vec::with_capacity(selected_paths.len());
    let mut mappings = Vec::with_capacity(selected_paths.len());
    let mut compat_files = Vec::with_capacity(selected_paths.len());
    let mut required_paths = Vec::new();
    let mut notice_paths = Vec::new();
    let mut selected_indices = Vec::new();

    for (raw_idx, tf) in parsed.files.iter().enumerate() {
        if tf.is_padding || !selected_paths.contains(&tf.relative_path) {
            continue;
        }
        selected_indices.push(raw_idx);
        let sha = sha_for_path(tf.relative_path.as_str()).to_ascii_lowercase();
        let lower = tf.relative_path.to_ascii_lowercase();
        let is_notice = lower == "license" || lower.starts_with("license.") || lower == "notice" || lower == "readme.md";
        if is_notice {
            notice_paths.push(tf.relative_path.clone());
        }
        let role = if is_auxiliary_gguf_path(&tf.relative_path) {
            "auxiliary"
        } else if is_mmproj_gguf_path(&tf.relative_path) {
            "mmproj"
        } else if is_runnable_gguf_weight_path(&tf.relative_path)
            || lower.ends_with(".safetensors")
            || lower.ends_with(".onnx")
        {
            "weights"
        } else if is_notice {
            "notice"
        } else {
            "config"
        };
        required_paths.push(tf.relative_path.clone());
        art_files.push(ArtifactFilePin {
            path: tf.relative_path.clone(),
            size_decimal: tf.length.to_string(),
            sha256: sha.clone(),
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
            sha256: sha,
        });
    }
    if notice_paths.is_empty() && let Some(first) = required_paths.first() {
        notice_paths.push(first.clone());
    }

    let group_id = if is_partial {
        let mut gh = Sha256::new();
        for p in &required_paths {
            gh.update(p.as_bytes());
            gh.update([0]);
        }
        format!("{group_prefix}-selected-{}", &hex::encode(gh.finalize())[..8])
    } else {
        format!("{group_prefix}-snapshot")
    };

    let artifact = ArtifactContentV1 {
        schema_version: 1,
        immutable_sources: vec![ArtifactSourcePin {
            kind: "huggingface".into(),
            repo_id: repo_id.to_string(),
            revision_sha: revision.to_ascii_lowercase(),
        }],
        files: art_files,
        runtime_groups: vec![RuntimeGroupSpec { id: group_id.clone(), required_paths }],
        declared_license_and_notice_paths: notice_paths.clone(),
    };
    let artifact_id = artifact.artifact_id().map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
    let trackers = if !parsed.announce_urls.is_empty() { parsed.announce_urls.clone() } else { fallback_trackers };
    let binding = TransportBindingV1 {
        schema_version: 1,
        artifact_id: artifact_id.clone(),
        group_id,
        metainfo_sha256: parsed.metainfo_sha256.clone(),
        metainfo_length_decimal: parsed.metainfo_length.to_string(),
        raw_info_sha256: parsed.raw_info_sha256.clone(),
        raw_info_length_decimal: parsed.raw_info_length.to_string(),
        infohash_v1: parsed.infohash_v1.clone(),
        torrent_to_artifact_path_mapping: mappings,
        approved_metadata_urls: vec![torrent_url.to_string()],
        approved_origin_policy: OriginPolicy {
            allowed_https_origins: vec!["https://huggingface.co".into(), origin_url.to_string()],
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
    validate_binding_against_torrent(&binding, &artifact, parsed)
        .map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
    Ok(VerifiedTorrentArtifacts { is_partial, selected_indices, notice_paths, artifact, artifact_id, binding, compat_files })
}

pub fn build_verified_package_with_includes(
    mirror_url: &str,
    entry: OpenFaceCatalogEntry,
    torrent_bytes: Vec<u8>,
    include_patterns: &[String],
    tor_routed: bool,
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    let parsed = parse_v1_torrent_bytes(&torrent_bytes)
        .map_err(|e| OpenFaceError::VerificationFailed(format!("invalid hybrid .torrent: {e}")))?;
    let m = &entry.manifest;
    let packing_profile = PackingProfile::from_manifest_version(&m.packing_version)?;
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
    if packing_profile == PackingProfile::V1_1 {
        verify_torrent_packing_profile(&parsed, packing_profile)?;
    }

    // Cross-check EVERY non-padding file in the torrent against the manifest's SHA-256 inventory first.
    let manifest_map: BTreeMap<&str, &OpenFaceFileEntry> = m.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let real_files = parsed.real_files();
    if real_files.len() != m.files.len() {
        return Err(OpenFaceError::VerificationFailed(format!("torrent real file count {} != manifest {}", real_files.len(), m.files.len())));
    }
    for tf in &real_files {
        let mf = manifest_map.get(tf.relative_path.as_str())
            .ok_or_else(|| OpenFaceError::VerificationFailed(format!("torrent file '{}' missing from OpenFace manifest", tf.relative_path)))?;
        if mf.size_bytes != tf.length {
            return Err(OpenFaceError::VerificationFailed(format!("size mismatch on '{}': torrent {} != manifest {}", tf.relative_path, tf.length, mf.size_bytes)));
        }
    }

    let audited = audit_openface_entry_for_transport(mirror_url, &entry, tor_routed);
    let VerifiedTorrentArtifacts {
        is_partial,
        selected_indices,
        notice_paths,
        artifact,
        artifact_id,
        binding,
        compat_files,
    } = build_verified_torrent_artifacts(
        &parsed,
        &real_files,
        |path| manifest_map[path].sha256.clone(),
        include_patterns,
        "openface",
        &m.repo_id,
        &m.revision,
        mirror_url,
        &audited.torrent_url,
        m.trackers.clone(),
    )?;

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
        selected_file_indices: is_partial.then_some(selected_indices),
    })
}

// ---------------------------------------------------------------------------
// Pure-Rust OpenFace Canonical Hybrid v1+v2 Packer (`CANONICAL_PACKING.md` v1.0 & v1.1)
// ---------------------------------------------------------------------------

/// Deterministic OpenFace Spec v1.0 §3 piece length formula (legacy).
pub fn canonical_openface_piece_length(total_bytes: u64) -> u64 {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    if total_bytes <= 64 * MIB { 256 * 1024 }
    else if total_bytes <= 512 * MIB { MIB }
    else if total_bytes <= 4 * GIB { 4 * MIB }
    else if total_bytes <= 32 * GIB { 8 * MIB }
    else { 16 * MIB }
}

/// Packing Standard v1.1 §4 deterministic piece-length curve (`256 KiB` up to `256 MiB`).
/// Targets `<= 2,000` pieces up to `64 MiB`, then scales to `128 MiB` / `256 MiB` past
/// `57,000` pieces so huge weights stay under the `.torrent` metainfo size ceiling.
pub fn canonical_packing_v1_1_piece_length(total_bytes: u64) -> u64 {
    let mut exp: u32 = 18; // 256 KiB
    while exp < 26 && total_bytes > 2_000u64.saturating_mul(1u64 << exp) {
        exp += 1;
    }
    while exp < 28 && total_bytes > 57_000u64.saturating_mul(1u64 << exp) {
        exp += 1;
    }
    1u64 << exp
}

pub fn canonical_piece_length_for_profile(profile: PackingProfile, total_bytes: u64) -> u64 {
    match profile {
        PackingProfile::V1_0 => canonical_openface_piece_length(total_bytes),
        PackingProfile::V1_1 => canonical_packing_v1_1_piece_length(total_bytes),
    }
}

/// Canonical OpenFace/PirateFace Packing Standard v1.1 §2 torrent `info["name"]` (`<org>--<repo>@<commit_12>`).
pub fn canonical_repo_name(repo_id: &str, revision: &str) -> String {
    let rev12: String = revision.trim().chars().take(12).collect();
    format!("{}@{rev12}", repo_id.trim().replace('/', "--"))
}

/// Canonical subset-aware torrent `info["name"]` (`<org>--<repo>--<subset>@<commit_12>` when subset is non-empty).
pub fn canonical_subset_name(repo_id: &str, subset: &str, revision: &str) -> String {
    let sub = subset.trim();
    if sub.is_empty() {
        canonical_repo_name(repo_id, revision)
    } else {
        let rev12: String = revision.trim().chars().take(12).collect();
        format!(
            "{}--{}@{rev12}",
            repo_id.trim().replace('/', "--"),
            sub.replace('/', "--")
        )
    }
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
        for pair in layer.as_chunks::<2>().0 {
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

fn push_piece_root(roots: &mut Vec<[u8; 32]>, piece: &[u8], blocks_per_piece: usize) {
    let mut leaves: Vec<[u8; 32]> = piece
        .chunks(BEP52_BLOCK_SIZE)
        .map(|block| Sha256::digest(block).into())
        .collect();
    // A short first piece is the entire file. Only a later short piece needs a full subtree.
    if !roots.is_empty() {
        leaves.resize(blocks_per_piece, [0; 32]);
    }
    roots.push(fold_balanced_merkle(&leaves, [0; 32]));
}

fn finish_file_hashes(
    sha256_hex: String,
    roots: &[[u8; 32]],
    blocks_per_piece: usize,
    v1_pieces: Vec<u8>,
) -> FileHashOutput {
    let (pieces_root, piece_layer) = match roots {
        [] => (None, None),
        [root] => (Some(*root), None),
        _ => {
            let mut piece_pad = [0; 32];
            let mut stride = 1;
            while stride < blocks_per_piece {
                piece_pad = sha256_pair(piece_pad, piece_pad);
                stride <<= 1;
            }
            (Some(fold_balanced_merkle(roots, piece_pad)), Some(roots.concat()))
        }
    };
    FileHashOutput { sha256_hex, pieces_root, piece_layer, v1_pieces }
}

fn hash_file_bep52_and_v1(data: &[u8], piece_length: u64, pad_final_piece: bool) -> FileHashOutput {
    hash_reader_bep52_and_v1(&mut &data[..], piece_length, pad_final_piece).expect("in-memory read").1
}

enum FileTreeNode {
    Dir(BTreeMap<String, FileTreeNode>),
    File { length: u64, pieces_root: Option<[u8; 32]> },
}

fn insert_file_tree(
    root: &mut BTreeMap<String, FileTreeNode>,
    segs: &[String],
    length: u64,
    pieces_root: Option<[u8; 32]>,
) {
    if segs.len() == 1 {
        root.insert(segs[0].clone(), FileTreeNode::File { length, pieces_root });
    } else if let Some((first, rest)) = segs.split_first() {
        let entry = root.entry(first.clone()).or_insert_with(|| FileTreeNode::Dir(BTreeMap::new()));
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

/// BEP-47 pad length after each file of `sizes` (pack order) under `profile`:
/// - `V1_0`: pads a non-empty file off the piece boundary only when a later file is non-empty.
/// - `V1_1`: single-file torrents emit zero `.pad` entries (no final v1 zero-padding); multi-file
///   torrents (`sizes.len() > 1`) pad EVERY non-empty file off the piece boundary, including the
///   final file (`CANONICAL_PACKING.md` v1.1 §5). Zero-length files are never padded.
pub(crate) fn bep47_pad_lengths_for_profile(
    sizes: &[u64],
    piece_length: u64,
    profile: PackingProfile,
) -> Vec<u64> {
    match profile {
        PackingProfile::V1_0 => {
            let last_non_empty = sizes.iter().rposition(|&size| size > 0);
            sizes
                .iter()
                .enumerate()
                .map(|(idx, &size)| {
                    let has_later_non_empty = last_non_empty.is_some_and(|last| idx < last);
                    let rem = size % piece_length;
                    if has_later_non_empty && rem != 0 {
                        piece_length - rem
                    } else {
                        0
                    }
                })
                .collect()
        }
        PackingProfile::V1_1 => {
            if sizes.len() <= 1 {
                return vec![0; sizes.len()];
            }
            sizes
                .iter()
                .map(|&size| {
                    let rem = size % piece_length;
                    if size > 0 && rem != 0 {
                        piece_length - rem
                    } else {
                        0
                    }
                })
                .collect()
        }
    }
}

/// Verifies that a parsed hybrid `.torrent` conforms structurally to `profile` (BEP-52 hybrid,
/// power-of-2 piece length `<= 256 MiB`, strictly canonical UTF-8 component sort order, and exact
/// v1.0 `.pad/<len>` vs v1.1 `.pad/<1-based-n>-<len>` BEP-47 alignment).
pub fn verify_torrent_packing_profile(
    parsed: &ParsedTorrentV1,
    profile: PackingProfile,
) -> Result<(), OpenFaceError> {
    if !parsed.is_hybrid_v2 || parsed.infohash_v2.is_none() {
        return Err(OpenFaceError::VerificationFailed(format!(
            "Packing Standard v{} requires a hybrid BitTorrent v1+v2 metainfo.",
            profile.as_str()
        )));
    }
    if parsed.piece_length < BEP52_BLOCK_SIZE as u64
        || parsed.piece_length > MAX_PACKING_PIECE_LENGTH
        || !parsed.piece_length.is_power_of_two()
    {
        return Err(OpenFaceError::VerificationFailed(format!(
            "Invalid piece_length {} for Packing Standard v{}.",
            parsed.piece_length,
            profile.as_str()
        )));
    }
    let real_files = parsed.real_files();
    if real_files.is_empty() {
        return Err(OpenFaceError::VerificationFailed(
            "Torrent contains zero real files.".into(),
        ));
    }
    for pair in real_files.windows(2) {
        if compare_canonical_paths(&pair[0].relative_path, &pair[1].relative_path)
            != std::cmp::Ordering::Less
        {
            return Err(OpenFaceError::VerificationFailed(format!(
                "Torrent files are not in canonical UTF-8 component order ('{}' vs '{}').",
                pair[0].relative_path, pair[1].relative_path
            )));
        }
    }
    let sizes: Vec<u64> = real_files.iter().map(|f| f.length).collect();
    let expected_pads = bep47_pad_lengths_for_profile(&sizes, parsed.piece_length, profile);
    let mut cursor = 0usize;
    for (idx, expected_pad) in expected_pads.iter().enumerate() {
        let Some(real_entry) = parsed.files.get(cursor) else {
            return Err(OpenFaceError::VerificationFailed(
                "Torrent files list ended before expected real file.".into(),
            ));
        };
        if real_entry.is_padding {
            return Err(OpenFaceError::VerificationFailed(format!(
                "Unexpected BEP-47 padding entry '{}' before file index {}.",
                real_entry.relative_path,
                idx + 1
            )));
        }
        cursor += 1;
        if *expected_pad > 0 {
            let Some(pad_entry) = parsed.files.get(cursor) else {
                return Err(OpenFaceError::VerificationFailed(format!(
                    "Missing BEP-47 padding file after '{}' for Packing Standard v{}.",
                    real_entry.relative_path,
                    profile.as_str()
                )));
            };
            let expected_name = match profile {
                PackingProfile::V1_0 => format!(".pad/{expected_pad}"),
                PackingProfile::V1_1 => format!(".pad/{}-{expected_pad}", idx + 1),
            };
            if !pad_entry.is_padding
                || pad_entry.length != *expected_pad
                || pad_entry.relative_path != expected_name
            {
                return Err(OpenFaceError::VerificationFailed(format!(
                    "Non-canonical BEP-47 padding entry '{}' (len {}); expected '{expected_name}' (len {expected_pad}).",
                    pad_entry.relative_path, pad_entry.length
                )));
            }
            cursor += 1;
        }
    }
    if cursor != parsed.files.len() {
        return Err(OpenFaceError::VerificationFailed(
            "Torrent contains unexpected trailing BEP-47 padding entries.".into(),
        ));
    }
    Ok(())
}

/// Detects whether a parsed hybrid torrent uses Packing Standard v1.1 indexed `.pad/<n>-<len>`
/// (or v1.1 `> 16 MiB` piece lengths), falling back to `V1_0` for legacy torrents.
pub fn detect_torrent_packing_profile(parsed: &ParsedTorrentV1) -> PackingProfile {
    let has_v1_1_pad = parsed.files.iter().any(|f| {
        f.is_padding
            && f.relative_path
                .strip_prefix(".pad/")
                .is_some_and(|rest| rest.contains('-'))
    });
    if (has_v1_1_pad || parsed.piece_length > 16 * 1024 * 1024)
        && verify_torrent_packing_profile(parsed, PackingProfile::V1_1).is_ok()
    {
        PackingProfile::V1_1
    } else {
        PackingProfile::V1_0
    }
}

#[derive(Debug, Clone)]
pub struct PackedOpenFaceHybrid {
    pub name: String,
    pub packing_version: String,
    pub piece_length: u64,
    pub total_bytes: u64,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub magnet_uri: String,
    pub torrent_bytes: Vec<u8>,
    pub files: Vec<OpenFaceFileEntry>,
}

/// Streaming single-pass BEP-52 Merkle + SHA-256 + Hybrid v1 SHA-1 reader hasher (`O(numPieces)` RAM, `SM-10`).
fn hash_reader_bep52_and_v1<R: std::io::Read>(reader: &mut R, piece_length: u64, pad_final_piece: bool) -> Result<(u64, FileHashOutput), OpenFaceError> {
    let pl = piece_length as usize;
    let blocks_per_piece = pl / BEP52_BLOCK_SIZE;
    let (mut file_sha, mut total_bytes) = (Sha256::new(), 0u64);
    let mut piece_buf = Vec::with_capacity(pl.min(1024 * 1024));
    let (mut piece_hashes, mut v1_pieces) = (Vec::new(), Vec::new());
    let mut chunk = vec![0u8; 64 * 1024];

    loop {
        let n = reader.read(&mut chunk).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        if n == 0 { break; }
        let mut slice = &chunk[..n];
        file_sha.update(slice);
        total_bytes = total_bytes.saturating_add(n as u64);
        while !slice.is_empty() {
            let take = slice.len().min(pl - piece_buf.len());
            piece_buf.extend_from_slice(&slice[..take]);
            slice = &slice[take..];
            if piece_buf.len() == pl {
                push_piece_root(&mut piece_hashes, &piece_buf, blocks_per_piece);
                v1_pieces.extend_from_slice(&hex::decode(sha1_hex(&piece_buf)).expect("valid sha1"));
                piece_buf.clear();
            }
        }
    }
    if !piece_buf.is_empty() {
        push_piece_root(&mut piece_hashes, &piece_buf, blocks_per_piece);
        if pad_final_piece && piece_buf.len() < pl { piece_buf.resize(pl, 0); }
        v1_pieces.extend_from_slice(&hex::decode(sha1_hex(&piece_buf)).expect("valid sha1"));
    }
    Ok((total_bytes, finish_file_hashes(hex::encode(file_sha.finalize()), &piece_hashes, blocks_per_piece, v1_pieces)))
}

fn hash_file_streaming(path: &Path, piece_length: u64, pad_final_piece: bool) -> Result<(u64, FileHashOutput), OpenFaceError> {
    let mut file = fs::File::open(path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    hash_reader_bep52_and_v1(&mut file, piece_length, pad_final_piece)
}

/// Packs `(relative_path, bytes)` into a deterministic OpenFace Hybrid BitTorrent v1+v2
/// `.torrent` using legacy Packing Standard v1.0 (for backward compatibility with v1.0 callers).
pub fn pack_openface_hybrid_bytes(
    name: &str,
    entries: &[(&str, &[u8])],
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    pack_openface_hybrid_bytes_with_profile(
        name,
        entries,
        PackingProfile::V1_0,
        piece_length_override,
        trackers,
        webseeds,
    )
}

/// Packs `(relative_path, bytes)` into a deterministic OpenFace Hybrid BitTorrent v1+v2
/// `.torrent` under an explicit `PackingProfile` (`V1_0` or Packing Standard `V1_1`).
pub fn pack_openface_hybrid_bytes_with_profile(
    name: &str,
    entries: &[(&str, &[u8])],
    profile: PackingProfile,
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    let sources = entries.iter().map(|&(rel, data)| (rel, PackSource::Bytes(data)));
    pack_openface_hybrid(name, sources, profile, piece_length_override, trackers, webseeds)
}

/// Streams files from disk in fixed RAM to build a deterministic OpenFace Spec v1.0 Hybrid
/// BitTorrent v1+v2 `.torrent` (`SM-10`).
pub fn pack_openface_hybrid_files(
    name: &str,
    entries: &[(String, PathBuf, u64)],
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    pack_openface_hybrid_files_with_profile(
        name,
        entries,
        PackingProfile::V1_0,
        piece_length_override,
        trackers,
        webseeds,
    )
}

/// Streams files from disk in fixed RAM to build a deterministic OpenFace Hybrid BitTorrent v1+v2
/// `.torrent` under an explicit `PackingProfile` (`V1_0` or Packing Standard `V1_1`).
pub fn pack_openface_hybrid_files_with_profile(
    name: &str,
    entries: &[(String, PathBuf, u64)],
    profile: PackingProfile,
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    let sources = entries.iter()
        .map(|(rel, path, len)| (rel.as_str(), PackSource::File(path, *len)));
    pack_openface_hybrid(name, sources, profile, piece_length_override, trackers, webseeds)
}

enum PackSource<'a> {
    Bytes(&'a [u8]),
    File(&'a Path, u64),
}

fn pack_openface_hybrid<'a>(
    name: &str,
    sources: impl Iterator<Item = (&'a str, PackSource<'a>)>,
    profile: PackingProfile,
    piece_length_override: Option<u64>,
    trackers: &[String],
    webseeds: &[String],
) -> Result<PackedOpenFaceHybrid, OpenFaceError> {
    validate_safe_relative_path(name).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let mut sorted: Vec<_> = sources.collect();
    if sorted.is_empty() {
        return Err(OpenFaceError::InvalidPayload("cannot pack empty file set".into()));
    }
    sorted.sort_by(|a, b| compare_canonical_paths(a.0, b.0));

    // Supplied sizes choose the piece length. Fresh sizes determine alignment and detect changes.
    let mut sizes: Vec<u64> = sorted.iter()
        .map(|(_, source)| match source {
            PackSource::Bytes(data) => data.len() as u64,
            PackSource::File(_, len) => *len,
        })
        .collect();
    let declared_bytes: u64 = sizes
        .iter()
        .try_fold(0u64, |acc, &n| acc.checked_add(n))
        .ok_or_else(|| OpenFaceError::InvalidPayload("packed file sizes overflow u64".into()))?;
    let piece_length = piece_length_override
        .unwrap_or_else(|| canonical_piece_length_for_profile(profile, declared_bytes));
    if piece_length < BEP52_BLOCK_SIZE as u64
        || piece_length > MAX_PACKING_PIECE_LENGTH
        || !piece_length.is_power_of_two()
    {
        return Err(OpenFaceError::InvalidPayload(
            "piece_length must be a power of 2 in 16384..=268435456".into(),
        ));
    }
    for ((_, source), size) in sorted.iter().zip(&mut sizes) {
        if let PackSource::File(path, _) = source {
            *size = fs::metadata(path).map_err(|e| OpenFaceError::Io(e.to_string()))?.len();
        }
    }
    let pad_lens = bep47_pad_lengths_for_profile(&sizes, piece_length, profile);

    let mut file_tree: BTreeMap<String, FileTreeNode> = BTreeMap::new();
    let mut piece_layers: BTreeMap<[u8; 32], Vec<u8>> = BTreeMap::new();
    let mut v1_pieces = Vec::new();
    let mut v1_files_enc = vec![b'l'];
    let mut out_files = Vec::with_capacity(sorted.len());
    let mut total_bytes = 0u64;

    for (idx, (rel, source)) in sorted.into_iter().enumerate() {
        let segs = validate_safe_relative_path(rel)
            .map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
        let (len, pad_len) = (sizes[idx], pad_lens[idx]);
        let hashes = match source {
            PackSource::Bytes(data) => {
                total_bytes = total_bytes.saturating_add(len);
                hash_file_bep52_and_v1(data, piece_length, pad_len > 0)
            }
            PackSource::File(path, _) => {
                let (read, hashes) = hash_file_streaming(path, piece_length, pad_len > 0)?;
                if read != len {
                    return Err(OpenFaceError::InvalidPayload(format!("file '{rel}' changed size during packing")));
                }
                total_bytes = total_bytes.saturating_add(read);
                hashes
            }
        };
        v1_pieces.extend_from_slice(&hashes.v1_pieces);
        if let (Some(root), Some(layer)) = (hashes.pieces_root, hashes.piece_layer) {
            piece_layers.insert(root, layer);
        }
        insert_file_tree(&mut file_tree, &segs, len, hashes.pieces_root);

        // Emit real file entry in v1 `files` list.
        v1_files_enc.push(b'd');
        benc_bytes(&mut v1_files_enc, b"length"); benc_int(&mut v1_files_enc, len);
        benc_bytes(&mut v1_files_enc, b"path"); v1_files_enc.push(b'l');
        for seg in &segs { benc_bytes(&mut v1_files_enc, seg.as_bytes()); }
        v1_files_enc.push(b'e'); v1_files_enc.push(b'e');

        // Emit BEP-47 virtual alignment padding entry when needed.
        if pad_len > 0 {
            let pad_name = match profile {
                PackingProfile::V1_0 => pad_len.to_string(),
                PackingProfile::V1_1 => format!("{}-{pad_len}", idx + 1),
            };
            v1_files_enc.push(b'd');
            benc_bytes(&mut v1_files_enc, b"attr"); benc_bytes(&mut v1_files_enc, b"p");
            benc_bytes(&mut v1_files_enc, b"length"); benc_int(&mut v1_files_enc, pad_len);
            benc_bytes(&mut v1_files_enc, b"path"); v1_files_enc.push(b'l');
            benc_bytes(&mut v1_files_enc, b".pad"); benc_bytes(&mut v1_files_enc, pad_name.as_bytes());
            v1_files_enc.push(b'e'); v1_files_enc.push(b'e');
        }

        let fmt = rel.rsplit('/').next().and_then(|b| b.rsplit_once('.'))
            .map(|(_, e)| e.to_ascii_lowercase()).filter(|e| !e.is_empty()).unwrap_or_else(|| "raw".into());
        out_files.push(OpenFaceFileEntry {
            path: rel.to_string(),
            size_bytes: len,
            sha256: hashes.sha256_hex,
            pieces_root: hashes.pieces_root.map(hex::encode).unwrap_or_default(),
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
    let mut cb = Vec::new(); benc_bytes(&mut cb, b"RegentsCloak-OpenFace/0.12");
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

    let qesc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut magnet = format!("magnet:?xt=urn:btmh:1220{infohash_v2}&xt=urn:btih:{infohash_v1}&dn={}", qesc(name));
    for t in trackers { magnet.push_str("&tr="); magnet.push_str(&qesc(t)); }
    for w in webseeds { magnet.push_str("&ws="); magnet.push_str(&qesc(w)); }

    Ok(PackedOpenFaceHybrid {
        name: name.to_string(),
        packing_version: profile.as_str().to_string(),
        piece_length,
        total_bytes,
        infohash_v1,
        infohash_v2,
        magnet_uri: magnet,
        torrent_bytes,
        files: out_files,
    })
}

/// Mirrors upstream `shouldExcludePath` (`pkg/torrentpack/pack.go`, Packing Standard v1.0)
/// for `norm_path`, relative to the packed directory with `/` separators.
fn should_exclude_from_pack(norm_path: &str) -> bool {
    const ROOT_DIRS: [&str; 3] = [".git", ".huggingface", ".no_exist"];
    const NAMES: [&str; 3] = [".DS_Store", "Thumbs.db", "openface.manifest.v1.json"];
    const SUFFIXES: [&str; 6] = [".tmp", ".part", ".incomplete", ".lock", ".metadata", ".openface.torrent"];
    let base = norm_path.rsplit_once('/').map_or(norm_path, |(_, name)| name);
    ROOT_DIRS.iter().any(|dir| norm_path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
        || NAMES.contains(&base)
        || SUFFIXES.iter().any(|suffix| base.ends_with(suffix))
}

/// Packing Standard v1.1 §3 exclusion rules: excludes any dotfile/dot-directory segment (`.git`,
/// `.DS_Store`, `.huggingface`, `.no_exist`, `.env`, etc.), `__pycache__`, `id_rsa*`, `Thumbs.db`,
/// `openface.manifest.v1.json`, and temporary/metadata/key suffixes.
pub fn should_exclude_from_pack_v1_1(norm_path: &str) -> bool {
    const NAMES: [&str; 2] = ["Thumbs.db", "openface.manifest.v1.json"];
    const SUFFIXES: [&str; 8] = [
        ".pem",
        ".key",
        ".incomplete",
        ".lock",
        ".part",
        ".tmp",
        ".metadata",
        ".openface.torrent",
    ];
    let norm = norm_path.trim().replace('\\', "/");
    if norm.split('/').any(|seg| {
        seg.starts_with('.') || seg == "__pycache__" || seg.starts_with("id_rsa")
    }) {
        return true;
    }
    let base = norm.rsplit_once('/').map_or(norm.as_str(), |(_, name)| name);
    let base_low = base.to_ascii_lowercase();
    NAMES.contains(&base) || SUFFIXES.iter().any(|suffix| base_low.ends_with(suffix))
}

fn should_exclude_from_pack_for_profile(profile: PackingProfile, norm_path: &str) -> bool {
    match profile {
        PackingProfile::V1_0 => should_exclude_from_pack(norm_path) || is_python_cache_path(norm_path),
        PackingProfile::V1_1 => should_exclude_from_pack_v1_1(norm_path),
    }
}

/// Fail-closed check for credential/private-key files that must never be packed into a public torrent
/// (`pirateface_cli v0.3.1` #413 secret safety guard).
fn is_sensitive_secret_file(norm_path: &str) -> bool {
    const SECRET_NAMES: [&str; 6] = ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".env", "credentials.enc"];
    const SECRET_SUFFIXES: [&str; 4] = [".pem", ".key", ".p12", ".pfx"];
    let base = norm_path.rsplit_once('/').map_or(norm_path, |(_, name)| name).to_ascii_lowercase();
    SECRET_NAMES.contains(&base.as_str())
        || base.starts_with(".env.")
        || base.starts_with("id_rsa.")
        || SECRET_SUFFIXES.iter().any(|suffix| base.ends_with(suffix))
}

fn is_python_cache_path(norm_path: &str) -> bool {
    norm_path.split('/').any(|seg| seg == "__pycache__")
}

/// Detailed collection report returned by `collect_local_dir_for_packing_with_options`, surfacing
/// runnable pack files alongside exact counts/paths of excluded auxiliary `-imatrix.gguf` artifacts.
#[derive(Debug, Clone)]
pub struct LocalPackCollectionReport {
    pub packing_profile: PackingProfile,
    pub files: Vec<(String, PathBuf, u64)>,
    pub excluded_auxiliary_gguf: Vec<String>,
    pub excluded_non_canonical_count: usize,
}

/// Collects regular file paths and sizes from a local model directory under `profile` (`V1_0` or
/// Packing Standard `V1_1`), optionally excluding non-standalone auxiliary `-imatrix.gguf` / draft /
/// MTP calibration artifacts while always refusing symlinks and private-key/secret files.
pub fn collect_local_dir_for_packing_with_options(
    dir: &Path,
    profile: PackingProfile,
    exclude_auxiliary_gguf: bool,
) -> Result<LocalPackCollectionReport, OpenFaceError> {
    struct Walker<'a> {
        root: &'a Path,
        profile: PackingProfile,
        exclude_auxiliary_gguf: bool,
        visited: std::collections::BTreeSet<PathBuf>,
        files: Vec<(String, PathBuf, u64)>,
        excluded_aux: Vec<String>,
        excluded_non_canon: usize,
    }
    impl Walker<'_> {
        fn walk(&mut self, cur: &Path) -> Result<(), OpenFaceError> {
            let canon = fs::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
            if !self.visited.insert(canon) { return Ok(()); }
            let mut entries: Vec<_> = fs::read_dir(cur).map_err(|e| OpenFaceError::Io(e.to_string()))?
                .collect::<Result<_, _>>().map_err(|e| OpenFaceError::Io(e.to_string()))?;
            entries.sort_by_key(|e| e.file_name());
            for ent in entries {
                let path = ent.path();
                let rel = path.strip_prefix(self.root).map_err(|e| OpenFaceError::Io(e.to_string()))?
                    .to_string_lossy().replace('\\', "/");
                let meta = fs::symlink_metadata(&path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
                if meta.is_dir() {
                    if should_exclude_from_pack_for_profile(self.profile, &rel) {
                        self.excluded_non_canon = self.excluded_non_canon.saturating_add(1);
                        continue;
                    }
                    if meta.file_type().is_symlink() {
                        return Err(OpenFaceError::InvalidPayload(format!("symlinks are not allowed when packing '{rel}'")));
                    }
                    self.walk(&path)?;
                } else if meta.file_type().is_symlink() {
                    if should_exclude_from_pack_for_profile(self.profile, &rel) {
                        self.excluded_non_canon = self.excluded_non_canon.saturating_add(1);
                        continue;
                    }
                    return Err(OpenFaceError::InvalidPayload(format!("symlinks are not allowed when packing '{rel}'")));
                } else if meta.is_file() {
                    if is_sensitive_secret_file(&rel) {
                        return Err(OpenFaceError::InvalidPayload(format!(
                            "refusing to pack sensitive key or secret file '{rel}' into a public torrent"
                        )));
                    }
                    if should_exclude_from_pack_for_profile(self.profile, &rel) {
                        self.excluded_non_canon = self.excluded_non_canon.saturating_add(1);
                        continue;
                    }
                    if self.exclude_auxiliary_gguf && is_auxiliary_gguf_path(&rel) {
                        self.excluded_aux.push(rel);
                        continue;
                    }
                    validate_safe_relative_path(&rel).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
                    self.files.push((rel, path, meta.len()));
                }
            }
            Ok(())
        }
    }
    let mut walker = Walker {
        root: dir,
        profile,
        exclude_auxiliary_gguf,
        visited: std::collections::BTreeSet::new(),
        files: Vec::new(),
        excluded_aux: Vec::new(),
        excluded_non_canon: 0,
    };
    walker.walk(dir)?;
    walker.files.sort_by(|a, b| compare_canonical_paths(&a.0, &b.0));
    walker.excluded_aux.sort_by(|a, b| compare_canonical_paths(a, b));
    Ok(LocalPackCollectionReport {
        packing_profile: profile,
        files: walker.files,
        excluded_auxiliary_gguf: walker.excluded_aux,
        excluded_non_canonical_count: walker.excluded_non_canon,
    })
}

/// Legacy v1.0 directory collector preserving exact OpenFace Spec v1.0 exclusion semantics.
pub fn collect_local_dir_for_packing(dir: &Path) -> Result<Vec<(String, PathBuf, u64)>, OpenFaceError> {
    collect_local_dir_for_packing_with_options(dir, PackingProfile::V1_0, false).map(|r| r.files)
}

/// Deterministic task-category classifier shared across SQLite FTS5 local catalog search and live
/// mirror browse (`chat`, `coding`, `vision`, `audio`, `embeddings`, `image`, `dataset`).
pub fn classify_repo_category(repo_type: &str, repo_id: &str, summary: &str, tags: &[String]) -> &'static str {
    if repo_type.eq_ignore_ascii_case("dataset") {
        return "dataset";
    }
    let hay = format!(
        "{} {} {}",
        repo_id.to_ascii_lowercase(),
        summary.to_ascii_lowercase(),
        tags.iter().map(|t| t.to_ascii_lowercase()).collect::<Vec<_>>().join(" ")
    );
    if ["embed", "bge-", "e5-", "rerank", "sentence-transformers"].iter().any(|k| hay.contains(k)) {
        "embeddings"
    } else if ["whisper", "parakeet", "tts", "kokoro", "audio", "speech", "asr"]
        .iter()
        .any(|k| hay.contains(k))
    {
        "audio"
    } else if [
        "flux",
        "sdxl",
        "stable-diffusion",
        "diffusers",
        "text-to-image",
        "video",
        "wan2",
        "ltx",
    ]
    .iter()
    .any(|k| hay.contains(k))
    {
        "image"
    } else if [
        "vision",
        "-vl",
        "vl-",
        "llava",
        "pixtral",
        "ocr",
        "multimodal",
        "image-text",
    ]
    .iter()
    .any(|k| hay.contains(k))
    {
        "vision"
    } else if ["coder", "code", "codestral", "starcoder", "deepseek-coder", "devstral"]
        .iter()
        .any(|k| hay.contains(k))
    {
        "coding"
    } else {
        "chat"
    }
}

pub const MAX_PREVIEW_BYTES: usize = 512 * 1024;
const MAX_PREVIEW_CACHE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ENDANGERED_SLIM_BYTES: usize = 2 * 1024 * 1024;

/// Strict text/code preview allowlist matching `openface/cmd/openface-api/preview.go`.
pub fn is_previewable_text_path(rel_path: &str) -> bool {
    if validate_safe_relative_path(rel_path).is_err() {
        return false;
    }
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let base_lower = base.to_ascii_lowercase();
    if matches!(base_lower.as_str(), "readme" | "license" | "notice" | ".gitattributes") {
        return true;
    }
    let Some(ext) = Path::new(&base_lower).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext,
        "md" | "txt" | "json" | "py" | "yaml" | "yml" | "jinja" | "cfg" | "toml" | "ini" | "sh" | "rst" | "csv"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceFilePreview {
    pub repo_id: String,
    pub revision: String,
    pub path: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub verified: bool,
    pub from_cache: bool,
    pub is_python_code: bool,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

struct PreviewLruCache {
    entries: std::collections::VecDeque<(String, OpenFaceFilePreview)>,
    total_bytes: usize,
}

impl PreviewLruCache {
    fn get(&mut self, key: &str) -> Option<OpenFaceFilePreview> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, mut v) = self.entries.remove(pos)?;
        v.from_cache = true;
        self.entries.push_back((k, v.clone()));
        Some(v)
    }

    fn insert(&mut self, key: String, val: OpenFaceFilePreview) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key)
            && let Some((_, old)) = self.entries.remove(pos)
        {
            self.total_bytes = self.total_bytes.saturating_sub(old.content.len());
        }
        let sz = val.content.len();
        while self.total_bytes.saturating_add(sz) > MAX_PREVIEW_CACHE_BYTES
            && let Some((_, evicted)) = self.entries.pop_front()
        {
            self.total_bytes = self.total_bytes.saturating_sub(evicted.content.len());
        }
        if sz <= MAX_PREVIEW_CACHE_BYTES {
            self.total_bytes = self.total_bytes.saturating_add(sz);
            self.entries.push_back((key, val));
        }
    }
}

fn preview_cache() -> &'static std::sync::Mutex<PreviewLruCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<PreviewLruCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        std::sync::Mutex::new(PreviewLruCache {
            entries: std::collections::VecDeque::new(),
            total_bytes: 0,
        })
    })
}

fn try_read_verified_local_preview(
    data_dir: Option<&Path>,
    rel_path: &str,
    expected_sha256: &str,
) -> Option<Vec<u8>> {
    let dir = data_dir?;
    let journal = crate::coordinator::ModelDistributionCoordinator::read_journal(dir).ok()?;
    for inst in journal.installs.values() {
        let candidate = inst.payload_dir.join(rel_path);
        let Ok(meta) = fs::symlink_metadata(&candidate) else { continue };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_PREVIEW_BYTES as u64 {
            continue;
        }
        if let Ok(bytes) = fs::read(&candidate)
            && hex::encode(Sha256::digest(&bytes)).eq_ignore_ascii_case(expected_sha256)
        {
            return Some(bytes);
        }
    }
    None
}

#[derive(Debug, Clone, Copy)]
pub struct OpenFacePreviewRequest<'a> {
    pub data_dir: Option<&'a Path>,
    pub mirror_url: Option<&'a str>,
    pub repo_type: &'a str,
    pub repo_id: &'a str,
    pub revision: &'a str,
    pub subset: &'a str,
    pub rel_path: &'a str,
    pub expected_sha256: &'a str,
}

/// Fetches a single small text/code file (`README.md`, `config.json`, `*.py`, `LICENSE`) up to
/// 512 KiB, verifies `SHA-256(bytes) == expected_sha256` locally before returning text, and
/// enforces strict Cloak control-plane policy (zero clearnet fallback under Tor/`AnonCloud` or
/// `LocalOnly`, while still serving committed local files offline).
pub async fn fetch_verified_file_preview(
    req: OpenFacePreviewRequest<'_>,
    ctx: ControlPlaneContext<'_>,
) -> Result<OpenFaceFilePreview, OpenFaceError> {
    let OpenFacePreviewRequest {
        data_dir,
        mirror_url,
        repo_type,
        repo_id,
        revision,
        subset,
        rel_path,
        expected_sha256,
    } = req;
    if !is_previewable_text_path(rel_path) {
        return Err(OpenFaceError::InvalidPayload(format!(
            "File '{rel_path}' is not an allowed text/code preview type (binaries, HTML, SVG, and JS are blocked)."
        )));
    }
    let sha_lower = expected_sha256.trim().to_ascii_lowercase();
    if sha_lower.len() != 64 || !sha_lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OpenFaceError::InvalidPayload(
            "Preview verification requires a pinned 64-hex SHA-256 digest from the manifest.".into(),
        ));
    }
    let clean_repo = repo_id.trim();
    let mut parts = clean_repo.split('/');
    if !matches!((parts.next(), parts.next(), parts.next()), (Some(o), Some(r), None) if !o.is_empty() && !r.is_empty())
        || clean_repo.contains("..")
    {
        return Err(OpenFaceError::InvalidPayload("Invalid repository identifier.".into()));
    }
    let rtype = if repo_type.eq_ignore_ascii_case("dataset") { "dataset" } else { "model" };
    let cache_key = format!("{rtype}:{clean_repo}@{}:{rel_path}:{sha_lower}", revision.trim());
    if let Ok(mut cache) = preview_cache().lock()
        && let Some(hit) = cache.get(&cache_key)
    {
        return Ok(hit);
    }

    let mut raw_opt = try_read_verified_local_preview(data_dir, rel_path, &sha_lower);
    if raw_opt.is_none() {
        let tor_routed = ctx.via_tor || mirror_url_is_tor_onion(mirror_url);
        check_control_plane_policy(ctx.profile, ctx.offline_session_enforced, tor_routed, "OpenFace file preview")?;
        let mirror = validate_openface_mirror_url_with_tor(mirror_url, tor_routed)?;
        let client = build_control_plane_client(
            ctx.tor_socks_proxy,
            tor_routed,
            Duration::from_secs(if tor_routed { 35 } else { 15 }),
        )?;
        let candidates = mirror_candidates(&mirror, tor_routed);
        let mut q = url::Url::parse("https://placeholder.invalid/preview").expect("const");
        {
            let mut qp = q.query_pairs_mut();
            qp.append_pair("path", rel_path);
            if !subset.trim().is_empty() {
                qp.append_pair("subset", subset.trim());
            }
        }
        let path_and_query = format!(
            "/api/v1/preview/{rtype}/{clean_repo}?{}",
            q.query().unwrap_or("")
        );
        let mirror_res = get_with_mirror_failover(&client, &candidates, &path_and_query, &[]).await;
        match mirror_res {
            Ok((resp, _)) if resp.status().is_success() => {
                raw_opt = Some(read_bounded_bytes(resp, MAX_PREVIEW_BYTES).await?);
            }
            Ok((resp, winner)) if tor_routed => {
                return Err(OpenFaceError::Network(format!(
                    concat!(
                        "Preview is unavailable on Tor mirror {} ",
                        "(HTTP {}; .onion mirrors disable live preview to avoid clearnet correlation)."
                    ),
                    winner,
                    resp.status()
                )));
            }
            Ok((resp, _)) if !tor_routed && revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()) => {
                // Direct verified fallback to immutable Hugging Face commit URL ONLY on clearnet PrivateCloud.
                let hf_base = if rtype == "dataset" {
                    "https://huggingface.co/datasets"
                } else {
                    cloak_core::models::DEFAULT_HUGGINGFACE_BASE_URL
                };
                let mut hf_url = Url::parse(hf_base).expect("const HF base");
                {
                    let mut segs = hf_url.path_segments_mut().expect("HF path");
                    for s in clean_repo.split('/') { segs.push(s); }
                    segs.push("resolve");
                    segs.push(revision);
                    for s in rel_path.split('/') { segs.push(s); }
                }
                let mut cur = hf_url;
                let mut fetched = None;
                for _ in 0..=6 {
                    let r = client.get_pinned(&cur, &[]).await?;
                    if r.status().is_redirection()
                        && let Some(loc) = r.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok())
                    {
                        let next = cur.join(loc.trim()).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
                        cur = crate::fastfetch::validate_fastfetch_url(next.as_str(), false)?;
                        continue;
                    }
                    if r.status().is_success() {
                        fetched = Some(read_bounded_bytes(r, MAX_PREVIEW_BYTES).await?);
                    } else {
                        return Err(OpenFaceError::Network(format!(
                            "Preview unavailable from mirror (HTTP {}) and upstream (HTTP {})",
                            resp.status(),
                            r.status()
                        )));
                    }
                    break;
                }
                raw_opt = fetched;
            }
            Ok((resp, winner)) => {
                return Err(OpenFaceError::Network(format!(
                    "Preview request to {winner} returned HTTP {}",
                    resp.status()
                )));
            }
            Err(e) => return Err(e),
        }
    }

    let raw = raw_opt.ok_or_else(|| OpenFaceError::Network("Could not fetch file preview.".into()))?;
    let actual_sha = hex::encode(Sha256::digest(&raw));
    if !actual_sha.eq_ignore_ascii_case(&sha_lower) {
        return Err(OpenFaceError::VerificationFailed(format!(
            "Preview SHA-256 mismatch for '{rel_path}': expected {sha_lower}, got {actual_sha}"
        )));
    }
    if raw.contains(&0u8) {
        return Err(OpenFaceError::InvalidPayload(format!(
            "Preview for '{rel_path}' contains binary NUL bytes and cannot be displayed as text."
        )));
    }
    let content = String::from_utf8(raw)
        .map_err(|_| OpenFaceError::InvalidPayload(format!("Preview for '{rel_path}' is not valid UTF-8 text.")))?;
    let is_python_code = rel_path.to_ascii_lowercase().ends_with(".py");
    let preview = OpenFaceFilePreview {
        repo_id: clean_repo.to_string(),
        revision: revision.to_string(),
        path: rel_path.to_string(),
        size_bytes: content.len(),
        sha256: actual_sha,
        verified: true,
        from_cache: false,
        is_python_code,
        content,
        warning: is_python_code.then(|| {
            "This file contains Python code executed if trust_remote_code is enabled. Inspect every line before running.".into()
        }),
    };
    if let Ok(mut cache) = preview_cache().lock() {
        cache.insert(cache_key, preview.clone());
    }
    Ok(preview)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceEndangeredItem {
    pub repo_id: String,
    #[serde(default)]
    pub repo_type: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub total_size_bytes: u64,
    #[serde(default)]
    pub seeder_count: u64,
    #[serde(default)]
    pub infohash_v1: String,
    #[serde(default)]
    pub infohash_v2: String,
    #[serde(default)]
    pub magnet_uri: String,
    #[serde(default)]
    pub health: String,
    #[serde(default)]
    pub is_official_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typosquat_of: Option<String>,
    #[serde(default)]
    pub seeding_eligible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seeding_denial_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaceEndangeredResponse {
    pub mirror_url: String,
    pub via_tor: bool,
    pub total: usize,
    pub items: Vec<OpenFaceEndangeredItem>,
}

/// Fetches OpenFace's lightweight `/api/v1/swarm/endangered?slim=1` feed (capped at 2 MiB) for
/// Endangered Model Rescue (`< 3` seeders), enriching with official-org & permissive-SPDX checks.
pub async fn fetch_openface_endangered_slim(
    mirror_url: Option<&str>,
    limit: Option<u32>,
    ctx: ControlPlaneContext<'_>,
) -> Result<OpenFaceEndangeredResponse, OpenFaceError> {
    let tor_routed = ctx.via_tor || mirror_url_is_tor_onion(mirror_url);
    check_control_plane_policy(ctx.profile, ctx.offline_session_enforced, tor_routed, "OpenFace endangered swarm feed")?;
    let mirror = validate_openface_mirror_url_with_tor(mirror_url, tor_routed)?;
    let client = build_control_plane_client(
        ctx.tor_socks_proxy,
        tor_routed,
        Duration::from_secs(if tor_routed { 40 } else { 20 }),
    )?;
    let candidates = mirror_candidates(&mirror, tor_routed);
    let lim = limit.unwrap_or(50).clamp(1, 100);
    let path_and_query = format!("/api/v1/swarm/endangered?slim=1&limit={lim}");
    let (resp, winner) = get_with_mirror_failover(&client, &candidates, &path_and_query, &[]).await?;
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!(
            "endangered feed returned HTTP {} from {winner}",
            resp.status()
        )));
    }
    let body = read_bounded_bytes(resp, MAX_ENDANGERED_SLIM_BYTES).await?;
    let val: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| OpenFaceError::InvalidPayload(format!("invalid endangered feed JSON: {e}")))?;
    let raw_items = val
        .as_array()
        .or_else(|| val.get("items").and_then(serde_json::Value::as_array))
        .or_else(|| val.get("repos").and_then(serde_json::Value::as_array))
        .ok_or_else(|| OpenFaceError::InvalidPayload("endangered feed missing items array".into()))?;

    let mut items = Vec::with_capacity(raw_items.len());
    for entry in raw_items.iter().take(lim as usize) {
        let m = entry.get("manifest").unwrap_or(entry);
        let repo_id = m.get("repo_id").or_else(|| m.get("repoId")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if repo_id.is_empty() {
            continue;
        }
        let repo_type = m.get("repo_type").or_else(|| m.get("repoType")).and_then(|v| v.as_str()).unwrap_or("model").to_string();
        let revision = m.get("revision").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let lic = m.get("license").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let total_size_bytes = m.get("total_size_bytes").or_else(|| m.get("totalSizeBytes")).and_then(|v| v.as_u64()).unwrap_or(0);
        let seeder_count = entry.get("seeder_count").or_else(|| entry.get("seederCount")).and_then(|v| v.as_u64()).unwrap_or(0);
        let infohash_v1 = m.get("infohash_v1").or_else(|| m.get("infohashV1")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let infohash_v2 = m.get("infohash_v2").or_else(|| m.get("infohashV2")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let magnet_uri = m.get("magnet_uri").or_else(|| m.get("magnetUri")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let health = entry.get("health").and_then(|v| v.as_str()).unwrap_or("endangered").to_string();
        let (seeding_eligible, seeding_denial_reason) = match lic.as_deref() {
            Some(l) if is_permissive_spdx_for_seeding(l) => (true, None),
            other => (
                false,
                Some(format!(
                    "License '{}' is not in Cloak's permissive redistribution SPDX allowlist (download-only)",
                    other.unwrap_or("missing")
                )),
            ),
        };
        items.push(OpenFaceEndangeredItem {
            is_official_org: crate::orgs::is_official_org(&repo_id),
            typosquat_of: crate::orgs::typosquat_target(&repo_id),
            repo_id,
            repo_type,
            revision,
            license: lic,
            total_size_bytes,
            seeder_count,
            infohash_v1,
            infohash_v2,
            magnet_uri,
            health,
            seeding_eligible,
            seeding_denial_reason,
        });
    }
    Ok(OpenFaceEndangeredResponse {
        mirror_url: winner,
        via_tor: tor_routed,
        total: items.len(),
        items,
    })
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
                signature_v2_hex: None,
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
            only_files: None,
        }).await.unwrap();
        for _ in 0..80 { if seeder.stats().finished { break; } tokio::time::sleep(Duration::from_millis(50)).await; }
        let dl_dir = tempfile::tempdir().unwrap();
        let dl = RqbitTransport::start_session(TransferSessionSpec {
            mode: TransferMode::DownloadNoUpload, torrent_bytes: packed.torrent_bytes.clone(),
            target_dir: dl_dir.path().to_path_buf(), initial_peers: vec![seeder.listen_addr().unwrap()],
            approved_trackers: vec![], allow_dht: false, upload_limit_bps: None, download_limit_bps: None,
            seed_listen_addr: None, allow_loopback_peers_for_test: true,
            only_files: None,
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
