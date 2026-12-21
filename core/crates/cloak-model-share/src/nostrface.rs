//! Signed NostrFace catalog and hybrid torrent downloads.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, collections::BTreeMap, path::Path, time::Duration};
use url::Url;

use crate::openface::*;
use crate::serverless::*;
use crate::snapshot::{
    VerifiedSnapshotManifest, decompress_snapshot_bounded, verified_manifests_in_local_snapshot,
};
use crate::{
    ModelTorrentCompatManifest, RedistributionRightsDecision, RedistributionScope, TrustBadge,
    parse_v1_torrent_bytes,
};

pub const DEFAULT_NOSTRFACE_API: &str = "https://nostrface.co";
pub const NOSTRFACE_TOR_ONION_HOST: &str =
    "nostrfacer765mwwdv5rktad4zxdbs33x3d2bbnxpkd4juk4f6v5ityd.onion";
pub const NOSTRFACE_TOR_ONION_MIRROR: &str =
    "http://nostrfacer765mwwdv5rktad4zxdbs33x3d2bbnxpkd4juk4f6v5ityd.onion";
pub const NOSTRFACE_DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.nostrface.co:6969/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
];
const MAX_NOSTRFACE_CATALOG_BYTES: usize = 64 * 1024 * 1024;
const MAX_NOSTRFACE_DECOMPRESSED_BYTES: usize = 128 * 1024 * 1024;

pub fn validate_nostrface_api_url_with_tor(
    raw: Option<&str>,
    via_tor: bool,
) -> Result<String, OpenFaceError> {
    let default = if via_tor && raw.is_none() {
        NOSTRFACE_TOR_ONION_MIRROR
    } else {
        DEFAULT_NOSTRFACE_API
    };
    validate_control_plane_base_url(raw, default, via_tor, via_tor, "NostrFace catalog")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NostrFaceCatalogEntry {
    pub event: VerifiedNostrFaceEvent,
    pub seeders: u64,
    pub leechers: u64,
    pub openface_witness_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NostrFaceCatalogResponse {
    pub api_base: String,
    pub via_tor: bool,
    pub generated_at: i64,
    pub entries: Vec<NostrFaceCatalogEntry>,
    pub skipped_unverified: usize,
    pub note: String,
}

pub struct NostrFacePackageRequest<'a> {
    pub data_dir: Option<&'a Path>,
    pub api_base: Option<&'a str>,
    pub openface_mirror: Option<&'a str>,
    pub repo_id: &'a str,
    pub include_patterns: &'a [String],
    pub expected_revision: Option<&'a str>,
    pub expected_infohash_v2: Option<&'a str>,
    pub control_plane: ControlPlaneContext<'a>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Catalog {
    generated_at: i64,
    models: Vec<NostrEventRaw>,
    health: Vec<NostrEventRaw>,
}

async fn fetch_bytes(
    ctx: ControlPlaneContext<'_>,
    via_tor: bool,
    url: String,
    headers: &[(&str, &str)],
    limit: usize,
) -> Result<Vec<u8>, OpenFaceError> {
    let timeout = Duration::from_secs(if via_tor { 45 } else { 25 });
    let client = build_control_plane_client(ctx.tor_socks_proxy, via_tor, timeout)?;
    let url = Url::parse(&url).map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let resp = client.get_pinned(&url, headers).await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND && url.path().ends_with(".torrent") {
        return Err(OpenFaceError::Network(
            "OpenFace has no hybrid .torrent mirror yet for this BEP-52 hash.".into(),
        ));
    }
    if !status.is_success() {
        return Err(OpenFaceError::Network(format!(
            "Download returned HTTP {status}"
        )));
    }
    read_bounded_bytes(resp, limit).await
}

pub async fn fetch_nostrface_catalog(
    data_dir: Option<&Path>,
    api_base: Option<&str>,
    ctx: ControlPlaneContext<'_>,
) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
    let via_tor = ctx.via_tor || mirror_url_is_tor_onion(api_base);
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        via_tor,
        "NostrFace catalog access",
    )?;
    let api_base = validate_nostrface_api_url_with_tor(api_base, via_tor)?;
    let url = format!("{api_base}/api/catalog.json");
    let gzip = &[("Accept-Encoding", "gzip")];
    let raw = fetch_bytes(ctx, via_tor, url, gzip, MAX_NOSTRFACE_CATALOG_BYTES).await?;
    let json = decompress_snapshot_bounded(&raw, MAX_NOSTRFACE_DECOMPRESSED_BYTES)?;
    let mut catalog: Catalog =
        serde_json::from_slice(&json).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let now = Utc::now().timestamp();
    catalog.health.sort_by_key(|ev| ev.created_at);
    let mut health = BTreeMap::new();
    for ev in catalog.health {
        if let Some((hash, counts)) = ev.verified_health(now) {
            health.insert(hash, counts);
        }
    }
    let mut latest = BTreeMap::new();
    let mut skipped_unverified = 0;
    catalog.models.sort_by_key(|ev| ev.created_at);
    for ev in catalog.models {
        match verify_nostrface_event_struct(&ev, &[NOSTRFACE_OFFICIAL_PUBKEY_HEX], now) {
            Ok(event) if event.trusted_official_indexer => {
                let repo = event.repo_id.to_ascii_lowercase();
                latest.insert((repo, event.infohash_v2.clone()), event);
            }
            _ => skipped_unverified += 1,
        }
    }
    let manifests = data_dir
        .map(verified_manifests_in_local_snapshot)
        .unwrap_or_default();
    let mut entries = Vec::with_capacity(latest.len());
    for event in latest.into_values() {
        let (seeders, leechers) = health.get(&event.infohash_v1).copied().unwrap_or_default();
        entries.push(NostrFaceCatalogEntry {
            openface_witness_verified: event.witness(&manifests).is_some(),
            event,
            seeders,
            leechers,
        });
    }
    entries.sort_by_key(|e| Reverse((e.seeders, e.event.created_at)));
    Ok(NostrFaceCatalogResponse {
        api_base,
        via_tor,
        generated_at: catalog.generated_at,
        entries,
        skipped_unverified,
        note: "Only listings signed by the NostrFace indexer are shown.".into(),
    })
}

pub fn build_nostrface_verified_package_from_parts(
    api_base: &str,
    event: &VerifiedNostrFaceEvent,
    torrent_bytes: Vec<u8>,
    include_patterns: &[String],
    verified_snapshot_manifests: &[VerifiedSnapshotManifest],
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    let parsed = parse_v1_torrent_bytes(&torrent_bytes).map_err(invalid)?;
    let real = parsed.real_files();
    if !parsed.infohash_v1.eq_ignore_ascii_case(&event.infohash_v1)
        || parsed
            .infohash_v2
            .as_deref()
            .is_none_or(|v| !v.eq_ignore_ascii_case(&event.infohash_v2))
        || real.len() != event.files.len()
    {
        return Err(invalid("The torrent does not match the signed listing."));
    }
    let by_path: BTreeMap<_, _> = event.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut files = Vec::with_capacity(real.len());
    for tf in &real {
        let path = tf.relative_path.as_str();
        let mismatch = || invalid(format!("Torrent file differs from the listing: {path}"));
        let f = by_path.get(path).ok_or_else(mismatch)?;
        if f.size_bytes != tf.length || !is_hex(&f.sha256, 64) {
            return Err(mismatch());
        }
        if tf.length > 0 {
            let root = parsed.v2_pieces_roots.get(path).ok_or_else(mismatch)?;
            if !f.pieces_root.is_empty() && !root.eq_ignore_ascii_case(&f.pieces_root) {
                return Err(mismatch());
            }
        }
        files.push(OpenFaceFileEntry {
            path: path.into(),
            size_bytes: tf.length,
            sha256: f.sha256.to_ascii_lowercase(),
            pieces_root: f.pieces_root.clone(),
            format: String::new(),
        });
    }
    let mut trackers = parsed.announce_urls.clone();
    let announced = event.trackers.iter().map(String::as_str);
    for tracker in announced.chain(NOSTRFACE_DEFAULT_TRACKERS.iter().copied()) {
        if !trackers.iter().any(|t| t == tracker) {
            trackers.push(tracker.into());
        }
    }
    let license = event.license.as_deref().unwrap_or_default().trim();
    let manifest = OpenFaceManifest {
        schema_version: OPENFACE_SCHEMA_VERSION.into(),
        packing_version: detect_torrent_packing_profile(&parsed).as_str().into(),
        repo_id: event.repo_id.clone(),
        repo_type: event.repo_type.clone(),
        revision: event.revision.clone(),
        subset: String::new(),
        include_prefixes: vec![],
        part_index: 0,
        part_total: 0,
        upstream_url: event.upstream_url.clone(),
        license: license.into(),
        tier: 0,
        tags: vec![],
        summary: String::new(),
        total_size_bytes: parsed.total_length,
        piece_length: parsed.piece_length,
        infohash_v1: parsed.infohash_v1.clone(),
        infohash_v2: event.infohash_v2.clone(),
        magnet_uri: event.magnet_uri.clone(),
        webseeds: event.webseeds.clone(),
        trackers,
        security: OpenFaceSecurityAudit::for_local_paths(files.iter().map(|f| f.path.as_str())),
        files,
        attestations: vec![],
        created_at: chrono::DateTime::from_timestamp(event.created_at, 0)
            .ok_or_else(|| invalid("Invalid event date"))?,
    };
    let matched = event.witness(verified_snapshot_manifests);
    let count = matched.map_or(0, |m| m.locally_verified_witnesses);
    let entry = OpenFaceCatalogEntry {
        manifest,
        seeder_count: 0,
        tracker_seeders: 0,
        tracker_leechers: 0,
        health: String::new(),
        verified_witnesses: count as u64,
        has_torrent_blob: true,
    };
    let mut audited = audit_openface_entry(DEFAULT_OPENFACE_MIRROR, &entry);
    if let Some(m) = matched {
        audited.locally_verified_witnesses = count;
        audited.valid_signature_count = count;
        audited.verified_witness_labels = m.verified_witness_labels.clone();
        audited.trust_badge = TrustBadge::OpenFaceWitnessAttested;
    } else if event.trusted_official_indexer {
        audited.trust_badge = TrustBadge::CommunityCatalogSha256Verified;
    }
    let mut parts = build_verified_torrent_artifacts(
        &parsed,
        &real,
        |path| by_path[path].sha256.clone(),
        include_patterns,
        "nostrface",
        &event.repo_id,
        &event.revision,
        api_base,
        &audited.torrent_url,
        Vec::new(),
    )?;
    parts.binding.allowed_discovery_policy.approved_trackers = entry.manifest.trackers.clone();
    let rights = RedistributionRightsDecision {
        schema_version: 1,
        artifact_id: parts.artifact_id,
        spdx_expression: audited.license.clone().unwrap_or_else(|| "other".into()),
        source_gated: false,
        evidence_urls_and_revisions: vec![format!(
            "{}/commit/{}",
            event.upstream_url.trim_end_matches('/'),
            event.revision
        )],
        required_notice_paths: parts.notice_paths,
        allowed_scope: if audited.seeding_eligible {
            RedistributionScope::CuratedPublicSwarm
        } else {
            RedistributionScope::DownloadOnlyNoSeeding
        },
        reviewer: "nostrface".into(),
        decision_revision: 1,
    };
    let compat_manifest = ModelTorrentCompatManifest {
        version: 1,
        name: parsed.name.clone(),
        repo: Some(event.repo_id.clone()),
        revision: Some(event.revision.clone()),
        license: audited.license.clone(),
        files: parts.compat_files,
    };
    Ok(OpenFaceVerifiedPackage {
        mirror_url: api_base.into(),
        entry,
        audited,
        torrent_bytes,
        parsed_torrent: parsed,
        artifact: parts.artifact,
        binding: parts.binding,
        rights,
        compat_manifest,
        selected_file_indices: parts.is_partial.then_some(parts.selected_indices),
    })
}

pub async fn fetch_nostrface_verified_package(
    req: NostrFacePackageRequest<'_>,
) -> Result<(OpenFaceVerifiedPackage, bool), OpenFaceError> {
    let ctx = req.control_plane;
    let catalog = fetch_nostrface_catalog(req.data_dir, req.api_base, ctx).await?;
    let matches =
        |pin: Option<&str>, actual: &str| pin.is_none_or(|p| actual.eq_ignore_ascii_case(p));
    let listing = catalog
        .entries
        .into_iter()
        .find(|item| {
            let e = &item.event;
            e.repo_id.eq_ignore_ascii_case(req.repo_id)
                && matches(req.expected_infohash_v2, &e.infohash_v2)
                && matches(req.expected_revision, &e.revision)
        })
        .ok_or_else(|| invalid("Selected NostrFace revision or torrent not found."))?;
    let event = listing.event;
    let mirror = if catalog.via_tor {
        OPENFACE_TOR_ONION_MIRROR.into()
    } else {
        validate_openface_mirror_url(req.openface_mirror)?
    };
    let url = format!("{mirror}/api/v1/torrents/{}.torrent", event.infohash_v2);
    let bytes = fetch_bytes(ctx, catalog.via_tor, url, &[], MAX_OPENFACE_TORRENT_BYTES).await?;
    let manifests = req
        .data_dir
        .filter(|_| listing.openface_witness_verified)
        .map(verified_manifests_in_local_snapshot)
        .unwrap_or_default();
    let mut pkg = build_nostrface_verified_package_from_parts(
        &catalog.api_base,
        &event,
        bytes,
        req.include_patterns,
        &manifests,
    )?;
    pkg.audited.seeder_count = listing.seeders;
    pkg.entry.seeder_count = listing.seeders;
    pkg.entry.tracker_seeders = listing.seeders;
    pkg.entry.tracker_leechers = listing.leechers;
    pkg.audited.tracker_seeders = listing.seeders;
    pkg.audited.tracker_leechers = listing.leechers;
    let hf_backed = event.upstream_url.starts_with("https://huggingface.co/");
    Ok((pkg, hf_backed))
}
