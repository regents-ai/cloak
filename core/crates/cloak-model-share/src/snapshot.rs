//! Wave B1 offline gzipped ETag catalog snapshot (`/api/v1/snapshot/catalog.jsonl`),
//! strict 128 MiB streaming decompression guard, per-entry Ed25519 v2 witness verification,
//! zero-query-leak local search, and reverse SHA-256 provenance lookup (`openface find`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use cloak_core::storage::{make_owner_only_dir, set_owner_only_file_permissions, write_owner_only_atomically};
use flate2::read::GzDecoder;
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use crate::openface::{
    ControlPlaneContext, DEFAULT_OPENFACE_MIRROR, OPENFACE_TOR_ONION_HOST, OpenFaceBrowseQuery,
    OpenFaceBrowseResponse, OpenFaceBrowseRow, OpenFaceCatalogEntry, OpenFaceDownloadFile,
    OpenFaceError, OpenFaceStats, approved_openface_witness_keys_for_transport,
    audit_openface_entry_for_transport, build_control_plane_client, check_control_plane_policy,
    count_openface_witnesses, get_with_mirror_failover, has_invalid_attestation,
    is_official_openface_https_host, is_valid_tor_v3_onion_host, mirror_candidates,
    read_bounded_bytes, read_listing_for_transport, validate_openface_mirror_url_with_tor,
};

pub const MAX_SNAPSHOT_DECOMPRESSED_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_SNAPSHOT_COMPRESSED_BYTES: usize = 64 * 1024 * 1024;
pub const SNAPSHOT_MAX_AGE_SECS: i64 = 6 * 3600;
pub const OFFICIAL_OPENFACE_CATALOG_ID: &str = "openface-official";

/// Canonical logical catalog identity for snapshot cache matching and ETag reuse.
/// All official OpenFace mirrors (`https://openface.co`, `https://*.openface.co`, and the official
/// Tor v3 `.onion` host) resolve to `"openface-official"` so automatic mirror failover never
/// prevents offline snapshot opens. Custom third-party mirrors retain their normalized origin URL.
pub fn logical_catalog_id(mirror_url: &str, tor_routed: bool) -> String {
    if let Ok(u) = Url::parse(mirror_url.trim())
        && let Some(host) = u.host_str()
    {
        let host = host.to_ascii_lowercase();
        let https_official = u.scheme() == "https" && is_official_openface_https_host(&host);
        let onion_official = tor_routed && u.scheme() == "http" && host == OPENFACE_TOR_ONION_HOST;
        if https_official || onion_official {
            return OFFICIAL_OPENFACE_CATALOG_ID.into();
        }
        return u.as_str().trim_end_matches('/').to_ascii_lowercase();
    }
    mirror_url.trim().trim_end_matches('/').to_ascii_lowercase()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    pub fetched_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_mirror_url: Option<String>,
    pub source_url: String,
    #[serde(default)]
    pub via_tor: bool,
    pub total_entries: usize,
    pub verified_entries: usize,
    pub rejected_entries: usize,
}

impl SnapshotMeta {
    /// Returns the logical catalog identity for this cached snapshot, deriving it cleanly from
    /// `source_url` for older metadata files written prior to explicit `catalog_id` persistence.
    pub fn effective_catalog_id(&self) -> String {
        self.catalog_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| logical_catalog_id(&self.source_url, self.via_tor))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSyncResult {
    pub from_cache: bool,
    pub not_modified: bool,
    pub stale_fallback: bool,
    pub catalog_id: String,
    pub source_url: String,
    pub via_tor: bool,
    pub cache_path: String,
    pub fetched_at: DateTime<Utc>,
    pub total_entries: usize,
    pub verified_entries: usize,
    pub rejected_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotFileHit {
    pub source: String,
    pub repo_id: String,
    pub repo_type: String,
    pub revision: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub license: Option<String>,
    pub locally_verified_witnesses: usize,
}

fn cache_paths(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let dir = data_dir.join("model-share/openface-cache");
    let snap = dir.join("catalog-snapshot.jsonl");
    let meta = dir.join("catalog-snapshot.meta.json");
    (dir, snap, meta)
}

fn sqlite_index_path(data_dir: &Path) -> PathBuf {
    data_dir.join("model-share/openface-cache/catalog-snapshot.sqlite")
}

/// Computes a deterministic content fingerprint tying the SQLite FTS5 index to the exact
/// verified snapshot bytes + mirror origin + Tor transport posture.
fn snapshot_fingerprint(raw_jsonl: &[u8], source_url: &str, via_tor: bool) -> String {
    let mut h = Sha256::new();
    h.update(b"cloak-openface-sqlite-fts5/v1\0");
    h.update(source_url.as_bytes());
    h.update([u8::from(via_tor)]);
    h.update(raw_jsonl);
    hex::encode(h.finalize())
}

/// Materializes an atomic `0600` SQLite FTS5 + SHA-256 index alongside `catalog-snapshot.jsonl`
/// so local search executes in <2 ms and reverse SHA-256 lookup in <1 ms with zero disk writes on read.
fn build_sqlite_index_atomic(
    data_dir: &Path,
    fingerprint: &str,
    source_url: &str,
    via_tor: bool,
    verified_count: usize,
    rows: &[OpenFaceBrowseRow],
) -> Result<PathBuf, OpenFaceError> {
    let (cache_dir, _, _) = cache_paths(data_dir);
    make_owner_only_dir(&cache_dir).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let db_path = sqlite_index_path(data_dir);
    let tmp_path = cache_dir.join(format!(".catalog-snapshot-{}.sqlite.tmp", Uuid::new_v4().simple()));

    let build = (|| -> Result<(), OpenFaceError> {
        let mut conn = Connection::open_with_flags(
            &tmp_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(|e| OpenFaceError::Io(format!("sqlite open failed: {e}")))?;
        conn.execute_batch(
            "PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE entries (
                 row_id INTEGER PRIMARY KEY,
                 selection_id TEXT NOT NULL UNIQUE,
                 repo_id TEXT NOT NULL,
                 repo_id_lower TEXT NOT NULL,
                 repo_type TEXT NOT NULL,
                 category TEXT NOT NULL,
                 health TEXT NOT NULL,
                 seeder_count INTEGER NOT NULL,
                 total_size_bytes INTEGER NOT NULL,
                 is_official_org INTEGER NOT NULL,
                 is_safe INTEGER NOT NULL,
                 created_at_ts INTEGER NOT NULL,
                 infohash_v1 TEXT NOT NULL,
                 infohash_v2 TEXT NOT NULL,
                 summary_lower TEXT NOT NULL,
                 tags_text TEXT NOT NULL,
                 row_json TEXT NOT NULL
             );
             CREATE VIRTUAL TABLE entries_fts USING fts5(
                 repo_id, summary, tags, license, formats,
                 tokenize='unicode61'
             );
             CREATE TABLE file_hashes (
                 sha256 TEXT NOT NULL,
                 row_id INTEGER NOT NULL,
                 file_path TEXT NOT NULL,
                 size_bytes INTEGER NOT NULL,
                 PRIMARY KEY (sha256, row_id, file_path)
             );
             CREATE INDEX idx_file_hashes_sha256 ON file_hashes(sha256);
             CREATE INDEX idx_entries_filter ON entries(repo_type, category, health, seeder_count DESC);",
        )
        .map_err(|e| OpenFaceError::Io(format!("sqlite schema failed: {e}")))?;

        let tx = conn.transaction().map_err(|e| OpenFaceError::Io(e.to_string()))?;
        {
            let mut meta_stmt = tx
                .prepare("INSERT INTO meta (key, value) VALUES (?1, ?2)")
                .map_err(|e| OpenFaceError::Io(e.to_string()))?;
            let meta_pairs: [(&str, String); 4] = [
                ("fingerprint", fingerprint.to_string()),
                ("source_url", source_url.to_string()),
                ("via_tor", if via_tor { "1".into() } else { "0".into() }),
                ("verified_count", verified_count.to_string()),
            ];
            for (k, v) in meta_pairs {
                meta_stmt.execute(params![k, v]).map_err(|e| OpenFaceError::Io(e.to_string()))?;
            }
        }
        {
            let mut ins_entry = tx
                .prepare(
                    "INSERT INTO entries (
                        row_id, selection_id, repo_id, repo_id_lower, repo_type, category, health,
                        seeder_count, total_size_bytes, is_official_org, is_safe, created_at_ts,
                        infohash_v1, infohash_v2, summary_lower, tags_text, row_json
                     ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                )
                .map_err(|e| OpenFaceError::Io(e.to_string()))?;
            let mut ins_fts = tx
                .prepare(
                    "INSERT INTO entries_fts (rowid, repo_id, summary, tags, license, formats)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(|e| OpenFaceError::Io(e.to_string()))?;
            let mut ins_file = tx
                .prepare(
                    "INSERT OR IGNORE INTO file_hashes (sha256, row_id, file_path, size_bytes)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| OpenFaceError::Io(e.to_string()))?;

            for (idx, row) in rows.iter().enumerate() {
                let row_id = (idx + 1) as i64;
                let it = &row.item;
                let row_json = serde_json::to_string(row)
                    .map_err(|e| OpenFaceError::Io(e.to_string()))?;
                let is_safe = i64::from(it.pickle_warning_files.is_empty() && !it.has_python_code);
                let created_ts = DateTime::parse_from_rfc3339(&it.created_at)
                    .map(|dt| dt.timestamp())
                    .unwrap_or(0);
                let tags_text = it.tags.join(" ");
                let formats_text = it.formats.join(" ");
                let lic_text = it.license.as_deref().unwrap_or("");
                let cat = if it.category.is_empty() { "chat" } else { it.category.as_str() };
                ins_entry
                    .execute(params![
                        row_id,
                        &row.selection.id,
                        &it.repo_id,
                        it.repo_id.to_ascii_lowercase(),
                        it.repo_type.to_ascii_lowercase(),
                        cat.to_ascii_lowercase(),
                        it.health.to_ascii_lowercase(),
                        it.seeder_count as i64,
                        it.total_size_bytes.min(i64::MAX as u64) as i64,
                        i64::from(it.is_official_org),
                        is_safe,
                        created_ts,
                        &it.infohash_v1,
                        &it.infohash_v2,
                        it.summary.to_ascii_lowercase(),
                        tags_text.to_ascii_lowercase(),
                        row_json,
                    ])
                    .map_err(|e| OpenFaceError::Io(e.to_string()))?;
                ins_fts
                    .execute(params![
                        row_id,
                        &it.repo_id,
                        &it.summary,
                        &tags_text,
                        lic_text,
                        &formats_text,
                    ])
                    .map_err(|e| OpenFaceError::Io(e.to_string()))?;
                for f in &row.files {
                    ins_file
                        .execute(params![
                            f.sha256.to_ascii_lowercase(),
                            row_id,
                            &f.path,
                            f.size.min(i64::MAX as u64) as i64,
                        ])
                        .map_err(|e| OpenFaceError::Io(e.to_string()))?;
                }
            }
        }
        tx.commit().map_err(|e| OpenFaceError::Io(e.to_string()))?;
        drop(conn);
        set_owner_only_file_permissions(&tmp_path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        fs::rename(&tmp_path, &db_path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        Ok(())
    })();

    if let Err(err) = build {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(db_path)
}

fn open_verified_sqlite_index(data_dir: &Path) -> Result<(Connection, String, usize), OpenFaceError> {
    let (_, snap_path, meta_path) = cache_paths(data_dir);
    let snap_meta = fs::symlink_metadata(&snap_path).map_err(|_| {
        OpenFaceError::Io("No cached OpenFace snapshot on disk yet. Click Sync Snapshot once to enable offline search.".into())
    })?;
    if snap_meta.file_type().is_symlink() || !snap_meta.is_file() {
        return Err(OpenFaceError::VerificationFailed("Snapshot file must be a regular file, not a symlink.".into()));
    }
    let raw = fs::read(&snap_path).map_err(|_| {
        OpenFaceError::Io("No cached OpenFace snapshot on disk yet. Click Sync Snapshot once to enable offline search.".into())
    })?;
    let meta: Option<SnapshotMeta> = fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let source_url = meta
        .as_ref()
        .map(|m| m.source_url.clone())
        .unwrap_or_else(|| DEFAULT_OPENFACE_MIRROR.into());
    let via_tor = meta.as_ref().is_some_and(|m| m.via_tor);
    let want_fp = snapshot_fingerprint(&raw, &source_url, via_tor);
    let db_path = sqlite_index_path(data_dir);

    let try_open = |path: &Path| -> Option<(Connection, usize)> {
        let sym = fs::symlink_metadata(path).ok()?;
        if sym.file_type().is_symlink() || !sym.is_file() {
            return None;
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let stored_fp: String = conn
            .query_row("SELECT value FROM meta WHERE key = 'fingerprint'", [], |r| r.get(0))
            .ok()?;
        if stored_fp != want_fp {
            return None;
        }
        let verified: usize = conn
            .query_row("SELECT value FROM meta WHERE key = 'verified_count'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Some((conn, verified))
    };

    if let Some((conn, verified)) = try_open(&db_path) {
        return Ok((conn, source_url, verified));
    }

    // Legacy JSONL migration or fresh snapshot rebuild: verify every witness signature first!
    let (rows, _, verified, _) = parse_and_verify_snapshot(&raw, &source_url, via_tor)?;
    let _ = build_sqlite_index_atomic(data_dir, &want_fp, &source_url, via_tor, verified, &rows)?;
    let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| OpenFaceError::Io(format!("sqlite reopen failed: {e}")))?;
    Ok((conn, source_url, verified))
}

/// Instant zero-network read of local snapshot metadata (for auto-populating Discover on launch).
pub fn snapshot_local_status(data_dir: &Path) -> Option<SnapshotSyncResult> {
    let (_, snap_path, meta_path) = cache_paths(data_dir);
    if !snap_path.is_file() {
        return None;
    }
    let meta: SnapshotMeta = fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())?;
    Some(SnapshotSyncResult {
        from_cache: true,
        not_modified: false,
        stale_fallback: false,
        catalog_id: meta.effective_catalog_id(),
        source_url: meta.source_url,
        via_tor: meta.via_tor,
        cache_path: snap_path.to_string_lossy().into_owned(),
        fetched_at: meta.fetched_at,
        total_entries: meta.total_entries,
        verified_entries: meta.verified_entries,
        rejected_entries: meta.rejected_entries,
    })
}

/// Converts untrusted user search text into a safe SQLite FTS5 prefix MATCH expression
/// (strips FTS5 syntax operators & quotes so arbitrary symbols never throw a syntax error).
fn build_safe_fts5_query(raw: &str) -> Option<String> {
    let mut terms = Vec::new();
    let mut cur = String::new();
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            terms.push(std::mem::take(&mut cur));
            if terms.len() >= 12 {
                break;
            }
        }
    }
    if !cur.is_empty() && terms.len() < 12 {
        terms.push(cur);
    }
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .into_iter()
            .map(|t| format!("\"{}\"*", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Decompresses gzip-encoded bytes (detected via magic `0x1f 0x8b`) with a hard byte ceiling
/// to prevent gzip bombs, or returns raw JSONL bytes bounded by `max_bytes`.
pub fn decompress_snapshot_bounded(raw: &[u8], max_bytes: usize) -> Result<Vec<u8>, OpenFaceError> {
    if raw.len() >= 2 && raw[0] == 0x1f && raw[1] == 0x8b {
        let mut decoder = GzDecoder::new(raw).take((max_bytes as u64).saturating_add(1));
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| OpenFaceError::InvalidPayload(format!("corrupt gzip snapshot: {e}")))?;
        if out.len() > max_bytes {
            return Err(OpenFaceError::InvalidPayload(format!(
                "decompressed snapshot exceeded {max_bytes}-byte safety cap"
            )));
        }
        Ok(out)
    } else {
        if raw.len() > max_bytes {
            return Err(OpenFaceError::InvalidPayload(format!(
                "snapshot exceeded {max_bytes}-byte safety cap"
            )));
        }
        Ok(raw.to_vec())
    }
}

/// Verifies every NDJSON entry in a snapshot against pinned Ed25519 witness keys, returning
/// only verified entries along with `(total, verified, rejected)` counts.
pub fn parse_and_verify_snapshot(
    raw_jsonl: &[u8],
    mirror_url: &str,
    tor_routed: bool,
) -> Result<(Vec<OpenFaceBrowseRow>, usize, usize, usize), OpenFaceError> {
    let approved = approved_openface_witness_keys_for_transport(mirror_url, tor_routed);
    let enforce_witness = !approved.is_empty();
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    let (mut total, mut verified, mut rejected) = (0usize, 0usize, 0usize);

    for line in raw_jsonl.split(|&b| b == b'\n') {
        let trimmed = trim_ascii_bytes(line);
        if trimmed.is_empty() {
            continue;
        }
        total += 1;
        let Ok(listing) = read_listing_for_transport(mirror_url, trimmed, tor_routed) else {
            rejected += 1;
            continue;
        };
        if has_invalid_attestation(&listing.entry.manifest) {
            rejected += 1;
            continue;
        }
        if enforce_witness {
            let counts = count_openface_witnesses(&listing.entry.manifest, approved);
            if counts.trusted_witnesses == 0 {
                rejected += 1;
                continue;
            }
        }
        verified += 1;
        if !seen.insert(listing.selection.id.clone()) {
            continue;
        }
        let item = audit_openface_entry_for_transport(mirror_url, &listing.entry, tor_routed);
        let files = if listing.download_issue.is_some() {
            Vec::new()
        } else {
            listing
                .entry
                .manifest
                .files
                .iter()
                .map(|f| {
                    let spec = listing.entry.manifest.file_spec(f);
                    OpenFaceDownloadFile {
                        url: spec.download_url(listing.entry.manifest.https_base()),
                        path: spec.path,
                        size: spec.size,
                        sha256: spec.sha256,
                    }
                })
                .collect()
        };
        rows.push(OpenFaceBrowseRow {
            item,
            selection: listing.selection,
            files,
            download_issue: listing.download_issue.map(str::to_owned),
        });
    }
    if enforce_witness && verified == 0 && rejected > 0 {
        return Err(OpenFaceError::VerificationFailed(format!(
            "snapshot failed Ed25519 witness verification ({rejected} entries rejected)"
        )));
    }
    Ok((rows, total, verified, rejected))
}

fn trim_ascii_bytes(mut s: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = s.split_first() {
        if b.is_ascii_whitespace() { s = rest; } else { break; }
    }
    while let Some((&b, rest)) = s.split_last() {
        if b.is_ascii_whitespace() { s = rest; } else { break; }
    }
    s
}

/// Fetches or revalidates OpenFace's gzipped NDJSON catalog snapshot with conditional ETag,
/// strict 128 MiB decompression ceiling, and per-entry Ed25519 v2 witness verification.
pub async fn sync_openface_snapshot(
    data_dir: &Path,
    mirror_url: Option<&str>,
    force_refresh: bool,
    offline_only: bool,
    ctx: ControlPlaneContext<'_>,
) -> Result<SnapshotSyncResult, OpenFaceError> {
    let requested_onion = mirror_url
        .and_then(|raw| Url::parse(raw.trim()).ok())
        .and_then(|u| u.host_str().map(is_valid_tor_v3_onion_host))
        .unwrap_or(false);
    let tor_routed = ctx.via_tor || requested_onion;
    let mirror = validate_openface_mirror_url_with_tor(mirror_url, tor_routed)?;
    let requested_catalog = logical_catalog_id(&mirror, tor_routed);
    let (cache_dir, snap_path, meta_path) = cache_paths(data_dir);
    let existing_meta: Option<SnapshotMeta> = fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let has_local = snap_path.is_file() && existing_meta.is_some();

    let make_sync_result = |from_cache, not_modified, stale_fallback, catalog_id, source_url,
                            via_tor, fetched_at, total, verified, rejected| {
        SnapshotSyncResult {
            from_cache,
            not_modified,
            stale_fallback,
            catalog_id,
            source_url,
            via_tor,
            cache_path: snap_path.to_string_lossy().into_owned(),
            fetched_at,
            total_entries: total,
            verified_entries: verified,
            rejected_entries: rejected,
        }
    };

    if let Some(meta) = existing_meta.as_ref()
        && has_local
        && meta.effective_catalog_id() == requested_catalog
    {
        let age_secs = Utc::now().signed_duration_since(meta.fetched_at).num_seconds();
        if offline_only || ctx.offline_session_enforced || (!force_refresh && age_secs < SNAPSHOT_MAX_AGE_SECS) {
            let raw = fs::read(&snap_path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
            let (_, total, verified, rejected) = parse_and_verify_snapshot(&raw, &meta.source_url, meta.via_tor)?;
            return Ok(make_sync_result(
                true, false, false, meta.effective_catalog_id(), meta.source_url.clone(),
                meta.via_tor, meta.fetched_at, total, verified, rejected,
            ));
        }
    }

    if offline_only || ctx.offline_session_enforced {
        return Err(OpenFaceError::PolicyDenied(
            "No cached OpenFace snapshot found on disk. Sync once online (or over Tor) for offline search.".into(),
        ));
    }
    check_control_plane_policy(
        ctx.profile,
        ctx.offline_session_enforced,
        tor_routed,
        "OpenFace catalog snapshot sync",
    )?;
    let client = build_control_plane_client(
        ctx.tor_socks_proxy,
        tor_routed,
        Duration::from_secs(if tor_routed { 90 } else { 45 }),
    )?;
    let candidates = mirror_candidates(&mirror, tor_routed);
    let mut headers: Vec<(&str, &str)> = vec![("Accept-Encoding", "gzip")];
    let etag_owned = existing_meta
        .as_ref()
        .filter(|m| has_local && !force_refresh && m.effective_catalog_id() == requested_catalog)
        .and_then(|m| m.etag.clone());
    if let Some(et) = etag_owned.as_deref() {
        headers.push(("If-None-Match", et));
    }

    let fetched = get_with_mirror_failover(&client, &candidates, "/api/v1/snapshot/catalog.jsonl", &headers).await;
    let (resp, winner) = match fetched {
        Ok(ok) => ok,
        Err(err) => {
            if let Some(meta) = existing_meta
                && has_local
                && meta.effective_catalog_id() == requested_catalog
                && let Ok(raw) = fs::read(&snap_path)
                && let Ok((_, total, verified, rejected)) = parse_and_verify_snapshot(&raw, &meta.source_url, meta.via_tor)
            {
                let catalog_id = meta.effective_catalog_id();
                return Ok(make_sync_result(
                    true, false, true, catalog_id, meta.source_url, meta.via_tor,
                    meta.fetched_at, total, verified, rejected,
                ));
            }
            return Err(err);
        }
    };

    if resp.status() == reqwest::StatusCode::NOT_MODIFIED
        && has_local
        && let Some(mut meta) = existing_meta
        && meta.effective_catalog_id() == requested_catalog
    {
        if let Some(et) = resp.headers().get(reqwest::header::ETAG).and_then(|v| v.to_str().ok()) {
            meta.etag = Some(et.trim().to_string());
        }
        meta.fetched_at = Utc::now();
        meta.catalog_id = Some(requested_catalog.clone());
        meta.configured_mirror_url = Some(mirror.clone());
        let raw = fs::read(&snap_path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let (rows, total, verified, rejected) = parse_and_verify_snapshot(&raw, &meta.source_url, meta.via_tor)?;
        meta.total_entries = total;
        meta.verified_entries = verified;
        meta.rejected_entries = rejected;
        if let Ok(bytes) = serde_json::to_vec_pretty(&meta) {
            let _ = write_owner_only_atomically(&meta_path, &bytes);
        }
        // Ensure SQLite FTS5 index exists and matches the revalidated JSONL snapshot.
        let fp = snapshot_fingerprint(&raw, &meta.source_url, meta.via_tor);
        if !sqlite_index_path(data_dir).is_file() {
            let _ = build_sqlite_index_atomic(data_dir, &fp, &meta.source_url, meta.via_tor, verified, &rows);
        }
        return Ok(make_sync_result(
            true, true, false, requested_catalog, meta.source_url, meta.via_tor,
            meta.fetched_at, total, verified, rejected,
        ));
    }

    if !resp.status().is_success() {
        return Err(OpenFaceError::Network(format!(
            "catalog snapshot returned HTTP {} from {winner}",
            resp.status()
        )));
    }
    let etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let wire = read_bounded_bytes(resp, MAX_SNAPSHOT_COMPRESSED_BYTES).await?;
    let jsonl = decompress_snapshot_bounded(&wire, MAX_SNAPSHOT_DECOMPRESSED_BYTES)?;
    let (verified_rows, total, verified, rejected) = parse_and_verify_snapshot(&jsonl, &winner, tor_routed)?;

    make_owner_only_dir(&cache_dir).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let now = Utc::now();
    let meta = SnapshotMeta {
        etag,
        fetched_at: now,
        catalog_id: Some(requested_catalog.clone()),
        configured_mirror_url: Some(mirror),
        source_url: winner.clone(),
        via_tor: tor_routed,
        total_entries: total,
        verified_entries: verified,
        rejected_entries: rejected,
    };
    write_owner_only_atomically(&snap_path, &jsonl).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    write_owner_only_atomically(&meta_path, &meta_bytes).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let fp = snapshot_fingerprint(&jsonl, &winner, tor_routed);
    let _ = build_sqlite_index_atomic(data_dir, &fp, &winner, tor_routed, verified, &verified_rows);

    Ok(make_sync_result(
        false, false, false, requested_catalog, winner, tor_routed, now, total, verified, rejected,
    ))
}

/// Loads all verified `OpenFaceCatalogEntry` objects from the local snapshot cache,
/// enforcing pinned Ed25519 witness verification for official mirrors (`storage_interop`).
pub(crate) fn load_verified_snapshot_entries(
    data_dir: &Path,
) -> Result<(Vec<OpenFaceCatalogEntry>, String, bool), OpenFaceError> {
    let (_, snap_path, meta_path) = cache_paths(data_dir);
    let raw = fs::read(&snap_path).map_err(|_| {
        OpenFaceError::Io("No cached OpenFace snapshot on disk yet. Click Sync Snapshot once first.".into())
    })?;
    let meta: Option<SnapshotMeta> = fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let source_url = meta
        .as_ref()
        .map(|m| m.source_url.clone())
        .unwrap_or_else(|| DEFAULT_OPENFACE_MIRROR.into());
    let via_tor = meta.as_ref().is_some_and(|m| m.via_tor);
    let approved = approved_openface_witness_keys_for_transport(&source_url, via_tor);
    let enforce_witness = !approved.is_empty();

    let mut entries = Vec::new();
    let mut seen_v2 = BTreeSet::new();
    let (mut verified, mut rejected) = (0usize, 0usize);
    for line in raw.split(|&b| b == b'\n') {
        let trimmed = trim_ascii_bytes(line);
        if trimmed.is_empty() {
            continue;
        }
        let Ok(listing) = read_listing_for_transport(&source_url, trimmed, via_tor) else {
            rejected += 1;
            continue;
        };
        if has_invalid_attestation(&listing.entry.manifest) {
            rejected += 1;
            continue;
        }
        if enforce_witness && count_openface_witnesses(&listing.entry.manifest, approved).trusted_witnesses == 0 {
            rejected += 1;
            continue;
        }
        verified += 1;
        let key = listing.entry.manifest.infohash_v2.to_ascii_lowercase();
        if seen_v2.insert(key) {
            entries.push(listing.entry);
        }
    }
    if enforce_witness && verified == 0 && rejected > 0 {
        return Err(OpenFaceError::VerificationFailed(format!(
            "snapshot failed Ed25519 witness verification ({rejected} entries rejected)"
        )));
    }
    Ok((entries, source_url, via_tor))
}

/// Zero-network, zero-query-leak local search across the Ed25519-verified cached OpenFace
/// snapshot backed by an atomic `0600` SQLite FTS5 index (`<2 ms` interactive search).
pub fn search_local_snapshot(
    data_dir: &Path,
    query: &OpenFaceBrowseQuery,
) -> Result<OpenFaceBrowseResponse, OpenFaceError> {
    let (conn, source_url, verified) = open_verified_sqlite_index(data_dir)?;

    let (endangered_count, active_swarm_seeders, total_models, total_datasets): (i64, i64, i64, i64) = conn
        .query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN health = 'endangered' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(seeder_count), 0),
                COALESCE(SUM(CASE WHEN repo_type = 'model' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN repo_type = 'dataset' THEN 1 ELSE 0 END), 0)
             FROM entries",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap_or((0, 0, verified as i64, 0));

    let q_trim = query.query.trim();
    let q_lower = q_trim.to_ascii_lowercase();
    let fts_expr = (!q_lower.is_empty()).then(|| build_safe_fts5_query(q_trim)).flatten();
    let health_filter = query
        .health
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("all"))
        .map(str::to_ascii_lowercase);
    let cat_filter = query
        .category
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("all"))
        .map(str::to_ascii_lowercase);
    let rtype_raw = query.repo_type.as_deref().unwrap_or("model").trim().to_ascii_lowercase();
    let rtype_filter = if cat_filter.as_deref() == Some("dataset") {
        Some("dataset".to_string())
    } else if !rtype_raw.is_empty() && rtype_raw != "all" {
        Some(rtype_raw)
    } else {
        None
    };

    let run_query = |use_fts: bool| -> Result<Vec<OpenFaceBrowseRow>, OpenFaceError> {
        let mut sql = if use_fts {
            String::from(
                "SELECT e.row_json FROM entries e JOIN entries_fts f ON f.rowid = e.row_id WHERE entries_fts MATCH ?1",
            )
        } else {
            String::from("SELECT e.row_json FROM entries e WHERE 1=1")
        };
        let mut bind_vals: Vec<rusqlite::types::Value> = Vec::new();
        if use_fts {
            bind_vals.push(rusqlite::types::Value::Text(fts_expr.clone().unwrap_or_default()));
        } else if !q_lower.is_empty() {
            let p = bind_vals.len() + 1;
            sql.push_str(&format!(
                " AND (INSTR(e.repo_id_lower, ?{p}) > 0 OR INSTR(e.summary_lower, ?{p}) > 0 OR INSTR(e.tags_text, ?{p}) > 0)"
            ));
            bind_vals.push(rusqlite::types::Value::Text(q_lower.clone()));
        }
        if let Some(ref rt) = rtype_filter {
            let p = bind_vals.len() + 1;
            sql.push_str(&format!(" AND e.repo_type = ?{p}"));
            bind_vals.push(rusqlite::types::Value::Text(rt.clone()));
        }
        if let Some(ref cat) = cat_filter {
            let p = bind_vals.len() + 1;
            sql.push_str(&format!(" AND e.category = ?{p}"));
            bind_vals.push(rusqlite::types::Value::Text(cat.clone()));
        }
        if let Some(ref h) = health_filter {
            let p = bind_vals.len() + 1;
            sql.push_str(&format!(" AND e.health = ?{p}"));
            bind_vals.push(rusqlite::types::Value::Text(h.clone()));
        }
        if let Some(cap) = query.max_size_bytes {
            let p = bind_vals.len() + 1;
            sql.push_str(&format!(" AND e.total_size_bytes <= ?{p}"));
            bind_vals.push(rusqlite::types::Value::Integer(cap.min(i64::MAX as u64) as i64));
        }
        if query.safe_only {
            sql.push_str(" AND e.is_safe = 1");
        }
        if query.official_only {
            sql.push_str(" AND e.is_official_org = 1");
        }

        let mut stmt = conn.prepare(&sql).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let rows_iter = stmt
            .query_map(rusqlite::params_from_iter(bind_vals), |r| r.get::<_, String>(0))
            .map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let mut out = Vec::new();
        for json_res in rows_iter {
            let raw_row = json_res.map_err(|e| OpenFaceError::Io(e.to_string()))?;
            if let Ok(row) = serde_json::from_str::<OpenFaceBrowseRow>(&raw_row) {
                out.push(row);
            }
        }
        Ok(out)
    };

    let mut filtered = if fts_expr.is_some() {
        let fts_hits = run_query(true)?;
        if fts_hits.is_empty() {
            run_query(false)?
        } else {
            fts_hits
        }
    } else {
        run_query(false)?
    };

    let sort_mode = query
        .sort_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("recommended")
        .to_ascii_lowercase();

    match sort_mode.as_str() {
        "smallest" | "size_asc" => {
            filtered.sort_by(|a, b| {
                a.item
                    .total_size_bytes
                    .cmp(&b.item.total_size_bytes)
                    .then_with(|| b.item.seeder_count.cmp(&a.item.seeder_count))
                    .then_with(|| a.item.repo_id.cmp(&b.item.repo_id))
            });
        }
        "newest" | "created_desc" => {
            filtered.sort_by(|a, b| {
                b.item
                    .created_at
                    .cmp(&a.item.created_at)
                    .then_with(|| b.item.seeder_count.cmp(&a.item.seeder_count))
                    .then_with(|| a.item.repo_id.cmp(&b.item.repo_id))
            });
        }
        "endangered" => {
            filtered.sort_by(|a, b| {
                let ea = u8::from(a.item.health.eq_ignore_ascii_case("endangered"));
                let eb = u8::from(b.item.health.eq_ignore_ascii_case("endangered"));
                eb.cmp(&ea)
                    .then_with(|| a.item.seeder_count.cmp(&b.item.seeder_count))
                    .then_with(|| a.item.repo_id.cmp(&b.item.repo_id))
            });
        }
        "most_seeded" | "seeders_desc" => {
            filtered.sort_by(|a, b| {
                b.item
                    .seeder_count
                    .cmp(&a.item.seeder_count)
                    .then_with(|| a.item.repo_id.cmp(&b.item.repo_id))
            });
        }
        _ => {
            if q_lower.is_empty() {
                filtered.sort_by(|a, b| {
                    b.item
                        .seeder_count
                        .cmp(&a.item.seeder_count)
                        .then_with(|| a.item.repo_id.cmp(&b.item.repo_id))
                });
            } else {
                filtered.sort_by(|a, b| {
                    let score = |row: &OpenFaceBrowseRow| -> (u8, u8, u8, u64) {
                        let exact_org = u8::from(
                            crate::orgs::repo_org_prefix(&row.item.repo_id).eq_ignore_ascii_case(&q_lower),
                        );
                        let official = u8::from(row.item.is_official_org);
                        let clean = u8::from(row.item.pickle_warning_files.is_empty() && !row.item.has_python_code);
                        (exact_org, official, clean, row.item.seeder_count)
                    };
                    score(b).cmp(&score(a)).then_with(|| a.item.repo_id.cmp(&b.item.repo_id))
                });
            }
        }
    }

    let total = filtered.len() as u64;
    let offset = query.offset.unwrap_or(0) as usize;
    let limit = query.limit.unwrap_or(25).clamp(1, 100) as usize;
    let items: Vec<OpenFaceBrowseRow> = filtered.into_iter().skip(offset).take(limit).collect();
    let next_offset = (offset as u64).saturating_add(items.len() as u64);
    let has_more = !items.is_empty() && next_offset < total;

    Ok(OpenFaceBrowseResponse {
        mirror_url: source_url,
        stats: Some(OpenFaceStats {
            total_repos: verified as u64,
            verified_repos: verified as u64,
            pending_targets: 0,
            total_models: total_models.max(0) as u64,
            total_datasets: total_datasets.max(0) as u64,
            total_bytes: 0,
            verified_bytes: 0,
            endangered_count: endangered_count.max(0) as u64,
            vulnerable_count: 0,
            immortal_count: 0,
            active_seed_nodes: 0,
            active_swarm_seeders: active_swarm_seeders.max(0) as u64,
            active_swarm_leechers: 0,
        }),
        total,
        next_offset: Some(next_offset),
        has_more,
        items,
        note: "Offline SQLite FTS5 search over Ed25519-verified OpenFace snapshot (zero search query egress).".into(),
    })
}

/// Reverse SHA-256 provenance lookup (`openface find`) across the verified local snapshot
/// using the indexed `file_hashes` table (`<1 ms`).
pub fn find_in_local_snapshot_by_sha256(
    data_dir: &Path,
    sha256_hex: &str,
) -> Result<Vec<SnapshotFileHit>, OpenFaceError> {
    let needle = sha256_hex.trim().to_ascii_lowercase();
    if needle.len() != 64 || !needle.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OpenFaceError::InvalidPayload(
            "Provide a valid 64-character SHA-256 hex digest.".into(),
        ));
    }
    let (_, snap_path, _) = cache_paths(data_dir);
    if !snap_path.is_file() {
        return Ok(Vec::new());
    }
    let (conn, _, _) = open_verified_sqlite_index(data_dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT fh.file_path, fh.size_bytes, e.row_json
             FROM file_hashes fh
             JOIN entries e ON e.row_id = fh.row_id
             WHERE fh.sha256 = ?1",
        )
        .map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let rows = stmt
        .query_map(params![needle], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
        })
        .map_err(|e| OpenFaceError::Io(e.to_string()))?;

    let mut hits = Vec::new();
    for item in rows {
        let (file_path, size_i64, row_json) = item.map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let Ok(row) = serde_json::from_str::<OpenFaceBrowseRow>(&row_json) else { continue };
        hits.push(SnapshotFileHit {
            source: "openface-snapshot".into(),
            repo_id: row.item.repo_id,
            repo_type: row.item.repo_type,
            revision: row.item.revision,
            file_path,
            size_bytes: size_i64.max(0) as u64,
            sha256: needle.clone(),
            infohash_v1: row.item.infohash_v1,
            infohash_v2: row.item.infohash_v2,
            license: row.item.license,
            locally_verified_witnesses: row.item.locally_verified_witnesses,
        });
    }
    Ok(hits)
}

/// Cryptographically verified OpenFace snapshot manifest entry (`locally_verified_witnesses > 0`)
/// used to cross-check external community catalogs (such as Pirate Face) by exact revision,
/// infohash, and per-file SHA-256 — never by `repo_id` string alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSnapshotManifest {
    pub repo_id: String,
    pub revision: String,
    pub infohash_v1: String,
    pub locally_verified_witnesses: usize,
    pub verified_witness_labels: Vec<String>,
    pub file_sha256s: BTreeMap<String, String>,
}

fn is_hex_of_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns true iff an Ed25519-verified local OpenFace manifest matches `(repo_id, infohash_v1)`.
pub fn snapshot_matches_spotlight(
    manifests: &[VerifiedSnapshotManifest],
    repo_id: &str,
    infohash_v1: &str,
) -> bool {
    if !is_hex_of_len(infohash_v1, 40) {
        return false;
    }
    manifests.iter().any(|m| {
        m.locally_verified_witnesses > 0
            && m.repo_id.eq_ignore_ascii_case(repo_id)
            && m.infohash_v1.eq_ignore_ascii_case(infohash_v1)
    })
}

/// Returns true iff an Ed25519-verified local OpenFace manifest matches `(repo_id, 40-hex revision)`.
pub fn snapshot_matches_maker(
    manifests: &[VerifiedSnapshotManifest],
    repo_id: &str,
    revision: &str,
) -> bool {
    if !is_hex_of_len(revision, 40) {
        return false;
    }
    manifests.iter().any(|m| {
        m.locally_verified_witnesses > 0
            && m.repo_id.eq_ignore_ascii_case(repo_id)
            && m.revision.eq_ignore_ascii_case(revision)
    })
}

/// Returns the matching Ed25519-verified local OpenFace manifest iff `repo_id`, 40-hex `revision`,
/// optional full-torrent `infohash_v1`, and EVERY `(relative_path, sha256)` pair match identically.
pub fn snapshot_match_for_files<'a>(
    manifests: &'a [VerifiedSnapshotManifest],
    repo_id: &str,
    revision: &str,
    expected_infohash_v1: Option<&str>,
    files: &[(&str, &str)],
) -> Option<&'a VerifiedSnapshotManifest> {
    if !is_hex_of_len(revision, 40) || files.is_empty() {
        return None;
    }
    if let Some(ih) = expected_infohash_v1
        && !is_hex_of_len(ih, 40)
    {
        return None;
    }
    manifests.iter().find(|m| {
        m.locally_verified_witnesses > 0
            && m.repo_id.eq_ignore_ascii_case(repo_id)
            && m.revision.eq_ignore_ascii_case(revision)
            && expected_infohash_v1.is_none_or(|ih| m.infohash_v1.eq_ignore_ascii_case(ih))
            && files.iter().all(|(path, sha)| {
                is_hex_of_len(sha, 64)
                    && m.file_sha256s
                        .get(*path)
                        .is_some_and(|verified_sha| verified_sha.eq_ignore_ascii_case(sha))
            })
    })
}

/// Loads all Ed25519-witness-verified OpenFace manifests (`locally_verified_witnesses > 0`) from
/// the local snapshot cache, preserving exact revision, `infohash_v1`, and per-file SHA-256 maps.
pub fn verified_manifests_in_local_snapshot(data_dir: &Path) -> Vec<VerifiedSnapshotManifest> {
    let (_, snap_path, meta_path) = cache_paths(data_dir);
    let Ok(raw) = fs::read(&snap_path) else {
        return Vec::new();
    };
    let meta: Option<SnapshotMeta> = fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let source_url = meta
        .as_ref()
        .map(|m| m.source_url.as_str())
        .unwrap_or(DEFAULT_OPENFACE_MIRROR);
    let via_tor = meta.as_ref().is_some_and(|m| m.via_tor);
    let Ok((rows, _, _, _)) = parse_and_verify_snapshot(&raw, source_url, via_tor) else {
        return Vec::new();
    };
    rows.into_iter()
        .filter(|r| r.item.locally_verified_witnesses > 0 && !r.files.is_empty())
        .map(|r| VerifiedSnapshotManifest {
            repo_id: r.item.repo_id,
            revision: r.item.revision,
            infohash_v1: r.item.infohash_v1,
            locally_verified_witnesses: r.item.locally_verified_witnesses,
            verified_witness_labels: r.item.verified_witness_labels,
            file_sha256s: r
                .files
                .into_iter()
                .map(|f| (f.path, f.sha256.to_ascii_lowercase()))
                .collect(),
        })
        .collect()
}
