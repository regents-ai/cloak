//! Cloak Incognito bridge for dual-track OpenGradient (`opengradient_private` OHTTP & `opengradient_verified` `$OPG` x402).

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use axum::http::StatusCode;
use cloak_core::opengradient::{
    OpenGradientError, curated_opengradient_models,
    service::{OpenGradientService, OpenGradientSpendSink},
};
use serde_json::json;

use crate::error::DoorFailure;

type OpenGradientServiceCache = HashMap<PathBuf, Arc<OpenGradientService>>;

fn shared_opengradient_service_impl(
    data_dir: PathBuf,
    tor_socks: Option<String>,
    update_tor: bool,
) -> Arc<OpenGradientService> {
    static CACHE: OnceLock<Mutex<OpenGradientServiceCache>> = OnceLock::new();
    let key = std::fs::canonicalize(&data_dir).unwrap_or_else(|_| data_dir.clone());
    let mut g = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let svc = Arc::clone(
        g.entry(key)
            .or_insert_with(|| Arc::new(OpenGradientService::new(data_dir, tor_socks.clone()))),
    );
    if update_tor {
        svc.set_tor_socks_proxy(tor_socks);
    }
    svc
}

pub fn shared_opengradient_service(data_dir: PathBuf, tor_socks: Option<String>) -> Arc<OpenGradientService> {
    shared_opengradient_service_impl(data_dir, tor_socks, true)
}

pub fn shared_opengradient_service_existing_tor(data_dir: PathBuf) -> Arc<OpenGradientService> {
    shared_opengradient_service_impl(data_dir, None, false)
}

impl OpenGradientSpendSink for crate::server::DoorState {
    fn authorize(
        &self,
        quote: &cloak_core::SpendQuote,
        policy: &cloak_core::SpendPolicy,
        now: chrono::DateTime<chrono::Utc>,
    ) -> cloak_core::SpendDecision {
        self.authorize_direct_spend(quote, policy, now)
    }
    fn settle_detailed(
        &self,
        reservation_id: uuid::Uuid,
        actual_micro_usd: u64,
        tx_hash: Option<String>,
        cost_source: cloak_core::SpendCostSource,
    ) {
        self.settle_direct_spend(reservation_id, actual_micro_usd, tx_hash, cost_source);
    }
    fn release(&self, reservation_id: uuid::Uuid, failed: bool) {
        self.release_direct_spend(reservation_id, failed);
    }
    fn mark_ambiguous(&self, reservation_id: uuid::Uuid) {
        self.mark_direct_spend_ambiguous(reservation_id);
    }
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
