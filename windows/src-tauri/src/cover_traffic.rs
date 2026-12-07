//! Background Tor cover-traffic worker and cover-log IPC commands.
use std::net::SocketAddr;
use std::sync::Arc;
use cloak_core::CoverTrafficPolicy;
use cloak_door::{CoverEntry, CoverLog, CoverLogClear, cover_fetch_wait, cover_idle_wait, fetch_cover_page, pick_cover_page, pick_cover_pages};
use tauri::{AppHandle, Emitter, Manager, State};
use crate::{AppError, CloakRuntime};

pub const EVENT_COVER_LOG_CHANGED: &str = "cloak://cover-log-changed";

fn cover_tor(runtime: &CloakRuntime) -> Option<SocketAddr> {
    let cfg = runtime.door_state.config();
    (cfg.security_profile().allows_any_cloud() && cfg.firewall_snapshot.cover).then(|| runtime.tor_manager.socks_addr()).flatten()
}

pub fn spawn_cover_traffic(app: AppHandle, runtime: Arc<CloakRuntime>) {
    let log = Arc::new(CoverLog::open(runtime.data_dir.join("cover-log.jsonl")));
    app.manage(Arc::clone(&log));
    tauri::async_runtime::spawn(async move {
        let pool = CoverTrafficPolicy::embedded().urls().to_vec();
        let mut pages = Vec::new();
        loop {
            let Some(tor) = cover_tor(&runtime) else { pages.clear(); tokio::time::sleep(cover_idle_wait()).await; continue; };
            if pages.is_empty() { pages = pick_cover_pages(&pool); tokio::time::sleep(cover_idle_wait()).await; continue; }
            let Some(url) = pick_cover_page(&pages) else { continue; };
            let entry = fetch_cover_page(tor, &url).await;
            if cover_tor(&runtime).is_some() { let _ = log.append(entry); let _ = app.emit(EVENT_COVER_LOG_CHANGED, ()); }
            tokio::time::sleep(cover_fetch_wait()).await;
        }
    });
}

#[tauri::command]
pub async fn get_cover_log(log: State<'_, Arc<CoverLog>>) -> Result<Vec<CoverEntry>, AppError> { Ok(log.entries()) }

#[tauri::command]
pub async fn clear_cover_log(which: CoverLogClear, log: State<'_, Arc<CoverLog>>) -> Result<Vec<CoverEntry>, AppError> {
    log.clear(which).map_err(|e| AppError::Storage(e.to_string()))
}
