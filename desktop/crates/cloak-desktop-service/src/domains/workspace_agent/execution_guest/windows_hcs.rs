//! Windows 11 Hyper-V HCS + `AF_HYPERV` networkless execution guest backend (`x86_64`).
//!
//! Launches verified `cloak-check-host.exe` with structurally networkless HCS v2 JSON, zero NIC or
//! SCSI drives, 512 MiB cap, `CREATE_NO_WINDOW`, and a Win32 kill-on-close Job Object.

use cloak_core::vsock_port_to_hv_guid;
use serde_json::{Map, Value, json};
use std::path::Path;

use super::{EXECUTION_GUEST_RAM_MIB, EXECUTION_GUEST_VSOCK_PORT};

pub const HCS_EXEC_OWNER: &str = "RegentsCloakExec";
pub const HCS_EXEC_VCPU_COUNT: u32 = 2;
pub const HCS_EXEC_CMDLINE: &str = "rdinit=/init quiet panic=1";
const ADMIN_ACCESS_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

fn is_valid_sid_str(raw: &str) -> bool {
    raw.len() <= 128
        && raw.strip_prefix("S-").is_some_and(|rest| {
            rest.contains('-')
                && rest
                    .split('-')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Builds a structurally networkless HCS v2 (`SchemaVersion 2.1`) ComputeSystem JSON document.
pub fn build_hcs_exec_compute_system_json(
    kernel_path: &Path,
    initrd_path: &Path,
    connect_sid: Option<&str>,
) -> Value {
    let connect_access = match connect_sid.filter(|s| is_valid_sid_str(s)) {
        Some(sid) => format!("{ADMIN_ACCESS_SDDL}(A;;FA;;;{sid})"),
        None => ADMIN_ACCESS_SDDL.to_owned(),
    };
    let service_table = Map::from_iter([(
        vsock_port_to_hv_guid(EXECUTION_GUEST_VSOCK_PORT),
        json!({
            "AllowWildcardBinds": false,
            "BindSecurityDescriptor": ADMIN_ACCESS_SDDL,
            "ConnectSecurityDescriptor": connect_access
        }),
    )]);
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
                "Memory": { "SizeInMB": EXECUTION_GUEST_RAM_MIB, "AllowOvercommit": true },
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
    use crate::domains::workspace_agent::execution_guest::manifest::resolve_non_symlink_path;
    use crate::domains::workspace_agent::execution_guest::{
        CheckReceipt, GuestJob, PreparedGuestImage, ProbePrereqKind, ResolvedHostLauncher,
        confirm_guest_exit, exchange_child_stdio, finish_guest_child, prepare_owner_only_dir,
        run_with_guest_timeout,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const MINIMAL_WIN_ENV: [&str; 3] = ["SystemRoot", "WINDIR", "SystemDrive"];

    pub(in crate::domains::workspace_agent::execution_guest) fn probe_hcs() -> ProbePrereqKind {
        if cfg!(any(test, feature = "fixture-pilot")) {
            return ProbePrereqKind::FixtureSkipped;
        }
        let (supported_os, _, computecore_available, vm_platform_enabled) = probe_capabilities();
        if !supported_os {
            ProbePrereqKind::HcsUnsupportedOs
        } else if !computecore_available || !vm_platform_enabled {
            ProbePrereqKind::HcsUnavailable
        } else {
            ProbePrereqKind::None
        }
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
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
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
        if unsafe {
            GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), cap, &mut needed)
        } == 0
            || (needed as usize) < size_of::<TOKEN_USER>()
        {
            return None;
        }
        let sid: PSID = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let mut text = ptr::null_mut();
        if sid.is_null() || unsafe { ConvertSidToStringSidA(sid, &mut text) } == 0 || text.is_null()
        {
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
        launcher.ensure_live_ready(
            "Windows Hyper-V HCS",
            probe_hcs() == ProbePrereqKind::None,
            "Windows Hyper-V Host Compute Service (computecore.dll) is unavailable. No command ran.",
        )?;
        let run_dir = tempfile::Builder::new()
            .prefix("cloak-hcs-")
            .tempdir()
            .map_err(|e| format!("Could not create HCS staging directory: {e}"))?;
        prepare_owner_only_dir(run_dir.path(), "HCS staging directory")?;

        let sid = current_user_sid_string();
        let cfg_path = ResolvedHostLauncher::stage_config_json(
            run_dir.path(),
            "hcs-config.json",
            &build_hcs_exec_compute_system_json(
                &image.workdir().join(image.kernel_file_name()),
                &image.workdir().join("initrd"),
                sid.as_deref(),
            ),
            "HCS config",
        )?;

        let mut command = Command::new(&launcher.binary);
        command
            .current_dir(image.workdir())
            .env_clear()
            .args([image.kernel_file_name(), "initrd", "--hcs-config"])
            .arg(&cfg_path)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .envs([("TEMP", run_dir.path()), ("TMP", run_dir.path())])
            .envs(
                MINIMAL_WIN_ENV
                    .into_iter()
                    .filter_map(|k| std::env::var_os(k).map(|v| (k, v))),
            );
        if !cancel_rx.is_empty() || cancel_rx.is_closed() {
            return Ok(None);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start Windows Hyper-V check host: {e}"))?;
        let Some(pid) = child.id() else {
            confirm_guest_exit(&mut child).await?;
            return Err("Windows Hyper-V check host exited immediately after launch.".into());
        };
        let job = match storage::ProcessJobObject::attach_pid(pid) {
            Ok(j) => JobGuard(j),
            Err(e) => {
                confirm_guest_exit(&mut child).await?;
                return Err(format!(
                    "Could not bind check host to kill-on-close Job Object: {e}"
                ));
            }
        };

        let result = run_with_guest_timeout(
            cancel_rx,
            exchange_child_stdio(&mut child, job_req, &image.digest, stage_label, on_step),
        )
        .await;
        if !matches!(result, Ok(Some(_))) {
            job.0.terminate_all();
        }
        finish_guest_child(&mut child, result).await
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) use imp::{execute_guest, locate_hcs_helper_binary, probe_hcs};
