//! What Cloak holds in memory now, part by part (the Mac's `Memory`,
//! `CloakSupervisor/Memory.swift`): Cloak itself, the Tor and local model programs it started,
//! every other process under it (the ones that draw its window, and its helpers), each read by
//! its process id as Task Manager shows it, and the Sealed VM, which holds all of its memory
//! from the moment it starts.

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

/// Reads every part now: Cloak, its window and helpers, Tor and the local model while each runs,
/// and the Sealed VM while it starts or runs (command 230).
#[tauri::command]
pub async fn read_memory(runtime: State<'_, Arc<CloakRuntime>>) -> Result<MemoryDto, AppError> {
    let rt = Arc::clone(&runtime);
    tauri::async_runtime::spawn_blocking(move || read(&rt))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))
}

fn read(runtime: &CloakRuntime) -> MemoryDto {
    let app = std::process::id();
    let tor = runtime.tor_manager.pid();
    let model = runtime.managed_llama.pid();
    let named: Vec<u32> = tor.into_iter().chain(model).collect();
    let mut parts = vec![process_part("Cloak", app), others_part(app, &named)];
    parts.extend(tor.map(|pid| process_part("Tor", pid)));
    parts.extend(model.map(|pid| process_part("Local model", pid)));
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

/// Every process under `app` but the `named` ones and theirs, together: on Windows the window
/// is drawn by processes of its own, which hold most of what Cloak does. None when the
/// processes cannot be listed or one cannot be read.
fn others_part(app: u32, named: &[u32]) -> MemoryPartDto {
    let bytes = process_list().and_then(|processes| {
        descendants(app, named, &processes)
            .into_iter()
            .try_fold(0u64, |total, pid| process_memory(pid).map(|bytes| total + bytes))
    });
    MemoryPartDto {
        name: "Window and helpers".to_string(),
        bytes,
    }
}

/// The processes under `root` in `processes`, each given with its parent, leaving out `named`
/// and whatever they started. Windows keeps a parent's id after that parent has ended, so a
/// process left by an earlier program that had `root`'s id would be counted too.
fn descendants(root: u32, named: &[u32], processes: &[(u32, u32)]) -> Vec<u32> {
    let mut found = Vec::new();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for &(pid, of) in processes {
            if of == parent && pid != root && !named.contains(&pid) && !found.contains(&pid) {
                found.push(pid);
                parents.push(pid);
            }
        }
    }
    found
}

/// Every process on this PC with its parent; None when Windows will not list them.
#[cfg(windows)]
fn process_list() -> Option<Vec<(u32, u32)>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot is checked before use and closed once; `entry` is a plain struct,
    // zeroed, with its own size in `dwSize` as Windows asks.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut processes = Vec::new();
        let mut more = Process32FirstW(snapshot, &raw mut entry);
        while more != 0 {
            processes.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(snapshot, &raw mut entry);
        }
        CloseHandle(snapshot);
        Some(processes)
    }
}

/// Only Windows is read here.
#[cfg(not(windows))]
fn process_list() -> Option<Vec<(u32, u32)>> {
    None
}

/// The memory process `pid` holds for itself: its private working set, the figure Task
/// Manager's Memory column shows. A process that has ended holds nothing, as on the Mac. None
/// when the process cannot be opened or read.
#[cfg(windows)]
fn process_memory(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is checked before use and closed once; the last error is read straight
    // after the call that set it; `counters` is a plain struct of numbers, zeroed, and `size`
    // is its own size, which Windows reads from `cb`.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            // Windows answers "invalid parameter" for an id no process has any more.
            return (GetLastError() == ERROR_INVALID_PARAMETER).then_some(0);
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
