//! Live per-part memory breakdown: Cloak, window/helpers, Tor, local model, and Sealed VM.
use cloak_core::{GUEST_MEMORY_MIB, VmState};
use crate::CloakRuntime;

camel_struct!(@ser_eq pub struct MemoryPartDto { pub name: String, pub bytes: Option<u64> });
camel_struct!(@ser_eq pub struct MemoryDto { pub parts: Vec<MemoryPartDto>, pub total: Option<u64> });

blocking_rt_cmd!(pub read_memory() -> MemoryDto, |rt| Ok(read(&rt)));

fn read(runtime: &CloakRuntime) -> MemoryDto {
    let (app, tor, model) = (std::process::id(), runtime.tor_manager.pid(), runtime.managed_llama.pid());
    let named: Vec<u32> = tor.into_iter().chain(model).collect();
    let part = |name: &str, pid: u32| MemoryPartDto { name: name.to_string(), bytes: process_memory(pid) };
    let others_bytes = process_list().and_then(|ps| {
        descendants(app, &named, &ps).into_iter().try_fold(0u64, |sum, pid| process_memory(pid).map(|b| sum + b))
    });
    let mut parts = vec![part("Cloak", app), MemoryPartDto { name: "Window and helpers".into(), bytes: others_bytes }];
    parts.extend(tor.map(|pid| part("Tor", pid)));
    parts.extend(model.map(|pid| part("Local model", pid)));
    if matches!(runtime.hyperv_supervisor.status().state, VmState::Starting | VmState::Running) {
        parts.push(MemoryPartDto { name: "Sealed VM".into(), bytes: Some(GUEST_MEMORY_MIB * 1024 * 1024) });
    }
    let total = parts.iter().try_fold(0u64, |sum, p| p.bytes.map(|b| sum + b));
    MemoryDto { parts, total }
}

pub(crate) fn descendants(root: u32, named: &[u32], processes: &[(u32, u32)]) -> Vec<u32> {
    let (mut found, mut parents) = (Vec::new(), vec![root]);
    while let Some(parent) = parents.pop() {
        for &(pid, of) in processes {
            if of == parent && pid != root && !named.contains(&pid) && !found.contains(&pid) {
                found.push(pid); parents.push(pid);
            }
        }
    }
    found
}

#[cfg(windows)]
pub(crate) fn process_list() -> Option<Vec<(u32, u32)>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    // SAFETY: snapshot checked before use and closed once; zeroed `PROCESSENTRY32W` carries its size in `dwSize`.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return None; }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let (mut processes, mut more) = (Vec::new(), Process32FirstW(snap, &raw mut entry));
        while more != 0 { processes.push((entry.th32ProcessID, entry.th32ParentProcessID)); more = Process32NextW(snap, &raw mut entry); }
        CloseHandle(snap);
        Some(processes)
    }
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat_ppid(stat: &str) -> Option<u32> {
    let after_comm = stat.rsplit_once(')')?.1;
    after_comm.split_whitespace().nth(1)?.parse().ok()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_smaps_rollup_bytes(text: &str) -> Option<u64> {
    let mut rss_kib = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            if let Some(kib) = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()) {
                return Some(kib.saturating_mul(1024));
            }
        } else if let Some(rest) = line.strip_prefix("Rss:").or_else(|| line.strip_prefix("VmRSS:")) {
            rss_kib = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok());
        }
    }
    rss_kib.map(|k| k.saturating_mul(1024))
}

#[cfg(target_os = "linux")]
pub(crate) fn process_list() -> Option<Vec<(u32, u32)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue; };
        if let Ok(stat) = std::fs::read_to_string(entry.path().join("stat"))
            && let Some(ppid) = parse_proc_stat_ppid(&stat)
        {
            out.push((pid, ppid));
        }
    }
    Some(out)
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn process_list() -> Option<Vec<(u32, u32)>> { None }

#[cfg(windows)]
fn process_memory(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError};
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: handle checked before use and closed once; `GetLastError` read immediately; zeroed struct sets `cb`.
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() { return (GetLastError() == ERROR_INVALID_PARAMETER).then_some(0); }
        let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        counters.cb = size;
        let read = GetProcessMemoryInfo(proc, (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), size);
        CloseHandle(proc);
        (read != 0).then_some(counters.PrivateWorkingSetSize as u64)
    }
}
#[cfg(target_os = "linux")]
fn process_memory(pid: u32) -> Option<u64> {
    let base = std::path::PathBuf::from(format!("/proc/{pid}"));
    if !base.exists() { return Some(0); }
    for file in ["smaps_rollup", "status"] {
        if let Ok(text) = std::fs::read_to_string(base.join(file))
            && let Some(bytes) = parse_smaps_rollup_bytes(&text)
        {
            return Some(bytes);
        }
    }
    None
}
#[cfg(not(any(windows, target_os = "linux")))]
fn process_memory(_pid: u32) -> Option<u64> { None }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_proc_stat_and_smaps_rollup_parsers_handle_tricky_comms() {
        assert_eq!(parse_proc_stat_ppid("4210 (WebKit (GPU) Process) S 1024 4210 1024 0"), Some(1024));
        assert_eq!(parse_proc_stat_ppid("malformed"), None);
        assert_eq!(parse_smaps_rollup_bytes("Rss:  20480 kB\nPss:  12345 kB\n"), Some(12345 * 1024));
        assert_eq!(parse_smaps_rollup_bytes("Name:\tcloak\nVmRSS:\t   4096 kB\n"), Some(4096 * 1024));
    }
}
