//! Local prompt rewording model download & second llama-server worker.

use std::{collections::HashMap, future::Future, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use cloak_core::{HeavyModelKind, MemoryGovernor, default_models_dir, detect_system_memory_gib, inspect_rewording_model, rewording_model, verify_rewording_model};
use cloak_door::{ChatTemplate, DoorFailure, ManagedLlamaConfig, ManagedLlamaRuntime, RewriteStop, Reworder, locate_llama_server, rewrite};
use reqwest::StatusCode;
use tauri::{AppHandle, State};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;
use crate::contract::{RewordOutcomeDto, RewordingModelDto, RewordingModelState};
use crate::{AppError, CloakRuntime, lock_state, logged, pins, run_download, session_log, stop_pressed};

const KEPT_FOR_WINDOWS_GIB: u64 = 4;
const DISK_SPARE: u64 = 1 << 30;

pub struct Rewording {
    worker: Arc<ManagedLlamaRuntime>, starting: tokio::sync::Mutex<()>,
    runs: Mutex<HashMap<Uuid, watch::Sender<bool>>>, stop_tx: watch::Sender<u64>, closed: AtomicBool, governor: Option<Arc<MemoryGovernor>>,
}
impl Default for Rewording {
    fn default() -> Self {
        Self { worker: Arc::default(), starting: tokio::sync::Mutex::new(()), runs: Mutex::default(), stop_tx: watch::channel(0).0, closed: AtomicBool::new(false), governor: None }
    }
}
impl Rewording {
    pub fn with_governor(governor: Arc<MemoryGovernor>) -> Self { Self { governor: Some(governor), ..Self::default() } }
    pub fn stop(&self) {
        self.stop_tx.send_modify(|n| *n = n.wrapping_add(1)); stop_worker(&self.worker);
        if let Some(gov) = &self.governor { gov.clear_heavy(Some(HeavyModelKind::Rewriter)); }
    }
    pub fn close(&self) { self.closed.store(true, Ordering::SeqCst); self.stop(); }
    async fn stop_unfinished_start(&self) {
        let Ok(_starting) = self.starting.try_lock() else { return; };
        if self.worker.base_url().is_none() { let w = Arc::clone(&self.worker); let _ = tokio::task::spawn_blocking(move || stop_worker(&w)).await; }
    }
}
fn stop_worker(worker: &ManagedLlamaRuntime) {
    let running = worker.pid().is_some(); worker.stop();
    if running { session_log::note("reword", "stopped the rewording model"); }
}

impl CloakRuntime {
    pub async fn reword(&self, texts: &[String], cancel: impl Future<Output = ()>) -> Result<Vec<String>, RewriteStop> {
        if self.rewording.closed.load(Ordering::SeqCst) { return Err(RewriteStop::Stopped); }
        let mut stop_rx = self.rewording.stop_tx.subscribe();
        let (characters, began) = (rewrite::characters(texts), Instant::now());
        let deadline = rewrite::deadline(characters);
        let (model_id, est_bytes) = rewording_model().map_or_else(|_| ("rewording-model".into(), 2_147_483_648), |p| (p.name, p.total_bytes.max(1_073_741_824)));
        let (_lease, plan) = crate::HeavyLeaseGuard::acquire_with_plan(Arc::clone(&self.memory_governor), HeavyModelKind::Rewriter, &model_id, est_bytes);
        if plan.evict_previous == Some(HeavyModelKind::LocalChat) || plan.evict_models.iter().any(|(k, _)| *k == HeavyModelKind::LocalChat) {
            let _ = self.managed_llama.stop(); self.memory_governor.clear_heavy(Some(HeavyModelKind::LocalChat));
            let _ = self.point_local_upstream();
        }
        if self.rewording.closed.load(Ordering::SeqCst) || stop_rx.has_changed().unwrap_or(true) { return Err(RewriteStop::Stopped); }
        let outcome = tokio::select! {
            biased;
            _ = stop_rx.changed() => Err(RewriteStop::Stopped),
            o = rewrite::reword(texts, self.rewording_worker(deadline), deadline, cancel) => o,
        };
        if matches!(outcome, Err(RewriteStop::Cancelled | RewriteStop::TimedOut | RewriteStop::Stopped)) { self.rewording.stop_unfinished_start().await; }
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
                Ok(tokio::spawn(async move { runtime.reword(&texts, async { let _ = hung_up.await; }).await }).await.unwrap_or(Err(RewriteStop::Stopped))?)
            })
        });
        self.door_state.set_reworder(reword);
    }
    async fn rewording_worker(&self, startup: Duration) -> Option<String> {
        let _starting = self.rewording.starting.lock().await;
        if let Some(base) = self.rewording.worker.base_url() { return Some(base); }
        if self.rewording.closed.load(Ordering::SeqCst) { session_log::note("reword", "cannot start the rewording model: Cloak is quitting"); return None; }
        let fail = |e: &dyn std::fmt::Debug| session_log::note("reword", format!("cannot start the rewording model: {e:?}"));
        let pin = rewording_model().inspect_err(|e| fail(e)).ok()?;
        let models_dir = default_models_dir(&self.data_dir);
        let (dir, spec) = (models_dir.clone(), pin.clone());
        let weights = tokio::task::spawn_blocking(move || verify_rewording_model(&dir, &spec)).await.inspect_err(|e| fail(e)).ok()?.inspect_err(|e| fail(e)).ok()?;
        let worker = pins::checked(pins::WORKER, locate_llama_server()).await.inspect_err(|e| fail(e)).ok()?;
        let mut cfg = ManagedLlamaConfig::new(&pin.name, &pin.label, weights);
        cfg.binary_override = Some(crate::maybe_wrap_llama_with_bwrap(&worker, &models_dir));
        cfg.ctx_size = pin.context_tokens; cfg.startup_timeout = startup;
        cfg.sleep_idle = self.door_state.config().free_memory.after();
        cfg.chat_template = Some(ChatTemplate { file: pin.dir(&models_dir).join("chat_template.jinja"), kwargs: pin.chat_template_kwargs });
        let status = self.rewording.worker.start(cfg).await.inspect_err(|e| { self.memory_governor.clear_heavy(Some(HeavyModelKind::Rewriter)); fail(e); }).ok()?;
        session_log::note("reword", format!("started the rewording model, {}", status.summary));
        status.base_url
    }
    fn rewording_model_installed(&self) -> bool { rewording_model().is_ok_and(|pin| inspect_rewording_model(&default_models_dir(&self.data_dir), &pin).installed) }
    fn rewording_model_dto(&self) -> Result<RewordingModelDto, AppError> {
        let pin = rewording_model().map_err(logged("reword", AppError::Model))?;
        let on_disk = inspect_rewording_model(&default_models_dir(&self.data_dir), &pin);
        let state = match (lock_state(&self.downloads)?.contains_key(&pin.name), on_disk.installed) {
            (true, _) => RewordingModelState::Downloading, (false, true) => RewordingModelState::Installed, (false, false) => RewordingModelState::NotInstalled,
        };
        let needs_memory_gb = pin.cloak_memory_gib + KEPT_FOR_WINDOWS_GIB;
        let fits = detect_system_memory_gib().is_none_or(|gb| gb >= needs_memory_gb);
        let needed = pin.total_bytes.saturating_sub(on_disk.downloaded_bytes) + DISK_SPARE;
        let blocked = if fits {
            crate::memory::available_disk_bytes(&self.data_dir).filter(|f| *f < needed)
                .map(|f| format!("Needs {:.1} GB of space; {:.1} GB is free.", needed as f64 / 1e9, f as f64 / 1e9))
        } else { Some("This PC can't run the model.".into()) };
        Ok(RewordingModelDto {
            id: pin.name, name: pin.label, state, total_bytes: pin.total_bytes, downloaded_bytes: on_disk.downloaded_bytes,
            needs_memory_gb, fits, blocked, can_reword: on_disk.installed && fits,
        })
    }
}

tauri_rt_cmd!(pub get_rewording_model() -> RewordingModelDto, |rt| rt.rewording_model_dto());
#[tauri::command]
pub async fn download_rewording_model(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<RewordingModelDto, AppError> {
    let cfg = runtime.door_state.config();
    cloak_core::check_provisioning_allowed(cfg.security_profile(), cfg.offline_session_enforced, "Rewriting model download").map_err(AppError::SecurityProfileBlocked)?;
    if let Some(blocked) = runtime.rewording_model_dto()?.blocked { return Err(AppError::Model(blocked)); }
    let pin = rewording_model().map_err(logged("reword", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let _ = run_download(&app, &runtime, &pin.name, &pin.label, &pin.files, || inspect_rewording_model(&models_dir, &pin).downloaded_bytes).await?;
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
