//! The running app's side of `cloak` (plan row 120), as the Mac's `Phase` and
//! `Supervisor.handle` are: one phase for Tor and the Sealed VM together, moved
//! by `cloak`'s commands and by the work itself, and each command answered once
//! the phase has settled. The channel itself is `cloak_core::control`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{SubsecRound, Utc};
use cloak_core::control::{
    Check, Command, Finding, NextAction, Reason, Refusal, Response, State, Status, StatusDocument,
};
use cloak_core::{HyperVGuestConfig, TorState, VmState, locate_tor_binary};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::watch;

use crate::{
    CloakRuntime, run_tor, session_log, start_zkapi_vm, stop_managed_llama, stop_zkapi_vm,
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

/// Tor and the Sealed VM as one, for `cloak`. Only `apply` moves the phase,
/// under the `work` lock.
struct Control {
    app: AppHandle,
    runtime: Arc<CloakRuntime>,
    phase: watch::Sender<Phase>,
    work: Mutex<Work>,
}

#[derive(Default)]
struct Work {
    /// Why the last start or run failed, until the next start.
    problem: Option<String>,
    /// The last startup check since the app opened.
    check: Option<Check>,
    /// The start under way, which the shutdown waits for.
    preparation: Option<JoinHandle<()>>,
}

/// A check that failed: why, and the technical detail.
type Failure = (Reason, String);

/// Serves `cloak` for as long as the app runs. Without its control channel
/// Cloak can't open, as on the Mac.
pub fn start(app: &AppHandle, runtime: Arc<CloakRuntime>) {
    let control = Arc::new(Control {
        app: app.clone(),
        runtime,
        phase: watch::Sender::new(Phase::Paused),
        work: Mutex::default(),
    });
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
        self.observe().await;
        let event = match command {
            Command::Status => return Response::new(None, self.status(), None),
            Command::Doctor => {
                let findings = checks(&self.runtime)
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

    /// Brings the phase in line with Tor and the Sealed VM, which can stop, or
    /// be started in the window, without `cloak`. When a part has stopped,
    /// everything else stops before the command is applied, so it meets
    /// Needs attention, as on the Mac, whose watch would have seen it already.
    async fn observe(self: &Arc<Self>) {
        let tor = self.runtime.tor_manager.status();
        let vm = self.runtime.hyperv_supervisor.status();
        let phase = *self.phase.borrow();
        if phase == Phase::Running && tor.state != TorState::Bootstrapped {
            let detail = format!("Tor is no longer up: {}", tor.summary);
            self.fail(Reason::TorStopped, detail);
            self.settled().await;
        } else if phase == Phase::Running && vm.state != VmState::Running {
            let detail = format!("the Sealed VM is no longer up: {}", vm.summary);
            self.fail(Reason::GuestFailed, detail);
            self.settled().await;
        } else if tor.state == TorState::Bootstrapped && vm.state == VmState::Running {
            let mut work = self.work();
            let previous = *self.phase.borrow();
            if previous.is_settled() && previous != Phase::Running {
                work.problem = None;
                self.phase.send_replace(Phase::Running);
                let line = format!("{previous:?} --> Running: Tor and the Sealed VM are up");
                session_log::note("control", line);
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
    /// VM, each once the one before it is up. The Sealed VM is up once its
    /// sender answers, which is the startup check. Ends in `prepared` or the
    /// first failure; once the phase has moved on, it starts nothing more.
    async fn prepare(self: Arc<Self>) {
        let _ = stop_managed_llama(self.app.clone(), self.app.state()).await;
        if !self.preparing() {
            return;
        }
        if let Some((reason, detail)) = checks(&self.runtime)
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
        if !self.preparing() {
            return;
        }
        let check = match start_zkapi_vm(self.app.state()).await {
            Ok(status) => Check {
                at: Utc::now().trunc_subsecs(0),
                detail: status.vm_summary,
                passed: true,
            },
            Err(error) => Check {
                at: Utc::now().trunc_subsecs(0),
                detail: format!("cannot start the Sealed VM: {error}"),
                passed: false,
            },
        };
        self.work().check = Some(check.clone());
        if !check.passed {
            return self.fail(Reason::GuestFailed, check.detail);
        }
        self.apply(Event::Prepared, None);
    }

    /// The one shutdown: waits for the start under way, then stops the local
    /// model, the Sealed VM and Tor, in that order.
    async fn shut_down(self: Arc<Self>, preparation: Option<JoinHandle<()>>) {
        if let Some(preparation) = preparation {
            let _ = preparation.await;
        }
        let _ = stop_managed_llama(self.app.clone(), self.app.state()).await;
        let _ = stop_zkapi_vm(self.app.state()).await;
        let _ = run_tor(&self.app, &self.runtime, false).await;
        self.apply(Event::Stopped, None);
    }

    fn status(&self) -> StatusDocument {
        let tor = self.runtime.tor_manager.status().summary;
        let vm = self.runtime.hyperv_supervisor.status().summary;
        let model = self.runtime.managed_llama.status().summary;
        let release = self.app.package_info().version.to_string();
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
        if let Some(check) = &work.check {
            let result = if check.passed { "passed" } else { "failed" };
            lines.push(format!("Last check {result}: {}", check.detail));
        }
        lines.push(format!("tor: {tor}"));
        lines.push(format!("Sealed VM: {vm}"));
        lines.push(format!("local model: {model}"));
        lines.push(if self.runtime.door_running() {
            format!("door: listening on 127.0.0.1:{}", self.runtime.door_port())
        } else {
            "door: not listening".to_string()
        });
        lines.push(format!("release {release}"));
        StatusDocument {
            check: work.check.clone(),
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

/// The checks made before anything starts, in order: this PC, then each part
/// a start needs, each with the failure it gives. `cloak doctor` shows them all.
fn checks(runtime: &CloakRuntime) -> Vec<(Finding, Option<Failure>)> {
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
    let guest = HyperVGuestConfig::for_data_dir(&runtime.data_dir);
    vec![
        (
            Finding {
                detail: pc_detail.clone(),
                name: "PC".to_string(),
                passed: pc_passed,
            },
            (!pc_passed).then_some((Reason::UnsupportedHardware, pc_detail)),
        ),
        part(
            "tor",
            locate_tor_binary().ok_or_else(|| "tor.exe is missing".to_string()),
        ),
        part("kernel", file(guest.kernel_path)),
        part("initrd", file(guest.initrd_path)),
    ]
}

fn file(path: PathBuf) -> Result<PathBuf, String> {
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("{} is missing", path.display()))
    }
}

/// A part found where it is looked for, or what is missing.
fn part(name: &str, found: Result<PathBuf, String>) -> (Finding, Option<Failure>) {
    let (passed, detail) = match found {
        Ok(path) => (true, path.display().to_string()),
        Err(missing) => (false, missing),
    };
    let failure = (!passed).then(|| (Reason::PartMissing, format!("{name}: {detail}")));
    let finding = Finding {
        detail,
        name: name.to_string(),
        passed,
    };
    (finding, failure)
}
