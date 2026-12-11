//! Noncircular artifact/transport contracts (`ART-01`..`ART-07`), rights decisions,
//! runtime qualification records, ModelTorrent compatibility, and offline local inspection.

use std::collections::{BTreeMap, BTreeSet};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

use crate::bencode::{ParsedTorrentV1, parse_v1_torrent_bytes, validate_safe_relative_path};
use crate::jcs::{JcsError, parse_uint64_decimal, sha256_prefixed_jcs};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ContractError {
    #[error("canonicalization error: {0}")]
    Jcs(#[from] JcsError),
    #[error("invalid artifact contract: {0}")]
    InvalidArtifact(String),
    #[error("invalid transport binding: {0}")]
    InvalidBinding(String),
    #[error("invalid redistribution rights decision: {0}")]
    InvalidRights(String),
    #[error("torrent verification failed: {0}")]
    TorrentMismatch(String),
    #[error("invalid magnet URI: {0}")]
    InvalidMagnet(String),
}

fn is_hex(s: &str, len: usize) -> bool { s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSourcePin {
    pub kind: String,        // e.g. "huggingface"
    pub repo_id: String,     // canonical "org/repo"
    pub revision_sha: String, // exact 40-hex commit SHA (never moving branch/tag)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFilePin {
    pub path: String,
    pub size_decimal: String,
    pub sha256: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeGroupSpec {
    pub id: String,
    pub required_paths: Vec<String>,
}

/// Noncircular content identity body (`ART-01`). Excludes its own `artifact_id` and all signatures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactContentV1 {
    pub schema_version: u32,
    pub immutable_sources: Vec<ArtifactSourcePin>,
    pub files: Vec<ArtifactFilePin>,
    pub runtime_groups: Vec<RuntimeGroupSpec>,
    pub declared_license_and_notice_paths: Vec<String>,
}

impl ArtifactContentV1 {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.schema_version != 1 { return Err(ContractError::InvalidArtifact("unsupported schema_version".into())); }
        if self.immutable_sources.is_empty() { return Err(ContractError::InvalidArtifact("at least one immutable source required".into())); }
        for src in &self.immutable_sources {
            if src.kind == "huggingface" && !is_hex(&src.revision_sha, 40) {
                return Err(ContractError::InvalidArtifact(format!("HF source '{}' must pin full 40-hex lowercase commit SHA", src.repo_id)));
            }
        }
        if self.files.is_empty() { return Err(ContractError::InvalidArtifact("files cannot be empty".into())); }
        let mut seen = BTreeSet::new();
        for f in &self.files {
            validate_safe_relative_path(&f.path).map_err(|e| ContractError::InvalidArtifact(e.to_string()))?;
            let _ = parse_uint64_decimal(&f.size_decimal)?;
            if !is_hex(&f.sha256, 64) { return Err(ContractError::InvalidArtifact(format!("invalid sha256 for '{}'", f.path))); }
            if !seen.insert(f.path.clone()) { return Err(ContractError::InvalidArtifact(format!("duplicate file path '{}'", f.path))); }
        }
        if self.runtime_groups.is_empty() { return Err(ContractError::InvalidArtifact("at least one runtime group required".into())); }
        for g in &self.runtime_groups {
            if g.id.trim().is_empty() || g.required_paths.is_empty() {
                return Err(ContractError::InvalidArtifact("runtime group must have id and required_paths".into()));
            }
            for rp in &g.required_paths {
                if !seen.contains(rp) { return Err(ContractError::InvalidArtifact(format!("runtime group '{}' references unknown file '{rp}'", g.id))); }
            }
        }
        Ok(())
    }
    /// Noncircular `artifact_id = "sha256:" + SHA256(JCS(ArtifactContentV1))`.
    pub fn artifact_id(&self) -> Result<String, ContractError> {
        self.validate()?;
        Ok(sha256_prefixed_jcs(self)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentPathMappingEntry {
    pub torrent_path: String,
    pub artifact_path: String,
    pub length_decimal: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginPolicy {
    pub allowed_https_origins: Vec<String>,
    pub allow_approved_cdn_redirects: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryPolicy {
    pub approved_trackers: Vec<String>,
    pub allow_dht: bool,
    pub allow_pex: bool,
    pub allow_lsd: bool,
    pub allow_port_mapping: bool,
}

/// Noncircular transport binding (`ART-01`, `ART-04`, `TRN-01`). Binds BOTH exact metainfo and raw info dict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportBindingV1 {
    pub schema_version: u32,
    pub artifact_id: String,
    pub group_id: String,
    pub metainfo_sha256: String,
    pub metainfo_length_decimal: String,
    pub raw_info_sha256: String,
    pub raw_info_length_decimal: String,
    pub infohash_v1: String,
    /// Complete 1:1 mapping in EXACT raw torrent file order for v1 piece accounting (`ART-04`).
    pub torrent_to_artifact_path_mapping: Vec<TorrentPathMappingEntry>,
    pub approved_metadata_urls: Vec<String>,
    pub approved_origin_policy: OriginPolicy,
    pub allowed_discovery_policy: DiscoveryPolicy,
}

impl TransportBindingV1 {
    pub fn validate(&self, artifact: &ArtifactContentV1) -> Result<(), ContractError> {
        if self.schema_version != 1 { return Err(ContractError::InvalidBinding("unsupported schema_version".into())); }
        let expected_art_id = artifact.artifact_id()?;
        if self.artifact_id != expected_art_id {
            return Err(ContractError::InvalidBinding("binding artifact_id does not match ArtifactContentV1".into()));
        }
        let group = artifact.runtime_groups.iter().find(|g| g.id == self.group_id)
            .ok_or_else(|| ContractError::InvalidBinding(format!("unknown runtime group '{}'", self.group_id)))?;
        if !is_hex(&self.metainfo_sha256, 64) || !is_hex(&self.raw_info_sha256, 64) || !is_hex(&self.infohash_v1, 40) {
            return Err(ContractError::InvalidBinding("invalid metainfo/raw_info/infohash digest".into()));
        }
        let _ = parse_uint64_decimal(&self.metainfo_length_decimal)?;
        let _ = parse_uint64_decimal(&self.raw_info_length_decimal)?;
        let art_files: BTreeMap<&str, u64> = artifact.files.iter()
            .map(|f| Ok((f.path.as_str(), parse_uint64_decimal(&f.size_decimal)?)))
            .collect::<Result<_, ContractError>>()?;
        let mut mapped_t = BTreeSet::new();
        let mut mapped_a = BTreeSet::new();
        for m in &self.torrent_to_artifact_path_mapping {
            validate_safe_relative_path(&m.torrent_path).map_err(|e| ContractError::InvalidBinding(e.to_string()))?;
            let len = parse_uint64_decimal(&m.length_decimal)?;
            let expected_len = art_files.get(m.artifact_path.as_str())
                .ok_or_else(|| ContractError::InvalidBinding(format!("mapping references unknown artifact path '{}'", m.artifact_path)))?;
            if *expected_len != len {
                return Err(ContractError::InvalidBinding(format!("length mismatch for '{}': {len} != {expected_len}", m.artifact_path)));
            }
            if !mapped_t.insert(m.torrent_path.clone()) || !mapped_a.insert(m.artifact_path.clone()) {
                return Err(ContractError::InvalidBinding("duplicate or aliased mapping path".into()));
            }
        }
        // Every required runtime group file MUST be obtainable from this torrent payload (`ART-04`).
        for req in &group.required_paths {
            if !mapped_a.contains(req) {
                return Err(ContractError::InvalidBinding(format!("required runtime file '{req}' absent from torrent mapping")));
            }
        }
        Ok(())
    }
    pub fn binding_id(&self) -> Result<String, ContractError> { Ok(sha256_prefixed_jcs(self)?) }
}

/// Validates a parsed `.torrent` file byte-for-byte against an authenticated `TransportBindingV1` (`TRN-01`, `ART-04`).
pub fn validate_binding_against_torrent(binding: &TransportBindingV1, artifact: &ArtifactContentV1, parsed: &ParsedTorrentV1) -> Result<(), ContractError> {
    binding.validate(artifact)?;
    if parsed.metainfo_sha256 != binding.metainfo_sha256 || parsed.metainfo_length != parse_uint64_decimal(&binding.metainfo_length_decimal)? {
        return Err(ContractError::TorrentMismatch("full metainfo SHA-256 or length mismatch".into()));
    }
    if parsed.raw_info_sha256 != binding.raw_info_sha256
        || parsed.raw_info_length != parse_uint64_decimal(&binding.raw_info_length_decimal)?
        || parsed.infohash_v1 != binding.infohash_v1
    {
        return Err(ContractError::TorrentMismatch("raw info dictionary SHA-256, length, or infohash_v1 mismatch".into()));
    }
    let real_files = parsed.real_files();
    if real_files.len() != binding.torrent_to_artifact_path_mapping.len() {
        return Err(ContractError::TorrentMismatch("torrent file count differs from transport binding mapping".into()));
    }
    let mut sum: u64 = 0;
    for (tf, bm) in real_files.iter().zip(&binding.torrent_to_artifact_path_mapping) {
        let blen = parse_uint64_decimal(&bm.length_decimal)?;
        if tf.relative_path != bm.torrent_path || tf.length != blen {
            return Err(ContractError::TorrentMismatch(format!("file order/path/length mismatch at '{}'", tf.relative_path)));
        }
        sum = sum.checked_add(blen).ok_or_else(|| ContractError::TorrentMismatch("total length overflow".into()))?;
    }
    if sum != parsed.total_length {
        return Err(ContractError::TorrentMismatch("checked total payload length mismatch".into()));
    }
    Ok(())
}

/// Locally derived verification authority (`ART-03`). Never trust a caller-supplied trust badge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthContext {
    pub verified_regents_tuf_targets: bool,
    pub verified_publisher_key_id: Option<String>,
    pub metadata_version: u64,
    pub metadata_fresh: bool,
    pub revoked_or_blocked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustBadge { PublisherSigned, RegentsCurated, OpenFaceWitnessAttested, UnknownExternalInspectOnly }

pub fn derive_trust_badge(ctx: &AuthContext) -> TrustBadge {
    if ctx.revoked_or_blocked { return TrustBadge::UnknownExternalInspectOnly; }
    if ctx.verified_publisher_key_id.is_some() && ctx.verified_regents_tuf_targets { return TrustBadge::PublisherSigned; }
    if ctx.verified_regents_tuf_targets { return TrustBadge::RegentsCurated; }
    TrustBadge::UnknownExternalInspectOnly
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RedistributionScope { Prohibited, DownloadOnlyNoSeeding, CuratedPublicSwarm }

/// Explicit exact-artifact redistribution rights decision (`ART-05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedistributionRightsDecision {
    pub schema_version: u32,
    pub artifact_id: String,
    pub spdx_expression: String,
    pub source_gated: bool,
    pub evidence_urls_and_revisions: Vec<String>,
    pub required_notice_paths: Vec<String>,
    pub allowed_scope: RedistributionScope,
    pub reviewer: String,
    pub decision_revision: u64,
}

const ALLOWED_CURATED_SPDX: &[&str] = &["Apache-2.0", "MIT", "BSD-3-Clause", "BSD-2-Clause", "CC-BY-4.0", "CC-BY-SA-4.0"];

pub fn is_permissive_spdx_for_seeding(spdx: &str) -> bool {
    let trimmed = spdx.trim();
    !trimmed.is_empty()
        && !trimmed.eq_ignore_ascii_case("other")
        && !trimmed.eq_ignore_ascii_case("unspecified")
        && ALLOWED_CURATED_SPDX.iter().any(|allowed| allowed.eq_ignore_ascii_case(trimmed))
}

pub fn audit_pickle_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut flagged: Vec<String> = paths
        .into_iter()
        .filter(|p| {
            let lower = p.to_ascii_lowercase();
            [".pkl", ".pickle", ".bin", ".pt", ".pth", ".ckpt", ".joblib"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        })
        .map(str::to_string)
        .collect();
    flagged.sort();
    flagged
}

impl RedistributionRightsDecision {
    pub fn allows_curated_sharing(&self, artifact: &ArtifactContentV1) -> Result<bool, ContractError> {
        let expected_id = artifact.artifact_id()?;
        if self.schema_version != 1 || self.artifact_id != expected_id {
            return Err(ContractError::InvalidRights("rights decision does not match artifact_id".into()));
        }
        if self.source_gated || self.allowed_scope != RedistributionScope::CuratedPublicSwarm { return Ok(false); }
        if !is_permissive_spdx_for_seeding(&self.spdx_expression) {
            return Ok(false);
        }
        if self.evidence_urls_and_revisions.is_empty() || self.reviewer.trim().is_empty() || self.decision_revision == 0 {
            return Ok(false);
        }
        let present: BTreeSet<&str> = artifact.files.iter().map(|f| f.path.as_str()).collect();
        if self.required_notice_paths.is_empty() || !self.required_notice_paths.iter().all(|p| present.contains(p.as_str())) {
            return Ok(false);
        }
        Ok(true)
    }
}

/// Platform/runtime inference qualification record (`ART-06`), strictly separate from content identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeQualificationRecord {
    pub schema_version: u32,
    pub artifact_id: String,
    pub group_id: String,
    pub os: String,
    pub arch: String,
    pub runtime_pack: String,
    pub runtime_version: String,
    pub model_config_summary: String,
    pub passed_checks: Vec<String>,
    pub qualified_at: DateTime<Utc>,
}

/// ModelTorrent `modeltorrent.json` interoperability record (`ART-04`).
/// Self-consistent metadata only; never establishes trust or redefines swarm identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTorrentCompatFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelTorrentCompatManifest {
    pub version: u32,
    pub name: String,
    #[serde(default)] pub repo: Option<String>,
    #[serde(default)] pub revision: Option<String>,
    #[serde(default)] pub license: Option<String>,
    pub files: Vec<ModelTorrentCompatFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTorrentInspection {
    pub name: String,
    pub infohash_v1: String,
    pub infohash_v2: Option<String>,
    pub is_hybrid_v2: bool,
    pub padding_file_count: usize,
    pub metainfo_sha256: String,
    pub raw_info_sha256: String,
    pub total_bytes_decimal: String,
    pub file_count: usize,
    pub files: Vec<TorrentPathMappingEntry>,
    pub announce_urls: Vec<String>,
    pub webseed_urls: Vec<String>,
    pub pickle_warning_files: Vec<String>,
    pub matched_binding_id: Option<String>,
    pub trust_badge: TrustBadge,
    pub install_permitted: bool,
}

/// 100% offline local `.torrent` inspection (ZERO sockets, `AUTH-03`, `ART-07`).
pub fn inspect_local_torrent_bytes(
    raw: &[u8],
    known_bindings: &[(TransportBindingV1, ArtifactContentV1, AuthContext)],
) -> Result<LocalTorrentInspection, ContractError> {
    let parsed = parse_v1_torrent_bytes(raw).map_err(|e| ContractError::TorrentMismatch(e.to_string()))?;
    let mut matched_binding_id = None;
    let mut trust_badge = TrustBadge::UnknownExternalInspectOnly;
    let mut install_permitted = false;
    for (binding, artifact, auth) in known_bindings {
        if validate_binding_against_torrent(binding, artifact, &parsed).is_ok() {
            let badge = derive_trust_badge(auth);
            if badge != TrustBadge::UnknownExternalInspectOnly {
                matched_binding_id = Some(binding.binding_id()?);
                trust_badge = badge;
                install_permitted = true;
                break;
            }
        }
    }
    let real_files: Vec<TorrentPathMappingEntry> = parsed.files.iter()
        .filter(|f| !f.is_padding)
        .map(|f| TorrentPathMappingEntry {
            torrent_path: f.relative_path.clone(), artifact_path: f.relative_path.clone(), length_decimal: f.length.to_string(),
        })
        .collect();
    let pickle_warning_files = audit_pickle_paths(real_files.iter().map(|f| f.torrent_path.as_str()));
    Ok(LocalTorrentInspection {
        name: parsed.name,
        infohash_v1: parsed.infohash_v1,
        infohash_v2: parsed.infohash_v2,
        is_hybrid_v2: parsed.is_hybrid_v2,
        padding_file_count: parsed.padding_file_count,
        metainfo_sha256: parsed.metainfo_sha256,
        raw_info_sha256: parsed.raw_info_sha256,
        total_bytes_decimal: parsed.total_length.to_string(),
        file_count: real_files.len(),
        files: real_files,
        announce_urls: parsed.announce_urls,
        webseed_urls: parsed.webseed_urls,
        pickle_warning_files,
        matched_binding_id,
        trust_badge,
        install_permitted,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMagnetInspection {
    pub infohash_v1: String,
    pub infohash_v2: Option<String>,
    pub is_hybrid_v2: bool,
    pub display_name: Option<String>,
    pub tracker_hints: Vec<String>,
    pub webseed_hints: Vec<String>,
    pub exact_length_hint: Option<String>,
    pub matched_binding_id: Option<String>,
    pub trust_badge: TrustBadge,
    pub note: String,
}

/// 100% offline local magnet URI inspection supporting ModelTorrent v1 and OpenFace hybrid v1+v2 magnets (ZERO sockets).
pub fn inspect_magnet_uri(
    uri: &str,
    known_bindings: &[(TransportBindingV1, AuthContext)],
) -> Result<LocalMagnetInspection, ContractError> {
    let parsed = Url::parse(uri.trim()).map_err(|e| ContractError::InvalidMagnet(e.to_string()))?;
    if parsed.scheme() != "magnet" { return Err(ContractError::InvalidMagnet("expected magnet: scheme".into())); }
    let mut infohash_v1: Option<String> = None;
    let mut infohash_v2: Option<String> = None;
    let mut display_name = None;
    let mut tracker_hints = Vec::new();
    let mut webseed_hints = Vec::new();
    let mut exact_length_hint = None;
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "xt" => {
                if let Some(hex_part) = v.strip_prefix("urn:btih:") {
                    let lower = hex_part.trim().to_ascii_lowercase();
                    if is_hex(&lower, 40) { infohash_v1 = Some(lower); }
                    else { return Err(ContractError::InvalidMagnet("invalid 40-hex v1 btih topic".into())); }
                } else if let Some(hex_part) = v.strip_prefix("urn:btmh:1220") {
                    let lower = hex_part.trim().to_ascii_lowercase();
                    if is_hex(&lower, 64) { infohash_v2 = Some(lower); }
                    else { return Err(ContractError::InvalidMagnet("invalid 64-hex BEP-52 btmh:1220 topic".into())); }
                }
            }
            "dn" if display_name.is_none() => display_name = Some(v.into_owned()),
            "tr" => tracker_hints.push(v.into_owned()),
            "ws" => webseed_hints.push(v.into_owned()),
            "xl" => exact_length_hint = Some(v.into_owned()),
            _ => {}
        }
    }
    let ih = infohash_v1.ok_or_else(|| ContractError::InvalidMagnet("missing xt=urn:btih:<40-hex> (v1 or hybrid v1+v2 required)".into()))?;
    let is_hybrid_v2 = infohash_v2.is_some();
    let mut matched_binding_id = None;
    let mut trust_badge = TrustBadge::UnknownExternalInspectOnly;
    for (binding, auth) in known_bindings {
        if binding.infohash_v1 == ih {
            let badge = derive_trust_badge(auth);
            if badge != TrustBadge::UnknownExternalInspectOnly {
                matched_binding_id = Some(binding.binding_id()?);
                trust_badge = badge;
                break;
            }
        }
    }
    Ok(LocalMagnetInspection {
        infohash_v1: ih,
        infohash_v2,
        is_hybrid_v2,
        display_name,
        tracker_hints,
        webseed_hints,
        exact_length_hint,
        matched_binding_id,
        trust_badge,
        note: "Offline URI inspection only. Tracker & WebSeed hints are untrusted and do not authorize connections; no file inventory is claimed without an authenticated .torrent.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bencode::{build_v1_torrent_bytes, parse_v1_torrent_bytes};
    use sha2::{Digest, Sha256};

    #[test]
    fn noncircular_ids_binding_rights_and_inspect_only_enforced() {
        let w = b"synthetic-gguf-weights-payload";
        let lic = b"Apache License 2.0";
        let torrent = build_v1_torrent_bytes("smol-demo", &[("smol.gguf", w), ("LICENSE", lic)], 16_384, Some("https://tracker.example/announce")).unwrap();
        let parsed = parse_v1_torrent_bytes(&torrent).unwrap();
        let art = ArtifactContentV1 {
            schema_version: 1,
            immutable_sources: vec![ArtifactSourcePin { kind: "huggingface".into(), repo_id: "org/smol".into(), revision_sha: "593b5a2e04c8f3e4ee880263f93e0bd2901ad47f".into() }],
            files: vec![
                ArtifactFilePin { path: "LICENSE".into(), size_decimal: lic.len().to_string(), sha256: hex::encode(Sha256::digest(lic)), role: "notice".into() },
                ArtifactFilePin { path: "smol.gguf".into(), size_decimal: w.len().to_string(), sha256: hex::encode(Sha256::digest(w)), role: "weights".into() },
            ],
            runtime_groups: vec![RuntimeGroupSpec { id: "gguf-q8".into(), required_paths: vec!["smol.gguf".into()] }],
            declared_license_and_notice_paths: vec!["LICENSE".into()],
        };
        let art_id = art.artifact_id().unwrap();
        assert!(art_id.starts_with("sha256:"));
        let binding = TransportBindingV1 {
            schema_version: 1,
            artifact_id: art_id.clone(),
            group_id: "gguf-q8".into(),
            metainfo_sha256: parsed.metainfo_sha256.clone(),
            metainfo_length_decimal: parsed.metainfo_length.to_string(),
            raw_info_sha256: parsed.raw_info_sha256.clone(),
            raw_info_length_decimal: parsed.raw_info_length.to_string(),
            infohash_v1: parsed.infohash_v1.clone(),
            torrent_to_artifact_path_mapping: vec![
                TorrentPathMappingEntry { torrent_path: "smol.gguf".into(), artifact_path: "smol.gguf".into(), length_decimal: w.len().to_string() },
                TorrentPathMappingEntry { torrent_path: "LICENSE".into(), artifact_path: "LICENSE".into(), length_decimal: lic.len().to_string() },
            ],
            approved_metadata_urls: vec!["https://regents.sh/cloak/catalog/smol.torrent".into()],
            approved_origin_policy: OriginPolicy { allowed_https_origins: vec!["https://huggingface.co".into()], allow_approved_cdn_redirects: true },
            allowed_discovery_policy: DiscoveryPolicy { approved_trackers: vec!["https://tracker.example/announce".into()], allow_dht: false, allow_pex: false, allow_lsd: false, allow_port_mapping: false },
        };
        validate_binding_against_torrent(&binding, &art, &parsed).unwrap();
        // Unknown torrent without trusted AuthContext is Inspect Only (`ART-07`).
        let unverified = inspect_local_torrent_bytes(&torrent, &[]).unwrap();
        assert_eq!(unverified.trust_badge, TrustBadge::UnknownExternalInspectOnly);
        assert!(!unverified.install_permitted);
        // Curated binding with verified TUF AuthContext resolves as RegentsCurated.
        let auth = AuthContext { verified_regents_tuf_targets: true, verified_publisher_key_id: None, metadata_version: 2, metadata_fresh: true, revoked_or_blocked: false };
        let verified = inspect_local_torrent_bytes(&torrent, &[(binding.clone(), art.clone(), auth.clone())]).unwrap();
        assert_eq!(verified.trust_badge, TrustBadge::RegentsCurated);
        assert!(verified.install_permitted);
        // Rights gate fails closed on gated/other/missing notice and passes with complete evidence (`ART-05`).
        let mut rights = RedistributionRightsDecision {
            schema_version: 1, artifact_id: art_id, spdx_expression: "Apache-2.0".into(), source_gated: false,
            evidence_urls_and_revisions: vec!["https://huggingface.co/org/smol/commit/593b5a2e04c8f3e4ee880263f93e0bd2901ad47f".into()],
            required_notice_paths: vec!["LICENSE".into()], allowed_scope: RedistributionScope::CuratedPublicSwarm,
            reviewer: "regents-release".into(), decision_revision: 1,
        };
        assert!(rights.allows_curated_sharing(&art).unwrap());
        rights.source_gated = true; assert!(!rights.allows_curated_sharing(&art).unwrap());
        rights.source_gated = false; rights.spdx_expression = "other".into(); assert!(!rights.allows_curated_sharing(&art).unwrap());
        // Offline magnet inspection matches infohash without inventing files.
        let mag = inspect_magnet_uri(&format!("magnet:?xt=urn:btih:{}&dn=smol&tr=http://evil.invalid", parsed.infohash_v1), &[(binding, auth)]).unwrap();
        assert_eq!(mag.trust_badge, TrustBadge::RegentsCurated);
        assert_eq!(mag.tracker_hints, vec!["http://evil.invalid"]);
    }
}
