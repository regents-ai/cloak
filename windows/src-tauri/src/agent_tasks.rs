//! Sealed VM guest relays: agent tasks (`AgentTasks` + guest door on vsock) and
//! the Sealed VM's Tor relay port (`GuestTor`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use cloak_core::{AgentStep, HyperVError, PiEvent, RunnerExit, RunnerRequest, RunnerStop, TaskEnd, TaskLines, VmState};
use cloak_door::{GuestDoor, GuestLine};
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::Channel;
use uuid::Uuid;

use super::{AppError, CloakRuntime, session_log};
use crate::contract::DoorRoute;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> { mutex.lock().unwrap_or_else(PoisonError::into_inner) }

#[derive(Default)]
pub struct GuestTor { port: Mutex<Option<(String, Arc<AtomicBool>)>> }

impl GuestTor {
    pub fn vm_started(&self, runtime: &CloakRuntime, vm: &str) {
        if lock(&self.port).as_ref().is_some_and(|(open_for, _)| open_for == vm) { return; }
        self.vm_stopped();
        let listening = Arc::new(AtomicBool::new(true));
        match listen_tor(runtime, Arc::clone(&listening)) {
            Ok(()) => *lock(&self.port) = Some((vm.to_string(), listening)),
            Err(e) => session_log::note("tor", format!("could not open the Sealed VM's Tor port: {e:?}")),
        }
    }
    pub fn vm_stopped(&self) {
        if let Some((_, listening)) = lock(&self.port).take() { listening.store(false, Ordering::SeqCst); }
    }
}

#[cfg(windows)]
fn listen_tor(runtime: &CloakRuntime, listening: Arc<AtomicBool>) -> Result<(), HyperVError> {
    let (relay, tor) = (cloak_core::TorRelay::new(|line| session_log::note("tor", line)), Arc::clone(&runtime.tor_manager));
    runtime.hyperv_supervisor.accept_vsock_port(cloak_core::VSOCK_PORT_TOR, listening, move |socket| {
        let tor = Arc::clone(&tor);
        relay.serve(socket, move || tor.socks_addr());
    })
}
#[cfg(not(windows))]
fn listen_tor(_runtime: &CloakRuntime, _listening: Arc<AtomicBool>) -> Result<(), HyperVError> { Err(HyperVError::NotRunning) }

#[derive(Default)]
pub struct AgentTasks {
    running: Mutex<HashMap<Uuid, Arc<Halt>>>,
    ran: Mutex<HashSet<Uuid>>,
    door: Mutex<Option<OpenDoor>>,
}
struct OpenDoor { vm: String, door: GuestDoor, listening: Arc<AtomicBool> }

impl AgentTasks {
    pub fn vm_started(&self, runtime: &CloakRuntime, vm: &str) {
        if lock(&self.door).as_ref().is_some_and(|open| open.vm == vm) { return; }
        self.vm_stopped();
        lock(&self.ran).clear();
        let (door, listening) = (GuestDoor::open(runtime.door_state.clone()), Arc::new(AtomicBool::new(true)));
        match listen_door(runtime, door.line(), Arc::clone(&listening)) {
            Ok(()) => *lock(&self.door) = Some(OpenDoor { vm: vm.to_string(), door, listening }),
            Err(e) => { session_log::note("agent", format!("could not open the guest door: {e}")); door.close(); }
        }
    }
    pub fn vm_stopped(&self) {
        for halt in lock(&self.running).values() { halt.end(Why::Cloak); }
        if let Some(open) = lock(&self.door).take() {
            open.listening.store(false, Ordering::SeqCst);
            open.door.close();
        }
    }
}

#[cfg(windows)]
fn listen_door(runtime: &CloakRuntime, line: GuestLine, listening: Arc<AtomicBool>) -> Result<(), HyperVError> {
    runtime.hyperv_supervisor.accept_vsock_port(cloak_core::VSOCK_PORT_DOOR, listening, move |socket| {
        let (Ok(writer), Ok(peer)) = (socket.try_clone(), socket.try_clone()) else { return; };
        line.serve(socket, writer, move || { let _ = peer.shutdown(std::net::Shutdown::Both); });
    })
}
#[cfg(not(windows))]
fn listen_door(_runtime: &CloakRuntime, _line: GuestLine, _listening: Arc<AtomicBool>) -> Result<(), HyperVError> { Err(HyperVError::NotRunning) }

#[derive(Default)]
struct Halt(Mutex<Ending>);
#[derive(Default)]
struct Ending { why: Option<Why>, hang_up: Option<Box<dyn FnOnce() + Send>> }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why { Owner, Cloak }

impl Halt {
    fn end(&self, why: Why) {
        let mut ending = lock(&self.0);
        ending.why.get_or_insert(why);
        if let Some(hang_up) = ending.hang_up.take() { hang_up(); }
    }
    #[cfg(windows)]
    fn connected(&self, hang_up: impl FnOnce() + Send + 'static) -> bool {
        let mut ending = lock(&self.0);
        if ending.why.is_some() { drop(ending); hang_up(); return false; }
        ending.hang_up = Some(Box::new(hang_up));
        true
    }
    fn why(&self) -> Option<Why> { lock(&self.0).why }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTaskRequest { chat_id: Uuid, route: DoorRoute, model: String, task: String }

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskUpdate { Step { step: AgentStep }, Reworded { text: String } }

#[tauri::command]
pub async fn start_agent_task(
    runtime: State<'_, Arc<CloakRuntime>>, request: AgentTaskRequest, on_update: Channel<TaskUpdate>,
) -> Result<TaskEnd, AppError> {
    if !matches!(request.route, DoorRoute::Zkapi | DoorRoute::Tempo | DoorRoute::Venice) {
        return Err(AppError::InvalidInput("Agent tasks run in zkAPI, Boundless, and Venice chats.".to_string()));
    }
    let (chat, halt) = (request.chat_id, Arc::new(Halt::default()));
    {
        let mut running = lock(&runtime.agent_tasks.running);
        if running.contains_key(&chat) { return Err(AppError::InvalidInput("A task is running in this chat.".to_string())); }
        running.insert(chat, Arc::clone(&halt));
    }
    let rt = Arc::clone(&runtime);
    let end = tokio::task::spawn_blocking(move || follow(&rt, request, &halt, &on_update)).await;
    lock(&runtime.agent_tasks.running).remove(&chat);
    Ok(end?)
}

tauri_sync_cmd!(pub stop_agent_task(runtime: State<'_, Arc<CloakRuntime>>, chat_id: Uuid) => {
    if let Some(halt) = lock(&runtime.agent_tasks.running).get(&chat_id) { halt.end(Why::Owner); }
});
tauri_sync_cmd!(pub ran_agent_chats(runtime: State<'_, Arc<CloakRuntime>>) -> Vec<Uuid> => lock(&runtime.agent_tasks.ran).iter().copied().collect());

fn follow(runtime: &CloakRuntime, request: AgentTaskRequest, halt: &Halt, on_update: &Channel<TaskUpdate>) -> TaskEnd {
    if halt.why().is_some() { return TaskEnd::Stopped; }
    if runtime.hyperv_supervisor.status().state != VmState::Running { return TaskEnd::CloakStopped; }
    let tasks = &runtime.agent_tasks;
    let Some(pass) = lock(&tasks.door).as_ref().map(|open| open.door.pass(request.chat_id, request.route)) else {
        return TaskEnd::Unreachable;
    };
    let chat = request.chat_id;
    let runner = RunnerRequest { task: request.task, session: chat.to_string(), model: request.model, pass };
    let (mut lines, mut reworded, started) = (TaskLines::default(), false, Instant::now());
    let ran = run_in_guest(runtime, halt, &runner, |line| {
        lock(&tasks.ran).insert(chat);
        let Some(event) = PiEvent::read(line) else { return; };
        let through = !matches!(event, PiEvent::Failure(_));
        if let Some(step) = lines.take(event) { let _ = on_update.send(TaskUpdate::Step { step }); }
        if through && !reworded && let Some(text) = lock(&tasks.door).as_ref().and_then(|o| o.door.reworded(chat)) {
            reworded = true;
            let _ = on_update.send(TaskUpdate::Reworded { text });
        }
    });
    session_log::note("agent", format!("a task ended ({ran:?}) after {:.1?}", started.elapsed()));
    let why = halt.why();
    let stop = match ran {
        Ok(_) => None,
        Err(RunnerStop::Ended) if why == Some(Why::Cloak) => Some(RunnerStop::Stopped),
        Err(stop) => Some(stop),
    };
    lines.ending(stop, why == Some(Why::Owner))
}

#[cfg(windows)]
fn run_in_guest(runtime: &CloakRuntime, halt: &Halt, request: &RunnerRequest, line: impl FnMut(&[u8])) -> Result<RunnerExit, RunnerStop> {
    let mut stream = match runtime.hyperv_supervisor.connect_vsock_port(cloak_core::VSOCK_PORT_RUNNER) {
        Ok(stream) => stream,
        Err(HyperVError::NotRunning) => return Err(RunnerStop::NotRunning),
        Err(_) => return Err(RunnerStop::Ended),
    };
    let peer = stream.try_clone().map_err(|_| RunnerStop::Ended)?;
    if !halt.connected(move || { let _ = peer.shutdown(std::net::Shutdown::Both); }) { return Err(RunnerStop::Ended); }
    cloak_core::run_task(&mut stream, request, line)
}
#[cfg(not(windows))]
fn run_in_guest(_runtime: &CloakRuntime, _halt: &Halt, _request: &RunnerRequest, _line: impl FnMut(&[u8])) -> Result<RunnerExit, RunnerStop> {
    Err(RunnerStop::NotRunning)
}
