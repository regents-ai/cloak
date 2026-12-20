//! Safe sandboxed claim media & ERC-721 metadata resolver for POIDH.
//!
//! Fetches untrusted claim URIs strictly under Cloak's `SecurityProfile` / Tor SOCKS5 policy,
//! re-validates every redirect hop against SSRF/private-IP rules, resolves `ipfs://` CIDs
//! through pinned HTTPS gateways, unwraps ERC-721 JSON `{ name, description, image }` metadata,
//! and sniffs raster magic bytes (PNG, JPEG, GIF, WebP only — hard-rejecting SVG/HTML/scripts).

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};

use crate::poidh::{
    PoidhError, PoidhRpcPolicy, is_private_or_loopback_host, validate_proof_url,
};
use crate::work_http::{BoundedReadError, read_bounded_bytes};

pub const MAX_CLAIM_METADATA_BYTES: usize = 128 * 1024;
pub const MAX_CLAIM_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECT_HOPS: usize = 2;
const MAX_MEDIA_CACHE_ENTRIES: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhClaimMedia {
    pub source_uri: String,
    pub resolved_image_url: String,
    pub mime_type: String,
    pub image_base64: String,
    pub byte_count: usize,
    pub metadata_name: Option<String>,
    pub metadata_description: Option<String>,
    pub verified_via_tor: bool,
}

struct BoundedMediaCache {
    order: VecDeque<(String, bool)>,
    map: HashMap<(String, bool), PoidhClaimMedia>,
}

static MEDIA_CACHE: OnceLock<Mutex<BoundedMediaCache>> = OnceLock::new();

fn media_cache() -> &'static Mutex<BoundedMediaCache> {
    MEDIA_CACHE.get_or_init(|| {
        Mutex::new(BoundedMediaCache {
            order: VecDeque::new(),
            map: HashMap::new(),
        })
    })
}

/// Sniffs raster image magic bytes. Hard-rejects SVG, HTML, XML, PDF, and arbitrary binaries.
pub fn sniff_safe_raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

fn ipfs_gateway_candidates(uri: &str) -> Result<Vec<String>, PoidhError> {
    if let Some(rest) = uri.strip_prefix("ipfs://") {
        let clean = rest
            .trim()
            .trim_start_matches("ipfs/")
            .trim_start_matches('/');
        if clean.is_empty()
            || clean.contains("..")
            || clean.contains('?')
            || clean.contains('#')
            || clean.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(PoidhError::UnsafeProofUrl(
                "Invalid IPFS path in claim media URI.".into(),
            ));
        }
        return Ok(vec![
            format!("https://ipfs.io/ipfs/{clean}"),
            format!("https://dweb.link/ipfs/{clean}"),
        ]);
    }
    Ok(vec![uri.to_string()])
}

fn validate_fetch_target(url: &str, allow_loopback_for_test: bool) -> Result<Url, PoidhError> {
    if allow_loopback_for_test {
        let parsed = Url::parse(url)
            .map_err(|_| PoidhError::UnsafeProofUrl("Invalid test media URL.".into()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(PoidhError::UnsafeProofUrl(
                "Unsupported media URL scheme.".into(),
            ));
        }
        return Ok(parsed);
    }
    let checked = validate_proof_url(url)?;
    Url::parse(&checked.normalized_url)
        .map_err(|_| PoidhError::UnsafeProofUrl("Invalid claim media URL.".into()))
}

/// Verifies that every resolved DNS address for a direct-HTTPS claim media host is publicly routable.
pub fn validate_resolved_media_addrs(addrs: &[SocketAddr]) -> Result<(), PoidhError> {
    if addrs.is_empty() {
        return Err(PoidhError::RpcUnavailable(
            "Claim media host returned no DNS addresses.".into(),
        ));
    }
    for addr in addrs {
        if is_private_or_loopback_host(&addr.ip().to_string()) {
            return Err(PoidhError::UnsafeProofUrl(
                "Claim media host resolved to a private or loopback IP address.".into(),
            ));
        }
    }
    Ok(())
}

async fn build_pinned_direct_media_client(url: &Url) -> Result<reqwest::Client, PoidhError> {
    let port = url.port_or_known_default().unwrap_or(443);
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .user_agent("Regents-Cloak-POIDH-Media/1");
    match url.host() {
        Some(Host::Ipv4(v4)) => {
            validate_resolved_media_addrs(&[SocketAddr::new(v4.into(), port)])?;
        }
        Some(Host::Ipv6(v6)) => {
            validate_resolved_media_addrs(&[SocketAddr::new(v6.into(), port)])?;
        }
        Some(Host::Domain(domain)) => {
            if is_private_or_loopback_host(domain) {
                return Err(PoidhError::UnsafeProofUrl(
                    "Claim media URL cannot target loopback or private network hosts.".into(),
                ));
            }
            let resolved: Vec<SocketAddr> = tokio::net::lookup_host((domain, port))
                .await
                .map_err(|e| {
                    PoidhError::RpcUnavailable(format!("Could not resolve claim media host: {e}"))
                })?
                .collect();
            validate_resolved_media_addrs(&resolved)?;
            builder = builder.resolve_to_addrs(domain, &resolved);
        }
        None => {
            return Err(PoidhError::UnsafeProofUrl(
                "Claim media URL is missing a host.".into(),
            ));
        }
    }
    builder
        .build()
        .map_err(|e| PoidhError::RpcUnavailable(format!("Could not create media client: {e}")))
}

async fn fetch_bounded_with_safe_redirects(
    tor_or_test_client: &reqwest::Client,
    initial_url: &str,
    max_bytes: usize,
    use_tor: bool,
    allow_loopback_for_test: bool,
) -> Result<(String, Vec<u8>), PoidhError> {
    let mut current = validate_fetch_target(initial_url, allow_loopback_for_test)?;
    for hop in 0..=MAX_REDIRECT_HOPS {
        let pinned_direct = if !use_tor && !allow_loopback_for_test {
            Some(build_pinned_direct_media_client(&current).await?)
        } else {
            None
        };
        let active_client = pinned_direct.as_ref().unwrap_or(tor_or_test_client);
        let mut resp = active_client
            .get(current.as_str())
            .header(
                "Accept",
                "image/png, image/jpeg, image/webp, image/gif, application/json;q=0.8",
            )
            .send()
            .await
            .map_err(|e| PoidhError::RpcUnavailable(format!("Could not fetch claim media: {e}")))?;

        let status = resp.status();
        if status.is_redirection() {
            if hop == MAX_REDIRECT_HOPS {
                return Err(PoidhError::UnsafeProofUrl(
                    "Claim media URL exceeded redirect safety limit.".into(),
                ));
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    PoidhError::UnsafeProofUrl(
                        "Claim media redirect missing Location header.".into(),
                    )
                })?;
            let resolved = current.join(location).map_err(|_| {
                PoidhError::UnsafeProofUrl("Claim media redirect target is invalid.".into())
            })?;
            current = validate_fetch_target(resolved.as_str(), allow_loopback_for_test)?;
            continue;
        }
        if !status.is_success() {
            return Err(PoidhError::RpcUnavailable(format!(
                "Claim media host returned HTTP {}.",
                status.as_u16()
            )));
        }
        let bytes = read_bounded_bytes(&mut resp, max_bytes)
            .await
            .map_err(|e| match e {
                BoundedReadError::Oversized => PoidhError::UnsafeProofUrl(format!(
                    "Claim media exceeded the {}-byte safety limit.",
                    max_bytes
                )),
                BoundedReadError::Transport => {
                    PoidhError::RpcUnavailable("Claim media download was interrupted.".into())
                }
            })?;
        return Ok((current.as_str().to_string(), bytes));
    }
    Err(PoidhError::UnsafeProofUrl(
        "Claim media URL exceeded redirect safety limit.".into(),
    ))
}

async fn fetch_any_candidate(
    tor_or_test_client: &reqwest::Client,
    candidates: &[String],
    max_bytes: usize,
    use_tor: bool,
    allow_loopback_for_test: bool,
) -> Result<(String, Vec<u8>), PoidhError> {
    let mut last_err =
        PoidhError::RpcUnavailable("No claim media URL candidates available.".into());
    for candidate in candidates {
        match fetch_bounded_with_safe_redirects(
            tor_or_test_client,
            candidate,
            max_bytes,
            use_tor,
            allow_loopback_for_test,
        )
        .await
        {
            Ok(ok) => return Ok(ok),
            Err(err @ PoidhError::UnsafeProofUrl(_)) => return Err(err),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

/// Safely fetches and validates a POIDH claim thumbnail or ERC-721 metadata image.
pub async fn fetch_poidh_claim_media(
    raw_uri: &str,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhClaimMedia, PoidhError> {
    let use_tor = policy.enforce_egress("Claim media loading is blocked by security policy.")?;
    let trimmed = raw_uri.trim();
    let normalized_source = if policy.allow_loopback_rpc_for_test {
        validate_fetch_target(trimmed, true)?.as_str().to_string()
    } else {
        validate_proof_url(trimmed)?.normalized_url
    };

    let cache_key = (normalized_source.clone(), use_tor);
    if let Some(hit) = media_cache()
        .lock()
        .ok()
        .and_then(|g| g.map.get(&cache_key).cloned())
    {
        return Ok(hit);
    }

    let (client, _tor) = policy.build_http_client(
        use_tor,
        15,
        "Regents-Cloak-POIDH-Media/1",
        "Start Tor before loading claim images.",
    )?;

    let first_candidates = ipfs_gateway_candidates(&normalized_source)?;
    let (resolved_url, first_bytes) = fetch_any_candidate(
        &client,
        &first_candidates,
        MAX_CLAIM_IMAGE_BYTES,
        use_tor,
        policy.allow_loopback_rpc_for_test,
    )
    .await?;

    let (final_url, image_bytes, mime, metadata_name, metadata_description) =
        if let Some(mime) = sniff_safe_raster_mime(&first_bytes) {
            (resolved_url, first_bytes, mime, None, None)
        } else if first_bytes.len() <= MAX_CLAIM_METADATA_BYTES
            && first_bytes
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .is_some_and(|b| *b == b'{')
        {
            let meta: Value = serde_json::from_slice(&first_bytes).map_err(|_| {
                PoidhError::UnsafeProofUrl(
                    "Claim link did not return a supported image or NFT metadata JSON.".into(),
                )
            })?;
            let raw_img = meta
                .get("image")
                .or_else(|| meta.get("image_url"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    PoidhError::UnsafeProofUrl(
                        "Claim metadata JSON does not contain an image link.".into(),
                    )
                })?;
            let normalized_img = if policy.allow_loopback_rpc_for_test {
                validate_fetch_target(raw_img, true)?.as_str().to_string()
            } else {
                validate_proof_url(raw_img)?.normalized_url
            };
            let img_candidates = ipfs_gateway_candidates(&normalized_img)?;
            let (img_url, img_bytes) = fetch_any_candidate(
                &client,
                &img_candidates,
                MAX_CLAIM_IMAGE_BYTES,
                use_tor,
                policy.allow_loopback_rpc_for_test,
            )
            .await?;
            let img_mime = sniff_safe_raster_mime(&img_bytes).ok_or_else(|| {
                PoidhError::UnsafeProofUrl(
                    "Claim media is not a supported raster image (PNG, JPEG, GIF, or WebP).".into(),
                )
            })?;
            let m_name = meta
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(200).collect());
            let m_desc = meta
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(1_000).collect());
            (img_url, img_bytes, img_mime, m_name, m_desc)
        } else {
            return Err(PoidhError::UnsafeProofUrl(
                "Claim media is not a supported raster image (PNG, JPEG, GIF, or WebP).".into(),
            ));
        };

    let result = PoidhClaimMedia {
        source_uri: normalized_source,
        resolved_image_url: final_url,
        mime_type: mime.to_string(),
        byte_count: image_bytes.len(),
        image_base64: BASE64.encode(&image_bytes),
        metadata_name,
        metadata_description,
        verified_via_tor: use_tor,
    };

    if let Ok(mut guard) = media_cache().lock() {
        if !guard.map.contains_key(&cache_key) {
            while guard.map.len() >= MAX_MEDIA_CACHE_ENTRIES {
                if let Some(evict) = guard.order.pop_front() {
                    guard.map.remove(&evict);
                } else {
                    break;
                }
            }
            guard.order.push_back(cache_key.clone());
        }
        guard.map.insert(cache_key, result.clone());
    }

    Ok(result)
}
