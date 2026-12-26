//! Local CPU inference. Callers authorize an open file and own cancellation.
//! The engine never resolves a path, contacts a service, or starts a process.
#![forbid(unsafe_code)]

mod generate;
mod graph;
mod kernels;
mod reader;
mod tokenizer;
mod weights;

#[cfg(feature = "fixture-pilot")]
pub use generate::Decoder as TextStream;
pub use generate::{Message, Options, Role, Usage};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read};
use thiserror::Error;
use weights::{Config, Tensor, Weights};

pub const MODEL_ID: &str = "nemotron-labs-dory2-4b-bf16-gguf";
pub const BACKEND: &str = "dory-rust";
pub const NAME: &str = "NVIDIA Nemotron Labs Dory 2.0 4B";
pub const BYTES: u64 = 8_243_634_912;
pub const SHA256: &str = "9cbc59e3100d768affe4372fb0cc5cbc2ed28c3e19529171aadd254f344ccd17";
pub const CONTEXT: usize = 4096;
pub const PATTERN: &[u8] = b"M-M-M*-M-M-M*-M-M-M*-M-M-M*-M-M-M*-M-M-M-M*-M-M-M-M-";

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Stopped")]
    Cancelled,
    #[error("Dory file is incomplete or invalid ({0}). Import the original BF16 GGUF.")]
    Format(&'static str),
    #[error("Unsupported Dory feature ({0}). Choose the original BF16 GGUF for text chat.")]
    Unsupported(&'static str),
    #[error("{0}")]
    Input(&'static str),
    #[error("Dory needs more free memory. Close other large apps and try again.")]
    Capacity,
    #[error("Dory returned an invalid number. Try a shorter message.")]
    NonFinite,
    #[error("Cloak could not read Dory. Reconnect the drive or import the model again.")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct DoryLoops(u8);

impl Default for DoryLoops {
    fn default() -> Self {
        Self(2)
    }
}

impl TryFrom<u8> for DoryLoops {
    type Error = Error;
    fn try_from(k: u8) -> Result<Self> {
        match k {
            1..=4 => Ok(Self(k)),
            _ => Err(Error::Input("Choose 1 to 4 loops.")),
        }
    }
}

impl DoryLoops {
    pub const MAX: Self = Self(4);

    pub fn get(self) -> u8 {
        self.0
    }

    /// CPU path, one job. KV is F32. GDP has 96 independent 64 × 32
    /// rectangular states and three preceding samples per channel.
    pub fn memory(self) -> Memory {
        let k = u64::from(self.0);
        let attention_layers = 3 + 3 * k;
        let gdp_layers = 12 + 11 * k;
        Memory {
            weights: BYTES,
            kv: attention_layers * CONTEXT as u64 * 2 * 8 * 128 * 4,
            recurrent: gdp_layers * (96 * 64 * 32 + 3 * 11264) * 4,
            scratch: 256 << 20,
            tokenizer: 192 << 20,
            headroom: HEADROOM,
        }
    }
}

#[derive(Debug, Copy, Clone)]
pub struct Memory {
    pub weights: u64,
    pub kv: u64,
    pub recurrent: u64,
    pub scratch: u64,
    pub tokenizer: u64,
    pub headroom: u64,
}

const HEADROOM: u64 = 2 << 30;

// Include the OS and container budgets, never swap. A capacity failure drops
// this turn's allocations instead of falling back or changing the user's K.
fn require_available(bytes: u64) -> Result<()> {
    let mut host = sysinfo::System::new();
    host.refresh_memory_specifics(sysinfo::MemoryRefreshKind::new().with_ram());
    let available = host.available_memory();
    if available < bytes || host.total_memory() == 0 {
        return Err(Error::Capacity);
    }
    if host
        .cgroup_limits()
        .is_some_and(|limit| limit.free_memory < bytes)
    {
        return Err(Error::Capacity);
    }
    Ok(())
}

impl Memory {
    pub fn working_bytes(self) -> u64 {
        self.weights + self.kv + self.recurrent + self.scratch + self.tokenizer
    }

    pub fn required_bytes(self) -> u64 {
        self.working_bytes() + self.headroom
    }

    /// A point-in-time estimate, not a reservation. The loader repeats it
    /// even if an interactive caller checked before opening a window.
    pub fn check_available(self) -> Result<()> {
        require_available(self.required_bytes())
    }
}

type Cancel<'a> = &'a (dyn Fn() -> bool + Sync);

fn check(stop: Cancel<'_>) -> Result<()> {
    if stop() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

pub struct Model {
    w: Weights,
    tokenizer: Option<tokenizer::Tokenizer>,
}

impl Model {
    /// Snapshot the authorized handle in chunks. Hash and execute the same
    /// owned bytes, with no mapping a concurrent writer could change.
    pub fn load(mut file: File, loops: DoryLoops, stop: Cancel<'_>) -> Result<Self> {
        check(stop)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() != BYTES {
            return Err(Error::Format("file size"));
        }
        let memory = loops.memory();
        memory.check_available()?;
        let budget = memory.required_bytes();
        // Avoid a second file-sized copy in the Mac's page cache. This flag
        // is scoped to the handle we consume and does not change the file.
        #[cfg(target_os = "macos")]
        rustix::fs::fcntl_nocache(&file, true).map_err(std::io::Error::from)?;
        let size = usize::try_from(BYTES).map_err(|_| Error::Capacity)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| Error::Capacity)?;
        let mut hash = Sha256::new();
        while bytes.len() < size {
            check(stop)?;
            let start = bytes.len();
            if start > 0 && start.is_multiple_of(128 << 20) {
                require_available(budget.saturating_sub(start as u64))?;
            }
            bytes.resize(size.min(start + (4 << 20)), 0);
            file.read_exact(&mut bytes[start..])?;
            hash.update(&bytes[start..]);
        }
        if file.read(&mut [0])? != 0 || hex::encode(hash.finalize()) != SHA256 {
            return Err(Error::Format("publisher fingerprint"));
        }
        drop(file);
        require_available(budget - BYTES)?;
        reader::parse(bytes, false, stop)
    }

    #[cfg(feature = "fixture-pilot")]
    pub fn fixture(bytes: Vec<u8>) -> Result<Self> {
        reader::parse(bytes, true, &|| false)
    }

    pub fn session(&self, loops: DoryLoops, context: usize) -> Result<Session<'_>> {
        self.start(loops, context, &|| false)
    }

    fn start(&self, loops: DoryLoops, context: usize, stop: Cancel<'_>) -> Result<Session<'_>> {
        if !(1..=CONTEXT).contains(&context) {
            return Err(Error::Input("Choose a context up to 4,096 tokens."));
        }
        let budget = self.tokenizer.as_ref().map(|_| {
            // The model already owns the weights and tokenizer.
            let memory = loops.memory();
            memory.kv + memory.recurrent + memory.scratch + memory.headroom
        });
        if let Some(bytes) = budget {
            require_available(bytes)?;
        }
        Ok(Session {
            budget,
            w: &self.w,
            graph: graph::Graph::new(&self.w, loops, stop)?,
            remaining: context,
        })
    }
}

/// KV, convolution history and per-pass GDP state belong only to this turn.
pub struct Session<'a> {
    w: &'a Weights,
    graph: graph::Graph,
    budget: Option<u64>,
    remaining: usize,
}

impl Session<'_> {
    pub fn visits(&self) -> usize {
        self.graph.visits()
    }

    pub fn step(&mut self, id: u32, stop: Cancel<'_>) -> Result<Vec<f32>> {
        self.advance(id, true, stop)
    }

    fn advance(&mut self, id: u32, logits: bool, stop: Cancel<'_>) -> Result<Vec<f32>> {
        if self.remaining == 0 {
            return Err(Error::Input("Start a shorter conversation."));
        }
        // An interrupted step may have advanced only a subset of layers.
        // Never resume that partially written state.
        let left = std::mem::take(&mut self.remaining);
        check(stop)?;
        if let Some(budget) = self.budget
            && left.is_multiple_of(4)
        {
            require_available(
                budget
                    .saturating_sub(self.graph.state_bytes())
                    .max(HEADROOM),
            )?;
        }
        let out = self.graph.step(self.w, id, logits, stop)?;
        if out.iter().any(|v| !v.is_finite()) {
            return Err(Error::NonFinite);
        }
        self.remaining = left - 1;
        Ok(out)
    }
}
