//! Live Pirate Face (`pirateface.co` / `pirateface/pirateface_cli`) API client,
//! Spotlight seeding campaigns, multi-quant lookup, `/api/files/by-sha256` reverse lookup,
//! and verified-first Cloak contract translation.
//!
//! Security boundary: Pirate Face community listings do NOT carry OpenFace Ed25519 witness
//! attestations. Cloak verifies every file's SHA-256 and `.torrent` infohash locally, labels
//! provenance honestly (`CommunityCatalogSha256Verified` or `OpenFaceWitnessAttested` when
//! cross-verified in Cloak's local OpenFace snapshot), enforces `disable_upload: true` during
//! download, runs inside OS Seatbelt/Landlock confinement, and requires permissive SPDX + explicit
//! consent before any seeding begins.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::bencode::{parse_v1_torrent_bytes, validate_safe_relative_path};
use crate::contracts::{
    ModelTorrentCompatManifest, RedistributionRightsDecision, RedistributionScope, TrustBadge,
    is_permissive_spdx_for_seeding,
};
use crate::openface::{
    ControlPlaneContext, MAX_OPENFACE_JSON_BYTES, MAX_OPENFACE_TORRENT_BYTES,
    OPENFACE_SCHEMA_VERSION, OpenFaceAuditedItem, OpenFaceCatalogEntry, OpenFaceError,
    OpenFaceFileEntry, OpenFaceManifest, OpenFaceSecurityAudit, OpenFaceVerifiedPackage,
    VerifiedTorrentArtifacts, build_control_plane_client, build_verified_torrent_artifacts,
    check_control_plane_policy, detect_torrent_packing_profile, is_auxiliary_gguf_path,
    is_runnable_gguf_weight_path, read_bounded_bytes, validate_control_plane_base_url,
};
use crate::snapshot::{
    SnapshotFileHit, VerifiedSnapshotManifest, find_in_local_snapshot_by_sha256,
    snapshot_match_for_files, snapshot_matches_maker, snapshot_matches_spotlight,
    verified_manifests_in_local_snapshot,
};

pub const DEFAULT_PIRATEFACE_API: &str = "https://pirateface.co";
pub const PIRATEFACE_DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.pirateface.co:6969/announce",
    "http://tracker.pirateface.co:6969/announce",
];

/// Pirate Face `PACKING_SPEC.md` piece length formula: power of 2 in `256 KiB..256 MiB`,
/// choosing the smallest size keeping the torrent at or below 2,000 pieces.
pub fn canonical_pirateface_piece_length(total_bytes: u64) -> u64 {
    const MIN_PIECE: u64 = 256 * 1024;
    const MAX_PIECE: u64 = 256 * 1024 * 1024;
    let mut piece = MIN_PIECE;
    while piece < MAX_PIECE && total_bytes.div_ceil(piece) > 2_000 {
        piece *= 2;
    }
    piece
}

pub fn validate_pirateface_api_url_with_tor(raw: Option<&str>, via_tor: bool) -> Result<String, OpenFaceError> {
    validate_control_plane_base_url(raw, DEFAULT_PIRATEFACE_API, via_tor, false, "Pirate Face API")
}

pub fn validate_pirateface_api_url(raw: Option<&str>) -> Result<String, OpenFaceError> {
    validate_pirateface_api_url_with_tor(raw, false)
}

/// Strictly validates a Pirate Face API relative `.torrent` path against `base`,
/// rejecting scheme-relative `//`, traversal `..`, percent-encoded traversal (`%2e`), `@`, `\`,
/// `?`, `#`, whitespace/control chars, cross-origin redirects, or paths outside `/api/torrents/`.
pub fn validate_pirateface_torrent_url(base: &str, raw_rel: &str) -> Result<String, OpenFaceError> {
    let Some(tail) = raw_rel.strip_prefix("/api/torrents/") else {
        return Err(OpenFaceError::InvalidPayload(format!(
            "Pirate Face .torrent path must start with /api/torrents/ (got '{raw_rel}')"
        )));
    };
    if tail.is_empty()
        || raw_rel.contains("//")
        || raw_rel.contains("..")
        || !tail
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
    {
        return Err(OpenFaceError::InvalidPayload(format!(
            "Pirate Face returned unsafe .torrent path '{raw_rel}'"
        )));
    }
    let base_url = Url::parse(base).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let joined = base_url
        .join(raw_rel)
        .map_err(|e| OpenFaceError::InvalidPayload(format!("invalid Pirate Face .torrent URL: {e}")))?;
    if joined.scheme() != base_url.scheme()
        || joined.host() != base_url.host()
        || joined.port_or_known_default() != base_url.port_or_known_default()
        || !joined.username().is_empty()
        || joined.password().is_some()
        || joined.query().is_some()
        || joined.fragment().is_some()
        || !joined.path().starts_with("/api/torrents/")
        || joined.path().contains("..")
    {
        return Err(OpenFaceError::InvalidPayload(
            "Pirate Face .torrent URL escaped base origin or /api/torrents/ prefix.".into(),
        ));
    }
    Ok(joined.into())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHomeResponse {
    #[serde(default)] spotlights: Vec<RawSpotlight>,
    #[serde(default)] needs_seeders: Vec<RawNeedsSeeder>,
    #[serde(default)] makers: Vec<RawMaker>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSpotlight {
    repo_id: String,
    #[serde(default)] infohash: String,
    #[serde(default)] magnet: String,
    #[serde(default)] license: Option<String>,
    #[serde(default)] seeders: u64,
    #[serde(default)] size_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNeedsSeeder {
    repo_id: String,
    #[serde(default)] count: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMaker {
    id: String,
    #[serde(default)] author: String,
    #[serde(default)] name: String,
    #[serde(default)] license: Option<String>,
    #[serde(default)] param_label: String,
    #[serde(default)] size_bytes: u64,
    #[serde(default)] size_label: String,
    #[serde(default)] format: String,
    #[serde(default)] revision: String,
    #[serde(default)] seed: u64,
    #[serde(default)] leech: u64,
    #[serde(default)] tracker_seeders: u64,
    #[serde(default)] dht_seeders: u64,
    #[serde(default)] hf_backed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceSpotlight {
    pub repo_id: String,
    pub infohash: String,
    pub magnet: String,
    pub license: Option<String>,
    pub seeders: u64,
    pub target_seeders: u64,
    pub progress_pct: u8,
    pub size_bytes: u64,
    pub seeding_eligible: bool,
    pub openface_witness_verified: bool,
    #[serde(default)]
    pub is_official_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typosquat_of: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceNeedsSeeder {
    pub repo_id: String,
    pub request_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceMakerModel {
    pub repo_id: String,
    pub author: String,
    pub name: String,
    pub license: Option<String>,
    pub param_label: String,
    pub size_bytes: u64,
    pub size_label: String,
    pub format: String,
    pub revision: String,
    pub seeders: u64,
    pub leechers: u64,
    pub tracker_seeders: u64,
    pub dht_seeders: u64,
    pub hf_backed: bool,
    pub openface_witness_verified: bool,
    #[serde(default)]
    pub is_official_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typosquat_of: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceHomeResponse {
    pub api_base: String,
    pub via_tor: bool,
    pub spotlights: Vec<PirateFaceSpotlight>,
    pub needs_seeders: Vec<PirateFaceNeedsSeeder>,
    pub makers: Vec<PirateFaceMakerModel>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceFileRef {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawQuantEntry {
    quant: String,
    #[serde(default)] revision: String,
    #[serde(default)] files: Vec<PirateFaceFileRef>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTorrentLookup {
    repo_id: String,
    revision: String,
    #[serde(default)] source: String,
    #[serde(default)] status: String,
    #[serde(default)] license: Option<String>,
    #[serde(default)] seeders: u64,
    #[serde(default)] leechers: u64,
    #[serde(default)] files: Vec<PirateFaceFileRef>,
    #[serde(default)] hf: bool,
    #[serde(default)] quant: Option<String>,
    #[serde(default)] quants: Vec<RawQuantEntry>,
    #[serde(default)] infohash: String,
    #[serde(default)] magnet: String,
    #[serde(default)] torrent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceQuantSummary {
    pub quant_id: String,
    pub label: String,
    pub revision: String,
    pub file_count: usize,
    pub weight_files: Vec<String>,
    pub pickle_warning_files: Vec<String>,
    pub has_python_code: bool,
    #[serde(default)]
    pub auxiliary_gguf_filtered_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceRepoLookup {
    pub api_base: String,
    pub repo_id: String,
    pub revision: String,
    pub source: String,
    pub status: String,
    pub license: Option<String>,
    pub seeders: u64,
    pub leechers: u64,
    pub infohash: String,
    pub magnet: String,
    pub torrent_url: Option<String>,
    pub hf_backed: bool,
    pub active_quant: Option<String>,
    pub files: Vec<PirateFaceFileRef>,
    pub quants: Vec<PirateFaceQuantSummary>,
    pub pickle_warning_files: Vec<String>,
    pub has_python_code: bool,
    pub python_warning_files: Vec<String>,
    pub seeding_eligible: bool,
    pub openface_witness_verified: bool,
    #[serde(default)]
    pub is_official_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typosquat_of: Option<String>,
    #[serde(default)]
    pub manifest_fingerprint: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PirateFaceSha256Hit {
    pub sha256: String,
    pub repo_id: String,
    pub path: String,
    #[serde(default)] pub revision: Option<String>,
    #[serde(default)] pub infohash: Option<String>,
}

/// Deterministic SHA-256 fingerprint over a Pirate Face listing's `(repo_id, revision, infohash)`
/// and canonical sorted `(path, sha256)` file inventory, binding download execution to the exact
/// listing the user inspected.
pub fn pirateface_manifest_fingerprint(
    repo_id: &str,
    revision: &str,
    infohash: &str,
    files: &[PirateFaceFileRef],
) -> String {
    let mut h = Sha256::new();
    h.update(b"cloak.pirateface.lookup.v1\n");
    h.update(repo_id.trim().as_bytes());
    h.update(b"\n");
    h.update(revision.trim().to_ascii_lowercase().as_bytes());
    h.update(b"\n");
    h.update(infohash.trim().to_ascii_lowercase().as_bytes());
    h.update(b"\n");
    let mut sorted: Vec<(&str, String)> = files
        .iter()
        .map(|f| (f.path.as_str(), f.sha256.trim().to_ascii_lowercase()))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)));
    for (path, sha) in sorted {
        h.update(path.as_bytes());
        h.update(b"\0");
        h.update(sha.as_bytes());
        h.update(b"\n");
    }
    hex::encode(h.finalize())
}

/// Verifies that a freshly fetched Pirate Face listing still matches the inspected revision,
/// infohash, and/or file-inventory fingerprint before downloading. Fails closed with
/// `OpenFaceError::CatalogChanged` on any mismatch.
pub fn verify_pirateface_expected_identity(
    lookup: &PirateFaceRepoLookup,
    expected_revision: Option<&str>,
    expected_infohash: Option<&str>,
    expected_manifest_fingerprint: Option<&str>,
) -> Result<(), OpenFaceError> {
    if let Some(rev) = expected_revision.map(str::trim).filter(|s| !s.is_empty())
        && !lookup.revision.trim().eq_ignore_ascii_case(rev)
    {
        return Err(OpenFaceError::CatalogChanged);
    }
    if let Some(ih) = expected_infohash.map(str::trim).filter(|s| !s.is_empty())
        && !lookup.infohash.trim().eq_ignore_ascii_case(ih)
    {
        return Err(OpenFaceError::CatalogChanged);
    }
    if let Some(fp) = expected_manifest_fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
        let actual = if lookup.manifest_fingerprint.trim().is_empty() {
            pirateface_manifest_fingerprint(&lookup.repo_id, &lookup.revision, &lookup.infohash, &lookup.files)
        } else {
            lookup.manifest_fingerprint.trim().to_string()
        };
        if !actual.eq_ignore_ascii_case(fp) {
            return Err(OpenFaceError::CatalogChanged);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteLookupStatus {
    Skipped,
    Ok,
    Unavailable,
    PolicyDenied,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sha256ProvenanceResponse {
    pub openface_hits: Vec<SnapshotFileHit>,
    pub pirateface_hits: Vec<PirateFaceSha256Hit>,
    pub pirateface_status: RemoteLookupStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pirateface_error: Option<String>,
}

fn spotlight_target(seeders: u64) -> (u64, u8) {
    let target = if seeders < 100 {
        100
    } else if seeders < 1_000 {
        1_000
    } else {
        10_000
    };
    let pct = ((seeders.saturating_mul(100)) / target).min(100) as u8;
    (target, pct)
}

fn is_quant_token(seg: &str) -> bool {
    let u = seg.to_ascii_uppercase();
    let b = u.as_bytes();
    (b.len() >= 2 && b[0] == b'Q' && b[1].is_ascii_digit())
        || (b.len() >= 3 && u.starts_with("IQ") && b[2].is_ascii_digit())
        || matches!(u.as_str(), "F16" | "F32" | "BF16" | "FP16" | "FP8")
        || u.starts_with("MXFP")
        || u.starts_with("NVFP")
}

/// Extracts concise quant tags (e.g. `Q4_K_M`, `Q8_0`, `IQ4_XS`) from a file list for UI display.
pub fn summarize_quant_label(files: &[PirateFaceFileRef]) -> String {
    let mut tags = BTreeSet::new();
    for f in files {
        let lower = f.path.to_ascii_lowercase();
        if is_runnable_gguf_weight_path(&f.path) {
            let stem = f.path.rsplit('/').next().unwrap_or(&f.path);
            let stem = stem
                .strip_suffix(".gguf")
                .or_else(|| stem.strip_suffix(".GGUF"))
                .unwrap_or(stem);
            let matched = stem
                .rsplit('-')
                .find(|seg| is_quant_token(seg))
                .or_else(|| {
                    stem.match_indices('_')
                        .map(|(i, _)| &stem[i + 1..])
                        .find(|tail| is_quant_token(tail))
                });
            if let Some(tag) = matched {
                tags.insert(tag.to_ascii_uppercase());
            } else {
                tags.insert("GGUF".into());
            }
        } else if lower.ends_with(".safetensors") {
            tags.insert("safetensors".into());
        }
    }
    if tags.is_empty() {
        format!("{} files", files.len())
    } else {
        tags.into_iter().take(4).collect::<Vec<_>>().join(" · ")
    }
}

/// Fetches live Pirate Face Spotlight seeding campaigns, `needsSeeders` queue, and featured makers.
pub async fn fetch_pirateface_home(
    data_dir: Option<&Path>,
    api_base: Option<&str>,
    ctx: ControlPlaneContext<'_>,
) -> Result<PirateFaceHomeResponse, OpenFaceError> {
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        ctx.via_tor,
        "Pirate Face Spotlight feed",
    )?;
    let base = validate_pirateface_api_url_with_tor(api_base, ctx.via_tor)?;
    let client = build_control_plane_client(
        ctx.tor_socks_proxy,
        ctx.via_tor,
        Duration::from_secs(if ctx.via_tor { 40 } else { 20 }),
    )?;
    let home_url = Url::parse(&format!("{base}/api/home"))
        .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let resp = client.get_pinned(&home_url, &[]).await?;
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("Pirate Face /api/home returned HTTP {}", resp.status())));
    }
    let body = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
    let raw: RawHomeResponse = serde_json::from_slice(&body).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let openface_manifests = data_dir
        .map(verified_manifests_in_local_snapshot)
        .unwrap_or_default();

    let spotlights = raw
        .spotlights
        .into_iter()
        .map(|s| {
            let (target_seeders, progress_pct) = spotlight_target(s.seeders);
            let lic = s.license.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned);
            let seeding_eligible = lic.as_deref().is_some_and(is_permissive_spdx_for_seeding);
            let openface_witness_verified =
                snapshot_matches_spotlight(&openface_manifests, &s.repo_id, &s.infohash);
            let is_official = crate::orgs::is_official_org(&s.repo_id);
            let typosquat_of = crate::orgs::typosquat_target(&s.repo_id);
            PirateFaceSpotlight {
                repo_id: s.repo_id,
                infohash: s.infohash,
                magnet: s.magnet,
                license: lic,
                seeders: s.seeders,
                target_seeders,
                progress_pct,
                size_bytes: s.size_bytes,
                seeding_eligible,
                openface_witness_verified,
                is_official_org: is_official,
                typosquat_of,
            }
        })
        .collect();

    let needs_seeders = raw
        .needs_seeders
        .into_iter()
        .map(|n| PirateFaceNeedsSeeder {
            repo_id: n.repo_id,
            request_count: n.count,
        })
        .collect();

    let makers = raw
        .makers
        .into_iter()
        .map(|m| {
            let openface_witness_verified =
                snapshot_matches_maker(&openface_manifests, &m.id, &m.revision);
            let is_official = crate::orgs::is_official_org(&m.id);
            let typosquat_of = crate::orgs::typosquat_target(&m.id);
            PirateFaceMakerModel {
                repo_id: m.id,
                author: m.author,
                name: m.name,
                license: m.license.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned),
                param_label: m.param_label,
                size_bytes: m.size_bytes,
                size_label: m.size_label,
                format: m.format,
                revision: m.revision,
                seeders: m.seed,
                leechers: m.leech,
                tracker_seeders: m.tracker_seeders,
                dht_seeders: m.dht_seeders,
                hf_backed: m.hf_backed,
                openface_witness_verified,
                is_official_org: is_official,
                typosquat_of,
            }
        })
        .collect();

    Ok(PirateFaceHomeResponse {
        api_base: base,
        via_tor: ctx.via_tor,
        spotlights,
        needs_seeders,
        makers,
        note: "Live Pirate Face Spotlight & rescue campaigns. Cloak verifies every SHA-256 inside OS confinement with uploads disabled during download.".into(),
    })
}

/// Inspects a Pirate Face repository (`GET /api/torrents?repo=...[&quant=...]`) including its
/// multi-quant options, file SHA-256 inventory, and pickle/Python security audit.
pub async fn lookup_pirateface_repo(
    data_dir: Option<&Path>,
    api_base: Option<&str>,
    repo_id: &str,
    quant: Option<&str>,
    ctx: ControlPlaneContext<'_>,
) -> Result<PirateFaceRepoLookup, OpenFaceError> {
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        ctx.via_tor,
        "Pirate Face repo lookup",
    )?;
    let base = validate_pirateface_api_url_with_tor(api_base, ctx.via_tor)?;
    let repo = repo_id.trim();
    if repo.is_empty() || !repo.contains('/') || repo.contains("..") {
        return Err(OpenFaceError::InvalidPayload("Provide a valid Hugging Face repo ID (org/model).".into()));
    }
    let client = build_control_plane_client(
        ctx.tor_socks_proxy,
        ctx.via_tor,
        Duration::from_secs(if ctx.via_tor { 40 } else { 20 }),
    )?;
    let mut url = Url::parse(&format!("{base}/api/torrents")).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("repo", repo);
        if let Some(q) = quant.map(str::trim).filter(|s| !s.is_empty()) {
            qp.append_pair("quant", q);
        }
    }
    let resp = client.get_pinned(&url, &[]).await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(OpenFaceError::CatalogChanged);
    }
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED || resp.status() == reqwest::StatusCode::FORBIDDEN {
        return Err(OpenFaceError::PolicyDenied(
            "This Pirate Face model requires accepting its license terms before access.".into(),
        ));
    }
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("Pirate Face lookup returned HTTP {}", resp.status())));
    }
    let body = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
    let raw: RawTorrentLookup = serde_json::from_slice(&body).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let audit = OpenFaceSecurityAudit::for_local_paths(raw.files.iter().map(|f| f.path.as_str()));
    let openface_manifests = data_dir
        .map(verified_manifests_in_local_snapshot)
        .unwrap_or_default();
    let file_pairs: Vec<(&str, &str)> = raw
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.sha256.as_str()))
        .collect();
    let openface_verified = snapshot_match_for_files(
        &openface_manifests,
        &raw.repo_id,
        &raw.revision,
        Some(&raw.infohash),
        &file_pairs,
    )
    .is_some();

    let quants = raw
        .quants
        .iter()
        .map(|q| {
            let qa = OpenFaceSecurityAudit::for_local_paths(q.files.iter().map(|f| f.path.as_str()));
            let auxiliary_gguf_filtered_count = q
                .files
                .iter()
                .filter(|f| is_auxiliary_gguf_path(&f.path))
                .count();
            let weight_files: Vec<String> = q
                .files
                .iter()
                .filter(|f| {
                    let l = f.path.to_ascii_lowercase();
                    is_runnable_gguf_weight_path(&f.path) || l.ends_with(".safetensors")
                })
                .map(|f| f.path.clone())
                .collect();
            PirateFaceQuantSummary {
                quant_id: q.quant.clone(),
                label: summarize_quant_label(&q.files),
                revision: q.revision.clone(),
                file_count: q.files.len(),
                weight_files,
                pickle_warning_files: qa.pickle_files,
                has_python_code: qa.has_python_code,
                auxiliary_gguf_filtered_count,
            }
        })
        .collect();

    let torrent_url = raw
        .torrent
        .as_deref()
        .and_then(|rel| validate_pirateface_torrent_url(&base, rel).ok());
    let license = raw.license.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned);
    let seeding_eligible = license.as_deref().is_some_and(is_permissive_spdx_for_seeding);
    let manifest_fingerprint =
        pirateface_manifest_fingerprint(&raw.repo_id, &raw.revision, &raw.infohash, &raw.files);
    let is_official = crate::orgs::is_official_org(&raw.repo_id);
    let typosquat_of = crate::orgs::typosquat_target(&raw.repo_id);

    Ok(PirateFaceRepoLookup {
        api_base: base,
        repo_id: raw.repo_id,
        revision: raw.revision,
        source: raw.source,
        status: raw.status,
        license,
        seeders: raw.seeders,
        leechers: raw.leechers,
        infohash: raw.infohash,
        magnet: raw.magnet,
        torrent_url,
        hf_backed: raw.hf,
        active_quant: raw.quant,
        files: raw.files,
        quants,
        pickle_warning_files: audit.pickle_files,
        has_python_code: audit.has_python_code,
        python_warning_files: audit.python_files,
        seeding_eligible,
        openface_witness_verified: openface_verified,
        is_official_org: is_official,
        typosquat_of,
        manifest_fingerprint,
        note: if openface_verified {
            "Listed on Pirate Face and cryptographically matched (revision, infohash, and file SHA-256s) against local OpenFace Ed25519 witness snapshot.".into()
        } else {
            "Pirate Face community listing (SHA-256 verified against .torrent; no Ed25519 witness signature).".into()
        },
    })
}

/// Batched reverse SHA-256 lookup (`POST /api/files/by-sha256`, <= 100 digests per call).
pub async fn lookup_pirateface_by_sha256(
    api_base: Option<&str>,
    hashes: &[String],
    ctx: ControlPlaneContext<'_>,
) -> Result<Vec<PirateFaceSha256Hit>, OpenFaceError> {
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        ctx.via_tor,
        "Pirate Face SHA-256 provenance lookup",
    )?;
    let base = validate_pirateface_api_url_with_tor(api_base, ctx.via_tor)?;
    let mut normalized: Vec<String> = hashes
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    normalized.sort();
    normalized.dedup();
    if normalized.is_empty() {
        return Ok(Vec::new());
    }
    let client = build_control_plane_client(ctx.tor_socks_proxy, ctx.via_tor, Duration::from_secs(30))?;
    let mut hits = Vec::new();
    let sha_url = Url::parse(&format!("{base}/api/files/by-sha256"))
        .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    for chunk in normalized.chunks(100) {
        let resp = client
            .post_json_pinned(&sha_url, &serde_json::json!({ "hashes": chunk }))
            .await?;
        if !resp.status().is_success() {
            return Err(OpenFaceError::Network(format!("Pirate Face /api/files/by-sha256 returned HTTP {}", resp.status())));
        }
        let body = read_bounded_bytes(resp, MAX_OPENFACE_JSON_BYTES).await?;
        let map: BTreeMap<String, Vec<serde_json::Value>> =
            serde_json::from_slice(&body).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
        for digest in chunk {
            if let Some(rows) = map.get(digest) {
                for row in rows {
                    if let (Some(repo_id), Some(path)) = (
                        row.get("repoId").and_then(|v| v.as_str()),
                        row.get("path").and_then(|v| v.as_str()),
                    ) {
                        hits.push(PirateFaceSha256Hit {
                            sha256: digest.clone(),
                            repo_id: repo_id.to_string(),
                            path: path.to_string(),
                            revision: row.get("revision").and_then(|v| v.as_str()).map(str::to_owned),
                            infohash: row.get("infohash").and_then(|v| v.as_str()).map(str::to_owned),
                        });
                    }
                }
            }
        }
    }
    Ok(hits)
}

/// Runs local offline OpenFace snapshot SHA-256 provenance lookup and, ONLY when explicitly
/// requested (`include_pirateface == true`), queries Pirate Face `/api/files/by-sha256` without
/// swallowing transport, HTTP, or privacy-policy failures.
pub async fn find_sha256_provenance(
    data_dir: &Path,
    sha256_hex: &str,
    include_pirateface: bool,
    pirateface_api_base: Option<&str>,
    ctx: ControlPlaneContext<'_>,
) -> Result<Sha256ProvenanceResponse, OpenFaceError> {
    let openface_hits = find_in_local_snapshot_by_sha256(data_dir, sha256_hex)?;
    if !include_pirateface {
        return Ok(Sha256ProvenanceResponse {
            openface_hits,
            pirateface_hits: Vec::new(),
            pirateface_status: RemoteLookupStatus::Skipped,
            pirateface_error: None,
        });
    }
    match lookup_pirateface_by_sha256(pirateface_api_base, &[sha256_hex.to_string()], ctx).await {
        Ok(pirateface_hits) => Ok(Sha256ProvenanceResponse {
            openface_hits,
            pirateface_hits,
            pirateface_status: RemoteLookupStatus::Ok,
            pirateface_error: None,
        }),
        Err(OpenFaceError::PolicyDenied(msg)) => Ok(Sha256ProvenanceResponse {
            openface_hits,
            pirateface_hits: Vec::new(),
            pirateface_status: RemoteLookupStatus::PolicyDenied,
            pirateface_error: Some(msg),
        }),
        Err(err) => Ok(Sha256ProvenanceResponse {
            openface_hits,
            pirateface_hits: Vec::new(),
            pirateface_status: RemoteLookupStatus::Unavailable,
            pirateface_error: Some(err.to_string()),
        }),
    }
}

/// Parameters for downloading & verifying a Pirate Face package.
#[derive(Debug, Clone)]
pub struct PirateFacePackageRequest<'a> {
    pub data_dir: Option<&'a Path>,
    pub api_base: Option<&'a str>,
    pub repo_id: &'a str,
    pub quant: Option<&'a str>,
    pub include_patterns: &'a [String],
    pub license_hint: Option<&'a str>,
    pub expected_revision: Option<&'a str>,
    pub expected_infohash: Option<&'a str>,
    pub expected_manifest_fingerprint: Option<&'a str>,
}

/// Downloads a Pirate Face repo lookup + its canonical BEP-52 `.torrent`, verifies exact infohash
/// and per-file SHA-256 parity, applies optional selective quant `--include` patterns, and builds
/// an `OpenFaceVerifiedPackage` ready for Cloak's crash-safe coordinator & confined worker.
pub async fn fetch_pirateface_verified_package(
    req: PirateFacePackageRequest<'_>,
    ctx: ControlPlaneContext<'_>,
) -> Result<(OpenFaceVerifiedPackage, bool), OpenFaceError> {
    let lookup = lookup_pirateface_repo(req.data_dir, req.api_base, req.repo_id, req.quant, ctx).await?;
    verify_pirateface_expected_identity(
        &lookup,
        req.expected_revision,
        req.expected_infohash,
        req.expected_manifest_fingerprint,
    )?;
    let raw_torrent_url = lookup
        .torrent_url
        .as_deref()
        .ok_or_else(|| OpenFaceError::InvalidPayload("Pirate Face listing has no safe .torrent URL available.".into()))?;
    let rel_path = raw_torrent_url
        .strip_prefix(lookup.api_base.trim_end_matches('/'))
        .ok_or_else(|| OpenFaceError::InvalidPayload("Pirate Face .torrent URL escaped API base origin.".into()))?;
    let verified_torrent_url = validate_pirateface_torrent_url(&lookup.api_base, rel_path)?;
    let client = build_control_plane_client(
        ctx.tor_socks_proxy,
        ctx.via_tor,
        Duration::from_secs(if ctx.via_tor { 45 } else { 30 }),
    )?;
    let verified_url = Url::parse(&verified_torrent_url)
        .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let resp = client.get_pinned(&verified_url, &[]).await?;
    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!("Pirate Face .torrent download returned HTTP {}", resp.status())));
    }
    let torrent_bytes = read_bounded_bytes(resp, MAX_OPENFACE_TORRENT_BYTES).await?;
    let effective_license = lookup
        .license
        .as_deref()
        .or(req.license_hint)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let verified_manifests = req
        .data_dir
        .map(verified_manifests_in_local_snapshot)
        .unwrap_or_default();
    let pkg = build_pirateface_verified_package_from_parts(
        &lookup,
        torrent_bytes,
        req.include_patterns,
        effective_license,
        &verified_manifests,
    )?;
    Ok((pkg, lookup.hf_backed))
}

pub fn build_pirateface_verified_package_from_parts(
    lookup: &PirateFaceRepoLookup,
    torrent_bytes: Vec<u8>,
    include_patterns: &[String],
    license_spdx: Option<&str>,
    verified_snapshot_manifests: &[VerifiedSnapshotManifest],
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    let parsed = parse_v1_torrent_bytes(&torrent_bytes)
        .map_err(|e| OpenFaceError::VerificationFailed(format!("invalid Pirate Face .torrent: {e}")))?;
    if !lookup.infohash.is_empty() && !parsed.infohash_v1.eq_ignore_ascii_case(&lookup.infohash) {
        return Err(OpenFaceError::VerificationFailed(format!(
            "Pirate Face torrent infohash_v1 {} != API {}",
            parsed.infohash_v1, lookup.infohash
        )));
    }
    if lookup.revision.len() != 40 || !lookup.revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OpenFaceError::VerificationFailed("Pirate Face listing lacks a full 40-hex commit revision.".into()));
    }

    let sha_map: BTreeMap<&str, &str> = lookup
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.sha256.as_str()))
        .collect();
    let real_files = parsed.real_files();
    if real_files.is_empty() {
        return Err(OpenFaceError::VerificationFailed("Pirate Face .torrent has zero real files.".into()));
    }
    let mut manifest_files = Vec::with_capacity(real_files.len());
    for tf in &real_files {
        validate_safe_relative_path(&tf.relative_path)
            .map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
        let sha = sha_map.get(tf.relative_path.as_str()).copied().ok_or_else(|| {
            OpenFaceError::VerificationFailed(format!(
                "torrent file '{}' missing SHA-256 in Pirate Face API listing",
                tf.relative_path
            ))
        })?;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(OpenFaceError::VerificationFailed(format!(
                "invalid SHA-256 for '{}'",
                tf.relative_path
            )));
        }
        manifest_files.push(OpenFaceFileEntry {
            path: tf.relative_path.clone(),
            size_bytes: tf.length,
            sha256: sha.to_ascii_lowercase(),
            pieces_root: String::new(),
            format: Path::new(&tf.relative_path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase(),
        });
    }

    let trackers = if !parsed.announce_urls.is_empty() {
        parsed.announce_urls.clone()
    } else {
        PIRATEFACE_DEFAULT_TRACKERS.iter().map(|t| (*t).to_string()).collect()
    };
    let torrent_url = lookup
        .torrent_url
        .clone()
        .unwrap_or_else(|| format!("{}/api/torrents/{}.torrent", lookup.api_base, parsed.infohash_v1));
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
        |path| sha_map[path].to_string(),
        include_patterns,
        "pirateface",
        &lookup.repo_id,
        &lookup.revision,
        &lookup.api_base,
        &torrent_url,
        trackers.clone(),
    )?;

    let selected_file_pairs: Vec<(&str, &str)> = artifact
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.sha256.as_str()))
        .collect();
    let expected_ih = (!is_partial).then_some(parsed.infohash_v1.as_str());
    let matched_witness = snapshot_match_for_files(
        verified_snapshot_manifests,
        &lookup.repo_id,
        &lookup.revision,
        expected_ih,
        &selected_file_pairs,
    );
    let witness_count = matched_witness.map_or(0, |m| m.locally_verified_witnesses);
    let witness_labels = matched_witness
        .map(|m| m.verified_witness_labels.clone())
        .unwrap_or_default();

    let spdx = license_spdx.map(str::trim).filter(|s| !s.is_empty());
    let seeding_eligible = spdx.is_some_and(is_permissive_spdx_for_seeding);
    let scope = if seeding_eligible {
        RedistributionScope::CuratedPublicSwarm
    } else {
        RedistributionScope::DownloadOnlyNoSeeding
    };
    let rights = RedistributionRightsDecision {
        schema_version: 1,
        artifact_id,
        spdx_expression: spdx.unwrap_or("other").to_string(),
        source_gated: false,
        evidence_urls_and_revisions: vec![format!("https://huggingface.co/{}/commit/{}", lookup.repo_id, lookup.revision)],
        required_notice_paths: notice_paths,
        allowed_scope: scope,
        reviewer: if witness_count > 0 {
            format!("pirateface+openface-witness-crosscheck({witness_count}w)")
        } else {
            "pirateface-community-sha256".into()
        },
        decision_revision: 1,
    };

    let security = OpenFaceSecurityAudit::for_local_paths(manifest_files.iter().map(|f| f.path.as_str()));
    let packing_version = detect_torrent_packing_profile(&parsed).as_str().to_string();
    let mut auxiliary_gguf_filtered_count = 0usize;
    let mut runnable_weight_count = 0usize;
    for f in &manifest_files {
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
    let infohash_v2 = parsed.infohash_v2.clone().unwrap_or_default();
    let manifest = OpenFaceManifest {
        schema_version: OPENFACE_SCHEMA_VERSION.into(),
        packing_version: packing_version.clone(),
        repo_id: lookup.repo_id.clone(),
        repo_type: "model".into(),
        revision: lookup.revision.clone(),
        subset: lookup.active_quant.clone().unwrap_or_default(),
        include_prefixes: Vec::new(),
        part_index: 0,
        part_total: 0,
        upstream_url: format!("https://huggingface.co/{}", lookup.repo_id),
        license: spdx.unwrap_or_default().to_string(),
        tier: 0,
        tags: Vec::new(),
        summary: String::new(),
        total_size_bytes: parsed.total_length,
        piece_length: parsed.piece_length,
        infohash_v1: parsed.infohash_v1.clone(),
        infohash_v2: infohash_v2.clone(),
        magnet_uri: lookup.magnet.clone(),
        webseeds: parsed.webseed_urls.clone(),
        trackers,
        files: manifest_files,
        security: security.clone(),
        attestations: Vec::new(),
        created_at: Utc::now(),
    };
    let trust_badge = if witness_count > 0 {
        TrustBadge::OpenFaceWitnessAttested
    } else {
        TrustBadge::CommunityCatalogSha256Verified
    };
    let audited = OpenFaceAuditedItem {
        repo_id: lookup.repo_id.clone(),
        repo_type: "model".into(),
        revision: lookup.revision.clone(),
        upstream_url: format!("https://huggingface.co/{}", lookup.repo_id),
        license: spdx.map(str::to_owned),
        total_size_bytes: parsed.total_length,
        file_count: real_files.len(),
        formats: Vec::new(),
        infohash_v1: parsed.infohash_v1.clone(),
        infohash_v2,
        magnet_uri: lookup.magnet.clone(),
        seeder_count: lookup.seeders,
        tracker_seeders: lookup.seeders,
        tracker_leechers: lookup.leechers,
        health: if lookup.seeders < 3 { "endangered".into() } else { "healthy".into() },
        has_torrent_blob: true,
        locally_verified_witnesses: witness_count,
        valid_signature_count: witness_count,
        trust_badge,
        pickle_warning_files: security.pickle_files,
        has_python_code: security.has_python_code,
        python_warning_files: security.python_files,
        verified_witness_labels: witness_labels,
        is_official_org: crate::orgs::is_official_org(&lookup.repo_id),
        typosquat_of: crate::orgs::typosquat_target(&lookup.repo_id),
        seeding_eligible,
        seeding_denial_reason: (!seeding_eligible).then(|| "License is not in Cloak's permissive seeding allowlist (download-only)".into()),
        summary: String::new(),
        torrent_url,
        tags: Vec::new(),
        category: crate::openface::classify_repo_category("model", &lookup.repo_id, "", &[]).into(),
        created_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        packing_version,
        runnable_weight_count,
        auxiliary_gguf_filtered_count,
    };
    let entry = OpenFaceCatalogEntry {
        manifest,
        seeder_count: lookup.seeders,
        tracker_seeders: lookup.seeders,
        tracker_leechers: lookup.leechers,
        health: audited.health.clone(),
        verified_witnesses: witness_count as u64,
        has_torrent_blob: true,
    };
    let compat_manifest = ModelTorrentCompatManifest {
        version: 1,
        name: parsed.name.clone(),
        repo: Some(lookup.repo_id.clone()),
        revision: Some(lookup.revision.clone()),
        license: spdx.map(str::to_owned),
        files: compat_files,
    };
    Ok(OpenFaceVerifiedPackage {
        mirror_url: lookup.api_base.clone(),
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
