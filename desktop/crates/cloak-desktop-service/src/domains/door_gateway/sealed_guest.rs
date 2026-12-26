//! One owner for the payment disk, sender and Tor port of the signed Mac guest.
//! Starting it is an explicit user action. Inspection never provisions a wallet.
mod boot_files;
mod tor_relay;

use super::{DoorGatewayRuntime, lock_unpoison, resolve_tor_socket_addr};
use crate::domains::workspace_agent::execution_guest::{GuestPackPins, locate_guest_pack_dir};
use cloak_core::storage::{default_data_dir, make_owner_only_dir, reject_symlink_path};
use cloak_door::zkapi::{PayConnection, PayStreamOpener};
use cloak_door::{DoorFailure, SenderSidecarClient, ZkApiClient};
use cloak_platform::macos_sealed_guest::MacSealedGuest;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub(super) struct SealedGuest {
    vm: Arc<MacSealedGuest>,
    pub(super) payment: Arc<ZkApiClient>,
    pub(super) sender: Arc<SenderSidecarClient>,
    tor_proxy: String,
    cover: bool,
}

fn disk_image(dir: &Path) -> Result<(File, PathBuf, bool), String> {
    let pay = dir.join("pay");
    let image = pay.join("disk.img");
    const SIZE: u64 = 1 << 30;
    let open = || -> io::Result<_> {
        reject_symlink_path(&pay)?;
        make_owner_only_dir(&pay)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&image)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || !matches!(meta.len(), 0 | SIZE) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(file)
    };
    let mut file =
        open().map_err(|_| "Couldn’t open the original payment disk. It was left in place.")?;
    file.try_lock()
        .map_err(|_| "Close the other copy of Cloak using this payment disk.")?;
    // Only a new or still-empty sparse image can be initialized. Never recreate
    // an existing disk because of missing credentials or a malformed header.
    let meta = file.metadata().map_err(|e| e.to_string())?;
    let blank = meta.blocks() == 0;
    if meta.len() == 0 {
        file.set_len(SIZE).map_err(|e| e.to_string())?;
    } else if !blank {
        let mut header = [0; 4096];
        file.read_exact(&mut header).map_err(|e| e.to_string())?;
        if header == [0; 4096] {
            return Err(
                "The payment disk header is incomplete. Keep the original disk for recovery."
                    .into(),
            );
        }
    }
    Ok((file, image, blank))
}

fn opener(
    vm: &Arc<MacSealedGuest>,
    connect: fn(&MacSealedGuest) -> io::Result<UnixStream>,
    prepare: fn(UnixStream) -> Result<PayConnection, DoorFailure>,
) -> PayStreamOpener {
    let target = Arc::downgrade(vm);
    Arc::new(move || {
        let unavailable =
            || DoorFailure::unavailable("guest_offline", "Restart Anonymous Inference over Tor.");
        let guest = target.upgrade().ok_or_else(unavailable)?;
        let stream = connect(&guest).map_err(|_| unavailable())?;
        prepare(stream)
    })
}

impl SealedGuest {
    pub(super) fn is_current(&self, proxy: Option<&str>, cover: bool) -> bool {
        Some(self.tor_proxy.as_str()) == proxy && cover == self.cover && self.vm.running()
    }

    pub(super) fn start(rt: &DoorGatewayRuntime, canceled: &AtomicBool) -> Result<Self, String> {
        let active = || {
            if canceled.load(Ordering::Acquire) || rt.is_readonly_or_closed() {
                return Err("Anonymous Inference startup canceled.".to_string());
            }
            Ok(())
        };
        active()?;
        let tor_proxy = rt.discover_tor_proxy().ok_or("Connect Tor first.")?;
        let tor = resolve_tor_socket_addr(&tor_proxy, "Tor")?;
        let cover = lock_unpoison(&rt.state).policy.cover_traffic;
        let dir = &rt.data_dir;
        let pack =
            locate_guest_pack_dir(dir).ok_or("Install the Sealed Linux VM in Local first.")?;
        let pins = GuestPackPins::default();
        let boot = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .prefix("cloak-boot-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let copy = |name: &str, max, digest: &str| -> Result<_, String> {
            let bytes = GuestPackPins::verify_component(&pack.join(name), max, digest, name)?;
            let path = boot.path().join(name);
            fs::write(&path, bytes).map_err(|e| e.to_string())?;
            Ok(path)
        };
        let kernel = copy("Image", 64 << 20, &pins.kernel_sha256)?;
        let initrd = copy("initrd.gz", 256 << 20, &pins.base_initrd_sha256)?;
        active()?;
        let (file, path, blank) = disk_image(dir)?;
        {
            let mut key = Zeroizing::new([0; 32]);
            MacSealedGuest::disk_key(blank, *dir == default_data_dir(), &mut key)?;
            active()?;
            let token = || hex::encode(rand::random::<[u8; 32]>());
            let mut ram = OpenOptions::new()
                .write(true)
                .open(&initrd)
                .map_err(|e| e.to_string())?;
            boot_files::append(
                &mut ram,
                token().as_bytes(),
                token().as_bytes(),
                Some((&key, blank)),
                cover,
            )
            .and_then(|()| ram.flush())
            .map_err(|e| e.to_string())?;
        }
        let (console, mut logs) = UnixStream::pair().map_err(|e| e.to_string())?;
        logs.set_read_timeout(Some(Duration::from_millis(400)))
            .map_err(|e| e.to_string())?;
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        rt.runtime_handle.spawn(tor_relay::serve(rx, tor));
        let vm = Arc::new(
            MacSealedGuest::start(&kernel, &initrd, Some((&path, file)), console, move |s| {
                let _ = tx.try_send(s);
            })
            .map_err(|e| e.to_string())?,
        );
        drop(boot);
        let deadline = Instant::now() + Duration::from_secs(50);
        let mut tail = String::new();
        let mut buf = [0; 2048];
        while Instant::now() < deadline && vm.running() {
            active()?;
            match logs.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    tail.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if tail.contains("cloak-guest: payer ready")
                        && tail.contains("cloak-guest: sender ready")
                    {
                        vm.reclaim_idle_memory();
                        logs.set_nonblocking(true).map_err(|e| e.to_string())?;
                        let mut console =
                            tokio::net::UnixStream::from_std(logs).map_err(|e| e.to_string())?;
                        rt.runtime_handle.spawn(async move {
                            let _ = tokio::io::copy(&mut console, &mut tokio::io::sink()).await;
                        });
                        return Ok(Self {
                            payment: Arc::new(ZkApiClient::with_opener(opener(
                                &vm,
                                MacSealedGuest::payment_stream,
                                ZkApiClient::unix_connection,
                            ))),
                            sender: Arc::new(SenderSidecarClient::with_opener(opener(
                                &vm,
                                MacSealedGuest::sender_stream,
                                SenderSidecarClient::unix_connection,
                            ))),
                            vm,
                            tor_proxy,
                            cover,
                        });
                    }
                    if tail.len() > 128 * 1024 {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => break,
            }
        }
        Err(
            "Couldn’t start the payment service. Keep the original payment disk and reconnect."
                .into(),
        )
    }
}
