//! Runtime pack download streaming, SHA-256 verification, safe `tar` extraction, and
//! atomic swap/rollback install & removal.

use super::manifest::{
    PackDiskScan, RuntimeManifestPack, RuntimeManifestPin, is_directory_pack,
    load_runtime_manifest_readonly, perm_denied, published_archive, removable_pack_paths,
    scan_pack_disk_parts, validate_pack_https_url, walk_pack_tree,
};
use super::{
    MAX_PACK_ARCHIVE_BYTES, PackDiskStatus, PackPolicy, RuntimePackSpec,
    check_pack_download_policy, inspect_single_pack_readonly, pack_entry_limit, pack_err,
};
use crate::domains::host_fs_ops::{
    TempPathGuard, format_bytes_compact as format_bytes, remove_path_best_effort,
    safe_regular_file_size, truncate_middle as middle_truncate,
};
use crate::domains::updater::{HttpsStreamOutcome, HttpsStreamSpec, stream_https_checked};
use crate::service::DesktopService;
use cloak_core::TorSocksResolver;
use cloak_core::state::constant_time_eq;
#[cfg(windows)]
use cloak_core::storage::set_owner_only_file_permissions;
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, reject_symlink_path, spawn_managed_child,
};
use cloak_core::trust_bundle::sha256_file_hex;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAX_TAR_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;

#[cfg(unix)]
fn part_install_permissions(part: &str) -> u32 {
    match part {
        "worker" | "vmlx_worker" | "nano_worker" | "nano_engine" | "ppv2_node" | "orbio_node"
        | "zcash_wallet" | "aztec_helper" | "aztec_prover" | "seal_cli" | "mlx_serve_bin"
        | "tensorfold_native" | "tensorfold_dsv41" | "agent_worker" | "tor" | "near" | "sender"
        | "zama_node" | "firecracker" | "check_service" | "cloak_check_host" => 0o755,
        _ => 0o644,
    }
}

async fn run_blocking_io<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| "Background pack worker stopped unexpectedly.".to_owned())
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    mut reader: R,
    eof: Option<Arc<(Mutex<bool>, Condvar)>>,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = reader
            .by_ref()
            .take(MAX_TAR_OUTPUT_BYTES)
            .read_to_end(&mut buf);
        let (mut truncated, mut drain) = (false, [0u8; 512]);
        while matches!(reader.read(&mut drain), Ok(n) if n > 0) {
            truncated = true;
        }
        if let Some(signal) = eof {
            let (lock, cv) = &*signal;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_one();
        }
        (buf, truncated)
    })
}

fn wait_eof_or_backoff(
    signal: &(Mutex<bool>, Condvar),
    saw_eof: &mut bool,
    backoff: &mut Duration,
    max_backoff: Duration,
) {
    if !*saw_eof {
        let (lock, cv) = signal;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let done = if *guard {
            true
        } else {
            let (g, _) = cv
                .wait_timeout(guard, *backoff)
                .unwrap_or_else(|e| e.into_inner());
            *g
        };
        if done {
            *saw_eof = true;
            *backoff = Duration::from_millis(1);
            return;
        }
    } else {
        std::thread::sleep(*backoff);
    }
    *backoff = (*backoff * 2).min(max_backoff);
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    Ok(())
}

// Upstream's Linux archive uses symlinks for these sonames. Omit them on both
// inspection and extraction, then make regular copies covered by the pack pins.
const MLX_SONAMES: [(&str, &str); 3] = [
    ("libggml.so", "1.3.0"),
    ("libggml-base.so", "1.3.0"),
    ("libllama.so", "1.2.0"),
];

fn run_tar_checked(
    pack_id: &str,
    args: &[&OsStr],
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    check_cancelled(cancel)?;
    #[cfg(windows)]
    let tar = {
        use std::path::Component;
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| {
                p.is_absolute()
                    && matches!(p.components().next(), Some(Component::Prefix(prefix))
                        if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
            })
            .ok_or_else(|| "Could not locate the Windows system directory.".to_owned())?;
        let path = root.join("System32").join("tar.exe");
        reject_symlink_path(&path).map_err(|e| format!("Invalid system tar path: {e}"))?;
        path
    };
    #[cfg(not(windows))]
    let tar = if cloak_platform::PlatformCapabilities::current().is_linux()
        && !Path::new("/usr/bin/tar").is_file()
    {
        "/bin/tar"
    } else {
        "/usr/bin/tar"
    };
    let mut cmd = Command::new(tar);
    if cfg!(target_os = "linux") && pack_id == "mlx_serve" {
        for (name, _) in MLX_SONAMES {
            cmd.arg(format!("--exclude=lib/llama/lib/{name}"))
                .arg(format!("--exclude=lib/llama/lib/{name}.1"));
        }
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = spawn_managed_child(cmd).map_err(|e| format!("tar launch failed: {e}"))?;
    let stdout_eof = Arc::new((Mutex::new(false), Condvar::new()));
    let stdout_handle = child
        .stdout
        .take()
        .map(|r| spawn_bounded_reader(r, Some(Arc::clone(&stdout_eof))));
    let stderr_handle = child.stderr.take().map(|r| spawn_bounded_reader(r, None));
    let mut backoff = Duration::from_millis(2);
    let mut saw_eof = false;
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.map(|h| h.join());
            let _ = stderr_handle.map(|h| h.join());
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => wait_eof_or_backoff(
                &stdout_eof,
                &mut saw_eof,
                &mut backoff,
                Duration::from_millis(25),
            ),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("tar wait failed: {e}"));
            }
        }
    };
    let read_output = |handle: Option<std::thread::JoinHandle<_>>| {
        handle.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    let (out, out_truncated) = read_output(stdout_handle);
    let (err, _) = read_output(stderr_handle);
    if !status.success() {
        let msg = String::from_utf8_lossy(&err).trim().to_owned();
        return Err(if msg.is_empty() {
            format!("tar exited with status {status}")
        } else {
            format!("tar failed: {msg}")
        });
    }
    if out_truncated {
        return Err("Archive listing exceeded safety output limit.".into());
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn tar_nonempty_lines(
    flag: &str,
    pack_id: &str,
    part_path: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<String>, String> {
    let raw = run_tar_checked(pack_id, &[OsStr::new(flag), part_path.as_os_str()], cancel)?;
    let mut lines = Vec::new();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if lines.len() >= pack_entry_limit(pack_id) {
            return Err("Archive exceeds maximum entry safety limit.".into());
        }
        lines.push(line.to_owned());
    }
    Ok(lines)
}

fn validate_tar_archive_before_extract(
    pack_id: &str,
    part_path: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    for trimmed in tar_nonempty_lines("-tvzf", pack_id, part_path, cancel)? {
        if !matches!(trimmed.as_bytes().first(), Some(b'-' | b'd')) {
            return Err(format!(
                "Archive contains disallowed non-regular entry: {}",
                middle_truncate(&trimmed, 72)
            ));
        }
    }
    for entry in tar_nonempty_lines("-tzf", pack_id, part_path, cancel)? {
        let has_drive = entry
            .split(['/', '\\'])
            .next()
            .is_some_and(|first| first.contains(':'));
        let has_parent = entry.split(['/', '\\']).any(|seg| seg == "..");
        let has_ctrl = entry.bytes().any(|b| b < 0x20 || b == 0x7F);
        if entry.starts_with('/') || entry.starts_with('\\') || has_drive || has_parent || has_ctrl
        {
            return Err(format!(
                "Archive contains unsafe path entry: {}",
                middle_truncate(&entry, 72)
            ));
        }
    }
    Ok(())
}

fn swap_into_place(src: &Path, dest: &Path) -> io::Result<Option<PathBuf>> {
    reject_symlink_path(dest).map_err(perm_denied)?;
    let src_is_dir = fs::symlink_metadata(src)?.is_dir();
    let backup = match fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || meta.is_dir() != src_is_dir {
                return Err(perm_denied(format!(
                    "unexpected destination entry type at '{}'",
                    dest.display()
                )));
            }
            let name = dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("pack-item");
            let bk_name = format!(".{name}.backup-{}", Uuid::new_v4().simple());
            let bk = dest
                .parent()
                .map_or_else(|| PathBuf::from(&bk_name), |p| p.join(&bk_name));
            fs::rename(dest, &bk)?;
            Some(bk)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    if let Err(err) = fs::rename(src, dest) {
        if let Some(ref bk) = backup {
            let _ = fs::rename(bk, dest);
        }
        return Err(err);
    }
    Ok(backup)
}

fn install_verified_staging_files(
    data_dir: &Path,
    staging_dir: &Path,
    pack_id: &str,
    required_pins: &[RuntimeManifestPin],
) -> io::Result<()> {
    walk_pack_tree(staging_dir, pack_id, true)?;
    if is_directory_pack(pack_id) {
        let src = staging_dir.join(pack_id);
        if !src.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("extracted directory '{pack_id}' missing from archive"),
            ));
        }
        let root = data_dir.join("runtime-packs");
        reject_symlink_path(&root.join(pack_id))?;
        make_owner_only_dir(&root)?;
        if let Some(bk) = swap_into_place(&src, &root.join(pack_id))? {
            remove_path_best_effort(&bk, true);
        }
        return Ok(());
    }
    let mut pairs = Vec::with_capacity(required_pins.len());
    for pin in required_pins {
        let src = staging_dir.join(&pin.path);
        if safe_regular_file_size(&src).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("extracted file '{}' missing from archive", pin.path),
            ));
        }
        let dest = data_dir.join("runtimes").join(&pin.path);
        reject_symlink_path(&dest).map_err(perm_denied)?;
        pairs.push((src, dest));
    }
    let mut swapped: Vec<(PathBuf, Option<PathBuf>)> = Vec::with_capacity(pairs.len());
    for (src, dest) in pairs {
        match dest
            .parent()
            .map_or(Ok(()), make_owner_only_dir)
            .and_then(|()| swap_into_place(&src, &dest))
        {
            Ok(backup) => swapped.push((dest, backup)),
            Err(err) => {
                for (d, bk) in swapped.iter().rev() {
                    remove_path_best_effort(d, false);
                    if let Some(bk) = bk {
                        let _ = fs::rename(bk, d);
                    }
                }
                return Err(err);
            }
        }
    }
    for (_, bk) in swapped {
        if let Some(bk) = bk {
            remove_path_best_effort(&bk, false);
        }
    }
    Ok(())
}

async fn verify_installed_parts_offline(
    pack: RuntimePackSpec,
    scan: PackDiskScan,
    cancel: Arc<AtomicBool>,
) -> (PackDiskStatus, String) {
    let title = pack.title;
    let bytes_on_disk = scan.total_bytes;
    let unverified = PackDiskStatus::InstalledUnverified { bytes_on_disk };
    let reinstall = move |reason: String| {
        let status = PackDiskStatus::InstalledNeedsReinstall {
            bytes_on_disk,
            reason: reason.clone(),
            unpublished: false,
        };
        (status, reason)
    };
    if scan.mismatched_kernel_name {
        return reinstall(format!(
            "Installed kernel image for '{title}' does not match the manifest-pinned filename \
             for this host. Use Remove (or Reinstall when available)."
        ));
    }
    if !scan.present_files.iter().all(|(_, _, sha)| sha.is_some()) {
        return (
            unverified,
            format!(
                "Found '{title}' on disk ({}), but no pinned manifest SHA-256 digests are \
                 configured in this build.",
                format_bytes(bytes_on_disk)
            ),
        );
    }
    run_blocking_io(move || {
        let mut first_prefix = String::new();
        for (path, _, expected) in &scan.present_files {
            if cancel.load(Ordering::SeqCst) {
                return (unverified, format!("Cancelled verification for '{title}'."));
            }
            if reject_symlink_path(path).is_err() {
                return reinstall(format!(
                    "Refused symlink while verifying '{title}' on disk."
                ));
            }
            let actual = match sha256_file_hex(path) {
                Ok(h) => h.to_ascii_lowercase(),
                Err(e) => {
                    return reinstall(format!("Could not read '{title}' for SHA-256 check: {e}"));
                }
            };
            if !constant_time_eq(
                actual.as_bytes(),
                expected.as_deref().unwrap_or("").as_bytes(),
            ) {
                return reinstall(format!(
                    "SHA-256 mismatch on installed files for '{title}'. Click Reinstall for a \
                     signed release."
                ));
            }
            if first_prefix.is_empty() {
                first_prefix = actual.chars().take(10).collect();
            }
        }
        (
            PackDiskStatus::InstalledVerified {
                bytes_on_disk,
                sha_prefix: first_prefix.clone(),
            },
            format!(
                "Verified '{title}' on disk ({} · sha256:{first_prefix}… matches pinned manifest).",
                format_bytes(bytes_on_disk)
            ),
        )
    })
    .await
    .unwrap_or_else(pack_err)
}

pub async fn run_pack_remove(
    pack: RuntimePackSpec,
    data_dir: PathBuf,
    service: Weak<DesktopService>,
    policy: PackPolicy,
    cancel: Arc<AtomicBool>,
) -> String {
    run_blocking_io(move || {
        let current = service.upgrade().is_some_and(|svc| {
            !svc.has_external_readonly_host()
                && svc
                    .snapshot()
                    .is_ok_and(|live| policy == PackPolicy::from_snapshot(&live))
        });
        if current && !cancel.load(Ordering::SeqCst) {
            remove_runtime_pack_files(&data_dir, pack)
        } else {
            "Workspace changed before removal. No files were removed.".into()
        }
    })
    .await
    .unwrap_or_else(|err| err)
}

pub fn remove_runtime_pack_files(data_dir: &Path, pack: RuntimePackSpec) -> String {
    let manifest_pair = load_runtime_manifest_readonly(data_dir);
    let (mut removed_any, mut refused_symlink, mut remove_err) = (false, false, None);
    let mut record = |result: io::Result<()>| match result {
        Ok(()) => removed_any = true,
        Err(err) => remove_err = Some(err),
    };
    let doc = manifest_pair.as_ref().map(|(_, doc)| doc);
    for path in removable_pack_paths(data_dir, pack.id, doc) {
        if reject_symlink_path(&path).is_err() {
            refused_symlink = true;
        } else if is_directory_pack(pack.id) && path.is_dir() {
            record(fs::remove_dir_all(&path));
        } else if !is_directory_pack(pack.id) && path.is_file() {
            record(fs::remove_file(&path));
        }
    }
    let title = pack.title;
    match (remove_err, refused_symlink, removed_any) {
        (Some(err), _, _) => format!("Could not remove '{title}' from disk: {err}"),
        (_, true, true) => format!(
            "Removed some files for '{title}', but refused to remove a path containing a symlink."
        ),
        (_, true, false) => {
            format!("Refused to remove '{title}' because the path contains a symlink.")
        }
        (_, false, true) => format!("Removed '{title}' from user data directory."),
        (_, false, false) => {
            format!("'{title}' is bundled with the app or has no removable user files.")
        }
    }
}

fn verify_live_pack_policy(
    service: &Weak<DesktopService>,
    policy: PackPolicy,
    phase: &str,
) -> Result<(), String> {
    let svc = service
        .upgrade()
        .ok_or_else(|| format!("The workspace closed before {phase}."))?;
    let snap = svc
        .snapshot()
        .map_err(|_| format!("Could not verify workspace settings before {phase}."))?;
    if snap.locked || svc.has_external_readonly_host() {
        return Err(format!(
            "Operation blocked because the workspace is locked or read-only before {phase}."
        ));
    }
    if policy != PackPolicy::from_snapshot(&snap) {
        return Err(format!("Workspace settings changed before {phase}."));
    }
    Ok(())
}

pub async fn run_pack_verify_or_install(
    pack: RuntimePackSpec,
    data_dir: PathBuf,
    service: Weak<DesktopService>,
    force_reinstall: bool,
    download_policy: Option<PackPolicy>,
    cancel: Arc<AtomicBool>,
    tx: smol::channel::Sender<PackDiskStatus>,
) -> Result<(PackDiskStatus, String), String> {
    let manifest_pair = load_runtime_manifest_readonly(&data_dir);
    if !force_reinstall {
        let scan = scan_pack_disk_parts(&data_dir, pack.id, manifest_pair.as_ref());
        if scan.total_parts > 0 && scan.present_files.len() == scan.total_parts {
            return Ok(verify_installed_parts_offline(pack, scan, cancel).await);
        }
    }
    let Some(policy) = download_policy else {
        return Ok((
            PackDiskStatus::NotInstalled,
            format!("'{}' is not installed on disk.", pack.title),
        ));
    };
    let manifest = manifest_pair.as_ref().map(|(_, m)| m);
    let title = pack.title;
    let (mpack, required_pins) = published_archive(pack, manifest)?;
    let expected_archive_sha = mpack.archive_sha256.trim().to_ascii_lowercase();
    let runtimes_dir = data_dir.join("runtimes");
    reject_symlink_path(&runtimes_dir).map_err(|e| e.to_string())?;
    if is_directory_pack(pack.id) {
        reject_symlink_path(&data_dir.join("runtime-packs").join(pack.id))
            .map_err(|e| e.to_string())?;
    } else {
        for pin in &required_pins {
            reject_symlink_path(&runtimes_dir.join(&pin.path)).map_err(|e| e.to_string())?;
        }
    }
    let id = pack.id;
    let part_path = runtimes_dir.join(format!(".{id}-{}.tar.gz.part", Uuid::new_v4().simple()));
    let service_pre = service.clone();
    run_blocking_io(move || verify_live_pack_policy(&service_pre, policy, "the download"))
        .await??;
    let tor = check_pack_download_policy(pack, &data_dir, policy).map_err(|(msg, _)| msg)?;
    let cancelled = |phase: &str| {
        (
            inspect_single_pack_readonly(&data_dir, pack.id),
            format!("Cancelled {phase} for '{title}'."),
        )
    };
    if cancel.load(Ordering::SeqCst) {
        return Ok(cancelled("download"));
    }
    reject_symlink_path(&part_path).map_err(|e| e.to_string())?;
    make_owner_only_dir(&runtimes_dir)
        .map_err(|e| format!("Could not prepare runtimes directory: {e}"))?;
    let part_file = create_new_owner_only_file(&part_path)
        .map_err(|e| format!("Could not create staging archive file: {e}"))?;
    let part_guard = Arc::new(TempPathGuard::file(part_path));
    #[cfg(windows)]
    set_owner_only_file_permissions(part_guard.path()).map_err(|e| e.to_string())?;
    let Some(bytes_done) = stream_pack_archive(pack, part_file, mpack, tor, &cancel, &tx).await?
    else {
        return Ok(cancelled("download"));
    };

    let staging_dir = runtimes_dir.join(format!(".staging-{id}-{}", Uuid::new_v4().simple()));
    reject_symlink_path(&staging_dir).map_err(|e| e.to_string())?;
    let staging_guard = Arc::new(TempPathGuard::dir(staging_dir));
    let (part, staging) = (Arc::clone(&part_guard), Arc::clone(&staging_guard));
    let (data_io, sha_io) = (data_dir.clone(), expected_archive_sha.clone());
    let io_res = run_blocking_io(move || {
        extract_verify_and_install_blocking(
            pack,
            (&data_io, part.path(), staging.path()),
            &sha_io,
            &required_pins,
            (&service, policy, &cancel),
        )
    })
    .await?;
    let first_part_sha = match io_res {
        Ok(prefix) => prefix,
        Err(err) if err == "cancelled" => return Ok(cancelled("installation")),
        Err(err) => return Err(err),
    };

    let bytes_on_disk = inspect_single_pack_readonly(&data_dir, pack.id)
        .bytes_on_disk()
        .unwrap_or(bytes_done);
    let sha_prefix = if first_part_sha.is_empty() {
        expected_archive_sha.chars().take(10).collect()
    } else {
        first_part_sha
    };
    Ok((
        PackDiskStatus::InstalledVerified {
            bytes_on_disk,
            sha_prefix: sha_prefix.clone(),
        },
        format!(
            "Installed and SHA-256 verified '{title}' ({} · sha256:{sha_prefix}…).",
            format_bytes(bytes_on_disk)
        ),
    ))
}

async fn stream_pack_archive(
    pack: RuntimePackSpec,
    mut part_file: fs::File,
    archive: &RuntimeManifestPack,
    (must_use_tor, tor_proxy): (bool, Option<String>),
    cancel: &AtomicBool,
    tx: &smol::channel::Sender<PackDiskStatus>,
) -> Result<Option<u64>, String> {
    let title = pack.title;
    let archive_size = archive.archive_size;
    let tor_resolver = TorSocksResolver::new(tor_proxy);
    let client = tor_resolver
        .build_http_client(
            must_use_tor,
            Duration::from_secs(300),
            Some("regents-cloak-runtime-packs/1.0"),
            "Tor proxy is required and unavailable.",
            |e| e,
            |e| e,
        )
        .map_err(|err| format!("Could not initialize download transport for '{title}': {err}"))?;
    let size_limit = if archive_size > 0 {
        archive_size.min(MAX_PACK_ARCHIVE_BYTES)
    } else {
        MAX_PACK_ARCHIVE_BYTES
    };
    let (mut total_bytes, mut written, mut last_progress) = (archive_size, 0u64, Instant::now());
    let progress = |bytes_done, total_bytes| PackDiskStatus::Downloading {
        bytes_done,
        total_bytes,
        via_tor: must_use_tor,
    };
    let label = format!("archive for '{title}'");
    let outcome = stream_https_checked(
        &client,
        HttpsStreamSpec {
            url: archive.archive_url.trim(),
            max_bytes: size_limit,
            label: &label,
            allow_404: false,
        },
        cancel,
        |_, loc| {
            validate_pack_https_url(loc, title)?;
            Ok(loc.to_owned())
        },
        |chunk, content_len| {
            if chunk.is_empty() {
                if archive_size == 0 {
                    total_bytes = content_len.unwrap_or(pack.size_bytes);
                }
                let _ = tx.try_send(progress(0, total_bytes));
                return Ok(());
            }
            written = written.saturating_add(chunk.len() as u64);
            part_file
                .write_all(chunk)
                .map_err(|e| format!("Failed writing staging archive for '{title}': {e}"))?;
            if last_progress.elapsed() >= Duration::from_millis(100) {
                let _ = tx.try_send(progress(written, total_bytes));
                last_progress = Instant::now();
            }
            Ok(())
        },
    )
    .await?;
    let HttpsStreamOutcome::Completed(written) = outcome else {
        return Ok(None);
    };
    part_file
        .flush()
        .map_err(|e| format!("Failed flushing staging archive for '{title}': {e}"))?;
    if archive_size > 0 && written != archive_size {
        return Err(format!(
            "Archive size mismatch for '{title}' (expected {}, got {}).",
            format_bytes(archive_size),
            format_bytes(written)
        ));
    }
    let _ = tx.send(progress(written, total_bytes)).await;
    Ok(Some(written))
}

fn extract_verify_and_install_blocking(
    pack: RuntimePackSpec,
    (data_dir, part_path, staging_dir): (&Path, &Path, &Path),
    expected_archive_sha: &str,
    required_pins: &[RuntimeManifestPin],
    (service, policy, cancel): (&Weak<DesktopService>, PackPolicy, &Arc<AtomicBool>),
) -> Result<String, String> {
    let title = pack.title;
    check_cancelled(cancel)?;
    let actual_archive_sha = sha256_file_hex(part_path)
        .map(|h| h.to_ascii_lowercase())
        .map_err(|e| format!("Could not hash downloaded archive for '{title}': {e}"))?;
    if !constant_time_eq(
        actual_archive_sha.as_bytes(),
        expected_archive_sha.as_bytes(),
    ) {
        return Err(format!(
            "Archive SHA-256 verification failed for '{title}' — discarded unverified download."
        ));
    }
    validate_tar_archive_before_extract(pack.id, part_path, cancel)?;
    reject_symlink_path(staging_dir).map_err(|e| e.to_string())?;
    make_owner_only_dir(staging_dir)
        .map_err(|e| format!("Could not create staging directory: {e}"))?;
    // The Windows ZIP and Linux tarball have no common top-level directory.
    let flat_mlx = pack.id == "mlx_serve" && !cfg!(target_os = "macos");
    let flat_root = staging_dir.join(pack.id);
    let target = if flat_mlx {
        make_owner_only_dir(&flat_root).map_err(|e| e.to_string())?;
        flat_root.as_path()
    } else {
        staging_dir
    };
    let extract_args: &[&OsStr] = &[
        OsStr::new("-xzf"),
        part_path.as_os_str(),
        OsStr::new("-C"),
        target.as_os_str(),
        #[cfg(unix)]
        OsStr::new("--no-same-owner"),
        #[cfg(unix)]
        OsStr::new("--no-same-permissions"),
    ];
    run_tar_checked(pack.id, extract_args, cancel).map_err(|e| {
        if e == "cancelled" {
            e
        } else {
            format!("Could not extract verified archive for '{title}': {e}")
        }
    })?;
    walk_pack_tree(staging_dir, pack.id, true)
        .map_err(|e| format!("Refused unsafe extracted archive for '{title}': {e}"))?;

    if flat_mlx && cfg!(target_os = "linux") {
        let dir = target.join("lib/llama/lib");
        for (name, version) in MLX_SONAMES {
            let src = dir.join(format!("{name}.{version}"));
            for alias in [name.to_owned(), format!("{name}.1")] {
                fs::copy(&src, dir.join(alias))
                    .map_err(|e| format!("Could not stage {name} for {title}: {e}"))?;
            }
        }
    }
    // The publishers use versioned archive roots. Persist only the stable pack name.
    if !flat_mlx && matches!(pack.id, "tensorfold" | "mlx_serve") {
        let mut roots = fs::read_dir(staging_dir).map_err(|e| e.to_string())?;
        let root = roots.next().transpose().map_err(|e| e.to_string())?;
        let Some(root) = root.filter(|p| p.path().is_dir() && roots.next().is_none()) else {
            return Err(format!("Expected one engine folder in {title}."));
        };
        let destination = staging_dir.join(pack.id);
        if root.path() != destination {
            fs::rename(root.path(), destination)
                .map_err(|e| format!("Could not stage {title}: {e}"))?;
        }
    }

    let mut first_part_prefix = String::new();
    for pin in required_pins {
        check_cancelled(cancel)?;
        let staged_file = staging_dir.join(&pin.path);
        if safe_regular_file_size(&staged_file).is_none() {
            return Err(format!(
                "Refused non-regular or symlink entry inside extracted archive for '{title}'."
            ));
        }
        let actual = sha256_file_hex(&staged_file)
            .map(|h| h.to_ascii_lowercase())
            .unwrap_or_default();
        if !constant_time_eq(
            actual.as_bytes(),
            pin.sha256.trim().to_ascii_lowercase().as_bytes(),
        ) {
            return Err(format!(
                "Extracted file '{}' failed pinned SHA-256 verification.",
                pin.part
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = part_install_permissions(&pin.part);
            fs::set_permissions(&staged_file, fs::Permissions::from_mode(mode)).map_err(|e| {
                format!(
                    "Could not apply permissions on extracted file '{}': {e}",
                    pin.part
                )
            })?;
        }
        if first_part_prefix.is_empty() {
            first_part_prefix = actual.chars().take(10).collect();
        }
    }
    check_cancelled(cancel)?;
    verify_live_pack_policy(service, policy, "installation")?;
    install_verified_staging_files(data_dir, staging_dir, pack.id, required_pins)
        .map_err(|e| format!("Could not install verified files for '{title}': {e}"))?;
    Ok(first_part_prefix)
}
