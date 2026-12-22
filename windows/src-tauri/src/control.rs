//! The running app's side of `cloak`: one phase for Tor and the Sealed VM together,
//! moved by `cloak`'s commands, the window's buttons, and background watches.

use std::{sync::{Arc, Mutex, MutexGuard, PoisonError}, time::Duration};
use chrono::SubsecRound;
use cloak_core::{HyperVGuestConfig, control::{Check, Command, Finding, NextAction, Reason, Refusal, Response, State, Status, StatusDocument}};
use cloak_door::{locate_llama_server, locate_near_sidecar, locate_sender_sidecar};
use tauri::{AppHandle, Emitter, Manager, async_runtime::JoinHandle};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::{RwLock, watch};
use crate::contract::{DoorStateDto, Phase3RuntimeStatusDto};
use crate::pins::{self, Failure};
use crate::{AppError, CloakRuntime, run_tor, run_vm, session_log, stop_managed_llama, sync_tray_and_emit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)] enum Phase { Paused, Preparing(Goal), Running, Ready, Stopping(Destination), NeedsAttention(Reason) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] enum Goal { Run, Verify }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] enum Destination { Paused, Ready, NeedsAttention(Reason) }
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)] enum Event { Start, Resume, Verify, Pause, Stop, Prepared, Failed(Reason), Stopped, BothUp, NotBothUp }

impl Phase {
    fn after(self, event: Event) -> Option<Self> {
        Some(match (self, event) {
            (Self::Paused | Self::Ready | Self::NeedsAttention(_), Event::Start) | (Self::Paused, Event::Resume) => Self::Preparing(Goal::Run),
            (Self::Paused | Self::Ready | Self::NeedsAttention(_), Event::Verify) => Self::Preparing(Goal::Verify),
            (Self::Preparing(_), Event::Start) | (Self::Preparing(Goal::Run), Event::Resume) => Self::Preparing(Goal::Run),
            (Self::Preparing(Goal::Verify), Event::Verify) | (Self::Running, Event::Start | Event::Resume) => self,
            (Self::Preparing(Goal::Run), Event::Prepared) => Self::Running,
            (Self::Preparing(Goal::Verify), Event::Prepared) => Self::Stopping(Destination::Ready),
            (Self::Preparing(_) | Self::Running, Event::Failed(r)) => Self::Stopping(Destination::NeedsAttention(r)),
            (Self::Preparing(_) | Self::Running, Event::Pause) => Self::Stopping(Destination::Paused),
            (Self::Preparing(_) | Self::Running, Event::Stop) => Self::Stopping(Destination::Ready),
            (Self::Ready | Self::NeedsAttention(_), Event::Pause) => Self::Paused,
            (Self::Paused, Event::Pause | Event::Stop) | (Self::Ready | Self::NeedsAttention(_), Event::Stop) => self,
            (Self::Stopping(Destination::Paused), Event::Stopped) => Self::Paused,
            (Self::Stopping(Destination::Ready), Event::Stopped) => Self::Ready,
            (Self::Stopping(Destination::NeedsAttention(r)), Event::Stopped) => Self::NeedsAttention(r),
            (Self::Paused | Self::Ready | Self::NeedsAttention(_), Event::BothUp) => Self::Running,
            (Self::Ready | Self::Running | Self::NeedsAttention(_), Event::NotBothUp) => Self::Paused,
            _ => return None,
        })
    }
    fn refusal(self, event: Event) -> Refusal { if event == Event::Resume && !matches!(self, Self::Stopping(_)) { Refusal::NotPaused } else { Refusal::Busy } }
    fn is_settled(self) -> bool { !matches!(self, Self::Preparing(_) | Self::Stopping(_)) }
    fn state(self) -> State {
        match self { Self::Paused => State::Paused, Self::Preparing(_) => State::Preparing, Self::Running => State::Running, Self::Ready => State::Ready, Self::Stopping(_) => State::Stopping, Self::NeedsAttention(_) => State::NeedsAttention }
    }
    fn status(self) -> Status {
        match self {
            Self::Paused | Self::Stopping(Destination::Paused | Destination::Ready) => Status::Paused,
            Self::Preparing(_) => Status::Checking, Self::Running => Status::Running, Self::Ready => Status::Ready,
            Self::NeedsAttention(Reason::UnsupportedHardware) | Self::Stopping(Destination::NeedsAttention(Reason::UnsupportedHardware)) => Status::UnsupportedHardware,
            Self::NeedsAttention(_) | Self::Stopping(Destination::NeedsAttention(_)) => Status::Failed,
        }
    }
    fn reason(self) -> Option<Reason> { match self { Self::NeedsAttention(r) | Self::Stopping(Destination::NeedsAttention(r)) => Some(r), _ => None } }
    fn next_action(self) -> NextAction {
        match self { Self::Paused | Self::Ready => NextAction::Start, Self::Preparing(_) | Self::Stopping(_) => NextAction::Wait, Self::Running => NextAction::Pause, Self::NeedsAttention(Reason::UnsupportedHardware) => NextAction::None, Self::NeedsAttention(_) => NextAction::Start }
    }
}

#[derive(Default)] struct PartPressLocks { tor: tokio::sync::Mutex<()>, vm: tokio::sync::Mutex<()> }
impl PartPressLocks {
    fn try_lock(&self, part: Part) -> Option<tokio::sync::MutexGuard<'_, ()>> { match part { Part::Tor => self.tor.try_lock().ok(), Part::SealedVm => self.vm.try_lock().ok() } }
}
pub struct Control { app: AppHandle, runtime: Arc<CloakRuntime>, phase: watch::Sender<Phase>, work: Mutex<Work>, parts: RwLock<()>, part_locks: PartPressLocks }
#[derive(Default)] struct Work { problem: Option<String>, preparation: Option<JoinHandle<()>>, tor_watch: Option<JoinHandle<()>>, vm_watch: Option<JoinHandle<()>> }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Part { Tor, SealedVm }

pub fn start(app: &AppHandle, runtime: Arc<CloakRuntime>) {
    let control = Arc::new(Control { app: app.clone(), runtime, phase: watch::Sender::new(Phase::Paused), work: Mutex::default(), parts: RwLock::default(), part_locks: PartPressLocks::default() });
    app.manage(Arc::clone(&control));
    tauri::async_runtime::spawn(Arc::clone(&control).keep_door());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let err = cloak_core::control::serve(move |cmd| Arc::clone(&control).answer(cmd)).await;
        session_log::note("control", format!("cannot serve the control channel: {err}"));
        app.dialog().message("Quit Cloak, then open it again.").title("Cloak can't open.").kind(MessageDialogKind::Error).show(move |_| app.exit(1));
    });
}

impl Control {
    async fn answer(self: Arc<Self>, command: Command) -> Response {
        let event = match command {
            Command::Status => return Response::new(None, self.status(), None),
            Command::Doctor => return Response::new(None, self.status(), Some(checked(&self.runtime).await.into_iter().map(|(f, _)| f).collect())),
            Command::Start => Event::Start, Command::Resume => Event::Resume, Command::Pause => Event::Pause, Command::Stop => Event::Stop, Command::Verify => Event::Verify,
        };
        if let Some(refusal) = self.send(event) { return Response::new(Some(refusal), self.status(), None); }
        self.settled().await;
        Response::new(None, self.status(), None)
    }
    async fn settled(&self) { let _ = self.phase.subscribe().wait_for(|p| p.is_settled()).await; }
    async fn keep_door(self: Arc<Self>) {
        let mut phase = self.phase.subscribe();
        loop {
            let now = *phase.borrow_and_update();
            let wanted = !matches!(now, Phase::Stopping(_)) && (now == Phase::Running || self.runtime.door_opens_without_vm());
            if self.runtime.turn_door(wanted).await { sync_tray_and_emit(&self.app, &self.runtime.snapshot()); }
            tokio::select! { moved = phase.changed() => if moved.is_err() { return; }, () = self.runtime.door_nudge.notified() => {} }
        }
    }
    fn send(self: &Arc<Self>, event: Event) -> Option<Refusal> {
        let cfg = self.runtime.door_state.config();
        if matches!(event, Event::Start | Event::Resume | Event::Verify) && !cfg.effective_security_profile().allows_any_cloud() {
            session_log::note("control", format!("refused {event:?}: network access disabled by security profile or offline session"));
            return Some(Refusal::LocalOnly);
        }
        self.apply(event, None)
    }
    fn fail(self: &Arc<Self>, reason: Reason, detail: String) { self.apply(Event::Failed(reason), Some(detail)); }
    fn apply(self: &Arc<Self>, event: Event, problem: Option<String>) -> Option<Refusal> {
        let mut work = self.work();
        let previous = *self.phase.borrow();
        let Some(next) = previous.after(event) else { return Some(previous.refusal(event)); };
        self.phase.send_replace(next);
        let mut line = format!("{previous:?} --{event:?}--> {next:?}");
        if let Some(p) = &problem { line = format!("{line}: {p}"); }
        session_log::note("control", line);
        match (previous, next) {
            (Phase::Preparing(_), Phase::Preparing(_)) | (Phase::Stopping(_), Phase::Stopping(_)) => {}
            (_, Phase::Preparing(_)) => { work.problem = None; work.preparation = Some(tauri::async_runtime::spawn(Arc::clone(self).prepare())); }
            (_, Phase::Stopping(_)) => { tauri::async_runtime::spawn(Arc::clone(self).shut_down(work.preparation.take())); }
            (_, Phase::Running) => work.problem = None,
            _ => {}
        }
        if problem.is_some() { work.problem = problem; }
        None
    }
    fn preparing(&self) -> bool { matches!(*self.phase.borrow(), Phase::Preparing(_)) }
    fn abort_watches(&self) {
        let watches = { let mut w = self.work(); [w.tor_watch.take(), w.vm_watch.take()] };
        for w in watches.into_iter().flatten() { w.abort(); }
    }
    async fn stop_vm_and_tor(&self) { let _ = run_vm(&self.app, &self.runtime, false).await; let _ = run_tor(&self.app, &self.runtime, false).await; }

    async fn prepare(self: Arc<Self>) {
        let _parts = self.parts.write().await;
        let _ = stop_managed_llama(self.app.state()).await;
        if !self.preparing() { return; }
        #[cfg(target_os = "linux")]
        return self.fail(Reason::UnsupportedHardware, "The Sealed VM runtime is not yet available on Linux; Tor can still be started independently in Private Cloud.".into());
        #[cfg(not(target_os = "linux"))]
        {
        if let Some((reason, detail)) = checked(&self.runtime).await.into_iter().find_map(|(_, f)| f) { return self.fail(reason, detail); }
        if !self.preparing() { return; }
        if let Err(err) = run_tor(&self.app, &self.runtime, true).await { return self.fail(Reason::TorUnavailable, format!("cannot start Tor: {err}")); }
        self.watch_tor();
        if !self.preparing() { return; }
        if let Err(err) = run_vm(&self.app, &self.runtime, true).await {
            return self.fail(self.runtime.hyperv_supervisor.status().stop_reason.unwrap_or(Reason::GuestFailed), format!("cannot start the Sealed VM: {err}"));
        }
        self.watch_vm();
        self.apply(Event::Prepared, None);
        }
    }
    async fn shut_down(self: Arc<Self>, preparation: Option<JoinHandle<()>>) {
        if let Some(p) = preparation { let _ = p.await; }
        let _parts = self.parts.write().await;
        self.abort_watches();
        let _ = stop_managed_llama(self.app.state()).await;
        let rt = Arc::clone(&self.runtime);
        let _ = tokio::task::spawn_blocking(move || rt.rewording.stop()).await;
        self.stop_vm_and_tor().await;
        self.apply(Event::Stopped, None);
    }
    pub async fn mark_stopped_for_update(self: &Arc<Self>) {
        self.abort_watches();
        let _ = self.apply(Event::NotBothUp, None).or_else(|| self.apply(Event::Pause, None));
        self.settled().await;
        self.runtime.door_nudge.notify_one(); crate::emit_snapshot(&self.app, &self.runtime); let _ = self.app.emit(crate::EVENT_TOR_CHANGED, ());
    }
    pub async fn force_local_only(self: &Arc<Self>) {
        let _ = self.apply(Event::Pause, None);
        self.settled().await;
        let _parts = self.parts.write().await;
        self.abort_watches();
        {
            let mut work = self.work();
            if let Some(p) = work.preparation.take() { p.abort(); }
            work.problem = None;
            let prev = *self.phase.borrow();
            if prev != Phase::Paused {
                self.phase.send_replace(Phase::Paused);
                session_log::note("control", format!("{prev:?} --ForceLocalOnly--> Paused"));
            }
        }
        if let Some(active) = self.app.try_state::<crate::websites::ActiveImport>() { active.cancel_all(); }
        if let Some(od) = self.app.try_state::<crate::offline_data::OfflineData>() { od.cancel_all(); }
        self.stop_vm_and_tor().await;
        self.runtime.invalidate_sender_client().await;
        cloak_door::shutdown_near_helper();
        let _ = self.runtime.shred_kv_cache_internal();
        self.runtime.phone_companion.lock_mesh_on_emergency();
        self.runtime.phone_companion.shutdown();
        self.runtime.tacit.shutdown();
        cloak_core::visa::stop();
        cloak_core::stop_managed_blackthorn_bridge();
        let _ = self.runtime.project_agent.clear().await;
        crate::monerium::abort_pending_oauth();
        crate::pearl::cancel_active_playground(&self.runtime.data_dir);
        if let Some(sb) = self.app.try_state::<Arc<crate::secrets_broker::SecretsBrokerManager>>() {
            sb.on_profile_changed(false);
        }
        self.runtime.regents_account.clear_pending();
        crate::gnosis_vpn::teardown_for_posture_async(
            self.runtime.data_dir.clone(),
            "local_only",
        )
        .await;
        crate::stop_all_wallet_sessions(&self.app).await;
        self.runtime.door_nudge.notify_one();
        crate::emit_snapshot(&self.app, &self.runtime);
        let _ = self.app.emit(crate::EVENT_TOR_CHANGED, ());
    }
    pub async fn press(self: &Arc<Self>, part: Part, start: bool) -> Result<Phase3RuntimeStatusDto, AppError> {
        if start && self.runtime.door_state.config().offline_session_enforced {
            return Err(AppError::SecurityProfileBlocked("Starting Tor or the Sealed VM is disabled while Offline Session is enabled.".into()));
        }
        let busy = || AppError::InvalidInput(Refusal::Busy.title().to_string());
        let Ok(_parts) = self.parts.try_read() else { return Err(busy()); };
        let Some(_part_guard) = self.part_locks.try_lock(part) else { return Err(busy()); };
        if !self.phase.borrow().is_settled() { return Err(busy()); }
        let status = match part { Part::Tor => run_tor(&self.app, &self.runtime, start).await, Part::SealedVm => run_vm(&self.app, &self.runtime, start).await }?;
        if status.tor_state == "running" && status.vm_state == "running" {
            if self.apply(Event::BothUp, None).is_none() { self.watch_tor(); self.watch_vm(); }
        } else {
            if part == Part::Tor && start && status.tor_state == "running" { self.watch_tor(); }
            else if part == Part::Tor && !start && let Some(w) = self.work().tor_watch.take() { w.abort(); }
            if (self.apply(Event::NotBothUp, None).is_none() || (part == Part::SealedVm && !start)) && let Some(w) = self.work().vm_watch.take() { w.abort(); }
        }
        Ok(status)
    }
    fn watch_tor(self: &Arc<Self>) {
        let mut work = self.work();
        if work.tor_watch.as_ref().is_some_and(|w| !w.inner().is_finished()) { return; }
        let control = Arc::clone(self);
        work.tor_watch = Some(tauri::async_runtime::spawn(async move {
            let rt = Arc::clone(&control.runtime);
            let Ok(tor) = tokio::task::spawn_blocking(move || rt.tor_manager.wait_for_exit()).await else { return; };
            if let Some(reason) = tor.stop_reason {
                crate::emit_snapshot(&control.app, &control.runtime);
                let _ = control.app.emit(crate::EVENT_TOR_CHANGED, ());
                control.fail(reason, format!("tor ended: {}", tor.last_error.unwrap_or_default()));
            }
        }));
    }
    fn watch_vm(self: &Arc<Self>) {
        let mut work = self.work();
        if let Some(prev) = work.vm_watch.take() { prev.abort(); }
        let control = Arc::clone(self);
        work.vm_watch = Some(tauri::async_runtime::spawn(async move {
            let mut reads = tokio::time::interval(Duration::from_secs(2));
            reads.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                reads.tick().await;
                let rt = Arc::clone(&control.runtime);
                let Ok(vm) = tokio::task::spawn_blocking(move || rt.hyperv_supervisor.status()).await else { return; };
                if let Some(reason) = vm.stop_reason {
                    control.runtime.reset_vm_clients();
                    return control.fail(reason, format!("the Sealed VM ended: {}", vm.summary));
                }
            }
        }));
    }
    fn status(&self) -> StatusDocument {
        let (tor, vm, model) = (self.runtime.tor_manager.status().summary, self.runtime.hyperv_supervisor.status(), self.runtime.managed_llama.status().summary);
        let release = self.app.package_info().version.to_string();
        let check = vm.last_check.map(|c| Check {
            at: c.at.trunc_subsecs(0), passed: c.passed,
            detail: if c.passed { "the Sealed VM's sender gave its greeting on port 8020" } else { "the Sealed VM's sender didn't give its greeting on port 8020 within two minutes" }.into(),
        });
        let (work, phase) = (self.work(), *self.phase.borrow());
        let mut lines = vec![match phase {
            Phase::Running => "Running: Tor is up, and the Sealed VM is up with its sender ready.".into(),
            Phase::Ready => "Ready: the startup check passed and everything has stopped again.".into(),
            Phase::Paused => "Paused: nothing starts by itself until Start.".into(),
            Phase::Preparing(_) => "Starting: ending the local model, checking the parts, then starting Tor and the Sealed VM, which waits for its sender to answer.".into(),
            Phase::Stopping(_) => "Stopping: the local model, the Sealed VM and Tor, in that order.".into(),
            Phase::NeedsAttention(r) => format!("Needs attention: {} Everything has stopped, and nothing is tried again until Start.", r.title()),
        }];
        lines.extend(work.problem.clone());
        if let Some(c) = &check { lines.push(format!("Last check {}: {}", if c.passed { "passed" } else { "failed" }, c.detail)); }
        let door_line = match self.runtime.door() {
            DoorStateDto::Open { port } => format!("Cloak Incognito: listening on 127.0.0.1:{port}"),
            DoorStateDto::Closed => "Cloak Incognito: not listening".into(),
            DoorStateDto::Refused { .. } => format!("Cloak Incognito: could not listen on 127.0.0.1:{}", self.runtime.door_port()),
        };
        lines.extend([format!("tor: {tor}"), format!("Sealed VM: {}", vm.summary), format!("local model: {model}"), door_line, format!("release {release}")]);
        StatusDocument { check, detail: lines.join("\n"), next_action: phase.next_action(), reason: phase.reason(), release, state: phase.state(), status: phase.status(), version: cloak_core::control::VERSION }
    }
    fn work(&self) -> MutexGuard<'_, Work> { self.work.lock().unwrap_or_else(PoisonError::into_inner) }
}

async fn checked(runtime: &Arc<CloakRuntime>) -> Vec<(Finding, Option<Failure>)> {
    let rt = Arc::clone(runtime);
    tokio::task::spawn_blocking(move || checks(&rt)).await.unwrap_or_else(|e| {
        let detail = format!("the checks didn't finish: {e}");
        vec![(Finding { detail: detail.clone(), name: "parts".into(), passed: false }, Some((Reason::PartMissing, detail)))]
    })
}
fn checks(runtime: &CloakRuntime) -> Vec<(Finding, Option<Failure>)> {
    #[cfg(windows)] let pc = {
        let p = runtime.hyperv_supervisor.preflight();
        let passed = p.supported_os && p.vm_platform_enabled;
        let detail = if !p.supported_os { format!("{}: Cloak needs Windows 10 build 19041 or later", p.os_version) }
            else if !p.vm_platform_enabled { format!("{}: Virtual Machine Platform is off", p.os_version) } else { format!("{}: Virtual Machine Platform is on", p.os_version) };
        (Finding { detail: detail.clone(), name: "PC".into(), passed }, (!passed).then_some((Reason::UnsupportedHardware, detail)))
    };
    #[cfg(target_os = "linux")] let pc = {
        let os_label = std::fs::read_to_string("/etc/os-release").ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string())).unwrap_or_else(|| format!("Linux ({})", std::env::consts::ARCH));
        let kvm = if !std::path::Path::new("/dev/kvm").exists() {
            "/dev/kvm unavailable (Firecracker Sealed VM requires KVM)"
        } else {
            match std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm") {
                Ok(_) => "/dev/kvm accessible (read/write)",
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "/dev/kvm present but inaccessible (run: sudo usermod -aG kvm \"$USER\" and re-login)",
                Err(_) => "/dev/kvm present (probe error)",
            }
        };
        (Finding { detail: format!("{os_label} ({}): {kvm}; {}", std::env::consts::ARCH, cloak_core::linux_sandbox::probe_linux_sandbox_capabilities().summary), name: "PC".into(), passed: true }, None)
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let pc = (Finding { detail: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH), name: "PC".into(), passed: true }, None);

    let guest = HyperVGuestConfig::for_data_dir(&runtime.data_dir);
    let mut parts: Vec<(pins::Part, Option<std::path::PathBuf>)> = vec![
        (pins::TOR, runtime.tor_manager.resolve_binary()), (pins::NEAR, locate_near_sidecar()),
        (pins::SENDER, locate_sender_sidecar()), (pins::WORKER, locate_llama_server()),
    ];
    #[cfg(target_os = "linux")]
    if pins::PINS.iter().any(|p| p.folder == "guest") { parts.extend([(pins::KERNEL, Some(guest.kernel_path)), (pins::INITRD, Some(guest.initrd_path))]); }
    #[cfg(not(target_os = "linux"))]
    parts.splice(1..1, [(pins::KERNEL, Some(guest.kernel_path)), (pins::INITRD, Some(guest.initrd_path))]);
    std::iter::once(pc).chain(parts.into_iter().map(|(part, prog)| pins::finding(pins::PINS, part, prog.as_deref()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase_transitions_refusals_and_part_press_locks() {
        let (attn, stop, fail, chk) = (Phase::NeedsAttention(Reason::TorStopped), Phase::Stopping(Destination::Paused), Phase::Stopping(Destination::NeedsAttention(Reason::TorStopped)), Phase::Stopping(Destination::Ready));
        for (from, ev, to) in [
            (Phase::Paused, Event::Start, Some(Phase::Preparing(Goal::Run))), (Phase::Paused, Event::Resume, Some(Phase::Preparing(Goal::Run))),
            (Phase::Paused, Event::Verify, Some(Phase::Preparing(Goal::Verify))), (stop, Event::Start, None), (Phase::Running, Event::Verify, None),
            (Phase::Ready, Event::Resume, None), (Phase::Running, Event::Failed(Reason::TorStopped), Some(fail)), (fail, Event::Stopped, Some(attn)),
            (chk, Event::Failed(Reason::GuestFailed), None), (Phase::Paused, Event::Failed(Reason::GuestFailed), None),
        ] { assert_eq!(from.after(ev), to); }
        assert_eq!((stop.refusal(Event::Start), Phase::Ready.refusal(Event::Resume)), (Refusal::Busy, Refusal::NotPaused));
        for p in [Phase::Paused, Phase::Ready, attn] { assert_eq!(p.after(Event::BothUp), Some(Phase::Running)); }
        for p in [Phase::Ready, Phase::Running, attn] { assert_eq!(p.after(Event::NotBothUp), Some(Phase::Paused)); }
        for p in [Phase::Preparing(Goal::Run), chk] { assert_eq!((p.after(Event::BothUp), p.after(Event::NotBothUp)), (None, None)); }
        let locks = PartPressLocks::default();
        let (tor, vm) = (locks.try_lock(Part::Tor), locks.try_lock(Part::SealedVm));
        assert!(tor.is_some() && locks.try_lock(Part::Tor).is_none() && vm.is_some() && locks.try_lock(Part::SealedVm).is_none());
        drop((tor, vm));
        assert!(locks.try_lock(Part::Tor).is_some() && locks.try_lock(Part::SealedVm).is_some());
    }
}
