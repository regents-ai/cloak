//! Signed NostrFace catalogs and verified HTTPS or BitTorrent downloads.

use chrono::Utc;
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, set_owner_only_file_permissions,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::{cmp::Reverse, collections::BTreeMap, path::Path, time::Duration};
use url::Url;

use crate::bencode::{compare_canonical_paths, enc_bytes, enc_int, validate_safe_relative_path};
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
    #[serde(default)]
    pub from_cache: bool,
    #[serde(default)]
    pub not_modified: bool,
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
pub(crate) struct Catalog {
    pub generated_at: i64,
    pub models: Vec<NostrEventRaw>,
    pub health: Vec<NostrEventRaw>,
}

#[derive(Serialize, Deserialize)]
struct CatalogMeta {
    etag: Option<String>,
    last_modified: Option<String>,
    api_base: String,
    via_tor: bool,
    synced_at_unix: i64,
}

const CACHE_DIR: &str = "model-share/nostrface";
const CATALOG_FILE: &str = "catalog-verified.json";
const META_FILE: &str = "catalog-meta.json";

fn write_cache_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let ts = Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let tmp = path.with_file_name(format!(".tmp-{}-{ts}", std::process::id()));
    let mut file = create_new_owner_only_file(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        set_owner_only_file_permissions(&tmp)?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(crate) fn persist_verified_nostrface_catalog(
    data_dir: &Path,
    response: &NostrFaceCatalogResponse,
    etag: Option<String>,
    last_modified: Option<String>,
) {
    let dir = data_dir.join(CACHE_DIR);
    let catalog = dir.join(CATALOG_FILE);
    let meta = dir.join(META_FILE);
    let metadata = CatalogMeta {
        etag,
        last_modified,
        api_base: response.api_base.clone(),
        via_tor: response.via_tor,
        synced_at_unix: Utc::now().timestamp(),
    };
    // A read-only or full volume must not discard a verified network result.
    if let Ok(bytes) = serde_json::to_vec(response)
        && bytes.len() <= MAX_NOSTRFACE_DECOMPRESSED_BYTES
        && let Ok(headers) = serde_json::to_vec(&metadata)
        && reject_symlink_path(&catalog).is_ok()
        && reject_symlink_path(&meta).is_ok()
        && make_owner_only_dir(&dir).is_ok()
        && write_cache_file(&catalog, &bytes).is_ok()
    {
        let _ = write_cache_file(&meta, &headers);
    }
}

pub fn load_cached_nostrface_catalog(data_dir: &Path) -> Option<NostrFaceCatalogResponse> {
    let bytes = read_bounded_regular_file_if_present(
        &data_dir.join(CACHE_DIR).join(CATALOG_FILE),
        MAX_NOSTRFACE_DECOMPRESSED_BYTES as u64,
        "NostrFace catalog",
    )
    .ok()??;
    let mut response: NostrFaceCatalogResponse = serde_json::from_slice(&bytes).ok()?;
    let manifests = verified_manifests_in_local_snapshot(data_dir);
    for entry in &mut response.entries {
        if !entry.event.trusted_official_indexer
            || !entry
                .event
                .pubkey
                .eq_ignore_ascii_case(NOSTRFACE_OFFICIAL_PUBKEY_HEX)
        {
            return None;
        }
        entry.openface_witness_verified = entry.event.witness(&manifests).is_some();
    }
    response.from_cache = true;
    response.not_modified = false;
    Some(response)
}

pub fn find_in_cached_nostrface_by_sha256(
    data_dir: &Path,
    sha256_hex: &str,
) -> Vec<NostrFaceCatalogEntry> {
    let hash = sha256_hex.trim().to_ascii_lowercase();
    if !is_hex(&hash, 64) {
        return Vec::new();
    }
    let Some(catalog) = load_cached_nostrface_catalog(data_dir) else {
        return Vec::new();
    };
    catalog
        .entries
        .into_iter()
        .filter(|entry| {
            entry.event.infohash_v2.eq_ignore_ascii_case(&hash)
                || entry
                    .event
                    .files
                    .iter()
                    .any(|file| file.sha256.eq_ignore_ascii_case(&hash))
        })
        .collect()
}

fn conditional_catalog(
    data_dir: &Path,
    base: &str,
    via_tor: bool,
    force_refresh: bool,
) -> Option<(CatalogMeta, NostrFaceCatalogResponse)> {
    let bytes = read_bounded_regular_file_if_present(
        &data_dir.join(CACHE_DIR).join(META_FILE),
        64 * 1024,
        "NostrFace catalog metadata",
    )
    .ok()??;
    let mut meta: CatalogMeta = serde_json::from_slice(&bytes).ok()?;
    if meta.api_base != base || meta.via_tor != via_tor {
        return None;
    }
    let fresh = !force_refresh && Utc::now().timestamp().saturating_sub(meta.synced_at_unix) <= 120;
    meta.etag = meta
        .etag
        .filter(|v| !v.is_empty() && reqwest::header::HeaderValue::from_str(v).is_ok());
    if !fresh && meta.etag.is_none() {
        return None;
    }
    let mut cached = load_cached_nostrface_catalog(data_dir)?;
    cached.not_modified = fresh;
    (cached.api_base == base && cached.via_tor == via_tor).then_some((meta, cached))
}

pub async fn fetch_nostrface_catalog(
    data_dir: Option<&Path>,
    api_base: Option<&str>,
    ctx: ControlPlaneContext<'_>,
) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
    sync_nostrface_catalog(data_dir, api_base, false, false, ctx).await
}

pub async fn sync_nostrface_catalog(
    data_dir: Option<&Path>,
    api_base: Option<&str>,
    force_refresh: bool,
    offline_only: bool,
    ctx: ControlPlaneContext<'_>,
) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
    if offline_only {
        return data_dir
            .and_then(load_cached_nostrface_catalog)
            .ok_or_else(|| {
                OpenFaceError::InvalidPayload(
                    "No cached NostrFace catalog on this device yet.".into(),
                )
            });
    }
    let via_tor = ctx.via_tor || mirror_url_is_tor_onion(api_base);
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        via_tor,
        "NostrFace catalog access",
    )?;
    let base = validate_nostrface_api_url_with_tor(api_base, via_tor)?;
    let ctx = ControlPlaneContext { via_tor, ..ctx };
    match sync_gateway(data_dir, base, force_refresh, ctx).await {
        Err(OpenFaceError::Network(_)) if api_base.is_none() => {
            crate::nostr_relay::fetch_nostrface_catalog_from_relays(data_dir, None, 200, ctx).await
        }
        result => result,
    }
}

// The shared pinned client reports DNS lookup failures as InvalidMirror as well as
// rejected addresses. Only connectivity failures may select another source.
fn gateway_error(error: OpenFaceError) -> OpenFaceError {
    match error {
        OpenFaceError::InvalidMirror(reason) if reason.starts_with("DNS ") => {
            OpenFaceError::Network(reason)
        }
        other => other,
    }
}

async fn sync_gateway(
    data_dir: Option<&Path>,
    base: String,
    force_refresh: bool,
    ctx: ControlPlaneContext<'_>,
) -> Result<NostrFaceCatalogResponse, OpenFaceError> {
    let cached = match data_dir
        .and_then(|dir| conditional_catalog(dir, &base, ctx.via_tor, force_refresh))
    {
        Some((_, response)) if response.not_modified => return Ok(response),
        other => other,
    };
    let timeout = Duration::from_secs(if ctx.via_tor { 90 } else { 60 });
    let client = build_control_plane_client(ctx.tor_socks_proxy, ctx.via_tor, timeout)?;
    let url = Url::parse(&format!("{base}/api/catalog.json"))
        .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
    let mut headers = vec![("Accept-Encoding", "gzip")];
    if let Some(etag) = cached.as_ref().and_then(|(meta, _)| meta.etag.as_deref()) {
        headers.push(("If-None-Match", etag));
    }
    let resp = client
        .get_pinned(&url, &headers)
        .await
        .map_err(gateway_error)?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED
        && let Some((mut meta, mut response)) = cached
    {
        meta.synced_at_unix = Utc::now().timestamp();
        if let Some(dir) = data_dir
            && let Ok(bytes) = serde_json::to_vec(&meta)
        {
            let _ = write_cache_file(&dir.join(CACHE_DIR).join(META_FILE), &bytes);
        }
        response.not_modified = true;
        return Ok(response);
    }
    if resp.status() != reqwest::StatusCode::OK {
        return Err(OpenFaceError::Network(format!(
            "Catalog returned HTTP {}",
            resp.status()
        )));
    }
    let header = |name| {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let etag = header(reqwest::header::ETAG);
    let last_modified = header(reqwest::header::LAST_MODIFIED);
    let raw = read_bounded_bytes(resp, MAX_NOSTRFACE_CATALOG_BYTES).await?;
    let json = decompress_snapshot_bounded(&raw, MAX_NOSTRFACE_DECOMPRESSED_BYTES)?;
    let catalog =
        serde_json::from_slice(&json).map_err(|e| OpenFaceError::InvalidPayload(e.to_string()))?;
    let response = verify_catalog(catalog, data_dir, base, ctx.via_tor);
    if let Some(dir) = data_dir {
        persist_verified_nostrface_catalog(dir, &response, etag, last_modified);
    }
    Ok(response)
}

pub(crate) fn verify_catalog(
    mut catalog: Catalog,
    data_dir: Option<&Path>,
    api_base: String,
    via_tor: bool,
) -> NostrFaceCatalogResponse {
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
    NostrFaceCatalogResponse {
        from_cache: false,
        not_modified: false,
        api_base,
        via_tor,
        generated_at: catalog.generated_at,
        entries,
        skipped_unverified,
        note: "Only listings signed by the NostrFace indexer are shown.".into(),
    }
}

pub(crate) fn merged_trackers(
    event: &VerifiedNostrFaceEvent,
    mut trackers: Vec<String>,
) -> Vec<String> {
    let announced = event.trackers.iter().map(String::as_str);
    for tracker in announced.chain(NOSTRFACE_DEFAULT_TRACKERS.iter().copied()) {
        if !trackers.iter().any(|t| t == tracker) {
            trackers.push(tracker.into());
        }
    }
    trackers
}

fn inventory_size(event: &VerifiedNostrFaceEvent) -> Result<u64, OpenFaceError> {
    if !(1..=NOSTRFACE_MAX_FILES).contains(&event.files.len()) {
        return Err(invalid("Invalid number of files in the NostrFace listing."));
    }
    let mut total = 0u64;
    for f in &event.files {
        validate_safe_relative_path(&f.path).map_err(invalid)?;
        if !is_hex(&f.sha256, 64)
            || (!f.pieces_root.is_empty()
                && (!is_hex(&f.pieces_root, 64)
                    || (1..=16_384).contains(&f.size_bytes) && f.pieces_root != f.sha256))
        {
            return Err(invalid("Invalid file hash in the NostrFace listing."));
        }
        total = total
            .checked_add(f.size_bytes)
            .ok_or_else(|| invalid("File size overflow."))?;
    }
    Ok(total)
}

/// A local inventory for the install coordinator. The piece hash is a placeholder,
/// so only the signed per-file SHA-256 pins can authorize these HTTPS downloads.
pub fn build_nostrface_webseed_package_from_event(
    api_base: &str,
    event: &VerifiedNostrFaceEvent,
    include_patterns: &[String],
    verified_snapshot_manifests: &[VerifiedSnapshotManifest],
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    let total = inventory_size(event)?;
    let mut files: Vec<_> = event.files.iter().collect();
    files.sort_unstable_by(|a, b| compare_canonical_paths(&a.path, &b.path));
    let trackers = merged_trackers(event, Vec::new());
    let mut bytes = b"d8:announce".to_vec();
    enc_bytes(&mut bytes, trackers[0].as_bytes());
    bytes.extend_from_slice(b"13:announce-listll");
    for tracker in &trackers {
        enc_bytes(&mut bytes, tracker.as_bytes());
    }
    bytes.extend_from_slice(b"ee4:infod");
    if let [file] = files.as_slice() {
        enc_bytes(&mut bytes, b"length");
        enc_int(&mut bytes, file.size_bytes);
        enc_bytes(&mut bytes, b"name");
        enc_bytes(&mut bytes, file.path.as_bytes());
    } else {
        bytes.extend_from_slice(b"5:filesl");
        for file in files {
            bytes.extend_from_slice(b"d6:length");
            enc_int(&mut bytes, file.size_bytes);
            bytes.extend_from_slice(b"4:pathl");
            for segment in file.path.split('/') {
                enc_bytes(&mut bytes, segment.as_bytes());
            }
            bytes.extend_from_slice(b"ee");
        }
        bytes.extend_from_slice(b"e4:name");
        enc_bytes(&mut bytes, event.repo_id.replace('/', "--").as_bytes());
    }
    enc_bytes(&mut bytes, b"piece length");
    enc_int(&mut bytes, total.max(16_384));
    enc_bytes(&mut bytes, b"pieces");
    enc_bytes(&mut bytes, &[0; 20]);
    bytes.extend_from_slice(b"ee");
    assemble_package(
        api_base,
        event,
        bytes,
        include_patterns,
        verified_snapshot_manifests,
        false,
    )
}

pub fn build_nostrface_verified_package_from_parts(
    api_base: &str,
    event: &VerifiedNostrFaceEvent,
    torrent_bytes: Vec<u8>,
    include_patterns: &[String],
    verified_snapshot_manifests: &[VerifiedSnapshotManifest],
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    assemble_package(
        api_base,
        event,
        torrent_bytes,
        include_patterns,
        verified_snapshot_manifests,
        true,
    )
}

fn assemble_package(
    api_base: &str,
    event: &VerifiedNostrFaceEvent,
    torrent_bytes: Vec<u8>,
    include_patterns: &[String],
    verified_snapshot_manifests: &[VerifiedSnapshotManifest],
    has_torrent_blob: bool,
) -> Result<OpenFaceVerifiedPackage, OpenFaceError> {
    let parsed = parse_v1_torrent_bytes(&torrent_bytes).map_err(invalid)?;
    let real = parsed.real_files();
    if (has_torrent_blob && !parsed.infohash_v1.eq_ignore_ascii_case(&event.infohash_v1))
        || parsed
            .infohash_v2
            .as_deref()
            .is_some_and(|v| !v.eq_ignore_ascii_case(&event.infohash_v2))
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
        if parsed.infohash_v2.is_some() && tf.length > 0 {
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
    let trackers = merged_trackers(event, parsed.announce_urls.clone());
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
        has_torrent_blob,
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
    let discovery = &mut parts.binding.allowed_discovery_policy;
    if has_torrent_blob {
        discovery.approved_trackers = entry.manifest.trackers.clone();
    } else {
        discovery.approved_trackers.clear();
        discovery.allow_dht = false;
        discovery.allow_pex = false;
        parts.binding.approved_metadata_urls.clear();
    }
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

impl NostrFacePackageRequest<'_> {
    fn matches(&self, event: &VerifiedNostrFaceEvent) -> bool {
        let matches =
            |pin: Option<&str>, actual: &str| pin.is_none_or(|p| actual.eq_ignore_ascii_case(p));
        event.repo_id.eq_ignore_ascii_case(self.repo_id)
            && matches(self.expected_infohash_v2, &event.infohash_v2)
            && matches(self.expected_revision, &event.revision)
    }

    pub(crate) async fn resolve_listing(
        &self,
        preverified: Option<VerifiedNostrFaceEvent>,
        base: &str,
    ) -> Result<NostrFaceCatalogEntry, OpenFaceError> {
        let ctx = self.control_plane;
        let lookup = |catalog: NostrFaceCatalogResponse| {
            catalog
                .entries
                .into_iter()
                .find(|item| self.matches(&item.event))
        };
        let event = if let Some(event) = preverified {
            event
        } else {
            if let Some(listing) = self
                .data_dir
                .and_then(load_cached_nostrface_catalog)
                .filter(|c| {
                    c.via_tor == ctx.via_tor && (self.api_base.is_none() || c.api_base == base)
                })
                .and_then(lookup)
            {
                return Ok(listing);
            }
            match sync_nostrface_catalog(self.data_dir, self.api_base, false, false, ctx).await {
                Ok(catalog) => {
                    if let Some(listing) = lookup(catalog) {
                        return Ok(listing);
                    }
                }
                Err(OpenFaceError::Network(_)) => {}
                Err(e) => return Err(e),
            }
            crate::nostr_relay::fetch_nostrface_event_from_relays(
                self.expected_infohash_v2.unwrap_or(self.repo_id),
                None,
                ctx,
            )
            .await?
        };
        if !self.matches(&event) {
            return Err(OpenFaceError::CatalogChanged);
        }
        Ok(NostrFaceCatalogEntry {
            event,
            seeders: 0,
            leechers: 0,
            openface_witness_verified: false,
        })
    }

    pub(crate) async fn canonical_torrent(
        &self,
        event: &VerifiedNostrFaceEvent,
    ) -> Result<Vec<u8>, OpenFaceError> {
        let ctx = self.control_plane;
        let mirror = if ctx.via_tor {
            OPENFACE_TOR_ONION_MIRROR.into()
        } else {
            validate_openface_mirror_url(self.openface_mirror)?
        };
        let url = Url::parse(&format!(
            "{mirror}/api/v1/torrents/{}.torrent",
            event.infohash_v2
        ))
        .map_err(|e| OpenFaceError::InvalidMirror(e.to_string()))?;
        let timeout = Duration::from_secs(if ctx.via_tor { 45 } else { 25 });
        let client = build_control_plane_client(ctx.tor_socks_proxy, ctx.via_tor, timeout)?;
        let resp = client.get_pinned(&url, &[]).await.map_err(gateway_error)?;
        if !resp.status().is_success() {
            return Err(OpenFaceError::Network(format!(
                "OpenFace torrent returned HTTP {}",
                resp.status()
            )));
        }
        read_bounded_bytes(resp, MAX_OPENFACE_TORRENT_BYTES).await
    }
}

impl NostrFaceCatalogEntry {
    pub(crate) fn validate_for_download(&self) -> Result<(), OpenFaceError> {
        let event = &self.event;
        let magnet = crate::inspect_magnet_uri(&event.magnet_uri, &[]).map_err(invalid)?;
        if !is_hex(&event.event_id, 64)
            || !is_hex(&event.pubkey, 64)
            || event.trusted_official_indexer
                != event
                    .pubkey
                    .eq_ignore_ascii_case(NOSTRFACE_OFFICIAL_PUBKEY_HEX)
            || event.created_at <= 0
            || event.created_at > Utc::now().timestamp() + BEP44_MAX_FUTURE_SKEW_SECS
            || event.repo_id.trim().is_empty()
            || event.repo_id.contains("..")
            || event.repo_id.contains(char::is_control)
            || !matches!(event.repo_type.as_str(), "model" | "dataset")
            || !is_hex(&event.revision, 40)
            || !Url::parse(&event.upstream_url).is_ok_and(|u| u.scheme() == "https")
            || magnet.infohash_v1 != event.infohash_v1
            || magnet.infohash_v2.as_deref() != Some(event.infohash_v2.as_str())
        {
            return Err(invalid(
                "The NostrFace listing is incomplete or inconsistent.",
            ));
        }
        if inventory_size(event)? != event.total_size_bytes
            || event
                .oap_tree_sha256
                .as_ref()
                .is_some_and(|h| compute_oap_tree_sha256(&event.files).as_ref() != Some(h))
        {
            return Err(invalid(
                "The file inventory differs from the NostrFace listing.",
            ));
        }
        Ok(())
    }

    pub(crate) fn https_available(&self) -> bool {
        self.event
            .upstream_url
            .starts_with("https://huggingface.co/")
            || self
                .event
                .webseeds
                .iter()
                .any(|u| u.starts_with("https://"))
    }

    pub(crate) fn apply_health(&self, pkg: &mut OpenFaceVerifiedPackage) {
        pkg.audited.seeder_count = self.seeders;
        pkg.entry.seeder_count = self.seeders;
        pkg.entry.tracker_seeders = self.seeders;
        pkg.entry.tracker_leechers = self.leechers;
        pkg.audited.tracker_seeders = self.seeders;
        pkg.audited.tracker_leechers = self.leechers;
    }
}

pub async fn fetch_nostrface_verified_package(
    mut req: NostrFacePackageRequest<'_>,
) -> Result<(OpenFaceVerifiedPackage, bool), OpenFaceError> {
    let catalog = fetch_nostrface_catalog(req.data_dir, req.api_base, req.control_plane).await?;
    req.control_plane.via_tor = catalog.via_tor;
    let listing = catalog
        .entries
        .into_iter()
        .find(|item| req.matches(&item.event))
        .ok_or_else(|| invalid("Selected NostrFace revision or torrent not found."))?;
    let bytes = req.canonical_torrent(&listing.event).await?;
    let manifests = req
        .data_dir
        .filter(|_| listing.openface_witness_verified)
        .map(verified_manifests_in_local_snapshot)
        .unwrap_or_default();
    let mut pkg = build_nostrface_verified_package_from_parts(
        &catalog.api_base,
        &listing.event,
        bytes,
        req.include_patterns,
        &manifests,
    )?;
    listing.apply_health(&mut pkg);
    Ok((pkg, listing.https_available()))
}
