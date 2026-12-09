//! Always-on OS-level network traffic watcher for Cloak's process tree (Windows + Linux).
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cloak_core::TorState;
use tauri::{AppHandle, Emitter, Manager};

use crate::CloakRuntime;
use crate::contract::SecurityProfile;

pub const EVENT_NETWORK_TELEMETRY: &str = "cloak://network-telemetry";
const HISTORY_LEN: usize = 16;

camel_struct!(@ser_eq pub struct NetworkExternalSocketDto {
    pub pid: u32, pub process_name: String, pub remote_address: String, pub remote_port: u16, pub is_tor: bool,
});
camel_struct!(@ser_eq pub struct NetworkProcessSampleDto {
    pub pid: u32, pub name: String, pub is_tor: bool, pub upload_bps: u64, pub download_bps: u64,
    pub total_upload: u64, pub total_download: u64, pub external_socket_count: usize,
});
camel_struct!(@ser_eq pub struct NetworkTelemetrySnapshotDto {
    pub upload_bps: u64, pub download_bps: u64, pub tor_upload_bps: u64, pub tor_download_bps: u64,
    pub direct_upload_bps: u64, pub direct_download_bps: u64, pub total_upload_bytes: u64, pub total_download_bytes: u64,
    pub tor_total_upload_bytes: u64, pub tor_total_download_bytes: u64, pub direct_total_upload_bytes: u64, pub direct_total_download_bytes: u64,
    pub tx_history: Vec<u64>, pub rx_history: Vec<u64>, pub tor_state: String,
    pub cloud_tor_running: bool, pub wallet_tor_running: bool, pub policy_profile: String, pub verdict: String,
    pub anomaly_message: Option<String>, pub processes: Vec<NetworkProcessSampleDto>, pub external_sockets: Vec<NetworkExternalSocketDto>,
    pub watcher_active: bool, pub backend: String,
});

impl Default for NetworkTelemetrySnapshotDto {
    fn default() -> Self {
        Self {
            upload_bps: 0, download_bps: 0, tor_upload_bps: 0, tor_download_bps: 0, direct_upload_bps: 0, direct_download_bps: 0,
            total_upload_bytes: 0, total_download_bytes: 0, tor_total_upload_bytes: 0, tor_total_download_bytes: 0,
            direct_total_upload_bytes: 0, direct_total_download_bytes: 0, tx_history: vec![0; HISTORY_LEN], rx_history: vec![0; HISTORY_LEN],
            tor_state: "off".into(), cloud_tor_running: false, wallet_tor_running: false, policy_profile: "privateCloud".into(), verdict: "quiet".into(), anomaly_message: None,
            processes: Vec::new(), external_sockets: Vec::new(), watcher_active: false, backend: watcher_backend_name().into(),
        }
    }
}

#[derive(Default)]
pub struct NetworkTelemetryState { latest: Mutex<NetworkTelemetrySnapshotDto> }
impl NetworkTelemetryState {
    pub fn snapshot(&self) -> NetworkTelemetrySnapshotDto { self.latest.lock().map(|g| g.clone()).unwrap_or_default() }
    fn update(&self, snap: NetworkTelemetrySnapshotDto) { if let Ok(mut g) = self.latest.lock() { *g = snap; } }
}

#[tauri::command]
pub fn get_network_telemetry(state: tauri::State<'_, Arc<NetworkTelemetryState>>) -> NetworkTelemetrySnapshotDto { state.snapshot() }

struct SamplerState {
    prev_io: HashMap<u32, (u64, u64)>, session_io: HashMap<u32, (u64, u64)>, has_baseline: bool,
    tor_tx_total: u64, tor_rx_total: u64, direct_tx_total: u64, direct_rx_total: u64,
    tx_history: Vec<u64>, rx_history: Vec<u64>, last_verdict: String,
}
impl Default for SamplerState {
    fn default() -> Self {
        Self {
            prev_io: HashMap::new(), session_io: HashMap::new(), has_baseline: false,
            tor_tx_total: 0, tor_rx_total: 0, direct_tx_total: 0, direct_rx_total: 0,
            tx_history: vec![0; HISTORY_LEN], rx_history: vec![0; HISTORY_LEN], last_verdict: "quiet".into(),
        }
    }
}

pub fn spawn_network_telemetry_watcher(
    app: AppHandle, runtime: Arc<CloakRuntime>, shielded_wallet: Arc<crate::shielded_wallet::ShieldedWalletManager>, state: Arc<NetworkTelemetryState>,
) {
    tauri::async_runtime::spawn(async move {
        let sampler = Arc::new(Mutex::new(SamplerState::default()));
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut hidden_ticks = 0u8;
        loop {
            tick.tick().await;
            let visible = app.webview_windows().values().any(|w| w.is_visible().unwrap_or(false));
            if !visible { hidden_ticks = (hidden_ticks + 1) % 3; if hidden_ticks != 0 { continue; } } else { hidden_ticks = 0; }
            let (rt, sw, smp) = (Arc::clone(&runtime), Arc::clone(&shielded_wallet), Arc::clone(&sampler));
            if let Ok(s) = tokio::task::spawn_blocking(move || sample_once(&rt, &sw, &smp)).await {
                let emit = visible || s.anomaly_message.is_some();
                state.update(s.clone());
                if emit { let _ = app.emit(EVENT_NETWORK_TELEMETRY, &s); }
            }
        }
    });
}

fn watcher_backend_name() -> &'static str {
    if cfg!(target_os = "linux") { "/proc/net + /proc/<pid>/io" }
    else if cfg!(windows) { "iphlpapi TCP table + Process IO" }
    else { "OS process monitor" }
}

fn sample_once(runtime: &CloakRuntime, shielded_wallet: &crate::shielded_wallet::ShieldedWalletManager, sampler: &Mutex<SamplerState>) -> NetworkTelemetrySnapshotDto {
    let profile = runtime.door_state.config().security_profile();
    let profile_str = match profile { SecurityProfile::LocalOnly => "localOnly", SecurityProfile::AnonCloud => "anonCloud", SecurityProfile::PrivateCloud => "privateCloud" };
    let tor_pid = runtime.tor_manager.pid();
    let raw_tor_state = runtime.tor_manager.status().state;
    let cloud_tor_running = raw_tor_state == TorState::Bootstrapped;
    let wallet_tor_running = shielded_wallet.is_tor_active(runtime);
    let tor_state = if cloud_tor_running || wallet_tor_running { "on" } else if raw_tor_state == TorState::Starting { "starting" } else { "off" };
    let root_pid = std::process::id();
    let mut pids = collect_watched_pids(root_pid);
    if let Some(tp) = tor_pid && !pids.contains(&tp) { pids.push(tp); }
    let pid_set: HashSet<u32> = pids.iter().copied().collect();
    let names: HashMap<u32, String> = pids.iter().map(|&p| (p, process_name(p))).collect();
    let is_tor_pid = |pid: u32| -> bool {
        tor_pid == Some(pid) || names.get(&pid).is_some_and(|n| matches!(n.to_ascii_lowercase().as_str(), "tor" | "tor.exe" | "tor.real"))
    };
    let sockets = inspect_external_sockets(&pid_set, &names, &is_tor_pid);
    let mut sock_counts: HashMap<u32, usize> = HashMap::new();
    for s in &sockets { *sock_counts.entry(s.pid).or_insert(0) += 1; }

    let mut st = sampler.lock().unwrap_or_else(|e| e.into_inner());
    let (mut tx_step, mut rx_step, mut tor_tx_step, mut tor_rx_step, mut dir_tx_step, mut dir_rx_step) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut proc_samples = Vec::new();
    for &pid in &pids {
        let (tor_owned, sc) = (is_tor_pid(pid), *sock_counts.get(&pid).unwrap_or(&0));
        let (mut d_rx, mut d_tx) = (0u64, 0u64);
        if let Some((cur_rx, cur_tx)) = read_process_io_bytes(pid) {
            if st.has_baseline && sc > 0 && let Some(&(prev_rx, prev_tx)) = st.prev_io.get(&pid) {
                d_rx = cur_rx.saturating_sub(prev_rx); d_tx = cur_tx.saturating_sub(prev_tx);
            }
            st.prev_io.insert(pid, (cur_rx, cur_tx));
        }
        let sess = st.session_io.entry(pid).or_insert((0, 0));
        sess.0 = sess.0.saturating_add(d_rx); sess.1 = sess.1.saturating_add(d_tx);
        let (tot_rx, tot_tx) = *sess;
        tx_step = tx_step.saturating_add(d_tx); rx_step = rx_step.saturating_add(d_rx);
        if tor_owned { tor_tx_step = tor_tx_step.saturating_add(d_tx); tor_rx_step = tor_rx_step.saturating_add(d_rx); }
        else { dir_tx_step = dir_tx_step.saturating_add(d_tx); dir_rx_step = dir_rx_step.saturating_add(d_rx); }
        if d_rx > 0 || d_tx > 0 || sc > 0 || tot_rx > 0 || tot_tx > 0 || tor_owned {
            proc_samples.push(NetworkProcessSampleDto {
                pid, name: names.get(&pid).cloned().unwrap_or_else(|| format!("pid-{pid}")), is_tor: tor_owned,
                upload_bps: d_tx, download_bps: d_rx, total_upload: tot_tx, total_download: tot_rx, external_socket_count: sc,
            });
        }
    }
    st.has_baseline = true; st.prev_io.retain(|pid, _| pid_set.contains(pid)); st.session_io.retain(|pid, _| pid_set.contains(pid));
    st.tor_tx_total = st.tor_tx_total.saturating_add(tor_tx_step); st.tor_rx_total = st.tor_rx_total.saturating_add(tor_rx_step);
    st.direct_tx_total = st.direct_tx_total.saturating_add(dir_tx_step); st.direct_rx_total = st.direct_rx_total.saturating_add(dir_rx_step);
    if !st.tx_history.is_empty() { st.tx_history.remove(0); }
    st.tx_history.push(tx_step);
    if !st.rx_history.is_empty() { st.rx_history.remove(0); }
    st.rx_history.push(rx_step);
    let (verdict, anomaly_message) = evaluate_policy_verdict(profile, tor_state, tor_tx_step.saturating_add(tor_rx_step), dir_tx_step.saturating_add(dir_rx_step), &sockets);
    if let Some(msg) = &anomaly_message && st.last_verdict != verdict { crate::session_log::note("net-telemetry", format!("[{profile_str}] {msg}")); }
    st.last_verdict = verdict.to_string();
    proc_samples.sort_by(|a, b| (b.upload_bps + b.download_bps, b.external_socket_count, b.total_upload + b.total_download).cmp(&(a.upload_bps + a.download_bps, a.external_socket_count, a.total_upload + a.total_download)));
    NetworkTelemetrySnapshotDto {
        upload_bps: tx_step, download_bps: rx_step, tor_upload_bps: tor_tx_step, tor_download_bps: tor_rx_step, direct_upload_bps: dir_tx_step, direct_download_bps: dir_rx_step,
        total_upload_bytes: st.tor_tx_total.saturating_add(st.direct_tx_total), total_download_bytes: st.tor_rx_total.saturating_add(st.direct_rx_total),
        tor_total_upload_bytes: st.tor_tx_total, tor_total_download_bytes: st.tor_rx_total, direct_total_upload_bytes: st.direct_tx_total, direct_total_download_bytes: st.direct_rx_total,
        tx_history: st.tx_history.clone(), rx_history: st.rx_history.clone(), tor_state: tor_state.into(), cloud_tor_running, wallet_tor_running, policy_profile: profile_str.into(),
        verdict: verdict.into(), anomaly_message, processes: proc_samples, external_sockets: sockets, watcher_active: true, backend: watcher_backend_name().into(),
    }
}

pub fn evaluate_policy_verdict(profile: SecurityProfile, tor_state: &str, tor_bps: u64, direct_bps: u64, sockets: &[NetworkExternalSocketDto]) -> (&'static str, Option<String>) {
    let direct_sock = sockets.iter().find(|s| !s.is_tor);
    let any_ext = tor_bps > 0 || direct_bps > 0 || !sockets.is_empty();
    match profile {
        SecurityProfile::LocalOnly if any_ext => {
            let t = sockets.first().map(|s| format!("{} -> {}:{}", s.process_name, s.remote_address, s.remote_port)).unwrap_or_else(|| "Cloak process tree".into());
            ("localOnlyLeak", Some(format!("External network activity detected while Local Only is enabled ({t}).")))
        }
        SecurityProfile::LocalOnly => ("quiet", None),
        SecurityProfile::AnonCloud if direct_bps > 0 || direct_sock.is_some() => {
            let t = direct_sock.map(|s| format!("{} -> {}:{}", s.process_name, s.remote_address, s.remote_port)).unwrap_or_else(|| "non-Tor Cloak process".into());
            ("torOnlyDirectLeak", Some(format!("Non-Tor external traffic detected while Tor Only (zkAPI) is active ({t}).")))
        }
        SecurityProfile::AnonCloud => if tor_state == "on" || tor_bps > 0 || !sockets.is_empty() { ("torActive", None) } else { ("quiet", None) },
        SecurityProfile::PrivateCloud => if direct_bps > 0 || direct_sock.is_some() { ("directActive", None) } else if tor_state == "on" || tor_bps > 0 || !sockets.is_empty() { ("torActive", None) } else { ("quiet", None) },
    }
}

pub fn is_loopback_or_unspecified(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_unspecified()),
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_proc_io_bytes(text: &str) -> Option<(u64, u64)> {
    let (mut rx, mut tx, mut dr, mut dw): (Option<u64>, Option<u64>, u64, u64) = (None, None, 0, 0);
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("rchar:") { rx = v.trim().parse().ok(); }
        else if let Some(v) = line.strip_prefix("wchar:") { tx = v.trim().parse().ok(); }
        else if let Some(v) = line.strip_prefix("read_bytes:") { dr = v.trim().parse().unwrap_or(0); }
        else if let Some(v) = line.strip_prefix("write_bytes:") { dw = v.trim().parse().unwrap_or(0); }
    }
    Some((rx?.saturating_sub(dr), tx?.saturating_sub(dw)))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_proc_net_table(text: &str, ipv6: bool, is_udp: bool) -> HashMap<u64, (IpAddr, u16)> {
    let mut map = HashMap::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 { continue; }
        if !is_udp && !matches!(cols[3], "01" | "02" | "03") { continue; }
        let Some((hex_ip, hex_port)) = cols[2].split_once(':') else { continue; };
        let (Ok(port), Ok(inode)) = (u16::from_str_radix(hex_port, 16), cols[9].parse::<u64>()) else { continue; };
        if port == 0 || inode == 0 { continue; }
        let ip = if !ipv6 {
            u32::from_str_radix(hex_ip, 16).ok().map(|r| IpAddr::V4(Ipv4Addr::from(r.to_ne_bytes())))
        } else if hex_ip.len() == 32 {
            let (mut bytes, mut ok) = ([0u8; 16], true);
            for w in 0..4 {
                if let Ok(v) = u32::from_str_radix(&hex_ip[w * 8..(w + 1) * 8], 16) { bytes[w * 4..(w + 1) * 4].copy_from_slice(&v.to_ne_bytes()); }
                else { ok = false; break; }
            }
            ok.then(|| IpAddr::V6(Ipv6Addr::from(bytes)))
        } else { None };
        if let Some(ip) = ip && !is_loopback_or_unspecified(ip) { map.insert(inode, (ip, port)); }
    }
    map
}

#[cfg(target_os = "linux")]
fn collect_watched_pids(root_pid: u32) -> Vec<u32> {
    let (mut pids, mut seen, mut stack, mut used_children) = (vec![root_pid], HashSet::from([root_pid]), vec![root_pid], false);
    while let Some(pid) = stack.pop() {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { continue; };
        for t in tasks.flatten() {
            if let Ok(text) = std::fs::read_to_string(t.path().join("children")) {
                used_children = true;
                for c in text.split_whitespace().filter_map(|s| s.parse::<u32>().ok()) {
                    if seen.insert(c) { pids.push(c); stack.push(c); }
                }
            }
        }
    }
    if !used_children && let Some(ps) = crate::memory::process_list() {
        for c in crate::memory::descendants(root_pid, &[], &ps) { if seen.insert(c) { pids.push(c); } }
    }
    pids
}
#[cfg(not(target_os = "linux"))]
fn collect_watched_pids(root_pid: u32) -> Vec<u32> {
    let mut pids = vec![root_pid];
    if let Some(ps) = crate::memory::process_list() { pids.extend(crate::memory::descendants(root_pid, &[], &ps)); }
    pids
}

#[cfg(target_os = "linux")]
fn process_name(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_string()).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("pid-{pid}"))
}
#[cfg(target_os = "linux")]
fn read_process_io_bytes(pid: u32) -> Option<(u64, u64)> { std::fs::read_to_string(format!("/proc/{pid}/io")).ok().and_then(|t| parse_proc_io_bytes(&t)) }
#[cfg(target_os = "linux")]
fn inspect_external_sockets<F: Fn(u32) -> bool>(pids: &HashSet<u32>, names: &HashMap<u32, String>, is_tor: &F) -> Vec<NetworkExternalSocketDto> {
    let mut inode_map = HashMap::new();
    for (path, v6, udp) in [("/proc/net/tcp", false, false), ("/proc/net/tcp6", true, false), ("/proc/net/udp", false, true), ("/proc/net/udp6", true, true)] {
        if let Ok(text) = std::fs::read_to_string(path) { inode_map.extend(parse_proc_net_table(&text, v6, udp)); }
    }
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for &pid in pids {
        let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue; };
        let (pname, tor_flag) = (names.get(&pid).cloned().unwrap_or_else(|| format!("pid-{pid}")), is_tor(pid));
        for entry in entries.flatten() {
            let Ok(link) = std::fs::read_link(entry.path()) else { continue; };
            let Some(inode) = link.to_str().and_then(|s| s.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok()) else { continue; };
            if let Some(&(ip, port)) = inode_map.get(&inode) && seen.insert((pid, ip, port)) {
                out.push(NetworkExternalSocketDto { pid, process_name: pname.clone(), remote_address: ip.to_string(), remote_port: port, is_tor: tor_flag });
            }
        }
    }
    out
}

#[cfg(windows)]
fn process_name(pid: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return format!("pid-{pid}"); }
        let (mut buf, mut len) = ([0u16; 512], 512u32);
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &raw mut len); CloseHandle(h);
        if ok != 0 && len > 0 && let Some(f) = std::path::Path::new(&String::from_utf16_lossy(&buf[..len as usize])).file_name().and_then(|f| f.to_str()) { return f.to_string(); }
    }
    format!("pid-{pid}")
}
#[cfg(windows)]
fn read_process_io_bytes(pid: u32) -> Option<(u64, u64)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return None; }
        let mut io: IO_COUNTERS = std::mem::zeroed(); let ok = GetProcessIoCounters(h, &raw mut io); CloseHandle(h);
        (ok != 0).then_some((io.ReadTransferCount, io.WriteTransferCount))
    }
}
#[cfg(windows)]
fn inspect_external_sockets<F: Fn(u32) -> bool>(pids: &HashSet<u32>, names: &HashMap<u32, String>, is_tor: &F) -> Vec<NetworkExternalSocketDto> {
    #[repr(C)] #[derive(Clone, Copy)] struct Row4 { state: u32, _laddr: u32, _lport: u32, raddr: u32, rport: u32, pid: u32 }
    #[repr(C)] #[derive(Clone, Copy)] struct Row6 { _laddr: [u8; 16], _lscope: u32, _lport: u32, raddr: [u8; 16], _rscope: u32, rport: u32, state: u32, pid: u32 }
    #[link(name = "iphlpapi")]
    unsafe extern "system" { fn GetExtendedTcpTable(table: *mut u8, size: *mut u32, order: i32, ul_af: u32, class: u32, res: u32) -> u32; }
    let fetch = |af: u32| -> Option<Vec<u8>> {
        let mut sz = 0u32;
        if unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &raw mut sz, 0, af, 5, 0) } != 122 || sz < 4 { return None; }
        let (mut buf, mut cap) = (vec![0u8; sz as usize + 64], sz + 64);
        (unsafe { GetExtendedTcpTable(buf.as_mut_ptr(), &raw mut cap, 0, af, 5, 0) } == 0).then_some(buf)
    };
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let mut push_sock = |pid: u32, ip: IpAddr, rport: u32| {
        let port = u16::from_be((rport & 0xffff) as u16);
        if port > 0 && pids.contains(&pid) && !is_loopback_or_unspecified(ip) && seen.insert((pid, ip, port)) {
            out.push(NetworkExternalSocketDto { pid, process_name: names.get(&pid).cloned().unwrap_or_else(|| format!("pid-{pid}")), remote_address: ip.to_string(), remote_port: port, is_tor: is_tor(pid) });
        }
    };
    if let Some(buf) = fetch(2) && buf.len() >= 4 {
        let (n, s) = (u32::from_ne_bytes(buf[0..4].try_into().unwrap_or([0; 4])) as usize, std::mem::size_of::<Row4>());
        for i in 0..n { if 4 + (i + 1) * s > buf.len() { break; } let r = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(4 + i * s).cast::<Row4>()) }; if matches!(r.state, 3..=5) { push_sock(r.pid, IpAddr::V4(Ipv4Addr::from(r.raddr.to_ne_bytes())), r.rport); } }
    }
    if let Some(buf) = fetch(23) && buf.len() >= 4 {
        let (n, s) = (u32::from_ne_bytes(buf[0..4].try_into().unwrap_or([0; 4])) as usize, std::mem::size_of::<Row6>());
        for i in 0..n { if 4 + (i + 1) * s > buf.len() { break; } let r = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(4 + i * s).cast::<Row6>()) }; if matches!(r.state, 3..=5) { push_sock(r.pid, IpAddr::V6(Ipv6Addr::from(r.raddr)), r.rport); } }
    }
    out
}

#[cfg(not(any(windows, target_os = "linux")))]
fn process_name(pid: u32) -> String { format!("pid-{pid}") }
#[cfg(not(any(windows, target_os = "linux")))]
fn read_process_io_bytes(_pid: u32) -> Option<(u64, u64)> { None }
#[cfg(not(any(windows, target_os = "linux")))]
fn inspect_external_sockets<F: Fn(u32) -> bool>(_pids: &HashSet<u32>, _names: &HashMap<u32, String>, _is_tor: &F) -> Vec<NetworkExternalSocketDto> { Vec::new() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proc_net_and_io_parsers_exclude_loopback_and_extract_endpoints() {
        let tcp = "  sl local rem st tx rx tr tm r uid t inode\n  0: 0100007F:9C40 0100007F:1F90 01 0:0 0:0 0 1000 0 11111 1 0\n  1: 0A00020F:C350 01010101:01BB 01 0:0 0:0 0 1000 0 22222 1 0\n  2: 0A00020F:C351 01010101:01BB 06 0:0 0:0 0 1000 0 33333 1 0\n";
        let m = parse_proc_net_table(tcp, false, false);
        assert!(!m.contains_key(&11111) && !m.contains_key(&33333) && m.get(&22222) == Some(&(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443)));
        assert_eq!(parse_proc_io_bytes("rchar: 4096\nwchar: 1024\nread_bytes: 1024\nwrite_bytes: 256\n"), Some((3072, 768)));
    }
    #[test]
    fn policy_verdict_flags_local_only_and_tor_only_leaks() {
        let dir = NetworkExternalSocketDto { pid: 10, process_name: "cloak".into(), remote_address: "1.1.1.1".into(), remote_port: 443, is_tor: false };
        let tor = NetworkExternalSocketDto { pid: 11, process_name: "tor".into(), remote_address: "185.220.101.1".into(), remote_port: 9001, is_tor: true };
        assert_eq!(evaluate_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 0, &[]).0, "quiet");
        assert_eq!(evaluate_policy_verdict(SecurityProfile::LocalOnly, "off", 0, 512, std::slice::from_ref(&dir)).0, "localOnlyLeak");
        assert_eq!(evaluate_policy_verdict(SecurityProfile::AnonCloud, "on", 1024, 0, std::slice::from_ref(&tor)).0, "torActive");
        assert_eq!(evaluate_policy_verdict(SecurityProfile::AnonCloud, "on", 1024, 256, std::slice::from_ref(&dir)).0, "torOnlyDirectLeak");
        assert_eq!(evaluate_policy_verdict(SecurityProfile::PrivateCloud, "off", 0, 256, std::slice::from_ref(&dir)).0, "directActive");
    }
}
