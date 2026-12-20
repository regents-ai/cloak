//! Linux KVM + pinned Firecracker networkless execution guest backend (`x86_64` / `aarch64`).
//!
//! Security & lifecycle invariants:
//! - Launches Firecracker with `--no-api --config-file <cfg>` from an owner-only (`0o700`)
//!   staging directory checked with `reject_symlink_path`.
//! - Zero network devices (`network-interfaces` omitted), zero MMDS (`mmds-config` omitted),
//!   zero block drives (`drives: []`), and a strict `512 MiB` RAM cap.
//! - Single `virtio-vsock` device (`guest_cid = 3`) over a host Unix domain socket; connects with
//!   the Firecracker `CONNECT 41370\n` -> `OK <host_port>\n` handshake without reading past `\n`.
//! - Verifies the `firecracker` binary against `manifest.json` + `verify_sidecar_before_spawn`
//!   immediately before launch; spawns via `storage::spawn_managed_child` (`setpgid(0, 0)`,
//!   `PR_SET_NO_NEW_PRIVS`, `PR_SET_PDEATHSIG(SIGKILL)` from a process-lifetime spawner thread)
//!   and attaches `ProcessJobObject` for unconditional process-group kill+wait on cancel/timeout/drop.
//! - Never invokes `/dev/kvm` or spawns processes when `cfg!(any(test, feature = "fixture-pilot"))`.

use serde_json::{Value, json};
use std::path::Path;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::EXECUTION_GUEST_RAM_MIB;

pub const FIRECRACKER_GUEST_CID: u32 = 3;
pub const FIRECRACKER_VCPU_COUNT: u32 = 2;
pub const FIRECRACKER_BOOT_ARGS: &str = "reboot=k panic=1 pci=off rdinit=/init quiet";
/// Conservative cap below Linux `sockaddr_un.sun_path` (108 bytes including NUL terminator).
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 100;
const MAX_VSOCK_HANDSHAKE_LINE_BYTES: usize = 128;

/// Builds a structurally networkless Firecracker `--config-file` JSON document.
/// Omits `network-interfaces` and `mmds-config`, attaches zero block drives, caps RAM at
/// `EXECUTION_GUEST_RAM_MIB` (512 MiB), and exposes only `virtio-vsock` and `entropy`.
pub fn build_vm_config_json(kernel_path: &Path, initrd_path: &Path, uds_path: &Path) -> Value {
    json!({
        "boot-source": {
            "kernel_image_path": kernel_path.to_string_lossy(),
            "initrd_path": initrd_path.to_string_lossy(),
            "boot_args": FIRECRACKER_BOOT_ARGS
        },
        "drives": [],
        "machine-config": {
            "vcpu_count": FIRECRACKER_VCPU_COUNT,
            "mem_size_mib": EXECUTION_GUEST_RAM_MIB
        },
        "vsock": {
            "guest_cid": FIRECRACKER_GUEST_CID,
            "uds_path": uds_path.to_string_lossy()
        },
        "entropy": {}
    })
}

/// Validates that `uds_path` fits safely within Linux's `sockaddr_un.sun_path` length limit.
pub fn check_uds_path_len(uds_path: &Path) -> Result<(), String> {
    let len = uds_path.as_os_str().len();
    if len == 0 || len > MAX_UNIX_SOCKET_PATH_BYTES {
        return Err(format!(
            "Firecracker vsock path length ({len}) exceeds {MAX_UNIX_SOCKET_PATH_BYTES}-byte limit."
        ));
    }
    Ok(())
}

/// Validates a single Firecracker host->guest vsock reply line (`OK <nonzero_u32_port>\n`).
pub fn validate_vsock_connect_reply(line: &[u8]) -> Result<u32, String> {
    let text = std::str::from_utf8(line)
        .map_err(|_| "Firecracker vsock handshake returned non-UTF-8 bytes.".to_owned())?;
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    let port_str = trimmed
        .strip_prefix("OK ")
        .ok_or_else(|| "Firecracker vsock handshake rejected connection.".to_owned())?;
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Firecracker vsock handshake returned an invalid host port.".into());
    }
    let port = port_str
        .parse::<u32>()
        .map_err(|_| "Firecracker vsock handshake returned an invalid host port.".to_owned())?;
    if port == 0 {
        return Err("Firecracker vsock handshake returned port 0.".into());
    }
    Ok(port)
}

/// Reads a single `\n`-terminated Firecracker vsock handshake line without buffering past `\n`.
pub async fn read_vsock_ok_line<R: AsyncRead + Unpin>(stream: &mut R) -> Result<u32, String> {
    let mut buf = Vec::with_capacity(32);
    while buf.len() < MAX_VSOCK_HANDSHAKE_LINE_BYTES {
        let byte = stream
            .read_u8()
            .await
            .map_err(|e| format!("Firecracker vsock handshake closed: {e}"))?;
        buf.push(byte);
        if byte == b'\n' {
            return validate_vsock_connect_reply(&buf);
        }
    }
    Err(format!(
        "Firecracker vsock handshake exceeded {MAX_VSOCK_HANDSHAKE_LINE_BYTES} bytes."
    ))
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod imp {
    use cloak_core::sidecar_integrity::locate_installed_sidecar;
    use cloak_core::storage;
    use std::io::ErrorKind;
    use std::os::unix::fs::FileTypeExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixStream;

    use super::{build_vm_config_json, check_uds_path_len, read_vsock_ok_line};
    use crate::domains::workspace_agent::execution_guest::manifest::{
        resolve_non_symlink_path, verify_helper_binary_strict,
    };
    use crate::domains::workspace_agent::execution_guest::{
        CheckReceipt, EXECUTION_GUEST_VSOCK_PORT, GuestExchangeCtx, GuestJob, PreparedGuestImage,
        ProbePrereqKind, ResolvedHostLauncher, exchange_guest_frames, prepare_owner_only_dir,
        run_with_guest_timeout, write_staged_owner_only,
    };

    const VSOCK_CONNECT_DEADLINE: Duration = Duration::from_secs(12);
    const VSOCK_RETRY_INTERVAL: Duration = Duration::from_millis(65);
    const VSOCK_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(1);
    const GUEST_SHUTDOWN_GRACE: Duration = Duration::from_millis(500);

    pub(in crate::domains::workspace_agent::execution_guest) fn probe_kvm() -> ProbePrereqKind {
        if cfg!(any(test, feature = "fixture-pilot")) {
            return ProbePrereqKind::FixtureSkipped;
        }
        let meta = match std::fs::symlink_metadata("/dev/kvm") {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return ProbePrereqKind::KvmMissing,
            Err(_) => return ProbePrereqKind::KvmSymlinkOrError,
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_char_device() {
            return ProbePrereqKind::KvmSymlinkOrError;
        }
        let rc = unsafe { libc::access(c"/dev/kvm".as_ptr(), libc::R_OK | libc::W_OK) };
        if rc == 0 {
            return ProbePrereqKind::None;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EACCES | libc::EPERM) => ProbePrereqKind::KvmPermissionDenied,
            Some(libc::ENOENT | libc::ENODEV) => ProbePrereqKind::KvmMissing,
            _ => ProbePrereqKind::KvmSymlinkOrError,
        }
    }

    pub(in crate::domains::workspace_agent::execution_guest) fn locate_firecracker_binary()
    -> Option<PathBuf> {
        locate_installed_sidecar(
            "CLOAK_FIRECRACKER_BIN",
            &["firecracker", "cloak-firecracker-pinned"],
            &["", "binaries", "../Helpers"],
            &["", "binaries"],
            &[],
            false,
        )
        .and_then(|p| resolve_non_symlink_path(&p).ok())
    }

    struct ManagedFirecracker {
        child: Child,
        job: storage::ProcessJobObject,
        reaped: bool,
    }

    impl ManagedFirecracker {
        fn try_wait(&mut self) -> Result<Option<ExitStatus>, String> {
            if self.reaped {
                return Ok(None);
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.job.disarm();
                    self.reaped = true;
                    Ok(Some(status))
                }
                Ok(None) => Ok(None),
                Err(e) => Err(format!("Could not inspect Firecracker process: {e}")),
            }
        }

        async fn wait_exit_within(
            &mut self,
            grace: Duration,
        ) -> Result<Option<ExitStatus>, String> {
            let deadline = Instant::now() + grace;
            loop {
                if let Some(status) = self.try_wait()? {
                    return Ok(Some(status));
                }
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }

        fn terminate_and_wait(&mut self) {
            if self.reaped {
                return;
            }
            self.job.terminate_all();
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.job.disarm();
            self.reaped = true;
        }
    }

    impl Drop for ManagedFirecracker {
        fn drop(&mut self) {
            self.terminate_and_wait();
        }
    }

    fn create_owner_only_runtime_dir() -> Result<tempfile::TempDir, String> {
        let base = storage::default_runtime_dir();
        if storage::reject_symlink_path(&base).is_ok()
            && storage::make_owner_only_dir(&base).is_ok()
            && let Ok(dir) = tempfile::Builder::new().prefix("eg-").tempdir_in(&base)
            && storage::reject_symlink_path(dir.path()).is_ok()
            && storage::make_owner_only_dir(dir.path()).is_ok()
            && check_uds_path_len(&dir.path().join("v.sock")).is_ok()
        {
            return Ok(dir);
        }
        let fallback = tempfile::Builder::new()
            .prefix("ck-eg-")
            .tempdir()
            .map_err(|e| format!("Could not create Firecracker runtime directory: {e}"))?;
        prepare_owner_only_dir(fallback.path(), "Firecracker runtime directory")?;
        check_uds_path_len(&fallback.path().join("v.sock"))?;
        Ok(fallback)
    }

    async fn connect_vsock_with_retry(
        vm: &mut ManagedFirecracker,
        uds_path: &Path,
    ) -> Result<UnixStream, String> {
        let deadline = Instant::now() + VSOCK_CONNECT_DEADLINE;
        let connect_cmd = format!("CONNECT {EXECUTION_GUEST_VSOCK_PORT}\n");
        loop {
            if let Some(status) = vm.try_wait()? {
                return Err(format!(
                    "Firecracker exited before the isolated guest opened vsock ({status})."
                ));
            }
            storage::reject_symlink_path(uds_path)
                .map_err(|e| format!("Refused symlink at Firecracker vsock path: {e}"))?;
            let attempt = async {
                let mut stream = UnixStream::connect(uds_path)
                    .await
                    .map_err(|e| format!("connect failed: {e}"))?;
                stream
                    .write_all(connect_cmd.as_bytes())
                    .await
                    .map_err(|e| format!("write CONNECT failed: {e}"))?;
                stream
                    .flush()
                    .await
                    .map_err(|e| format!("flush CONNECT failed: {e}"))?;
                let _host_port = read_vsock_ok_line(&mut stream).await?;
                Ok::<UnixStream, String>(stream)
            };
            match tokio::time::timeout(VSOCK_ATTEMPT_TIMEOUT, attempt).await {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(_)) | Err(_) => {
                    if let Some(status) = vm.try_wait()? {
                        return Err(format!(
                            "Firecracker exited before the isolated guest opened vsock ({status})."
                        ));
                    }
                    if Instant::now() >= deadline {
                        return Err(concat!(
                            "Could not connect to the Firecracker Linux guest over vsock. ",
                            "No result was recorded."
                        )
                        .into());
                    }
                    tokio::time::sleep(VSOCK_RETRY_INTERVAL).await;
                }
            }
        }
    }

    async fn run_session(
        vm: &mut ManagedFirecracker,
        uds_path: &Path,
        job: GuestJob,
        image_digest: &str,
        stage_label: &str,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<CheckReceipt, String> {
        let stream = connect_vsock_with_retry(vm, uds_path).await?;
        let (mut reader, mut writer) = stream.into_split();
        let ctx = GuestExchangeCtx {
            image_digest,
            stage_label,
            on_step,
            shutdown_after_send: false,
        };
        let receipt = exchange_guest_frames(&mut reader, &mut writer, job, &ctx).await?;
        drop(writer);
        drop(reader);
        on_step("Closing isolated Linux".into());
        if let Some(status) = vm.wait_exit_within(GUEST_SHUTDOWN_GRACE).await?
            && !status.success()
        {
            return Err("Could not confirm the guest stopped cleanly.".into());
        }
        // Firecracker on x86_64 has no ACPI, so LINUX_REBOOT_CMD_POWER_OFF halts the guest
        // without exiting the VMM process. Terminate and reap unconditionally (like macOS stop).
        vm.terminate_and_wait();
        Ok(receipt)
    }

    pub(in crate::domains::workspace_agent::execution_guest) async fn execute_guest(
        image: &PreparedGuestImage,
        launcher: &ResolvedHostLauncher,
        job: GuestJob,
        stage_label: &str,
        cancel_rx: &smol::channel::Receiver<()>,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        let (firecracker, manifest_path) = (&launcher.binary, &launcher.manifest_path);
        if !cancel_rx.is_empty() {
            return Ok(None);
        }
        if cfg!(any(test, feature = "fixture-pilot")) {
            return Err(
                "Firecracker execution is disabled in fixture-pilot / test builds. No command ran."
                    .into(),
            );
        }
        verify_helper_binary_strict(firecracker, manifest_path, "Firecracker VMM")?;
        if probe_kvm() != ProbePrereqKind::None {
            return Err("/dev/kvm is not accessible for read/write. No command ran.".into());
        }

        let runtime_dir = create_owner_only_runtime_dir()?;
        let uds_path = runtime_dir.path().join("v.sock");
        let cfg_path = runtime_dir.path().join("vm-config.json");
        let cfg_bytes = serde_json::to_vec(&build_vm_config_json(
            &image.kernel_path(),
            &image.initrd_path(),
            &uds_path,
        ))
        .map_err(|e| format!("Could not serialize Firecracker config: {e}"))?;
        write_staged_owner_only(&cfg_path, &cfg_bytes, "Firecracker config file")?;

        let mut cmd = Command::new(firecracker);
        cmd.current_dir(runtime_dir.path())
            .env_clear()
            .args(["--no-api", "--config-file"])
            .arg(&cfg_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = storage::spawn_managed_child(cmd)
            .map_err(|e| format!("Could not start Firecracker: {e}"))?;
        let pid = child.id();
        let job_obj = match storage::ProcessJobObject::attach_pid(pid) {
            Ok(j) => j,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Could not bind Firecracker process guard: {e}"));
            }
        };
        let mut vm = ManagedFirecracker {
            child,
            job: job_obj,
            reaped: false,
        };

        let result = run_with_guest_timeout(
            cancel_rx,
            run_session(
                &mut vm,
                &uds_path,
                job,
                image.image_digest(),
                stage_label,
                on_step,
            ),
        )
        .await;
        vm.terminate_and_wait();
        result
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) use imp::{execute_guest, locate_firecracker_binary, probe_kvm};
