//! CloakDoor bridge for dual-track OpenGradient (`opengradient_private` OHTTP & `opengradient_verified` `$OPG` x402).

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use axum::http::StatusCode;
use cloak_core::opengradient::{
    OpenGradientError, curated_opengradient_models, service::OpenGradientService,
};
use serde_json::json;

use crate::error::DoorFailure;

type OpenGradientServiceCache = HashMap<(PathBuf, Option<String>), Arc<OpenGradientService>>;

pub fn shared_opengradient_service(data_dir: PathBuf, tor_socks: Option<String>) -> Arc<OpenGradientService> {
    static CACHE: OnceLock<Mutex<OpenGradientServiceCache>> = OnceLock::new();
    let key = (data_dir.clone(), tor_socks.clone());
    let mut g = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(svc) = g.get(&key) {
        return Arc::clone(svc);
    }
    let svc = Arc::new(OpenGradientService::new(data_dir, tor_socks));
    g.insert(key, Arc::clone(&svc));
    svc
}

pub fn opengradient_models_openai_json() -> Vec<u8> {
    let data: Vec<_> = curated_opengradient_models()
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id,
                "object": "model",
                "owned_by": format!("opengradient:{}", m.upstream_provider),
                "name": m.name,
            })
        })
        .collect();
    serde_json::to_vec(&json!({ "object": "list", "data": data })).unwrap_or_default()
}

pub fn map_opengradient_error(err: OpenGradientError) -> DoorFailure {
    let status = StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::BAD_GATEWAY);
    DoorFailure::new(status, err.code(), err.to_string())
}
