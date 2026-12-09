//! Live per-part memory breakdown, free disk probe, and OS working-set trim (Windows + Linux).
use cloak_core::{GUEST_MEMORY_MIB, VmState};
use crate::CloakRuntime;

camel_struct!(@ser_eq pub struct MemoryPartDto { pub name: String, pub bytes: Option<u64> });
camel_struct!(@ser_eq pub struct MemoryDto { pub parts: Vec<MemoryPartDto>, pub total: Option<u64> });
blocking_rt_cmd!(pub read_memory() -> MemoryDto, |rt| Ok(read(&rt)));

fn read(runtime: &CloakRuntime) -> MemoryDto {
    let (app, tor, model) = (std::process::id(), runtime.tor_manager.pid(), runtime.managed_llama.pid());
    let named: Vec<u32> = tor.into_iter().chain(model).collect();
    let part = |name: &str, pid: u32| MemoryPartDto { name: name.into(), bytes: process_memory(pid) };
    let others = process_list().map(|ps| descendants(app, &named, &ps).into_iter().filter_map(process_memory).sum());
    let mut parts = vec![part("Cloak", app), MemoryPartDto { name: "Window and helpers".into(), bytes: others }];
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
            if of == parent && pid != root && !named.contains(&pid) && !found.contains(&pid) { found.push(pid); parents.push(pid); }
        }
    }
    found
}

#[cfg(windows)]
pub(crate) fn process_list() -> Option<Vec<(u32, u32)>> {
    use windows_sys::Win32::{Foundation::{CloseHandle, INVALID_HANDLE_VALUE}, System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS}};
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return None; }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let (mut out, mut more) = (Vec::new(), Process32FirstW(snap, &raw mut e));
        while more != 0 { out.push((e.th32ProcessID, e.th32ParentProcessID)); more = Process32NextW(snap, &raw mut e); }
        CloseHandle(snap);
        Some(out)
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat_ppid(stat: &str) -> Option<u32> { stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok() }

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_smaps_rollup_bytes(text: &str) -> Option<u64> {
    let mut rss = None;
    let first_u64 = |s: &str| s.split_whitespace().next()?.parse::<u64>().ok();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            if let Some(k) = first_u64(rest) { return Some(k.saturating_mul(1024)); }
        } else if let Some(rest) = line.strip_prefix("Rss:").or_else(|| line.strip_prefix("VmRSS:")) {
            rss = first_u64(rest);
        }
    }
    rss.map(|k| k.saturating_mul(1024))
}

#[cfg(target_os = "linux")]
pub(crate) fn process_list() -> Option<Vec<(u32, u32)>> {
    Some(std::fs::read_dir("/proc").ok()?.flatten().filter_map(|e| {
        let pid = e.file_name().to_str()?.parse::<u32>().ok()?;
        Some((pid, parse_proc_stat_ppid(&std::fs::read_to_string(e.path().join("stat")).ok()?)?))
    }).collect())
}
#[cfg(not(any(windows, target_os = "linux")))] pub(crate) fn process_list() -> Option<Vec<(u32, u32)>> { None }

#[cfg(windows)]
fn process_memory(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError}, System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2}, Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}}};
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() { return (GetLastError() == ERROR_INVALID_PARAMETER).then_some(0); }
        let mut c: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let ok = GetProcessMemoryInfo(proc, (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb);
        CloseHandle(proc);
        (ok != 0).then_some(c.PrivateWorkingSetSize as u64)
    }
}
#[cfg(target_os = "linux")]
fn process_memory(pid: u32) -> Option<u64> {
    let base = std::path::PathBuf::from(format!("/proc/{pid}"));
    if !base.exists() { return Some(0); }
    ["smaps_rollup", "status"].into_iter().find_map(|f| parse_smaps_rollup_bytes(&std::fs::read_to_string(base.join(f)).ok()?))
}
#[cfg(not(any(windows, target_os = "linux")))] fn process_memory(_pid: u32) -> Option<u64> { None }

pub(crate) fn available_disk_bytes(path: &std::path::Path) -> Option<u64> {
    let mut target = path;
    while !target.exists() { target = target.parent()?; }
    #[cfg(windows)] {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = target.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free: u64 = 0;
        (unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &raw mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
    }
    #[cfg(unix)] {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let cpath = CString::new(target.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(cpath.as_ptr(), &raw mut st) } != 0 { return None; }
        #[allow(clippy::unnecessary_cast)]
        let (bavail, bsize) = (st.f_bavail as u64, if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 });
        Some(bavail.saturating_mul(bsize))
    }
}

pub(crate) fn trim_process_memory() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::{ProcessStatus::EmptyWorkingSet, Threading::GetCurrentProcess};
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        unsafe extern "C" { fn malloc_trim(pad: libc::size_t) -> libc::c_int; }
        let _ = malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_proc_stat_and_smaps_rollup_parsers_handle_tricky_comms() {
        assert_eq!((parse_proc_stat_ppid("4210 (WebKit (GPU) Process) S 1024 4210 1024 0"), parse_proc_stat_ppid("malformed")), (Some(1024), None));
        assert_eq!((parse_smaps_rollup_bytes("Rss:  20480 kB\nPss:  12345 kB\n"), parse_smaps_rollup_bytes("Name:\tcloak\nVmRSS:\t   4096 kB\n")), (Some(12345 * 1024), Some(4096 * 1024)));
        assert_eq!(descendants(10, &[30], &[(20, 10), (30, 10), (40, 20), (50, 30)]), vec![20, 40]);
    }
}
