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

/// The Sealed VM's startup memory budget in MiB (512 MiB startup with dynamic overcommit
/// allowed up to 1024 MiB ceiling, cutting steady Windows guest RAM by 75% vs static 2 GiB).
pub const GUEST_MEMORY_MIB: u64 = 512;
/// Minimum dynamic memory floor in MiB when the guest is idle.
pub const GUEST_MEMORY_MIN_MIB: u64 = 256;
/// Maximum dynamic memory ceiling in MiB (e.g. during an active Pi agent task).
pub const GUEST_MEMORY_MAX_MIB: u64 = 1024;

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

/// Why the Sealed VM didn't start or answer, in plain words. The detail shows in `{:?}`.
#[derive(Debug, Error)]
pub enum HyperVError {
    #[error("{}", Reason::UnsupportedHardware)]
    UnsupportedPlatform(PlatformKind),
    /// What this PC is missing, from `HyperVPreflightReport::missing_items`.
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
    /// The check before the start refused the kernel or initrd found.
    #[error("{0}")]
    Refused(Reason, String),
}

/// Said when Virtual Machine Platform is off or can't run.
const VM_PLATFORM_WORDS: &str =
    "Turn on Virtual Machine Platform in Windows Features, then restart this PC.";

/// Said when Cloak can't open a channel to the running Sealed VM.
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
        let disk_path = data_dir.join("guest").join("payment-disk.vhdx");
        Self {
            vm_id: Uuid::new_v4().to_string(),
            cpu_count: 2,
            memory_mib: GUEST_MEMORY_MIB,
            kernel_path: guest_dir.join("Image"),
            initrd_path: guest_dir.join("initrd.gz"),
            kernel_cmdline: "panic=-1 quiet".to_string(),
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
    const ADMIN_ACCESS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";
    #[cfg(not(windows))]
    let connect_access = ADMIN_ACCESS;
    // Grant the launching account access to this VM's listed services only.
    #[cfg(windows)]
    let connect_access = crate::storage::current_user_sid_string()
        .map(|sid| format!("{ADMIN_ACCESS}(A;;FA;;;{sid})"))
        .unwrap_or_else(|_| ADMIN_ACCESS.to_owned());
    let mut service_table = Map::new();
    for port in &config.allowlisted_ports {
        if !ALLOWLISTED_VSOCK_PORTS.contains(port) {
            continue;
        }
        let guid = vsock_port_to_hv_guid(*port);
        // The launching account listens on the door port, where the agent's model requests
        // come in from the guest, and on the Tor port, the guest's one way out.
        let bind_access = if matches!(*port, VSOCK_PORT_DOOR | VSOCK_PORT_TOR) {
            json!(connect_access)
        } else {
            json!(ADMIN_ACCESS)
        };
        service_table.insert(
            guid,
            json!({
                "AllowWildcardBinds": false,
                "BindSecurityDescriptor": bind_access,
                "ConnectSecurityDescriptor": connect_access
            }),
        );
    }

    let mut devices = Map::new();
    devices.insert(
        "HvSocket".to_string(),
        json!({
            "HvSocketConfig": {
                "DefaultBindSecurityDescriptor": ADMIN_ACCESS,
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
                    "SizeInMB": config.memory_mib,
                    "AllowOvercommit": true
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
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let sibling_guest = parent.join("guest");
        if sibling_guest.join("Image").is_file() && sibling_guest.join("initrd.gz").is_file() {
            return sibling_guest;
        }
    }
    data_dir.join("guest")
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

    let os_words =
        format!("The Sealed VM needs Windows 10 build 19041 or later. This PC has {os_version}.");
    if !supported_os {
        missing_items.push(os_words.clone());
    }
    if supported_os && !computecore_available {
        missing_items.push(VM_PLATFORM_WORDS.to_string());
        remediation_commands.push(
            "Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -NoRestart"
                .to_string(),
        );
        remediation_commands.push(
            "Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-Hypervisor -NoRestart"
                .to_string(),
        );
    } else if supported_os && !vm_platform_enabled {
        missing_items.push(VM_PLATFORM_WORDS.to_string());
        remediation_commands.push(
            "Enable-WindowsOptionalFeature -Online -FeatureName VirtualMachinePlatform -NoRestart"
                .to_string(),
        );
    }
    if !kernel_image_present || !initrd_present {
        missing_items.push(Reason::PartMissing.to_string());
    }
    let ready_to_boot = supported_os
        && computecore_available
        && vm_platform_enabled
        && kernel_image_present
        && initrd_present;

    let summary = if ready_to_boot {
        "This PC is ready to start the Sealed VM.".to_string()
    } else if !supported_os {
        os_words
    } else {
        "This PC isn't ready for the Sealed VM yet.".to_string()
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
    /// Why the guest stopped, until it starts again.
    pub stop_reason: Option<Reason>,
    /// The last startup check, since Cloak opened.
    pub last_check: Option<StartupCheck>,
}

/// The guest's startup check, cloak-sender's greeting on port 8020 within two minutes of boot
/// (`wait_for_sender`), as the Mac's `StatusDocument.Check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupCheck {
    pub passed: bool,
    pub at: DateTime<Utc>,
}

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

/// Lifecycle supervisor for Cloak's sealed NIC-less Windows HCS / Hyper-V MicroVM.
pub struct HyperVGuestSupervisor {
    data_dir: PathBuf,
    inner: Mutex<SupervisorInner>,
    #[cfg(windows)]
    lifecycle: Mutex<()>,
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
            #[cfg(windows)]
            lifecycle: Mutex::new(()),
            inner: Mutex::new(SupervisorInner {
                state: initial_state,
                vm_id: None,
                pay_listening: false,
                last_error: None,
                stop_reason: None,
                last_check: None,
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
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.refresh_and_describe(&mut guard)
    }

    fn refresh_and_describe(&self, guard: &mut SupervisorInner) -> VmStatus {
        #[cfg(windows)]
        if let Some(vm) = guard.hcs_handle.as_ref() {
            match vm.is_running() {
                Ok(true) => {
                    guard.state = VmState::Running;
                    guard.last_error = None;
                }
                Ok(false) => {
                    // Cloak's own stop lets go of the handle first: the guest powered off itself.
                    guard.hcs_handle.take();
                    guard.state = VmState::Stopped;
                    guard.vm_id = None;
                    guard.pay_listening = false;
                    guard.last_error = None;
                    guard.stop_reason = Some(Reason::GuestFailed);
                }
                Err(err) => {
                    // Retain ownership so stop can be retried without launching a second VM.
                    guard.state = VmState::Unavailable;
                    guard.last_error = Some(err.to_string());
                }
            }
        }
        self.describe(guard)
    }

    fn describe(&self, guard: &SupervisorInner) -> VmStatus {
        let summary = match guard.state {
            VmState::Running => "The Sealed VM is running.".to_string(),
            VmState::Starting => "Starting the Sealed VM…".to_string(),
            VmState::Stopped => "The Sealed VM is stopped.".to_string(),
            VmState::Unavailable => guard
                .last_error
                .clone()
                .unwrap_or_else(|| self.preflight().summary),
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

    /// Boots the sealed NIC-less Hyper-V MicroVM after running full preflight checks.
    /// Fails closed on unsupported platforms or missing HCS/guest artifacts. `check` sees
    /// the kernel and initrd found before anything else; files it refuses never boot, and
    /// the guest keeps why until it starts again.
    pub fn start(
        &self,
        check: impl FnOnce(&HyperVGuestConfig) -> Result<(), (Reason, String)>,
    ) -> Result<VmStatus, HyperVError> {
        #[cfg(windows)]
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        {
            let status = self.status();
            if status.state == VmState::Running {
                return Ok(status);
            }
            if status.vm_id.is_some() {
                return Err(HyperVError::Hcs(status.summary));
            }
        }
        // Starting again clears why the guest last stopped.
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop_reason = None;
        let config = HyperVGuestConfig::for_data_dir(&self.data_dir);
        if let Err((reason, detail)) = check(&config) {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.last_error = Some(detail.clone());
            guard.stop_reason = Some(reason);
            return Err(HyperVError::Refused(reason, detail));
        }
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
                    preflight.missing_items.join(" ")
                };
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.state = VmState::Unavailable;
                guard.last_error = Some(reason.clone());
                return Err(HyperVError::PreflightFailed(reason));
            }

            {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.state = VmState::Starting;
                guard.last_error = None;
            }

            match windows_hcs::boot_guest(config) {
                Ok((active, runtime_id, pay_listening)) => {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.state = VmState::Running;
                    guard.vm_id = Some(runtime_id.to_string());
                    guard.pay_listening = pay_listening;
                    guard.hcs_handle = Some(active);
                    guard.last_error = None;
                    guard.last_check = Some(StartupCheck {
                        passed: true,
                        at: Utc::now(),
                    });
                    let status = self.refresh_and_describe(&mut guard);
                    if status.state != VmState::Running {
                        return Err(HyperVError::Hcs(status.summary));
                    }
                    Ok(status)
                }
                Err(err) => {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    guard.state = VmState::Unavailable;
                    guard.vm_id = None;
                    guard.last_error = Some(err.to_string());
                    // Missing permission names its own way on; starting again can't get past it.
                    guard.stop_reason = match err {
                        HyperVError::CheckFailed(_) => Some(Reason::CheckFailed),
                        HyperVError::ManagementPermission => None,
                        _ => Some(Reason::GuestFailed),
                    };
                    if let HyperVError::CheckFailed(_) = err {
                        guard.last_check = Some(StartupCheck {
                            passed: false,
                            at: Utc::now(),
                        });
                    }
                    Err(err)
                }
            }
        }
    }

    /// Terminates the running Hyper-V MicroVM cleanly (if active) and resets state. A guest
    /// that stopped by itself keeps why until it starts again.
    pub fn stop(&self) -> VmStatus {
        #[cfg(windows)]
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.stop_reason.is_some() {
                return self.describe(&guard);
            }
            #[cfg(windows)]
            if let Some(vm) = guard.hcs_handle.as_ref() {
                if let Err(err) = vm.stop() {
                    guard.state = VmState::Unavailable;
                    guard.last_error = Some(err.to_string());
                    return self.describe(&guard);
                }
                guard.hcs_handle.take();
            }
            guard.vm_id = None;
            guard.pay_listening = false;
            guard.last_error = None;
            guard.stop_reason = None;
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
    pub fn connect_vsock_port(&self, port: u32) -> Result<socket2::Socket, HyperVError> {
        let vm_guid = self.running_vm_for(port)?;
        windows_hcs::connect_vsock(vm_guid, port, std::time::Duration::from_secs(30))
            .map_err(|e| HyperVError::Socket(format!("connect port {port}: {e}")))
    }

    /// Takes the connections the running MicroVM opens to one of the 6 allowlisted `vsock`
    /// ports on this PC, on a thread of its own, handing each to `serve`, until `open` turns
    /// false; a close is noticed within half a second (Windows only).
    #[cfg(windows)]
    pub fn accept_vsock_port(
        &self,
        port: u32,
        open: std::sync::Arc<std::sync::atomic::AtomicBool>,
        serve: impl Fn(socket2::Socket) + Send + 'static,
    ) -> Result<(), HyperVError> {
        let vm_guid = self.running_vm_for(port)?;
        let listener = windows_hcs::listen_vsock(vm_guid, port)
            .map_err(|e| HyperVError::Socket(format!("listen on port {port}: {e}")))?;
        std::thread::spawn(move || windows_hcs::accept_while(&listener, &open, serve));
        Ok(())
    }

    /// The running MicroVM, for a socket on `port`: refused unless the port is allowlisted.
    #[cfg(windows)]
    fn running_vm_for(&self, port: u32) -> Result<WinGuid, HyperVError> {
        if !ALLOWLISTED_VSOCK_PORTS.contains(&port) {
            return Err(HyperVError::PortNotAllowed(port));
        }
        let status = self.status();
        if status.state != VmState::Running {
            return Err(HyperVError::NotRunning);
        }
        let vm_id = status.vm_id.ok_or(HyperVError::NotRunning)?;
        WinGuid::from_uuid_str(&vm_id)
            .ok_or_else(|| HyperVError::Socket("invalid VM GUID".to_string()))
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
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, LoadLibraryW,
    };

    use super::{
        AF_HYPERV, HV_PROTOCOL_RAW, HyperVError, HyperVGuestConfig, SockAddrHv, VSOCK_PORT_PAY,
        VSOCK_PORT_SENDER, WinGuid, build_hcs_compute_system_json,
    };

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
    type HcsWaitForComputeSystemExitFn =
        unsafe extern "system" fn(HcsSystem, u32, *mut *mut u16) -> i32;
    type HcsGrantVmAccessFn = unsafe extern "system" fn(*const u16, *const u16) -> i32;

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
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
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

    struct HcsLibrary(HMODULE);

    impl Drop for HcsLibrary {
        fn drop(&mut self) {
            unsafe { FreeLibrary(self.0) };
        }
    }

    impl HcsLibrary {
        unsafe fn require<T: Copy>(&self, name: &CStr) -> Result<T, HyperVError> {
            unsafe { load_symbol(self.0, name) }.ok_or_else(|| {
                HyperVError::Hcs(format!(
                    "computecore.dll is missing {}",
                    name.to_string_lossy()
                ))
            })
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
        wait_exit: Option<HcsWaitForComputeSystemExitFn>,
    }

    // The supervisor serializes access to this Windows handle and owns its lifetime.
    unsafe impl Send for ActiveHcsVm {}

    impl ActiveHcsVm {
        fn operation(
            &self,
            name: &str,
            timeout_ms: u32,
            issue: impl FnOnce(HcsOperation) -> i32,
        ) -> Result<String, HyperVError> {
            let op = unsafe { (self.create_op)(ptr::null(), ptr::null()) };
            if op.is_null() {
                return Err(HyperVError::Hcs(format!(
                    "{name}: could not allocate an HCS operation"
                )));
            }
            let mut document = ptr::null_mut();
            let mut hr = issue(op);
            if hr >= 0 {
                hr = unsafe { (self.wait_op)(op, timeout_ms, &mut document) };
            }
            unsafe { (self.close_op)(op) };
            let message = if document.is_null() {
                String::new()
            } else {
                // HCS returns a LocalAlloc-owned, NUL-terminated UTF-16 document.
                unsafe {
                    let mut len = 0;
                    while *document.add(len) != 0 {
                        len += 1;
                    }
                    let text = String::from_utf16_lossy(std::slice::from_raw_parts(document, len));
                    LocalFree(document.cast());
                    text
                }
            };
            if hr == HCS_E_ACCESS_DENIED {
                return Err(HyperVError::ManagementPermission);
            }
            if matches!(hr, HCS_E_SYSTEM_ALREADY_STOPPED | HCS_E_SYSTEM_NOT_FOUND) {
                return Err(HyperVError::NotRunning);
            }
            if hr < 0 {
                return Err(HyperVError::Hcs(format!(
                    "{name}: HRESULT 0x{:08x} {message}",
                    hr as u32
                )));
            }
            Ok(message)
        }

        pub(super) fn is_running(&self) -> Result<bool, HyperVError> {
            let result = self.operation("read VM state", 5_000, |op| unsafe {
                (self.properties)(self.system, op, ptr::null())
            });
            let json = match result {
                Err(HyperVError::NotRunning) => return Ok(false),
                other => other?,
            };
            let info: serde_json::Value = serde_json::from_str(&json)
                .map_err(|e| HyperVError::Hcs(format!("invalid HCS VM state: {e}")))?;
            if info["Stopped"].as_bool() == Some(true) {
                return Ok(false);
            }
            match info["State"].as_str() {
                Some("Running") => Ok(true),
                Some("Stopped") => Ok(false),
                state => Err(HyperVError::Hcs(format!("VM state is {}", state.unwrap_or("unknown")))),
            }
        }

        pub(super) fn stop(&self) -> Result<(), HyperVError> {
            match self.operation("terminate VM", 15_000, |op| unsafe {
                (self.terminate)(self.system, op, ptr::null())
            }) {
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
            // Earlier Windows 10 builds support the same 2.1 state query, but lack wait_exit.
            if self.is_running()? {
                Err(HyperVError::Hcs("Windows still reports the VM running after termination".into()))
            } else {
                Ok(())
            }
        }
    }

    impl Drop for ActiveHcsVm {
        fn drop(&mut self) {
            if !self.system.is_null() {
                // ShouldTerminateOnLastHandleClosed covers abandonment and partial boots.
                // The explicit stop path separately waits for and verifies system exit.
                unsafe { (self.close_system)(self.system) };
            }
        }
    }

    pub(super) fn boot_guest(
        mut config: HyperVGuestConfig,
    ) -> Result<(ActiveHcsVm, Uuid, bool), HyperVError> {
        let boot_dir = crate::hyperv_boot_files::prepare(&mut config)?;
        let dll = to_wide_null("computecore.dll");
        let module =
            unsafe { LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(HyperVError::Hcs(
                "could not load Windows Host Compute Service".into(),
            ));
        }
        let library = HcsLibrary(module);
        // Function types follow ComputeCore.h. The library stays loaded until the system closes.
        let mut vm = unsafe {
            ActiveHcsVm {
                system: ptr::null_mut(),
                create_op: library.require(c"HcsCreateOperation")?,
                close_op: library.require(c"HcsCloseOperation")?,
                terminate: library.require(c"HcsTerminateComputeSystem")?,
                close_system: library.require(c"HcsCloseComputeSystem")?,
                wait_op: library.require(c"HcsWaitForOperationResult")?,
                properties: library.require(c"HcsGetComputeSystemProperties")?,
                wait_exit: load_symbol(library.0, c"HcsWaitForComputeSystemExit"),
                library,
            }
        };
        let grant: HcsGrantVmAccessFn = unsafe { vm.library.require(c"HcsGrantVmAccess")? };
        let create: HcsCreateComputeSystemFn =
            unsafe { vm.library.require(c"HcsCreateComputeSystem")? };
        let start: HcsStartComputeSystemFn =
            unsafe { vm.library.require(c"HcsStartComputeSystem")? };
        let id = to_wide_null(&config.vm_id);
        for path in [boot_dir.path(), &config.kernel_path, &config.initrd_path] {
            let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            let hr = unsafe { grant(id.as_ptr(), wide.as_ptr()) };
            if hr < 0 {
                return Err(HyperVError::Hcs(format!(
                    "grant VM access to {}: HRESULT 0x{:08x}",
                    path.display(),
                    hr as u32
                )));
            }
        }

        let spec = to_wide_null(&build_hcs_compute_system_json(&config).to_string());
        let mut system = ptr::null_mut();
        let created = vm.operation("create VM", 60_000, |op| unsafe {
            create(id.as_ptr(), spec.as_ptr(), op, ptr::null(), &mut system)
        });
        vm.system = system;
        created?;
        if system.is_null() {
            return Err(HyperVError::Hcs("HCS returned no VM handle".into()));
        }

        let json = vm.operation("read VM runtime ID", 30_000, |op| unsafe {
            (vm.properties)(system, op, ptr::null())
        })?;
        #[derive(serde::Deserialize)]
        struct Properties {
            #[serde(rename = "RuntimeId")]
            runtime_id: Uuid,
        }
        let properties: Properties = serde_json::from_str(&json)
            .map_err(|e| HyperVError::Hcs(format!("invalid HCS runtime ID: {e}")))?;
        vm.operation("start VM", 60_000, |op| unsafe {
            start(system, op, ptr::null())
        })?;
        // The socket VMID is the Hyper-V RuntimeId, distinct from the HCS compute-system name.
        let (data1, data2, data3, data4) = properties.runtime_id.as_fields();
        let guid = WinGuid {
            data1,
            data2,
            data3,
            data4: *data4,
        };
        wait_for_sender(guid)?;
        boot_dir.close()?;
        let pay_listening = config.payment_disk_vhdx.is_some()
            && connect_vsock(guid, VSOCK_PORT_PAY, Duration::from_secs(2)).is_ok();
        Ok((vm, properties.runtime_id, pay_listening))
    }

    fn hv_address(vm: WinGuid, port: u32) -> SockAddr {
        let mut storage = SockAddrStorage::zeroed();
        // SOCKADDR_HV has the Windows SDK layout, size and address family.
        unsafe {
            *storage.view_as::<SockAddrHv>() = SockAddrHv::new(vm, port);
            SockAddr::new(storage, size_of::<SockAddrHv>() as _)
        }
    }

    fn hv_socket() -> io::Result<Socket> {
        Socket::new(
            Domain::from(AF_HYPERV),
            Type::STREAM,
            Some(Protocol::from(HV_PROTOCOL_RAW)),
        )
    }

    pub(super) fn connect_vsock(vm: WinGuid, port: u32, timeout: Duration) -> io::Result<Socket> {
        let socket = hv_socket()?;
        socket.connect_timeout(&hv_address(vm, port), timeout)?;
        Ok(socket)
    }

    /// A socket listening on `port` for connections from the MicroVM `vm` alone.
    pub(super) fn listen_vsock(vm: WinGuid, port: u32) -> io::Result<Socket> {
        let socket = hv_socket()?;
        socket.bind(&hv_address(vm, port))?;
        socket.listen(16)?;
        Ok(socket)
    }

    /// Hands each connection `listener` takes to `serve` while `open` holds, looking at `open`
    /// at least every half second.
    pub(super) fn accept_while(listener: &Socket, open: &AtomicBool, serve: impl Fn(Socket)) {
        let mut ready = WSAPOLLFD {
            fd: listener.as_raw_socket() as SOCKET,
            events: POLLRDNORM,
            revents: 0,
        };
        while open.load(Ordering::SeqCst) {
            ready.revents = 0;
            // SAFETY: one valid WSAPOLLFD for the listening socket, which outlives the call.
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
            let attempt =
                (deadline.saturating_duration_since(Instant::now())).min(Duration::from_secs(2));
            let result = connect_vsock(vm, VSOCK_PORT_SENDER, attempt).and_then(|mut socket| {
                socket.set_read_timeout(Some(attempt))?;
                let mut turn = [0u8; 5];
                socket.read_exact(&mut turn)?;
                if turn != [b'Y', 0, 0, 0, 0] {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid cloak-sender TURN greeting",
                    ));
                }
                Ok(())
            });
            match result {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::InvalidData || Instant::now() >= deadline => {
                    return Err(HyperVError::CheckFailed(format!(
                        "port {VSOCK_PORT_SENDER}: {e}"
                    )));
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

        // Files the check refuses never boot, and the guest says why until it starts again.
        let refused = sup.start(|_| Err((Reason::PartChanged, "kernel: changed".to_string())));
        assert!(matches!(refused, Err(HyperVError::Refused(Reason::PartChanged, _))));
        assert_eq!(sup.status().vm_id, None);
        assert_eq!(sup.status().stop_reason, Some(Reason::PartChanged));
        assert_eq!(sup.stop().stop_reason, Some(Reason::PartChanged));

        assert!(sup.start(|_| Ok(())).is_err());
        assert_eq!(sup.status().stop_reason, None);
    }
}
