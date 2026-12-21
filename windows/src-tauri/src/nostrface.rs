//! Tauri v2 IPC commands for NostrFace BIP-340 / BEP-52 decentralized catalog,
//! direct Nostr relay browsing, offline SHA-256 cache lookup, verified downloads,
//! and bounded local torrent / magnet inspection.

use std::path::Path;

use chrono::Utc;
use cloak_model_share::{nostr_relay, nostrface, runtime, serverless};
use serde_json::{Value, json};

use crate::{AppError, platform_io, share_control_ctx, share_json, share_tor_routed};

rt_cmds! {
    pub async
    sync_nostrface_catalog(
        api_base: Option<String>,
        force_refresh: Option<bool>,
        offline_only: Option<bool>,
        via_tor: Option<bool>
    ) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let tor_routed = share_tor_routed(via_tor, api_base.as_deref());
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), Some(tor_routed));
        let res = nostrface::sync_nostrface_catalog(
            Some(&rt.data_dir),
            api_base.as_deref(),
            force_refresh.unwrap_or(false),
            offline_only.unwrap_or(false),
            ctx,
        )
        .await;
        share_json(res)
    };
    browse_nostrface_relays(
        relays: Option<Vec<String>>,
        limit: Option<usize>,
        via_tor: Option<bool>
    ) -> Value, |rt| {
        let (cfg, tor_proxy) = (rt.door_state.config(), platform_io::tor_socks5h_proxy(rt));
        let ctx = share_control_ctx(&cfg, tor_proxy.as_deref(), via_tor);
        let lim = limit.unwrap_or(100).clamp(1, 200);
        let res = nostr_relay::fetch_nostrface_catalog_from_relays(
            Some(&rt.data_dir),
            relays.as_deref(),
            lim,
            ctx,
        )
        .await;
        share_json(res)
    };
    start_nostrface_download(
        repo_id: String,
        include_patterns: Option<Vec<String>>,
        expected_revision: Option<String>,
        expected_infohash_v2: Option<String>,
        api_base: Option<String>,
        raw_event_json: Option<String>,
        use_p2p: bool,
        transport_mode: Option<runtime::DownloadTransportMode>,
        allow_dht: Option<bool>,
        via_tor: Option<bool>,
        explicit_p2p_consent: bool
    ) -> Value, |rt| {
        let cfg = rt.door_state.config();
        let tor_routed = share_tor_routed(via_tor, api_base.as_deref());
        let preverified_event = match raw_event_json
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => {
                let parsed: serverless::NostrEventRaw = serde_json::from_str(raw).map_err(|e| {
                    AppError::InvalidInput(format!("Invalid NostrFace event JSON: {e}"))
                })?;
                let ev = serverless::verify_nostrface_event_struct(
                    &parsed,
                    &[serverless::NOSTRFACE_OFFICIAL_PUBKEY_HEX],
                    Utc::now().timestamp(),
                )
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
                Some(ev)
            }
            None => None,
        };
        let req = runtime::NostrFaceDownloadRequest {
            preverified_event,
            data_dir: rt.data_dir.clone(),
            api_base,
            repo_id,
            include_patterns: include_patterns.unwrap_or_default(),
            expected_revision,
            expected_infohash_v2,
            use_p2p,
            transport_mode,
            allow_dht: allow_dht.unwrap_or(false),
            tor_socks_proxy: platform_io::tor_socks5h_proxy(rt),
            via_tor: tor_routed,
            profile: cfg.security_profile(),
            offline_session_enforced: cfg.offline_session_enforced,
            explicit_p2p_consent,
        };
        share_json(runtime::global_share_runtime().start_nostrface_download(req).await)
    };
}

blocking_rt_cmd!(
    pub get_cached_nostrface_catalog() -> Value, |rt| {
        platform_io::to_json_value(nostrface::load_cached_nostrface_catalog(&rt.data_dir))
    }
);

blocking_rt_cmd!(
    pub find_nostrface_sha256(sha256: String) -> Value, |rt| {
        platform_io::to_json_value(nostrface::find_in_cached_nostrface_by_sha256(
            &rt.data_dir,
            &sha256,
        ))
    }
);

#[tauri::command]
pub async fn inspect_local_torrent(input: String) -> Result<Value, AppError> {
    tokio::task::spawn_blocking(move || {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Enter a .torrent file path or magnet: URI.".into(),
            ));
        }
        if trimmed.starts_with("magnet:") {
            let mag = cloak_model_share::inspect_magnet_uri(trimmed, &[])
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            Ok(json!({ "kind": "magnet", "magnet": mag }))
        } else {
            let bytes = cloak_core::storage::read_bounded_regular_file_if_present(
                Path::new(trimmed),
                cloak_model_share::MAX_METAINFO_BYTES as u64,
                "torrent metainfo",
            )
            .map_err(|e| AppError::Storage(format!("Could not read .torrent file: {e}")))?
            .ok_or_else(|| AppError::Storage("Torrent file not found.".into()))?;
            let tor = cloak_model_share::inspect_local_torrent_bytes(&bytes, &[])
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            Ok(json!({ "kind": "torrent", "torrent": tor }))
        }
    })
    .await?
}
