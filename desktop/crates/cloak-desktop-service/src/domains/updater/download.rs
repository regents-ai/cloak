//! Allowlisted HTTPS feed checks, ML-DSA-65 signed checksum fetches, and `.part` atomic staging.

use super::verify::{
    is_newer_release, parse_appcast_xml, parse_tauri_update_json, resolve_redirect_url,
    safe_release_filename, validate_https_url, validate_release_url,
    verify_release_signature_for_release,
};
use super::{
    ALLOWED_DOWNLOAD_HOSTS, MACOS_BETA_APPCAST_URL, MACOS_STABLE_APPCAST_URL,
    MAX_UPDATE_ARCHIVE_BYTES, RELEASE_DOWNLOAD_PREFIX, SignatureKind, UpdateChannel, UpdateEvent,
    UpdateRelease, UpdaterState, WINDOWS_BETA_FEED_URL, WINDOWS_STABLE_FEED_URL,
    read_update_archive,
};
use crate::domains::host_fs_ops::{TempPathGuard, format_bytes_compact, remove_path_best_effort};
use crate::runtime_bridge::RuntimeBridge;
use cloak_core::TorSocksResolver;
use cloak_core::state::constant_time_eq;
#[cfg(windows)]
use cloak_core::storage::set_owner_only_file_permissions;
use cloak_core::storage::{create_new_owner_only_file, make_owner_only_dir, reject_symlink_path};
use cloak_core::trust_bundle::{
    PINNED_MLDSA65_RELEASE_PUBKEY, parse_signed_sha256sums, require_pinned_mldsa65_public_key,
    sha256_hex, verify_mldsa65_release_signature,
};
use cloak_platform::{HostOs, PlatformCapabilities};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use uuid::Uuid;

const MAX_FEED_BYTES: usize = 1_048_576;
const MAX_PQ_SIDECAR_BYTES: usize = 262_144;
const PROGRESS_STEP_BYTES: u64 = 128 * 1024;
const MAX_REDIRECTS: usize = 6;
const ALLOWED_FEED_HOSTS: &[&str] = &[
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

fn feed_url_for_host(channel: UpdateChannel) -> Option<&'static str> {
    let caps = PlatformCapabilities::current();
    match (caps.host_os, channel) {
        (HostOs::MacOs, UpdateChannel::Stable) => Some(MACOS_STABLE_APPCAST_URL),
        (HostOs::MacOs, UpdateChannel::Beta) => Some(MACOS_BETA_APPCAST_URL),
        (HostOs::Windows, UpdateChannel::Stable) => Some(WINDOWS_STABLE_FEED_URL),
        (HostOs::Windows, UpdateChannel::Beta) => Some(WINDOWS_BETA_FEED_URL),
        (HostOs::Linux, UpdateChannel::Stable)
            if !caps.updater_requires_manual_install_current() =>
        {
            Some(WINDOWS_STABLE_FEED_URL)
        }
        (HostOs::Linux, UpdateChannel::Beta)
            if !caps.updater_requires_manual_install_current() =>
        {
            Some(WINDOWS_BETA_FEED_URL)
        }
        _ => None,
    }
}

pub(crate) struct HttpsStreamSpec<'a> {
    pub url: &'a str,
    pub max_bytes: u64,
    pub label: &'a str,
    pub allow_404: bool,
}

struct HttpsFetchSpec<'a> {
    stream: HttpsStreamSpec<'a>,
    allowed_hosts: &'a [&'a str],
    cancel_msg: &'a str,
}

pub(crate) enum HttpsStreamOutcome {
    Completed(u64),
    NotFound,
    Cancelled,
}

pub(crate) async fn stream_https_checked(
    client: &cloak_core::HttpClient,
    spec: HttpsStreamSpec<'_>,
    cancel: &AtomicBool,
    mut resolve_redirect: impl FnMut(&str, &str) -> Result<String, String>,
    mut on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<(), String>,
) -> Result<HttpsStreamOutcome, String> {
    let mut current_url = spec.url.to_owned();
    let mut resp = None;
    for _ in 0..MAX_REDIRECTS {
        if cancel.load(Ordering::SeqCst) {
            return Ok(HttpsStreamOutcome::Cancelled);
        }
        let r = client
            .get(&current_url)
            .send()
            .await
            .map_err(|e| format!("Could not fetch {}: {e}", spec.label))?;
        let status = r.status().as_u16();
        if spec.allow_404 && status == 404 {
            return Ok(HttpsStreamOutcome::NotFound);
        }
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = r
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!("Blocked {} redirect without Location header.", spec.label)
                })?;
            current_url = resolve_redirect(&current_url, loc)?;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("{} returned HTTP {status}.", spec.label));
        }
        resp = Some(r);
        break;
    }
    let Some(mut resp) = resp else {
        return Err(format!("Too many redirects fetching {}.", spec.label));
    };
    let content_len = resp.content_length();
    if content_len.is_some_and(|n| n > spec.max_bytes) {
        return Err(format!("{} exceeded safety size limit.", spec.label));
    }
    on_chunk(&[], content_len)?;
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(HttpsStreamOutcome::Cancelled);
        }
        let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Interrupted reading {}: {e}", spec.label))?
        else {
            break;
        };
        if cancel.load(Ordering::SeqCst) {
            return Ok(HttpsStreamOutcome::Cancelled);
        }
        total = total.saturating_add(chunk.len() as u64);
        if total > spec.max_bytes {
            return Err(format!("{} exceeded safety size limit.", spec.label));
        }
        on_chunk(chunk.as_ref(), content_len)?;
    }
    Ok(HttpsStreamOutcome::Completed(total))
}

async fn stream_https_allowlisted(
    client: &cloak_core::HttpClient,
    spec: HttpsFetchSpec<'_>,
    cancel: &Arc<AtomicBool>,
    on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<(), String>,
) -> Result<Option<u64>, String> {
    let hosts = spec.allowed_hosts;
    match stream_https_checked(
        client,
        spec.stream,
        cancel,
        |cur, loc| {
            let resolved = resolve_redirect_url(cur, loc)?;
            validate_https_url(&resolved, hosts, None)?;
            Ok(resolved)
        },
        on_chunk,
    )
    .await?
    {
        HttpsStreamOutcome::Completed(total) => Ok(Some(total)),
        HttpsStreamOutcome::NotFound => Ok(None),
        HttpsStreamOutcome::Cancelled => Err(spec.cancel_msg.into()),
    }
}

fn build_updater_http_client(timeout_secs: u64) -> Result<cloak_core::HttpClient, String> {
    TorSocksResolver::new(None).build_http_client(
        false,
        Duration::from_secs(timeout_secs),
        Some("regents-cloak-updater/1.0"),
        "Tor proxy is required and unavailable.",
        |e| e,
        |e| e,
    )
}

async fn fetch_bounded_https_bytes(
    client: &cloak_core::HttpClient,
    spec: HttpsFetchSpec<'_>,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    let res = stream_https_allowlisted(client, spec, cancel, |chunk, _| {
        if !chunk.is_empty() {
            out.extend_from_slice(chunk);
        }
        Ok(())
    })
    .await?;
    Ok(res.map(|_| out))
}

pub async fn fetch_and_compare_updates(
    channel: UpdateChannel,
    short_version: &str,
    build_version: &str,
    display_version_str: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<UpdaterState, String> {
    let Some(feed_url) = feed_url_for_host(channel) else {
        return Err(
            "No signed automatic update feed is configured for this OS; check GitHub Releases."
                .into(),
        );
    };
    validate_https_url(feed_url, ALLOWED_FEED_HOSTS, None)?;
    let client = build_updater_http_client(20)
        .map_err(|e| format!("Could not initialize update HTTP client: {e}"))?;
    let body = fetch_bounded_https_bytes(
        &client,
        HttpsFetchSpec {
            stream: HttpsStreamSpec {
                url: feed_url,
                max_bytes: MAX_FEED_BYTES as u64,
                label: "signed update feed",
                allow_404: false,
            },
            allowed_hosts: ALLOWED_FEED_HOSTS,
            cancel_msg: "Update check cancelled.",
        },
        cancel,
    )
    .await?
    .ok_or_else(|| "Signed update feed returned empty response.".to_owned())?;
    let text = String::from_utf8(body).map_err(|_| "Update feed is not valid UTF-8.".to_owned())?;
    let caps = PlatformCapabilities::current();
    let latest = if caps.updater_uses_appcast() {
        parse_appcast_xml(&text, channel)?
    } else {
        parse_tauri_update_json(&text, caps.os, caps.arch)?
    };
    if is_newer_release(
        short_version,
        build_version,
        &latest.version,
        latest.build.as_deref(),
    ) {
        Ok(UpdaterState::UpdateAvailable(latest))
    } else {
        Ok(UpdaterState::UpToDate {
            installed: display_version_str.to_owned(),
            latest: latest.display_version(),
        })
    }
}

pub async fn download_and_verify_release(
    release: &UpdateRelease,
    data_dir: &Path,
    cancel: &Arc<AtomicBool>,
    tx: &smol::channel::Sender<UpdateEvent>,
    rt_bridge: &RuntimeBridge,
) -> Result<(PathBuf, String), String> {
    validate_release_url(&release.download_url)?;
    let _ = require_pinned_mldsa65_public_key(PINNED_MLDSA65_RELEASE_PUBKEY)?;
    if let Some(exp) = release.expected_bytes
        && (exp == 0 || exp > MAX_UPDATE_ARCHIVE_BYTES)
    {
        return Err("Update archive size is outside allowed safety limits.".into());
    }
    let updates_dir = data_dir.join("updates");
    reject_symlink_path(data_dir).map_err(|e| format!("Refused symlink data directory: {e}"))?;
    make_owner_only_dir(&updates_dir)
        .map_err(|e| format!("Could not create updates staging folder: {e}"))?;
    reject_symlink_path(&updates_dir)
        .map_err(|e| format!("Refused symlink updates staging folder: {e}"))?;

    let filename = safe_release_filename(&release.download_url)?;
    let part_path = updates_dir.join(format!("update-{}-{}.part", Uuid::new_v4(), filename));
    let final_path = updates_dir.join(&filename);
    reject_symlink_path(&part_path).map_err(|e| format!("Refused symlink temp path: {e}"))?;
    reject_symlink_path(&final_path).map_err(|e| format!("Refused symlink target path: {e}"))?;

    let client = build_updater_http_client(300)
        .map_err(|e| format!("Could not initialize download client: {e}"))?;

    // Stage 1 post-quantum check: verify ML-DSA-65 signed SHA256SUMS.txt before archive download.
    let mldsa_expected_sha256 = fetch_and_verify_mldsa65_sha256(
        &client,
        &release.download_url,
        &filename,
        release.signature_kind == SignatureKind::SparkleEd25519,
        cancel,
    )
    .await?;

    let size_limit = release
        .expected_bytes
        .map_or(MAX_UPDATE_ARCHIVE_BYTES, |n| {
            n.min(MAX_UPDATE_ARCHIVE_BYTES)
        });
    let mut file = create_new_owner_only_file(&part_path)
        .map_err(|e| format!("Could not create temp update file: {e}"))?;
    let mut guard = TempPathGuard::file(part_path.clone());
    #[cfg(windows)]
    set_owner_only_file_permissions(&part_path)
        .map_err(|e| format!("Could not restrict access to the update file: {e}"))?;

    let mut expected_total = release.expected_bytes.unwrap_or(0);
    let mut written = 0u64;
    let mut last_reported = 0u64;
    let emit_progress = |bytes_done, total_bytes| {
        let _ = tx.try_send(UpdateEvent::Progress {
            bytes_done,
            total_bytes,
        });
    };
    stream_https_allowlisted(
        &client,
        HttpsFetchSpec {
            stream: HttpsStreamSpec {
                url: &release.download_url,
                max_bytes: size_limit,
                label: "update download",
                allow_404: false,
            },
            allowed_hosts: ALLOWED_DOWNLOAD_HOSTS,
            cancel_msg: "Update download cancelled.",
        },
        cancel,
        |chunk, content_len| {
            if chunk.is_empty() {
                expected_total = release.expected_bytes.or(content_len).unwrap_or(0);
                emit_progress(0, expected_total);
                return Ok(());
            }
            written = written.saturating_add(chunk.len() as u64);
            file.write_all(chunk)
                .map_err(|e| format!("Failed writing staged update file: {e}"))?;
            if written.saturating_sub(last_reported) >= PROGRESS_STEP_BYTES {
                last_reported = written;
                emit_progress(written, expected_total);
            }
            Ok(())
        },
    )
    .await?
    .ok_or_else(|| "Update download returned empty response.".to_owned())?;
    file.flush()
        .map_err(|e| format!("Failed flushing staged update file: {e}"))?;
    drop(file);
    emit_progress(written, expected_total);
    if let Some(exp) = release.expected_bytes
        && written != exp
    {
        return Err(format!(
            "Downloaded size mismatch (expected {}, got {}) — discarded.",
            format_bytes_compact(exp),
            format_bytes_compact(written)
        ));
    }
    if cancel.load(Ordering::SeqCst) {
        return Err("Update download cancelled.".into());
    }
    let _ = tx.try_send(UpdateEvent::Verifying(release.clone()));

    let part_c = part_path.clone();
    let release = release.clone();
    let cancel_v = Arc::clone(cancel);
    let mldsa_sha = mldsa_expected_sha256.clone();
    let actual_sha = rt_bridge
        .handle()
        .spawn_blocking(move || -> Result<String, String> {
            let verify_inner = || -> Result<String, String> {
                if cancel_v.load(Ordering::SeqCst) {
                    return Err("Update verification cancelled.".into());
                }
                let bytes = read_update_archive(&part_c, "downloaded update archive")?;
                if cancel_v.load(Ordering::SeqCst) {
                    return Err("Update verification cancelled.".into());
                }
                let digest = sha256_hex(&bytes).to_ascii_lowercase();
                if let Some(exp) = &release.sha256 {
                    let norm = exp.trim().to_ascii_lowercase();
                    if norm.len() != 64 || !norm.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("Manifest published malformed SHA-256 — discarded.".into());
                    }
                    if !constant_time_eq(digest.as_bytes(), norm.as_bytes()) {
                        return Err(
                            "SHA-256 checksum mismatch — discarded unverified update.".into()
                        );
                    }
                }
                if let Some(pq_sha) = &mldsa_sha
                    && !constant_time_eq(digest.as_bytes(), pq_sha.as_bytes())
                {
                    return Err(
                        "ML-DSA-65 signed SHA256SUMS digest mismatch — discarded unverified update."
                            .into(),
                    );
                }
                verify_release_signature_for_release(&release, &bytes, &filename)?;
                Ok(digest)
            };
            let res = verify_inner();
            if res.is_err() || cancel_v.load(Ordering::SeqCst) {
                remove_path_best_effort(&part_c, false);
            }
            res
        })
        .await
        .map_err(|_| "Verification worker stopped unexpectedly.".to_owned())??;

    if cancel.load(Ordering::SeqCst) {
        return Err("Update cancelled before staging.".into());
    }
    reject_symlink_path(&final_path).map_err(|e| format!("Refused symlink target path: {e}"))?;
    #[cfg(windows)]
    if fs::symlink_metadata(&final_path).is_ok() {
        remove_path_best_effort(&final_path, false);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Could not finalize verified update file: {e}"))?;
    guard.disarm();
    #[cfg(windows)]
    let _ = set_owner_only_file_permissions(&final_path);
    Ok((final_path, actual_sha))
}

async fn fetch_bounded_sidecar(
    client: &cloak_core::HttpClient,
    url: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<Vec<u8>>, String> {
    validate_https_url(url, ALLOWED_DOWNLOAD_HOSTS, Some(RELEASE_DOWNLOAD_PREFIX))?;
    fetch_bounded_https_bytes(
        client,
        HttpsFetchSpec {
            stream: HttpsStreamSpec {
                url,
                max_bytes: MAX_PQ_SIDECAR_BYTES as u64,
                label: "ML-DSA-65 release metadata",
                allow_404: true,
            },
            allowed_hosts: ALLOWED_DOWNLOAD_HOSTS,
            cancel_msg: "Update verification cancelled.",
        },
        cancel,
    )
    .await
}

async fn fetch_and_verify_mldsa65_sha256(
    client: &cloak_core::HttpClient,
    download_url: &str,
    filename: &str,
    mandatory: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<String>, String> {
    let base = download_url
        .rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .ok_or_else(|| "Malformed release download URL.".to_owned())?;
    let sums_url = format!("{base}/SHA256SUMS.txt");
    let sig_url = format!("{base}/SHA256SUMS.txt.mldsa65.sig");
    let sums_bytes = match fetch_bounded_sidecar(client, &sums_url, cancel).await? {
        Some(bytes) => bytes,
        None if !mandatory => return Ok(None),
        None => {
            return Err(
                "Release is missing ML-DSA-65 signed SHA256SUMS.txt — blocked unverified update."
                    .into(),
            );
        }
    };
    let sig_bytes = match fetch_bounded_sidecar(client, &sig_url, cancel).await? {
        Some(bytes) => bytes,
        None if !mandatory => return Ok(None),
        None => {
            return Err(
                "Release is missing SHA256SUMS.txt.mldsa65.sig — blocked unverified update.".into(),
            );
        }
    };
    let sig_text = std::str::from_utf8(&sig_bytes)
        .map_err(|_| "ML-DSA-65 signature file is not valid UTF-8.".to_owned())?;
    verify_mldsa65_release_signature(&sums_bytes, sig_text, PINNED_MLDSA65_RELEASE_PUBKEY)?;
    let sums_text = std::str::from_utf8(&sums_bytes)
        .map_err(|_| "Signed SHA256SUMS.txt is not valid UTF-8.".to_owned())?;
    let map = parse_signed_sha256sums(sums_text)?;
    let expected = map.get(filename).cloned().ok_or_else(|| {
        format!("Update archive {filename} is not listed in ML-DSA-65 signed SHA256SUMS.txt.")
    })?;
    Ok(Some(expected))
}
