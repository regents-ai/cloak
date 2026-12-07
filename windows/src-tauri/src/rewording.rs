//! The model that rewords a message on this PC before it goes to a cloud provider (plan row 19):
//! its download, as the Mac's `ModelDownload` has it for the rewording model, which is never
//! removed, and the second llama-server that runs it for Chat's rewrites, as the Mac's rewriter
//! worker does.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cloak_core::{
    default_models_dir, detect_system_memory_gib, inspect_rewording_model, rewording_model,
    verify_rewording_model,
};
use cloak_door::rewrite;
use cloak_door::{
    ChatTemplate, DoorFailure, ManagedLlamaConfig, ManagedLlamaRuntime, RewriteStop, Reworder,
    locate_llama_server,
};
use reqwest::StatusCode;
use tauri::{AppHandle, State};
use tokio::sync::{Notify, oneshot, watch};
use uuid::Uuid;

use crate::contract::{RewordOutcomeDto, RewordingModelDto, RewordingModelState};
use crate::{AppError, CloakRuntime, logged, pins, run_download, session_log, stop_pressed};

/// Memory kept for Windows beyond all of Cloak's (the Mac's `Checks.keptForMacOS`).
const KEPT_FOR_WINDOWS_GIB: u64 = 4;
/// Room kept free on the drive beyond what is left to download (the Mac's
/// `ModelDownload.diskSpare`).
const DISK_SPARE: u64 = 1 << 30;

/// The rewording model's own llama-server, apart from the one Chat's local models run on.
#[derive(Default)]
pub struct Rewording {
    worker: Arc<ManagedLlamaRuntime>,
    /// Held while the worker starts, so one start serves every rewrite waiting on it.
    starting: tokio::sync::Mutex<()>,
    /// Rewrites under way, by id, each with the switch `cancel_reword` sets.
    runs: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
    /// Wakes every rewrite under way when Pause, Stop or Quit stops the worker.
    stopped: Notify,
    /// Quit has begun: no rewrite starts the worker again.
    closed: AtomicBool,
    /// Optional reference to the shared MemoryGovernor for Rewriter lifecycle tracking.
    governor: Option<Arc<cloak_core::MemoryGovernor>>,
}

impl Rewording {
    pub fn with_governor(governor: Arc<cloak_core::MemoryGovernor>) -> Self {
        Self { governor: Some(governor), ..Self::default() }
    }

    /// Stops the worker, as Pause and Stop do, and ends every rewrite under way as stopped, so
    /// the person sees each one end. It blocks while the worker ends.
    pub fn stop(&self) {
        self.stopped.notify_waiters();
        stop_worker(&self.worker);
        if let Some(gov) = &self.governor {
            gov.clear_heavy(Some(cloak_core::HeavyModelKind::Rewriter));
        }
    }

    /// Stops the worker for Quit; from here on no rewrite starts it again.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.stop();
    }

    /// Stops a start that a rewrite ended part way left loading, unless another rewrite is
    /// starting the worker.
    async fn stop_unfinished_start(&self) {
        let Ok(_starting) = self.starting.try_lock() else {
            return;
        };
        if self.worker.base_url().is_none() {
            let worker = Arc::clone(&self.worker);
            let _ = tokio::task::spawn_blocking(move || stop_worker(&worker)).await;
        }
    }
}

fn stop_worker(worker: &ManagedLlamaRuntime) {
    let running = worker.pid().is_some();
    worker.stop();
    if running {
        session_log::note("reword", "stopped the rewording model");
    }
}

impl CloakRuntime {
    /// Rewords one message's texts on this PC, starting the rewording model when it isn't
    /// running; decision 6's deadline covers the start too. Pause, Stop and Quit end it as
    /// stopped. The texts never reach this session's log.
    pub async fn reword(
        &self,
        texts: &[String],
        cancel: impl Future<Output = ()>,
    ) -> Result<Vec<String>, RewriteStop> {
        let characters = rewrite::characters(texts);
        let deadline = rewrite::deadline(characters);
        let began = Instant::now();
        let stopped = self.rewording.stopped.notified();
        let est_bytes = rewording_model().map(|p| p.total_bytes.max(1_073_741_824)).unwrap_or(2_147_483_648);
        let model_id = rewording_model().map(|p| p.name).unwrap_or_else(|_| "rewording-model".to_string());
        let _lease = crate::HeavyLeaseGuard::acquire(
            Arc::clone(&self.memory_governor),
            cloak_core::HeavyModelKind::Rewriter,
            &model_id,
            est_bytes,
        );
        let worker = self.rewording_worker(deadline);
        let outcome = tokio::select! {
            biased;
            () = stopped => Err(RewriteStop::Stopped),
            outcome = rewrite::reword(texts, worker, deadline, cancel) => outcome,
        };
        if matches!(
            outcome,
            Err(RewriteStop::Cancelled | RewriteStop::TimedOut | RewriteStop::Stopped)
        ) {
            self.rewording.stop_unfinished_start().await;
        }
        let seconds = began.elapsed().as_secs_f32();
        session_log::note(
            "reword",
            match &outcome {
                Ok(reworded) => format!(
                    "reworded {} texts, {characters} characters, in {seconds:.1} s",
                    reworded.len()
                ),
                Err(stop) => format!("{stop:?} after {seconds:.1} s, {characters} characters"),
            },
        );
        outcome
    }

    /// Hands the door this rewording model, as the Mac's app hands its door the supervisor's
    /// rewrite (`RegentsCloakApp.swift:454`), so what connected apps and agent tasks send to a
    /// provider that rewords is reworded on this PC first. An app that hangs up on its request
    /// cancels the rewrite, as Chat's Cancel does. On the Mac no Start is without the model; on
    /// Windows Cloak runs without it, so a request that needs it says the model is to download.
    pub fn reword_at_the_door(self: &Arc<Self>) {
        let runtime = Arc::downgrade(self);
        let reword: Reworder = Arc::new(move |texts: Vec<String>| {
            let runtime = runtime.clone();
            Box::pin(async move {
                let runtime = runtime.upgrade().ok_or(RewriteStop::Stopped)?;
                if !runtime.rewording_model_installed() {
                    return Err(DoorFailure::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "rewording_model_missing",
                        "The rewording model isn't on this PC yet, so nothing was sent. Download it in Cloak's Local Models, then try again.",
                    ));
                }
                let (_hang_up, hung_up) = oneshot::channel::<()>();
                let rewrite = tokio::spawn(async move {
                    let cancel = async {
                        let _ = hung_up.await;
                    };
                    runtime.reword(&texts, cancel).await
                });
                Ok(rewrite.await.unwrap_or(Err(RewriteStop::Stopped))?)
            })
        });
        self.door_state.set_reworder(reword);
    }

    /// The worker's base URL, once it runs: started here when it isn't, with every pinned file
    /// checked first, within `startup`. `None` when it can't start or Quit has begun, with why
    /// in this session's log.
    async fn rewording_worker(&self, startup: Duration) -> Option<String> {
        let _starting = self.rewording.starting.lock().await;
        if let Some(base) = self.rewording.worker.base_url() {
            return Some(base);
        }
        if self.rewording.closed.load(Ordering::SeqCst) {
            session_log::note("reword", "cannot start the rewording model: Cloak is quitting");
            return None;
        }
        let cannot_start = |error: &dyn std::fmt::Debug| {
            session_log::note("reword", format!("cannot start the rewording model: {error:?}"));
        };
        let pin = rewording_model().inspect_err(|e| cannot_start(e)).ok()?;
        let models_dir = default_models_dir(&self.data_dir);
        let (dir, spec) = (models_dir.clone(), pin.clone());
        let weights = tokio::task::spawn_blocking(move || verify_rewording_model(&dir, &spec))
            .await
            .inspect_err(|e| cannot_start(e))
            .ok()?
            .inspect_err(|e| cannot_start(e))
            .ok()?;
        let worker = pins::checked(pins::WORKER, locate_llama_server())
            .await
            .inspect_err(|e| cannot_start(e))
            .ok()?;
        let effective_worker = crate::maybe_wrap_llama_with_bwrap(&worker, &models_dir);
        let mut cfg = ManagedLlamaConfig::new(&pin.name, &pin.label, weights);
        cfg.binary_override = Some(effective_worker);
        cfg.ctx_size = pin.context_tokens;
        cfg.startup_timeout = startup;
        cfg.sleep_idle = self.door_state.config().free_memory.after();
        cfg.chat_template = Some(ChatTemplate {
            file: pin.dir(&models_dir).join("chat_template.jinja"),
            kwargs: pin.chat_template_kwargs,
        });
        // Respect MemoryGovernor multi-model budget: evict Local Chat llama-server only when
        // combined residency exceeds the machine's RAM budget (high-RAM PCs keep both resident).
        let est_bytes = pin.total_bytes.max(1_073_741_824);
        let plan = self.memory_governor.acquire_heavy(
            cloak_core::HeavyModelKind::Rewriter,
            &pin.name,
            est_bytes,
            Instant::now(),
        );
        let evict_local = plan.evict_previous == Some(cloak_core::HeavyModelKind::LocalChat)
            || plan.evict_models.iter().any(|(k, _)| *k == cloak_core::HeavyModelKind::LocalChat);
        if evict_local {
            let _ = self.managed_llama.stop();
            self.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::LocalChat));
        }
        let status = self
            .rewording
            .worker
            .start(cfg)
            .await
            .inspect_err(|e| {
                self.memory_governor.clear_heavy(Some(cloak_core::HeavyModelKind::Rewriter));
                cannot_start(e);
            })
            .ok()?;
        self.memory_governor.release_heavy_model(
            cloak_core::HeavyModelKind::Rewriter,
            &pin.name,
            Instant::now(),
        );
        session_log::note("reword", format!("started the rewording model, {}", status.summary));
        status.base_url
    }

    /// Whether every file of the rewording model is on this PC, by size; its start checks each.
    fn rewording_model_installed(&self) -> bool {
        rewording_model().is_ok_and(|pin| {
            inspect_rewording_model(&default_models_dir(&self.data_dir), &pin).installed
        })
    }

    fn rewording_model_dto(&self) -> Result<RewordingModelDto, AppError> {
        let pin = rewording_model().map_err(logged("reword", AppError::Model))?;
        let on_disk = inspect_rewording_model(&default_models_dir(&self.data_dir), &pin);
        let downloading = self
            .downloads
            .lock()
            .map_err(|_| AppError::StateLock)?
            .contains_key(&pin.name);
        let state = match (downloading, on_disk.installed) {
            (true, _) => RewordingModelState::Downloading,
            (false, true) => RewordingModelState::Installed,
            (false, false) => RewordingModelState::NotInstalled,
        };
        let needs_memory_gb = pin.cloak_memory_gib + KEPT_FOR_WINDOWS_GIB;
        let fits = detect_system_memory_gib().is_none_or(|gb| gb >= needs_memory_gb);
        let needed = pin.total_bytes.saturating_sub(on_disk.downloaded_bytes) + DISK_SPARE;
        let blocked = if fits {
            free_disk_bytes(&self.data_dir)
                .filter(|free| *free < needed)
                .map(|free| format!("Needs {} of space; {} is free.", gb(needed), gb(free)))
        } else {
            Some("This PC can't run the model.".to_string())
        };
        Ok(RewordingModelDto {
            id: pin.name,
            name: pin.label,
            state,
            total_bytes: pin.total_bytes,
            downloaded_bytes: on_disk.downloaded_bytes,
            needs_memory_gb,
            fits,
            blocked,
            can_reword: on_disk.installed && fits,
        })
    }
}

/// Bytes as the Mac's file sizes show them, in decimal GB.
fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// Free bytes on the drive `dir` is on.
#[cfg(windows)]
fn free_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `wide` ends in a zero and `free` outlives the call; the other two answers are not
    // asked for.
    let answered = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (answered != 0).then_some(free)
}

/// Off Windows the free space is not read, so it never holds Download.
#[cfg(not(windows))]
fn free_disk_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// The rewording model and whether this PC can reword with it (command 300).
#[tauri::command]
pub async fn get_rewording_model(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RewordingModelDto, AppError> {
    runtime.rewording_model_dto()
}

/// Downloads the rewording model into the models folder as Download does a model: it continues
/// what is on this PC and checks each file's SHA-256, and Pause and Cancel (commands 86 and 87)
/// take its id (command 301). Refused, in the Mac's words, on a PC it doesn't fit or a drive
/// without room for it.
#[tauri::command]
pub async fn download_rewording_model(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RewordingModelDto, AppError> {
    if let Some(blocked) = runtime.rewording_model_dto()?.blocked {
        return Err(AppError::Model(blocked));
    }
    let pin = rewording_model().map_err(logged("reword", AppError::Model))?;
    let models_dir = default_models_dir(&runtime.data_dir);
    let on_disk = || inspect_rewording_model(&models_dir, &pin).downloaded_bytes;
    run_download(&app, &runtime, &pin.name, &pin.label, &pin.files, on_disk).await?;
    runtime.rewording_model_dto()
}

/// Rewords one message's texts on this PC (command 303). Until it returns, `cancel_reword` with
/// the same id ends it.
#[tauri::command]
pub async fn reword_texts(
    reword_id: Uuid,
    texts: Vec<String>,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<RewordOutcomeDto, AppError> {
    let (cancel, cancelled) = watch::channel(false);
    runtime
        .rewording
        .runs
        .lock()
        .map_err(|_| AppError::StateLock)?
        .insert(reword_id, cancel);
    let outcome = runtime.reword(&texts, stop_pressed(cancelled)).await;
    runtime
        .rewording
        .runs
        .lock()
        .map_err(|_| AppError::StateLock)?
        .remove(&reword_id);
    Ok(RewordOutcomeDto::from(outcome))
}

/// Cancels a rewrite under way: its request is dropped, which closes its connection to the
/// rewording model (command 304). One that has already ended is left as it is.
#[tauri::command]
pub async fn cancel_reword(
    reword_id: Uuid,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    if let Some(cancel) = runtime
        .rewording
        .runs
        .lock()
        .map_err(|_| AppError::StateLock)?
        .get(&reword_id)
    {
        cancel.send_replace(true);
    }
    Ok(())
}
