//! What Cloak holds in memory now, part by part (the Mac's `Memory`,
//! `CloakSupervisor/Memory.swift`): Cloak itself and the Tor and local model programs it started,
//! each read by its process id as Task Manager shows it, and the Sealed VM, which holds all of
//! its memory from the moment it starts.

use std::sync::Arc;

use cloak_core::{GUEST_MEMORY_MIB, VmState};
use serde::Serialize;
use tauri::State;

use crate::{AppError, CloakRuntime};

/// One part and what it holds; `bytes` is None when it cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPartDto {
    pub name: String,
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDto {
    pub parts: Vec<MemoryPartDto>,
    /// Every part together; None unless each one was read.
    pub total: Option<u64>,
}

/// Reads every part now: Cloak, Tor and the local model while each runs, and the Sealed VM while
/// it starts or runs (command 230).
#[tauri::command]
pub async fn read_memory(runtime: State<'_, Arc<CloakRuntime>>) -> Result<MemoryDto, AppError> {
    let rt = Arc::clone(&runtime);
    tauri::async_runtime::spawn_blocking(move || read(&rt))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))
}

fn read(runtime: &CloakRuntime) -> MemoryDto {
    let mut parts = vec![process_part("Cloak", std::process::id())];
    parts.extend(runtime.tor_manager.pid().map(|pid| process_part("Tor", pid)));
    parts.extend(runtime.managed_llama.pid().map(|pid| process_part("Local model", pid)));
    if matches!(
        runtime.hyperv_supervisor.status().state,
        VmState::Starting | VmState::Running
    ) {
        parts.push(MemoryPartDto {
            name: "Sealed VM".to_string(),
            bytes: Some(GUEST_MEMORY_MIB * 1024 * 1024),
        });
    }
    let total = parts
        .iter()
        .try_fold(0u64, |total, part| part.bytes.map(|bytes| total + bytes));
    MemoryDto { parts, total }
}

fn process_part(name: &str, pid: u32) -> MemoryPartDto {
    MemoryPartDto {
        name: name.to_string(),
        bytes: process_memory(pid),
    }
}

/// The memory process `pid` holds for itself: its private working set, the figure Task
/// Manager's Memory column shows. None when the process cannot be opened or read.
#[cfg(windows)]
fn process_memory(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    };
    // SAFETY: the handle is checked before use and closed once; `counters` is a plain struct of
    // numbers, zeroed, and `size` is its own size, which Windows reads from `cb`.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        counters.cb = size;
        let read = GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        );
        CloseHandle(process);
        (read != 0).then_some(counters.PrivateWorkingSetSize as u64)
    }
}

/// Only Windows is read here.
#[cfg(not(windows))]
fn process_memory(_pid: u32) -> Option<u64> {
    None
}
