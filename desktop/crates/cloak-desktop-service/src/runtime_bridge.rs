//! Single shared Tokio runtime bridge (`WP-0C`).
//!
//! Cloak's core I/O crates (`cloak-core`, providers, Tor, gateways) run on Tokio, while
//! `gpui-kit` drives UI tasks on `smol`. Every desktop service instance owns ONE shared
//! multi-threaded `TokioRuntime` here.

use std::future::Future;
use std::sync::Arc;
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::task::JoinHandle;

/// Shared single-instance Tokio runtime bridge owned by `DesktopService`.
#[derive(Clone)]
pub struct RuntimeBridge {
    runtime: Option<Arc<Runtime>>,
}

impl Drop for RuntimeBridge {
    fn drop(&mut self) {
        if let Some(arc) = self.runtime.take()
            && Handle::try_current().is_ok()
            && let Ok(rt) = Arc::try_unwrap(arc)
        {
            rt.shutdown_background();
        }
    }
}

impl RuntimeBridge {
    /// Builds one bounded multi-threaded Tokio runtime for background Cloak host operations.
    pub fn new() -> Result<Self, std::io::Error> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cloak-host-tokio")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: Some(Arc::new(runtime)),
        })
    }

    pub fn handle(&self) -> Handle {
        self.runtime
            .as_ref()
            .expect("runtime alive")
            .handle()
            .clone()
    }

    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.as_ref().expect("runtime alive").spawn(future)
    }

    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime
            .as_ref()
            .expect("runtime alive")
            .block_on(future)
    }
}
