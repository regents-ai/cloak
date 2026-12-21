use std::path::PathBuf;

use chrono::Utc;
use cloak_model_share::{nostr_relay, nostrface, runtime, serverless};
use serde::Deserialize;
use serde_json::Value;

use super::{
    FfiError, FfiResult, JsonParams, OpenFaceNetParams, ShareDownloadCommonParams, async_val,
    map_openface_dl_err, parse_params, resolve_dir, resolve_share_transfer_policy, val,
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CatalogParams {
    #[serde(flatten)]
    net: OpenFaceNetParams,
    api_base: Option<String>,
    force_refresh: bool,
    offline_only: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RelayBrowseParams {
    #[serde(flatten)]
    net: OpenFaceNetParams,
    relays: Option<Vec<String>>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindSha256Params {
    #[serde(default)]
    data_dir: Option<PathBuf>,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadParams {
    #[serde(flatten)]
    dl: ShareDownloadCommonParams,
    #[serde(default)]
    api_base: Option<String>,
    repo_id: String,
    #[serde(default)]
    expected_revision: Option<String>,
    #[serde(default)]
    expected_infohash_v2: Option<String>,
    #[serde(default)]
    raw_event_json: Option<String>,
}

pub(super) fn dispatch(op: &str, params: Value) -> FfiResult {
    let jp = JsonParams(&params);
    match op {
        "models.nostrface_cached_catalog" => Ok(serde_json::json!({
            "catalog": nostrface::load_cached_nostrface_catalog(&jp.data_dir()),
        })),
        "models.nostrface_catalog" => {
            let p: CatalogParams = if params.is_null() {
                CatalogParams::default()
            } else {
                parse_params(params)?
            };
            let ctx = if p.offline_only {
                p.net.raw_ctx(p.api_base.as_deref())
            } else {
                p.net.resolve_ctx(
                    p.api_base.as_deref(),
                    "NostrFace catalog access",
                    "nostrface_catalog_error",
                )?
            };
            let dir = p.net.dir();
            async_val(
                nostrface::sync_nostrface_catalog(
                    Some(&dir),
                    p.api_base.as_deref(),
                    p.force_refresh,
                    p.offline_only,
                    ctx,
                ),
                |e| FfiError::failed("nostrface_catalog_error", e),
            )
        }
        "models.nostrface_relay_browse" => {
            let p: RelayBrowseParams = if params.is_null() {
                RelayBrowseParams::default()
            } else {
                parse_params(params)?
            };
            let dir = p.net.dir();
            let ctx = p
                .net
                .resolve_ctx(None, "Nostr relay access", "nostrface_relay_error")?;
            let limit = p.limit.unwrap_or(100).clamp(1, 200);
            async_val(
                nostr_relay::fetch_nostrface_catalog_from_relays(
                    Some(&dir),
                    p.relays.as_deref(),
                    limit,
                    ctx,
                ),
                |e| FfiError::failed("nostrface_relay_error", e),
            )
        }
        "models.nostrface_find_sha256" => {
            let p: FindSha256Params = parse_params(params)?;
            val(nostrface::find_in_cached_nostrface_by_sha256(
                &resolve_dir(p.data_dir),
                &p.sha256,
            ))
        }
        "models.nostrface_download" => {
            let p: DownloadParams = parse_params(params)?;
            let (profile, offline_session_enforced, via_tor) = resolve_share_transfer_policy(
                &p.dl,
                p.api_base.as_deref(),
                "NostrFace model download",
                "NostrFace catalog access",
                "nostrface_download_error",
            )?;
            let preverified_event = match p
                .raw_event_json
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    let parsed: serverless::NostrEventRaw = serde_json::from_str(raw)
                        .map_err(|e| FfiError::failed("nostrface_download_error", e))?;
                    let ev = serverless::verify_nostrface_event_struct(
                        &parsed,
                        &[serverless::NOSTRFACE_OFFICIAL_PUBKEY_HEX],
                        Utc::now().timestamp(),
                    )
                    .map_err(|e| FfiError::failed("nostrface_download_error", e))?;
                    Some(ev)
                }
                None => None,
            };
            async_val(
                runtime::global_share_runtime().start_nostrface_download(
                    runtime::NostrFaceDownloadRequest {
                        preverified_event,
                        data_dir: resolve_dir(p.dl.data_dir),
                        api_base: p.api_base,
                        repo_id: p.repo_id,
                        include_patterns: p.dl.include_patterns,
                        expected_revision: p.expected_revision,
                        expected_infohash_v2: p.expected_infohash_v2,
                        use_p2p: p.dl.use_p2p,
                        transport_mode: p.dl.transport_mode,
                        allow_dht: p.dl.allow_dht,
                        tor_socks_proxy: p.dl.tor_socks_proxy,
                        via_tor,
                        profile,
                        offline_session_enforced,
                        explicit_p2p_consent: p.dl.explicit_p2p_consent,
                    },
                ),
                |e| map_openface_dl_err("nostrface", e),
            )
        }
        _ => Err(FfiError::new(
            "unknown_op",
            "Unsupported NostrFace request.",
        )),
    }
}
