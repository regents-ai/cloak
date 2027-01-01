//! Linux KVM + pinned Firecracker networkless execution guest backend (`x86_64` / `aarch64`).
//!
//! Launches verified Firecracker with `--no-api --config-file`, zero NIC/MMDS/drives, 512 MiB cap,
//! single `virtio-vsock` (`guest_cid = 3`), `spawn_managed_child` + `ProcessJobObject` cleanup.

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
        .map_err(|_| "Firecracker vsock handshake returned non-UTF-8 bytes.")?;
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    let port_str = trimmed
        .strip_prefix("OK ")
        .ok_or("Firecracker vsock handshake rejected connection.")?;
    let port = port_str
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| port_str.parse::<u32>().ok())
        .flatten()
        .ok_or("Firecracker vsock handshake returned an invalid host port.")?;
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
    use crate::domains::workspace_agent::execution_guest::manifest::resolve_non_symlink_path;
    use crate::domains::workspace_agent::execution_guest::{
        CheckReceipt, EXECUTION_GUEST_VSOCK_PORT, GuestExchangeCtx, GuestJob, PreparedGuestImage,
        ProbePrereqKind, ResolvedHostLauncher, exchange_guest_frames, prepare_owner_only_dir,
        run_with_guest_timeout,
    };

    const VSOCK_CONNECT_DEADLINE: Duration = Duration::from_secs(12);
    const VSOCK_RETRY_INITIAL: Duration = Duration::from_millis(2);
    const VSOCK_RETRY_MAX: Duration = Duration::from_millis(25);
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
        if unsafe { libc::access(c"/dev/kvm".as_ptr(), libc::R_OK | libc::W_OK) } == 0 {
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
        fn kill_now(&mut self) {
            self.job.terminate_all();
            let _ = self.child.kill();
        }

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
            let mut backoff = Duration::from_millis(2);
            loop {
                if let Some(status) = self.try_wait()? {
                    return Ok(Some(status));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok(None);
                }
                tokio::time::sleep(backoff.min(remaining)).await;
                backoff = (backoff * 2).min(Duration::from_millis(25));
            }
        }

        async fn terminate_and_wait(&mut self) -> Result<(), String> {
            if self.reaped {
                return Ok(());
            }
            self.kill_now();
            self.wait_exit_within(Duration::from_secs(2))
                .await?
                .map(|_| ())
                .ok_or_else(|| "Timed out waiting for Firecracker to exit.".to_owned())
        }
    }

    impl Drop for ManagedFirecracker {
        fn drop(&mut self) {
            if !self.reaped {
                self.kill_now();
                let _ = self.child.try_wait();
            }
        }
    }

    fn create_owner_only_runtime_dir() -> Result<tempfile::TempDir, String> {
        let base = storage::default_runtime_dir();
        if prepare_owner_only_dir(&base, "runtime dir").is_ok()
            && let Ok(dir) = tempfile::Builder::new().prefix("eg-").tempdir_in(&base)
            && prepare_owner_only_dir(dir.path(), "Firecracker runtime dir").is_ok()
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
        let mut backoff = VSOCK_RETRY_INITIAL;
        let connect_cmd = format!("CONNECT {EXECUTION_GUEST_VSOCK_PORT}\n");
        let check_alive = |vm: &mut ManagedFirecracker| -> Result<(), String> {
            if let Some(status) = vm.try_wait()? {
                return Err(format!(
                    "Firecracker exited before the isolated guest opened vsock ({status})."
                ));
            }
            Ok(())
        };
        loop {
            check_alive(vm)?;
            storage::reject_symlink_path(uds_path)
                .map_err(|e| format!("Refused symlink at Firecracker vsock path: {e}"))?;
            let attempt = async {
                let mut stream = UnixStream::connect(uds_path)
                    .await
                    .map_err(|e| e.to_string())?;
                stream
                    .write_all(connect_cmd.as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                stream.flush().await.map_err(|e| e.to_string())?;
                read_vsock_ok_line(&mut stream).await?;
                Ok::<UnixStream, String>(stream)
            };
            if let Ok(Ok(stream)) = tokio::time::timeout(VSOCK_ATTEMPT_TIMEOUT, attempt).await {
                return Ok(stream);
            }
            check_alive(vm)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(
                    "Could not connect to the Firecracker Linux guest over vsock. No result was recorded."
                        .into(),
                );
            }
            tokio::time::sleep(backoff.min(remaining)).await;
            backoff = (backoff * 2).min(VSOCK_RETRY_MAX);
        }
    }

    pub(in crate::domains::workspace_agent::execution_guest) async fn execute_guest(
        image: &PreparedGuestImage,
        launcher: &ResolvedHostLauncher,
        job: GuestJob,
        stage_label: &str,
        cancel_rx: &smol::channel::Receiver<()>,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        launcher.ensure_live_ready(
            "Firecracker",
            probe_kvm() == ProbePrereqKind::None,
            "/dev/kvm is not accessible for read/write. No command ran.",
        )?;
        let runtime_dir = create_owner_only_runtime_dir()?;
        let uds_path = runtime_dir.path().join("v.sock");
        let cfg_path = ResolvedHostLauncher::stage_config_json(
            runtime_dir.path(),
            "vm-config.json",
            &build_vm_config_json(
                &image.workdir().join(image.kernel_file_name()),
                &image.workdir().join("initrd"),
                &uds_path,
            ),
            "Firecracker config",
        )?;

        let mut cmd = Command::new(&launcher.binary);
        cmd.current_dir(runtime_dir.path())
            .env_clear()
            .args(["--no-api", "--config-file"])
            .arg(&cfg_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let job_obj = storage::ProcessJobObject::new_kill_on_close()
            .map_err(|e| format!("Could not prepare Firecracker process guard: {e}"))?;
        if !cancel_rx.is_empty() || cancel_rx.is_closed() {
            return Ok(None);
        }
        let child = storage::spawn_managed_child(cmd)
            .map_err(|e| format!("Could not start Firecracker: {e}"))?;
        let mut vm = ManagedFirecracker {
            child,
            job: job_obj,
            reaped: false,
        };
        if let Err(e) = vm.job.assign_pid(vm.child.id()) {
            vm.terminate_and_wait().await?;
            return Err(format!("Could not bind Firecracker process guard: {e}"));
        }

        let result = run_with_guest_timeout(cancel_rx, async {
            let stream = connect_vsock_with_retry(&mut vm, &uds_path).await?;
            let (mut reader, mut writer) = stream.into_split();
            let ctx = GuestExchangeCtx {
                image_digest: &image.digest,
                stage_label,
                on_step,
                shutdown_after_send: false,
            };
            let receipt = exchange_guest_frames(&mut reader, &mut writer, job, &ctx).await?;
            drop((writer, reader));
            on_step("Closing isolated Linux".into());
            Ok(receipt)
        })
        .await;
        if let Ok(Some(receipt)) = &result
            && let Some(status) = vm.wait_exit_within(GUEST_SHUTDOWN_GRACE).await?
            && !status.success()
        {
            return Err(format!(
                "The check reported exit code {}, but Firecracker did not close cleanly.",
                receipt.exit_code
            ));
        }
        vm.terminate_and_wait().await?;
        result
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) use imp::{execute_guest, locate_firecracker_binary, probe_kvm};
