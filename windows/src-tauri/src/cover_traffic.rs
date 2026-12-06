//! Cover traffic on the PC (plan rows 55 and 113): while Tor is up and the Cover traffic
//! switch is on, fetches a random public page over Tor every twelve to twenty-eight
//! seconds and logs it, as the Mac's `Supervisor.syncCover` and `CoverTraffic` do. The
//! switch and Tor are looked at before every fetch, so a change takes effect without
//! restarting anything.

use std::net::SocketAddr;
use std::sync::Arc;

use cloak_core::CoverTrafficPolicy;
use cloak_door::{
    CoverEntry, CoverLog, CoverLogClear, cover_fetch_wait, cover_idle_wait, fetch_cover_page,
    pick_cover_page, pick_cover_pages,
};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{AppError, CloakRuntime};

pub const EVENT_COVER_LOG_CHANGED: &str = "cloak://cover-log-changed";

/// Where cover traffic goes right now: Tor's address while Tor is up and the switch is on.
fn cover_tor(runtime: &CloakRuntime) -> Option<SocketAddr> {
    let cfg = runtime.door_state.config();
    if !cfg.security_profile().allows_any_cloud() || !cfg.firewall_snapshot.cover {
        return None;
    }
    runtime.tor_manager.socks_addr()
}

/// Opens the cover log and starts the worker that fills it.
pub fn spawn_cover_traffic(app: AppHandle, runtime: Arc<CloakRuntime>) {
    let log = Arc::new(CoverLog::open(runtime.data_dir.join("cover-log.jsonl")));
    app.manage(Arc::clone(&log));
    tauri::async_runtime::spawn(async move {
        let pool = CoverTrafficPolicy::embedded().urls().to_vec();
        // The pages this run draws from; empty while cover traffic is off.
        let mut pages: Vec<String> = Vec::new();
        loop {
            let Some(tor) = cover_tor(&runtime) else {
                pages.clear();
                tokio::time::sleep(cover_idle_wait()).await;
                continue;
            };
            if pages.is_empty() {
                pages = pick_cover_pages(&pool);
                tokio::time::sleep(cover_idle_wait()).await;
                continue;
            }
            let Some(url) = pick_cover_page(&pages) else {
                continue;
            };
            let entry = fetch_cover_page(tor, &url).await;
            // A fetch that outlived the switch or Tor is not logged, as on the Mac.
            if cover_tor(&runtime).is_some() {
                // The entry shows even when the file cannot be written.
                let _ = log.append(entry);
                let _ = app.emit(EVENT_COVER_LOG_CHANGED, ());
            }
            tokio::time::sleep(cover_fetch_wait()).await;
        }
    });
}

#[tauri::command]
pub async fn get_cover_log(log: State<'_, Arc<CoverLog>>) -> Result<Vec<CoverEntry>, AppError> {
    Ok(log.entries())
}

#[tauri::command]
pub async fn clear_cover_log(
    which: CoverLogClear,
    log: State<'_, Arc<CoverLog>>,
) -> Result<Vec<CoverEntry>, AppError> {
    log.clear(which)
        .map_err(|e| AppError::Storage(e.to_string()))
}
