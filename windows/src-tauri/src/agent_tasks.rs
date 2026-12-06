//! The owner's agent tasks in Chat (row 28, the Mac's `CloakChat/Agent.swift`): one at a time
//! in a chat, any number of chats at once. A task runs in the Sealed VM, its model requests
//! go through the guest door paid as its chat's are, each tool the agent starts using comes
//! to the window as a step, and the task as the door reworded it comes once. The log has how
//! each task ended and how long it took, never what it carried.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use cloak_core::{
    AgentStep, HyperVError, PiEvent, RunnerExit, RunnerRequest, RunnerStop, TaskEnd, TaskLines,
    VmState,
};
use cloak_door::{GuestDoor, GuestLine};
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::Channel;
use uuid::Uuid;

use super::{AppError, CloakRuntime, session_log};
use crate::contract::DoorRoute;

/// The tasks under way, the chats that ran one, and the guest door their model requests use.
#[derive(Default)]
pub struct AgentTasks {
    /// By chat.
    running: Mutex<HashMap<Uuid, Arc<Halt>>>,
    /// The chats that ran a task since the Sealed VM last started: only theirs has the
    /// earlier tasks' work, as each start is a new guest.
    ran: Mutex<HashSet<Uuid>>,
    /// Open while the Sealed VM runs.
    door: Mutex<Option<OpenDoor>>,
}

/// The guest door of one run of the Sealed VM.
struct OpenDoor {
    /// That run's VM.
    vm: String,
    door: GuestDoor,
    /// Keeps the door port taking connections while true.
    listening: Arc<AtomicBool>,
}

impl AgentTasks {
    /// The Sealed VM `vm` runs: unless its guest door is open already, it is a new guest,
    /// without the agent's earlier work, and the guest door opens on its door port.
    pub fn vm_started(&self, runtime: &CloakRuntime, vm: &str) {
        if lock(&self.door).as_ref().is_some_and(|open| open.vm == vm) {
            return;
        }
        self.vm_stopped();
        lock(&self.ran).clear();
        let door = GuestDoor::open(runtime.door_state.clone());
        let listening = Arc::new(AtomicBool::new(true));
        match listen(runtime, door.line(), Arc::clone(&listening)) {
            Ok(()) => {
                *lock(&self.door) = Some(OpenDoor {
                    vm: vm.to_string(),
                    door,
                    listening,
                });
            }
            Err(e) => {
                session_log::note("agent", format!("could not open the guest door: {e}"));
                door.close();
            }
        }
    }

    /// The Sealed VM is stopping: ends every task under way as Cloak's stop, and closes the
    /// guest door, dropping its passes.
    pub fn vm_stopped(&self) {
        for halt in lock(&self.running).values() {
            halt.end(Why::Cloak);
        }
        if let Some(open) = lock(&self.door).take() {
            open.listening.store(false, Ordering::SeqCst);
            open.door.close();
        }
    }
}

/// Takes the connections the running Sealed VM opens to its door port, each served on
/// `line`, while `listening` holds.
#[cfg(windows)]
fn listen(
    runtime: &CloakRuntime,
    line: GuestLine,
    listening: Arc<AtomicBool>,
) -> Result<(), HyperVError> {
    runtime.hyperv_supervisor.accept_vsock_port(
        cloak_core::VSOCK_PORT_DOOR,
        listening,
        move |socket| {
            let (Ok(writer), Ok(peer)) = (socket.try_clone(), socket.try_clone()) else {
                return;
            };
            line.serve(socket, writer, move || {
                let _ = peer.shutdown(std::net::Shutdown::Both);
            });
        },
    )
}

/// No Sealed VM runs off Windows.
#[cfg(not(windows))]
fn listen(
    _runtime: &CloakRuntime,
    _line: GuestLine,
    _listening: Arc<AtomicBool>,
) -> Result<(), HyperVError> {
    Err(HyperVError::NotRunning)
}

/// How a task under way is ended, and why.
#[derive(Default)]
struct Halt(Mutex<Ending>);

#[derive(Default)]
struct Ending {
    /// The first reason stands.
    why: Option<Why>,
    /// Ends the connection to the runner, which ends the task and everything it started.
    hang_up: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Its owner pressed Stop.
    Owner,
    /// Cloak stopped the Sealed VM.
    Cloak,
}

impl Halt {
    fn end(&self, why: Why) {
        let mut ending = lock(&self.0);
        ending.why.get_or_insert(why);
        if let Some(hang_up) = ending.hang_up.take() {
            hang_up();
        }
    }

    /// Keeps `hang_up` for an end to come; false, once it has hung up, when the task was
    /// ended already.
    #[cfg(windows)]
    fn connected(&self, hang_up: impl FnOnce() + Send + 'static) -> bool {
        let mut ending = lock(&self.0);
        if ending.why.is_some() {
            drop(ending);
            hang_up();
            return false;
        }
        ending.hang_up = Some(Box::new(hang_up));
        true
    }

    fn why(&self) -> Option<Why> {
        lock(&self.0).why
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A task the window runs (command 270).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTaskRequest {
    chat_id: Uuid,
    /// The chat's provider, which pays the task's model requests: zkAPI, Boundless, or Venice.
    route: DoorRoute,
    /// The chat's model, as the provider lists it.
    model: String,
    task: String,
}

/// What the window learns of a task under way, in order (`Agent.Run.turn`).
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskUpdate {
    /// A tool the agent started using.
    Step { step: AgentStep },
    /// The task as the door reworded it, once.
    Reworded { text: String },
}

/// Runs `request.task` as a new turn of its chat, unless one runs there already, which the
/// guest would refuse: each tool the agent starts using, and the task as the door reworded
/// it, go to `on_update`, and the answer, or how the task ended without one, comes back
/// (command 270).
#[tauri::command]
pub async fn start_agent_task(
    runtime: State<'_, Arc<CloakRuntime>>,
    request: AgentTaskRequest,
    on_update: Channel<TaskUpdate>,
) -> Result<TaskEnd, AppError> {
    if !matches!(
        request.route,
        DoorRoute::Zkapi | DoorRoute::Tempo | DoorRoute::Venice
    ) {
        return Err(AppError::InvalidInput(
            "Agent tasks run in zkAPI, Boundless, and Venice chats.".to_string(),
        ));
    }
    let chat = request.chat_id;
    let halt = Arc::new(Halt::default());
    {
        let mut running = lock(&runtime.agent_tasks.running);
        if running.contains_key(&chat) {
            return Err(AppError::InvalidInput("A task is running in this chat.".to_string()));
        }
        running.insert(chat, Arc::clone(&halt));
    }
    let rt = Arc::clone(&runtime);
    let end = tokio::task::spawn_blocking(move || follow(&rt, request, &halt, &on_update)).await;
    lock(&runtime.agent_tasks.running).remove(&chat);
    Ok(end?)
}

/// Ends the task under way in the chat, and everything it started (command 271).
#[tauri::command]
pub fn stop_agent_task(runtime: State<'_, Arc<CloakRuntime>>, chat_id: Uuid) {
    if let Some(halt) = lock(&runtime.agent_tasks.running).get(&chat_id) {
        halt.end(Why::Owner);
    }
}

/// The chats that ran a task since the Sealed VM last started (command 272).
#[tauri::command]
pub fn ran_agent_chats(runtime: State<'_, Arc<CloakRuntime>>) -> Vec<Uuid> {
    lock(&runtime.agent_tasks.ran).iter().copied().collect()
}

/// Has the guest door's pass for the chat, runs the task in the guest, and reads how it
/// ended (`Agent.follow`, `Agent.answer`).
fn follow(
    runtime: &CloakRuntime,
    request: AgentTaskRequest,
    halt: &Halt,
    on_update: &Channel<TaskUpdate>,
) -> TaskEnd {
    if halt.why().is_some() {
        return TaskEnd::Stopped;
    }
    if runtime.hyperv_supervisor.status().state != VmState::Running {
        return TaskEnd::CloakStopped;
    }
    let tasks = &runtime.agent_tasks;
    let pass = lock(&tasks.door)
        .as_ref()
        .map(|open| open.door.pass(request.chat_id, request.route.into()));
    let Some(pass) = pass else {
        return TaskEnd::Unreachable;
    };
    let chat = request.chat_id;
    let runner = RunnerRequest {
        task: request.task,
        session: chat.to_string(),
        model: request.model,
        pass,
    };
    let mut lines = TaskLines::default();
    let mut reworded = false;
    let started = Instant::now();
    let ran = run_in_guest(runtime, halt, &runner, |line| {
        lock(&tasks.ran).insert(chat);
        let Some(event) = PiEvent::read(line) else {
            return;
        };
        // A step or an answer: a model request of this task has gone through, and the door
        // rewords each request's user messages before it sends them (`Agent.learnReworded`).
        let through = !matches!(event, PiEvent::Failure(_));
        if let Some(step) = lines.take(event) {
            let _ = on_update.send(TaskUpdate::Step { step });
        }
        if through && !reworded {
            let text = lock(&tasks.door)
                .as_ref()
                .and_then(|open| open.door.reworded(chat));
            if let Some(text) = text {
                reworded = true;
                let _ = on_update.send(TaskUpdate::Reworded { text });
            }
        }
    });
    session_log::note(
        "agent",
        format!("a task ended ({ran:?}) after {:.1?}", started.elapsed()),
    );
    let why = halt.why();
    let stop = match ran {
        Ok(_) => None,
        // Cloak stopped the Sealed VM, which ended the connection.
        Err(RunnerStop::Ended) if why == Some(Why::Cloak) => Some(RunnerStop::Stopped),
        Err(stop) => Some(stop),
    };
    lines.ending(stop, why == Some(Why::Owner))
}

/// Runs `request` on the runner's port of the Sealed VM, handing each line Pi writes to
/// `line`, until the task exits or `halt` ends it.
#[cfg(windows)]
fn run_in_guest(
    runtime: &CloakRuntime,
    halt: &Halt,
    request: &RunnerRequest,
    line: impl FnMut(&[u8]),
) -> Result<RunnerExit, RunnerStop> {
    let mut stream = match runtime
        .hyperv_supervisor
        .connect_vsock_port(cloak_core::VSOCK_PORT_RUNNER)
    {
        Ok(stream) => stream,
        Err(HyperVError::NotRunning) => return Err(RunnerStop::NotRunning),
        Err(_) => return Err(RunnerStop::Ended),
    };
    let peer = stream.try_clone().map_err(|_| RunnerStop::Ended)?;
    if !halt.connected(move || {
        let _ = peer.shutdown(std::net::Shutdown::Both);
    }) {
        return Err(RunnerStop::Ended);
    }
    cloak_core::run_task(&mut stream, request, line)
}

/// No Sealed VM runs off Windows.
#[cfg(not(windows))]
fn run_in_guest(
    _runtime: &CloakRuntime,
    _halt: &Halt,
    _request: &RunnerRequest,
    _line: impl FnMut(&[u8]),
) -> Result<RunnerExit, RunnerStop> {
    Err(RunnerStop::NotRunning)
}
