//! Always-on OS-level network traffic watcher for Cloak's process tree (Windows + Linux).
use std::{collections::{HashMap, HashSet}, net::{IpAddr, Ipv4Addr, Ipv6Addr}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use cloak_core::TorState;
use tauri::{AppHandle, Emitter, Manager};
use crate::{CloakRuntime, contract::SecurityProfile};

pub const EVENT_NETWORK_TELEMETRY: &str = "cloak://network-telemetry";
const HISTORY_LEN: usize = 16;

camel_struct!(@ser_eq pub struct NetworkExternalSocketDto { pub pid: u32, pub process_name: String, pub remote_address: String, pub remote_port: u16, pub is_tor: bool });
camel_struct!(@ser_eq pub struct NetworkProcessSampleDto { pub pid: u32, pub name: String, pub is_tor: bool, pub upload_bps: u64, pub download_bps: u64, pub total_upload: u64, pub total_download: u64, pub external_socket_count: usize });
camel_struct!(@ser_eq pub struct NetworkTelemetrySnapshotDto {
    pub upload_bps: u64, pub download_bps: u64, pub tor_upload_bps: u64, pub tor_download_bps: u64, pub direct_upload_bps: u64, pub direct_download_bps: u64,
    pub total_upload_bytes: u64, pub total_download_bytes: u64, pub tor_total_upload_bytes: u64, pub tor_total_download_bytes: u64,
    pub direct_total_upload_bytes: u64, pub direct_total_download_bytes: u64, pub tx_history: Vec<u64>, pub rx_history: Vec<u64>,
    pub tor_state: String, pub cloud_tor_running: bool, pub wallet_tor_running: bool, pub policy_profile: String, pub verdict: String,
    pub anomaly_message: Option<String>, pub processes: Vec<NetworkProcessSampleDto>, pub external_sockets: Vec<NetworkExternalSocketDto>,
    pub watcher_active: bool, pub backend: String, pub provisioning_active: bool, pub offline_session_enforced: bool,
});

impl Default for NetworkTelemetrySnapshotDto {
    fn default() -> Self {
        Self { upload_bps: 0, download_bps: 0, tor_upload_bps: 0, tor_download_bps: 0, direct_upload_bps: 0, direct_download_bps: 0, total_upload_bytes: 0, total_download_bytes: 0, tor_total_upload_bytes: 0, tor_total_download_bytes: 0, direct_total_upload_bytes: 0, direct_total_download_bytes: 0, tx_history: vec![0; HISTORY_LEN], rx_history: vec![0; HISTORY_LEN], tor_state: "off".into(), cloud_tor_running: false, wallet_tor_running: false, policy_profile: "privateCloud".into(), verdict: "quiet".into(), anomaly_message: None, processes: Vec::new(), external_sockets: Vec::new(), watcher_active: false, backend: watcher_backend_name().into(), provisioning_active: false, offline_session_enforced: false }
    }
}

#[derive(Default)] pub struct NetworkTelemetryState { latest: Mutex<NetworkTelemetrySnapshotDto> }
impl NetworkTelemetryState {
    pub fn snapshot(&self) -> NetworkTelemetrySnapshotDto { self.latest.lock().map(|g| g.clone()).unwrap_or_default() }
    fn update(&self, snap: NetworkTelemetrySnapshotDto) { if let Ok(mut g) = self.latest.lock() { *g = snap; } }
}
tauri_sync_cmd!(pub get_network_telemetry(state: tauri::State<'_, Arc<NetworkTelemetryState>>) -> NetworkTelemetrySnapshotDto => state.snapshot());

#[derive(Default)]
struct SamplerState {
    prev_io: HashMap<u32, (u64, u64)>, session_io: HashMap<u32, (u64, u64)>, has_baseline: bool,
    tor_total: (u64, u64), direct_total: (u64, u64), tx_history: [u64; HISTORY_LEN], rx_history: [u64; HISTORY_LEN], last_verdict: String,
    last_sample_at: Option<Instant>, last_profile: Option<SecurityProfile>,
}
pub(crate) fn bytes_to_bps(delta_bytes: u64, elapsed: Duration) -> u64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 1.0 { delta_bytes } else { (delta_bytes as f64 / secs).round() as u64 }
}

pub fn spawn_network_telemetry_watcher(app: AppHandle, runtime: Arc<CloakRuntime>, shielded_wallet: Arc<crate::shielded_wallet::ShieldedWalletManager>, state: Arc<NetworkTelemetryState>) {
    tauri::async_runtime::spawn(async move {
        let sampler = Arc::new(Mutex::new(SamplerState::default()));
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_millis(1_500), Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut hidden_ticks = 0u8;
        loop {
            tick.tick().await;
            let visible = app.webview_windows().values().any(|w| w.is_visible().unwrap_or(false));
            if !visible { hidden_ticks = (hidden_ticks + 1) % 5; if hidden_ticks != 0 { continue; } } else { hidden_ticks = 0; }
            let (rt, sw, smp) = (Arc::clone(&runtime), Arc::clone(&shielded_wallet), Arc::clone(&sampler));
            if let Ok(s) = tokio::task::spawn_blocking(move || sample_once(&rt, &sw, &smp)).await {
                let emit = visible || s.anomaly_message.is_some();
                state.update(s.clone());
                if emit { let _ = app.emit(EVENT_NETWORK_TELEMETRY, &s); }
            }
        }
    });
}

fn watcher_backend_name() -> &'static str { if cfg!(target_os = "linux") { "/proc/net + /proc/<pid>/io" } else if cfg!(windows) { "iphlpapi TCP table + Process IO" } else { "OS process monitor" } }
fn pname(names: &HashMap<u32, String>, pid: u32) -> String { names.get(&pid).cloned().unwrap_or_else(|| format!("pid-{pid}")) }
fn push_hist(buf: &mut [u64; HISTORY_LEN], v: u64) { buf.rotate_left(1); buf[HISTORY_LEN - 1] = v; }

fn sample_once(runtime: &CloakRuntime, shielded_wallet: &crate::shielded_wallet::ShieldedWalletManager, sampler: &Mutex<SamplerState>) -> NetworkTelemetrySnapshotDto {
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let offline_session_enforced = cfg.offline_session_enforced;
    let (share_https_active, p2p_download_grant_active, p2p_sharing_grant_active) = cloak_model_share::runtime::global_share_runtime().telemetry_flags();
    let provisioning_active = share_https_active || runtime.downloads.lock().map(|g| !g.is_empty()).unwrap_or(false);
    let profile_str = match profile { SecurityProfile::LocalOnly => "localOnly", SecurityProfile::AnonCloud => "anonCloud", SecurityProfile::PrivateCloud => "privateCloud" };
    let (tor_pid, raw_tor_state) = (runtime.tor_manager.pid(), runtime.tor_manager.status().state);
    let (cloud_tor_running, wallet_tor_running) = (raw_tor_state == TorState::Bootstrapped, shielded_wallet.is_tor_active(runtime));
    let tor_state = if cloud_tor_running || wallet_tor_running { "on" } else if raw_tor_state == TorState::Starting { "starting" } else { "off" };
    let mut pids = collect_watched_pids(std::process::id());
    if let Some(tp) = tor_pid && !pids.contains(&tp) { pids.push(tp); }
    let (pid_set, names): (HashSet<u32>, HashMap<u32, String>) = (pids.iter().copied().collect(), pids.iter().map(|&p| (p, process_name(p))).collect());
    let is_tor_pid = |pid: u32| tor_pid == Some(pid) || names.get(&pid).is_some_and(|n| matches!(n.to_ascii_lowercase().as_str(), "tor" | "tor.exe" | "tor.real"));
    let sockets = inspect_external_sockets(&pid_set, &names, &is_tor_pid);
    let mut sock_counts: HashMap<u32, usize> = HashMap::new();
    for s in &sockets { *sock_counts.entry(s.pid).or_insert(0) += 1; }

    let mut st = sampler.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if st.last_profile.is_some_and(|p| p != profile) {
        st.has_baseline = false; st.prev_io.clear(); st.tx_history = [0; HISTORY_LEN]; st.rx_history = [0; HISTORY_LEN];
        st.last_verdict.clear(); st.last_sample_at = None;
    }
    st.last_profile = Some(profile);
    let elapsed = st.last_sample_at.map_or(Duration::from_secs(1), |t| now.saturating_duration_since(t));
    st.last_sample_at = Some(now);
    let (mut tor_step, mut dir_step, mut proc_samples) = ((0u64, 0u64), (0u64, 0u64), Vec::new());
    let add = |a: &mut (u64, u64), b: (u64, u64)| { a.0 = a.0.saturating_add(b.0); a.1 = a.1.saturating_add(b.1); };
    for &pid in &pids {
        let (tor_owned, sc, mut d_rx, mut d_tx) = (is_tor_pid(pid), sock_counts.get(&pid).copied().unwrap_or(0), 0u64, 0u64);
        if let Some((cur_rx, cur_tx)) = read_process_io_bytes(pid) {
            if st.has_baseline && sc > 0 && let Some(&(pr, pt)) = st.prev_io.get(&pid) { d_rx = cur_rx.saturating_sub(pr); d_tx = cur_tx.saturating_sub(pt); }
            st.prev_io.insert(pid, (cur_rx, cur_tx));
        }
        let sess = st.session_io.entry(pid).or_insert((0, 0));
        add(sess, (d_rx, d_tx));
        let (tot_rx, tot_tx) = *sess;
        add(if tor_owned { &mut tor_step } else { &mut dir_step }, (d_tx, d_rx));
        if d_rx > 0 || d_tx > 0 || sc > 0 || tot_rx > 0 || tot_tx > 0 || tor_owned {
            proc_samples.push(NetworkProcessSampleDto { pid, name: pname(&names, pid), is_tor: tor_owned, upload_bps: bytes_to_bps(d_tx, elapsed), download_bps: bytes_to_bps(d_rx, elapsed), total_upload: tot_tx, total_download: tot_rx, external_socket_count: sc });
        }
    }
    st.has_baseline = true;
    st.prev_io.retain(|p, _| pid_set.contains(p)); st.session_io.retain(|p, _| pid_set.contains(p));
    add(&mut st.tor_total, tor_step); add(&mut st.direct_total, dir_step);
    let (tor_tx_bps, tor_rx_bps) = (bytes_to_bps(tor_step.0, elapsed), bytes_to_bps(tor_step.1, elapsed));
    let (dir_tx_bps, dir_rx_bps) = (bytes_to_bps(dir_step.0, elapsed), bytes_to_bps(dir_step.1, elapsed));
    let (tx_bps, rx_bps) = (tor_tx_bps.saturating_add(dir_tx_bps), tor_rx_bps.saturating_add(dir_rx_bps));
    push_hist(&mut st.tx_history, tx_bps); push_hist(&mut st.rx_history, rx_bps);
    let (verdict, anomaly_message) = evaluate_policy_verdict_with_context(profile, tor_state, tor_tx_bps.saturating_add(tor_rx_bps), dir_tx_bps.saturating_add(dir_rx_bps), &sockets, provisioning_active, p2p_download_grant_active, p2p_sharing_grant_active, offline_session_enforced);
    if let Some(msg) = &anomaly_message && st.last_verdict != verdict { crate::session_log::note("net-telemetry", format!("[{profile_str}] {msg}")); }
    st.last_verdict = verdict.into();
    proc_samples.sort_by_key(|a| std::cmp::Reverse((a.upload_bps + a.download_bps, a.external_socket_count, a.total_upload + a.total_download)));
    NetworkTelemetrySnapshotDto {
        upload_bps: tx_bps, download_bps: rx_bps, tor_upload_bps: tor_tx_bps, tor_download_bps: tor_rx_bps, direct_upload_bps: dir_tx_bps, direct_download_bps: dir_rx_bps,
        total_upload_bytes: st.tor_total.0.saturating_add(st.direct_total.0), total_download_bytes: st.tor_total.1.saturating_add(st.direct_total.1),
        tor_total_upload_bytes: st.tor_total.0, tor_total_download_bytes: st.tor_total.1, direct_total_upload_bytes: st.direct_total.0, direct_total_download_bytes: st.direct_total.1,
        tx_history: st.tx_history.to_vec(), rx_history: st.rx_history.to_vec(), tor_state: tor_state.into(), cloud_tor_running, wallet_tor_running,
        policy_profile: profile_str.into(), verdict: verdict.into(), anomaly_message, processes: proc_samples, external_sockets: sockets, watcher_active: true, backend: watcher_backend_name().into(),
        provisioning_active, offline_session_enforced,
    }
}

#[cfg(test)]
pub fn evaluate_policy_verdict(profile: SecurityProfile, tor_state: &str, tor_bps: u64, direct_bps: u64, sockets: &[NetworkExternalSocketDto]) -> (&'static str, Option<String>) {
    evaluate_policy_verdict_with_context(profile, tor_state, tor_bps, direct_bps, sockets, false, false, false, false)
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_policy_verdict_with_context(
    profile: SecurityProfile, tor_state: &str, tor_bps: u64, direct_bps: u64,
    sockets: &[NetworkExternalSocketDto], provisioning_active: bool, p2p_download_grant_active: bool, p2p_sharing_grant_active: bool, offline_session_enforced: bool,
) -> (&'static str, Option<String>) {
    let direct_sock = sockets.iter().find(|s| !s.is_tor);
    let first_label = sockets.first().map(|s| format!("{} -> {}:{}", s.process_name, s.remote_address, s.remote_port));
    let direct_label = direct_sock.map(|s| format!("{} -> {}:{}", s.process_name, s.remote_address, s.remote_port));
    let (verdict, msg) = cloak_core::evaluate_network_policy_verdict_with_grants(
        profile, tor_state, tor_bps, direct_bps,
        !sockets.is_empty(), direct_sock.is_some(),
        first_label.as_deref(), direct_label.as_deref(),
        provisioning_active, p2p_download_grant_active, p2p_sharing_grant_active, offline_session_enforced,
    );
    (verdict.as_str(), msg)
}

pub fn is_loopback_or_unspecified(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_unspecified()),
    }
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_proc_io_bytes(text: &str) -> Option<(u64, u64)> {
    let (mut rx, mut tx, mut dr, mut dw) = (None, None, 0u64, 0u64);
    for (k, v) in text.lines().filter_map(|l| l.split_once(':')) {
        match (k, v.trim().parse().ok()) { ("rchar", v) => rx = v, ("wchar", v) => tx = v, ("read_bytes", Some(v)) => dr = v, ("write_bytes", Some(v)) => dw = v, _ => {} }
    }
    Some((rx?.saturating_sub(dr), tx?.saturating_sub(dw)))
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_proc_net_table(text: &str, ipv6: bool, is_udp: bool) -> HashMap<u64, (IpAddr, u16)> {
    let mut map = HashMap::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 || (!is_udp && !matches!(cols[3], "01" | "02" | "03")) { continue; }
        let Some((hex_ip, hex_port)) = cols[2].split_once(':') else { continue; };
        let (Ok(port), Ok(inode)) = (u16::from_str_radix(hex_port, 16), cols[9].parse::<u64>()) else { continue; };
        if port == 0 || inode == 0 { continue; }
        let ip = if !ipv6 { u32::from_str_radix(hex_ip, 16).ok().map(|r| IpAddr::V4(Ipv4Addr::from(r.to_ne_bytes()))) }
            else if hex_ip.len() == 32 { (0..4).try_fold([0u8; 16], |mut b, w| { b[w * 4..(w + 1) * 4].copy_from_slice(&u32::from_str_radix(&hex_ip[w * 8..(w + 1) * 8], 16).ok()?.to_ne_bytes()); Some(b) }).map(|b| IpAddr::V6(Ipv6Addr::from(b))) }
            else { None };
        if let Some(ip) = ip && !is_loopback_or_unspecified(ip) { map.insert(inode, (ip, port)); }
    }
    map
}

#[cfg(target_os = "linux")]
fn collect_watched_pids(root_pid: u32) -> Vec<u32> {
    let (mut pids, mut seen, mut stack, mut used_children) = (vec![root_pid], HashSet::from([root_pid]), vec![root_pid], false);
    while let Some(pid) = stack.pop() {
        for t in std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten() {
            if let Ok(text) = std::fs::read_to_string(t.path().join("children")) {
                used_children = true;
                for c in text.split_whitespace().filter_map(|s| s.parse::<u32>().ok()) { if seen.insert(c) { pids.push(c); stack.push(c); } }
            }
        }
    }
    if !used_children && let Some(ps) = crate::memory::process_list() { pids.extend(crate::memory::descendants(root_pid, &[], &ps).into_iter().filter(|c| seen.insert(*c))); }
    pids
}
#[cfg(not(target_os = "linux"))]
fn collect_watched_pids(root_pid: u32) -> Vec<u32> {
    let mut pids = vec![root_pid];
    if let Some(ps) = crate::memory::process_list() { pids.extend(crate::memory::descendants(root_pid, &[], &ps)); }
    pids
}
#[cfg(target_os = "linux")] fn process_name(pid: u32) -> String { std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("pid-{pid}")) }
#[cfg(target_os = "linux")] fn read_process_io_bytes(pid: u32) -> Option<(u64, u64)> { std::fs::read_to_string(format!("/proc/{pid}/io")).ok().and_then(|t| parse_proc_io_bytes(&t)) }
#[cfg(target_os = "linux")]
fn inspect_external_sockets<F: Fn(u32) -> bool>(pids: &HashSet<u32>, names: &HashMap<u32, String>, is_tor: &F) -> Vec<NetworkExternalSocketDto> {
    let mut inodes = HashMap::new();
    for (p, v6, udp) in [("/proc/net/tcp", false, false), ("/proc/net/tcp6", true, false), ("/proc/net/udp", false, true), ("/proc/net/udp6", true, true)] {
        if let Ok(t) = std::fs::read_to_string(p) { inodes.extend(parse_proc_net_table(&t, v6, udp)); }
    }
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for &pid in pids {
        let (pn, tor_flag) = (pname(names, pid), is_tor(pid));
        for entry in std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten() {
            let Some(inode) = std::fs::read_link(entry.path()).ok().and_then(|l| l.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok()) else { continue; };
            if let Some(&(ip, port)) = inodes.get(&inode) && seen.insert((pid, ip, port)) { out.push(NetworkExternalSocketDto { pid, process_name: pn.clone(), remote_address: ip.to_string(), remote_port: port, is_tor: tor_flag }); }
        }
    }
    out
}

#[cfg(windows)]
fn with_process<T>(pid: u32, f: impl FnOnce(windows_sys::Win32::Foundation::HANDLE) -> Option<T>) -> Option<T> {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};
    unsafe { let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid); if h.is_null() { return None; } let out = f(h); CloseHandle(h); out }
}
#[cfg(windows)]
fn process_name(pid: u32) -> String {
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
    with_process(pid, |h| {
        let (mut buf, mut len) = ([0u16; 512], 512u32);
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &raw mut len) };
        (ok != 0 && len > 0).then(|| std::path::Path::new(&String::from_utf16_lossy(&buf[..len as usize])).file_name().and_then(|f| f.to_str()).map(str::to_string)).flatten()
    }).unwrap_or_else(|| format!("pid-{pid}"))
}
#[cfg(windows)]
fn read_process_io_bytes(pid: u32) -> Option<(u64, u64)> {
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS};
    with_process(pid, |h| unsafe { let mut io: IO_COUNTERS = std::mem::zeroed(); (GetProcessIoCounters(h, &raw mut io) != 0).then_some((io.ReadTransferCount, io.WriteTransferCount)) })
}
#[cfg(windows)]
fn inspect_external_sockets<F: Fn(u32) -> bool>(pids: &HashSet<u32>, names: &HashMap<u32, String>, is_tor: &F) -> Vec<NetworkExternalSocketDto> {
    #[repr(C)] #[derive(Clone, Copy)] struct Row4 { state: u32, _la: u32, _lp: u32, raddr: u32, rport: u32, pid: u32 }
    #[repr(C)] #[derive(Clone, Copy)] struct Row6 { _la: [u8; 16], _ls: u32, _lp: u32, raddr: [u8; 16], _rs: u32, rport: u32, state: u32, pid: u32 }
    #[link(name = "iphlpapi")] unsafe extern "system" { fn GetExtendedTcpTable(t: *mut u8, sz: *mut u32, ord: i32, af: u32, cls: u32, res: u32) -> u32; }
    fn for_rows<R: Copy>(af: u32, mut f: impl FnMut(R)) {
        let mut sz = 0u32;
        if unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &raw mut sz, 0, af, 5, 0) } != 122 || sz < 4 { return; }
        let (mut buf, mut cap) = (vec![0u8; sz as usize + 64], sz + 64);
        if unsafe { GetExtendedTcpTable(buf.as_mut_ptr(), &raw mut cap, 0, af, 5, 0) } != 0 || buf.len() < 4 { return; }
        let (n, rsz) = (u32::from_ne_bytes(buf[..4].try_into().unwrap_or([0; 4])) as usize, std::mem::size_of::<R>());
        for i in 0..n { if 4 + (i + 1) * rsz > buf.len() { break; } f(unsafe { std::ptr::read_unaligned(buf.as_ptr().add(4 + i * rsz).cast::<R>()) }); }
    }
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let mut push = |state: u32, pid: u32, ip: IpAddr, rport: u32| {
        let port = u16::from_be((rport & 0xffff) as u16);
        if matches!(state, 3..=5) && port > 0 && pids.contains(&pid) && !is_loopback_or_unspecified(ip) && seen.insert((pid, ip, port)) {
            out.push(NetworkExternalSocketDto { pid, process_name: pname(names, pid), remote_address: ip.to_string(), remote_port: port, is_tor: is_tor(pid) });
        }
    };
    for_rows::<Row4>(2, |r| push(r.state, r.pid, IpAddr::V4(Ipv4Addr::from(r.raddr.to_ne_bytes())), r.rport));
    for_rows::<Row6>(23, |r| push(r.state, r.pid, IpAddr::V6(Ipv6Addr::from(r.raddr)), r.rport));
    out
}

#[cfg(not(any(windows, target_os = "linux")))] fn process_name(pid: u32) -> String { format!("pid-{pid}") }
#[cfg(not(any(windows, target_os = "linux")))] fn read_process_io_bytes(_: u32) -> Option<(u64, u64)> { None }
#[cfg(not(any(windows, target_os = "linux")))] fn inspect_external_sockets<F: Fn(u32) -> bool>(_: &HashSet<u32>, _: &HashMap<u32, String>, _: &F) -> Vec<NetworkExternalSocketDto> { Vec::new() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proc_net_and_io_parsers_exclude_loopback_and_extract_endpoints() {
        let m = parse_proc_net_table("  sl local rem st tx rx tr tm r uid t inode\n  0: 0100007F:9C40 0100007F:1F90 01 0:0 0:0 0 1000 0 11111 1 0\n  1: 0A00020F:C350 01010101:01BB 01 0:0 0:0 0 1000 0 22222 1 0\n  2: 0A00020F:C351 01010101:01BB 06 0:0 0:0 0 1000 0 33333 1 0\n", false, false);
        assert!(!m.contains_key(&11111) && !m.contains_key(&33333) && m.get(&22222) == Some(&(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443)));
        assert_eq!(parse_proc_io_bytes("rchar: 4096\nwchar: 1024\nread_bytes: 1024\nwrite_bytes: 256\n"), Some((3072, 768)));
    }
    #[test]
    fn policy_verdict_flags_local_only_and_tor_only_leaks() {
        let dir = [NetworkExternalSocketDto { pid: 10, process_name: "cloak".into(), remote_address: "1.1.1.1".into(), remote_port: 443, is_tor: false }];
        let tor = [NetworkExternalSocketDto { pid: 11, process_name: "tor".into(), remote_address: "185.220.101.1".into(), remote_port: 9001, is_tor: true }];
        for (p, ts, tb, db, s, exp) in [(SecurityProfile::LocalOnly, "off", 0, 0, &[][..], "quiet"), (SecurityProfile::LocalOnly, "off", 0, 512, &dir[..], "localOnlyLeak"), (SecurityProfile::AnonCloud, "on", 1024, 0, &tor[..], "torActive"), (SecurityProfile::AnonCloud, "on", 1024, 256, &dir[..], "torOnlyDirectLeak"), (SecurityProfile::PrivateCloud, "off", 0, 256, &dir[..], "directActive")] {
            assert_eq!(evaluate_policy_verdict(p, ts, tb, db, s).0, exp);
        }
        assert_eq!((bytes_to_bps(5_000, Duration::from_secs(5)), bytes_to_bps(1_024, Duration::from_secs(1)), bytes_to_bps(500, Duration::from_millis(500))), (1_000, 1_024, 500));
        assert_eq!(evaluate_policy_verdict_with_context(SecurityProfile::LocalOnly, "off", 0, 4096, &dir[..], true, false, false, false).0, "authorizedProvisioning");
        assert_eq!(evaluate_policy_verdict_with_context(SecurityProfile::LocalOnly, "off", 0, 128, &dir[..], true, false, false, true).0, "offlineSessionLeak");
        assert_eq!(evaluate_policy_verdict_with_context(SecurityProfile::PrivateCloud, "off", 0, 512, &dir[..], false, true, false, false).0, "authorizedP2pTransfer");
        assert_eq!(evaluate_policy_verdict_with_context(SecurityProfile::PrivateCloud, "off", 0, 512, &dir[..], false, false, true, false).0, "authorizedModelSharing");
        assert_eq!(evaluate_policy_verdict_with_context(SecurityProfile::LocalOnly, "off", 0, 512, &dir[..], true, true, false, false).0, "localOnlyLeak");
    }
}
