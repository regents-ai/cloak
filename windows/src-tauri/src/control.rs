//! The running app's side of `cloak` (plan row 120), as the Mac's `Phase` and
//! `Supervisor.handle` are: one phase for Tor and the Sealed VM together, moved
//! by `cloak`'s commands, by the window's own buttons and by the work itself,
//! and each command answered once the phase has settled. The channel itself is
//! `cloak_core::control`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::SubsecRound;
use cloak_core::HyperVGuestConfig;
use cloak_core::control::{
    Check, Command, Finding, NextAction, Reason, Refusal, Response, State, Status, StatusDocument,
};
use cloak_door::{locate_llama_server, locate_near_sidecar, locate_sender_sidecar};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::{RwLock, watch};

use crate::contract::{DoorStateDto, Phase3RuntimeStatusDto};
use crate::pins::{self, Failure};
use crate::{
    AppError, CloakRuntime, run_tor, run_vm, session_log, stop_managed_llama, sync_tray_and_emit,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Paused,
    Preparing(Goal),
    Running,
    Ready,
    Stopping(Destination),
    NeedsAttention(Reason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goal {
    Run,
    Verify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Paused,
    Ready,
    NeedsAttention(Reason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    // Asked for by `cloak`.
    Start,
    Resume,
    Verify,
    Pause,
    Stop,
    // From the work itself.
    Prepared,
    Failed(Reason),
    Stopped,
    // From the window's own buttons, which start and stop one part at a time.
    BothUp,
    NotBothUp,
}

impl Phase {
    /// The phase `event` leads to, or none when it does not apply here.
    fn after(self, event: Event) -> Option<Self> {
        Some(match (self, event) {
            // Starting and checking, from wherever nothing runs.
            (Self::Paused | Self::Ready | Self::NeedsAttention(_), Event::Start)
            | (Self::Paused, Event::Resume) => Self::Preparing(Goal::Run),
            (Self::Paused | Self::Ready | Self::NeedsAttention(_), Event::Verify) => {
                Self::Preparing(Goal::Verify)
            }
            // A start during a check keeps everything running once the check passes.
            (Self::Preparing(_), Event::Start) | (Self::Preparing(Goal::Run), Event::Resume) => {
                Self::Preparing(Goal::Run)
            }
            (Self::Preparing(Goal::Verify), Event::Verify)
            | (Self::Running, Event::Start | Event::Resume) => self,
            (Self::Preparing(Goal::Run), Event::Prepared) => Self::Running,
            (Self::Preparing(Goal::Verify), Event::Prepared) => Self::Stopping(Destination::Ready),
            // Every failure stops everything; nothing is tried again.
            (Self::Preparing(_) | Self::Running, Event::Failed(reason)) => {
                Self::Stopping(Destination::NeedsAttention(reason))
            }
            (Self::Preparing(_) | Self::Running, Event::Pause) => {
                Self::Stopping(Destination::Paused)
            }
            (Self::Preparing(_) | Self::Running, Event::Stop) => Self::Stopping(Destination::Ready),
            (Self::Ready | Self::NeedsAttention(_), Event::Pause) => Self::Paused,
            (Self::Paused, Event::Pause | Event::Stop)
            | (Self::Ready | Self::NeedsAttention(_), Event::Stop) => self,
            (Self::Stopping(Destination::Paused), Event::Stopped) => Self::Paused,
            (Self::Stopping(Destination::Ready), Event::Stopped) => Self::Ready,
            (Self::Stopping(Destination::NeedsAttention(reason)), Event::Stopped) => {
                Self::NeedsAttention(reason)
            }
            // The window's own buttons: both parts up is a run, and anything less is paused.
            (Self::Paused | Self::Ready | Self::NeedsAttention(_), Event::BothUp) => Self::Running,
            (Self::Ready | Self::Running | Self::NeedsAttention(_), Event::NotBothUp) => {
                Self::Paused
            }
            _ => return None,
        })
    }

    fn refusal(self, event: Event) -> Refusal {
        if event == Event::Resume && !matches!(self, Self::Stopping(_)) {
            Refusal::NotPaused
        } else {
            Refusal::Busy
        }
    }

    fn is_settled(self) -> bool {
        !matches!(self, Self::Preparing(_) | Self::Stopping(_))
    }

    fn state(self) -> State {
        match self {
            Self::Paused => State::Paused,
            Self::Preparing(_) => State::Preparing,
            Self::Running => State::Running,
            Self::Ready => State::Ready,
            Self::Stopping(_) => State::Stopping,
            Self::NeedsAttention(_) => State::NeedsAttention,
        }
    }

    fn status(self) -> Status {
        match self {
            Self::Paused | Self::Stopping(Destination::Paused | Destination::Ready) => {
                Status::Paused
            }
            Self::Preparing(_) => Status::Checking,
            Self::Running => Status::Running,
            Self::Ready => Status::Ready,
            Self::NeedsAttention(Reason::UnsupportedHardware)
            | Self::Stopping(Destination::NeedsAttention(Reason::UnsupportedHardware)) => {
                Status::UnsupportedHardware
            }
            Self::NeedsAttention(_) | Self::Stopping(Destination::NeedsAttention(_)) => {
                Status::Failed
            }
        }
    }

    fn reason(self) -> Option<Reason> {
        match self {
            Self::NeedsAttention(reason) | Self::Stopping(Destination::NeedsAttention(reason)) => {
                Some(reason)
            }
            _ => None,
        }
    }

    fn next_action(self) -> NextAction {
        match self {
            Self::Paused | Self::Ready => NextAction::Start,
            Self::Preparing(_) | Self::Stopping(_) => NextAction::Wait,
            Self::Running => NextAction::Pause,
            Self::NeedsAttention(Reason::UnsupportedHardware) => NextAction::None,
            Self::NeedsAttention(_) => NextAction::Start,
        }
    }
}

/// Per-part non-blocking serialization guards so two overlapping Start/Stop
/// button presses on the same part (e.g. double-clicking Start Tor) return
/// `Refusal::Busy` instead of racing and ending each other's running process.
#[derive(Default)]
struct PartPressLocks {
    tor: tokio::sync::Mutex<()>,
    vm: tokio::sync::Mutex<()>,
}

impl PartPressLocks {
    fn try_lock(&self, part: Part) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        match part {
            Part::Tor => self.tor.try_lock().ok(),
            Part::SealedVm => self.vm.try_lock().ok(),
        }
    }
}

/// Tor and the Sealed VM as one, for `cloak` and the window's own buttons.
/// Only `apply` moves the phase, under the `work` lock. A start and a shutdown
/// each hold `parts` alone, and the window's presses share it while serializing
/// per part via `part_locks`.
pub struct Control {
    app: AppHandle,
    runtime: Arc<CloakRuntime>,
    phase: watch::Sender<Phase>,
    work: Mutex<Work>,
    parts: RwLock<()>,
    part_locks: PartPressLocks,
}

#[derive(Default)]
struct Work {
    /// Why the last start or run failed, until the next start.
    problem: Option<String>,
    /// The start under way, which the shutdown waits for.
    preparation: Option<JoinHandle<()>>,
    /// The watch on the run of Tor under way, which ends with it.
    tor_watch: Option<JoinHandle<()>>,
    /// The watch on the Sealed VM while it runs with Tor as one.
    vm_watch: Option<JoinHandle<()>>,
}

/// A part the window starts and stops by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Tor,
    SealedVm,
}

/// Serves `cloak` for as long as the app runs. Without its control channel
/// Cloak can't open, as on the Mac.
pub fn start(app: &AppHandle, runtime: Arc<CloakRuntime>) {
    let control = Arc::new(Control {
        app: app.clone(),
        runtime,
        phase: watch::Sender::new(Phase::Paused),
        work: Mutex::default(),
        parts: RwLock::default(),
        part_locks: PartPressLocks::default(),
    });
    app.manage(Arc::clone(&control));
    tauri::async_runtime::spawn(Arc::clone(&control).keep_door());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let error =
            cloak_core::control::serve(move |command| Arc::clone(&control).answer(command)).await;
        session_log::note(
            "control",
            format!("cannot serve the control channel: {error}"),
        );
        app.dialog()
            .message("Quit Cloak, then open it again.")
            .title("Cloak can't open.")
            .kind(MessageDialogKind::Error)
            .show(move |_| app.exit(1));
    });
}

impl Control {
    /// Answers one command from `cloak`; a change is answered once it has settled.
    async fn answer(self: Arc<Self>, command: Command) -> Response {
        let event = match command {
            Command::Status => return Response::new(None, self.status(), None),
            Command::Doctor => {
                let findings = checked(&self.runtime)
                    .await
                    .into_iter()
                    .map(|(finding, _)| finding);
                return Response::new(None, self.status(), Some(findings.collect()));
            }
            Command::Start => Event::Start,
            Command::Resume => Event::Resume,
            Command::Pause => Event::Pause,
            Command::Stop => Event::Stop,
            Command::Verify => Event::Verify,
        };
        if let Some(refusal) = self.send(event) {
            return Response::new(Some(refusal), self.status(), None);
        }
        self.settled().await;
        Response::new(None, self.status(), None)
    }

    async fn settled(&self) {
        let mut phase = self.phase.subscribe();
        let _ = phase.wait_for(|phase| phase.is_settled()).await;
    }

    /// Keeps the door for connected apps open on the chosen port while Cloak runs, or while an
    /// app can be answered without the Sealed VM, and closed otherwise and while Cloak stops,
    /// turning it each time the phase moves or the runtime is nudged (`turnDoor`,
    /// `RegentsCloakApp.swift:945` and `:1297`). The window hears of each change.
    async fn keep_door(self: Arc<Self>) {
        let mut phase = self.phase.subscribe();
        loop {
            let now = *phase.borrow_and_update();
            let wanted = !matches!(now, Phase::Stopping(_))
                && (now == Phase::Running || self.runtime.door_opens_without_vm());
            if self.runtime.turn_door(wanted).await {
                sync_tray_and_emit(&self.app, &self.runtime.snapshot());
            }
            tokio::select! {
                moved = phase.changed() => {
                    if moved.is_err() {
                        return;
                    }
                }
                () = self.runtime.door_nudge.notified() => {}
            }
        }
    }

    /// Applies a command, unless the security profile keeps Tor and the Sealed
    /// VM from starting.
    fn send(self: &Arc<Self>, event: Event) -> Option<Refusal> {
        let profile = self.runtime.door_state.config().security_profile();
        if matches!(event, Event::Start | Event::Resume | Event::Verify)
            && !profile.allows_any_cloud()
        {
            let line = format!("refused {event:?}: the security profile is Local PC only");
            session_log::note("control", line);
            return Some(Refusal::LocalOnly);
        }
        self.apply(event, None)
    }

    /// Records the failure and stops everything, unless it comes from work
    /// already being stopped.
    fn fail(self: &Arc<Self>, reason: Reason, detail: String) {
        self.apply(Event::Failed(reason), Some(detail));
    }

    /// Moves the phase by `event`, keeping `problem` with it, and starts the
    /// preparation or the shutdown the new phase needs. A command that does
    /// not apply changes nothing and is refused; work's events that do not
    /// apply are dropped.
    fn apply(self: &Arc<Self>, event: Event, problem: Option<String>) -> Option<Refusal> {
        let mut work = self.work();
        let previous = *self.phase.borrow();
        let Some(next) = previous.after(event) else {
            return Some(previous.refusal(event));
        };
        self.phase.send_replace(next);
        let mut line = format!("{previous:?} --{event:?}--> {next:?}");
        if let Some(problem) = &problem {
            line = format!("{line}: {problem}");
        }
        session_log::note("control", line);
        match (previous, next) {
            (Phase::Preparing(_), Phase::Preparing(_))
            | (Phase::Stopping(_), Phase::Stopping(_)) => {}
            (_, Phase::Preparing(_)) => {
                work.problem = None;
                work.preparation = Some(tauri::async_runtime::spawn(Arc::clone(self).prepare()));
            }
            (_, Phase::Stopping(_)) => {
                tauri::async_runtime::spawn(Arc::clone(self).shut_down(work.preparation.take()));
            }
            // A run the window's buttons made is a start too.
            (_, Phase::Running) => work.problem = None,
            _ => {}
        }
        if problem.is_some() {
            work.problem = problem;
        }
        None
    }

    fn preparing(&self) -> bool {
        matches!(*self.phase.borrow(), Phase::Preparing(_))
    }

    /// Ends the local model, checks the parts, then starts Tor and the Sealed
    /// VM, each once the one before it is up, watching each from then on. The
    /// Sealed VM is up once its sender answers, which is the startup check.
    /// Ends in `prepared` or the first failure; once the phase has moved on,
    /// it starts nothing more.
    async fn prepare(self: Arc<Self>) {
        let _parts = self.parts.write().await;
        let _ = stop_managed_llama(self.app.state()).await;
        if !self.preparing() {
            return;
        }
        if let Some((reason, detail)) = checked(&self.runtime)
            .await
            .into_iter()
            .find_map(|(_, failure)| failure)
        {
            return self.fail(reason, detail);
        }
        if !self.preparing() {
            return;
        }
        if let Err(error) = run_tor(&self.app, &self.runtime, true).await {
            return self.fail(Reason::TorUnavailable, format!("cannot start Tor: {error}"));
        }
        self.watch_tor();
        if !self.preparing() {
            return;
        }
        if let Err(error) = run_vm(&self.app, &self.runtime, true).await {
            // A start Windows refused for want of permission gives no reason of its own.
            let reason = self.runtime.hyperv_supervisor.status().stop_reason;
            let detail = format!("cannot start the Sealed VM: {error}");
            return self.fail(reason.unwrap_or(Reason::GuestFailed), detail);
        }
        self.watch_vm();
        self.apply(Event::Prepared, None);
    }

    /// The one shutdown: waits for the start under way, ends the watches, then
    /// stops the local model, the rewording model, the Sealed VM and Tor, in
    /// that order. A part that stopped by itself keeps why, which Private Cloud
    /// shows.
    async fn shut_down(self: Arc<Self>, preparation: Option<JoinHandle<()>>) {
        if let Some(preparation) = preparation {
            let _ = preparation.await;
        }
        let _parts = self.parts.write().await;
        let watches = {
            let mut work = self.work();
            [work.tor_watch.take(), work.vm_watch.take()]
        };
        for watch in watches.into_iter().flatten() {
            watch.abort();
        }
        let _ = stop_managed_llama(self.app.state()).await;
        let runtime = Arc::clone(&self.runtime);
        let _ = tokio::task::spawn_blocking(move || runtime.rewording.stop()).await;
        let _ = run_vm(&self.app, &self.runtime, false).await;
        let _ = run_tor(&self.app, &self.runtime, false).await;
        self.apply(Event::Stopped, None);
    }

    /// Starts or stops one part for the window's own buttons, refused while a
    /// start or a shutdown is under way. Both parts up is a run, watched as
    /// `cloak start`'s is; anything less is paused, so a part stopped during a
    /// run leaves the other running alone.
    pub async fn press(
        self: &Arc<Self>,
        part: Part,
        start: bool,
    ) -> Result<Phase3RuntimeStatusDto, AppError> {
        let busy = || AppError::InvalidInput(Refusal::Busy.title().to_string());
        let Ok(_parts) = self.parts.try_read() else {
            return Err(busy());
        };
        let Some(_part_guard) = self.part_locks.try_lock(part) else {
            return Err(busy());
        };
        if !self.phase.borrow().is_settled() {
            return Err(busy());
        }
        let status = match part {
            Part::Tor => run_tor(&self.app, &self.runtime, start).await,
            Part::SealedVm => run_vm(&self.app, &self.runtime, start).await,
        }?;
        // `apply` answers none once the phase has moved.
        if status.tor_state == "running" && status.vm_state == "running" {
            if self.apply(Event::BothUp, None).is_none() {
                self.watch_tor();
                self.watch_vm();
            }
        } else if self.apply(Event::NotBothUp, None).is_none()
            && let Some(watch) = self.work().vm_watch.take()
        {
            watch.abort();
        }
        Ok(status)
    }

    /// Fails the run with why Tor stopped, once it ends by itself. Cloak's own
    /// stop gives no reason, so it passes quietly. Each run of Tor has one
    /// watch, which waits on a thread of its own until that run ends.
    fn watch_tor(self: &Arc<Self>) {
        let mut work = self.work();
        if work
            .tor_watch
            .as_ref()
            .is_some_and(|watch| !watch.inner().is_finished())
        {
            return;
        }
        let control = Arc::clone(self);
        work.tor_watch = Some(tauri::async_runtime::spawn(async move {
            let runtime = Arc::clone(&control.runtime);
            let Ok(tor) =
                tokio::task::spawn_blocking(move || runtime.tor_manager.wait_for_exit()).await
            else {
                return;
            };
            if let Some(reason) = tor.stop_reason {
                let detail = format!("tor ended: {}", tor.last_error.unwrap_or_default());
                control.fail(reason, detail);
            }
        }));
    }

    /// Fails the run with why the Sealed VM stopped, once it ends by itself.
    /// Windows tells of that only in the Sealed VM's status, read every two
    /// seconds: the wait Windows offers is missing from older Windows 10
    /// builds and needs the handle a stop closes.
    fn watch_vm(self: &Arc<Self>) {
        let control = Arc::clone(self);
        let watch = tauri::async_runtime::spawn(async move {
            let mut reads = tokio::time::interval(Duration::from_secs(2));
            loop {
                reads.tick().await;
                let runtime = Arc::clone(&control.runtime);
                let Ok(vm) =
                    tokio::task::spawn_blocking(move || runtime.hyperv_supervisor.status()).await
                else {
                    return;
                };
                if let Some(reason) = vm.stop_reason {
                    // Its tasks end with it, its box passes open nothing more, its Tor
                    // port closes, and its sender takes no more requests.
                    control.runtime.agent_tasks.vm_stopped();
                    control.runtime.guest_tor.vm_stopped();
                    control.runtime.composite_upstream.set_vm_sender_client(None);
                    let detail = format!("the Sealed VM ended: {}", vm.summary);
                    return control.fail(reason, detail);
                }
            }
        });
        self.work().vm_watch = Some(watch);
    }

    fn status(&self) -> StatusDocument {
        let tor = self.runtime.tor_manager.status().summary;
        let vm = self.runtime.hyperv_supervisor.status();
        let model = self.runtime.managed_llama.status().summary;
        let release = self.app.package_info().version.to_string();
        // The Sealed VM keeps its last startup check, however it was started.
        let check = vm.last_check.map(|check| Check {
            at: check.at.trunc_subsecs(0),
            detail: if check.passed {
                "the Sealed VM's sender gave its greeting on port 8020".to_string()
            } else {
                "the Sealed VM's sender didn't give its greeting on port 8020 within two minutes"
                    .to_string()
            },
            passed: check.passed,
        });
        let work = self.work();
        let phase = *self.phase.borrow();
        let mut lines = vec![match phase {
            Phase::Running => {
                "Running: Tor is up, and the Sealed VM is up with its sender ready.".to_string()
            }
            Phase::Ready => {
                "Ready: the startup check passed and everything has stopped again.".to_string()
            }
            Phase::Paused => "Paused: nothing starts by itself until Start.".to_string(),
            Phase::Preparing(_) => {
                "Starting: ending the local model, checking the parts, then starting Tor and the Sealed VM, which waits for its sender to answer.".to_string()
            }
            Phase::Stopping(_) => {
                "Stopping: the local model, the Sealed VM and Tor, in that order.".to_string()
            }
            Phase::NeedsAttention(reason) => format!(
                "Needs attention: {} Everything has stopped, and nothing is tried again until Start.",
                reason.title()
            ),
        }];
        lines.extend(work.problem.clone());
        if let Some(check) = &check {
            let result = if check.passed { "passed" } else { "failed" };
            lines.push(format!("Last check {result}: {}", check.detail));
        }
        lines.push(format!("tor: {tor}"));
        lines.push(format!("Sealed VM: {}", vm.summary));
        lines.push(format!("local model: {model}"));
        lines.push(match self.runtime.door() {
            DoorStateDto::Open { port } => format!("door: listening on 127.0.0.1:{port}"),
            DoorStateDto::Closed => "door: not listening".to_string(),
            DoorStateDto::Refused { .. } => {
                format!("door: could not listen on 127.0.0.1:{}", self.runtime.door_port())
            }
        });
        lines.push(format!("release {release}"));
        StatusDocument {
            check,
            detail: lines.join("\n"),
            next_action: phase.next_action(),
            reason: phase.reason(),
            release,
            state: phase.state(),
            status: phase.status(),
            version: cloak_core::control::VERSION,
        }
    }

    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `checks` on a thread of its own, since each part is read whole. Checks that
/// can't finish fail, so nothing starts.
async fn checked(runtime: &Arc<CloakRuntime>) -> Vec<(Finding, Option<Failure>)> {
    let runtime = Arc::clone(runtime);
    tokio::task::spawn_blocking(move || checks(&runtime))
        .await
        .unwrap_or_else(|error| {
            let detail = format!("the checks didn't finish: {error}");
            let finding = Finding {
                detail: detail.clone(),
                name: "parts".to_string(),
                passed: false,
            };
            vec![(finding, Some((Reason::PartMissing, detail)))]
        })
}

/// The checks made before anything starts, in order: this PC, then each part
/// Cloak starts against its pin, as the Mac's `Checks.run` checks every pinned
/// part (`Checks.swift:58`), each with the failure it gives. `cloak doctor`
/// shows them all.
fn checks(runtime: &CloakRuntime) -> Vec<(Finding, Option<Failure>)> {
    #[cfg(windows)]
    {
        let preflight = runtime.hyperv_supervisor.preflight();
        let pc_passed = preflight.supported_os && preflight.vm_platform_enabled;
        let pc_detail = if !preflight.supported_os {
            format!(
                "{}: Cloak needs Windows 10 build 19041 or later",
                preflight.os_version
            )
        } else if !preflight.vm_platform_enabled {
            format!("{}: Virtual Machine Platform is off", preflight.os_version)
        } else {
            format!("{}: Virtual Machine Platform is on", preflight.os_version)
        };
        let pc = (
            Finding {
                detail: pc_detail.clone(),
                name: "PC".to_string(),
                passed: pc_passed,
            },
            (!pc_passed).then_some((Reason::UnsupportedHardware, pc_detail)),
        );
        // Each where the start that runs it finds it.
        let guest = HyperVGuestConfig::for_data_dir(&runtime.data_dir);
        let parts = [
            (pins::TOR, runtime.tor_manager.resolve_binary()),
            (pins::KERNEL, Some(guest.kernel_path)),
            (pins::INITRD, Some(guest.initrd_path)),
            (pins::NEAR, locate_near_sidecar()),
            (pins::SENDER, locate_sender_sidecar()),
            (pins::WORKER, locate_llama_server()),
        ];
        let parts = parts
            .into_iter()
            .map(|(part, program)| pins::finding(pins::PINS, part, program.as_deref()));
        std::iter::once(pc).chain(parts).collect()
    }
    #[cfg(target_os = "linux")]
    {
        let os_label = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                    .map(|v| v.trim_matches('"').to_string())
            })
            .unwrap_or_else(|| format!("Linux ({})", std::env::consts::ARCH));
        let kvm_note = if std::path::Path::new("/dev/kvm").exists() {
            "/dev/kvm present"
        } else {
            "/dev/kvm unavailable (Firecracker Sealed VM requires KVM)"
        };
        let sandbox_caps = cloak_core::linux_sandbox::probe_linux_sandbox_capabilities();
        let pc_detail = format!(
            "{os_label} ({}): {kvm_note}; {}",
            std::env::consts::ARCH,
            sandbox_caps.summary
        );
        let pc = (
            Finding {
                detail: pc_detail,
                name: "PC".to_string(),
                passed: true,
            },
            None,
        );
        let mut parts: Vec<(pins::Part, Option<std::path::PathBuf>)> = vec![
            (pins::TOR, runtime.tor_manager.resolve_binary()),
            (pins::NEAR, locate_near_sidecar()),
            (pins::SENDER, locate_sender_sidecar()),
            (pins::WORKER, locate_llama_server()),
        ];
        // Include guest kernel/initrd findings only when this Linux bundle pinned them.
        let guest = HyperVGuestConfig::for_data_dir(&runtime.data_dir);
        if pins::PINS.iter().any(|p| p.folder == "guest") {
            parts.push((pins::KERNEL, Some(guest.kernel_path)));
            parts.push((pins::INITRD, Some(guest.initrd_path)));
        }
        let parts = parts
            .into_iter()
            .map(|(part, program)| pins::finding(pins::PINS, part, program.as_deref()));
        std::iter::once(pc).chain(parts).collect()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let pc = (
            Finding {
                detail: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
                name: "PC".to_string(),
                passed: true,
            },
            None,
        );
        let guest = HyperVGuestConfig::for_data_dir(&runtime.data_dir);
        let parts = [
            (pins::TOR, runtime.tor_manager.resolve_binary()),
            (pins::KERNEL, Some(guest.kernel_path)),
            (pins::INITRD, Some(guest.initrd_path)),
            (pins::NEAR, locate_near_sidecar()),
            (pins::SENDER, locate_sender_sidecar()),
            (pins::WORKER, locate_llama_server()),
        ];
        let parts = parts
            .into_iter()
            .map(|(part, program)| pins::finding(pins::PINS, part, program.as_deref()));
        std::iter::once(pc).chain(parts).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The phase table, as the Mac's `phaseTransitionsAndRefusals` checks it,
    /// with the window's own buttons.
    #[test]
    fn phase_transitions_and_refusals() {
        let attention = Phase::NeedsAttention(Reason::TorStopped);
        let preparing = Some(Phase::Preparing(Goal::Run));
        assert_eq!(Phase::Paused.after(Event::Start), preparing);
        assert_eq!(Phase::Paused.after(Event::Resume), preparing);
        let checking = Some(Phase::Preparing(Goal::Verify));
        assert_eq!(Phase::Paused.after(Event::Verify), checking);
        // Stopping refuses a start; verify while running and resume while ready are refused.
        let stopping = Phase::Stopping(Destination::Paused);
        assert_eq!(stopping.after(Event::Start), None);
        assert_eq!(stopping.refusal(Event::Start), Refusal::Busy);
        assert_eq!(Phase::Running.after(Event::Verify), None);
        assert_eq!(Phase::Ready.after(Event::Resume), None);
        assert_eq!(Phase::Ready.refusal(Event::Resume), Refusal::NotPaused);
        // A part that stops during a run stops everything; once stopping, or with no run, the
        // failure is dropped.
        let failing = Phase::Stopping(Destination::NeedsAttention(Reason::TorStopped));
        let tor_stopped = Event::Failed(Reason::TorStopped);
        assert_eq!(Phase::Running.after(tor_stopped), Some(failing));
        assert_eq!(failing.after(Event::Stopped), Some(attention));
        let guest_failed = Event::Failed(Reason::GuestFailed);
        let checked = Phase::Stopping(Destination::Ready);
        assert_eq!(checked.after(guest_failed), None);
        assert_eq!(Phase::Paused.after(guest_failed), None);
        // The window's buttons: both parts up is a run, and anything less is paused.
        for phase in [Phase::Paused, Phase::Ready, attention] {
            assert_eq!(phase.after(Event::BothUp), Some(Phase::Running));
        }
        for phase in [Phase::Ready, Phase::Running, attention] {
            assert_eq!(phase.after(Event::NotBothUp), Some(Phase::Paused));
        }
        // Nothing the window does moves a start or a shutdown under way.
        for phase in [Phase::Preparing(Goal::Run), checked] {
            assert_eq!(phase.after(Event::BothUp), None);
            assert_eq!(phase.after(Event::NotBothUp), None);
        }
    }

    #[test]
    fn overlapping_presses_on_same_part_are_refused_while_other_part_stays_free() {
        let locks = PartPressLocks::default();
        let tor_guard = locks.try_lock(Part::Tor);
        assert!(tor_guard.is_some());
        // A second overlapping Tor press is immediately rejected as busy.
        assert!(locks.try_lock(Part::Tor).is_none());
        // Sealed VM remains independently lockable while Tor is held.
        let vm_guard = locks.try_lock(Part::SealedVm);
        assert!(vm_guard.is_some());
        assert!(locks.try_lock(Part::SealedVm).is_none());
        drop(tor_guard);
        assert!(locks.try_lock(Part::Tor).is_some());
        drop(vm_guard);
        assert!(locks.try_lock(Part::SealedVm).is_some());
    }
}
