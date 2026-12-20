//! Windows 11 Hyper-V HCS + `AF_HYPERV` networkless execution guest backend (`x86_64`).
//!
//! Security & lifecycle invariants:
//! - Launches only a verified `cloak-check-host.exe` (or `cloak-hcs-exec.exe`) helper matching
//!   the exact 4-byte big-endian length-prefixed JSON stdio relay contract used on macOS.
//!   Args: `<kernel> initrd --hcs-config <hcs-config.json>`, with `TEMP`/`TMP` pointed at the
//!   isolated owner-only staging dir. Because `vmcompute` runs as `SYSTEM`, the helper generates
//!   `vm_id` and grants `HcsGrantVmAccess` (plus `SYSTEM` RX if copying boot files) before boot.
//! - Uses Hyper-V Host Compute Service (`computecore.dll`) and `AF_HYPERV` directly; never runs
//!   `cmd.exe`, `powershell.exe`, or a host shell, and never modifies or relies on WSL2.
//! - Supplies a structurally networkless HCS v2 (`SchemaVersion 2.1`) ComputeSystem JSON document
//!   with zero `NetworkAdapters`, zero `Scsi` drives, `ShouldTerminateOnLastHandleClosed: true`,
//!   `StopOnReset: true`, `512 MiB` RAM cap, and a single `HvSocket` `ServiceTable` entry for
//!   port `41370`.
//! - Verifies the helper against `manifest.json` + `verify_sidecar_before_spawn` (offline-safe
//!   `WinVerifyTrust` on signed Windows release builds), spawns with `CREATE_NO_WINDOW`, binds
//!   the helper to a Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), and terminates +
//!   waits unconditionally on cancel, timeout, or drop.
//! - Never probes `computecore.dll` or spawns processes when `cfg!(any(test, feature = "fixture-pilot"))`.

use cloak_core::vsock_port_to_hv_guid;
use serde_json::{Map, Value, json};
use std::path::Path;

use super::{EXECUTION_GUEST_RAM_MIB, EXECUTION_GUEST_VSOCK_PORT};

pub const HCS_EXEC_OWNER: &str = "RegentsCloakExec";
pub const HCS_EXEC_VCPU_COUNT: u32 = 2;
pub const HCS_EXEC_CMDLINE: &str = "rdinit=/init quiet panic=1";
const ADMIN_ACCESS_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

fn is_valid_sid_str(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("S-") else {
        return false;
    };
    let mut count = 0usize;
    for part in rest.split('-') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    raw.len() <= 128 && count >= 2
}

/// Builds a structurally networkless HCS v2 (`SchemaVersion 2.1`) ComputeSystem JSON document
/// for a single-shot execution guest. Zero `NetworkAdapters` or storage controllers are attached,
/// and only the `AF_HYPERV` service GUID for port `41370` is allowlisted.
pub fn build_hcs_exec_compute_system_json(
    kernel_path: &Path,
    initrd_path: &Path,
    connect_sid: Option<&str>,
) -> Value {
    let connect_access = match connect_sid.filter(|s| is_valid_sid_str(s)) {
        Some(sid) => format!("{ADMIN_ACCESS_SDDL}(A;;FA;;;{sid})"),
        None => ADMIN_ACCESS_SDDL.to_owned(),
    };
    let mut service_table = Map::new();
    service_table.insert(
        vsock_port_to_hv_guid(EXECUTION_GUEST_VSOCK_PORT),
        json!({
            "AllowWildcardBinds": false,
            "BindSecurityDescriptor": ADMIN_ACCESS_SDDL,
            "ConnectSecurityDescriptor": connect_access
        }),
    );
    json!({
        "Owner": HCS_EXEC_OWNER,
        "SchemaVersion": { "Major": 2, "Minor": 1 },
        "ShouldTerminateOnLastHandleClosed": true,
        "VirtualMachine": {
            "StopOnReset": true,
            "Chipset": {
                "LinuxKernelDirect": {
                    "KernelFilePath": kernel_path.to_string_lossy(),
                    "InitRdPath": initrd_path.to_string_lossy(),
                    "KernelCmdLine": HCS_EXEC_CMDLINE
                }
            },
            "ComputeTopology": {
                "Memory": {
                    "SizeInMB": EXECUTION_GUEST_RAM_MIB,
                    "AllowOvercommit": true
                },
                "Processor": { "Count": HCS_EXEC_VCPU_COUNT }
            },
            "Devices": {
                "HvSocket": {
                    "HvSocketConfig": {
                        "DefaultBindSecurityDescriptor": ADMIN_ACCESS_SDDL,
                        "ServiceTable": Value::Object(service_table)
                    }
                }
            }
        }
    })
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use cloak_core::hyperv_guest::windows_hcs::probe_capabilities;
    use cloak_core::sidecar_integrity::locate_installed_sidecar;
    use cloak_core::storage;
    use std::ffi::CStr;
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::ptr;
    use tokio::process::Command;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidA;
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::build_hcs_exec_compute_system_json;
    use crate::domains::workspace_agent::execution_guest::manifest::{
        resolve_non_symlink_path, verify_helper_binary_strict,
    };
    use crate::domains::workspace_agent::execution_guest::{
        CheckReceipt, GuestJob, PreparedGuestImage, ProbePrereqKind, ResolvedHostLauncher,
        exchange_child_stdio, prepare_owner_only_dir, run_with_guest_timeout,
        write_staged_owner_only,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const MINIMAL_WIN_ENV: [&str; 3] = ["SystemRoot", "WINDIR", "SystemDrive"];

    pub(in crate::domains::workspace_agent::execution_guest) fn probe_hcs() -> ProbePrereqKind {
        if cfg!(any(test, feature = "fixture-pilot")) {
            return ProbePrereqKind::FixtureSkipped;
        }
        let (supported_os, _os_version, computecore_available, vm_platform_enabled) =
            probe_capabilities();
        if !supported_os {
            return ProbePrereqKind::HcsUnsupportedOs;
        }
        if !computecore_available || !vm_platform_enabled {
            return ProbePrereqKind::HcsUnavailable;
        }
        ProbePrereqKind::None
    }

    pub(in crate::domains::workspace_agent::execution_guest) fn locate_hcs_helper_binary()
    -> Option<PathBuf> {
        locate_installed_sidecar(
            "CLOAK_CHECK_HOST_BIN",
            &["cloak-check-host.exe", "cloak-hcs-exec.exe"],
            &["", "binaries"],
            &[],
            &[],
            false,
        )
        .and_then(|p| resolve_non_symlink_path(&p).ok())
    }

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn current_user_sid_string() -> Option<String> {
        let mut token: HANDLE = ptr::null_mut();
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if ok == 0 {
            return None;
        }
        let _guard = HandleGuard(token);
        let mut needed: u32 = 0;
        unsafe {
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        }
        if (needed as usize) < size_of::<TOKEN_USER>() {
            return None;
        }
        let cap = needed;
        let mut buf = vec![0usize; (cap as usize).div_ceil(size_of::<usize>())];
        let got = unsafe {
            GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), cap, &mut needed)
        };
        if got == 0 || (needed as usize) < size_of::<TOKEN_USER>() {
            return None;
        }
        let sid: PSID = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        if sid.is_null() {
            return None;
        }
        let mut text = ptr::null_mut();
        if unsafe { ConvertSidToStringSidA(sid, &mut text) } == 0 || text.is_null() {
            return None;
        }
        let out = unsafe { CStr::from_ptr(text.cast()) }
            .to_string_lossy()
            .into_owned();
        unsafe {
            LocalFree(text.cast());
        }
        Some(out)
    }

    struct JobGuard(storage::ProcessJobObject);

    impl Drop for JobGuard {
        fn drop(&mut self) {
            self.0.terminate_all();
        }
    }

    pub(in crate::domains::workspace_agent::execution_guest) async fn execute_guest(
        image: &PreparedGuestImage,
        launcher: &ResolvedHostLauncher,
        job_req: GuestJob,
        stage_label: &str,
        cancel_rx: &smol::channel::Receiver<()>,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        let (helper, manifest_path) = (&launcher.binary, &launcher.manifest_path);
        if !cancel_rx.is_empty() {
            return Ok(None);
        }
        if cfg!(any(test, feature = "fixture-pilot")) {
            return Err(concat!(
                "Windows Hyper-V HCS execution is disabled in fixture-pilot / test builds. ",
                "No command ran."
            )
            .into());
        }
        verify_helper_binary_strict(helper, manifest_path, "Windows Hyper-V check host")?;
        if probe_hcs() != ProbePrereqKind::None {
            return Err(concat!(
                "Windows Hyper-V Host Compute Service (computecore.dll) is unavailable. ",
                "No command ran."
            )
            .into());
        }

        let run_dir = tempfile::Builder::new()
            .prefix("cloak-hcs-")
            .tempdir()
            .map_err(|e| format!("Could not create HCS staging directory: {e}"))?;
        prepare_owner_only_dir(run_dir.path(), "HCS staging directory")?;

        let sid = current_user_sid_string();
        let cfg_path = run_dir.path().join("hcs-config.json");
        let cfg_bytes = serde_json::to_vec(&build_hcs_exec_compute_system_json(
            &image.kernel_path(),
            &image.initrd_path(),
            sid.as_deref(),
        ))
        .map_err(|e| format!("Could not serialize HCS compute system config: {e}"))?;
        write_staged_owner_only(&cfg_path, &cfg_bytes, "HCS config file")?;

        let mut command = Command::new(helper);
        command
            .current_dir(image.workdir())
            .env_clear()
            .args([image.kernel_file_name(), "initrd", "--hcs-config"])
            .arg(&cfg_path)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in MINIMAL_WIN_ENV {
            if let Some(val) = std::env::var_os(key) {
                command.env(key, val);
            }
        }
        command
            .env("TEMP", run_dir.path())
            .env("TMP", run_dir.path());
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start Windows Hyper-V check host: {e}"))?;
        let Some(pid) = child.id() else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("Windows Hyper-V check host exited immediately after launch.".into());
        };
        let job = match storage::ProcessJobObject::attach_pid(pid) {
            Ok(j) => JobGuard(j),
            Err(e) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(format!(
                    "Could not bind check host to kill-on-close Job Object: {e}"
                ));
            }
        };

        let result = run_with_guest_timeout(
            cancel_rx,
            exchange_child_stdio(
                &mut child,
                job_req,
                image.image_digest(),
                stage_label,
                on_step,
            ),
        )
        .await;
        if child.try_wait().ok().flatten().is_none() {
            job.0.terminate_all();
            let _ = child.kill().await;
        }
        let _ = child.wait().await;
        drop(job);
        result
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) use imp::{execute_guest, locate_hcs_helper_binary, probe_hcs};
