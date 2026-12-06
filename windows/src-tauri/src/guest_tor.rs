//! The Sealed VM's one way out (plan row 141, the Mac's `TorRelay`): while it runs, each
//! connection it opens to its Tor port is carried to Tor on this PC, which zkAPI chats,
//! deposits and the agent's web tools need.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cloak_core::HyperVError;

use super::{CloakRuntime, session_log};

/// The Sealed VM's Tor port, open while it runs.
#[derive(Default)]
pub struct GuestTor {
    /// The run of the Sealed VM the port is open for, and the switch that keeps the port
    /// taking connections while true.
    port: Mutex<Option<(String, Arc<AtomicBool>)>>,
}

impl GuestTor {
    /// The Sealed VM `vm` runs: unless its Tor port is open already, it opens.
    pub fn vm_started(&self, runtime: &CloakRuntime, vm: &str) {
        if self.port().as_ref().is_some_and(|(open_for, _)| open_for == vm) {
            return;
        }
        self.vm_stopped();
        let listening = Arc::new(AtomicBool::new(true));
        match listen(runtime, Arc::clone(&listening)) {
            Ok(()) => *self.port() = Some((vm.to_string(), listening)),
            Err(e) => session_log::note(
                "tor",
                format!("could not open the Sealed VM's Tor port: {e:?}"),
            ),
        }
    }

    /// The Sealed VM is stopping: its Tor port takes no new connection.
    pub fn vm_stopped(&self) {
        if let Some((_, listening)) = self.port().take() {
            listening.store(false, Ordering::SeqCst);
        }
    }

    fn port(&self) -> MutexGuard<'_, Option<(String, Arc<AtomicBool>)>> {
        self.port.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Takes the connections the running Sealed VM opens to its Tor port while `listening`
/// holds, each carried to the Tor that runs once its greeting has come.
#[cfg(windows)]
fn listen(runtime: &CloakRuntime, listening: Arc<AtomicBool>) -> Result<(), HyperVError> {
    let relay = cloak_core::TorRelay::new(|line| session_log::note("tor", line));
    let tor = Arc::clone(&runtime.tor_manager);
    runtime.hyperv_supervisor.accept_vsock_port(
        cloak_core::VSOCK_PORT_TOR,
        listening,
        move |socket| {
            let tor = Arc::clone(&tor);
            relay.serve(socket, move || tor.socks_addr());
        },
    )
}

/// No Sealed VM runs off Windows.
#[cfg(not(windows))]
fn listen(_runtime: &CloakRuntime, _listening: Arc<AtomicBool>) -> Result<(), HyperVError> {
    Err(HyperVError::NotRunning)
}
