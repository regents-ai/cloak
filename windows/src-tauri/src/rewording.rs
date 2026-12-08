//! Local prompt rewording model download & second llama-server worker.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloak_core::{default_models_dir, detect_system_memory_gib, inspect_rewording_model, rewording_model, verify_rewording_model};
use cloak_door::{ChatTemplate, DoorFailure, ManagedLlamaConfig, ManagedLlamaRuntime, RewriteStop, Reworder, locate_llama_server, rewrite};
use reqwest::StatusCode;
use tauri::{AppHandle, State};
use tokio::sync::{Notify, oneshot, watch};
use uuid::Uuid;

use crate::contract::{RewordOutcomeDto, RewordingModelDto, RewordingModelState};
use crate::{AppError, CloakRuntime, lock_state, logged, pins, run_download, session_log, stop_pressed};

const KEPT_FOR_WINDOWS_GIB: u64 = 4;
const DISK_SPARE: u64 = 1 << 30;

#[derive(Default)]
pub struct Rewording {
    worker: Arc<ManagedLlamaRuntime>,
    starting: tokio::sync::Mutex<()>,
    runs: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
    stopped: Notify,
    closed: AtomicBool,
    governor: Option<Arc<cloak_core::MemoryGovernor>>,
}

impl Rewording {
    pub fn with_governor(governor: Arc<cloak_core::MemoryGovernor>) -> Self {
        Self { governor: Some(governor), ..Self::default() }
    }
    pub fn stop(&self) {
        self.stopped.notify_waiters();
        stop_worker(&self.worker);
        if let Some(gov) = &self.governor { gov.clear_heavy(Some(cloak_core::HeavyModelKind::Rewriter)); }
    }
    pub fn close(&self) { self.closed.store(true, Ordering::SeqCst); self.stop(); }
    async fn stop_unfinished_start(&self) {
        let Ok(_starting) = self.starting.try_lock() else { return; };
        if self.worker.base_url().is_none() {
            let worker = Arc::clone(&self.worker);
            let _ = tokio::task::spawn_blocking(move || stop_worker(&worker)).await;
        }
    }
}

fn stop_worker(worker: &ManagedLlamaRuntime) {
    let running = worker.pid().is_some();
    worker.stop();
    if running { session_log::note("reword", "stopped the rewording model"); }
}

impl CloakRuntime {
    pub async fn reword(&self, texts: &[String], cancel: impl Future<Output = ()>) -> Result<Vec<String>, RewriteStop> {
        let (characters, began) = (rewrite::characters(texts), Instant::now());
        let deadline = rewrite::deadline(characters);
        let est_bytes = rewording_model().map(|p| p.total_bytes.max(1_073_741_824)).unwrap_or(2_147_483_648);
        let model_id = rewording_model().map(|p| p.name).unwrap_or_else(|_| "rewording-model".to_string());
        let _lease = crate::HeavyLeaseGuard::acquire(
            Arc::clone(&self.memory_governor), cloak_core::HeavyModelKind::Rewriter, &model_id, est_bytes,
        );
        let outcome = tokio::select! {
            biased;
            () = self.rewording.stopped.notified() => Err(RewriteStop::Stopped),
            o = rewrite::reword(texts, self.rewording_worker(deadline), deadline, cancel) => o,
        };
        if matches!(outcome, Err(RewriteStop::Cancelled | RewriteStop::TimedOut | RewriteStop::Stopped)) {
            self.rewording.stop_unfinished_start().await;
        }
        let s = began.elapsed().as_secs_f32();
        session_log::note("reword", match &outcome {
            Ok(r) => format!("reworded {} texts, {characters} characters, in {s:.1} s", r.len()),
            Err(stop) => format!("{stop:?} after {s:.1} s, {characters} characters"),
        });
        outcome
    }

    pub fn reword_at_the_door(self: &Arc<Self>) {
        let runtime = Arc::downgrade(self);
        let reword: Reworder = Arc::new(move |texts: Vec<String>| {
            let runtime = runtime.clone();
            Box::pin(async move {
                let runtime = runtime.upgrade().ok_or(RewriteStop::Stopped)?;
                if !runtime.rewording_model_installed() {
                    return Err(DoorFailure::new(StatusCode::SERVICE_UNAVAILABLE, "rewording_model_missing",
                        "The rewording model isn't on this PC yet, so nothing was sent. Download it in Cloak's Local Models, then try again."));
                }
                let (_hang_up, hung_up) = oneshot::channel::<()>();
                let rewrite = tokio::spawn(async move { runtime.reword(&texts, async { let _ = hung_up.await; }).await });
                Ok(rewrite.await.unwrap_or(Err(RewriteStop::Stopped))?)
            })
        });
        self.door_state.set_reworder(reword);
    }

    async fn rewording_worker(&self, startup: Duration) -> Option<String> {
        let _starting = self.rewording.starting.lock().await;
        if let Some(base) = self.rewording.worker.base_url() { return Some(base); }
        if self.rewording.closed.load(Ordering::SeqCst) {
            session_log::note("reword", "cannot start the rewording model: Cloak is quitting");
            return None;
        }
        let fail = |e: &dyn std::fmt::Debug| session_log::note("reword", format!("cannot start the rewording model: {e:?}"));
        let pin = rewording_model().inspect_err(|e| fail(e)).ok()?;
        let models_dir = default_models_dir(&self.data_dir);
        let (dir, spec) = (models_dir.clone(), pin.clone());
        let weights = tokio::task::spawn_blocking(move || verify_rewording_model(&dir, &spec)).await
            .inspect_err(|e| fail(e)).ok()?.inspect_err(|e| fail(e)).ok()?;
        let worker = pins::checked(pins::WORKER, locate_llama_server()).await.inspect_err(|e| fail(e)).ok()?;
        let effective_worker = crate::maybe_wrap_llama_with_bwrap(&worker, &models_dir);
        let mut cfg = ManagedLlamaConfig::new(&pin.name, &pin.label, weights);
        cfg.binary_override = Some(effective_worker);
        cfg.ctx_size = pin.context_tokens;
        cfg.startup_timeout = startup;
        cfg.sleep_idle = self.door_state.config().free_memory.after();
        cfg.chat_template = Some(ChatTemplate { file: pin.dir(&models_dir).join("chat_template.jinja"), kwargs: pin.chat_template_kwargs });
        let est_bytes = pin.total_bytes.max(1_073_741_824);
        let plan = self.memory_governor.acquire_heavy(cloak_core::HeavyModelKind::Rewriter, &pin.name, est_bytes, Instant::now());
        let evict_local = plan.evict_previous == Some(cloak_core::HeavyModelKind::LocalChat)
            || plan.evict_models.iter().any(|(k, _)| *k == cloak_core::HeavyModelKind::LocalChat);
        if evict_local {
            let _ = self.managed_llama.stop();
            self.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat));
        }
        let status = self.rewording.worker.start(cfg).await.inspect_err(|e| {
            self.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::Rewriter));
            fail(e);
        }).ok()?;
        self.memory_governor.release_heavy_model(cloak_core::HeavyModelKind::Rewriter, &pin.name, Instant::now());
        session_log::note("reword", format!("started the rewording model, {}", status.summary));
        status.base_url
    }

    fn rewording_model_installed(&self) -> bool {
        rewording_model().is_ok_and(|pin| inspect_rewording_model(&default_models_dir(&self.data_dir), &pin).installed)
    }

    fn rewording_model_dto(&self) -> Result<RewordingModelDto, AppError> {
        let pin = rewording_model().map_err(logged("reword", AppError::Model))?;
        let on_disk = inspect_rewording_model(&default_models_dir(&self.data_dir), &pin);
        let downloading = lock_state(&self.downloads)?.contains_key(&pin.name);
        let state = match (downloading, on_disk.installed) {
            (true, _) => RewordingModelState::Downloading,
            (false, true) => RewordingModelState::Installed,
            (false, false) => RewordingModelState::NotInstalled,
        };
        let needs_memory_gb = pin.cloak_memory_gib + KEPT_FOR_WINDOWS_GIB;
        let fits = detect_system_memory_gib().is_none_or(|gb| gb >= needs_memory_gb);
        let needed = pin.total_bytes.saturating_sub(on_disk.downloaded_bytes) + DISK_SPARE;
        let blocked = if fits {
            free_disk_bytes(&self.data_dir).filter(|f| *f < needed)
                .map(|f| format!("Needs {:.1} GB of space; {:.1} GB is free.", needed as f64 / 1e9, f as f64 / 1e9))
        } else { Some("This PC can't run the model.".to_string()) };
        Ok(RewordingModelDto {
            id: pin.name, name: pin.label, state, total_bytes: pin.total_bytes, downloaded_bytes: on_disk.downloaded_bytes,
            needs_memory_gb, fits, blocked, can_reword: on_disk.installed && fits,
        })
    }
}

#[cfg(windows)]
fn free_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated UTF-16 and `free` outlives the call.
    (unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
}
#[cfg(unix)]
fn free_disk_bytes(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let target = if dir.exists() { dir } else { dir.parent().unwrap_or(Path::new("/")) };
    let c_path = CString::new(target.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: NUL-terminated path and zeroed `statvfs` struct.
    if unsafe { libc::statvfs(c_path.as_ptr(), &raw mut st) } != 0 { return None; }
    #[allow(clippy::unnecessary_cast)]
    Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}
#[cfg(not(any(windows, unix)))]
fn free_disk_bytes(_dir: &Path) -> Option<u64> { None }

tauri_rt_cmd!(pub get_rewording_model() -> RewordingModelDto, |rt| rt.rewording_model_dto());

#[tauri::command]
pub async fn download_rewording_model(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<RewordingModelDto, AppError> {
    if let Some(blocked) = runtime.rewording_model_dto()?.blocked { return Err(AppError::Model(blocked)); }
    let pin = rewording_model().map_err(logged("reword", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let on_disk = || inspect_rewording_model(&models_dir, &pin).downloaded_bytes;
    run_download(&app, &runtime, &pin.name, &pin.label, &pin.files, on_disk).await?;
    runtime.rewording_model_dto()
}

tauri_rt_cmd!(pub reword_texts(reword_id: Uuid, texts: Vec<String>) -> RewordOutcomeDto, |rt| {
    let (cancel, cancelled) = watch::channel(false);
    lock_state(&rt.rewording.runs)?.insert(reword_id, cancel);
    let outcome = rt.reword(&texts, stop_pressed(cancelled)).await;
    lock_state(&rt.rewording.runs)?.remove(&reword_id);
    Ok(RewordOutcomeDto::from(outcome))
});

tauri_rt_cmd!(pub cancel_reword(reword_id: Uuid) -> (), |rt| {
    if let Some(cancel) = lock_state(&rt.rewording.runs)?.get(&reword_id) { cancel.send_replace(true); }
    Ok(())
});
