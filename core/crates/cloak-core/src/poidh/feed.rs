//! Shared cross-platform POIDH public feed, bounty detail, and account fetcher.
//!
//! Enforces Cloak `SecurityProfile` / `Strict Offline Session` / Tor SOCKS5 policy via
//! `evaluate_poidh_egress`, strict `https://poidh.xyz` host pinning, bounded `2 MiB`
//! streaming reads, legacy v2/Degen exclusion, and ETag/If-None-Match caching keyed by
//! `(url, use_tor)` so Tor and direct responses never mix.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::poidh::{
    PoidhCanonicalId, PoidhError, PoidhNetwork, PoidhRpcPolicy, format_wei_exact,
};
use crate::vault::is_valid_evm_address;
use crate::work_http::{BoundedReadError, read_bounded_bytes};

pub const MAX_FEED_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_ETAG_CACHE_ENTRIES: usize = 32;
const POIDH_BASE_ORIGIN: &str = "https://poidh.xyz";

#[derive(Clone)]
struct CachedJsonEntry {
    etag: String,
    body: Vec<u8>,
}

static FEED_ETAG_CACHE: OnceLock<Mutex<HashMap<(String, bool), CachedJsonEntry>>> = OnceLock::new();

fn etag_cache() -> &'static Mutex<HashMap<(String, bool), CachedJsonEntry>> {
    FEED_ETAG_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoidhFeedSort {
    #[default]
    Newest,
    HighestReward,
    ZeroClaimsFirst,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhFeedFilter {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub network: Option<PoidhNetwork>,
    #[serde(default)]
    pub solo_only: bool,
    #[serde(default)]
    pub open_only: bool,
    #[serde(default)]
    pub zero_claims_only: bool,
    #[serde(default)]
    pub sort: PoidhFeedSort,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(skip)]
    pub base_url_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhFeedItem {
    pub id: u64,
    pub on_chain_id: u64,
    pub chain_id: u64,
    pub network: PoidhNetwork,
    pub url: String,
    pub title: String,
    pub description: String,
    pub amount_wei: String,
    pub amount_eth: String,
    pub price_usd: Option<f64>,
    pub issuer: String,
    pub in_progress: bool,
    pub is_canceled: bool,
    pub is_voting: bool,
    pub is_multiplayer: bool,
    pub is_joined_bounty: bool,
    pub has_claims: bool,
    pub has_participants: bool,
    pub created_at_unix: Option<i64>,
    pub deadline_unix: Option<i64>,
    pub album: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoidhFeedResult {
    pub items: Vec<PoidhFeedItem>,
    pub next_cursor: Option<String>,
    pub total_scanned: usize,
    pub skipped_legacy_or_invalid: usize,
    pub verified_via_tor: bool,
    pub cached_not_modified: bool,
    pub fetched_at_utc: String,
}

fn resolve_poidh_origin(
    override_origin: Option<&str>,
    policy: &PoidhRpcPolicy,
) -> Result<String, PoidhError> {
    if policy.allow_loopback_rpc_for_test
        && let Some(raw) = override_origin.map(str::trim).filter(|s| !s.is_empty())
    {
        let parsed = Url::parse(raw)
            .map_err(|_| PoidhError::Blocked("Invalid POIDH test origin URL.".into()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(PoidhError::Blocked(
                "Unsupported POIDH test origin scheme.".into(),
            ));
        }
        return Ok(raw.trim_end_matches('/').to_string());
    }
    Ok(POIDH_BASE_ORIGIN.to_string())
}

async fn fetch_poidh_json_bytes(
    url_str: &str,
    policy: &PoidhRpcPolicy,
) -> Result<(Vec<u8>, bool, bool), PoidhError> {
    let use_tor = policy.enforce_egress("POIDH network reads are blocked by security policy.")?;
    let parsed = Url::parse(url_str)
        .map_err(|_| PoidhError::Blocked("Invalid POIDH endpoint URL.".into()))?;
    if !policy.allow_loopback_rpc_for_test
        && (parsed.scheme() != "https" || parsed.host_str() != Some("poidh.xyz"))
    {
        return Err(PoidhError::Blocked(
            "POIDH feed reads are restricted to https://poidh.xyz.".into(),
        ));
    }

    let cache_key = (url_str.to_string(), use_tor);
    let cached = etag_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(&cache_key).cloned());

    let (client, _tor) = policy.build_http_client(
        use_tor,
        15,
        "Regents-Cloak-POIDH/3",
        "Start Tor before reading public POIDH data.",
    )?;

    let mut req = client.get(url_str).header("Accept", "application/json");
    if let Some(ref entry) = cached {
        req = req.header("If-None-Match", &entry.etag);
    }

    let mut resp = req
        .send()
        .await
        .map_err(|e| PoidhError::RpcUnavailable(format!("Could not reach poidh.xyz: {e}")))?;

    let status = resp.status().as_u16();
    if status == 304
        && let Some(entry) = cached
    {
        return Ok((entry.body, use_tor, true));
    }
    if status == 404 {
        return Err(PoidhError::RpcDecode(
            "POIDH could not find that bounty or account.".into(),
        ));
    }
    if status != 200 {
        return Err(PoidhError::RpcUnavailable(format!(
            "poidh.xyz returned HTTP {status}."
        )));
    }
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.contains("application/json") {
        return Err(PoidhError::RpcDecode(
            "poidh.xyz returned a non-JSON response.".into(),
        ));
    }
    let response_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .map(str::to_string);

    let body = read_bounded_bytes(&mut resp, MAX_FEED_RESPONSE_BYTES)
        .await
        .map_err(|e| match e {
            BoundedReadError::Oversized => {
                PoidhError::RpcDecode("poidh.xyz response exceeded the 2 MiB limit.".into())
            }
            BoundedReadError::Transport => {
                PoidhError::RpcUnavailable("poidh.xyz response stream was interrupted.".into())
            }
        })?;

    if let Some(etag) = response_etag
        && let Ok(mut guard) = etag_cache().lock()
    {
        if guard.len() >= MAX_ETAG_CACHE_ENTRIES && !guard.contains_key(&cache_key) {
            guard.clear();
        }
        guard.insert(
            cache_key,
            CachedJsonEntry {
                etag,
                body: body.clone(),
            },
        );
    }

    Ok((body, use_tor, false))
}

fn parse_optional_unix(val: Option<&Value>) -> Option<i64> {
    let raw = val?;
    let n = raw
        .as_i64()
        .or_else(|| raw.as_str().and_then(|s| s.trim().parse::<i64>().ok()))?;
    (1_577_836_800..=4_102_444_800).contains(&n).then_some(n)
}

fn parse_feed_item(row: &Value) -> Option<PoidhFeedItem> {
    let url = row.get("url")?.as_str()?;
    let canon = PoidhCanonicalId::parse_link(url).ok()?;
    let id = row.get("id")?.as_u64()?;
    let chain_id = row.get("chainId")?.as_u64()?;
    let on_chain_id = row.get("onChainId")?.as_u64()?;
    if id != canon.number || chain_id != canon.chain_id || on_chain_id != canon.contract_id {
        return None;
    }
    let title = row.get("title")?.as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let issuer = row.get("issuer")?.as_str()?.trim();
    if !is_valid_evm_address(issuer) {
        return None;
    }
    let amount_wei = row.get("amount")?.as_str()?.trim();
    if amount_wei.is_empty()
        || amount_wei.len() > 78
        || !amount_wei.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let in_progress = row
        .get("inProgress")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_canceled = row
        .get("isCanceled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_voting = row
        .get("isVoting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ban_non_empty = row
        .get("ban")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    if !in_progress || is_canceled || ban_non_empty {
        return None;
    }
    let price_usd = row
        .get("priceUsd")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0);
    let album = row
        .get("album")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(str::to_string);

    Some(PoidhFeedItem {
        id,
        on_chain_id,
        chain_id,
        network: canon.network,
        url: canon.canonical_url,
        title: title.to_string(),
        description: row
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        amount_eth: format_wei_exact(amount_wei),
        amount_wei: amount_wei.to_string(),
        price_usd,
        issuer: issuer.to_string(),
        in_progress,
        is_canceled,
        is_voting,
        is_multiplayer: row
            .get("isMultiplayer")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        is_joined_bounty: row
            .get("isJoinedBounty")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        has_claims: row
            .get("hasClaims")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        has_participants: row
            .get("hasParticipants")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        created_at_unix: parse_optional_unix(row.get("createdAt")),
        deadline_unix: parse_optional_unix(row.get("deadline")),
        album,
    })
}

/// Fetches, validates, filters, and sorts live POIDH v3 bounties from `poidh.xyz/bounties/data`.
pub async fn fetch_poidh_bounties_feed(
    filter: &PoidhFeedFilter,
    policy: &PoidhRpcPolicy,
) -> Result<PoidhFeedResult, PoidhError> {
    let origin = resolve_poidh_origin(filter.base_url_override.as_deref(), policy)?;
    let mut url = Url::parse(&format!("{origin}/bounties/data"))
        .map_err(|_| PoidhError::Blocked("Invalid POIDH feed URL.".into()))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("limit", "100");
        if let Some(cursor) = filter
            .cursor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 256)
        {
            pairs.append_pair("cursor", cursor);
        }
    }

    let (bytes, verified_via_tor, cached_not_modified) =
        fetch_poidh_json_bytes(url.as_str(), policy).await?;
    let root: Value = serde_json::from_slice(&bytes)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid POIDH feed JSON: {e}")))?;
    let raw_items = root
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| PoidhError::RpcDecode("POIDH feed response missing items array.".into()))?;
    let next_cursor = root
        .get("nextCursor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let total_scanned = raw_items.len();
    let mut skipped_legacy_or_invalid = 0usize;
    let mut items = Vec::with_capacity(raw_items.len());
    let query_lower = filter
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    for raw in raw_items {
        let Some(item) = parse_feed_item(raw) else {
            skipped_legacy_or_invalid += 1;
            continue;
        };
        if let Some(net) = filter.network
            && item.network != net
        {
            continue;
        }
        if filter.solo_only && item.is_multiplayer {
            continue;
        }
        if filter.open_only && !item.is_multiplayer {
            continue;
        }
        if filter.zero_claims_only && item.has_claims {
            continue;
        }
        if let Some(ref q) = query_lower {
            let matches = item.title.to_ascii_lowercase().contains(q)
                || item.description.to_ascii_lowercase().contains(q)
                || item
                    .album
                    .as_deref()
                    .is_some_and(|a| a.to_ascii_lowercase().contains(q));
            if !matches {
                continue;
            }
        }
        items.push(item);
    }

    match filter.sort {
        PoidhFeedSort::HighestReward => {
            items.sort_by(|a, b| {
                let aw = a.amount_wei.parse::<u128>().unwrap_or(0);
                let bw = b.amount_wei.parse::<u128>().unwrap_or(0);
                bw.cmp(&aw).then_with(|| b.id.cmp(&a.id))
            });
        }
        PoidhFeedSort::ZeroClaimsFirst => {
            items.sort_by(|a, b| {
                a.has_claims.cmp(&b.has_claims).then_with(|| {
                    let aw = a.amount_wei.parse::<u128>().unwrap_or(0);
                    let bw = b.amount_wei.parse::<u128>().unwrap_or(0);
                    bw.cmp(&aw)
                })
            });
        }
        PoidhFeedSort::Newest => {
            items.sort_by(|a, b| {
                b.created_at_unix
                    .unwrap_or(0)
                    .cmp(&a.created_at_unix.unwrap_or(0))
                    .then_with(|| b.id.cmp(&a.id))
            });
        }
    }

    let limit = filter.limit.unwrap_or(50).clamp(1, 100);
    items.truncate(limit);

    Ok(PoidhFeedResult {
        items,
        next_cursor,
        total_scanned,
        skipped_legacy_or_invalid,
        verified_via_tor,
        cached_not_modified,
        fetched_at_utc: Utc::now().to_rfc3339(),
    })
}

/// Fetches full indexed bounty detail (including claims, media URIs, comments, and identities).
pub async fn fetch_poidh_bounty_detail(
    id: &PoidhCanonicalId,
    base_url_override: Option<&str>,
    policy: &PoidhRpcPolicy,
) -> Result<(Value, bool), PoidhError> {
    let origin = resolve_poidh_origin(base_url_override, policy)?;
    let url = format!("{origin}/{}/bounty/{}/data", id.network.slug(), id.number);
    let (bytes, verified_via_tor, _) = fetch_poidh_json_bytes(&url, policy).await?;
    let val: Value = serde_json::from_slice(&bytes)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid POIDH bounty detail JSON: {e}")))?;
    Ok((val, verified_via_tor))
}

/// Fetches public POIDH account activity (profile, bounties, claims, NFTs, score).
pub async fn fetch_poidh_account(
    address: &str,
    base_url_override: Option<&str>,
    policy: &PoidhRpcPolicy,
) -> Result<(Value, bool), PoidhError> {
    let clean = address.trim();
    if !is_valid_evm_address(clean) {
        return Err(PoidhError::InvalidAddress);
    }
    let origin = resolve_poidh_origin(base_url_override, policy)?;
    let url = format!("{origin}/account/{}/data", clean.to_ascii_lowercase());
    let (bytes, verified_via_tor, _) = fetch_poidh_json_bytes(&url, policy).await?;
    let val: Value = serde_json::from_slice(&bytes)
        .map_err(|e| PoidhError::RpcDecode(format!("Invalid POIDH account JSON: {e}")))?;
    Ok((val, verified_via_tor))
}
