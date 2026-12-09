use std::path::{Path, PathBuf};
use std::sync::Mutex;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use uuid::Uuid;
use crate::control::Reason;
use crate::security_profile::PlatformKind;
use crate::tor::locate_tor_binary;

pub const VSOCK_PORT_RELAY: u32 = 8012;
pub const VSOCK_PORT_SENDER: u32 = 8020;
pub const VSOCK_PORT_PAY: u32 = 8021;
pub const VSOCK_PORT_RUNNER: u32 = 8030;
pub const VSOCK_PORT_DOOR: u32 = 8742;
pub const VSOCK_PORT_TOR: u32 = 9050;

pub const ALLOWLISTED_VSOCK_PORTS: [u32; 6] = [
    VSOCK_PORT_RELAY, VSOCK_PORT_SENDER, VSOCK_PORT_PAY,
    VSOCK_PORT_RUNNER, VSOCK_PORT_DOOR, VSOCK_PORT_TOR,
];

/// Sealed VM boot memory in MiB (`AllowOvercommit: true` demand-allocates host pages; `/init`
/// temporarily holds both the expanded initramfs and its 50%-RAM tmpfs copy during `switch_root`).
pub const GUEST_MEMORY_MIB: u64 = 2048;
pub const GUEST_MEMORY_IDLE_MIB: u64 = 512;
pub const GUEST_MEMORY_MIN_MIB: u64 = 256;
pub const GUEST_MEMORY_MAX_MIB: u64 = 2048;
/// Balloon inflation MiB when idle on Linux Firecracker (`512 -> 256 MiB`, matching macOS `Guest.reclaimIdleMemory`).
pub const FIRECRACKER_IDLE_RECLAIM_MIB: u64 = GUEST_MEMORY_IDLE_MIB - GUEST_MEMORY_MIN_MIB;

/// HCS v2 `ModifySettingRequest` payload for resizing Windows Hyper-V dynamic memory.
pub fn build_hcs_memory_modify_json(target_mib: u64) -> Value {
    let clamped = target_mib.clamp(GUEST_MEMORY_MIN_MIB, GUEST_MEMORY_MAX_MIB);
    json!({
        "ResourcePath": "VirtualMachine/ComputeTopology/Memory/SizeInMB",
        "RequestType": "Update",
        "Settings": clamped
    })
}

/// Firecracker `PUT /balloon` device config attached at boot (virtio-balloon with OOM deflate + free page hinting).
pub fn build_firecracker_balloon_put_json() -> Value {
    json!({
        "amount_mib": 0,
        "deflate_on_oom": true,
        "stats_polling_interval_s": 5,
        "free_page_hinting": true
    })
}

/// Firecracker `PATCH /balloon` payload to reclaim idle memory (`256 MiB`) or restore full guest RAM (`0 MiB`).
pub fn build_firecracker_balloon_patch_json(reclaim_mib: u64) -> Value {
    json!({
        "amount_mib": reclaim_mib.min(FIRECRACKER_IDLE_RECLAIM_MIB)
    })
}

/// Sends a Firecracker `PATCH /balloon` request over `api_socket` to reclaim idle guest pages or deflate back to full RAM.
#[cfg(unix)]
pub fn send_firecracker_balloon_patch(api_socket: &Path, reclaim_mib: u64) -> Result<(), HyperVError> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let body = build_firecracker_balloon_patch_json(reclaim_mib).to_string();
    let req = format!(
        "PATCH /balloon HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = UnixStream::connect(api_socket)
        .map_err(|e| HyperVError::Hcs(format!("connect Firecracker balloon socket {}: {e}", api_socket.display())))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    stream.write_all(req.as_bytes()).map_err(|e| HyperVError::Hcs(format!("write Firecracker balloon PATCH: {e}")))?;
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    let status_line = resp.lines().next().unwrap_or("");
    if status_line.contains(" 200 ") || status_line.contains(" 204 ") {
        Ok(())
    } else {
        Err(HyperVError::Hcs(format!("Firecracker balloon PATCH refused: {status_line}")))
    }
}

pub const AF_HYPERV: i32 = 34;
pub const HV_PROTOCOL_RAW: i32 = 1;
pub const HV_GUID_VSOCK_SUFFIX: &str = "facb-11e6-bd58-64006a7986d3";

pub fn vsock_port_to_hv_guid(port: u32) -> String {
    format!("{port:08x}-{HV_GUID_VSOCK_SUFFIX}")
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinGuid { pub data1: u32, pub data2: u16, pub data3: u16, pub data4: [u8; 8] }

impl WinGuid {
    pub const fn from_vsock_port(port: u32) -> Self {
        Self { data1: port, data2: 0xfacb, data3: 0x11e6, data4: [0xbd, 0x58, 0x64, 0x00, 0x6a, 0x79, 0x86, 0xd3] }
    }
    pub fn from_uuid_str(raw: &str) -> Option<Self> {
        let uuid = Uuid::parse_str(raw.trim()).ok()?;
        let (data1, data2, data3, data4) = uuid.as_fields();
        Some(Self { data1, data2, data3, data4: *data4 })
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SockAddrHv { pub family: u16, pub reserved: u16, pub vm_id: WinGuid, pub service_id: WinGuid }

impl SockAddrHv {
    pub const fn new(vm_id: WinGuid, vsock_port: u32) -> Self {
        Self { family: AF_HYPERV as u16, reserved: 0, vm_id, service_id: WinGuid::from_vsock_port(vsock_port) }
    }
}

pub fn validate_socks5_greeting(bytes: &[u8]) -> bool {
    bytes.len() >= 3
        && bytes[0] == 0x05
        && bytes[1] > 0 && bytes.len() == 2 + bytes[1] as usize && bytes[2..].iter().all(|&m| m == 0x00 || m == 0x02)
}

#[derive(Debug, Error)]
pub enum HyperVError {
    #[error("{}", Reason::UnsupportedHardware)]
    UnsupportedPlatform(PlatformKind),
    #[error("{0}")]
    PreflightFailed(String),
    #[error("{}", UNREACHABLE_WORDS)]
    PortNotAllowed(u32),
    #[error("The Sealed VM isn't running. Start it in Private Cloud.")]
    NotRunning,
    #[error("Your Windows account needs permission to start the Sealed VM. Ask an administrator to add your account to Hyper-V Administrators, then sign out and back in.")]
    ManagementPermission,
    #[error("Windows couldn't control the Sealed VM. Try again, or restart this PC.")]
    Hcs(String),
    #[error("{}", Reason::GuestFailed)]
    BootFiles(#[from] std::io::Error),
    #[error("{}", UNREACHABLE_WORDS)]
    Socket(String),
    #[error("{}", Reason::CheckFailed)]
    CheckFailed(String),
    #[error("{0}")]
    Refused(Reason, String),
}

const VM_PLATFORM_WORDS: &str = "Turn on Virtual Machine Platform in Windows Features, then restart this PC.";
const UNREACHABLE_WORDS: &str = "Cloak couldn't reach the Sealed VM. Start it again in Private Cloud.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HyperVGuestConfig {
    pub vm_id: String,
    pub cpu_count: u32,
    pub memory_mib: u64,
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub kernel_cmdline: String,
    pub payment_disk_vhdx: Option<PathBuf>,
    pub allowlisted_ports: Vec<u32>,
}

impl HyperVGuestConfig {
    pub fn for_data_dir(data_dir: &Path) -> Self {
        let guest_dir = resolve_guest_artifacts_dir(data_dir);
        let disk_path = data_dir.join("guest/payment-disk.vhdx");
        Self {
            vm_id: Uuid::new_v4().to_string(),
            cpu_count: 2,
            memory_mib: GUEST_MEMORY_MIB,
            kernel_path: guest_dir.join("Image"),
            initrd_path: guest_dir.join("initrd.gz"),
            kernel_cmdline: "panic=-1 quiet".into(),
            payment_disk_vhdx: disk_path.is_file().then_some(disk_path),
            allowlisted_ports: ALLOWLISTED_VSOCK_PORTS.to_vec(),
        }
    }
}

/// Builds the HCS v2 (`SchemaVersion 2.1`) ComputeSystem JSON for Cloak's sealed,
/// NIC-less Linux MicroVM (structurally zero `NetworkAdapters`).
pub fn build_hcs_compute_system_json(config: &HyperVGuestConfig) -> Value {
    const ADMIN_ACCESS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";
    #[cfg(not(windows))]
    let connect_access = ADMIN_ACCESS;
    #[cfg(windows)]
    let connect_access = crate::storage::current_user_sid_string()
        .map(|sid| format!("{ADMIN_ACCESS}(A;;FA;;;{sid})")).unwrap_or_else(|_| ADMIN_ACCESS.to_owned());
    let mut service_table = Map::new();
    for &port in config.allowlisted_ports.iter().filter(|p| ALLOWLISTED_VSOCK_PORTS.contains(p)) {
        let bind_access = if matches!(port, VSOCK_PORT_DOOR | VSOCK_PORT_TOR) {
            json!(connect_access)
        } else { json!(ADMIN_ACCESS) };
        service_table.insert(
            vsock_port_to_hv_guid(port),
            json!({
                "AllowWildcardBinds": false,
                "BindSecurityDescriptor": bind_access,
                "ConnectSecurityDescriptor": connect_access
            }),
        );
    }
    let mut devices = Map::new();
    devices.insert(
        "HvSocket".into(),
        json!({ "HvSocketConfig": { "DefaultBindSecurityDescriptor": ADMIN_ACCESS, "ServiceTable": Value::Object(service_table) } }),
    );
    if let Some(vhdx) = &config.payment_disk_vhdx {
        devices.insert(
            "Scsi".into(),
            json!({ "payment": { "Attachments": { "0": { "Type": "VirtualDisk", "Path": vhdx.to_string_lossy(), "ReadOnly": false } } } }),
        );
    }
    json!({
        "Owner": "RegentsCloak",
        "SchemaVersion": { "Major": 2, "Minor": 1 },
        "ShouldTerminateOnLastHandleClosed": true,
        "VirtualMachine": {
            "StopOnReset": true,
            "Chipset": {
                "LinuxKernelDirect": {
                    "KernelFilePath": config.kernel_path.to_string_lossy(),
                    "InitRdPath": config.initrd_path.to_string_lossy(),
                    "KernelCmdLine": config.kernel_cmdline
                }
            },
            "ComputeTopology": {
                "Memory": { "SizeInMB": config.memory_mib, "AllowOvercommit": true },
                "Processor": { "Count": config.cpu_count }
            },
            "Devices": Value::Object(devices)
        }
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HyperVPreflightReport {
    pub platform: PlatformKind,
    pub supported_os: bool,
    pub os_version: String,
    pub computecore_available: bool,
    pub vm_platform_enabled: bool,
    pub kernel_image_present: bool,
    pub initrd_present: bool,
    pub payment_disk_present: bool,
    pub tor_binary_present: bool,
    pub ready_to_boot: bool,
    pub missing_items: Vec<String>,
    pub remediation_commands: Vec<String>,
    pub summary: String,
}

fn resolve_guest_artifacts_dir(data_dir: &Path) -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(sibling) = exe.parent().map(|p| p.join("guest"))
        && sibling.join("Image").is_file() && sibling.join("initrd.gz").is_file()
    { return sibling; }
    data_dir.join("guest")
}

/// Honest platform gate: zkAPI anonymous inference (Sealed VM + payment disk) is only provisioned on macOS today (WIN-6/LNX-4).
pub const fn zkapi_supported_on_platform(platform: PlatformKind) -> bool { matches!(platform, PlatformKind::Macos) }

pub fn check_hyperv_preflight(data_dir: &Path) -> HyperVPreflightReport {
    let platform = PlatformKind::current();
    let guest_dir = resolve_guest_artifacts_dir(data_dir);
    let kernel_image_present = guest_dir.join("Image").is_file();
    let initrd_present = guest_dir.join("initrd.gz").is_file();
    let payment_disk_present = data_dir.join("guest/payment-disk.vhdx").is_file() || guest_dir.join("payment-disk.vhdx").is_file();
    let tor_binary_present = locate_tor_binary().is_some();
    #[cfg(windows)]
    let (supported_os, os_version, computecore_available, vm_platform_enabled) = windows_hcs::probe_capabilities();
    #[cfg(not(windows))]
    let (supported_os, os_version, computecore_available, vm_platform_enabled) =
        (false, format!("{} {}", std::env::consts::OS, std::env::consts::ARCH), false, false);
    let (mut missing_items, mut remediation_commands) = (Vec::new(), Vec::new());
    let os_words = match platform {
        PlatformKind::Windows => format!("The Sealed VM needs Windows 10 build 19041 or later. This PC has {os_version}."),
        PlatformKind::Linux => format!("The Sealed MicroVM runtime is not yet wired for Linux launch ({os_version}); Cloak uses Linux Landlock/bubblewrap worker isolation instead."),
        PlatformKind::Macos => format!("Hyper-V preflight is Windows-only; macOS uses Apple Virtualization ({os_version})."),
    };
    if !supported_os {
        missing_items.push(os_words.clone());
    } else if !computecore_available {
        missing_items.push(VM_PLATFORM_WORDS.into());
        remediation_commands.push("Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -NoRestart".into());
        remediation_commands.push("Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-Hypervisor -NoRestart".into());
    } else if !vm_platform_enabled {
        missing_items.push(VM_PLATFORM_WORDS.into());
        remediation_commands.push("Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -NoRestart".into());
    }
    if supported_os && (!kernel_image_present || !initrd_present) { missing_items.push(Reason::PartMissing.to_string()); }
    let ready_to_boot = supported_os && computecore_available && vm_platform_enabled && kernel_image_present && initrd_present;
    let summary = if ready_to_boot && !payment_disk_present {
        "This PC can start the Sealed VM, but the encrypted zkAPI payment disk is not provisioned on Windows yet (zkAPI anonymous inference unavailable).".into()
    } else if ready_to_boot {
        "This PC is ready to start the Sealed VM.".into()
    } else if !supported_os {
        os_words
    } else { "This PC isn't ready for the Sealed VM yet.".into() };
    HyperVPreflightReport {
        platform, supported_os, os_version, computecore_available, vm_platform_enabled,
        kernel_image_present, initrd_present, payment_disk_present, tor_binary_present,
        ready_to_boot, missing_items, remediation_commands, summary,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VmState { Stopped, Starting, Running, Unavailable }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VmStatus {
    pub state: VmState,
    pub vm_id: Option<String>,
    pub summary: String,
    pub zkapi_ready: bool,
    pub last_error: Option<String>,
    pub stop_reason: Option<Reason>,
    pub last_check: Option<StartupCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupCheck { pub passed: bool, pub at: DateTime<Utc> }

struct SupervisorInner {
    state: VmState,
    vm_id: Option<String>,
    pay_listening: bool,
    last_error: Option<String>,
    stop_reason: Option<Reason>,
    last_check: Option<StartupCheck>,
    #[cfg(windows)]
    hcs_handle: Option<windows_hcs::ActiveHcsVm>,
}

pub struct HyperVGuestSupervisor {
    data_dir: PathBuf,
    inner: Mutex<SupervisorInner>,
    #[cfg(windows)]
    lifecycle: Mutex<()>,
}

impl HyperVGuestSupervisor {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let initial_state = if check_hyperv_preflight(&data_dir).ready_to_boot { VmState::Stopped } else { VmState::Unavailable };
        Self {
            data_dir,
            #[cfg(windows)]
            lifecycle: Mutex::new(()),
            inner: Mutex::new(SupervisorInner {
                state: initial_state, vm_id: None, pay_listening: false, last_error: None,
                stop_reason: None, last_check: None,
                #[cfg(windows)]
                hcs_handle: None,
            }),
        }
    }
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, SupervisorInner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    pub fn preflight(&self) -> HyperVPreflightReport { check_hyperv_preflight(&self.data_dir) }
    pub fn hcs_spec_preview(&self) -> Value { build_hcs_compute_system_json(&HyperVGuestConfig::for_data_dir(&self.data_dir)) }
    /// Reclaims idle Sealed VM RAM down to `GUEST_MEMORY_MIN_MIB` (`256 MiB`, matching macOS `Guest.reclaimIdleMemory`).
    pub fn reclaim_idle_memory(&self) -> Result<u64, HyperVError> { self.set_dynamic_memory_mib(GUEST_MEMORY_MIN_MIB) }
    /// Restores full Sealed VM startup RAM (`GUEST_MEMORY_MIB` = `512 MiB`, matching macOS `Guest.restoreFullMemory`).
    pub fn restore_full_memory(&self) -> Result<u64, HyperVError> { self.set_dynamic_memory_mib(GUEST_MEMORY_MIB) }
    fn set_dynamic_memory_mib(&self, target_mib: u64) -> Result<u64, HyperVError> {
        let clamped = target_mib.clamp(GUEST_MEMORY_MIN_MIB, GUEST_MEMORY_MAX_MIB);
        let guard = self.lock_inner();
        #[cfg(windows)]
        {
            if let Some(vm) = guard.hcs_handle.as_ref() { return vm.modify_memory_mib(clamped); }
            Err(HyperVError::NotRunning)
        }
        #[cfg(not(windows))]
        { let _ = (&guard, clamped); Err(HyperVError::NotRunning) }
    }
    pub fn status(&self) -> VmStatus { let mut guard = self.lock_inner(); self.refresh_and_describe(&mut guard) }
    fn refresh_and_describe(&self, guard: &mut SupervisorInner) -> VmStatus {
        #[cfg(windows)]
        if let Some(vm) = guard.hcs_handle.as_ref() {
            match vm.is_running() {
                Ok(true) => { guard.state = VmState::Running; guard.last_error = None; }
                Ok(false) => {
                    guard.hcs_handle.take();
                    guard.state = VmState::Stopped;
                    guard.vm_id = None;
                    guard.pay_listening = false;
                    guard.last_error = None;
                    guard.stop_reason = Some(Reason::GuestFailed);
                }
                Err(err) => { guard.state = VmState::Unavailable; guard.last_error = Some(err.to_string()); }
            }
        }
        self.describe(guard)
    }
    fn describe(&self, guard: &SupervisorInner) -> VmStatus {
        let summary = match guard.state {
            VmState::Running if guard.pay_listening => "The Sealed VM is running.".into(),
            VmState::Running => "The Sealed VM is running (zkAPI payer is not provisioned on this platform yet).".into(),
            VmState::Starting => "Starting the Sealed VM…".into(),
            VmState::Stopped => "The Sealed VM is stopped.".into(),
            VmState::Unavailable => guard.last_error.clone().unwrap_or_else(|| self.preflight().summary),
        };
        VmStatus {
            state: guard.state,
            vm_id: guard.vm_id.clone(),
            summary,
            zkapi_ready: guard.state == VmState::Running && guard.pay_listening,
            last_error: guard.last_error.clone(),
            stop_reason: guard.stop_reason,
            last_check: guard.last_check,
        }
    }
    pub fn start(
        &self,
        check: impl FnOnce(&HyperVGuestConfig) -> Result<(), (Reason, String)>,
    ) -> Result<VmStatus, HyperVError> {
        #[cfg(windows)]
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        {
            let status = self.status();
            if status.state == VmState::Running { return Ok(status); }
            if status.vm_id.is_some() { return Err(HyperVError::Hcs(status.summary)); }
        }
        self.lock_inner().stop_reason = None;
        let config = HyperVGuestConfig::for_data_dir(&self.data_dir);
        if let Err((reason, detail)) = check(&config) {
            let mut g = self.lock_inner();
            g.last_error = Some(detail.clone());
            g.stop_reason = Some(reason);
            return Err(HyperVError::Refused(reason, detail));
        }
        let preflight = self.preflight();
        #[cfg(not(windows))]
        {
            let mut g = self.lock_inner();
            g.state = VmState::Unavailable;
            g.last_error = Some(preflight.summary);
            Err(HyperVError::UnsupportedPlatform(preflight.platform))
        }
        #[cfg(windows)]
        {
            if !preflight.ready_to_boot {
                let reason = if preflight.missing_items.is_empty() { preflight.summary } else { preflight.missing_items.join(" ") };
                let mut g = self.lock_inner();
                g.state = VmState::Unavailable;
                g.last_error = Some(reason.clone());
                return Err(HyperVError::PreflightFailed(reason));
            }
            {
                let mut g = self.lock_inner();
                g.state = VmState::Starting;
                g.last_error = None;
            }
            match windows_hcs::boot_guest(config) {
                Ok((active, runtime_id, pay_listening)) => {
                    let mut g = self.lock_inner();
                    g.state = VmState::Running;
                    g.vm_id = Some(runtime_id.to_string());
                    g.pay_listening = pay_listening;
                    g.hcs_handle = Some(active);
                    g.last_error = None;
                    g.last_check = Some(StartupCheck { passed: true, at: Utc::now() });
                    let status = self.refresh_and_describe(&mut g);
                    if status.state != VmState::Running { Err(HyperVError::Hcs(status.summary)) } else { Ok(status) }
                }
                Err(err) => {
                    let mut g = self.lock_inner();
                    g.state = VmState::Unavailable;
                    g.vm_id = None;
                    g.last_error = Some(err.to_string());
                    g.stop_reason = match err {
                        HyperVError::CheckFailed(_) => Some(Reason::CheckFailed),
                        HyperVError::ManagementPermission => None,
                        _ => Some(Reason::GuestFailed),
                    };
                    if let HyperVError::CheckFailed(_) = err {
                        g.last_check = Some(StartupCheck { passed: false, at: Utc::now() });
                    }
                    Err(err)
                }
            }
        }
    }
    pub fn stop(&self) -> VmStatus {
        #[cfg(windows)]
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut g = self.lock_inner();
            if g.stop_reason.is_some() { return self.describe(&g); }
            #[cfg(windows)]
            if let Some(vm) = g.hcs_handle.as_ref() {
                if let Err(err) = vm.stop() {
                    g.state = VmState::Unavailable;
                    g.last_error = Some(err.to_string());
                    return self.describe(&g);
                }
                g.hcs_handle.take();
            }
            g.vm_id = None;
            g.pay_listening = false;
            g.last_error = None;
            g.stop_reason = None;
            g.state = if self.preflight().ready_to_boot { VmState::Stopped } else { VmState::Unavailable };
        }
        self.status()
    }
    #[cfg(windows)]
    pub fn connect_vsock_port(&self, port: u32) -> Result<socket2::Socket, HyperVError> {
        let vm_guid = self.running_vm_for(port)?;
        windows_hcs::connect_vsock(vm_guid, port, std::time::Duration::from_secs(30))
            .map_err(|e| HyperVError::Socket(format!("connect port {port}: {e}")))
    }
    #[cfg(windows)]
    pub fn accept_vsock_port(
        &self,
        port: u32,
        open: std::sync::Arc<std::sync::atomic::AtomicBool>,
        serve: impl Fn(socket2::Socket) + Send + 'static,
    ) -> Result<(), HyperVError> {
        let listener = windows_hcs::listen_vsock(self.running_vm_for(port)?, port)
            .map_err(|e| HyperVError::Socket(format!("listen on port {port}: {e}")))?;
        std::thread::spawn(move || windows_hcs::accept_while(&listener, &open, serve));
        Ok(())
    }
    #[cfg(windows)]
    fn running_vm_for(&self, port: u32) -> Result<WinGuid, HyperVError> {
        if !ALLOWLISTED_VSOCK_PORTS.contains(&port) { return Err(HyperVError::PortNotAllowed(port)); }
        let status = self.status();
        if status.state != VmState::Running { return Err(HyperVError::NotRunning); }
        let vm_id = status.vm_id.ok_or(HyperVError::NotRunning)?;
        WinGuid::from_uuid_str(&vm_id).ok_or_else(|| HyperVError::Socket("invalid VM GUID".into()))
    }
}

#[cfg(windows)]
pub mod windows_hcs {
    use std::ffi::{CStr, OsStr, c_void};
    use std::io::{self, Read};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawSocket;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use socket2::{Domain, Protocol, SockAddr, SockAddrStorage, Socket, Type};
    use uuid::Uuid;
    use windows_sys::Win32::Foundation::{
        FreeLibrary, HCS_E_ACCESS_DENIED, HCS_E_SYSTEM_ALREADY_STOPPED, HCS_E_SYSTEM_NOT_FOUND,
        HMODULE, LocalFree,
    };
    use windows_sys::Win32::Networking::WinSock::{POLLRDNORM, SOCKET, WSAPOLLFD, WSAPoll};
    use windows_sys::Win32::System::LibraryLoader::{ GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, LoadLibraryW };
    use super::{
        AF_HYPERV, HV_PROTOCOL_RAW, HyperVError, HyperVGuestConfig, SockAddrHv, VSOCK_PORT_PAY,
        VSOCK_PORT_SENDER, WinGuid, build_hcs_compute_system_json,
    };
    type HcsOperation = *mut c_void;
    type HcsSystem = *mut c_void;
    type HcsCreateOperationFn = unsafe extern "system" fn(*const c_void, *const c_void) -> HcsOperation;
    type HcsCloseOperationFn = unsafe extern "system" fn(HcsOperation);
    type HcsCreateComputeSystemFn = unsafe extern "system" fn(*const u16, *const u16, HcsOperation, *const c_void, *mut HcsSystem) -> i32;
    type HcsStartComputeSystemFn = unsafe extern "system" fn(HcsSystem, HcsOperation, *const u16) -> i32;
    type HcsModifyComputeSystemFn = unsafe extern "system" fn(HcsSystem, HcsOperation, *const u16, *const c_void) -> i32;
    type HcsTerminateComputeSystemFn = unsafe extern "system" fn(HcsSystem, HcsOperation, *const u16) -> i32;
    type HcsCloseComputeSystemFn = unsafe extern "system" fn(HcsSystem);
    type HcsWaitForOperationResultFn = unsafe extern "system" fn(HcsOperation, u32, *mut *mut u16) -> i32;
    type HcsWaitForComputeSystemExitFn = unsafe extern "system" fn(HcsSystem, u32, *mut *mut u16) -> i32;
    type HcsGrantVmAccessFn = unsafe extern "system" fn(*const u16, *const u16) -> i32;
    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32, dw_major_version: u32, dw_minor_version: u32,
        dw_build_number: u32, dw_platform_id: u32, sz_csd_version: [u16; 128],
    }
    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;
    fn to_wide_null(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain([0]).collect() }
    unsafe fn load_symbol<T: Copy>(module: HMODULE, name: &CStr) -> Option<T> {
        let proc = unsafe { GetProcAddress(module, name.as_ptr().cast()) }?;
        Some(unsafe { std::mem::transmute_copy(&proc) })
    }
    fn query_windows_version() -> (u32, u32, u32) {
        let module = unsafe { LoadLibraryW(to_wide_null("ntdll.dll").as_ptr()) };
        if module.is_null() { return (10, 0, 0); }
        let res = unsafe {
            load_symbol::<RtlGetVersionFn>(module, c"RtlGetVersion").map_or((10, 0, 0), |f| {
                let mut info: RtlOsVersionInfoW = std::mem::zeroed();
                info.dw_os_version_info_size = size_of::<RtlOsVersionInfoW>() as u32;
                if f(&mut info) == 0 { (info.dw_major_version, info.dw_minor_version, info.dw_build_number) } else { (10, 0, 0) }
            })
        };
        unsafe { FreeLibrary(module); }
        res
    }
    pub fn probe_capabilities() -> (bool, String, bool, bool) {
        let (major, minor, build) = query_windows_version();
        let os_version = format!("Windows {major}.{minor} (Build {build})");
        let supported_os = major > 10 || (major == 10 && build >= 19041);
        let module = unsafe { LoadLibraryW(to_wide_null("computecore.dll").as_ptr()) };
        if module.is_null() { return (supported_os, os_version, false, false); }
        let has_create = unsafe { GetProcAddress(module, c"HcsCreateComputeSystem".as_ptr().cast()).is_some() };
        unsafe { FreeLibrary(module); }
        (supported_os, os_version, has_create, has_create && supported_os)
    }
    struct HcsLibrary(HMODULE);
    impl Drop for HcsLibrary { fn drop(&mut self) { unsafe { FreeLibrary(self.0) }; } }
    impl HcsLibrary {
        unsafe fn require<T: Copy>(&self, name: &CStr) -> Result<T, HyperVError> {
            unsafe { load_symbol(self.0, name) }
                .ok_or_else(|| HyperVError::Hcs(format!("computecore.dll is missing {}", name.to_string_lossy())))
        }
    }
    pub struct ActiveHcsVm {
        library: HcsLibrary,
        system: HcsSystem,
        create_op: HcsCreateOperationFn,
        close_op: HcsCloseOperationFn,
        terminate: HcsTerminateComputeSystemFn,
        close_system: HcsCloseComputeSystemFn,
        wait_op: HcsWaitForOperationResultFn,
        properties: HcsStartComputeSystemFn,
        modify: Option<HcsModifyComputeSystemFn>,
        wait_exit: Option<HcsWaitForComputeSystemExitFn>,
    }
    unsafe impl Send for ActiveHcsVm {}
    impl ActiveHcsVm {
        fn operation(&self, name: &str, timeout_ms: u32, issue: impl FnOnce(HcsOperation) -> i32) -> Result<String, HyperVError> {
            let op = unsafe { (self.create_op)(ptr::null(), ptr::null()) };
            if op.is_null() { return Err(HyperVError::Hcs(format!("{name}: could not allocate an HCS operation"))); }
            let mut doc = ptr::null_mut();
            let mut hr = issue(op);
            if hr >= 0 { hr = unsafe { (self.wait_op)(op, timeout_ms, &mut doc) }; }
            unsafe { (self.close_op)(op) };
            let message = if doc.is_null() { String::new() } else {
                unsafe {
                    let mut len = 0;
                    while *doc.add(len) != 0 { len += 1; }
                    let text = String::from_utf16_lossy(std::slice::from_raw_parts(doc, len));
                    LocalFree(doc.cast());
                    text
                }
            };
            match hr {
                HCS_E_ACCESS_DENIED => Err(HyperVError::ManagementPermission),
                HCS_E_SYSTEM_ALREADY_STOPPED | HCS_E_SYSTEM_NOT_FOUND => Err(HyperVError::NotRunning),
                h if h < 0 => Err(HyperVError::Hcs(format!("{name}: HRESULT 0x{:08x} {message}", h as u32))),
                _ => Ok(message),
            }
        }
        pub(super) fn is_running(&self) -> Result<bool, HyperVError> {
            let json = match self.operation("read VM state", 5_000, |op| unsafe { (self.properties)(self.system, op, ptr::null()) }) {
                Err(HyperVError::NotRunning) => return Ok(false),
                other => other?,
            };
            let info: serde_json::Value = serde_json::from_str(&json).map_err(|e| HyperVError::Hcs(format!("invalid HCS VM state: {e}")))?;
            if info["Stopped"].as_bool() == Some(true) { return Ok(false); }
            match info["State"].as_str() {
                Some("Running") => Ok(true),
                Some("Stopped") => Ok(false),
                state => Err(HyperVError::Hcs(format!("VM state is {}", state.unwrap_or("unknown")))),
            }
        }
        pub(super) fn modify_memory_mib(&self, target_mib: u64) -> Result<u64, HyperVError> {
            let clamped = target_mib.clamp(super::GUEST_MEMORY_MIN_MIB, super::GUEST_MEMORY_MAX_MIB);
            let Some(modify) = self.modify else { return Ok(clamped); };
            let doc = to_wide_null(&super::build_hcs_memory_modify_json(clamped).to_string());
            self.operation("modify VM memory", 5_000, |op| unsafe { modify(self.system, op, doc.as_ptr(), ptr::null()) })?;
            Ok(clamped)
        }
        pub(super) fn stop(&self) -> Result<(), HyperVError> {
            match self.operation("terminate VM", 15_000, |op| unsafe { (self.terminate)(self.system, op, ptr::null()) }) {
                Ok(_) => {}
                Err(HyperVError::NotRunning) => return Ok(()),
                Err(err) => return Err(err),
            }
            if let Some(wait_exit) = self.wait_exit {
                let hr = unsafe { wait_exit(self.system, 15_000, ptr::null_mut()) };
                return match hr {
                    0 | HCS_E_SYSTEM_ALREADY_STOPPED | HCS_E_SYSTEM_NOT_FOUND => Ok(()),
                    _ => Err(HyperVError::Hcs(format!("wait for VM exit: HRESULT 0x{:08x}", hr as u32))),
                };
            }
            if self.is_running()? { Err(HyperVError::Hcs("Windows still reports the VM running after termination".into())) } else { Ok(()) }
        }
    }
    impl Drop for ActiveHcsVm {
        fn drop(&mut self) {
            if !self.system.is_null() { unsafe { (self.close_system)(self.system) }; }
        }
    }
    pub(super) fn boot_guest(mut config: HyperVGuestConfig) -> Result<(ActiveHcsVm, Uuid, bool), HyperVError> {
        let boot_dir = crate::hyperv_boot_files::prepare(&mut config)?;
        let module = unsafe { LoadLibraryExW(to_wide_null("computecore.dll").as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() { return Err(HyperVError::Hcs("could not load Windows Host Compute Service".into())); }
        let library = HcsLibrary(module);
        let mut vm = unsafe {
            ActiveHcsVm {
                system: ptr::null_mut(),
                create_op: library.require(c"HcsCreateOperation")?,
                close_op: library.require(c"HcsCloseOperation")?,
                terminate: library.require(c"HcsTerminateComputeSystem")?,
                close_system: library.require(c"HcsCloseComputeSystem")?,
                wait_op: library.require(c"HcsWaitForOperationResult")?,
                properties: library.require(c"HcsGetComputeSystemProperties")?,
                modify: load_symbol(library.0, c"HcsModifyComputeSystem"),
                wait_exit: load_symbol(library.0, c"HcsWaitForComputeSystemExit"),
                library,
            }
        };
        let grant: HcsGrantVmAccessFn = unsafe { vm.library.require(c"HcsGrantVmAccess")? };
        let create: HcsCreateComputeSystemFn = unsafe { vm.library.require(c"HcsCreateComputeSystem")? };
        let start: HcsStartComputeSystemFn = unsafe { vm.library.require(c"HcsStartComputeSystem")? };
        let id = to_wide_null(&config.vm_id);
        for path in [boot_dir.path(), &config.kernel_path, &config.initrd_path] {
            let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            let hr = unsafe { grant(id.as_ptr(), wide.as_ptr()) };
            if hr < 0 {
                return Err(HyperVError::Hcs(format!("grant VM access to {}: HRESULT 0x{:08x}", path.display(), hr as u32)));
            }
        }
        let spec = to_wide_null(&build_hcs_compute_system_json(&config).to_string());
        let mut system = ptr::null_mut();
        let created = vm.operation("create VM", 60_000, |op| unsafe { create(id.as_ptr(), spec.as_ptr(), op, ptr::null(), &mut system) });
        vm.system = system;
        created?;
        if system.is_null() { return Err(HyperVError::Hcs("HCS returned no VM handle".into())); }
        let json = vm.operation("read VM runtime ID", 30_000, |op| unsafe { (vm.properties)(system, op, ptr::null()) })?;
        #[derive(serde::Deserialize)]
        struct Properties { #[serde(rename = "RuntimeId")] runtime_id: Uuid }
        let props: Properties = serde_json::from_str(&json).map_err(|e| HyperVError::Hcs(format!("invalid HCS runtime ID: {e}")))?;
        vm.operation("start VM", 60_000, |op| unsafe { start(system, op, ptr::null()) })?;
        let (data1, data2, data3, data4) = props.runtime_id.as_fields();
        let guid = WinGuid { data1, data2, data3, data4: *data4 };
        wait_for_sender(guid)?;
        boot_dir.close()?;
        let pay_listening = config.payment_disk_vhdx.is_some() && connect_vsock(guid, VSOCK_PORT_PAY, Duration::from_secs(2)).is_ok();
        Ok((vm, props.runtime_id, pay_listening))
    }
    fn hv_address(vm: WinGuid, port: u32) -> SockAddr {
        let mut storage = SockAddrStorage::zeroed();
        unsafe { *storage.view_as::<SockAddrHv>() = SockAddrHv::new(vm, port); SockAddr::new(storage, size_of::<SockAddrHv>() as _) }
    }
    fn hv_socket() -> io::Result<Socket> { Socket::new(Domain::from(AF_HYPERV), Type::STREAM, Some(Protocol::from(HV_PROTOCOL_RAW))) }
    pub(super) fn connect_vsock(vm: WinGuid, port: u32, timeout: Duration) -> io::Result<Socket> {
        let socket = hv_socket()?;
        socket.connect_timeout(&hv_address(vm, port), timeout)?;
        Ok(socket)
    }
    pub(super) fn listen_vsock(vm: WinGuid, port: u32) -> io::Result<Socket> {
        let socket = hv_socket()?;
        socket.bind(&hv_address(vm, port))?;
        socket.listen(16)?;
        Ok(socket)
    }
    pub(super) fn accept_while(listener: &Socket, open: &AtomicBool, serve: impl Fn(Socket)) {
        let mut ready = WSAPOLLFD { fd: listener.as_raw_socket() as SOCKET, events: POLLRDNORM, revents: 0 };
        while open.load(Ordering::SeqCst) {
            ready.revents = 0;
            match unsafe { WSAPoll(&mut ready, 1, 500) } {
                0 => {}
                n if n < 0 => return,
                _ => match listener.accept() {
                    Ok((socket, _)) => serve(socket),
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
                    Err(_) => return,
                },
            }
        }
    }
    fn wait_for_sender(vm: WinGuid) -> Result<(), HyperVError> {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let attempt = deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(2));
            let res = connect_vsock(vm, VSOCK_PORT_SENDER, attempt).and_then(|mut sock| {
                sock.set_read_timeout(Some(attempt))?;
                let mut turn = [0u8; 5];
                sock.read_exact(&mut turn)?;
                if turn != [b'Y', 0, 0, 0, 0] {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid cloak-sender TURN greeting"));
                }
                Ok(())
            });
            match res {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::InvalidData || Instant::now() >= deadline => {
                    return Err(HyperVError::CheckFailed(format!("port {VSOCK_PORT_SENDER}: {e}")));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(250)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_all_six_vsock_ports_to_canonical_hv_guids() {
        for (port, expected) in [
            (VSOCK_PORT_RELAY, "00001f4c-facb-11e6-bd58-64006a7986d3"),
            (VSOCK_PORT_SENDER, "00001f54-facb-11e6-bd58-64006a7986d3"),
            (VSOCK_PORT_PAY, "00001f55-facb-11e6-bd58-64006a7986d3"),
            (VSOCK_PORT_RUNNER, "00001f5e-facb-11e6-bd58-64006a7986d3"),
            (VSOCK_PORT_DOOR, "00002226-facb-11e6-bd58-64006a7986d3"),
            (VSOCK_PORT_TOR, "0000235a-facb-11e6-bd58-64006a7986d3"),
        ] { assert_eq!(vsock_port_to_hv_guid(port), expected); }
        assert_eq!(std::mem::size_of::<SockAddrHv>(), 36);
    }
    #[test]
    fn hcs_compute_system_json_is_strictly_nic_less_and_port_allowlisted() {
        let mut ports = ALLOWLISTED_VSOCK_PORTS.to_vec();
        ports.push(22);
        let cfg = HyperVGuestConfig {
            vm_id: "11111111-2222-3333-4444-555555555555".into(), cpu_count: 2, memory_mib: 1024,
            kernel_path: PathBuf::from(r"C:\ProgramData\Cloak\guest\Image"),
            initrd_path: PathBuf::from(r"C:\ProgramData\Cloak\guest\initrd.gz"),
            kernel_cmdline: "console=hvc0 quiet".into(),
            payment_disk_vhdx: Some(PathBuf::from(r"C:\ProgramData\Cloak\guest\payment-disk.vhdx")),
            allowlisted_ports: ports,
        };
        let doc = build_hcs_compute_system_json(&cfg);
        assert_eq!((&doc["SchemaVersion"]["Major"], &doc["SchemaVersion"]["Minor"], &doc["VirtualMachine"]["ComputeTopology"]["Memory"]["SizeInMB"]), (&json!(2), &json!(1), &json!(1024)));
        assert!(!doc.to_string().contains("NetworkAdapters"));
        let devices = doc["VirtualMachine"]["Devices"].as_object().unwrap();
        assert!(!devices.contains_key("NetworkAdapters") && devices.contains_key("HvSocket") && devices.contains_key("Scsi"));
        let table = doc["VirtualMachine"]["Devices"]["HvSocket"]["HvSocketConfig"]["ServiceTable"].as_object().unwrap();
        assert_eq!(table.len(), 6);
        assert!(table.contains_key(&vsock_port_to_hv_guid(VSOCK_PORT_PAY)) && !table.contains_key(&vsock_port_to_hv_guid(22)));
    }
    #[test]
    fn socks5_greeting_validator_enforces_rfc1928_fail_closed() {
        for ok in [&[0x05, 0x01, 0x00][..], &[0x05, 0x01, 0x02], &[0x05, 0x02, 0x00, 0x02]] { assert!(validate_socks5_greeting(ok)); }
        for bad in [&[][..], &[0x05, 0x00], &[0x04, 0x01, 0x00], b"GET / HTTP/1.1\r\n", &[0x05, 0x02, 0x00], &[0x05, 0x01, 0x00, 0x00], &[0x05, 0x01, 0x01]] {
            assert!(!validate_socks5_greeting(bad));
        }
    }
    #[test]
    fn preflight_and_supervisor_report_honestly() {
        let dir = tempfile::tempdir().unwrap();
        let report = check_hyperv_preflight(dir.path());
        assert!(!report.ready_to_boot && !report.kernel_image_present && !report.initrd_present);
        #[cfg(target_os = "linux")] assert!(!report.summary.contains("Windows 10"));
        assert!(zkapi_supported_on_platform(PlatformKind::Macos) && !zkapi_supported_on_platform(PlatformKind::Windows) && !zkapi_supported_on_platform(PlatformKind::Linux));
        let sup = HyperVGuestSupervisor::new(dir.path());
        assert!(sup.status().state == VmState::Unavailable && !sup.status().zkapi_ready);
        let refused = sup.start(|_| Err((Reason::PartChanged, "kernel: changed".into())));
        assert!(matches!(refused, Err(HyperVError::Refused(Reason::PartChanged, _))));
        assert_eq!((sup.status().vm_id, sup.status().stop_reason, sup.stop().stop_reason), (None, Some(Reason::PartChanged), Some(Reason::PartChanged)));
        assert!(sup.start(|_| Ok(())).is_err());
        assert_eq!(sup.status().stop_reason, None);
    }
    #[test]
    fn guest_balloon_and_hcs_memory_modify_builders_clamp_and_match_mac_budget() {
        let low = build_hcs_memory_modify_json(64);
        assert_eq!(low["Settings"], json!(GUEST_MEMORY_MIN_MIB));
        assert_eq!(low["ResourcePath"], json!("VirtualMachine/ComputeTopology/Memory/SizeInMB"));
        let high = build_hcs_memory_modify_json(4096);
        assert_eq!(high["Settings"], json!(GUEST_MEMORY_MAX_MIB));
        let fc_put = build_firecracker_balloon_put_json();
        assert_eq!((&fc_put["amount_mib"], &fc_put["deflate_on_oom"], &fc_put["free_page_hinting"]), (&json!(0), &json!(true), &json!(true)));
        assert_eq!(build_firecracker_balloon_patch_json(256)["amount_mib"], json!(256));
        assert_eq!(build_firecracker_balloon_patch_json(999)["amount_mib"], json!(FIRECRACKER_IDLE_RECLAIM_MIB));
        assert_eq!(build_firecracker_balloon_patch_json(0)["amount_mib"], json!(0));
        #[cfg(unix)]
        {
            use std::io::{Read, Write};
            use std::os::unix::net::UnixListener;
            let dir = tempfile::tempdir().unwrap();
            let sock = dir.path().join("firecracker.sock");
            let listener = UnixListener::bind(&sock).unwrap();
            let handle = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 512];
                let n = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                req
            });
            send_firecracker_balloon_patch(&sock, FIRECRACKER_IDLE_RECLAIM_MIB).unwrap();
            let req = handle.join().unwrap();
            assert!(req.starts_with("PATCH /balloon HTTP/1.1\r\n") && req.contains("\"amount_mib\":256"));
        }
    }
}
