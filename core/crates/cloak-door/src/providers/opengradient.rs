//! Cloak Incognito bridge for dual-track OpenGradient (`opengradient_private` OHTTP & `opengradient_verified` `$OPG` x402).
use std::{path::PathBuf, sync::Arc};
use axum::http::StatusCode;
use cloak_core::opengradient::{OpenGradientError, curated_opengradient_models, service::OpenGradientService};
use serde_json::json;
use crate::error::DoorFailure;

fn shared_opengradient_service_impl(data_dir: PathBuf, tor_socks: Option<String>, update_tor: bool) -> Arc<OpenGradientService> {
    static CACHE: cloak_core::PathKeyedCache<OpenGradientService> = cloak_core::PathKeyedCache::new();
    let svc = CACHE.get_or_init(&data_dir, || OpenGradientService::new(data_dir.clone(), tor_socks.clone()));
    if update_tor { svc.set_tor_socks_proxy(tor_socks); }
    svc
}
pub fn shared_opengradient_service(data_dir: PathBuf, tor_socks: Option<String>) -> Arc<OpenGradientService> {
    shared_opengradient_service_impl(data_dir, tor_socks, true)
}
pub fn shared_opengradient_service_existing_tor(data_dir: PathBuf) -> Arc<OpenGradientService> {
    shared_opengradient_service_impl(data_dir, None, false)
}
pub fn opengradient_models_openai_json() -> Vec<u8> {
    let data: Vec<_> = curated_opengradient_models().into_iter()
        .map(|m| json!({"id": m.id, "object": "model", "owned_by": format!("opengradient:{}", m.upstream_provider), "name": m.name}))
        .collect();
    serde_json::to_vec(&json!({"object": "list", "data": data})).unwrap_or_default()
}
pub fn map_opengradient_error(err: OpenGradientError) -> DoorFailure {
    DoorFailure::from_u16(err.http_status(), StatusCode::BAD_GATEWAY, err.code(), err.to_string())
}
