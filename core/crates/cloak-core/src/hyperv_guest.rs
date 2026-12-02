use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;
use uuid::Uuid;

use crate::security_profile::PlatformKind;
use crate::tor::locate_tor_binary;

/// Exact guest `vsock` port table matching `CloakHost` on macOS (`v0.6.4`).
pub const VSOCK_PORT_RELAY: u32 = 8012;
pub const VSOCK_PORT_SENDER: u32 = 8020;
pub const VSOCK_PORT_PAY: u32 = 8021;
pub const VSOCK_PORT_RUNNER: u32 = 8030;
pub const VSOCK_PORT_DOOR: u32 = 8742;
pub const VSOCK_PORT_TOR: u32 = 9050;

/// Strict allowlist of the ONLY 6 `vsock` / `AF_HYPERV` ports permitted across the guest boundary.
pub const ALLOWLISTED_VSOCK_PORTS: [u32; 6] = [
    VSOCK_PORT_RELAY,
    VSOCK_PORT_SENDER,
    VSOCK_PORT_PAY,
    VSOCK_PORT_RUNNER,
    VSOCK_PORT_DOOR,
    VSOCK_PORT_TOR,
];

/// Win32 address family constant for Hyper-V sockets (`AF_HYPERV`).
pub const AF_HYPERV: i32 = 34;
/// Win32 protocol constant for raw Hyper-V stream sockets (`HV_PROTOCOL_RAW`).
pub const HV_PROTOCOL_RAW: i32 = 1;

/// Microsoft's `HV_GUID_VSOCK_TEMPLATE` suffix (`00000000-facb-11e6-bd58-64006a7986d3`).
pub const HV_GUID_VSOCK_SUFFIX: &str = "facb-11e6-bd58-64006a7986d3";

/// Maps a Linux `vsock` port number to its canonical Windows Hyper-V socket service GUID
/// (`{port:08x}-facb-11e6-bd58-64006a7986d3`).
pub fn vsock_port_to_hv_guid(port: u32) -> String {
    format!("{port:08x}-{HV_GUID_VSOCK_SUFFIX}")
}

/// Windows binary `GUID` layout (`Data1: u32, Data2: u16, Data3: u16, Data4: [u8; 8]`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl WinGuid {
    pub const fn from_vsock_port(port: u32) -> Self {
        Self {
            data1: port,
            data2: 0xfacb,
            data3: 0x11e6,
            data4: [0xbd, 0x58, 0x64, 0x00, 0x6a, 0x79, 0x86, 0xd3],
        }
    }

    pub fn from_uuid_str(raw: &str) -> Option<Self> {
        let uuid = Uuid::parse_str(raw.trim()).ok()?;
        let (d1, d2, d3, d4) = uuid.as_fields();
        Some(Self {
            data1: d1,
            data2: d2,
            data3: d3,
            data4: *d4,
        })
    }
}

/// Binary `SOCKADDR_HV` layout matching Microsoft's `<hvsocket.h>` (36 bytes total).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SockAddrHv {
    pub family: u16,
    pub reserved: u16,
    pub vm_id: WinGuid,
    pub service_id: WinGuid,
}

impl SockAddrHv {
    pub const fn new(vm_id: WinGuid, vsock_port: u32) -> Self {
        Self {
            family: AF_HYPERV as u16,
            reserved: 0,
            vm_id,
            service_id: WinGuid::from_vsock_port(vsock_port),
        }
    }
}

/// Validates a guest-originated SOCKS5 greeting frame (RFC 1928) identically to
/// `CloakHost/TorRelay.swift`:
/// - First byte MUST be `0x05` (SOCKS5)
/// - `nmethods = bytes[1]` MUST be `> 0` and match `bytes.len() - 2`
/// - Every offered authentication method MUST be `0x00` (no auth) or `0x02` (username/password
///   used for Tor `IsolateSOCKSAuth`); anything else fails closed.
pub fn validate_socks5_greeting(bytes: &[u8]) -> bool {
    if bytes.len() < 3 {
        return false;
    }
    if bytes[0] != 0x05 {
        return false;
    }
    let nmethods = bytes[1] as usize;
    if nmethods == 0 || bytes.len() != 2 + nmethods {
        return false;
    }
    bytes[2..].iter().all(|&m| m == 0x00 || m == 0x02)
}

#[derive(Debug, Error)]
pub enum HyperVError {
    #[error("Windows HCS / Hyper-V sealed guest is only supported on Windows 10/11 hosts (detected {0:?}).")]
    UnsupportedPlatform(PlatformKind),
    #[error("Hyper-V preflight failed: {0}")]
    PreflightFailed(String),
    #[error("vsock port {0} is not in Cloak's 6-port allowlist")]
    PortNotAllowed(u32),
    #[error("sealed guest VM is not running")]
    NotRunning,
    #[error("HCS API error: {0}")]
    Hcs(String),
    #[error("AF_HYPERV socket error: {0}")]
    Socket(String),
}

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
        let disk_path = data_dir.join("guest").join("payment-disk.vhdx");
        Self {
            vm_id: Uuid::new_v4().to_string(),
            cpu_count: 2,
            memory_mib: 1024,
            kernel_path: guest_dir.join("Image"),
            initrd_path: guest_dir.join("initrd.gz"),
            kernel_cmdline: "console=hvc0 quiet".to_string(),
            payment_disk_vhdx: disk_path.is_file().then_some(disk_path),
            allowlisted_ports: ALLOWLISTED_VSOCK_PORTS.to_vec(),
        }
    }
}

/// Builds the HCS v2 (`SchemaVersion 2.1`) ComputeSystem JSON document for Cloak's
/// sealed, NIC-less Linux MicroVM:
/// - `LinuxKernelDirect` booting `Image` + `initrd.gz`
/// - `HvSocket.ServiceTable` allowlisting ONLY Cloak's 6 `vsock` ports
/// - Optional SCSI attachment for the LUKS2-encrypted `payment-disk.vhdx`
/// - **STRUCTURALLY ZERO `NetworkAdapters`** so the guest has no direct internet access.
pub fn build_hcs_compute_system_json(config: &HyperVGuestConfig) -> Value {
    let mut service_table = Map::new();
    for port in &config.allowlisted_ports {
        if !ALLOWLISTED_VSOCK_PORTS.contains(port) {
            continue;
        }
        let guid = vsock_port_to_hv_guid(*port);
        service_table.insert(
            guid,
            json!({
                "AllowWildcardBinds": false,
                "BindSecurityDescriptor": "D:P(A;;FA;;;SY)(A;;FA;;;BA)"
            }),
        );
    }

    let mut devices = Map::new();
    devices.insert(
        "HvSocket".to_string(),
        json!({
            "HvSocketConfig": {
                "DefaultBindSecurityDescriptor": "D:P(A;;FA;;;SY)(A;;FA;;;BA)",
                "ServiceTable": Value::Object(service_table)
            }
        }),
    );

    if let Some(vhdx) = &config.payment_disk_vhdx {
        devices.insert(
            "Scsi".to_string(),
            json!({
                "payment": {
                    "Attachments": {
                        "0": {
                            "Type": "VirtualDisk",
                            "Path": vhdx.to_string_lossy(),
                            "ReadOnly": false
                        }
                    }
                }
            }),
        );
    }

    // Security invariant: NEVER add "NetworkAdapters" to `devices`.
    json!({
        "Owner": "RegentsCloak",
        "SchemaVersion": {
            "Major": 2,
            "Minor": 1
        },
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
                "Memory": {
                    "SizeInMB": config.memory_mib
                },
                "Processor": {
                    "Count": config.cpu_count
                }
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
    let data_guest = data_dir.join("guest");
    if data_guest.join("Image").is_file() || data_guest.join("initrd.gz").is_file() {
        return data_guest;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let sibling_guest = parent.join("guest");
        if sibling_guest.join("Image").is_file() || sibling_guest.join("initrd.gz").is_file() {
            return sibling_guest;
        }
    }
    data_guest
}

/// Runs an honest host preflight check for Cloak's sealed NIC-less Hyper-V Linux MicroVM.
pub fn check_hyperv_preflight(data_dir: &Path) -> HyperVPreflightReport {
    let platform = PlatformKind::current();
    let guest_dir = resolve_guest_artifacts_dir(data_dir);
    let kernel_image_present = guest_dir.join("Image").is_file();
    let initrd_present = guest_dir.join("initrd.gz").is_file();
    let payment_disk_present = data_dir.join("guest").join("payment-disk.vhdx").is_file()
        || guest_dir.join("payment-disk.vhdx").is_file();
    let tor_binary_present = locate_tor_binary().is_some();

    let (supported_os, os_version, computecore_available, vm_platform_enabled) =
        probe_host_hcs_capabilities();

    let mut missing_items = Vec::new();
    let mut remediation_commands = Vec::new();

    if !supported_os {
        missing_items.push(format!(
            "Windows 10/11 (build 19041+) required for HCS / Hyper-V (detected {os_version})"
        ));
    }
    if supported_os && !computecore_available {
        missing_items.push("Host Compute Service (computecore.dll / vmcompute) unavailable".to_string());
        remediation_commands.push(
            "Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -NoRestart"
                .to_string(),
        );
        remediation_commands.push(
            "Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-Hypervisor -NoRestart"
                .to_string(),
        );
    } else if supported_os && !vm_platform_enabled {
        missing_items.push("Windows Virtual Machine Platform / Hyper-V hypervisor not enabled".to_string());
        remediation_commands.push(
            "Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -NoRestart"
                .to_string(),
        );
    }
    if !kernel_image_present {
        missing_items.push(format!(
            "Linux guest kernel missing ({})",
            guest_dir.join("Image").display()
        ));
    }
    if !initrd_present {
        missing_items.push(format!(
            "Linux guest initramfs missing ({})",
            guest_dir.join("initrd.gz").display()
        ));
    }
    if !tor_binary_present {
        missing_items.push("Bundled Tor Expert Bundle binary (tor.exe / tor) not found".to_string());
    }

    let ready_to_boot = supported_os
        && computecore_available
        && vm_platform_enabled
        && kernel_image_present
        && initrd_present
        && tor_binary_present;

    let summary = if ready_to_boot {
        "Hyper-V HCS sealed NIC-less Linux MicroVM is ready to boot.".to_string()
    } else if !supported_os {
        match platform {
            PlatformKind::Macos => {
                "macOS host detected — macOS uses Apple Virtualization.framework; Windows HCS / Hyper-V runs on Windows 10/11.".to_string()
            }
            PlatformKind::Linux => {
                "Linux host detected — Windows HCS / Hyper-V runs on Windows 10/11.".to_string()
            }
            PlatformKind::Windows => format!(
                "Windows build {os_version} does not meet HCS v2 minimum (build 19041+)."
            ),
        }
    } else {
        format!(
            "Hyper-V MicroVM preflight incomplete ({} item(s) missing).",
            missing_items.len()
        )
    };

    HyperVPreflightReport {
        platform,
        supported_os,
        os_version,
        computecore_available,
        vm_platform_enabled,
        kernel_image_present,
        initrd_present,
        payment_disk_present,
        tor_binary_present,
        ready_to_boot,
        missing_items,
        remediation_commands,
        summary,
    }
}

fn probe_host_hcs_capabilities() -> (bool, String, bool, bool) {
    #[cfg(windows)]
    {
        windows_hcs::probe_capabilities()
    }
    #[cfg(not(windows))]
    {
        let os_name = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
        (false, os_name, false, false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VmState {
    Stopped,
    Starting,
    Running,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VmStatus {
    pub state: VmState,
    pub vm_id: Option<String>,
    pub summary: String,
    pub zkapi_ready: bool,
    pub last_error: Option<String>,
}

struct SupervisorInner {
    state: VmState,
    vm_id: Option<String>,
    last_error: Option<String>,
    #[cfg(windows)]
    hcs_handle: Option<windows_hcs::ActiveHcsVm>,
}

/// Lifecycle supervisor for Cloak's sealed NIC-less Windows HCS / Hyper-V MicroVM.
pub struct HyperVGuestSupervisor {
    data_dir: PathBuf,
    inner: Mutex<SupervisorInner>,
}

impl HyperVGuestSupervisor {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let report = check_hyperv_preflight(&data_dir);
        let initial_state = if report.ready_to_boot {
            VmState::Stopped
        } else {
            VmState::Unavailable
        };
        Self {
            data_dir,
            inner: Mutex::new(SupervisorInner {
                state: initial_state,
                vm_id: None,
                last_error: None,
                #[cfg(windows)]
                hcs_handle: None,
            }),
        }
    }

    pub fn preflight(&self) -> HyperVPreflightReport {
        check_hyperv_preflight(&self.data_dir)
    }

    /// Generates the HCS v2 ComputeSystem JSON preview for the current data directory.
    pub fn hcs_spec_preview(&self) -> Value {
        let cfg = HyperVGuestConfig::for_data_dir(&self.data_dir);
        build_hcs_compute_system_json(&cfg)
    }

    pub fn status(&self) -> VmStatus {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let summary = match guard.state {
            VmState::Running => format!(
                "Sealed NIC-less Hyper-V MicroVM running (ID {})",
                guard.vm_id.as_deref().unwrap_or("unknown")
            ),
            VmState::Starting => "Booting sealed NIC-less Hyper-V MicroVM…".to_string(),
            VmState::Stopped => "Hyper-V MicroVM stopped (ready to start)".to_string(),
            VmState::Unavailable => guard
                .last_error
                .clone()
                .unwrap_or_else(|| self.preflight().summary),
        };
        VmStatus {
            state: guard.state,
            vm_id: guard.vm_id.clone(),
            summary,
            zkapi_ready: guard.state == VmState::Running,
            last_error: guard.last_error.clone(),
        }
    }

    /// Boots the sealed NIC-less Hyper-V MicroVM after running full preflight checks.
    /// Fails closed on unsupported platforms or missing HCS/guest artifacts.
    pub fn start(&self) -> Result<VmStatus, HyperVError> {
        let preflight = self.preflight();
        #[cfg(not(windows))]
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = VmState::Unavailable;
            guard.last_error = Some(preflight.summary.clone());
            Err(HyperVError::UnsupportedPlatform(preflight.platform))
        }

        #[cfg(windows)]
        {
            if !preflight.ready_to_boot {
                let reason = if preflight.missing_items.is_empty() {
                    preflight.summary.clone()
                } else {
                    preflight.missing_items.join("; ")
                };
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.state = VmState::Unavailable;
                guard.last_error = Some(reason.clone());
                return Err(HyperVError::PreflightFailed(reason));
            }

            {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if guard.state == VmState::Running {
                    drop(guard);
                    return Ok(self.status());
                }
                guard.state = VmState::Starting;
                guard.last_error = None;
            }

            let config = HyperVGuestConfig::for_data_dir(&self.data_dir);
            let spec_json = build_hcs_compute_system_json(&config).to_string();
            match windows_hcs::launch_compute_system(&config.vm_id, &spec_json) {
                Ok(active) => {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.state = VmState::Running;
                    guard.vm_id = Some(config.vm_id);
                    guard.hcs_handle = Some(active);
                    guard.last_error = None;
                    drop(guard);
                    Ok(self.status())
                }
                Err(err) => {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.state = VmState::Unavailable;
                    guard.vm_id = None;
                    guard.last_error = Some(err.to_string());
                    Err(err)
                }
            }
        }
    }

    /// Terminates the running Hyper-V MicroVM cleanly (if active) and resets state.
    pub fn stop(&self) -> VmStatus {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            #[cfg(windows)]
            {
                if let Some(active) = guard.hcs_handle.take() {
                    active.terminate_and_close();
                }
            }
            guard.vm_id = None;
            guard.last_error = None;
            guard.state = if self.preflight().ready_to_boot {
                VmState::Stopped
            } else {
                VmState::Unavailable
            };
        }
        self.status()
    }

    /// Connects a raw `AF_HYPERV` stream socket to one of the 6 allowlisted `vsock` ports
    /// inside the running MicroVM (Windows only).
    #[cfg(windows)]
    pub fn connect_vsock_port(&self, port: u32) -> Result<windows_hcs::HvSocketStream, HyperVError> {
        if !ALLOWLISTED_VSOCK_PORTS.contains(&port) {
            return Err(HyperVError::PortNotAllowed(port));
        }
        let vm_id = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.state != VmState::Running {
                return Err(HyperVError::NotRunning);
            }
            guard.vm_id.clone().ok_or(HyperVError::NotRunning)?
        };
        let vm_guid = WinGuid::from_uuid_str(&vm_id)
            .ok_or_else(|| HyperVError::Socket("invalid VM GUID".to_string()))?;
        windows_hcs::HvSocketStream::connect(vm_guid, port)
    }
}

impl Drop for HyperVGuestSupervisor {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if let Ok(mut guard) = self.inner.lock()
                && let Some(active) = guard.hcs_handle.take()
            {
                active.terminate_and_close();
            }
        }
    }
}

#[cfg(windows)]
pub mod windows_hcs {
    use std::ffi::{CStr, OsStr, c_void};
    use std::io::{self, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::sync::Once;

    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, LocalFree};
    use windows_sys::Win32::Networking::WinSock::{
        INVALID_SOCKET, SD_BOTH, SOCK_STREAM, SOCKADDR, SOCKET, SOCKET_ERROR, WSADATA, WSAStartup,
        closesocket, connect, recv, send, shutdown, socket,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    use super::{AF_HYPERV, HV_PROTOCOL_RAW, HyperVError, SockAddrHv, WinGuid};

    type HcsOperation = *mut c_void;
    type HcsSystem = *mut c_void;
    type HcsCreateOperationFn =
        unsafe extern "system" fn(*const c_void, *const c_void) -> HcsOperation;
    type HcsCloseOperationFn = unsafe extern "system" fn(HcsOperation);
    type HcsCreateComputeSystemFn = unsafe extern "system" fn(
        *const u16,
        *const u16,
        HcsOperation,
        *const c_void,
        *mut HcsSystem,
    ) -> i32;
    type HcsStartComputeSystemFn =
        unsafe extern "system" fn(HcsSystem, HcsOperation, *const u16) -> i32;
    type HcsTerminateComputeSystemFn =
        unsafe extern "system" fn(HcsSystem, HcsOperation, *const u16) -> i32;
    type HcsCloseComputeSystemFn = unsafe extern "system" fn(HcsSystem);
    type HcsWaitForOperationResultFn =
        unsafe extern "system" fn(HcsOperation, u32, *mut *mut u16) -> i32;

    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn load_symbol<T: Copy>(module: HMODULE, name: &CStr) -> Option<T> {
        let proc = unsafe { GetProcAddress(module, name.as_ptr().cast()) }?;
        Some(unsafe { std::mem::transmute_copy(&proc) })
    }

    fn query_windows_version() -> (u32, u32, u32) {
        let ntdll_w = to_wide_null("ntdll.dll");
        let module = unsafe { LoadLibraryW(ntdll_w.as_ptr()) };
        if module.is_null() {
            return (10, 0, 0);
        }
        let result = unsafe {
            if let Some(rtl_get_version) = load_symbol::<RtlGetVersionFn>(module, c"RtlGetVersion")
            {
                let mut info: RtlOsVersionInfoW = std::mem::zeroed();
                info.dw_os_version_info_size = std::mem::size_of::<RtlOsVersionInfoW>() as u32;
                if rtl_get_version(&mut info) == 0 {
                    (
                        info.dw_major_version,
                        info.dw_minor_version,
                        info.dw_build_number,
                    )
                } else {
                    (10, 0, 0)
                }
            } else {
                (10, 0, 0)
            }
        };
        unsafe {
            FreeLibrary(module);
        }
        result
    }

    pub fn probe_capabilities() -> (bool, String, bool, bool) {
        let (major, minor, build) = query_windows_version();
        let os_version = format!("Windows {major}.{minor} (Build {build})");
        let supported_os = major > 10 || (major == 10 && build >= 19041);

        let dll_w = to_wide_null("computecore.dll");
        let module = unsafe { LoadLibraryW(dll_w.as_ptr()) };
        if module.is_null() {
            return (supported_os, os_version, false, false);
        }
        let has_create =
            unsafe { GetProcAddress(module, c"HcsCreateComputeSystem".as_ptr().cast()).is_some() };
        unsafe {
            FreeLibrary(module);
        }
        // Presence of computecore.dll + HcsCreateComputeSystem indicates HCS API availability;
        // actual hypervisor enablement is verified cleanly when launching a ComputeSystem.
        (supported_os, os_version, has_create, has_create && supported_os)
    }

    pub struct ActiveHcsVm {
        module: HMODULE,
        system: HcsSystem,
        create_op: HcsCreateOperationFn,
        close_op: HcsCloseOperationFn,
        terminate: HcsTerminateComputeSystemFn,
        close_system: HcsCloseComputeSystemFn,
        wait_op: HcsWaitForOperationResultFn,
    }

    // SAFETY: HCS system handles are OS-synchronized kernel references released on terminate_and_close.
    unsafe impl Send for ActiveHcsVm {}
    unsafe impl Sync for ActiveHcsVm {}

    impl ActiveHcsVm {
        pub fn terminate_and_close(self) {
            unsafe {
                let op = (self.create_op)(ptr::null(), ptr::null());
                if !op.is_null() {
                    let _ = (self.terminate)(self.system, op, ptr::null());
                    let mut result_doc: *mut u16 = ptr::null_mut();
                    let _ = (self.wait_op)(op, 10_000, &mut result_doc);
                    if !result_doc.is_null() {
                        LocalFree(result_doc.cast());
                    }
                    (self.close_op)(op);
                }
                (self.close_system)(self.system);
                FreeLibrary(self.module);
            }
        }
    }

    pub fn launch_compute_system(vm_id: &str, config_json: &str) -> Result<ActiveHcsVm, HyperVError> {
        let dll_w = to_wide_null("computecore.dll");
        let module = unsafe { LoadLibraryW(dll_w.as_ptr()) };
        if module.is_null() {
            return Err(HyperVError::Hcs(
                "computecore.dll could not be loaded; enable Virtual Machine Platform.".to_string(),
            ));
        }

        let load_res = unsafe {
            let create_op = load_symbol::<HcsCreateOperationFn>(module, c"HcsCreateOperation");
            let close_op = load_symbol::<HcsCloseOperationFn>(module, c"HcsCloseOperation");
            let create_system =
                load_symbol::<HcsCreateComputeSystemFn>(module, c"HcsCreateComputeSystem");
            let start_system =
                load_symbol::<HcsStartComputeSystemFn>(module, c"HcsStartComputeSystem");
            let terminate =
                load_symbol::<HcsTerminateComputeSystemFn>(module, c"HcsTerminateComputeSystem");
            let close_system =
                load_symbol::<HcsCloseComputeSystemFn>(module, c"HcsCloseComputeSystem");
            let wait_op =
                load_symbol::<HcsWaitForOperationResultFn>(module, c"HcsWaitForOperationResult");
            match (
                create_op,
                close_op,
                create_system,
                start_system,
                terminate,
                close_system,
                wait_op,
            ) {
                (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f), Some(g)) => {
                    Ok((a, b, c, d, e, f, g))
                }
                _ => Err(HyperVError::Hcs(
                    "computecore.dll is missing required HCS v2 exports.".to_string(),
                )),
            }
        };

        let (create_op, close_op, create_system, start_system, terminate, close_system, wait_op) =
            match load_res {
                Ok(syms) => syms,
                Err(err) => {
                    unsafe { FreeLibrary(module) };
                    return Err(err);
                }
            };

        let id_w = to_wide_null(vm_id);
        let cfg_w = to_wide_null(config_json);
        let mut system: HcsSystem = ptr::null_mut();

        let op1 = unsafe { create_op(ptr::null(), ptr::null()) };
        if op1.is_null() {
            unsafe { FreeLibrary(module) };
            return Err(HyperVError::Hcs("HcsCreateOperation failed.".to_string()));
        }
        let hr1 = unsafe { create_system(id_w.as_ptr(), cfg_w.as_ptr(), op1, ptr::null(), &mut system) };
        let mut doc1: *mut u16 = ptr::null_mut();
        let wait_hr1 = if hr1 >= 0 {
            unsafe { wait_op(op1, 30_000, &mut doc1) }
        } else {
            hr1
        };
        unsafe {
            if !doc1.is_null() {
                LocalFree(doc1.cast());
            }
            close_op(op1);
        }

        if hr1 < 0 || wait_hr1 < 0 || system.is_null() {
            if !system.is_null() {
                unsafe { close_system(system) };
            }
            unsafe { FreeLibrary(module) };
            return Err(HyperVError::Hcs(format!(
                "HcsCreateComputeSystem failed (HRESULT 0x{:08x} / wait 0x{:08x})",
                hr1 as u32, wait_hr1 as u32
            )));
        }

        let op2 = unsafe { create_op(ptr::null(), ptr::null()) };
        if op2.is_null() {
            unsafe {
                close_system(system);
                FreeLibrary(module);
            }
            return Err(HyperVError::Hcs("HcsCreateOperation (start) failed.".to_string()));
        }
        let hr2 = unsafe { start_system(system, op2, ptr::null()) };
        let mut doc2: *mut u16 = ptr::null_mut();
        let wait_hr2 = if hr2 >= 0 {
            unsafe { wait_op(op2, 30_000, &mut doc2) }
        } else {
            hr2
        };
        unsafe {
            if !doc2.is_null() {
                LocalFree(doc2.cast());
            }
            close_op(op2);
        }

        if hr2 < 0 || wait_hr2 < 0 {
            let active = ActiveHcsVm {
                module,
                system,
                create_op,
                close_op,
                terminate,
                close_system,
                wait_op,
            };
            active.terminate_and_close();
            return Err(HyperVError::Hcs(format!(
                "HcsStartComputeSystem failed (HRESULT 0x{:08x} / wait 0x{:08x})",
                hr2 as u32, wait_hr2 as u32
            )));
        }

        Ok(ActiveHcsVm {
            module,
            system,
            create_op,
            close_op,
            terminate,
            close_system,
            wait_op,
        })
    }

    static WSA_INIT: Once = Once::new();

    fn ensure_winsock_started() {
        WSA_INIT.call_once(|| {
            let mut wsa: WSADATA = unsafe { std::mem::zeroed() };
            let _ = unsafe { WSAStartup(0x0202, &mut wsa) };
        });
    }

    /// Blocking `AF_HYPERV` stream socket (`Read + Write`) connected to an allowlisted
    /// Linux guest `vsock` port.
    pub struct HvSocketStream {
        sock: SOCKET,
    }

    impl HvSocketStream {
        pub fn connect(vm_guid: WinGuid, vsock_port: u32) -> Result<Self, HyperVError> {
            ensure_winsock_started();
            let sock = unsafe { socket(AF_HYPERV, SOCK_STREAM, HV_PROTOCOL_RAW) };
            if sock == INVALID_SOCKET {
                return Err(HyperVError::Socket(format!(
                    "socket(AF_HYPERV) failed: {}",
                    io::Error::last_os_error()
                )));
            }
            let addr = SockAddrHv::new(vm_guid, vsock_port);
            let rc = unsafe {
                connect(
                    sock,
                    (&addr as *const SockAddrHv).cast::<SOCKADDR>(),
                    std::mem::size_of::<SockAddrHv>() as i32,
                )
            };
            if rc == SOCKET_ERROR {
                let err = io::Error::last_os_error();
                unsafe {
                    closesocket(sock);
                }
                return Err(HyperVError::Socket(format!(
                    "connect(AF_HYPERV port {vsock_port}) failed: {err}"
                )));
            }
            Ok(Self { sock })
        }
    }

    impl Read for HvSocketStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let max_len = buf.len().min(i32::MAX as usize) as i32;
            let n = unsafe { recv(self.sock, buf.as_mut_ptr(), max_len, 0) };
            if n == SOCKET_ERROR {
                Err(io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Write for HvSocketStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let max_len = buf.len().min(i32::MAX as usize) as i32;
            let n = unsafe { send(self.sock, buf.as_ptr(), max_len, 0) };
            if n == SOCKET_ERROR {
                Err(io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for HvSocketStream {
        fn drop(&mut self) {
            unsafe {
                shutdown(self.sock, SD_BOTH);
                closesocket(self.sock);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_six_vsock_ports_to_canonical_hv_guids() {
        assert_eq!(
            vsock_port_to_hv_guid(VSOCK_PORT_RELAY),
            "00001f4c-facb-11e6-bd58-64006a7986d3"
        );
        assert_eq!(
            vsock_port_to_hv_guid(VSOCK_PORT_SENDER),
            "00001f54-facb-11e6-bd58-64006a7986d3"
        );
        assert_eq!(
            vsock_port_to_hv_guid(VSOCK_PORT_PAY),
            "00001f55-facb-11e6-bd58-64006a7986d3"
        );
        assert_eq!(
            vsock_port_to_hv_guid(VSOCK_PORT_RUNNER),
            "00001f5e-facb-11e6-bd58-64006a7986d3"
        );
        assert_eq!(
            vsock_port_to_hv_guid(VSOCK_PORT_DOOR),
            "00002226-facb-11e6-bd58-64006a7986d3"
        );
        assert_eq!(
            vsock_port_to_hv_guid(VSOCK_PORT_TOR),
            "0000235a-facb-11e6-bd58-64006a7986d3"
        );
        assert_eq!(std::mem::size_of::<SockAddrHv>(), 36);
    }

    #[test]
    fn hcs_compute_system_json_is_strictly_nic_less_and_port_allowlisted() {
        let cfg = HyperVGuestConfig {
            vm_id: "11111111-2222-3333-4444-555555555555".to_string(),
            cpu_count: 2,
            memory_mib: 1024,
            kernel_path: PathBuf::from(r"C:\ProgramData\Cloak\guest\Image"),
            initrd_path: PathBuf::from(r"C:\ProgramData\Cloak\guest\initrd.gz"),
            kernel_cmdline: "console=hvc0 quiet".to_string(),
            payment_disk_vhdx: Some(PathBuf::from(r"C:\ProgramData\Cloak\guest\payment-disk.vhdx")),
            // Include an unauthorized port (22) to prove it is stripped fail-closed.
            allowlisted_ports: vec![
                VSOCK_PORT_RELAY,
                VSOCK_PORT_SENDER,
                VSOCK_PORT_PAY,
                VSOCK_PORT_RUNNER,
                VSOCK_PORT_DOOR,
                VSOCK_PORT_TOR,
                22,
            ],
        };
        let doc = build_hcs_compute_system_json(&cfg);
        assert_eq!(doc["SchemaVersion"]["Major"], 2);
        assert_eq!(doc["SchemaVersion"]["Minor"], 1);
        assert_eq!(doc["VirtualMachine"]["ComputeTopology"]["Memory"]["SizeInMB"], 1024);

        // Structural invariant: ZERO NetworkAdapters anywhere in the HCS JSON!
        let serialized = doc.to_string();
        assert!(!serialized.contains("NetworkAdapters"));
        let devices = doc["VirtualMachine"]["Devices"].as_object().unwrap();
        assert!(!devices.contains_key("NetworkAdapters"));
        assert!(devices.contains_key("HvSocket"));
        assert!(devices.contains_key("Scsi"));

        let table = doc["VirtualMachine"]["Devices"]["HvSocket"]["HvSocketConfig"]["ServiceTable"]
            .as_object()
            .unwrap();
        assert_eq!(table.len(), 6);
        assert!(table.contains_key(&vsock_port_to_hv_guid(VSOCK_PORT_PAY)));
        assert!(!table.contains_key(&vsock_port_to_hv_guid(22)));
    }

    #[test]
    fn socks5_greeting_validator_enforces_rfc1928_fail_closed() {
        // Valid: SOCKS5 + no-auth (0x00) and/or username/password (0x02).
        assert!(validate_socks5_greeting(&[0x05, 0x01, 0x00]));
        assert!(validate_socks5_greeting(&[0x05, 0x01, 0x02]));
        assert!(validate_socks5_greeting(&[0x05, 0x02, 0x00, 0x02]));

        // Invalid: SOCKS4, HTTP plaintext, empty, truncated, trailing bytes, or GSSAPI (0x01).
        assert!(!validate_socks5_greeting(&[]));
        assert!(!validate_socks5_greeting(&[0x05, 0x00]));
        assert!(!validate_socks5_greeting(&[0x04, 0x01, 0x00]));
        assert!(!validate_socks5_greeting(b"GET / HTTP/1.1\r\n"));
        assert!(!validate_socks5_greeting(&[0x05, 0x02, 0x00]));
        assert!(!validate_socks5_greeting(&[0x05, 0x01, 0x00, 0x00]));
        assert!(!validate_socks5_greeting(&[0x05, 0x01, 0x01]));
    }

    #[test]
    fn preflight_and_supervisor_report_honestly() {
        let dir = tempfile::tempdir().unwrap();
        let report = check_hyperv_preflight(dir.path());
        assert!(!report.ready_to_boot);
        assert!(!report.kernel_image_present);
        assert!(!report.initrd_present);

        let sup = HyperVGuestSupervisor::new(dir.path());
        assert_eq!(sup.status().state, VmState::Unavailable);
        assert!(!sup.status().zkapi_ready);
        assert!(sup.start().is_err());
    }
}
